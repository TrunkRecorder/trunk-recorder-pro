//! Trunking messages (Trunk Recorder's `TrunkMessage`), and what a P25
//! control channel's messages ([`Osp`]) mean to a recorder: calls granted
//! and in progress, patches, units, the site. Channels resolve on the band
//! plan the parser learns from the air.

use std::collections::BTreeMap;
use std::fmt::Write;

use super::calls::Voice;
use super::identity::{IdField, Identity};
use crate::p25::osp::{Answer, Channel, HarrisMember, Identifier, Msg, Osp, ServiceOptions, MFID_MOTOROLA};

/// A channel table learned from the air (DMR, NXDN, EDACS) as `channel=hz`
/// lines, kept between runs like a band plan.
pub fn table_to_string<K: std::fmt::Display>(t: &BTreeMap<K, u64>) -> String {
    t.iter().map(|(k, hz)| format!("{k}={hz}\n")).collect()
}

/// [`table_to_string`]'s lines read back (the ones that parse).
pub fn table_from_str<K: std::str::FromStr>(s: &str) -> impl Iterator<Item = (K, u64)> + '_ {
    s.lines().filter_map(|line| {
        let (k, hz) = line.split_once('=')?;
        Some((k.trim().parse().ok()?, hz.trim().parse().ok()?))
    })
}

/// The priority a call takes where the air carries none: SmartNet and
/// EDACS grants say nothing of it (SmartNet's talkgroup status bits are
/// encrypted, emergency and patch), and Trunk Recorder gives them this
/// (its SmartNet parser's TGID_DEFAULT_PRIO), so their call JSON reads the same.
pub const UNSAID_PRIORITY: u8 = 3;

/// Whether a carrier carrying code `got` (DMR colour code, NXDN RAN) is
/// its site's: once the site's code `want` is known, the same code; before
/// it is, a `control` carrier of the site's only (any, at a site with none:
/// `has_control` false) — a neighbour on a listed frequency, a stray, isn't.
pub fn site_code<T: PartialEq>(want: Option<T>, got: Option<T>, control: bool, has_control: bool) -> bool {
    match want {
        Some(w) => got == Some(w),
        None => control || !has_control,
    }
}

/// The call last reported on a voice channel (a DMR carrier's slot, an
/// NXDN carrier): its link control or SACCH repeats while it goes on, so it's
/// reported as a grant, then as an update at most each `refresh_s`.
#[derive(Clone, Copy, Debug, Default)]
pub struct LastCall(Option<(u32, u32, f64)>);

/// How long a voice channel's call stays on the dashboard after it was last heard, s.
pub const CALL_SHOW_S: f64 = 3.0;

impl LastCall {
    /// Talkgroup `tg`, talker `src` (0: not said) heard at `t`: report it?
    /// Some(update): yes — `update` when it's the call reported before (the
    /// same talkgroup, its talker or none named) — None: a repeat within
    /// `refresh_s`. The talker is kept when a repeat names none.
    pub fn heard(&mut self, tg: u32, src: u32, t: f64, refresh_s: f64) -> Option<bool> {
        let prev = self.0;
        let repeat = prev.is_some_and(|(g, s, _)| g == tg && (s == src || src == 0));
        if repeat && prev.is_some_and(|(_, _, at)| t - at < refresh_s) {
            return None;
        }
        self.0 = Some((tg, if src != 0 { src } else { prev.map_or(0, |p| p.1) }, t));
        Some(repeat)
    }

    /// The channel's call ended (a terminator, the carrier gone).
    pub fn clear(&mut self) {
        self.0 = None;
    }

    /// Its call heard within [`CALL_SHOW_S`] of `now` (the dashboard's): (talkgroup, talker).
    pub fn shown(&self, now: f64) -> Option<(u32, u32)> {
        self.0.filter(|l| now - l.2 < CALL_SHOW_S).map(|l| (l.0, l.1))
    }
}

/// A channel of a [`ChannelTable`], for the dashboard: its number (a DMR or
/// LTR LCN, an NXDN channel), frequency, and where that came from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChannelEntry {
    pub number: u32,
    pub hz: u64,
    /// From the config's table (else learned from the air).
    pub configured: bool,
}

/// A site's channel numbers' frequencies (DMR LCNs, NXDN channels): the
/// config's, which stand, and what the air taught, kept between runs.
#[derive(Clone, Debug, Default)]
pub struct ChannelTable {
    configured: BTreeMap<u32, u64>,
    learned: BTreeMap<u32, u64>,
}

impl ChannelTable {
    pub fn new(configured: BTreeMap<u32, u64>) -> Self {
        ChannelTable { configured, learned: BTreeMap::new() }
    }

    /// Channel `n`'s frequency: the config's, else the air's.
    pub fn resolve(&self, n: u32) -> Option<u64> {
        self.configured.get(&n).or_else(|| self.learned.get(&n)).copied()
    }

    /// Channel `n`'s frequency was learned (the config doesn't have it).
    pub fn is_learned(&self, n: u32) -> bool {
        self.learned.contains_key(&n) && !self.configured.contains_key(&n)
    }

    /// What the air taught, beyond the config.
    pub fn learned(&self) -> impl Iterator<Item = (u32, u64)> + '_ {
        self.learned.iter().filter(|(n, _)| !self.configured.contains_key(n)).map(|(&n, &hz)| (n, hz))
    }

    /// The air says channel `n` is on `hz` (a grant's voice came up there, a
    /// channel announced): learned, unless the config has it or it already
    /// is so. A frequency is one channel: what said otherwise is dropped.
    /// Whether that's news.
    pub fn learn(&mut self, n: u32, hz: u64) -> bool {
        if self.configured.contains_key(&n) || self.learned.get(&n) == Some(&hz) {
            return false;
        }
        self.learned.retain(|_, h| *h != hz);
        self.learned.insert(n, hz);
        true
    }

    /// Every channel it knows, in number order: the config's, then (beyond it) the air's.
    pub fn entries(&self) -> Vec<ChannelEntry> {
        let mut out: Vec<ChannelEntry> = self.configured.iter().map(|(&number, &hz)| ChannelEntry { number, hz, configured: true }).collect();
        out.extend(self.learned().map(|(number, hz)| ChannelEntry { number, hz, configured: false }));
        out.sort_by_key(|c| c.number);
        out
    }

    /// What was learned, to keep: `channel=hz` lines ([`table_to_string`]).
    pub fn saved(&self) -> String {
        table_to_string(&self.learned)
    }

    /// A kept table read back, each entry learned as the air would teach it.
    pub fn load(&mut self, s: &str) {
        for (n, hz) in table_from_str(s) {
            self.learn(n, hz);
        }
    }
}

/// What the air says something is, now and then and sometimes wrongly (an EDACS LCN's frequency, an LTR
/// repeater's LCN): votes for each answer, weighted; one is taken once it has `min` and twice any other's.
#[derive(Clone, Debug)]
pub struct Votes<K, V> {
    votes: BTreeMap<(K, V), f32>,
    min: f32,
}

impl<K: Ord + Copy, V: Ord + Copy> Votes<K, V> {
    pub fn new(min: f32) -> Self {
        Votes { votes: BTreeMap::new(), min }
    }

    /// `weight` votes that `k` is `v`.
    pub fn add(&mut self, k: K, v: V, weight: f32) {
        *self.votes.entry((k, v)).or_default() += weight;
    }

    /// What `k` is, once one answer has enough votes and twice any other's.
    pub fn winner(&self, k: K) -> Option<V> {
        let mut v: Vec<(f32, V)> = self.votes.iter().filter(|&(&(x, _), _)| x == k).map(|(&(_, v), &n)| (n, v)).collect();
        v.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        let &(best, answer) = v.first()?;
        (best >= self.min && best >= 2.0 * v.get(1).map_or(0.0, |x| x.0)).then_some(answer)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MessageType {
    Grant,
    Status,
    Update,
    ControlChannel,
    Registration,
    Deregistration,
    Affiliation,
    SysId,
    Acknowledge,
    Location,
    PatchAdd,
    PatchDelete,
    DataGrant,
    UuAnsReq,
    UuVGrant,
    UuVUpdate,
    /// A telephone interconnect call (`talkgroup` and `source` the radio).
    PhoneGrant,
    PhoneUpdate,
    CallAlert,
    /// A radio's status (`source`, to `talkgroup` the unit it's for).
    StatusUpdate,
    /// A radio's short message (as [`MessageType::StatusUpdate`]).
    MessageUpdate,
    /// A neighbouring site (`wacn`, `sys_id`, `rfss`, `site`, its control
    /// channel `freq_hz`) a radio could move to.
    Adjacent,
    /// A request refused (`source` the unit that asked; `talkgroup` a group call's group).
    Deny,
    /// A request waiting for its turn (as [`MessageType::Deny`]).
    Queued,
    /// A radio's emergency button (`source`, on `talkgroup`).
    EmergencyAlarm,
    /// A call ended (`talkgroup` its group, or the radio it's to).
    Release,
    /// The site's base station ID (`callsign`).
    BaseStationId,
    #[default]
    Unknown,
}

impl MessageType {
    /// A voice call's grant (`update`: one repeated for a call going on),
    /// for a talkgroup (`group`) or between two radios.
    pub fn voice(group: bool, update: bool) -> MessageType {
        match (group, update) {
            (true, false) => MessageType::Grant,
            (true, true) => MessageType::Update,
            (false, false) => MessageType::UuVGrant,
            (false, true) => MessageType::UuVUpdate,
        }
    }
}

impl MessageType {
    pub fn as_str(self) -> &'static str {
        use MessageType::*;
        match self {
            Grant => "grant",
            Status => "status",
            Update => "update",
            ControlChannel => "control_channel",
            Registration => "registration",
            Deregistration => "deregistration",
            Affiliation => "affiliation",
            SysId => "sysid",
            Acknowledge => "acknowledge",
            Location => "location",
            PatchAdd => "patch_add",
            PatchDelete => "patch_delete",
            DataGrant => "data_grant",
            UuAnsReq => "uu_ans_req",
            UuVGrant => "uu_v_grant",
            UuVUpdate => "uu_v_update",
            PhoneGrant => "phone_grant",
            PhoneUpdate => "phone_update",
            CallAlert => "call_alert",
            StatusUpdate => "status_update",
            MessageUpdate => "message_update",
            Adjacent => "adjacent",
            Deny => "deny",
            Queued => "queued",
            EmergencyAlarm => "emergency_alarm",
            Release => "release",
            BaseStationId => "base_station_id",
            Unknown => "unknown",
        }
    }
}

impl Message {
    /// The radio and what this message says it did, when it says one did: the one rule for which
    /// control channel messages are unit events (the `unit` topic, the radio registry). A grant for
    /// a talkgroup is a call's, and isn't one.
    pub fn unit_what(&self) -> Option<(u32, trunk_recorder_plugin::UnitWhat)> {
        use trunk_recorder_plugin::UnitWhat;
        let what = match self.kind {
            MessageType::Registration => UnitWhat::Registration,
            MessageType::Deregistration => UnitWhat::Deregistration,
            MessageType::Affiliation => UnitWhat::Affiliation,
            MessageType::Acknowledge => UnitWhat::Acknowledge,
            MessageType::Location => UnitWhat::Location,
            MessageType::DataGrant => UnitWhat::DataGrant,
            MessageType::UuAnsReq => UnitWhat::AnswerRequest,
            MessageType::UuVGrant | MessageType::PhoneGrant => UnitWhat::PrivateCall,
            MessageType::CallAlert => UnitWhat::CallAlert,
            MessageType::EmergencyAlarm => UnitWhat::EmergencyAlarm,
            _ => return None,
        };
        // (A message that names no radio, or radio 0, says nothing of one.)
        u32::try_from(self.source).ok().filter(|&u| u != 0).map(|unit| (unit, what))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Patch {
    pub sg: u32,
    pub ga: [u32; 3],
}

/// Frequencies in Hz (0 = unresolved); `source` −1 when the message has none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    pub kind: MessageType,
    /// Seconds of air since the source started (sample clock, not wall time).
    pub time_s: f64,
    pub freq_hz: u64,
    pub talkgroup: u32,
    pub source: i64,
    /// A grant sent again for radios joining late (DMR Tier III's Late Entry): its `source` can go on
    /// being the radio that set the call up, whoever talks by then.
    pub late_entry: bool,
    pub encrypted: bool,
    pub emergency: bool,
    pub duplex: bool,
    pub mode: bool,
    pub priority: u8,
    /// A grant's (or update's): what the call's voice is on.
    pub voice: Voice,
    /// TETRA: the usage marker its voice is sent under ([`super::calls::Call::marker`]).
    pub marker: Option<u8>,
    pub sys_id: u32,
    pub wacn: u32,
    pub nac: u16,
    pub rfss: u32,
    pub site: u32,
    pub patch: Option<Patch>,
    /// NXDN: the site's (or carrier's) RAN.
    pub ran: Option<u8>,
    pub opcode: u8,
    /// Motorola: the site's callsign (its CW ID), from its base station ID.
    pub callsign: Option<String>,
    /// P25 SYNC_BCST: the system's time as it sent this, Unix ms (to its
    /// 7.5 ms micro-slot), and whether the system vouches for it (IST clear).
    pub system_time_ms: Option<(i64, bool)>,
    /// Standalone packet-data GPS: attributed by the packet header, without a voice call.
    pub position: Option<crate::position::Position>,
    /// [`MessageType::Adjacent`]: the neighbouring site's address, in the fields its kind's sites state
    /// ([`super::identity::site_fields`]).
    pub neighbour: Identity,
    /// Human-readable summary, as Trunk Recorder logs it.
    pub meta: String,
}

/// A neighbouring site a control channel announces: its address, as a site's own identity is written
/// (P25 its WACN, System ID, RFSS and site, another system's for a neighbouring system; NXDN its system
/// and site; LTR-Net its site; TETRA its MCC, network and location area), and its control channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdjacentSite {
    pub identity: trunk_recorder_plugin::SiteIdentity,
    pub freq_hz: u64,
}

/// The neighbouring sites a control channel has announced
/// ([`MessageType::Adjacent`] with a channel), each once by its address.
#[derive(Clone, Debug, Default)]
pub struct Neighbours(BTreeMap<Identity, u64>);

impl Neighbours {
    /// Takes `m`'s neighbour, if it announces one whose channel resolved.
    pub fn hear(&mut self, m: &Message) {
        if m.kind == MessageType::Adjacent && m.freq_hz != 0 && !m.neighbour.is_empty() {
            self.0.insert(m.neighbour.clone(), m.freq_hz);
        }
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
    pub fn list(&self) -> Vec<AdjacentSite> {
        self.0.iter().map(|(id, &freq_hz)| AdjacentSite { identity: id.to_site(), freq_hz }).collect()
    }
}


/// A date and time to the micro-slot (7.5 ms; 8000 a minute) as Unix ms,
/// None when a field is out of range. P25's system time is UTC (its local
/// offset is sent apart).
pub(crate) fn unix_ms(y: u16, mo: u8, d: u8, h: u8, mi: u8, us: u16) -> Option<i64> {
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || us >= 8000 {
        return None;
    }
    // Days from 1970-01-01 (H. Hinnant's days_from_civil).
    let (y, m) = (if mo <= 2 { y as i64 - 1 } else { y as i64 }, mo as i64);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(((days * 24 + h as i64) * 60 + mi as i64) * 60_000 + us as i64 * 15 / 2)
}

/// What a deny or queued response's service type (the request's opcode)
/// asked for: the standard's ISPs (AABC-D Annex D), or Motorola's (AABH §4.2).
fn service_name(service: u8, mfid: u8) -> String {
    match (mfid, service) {
        (MFID_MOTOROLA, 0x00) => "supergroup voice".into(),
        (MFID_MOTOROLA, s) => format!("Motorola service 0x{s:02x}"),
        (_, 0x00) => "group voice".into(),
        (_, 0x04) => "unit-to-unit voice".into(),
        (_, 0x05) => "unit-to-unit answer".into(),
        (_, 0x08..=0x0a) => "telephone".into(),
        (_, 0x10..=0x14) => "data".into(),
        (_, 0x18) => "status update".into(),
        (_, 0x1c) => "message update".into(),
        (_, 0x1f) => "call alert".into(),
        (_, 0x28) => "affiliation".into(),
        (_, 0x2c) => "registration".into(),
        (_, s) => format!("service 0x{s:02x}"),
    }
}

/// Whether a service type is for a group, so a response's additional
/// information is the call's options and group (AABC-D §6.2.5, AABH §4.4.6).
fn group_service(service: u8) -> bool {
    matches!(service, 0x00 | 0x11)
}

/// Why a request was refused: the standard's reasons (AABC-D Annex B), or
/// (`own`) Motorola's.
fn deny_reason(r: u8, own: bool) -> String {
    let s = match (own, r) {
        (true, 0x00) => "secure request on a clear supergroup",
        (true, 0x01) => "clear request on a secure supergroup",
        (true, _) => return format!("reason 0x{r:02x}"),
        (_, 0x10) => "requesting unit not valid",
        (_, 0x11) => "requesting unit not authorized",
        (_, 0x12) => "requesting unit not registered with its home",
        (_, 0x20) => "target unit not valid",
        (_, 0x21) => "target unit not authorized",
        (_, 0x22) => "the radio failed authentication",
        (_, 0x23) => "the system failed authentication",
        (_, 0x24) => "the radio couldn't be authenticated",
        (_, 0x25) => "target unit not registered with its home",
        (_, 0x26) => "target unit's home unknown",
        (_, 0x27) => "target unit unavailable",
        (_, 0x2f) => "target unit refused the call",
        (_, 0x30) => "target group not valid",
        (_, 0x31) => "target group not authorized",
        (_, 0x40) => "invalid dialing",
        (_, 0x41) => "telephone number not authorized",
        (_, 0x42) => "PSTN not valid",
        (_, 0x50) => "call timeout",
        (_, 0x51) => "landline terminated the call",
        (_, 0x52) => "subscriber unit terminated the call",
        (_, 0x53) => "no network resources",
        (_, 0x54) => "no RF resources",
        (_, 0x55) => "already being set up by another party",
        (_, 0x5f) => "call preempted",
        (_, 0x60) => "site access denied",
        // $61-$EF are the system's own; these two are Motorola's.
        (_, 0x67) => "PTT collide",
        (_, 0x77) => "PTT bonk",
        (_, 0xf0) => "call options not valid for the service",
        (_, 0xf1) => "protection option not valid",
        (_, 0xf2) => "duplex option not valid",
        (_, 0xf3) => "circuit or packet mode not valid",
        (_, 0xff) => "system doesn't support the service",
        _ => return format!("reason 0x{r:02x}"),
    };
    s.into()
}

/// Why a request was queued (AABC-D Annex C).
fn queued_reason(r: u8) -> String {
    match r {
        0x10 => "requesting unit busy in another service".into(),
        0x20 => "target unit busy in another service".into(),
        0x2f => "target unit queued the call".into(),
        0x30 => "target group already active".into(),
        0x40 => "no channel free".into(),
        0x41 => "no telephone line free".into(),
        0x42 => "no data channel free".into(),
        0x50 => "a superseding service is active".into(),
        _ => format!("reason 0x{r:02x}"),
    }
}

/// An extended function (AABC-D Table 2.3.15-1, AABH Table 4-2).
fn extended_function(class: u8, operand: u8, args: u32, mfid: u8) -> String {
    match (class, operand) {
        (0x00, 0x00) => "radio check".into(),
        (0x00, 0x7d) => "radio detach".into(),
        (0x00, 0x7e) => "radio uninhibit".into(),
        (0x00, 0x7f) => "radio inhibit".into(),
        (0x00, 0x80) => "radio check acknowledged".into(),
        (0x00, 0xfd) => "radio detach acknowledged".into(),
        (0x00, 0xfe) => "radio uninhibit acknowledged".into(),
        (0x00, 0xff) => "radio inhibit acknowledged".into(),
        // Arguments are top-justified (AABH §4.4.5): the group in octets 0-1.
        (0x02, 0x00) if mfid == MFID_MOTOROLA => format!("regrouped onto supergroup {}", args >> 8),
        (0x02, 0x01) if mfid == MFID_MOTOROLA => format!("regroup on supergroup {} cancelled", args >> 8),
        (0x02, 0x00) => "dynamic regroup".into(),
        (0x02, 0x01) => "regroup cancelled".into(),
        _ => format!("extended function class 0x{class:02x} operand 0x{operand:02x} args 0x{args:06x}"),
    }
}

/// An encryption algorithm ID, by name.
fn algid_name(algid: u8) -> String {
    match crate::p25::crypt::algid_name(algid) {
        "unknown" => format!("ALGID 0x{algid:02x}"),
        n => n.into(),
    }
}

/// A frequency a message names ([`crate::mhz`]); "? MHz" when it couldn't be worked out.
pub(crate) fn freq(hz: u64) -> String {
    if hz == 0 { "? MHz".into() } else { crate::mhz(hz as f64) }
}

/// A P25 system's band plan: each channel identifier's, as IDEN_UP* gives it.
/// It almost never changes, and a corrupted block passes its CRC-16 now and
/// then: one unlike what's known is taken when it's sent again the same, with
/// nothing else said of that identifier between. An identifier not known yet
/// is taken at once: until it is, its channels' grants can't be followed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BandPlan {
    known: BTreeMap<u8, Identifier>,
    /// Those last heard unlike what's known, by identifier.
    doubted: BTreeMap<u8, Identifier>,
}

impl BandPlan {
    /// `i` was heard. Whether it's the identifier's now.
    pub fn hear(&mut self, i: Identifier) -> bool {
        let doubted = self.doubted.remove(&i.iden);
        if self.known.get(&i.iden).is_none_or(|k| *k == i) || doubted == Some(i) {
            self.known.insert(i.iden, i);
            return true;
        }
        self.doubted.insert(i.iden, i);
        false
    }

    pub fn get(&self, iden: u8) -> Option<&Identifier> {
        self.known.get(&iden)
    }

    /// Those known, in identifier order.
    pub fn identifiers(&self) -> impl ExactSizeIterator<Item = &Identifier> {
        self.known.values()
    }

    pub fn is_empty(&self) -> bool {
        self.known.is_empty()
    }
}

/// One per system: what its control channel says ([`Osp`]), as
/// [`Message`]s. Learns the band plan (IDEN_UP*) and the site's system
/// (NET_STS_BCST) from the air; the band plan can also be preloaded (see
/// [`P25Parser::bandplan_to_string`]).
#[derive(Default, Clone)]
pub struct P25Parser {
    pub plan: BandPlan,
    /// The site's (WACN, System ID): a band plan for another system's
    /// channels (an extended IDEN_UP_TDMA naming it) isn't this one's.
    system: Option<(u32, u16)>,
    /// Other systems' band plans, by (WACN, System ID): a site sends a
    /// neighbouring system's so radios can find its control channel
    /// (ADJ_STS_BCST_UNC names it in that system's plan). Until the site's
    /// network status says which system it is, its own is here too.
    others: BTreeMap<(u32, u16), BandPlan>,
}

impl P25Parser {
    /// A channel's carrier frequency (0: its band plan unknown yet) and, on a
    /// TDMA carrier, its slot.
    pub fn resolve(&self, ch: Channel) -> (u64, Option<u8>) {
        Self::resolve_on(&self.plan, ch)
    }

    /// [`Self::resolve`] on `plan`: this system's or another's.
    fn resolve_on(plan: &BandPlan, ch: Channel) -> (u64, Option<u8>) {
        match plan.get(ch.iden()) {
            Some(i) => {
                let (hz, slot) = i.resolve(ch);
                (hz, (i.slots > 1).then_some(slot))
            }
            None => (0, None),
        }
    }

    /// The band plan of system (WACN, System ID), when heard: this one's, or
    /// one the site sent for a neighbouring system.
    fn plan_of(&self, system: (u32, u16)) -> Option<&BandPlan> {
        if Some(system) == self.system {
            Some(&self.plan)
        } else {
            self.others.get(&system)
        }
    }

    pub fn channel_to_hz(&self, ch: Channel) -> u64 {
        self.resolve(ch).0
    }

    /// The band plan as text (one identifier per line), to persist between
    /// runs: it almost never changes, and without it a grant heard before the
    /// next IDEN broadcast can't be followed.
    pub fn bandplan_to_string(&self) -> String {
        let mut s = String::new();
        for t in self.plan.identifiers() {
            let _ = writeln!(s, "{} {} {} {} {} {} {}", t.iden, t.tx_offset_hz, t.spacing_hz, t.base_hz, (t.slots > 1) as u8, t.slots, t.bandwidth_hz as f64 / 1000.0);
        }
        s
    }
    pub fn bandplan_from_str(&mut self, s: &str) {
        for line in s.lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 6 {
                continue;
            }
            let p = |i: usize| f.get(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
            let iden = p(0) as u8;
            let slots = (p(5) as u8).max(1);
            self.plan.hear(Identifier { iden, tx_offset_hz: p(1) as i64, spacing_hz: p(2) as u64, base_hz: p(3) as u64, slots, bandwidth_hz: (p(6) * 1000.0) as u32, system: None });
        }
    }

    /// A message's channel: its frequency and TDMA slot.
    fn on(&self, m: &mut Message, ch: Channel) {
        let (hz, slot) = self.resolve(ch);
        m.freq_hz = hz;
        m.voice = slot.map_or(Voice::P25, |slot| Voice::P25Tdma { slot });
    }

    /// What a control channel message means. `nac` from its frame's NID.
    pub fn parse(&mut self, o: &Osp, nac: u16, time_s: f64) -> Vec<Message> {
        let mut m = Message { time_s, opcode: o.opcode, nac, source: -1, ..Default::default() };
        let mut out = Vec::new();
        let opts = |m: &mut Message, o: ServiceOptions| {
            m.emergency = o.emergency();
            m.encrypted = o.protected();
            m.duplex = o.duplex();
            m.mode = o.packet();
            m.priority = o.priority();
        };
        let slot = |m: &Message| m.voice.slot().map_or(String::new(), |s| format!(" slot {s}"));
        let enc = |m: &Message| if m.encrypted { " ENC" } else { "" };
        match &o.msg {
            Msg::GroupVoiceGrant { opts: so, ch, group, source, .. } => {
                opts(&mut m, *so);
                self.on(&mut m, *ch);
                (m.kind, m.talkgroup, m.source) = (MessageType::Grant, *group as u32, *source as i64);
                m.meta = format!("Grant TG {} {} src {}{}{}", m.talkgroup, freq(m.freq_hz), m.source, slot(&m), enc(&m));
            }
            Msg::GroupVoiceUpdate { calls } | Msg::MotPatchUpdate { calls } => {
                let what = if matches!(o.msg, Msg::MotPatchUpdate { .. }) { "Patch update SG" } else { "Update TG" };
                for &(ch, group) in calls {
                    let mut u = m.clone();
                    self.on(&mut u, ch);
                    (u.kind, u.talkgroup) = (MessageType::Update, group as u32);
                    u.meta = format!("{what} {group} {}{}", freq(u.freq_hz), slot(&u));
                    out.push(u);
                }
                return out;
            }
            Msg::GroupVoiceUpdateExplicit { opts: so, ch, group, .. } => {
                opts(&mut m, *so);
                self.on(&mut m, *ch);
                (m.kind, m.talkgroup) = (MessageType::Update, *group as u32);
                m.meta = format!("Explicit update TG {} {}{}{}", m.talkgroup, freq(m.freq_hz), slot(&m), enc(&m));
            }
            Msg::UnitVoiceGrant { opts: so, ch, target, source, .. } | Msg::UnitVoiceUpdate { opts: so, ch, target, source, .. } => {
                if let Some(so) = so {
                    opts(&mut m, *so);
                }
                self.on(&mut m, *ch);
                let grant = matches!(o.msg, Msg::UnitVoiceGrant { .. });
                m.kind = if grant { MessageType::UuVGrant } else { MessageType::UuVUpdate };
                (m.talkgroup, m.source) = (*target, *source as i64);
                m.meta = format!("Unit-to-unit {} {source} → {target} {}{}{}", if grant { "grant" } else { "update" }, freq(m.freq_hz), slot(&m), enc(&m));
            }
            Msg::UnitAnswerRequest { opts: so, target, source } => {
                opts(&mut m, *so);
                (m.kind, m.talkgroup, m.source) = (MessageType::UuAnsReq, *target, *source as i64);
                m.meta = format!("Unit-to-unit answer request {source} → {target}");
            }
            Msg::PhoneGrant { opts: so, ch, timer_ds, unit, .. } | Msg::PhoneUpdate { opts: so, ch, timer_ds, unit, .. } => {
                opts(&mut m, *so);
                self.on(&mut m, *ch);
                let grant = matches!(o.msg, Msg::PhoneGrant { .. });
                m.kind = if grant { MessageType::PhoneGrant } else { MessageType::PhoneUpdate };
                (m.talkgroup, m.source) = (*unit, *unit as i64);
                let timer = if *timer_ds > 0 { format!(" for {:.1} s", *timer_ds as f64 / 10.0) } else { String::new() };
                m.meta = format!("Telephone {} unit {unit} {}{}{timer}{}", if grant { "grant" } else { "update" }, freq(m.freq_hz), slot(&m), enc(&m));
            }
            Msg::PhoneAnswerRequest { digits, target } => {
                m.source = *target as i64;
                m.meta = format!("Telephone call for unit {target}{}", if digits.is_empty() { String::new() } else { format!(" from {digits}") });
            }
            Msg::DataGrant { opts: so, ch, target, .. } => {
                opts(&mut m, *so);
                self.on(&mut m, *ch);
                (m.kind, m.source) = (MessageType::DataGrant, *target as i64);
                m.meta = format!("Data grant unit {target} {}", freq(m.freq_hz));
            }
            Msg::Acknowledge { service, source, target } => {
                (m.kind, m.source) = (MessageType::Acknowledge, *target as i64);
                let from = source.map_or(String::new(), |s| format!(" from {s}"));
                m.meta = format!("Acknowledge {} for unit {target}{from}", service_name(*service, o.mfid));
            }
            Msg::Queued { service, reason, info, target } | Msg::Denied { service, reason, info, target, .. } => {
                let deny = matches!(o.msg, Msg::Denied { .. });
                m.kind = if deny { MessageType::Deny } else { MessageType::Queued };
                m.source = *target as i64;
                let group = info.filter(|_| group_service(*service)).map(|i| i & 0xffff);
                m.talkgroup = group.unwrap_or(0);
                let why = match o.msg {
                    Msg::Denied { own_reason, .. } => deny_reason(*reason, own_reason),
                    _ => queued_reason(*reason),
                };
                let on = group.map_or(String::new(), |g| format!(" on TG {g}"));
                m.meta = format!("{} {} for unit {target}{on}: {why}", if deny { "Denied" } else { "Queued" }, service_name(*service, o.mfid));
            }
            Msg::ExtendedFunction { class, operand, args, target } => {
                m.source = *target as i64;
                m.meta = format!("Unit {target}: {}", extended_function(*class, *operand, *args, o.mfid));
            }
            Msg::CallAlert { target, source } => {
                (m.kind, m.talkgroup, m.source) = (MessageType::CallAlert, *target, *source as i64);
                m.meta = format!("Call alert {source} → {target}");
            }
            Msg::StatusUpdate { status, target, source } => {
                (m.kind, m.talkgroup, m.source) = (MessageType::StatusUpdate, *target, *source as i64);
                m.meta = format!("Status from {source} to {target}: user 0x{:02x} unit 0x{:02x}", status >> 8, status & 0xff);
            }
            Msg::MessageUpdate { message, target, source } => {
                (m.kind, m.talkgroup, m.source) = (MessageType::MessageUpdate, *target, *source as i64);
                m.meta = format!("Message from {source} to {target}: 0x{message:04x}");
            }
            Msg::StatusQuery { target, .. } | Msg::AffiliationQuery { target, .. } | Msg::RegistrationCommand { target, .. } => {
                m.source = *target as i64;
                m.meta = format!("{} unit {target}", o.msg.alias());
            }
            Msg::Affiliation { answer, group, target, .. } => {
                (m.talkgroup, m.source) = (*group as u32, *target as i64);
                if *answer == Answer::Accept {
                    m.kind = MessageType::Affiliation;
                }
                m.meta = format!("Affiliation {target} → TG {group}{}", refused(*answer));
            }
            Msg::LocationRegistration { answer, group, rfss, site, target } => {
                (m.talkgroup, m.source) = (*group as u32, *target as i64);
                if *answer == Answer::Accept {
                    m.kind = MessageType::Location;
                }
                m.meta = format!("Location registration {target} TG {group} at {rfss}-{site}{}", refused(*answer));
            }
            Msg::Registration { answer, unit, id, .. } => {
                m.source = *unit as i64;
                if *answer == Answer::Accept {
                    m.kind = MessageType::Registration;
                }
                let home = if id != unit { format!(" (ID {id})") } else { String::new() };
                m.meta = format!("Registration {unit}{home}{}", refused(*answer));
            }
            Msg::Deregistration { id, .. } => {
                (m.kind, m.source) = (MessageType::Deregistration, *id as i64);
                m.meta = format!("Deregistration {id}");
            }
            Msg::Identifier(i) => {
                let kind = if i.slots > 1 { format!(", {} slots", i.slots) } else { String::new() };
                m.meta = format!("IDEN {}: base {}, step {} Hz{kind}", i.iden, freq(i.base_hz), i.spacing_hz);
                let heard = Identifier { system: None, ..*i };
                let taken = if i.system.is_none() || i.system == self.system {
                    self.plan.hear(heard)
                } else {
                    let (w, s) = i.system.unwrap_or_default();
                    m.meta += &format!(" for system {w:x}.{s:x}: not this one's");
                    self.others.entry((w, s)).or_default().hear(heard)
                };
                if !taken {
                    m.meta += ": unlike the one known, used if it's sent again";
                }
            }
            Msg::RfssStatus { site: s, networked } => {
                self.on(&mut m, s.ch);
                (m.kind, m.sys_id, m.rfss, m.site) = (MessageType::SysId, s.sys_id as u32, s.rfss as u32, s.site as u32);
                m.meta = format!("RFSS status sysid {:x} rfss {} site {} CC {}{}", s.sys_id, s.rfss, s.site, freq(m.freq_hz), if *networked { "" } else { " (site trunking)" });
            }
            Msg::NetworkStatus(s) => {
                // Whether or not the channel resolves: the WACN is what lets
                // the site lock (and a band plan for this system) through.
                let wacn = s.wacn.unwrap_or(0);
                self.system = Some((wacn, s.sys_id));
                // Its band plan, if sent before this said whose it was.
                if let Some(t) = self.others.remove(&(wacn, s.sys_id)) {
                    for &i in t.identifiers() {
                        self.plan.hear(i);
                    }
                }
                self.on(&mut m, s.ch);
                (m.kind, m.wacn, m.sys_id) = (MessageType::Status, wacn, s.sys_id as u32);
                m.meta = format!("Network status wacn {wacn:x} sysid {:x} CC {}", s.sys_id, freq(m.freq_hz));
            }
            Msg::AdjacentStatus { site: s, own_plan, conventional, failed, valid, .. } => {
                // Its WACN: the extended forms say it; the short ADJ_STS_BCST
                // is this site's, which its network status says.
                let own = self.system.map(|(w, _)| w);
                let wacn = s.wacn.or(own);
                let mut at = Identity::default().with(IdField::SysId, s.sys_id as u32).with(IdField::Rfss, s.rfss as u32).with(IdField::Site, s.site as u32);
                at.set_opt(IdField::Wacn, wacn);
                m.neighbour = at;
                // Its channel: on this system's band plan, or (ADJ_STS_BCST_UNC)
                // on its own system's, when the site has sent that.
                if *own_plan {
                    self.on(&mut m, s.ch);
                } else if let Some(plan) = wacn.and_then(|w| self.plan_of((w, s.sys_id))) {
                    m.freq_hz = Self::resolve_on(plan, s.ch).0;
                }
                let mut flags = String::new();
                for (on, f) in [(*conventional, " conventional"), (*failed, " failed"), (!*valid, " unverified"), (wacn.is_none(), " (WACN not heard yet)")] {
                    if on {
                        flags += f;
                    }
                }
                // A site radios can move to: a trunked one that is up, by its
                // whole address (not until its WACN is known: else it would be
                // another neighbour once it is).
                if !conventional && !failed && wacn.is_some() {
                    m.kind = MessageType::Adjacent;
                }
                let of = wacn.filter(|&w| Some(w) != own).map_or(String::new(), |w| format!(" of WACN {w:x}"));
                m.meta = format!("Adjacent site {:x}.{} {}{of} CC {}{flags}", s.sys_id, s.rfss, s.site, freq(m.freq_hz));
            }
            Msg::SecondaryControl { rfss, site, channels } => {
                for c in channels {
                    let mut u = m.clone();
                    self.on(&mut u, c.ch);
                    u.meta = format!("Secondary CC rfss {rfss} site {site}: {}", freq(u.freq_hz));
                    if u.freq_hz != 0 {
                        u.kind = MessageType::ControlChannel;
                    }
                    out.push(u);
                }
                return out;
            }
            Msg::SyncBroadcast { synced, time, time_valid } => {
                m.system_time_ms = time.and_then(|(y, mo, d, h, mi, us)| unix_ms(y, mo, d, h, mi, us)).map(|ms| (ms, *time_valid));
                let when = time.map_or(String::new(), |(y, mo, d, h, mi, us)| format!(", {y}-{mo:02}-{d:02} {h:02}:{mi:02}:{:06.3}", us as f64 * 0.0075));
                m.meta = format!("TDMA sync broadcast: traffic channels {}synced{when}{}", if *synced { "" } else { "not " }, if time.is_some() && !*time_valid { " (marked not valid)" } else { "" });
            }
            Msg::MotPatchAdd { sg, groups } | Msg::MotPatchDelete { sg, groups } => {
                let add = matches!(o.msg, Msg::MotPatchAdd { .. });
                m.kind = if add { MessageType::PatchAdd } else { MessageType::PatchDelete };
                let p = Patch { sg: *sg as u32, ga: groups.map(u32::from) };
                m.meta = format!("Moto patch {} sg {}: {} {} {}", if add { "add" } else { "delete" }, p.sg, p.ga[0], p.ga[1], p.ga[2]);
                m.patch = Some(p);
            }
            Msg::MotPatchGrant { protected, ch, sg, source, .. } => {
                self.on(&mut m, *ch);
                (m.kind, m.encrypted, m.talkgroup, m.source) = (MessageType::Grant, *protected, *sg as u32, *source as i64);
                m.meta = format!("Patch grant SG {sg} {} src {source}{}{}", freq(m.freq_hz), slot(&m), enc(&m));
            }
            Msg::MotEmergencyAlarm { group, source } => {
                (m.kind, m.emergency, m.talkgroup, m.source) = (MessageType::EmergencyAlarm, true, *group as u32, *source as i64);
                m.meta = format!("Emergency alarm from {source} on TG {group}");
            }
            Msg::MotBaseStationId { callsign, ch } => {
                self.on(&mut m, *ch);
                m.kind = MessageType::BaseStationId;
                // (None: the station is identified another way, as by Morse code on that channel.)
                m.meta = if callsign.is_empty() { format!("Base station ID {}, no call sign", freq(m.freq_hz)) } else { format!("Base station ID {callsign} {}", freq(m.freq_hz)) };
                m.callsign = Some(callsign.clone()).filter(|c| !c.is_empty());
            }
            Msg::HarrisRegroup { simulselect, sg, member, activate, key_id } => {
                let what = if *simulselect { "simulselect" } else { "patch" };
                let sg = *sg as u32;
                match *member {
                    HarrisMember::Talkgroup { group, algid } => {
                        let tg = group as u32;
                        m.kind = if *activate { MessageType::PatchAdd } else { MessageType::PatchDelete };
                        m.patch = Some(Patch { sg, ga: [tg, tg, tg] });
                        m.encrypted = algid != 0 && algid != 0x80;
                        let enc = if m.encrypted { format!(" {} key 0x{key_id:04x}", algid_name(algid)) } else { String::new() };
                        m.meta = format!("L3Harris {what} {} sg {sg} TG {tg}{enc}", if *activate { "add" } else { "delete" });
                    }
                    // A radio regrouped onto the supergroup: no talkgroup patched.
                    HarrisMember::Unit(unit) => {
                        m.source = unit as i64;
                        m.meta = format!("L3Harris {what} sg {sg}: unit {unit} {}", if *activate { "joins" } else { "leaves" });
                    }
                }
            }
            Msg::Protected => m.meta = format!("Protected opcode 0x{:02x}{}", o.opcode, mfid(o)),
            Msg::Other(name) => m.meta = format!("{name}{}", mfid(o)),
            Msg::Unknown => m.meta = format!("Opcode 0x{:02x}{}", o.opcode, mfid(o)),
        }
        out.push(m);
        out
    }
}

/// A refused answer, for the log.
fn refused(a: Answer) -> String {
    if a == Answer::Accept { String::new() } else { format!(" {}", a.name()) }
}

fn mfid(o: &Osp) -> String {
    if o.standard() { String::new() } else { format!(" mfid 0x{:02x}", o.mfid) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One rule for a carrier being its site's: its code once known; before,
    /// a control carrier only (any, at a site with none).
    #[test]
    fn a_carrier_is_the_sites_by_its_code() {
        assert!(site_code(Some(5u8), Some(5), false, true) && !site_code(Some(5u8), Some(6), true, true));
        assert!(site_code(None::<u8>, Some(6), true, true), "a control carrier, before the code is known");
        assert!(!site_code(None::<u8>, Some(6), false, true), "not another carrier");
        assert!(site_code(None::<u8>, Some(6), false, false), "at a site with no control channel, any");
    }

    /// A voice channel's call: a grant first, an update for it at most each
    /// refresh, a repeat between dropped, its talker kept when unnamed.
    #[test]
    fn a_voice_channels_call_is_reported_once_and_refreshed() {
        let mut l = LastCall::default();
        assert_eq!(l.heard(100, 7, 0.0, 1.0), Some(false), "new: a grant");
        assert_eq!(l.heard(100, 0, 0.5, 1.0), None, "a repeat");
        assert_eq!(l.heard(100, 0, 1.2, 1.0), Some(true), "refreshed: an update");
        assert_eq!(l.shown(2.0), Some((100, 7)), "its talker kept");
        assert_eq!(l.heard(200, 8, 1.3, 1.0), Some(false), "another call");
        assert_eq!(l.shown(1.3 + CALL_SHOW_S + 0.1), None);
    }

    /// One rule for a site's channel table: the config stands, a frequency
    /// is one channel, and a kept table is read back by the same rule.
    #[test]
    fn a_channel_table_learns_one_frequency_per_channel() {
        let mut t = ChannelTable::new([(1, 452_175_000)].into_iter().collect());
        assert!(!t.learn(1, 460_000_000), "the config's stands");
        assert!(t.learn(2, 452_275_000) && !t.learn(2, 452_275_000));
        assert!(t.learn(3, 452_275_000), "the same frequency, another channel");
        assert_eq!((t.resolve(2), t.resolve(3), t.is_learned(1)), (None, Some(452_275_000), false));
        let mut kept = ChannelTable::new([(1, 452_175_000)].into_iter().collect());
        kept.load("2=452275000\n3=452275000\n1=999\n");
        assert_eq!(kept.learned().collect::<Vec<_>>(), [(3, 452_275_000)], "deduplicated as heard, the config's left alone");
        assert_eq!(kept.saved(), "3=452275000\n");
    }

    /// SYNC_BCST's time to the micro-slot, as Unix ms (checked against Python's UTC calendar).
    #[test]
    fn system_time_as_unix_ms() {
        assert_eq!(unix_ms(2026, 10, 16, 12, 34, 6789), Some(1_792_154_090_917));
        assert_eq!(unix_ms(2000, 2, 29, 0, 0, 0), Some(951_782_400_000));
        assert_eq!(unix_ms(2036, 2, 7, 6, 28, 2133), Some(2_085_978_495_997));
        assert_eq!(unix_ms(2099, 12, 31, 23, 59, 7999), Some(4_102_444_799_992));
        assert_eq!(unix_ms(2026, 13, 1, 0, 0, 0), None);
        assert_eq!(unix_ms(2026, 1, 1, 0, 0, 8000), None);
    }
    use crate::p25::osp::from_tsbk;

    /// Opcode `op` from manufacturer `mfid`, with `fields` (octets 2..10), through `p`.
    fn parse(p: &mut P25Parser, op: u8, mfid: u8, fields: [u8; 8]) -> Vec<Message> {
        let mut blk = [0u8; 12];
        blk[0] = 0x80 | op;
        blk[1] = mfid;
        blk[2..10].copy_from_slice(&fields);
        p.parse(&from_tsbk(&blk), 0x443, 0.0)
    }
    fn msg(op: u8, mfid: u8, fields: [u8; 8]) -> Message {
        parse(&mut P25Parser::default(), op, mfid, fields).pop().unwrap()
    }

    /// IDEN_UP 1: base 851.00625 MHz, 6.25 kHz steps; IDEN_UP_TDMA 2: 2 slots
    /// per 12.5 kHz carrier from 769.00625 MHz.
    fn with_band_plan() -> P25Parser {
        let mut p = P25Parser::default();
        let base = (851_006_250u32 / 5).to_be_bytes();
        parse(&mut p, 0x3d, 0, [0x10, 0x00, 0x00, 50, base[0], base[1], base[2], base[3]]);
        let base = (769_006_250u32 / 5).to_be_bytes();
        parse(&mut p, 0x33, 0, [0x23, 0x00, 0x00, 100, base[0], base[1], base[2], base[3]]);
        p
    }

    #[test]
    fn iden_then_grant_resolves_frequency() {
        let mut p = with_band_plan();
        assert_eq!(p.channel_to_hz(Channel(0x1000 | 100)), 851_006_250 + 100 * 6250);
        let m = parse(&mut p, 0x00, 0, [0x00, 0x10, 100, 0x01, 0x01, 0x0a, 0x0b, 0x0c]).pop().unwrap();
        assert_eq!((m.kind, m.freq_hz, m.talkgroup, m.source, m.voice.tdma()), (MessageType::Grant, 851_631_250, 0x0101, 0x0a0b0c, false));
    }

    /// AABC-D Figure 4.2.5-1 has no service options: a channel iden of 0xC
    /// doesn't make a unit-to-unit call emergency and encrypted.
    #[test]
    fn a_unit_to_unit_grant_has_no_options() {
        let m = msg(0x04, 0, [0xc0, 0x01, 0x04, 0x05, 0x06, 0x01, 0x02, 0x03]);
        assert_eq!((m.kind, m.source, m.talkgroup, m.encrypted, m.emergency, m.priority), (MessageType::UuVGrant, 0x010203, 0x040506, false, false, 0));
    }

    /// Two calls on the two slots of one TDMA carrier are two calls.
    #[test]
    fn an_update_names_both_slots_of_a_carrier() {
        let mut p = with_band_plan();
        let ms = parse(&mut p, 0x02, 0, [0x20, 0x02, 0x01, 0x01, 0x20, 0x03, 0x02, 0x02]);
        let got: Vec<_> = ms.iter().map(|m| (m.talkgroup, m.freq_hz, m.voice.slot().unwrap_or(0))).collect();
        assert_eq!(got, [(0x0101, 769_018_750, 0), (0x0202, 769_018_750, 1)]);
    }

    /// AABC-D §2.3.9.2: slot = channel MOD slots per carrier (4 on a type 4 carrier).
    #[test]
    fn a_four_slot_carriers_slot() {
        let mut p = P25Parser::default();
        parse(&mut p, 0x33, 0, [0x34, 0x00, 0x00, 100, 0, 0, 0, 1]);
        assert_eq!(p.resolve(Channel(0x3000 | 7)), (5 + 12_500, Some(3)));
    }

    /// A site whose band plan comes only in the extended IDEN_UP_TDMA (for
    /// its own WACN and System ID): its network status, though its channel
    /// can't be resolved yet, says which system it is, and the plan is taken.
    #[test]
    fn network_status_before_the_band_plan() {
        let mut p = P25Parser::default();
        let m = parse(&mut p, 0x3b, 0, [0x12, 0xbe, 0xe0, 0x09, 0xef, 0x10, 0x01, 0x70]).pop().unwrap();
        assert_eq!((m.kind, m.wacn, m.sys_id, m.freq_hz), (MessageType::Status, 0xbee00, 0x9ef, 0));
        let iden = |sys: u16| {
            let mut h = crate::p25::mbt::tests::ambtc_header(0x33, [0x11, 0xbe, 0xe0], [0x00 | (sys >> 8) as u8, sys as u8]);
            h[2] = 0;
            crate::p25::osp::from_mbt(&crate::p25::mbt::Mbt { header: h, data: vec![0x09, 0x15, 0x75, 0x62, 0xcb, 0x00, 0x32, 0] })
        };
        p.parse(&iden(0x3a9), 0x443, 0.0);
        assert!(p.plan.is_empty(), "another system's");
        p.parse(&iden(0x9ef), 0x443, 0.0);
        assert_eq!(p.channel_to_hz(Channel(0x1000)), 762_006_250);
    }

    /// The band plan before the network status: kept aside, then taken
    /// once the network status says it's this system's.
    #[test]
    fn the_band_plan_before_the_network_status() {
        let mut p = P25Parser::default();
        let mut h = crate::p25::mbt::tests::ambtc_header(0x33, [0x11, 0xbe, 0xe0], [0x09, 0xef]);
        h[2] = 0;
        p.parse(&crate::p25::osp::from_mbt(&crate::p25::mbt::Mbt { header: h, data: vec![0x09, 0x15, 0x75, 0x62, 0xcb, 0x00, 0x32, 0] }), 0x443, 0.0);
        assert!(p.plan.is_empty(), "whose it is not known yet");
        parse(&mut p, 0x3b, 0, [0x12, 0xbe, 0xe0, 0x09, 0xef, 0x10, 0x01, 0x70]);
        assert_eq!(p.channel_to_hz(Channel(0x1000)), 762_006_250);
    }

    /// A neighbouring system's control channel (ADJ_STS_BCST_UNC) is in that
    /// system's band plan, which the site sends too.
    #[test]
    fn a_neighbouring_systems_control_channel_by_its_band_plan() {
        let mut p = P25Parser::default();
        parse(&mut p, 0x3b, 0, [0x12, 0xbe, 0xe0, 0x03, 0xa9, 0x10, 0x01, 0x70]);
        let mbt = |op: u8, addr: [u8; 3], tail: [u8; 2], data: Vec<u8>| {
            let mut h = crate::p25::mbt::tests::ambtc_header(op, addr, tail);
            h[2] = 0;
            crate::p25::osp::from_mbt(&crate::p25::mbt::Mbt { header: h, data })
        };
        let unc = mbt(0x3e, [0x12, 0x29, 0x54], [1, 1], vec![0x10, 0x00, 0x10, 0x00, 0x70, 0xbe, 0xe0, 0x00, 0, 0, 0, 0]);
        let m = p.parse(&unc, 0x443, 0.0).pop().unwrap();
        let p25 = |wacn, sys_id, rfss, site| Identity::default().with(IdField::Wacn, wacn).with(IdField::SysId, sys_id).with(IdField::Rfss, rfss).with(IdField::Site, site);
        assert_eq!((m.kind, &m.neighbour, m.freq_hz), (MessageType::Adjacent, &p25(0xbee00, 0x954, 1, 1), 0), "its band plan not heard yet");
        p.parse(&mbt(0x33, [0x11, 0xbe, 0xe0], [0x09, 0x54], vec![0x09, 0x15, 0x75, 0x62, 0xcb, 0x00, 0x32, 0]), 0x443, 0.0);
        assert!(p.plan.is_empty(), "not this system's");
        assert_eq!(p.parse(&unc, 0x443, 0.0).pop().unwrap().freq_hz, 762_006_250);
    }

    /// SCCB_EXP is one channel: Channel (T), then Channel (R), the FNE's receive (not another CC).
    #[test]
    fn sccb_exp_is_one_control_channel() {
        let mut p = with_band_plan();
        let ms = parse(&mut p, 0x29, 0, [1, 7, 0x10, 0x05, 0, 0x10, 0x06, 0x70]);
        let ccs: Vec<u64> = ms.iter().filter(|m| m.kind == MessageType::ControlChannel).map(|m| m.freq_hz).collect();
        assert_eq!(ccs, [851_006_250 + 5 * 6250]);
    }

    /// A refused location registration (RV 3) is not an affiliation.
    #[test]
    fn a_refused_location_registration() {
        assert_eq!(msg(0x2b, 0, [0x00, 0x01, 0x01, 1, 7, 0x0a, 0x0b, 0x0c]).kind, MessageType::Location);
        assert_eq!(msg(0x2b, 0, [0x03, 0x01, 0x01, 1, 7, 0x0a, 0x0b, 0x0c]).kind, MessageType::Unknown);
    }

    /// A neighbour radios can move to; a failed or conventional one isn't,
    /// nor (ADJ_STS_BCST names no WACN) one before the site's WACN is heard.
    #[test]
    fn adjacent_sites() {
        let mut p = with_band_plan();
        let adj = [0x12, 0x33, 0xa9, 1, 7, 0x10, 0x01, 0x70];
        assert_ne!(parse(&mut p, 0x3c, 0, adj).pop().unwrap().kind, MessageType::Adjacent, "its WACN not heard yet");
        parse(&mut p, 0x3b, 0, [0x12, 0xbe, 0xe0, 0x03, 0xa9, 0x10, 0x01, 0x70]);
        let m = parse(&mut p, 0x3c, 0, adj).pop().unwrap();
        let at = Identity::default().with(IdField::Wacn, 0xbee00).with(IdField::SysId, 0x3a9).with(IdField::Rfss, 1).with(IdField::Site, 7);
        assert_eq!((m.kind, &m.neighbour, m.freq_hz), (MessageType::Adjacent, &at, 851_012_500));
        assert_ne!(parse(&mut p, 0x3c, 0, [0x12, 0x73, 0xa9, 1, 7, 0x10, 0x01, 0x70]).pop().unwrap().kind, MessageType::Adjacent);
        assert_ne!(parse(&mut p, 0x3c, 0, [0x12, 0xb3, 0xa9, 1, 7, 0x10, 0x01, 0x70]).pop().unwrap().kind, MessageType::Adjacent);
    }

    #[test]
    fn telephone_calls() {
        let mut p = with_band_plan();
        let m = parse(&mut p, 0x08, 0, [0x04, 0x10, 0x01, 0x02, 0x58, 0x0a, 0x0b, 0x0c]).pop().unwrap();
        assert_eq!((m.kind, m.talkgroup, m.source, m.freq_hz), (MessageType::PhoneGrant, 0x0a0b0c, 0x0a0b0c, 851_012_500));
        assert!(m.meta.ends_with("for 60.0 s"), "{}", m.meta);
    }

    #[test]
    fn l3harris_regroups_name_talkgroups_or_radios() {
        // Patch, talkgroup target, activate: TG 101 (ALGID 0x80, clear) into supergroup 65101.
        let m = msg(0x30, 0xa4, [0x60, 0xfe, 0x4d, 0x00, 0x00, 0x80, 0x00, 0x65]);
        assert_eq!((m.kind, m.patch.map(|p| (p.sg, p.ga[0])), m.encrypted), (MessageType::PatchAdd, Some((65101, 101)), false));
        // AES-256, key 0x0123, deactivate.
        let m = msg(0x30, 0xa4, [0x40, 0xfe, 0x4d, 0x01, 0x23, 0x84, 0x00, 0x65]);
        assert_eq!((m.kind, m.encrypted), (MessageType::PatchDelete, true));
        assert!(m.meta.contains("AES-256 key 0x0123"), "{}", m.meta);
        // A radio target (G clear): unit 0x800065 joins; nothing is patched.
        let m = msg(0x30, 0xa4, [0x20, 0xfe, 0x4d, 0x00, 0x00, 0x80, 0x00, 0x65]);
        assert_eq!((m.kind, m.patch, m.source), (MessageType::Unknown, None, 0x800065));
    }

    #[test]
    fn motorola_control_messages() {
        // Patch delete: TG 101 leaves supergroup 2001.
        let m = msg(0x01, 0x90, [0x07, 0xd1, 0x00, 0x65, 0, 0, 0, 0]);
        assert_eq!((m.kind, m.patch.map(|p| (p.sg, p.ga))), (MessageType::PatchDelete, Some((2001, [101, 0, 0]))));
        // Emergency alarm: unit 0x123456 on TG 0x0101.
        let m = msg(0x0a, 0x90, [0, 0, 0, 0x01, 0x01, 0x12, 0x34, 0x56]);
        assert_eq!((m.kind, m.source, m.talkgroup, m.emergency), (MessageType::EmergencyAlarm, 0x123456, 0x0101, true));
        // Base station ID "WQAB123": each character − 43, six bits apiece.
        let cs = b"WQAB123";
        let bits = cs.iter().fold(0u64, |a, &c| a << 6 | (c - 43) as u64) << 6; // and an empty eighth
        let mut f = [0u8; 8];
        f[..6].copy_from_slice(&bits.to_be_bytes()[2..]);
        let m = msg(0x0b, 0x90, f);
        assert_eq!((m.kind, m.callsign.as_deref()), (MessageType::BaseStationId, Some("WQAB123")));
        // Extended function: unit 0x0a0b0c regrouped onto supergroup 2001 (arguments top-justified).
        let m = msg(0x04, 0x90, [0x02, 0x00, 0x07, 0xd1, 0x00, 0x0a, 0x0b, 0x0c]);
        assert!(m.meta.ends_with("regrouped onto supergroup 2001"), "{}", m.meta);
    }

    #[test]
    fn deny_and_queued_responses() {
        // Standard deny: group voice on TG 0x0101 for unit 0x123456, target group not authorized.
        let m = msg(0x27, 0, [0x80, 0x31, 0x00, 0x01, 0x01, 0x12, 0x34, 0x56]);
        assert_eq!((m.kind, m.source, m.talkgroup), (MessageType::Deny, 0x123456, 0x0101));
        assert!(m.meta.ends_with("target group not authorized"), "{}", m.meta);
        // AIV clear: no talkgroup, whatever the octets say.
        let m = msg(0x27, 0, [0x00, 0x31, 0x00, 0x01, 0x01, 0x12, 0x34, 0x56]);
        assert_eq!(m.talkgroup, 0);
        // Motorola's own reason (RC set): a clear request on a secure supergroup.
        let m = msg(0x07, 0x90, [0x80, 0x01, 0x00, 0x01, 0x01, 0x12, 0x34, 0x56]);
        assert!(m.kind == MessageType::Deny && m.meta.ends_with("clear request on a secure supergroup"), "{}", m.meta);
        // Queued, no channel free.
        let m = msg(0x21, 0, [0x80, 0x40, 0x00, 0x01, 0x01, 0x12, 0x34, 0x56]);
        assert!(m.kind == MessageType::Queued && m.meta.ends_with("no channel free"), "{}", m.meta);
    }

    #[test]
    fn a_protected_message_is_not_read() {
        let mut blk = [0u8; 12];
        blk[0] = 0xc0; // last block, protected: GRP_V_CH_GRANT's arguments are encrypted
        blk[2..10].copy_from_slice(&[0x00, 0x10, 100, 0x01, 0x01, 0x0a, 0x0b, 0x0c]);
        let m = with_band_plan().parse(&from_tsbk(&blk), 0x443, 0.0).pop().unwrap();
        assert_eq!(m.kind, MessageType::Unknown);
    }

    #[test]
    fn the_band_plan_persists() {
        let p = with_band_plan();
        let mut q = P25Parser::default();
        q.bandplan_from_str(&p.bandplan_to_string());
        assert_eq!(q.plan, p.plan);
    }

    /// Channel 1's frequency after each of `sent` (each an IDEN_UP of identifier 1 at that base, × 5 Hz).
    fn channel_after(p: &mut P25Parser, sent: &[u32]) -> Vec<u64> {
        let mut after = |&base: &u32| {
            let b = base.to_be_bytes();
            parse(p, 0x3d, 0, [0x16, 0x45, 0xa0, 0x32, b[0], b[1], b[2], b[3]]);
            p.channel_to_hz(Channel(0x1001))
        };
        sent.iter().map(&mut after).collect()
    }

    /// A corrupted IDEN_UP that passes its CRC put grants on a frequency the
    /// site doesn't have (436 MHz on a 700 MHz one, #515) until the next good one.
    #[test]
    fn a_band_plan_unlike_the_one_known_is_taken_when_its_sent_again() {
        const GOOD: u32 = 851_006_250 / 5;
        const BAD: u32 = 436_250_000 / 5;
        const WORSE: u32 = 99_350_000 / 5;
        let (good, bad) = (851_012_500, 436_256_250);
        let mut p = P25Parser::default();
        assert_eq!(channel_after(&mut p, &[GOOD, BAD, GOOD, BAD, WORSE, BAD]), [good; 6], "never twice in a row");
        assert_eq!(channel_after(&mut p, &[BAD]), [bad], "sent again: the site's plan changed");
        // The first heard of an identifier is used at once; were it the corrupted one, the site's own soon replaces it.
        let mut p = P25Parser::default();
        assert_eq!(channel_after(&mut p, &[BAD, GOOD, GOOD]), [bad, bad, good]);
        // One kept from an earlier run is known, whatever's heard first now.
        let mut q = P25Parser::default();
        q.bandplan_from_str(&p.bandplan_to_string());
        assert_eq!(channel_after(&mut q, &[BAD, GOOD]), [good; 2]);
        // Nor does a doubted one stay in what's kept.
        channel_after(&mut p, &[BAD]);
        assert_eq!(p.bandplan_to_string(), q.bandplan_to_string());
    }
}
