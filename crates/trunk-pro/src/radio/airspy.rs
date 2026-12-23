//! Airspy R2 / Mini and HydraSDR RFOne: radios with the same tuner, gain stages and USB
//! protocol ([`Lib`]), driven by the driver built in (crates/libairspy-rs: libairspy and what
//! libhydrasdr changed in it, ported to Rust over nusb). The operating system's own USB access
//! is enough for it: nothing to install on macOS or Linux; on Windows no airspy.dll /
//! hydrasdr.dll or libusb-1.0.dll, only the WinUSB driver these radios bind by themselves (one
//! given another with Zadig can't be opened).
//!
//! The radio hands over real samples at twice the IQ rate, turned into IQ on the source's
//! decoding thread; they are taken on the source's own thread ([`Device::recv`]), with one
//! thread of the driver's keeping the USB transfers going. An RFOne has three inputs (ANT,
//! with the bias-T, and CABLE1 / CABLE2).

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use libairspy_rs::commands::SampleType;
use libairspy_rs::{Device, Error, Family, Samples};

use trunk_app::config::Takes;

use super::{ppm_corrected, Caps, Deadline, FoundRadio, Rates, Refused};
use crate::backoff::Backoff;
use crate::sdr::{pump, Control, Gain, Preset, Regained, Retuned, Silence, Sink, Stage, Stages, Tunable};

/// The family a source's radio is of: which USB ids, serials and firmware are its.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lib {
    Airspy,
    Hydrasdr,
}

impl Lib {
    pub const ALL: [Lib; 2] = [Lib::Airspy, Lib::Hydrasdr];
    /// "Airspy" / "HydraSDR": its radios' name, before the model.
    pub fn brand(self) -> &'static str {
        match self {
            Lib::Airspy => "Airspy",
            Lib::Hydrasdr => "HydraSDR",
        }
    }
    /// "airspy" / "hydrasdr": its source `type` and its radios' key among those [`super::known`].
    pub fn id(self) -> &'static str {
        match self {
            Lib::Airspy => "airspy",
            Lib::Hydrasdr => "hydrasdr",
        }
    }
    fn family(self) -> Family {
        match self {
            Lib::Airspy => Family::Airspy,
            Lib::Hydrasdr => Family::Rfone,
        }
    }
}

fn said(lib: Lib, what: &str, e: &Error) -> String {
    format!("{} {what}: {e}", lib.brand())
}

/// A radio's serial as it's listed, opened, remembered and saved in a source: 16 hex digits
/// (`735863DC2F650AE3`). A source may name it any way `SourceInfo::id_form` reads as the same.
fn serial_id(sn: u64) -> String {
    format!("{sn:016X}")
}

/// The serials of its family's radios plugged in, in the driver's order, with a deadline ([`super::open`]).
fn search(lib: Lib) -> Result<Vec<u64>, String> {
    super::open(&format!("{} search", lib.brand()), Deadline::Quick, true, move || libairspy_rs::list_family(lib.family()).map_err(|e| said(lib, "search", &e)))
}

/// Open the radio with serial `sn`, with a deadline, one radio at a time ([`super::open`]): refused as
/// [`Refused::Taken`] when something else has it (the driver's busy, or the USB interface's).
fn open_serial(lib: Lib, sn: u64) -> Result<Device, Refused> {
    match super::open(&format!("{} {}", lib.brand(), serial_id(sn)), Deadline::Quick, true, move || Ok(Device::open_family(lib.family(), sn))).map_err(Refused::Passed)? {
        Ok(d) => Ok(d),
        Err(e) if taken(&e) => Err(Refused::Taken(said(lib, "open", &e))),
        Err(e) => Err(Refused::Passed(said(lib, "open", &e))),
    }
}

/// Whether an open failed because something else has the radio.
fn taken(e: &Error) -> bool {
    match e {
        Error::Busy => true,
        Error::Usb(u) => u.kind() == nusb::ErrorKind::Busy,
        _ => false,
    }
}

/// Open the radio a source takes among its family's plugged in ([`super::open_taken`]), and its serial.
fn open(lib: Lib, takes: &Takes) -> Result<(Device, String), String> {
    let found = search(lib)?;
    let ids: Vec<String> = found.iter().map(|&s| serial_id(s)).collect();
    let d = super::open_taken(lib.id(), &format!("{} {}", lib.brand(), takes.said()), takes, &ids.iter().map(String::as_str).collect::<Vec<_>>(), |place| Ok((open_serial(lib, found[place])?, place)))?;
    Ok((d.0, ids[d.1].clone()))
}

/// What an open radio says it is: its model and the IQ rates it lists (ask as opened, for IQ
/// samples: for real samples the rates are listed doubled), remembered by its serial for the
/// list of radios when it said both; and its firmware string ("" when it didn't say).
fn identify(lib: Lib, d: &Device) -> (Caps, String) {
    // (Asked twice, as the driver asks for the rates: a radio just plugged in can miss the first.)
    let version = d.ask_twice(|d| d.version_string().ok().filter(|v| !v.trim().is_empty()).ok_or(Error::Other)).ok();
    let (caps, said_all) = caps_of(lib, version.as_deref(), d.samplerates(), d.samplerates_listed());
    if said_all {
        if let Ok(id) = d.partid_serialno() {
            super::remember(lib.id(), &serial_id(serial_of(&id.serial_no)), caps.clone());
        }
    }
    (caps, version.unwrap_or_default())
}

/// A radio's [`Caps`] from its firmware string (None when it couldn't be read) and its rates
/// (`listed`: by its firmware, else the driver's fallback), and whether it said both: when it
/// didn't, they are a guess not to be remembered, so the next list of radios asks it again. An
/// Airspy whose firmware didn't list its rates has none (the fallback is the R2's pair, a
/// Mini's or not), unless its firmware string says it's an R2; an RFOne's fallback is its own.
fn caps_of(lib: Lib, version: Option<&str>, rates: Vec<u32>, listed: bool) -> (Caps, bool) {
    let said_all = version.is_some() && listed;
    let (model, rates) = match lib {
        Lib::Airspy => {
            let model = model_of(version.unwrap_or(""), if listed { &rates } else { &[] });
            (model, (listed || model == "R2").then_some(rates))
        }
        Lib::Hydrasdr => ("RFOne", Some(rates)),
    };
    (Caps { model: model.to_string(), rates: rates.map(Rates::List), ..Default::default() }, said_all)
}

/// The 64-bit serial a radio is opened by (as airspy_info prints it), from the four words it reads out.
fn serial_of(serial_no: &[u32; 4]) -> u64 {
    ((serial_no[2] as u64) << 32) | serial_no[3] as u64
}

/// An Airspy's model: "R2" or "Mini", from the firmware string (its board id can't tell them
/// apart, both say "AIRSPY"), else from the rates its firmware listed (a Mini does 6 MSPS, an
/// R2 doesn't; a Mini's newer firmware adds 10, so 6 is asked first, then the R2's 2.5); ""
/// when neither says.
fn model_of(version: &str, rates_iq: &[u32]) -> &'static str {
    let v = version.to_ascii_uppercase();
    if v.contains("MINI") {
        "Mini"
    } else if v.contains("NOS") {
        "R2"
    } else if rates_iq.contains(&6_000_000) {
        "Mini"
    } else if rates_iq.contains(&2_500_000) {
        "R2"
    } else {
        ""
    }
}

/// "Airspy R2", "HydraSDR RFOne", or the brand alone when the model isn't known.
fn name(lib: Lib, model: &str) -> String {
    match model {
        "" => lib.brand().to_string(),
        m => format!("{} {m}", lib.brand()),
    }
}

/// Its family's radios plugged in, for a list of radios ([`super::radios`]): by serial (hex), with
/// their model and rates once known. Their serials are read from what the operating system knows of
/// each, so one that's streaming is listed too (and isn't disturbed). One not opened yet in this run
/// (and no source's now) is opened for a moment to ask its model and rates (as airspy_info does),
/// once: an open that finds something else has it says so ([`super::noted`]); one streaming for a
/// source is shown as it said when it opened.
pub fn found(lib: Lib) -> Vec<FoundRadio> {
    search(lib)
        .unwrap_or_default()
        .into_iter()
        .map(|s| {
            let sn = serial_id(s);
            // (Opened here and closed when dropped: nothing else uses the handle.)
            let asked = || {
                let d = open_serial(lib, s);
                super::noted(lib.id(), &sn, match &d {
                    Err(Refused::Taken(e)) => Some(e),
                    _ => None,
                });
                d.ok().map(|d| identify(lib, &d).0)
            };
            let caps = super::known(lib.id(), &sn).or_else(|| super::held(lib.id(), &sn).is_none().then(asked).flatten());
            found_radio(lib, sn, caps)
        })
        .collect()
}

/// One of [`found`]: by its serial (hex), labelled with its model once known.
pub fn found_radio(lib: Lib, sn: String, caps: Option<Caps>) -> FoundRadio {
    let label = format!("{} · SN {sn}", name(lib, caps.as_ref().map_or("", |c| c.model.as_str())));
    FoundRadio { kind: lib.id().into(), id: sn, label, caps, ..Default::default() }
}

#[derive(Clone, Debug)]
pub struct AirspyConfig {
    pub lib: Lib,
    /// Which of its family's radios plugged in it opens ([`super::open_taken`]).
    pub takes: Takes,
    pub center_hz: f64,
    pub rate_hz: f64,
    /// A [`Gain::Preset`], or [`Gain::Stages`] (LNA 0–14, mixer 0–15, VGA 0–15 steps; with `agc`, the VGA alone).
    pub gain: Gain,
    pub bias_tee: bool,
    /// 12-bit packing on the USB.
    pub packing: bool,
    /// The input, by number (a HydraSDR's: 0 ANT, 1 CABLE1, 2 CABLE2); an Airspy has only 0.
    pub rf_port: u8,
    pub ppm: f64,
}

impl crate::sdr::Radio for AirspyConfig {
    const BACKOFF: Backoff = Backoff::fixed(Duration::from_secs(3));
    fn retune_to(&mut self, hz: f64) {
        self.center_hz = hz;
    }
    fn gain_to(&mut self, g: Gain) {
        if matches!(g, Gain::Stages(_) | Gain::Preset(..)) {
            self.gain = g;
        }
    }
    fn rate_hz(&self) -> f64 {
        self.rate_hz
    }
    fn stream_once(&self, sink: &mut Sink, stop: &Arc<AtomicBool>, ctl: Option<&Control>) -> Result<(), String> {
        stream_once(self, sink, stop, ctl)
    }
}

/// A streaming radio, as [`Control`] retunes and regains it: stopped and closed when dropped.
struct Live {
    lib: Lib,
    d: Device,
    ppm: f64,
    /// It was set to an input other than ANT: put back as it closes. The RFOne keeps its
    /// input after it's closed, and a program that doesn't pick one would hear CABLE1.
    off_ant: bool,
}

impl Live {
    fn set(&self, s: Setting, v: u8) -> Result<(), String> {
        match s {
            Setting::Linearity => self.d.set_linearity_gain(v),
            Setting::Sensitivity => self.d.set_sensitivity_gain(v),
            Setting::LnaAgc => self.d.set_lna_agc(v != 0),
            Setting::MixerAgc => self.d.set_mixer_agc(v != 0),
            Setting::Lna => self.d.set_lna_gain(v),
            Setting::Mixer => self.d.set_mixer_gain(v),
            Setting::Vga => self.d.set_vga_gain(v),
        }
        .map_err(|e| said(self.lib, s.what(v), &e))
    }
}

impl Tunable for Live {
    fn tune(&mut self, hz: f64) -> Result<Retuned, String> {
        self.d.set_freq(ppm_corrected(hz, self.ppm).round() as u32).map_err(|e| said(self.lib, "tune", &e))?;
        Ok(Retuned { hz, gap: 0 })
    }
    /// Its own settings, which the radio takes while streaming (a survey's
    /// dB is left alone: the gain stays as set).
    fn set_gain(&mut self, g: Gain) -> Result<Regained, String> {
        for (s, v) in settings(g) {
            self.set(s, v)?;
        }
        Ok(Regained { gap: 0, gain: within(g) })
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        if self.off_ant {
            let _ = self.d.stop_rx();
            if self.d.set_rf_port(0).is_err() {
                log::warn!("{}: couldn't put its input back to ANT as it closed", self.lib.brand());
            }
        }
    }
}

/// One of the tuner's gain settings, as both drivers take them.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Setting {
    Linearity,
    Sensitivity,
    LnaAgc,
    MixerAgc,
    Lna,
    Mixer,
    Vga,
}

impl Setting {
    /// What it is, for an error setting it to `v`.
    fn what(self, v: u8) -> &'static str {
        match (self, v) {
            (Setting::Linearity | Setting::Sensitivity, _) => "gain",
            (Setting::LnaAgc, 0) => "LNA AGC off",
            (Setting::LnaAgc, _) => "LNA AGC",
            (Setting::MixerAgc, 0) => "mixer AGC off",
            (Setting::MixerAgc, _) => "mixer AGC",
            (Setting::Lna, _) => "LNA gain",
            (Setting::Mixer, _) => "mixer gain",
            (Setting::Vga, _) => "VGA gain",
        }
    }
}

/// `g` as the radio takes it: a table's step, or the stages, each a whole
/// step within its range (LNA 0–14, mixer and VGA 0–15, a table 0–21). None:
/// a kind it doesn't take (a survey's dB), so the gain stays as set.
fn within(g: Gain) -> Option<Gain> {
    let step = |s: &Stages, stage: Stage, most: u8| s.get(stage).unwrap_or(0.0).clamp(0.0, most as f32).trunc();
    Some(match g {
        Gain::Preset(p, n) => Gain::Preset(p, n.min(21)),
        Gain::Stages(s) if s.agc => Gain::Stages(Stages::default().agc().with(Stage::Vga, step(&s, Stage::Vga, 15))),
        Gain::Stages(s) => Gain::Stages(Stages::default().with(Stage::Lna, step(&s, Stage::Lna, 14)).with(Stage::Mixer, step(&s, Stage::Mixer, 15)).with(Stage::Vga, step(&s, Stage::Vga, 15))),
        Gain::Agc | Gain::Db(_) | Gain::Step(_) | Gain::Soapy(_) => return None,
    })
}

/// What `g` sets ([`within`]), in order: a table's step (which turns the AGCs off), or the stages.
fn settings(g: Gain) -> Vec<(Setting, u8)> {
    let level = |s: &Stages, stage: Stage| s.get(stage).unwrap_or(0.0) as u8;
    match within(g) {
        Some(Gain::Preset(Preset::Linearity, n)) => vec![(Setting::Linearity, n)],
        Some(Gain::Preset(Preset::Sensitivity, n)) => vec![(Setting::Sensitivity, n)],
        Some(Gain::Stages(s)) if s.agc => vec![(Setting::LnaAgc, 1), (Setting::MixerAgc, 1), (Setting::Vga, level(&s, Stage::Vga))],
        Some(Gain::Stages(s)) => vec![
            (Setting::LnaAgc, 0),
            (Setting::MixerAgc, 0),
            (Setting::Lna, level(&s, Stage::Lna)),
            (Setting::Mixer, level(&s, Stage::Mixer)),
            (Setting::Vga, level(&s, Stage::Vga)),
        ],
        _ => vec![],
    }
}

/// A source's refusal of a radio that didn't say which rates it runs at.
fn unlisted(what: &str, want_hz: f64) -> String {
    format!("this {what} didn't say which sample rates it runs at, so {} MSPS can't be set: unplug it and plug it back in", want_hz / 1e6)
}

/// One run of a source's radio, from opening it to its stopping.
fn stream_once(cfg: &AirspyConfig, sink: &mut Sink, stop: &Arc<AtomicBool>, ctl: Option<&Control>) -> Result<(), String> {
    let lib = cfg.lib;
    let (d, sn) = open(lib, &cfg.takes)?;
    let (caps, version) = identify(lib, &d);
    let what = name(lib, &caps.model);
    // (Its serial as Setup lists and a source names it.)
    sink.opened(&sn, &what);
    sink.holds(lib.id(), &sn);
    match &caps.rates {
        Some(rates) if !rates.allows(cfg.rate_hz) => return Err(super::rate_refusal(&what, rates, cfg.rate_hz)),
        Some(_) => {}
        // (Set by the driver's fallback, the R2's, a Mini would run at the wrong rate and not say.)
        None => return Err(unlisted(&what, cfg.rate_hz)),
    }
    let said = |what: &str, e: &Error| said(lib, what, e);
    let serial = cfg.takes.said();
    let mut live = Live { lib, d, ppm: cfg.ppm, off_ant: false };
    live.d.set_sample_type(SampleType::Int16Real).map_err(|e| said("sample type", &e))?;
    // (By the IQ rate even for real samples: the firmware's rates are listed and set as IQ.)
    live.d.set_samplerate(cfg.rate_hz.round() as u32).map_err(|e| said("sample rate", &e))?;
    live.tune(cfg.center_hz)?;
    // (As a gain set while running is: a reopened radio comes back the same.)
    let r = live.set_gain(cfg.gain)?;
    sink.gained(r.gain);
    if lib == Lib::Hydrasdr {
        live.off_ant = cfg.rf_port != 0;
        live.d.set_rf_port(cfg.rf_port).map_err(|e| said("input", &e))?;
    }
    live.d.set_rf_bias(cfg.bias_tee).map_err(|e| said("bias-T", &e))?;
    // (Older firmware can't pack: it streams unpacked then, as it always did.)
    if live.d.set_packing(cfg.packing).is_err() && cfg.packing {
        log::warn!("{what} {serial}: this firmware can't pack samples; streaming them unpacked (a third more USB bandwidth)");
    }
    live.d.start_rx_polled().map_err(|e| said("start", &e))?;
    log::info!("{what} {serial} (firmware {}): {:.4} MHz, {:.3} MSPS, {}", version.trim(), cfg.center_hz / 1e6, cfg.rate_hz / 1e6, cfg.gain);
    let wait = Duration::from_millis(if ctl.is_some() { 10 } else { 100 });
    // (No block for this long, a block being 7–52 ms of samples: the radio is stuck.)
    pump(
        sink,
        stop,
        ctl,
        Silence::new(Silence::BLOCKS),
        &mut live,
        |live, c, sink| c.apply(live, cfg.center_hz, sink),
        |live, sink, silence, _| {
            let open = live.d.recv(wait, |t| match t.samples {
                // (Dropped real samples, as IQ: half as many.)
                Samples::Int16(s) => sink.real16(s, t.dropped_samples / 2, Instant::now()),
                _ => true,
            });
            match open {
                Ok(Some(true)) => {
                    silence.heard(Instant::now());
                    Ok(true)
                }
                Ok(Some(false)) => Ok(false),
                Ok(None) => silence.check(&what, Instant::now()).map(|()| true),
                Err(_) => Err(format!("{} stopped streaming (unplugged?)", lib.brand())),
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn model_from_firmware_or_rates() {
        assert_eq!(model_of("AirSpy NOS v1.0.0-rc10-6-g4008185 2020-05-08", &[10_000_000, 2_500_000]), "R2");
        assert_eq!(model_of("AirSpy MINI v1.0.0-rc10-6-g4008185 2020-05-08", &[6_000_000, 3_000_000]), "Mini");
        // Firmware that doesn't say: the rates tell them apart.
        assert_eq!(model_of("", &[10_000_000, 2_500_000]), "R2");
        assert_eq!(model_of("", &[6_000_000, 3_000_000, 10_000_000]), "Mini");
        // A Mini's firmware listing 2.5 as well is still a Mini.
        assert_eq!(model_of("", &[10_000_000, 6_000_000, 3_000_000, 2_500_000]), "Mini");
        assert_eq!(model_of("", &[]), "");
        assert_eq!(name(Lib::Airspy, "R2"), "Airspy R2");
        assert_eq!(name(Lib::Hydrasdr, "RFOne"), "HydraSDR RFOne");
    }

    #[test]
    fn a_guess_is_not_remembered() {
        let mini = "AirSpy MINI v1.0.0-rc10-6-g4008185 2020-05-08";
        let (caps, said_all) = caps_of(Lib::Airspy, Some(mini), vec![6_000_000, 3_000_000], true);
        assert_eq!((caps.model.as_str(), caps.rates, said_all), ("Mini", Some(Rates::List(vec![6_000_000, 3_000_000])), true));
        // The rates weren't listed: the driver's fallback (the R2's 10 / 2.5) isn't taken for the
        // radio's, nor for an R2; the firmware string still names it, but it is asked again.
        let fallback = vec![10_000_000, 2_500_000];
        let (caps, said_all) = caps_of(Lib::Airspy, Some(mini), fallback.clone(), false);
        assert_eq!((caps.model.as_str(), caps.rates, said_all), ("Mini", None, false));
        let (caps, said_all) = caps_of(Lib::Airspy, None, fallback, false);
        assert_eq!((caps.model.as_str(), caps.rates, said_all), ("", None, false), "a Mini whose reads both failed isn't an R2");
        assert_eq!(unlisted("Airspy", 3e6), "this Airspy didn't say which sample rates it runs at, so 3 MSPS can't be set: unplug it and plug it back in");
        // An R2 by its firmware string: the fallback is its own pair (firmware too old to list them).
        let r2 = "AirSpy NOS v1.0.0-rc4 2015-01-01";
        let (caps, said_all) = caps_of(Lib::Airspy, Some(r2), vec![10_000_000, 2_500_000], false);
        assert_eq!((caps.model.as_str(), caps.rates, said_all), ("R2", Some(Rates::List(vec![10_000_000, 2_500_000])), false));
        // Firmware that doesn't name it and rates listed: from the rates, but asked again.
        let (caps, said_all) = caps_of(Lib::Airspy, None, vec![6_000_000, 3_000_000], true);
        assert_eq!((caps.model.as_str(), said_all), ("Mini", false));
        // An RFOne's fallback rates are its own.
        let (caps, said_all) = caps_of(Lib::Hydrasdr, Some("HydraSDR RFOne v1.0.2"), vec![10_000_000, 5_000_000, 2_500_000], false);
        assert_eq!((caps.model.as_str(), caps.rates, said_all), ("RFOne", Some(Rates::List(vec![10_000_000, 5_000_000, 2_500_000])), false));
    }

    #[test]
    fn a_found_radio_carries_its_model_and_rates() {
        let r2 = Caps { model: "R2".into(), rates: Some(Rates::List(vec![10_000_000, 2_500_000])), ..Default::default() };
        let d = serde_json::json!(found_radio(Lib::Airspy, serial_id(0x735863DC2F650AE3), Some(r2)));
        assert_eq!(d, serde_json::json!({ "kind": "airspy", "by": "serial", "id": "735863DC2F650AE3", "label": "Airspy R2 · SN 735863DC2F650AE3", "caps": { "model": "R2", "rates": [10_000_000, 2_500_000] } }));
        let rfone = Caps { model: "RFOne".into(), rates: Some(Rates::List(vec![10_000_000, 5_000_000, 2_500_000])), ..Default::default() };
        assert_eq!(found_radio(Lib::Hydrasdr, "1A2B3C4D5E6F7081".into(), Some(rfone)).label, "HydraSDR RFOne · SN 1A2B3C4D5E6F7081");
        // One not asked yet that couldn't be opened (another program has it): by serial only.
        let d = found_radio(Lib::Airspy, "0000000000000001".into(), None);
        assert_eq!((d.label.as_str(), d.caps), ("Airspy · SN 0000000000000001", None));
        assert_eq!(found_radio(Lib::Hydrasdr, "0000000000000001".into(), None).label, "HydraSDR · SN 0000000000000001");
    }

    /// The serial a radio is listed, opened and remembered by is what a source names it by, however
    /// it's written (`airspy_info`'s `0x735863DC2F650AE3`, or without its leading zeros), and it is
    /// the number opened: what the list shows and what opens can't disagree (#419).
    #[test]
    fn serial_as_airspy_info_prints_it() {
        use trunk_app::config::{SourceInfo, Takes};
        let sn = serial_of(&[0, 0, 0x735863DC, 0x2F650AE3]);
        assert_eq!(serial_id(sn), "735863DC2F650AE3");
        for lib in [Lib::Airspy, Lib::Hydrasdr] {
            let info = SourceInfo::of(lib.id()).unwrap();
            let found = [1, sn, 0xAB];
            let ids: Vec<String> = found.iter().map(|&s| serial_id(s)).collect();
            let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
            for (named, n) in [("0x735863DC2F650AE3", sn), ("735863dc2f650ae3", sn), ("0xAB", 0xAB), ("ab", 0xAB), ("0x00000000000000AB", 0xAB)] {
                let at = Takes::named(info, named, None).order(&ids);
                assert_eq!(at.first().map(|&p| found[p]), Some(n), "{} {named}", lib.brand());
                assert_eq!(u64::from_str_radix(&info.id_form(named), 16), Ok(n), "the number it names");
            }
        }
        // Remembered by its kind and serial: a list of radios finds it however it's written, not the other family's.
        super::super::remember(Lib::Hydrasdr.id(), &serial_id(sn), Caps { model: "RFOne".into(), ..Default::default() });
        assert_eq!(super::super::known("hydrasdr", "735863dc2f650ae3").map(|c| c.model), Some("RFOne".into()));
        assert_eq!(super::super::known("hydrasdr", "0x735863DC2F650AE3").map(|c| c.model), Some("RFOne".into()));
        assert_eq!(super::super::known("airspy", "735863DC2F650AE3"), None);
        super::super::remember(Lib::Airspy.id(), &serial_id(0xAB), Caps { model: "Mini".into(), ..Default::default() });
        assert_eq!(super::super::known("airspy", "AB").map(|c| c.model), Some("Mini".into()), "without its leading zeros");
    }

    #[test]
    fn gain_settings_in_order() {
        use Setting::*;
        assert_eq!(settings(Gain::Preset(Preset::Linearity, 30)), [(Linearity, 21)]);
        assert_eq!(settings(Gain::Preset(Preset::Sensitivity, 9)), [(Sensitivity, 9)]);
        let stages = Stages::default().with(Stage::Lna, 20.0).with(Stage::Mixer, 8.0).with(Stage::Vga, 7.0);
        assert_eq!(settings(Gain::Stages(stages)), [(LnaAgc, 0), (MixerAgc, 0), (Lna, 14), (Mixer, 8), (Vga, 7)]);
        assert_eq!(settings(Gain::Stages(Stages::default().agc().with(Stage::Vga, 7.0))), [(LnaAgc, 1), (MixerAgc, 1), (Vga, 7)]);
        assert_eq!(settings(Gain::Db(30.0)), []);
        // What it says it set: the steps it took, so a step out of range is told as the one set.
        assert_eq!(within(Gain::Stages(stages)), Some(Gain::Stages(Stages::default().with(Stage::Lna, 14.0).with(Stage::Mixer, 8.0).with(Stage::Vga, 7.0))));
        assert_eq!(within(Gain::Preset(Preset::Linearity, 30)), Some(Gain::Preset(Preset::Linearity, 21)));
        assert_eq!(within(Gain::Db(30.0)), None, "a survey's dB isn't one it takes");
        assert_eq!((LnaAgc.what(0), LnaAgc.what(1), Vga.what(7)), ("LNA AGC off", "LNA AGC", "VGA gain"));
    }

    /// On a real RFOne (`TRP_HYDRASDR_SERIAL`, else the first): each rate streams at that rate,
    /// with something in it; and CABLE1 streams (and is put back to ANT as it closes).
    /// `cargo test -p trunk-pro streams_from_an_rfone -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn streams_from_an_rfone() {
        use crate::sdr::{Block, SourceMsg};
        let serial = std::env::var("TRP_HYDRASDR_SERIAL").unwrap_or_default();
        let run = |rate_hz: f64, rf_port: u8, bias_tee: bool| {
            let cfg = AirspyConfig { lib: Lib::Hydrasdr, takes: Takes::named(&trunk_app::config::SourceInfo::HYDRASDR, &serial, None), center_hz: 852e6, rate_hz, gain: Gain::Preset(Preset::Linearity, 14), bias_tee, packing: true, rf_port, ppm: 0.0 };
            let (tx, rx) = std::sync::mpsc::sync_channel(256);
            let stop = Arc::new(AtomicBool::new(false));
            let t = std::thread::spawn({
                let stop = stop.clone();
                move || crate::sdr::run_with(0, Default::default(), cfg, None, tx, stop, None)
            });
            let (mut n, mut dropped, mut power, mut first, mut error) = (0u64, 0u64, 0f64, None, None);
            let until = Instant::now() + Duration::from_secs(3);
            while Instant::now() < until {
                match rx.recv_timeout(Duration::from_millis(500)) {
                    Ok(SourceMsg::Samples { block: Block::Real16(b), dropped: d, at, .. }) => {
                        // (The first second is the start: counted from after it.)
                        let t0 = *first.get_or_insert(at);
                        if at.duration_since(t0) > Duration::from_secs(1) {
                            // (Real samples: two an IQ sample.)
                            n += b.len() as u64 / 2;
                            dropped += d;
                            power += b.iter().map(|&v| (v as f64 / 32768.0).powi(2)).sum::<f64>() / 2.0;
                        }
                    }
                    Ok(SourceMsg::Error { error: e, .. }) => {
                        error = Some(e);
                        break;
                    }
                    _ => {}
                }
            }
            stop.store(true, Ordering::Relaxed);
            drop(rx);
            t.join().unwrap();
            let secs = first.map_or(0.0, |t0: Instant| t0.elapsed().as_secs_f64() - 1.0);
            (n as f64 / secs.max(1e-9), dropped, power / n.max(1) as f64, error)
        };
        for rate in [10e6, 5e6, 2.5e6] {
            let (got, dropped, power, error) = run(rate, 0, false);
            println!("{} MSPS: {:.3} MSPS, {dropped} dropped, mean power {power:.2e}, error {error:?}", rate / 1e6, got / 1e6);
            assert!(error.is_none(), "{error:?}");
            assert!((got / rate - 1.0).abs() < 0.05, "{got} for {rate}");
            assert!(power > 1e-9 && power < 1.0, "{power}");
        }
        let (_, _, _, cable_ok) = run(2.5e6, 1, false);
        assert!(cable_ok.is_none(), "{cable_ok:?}");
    }
}
