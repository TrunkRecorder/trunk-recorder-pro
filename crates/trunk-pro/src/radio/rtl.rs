//! RTL-SDR over USB (rtlsdr-nusb: pure Rust, no libusb/librtlsdr), or on another machine through its
//! `rtl_tcp` server ([`super::rtltcp`]): one radio, set up the same either way.

use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use rtlsdr_nusb::{Device, DeviceDescriptor, GainConfig, MaybeFuture, RawIq, RxBuffers, RxStream};

use trunk_app::config::Takes;

use super::Deadline;
use crate::sdr::{pump, Control, Gain, Radio, Regained, Retuned, Silence, Sink, StreamCheck, Tunable, Wire};

#[derive(Clone, Debug)]
pub struct RtlConfig {
    /// Which dongle on USB it opens, among those plugged in each time it opens.
    pub takes: Takes,
    /// Its `rtl_tcp` server, `host:port` ([`trunk_app::config::Source::server`]); none: on USB.
    pub server: Option<String>,
    pub center_hz: u64,
    pub rate_hz: u32,
    /// None = tuner AGC.
    pub gain_db: Option<f32>,
    pub ppm: f64,
    /// Bytes per USB transfer, 0 = the driver's default (Trunk Recorder's `buflen`).
    pub buf_len: u32,
    /// USB transfers in flight, 0 = enough for about 2 MiB.
    pub buffers: u32,
    /// Power for an LNA on the antenna cable.
    pub bias_tee: bool,
}

/// About this much is kept in flight when only the transfer size is set:
/// what the driver's 128 × 16 KiB default holds, about 440 ms at 2.4 MS/s.
const RTL_IN_FLIGHT: usize = 2 << 20;

impl RtlConfig {
    /// The USB transfers to ask for: as set, else the driver's; a size alone
    /// gets as many as keep [`RTL_IN_FLIGHT`] in flight.
    pub fn rx_buffers(&self) -> RxBuffers {
        let d = RxBuffers::default();
        let len = if self.buf_len == 0 { d.len } else { self.buf_len as usize };
        let count = if self.buffers != 0 { self.buffers as usize } else if self.buf_len == 0 { d.count } else { (RTL_IN_FLIGHT / len).clamp(8, 256) };
        RxBuffers { len, count }
    }

    pub(super) fn name(&self) -> String {
        if let Some(server) = &self.server {
            format!("rtl_tcp {server}")
        } else {
            format!("RTL-SDR {}", self.takes.said())
        }
    }
}

/// Opening a dongle whose tuner rtlsdr-nusb doesn't drive (only R820T / R828D / E4000).
pub const UNSUPPORTED_TUNER: &str = "its tuner isn't supported natively (only R820T / R828D / E4000; not FC0012, FC0013 or FC2580) — add it as a SoapySDR source with device arguments driver=rtlsdr instead (needs SoapySDR's RTL-SDR module)";

/// Where a dongle is plugged in (its bus and address): one this program has open is known by it
/// while it stays plugged in, serial or none.
type Plugged = (String, u8);

/// The dongles this program has open: a search for dongles reports them as recording rather
/// than open them to ask, and First available passes them over.
static OPEN: LazyLock<Mutex<HashSet<Plugged>>> = LazyLock::new(Default::default);

/// A dongle plugged in: as the driver lists it (its `index` is its place), and its USB device.
struct Listed {
    d: DeviceDescriptor,
    usb: Option<nusb::DeviceInfo>,
}

impl Listed {
    fn plugged(&self) -> Option<Plugged> {
        self.usb.as_ref().map(|u| (u.bus_id().to_string(), u.device_address()))
    }
    fn ours(&self) -> bool {
        self.plugged().is_some_and(|p| OPEN.lock().unwrap().contains(&p))
    }
}

/// The dongles plugged in, in the driver's order. (Its USB device is the one at its place among
/// the USB devices of the dongles' makes, as the driver counts them.)
fn listed() -> Result<Vec<Listed>, String> {
    let list = Device::list().wait().map_err(|e| format!("USB: {e}"))?;
    let ids: HashSet<(u16, u16)> = list.iter().map(|d| (d.vid, d.pid)).collect();
    let usb: Vec<nusb::DeviceInfo> = nusb::list_devices().wait().map(|v| v.filter(|u| ids.contains(&(u.vendor_id(), u.product_id()))).collect()).unwrap_or_default();
    Ok(list.into_iter().map(|d| Listed { usb: usb.get(d.index).cloned(), d }).collect())
}

/// Attached dongles, for the browser: [{serial, product, index, busy, bus}].
/// `busy`: why it can't be opened now (another program has it, this one is
/// recording from it), or null.
pub fn devices() -> Vec<serde_json::Value> {
    listed()
        .unwrap_or_default()
        .iter()
        .map(|l| {
            let d = &l.d;
            serde_json::json!({
                "index": d.index,
                "serial": d.serial.clone().unwrap_or_default(),
                "product": d.product.clone().unwrap_or_else(|| "RTL-SDR".into()),
                "busy": if l.ours() { Some("recording".to_string()) } else { l.usb.as_ref().and_then(busy) },
                "bus": l.usb.as_ref().map(|u| u.bus_id().to_string()),
            })
        })
        .collect()
}

/// Why a dongle can't be opened now, or None: claim its interface and let it
/// go. Nothing is seized — another program's claim makes this fail (macOS
/// opens without seizing; Linux detaches kernel drivers such as the DVB one,
/// as opening it to record does, but never usbfs, i.e. another program).
fn busy(info: &nusb::DeviceInfo) -> Option<String> {
    let why = |e: nusb::Error| match e.kind() {
        nusb::ErrorKind::Busy => "in use by another program".to_string(),
        nusb::ErrorKind::PermissionDenied => "no permission to open it".to_string(),
        _ => format!("can't be opened ({e})"),
    };
    let name = info.serial_number().map_or_else(|| format!("RTL-SDR on bus {} address {}", info.bus_id(), info.device_address()), |s| format!("RTL-SDR {s}"));
    let info = info.clone();
    // (Under the opening lock: this claim could make a radio opening now look busy.)
    super::open(&name, Deadline::Quick, true, move || {
        let dev = info.open().wait().map_err(why)?;
        dev.detach_and_claim_interface(0).wait().map(drop).map_err(why)
    })
    .err()
}

impl Radio for RtlConfig {
    const BACKOFF: Duration = Duration::from_secs(2);
    fn rate_hz(&self) -> f64 {
        self.rate_hz as f64
    }
    fn retune_to(&mut self, hz: f64) {
        self.center_hz = hz as u64;
    }
    fn gain_to(&mut self, g: Gain) {
        match g {
            Gain::Agc => self.gain_db = None,
            Gain::Db(db) => self.gain_db = Some(db),
            Gain::Stages(_) | Gain::Preset(..) | Gain::Step(_) | Gain::Soapy(_) => {}
        }
    }
    fn stream_once(&self, sink: &mut Sink, stop: &Arc<AtomicBool>, ctl: Option<&Control>) -> Result<(), String> {
        if let Some(server) = &self.server {
            super::rtltcp::stream_once(self, server, sink, stop, ctl)
        } else {
            stream_once(self, sink, stop, ctl)
        }
    }
}

/// An open RTL-SDR and its stream, for [`Control::apply`]. A change is made
/// with the chip's output stopped: nothing it writes costs samples unseen
/// (each control request served while samples flow costs ~900, sdr-rtl
/// findings 16), the chip's own dropped count is read meanwhile, and the
/// quiet is reported as the change's gap.
struct Rtl<'a> {
    dev: &'a mut Device<RawIq>,
    rx: &'a mut RxStream<RawIq>,
    rate: f64,
}

impl Rtl<'_> {
    /// `change` with the output stopped; the samples' worth of quiet it took.
    fn halted(&mut self, change: impl FnOnce(&mut Device<RawIq>) -> Result<(), String>) -> Result<u64, String> {
        let t = Instant::now();
        self.rx.stop().wait().map_err(|e| format!("USB: {e}"))?;
        let changed = change(self.dev);
        // (Restarted even when the change failed: the device keeps its last good settings.)
        self.rx.start().wait().map_err(|e| format!("USB: {e}"))?;
        changed?;
        Ok((t.elapsed().as_secs_f64() * self.rate) as u64)
    }
}

impl Tunable for Rtl<'_> {
    fn tune(&mut self, hz: f64) -> Result<Retuned, String> {
        let gap = self.halted(|dev| dev.set_frequency_hz(hz.round() as u64).wait().map_err(|e| format!("tune {:.4} MHz: {e}", hz / 1e6)))?;
        Ok(Retuned { hz: self.dev.actual_frequency_hz() as f64, gap })
    }
    fn set_gain(&mut self, g: Gain) -> Result<Regained, String> {
        let gain = match g {
            Gain::Agc => GainConfig::Auto,
            Gain::Db(db) => GainConfig::Manual(db),
            Gain::Stages(_) | Gain::Preset(..) | Gain::Step(_) | Gain::Soapy(_) => return Ok(Regained::LEFT_ALONE),
        };
        let gap = self.halted(|dev| dev.set_gain(gain).wait().map_err(|e| format!("gain {g}: {e}")))?;
        Ok(Regained { gap, gain: Some(gain_set(self.dev)) })
    }
}

/// What the dongle's tuner is set to: its AGC, or a manual gain's nearest step
/// (the tuner has steps: an R820T's 0, 0.9, 1.4 … 49.6 dB).
fn gain_set(dev: &Device<RawIq>) -> Gain {
    dev.gain_db().map_or(Gain::Agc, Gain::Db)
}

/// Keeps a dongle in [`OPEN`] while it streams.
struct Using(Option<Plugged>);

impl Drop for Using {
    fn drop(&mut self) {
        if let Some(s) = &self.0 {
            OPEN.lock().unwrap().remove(s);
        }
    }
}

/// Open the dongle `cfg` takes among those plugged in now ([`Takes::order`]): the first that
/// opens, passing over one this program or another has open, and its place in USB.
fn open_dongle(cfg: &RtlConfig, name: &str) -> Result<(Device<RawIq>, Option<Plugged>), String> {
    let found = listed()?;
    let ids: Vec<&str> = found.iter().map(|l| l.d.serial.as_deref().unwrap_or("")).collect();
    let mut last = format!("open {name}: {}", cfg.takes.none_left(found.len()));
    for place in cfg.takes.order(&ids) {
        let l = &found[place];
        if l.ours() {
            last = format!("open {name}: index {place} is recording already");
            continue;
        }
        let b = Device::builder().raw_iq().index(place).frequency_hz(cfg.center_hz).sample_rate_hz(cfg.rate_hz).correction_ppm(cfg.ppm.round() as i32);
        let b = b.gain(cfg.gain_db.map_or(GainConfig::Auto, GainConfig::Manual)).bias_tee(cfg.bias_tee);
        match super::open(name, Deadline::Quick, true, move || Ok(b.open().wait()))? {
            Ok(dev) => return Ok((dev, l.plugged())),
            Err(e) if e.kind() == rtlsdr_nusb::ErrorKind::Busy => last = format!("open {name}: index {place}: {e}"),
            Err(rtlsdr_nusb::Error::UnsupportedTuner) => return Err(format!("open {name}: {UNSUPPORTED_TUNER}")),
            Err(e) => return Err(format!("open {name}: {e}")),
        }
    }
    Err(last)
}

/// A block from the dongle as it arrives: checked ([`StreamCheck`]), then
/// sent on. Err once the stream is stuck; false once nobody takes them.
/// (`tool perf rtl` runs this on a capture.)
pub(crate) fn take(check: &mut StreamCheck, sink: &mut Sink, raw: &[u8], dropped: u64, at: Instant) -> Result<bool, String> {
    check.block(raw, at)?;
    Ok(sink.bytes(Wire::Offset, raw, dropped, at))
}

fn stream_once(cfg: &RtlConfig, sink: &mut Sink, stop: &AtomicBool, ctl: Option<&Control>) -> Result<(), String> {
    let name = cfg.name();
    let (mut dev, plugged) = open_dongle(cfg, &name)?;
    sink.opened(dev.info().descriptor.serial.clone().unwrap_or_default(), dev.info().descriptor.product.clone().unwrap_or_default());
    if let Some(p) = &plugged {
        OPEN.lock().unwrap().insert(p.clone());
    }
    let at = plugged.clone();
    let using = Using(plugged);
    sink.gained(Some(gain_set(&dev)));
    let mut rx = dev.rx_stream_with(cfg.rx_buffers()).map_err(|e| format!("{name} USB transfers: {e}"))?;
    rx.start().wait().map_err(|e| format!("{name}: {e}"))?;
    let mut check = StreamCheck::new(cfg.rate_hz as f64);
    // (A dongle that has sent no samples for this long has stopped.)
    let silent = Silence::BLOCKS;
    // Silent, replaying itself, or its endpoint refusing again and again: wedged, which a USB reset
    // may cure (unlike other USB errors, such as being unplugged).
    let mut stalled = false;
    let result = {
        let mut radio = Rtl { dev: &mut dev, rx: &mut rx, rate: cfg.rate_hz as f64 };
        pump(
            sink,
            stop,
            ctl,
            Silence::new(silent),
            &mut radio,
            |radio, c, sink| c.apply(radio, cfg.center_hz as f64, sink),
            |radio, sink, silence, _| match radio.rx.next_block(Some(silent)).wait() {
                Ok(Some(block)) => {
                    silence.heard(Instant::now());
                    take(&mut check, sink, block.raw_bytes(), block.dropped_samples(), Instant::now()).map_err(|e| {
                        stalled = true;
                        format!("{name} {e}; reopening it. If this keeps happening, unplug it and plug it back in")
                    })
                }
                Ok(None) => silence.check(&name, Instant::now()).map(|()| true).inspect_err(|_| stalled = true),
                Err(e) => {
                    stalled |= matches!(e, rtlsdr_nusb::Error::Transfer(nusb::transfer::TransferError::Stall));
                    Err(format!("{name} USB: {e}"))
                }
            },
        )
    };
    let stats = rx.close().wait().unwrap_or_else(|_| rx_stats_unknown());
    let link = dev.link_stats();
    if stats.chip_dropped_samples > 0 || stats.stall_recoveries > 0 || link.stall_retries > 0 {
        log::info!(
            "{name}: the chip dropped {} samples; {} USB stall(s) cleared, {} refused request(s) retried",
            stats.chip_dropped_samples,
            stats.stall_recoveries,
            link.stall_retries
        );
    }
    let _ = dev.shutdown().wait();
    drop(dev);
    if let (Err(_), Some(at)) = (&result, at)
        && stalled
        && sink.may_reset()
        && cfg!(not(windows))
    {
        match reset_usb(&name, at) {
            Ok(()) => sink.reset(format!("{name} stalled: reset its USB device, as if unplugged and plugged back in")),
            Err(e) => log::warn!("{name}: couldn't reset its USB device: {e}"),
        }
    }
    // (Ours until it's been reset: another source taking the first free dongle mustn't open it in
    // between, and have it reset under it.)
    drop(using);
    result
}

/// Reset the USB device of the dongle plugged in at `at`: one whose stream stopped often comes
/// back from this (nusb can't on Windows). Under the opening lock and its deadline, as an open.
fn reset_usb(name: &str, at: Plugged) -> Result<(), String> {
    super::open(name, Deadline::Quick, true, move || {
        let usb = nusb::list_devices().wait().map_err(|e| format!("USB: {e}"))?;
        let info = usb.into_iter().find(|u| u.bus_id() == at.0 && u.device_address() == at.1).ok_or("it's no longer plugged in")?;
        let dev = info.open().wait().map_err(|e| e.to_string())?;
        dev.reset().wait().map_err(|e| e.to_string())
    })
}

fn rx_stats_unknown() -> rtlsdr_nusb::StreamingStats {
    rtlsdr_nusb::StreamingStats::default()
}
