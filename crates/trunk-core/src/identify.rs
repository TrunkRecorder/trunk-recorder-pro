//! What a signal is, from the air alone: a channel's receiver of every kind of system run on it at
//! once ([`Identifier`]), and what they make of it ([`Signal`]): its kind, how well it decoded, and
//! what it says of itself (NAC, system and site, colour code, RAN).
//!
//! It works on any [`Channelizer`], so whoever has a carrier to put a name to asks here: the survey
//! ([`crate::survey`]), of each carrier its scan finds.

use std::collections::BTreeMap;
use std::f64::consts::PI;

use num_complex::Complex32;
use trunk_recorder_plugin::SystemKind;

use crate::dsp::{Channelizer, HeadId};
use crate::p25::diversity::{best_frame, control_frame, Bank, BankConfig, Group};
use crate::p25::frame::{LDU1, LDU2};
use crate::smartnet::{self as sn, Word};
use crate::trunk::identity::{IdField, Identity};
use crate::trunk::{Message, MessageType, P25Parser};

/// One-sided channel filter cutoff of the receivers' head, Hz (TETRA's has its own).
pub(crate) const CUTOFF_HZ: f64 = 7000.0;
/// A signal this wide may be TETRA's (24 kHz occupied; P25's and DMR's are under 13).
const TETRA_MIN_WIDTH_HZ: f64 = 15_000.0;

/// What kind of signal it is, the less telling first: of two hearings of one, the greater stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// A continuous signal that isn't P25 (another trunking type, data, …).
    Other,
    /// DMR bursts but no trunking control blocks (a conventional repeater, data).
    Dmr,
    /// NXDN frames but no control channel (a conventional repeater, a busy traffic channel).
    Nxdn,
    /// P25 frames but no control messages (a voice channel, conventional P25).
    P25,
    /// A trunked DMR control or rest channel ([`Signal::dmr`] says which kind).
    DmrControl,
    /// An NXDN Type-C control channel (CRC-valid CAC; [`Signal::nxdn`]).
    NxdnControl,
    /// An EDACS control channel (BCH-valid messages; its site ID in the identity).
    Edacs,
    /// A SmartNet / SmartZone control channel (CRC-valid OSWs).
    #[serde(rename = "smartnet")]
    SmartNet,
    /// A TETRA carrier (its BSCH, CRC-valid, names the cell; its SYSINFO the main carrier).
    Tetra,
    /// A P25 control channel.
    Control,
}

impl Kind {
    pub const ALL: [Kind; 10] = [Kind::Other, Kind::Dmr, Kind::Nxdn, Kind::P25, Kind::DmrControl, Kind::NxdnControl, Kind::Edacs, Kind::SmartNet, Kind::Tetra, Kind::Control];

    /// The kind of system a signal of this kind is of, and whether it is a site's control channel (else a
    /// channel with voice or data only, or a conventional one); None: not known.
    pub fn system(self) -> Option<(SystemKind, bool)> {
        Some(match self {
            Kind::Other => return None,
            Kind::Control => (SystemKind::P25, true),
            Kind::P25 => (SystemKind::P25, false),
            Kind::SmartNet => (SystemKind::Smartnet, true),
            Kind::Edacs => (SystemKind::Edacs, true),
            Kind::Tetra => (SystemKind::Tetra, true),
            Kind::DmrControl => (SystemKind::Dmr, true),
            Kind::Dmr => (SystemKind::Dmr, false),
            Kind::NxdnControl => (SystemKind::Nxdn, true),
            Kind::Nxdn => (SystemKind::Nxdn, false),
        })
    }

    /// As a person reads it ("P25 control channel").
    pub fn label(self) -> &'static str {
        match self {
            Kind::Control => "P25 control channel",
            Kind::P25 => "P25 (voice / data)",
            Kind::SmartNet => "SmartNet control channel",
            Kind::Edacs => "EDACS control channel",
            Kind::Tetra => "TETRA",
            Kind::DmrControl => "DMR control / rest channel",
            Kind::Dmr => "DMR (conventional / data)",
            Kind::NxdnControl => "NXDN control channel",
            Kind::Nxdn => "NXDN (conventional / voice)",
            Kind::Other => "Other",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Other => "other",
            Kind::Dmr => "dmr",
            Kind::Nxdn => "nxdn",
            Kind::NxdnControl => "nxdnControl",
            Kind::P25 => "p25",
            Kind::DmrControl => "dmrControl",
            Kind::Edacs => "edacs",
            Kind::SmartNet => "smartnet",
            Kind::Tetra => "tetra",
            Kind::Control => "control",
        }
    }
}

/// A signal, as the receivers made it out.
#[derive(Clone, Debug)]
pub struct Signal {
    /// Where it was heard, in the radio's (uncorrected) frame.
    pub freq_hz: f64,
    pub kind: Kind,
    pub frames: u32,
    pub good: u32,
    pub bad: u32,
    /// "C4FM" | "CQPSK" | "2FSK" (SmartNet) | "4FSK" (DMR) | "".
    pub modulation: &'static str,
    pub identity: Identity,
    /// DMR: the trunking kind its blocks are, and its colour code.
    pub dmr: Option<DmrFound>,
    /// NXDN: its rate, RAN, and (a control channel) its system and site.
    pub nxdn: Option<NxdnFound>,
    /// TETRA: what its cell says of itself.
    pub tetra: Option<TetraFound>,
}

impl Signal {
    /// One at `freq_hz` that nothing is known of.
    pub fn unknown(freq_hz: f64) -> Signal {
        Signal { freq_hz, kind: Kind::Other, frames: 0, good: 0, bad: 0, modulation: "", identity: Identity::default(), dmr: None, nxdn: None, tetra: None }
    }

    /// The share of its messages that decoded.
    pub fn ok_ratio(&self) -> f64 {
        self.good as f64 / (self.good + self.bad).max(1) as f64
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NxdnFound {
    pub rate: crate::nxdn::Rate,
    pub ran: Option<u8>,
    /// SITE_INFO / SRV_INFO: (system code, site code).
    pub location: Option<(u32, u32)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TetraFound {
    /// The cell's main carrier, where its control channel is (the carrier found may be another of the cell's).
    pub main_hz: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DmrFound {
    pub variant: Option<crate::dmr::Variant>,
    pub color_code: Option<u8>,
}

/// Which of an [`Identifier`]'s receivers run: each costs CPU on every signal,
/// so a system of a known kind runs just its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Receivers {
    pub p25: bool,
    pub smartnet: bool,
    pub edacs: bool,
    pub dmr: bool,
    pub nxdn: bool,
    pub tetra: bool,
}

impl Receivers {
    pub const ALL: Receivers = Receivers { p25: true, smartnet: true, edacs: true, dmr: true, nxdn: true, tetra: true };

    /// Just the receivers of a kind of system; every one for a kind there is none for (LTR,
    /// conventional), to show what else is there.
    pub fn of(kind: SystemKind) -> Receivers {
        if !Kind::ALL.iter().any(|k| k.system().is_some_and(|(s, _)| s == kind)) {
            return Receivers::ALL;
        }
        let on = |k: SystemKind| k == kind;
        Receivers { p25: on(SystemKind::P25), smartnet: on(SystemKind::Smartnet), edacs: on(SystemKind::Edacs), dmr: on(SystemKind::Dmr), nxdn: on(SystemKind::Nxdn), tetra: on(SystemKind::Tetra) }
    }
}

/// Every receiver a signal may be for, on one carrier.
pub struct Identifier {
    /// Where the carrier is, in the radio's frame, Hz.
    freq_hz: f64,
    head: HeadId,
    runs: Receivers,
    bank: Bank,
    est: FreqEst,
    dec: Decode,
    sn: SnRx,
    edacs: EdacsRx,
    /// The DMR side: one carrier's site decoder (what trunking it is, if any).
    dmr: crate::dmr::Site,
    /// The NXDN side: a receiver per rate.
    nxdn: [NxdnRx; 2],
    /// The TETRA side, on a wide head of its own.
    tetra: Option<(HeadId, crate::tetra::cell::Carrier)>,
    groups: Vec<Group>,
    msgs: Vec<Message>,
}

impl Identifier {
    /// On the carrier `offset_hz` from `center_hz`, `chz`'s centre: a head on it, and the receivers `runs`
    /// (TETRA's where the carrier, `width_hz` wide, may be it, or its width isn't known).
    pub fn new(chz: &mut Channelizer, center_hz: f64, offset_hz: f64, width_hz: Option<f64>, runs: Receivers) -> Self {
        let rate = chz.output_rate();
        let freq_hz = center_hz + offset_hz;
        let (head, _, _) = chz.add_head(offset_hz, CUTOFF_HZ, 0.0);
        let tetra = (runs.tetra && width_hz.is_none_or(|w| w >= TETRA_MIN_WIDTH_HZ)).then(|| {
            let w = crate::tetra::WIDTH;
            let (head, _, _) = chz.add_wide_head(offset_hz, w.cutoff_hz, 0.0, w.min_rate);
            (head, crate::tetra::cell::Carrier::new(chz.rate_for(w.min_rate)))
        });
        Identifier {
            freq_hz,
            head,
            runs,
            bank: Bank::new(rate, BANK),
            est: FreqEst::default(),
            dec: Decode::default(),
            sn: SnRx::new(rate),
            edacs: EdacsRx::new(rate),
            dmr: crate::dmr::Site::new(&[freq_hz], rate, Default::default()),
            nxdn: [NxdnRx::new(crate::nxdn::Rate::N48, rate), NxdnRx::new(crate::nxdn::Rate::N96, rate)],
            tetra,
            groups: Vec::new(),
            msgs: Vec::new(),
        }
    }

    /// The block `chz` just ran, through the receivers (`last`: no more is coming, so the P25
    /// receivers give up what they hold).
    pub fn feed(&mut self, chz: &Channelizer, last: bool) {
        let rate = chz.output_rate();
        if let Some((head, rx)) = &mut self.tetra {
            rx.push(chz.output(*head).unwrap_or(&[]), &mut Vec::new());
        }
        let iq = chz.output(self.head).unwrap_or(&[]);
        let r = self.runs;
        if r.p25 || r.smartnet {
            self.est.push(iq);
        }
        if r.smartnet {
            self.sn.push(iq, |_, _| {});
        }
        if r.edacs {
            self.edacs.push(iq, rate);
        }
        if r.dmr {
            self.dmr.push(0, iq, 0.0, rate, &mut Vec::new());
        }
        if r.nxdn {
            for n in self.nxdn.iter_mut() {
                n.push(iq);
            }
        }
        if !r.p25 {
            return;
        }
        self.groups.clear();
        self.bank.push(iq, &mut self.groups);
        if last {
            self.bank.flush(&mut self.groups);
        }
        for g in self.groups.iter() {
            self.msgs.clear();
            self.dec.group(g, best_frame(g).sample / rate, &mut self.msgs);
        }
    }

    /// What the receivers made of it so far, `chz` the one it's on.
    pub fn signal(&self, chz: &Channelizer) -> Signal {
        let p = self;
        // DMR: a continuous carrier frames ~33 bursts a second, most with a sync.
        let dmr_syncs = p.dmr.syncs(0);
        // NXDN: the rate whose receiver framed more (a 9600 signal
        // frames as noise at 2400 and the other way round).
        let nx = p.nxdn.iter().max_by_key(|n| (n.cac, n.lich)).unwrap();
        let tetra = p.tetra.as_ref().map(|t| &t.1).filter(|t| t.cell.counts.bsch >= 2);
        let kind = if p.dec.good >= 2 {
            Kind::Control
        } else if tetra.is_some() {
            Kind::Tetra
        } else if p.sn.framer.good >= 3 {
            Kind::SmartNet
        } else if p.edacs.framer.good >= 3 {
            Kind::Edacs
        } else if p.dmr.variant.is_some() && dmr_syncs >= 6 {
            Kind::DmrControl
        } else if nx.cac >= 2 {
            Kind::NxdnControl
        } else if p.dec.frames >= 3 {
            Kind::P25
        } else if dmr_syncs >= 6 {
            Kind::Dmr
        } else if nx.lich >= 4 {
            Kind::Nxdn
        } else {
            Kind::Other
        };
        let base = Signal { kind, ..Signal::unknown(p.freq_hz) };
        match kind {
            Kind::Nxdn | Kind::NxdnControl => Signal {
                frames: nx.lich,
                good: nx.cac,
                modulation: if nx.rate == crate::nxdn::Rate::N48 { "NXDN48" } else { "NXDN96" },
                nxdn: Some(nx.found()),
                ..base
            },
            Kind::Dmr | Kind::DmrControl => {
                let cc = p.dmr.color_code.or(p.dmr.carriers[0].chan.slots.iter().find_map(|s| s.color_code));
                Signal { frames: dmr_syncs as u32, modulation: "4FSK", dmr: Some(DmrFound { variant: p.dmr.variant, color_code: cc }), ..base }
            }
            Kind::Edacs => {
                let e = &p.edacs;
                let mut identity = Identity::default();
                identity.set_opt(IdField::Site, e.parser.site);
                Signal { freq_hz: base.freq_hz + e.rx.offset_hz() as f64, frames: (e.framer.good + e.framer.bad) as u32, good: e.framer.good as u32, bad: e.framer.bad as u32, modulation: "2FSK", identity, ..base }
            }
            Kind::Tetra => {
                let t = tetra.unwrap();
                let (good, bad) = t.cell.counts.blocks();
                let found = TetraFound { main_hz: t.cell.sysinfo().and_then(|s| s.main_hz()) };
                Signal { freq_hz: base.freq_hz + t.offset_hz().unwrap_or(0.0) as f64, frames: (good + bad) as u32, good: good as u32, bad: bad as u32, modulation: crate::tetra::MODULATION, identity: t.cell.site_identity(), tetra: Some(found), ..base }
            }
            // The midpoint of the two tones.
            Kind::SmartNet => Signal {
                freq_hz: base.freq_hz + p.sn.rx.offset_hz() as f64,
                frames: p.sn.framer.good as u32,
                good: p.sn.framer.good as u32,
                bad: p.sn.framer.bad as u32,
                modulation: "2FSK",
                ..base
            },
            _ => {
                // A decoding signal's own carrier beats the spectrum's centroid.
                let fine = if kind == Kind::Other { 0.0 } else { p.est.hz(chz.output_rate()).filter(|r| r.abs() < 3000.0).unwrap_or(0.0) };
                Signal {
                    freq_hz: base.freq_hz + fine,
                    frames: p.dec.frames,
                    good: p.dec.good as u32,
                    bad: p.dec.bad as u32,
                    modulation: p.bank.modulation(),
                    identity: p.dec.id.clone(),
                    ..base
                }
            }
        }
    }
}

/// Carrier offset from the mean phase step Σ x[n]·x*[n−1] — unbiased for
/// P25's symmetric symbol sets (C4FM deviations, π/4-DQPSK steps).
#[derive(Clone, Copy, Default)]
pub(crate) struct FreqEst {
    re: f64,
    im: f64,
    last: Complex32,
    pub(crate) n: u64,
}

impl FreqEst {
    pub(crate) fn push(&mut self, iq: &[Complex32]) {
        for &x in iq {
            let d = x * self.last.conj();
            self.re += d.re as f64;
            self.im += d.im as f64;
            self.last = x;
        }
        self.n += iq.len() as u64;
    }
    pub(crate) fn hz(&self, rate: f64) -> Option<f64> {
        (self.n > 0 && (self.re != 0.0 || self.im != 0.0)).then(|| self.im.atan2(self.re) * rate / (2.0 * PI))
    }
}

/// Frames → counts, NAC, identity and messages; shared by the
/// identifier and the survey's monitor.
#[derive(Default)]
pub(crate) struct Decode {
    pub(crate) parser: P25Parser,
    nac_votes: BTreeMap<u16, u32>,
    frames: u32,
    voice: u32,
    pub(crate) good: u64,
    pub(crate) bad: u64,
    /// Symbols of air the decoded blocks account for.
    pub(crate) air: u64,
    pub(crate) id: Identity,
}

impl Decode {
    pub(crate) fn group(&mut self, g: &Group, t: f64, out: &mut Vec<Message>) {
        let f = best_frame(g);
        self.frames += 1;
        *self.nac_votes.entry(f.nid.nac).or_default() += 1;
        self.id.set_opt(IdField::Nac, self.nac_votes.iter().max_by_key(|&(_, &c)| c).map(|(&n, _)| n as u32));
        if f.nid.duid == LDU1 || f.nid.duid == LDU2 {
            self.voice += 1;
        }
        let cf = control_frame(g, f.nid.duid);
        self.bad += cf.lost as u64;
        self.air += cf.air;
        for o in &cf.osps {
            self.good += 1;
            for m in self.parser.parse(o, f.nid.nac, t) {
                match m.kind {
                    MessageType::SysId => {
                        self.id.set(IdField::SysId, m.sys_id);
                        self.id.set(IdField::Rfss, m.rfss);
                        self.id.set(IdField::Site, m.site);
                    }
                    MessageType::Status => {
                        self.id.set(IdField::Wacn, m.wacn);
                        self.id.set(IdField::SysId, m.sys_id);
                    }
                    _ => {}
                }
                out.push(m);
            }
        }
    }
}

/// An EDACS control channel receiver: 9600 baud 2FSK, the framer, and the
/// parser for the site ID it broadcasts.
struct EdacsRx {
    rx: sn::Fsk2,
    framer: crate::edacs::framer::Framer,
    parser: crate::edacs::Parser,
    bits: Vec<sn::Bit>,
}

impl EdacsRx {
    fn new(rate: f64) -> Self {
        let cfg = crate::edacs::EdacsConfig { lcns: Default::default(), esk: false };
        EdacsRx { rx: crate::edacs::receiver(rate), framer: Default::default(), parser: crate::edacs::Parser::new(cfg), bits: Vec::new() }
    }

    fn push(&mut self, iq: &[Complex32], rate: f64) {
        self.bits.clear();
        self.rx.push(iq, &mut self.bits);
        let mut out = Vec::new();
        for b in &self.bits {
            // (The receiver counts its samples from the first.)
            if let Some(f) = self.framer.push(b.soft, b.sample / rate) {
                out.clear();
                self.parser.frame(f.msgs[0], f.msgs[1], f.t, &mut out);
            }
        }
    }
}

/// An NXDN receiver and framer at one rate: frames with a valid LICH, CRC-valid CACs, the RAN and the site.
struct NxdnRx {
    rate: crate::nxdn::Rate,
    rx: crate::dsp::c4fm::C4fm,
    framer: crate::nxdn::frame::Framer,
    syms: Vec<crate::dsp::Symbol>,
    frames: Vec<crate::nxdn::frame::Frame>,
    lich: u32,
    cac: u32,
    ran: BTreeMap<u8, u32>,
    location: Option<(u32, u32)>,
}

impl NxdnRx {
    fn new(rate: crate::nxdn::Rate, fs: f64) -> Self {
        let mut o = crate::dsp::c4fm::C4fmOptions::nxdn(rate.baud());
        o.msd = None;
        NxdnRx {
            rate,
            rx: crate::dsp::c4fm::C4fm::with_options(fs, o),
            framer: crate::nxdn::frame::Framer::new(),
            syms: Vec::new(),
            frames: Vec::new(),
            lich: 0,
            cac: 0,
            ran: BTreeMap::new(),
            location: None,
        }
    }

    fn push(&mut self, iq: &[Complex32]) {
        use crate::dsp::Receiver;
        use crate::nxdn::channel;
        use crate::nxdn::layer3::{Context, Message as L3};
        self.syms.clear();
        self.rx.push(iq, &mut self.syms);
        self.frames.clear();
        for s in &self.syms {
            self.framer.push(s, &mut self.frames);
        }
        for f in &self.frames {
            let Some((l, _)) = f.lich() else { continue };
            self.lich += 1;
            if l.is_cac() {
                let Some((sr, o, _)) = channel::cac(f) else { continue };
                self.cac += 1;
                *self.ran.entry(sr.ran).or_default() += 1;
                let mut msgs = vec![L3::parse(&o, Context::Control, false)];
                if sr.structure & 1 != 0 {
                    msgs.push(L3::parse(&o[9..], Context::Control, false));
                }
                for m in msgs {
                    if let L3::SiteInfo { location, .. } | L3::SrvInfo { location, .. } = m {
                        self.location = Some((location.system(), location.site()));
                    }
                }
            } else if let Some(s) = channel::sacch(f) {
                *self.ran.entry(s.sr.ran).or_default() += 1;
            }
        }
    }

    fn found(&self) -> NxdnFound {
        NxdnFound { rate: self.rate, ran: self.ran.iter().max_by_key(|&(_, n)| n).map(|(&r, _)| r), location: self.location }
    }
}

/// A SmartNet receiver and framer (the identifier's and the survey's monitor's).
pub(crate) struct SnRx {
    pub(crate) rx: sn::Fsk2,
    pub(crate) framer: sn::Framer,
    bits: Vec<sn::Bit>,
    out: Vec<Word>,
}

impl SnRx {
    pub(crate) fn new(rate: f64) -> Self {
        SnRx { rx: sn::Fsk2::new(rate), framer: sn::Framer::new(), bits: Vec::new(), out: Vec::new() }
    }

    /// Decode `iq`; each framer output with its channel-sample instant.
    pub(crate) fn push(&mut self, iq: &[Complex32], mut each: impl FnMut(Word, f64)) {
        self.bits.clear();
        self.rx.push(iq, &mut self.bits);
        for b in &self.bits {
            self.out.clear();
            self.framer.push(b.soft, &mut self.out);
            for &o in &self.out {
                each(o, b.sample);
            }
        }
    }
}

const BANK: BankConfig = BankConfig {
    cqpsk: true,
    cqpsk_eq: false,
    c4fm: true,
    eq_taps: 0,
    eq_mu: 0.02,
    framer: crate::p25::frame::FramerOptions { flywheel: true, flywheel_errs: 12, nid_recover: true, nid_max_errs: 11 },
    soft: true,
    // (A signal is listened to only briefly: it tells the modulation by which kind decodes.)
    detect: false,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_nxdn_control_channel_is_recognised() {
        use crate::nxdn::channel::Sr;
        use crate::nxdn::layer3::build as l3;
        use crate::nxdn::synth::{cac_frame, dibits, modulate};
        use crate::nxdn::Rate;
        let fs = 37_500.0;
        let site = l3::site_info(0x2a << 12 | 0x07, 0x0200, 0, 0, [1, 0]);
        let idle = l3::idle();
        let frames: Vec<_> = (0..12).map(|k| cac_frame(Sr { structure: 2, ran: 7 }, if k % 3 == 0 { &site } else { &idle })).collect();
        let mut d: Vec<u8> = (0..400u32).map(|i| (i.wrapping_mul(2654435761) >> 30) as u8).collect();
        d.extend(dibits(&frames));
        d.extend((0..800u32).map(|i| (i.wrapping_mul(2246822519) >> 30) as u8));
        let mut ph = 0.0;
        let iq = modulate(&d, None, Rate::N48, fs, 0.0, 1.0, &mut ph);
        let mut receivers = [NxdnRx::new(Rate::N48, fs), NxdnRx::new(Rate::N96, fs)];
        for r in receivers.iter_mut() {
            r.push(&iq);
        }
        let best = receivers.iter().max_by_key(|n| (n.cac, n.lich)).unwrap();
        assert!(best.cac >= 10, "{} CACs", best.cac);
        assert_eq!(best.found(), NxdnFound { rate: Rate::N48, ran: Some(7), location: Some((0x2a, 0x07)) });
        assert_eq!(receivers[1].cac, 0);
    }
}
