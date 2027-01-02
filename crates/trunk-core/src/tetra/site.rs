//! A TETRA site as a trunked system follows it: its main carrier's signalling as [`Message`]s.
//!
//! A call's D-SETUP is sent a few times as it begins, and again every few seconds while it goes
//! on (late entry, [`LATE_ENTRY_S`]), some calls' never again. Each late entry is told as an
//! update, as other sites' repeated grants are, and the engine holds the call between them
//! ([`crate::trunk::calls::CallManager::hold_repeats`]). What else shows a call going on — any PDU
//! naming it, or, on the main carrier itself, its slot's AACH carrying its usage marker — is
//! told as the call heard of ([`crate::trunk::control::Step::heard`]), not as a message.
//!
//! The radio that asked for a group call is sent a D-CONNECT, to it rather than to the group, with
//! the same call identifier: it is no call of its own.

use std::collections::BTreeMap;

use super::cell::{Carrier, Event};
use super::cmce::{cause, Call, CallKind, Pdu};
use super::mac::{CellTime, Sdu, Sync, Sysinfo, Time, SLOT_S};
use super::mle::{Broadcast, NetworkTime};
use crate::trunk::calls::Voice;
use crate::trunk::identity::{IdField, Identity};
use crate::trunk::message::{freq, Message, MessageType};
use crate::Complex32;

/// How often a cell sends a call's D-SETUP again while it goes on (late entry), s, as live cells
/// have: what the engine holds a call by until it has heard the cell's own
/// ([`crate::trunk::control::ControlChannel::repeat_s`]).
pub const LATE_ENTRY_S: f64 = 5.0;
/// A call's identifier is forgotten when nothing has named it this long, s (its release missed):
/// well past when the engine ends the call.
const FORGET_S: f64 = 60.0;
/// A D-CONNECT that doesn't say whether its call is a group's waits this long for the group to be
/// named, s: until late entry, when the D-SETUP it began with was missed.
const CONNECT_S: f64 = 7.0;
/// ... and is a call between two radios then, if it was heard this lately, s.
const CONNECT_HEARD_S: f64 = 2.0;
/// What a radio is sent is often sent again (both control slots, no answer): the same within this
/// long is told once, s.
const REPEAT_S: f64 = 3.0;
/// The cell's identity and its neighbours are told again this often, s (it sends them twice a second).
const ANNOUNCE_S: f64 = 30.0;
/// Enough told things to look for old ones.
const SAID_MAX: usize = 2000;
/// The number that's every radio.
const ALL: u32 = 0xff_ffff;
/// The cell's time is told again when it's this far off what was told, s.
const DRIFT_S: f64 = 0.002;
/// The network's time is told this often, s (a cell sends it with its neighbours, twice a second).
const NETWORK_TIME_S: f64 = 30.0;
/// Two network times a step apart (2 s) mark when the step came if heard this close, s. The step
/// is put halfway between them, so it is off by half this at most: kept under the clock check's
/// warning (250 ms), as a cell sending it twice a second is.
const NETWORK_STEP_S: f64 = 0.6;
/// The call priority that is an emergency (pre-emptive priority 4, clause 14.8.27).
const EMERGENCY: u8 = 15;

/// A call set up, until it's released.
#[derive(Clone, Debug)]
struct Active {
    group: bool,
    talkgroup: u32,
    talker: Option<u32>,
    freq_hz: u64,
    /// 1–4.
    slot: u8,
    /// Its channel's usage marker.
    marker: Option<u8>,
    /// Its service's encryption, and what the last D-TX GRANTED said of who talks now.
    encrypted: bool,
    talker_encrypted: Option<bool>,
    priority: u8,
    heard_s: f64,
    told_s: f64,
}

/// The site's signalling, turned into [`Message`]s. TETRA names a call by its call identifier
/// alone after its D-SETUP (who talks, its release), and doesn't repeat its channel as other
/// systems' updates do: so the site keeps, by identifier, each call's talkgroup, channel and slot,
/// to put them on every message of it, and says when it's heard of ([`Site::take_heard`]). What
/// becomes of the call (recorded, held, ended, its timeout) is the engine's
/// ([`crate::trunk::calls::CallManager`]); its release ends it there ([`MessageType::Release`]).
#[derive(Default)]
pub struct Site {
    /// Made on each (re)start, at its channel's rate.
    carrier: Option<Carrier>,
    /// Calls set up, by call identifier: until released, or unheard for [`FORGET_S`].
    calls: BTreeMap<u16, Active>,
    /// Calls only a D-CONNECT has named, to the radio that asked: a group's, or between two radios.
    connecting: BTreeMap<u16, Active>,
    /// Channel samples pushed since the last restart, and their rate.
    pushed: u64,
    rate: f64,
    /// Counted before the last restart: blocks decoded and lost, air decoded, symbols without sync.
    good: u64,
    bad: u64,
    air_sym: u64,
    sync_loss_sym: u64,
    notes: Vec<String>,
    /// What was told last ([`Site::tell`]), by kind, source and what it's of, and when.
    said: BTreeMap<(&'static str, i64, u32), (String, f64)>,
    /// When the cell's identity was told.
    announced_s: Option<f64>,
    /// The cell's time, as its voice channels are told it: told again when it has drifted.
    time: Option<CellTime>,
    /// The network's time last heard, and when (air s); and when it was last told.
    network_time: Option<(NetworkTime, f64)>,
    network_told_s: Option<f64>,
    /// Calls heard of since last taken, by channel and slot ([`Site::take_heard`]).
    heard: Vec<(u64, Voice, f64)>,
}

impl Site {
    pub fn restart(&mut self, rate: f64) {
        (self.good, self.bad) = self.counts();
        (self.air_sym, self.sync_loss_sym) = (self.air_symbols(), self.sync_loss_symbols());
        self.carrier = Some(Carrier::new(rate));
        (self.pushed, self.rate) = (0, rate);
        self.calls.clear();
        self.connecting.clear();
        self.heard.clear();
        self.said.clear();
        self.announced_s = None;
        self.time = None;
        self.network_time = None;
        self.network_told_s = None;
    }

    pub fn cell_time(&self) -> Option<CellTime> {
        self.time
    }

    pub fn carrier(&self) -> Option<&Carrier> {
        self.carrier.as_ref()
    }

    /// Blocks decoded and lost.
    pub fn counts(&self) -> (u64, u64) {
        let (good, bad) = self.carrier.as_ref().map(|c| c.cell.counts.blocks()).unwrap_or_default();
        (self.good + good, self.bad + bad)
    }

    /// Symbols of the main carrier's air its decoded parts account for ([`super::cell::Counts::air_sym`]).
    pub fn air_symbols(&self) -> u64 {
        self.air_sym + self.carrier.as_ref().map_or(0, |c| c.cell.counts.air_sym)
    }

    /// Symbols of the main carrier received without frame sync ([`super::burst::Framer::sync_loss_symbols`]).
    pub fn sync_loss_symbols(&self) -> u64 {
        self.sync_loss_sym + self.carrier.as_ref().map_or(0, |c| c.sync_loss_symbols())
    }

    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    /// The channels and slots of the calls heard of since last taken, and when last (air s): named by
    /// a PDU, or their slot's usage marker on the main carrier ([`crate::trunk::control::Step::heard`]).
    pub fn take_heard(&mut self) -> Vec<(u64, Voice, f64)> {
        std::mem::take(&mut self.heard)
    }

    /// Call `a` was heard of at `t`.
    fn heard_of(heard: &mut Vec<(u64, Voice, f64)>, a: &mut Active, t: f64) {
        a.heard_s = t;
        let at = (a.freq_hz, Voice::Tetra { slot: a.slot - 1 });
        match heard.iter_mut().find(|h| (h.0, h.1) == at) {
            Some(h) => h.2 = t,
            None => heard.push((at.0, at.1, t)),
        }
    }

    /// IQ of the main carrier, which it began to receive ([`Site::restart`]) at air time `t0`.
    pub fn push(&mut self, iq: &[Complex32], t0: f64, out: &mut Vec<Message>) {
        let Some(c) = self.carrier.as_mut() else { return };
        self.pushed += iq.len() as u64;
        let t = t0 + self.pushed as f64 / self.rate;
        let mut events = Vec::new();
        c.push(iq, &mut events);
        let info = c.cell.sysinfo();
        for e in events {
            match e {
                Event::Cell(s) => {
                    self.calls.clear();
                    self.connecting.clear();
                    self.heard.clear();
                    self.said.clear();
                    self.announced_s = None;
                    self.notes.push(format!("TETRA cell: MCC {} MNC {} colour code {}", s.mcc, s.mnc, s.colour));
                }
                Event::Sysinfo(s) => {
                    let hz = s.main_hz().map_or("no main carrier".into(), |h| format!("main carrier {:.4} MHz", h / 1e6));
                    let air = if s.encryption() { ", air interface encryption offered" } else { "" };
                    self.announced_s = None;
                    self.notes.push(format!("TETRA location area {}, {hz}{air}", s.location_area));
                }
                Event::Traffic { time, marker } => {
                    let main = info.and_then(|i| i.main_hz()).map(|h| h.round() as u64);
                    for a in self.calls.values_mut().filter(|a| Some(a.freq_hz) == main && a.slot == time.slot && a.marker == Some(marker)) {
                        Self::heard_of(&mut self.heard, a, t);
                    }
                    for a in self.connecting.values_mut().filter(|a| Some(a.freq_hz) == main && a.slot == time.slot && a.marker == Some(marker)) {
                        a.heard_s = t;
                    }
                }
                Event::Speech { .. } => {}
                Event::Signalling { sdu, pdu, time } => {
                    if let Some(Pdu::Broadcast(Broadcast { time: Some(nt), .. })) = &pdu {
                        self.network_time(*nt, time, t0, out);
                    }
                    self.signalling(&sdu, pdu.as_ref(), info.as_ref(), t, out)
                }
            }
        }
        self.follow(t, out);
        self.announce(t, out);
        self.keep_time(t0);
    }

    /// Tells `m`, unless it's what was last told of `of` by its source, less than `within` s ago.
    fn tell(&mut self, m: Message, of: u32, within: f64, out: &mut Vec<Message>) {
        let t = m.time_s;
        let key = (m.kind.as_str(), m.source, of);
        if self.said.get(&key).is_some_and(|(line, at)| *line == m.meta && t - at < within) {
            return;
        }
        if self.said.len() > SAID_MAX {
            self.said.retain(|_, (_, at)| t - *at < ANNOUNCE_S);
        }
        self.said.insert(key, (m.meta.clone(), t));
        out.push(m);
    }

    /// The cell's identity, now and then.
    fn announce(&mut self, t: f64, out: &mut Vec<Message>) {
        if self.announced_s.is_some_and(|at| t - at < ANNOUNCE_S) {
            return;
        }
        let Some(cell) = self.carrier.as_ref().map(|c| &c.cell) else { return };
        let (Some(id), Some(info)) = (cell.identity(), cell.sysinfo()) else { return };
        self.announced_s = Some(t);
        let hz = info.main_hz().map_or(0, |h| h.round() as u64);
        out.push(Message {
            kind: MessageType::SysId,
            time_s: t,
            source: -1,
            freq_hz: hz,
            sys_id: id.mnc as u32,
            site: info.location_area as u32,
            meta: format!("MCC {} MNC {} colour code {} location area {} main carrier {}", id.mcc, id.mnc, id.colour, info.location_area, freq(hz)),
            ..Default::default()
        });
    }

    fn keep_time(&mut self, t0: f64) {
        let Some(cell) = self.carrier.as_ref().map(|c| &c.cell) else { return };
        let (Some(id), Some((time, sample))) = (cell.identity(), cell.clock()) else { return };
        let now = CellTime { mcc: id.mcc, mnc: id.mnc, colour: id.colour, at_s: t0 + sample / self.rate, time };
        let holds = self.time.is_some_and(|o| {
            let off = (now.at_s - o.at_s).rem_euclid(SLOT_S);
            o.seed() == now.seed() && o.slot_at(now.at_s) == time && off.min(SLOT_S - off) < DRIFT_S
        });
        if !holds {
            self.time = Some(now);
        }
    }

    /// When the slot `time` began, air s: from the last SYNC's slot and channel sample.
    fn air_s(&self, time: Time, t0: f64) -> Option<f64> {
        let (at, sample) = self.carrier.as_ref()?.cell.clock()?;
        Some(t0 + sample / self.rate + time.since(at) as f64 * SLOT_S)
    }

    /// The network's time, sent in the slot `time`. It counts in 2 s steps, so it's told only
    /// where a step was heard: between two sends of it a step apart, heard close together, which
    /// puts the step to a quarter of a second at a cell sending it twice a second. Told as a
    /// system's time ([`Message::system_time_ms`]): the recorder's clock is judged by it.
    fn network_time(&mut self, nt: NetworkTime, time: Time, t0: f64, out: &mut Vec<Message>) {
        let Some(at) = self.air_s(time, t0) else { return };
        let last = self.network_time.replace((nt, at));
        let Some((before, before_s)) = last else { return };
        let stepped = nt.year == before.year && nt.steps == before.steps + 1 && at > before_s && at - before_s <= NETWORK_STEP_S;
        if !stepped || self.network_told_s.is_some_and(|told| at - told < NETWORK_TIME_S) {
            return;
        }
        let Some(ms) = nt.unix_ms() else { return };
        self.network_told_s = Some(at);
        let o = nt.local_offset_min.unsigned_abs();
        let local = format!("{}{:02}:{:02}", if nt.local_offset_min < 0 { '-' } else { '+' }, o / 60, o % 60);
        let secs = ms.rem_euclid(86_400_000) / 1000;
        out.push(Message {
            time_s: (before_s + at) / 2.0,
            source: -1,
            system_time_ms: Some((ms, true)),
            meta: format!("TETRA network time: {} day {} {:02}:{:02}:{:02} UTC, local {local}", nt.year, nt.steps / 43_200 + 1, secs / 3600, secs / 60 % 60, secs % 60),
            ..Default::default()
        });
    }

    /// Calls unheard of too long are forgotten; a D-CONNECT that named no group is a call between two radios.
    fn follow(&mut self, t: f64, out: &mut Vec<Message>) {
        self.calls.retain(|_, a| t - a.heard_s <= FORGET_S);
        // No group was named: the call is between two radios (or over, its release missed).
        while let Some(id) = self.connecting.iter().find(|(_, a)| t - a.told_s >= CONNECT_S).map(|(&id, _)| id) {
            if let Some(mut a) = self.connecting.remove(&id).filter(|a| t - a.heard_s <= CONNECT_HEARD_S) {
                out.push(a.message(MessageType::voice(false, false), t));
                self.calls.insert(id, a);
            }
        }
    }

    fn signalling(&mut self, sdu: &Sdu, pdu: Option<&Pdu>, info: Option<&Sysinfo>, t: f64, out: &mut Vec<Message>) {
        match pdu {
            Some(Pdu::Call(c)) => self.call(sdu, c, info, t, out),
            Some(Pdu::Mobility(m)) => {
                let Some(ssi) = sdu.to.ssi else { return };
                if m.registered() {
                    let m = Message { kind: MessageType::Registration, time_s: t, source: ssi as i64, meta: format!("Registration {ssi}"), ..Default::default() };
                    self.tell(m, 0, REPEAT_S, out);
                }
                // (By the radio alone: one that joins another group and comes back is told of both.)
                if let Some(group) = m.selected() {
                    let m = Message { kind: MessageType::Affiliation, time_s: t, source: ssi as i64, talkgroup: group, meta: format!("Affiliation {ssi} → TG {group}"), ..Default::default() };
                    self.tell(m, 0, REPEAT_S, out);
                }
            }
            Some(Pdu::Status { from, status }) => {
                let what = if *status == 0 { " (emergency)" } else { "" };
                self.message(MessageType::StatusUpdate, sdu, *from, &format!("Status {status}{what}"), t, out);
            }
            Some(Pdu::ShortData { from, data }) => self.message(MessageType::MessageUpdate, sdu, *from, &format!("Short data ({data})"), t, out),
            Some(Pdu::Broadcast(b)) => {
                let id = self.carrier.as_ref().and_then(|c| c.cell.identity());
                if let (Some(id), Some(info)) = (id, info) {
                    self.neighbours(b, &id, info, t, out);
                }
            }
            _ => {}
        }
    }

    /// A status or short data message, to the radio or group `sdu` is for.
    fn message(&mut self, kind: MessageType, sdu: &Sdu, from: Option<u32>, what: &str, t: f64, out: &mut Vec<Message>) {
        let Some(to) = sdu.to.ssi else { return };
        let by = from.map_or(String::new(), |f| format!(" from {f}"));
        let whom = if to == ALL { "all".into() } else { to.to_string() };
        let m = Message { kind, time_s: t, source: from.map_or(-1, |f| f as i64), talkgroup: to, meta: format!("{what}{by} to {whom}"), ..Default::default() };
        self.tell(m, to, REPEAT_S, out);
    }

    /// The neighbouring cells announced by the cell `id`, with a main carrier it names.
    fn neighbours(&mut self, b: &Broadcast, id: &Sync, info: &Sysinfo, t: f64, out: &mut Vec<Message>) {
        for n in &b.neighbours {
            let Some(hz) = n.hz(info) else { continue };
            let (mcc, mnc, area) = n.address(id, info);
            let of = if (mcc, mnc) == (id.mcc, id.mnc) { String::new() } else { format!(" of MCC {mcc} MNC {mnc}") };
            let freq_hz = hz.round() as u64;
            let m = Message {
                kind: MessageType::Adjacent,
                time_s: t,
                source: -1,
                freq_hz,
                neighbour: Identity::default().with(IdField::Mcc, mcc as u32).with(IdField::Network, mnc as u32).with(IdField::Site, area as u32),
                meta: format!("Adjacent location area {area}{of} main carrier {}", freq(freq_hz)),
                ..Default::default()
            };
            self.tell(m, (mnc as u32) << 14 | area as u32, ANNOUNCE_S, out);
        }
    }

    fn call(&mut self, sdu: &Sdu, c: &Call, info: Option<&Sysinfo>, t: f64, out: &mut Vec<Message>) {
        let Some(id) = c.id else { return };
        match c.kind {
            CallKind::Release | CallKind::Disconnect => {
                self.connecting.remove(&id);
                if let Some(mut a) = self.calls.remove(&id) {
                    let mut m = a.message(MessageType::Release, t);
                    m.meta += &c.cause.map_or(String::new(), |c| format!(": {}", cause(c)));
                    out.push(m);
                }
            }
            CallKind::Setup | CallKind::Connect => {
                let speech = c.service.is_none_or(|s| s.speech());
                let channel = sdu.allocation.filter(|a| !a.cell_change && speech).and_then(|a| Some((a.hz(info?)?, a.timeslots().next()?)));
                let Some((hz, slot)) = channel else {
                    if let Some(a) = self.calls.get_mut(&id) {
                        a.heard(c, t);
                        Self::heard_of(&mut self.heard, a, t);
                    }
                    return;
                };
                let Some(ssi) = sdu.to.ssi else { return };
                let freq_hz = hz.round() as u64;
                let connect = c.kind == CallKind::Connect;
                // The same call said again (both control slots, late entry), or a group's to one of its radios.
                let to_one = connect || c.service.is_some_and(|s| !s.group());
                if let Some(a) = self.calls.get_mut(&id).filter(|a| a.talkgroup == ssi || a.group && to_one) {
                    let moved = (a.freq_hz, a.slot) != (freq_hz, slot);
                    (a.freq_hz, a.slot) = (freq_hz, slot);
                    let marked = a.marked(sdu.to.usage_marker);
                    // Late entry, or what's new of it, told as its update (said again at once, once).
                    let told_s = a.told_s;
                    if a.heard(c, t) || moved || marked || t - told_s >= REPEAT_S {
                        out.push(a.message(MessageType::voice(a.group, !moved), t));
                    }
                    Self::heard_of(&mut self.heard, a, t);
                    return;
                }
                self.connecting.retain(|&i, _| i != id || connect);
                let mut a = Active {
                    group: c.service.is_none_or(|s| s.group()) && !connect,
                    talkgroup: ssi,
                    talker: None,
                    freq_hz,
                    slot,
                    marker: sdu.to.usage_marker,
                    encrypted: false,
                    talker_encrypted: None,
                    priority: 0,
                    heard_s: t,
                    told_s: t,
                };
                a.heard(c, t);
                match c.service {
                    // A group's, which its D-SETUP will name.
                    Some(s) if connect && s.group() && !c.one_to_one => {}
                    None if connect && !c.one_to_one => {
                        let told_s = self.connecting.get(&id).map_or(t, |a| a.told_s);
                        self.connecting.insert(id, Active { told_s, ..a });
                    }
                    _ => {
                        out.push(a.message(MessageType::voice(a.group, false), t));
                        self.calls.insert(id, a);
                    }
                }
            }
            _ => {
                if let Some(a) = self.connecting.get_mut(&id) {
                    a.heard(c, t);
                }
                if let Some(a) = self.calls.get_mut(&id) {
                    let marked = a.marked(sdu.to.usage_marker);
                    if a.heard(c, t) || marked {
                        out.push(a.message(MessageType::voice(a.group, true), t));
                    }
                    Self::heard_of(&mut self.heard, a, t);
                }
            }
        }
    }
}

impl Active {
    /// A PDU named the call. Whether it said something new of it.
    fn heard(&mut self, c: &Call, t: f64) -> bool {
        self.heard_s = t;
        let was = (self.talker, self.is_encrypted(), self.priority);
        self.talker = c.radio.or(self.talker);
        self.encrypted |= c.service.is_some_and(|s| s.encrypted);
        self.talker_encrypted = c.encrypted.or(self.talker_encrypted);
        self.priority = c.priority.unwrap_or(self.priority);
        was != (self.talker, self.is_encrypted(), self.priority)
    }

    /// Whether who talks now is encrypted: as its grant said, else as the call's service is.
    fn is_encrypted(&self) -> bool {
        self.talker_encrypted.unwrap_or(self.encrypted)
    }

    /// A PDU of the call named usage marker `marker` (None: none). Whether it's another than it had.
    fn marked(&mut self, marker: Option<u8>) -> bool {
        let marker = marker.or(self.marker);
        std::mem::replace(&mut self.marker, marker) != marker
    }

    fn message(&mut self, kind: MessageType, t: f64) -> Message {
        self.told_s = t;
        let what = match kind {
            MessageType::Grant => "Grant",
            MessageType::UuVGrant => "Unit-to-unit grant",
            MessageType::UuVUpdate => "Unit-to-unit update",
            MessageType::Release => "Call ended",
            _ => "Update",
        };
        let of = if self.group { "TG " } else { "" };
        let by = self.talker.map_or(String::new(), |s| format!(" src {s}"));
        let emergency = self.priority == EMERGENCY;
        let flags = [(self.is_encrypted(), " ENC"), (emergency, " EMERGENCY")].into_iter().filter(|f| f.0).map(|f| f.1).collect::<String>();
        Message {
            kind,
            time_s: t,
            freq_hz: self.freq_hz,
            talkgroup: self.talkgroup,
            source: self.talker.map_or(-1, |s| s as i64),
            encrypted: self.is_encrypted(),
            emergency,
            priority: self.priority,
            voice: Voice::Tetra { slot: self.slot - 1 },
            marker: self.marker,
            meta: format!("{what} {of}{} {}{by} slot {}{flags}", self.talkgroup, freq(self.freq_hz), self.slot),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::cmce::Service;
    use super::super::mac::{Address, Allocation};
    use super::*;

    const INFO: Sysinfo = Sysinfo { main_carrier: 2342, band: 8, offset: 3, secondary: 1, location_area: 401, subscriber_class: 0xffff, services: 0xd75 };

    fn setup(id: u16, tg: u32, slot: u8, priority: u8) -> (Sdu, Pdu) {
        let allocation = Allocation { kind: 0, slots: 1 << (4 - slot), up_down: 3, cell_change: false, carrier: 2342, band_offset: None };
        let sdu = Sdu { to: Address { ssi: Some(tg), usage_marker: Some(16), event_label: None }, encryption: 0, allocation: Some(allocation), body: vec![] };
        let service = Some(Service { circuit: 0, encrypted: false, communication: 1 });
        (sdu, Pdu::Call(Call { kind: CallKind::Setup, id: Some(id), radio: Some(5001), service, priority: Some(priority), encrypted: None, cause: None, one_to_one: false }))
    }
    fn other(kind: CallKind, id: u16, radio: Option<u32>) -> Pdu {
        Pdu::Call(Call { kind, id: Some(id), radio, service: None, priority: None, encrypted: None, cause: None, one_to_one: false })
    }

    /// The network's time is told where it's heard stepping: as a system's time, at the step,
    /// once in [`NETWORK_TIME_S`]; not from sends far apart, or not a step apart.
    #[test]
    fn network_time_is_told_where_it_steps() {
        use super::super::synth::{modulate, site_downlink};
        let rate = 75_000.0;
        let mut s = Site::default();
        s.restart(rate);
        let mut out = Vec::new();
        let t0 = 1000.0;
        s.push(&modulate(&site_downlink(150), rate, 0.0, 0.1), t0, &mut out);
        let (at, sample) = s.carrier().unwrap().cell.clock().unwrap();
        let sync_s = t0 + sample / rate;
        let nt = |steps| NetworkTime { steps, local_offset_min: -300, year: 2026 };
        let told = |s: &mut Site, sends: &[(u32, u64)]| {
            let mut out = Vec::new();
            for &(steps, slot) in sends {
                s.network_time(nt(steps), at.after(slot), t0, &mut out);
            }
            out
        };
        // Twice a second (34 slots of 14.2 ms), a step between the 2nd and 3rd.
        let out = told(&mut s, &[(100, 10), (100, 44), (101, 78), (101, 112)]);
        assert_eq!(out.len(), 1, "{out:?}");
        let m = &out[0];
        let step_s = sync_s + 61.0 * SLOT_S;
        assert!((m.time_s - step_s).abs() < 1e-9, "{} {step_s}", m.time_s);
        assert_eq!(m.system_time_ms, Some((nt(101).unix_ms().unwrap(), true)));
        // Another step within 30 s: not told again.
        assert!(told(&mut s, &[(102, 180), (103, 320), (104, 460)]).is_empty());
        // Sends too far apart, or more than a step apart: no step to time.
        let mut s2 = Site::default();
        s2.restart(rate);
        s2.push(&modulate(&site_downlink(150), rate, 0.0, 0.1), t0, &mut Vec::new());
        assert!(told(&mut s2, &[(100, 10), (101, 200), (103, 230)]).is_empty());
        // A second apart (once a second): the step is no better than half a second, not told.
        assert!(told(&mut s2, &[(104, 300), (105, 371)]).is_empty());
    }

    /// As a live site sent one: four D-SETUPs, then nothing of it but who talks, until its release.
    #[test]
    fn repeats_are_one_call() {
        let (mut s, mut out) = (Site::default(), Vec::new());
        let (sdu, pdu) = setup(301, 2001, 3, 1);
        for k in 0..4 {
            s.signalling(&sdu, Some(&pdu), Some(&INFO), 0.06 * k as f64, &mut out);
        }
        assert_eq!(out.len(), 1);
        let m = &out[0];
        assert_eq!((m.kind, m.talkgroup, m.source, m.freq_hz, m.voice), (MessageType::Grant, 2001, 5001, 858_562_500, Voice::Tetra { slot: 2 }));
        assert!(!m.emergency && !m.encrypted);
        // Another radio is granted the floor.
        out.clear();
        s.signalling(&sdu, Some(&other(CallKind::TxGranted, 301, Some(5002))), Some(&INFO), 2.0, &mut out);
        assert_eq!((out[0].kind, out[0].source), (MessageType::Update, 5002));
        // Released: nothing more of it, and its channel can carry another call.
        s.signalling(&sdu, Some(&other(CallKind::Release, 301, None)), Some(&INFO), 3.0, &mut out);
        assert!(s.calls.is_empty());
    }

    fn connect(id: u16, to: u32, slot: u8, service: Option<Service>) -> (Sdu, Pdu) {
        let (mut sdu, _) = setup(id, to, slot, 1);
        sdu.to.ssi = Some(to);
        (sdu, Pdu::Call(Call { kind: CallKind::Connect, id: Some(id), radio: None, service, priority: None, encrypted: None, cause: None, one_to_one: false }))
    }
    const GROUP: Service = Service { circuit: 0, encrypted: false, communication: 1 };
    const PAIR: Service = Service { circuit: 0, encrypted: false, communication: 0 };

    /// The D-CONNECT to the radio that asked for a group call, before or after the group's D-SETUP,
    /// and both again (a live site sends them within 100 ms): one call, the group's.
    #[test]
    fn a_connect_to_its_caller_is_the_groups_call() {
        for service in [None, Some(GROUP)] {
            for connect_first in [false, true] {
                let (mut s, mut out) = (Site::default(), Vec::new());
                let (to_group, to_radio) = (setup(303, 2003, 3, 1), connect(303, 5003, 3, service));
                let mut order = [&to_group, &to_radio];
                if connect_first {
                    order.reverse();
                }
                for k in 0..8 {
                    let (sdu, pdu) = order[k % 2];
                    let t = 0.02 * k as f64;
                    s.signalling(sdu, Some(pdu), Some(&INFO), t, &mut out);
                    s.follow(t, &mut out);
                }
                let grants: Vec<u32> = out.iter().filter(|m| m.kind == MessageType::Grant).map(|m| m.talkgroup).collect();
                assert_eq!((grants, out.len()), (vec![2003], 1), "{service:?} {connect_first}");
                // Much later, still the group's.
                s.signalling(&to_radio.0, Some(&to_radio.1), Some(&INFO), 5.0, &mut out);
                s.follow(5.5, &mut out);
                assert!(out.iter().all(|m| m.talkgroup == 2003) && s.connecting.is_empty());
            }
        }
    }

    /// No group is named: a call between two radios, at once when the D-CONNECT says so (its
    /// service, or that it was answered); else once late entry would have named one, if it goes on.
    #[test]
    fn a_connect_alone_is_a_call_between_two_radios() {
        for (service, one_to_one, from) in [(Some(PAIR), false, 0.0), (None, true, 0.0), (None, false, 7.0)] {
            let (mut s, mut out) = (Site::default(), Vec::new());
            let (sdu, pdu) = connect(304, 5004, 4, service);
            let Pdu::Call(c) = pdu else { unreachable!() };
            let pdu = Pdu::Call(Call { one_to_one, ..c });
            for k in 0..80 {
                let t = 0.1 * k as f64;
                if k % 10 == 0 {
                    s.signalling(&sdu, Some(&pdu), Some(&INFO), t, &mut out);
                }
                s.follow(t, &mut out);
            }
            assert_eq!((out[0].kind, out[0].talkgroup), (MessageType::UuVGrant, 5004));
            assert!((out[0].time_s - from).abs() < 0.11, "{service:?} {one_to_one} {}", out[0].time_s);
            assert!(out.iter().all(|m| m.talkgroup == 5004 && matches!(m.kind, MessageType::UuVGrant | MessageType::UuVUpdate)));
        }
        // Released while it waits; unheard since, its release missed; or a group's, never named: nothing.
        let (mut s, mut out) = (Site::default(), Vec::new());
        for (id, to, service) in [(305, 5005, None), (306, 5006, Some(GROUP)), (308, 5008, None)] {
            let (sdu, pdu) = connect(id, to, 4, service);
            s.signalling(&sdu, Some(&pdu), Some(&INFO), 0.0, &mut out);
            if id == 305 {
                s.signalling(&sdu, Some(&other(CallKind::Release, id, None)), Some(&INFO), 0.1, &mut out);
            }
        }
        for k in 0..100 {
            s.follow(0.1 * k as f64, &mut out);
        }
        assert!(out.is_empty() && s.calls.is_empty() && s.connecting.is_empty());
    }

    /// The group's first D-SETUP is missed (a weak site), and only its caller's D-CONNECT heard: the
    /// call is the group's, from late entry's D-SETUP, and no other's before.
    #[test]
    fn a_missed_setup_is_made_good() {
        let (mut s, mut out) = (Site::default(), Vec::new());
        let (sdu, pdu) = connect(309, 5009, 3, None);
        for k in 0..60 {
            let t = 0.1 * k as f64;
            if k < 2 {
                s.signalling(&sdu, Some(&pdu), Some(&INFO), t, &mut out);
            }
            if k == 20 {
                // Who talks, meanwhile, names no group.
                s.signalling(&sdu, Some(&other(CallKind::TxGranted, 309, Some(5010))), Some(&INFO), t, &mut out);
            }
            s.follow(t, &mut out);
        }
        assert!(out.is_empty(), "{out:?}");
        let (to_group, setup) = setup(309, 2009, 3, 1);
        s.signalling(&to_group, Some(&setup), Some(&INFO), 5.95, &mut out);
        s.follow(8.0, &mut out);
        let m = &out[0];
        assert_eq!((m.kind, m.freq_hz, m.voice), (MessageType::Grant, 858_562_500, Voice::Tetra { slot: 2 }));
        assert!(out.len() == 1 && out.iter().all(|m| m.talkgroup == 2009), "{out:?}");
        assert!(s.connecting.is_empty() && s.calls.len() == 1);
    }

    /// A radio that registers, or selects a group, is affiliated with it; with one it only scans, it isn't.
    #[test]
    fn radios_join_groups() {
        use super::super::cmce;
        use super::super::mm::tests::{accept, ack};
        let (mut s, mut out) = (Site::default(), Vec::new());
        let (mut sdu, _) = setup(1, 0, 1, 1);
        (sdu.to.ssi, sdu.allocation) = (Some(5008), None);
        for mm in [accept(&[(Some(4), 2001)]), ack(false, &[(Some(3), 2002)]), ack(false, &[(Some(4), 2003)])] {
            let mut sdu_bits = vec![0, 0, 1, 0, 0, 0, 1]; // BL-UDATA, MM
            sdu_bits.extend(mm);
            s.signalling(&sdu, cmce::parse(&sdu_bits).as_ref(), Some(&INFO), 1.0, &mut out);
        }
        let told: Vec<_> = out.iter().map(|m| (m.kind, m.source, m.talkgroup)).collect();
        assert_eq!(told, [(MessageType::Registration, 5008, 0), (MessageType::Affiliation, 5008, 2001), (MessageType::Affiliation, 5008, 2003)]);
        assert!(s.calls.is_empty());
    }

    /// A call given another channel goes on there, under its group; another group's D-SETUP with its identifier is a new call.
    #[test]
    fn a_call_moves_and_its_identifier_is_used_again() {
        let (mut s, mut out) = (Site::default(), Vec::new());
        let (sdu, pdu) = setup(307, 2007, 3, 1);
        s.signalling(&sdu, Some(&pdu), Some(&INFO), 0.0, &mut out);
        let (sdu, pdu) = connect(307, 5007, 4, None);
        s.signalling(&sdu, Some(&pdu), Some(&INFO), 1.0, &mut out);
        let (sdu, pdu) = setup(307, 2008, 4, 1);
        s.signalling(&sdu, Some(&pdu), Some(&INFO), 2.0, &mut out);
        let told: Vec<_> = out.iter().map(|m| (m.kind, m.talkgroup, m.voice.slot().unwrap())).collect();
        assert_eq!(told, [(MessageType::Grant, 2007, 2), (MessageType::Grant, 2007, 3), (MessageType::Grant, 2008, 3)]);
    }

    /// Each late entry is told, as an update; between them nothing is told that the air didn't say, and
    /// what names the call is the call heard of. Its release missed, its identifier is forgotten long after.
    #[test]
    fn late_entry_is_told_and_nothing_between() {
        let (mut s, mut out) = (Site::default(), Vec::new());
        let (sdu, pdu) = setup(302, 2002, 3, 11);
        let mut heard = Vec::new();
        for k in 0..200 {
            let t = 0.1 * k as f64;
            // Late entry at 0, 5 and 10 s, each sent twice; who talks at 2 s, the same radio.
            if k % 50 < 2 && k <= 101 {
                s.signalling(&sdu, Some(&pdu), Some(&INFO), t, &mut out);
            }
            if k == 20 {
                s.signalling(&sdu, Some(&other(CallKind::TxGranted, 302, Some(5001))), Some(&INFO), t, &mut out);
            }
            s.follow(t, &mut out);
            if !s.take_heard().is_empty() {
                heard.push(k);
            }
        }
        let told: Vec<_> = out.iter().map(|m| (m.kind, (m.time_s * 10.0).round() as i32)).collect();
        assert_eq!(told, [(MessageType::Grant, 0), (MessageType::Update, 50), (MessageType::Update, 100)]);
        assert_eq!(heard, [1, 20, 50, 51, 100, 101], "each PDU naming it, heard of");
        assert_eq!(s.take_heard(), []);
        assert_eq!(s.calls.len(), 1, "kept for its identifier");
        s.follow(10.1 + FORGET_S + 0.1, &mut out);
        assert!(s.calls.is_empty() && out.len() == 3, "forgotten, and nothing told of it");
    }

    /// End-to-end encryption, as its basic service information or a D-TX GRANTED says: the call's
    /// messages say so, from then on (the engine's encryption rules take it from there).
    #[test]
    fn encrypted_calls_say_so() {
        let (mut s, mut out) = (Site::default(), Vec::new());
        let (sdu, pdu) = setup(301, 2001, 3, 1);
        let Pdu::Call(c) = pdu else { unreachable!() };
        s.signalling(&sdu, Some(&Pdu::Call(Call { service: Some(Service { circuit: 0, encrypted: true, communication: 1 }), ..c.clone() })), Some(&INFO), 0.0, &mut out);
        let (sdu, pdu) = setup(302, 2002, 4, 1);
        s.signalling(&sdu, Some(&pdu), Some(&INFO), 0.0, &mut out);
        s.signalling(&sdu, Some(&Pdu::Call(Call { kind: CallKind::TxGranted, id: Some(302), encrypted: Some(true), service: None, ..c.clone() })), Some(&INFO), 1.0, &mut out);
        // The next to talk is clear.
        s.signalling(&sdu, Some(&Pdu::Call(Call { kind: CallKind::TxGranted, id: Some(302), encrypted: Some(false), service: None, ..c })), Some(&INFO), 5.0, &mut out);
        let said: Vec<_> = out.iter().map(|m| (m.talkgroup, m.encrypted)).collect();
        assert_eq!(said, [(2001, true), (2002, false), (2002, true), (2002, false)]);
        assert!(out[0].meta.ends_with(" ENC"), "{}", out[0].meta);
    }

    #[test]
    fn four_slots_and_emergencies() {
        let (mut s, mut out) = (Site::default(), Vec::new());
        for slot in 1..=4 {
            let (sdu, pdu) = setup(slot as u16, 100 + slot as u32, slot, if slot == 4 { 15 } else { 5 });
            s.signalling(&sdu, Some(&pdu), Some(&INFO), 0.0, &mut out);
        }
        assert_eq!(out.iter().map(|m| m.voice.slot().unwrap()).collect::<Vec<_>>(), [0, 1, 2, 3]);
        assert_eq!(out.iter().map(|m| m.emergency).collect::<Vec<_>>(), [false, false, false, true]);
    }

    /// No frequency before the cell's SYSINFO; none for a data call, or another cell's channel.
    #[test]
    fn what_isnt_a_voice_call_here_grants_nothing() {
        let (mut s, mut out) = (Site::default(), Vec::new());
        let (mut sdu, pdu) = setup(1, 100, 3, 1);
        s.signalling(&sdu, Some(&pdu), None, 0.0, &mut out);
        sdu.allocation.as_mut().unwrap().cell_change = true;
        s.signalling(&sdu, Some(&pdu), Some(&INFO), 0.0, &mut out);
        let (sdu, pdu) = setup(2, 100, 3, 1);
        let Pdu::Call(mut c) = pdu else { unreachable!() };
        c.service = Some(Service { circuit: 1, encrypted: false, communication: 1 });
        s.signalling(&sdu, Some(&Pdu::Call(c)), Some(&INFO), 0.0, &mut out);
        assert!(out.is_empty() && s.calls.is_empty());
    }

    fn lines(out: &[Message]) -> Vec<&str> {
        out.iter().map(|m| m.meta.as_str()).collect()
    }

    /// Sent several times, told once; after a while, or when it's something else, again.
    #[test]
    fn repeats_are_told_once() {
        use super::super::mm::tests::{accept, ack};
        let (mut s, mut out) = (Site::default(), Vec::new());
        let to = |ssi: u32| setup(301, ssi, 3, 1).0;
        let pdu = |bits: &[u8]| Pdu::Mobility(super::super::mm::Mobility::parse(super::super::mac::Reader::new(bits)).unwrap());
        for t in [0.0, 0.06, 0.2, 1.5] {
            s.signalling(&to(5001), Some(&pdu(&accept(&[(Some(4), 2001)]))), Some(&INFO), t, &mut out);
            s.signalling(&to(5001), Some(&pdu(&ack(false, &[(Some(4), 2001)]))), Some(&INFO), t, &mut out);
        }
        assert_eq!(lines(&out), ["Registration 5001", "Affiliation 5001 → TG 2001"]);
        // It joins another group, and comes straight back; another radio does the same.
        out.clear();
        for (ssi, group, t) in [(5001, 2002, 1.6), (5001, 2001, 1.8), (5001, 2001, 1.9), (5002, 2001, 1.9)] {
            s.signalling(&to(ssi), Some(&pdu(&ack(false, &[(Some(4), group)]))), Some(&INFO), t, &mut out);
        }
        assert_eq!(lines(&out), ["Affiliation 5001 → TG 2002", "Affiliation 5001 → TG 2001", "Affiliation 5002 → TG 2001"]);
        out.clear();
        s.signalling(&to(5001), Some(&pdu(&accept(&[]))), Some(&INFO), 3.1, &mut out);
        assert_eq!(lines(&out), ["Registration 5001"]);
        // Status and short data, without its contents.
        out.clear();
        for t in [4.0, 4.1] {
            for (ssi, pdu) in [
                (5001, Pdu::Status { from: Some(7), status: 40_001 }),
                (5002, Pdu::Status { from: Some(7), status: 40_001 }),
                (5001, Pdu::Status { from: None, status: 0 }),
                (ALL, Pdu::ShortData { from: Some(7), data: super::super::cmce::ShortData::Protocol(2, 88) }),
            ] {
                s.signalling(&to(ssi), Some(&pdu), Some(&INFO), t, &mut out);
            }
        }
        assert_eq!(lines(&out), ["Status 40001 from 7 to 5001", "Status 40001 from 7 to 5002", "Status 0 (emergency) to 5001", "Short data (text, 88 bits) from 7 to all"]);
        assert_eq!((out[0].kind, out[0].source, out[0].talkgroup, out[2].source, out[3].kind), (MessageType::StatusUpdate, 7, 5001, -1, MessageType::MessageUpdate));
    }

    /// Its grant says who talks; it ends once, with why.
    #[test]
    fn a_calls_lines() {
        let (mut s, mut out) = (Site::default(), Vec::new());
        let (sdu, pdu) = setup(301, 2001, 3, EMERGENCY);
        s.signalling(&sdu, Some(&pdu), Some(&INFO), 0.0, &mut out);
        let Pdu::Call(ended) = other(CallKind::Release, 301, None) else { unreachable!() };
        for t in [2.0, 2.1] {
            s.signalling(&sdu, Some(&Pdu::Call(Call { cause: Some(13), ..ended.clone() })), Some(&INFO), t, &mut out);
        }
        assert_eq!(lines(&out), ["Grant TG 2001 858.56250 MHz src 5001 slot 3 EMERGENCY", "Call ended TG 2001 858.56250 MHz src 5001 slot 3 EMERGENCY: timer expired"]);
        assert_eq!((out[1].kind, out[1].talkgroup), (MessageType::Release, 2001));
        // Between two radios.
        out.clear();
        let (sdu, pdu) = connect(302, 5003, 3, Some(PAIR));
        s.signalling(&sdu, Some(&pdu), Some(&INFO), 3.0, &mut out);
        s.signalling(&sdu, Some(&other(CallKind::Release, 302, None)), Some(&INFO), 4.0, &mut out);
        assert_eq!(lines(&out), ["Unit-to-unit grant 5003 858.56250 MHz slot 3", "Call ended 5003 858.56250 MHz slot 3"]);
    }

    /// Neighbours: each told at once, then now and then, and again when its channel changes.
    #[test]
    fn neighbours_are_told() {
        use super::super::mle::tests::broadcast;
        use super::super::synth::CELL;
        let (mut s, mut out) = (Site::default(), Vec::new());
        type Neighbour = (u32, Option<u32>, Option<u32>, Option<u32>);
        let of = |cells: &[Neighbour]| Broadcast::parse(super::super::mac::Reader::new(&broadcast(cells))).unwrap();
        let cells = of(&[(2310, None, None, Some(402)), (2205, Some(0x3ff), Some(7), Some(402))]);
        for t in [0.0, 0.5, 29.0] {
            s.neighbours(&cells, &CELL, &INFO, t, &mut out);
        }
        assert_eq!(lines(&out), ["Adjacent location area 402 main carrier 857.76250 MHz", "Adjacent location area 402 of MCC 310 MNC 7 main carrier 855.13750 MHz"]);
        let at = |mcc, mnc, area| Identity::default().with(IdField::Mcc, mcc).with(IdField::Network, mnc).with(IdField::Site, area);
        assert_eq!((out[0].kind, &out[0].neighbour, out[0].freq_hz), (MessageType::Adjacent, &at(310, 42, 402), 857_762_500));
        assert_eq!(out[1].neighbour, at(310, 7, 402), "another network's, by its MCC and MNC");
        let mut known = crate::trunk::Neighbours::default();
        out.iter().for_each(|m| known.hear(m));
        assert_eq!(known.list().len(), 2);
        out.clear();
        s.neighbours(&of(&[(2311, None, None, Some(402))]), &CELL, &INFO, 29.5, &mut out);
        s.neighbours(&cells, &CELL, &INFO, 31.0, &mut out);
        assert_eq!(out.len(), 3);
    }
}
