//! Control channels: one implementation per trunking protocol behind
//! [`ControlChannel`], so a trunked system ([`super::engine`]'s `Trunk`)
//! does what every protocol shares — hunting, the site lock, AutoTune, its
//! clock, feeding the call manager — and a new protocol is a module of its
//! own plus a line in [`build`].
//!
//! Every protocol ends in [`Message`]s (grants, updates, identity, patches…),
//! the one vocabulary the call manager speaks.
//!
//! ```text
//! P25:      receiver bank → framer → TSBKs (and MBTs) → Osp → P25Parser → Message
//! SmartNet: 2FSK → OSW framer → Parser → Message
//! DMR:      every carrier of the site: 4FSK → bursts → CSBK / link control → Message
//! NXDN:     every carrier of the site: 4FSK → frames → CAC / VCALL / SCCH → Message
//! EDACS:    9600 baud 2FSK → framer (3× vote, BCH) → Parser → Message
//! LTR:      every repeater of the site: FM → 300 baud status words → Message
//! TETRA:    π/4-DQPSK → bursts → MAC, call control → Site → Message
//! ```

use std::collections::BTreeMap;

use num_complex::Complex32;

use super::engine::{NoteLevel, SmartnetConfig, SiteConfig};
use super::identity::{site_fields, IdField, Identity};
use super::message::{ChannelEntry, Message, MessageType, P25Parser};
use super::patches;
use super::calls::Voice;
use super::voice::VoiceParams;
use crate::dmr;
use crate::dsp::{AnalogTuning, ChannelWidth};
use crate::edacs;
use trunk_recorder_plugin::SystemKind;
use crate::ltr;
use crate::metrics::{Instrumented, Sink};
use crate::nxdn;
use crate::p25::diversity::{best_frame, control_frame, Bank, BankConfig, Group, Kind};
use crate::smartnet;
use crate::tetra;

/// One-sided channel filter cutoff of a P25 control channel, Hz. 6 kHz, under its voice channels' 7: a
/// strong carrier on the next 12.5 kHz channel starts 7.5 kHz out, and Phase 1 (C4FM or CQPSK, 4.8 ksym/s)
/// needs under 6. Measured on a weak control channel beside one 22–28 dB stronger, 6 kHz decoded more at
/// every tuning error up to 3 kHz either way than 7 (#355).
pub const P25_CUTOFF_HZ: f64 = 6000.0;

/// A trunked system's protocol, and what it needs to be set up. (Voice
/// isn't part of it: each grant says what its call carries.)
#[derive(Clone, Debug, Default)]
pub enum Protocol {
    #[default]
    P25,
    SmartNet(SmartnetConfig),
    /// Every control channel (and [`dmr::DmrConfig::channels`]) is watched.
    Dmr(dmr::DmrConfig),
    /// Every control channel (and [`nxdn::trunking::NxdnConfig::channels`]) is watched.
    Nxdn(nxdn::trunking::NxdnConfig),
    /// EDACS Standard, Networked or Extended Addressing: the site's channel list.
    Edacs(edacs::EdacsConfig),
    /// LTR Standard, LTR-Net or Passport: every repeater (and [`ltr::LtrConfig::lcn_table`]'s) is watched.
    Ltr(ltr::LtrConfig),
    /// TETRA trunked mode.
    Tetra,
}

impl Protocol {
    /// Its kind, as plugins and the call JSON's `system_type` (its name) have it (a conventional
    /// system's is [`SystemKind::Conventional`]).
    pub fn kind(&self) -> SystemKind {
        match self {
            Protocol::P25 => SystemKind::P25,
            Protocol::SmartNet(_) => SystemKind::Smartnet,
            Protocol::Dmr(_) => SystemKind::Dmr,
            Protocol::Nxdn(_) => SystemKind::Nxdn,
            Protocol::Edacs(_) => SystemKind::Edacs,
            Protocol::Ltr(_) => SystemKind::Ltr,
            Protocol::Tetra => SystemKind::Tetra,
        }
    }

    /// Its grants number talkgroups as its voice channels do (P25): a voice
    /// channel naming another than its grant's was given away
    /// ([`super::voice::reassigned`]). A SmartNet system's P25 voice names
    /// its own numbers.
    pub fn voice_names_grants(&self) -> bool {
        matches!(self, Protocol::P25)
    }
}

/// What a system's protocol has to show beyond what every system shows.
#[derive(Clone, Debug, Default)]
pub enum ProtocolStatus {
    #[default]
    P25,
    SmartNet,
    /// The site's kind, colour code, rest channel, channel table and carriers.
    Dmr(dmr::SiteStatus),
    /// Type-C / Type-D, the site's location and RAN, channel table and carriers.
    Nxdn(nxdn::trunking::SiteStatus),
    Edacs,
    /// Which LTR it is, its site, LCN table and repeaters.
    Ltr(ltr::SiteStatus),
    Tetra,
}

impl ProtocolStatus {
    /// The site's channel numbers' frequencies, the config's and those learned from the air (none: its grants say the
    /// frequency, or a band plan does).
    pub fn channels(&self) -> &[ChannelEntry] {
        match self {
            ProtocolStatus::Dmr(d) => &d.channels,
            ProtocolStatus::Nxdn(n) => &n.channels,
            ProtocolStatus::Ltr(l) => &l.channels,
            ProtocolStatus::P25 | ProtocolStatus::SmartNet | ProtocolStatus::Edacs | ProtocolStatus::Tetra => &[],
        }
    }
}

/// Which carriers a system listens to.
#[derive(Clone, Debug, PartialEq)]
pub enum CarrierPlan {
    /// One control channel at a time, hunted through the system's list
    /// when it stops decoding (P25, SmartNet).
    Hunt { width: ChannelWidth },
    /// Every one of these carriers at once (a DMR site: Capacity Plus's rest
    /// channel moves), and what to say when it starts.
    Watch { carriers: Vec<f64>, width: ChannelWidth, note: String },
}

/// What a control channel decoded, in the order it decoded it: a step the
/// system checks against its site lock before following.
#[derive(Clone, Debug)]
pub struct Step {
    /// Something decoded cleanly (it shows the control channel is alive):
    /// [`Step::new`], the one rule every protocol's steps go by.
    pub good: bool,
    pub msgs: Vec<Message>,
    /// What the site has said about itself, as of these messages.
    pub identity: Identity,
    /// Calls the air showed going on, by channel and slot, and when (air s), that no message here
    /// names (TETRA: a PDU naming the call by its identifier alone, its slot's usage marker on the
    /// main carrier): each call there is heard of ([`super::calls::CallManager::heard_of`]), and
    /// nothing is told.
    pub heard: Vec<(u64, Voice, f64)>,
}

impl Step {
    /// What a block of the control channel came to: `msgs`, and the site's
    /// `identity`. It's good — the control channel is alive — when the
    /// protocol `decoded` something cleanly in it (its good count rose: an
    /// idle block counts) or it said anything.
    pub fn new(msgs: Vec<Message>, identity: Identity, decoded: bool) -> Step {
        Step { good: decoded || !msgs.is_empty(), msgs, identity, heard: Vec::new() }
    }
}

/// A control channel is locked with something good from it this recently, s; one that falls
/// silent between calls also while it is quiet ([`ControlChannel::quiet_s`]).
pub const LOCKED_S: f64 = 2.0;

/// One trunking protocol's control channel(s): IQ in, [`Step`]s out.
pub trait ControlChannel: Send {
    /// "P25", "SmartNet", "DMR".
    fn name(&self) -> &'static str;
    fn plan(&self) -> CarrierPlan;
    /// Receive afresh at `rate` (a control channel was opened or reopened).
    fn restart(&mut self, _rate: f64) {}
    /// A different control channel: what was learned of the site may not hold.
    fn forget_site(&mut self) {}
    /// IQ of carrier `carrier` (0 for a hunted control channel), whose first
    /// sample was at air time `t0`, at `rate`.
    fn push(&mut self, carrier: usize, iq: &[Complex32], t0: f64, rate: f64, out: &mut Vec<Step>);
    /// End of input: what the receivers still hold.
    fn flush(&mut self, _out: &mut Vec<Step>) {}
    /// Blocks decoded cleanly and lost, so far.
    fn counts(&self) -> (u64, u64);
    /// What those blocks are called, plural ("TSBKs"), for summaries.
    fn blocks(&self) -> &'static str;
    /// Its symbol rate, baud, when it counts the air its blocks account for (`airSym`).
    fn symbol_rate(&self) -> Option<u32> {
        None
    }
    /// How far off the control channel comes in, Hz, when known (AutoTune,
    /// the dashboard). No default: each protocol says.
    fn offset_hz(&self) -> Option<f32>;
    /// AutoTune may reopen the control channel at the corrected frequency.
    fn reopens(&self) -> bool {
        false
    }
    /// What it can say about its site: the fields the site lock
    /// (`SiteConfig::expect`) compares. None: no site lock.
    fn identity_fields(&self) -> &'static [IdField] {
        &[]
    }
    /// What voice channels need from it, given what the site has said
    /// (P25 Phase 2: the scrambler key, once known).
    fn voice_params(&self, _identity: &Identity) -> VoiceParams {
        VoiceParams::default()
    }
    /// How it is modulated, for the dashboard ("" while unknown).
    fn modulation(&self) -> &'static str;
    /// Watching several carriers: the one carrying the control channel now. Hunting: the one the
    /// site says its control channel is on, when it says, whichever is received.
    fn control_hz(&self) -> Option<u64> {
        None
    }
    /// Log lines it has for the system.
    fn take_notes(&mut self) -> Vec<(NoteLevel, String)> {
        Vec::new()
    }
    /// How long a patch stands without being heard again, s.
    fn patch_hold_s(&self) -> f64 {
        patches::P25_HOLD_S
    }
    /// How long it may be off the air and still be locked (past [`LOCKED_S`] since its last
    /// good block), s; the one knob for a site that goes quiet. 0: it sends all the time, so
    /// its every second is air its blocks should fill. One that falls silent between calls
    /// (Capacity Plus, XPT: for ever; LTR: [`ltr::QUIET_S`]) is on the air only while its
    /// blocks come: its decode rate is judged over that ([`super::engine::SiteStatus::air_s`]),
    /// and once it has decoded, quiet isn't lost.
    fn quiet_s(&self) -> f64 {
        0.0
    }
    /// It sends a call's grant again every few seconds while the call goes on, its hang time
    /// too, maybe less often than the call timeout (DMR's Late Entry): calls are held as long as
    /// it's heard repeating ([`super::calls::CallManager::hold_repeats`]).
    fn repeats_grants(&self) -> bool {
        false
    }
    /// With [`ControlChannel::repeats_grants`]: how often its standard or its sites repeat a grant,
    /// s, which calls are held by until the site's own is heard ([`super::calls::CallManager::held_s`]).
    /// None: the call timeout until then.
    fn repeat_s(&self) -> Option<f64> {
        None
    }
    /// How its analog calls are demodulated.
    fn analog(&self) -> AnalogTuning {
        AnalogTuning::default()
    }
    /// What it learned that's worth keeping between runs (a band plan,
    /// a channel table), as text; and loading it back.
    fn bandplan(&self) -> String {
        String::new()
    }
    fn load_bandplan(&mut self, _s: &str) {}
    /// What the dashboard shows of it beyond what every system shows.
    fn status(&self) -> ProtocolStatus;
    /// Its receivers' measurements for the dashboard's history (framing,
    /// eye opening, deviation…; see [`crate::metrics`]). Default: what every
    /// control channel knows of its carrier, its offset and eye opening (a
    /// protocol with more says those too).
    fn report(&self, sink: &mut dyn Sink) {
        if let Some(off) = self.offset_hz() {
            sink.gauge("offset", off as f64);
        }
        if let Some(sep) = self.quality().sep {
            sink.gauge("sep", sep as f64);
        }
    }
    /// How well its receiver hears the control channel (the dashboard's).
    fn quality(&self) -> super::voice::ChannelQuality;
}

/// The control channel for system `cfg`; `rate` is a channel's sample rate.
pub fn build(cfg: &SiteConfig, rate: f64) -> Box<dyn ControlChannel> {
    match &cfg.protocol {
        Protocol::P25 => Box::new(P25 {
            bank_cfg: cfg.bank,
            bank: Bank::new(rate, cfg.bank),
            parser: P25Parser::default(),
            identity: Identity::default(),
            nac_votes: BTreeMap::new(),
            good: 0,
            bad: 0,
            air: 0,
            sync_end_s: None,
            unsynced_s: 0.0,
            pushed: 0,
            sync_loss_sym: 0,
            notes: Vec::new(),
            t0: 0.0,
            rate,
        }),
        Protocol::SmartNet(sn) => Box::new(Smartnet { cfg: sn.clone(), cc: None, good: 0, bad: 0, identity: Identity::default() }),
        Protocol::Edacs(ec) => {
            let ccs: Vec<u64> = cfg.control_channels.iter().map(|&f| f.round() as u64).collect();
            let site = edacs::site::Site::new(ec.clone(), &ccs, rate);
            let note = format!("Watching {} EDACS frequencies (the control channel, and each channel to check the list)", site.carriers().len());
            Box::new(Watched { site, note })
        }
        Protocol::Tetra => Box::new(Tetra::default()),
        Protocol::Dmr(dc) => {
            let site = dmr::Site::new(&cfg.control_channels, rate, dc.clone());
            let note = format!("Watching {} DMR frequencies", site.carriers.len());
            Box::new(Watched { site, note })
        }
        Protocol::Nxdn(nc) => {
            let what = if nc.kind == nxdn::trunking::Kind::TypeD { "repeaters" } else { "frequencies" };
            let site = nxdn::trunking::Site::new(&cfg.control_channels, rate, nc.clone());
            let note = format!("Watching {} NXDN {what} ({})", site.carriers.len(), nc.kind.name());
            Box::new(Watched { site, note })
        }
        Protocol::Ltr(lc) => {
            let site = ltr::Site::new(&cfg.control_channels, rate, lc.clone());
            let note = format!("Watching {} LTR repeaters", site.carriers_hz().len());
            Box::new(Watched { site, note })
        }
    }
}

/// P25: TSBKs from a receiver bank (best of several receivers each frame).
struct P25 {
    bank_cfg: BankConfig,
    bank: Bank,
    parser: P25Parser,
    identity: Identity,
    /// (Ordered: a tie goes to the higher NAC, every run.)
    nac_votes: BTreeMap<u16, u32>,
    good: u64,
    bad: u64,
    /// Symbols of air the decoded blocks account for (see [`crate::p25::diversity::air_symbols`]).
    air: u64,
    /// Time without frame sync, between frames: a control channel sends without
    /// a pause, so a gap between one frame's end and the next's start is time no
    /// receiver framed. `sync_end_s`: where the last frame ended (None: since a
    /// restart); `unsynced_s`: the gaps closed; `pushed`: samples in since the
    /// bank started (frames' `sample` counts from there too, `t0` being the
    /// tap's start); `sync_loss_sym`: the symbols of both, as of the last push (a counter: it only grows).
    sync_end_s: Option<f64>,
    unsynced_s: f64,
    pushed: u64,
    sync_loss_sym: u64,
    notes: Vec<(NoteLevel, String)>,
    /// The last push's start time and rate (for the flush).
    t0: f64,
    rate: f64,
}

/// P25 Phase 1's symbol rate, symbols a second.
const P25_SYMBOL_RATE: f64 = 4800.0;

/// A gap between control channel frames shorter than this is the framer's
/// rounding, not lost sync, s.
const SYNC_GAP_S: f64 = 0.005;
/// A gap still open is counted less this: the frames the receivers hold
/// while they pick the best copy, not yet out, s.
const SYNC_PENDING_S: f64 = 0.5;

impl P25 {
    fn groups(&mut self, groups: &[Group], out: &mut Vec<Step>) {
        for g in groups {
            let f = best_frame(g);
            *self.nac_votes.entry(f.nid.nac).or_default() += 1;
            self.identity.set_opt(IdField::Nac, self.nac_votes.iter().max_by_key(|&(_, &c)| c).map(|(&n, _)| n as u32));
            let t = self.t0 + f.sample / self.rate;
            let cf = control_frame(g, f.nid.duid);
            self.bad += cf.lost as u64;
            self.air += cf.air;
            let end = t + cf.framed as f64 / P25_SYMBOL_RATE;
            if let Some(e) = self.sync_end_s
                && t - e > SYNC_GAP_S
            {
                self.unsynced_s += t - e;
            }
            self.sync_end_s = Some(self.sync_end_s.map_or(end, |e| e.max(end)));
            for o in &cf.osps {
                self.good += 1;
                let msgs = self.parser.parse(o, f.nid.nac, t);
                for m in &msgs {
                    match m.kind {
                        MessageType::Status => {
                            self.identity.set(IdField::Wacn, m.wacn);
                            self.identity.set(IdField::SysId, m.sys_id);
                        }
                        MessageType::SysId => {
                            self.identity.set(IdField::SysId, m.sys_id);
                            self.identity.set(IdField::Rfss, m.rfss);
                            self.identity.set(IdField::Site, m.site);
                        }
                        _ => {}
                    }
                }
                out.push(Step::new(msgs, self.identity.clone(), true));
            }
        }
    }
}

impl ControlChannel for P25 {
    fn name(&self) -> &'static str {
        "P25"
    }
    fn quality(&self) -> super::voice::ChannelQuality {
        self.bank.quality()
    }
    fn report(&self, sink: &mut dyn Sink) {
        self.bank.report(sink);
        // A rate: over the symbol rate, the share of the channel's air decoded.
        sink.counter("airSym", self.air);
        // A rate: over the symbol rate, the share of the time running without frame sync.
        sink.counter("syncLossSym", self.sync_loss_sym);
    }
    fn plan(&self) -> CarrierPlan {
        CarrierPlan::Hunt { width: ChannelWidth::narrow(P25_CUTOFF_HZ) }
    }
    fn restart(&mut self, rate: f64) {
        self.bank = Bank::new(rate, self.bank_cfg);
        // Time stopped isn't time without sync (gaps already counted stay counted);
        // the new bank counts samples from 0.
        self.sync_end_s = None;
        self.pushed = 0;
    }
    fn take_notes(&mut self) -> Vec<(NoteLevel, String)> {
        std::mem::take(&mut self.notes)
    }
    fn forget_site(&mut self) {
        self.identity = Identity::default();
        self.nac_votes.clear();
    }
    fn push(&mut self, _carrier: usize, iq: &[Complex32], t0: f64, rate: f64, out: &mut Vec<Step>) {
        (self.t0, self.rate) = (t0, rate);
        self.pushed += iq.len() as u64;
        let mut groups = Vec::new();
        let was = self.bank.detected();
        self.bank.push(iq, &mut groups);
        if let Some(m) = self.bank.detected().filter(|_| was.is_none()) {
            let (what, setting) = if m == Kind::Cqpsk { ("CQPSK (simulcast)", "qpsk") } else { ("C4FM", "fsk4") };
            self.notes.push((NoteLevel::Info, format!("Modulation detected: {what}; only its receivers run now (set modulation \"{setting}\" to skip detecting it)")));
        }
        self.groups(&groups, out);
        // The gaps closed, and the one still open (less the frames the receivers still hold).
        let pushed_s = t0 + self.pushed as f64 / rate;
        let open = self.sync_end_s.map_or(0.0, |e| (pushed_s - e - SYNC_PENDING_S).max(0.0));
        self.sync_loss_sym = self.sync_loss_sym.max(((self.unsynced_s + open) * P25_SYMBOL_RATE) as u64);
    }
    fn flush(&mut self, out: &mut Vec<Step>) {
        let mut groups = Vec::new();
        self.bank.flush(&mut groups);
        self.groups(&groups, out);
    }
    fn counts(&self) -> (u64, u64) {
        (self.good, self.bad)
    }
    fn blocks(&self) -> &'static str {
        "TSBKs"
    }
    fn symbol_rate(&self) -> Option<u32> {
        Some(P25_SYMBOL_RATE as u32)
    }
    fn offset_hz(&self) -> Option<f32> {
        self.bank.offset_hz()
    }
    fn reopens(&self) -> bool {
        true
    }
    fn identity_fields(&self) -> &'static [IdField] {
        site_fields(SystemKind::P25)
    }
    fn voice_params(&self, id: &Identity) -> VoiceParams {
        let tdma_key = match (id.nac(), id.sys_id(), id.wacn()) {
            (Some(nac), Some(sys), Some(wacn)) => Some((nac as u32, sys, wacn)),
            _ => None,
        };
        VoiceParams { tdma_key, nac: id.nac().map(|n| n as u16), p25_kind: self.bank.detected(), ..Default::default() }
    }
    fn modulation(&self) -> &'static str {
        self.bank.modulation()
    }
    fn bandplan(&self) -> String {
        self.parser.bandplan_to_string()
    }
    fn load_bandplan(&mut self, s: &str) {
        self.parser.bandplan_from_str(s);
    }
    fn status(&self) -> ProtocolStatus {
        ProtocolStatus::P25
    }
}

/// SmartNet: OSWs from a 3600 baud 2FSK receiver. The identity is the
/// System ID (and site, when OBT sends it).
struct Smartnet {
    cfg: super::engine::SmartnetConfig,
    /// Made on each (re)start: a new control channel learns afresh.
    cc: Option<smartnet::ControlChannel>,
    good: u64,
    bad: u64,
    identity: Identity,
}

impl ControlChannel for Smartnet {
    fn name(&self) -> &'static str {
        "SmartNet"
    }
    fn report(&self, sink: &mut dyn Sink) {
        if let Some(cc) = &self.cc {
            cc.report(sink);
        }
    }
    fn plan(&self) -> CarrierPlan {
        CarrierPlan::Hunt { width: ChannelWidth::narrow(smartnet::CHANNEL_CUTOFF_HZ) }
    }
    fn restart(&mut self, rate: f64) {
        let mut p = smartnet::Parser::new(self.cfg.bandplan.clone());
        p.analog_default = self.cfg.analog_default;
        self.cc = Some(smartnet::ControlChannel::new(rate, p));
    }
    fn push(&mut self, _carrier: usize, iq: &[Complex32], t0: f64, _rate: f64, out: &mut Vec<Step>) {
        let Some(cc) = self.cc.as_mut() else { return };
        let (good0, bad0) = cc.counts();
        let mut msgs = Vec::new();
        cc.push(iq, t0, &mut msgs);
        let (good, bad) = cc.counts();
        self.good += good - good0;
        self.bad += bad - bad0;
        self.identity.set_opt(IdField::SysId, cc.parser.sys_id);
        self.identity.set_opt(IdField::Site, cc.parser.site);
        out.push(Step::new(msgs, self.identity.clone(), good > good0));
    }
    fn forget_site(&mut self) {
        self.identity = Identity::default();
    }
    fn counts(&self) -> (u64, u64) {
        (self.good, self.bad)
    }
    fn blocks(&self) -> &'static str {
        "OSWs"
    }
    fn offset_hz(&self) -> Option<f32> {
        self.cc.as_ref().map(|c| c.offset_hz())
    }
    /// (Its 2FSK receiver doesn't measure an eye opening.)
    fn quality(&self) -> super::voice::ChannelQuality {
        Default::default()
    }
    fn identity_fields(&self) -> &'static [IdField] {
        site_fields(SystemKind::Smartnet)
    }
    fn modulation(&self) -> &'static str {
        "2FSK"
    }
    fn patch_hold_s(&self) -> f64 {
        patches::SMARTNET_HOLD_S
    }
    fn status(&self) -> ProtocolStatus {
        ProtocolStatus::SmartNet
    }
}

/// TETRA: the main carrier's control channel. The identity is the cell's
/// network (MCC and MNC), colour code, and its location area as its site.
#[derive(Default)]
struct Tetra {
    site: tetra::site::Site,
}

impl ControlChannel for Tetra {
    fn name(&self) -> &'static str {
        "TETRA"
    }
    fn plan(&self) -> CarrierPlan {
        CarrierPlan::Hunt { width: tetra::WIDTH }
    }
    fn restart(&mut self, rate: f64) {
        self.site.restart(rate);
    }
    fn push(&mut self, _carrier: usize, iq: &[Complex32], t0: f64, _rate: f64, out: &mut Vec<Step>) {
        let good0 = self.counts().0;
        let mut msgs = Vec::new();
        self.site.push(iq, t0, &mut msgs);
        let id = self.site.carrier().map(|c| c.cell.site_identity()).unwrap_or_default();
        let mut step = Step::new(msgs, id, self.counts().0 > good0);
        step.heard = self.site.take_heard();
        out.push(step);
    }
    fn counts(&self) -> (u64, u64) {
        self.site.counts()
    }
    fn blocks(&self) -> &'static str {
        "blocks"
    }
    fn offset_hz(&self) -> Option<f32> {
        self.site.carrier()?.offset_hz()
    }
    fn quality(&self) -> super::voice::ChannelQuality {
        super::voice::ChannelQuality { sep: None, phase_err_deg: self.site.carrier().and_then(|c| c.phase_error_deg()) }
    }
    fn report(&self, sink: &mut dyn Sink) {
        if let Some(off) = self.offset_hz() {
            sink.gauge("offset", off as f64);
        }
        if let Some(e) = self.quality().phase_err_deg {
            sink.gauge("phaseErr", e as f64);
        }
        // Rates: over the symbol rate, the share of the main carrier's air decoded, and of the
        // time running without frame sync.
        sink.counter("airSym", self.site.air_symbols());
        sink.counter("syncLossSym", self.site.sync_loss_symbols());
    }
    fn symbol_rate(&self) -> Option<u32> {
        Some(tetra::BAUD as u32)
    }
    /// A cell sends a call's D-SETUP again while it goes on (late entry), some calls' never: held
    /// between, by what else of the call is heard too ([`Step::heard`]).
    fn repeats_grants(&self) -> bool {
        true
    }
    fn repeat_s(&self) -> Option<f64> {
        Some(tetra::site::LATE_ENTRY_S)
    }
    fn identity_fields(&self) -> &'static [IdField] {
        site_fields(SystemKind::Tetra)
    }
    fn voice_params(&self, _identity: &Identity) -> VoiceParams {
        VoiceParams { tetra: self.site.cell_time(), ..Default::default() }
    }
    fn modulation(&self) -> &'static str {
        tetra::MODULATION
    }
    fn control_hz(&self) -> Option<u64> {
        Some(self.site.carrier()?.cell.sysinfo()?.main_hz()?.round() as u64)
    }
    fn take_notes(&mut self) -> Vec<(NoteLevel, String)> {
        self.site.take_notes().into_iter().map(|t| (NoteLevel::Info, t)).collect()
    }
    fn status(&self) -> ProtocolStatus {
        ProtocolStatus::Tetra
    }
}

/// A site watched whole — every frequency it may use, each with a receiver
/// of its own — as EDACS, trunked DMR and NXDN are: what [`Watched`] asks of
/// it, the same for each, and what its protocol says of itself.
trait WatchedSite: Send {
    /// The frequencies watched, Hz.
    fn carriers_hz(&self) -> Vec<f64>;
    /// Each carrier's channel filter, Hz.
    fn cutoff_hz(&self) -> f64;
    /// IQ of carrier `carrier`, whose first sample was at air time `t0`, at `rate`.
    fn push(&mut self, carrier: usize, iq: &[Complex32], t0: f64, rate: f64, out: &mut Vec<Message>);
    /// Control blocks decoded and lost.
    fn counts(&self) -> (u64, u64);
    /// What the site says it is.
    fn identity(&self) -> Identity;
    fn forget_site(&mut self) {}
    /// The carrier sending control blocks now.
    fn control_hz(&self) -> Option<u64>;
    /// How far off that carrier comes in, Hz (AutoTune).
    fn offset_hz(&self) -> Option<f32>;
    fn quality(&self) -> super::voice::ChannelQuality;
    fn take_notes(&mut self) -> Vec<(NoteLevel, String)>;
    /// The channel table learned, to keep between runs, and back.
    fn map_to_string(&self) -> String;
    fn map_from_str(&mut self, s: &str);
    // What the protocol says of itself:
    fn name(&self) -> &'static str;
    fn blocks(&self) -> &'static str;
    fn identity_fields(&self) -> &'static [IdField];
    fn modulation(&self) -> &'static str;
    fn status(&self) -> ProtocolStatus;
    fn voice_params(&self) -> VoiceParams {
        VoiceParams::default()
    }
    fn patch_hold_s(&self) -> f64 {
        patches::P25_HOLD_S
    }
    fn quiet_s(&self) -> f64 {
        0.0
    }
    fn repeats_grants(&self) -> bool {
        false
    }
    fn analog(&self) -> AnalogTuning {
        AnalogTuning::default()
    }
}

/// A watched site as a control channel: one way for all of them.
struct Watched<S> {
    site: S,
    /// What's said when it starts ("Watching 6 DMR frequencies").
    note: String,
}

impl<S: WatchedSite> ControlChannel for Watched<S> {
    fn name(&self) -> &'static str {
        self.site.name()
    }
    fn plan(&self) -> CarrierPlan {
        CarrierPlan::Watch { carriers: self.site.carriers_hz(), width: ChannelWidth::narrow(self.site.cutoff_hz()), note: self.note.clone() }
    }
    fn push(&mut self, carrier: usize, iq: &[Complex32], t0: f64, rate: f64, out: &mut Vec<Step>) {
        let good0 = self.site.counts().0;
        let mut msgs = Vec::new();
        self.site.push(carrier, iq, t0, rate, &mut msgs);
        let decoded = self.site.counts().0 > good0;
        out.push(Step::new(msgs, self.site.identity(), decoded));
    }
    fn forget_site(&mut self) {
        self.site.forget_site();
    }
    fn counts(&self) -> (u64, u64) {
        self.site.counts()
    }
    fn blocks(&self) -> &'static str {
        self.site.blocks()
    }
    fn offset_hz(&self) -> Option<f32> {
        self.site.offset_hz()
    }
    fn identity_fields(&self) -> &'static [IdField] {
        self.site.identity_fields()
    }
    fn voice_params(&self, _identity: &Identity) -> VoiceParams {
        self.site.voice_params()
    }
    fn modulation(&self) -> &'static str {
        self.site.modulation()
    }
    fn control_hz(&self) -> Option<u64> {
        self.site.control_hz()
    }
    fn take_notes(&mut self) -> Vec<(NoteLevel, String)> {
        self.site.take_notes()
    }
    fn patch_hold_s(&self) -> f64 {
        self.site.patch_hold_s()
    }
    fn quiet_s(&self) -> f64 {
        self.site.quiet_s()
    }
    fn repeats_grants(&self) -> bool {
        self.site.repeats_grants()
    }
    fn analog(&self) -> AnalogTuning {
        self.site.analog()
    }
    fn bandplan(&self) -> String {
        self.site.map_to_string()
    }
    fn load_bandplan(&mut self, s: &str) {
        self.site.map_from_str(s);
    }
    fn status(&self) -> ProtocolStatus {
        self.site.status()
    }
    fn quality(&self) -> super::voice::ChannelQuality {
        self.site.quality()
    }
}

/// EDACS: every frequency of the site watched at once ([`edacs::site::Site`]):
/// the control channel wherever it is, and each LCN's frequency checked (and
/// learned) by which carrier keys when a call is assigned it. The identity
/// is the site's ID.
impl WatchedSite for edacs::site::Site {
    fn carriers_hz(&self) -> Vec<f64> {
        self.carriers()
    }
    fn cutoff_hz(&self) -> f64 {
        edacs::CHANNEL_CUTOFF_HZ
    }
    fn push(&mut self, carrier: usize, iq: &[Complex32], t0: f64, rate: f64, out: &mut Vec<Message>) {
        edacs::site::Site::push(self, carrier, iq, t0, rate, out);
    }
    fn counts(&self) -> (u64, u64) {
        edacs::site::Site::counts(self)
    }
    fn identity(&self) -> Identity {
        let mut id = Identity::default();
        id.set_opt(IdField::Site, self.parser.site);
        id
    }
    fn forget_site(&mut self) {
        self.parser.forget_site();
    }
    fn control_hz(&self) -> Option<u64> {
        edacs::site::Site::control_hz(self)
    }
    fn offset_hz(&self) -> Option<f32> {
        edacs::site::Site::offset_hz(self)
    }
    /// (Its 2FSK receiver doesn't measure an eye opening.)
    fn quality(&self) -> super::voice::ChannelQuality {
        Default::default()
    }
    fn take_notes(&mut self) -> Vec<(NoteLevel, String)> {
        edacs::site::Site::take_notes(self).into_iter().map(|(warn, t)| (if warn { NoteLevel::Warning } else { NoteLevel::Info }, t)).collect()
    }
    fn map_to_string(&self) -> String {
        edacs::site::Site::map_to_string(self)
    }
    fn map_from_str(&mut self, s: &str) {
        edacs::site::Site::map_from_str(self, s);
    }
    fn name(&self) -> &'static str {
        "EDACS"
    }
    fn blocks(&self) -> &'static str {
        "messages"
    }
    fn identity_fields(&self) -> &'static [IdField] {
        site_fields(SystemKind::Edacs)
    }
    fn modulation(&self) -> &'static str {
        "2FSK 9600"
    }
    fn status(&self) -> ProtocolStatus {
        ProtocolStatus::Edacs
    }
    fn patch_hold_s(&self) -> f64 {
        patches::SMARTNET_HOLD_S
    }
    /// Each analog transmission starts with a 9600 baud data burst, left out.
    fn analog(&self) -> AnalogTuning {
        AnalogTuning { data_mute: true, ..AnalogTuning::default() }
    }
}

/// Trunked DMR: every carrier of the site at once (link control and CSBKs).
/// Sites are told apart by colour code; it states that (and Tier III its
/// network and site) as its identity.
impl WatchedSite for dmr::Site {
    fn carriers_hz(&self) -> Vec<f64> {
        self.carriers.iter().map(|c| c.hz as f64).collect()
    }
    fn cutoff_hz(&self) -> f64 {
        dmr::CHANNEL_CUTOFF_HZ
    }
    fn push(&mut self, carrier: usize, iq: &[Complex32], t0: f64, rate: f64, out: &mut Vec<Message>) {
        dmr::Site::push(self, carrier, iq, t0, rate, out);
    }
    fn counts(&self) -> (u64, u64) {
        // Blocks (CSBKs, link control) decoded and lost, on every carrier.
        let slots = || self.carriers.iter().flat_map(|c| c.chan.slots.iter());
        (slots().map(|s| s.good_blocks).sum(), slots().map(|s| s.bad_blocks).sum())
    }
    fn identity(&self) -> Identity {
        dmr::Site::identity(self).clone()
    }
    fn control_hz(&self) -> Option<u64> {
        dmr::Site::control_hz(self)
    }
    /// The carrier sending control blocks now: its receiver's.
    fn offset_hz(&self) -> Option<f32> {
        dmr::Site::offset_hz(self)
    }
    fn quality(&self) -> super::voice::ChannelQuality {
        super::voice::ChannelQuality { sep: dmr::Site::quality(self), phase_err_deg: None }
    }
    fn take_notes(&mut self) -> Vec<(NoteLevel, String)> {
        // (All news: the colour code, the variant, channels learned.)
        dmr::Site::take_notes(self).into_iter().map(|t| (NoteLevel::Info, t)).collect()
    }
    fn map_to_string(&self) -> String {
        dmr::Site::map_to_string(self)
    }
    fn map_from_str(&mut self, s: &str) {
        dmr::Site::map_from_str(self, s);
    }
    fn name(&self) -> &'static str {
        "DMR"
    }
    fn blocks(&self) -> &'static str {
        "blocks"
    }
    /// Its colour code; Tier III and Capacity Max (and a site not known yet) also its network
    /// and site, which Capacity Plus, Connect Plus and XPT never send. (A configured colour
    /// code holds the site to its own; [`IdField`]s add nothing to that unless a site lock
    /// names them.)
    fn identity_fields(&self) -> &'static [IdField] {
        match self.variant {
            Some(dmr::Variant::CapacityPlus | dmr::Variant::ConnectPlus | dmr::Variant::Xpt) => &[IdField::ColorCode],
            _ => site_fields(SystemKind::Dmr),
        }
    }
    fn modulation(&self) -> &'static str {
        self.variant.map_or("DMR", |v| v.name())
    }
    fn status(&self) -> ProtocolStatus {
        ProtocolStatus::Dmr(dmr::Site::status(self))
    }
    fn voice_params(&self) -> VoiceParams {
        VoiceParams { dmr: self.variant, ..Default::default() }
    }
    /// A Tier III, Capacity Max or Connect Plus control channel sends all the time; a Capacity
    /// Plus or XPT rest channel (and a site not known yet) keys only for its calls, and may be
    /// quiet for hours.
    fn quiet_s(&self) -> f64 {
        if self.variant.is_some_and(dmr::Variant::grants) { 0.0 } else { f64::INFINITY }
    }
    /// A Tier III site repeats a kept channel's grant, Late Entry set, at intervals the network
    /// chooses (5.3 s measured on one, against the 3 s call timeout).
    fn repeats_grants(&self) -> bool {
        true
    }
}

/// Trunked NXDN: every carrier of the site at once (CAC on the control
/// channel; VCALL / SCCH on the traffic channels). Type-C sites state their
/// system and site code (SITE_INFO), which the site lock checks.
impl WatchedSite for nxdn::trunking::Site {
    fn carriers_hz(&self) -> Vec<f64> {
        self.carriers.iter().map(|c| c.hz as f64).collect()
    }
    fn cutoff_hz(&self) -> f64 {
        nxdn::trunking::Site::status(self).rate.unwrap_or(nxdn::Rate::N96).cutoff_hz()
    }
    fn push(&mut self, carrier: usize, iq: &[Complex32], t0: f64, rate: f64, out: &mut Vec<Message>) {
        nxdn::trunking::Site::push(self, carrier, iq, t0, rate, out);
    }
    fn counts(&self) -> (u64, u64) {
        nxdn::trunking::Site::counts(self)
    }
    fn identity(&self) -> Identity {
        nxdn::trunking::Site::identity(self).clone()
    }
    fn control_hz(&self) -> Option<u64> {
        nxdn::trunking::Site::control_hz(self)
    }
    /// The carrier sending control blocks now: its receiver's.
    fn offset_hz(&self) -> Option<f32> {
        nxdn::trunking::Site::offset_hz(self)
    }
    fn quality(&self) -> super::voice::ChannelQuality {
        super::voice::ChannelQuality { sep: nxdn::trunking::Site::quality(self), phase_err_deg: None }
    }
    fn take_notes(&mut self) -> Vec<(NoteLevel, String)> {
        nxdn::trunking::Site::take_notes(self)
    }
    fn map_to_string(&self) -> String {
        nxdn::trunking::Site::map_to_string(self)
    }
    fn map_from_str(&mut self, s: &str) {
        nxdn::trunking::Site::map_from_str(self, s);
    }
    fn name(&self) -> &'static str {
        "NXDN"
    }
    fn blocks(&self) -> &'static str {
        "CAC frames"
    }
    fn identity_fields(&self) -> &'static [IdField] {
        match self.kind() {
            nxdn::trunking::Kind::TypeC => site_fields(SystemKind::Nxdn),
            nxdn::trunking::Kind::TypeD => &[IdField::Ran],
        }
    }
    fn modulation(&self) -> &'static str {
        match nxdn::trunking::Site::status(self).rate {
            Some(nxdn::Rate::N96) => "NXDN96",
            _ => "NXDN48",
        }
    }
    fn status(&self) -> ProtocolStatus {
        ProtocolStatus::Nxdn(nxdn::trunking::Site::status(self))
    }
}

/// LTR: every repeater at once (no control channel: each one's status
/// words name the calls). LTR-Net and Passport state their site.
impl WatchedSite for ltr::Site {
    fn carriers_hz(&self) -> Vec<f64> {
        ltr::Site::carriers_hz(self)
    }
    fn cutoff_hz(&self) -> f64 {
        ltr::CHANNEL_CUTOFF_HZ
    }
    fn push(&mut self, carrier: usize, iq: &[Complex32], t0: f64, rate: f64, out: &mut Vec<Message>) {
        ltr::Site::push(self, carrier, iq, t0, rate, out);
    }
    fn counts(&self) -> (u64, u64) {
        ltr::Site::counts(self)
    }
    fn identity(&self) -> Identity {
        ltr::Site::identity(self).clone()
    }
    fn control_hz(&self) -> Option<u64> {
        ltr::Site::control_hz(self)
    }
    /// (Its FM receivers don't measure the carrier's offset.)
    fn offset_hz(&self) -> Option<f32> {
        None
    }
    fn quality(&self) -> super::voice::ChannelQuality {
        Default::default()
    }
    fn take_notes(&mut self) -> Vec<(NoteLevel, String)> {
        ltr::Site::take_notes(self)
    }
    fn map_to_string(&self) -> String {
        ltr::Site::map_to_string(self)
    }
    fn map_from_str(&mut self, s: &str) {
        ltr::Site::map_from_str(self, s);
    }
    fn name(&self) -> &'static str {
        "LTR"
    }
    fn blocks(&self) -> &'static str {
        "words"
    }
    /// LTR-Net's and Passport's site (and a site's not known yet); LTR Standard names none, so a site lock
    /// can't hold one off for ever.
    fn identity_fields(&self) -> &'static [IdField] {
        match self.flavor() {
            Some(ltr::Flavor::Standard) => &[],
            _ => site_fields(SystemKind::Ltr),
        }
    }
    fn modulation(&self) -> &'static str {
        self.flavor().map_or("LTR", ltr::Flavor::name)
    }
    fn status(&self) -> ProtocolStatus {
        ProtocolStatus::Ltr(ltr::Site::status(self))
    }
    /// Between calls a site is heard only in its idle bursts, which come at least this often.
    fn quiet_s(&self) -> f64 {
        ltr::QUIET_S
    }
    /// A repeater sends its call's word all through the call, hang time too.
    fn repeats_grants(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a control channel reports: its counters, by name.
    #[derive(Default)]
    struct Counters(std::collections::BTreeMap<String, u64>);
    impl Sink for Counters {
        fn counter(&mut self, name: &str, total: u64) {
            self.0.insert(name.to_string(), total);
        }
        fn gauge(&mut self, _: &str, _: f64) {}
    }

    /// A P25 control channel's TSDU frame as dibits: sync, NID, its TSBKs'
    /// air (zeros: they won't decode, but the frame is framed all the same),
    /// status symbols where they go.
    fn tsdu(nac: u16) -> Vec<u8> {
        use crate::p25::frame::{encode_nid, TSDU};
        const SYNC: u64 = 0x5575_F5FF_77FF;
        let nid = encode_nid(nac, TSDU);
        let mut bits = (0..64).map(|i| ((nid >> (63 - i)) & 1) as u8);
        let mut d: Vec<u8> = (0..24).map(|k| ((SYNC >> (2 * (23 - k))) & 3) as u8).collect();
        for p in 24..360 {
            d.push(if (p + 1) % 36 == 0 { 0b01 } else { bits.next().unwrap_or(0) << 1 | bits.next().unwrap_or(0) });
        }
        d
    }

    /// The time a control channel runs without frame sync is counted from
    /// the gaps between its frames: none while frames run back to back, the
    /// gap's length after a second of nothing, and it never goes down.
    #[test]
    fn time_without_frame_sync_is_the_gaps_between_frames() {
        let rate = 37_500.0;
        let frames: Vec<u8> = (0..40).flat_map(|_| tsdu(0x293)).collect(); // 3 s
        let mut ph = 0.0;
        let mut iq = crate::p25::synth::modulate(&frames, rate, 0.0, 0.3, &mut ph);
        let first = iq.len();
        iq.extend(vec![Complex32::default(); rate as usize]); // 1 s of nothing
        iq.extend(crate::p25::synth::modulate(&frames, rate, 0.0, 0.3, &mut ph));
        iq.extend(vec![Complex32::default(); (0.3 * rate) as usize]);
        crate::nxdn::synth::add_noise(&mut iq, 0.01, &mut 1);
        let cfg = SiteConfig { protocol: Protocol::P25, ..Default::default() };
        let mut cc = build(&cfg, rate);
        let (mut out, mut reported) = (Vec::new(), Vec::new());
        for (k, c) in iq.chunks(1875).enumerate() {
            // (Its tap's start time: frames count samples from there.)
            cc.push(0, c, 0.0, rate, &mut out);
            let mut n = Counters::default();
            cc.report(&mut n);
            reported.push((k * 1875, n.0.get("syncLossSym").copied().unwrap_or(0)));
        }
        let at = |sample: usize| reported.iter().rev().find(|(s, _)| *s <= sample).map_or(0, |(_, n)| *n);
        assert!(at(first - 1875) < 100, "back to back: none ({})", at(first - 1875));
        let total = reported.last().unwrap().1;
        assert!((4300..=5600).contains(&total), "a second of nothing is about 4800 symbols: {total}");
        assert!(reported.windows(2).all(|w| w[1].1 >= w[0].1), "only grows");
    }

    /// A P25 control channel's neighbour on the next 12.5 kHz channel, its band from 7.5 kHz out (#355), is
    /// held at least 50 dB down at an RTL-SDR's rates and an Airspy's: tones 7.5 to 15 kHz from the
    /// channel, through a source's own filter at the control channel's cutoff, against one on it. (At
    /// 10 MS/s with 4,097 taps and 7 kHz they came through 8 dB down at 7.5 kHz and 21 at 10: a neighbour
    /// 22–28 dB stronger came through stronger than the channel. At 2.4 MS/s, 7 kHz left 7.5 kHz 16 dB down.)
    #[test]
    fn the_next_channel_is_held_off_at_any_rate() {
        use crate::dsp::Channelizer;
        for fs in [1_024_000.0, 2_400_000.0, 10_000_000.0] {
            let level = |d: f64| {
                let mut c = Channelizer::new(fs, 24_000.0, 0.0);
                let (head, _, _) = c.add_head(100_000.0, P25_CUTOFF_HZ, 0.0);
                let x: Vec<Complex32> = (0..(0.06 * fs) as usize).map(|i| Complex32::from_polar(1.0, (std::f64::consts::TAU * (100_000.0 + d) * i as f64 / fs) as f32)).collect();
                let (mut i, mut blocks, mut p) = (0, 0, 0.0f64);
                while i < x.len() {
                    let (took, ran) = c.feed(&x[i..]);
                    i += took;
                    // (After the filter's first blocks, which start from silence.)
                    if ran && { blocks += 1; blocks } > 2 {
                        p += c.output(head).unwrap_or_default().iter().map(|v| v.norm_sqr() as f64).sum::<f64>();
                    }
                }
                p
            };
            let on = level(0.0);
            for d in [7_500.0, 8_500.0, 10_000.0, 12_500.0, 15_000.0] {
                let db = 10.0 * (level(-d) / on).log10();
                assert!(db < -50.0, "{} MS/s: {} kHz out, {db:.0} dB", fs / 1e6, d / 1e3);
            }
        }
    }

    /// The modulation shown goes by the kind of receiver that found the frames, not by its
    /// place in the bank: a `fsk4` site's one receiver is C4FM (it read "CQPSK", being first),
    /// a `qpsk` site's are CQPSK, and an `auto` site's is what decodes it, here C4FM, as the
    /// survey's probe says too (one rule, [`Bank::modulation`]).
    #[test]
    fn modulation_goes_by_the_kind_of_receiver() {
        let rate = 37_500.0;
        let frames: Vec<u8> = (0..40).flat_map(|_| tsdu(0x293)).collect(); // 3 s of C4FM
        let mut iq = crate::p25::synth::modulate(&frames, rate, 0.0, 0.3, &mut 0.0);
        crate::nxdn::synth::add_noise(&mut iq, 0.01, &mut 1);
        let fsk4 = BankConfig { cqpsk: false, cqpsk_eq: false, ..Default::default() };
        let qpsk = BankConfig { c4fm: false, ..Default::default() };
        let shown = |bank: BankConfig| {
            let mut cc = build(&SiteConfig { protocol: Protocol::P25, bank, ..Default::default() }, rate);
            for c in iq.chunks(1875) {
                cc.push(0, c, 0.0, rate, &mut Vec::new());
            }
            cc.modulation()
        };
        assert_eq!(shown(fsk4), "C4FM", "fixed fsk4: its only receiver is C4FM");
        assert_eq!(shown(qpsk), "CQPSK", "fixed qpsk: its receivers are CQPSK");
        assert_eq!(shown(BankConfig::default()), "C4FM", "auto: what decodes it");
        assert_eq!(shown(BankConfig { detect: false, ..Default::default() }), "C4FM", "auto, not detecting: each kind's best receiver, not two CQPSK to one");
    }

    /// A voice channel naming another talkgroup ends a call only where grants
    /// number talkgroups as the voice does: a SmartNet system's P25 voice
    /// names its own (the reference capture's calls were cut into pieces).
    #[test]
    fn only_p25_voice_names_its_grants_talkgroups() {
        assert!(Protocol::P25.voice_names_grants());
        let bandplan = crate::smartnet::Bandplan::from_config("400_custom", 459_000_000.0, 10_000.0, 380, 461_000_000.0).unwrap();
        assert!(!Protocol::SmartNet(SmartnetConfig { bandplan, analog_default: false }).voice_names_grants());
    }
}
