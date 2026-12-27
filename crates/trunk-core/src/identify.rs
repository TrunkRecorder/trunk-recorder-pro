//! What a signal is, from the air alone: a channel's receiver of every kind of system run on it at
//! once ([`Identifier`]), and what they make of it ([`Signal`]): its kind, how well it decoded, and
//! what it says of itself (NAC, system and site, colour code, RAN).
//!
//! It works on any [`Channelizer`], so whoever has a carrier to put a name to asks here: the survey
//! ([`crate::survey`]), of each carrier its scan finds, and the recorder as it records
//! ([`crate::finder`]), of each transmission on a channel it knows nothing of.

use std::collections::BTreeMap;
use std::f64::consts::PI;

use num_complex::Complex32;
use trunk_recorder_plugin::SystemKind;

use crate::dsp::am::{self, Am};
use crate::dsp::content;
use crate::dsp::floor::NoiseFloor;
use crate::dsp::fm::{ChannelFilter, Nbfm, AUDIO_RATE};
use crate::dsp::inband::subaudible::{Tone, ToneDetector};
use crate::dsp::{AnalogTuning, Channelizer, HeadId};
use crate::p25::diversity::{best_frame, control_frame, Bank, BankConfig, Group};
use crate::p25::frame::{LDU1, LDU2};
use crate::smartnet::{self as sn, Word};
use crate::trunk::identity::{IdField, Identity};
use crate::trunk::{Message, MessageType, P25Parser};

/// One-sided channel filter cutoff of the receivers' head, Hz (TETRA's has its own).
pub(crate) const CUTOFF_HZ: f64 = 7000.0;
/// A signal this wide may be TETRA's (24 kHz occupied; P25's and DMR's are under 13).
const TETRA_MIN_WIDTH_HZ: f64 = 15_000.0;

/// Two carriers heard this close together, Hz, are one signal: under the narrowest raster's step, over what a
/// radio not yet corrected is off by. The one rule for it, here and in the interface (`signals.gen.ts`).
pub const SAME_SIGNAL_HZ: f64 = 6_000.0;

/// Whether carriers at `a` and `b`, Hz, are one signal ([`SAME_SIGNAL_HZ`]).
pub fn same_signal(a: f64, b: f64) -> bool {
    (a - b).abs() < SAME_SIGNAL_HZ
}

/// What kind of signal it is, the less telling first ([`Hearing`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// A continuous signal that isn't P25 (another trunking type, data, …).
    Other,
    /// Analog FM voice ([`Signal::tone`]: its CTCSS tone or DCS code).
    Fm,
    /// AM voice, on the air band.
    Am,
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
    pub const ALL: [Kind; 12] = [Kind::Other, Kind::Fm, Kind::Am, Kind::Dmr, Kind::Nxdn, Kind::P25, Kind::DmrControl, Kind::NxdnControl, Kind::Edacs, Kind::SmartNet, Kind::Tetra, Kind::Control];

    /// The kind of system a signal of this kind is of, and whether it is a site's control channel (else a
    /// channel with voice or data only, or a conventional one); None: not known.
    pub fn system(self) -> Option<(SystemKind, bool)> {
        Some(match self {
            Kind::Other => return None,
            Kind::Fm | Kind::Am => (SystemKind::Conventional, false),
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

    /// Whether it is a trunked site's control channel.
    pub fn control(self) -> bool {
        self.system().is_some_and(|(_, control)| control)
    }

    /// Whether the survey's monitor can listen to one ([`crate::survey::Survey::listen`]): a control channel
    /// that tells of its system, P25's or SmartNet's.
    pub fn monitored(self) -> bool {
        matches!(self, Kind::Control | Kind::SmartNet)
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
            Kind::Fm => "FM voice",
            Kind::Am => "AM voice",
            Kind::Other => "Other",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Other => "other",
            Kind::Fm => "fm",
            Kind::Am => "am",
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
    /// FM: the CTCSS tone or DCS code it was sent with.
    pub tone: Option<Tone>,
}

impl Signal {
    /// One at `freq_hz` that nothing is known of.
    pub fn unknown(freq_hz: f64) -> Signal {
        Signal { freq_hz, kind: Kind::Other, frames: 0, good: 0, bad: 0, modulation: "", identity: Identity::default(), dmr: None, nxdn: None, tetra: None, tone: None }
    }

    /// This hearing of it, `snr_db` over the noise, to set beside another.
    pub fn hearing(&self, snr_db: f64) -> Hearing {
        Hearing { kind: self.kind, good: self.good, bad: self.bad, snr_db }
    }
}

/// One hearing of a signal, to set beside another of the same one: what was made of it, and how well it was read.
#[derive(Clone, Copy, Debug)]
pub struct Hearing {
    pub kind: Kind,
    pub good: u32,
    pub bad: u32,
    pub snr_db: f64,
}

impl Hearing {
    /// How well it was read: dB over the noise, and up to 10 more for the share of its messages that decoded.
    pub fn score(&self) -> f64 {
        self.snr_db + 10.0 * self.good as f64 / (self.good + self.bad).max(1) as f64
    }

    /// Of two hearings in one scan, whether this one stands: the more telling kind, then the better read.
    pub fn better(&self, than: &Hearing) -> bool {
        (self.kind, self.score()) > (than.kind, than.score())
    }

    /// Whether another kind of system is there than when `old` was heard, however telling that was.
    fn another(&self, old: &Hearing) -> bool {
        let of = |k: Kind| k.system().map(|s| s.0);
        self.kind != Kind::Other && of(self.kind) != of(old.kind)
    }

    /// Heard later than `old`, whether it stands in its place: another kind of system is there now, or `old`
    /// isn't the [better](Hearing::better).
    pub fn replaces(&self, old: &Hearing) -> bool {
        self.another(old) || !old.better(self)
    }

    /// Heard later than `old`, whether it says what `old` didn't: another kind of system, or a more telling
    /// kind of the same one.
    pub fn is_news(&self, old: &Hearing) -> bool {
        self.another(old) || self.kind > old.kind
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NxdnFound {
    pub rate: crate::nxdn::Rate,
    pub ran: Option<u8>,
    /// SITE_INFO / SRV_INFO: (system code, site code).
    pub location: Option<(u32, u32)>,
}

impl NxdnFound {
    /// Its system and site, as a site is told by them.
    fn identity(&self) -> Identity {
        let mut id = Identity::default();
        id.set_opt(IdField::SysId, self.location.map(|l| l.0));
        id.set_opt(IdField::Site, self.location.map(|l| l.1));
        id
    }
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
    /// FM voice (AM on the air band).
    pub analog: bool,
}

impl Receivers {
    pub const ALL: Receivers = Receivers { p25: true, smartnet: true, edacs: true, dmr: true, nxdn: true, tetra: true, analog: true };

    /// Just the receivers of a kind of system; every one for a kind there is none for (LTR,
    /// conventional), to show what else is there.
    pub fn of(kind: SystemKind) -> Receivers {
        if kind == SystemKind::Conventional || !Kind::ALL.iter().any(|k| k.system().is_some_and(|(s, _)| s == kind)) {
            return Receivers::ALL;
        }
        let on = |k: SystemKind| k == kind;
        Receivers { p25: on(SystemKind::P25), smartnet: on(SystemKind::Smartnet), edacs: on(SystemKind::Edacs), dmr: on(SystemKind::Dmr), nxdn: on(SystemKind::Nxdn), tetra: on(SystemKind::Tetra), analog: false }
    }

    /// Just the receiver a signal of `kind` was made out by (one not known: every one), to hear
    /// what else it says.
    pub fn again(kind: Kind) -> Receivers {
        match kind.system() {
            None => Receivers::ALL,
            Some((SystemKind::Conventional, _)) => Receivers { p25: false, smartnet: false, edacs: false, dmr: false, nxdn: false, tetra: false, analog: true },
            Some((s, _)) => Receivers::of(s),
        }
    }
}

/// Every receiver a signal may be for, on one carrier.
pub struct Identifier {
    /// Where the carrier is, in the radio's frame, Hz.
    freq_hz: f64,
    head: HeadId,
    /// Its samples a second.
    rate: f64,
    runs: Receivers,
    bank: Bank,
    est: FreqEst,
    dec: Decode,
    sn: SnRx,
    sn_id: SnIdentity,
    edacs: EdacsRx,
    /// The DMR side: one carrier's site decoder (what trunking it is, if any).
    dmr: crate::dmr::Site,
    /// The NXDN side: a receiver per rate.
    nxdn: [NxdnRx; 2],
    /// The TETRA side, on a wide head of its own.
    tetra: Option<(HeadId, crate::tetra::cell::Carrier)>,
    analog: Option<AnalogRx>,
    groups: Vec<Group>,
    msgs: Vec<Message>,
}

impl Identifier {
    /// On the carrier `offset_hz` from `center_hz`, `chz`'s centre: a head on it, and the receivers `runs`
    /// (TETRA's where the carrier, `width_hz` wide, may be it, or its width isn't known). They hear
    /// `preroll_s` of what went before first, as much of it as `chz` keeps.
    pub fn new(chz: &mut Channelizer, center_hz: f64, offset_hz: f64, width_hz: Option<f64>, runs: Receivers, preroll_s: f64) -> Self {
        let rate = chz.output_rate();
        let freq_hz = center_hz + offset_hz;
        let (head, pre, _) = chz.add_head(offset_hz, CUTOFF_HZ, preroll_s);
        let tetra = (runs.tetra && width_hz.is_none_or(|w| w >= TETRA_MIN_WIDTH_HZ)).then(|| {
            let w = crate::tetra::WIDTH;
            let (head, pre, _) = chz.add_wide_head(offset_hz, w.cutoff_hz, preroll_s, w.min_rate);
            let mut rx = crate::tetra::cell::Carrier::new(chz.rate_for(w.min_rate));
            rx.push(&pre, &mut Vec::new());
            (head, rx)
        });
        let mut id = Identifier {
            freq_hz,
            head,
            rate,
            runs,
            bank: Bank::new(rate, BANK),
            est: FreqEst::default(),
            dec: Decode::default(),
            sn: SnRx::new(rate),
            sn_id: SnIdentity::default(),
            edacs: EdacsRx::new(rate),
            dmr: crate::dmr::Site::new(&[freq_hz], rate, Default::default()),
            nxdn: [NxdnRx::new(crate::nxdn::Rate::N48, rate), NxdnRx::new(crate::nxdn::Rate::N96, rate)],
            tetra,
            analog: runs.analog.then(|| AnalogRx::new(chz, freq_hz, offset_hz)),
            groups: Vec::new(),
            msgs: Vec::new(),
        };
        id.take(&pre, false);
        id
    }

    /// Its heads, to be taken off the channelizer when it is done with.
    pub fn heads(&self) -> impl Iterator<Item = HeadId> {
        [Some(self.head), self.tetra.as_ref().map(|t| t.0)].into_iter().flatten()
    }

    /// The block `chz` just ran, through the receivers (`last`: no more is coming, so the P25
    /// receivers give up what they hold).
    pub fn feed(&mut self, chz: &Channelizer, last: bool) {
        if let Some((head, rx)) = &mut self.tetra {
            rx.push(chz.output(*head).unwrap_or(&[]), &mut Vec::new());
        }
        self.take(chz.output(self.head).unwrap_or(&[]), last);
    }

    /// No more is coming: the P25 receivers give up what they hold.
    pub fn finish(&mut self) {
        self.take(&[], true);
    }

    /// `iq` of its head's.
    fn take(&mut self, iq: &[Complex32], last: bool) {
        let (r, rate) = (self.runs, self.rate);
        if r.p25 || r.smartnet || r.analog {
            self.est.push(iq);
        }
        if r.smartnet {
            let id = &mut self.sn_id;
            self.sn.push(iq, |w, sample| match w {
                Word::Osw(o, bit) => _ = id.osw(o, bit, sample / rate),
                Word::Bad(_) => id.bad(sample / rate),
            });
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
        if let Some(a) = &mut self.analog {
            a.push(iq);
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

    /// What the receivers made of it so far.
    pub fn signal(&self) -> Signal {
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
            // (Last: a digital signal, too weak to frame, isn't voice either.)
            p.analog.as_ref().and_then(AnalogRx::kind).unwrap_or(Kind::Other)
        };
        let base = Signal { kind, ..Signal::unknown(p.freq_hz) };
        match kind {
            Kind::Nxdn | Kind::NxdnControl => Signal {
                frames: nx.lich,
                good: nx.cac,
                modulation: if nx.rate == crate::nxdn::Rate::N48 { "NXDN48" } else { "NXDN96" },
                nxdn: Some(nx.found()),
                identity: nx.found().identity(),
                ..base
            },
            Kind::Dmr | Kind::DmrControl => {
                let cc = p.dmr.color_code.or(p.dmr.carriers[0].chan.slots.iter().find_map(|s| s.color_code));
                Signal { frames: dmr_syncs as u32, modulation: "4FSK", dmr: Some(DmrFound { variant: p.dmr.variant, color_code: cc }), ..base }
            }
            Kind::Edacs => {
                let e = &p.edacs;
                let mut identity = Identity::default();
                // (Read as Standard: an Extended Addressing site's ID comes out wrong.)
                identity.set_opt(IdField::Site, e.parser.site.filter(|_| !e.parser.looks_extended()));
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
                identity: p.sn_id.identity(),
                ..base
            },
            _ => {
                // A decoding signal's own carrier beats the spectrum's centroid.
                let fine = if kind == Kind::Other { 0.0 } else { p.est.hz(p.rate).filter(|r| r.abs() < 3000.0).unwrap_or(0.0) };
                Signal {
                    freq_hz: base.freq_hz + fine,
                    frames: p.dec.frames,
                    good: p.dec.good as u32,
                    bad: p.dec.bad as u32,
                    modulation: if matches!(kind, Kind::Fm | Kind::Am) { "" } else { p.bank.modulation() },
                    identity: p.dec.id.clone(),
                    tone: p.analog.as_ref().filter(|_| kind == Kind::Fm).and_then(|a| a.tone()),
                    ..base
                }
            }
        }
    }
}

/// Audio this long, s, before it says whether it is speech.
const SPEECH_S: f64 = 1.0;
/// The analog squelch, dB over the noise.
const ANALOG_OPEN_DB: f64 = 8.0;

/// The analog receiver: FM, or AM on the air band, and whether what comes out is speech.
struct AnalogRx {
    demod: Demod,
    open_power: f32,
    audio: Vec<f32>,
}

enum Demod {
    /// With its CTCSS / DCS reader, and the audio that takes.
    Fm(Box<Nbfm>, Box<ToneDetector>, Vec<f32>),
    Am(Box<Am>),
}

impl AnalogRx {
    /// `offset_hz` from the centre of `chz`, whose latest block says what the noise is.
    fn new(chz: &Channelizer, freq_hz: f64, offset_hz: f64) -> Self {
        let rate = chz.output_rate();
        let mut floor = NoiseFloor::new(false, chz.fs());
        floor.take(chz);
        let demod = if am::airband(freq_hz) {
            Demod::Am(Box::new(Am::new(rate, &AnalogTuning::am(freq_hz), &[])))
        } else {
            Demod::Fm(Box::new(Nbfm::new(rate)), Default::default(), Vec::new())
        };
        AnalogRx { demod, open_power: chz.threshold(floor.under(offset_hz, None, None), ChannelFilter::noise_bandwidth(), ANALOG_OPEN_DB), audio: Vec::new() }
    }

    fn push(&mut self, iq: &[Complex32]) {
        match &mut self.demod {
            Demod::Fm(rx, tones, low) => {
                low.clear();
                rx.push_low(iq, self.open_power, &mut self.audio, Some(low));
                tones.push(low);
            }
            Demod::Am(rx) => {
                rx.push(iq, self.open_power, &mut self.audio);
            }
        }
    }

    fn tone(&self) -> Option<Tone> {
        match &self.demod {
            Demod::Fm(_, tones, _) => tones.heard().map(|h| h.tone),
            Demod::Am(_) => None,
        }
    }

    /// FM or AM, once it is known to be voice.
    fn kind(&self) -> Option<Kind> {
        // (A tone or code alone isn't enough: data heard as FM reads as one now and then.)
        (self.audio.len() as f64 >= SPEECH_S * AUDIO_RATE && content::speech(&self.audio)).then_some(match self.demod {
            Demod::Fm(..) => Kind::Fm,
            Demod::Am(_) => Kind::Am,
        })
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
        let cfg = crate::edacs::EdacsConfig::default();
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

/// What a SmartNet control channel says it is of, its band plan not known (the identifier's and the survey's monitor's).
pub(crate) struct SnIdentity {
    parser: sn::Parser,
    /// System IDs: the OSW right before a "this control channel" broadcast.
    votes: BTreeMap<u16, u32>,
    /// The last OSW, and the bit it ended on.
    prev: Option<(sn::Osw, u64)>,
    msgs: Vec<Message>,
}

impl Default for SnIdentity {
    fn default() -> Self {
        SnIdentity { parser: sn::Parser::new(sn::Bandplan::Raw), votes: BTreeMap::new(), prev: None, msgs: Vec::new() }
    }
}

impl SnIdentity {
    /// The next OSW, ending on `bit`: what the parser makes of it, channel numbers for frequencies.
    pub(crate) fn osw(&mut self, o: sn::Osw, bit: u64, t: f64) -> &[Message] {
        if o.this_channel().is_some() {
            // (With one lost between them, the last heard is any other OSW: its address is no System ID.)
            if let Some((p, _)) = self.prev.filter(|(p, at)| p.grp && bit.abs_diff(at + sn::FRAME_BITS as u64) <= 2) {
                *self.votes.entry(p.addr).or_default() += 1;
            }
        }
        self.prev = Some((o, bit));
        self.msgs.clear();
        self.parser.osw(o, t, &mut self.msgs);
        &self.msgs
    }

    /// One that didn't decode.
    pub(crate) fn bad(&mut self, t: f64) {
        self.msgs.clear();
        self.parser.bad(t, &mut self.msgs);
    }

    /// The System ID and, where it's said, the site.
    pub(crate) fn identity(&self) -> Identity {
        let voted = self.votes.iter().max_by_key(|&(_, &n)| n).map(|(&v, _)| v as u32);
        let mut id = Identity::default();
        id.set_opt(IdField::SysId, voted.or(self.parser.sys_id));
        id.set_opt(IdField::Site, self.parser.site);
        id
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

    /// Every pair of kinds: what is news stands, and nothing stands in one order of a scan's hops and not the other.
    #[test]
    fn a_hearing_is_weighed_the_same_way_everywhere() {
        let at = |kind, snr_db| Hearing { kind, good: 9, bad: 1, snr_db };
        for a in Kind::ALL {
            for b in Kind::ALL {
                let (new, old) = (at(a, 10.0), at(b, 30.0));
                assert!(!new.is_news(&old) || new.replaces(&old), "{a:?} after {b:?}");
                assert_eq!(new.is_news(&old), a != b && new.replaces(&old), "{a:?} after {b:?}: another kind that stands is news");
                assert_ne!(new.better(&old), old.better(&new), "{a:?}, {b:?}");
            }
        }
        // Another system's there now, though what was there told more; a control channel's voice frames say less of it.
        assert!(at(Kind::Fm, 9.0).is_news(&at(Kind::P25, 40.0)) && !at(Kind::P25, 40.0).is_news(&at(Kind::Control, 9.0)));
        assert!(!at(Kind::Other, 40.0).replaces(&at(Kind::Fm, 9.0)));
        // As telling: the better read, by its level and its messages.
        assert!(at(Kind::P25, 20.0).better(&at(Kind::P25, 10.0)));
        assert!(!Hearing { bad: 90, ..at(Kind::P25, 12.0) }.replaces(&at(Kind::P25, 10.0)));
    }

    /// A SmartNet site's System ID is the OSW right before its "this control channel": with one lost between, none.
    #[test]
    fn a_smartnet_system_id_is_the_osw_right_before() {
        let osw = |addr, cmd| sn::Osw { addr, grp: true, cmd };
        let heard = |words: &[(sn::Osw, u64)]| {
            let mut id = SnIdentity::default();
            for &(o, at) in words {
                id.osw(o, at * sn::FRAME_BITS as u64, at as f64 * 0.0233);
            }
            id.identity().sys_id()
        };
        let (sys, this, other) = (osw(0x8209, 0x320), osw(0x2800 | 0x126, 0x30b), osw(0x4b40, 0x1a3));
        assert_eq!(heard(&[(other, 1), (sys, 2), (this, 3)]), Some(0x8209));
        assert_eq!(heard(&[(other, 1), (this, 3)]), None, "its System ID's OSW was lost");
    }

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
        assert_eq!((best.found().identity().sys_id(), best.found().identity().site()), (Some(0x2a), Some(0x07)));
        assert_eq!(receivers[1].cac, 0);
    }
}
