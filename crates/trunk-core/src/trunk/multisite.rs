//! Multi-site: a call heard on several sites of one system is saved once.
//!
//! The config says which sites are one system ([`super::engine::SystemConfig::sites`]).
//! Copies of a call are the same talkgroup (or the same radio called, unit
//! to unit) granted on different sites of a system within [`TWIN_WINDOW_S`]
//! of each other.
//!
//! Unlike Trunk Recorder (record the first grant, ignore the rest), every
//! copy is recorded and the best kept once the last one ends — so a site
//! that fades mid-call, or whose voice channel falls outside every source,
//! doesn't cost the call. Best: the most cleanly decoded audio; a site the
//! talkgroup prefers (its row's, else its system's) wins while its copy holds
//! [`PREFERRED_SHARE`] of that.
//!
//! Live audio comes from one site at a time, for each talkgroup of a system
//! ([`MultiSite::audio_lead`]), however the sites happen to divide it into
//! calls: one may keep a channel through a conversation while another gives
//! each transmission its own.
//!
//! However many copies there are, it's one call to the world: [`MultiSite`]
//! tells its start, changes and end, and nothing else does.
//!
//! A copy is dropped only when one saved holds all of it ([`Kept::holds`]);
//! anything else is saved too: better a duplicate than a transmission lost.
//! With conversation mode off ([`super::calls::CallConfig::conversation`]) a
//! call is one transmission, so that's decided transmission by transmission:
//! sites that keep a channel through a conversation and sites that give
//! each transmission its own are matched alike.

use std::collections::HashMap;

use trunk_recorder_plugin::{CallCopy, CopyFate, NotSaved};

use super::calls::{Call, CallId};
use super::engine::Event;
use super::recorded::Recorded;
use super::tally::FrameCount;


/// Grants for one call reach each site's control channel at nearly the same time.
pub const TWIN_WINDOW_S: f64 = 3.0;
/// A preferred site's copy is kept while it has this share of the best copy's clean audio.
pub const PREFERRED_SHARE: f64 = 0.9;
/// Live audio stays with one site until it has been quiet this long.
const LEAD_HOLD_S: f64 = 0.5;
/// A call's copies wait no longer than this, after its last one ended, for
/// another call's copies that may hold them ([`MultiSite::conclude`]).
pub const SAVE_WAIT_S: f64 = 30.0;

/// What live audio is one site at a time for: a system's talkgroup, or the radio called.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LiveKey {
    system: u16,
    talkgroup: u32,
    unit_to_unit: bool,
}

impl LiveKey {
    pub fn of(c: &Call) -> LiveKey {
        LiveKey { system: c.system, talkgroup: c.talkgroup, unit_to_unit: c.unit_to_unit }
    }
}

/// The site a talkgroup's live audio comes from, and when it last gave some.
#[derive(Clone, Copy, Debug)]
struct Lead {
    site: u16,
    last_s: f64,
}

impl Lead {
    /// Is it `site`'s to give at `now_s`: its own, or free, the lead having gone quiet?
    fn lets(self, site: u16, now_s: f64) -> bool {
        self.site == site || now_s - self.last_s > LEAD_HOLD_S
    }
}

/// When a copy was heard: from its grant to its last audio or update.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub start_s: f64,
    pub end_s: f64,
}

impl Span {
    pub fn of(c: &Call) -> Span {
        Span { start_s: c.start_s, end_s: c.last_update_s.max(c.last_audio_s).max(c.start_s) }
    }

    /// Begun at nearly the same time: grants reach each site at once.
    pub fn starts_with(self, o: Span) -> bool {
        (self.start_s - o.start_s).abs() <= TWIN_WINDOW_S
    }

    /// From the first of `stretches` to the last; None: there are none.
    fn over(stretches: &[Span]) -> Option<Span> {
        stretches.first().zip(stretches.last()).map(|(a, b)| Span { start_s: a.start_s, end_s: b.end_s })
    }

    /// Takes in all of `o` (give or take [`TWIN_WINDOW_S`] at either end).
    pub fn holds(self, o: Span) -> bool {
        self.holds_within(o, TWIN_WINDOW_S)
    }

    /// Takes in all of `o`, give or take `slack_s` at either end.
    pub fn holds_within(self, o: Span, slack_s: f64) -> bool {
        o.start_s >= self.start_s - slack_s && o.end_s <= self.end_s + slack_s
    }
}

/// Copies of the same audio, on a system's sites, start and end within
/// this of each other (they're decoded off one clock).
pub const AUDIO_SLACK_S: f64 = super::record::TRANSMISSION_GAP_S;

/// When a copy was heard, as far as it's known yet: what [`SoFar::could_hold`] weighs before
/// [`Kept::holds`] can.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SoFar {
    /// Its audio's span ([`SoFar::audio`]), else its call's.
    span: Span,
    /// That of the voice another must have to hold it ([`Held::voice`]; one still going: its audio). None: none yet.
    voice: Option<Span>,
    audio: bool,
    /// It may go on: its end is no bound yet.
    open: bool,
}

impl SoFar {
    /// A copy ended, as it's weighed ([`Held::heard`]).
    pub fn ended(h: &Held) -> SoFar {
        SoFar { span: h.heard(), voice: Span::over(&h.voice), audio: h.audio.is_some(), open: false }
    }

    /// A copy still going: from its grant to its audio so far (none yet: its grant alone, as
    /// its audio may begin any time).
    pub fn going(c: &Call) -> SoFar {
        let audio = c.last_audio_s > 0.0;
        let span = Span { start_s: c.start_s, end_s: if audio { c.last_audio_s.max(c.start_s) } else { c.start_s } };
        SoFar { span, voice: audio.then_some(span), audio, open: true }
    }

    /// Could a copy heard over this come to hold one heard over `o` ([`Kept::holds`]), as far
    /// as both are heard yet? Begun by the time `o` was (give or take [`TWIN_WINDOW_S`]), and
    /// `o`'s voice heard no later than this ended: give or take [`AUDIO_SLACK_S`] where both have
    /// some, [`TWIN_WINDOW_S`] else (as [`Kept::holds`] weighs them). One still going has no
    /// end yet. The one answer to whether a copy waits for another ([`MultiSite::conclude`]).
    pub fn could_hold(self, o: SoFar) -> bool {
        let (o, slack) = match o.voice {
            Some(voice) if self.audio => (voice, AUDIO_SLACK_S),
            _ => (o.span, TWIN_WINDOW_S),
        };
        self.span.start_s <= o.start_s + TWIN_WINDOW_S && (self.open || o.end_s <= self.span.end_s + slack)
    }
}

/// A copy saved, as the others are weighed against it.
pub struct Kept {
    pub call: Call,
    /// The call it was saved for, by the id the world knows it by (its record's `call_num`).
    pub call_num: CallId,
    clean_s: f64,
    heard: Span,
    stretches: Vec<Span>,
    talkers: Vec<u32>,
}

impl Kept {
    pub fn of(h: &Held) -> Kept {
        Kept::saved_for(h, h.call.id)
    }

    /// [`Kept::of`], saved for call `call_num` (the id its record names).
    pub fn saved_for(h: &Held, call_num: CallId) -> Kept {
        Kept { call: h.call.clone(), call_num, clean_s: h.clean_s(), heard: h.heard(), stretches: h.stretches.clone(), talkers: h.talkers() }
    }

    /// `h` is a duplicate of this: another site's copy of the same
    /// talkgroup's same audio, every stretch of voice it decoded heard while
    /// this was hearing audio too ([`Held::voice`], within [`AUDIO_SLACK_S`]:
    /// not what it couldn't decode, such as a burst read as voice seconds after
    /// the transmission, or its last part too weak to make out, #451),
    /// decoded no better (but for [`PREFERRED_SHARE`], as [`pick`] has it).
    /// A copy of what this missed (a transmission it didn't have, a part it
    /// lost to a fade) isn't. Whom each site's control channel named is no
    /// part of it: a talkgroup is one talker at a time, and a site that
    /// hears poorly names the next talker's grant early (#231). Nor is how
    /// long it went on mentioning the channel afterwards, nor which call
    /// each was grouped in (saved copies of other calls are weighed too:
    /// [`Recent`]). With no audio on this, or none decoded on `h`: the same talkers (those
    /// known on both, [`Held::talkers`]) granted within [`TWIN_WINDOW_S`].
    pub fn holds(&self, h: &Held) -> bool {
        let (a, b) = (&self.call, &h.call);
        let same = if self.stretches.is_empty() || h.voice.is_empty() {
            let theirs = h.talkers();
            self.heard.holds_within(h.heard(), TWIN_WINDOW_S) && (self.talkers.is_empty() || theirs.iter().all(|t| self.talkers.contains(t)))
        } else {
            h.voice.iter().all(|&s| self.stretches.iter().any(|k| k.holds_within(s, AUDIO_SLACK_S)))
        };
        a.site != b.site
            && (a.system, a.talkgroup, a.unit_to_unit) == (b.system, b.talkgroup, b.unit_to_unit)
            && same
            && self.clean_s >= h.clean_s() * PREFERRED_SHARE
    }
}

/// The copies saved lately, of every call: a copy grouped with another
/// call than its own (sites whose calls begin and end out of step) is still
/// found to be a duplicate of one saved ([`Kept::holds`]).
#[derive(Default)]
pub struct Recent {
    kept: Vec<Kept>,
}

impl Recent {
    /// The one saved that holds `h`, if any. Those that couldn't hold a copy begun
    /// [`TWIN_WINDOW_S`] before `h` (a margin for copies concluded out of order) are forgotten:
    /// ended more than [`SoFar::could_hold`]'s slack before that.
    pub fn holding(&mut self, h: &Held) -> Option<&Kept> {
        let start_s = h.heard().start_s;
        self.kept.retain(|k| k.heard.end_s + TWIN_WINDOW_S > start_s - TWIN_WINDOW_S);
        self.kept.iter().find(|k| k.holds(h))
    }

    pub fn push(&mut self, k: Kept) {
        self.kept.push(k);
    }
}

/// A copy's recording, held until its twins end.
#[derive(Clone, Debug)]
pub struct Held {
    pub call: Call,
    pub rec: Recorded,
    /// Where it was recorded.
    pub on: super::record::RecordedOn,
    /// When its audio was heard, from the first to the last (none: it has none).
    pub(crate) audio: Option<Span>,
    /// When its audio was heard, each stretch ([`super::record::Transmissions::stretches`]).
    pub(crate) stretches: Vec<Span>,
    /// The same of only the audio that is voice decoded as sent ([`super::frames::CallFrames::decoded_in`]).
    pub(crate) voice: Vec<Span>,
    /// Its site is the one preferred for its call ([`MultiSite::conclude`]'s `prefers`).
    pub preferred: bool,
}

impl Held {
    /// Call `call`'s recording `rec`, made `on`: as it ended, before it's trimmed.
    pub fn new(call: Call, rec: Recorded, on: super::record::RecordedOn) -> Held {
        let mut h = Held { call, rec, on, audio: None, stretches: Vec::new(), voice: Vec::new(), preferred: false };
        h.weigh(|_| true);
        h
    }

    /// When its audio was heard, the pieces (sample ranges) `keep` takes.
    fn weigh(&mut self, keep: impl Fn(usize) -> bool) {
        let spans = |v: Vec<(f64, f64)>| v.into_iter().map(|(start_s, end_s)| Span { start_s, end_s }).collect::<Vec<_>>();
        let Recorded { tx, frames, audio, .. } = &self.rec;
        self.stretches = spans(tx.stretches_where(|at| keep(at.start)));
        self.voice = spans(tx.stretches_where(|at| keep(at.start) && frames.decoded_in(&at, audio.len())));
        self.audio = Span::over(&self.stretches);
    }

    /// [`Held::new`], trimmed to what the saved call will have (`min_tx_s`: its system's shortest transmission
    /// kept), as it is weighed against other copies and saved: trunked or conventional, once.
    pub fn ended(call: Call, rec: Recorded, on: super::record::RecordedOn, min_tx_s: f64) -> Held {
        let mut h = Held::new(call, rec, on);
        h.trim(min_tx_s);
        h
    }

    /// When it was heard: its audio's first to last, else (none) its call's
    /// grant to last mention ([`Span::of`]).
    pub fn heard(&self) -> Span {
        self.audio.unwrap_or_else(|| Span::of(&self.call))
    }

    /// Its talkers, those with a transmission's worth of its audio
    /// ([`super::record::TRANSMISSION_GAP_S`], from where each is placed in
    /// it to the next): not one the control channel named as the audio
    /// ended (the next talker's grant), nor one that only keyed up before
    /// another took over. Not yet placed in its audio (or none): every one named.
    pub fn talkers(&self) -> Vec<u32> {
        let named: Vec<&super::calls::CallSource> = self.call.sources.iter().filter(|s| s.src != 0).collect();
        let len = self.rec.audio.len();
        if len == 0 || named.iter().any(|s| s.audio_pos.is_none()) {
            return named.iter().map(|s| s.src).collect();
        }
        let much = self.much(named);
        let mut out: Vec<u32> = much.iter().filter(|(_, n)| *n >= super::record::TRANSMISSION_GAP).map(|(s, _)| s.src).collect();
        if out.is_empty() {
            // (All too short to tell: the one with the most of it.)
            out.extend(much.iter().max_by_key(|(_, n)| *n).map(|(s, _)| s.src));
        }
        out
    }

    /// Of these of its sources, how much of its audio each has: from where it's placed in it to the next.
    fn much<'a>(&self, named: Vec<&'a super::calls::CallSource>) -> Vec<(&'a super::calls::CallSource, usize)> {
        let len = self.rec.audio.len();
        let at = |i: usize| named.get(i).and_then(|s| s.audio_pos).unwrap_or(len).min(len);
        named.iter().enumerate().map(|(i, s)| (*s, at(i + 1).saturating_sub(at(i)))).collect()
    }

    /// Where somebody else starts talking in its audio, once trimmed: its transmissions, and where the system named
    /// another radio within one. (An analog repeater can hold its carrier from one talker to the next; on any system
    /// one can key up as another unkeys.) Each has a transmission's worth of its audio, as [`Held::talkers`] do: one
    /// named just after a transmission began is that one's, one named as it ends is the next one's.
    pub fn talks(&self) -> Vec<usize> {
        let least = super::record::TRANSMISSION_GAP;
        let mut starts = self.rec.tx.starts();
        let named = self.call.sources.iter().filter(|s| s.src != 0 && !s.by_signal && s.audio_pos.is_some()).collect();
        let mut named = self.much(named);
        named.retain(|(_, n)| *n >= least);
        for w in named.windows(2).filter(|w| w[0].0.src != w[1].0.src) {
            let at = w[1].0.audio_pos.unwrap_or(0);
            let next = starts.partition_point(|&s| s <= at);
            let (began, ends) = (next.checked_sub(1).map_or(0, |i| starts[i]), starts.get(next).copied().unwrap_or(self.rec.audio.len()));
            if at - began >= least && ends.saturating_sub(at) >= least {
                starts.insert(next, at);
            }
        }
        starts
    }

    /// Leave out what the saved call won't have ([`Recorded::trim`]), and
    /// when it was heard with it: a copy is weighed by the audio it would be
    /// saved with, not by a scrap left out (the next talker's first frames,
    /// heard as a weak site's copy ends on the next transmission, #231).
    pub fn trim(&mut self, min_tx_s: f64) {
        if let Some(ranges) = self.rec.tx.kept(self.rec.audio.len(), min_tx_s, crate::mbe::SAMPLE_RATE) {
            self.weigh(|at| ranges.iter().any(|r| r.contains(&at)));
        }
        self.rec.trim(&mut self.call.sources, min_tx_s);
    }

    /// Seconds of audio decoded cleanly ([`Recorded::clean_s`]).
    pub fn clean_s(&self) -> f64 {
        self.rec.clean_s()
    }

    /// As its call's record tells of it ([`CallCopy`]), from site `site_id` named `site` (0, "": a
    /// conventional channel), recorded on source `source` (its id), with what became of it.
    pub fn copy(&self, site_id: super::SiteId, site: &str, source: super::SourceId, fate: CopyFate, not_saved: Option<NotSaved>) -> CallCopy {
        let n = FrameCount::of(&self.rec.frames.errors);
        let ms = |s: f64| (s * 1000.0).round() as i64;
        CallCopy {
            site_id: site_id.0,
            site: site.to_string(),
            source_id: source.0,
            fate: Some(fate),
            not_saved,
            preferred: self.preferred,
            audio_ms: ms(self.rec.audio.len() as f64 / crate::mbe::SAMPLE_RATE as f64),
            clean_ms: ms(self.clean_s()),
            frames: n.frames,
            bad_frames: n.bad,
            error_count: n.errors,
            lost_frames: self.rec.frames.errors.lost(),
            signal: self.rec.reception.signal_db(),
            snr: self.rec.reception.snr_db(),
        }
    }
}

/// A copy of a call: as last heard, and whether it's still going.
#[derive(Clone, Debug)]
struct Member {
    call: Call,
    open: bool,
}

/// One call, however many sites it's heard on.
struct Conversation {
    /// What the world knows it by: its first copy's id.
    id: CallId,
    /// Every copy, ended ones too, the first first.
    members: Vec<Member>,
    held: Vec<Held>,
    /// What's been told of it.
    told: Call,
    /// Its copies may be saved once ([`MultiSite::start`]'s `link`).
    link: bool,
}

/// A call's copies, every one ended, to be saved: the one to save first
/// ([`pick`]), then the others, best first — the next to try when one
/// isn't kept (too short for its site's rules).
pub struct Saving {
    /// The call they're copies of, by the id the world knows it by.
    pub call: CallId,
    pub copies: Vec<Held>,
    /// What made the first the one to save ([`pick`]).
    pub why: CopyFate,
    /// When its first copy began: a talkgroup's calls are saved, and told, in this order
    /// ([`MultiSite::conclude`]).
    pub began_s: f64,
}

/// A call's copies, ended, waiting for copies of another call that may hold them.
struct Waiting {
    saving: Saving,
    key: LiveKey,
    link: bool,
    /// When its last copy ended.
    ended_s: f64,
}

impl Waiting {
    /// Is `c`, as far as heard (`so_far`), a copy one of these waits for: of the same
    /// talkgroup, on another site, and either could hold the other ([`SoFar::could_hold`])?
    /// `c` holding one: that one is weighed against it once it's saved. One holding `c`:
    /// saved together, `c` is told on the call that holds it (#394).
    fn waits_for(&self, c: &Call, so_far: SoFar) -> bool {
        let either = |h: &Held| h.call.site != c.site && (so_far.could_hold(SoFar::ended(h)) || SoFar::ended(h).could_hold(so_far));
        self.link && c.site.is_some() && LiveKey::of(c) == self.key && self.saving.copies.iter().any(either)
    }
}

/// The same news, whenever it was heard.
fn same_news(a: &Call, b: &Call) -> bool {
    let bare = |c: &Call| Call { last_update_s: 0.0, heard_s: 0.0, last_audio_s: 0.0, ..c.clone() };
    bare(a) == bare(b)
}

impl Conversation {
    fn new(c: &Call, link: bool) -> Conversation {
        Conversation { id: c.id, members: vec![Member { call: c.clone(), open: true }], held: Vec::new(), told: c.clone(), link }
    }

    /// `c`, just begun, is a copy of this: another site's, of the same
    /// talkgroup (or radio called), begun at nearly the same time as a copy
    /// still going. One copy from each site, so that a talkgroup's copies
    /// never chain one into the next.
    fn takes(&self, c: &Call) -> bool {
        self.members.iter().all(|m| m.call.site != c.site)
            && self.members.iter().any(|m| m.open && m.call.system == c.system && m.call.talkgroup == c.talkgroup && m.call.unit_to_unit == c.unit_to_unit && Span::of(&m.call).starts_with(Span::of(c)))
    }

    /// The copy that speaks for the call: the first still going that's
    /// recorded, else the first still going, else the first recorded.
    fn teller(&self) -> &Call {
        let recorded = |m: &&Member| m.call.recording;
        let going = || self.members.iter().filter(|m| m.open);
        let m = going().find(recorded).or_else(|| going().next()).or_else(|| self.members.iter().find(recorded)).unwrap_or(&self.members[0]);
        &m.call
    }

    /// The call as the world is told of it: its teller's, from the first
    /// copy's start to the last one's end, with what any copy heard.
    fn view(&self) -> Call {
        let mut v = self.teller().clone();
        v.id = self.id;
        for c in self.members.iter().map(|m| &m.call) {
            v.start_s = v.start_s.min(c.start_s);
            v.last_update_s = v.last_update_s.max(c.last_update_s);
            v.heard_s = v.heard_s.max(c.heard_s);
            v.last_audio_s = v.last_audio_s.max(c.last_audio_s);
            v.recording |= c.recording;
            v.encrypted |= c.encrypted;
            v.decrypted |= c.decrypted;
            v.emergency |= c.emergency;
            for s in &c.sources {
                if !v.sources.iter().any(|o| o.src == s.src) {
                    v.sources.push(s.clone());
                }
            }
        }
        if v.recording {
            v.reason = None;
        }
        v.sources.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
        v
    }

    /// What the world hasn't been told yet, if anything.
    fn news(&mut self) -> Option<Call> {
        let v = self.view();
        (!same_news(&v, &self.told)).then(|| {
            self.told = v.clone();
            v
        })
    }
}

/// Every call in progress and what's known of its copies. Each call goes
/// through here, and only here is it told: [`Event::CallStart`] when its
/// first copy begins, [`Event::CallEnd`] when its last one ends, under the
/// first copy's id. A site's own copies are [`Event::CopyStart`] and
/// [`Event::CopyEnd`].
#[derive(Default)]
pub struct MultiSite {
    /// By the call's id.
    convs: HashMap<CallId, Conversation>,
    /// A copy's call.
    of: HashMap<CallId, CallId>,
    leads: HashMap<LiveKey, Lead>,
    /// Calls ended whose copies aren't saved yet.
    waiting: Vec<Waiting>,
}

impl MultiSite {
    /// Copy `c` began: a call of its own, or (`link`: a multi-site call may
    /// be saved once) another site's copy of one begun with it. What that tells.
    pub fn start(&mut self, c: &Call, link: bool) -> Option<Event> {
        // (The one begun nearest it: copies of the transmission after another begin together too.)
        let near = |v: &Conversation| (v.members[0].call.start_s - c.start_s).abs();
        let of = self.convs.values().filter(|v| link && v.takes(c)).min_by(|a, b| near(a).total_cmp(&near(b)).then(a.id.cmp(&b.id))).map(|v| v.id);
        let Some(id) = of else {
            self.of.insert(c.id, c.id);
            let v = Conversation::new(c, link);
            let told = v.told.clone();
            self.convs.insert(c.id, v);
            return Some(Event::CallStart(told));
        };
        self.of.insert(c.id, id);
        let v = self.convs.get_mut(&id)?;
        v.members.push(Member { call: c.clone(), open: true });
        v.news().map(Event::CallUpdate)
    }

    /// Copy `c` changed. What that tells.
    pub fn update(&mut self, c: &Call) -> Option<Event> {
        let v = self.convs.get_mut(self.of.get(&c.id)?)?;
        v.members.iter_mut().find(|m| m.call.id == c.id)?.call = c.clone();
        v.news().map(Event::CallUpdate)
    }

    /// The other copies of `call` (ended ones too, while it's going): (call, site).
    pub fn twins(&self, call: CallId) -> Vec<(CallId, u16)> {
        self.of.get(&call).and_then(|i| self.convs.get(i)).map_or_else(Vec::new, |v| v.members.iter().filter(|m| m.call.id != call).filter_map(|m| Some((m.call.id, m.call.site?))).collect())
    }

    /// The calls in progress, one each, as told. `live`: their copies as
    /// they are now (a grant repeated is news to nobody, but it's still air time).
    pub fn calls(&self, live: &[Call]) -> Vec<Call> {
        let of = |v: &Conversation, c: &Call| self.of.get(&c.id) == Some(&v.id);
        self.convs.values().map(|v| Call { last_update_s: live.iter().filter(|c| of(v, c)).fold(v.view().last_update_s, |t, c| t.max(c.last_update_s)), ..v.view() }).collect()
    }

    /// The id copy `copy` is known by while it's going: its conversation's (its own when it's in none).
    pub fn call_of(&self, copy: CallId) -> CallId {
        self.of.get(&copy).copied().unwrap_or(copy)
    }

    /// Whether `site` is where `key`'s live audio comes from at `now_s` (or nowhere is).
    pub fn leads(&self, key: LiveKey, site: u16, now_s: f64) -> bool {
        self.leads.get(&key).is_none_or(|l| l.lets(site, now_s))
    }

    /// Should `site`'s live audio for `key` at `now_s` be passed on? One
    /// site at a time: the one already playing, until it has been quiet a moment.
    pub fn audio_lead(&mut self, key: LiveKey, site: u16, now_s: f64) -> bool {
        let take = self.leads(key, site, now_s);
        if take {
            self.leads.insert(key, Lead { site, last_s: now_s });
        }
        take
    }

    /// Copy `c` ended, with its recording (None: it wasn't recorded). The
    /// call's recordings, once the last copy has (whether they may be saved
    /// once), and what's told.
    fn end(&mut self, c: &Call, held: Option<Held>) -> (Option<(Saving, bool)>, Option<Event>) {
        let alone = |held: Option<Held>| Some((Saving { call: c.id, copies: held.into_iter().collect(), why: CopyFate::Only, began_s: c.start_s }, false));
        let Some(&id) = self.of.get(&c.id) else { return (alone(held), None) };
        let Some(v) = self.convs.get_mut(&id) else { return (alone(held), None) };
        if let Some(m) = v.members.iter_mut().find(|m| m.call.id == c.id) {
            m.call = c.clone();
            m.open = false;
        }
        v.held.extend(held);
        if v.members.iter().any(|m| m.open) {
            return (None, v.news().map(Event::CallUpdate));
        }
        let Some(v) = self.convs.remove(&id) else { return (None, None) };
        for m in &v.members {
            self.of.remove(&m.call.id);
        }
        let told = v.view();
        let began_s = v.members.iter().map(|m| m.call.start_s).fold(f64::INFINITY, f64::min);
        (Some((Saving { call: v.id, copies: v.held, why: CopyFate::Only, began_s }, v.link)), Some(Event::CallEnd(told)))
    }

    /// Copy `c` ended (`held`: its recording, None when it wasn't
    /// recorded): what's told, and the calls whose copies may be saved now,
    /// the one with the best copy first. `prefers(call)`: whether the copy's
    /// site is the one its talkgroup is wanted from.
    ///
    /// A call's copies, once the last has ended, wait while another call's
    /// copy that may hold one of them, or that one of them may hold
    /// ([`Waiting::waits_for`]), is going or waits itself: sites whose calls
    /// begin out of step group a copy with another call than the one holding
    /// it, and one saved can't be unsaved (#231: a site's copy cut short by
    /// the next transmission was saved before another site's whole one); and a
    /// copy held is weighed while its holder's record is still open to it
    /// (#394). It waits too while a call of its talkgroup begun before it is
    /// going or waits, so a talkgroup's calls are saved in the order they
    /// began ([`Saving::began_s`]: one saved first would be played first). Not
    /// past [`SAVE_WAIT_S`]: a busy talkgroup's calls could chain on.
    pub fn conclude(&mut self, c: &Call, held: Option<Held>, prefers: impl Fn(&Call) -> bool) -> (Vec<Saving>, Option<Event>) {
        let (ended, told) = self.end(c, held);
        if let Some((mut saving, link)) = ended {
            let copies = &mut saving.copies;
            for h in copies.iter_mut() {
                h.preferred = prefers(&h.call);
            }
            if let Some((k, why)) = pick(copies) {
                let first = copies.remove(k);
                copies.sort_by(|a, b| b.clean_s().total_cmp(&a.clean_s()));
                copies.insert(0, first);
                saving.why = why;
            }
            self.waiting.push(Waiting { saving, key: LiveKey::of(c), link, ended_s: Span::of(c).end_s });
        }
        (self.ready(Span::of(c).end_s), told)
    }

    /// The calls waiting whose copies may be saved at `now_s`, the one with the best copy first:
    /// as they're weighed, so a copy cut short is found held by a whole one. (They're told in the
    /// order they began, [`Saving::began_s`].)
    fn ready(&mut self, now_s: f64) -> Vec<Saving> {
        let going: Vec<&Call> = self.convs.values().flat_map(|v| v.members.iter().filter(|m| m.open).map(|m| &m.call)).collect();
        let w = &self.waiting;
        // (A call of its talkgroup begun before it, still going: saved after it otherwise.)
        let began = |v: &Conversation| v.members.iter().map(|m| m.call.start_s).fold(f64::INFINITY, f64::min);
        let behind = |x: &Waiting| self.convs.values().any(|v| v.members.first().is_some_and(|m| LiveKey::of(&m.call) == x.key) && began(v) < x.saving.began_s);
        let mut waits: Vec<bool> = w.iter().map(|x| now_s - x.ended_s < SAVE_WAIT_S && !x.saving.copies.is_empty() && (going.iter().any(|c| x.waits_for(c, SoFar::going(c))) || behind(x))).collect();
        // (And those that may be held by a call that waits, or begun after one of their talkgroup that waits.)
        loop {
            let more: Vec<usize> = (0..w.len())
                .filter(|&i| !waits[i] && now_s - w[i].ended_s < SAVE_WAIT_S && !w[i].saving.copies.is_empty())
                .filter(|&i| (0..w.len()).any(|j| j != i && waits[j] && (w[j].saving.copies.iter().any(|h| w[i].waits_for(&h.call, SoFar::ended(h))) || (w[j].key == w[i].key && w[j].saving.began_s < w[i].saving.began_s))))
                .collect();
            if more.is_empty() {
                break;
            }
            for i in more {
                waits[i] = true;
            }
        }
        let (wait, ready): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting).into_iter().zip(waits).partition(|(_, w)| *w);
        self.waiting = wait.into_iter().map(|(x, _)| x).collect();
        let mut ready: Vec<Saving> = ready.into_iter().map(|(x, _)| x.saving).collect();
        let best = |s: &Saving| s.copies.first().map_or(0.0, Held::clean_s);
        ready.sort_by(|a, b| best(b).total_cmp(&best(a)));
        ready
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.convs.is_empty() && self.of.is_empty() && self.waiting.is_empty()
    }
}

/// Which copy to keep, and what made it the one: a preferred one ([`Held::preferred`]) holding
/// [`PREFERRED_SHARE`] of the best clean audio, else the most clean audio; ties to the fewest FEC
/// errors, then the earliest start.
pub fn pick(copies: &[Held]) -> Option<(usize, CopyFate)> {
    let best = copies.iter().map(Held::clean_s).fold(0.0, f64::max);
    let rank = |i: &usize| {
        let h = &copies[*i];
        (h.clean_s(), std::cmp::Reverse(h.rec.frames.errors.total_errors()), -h.call.start_s)
    };
    let cmp = |a: &usize, b: &usize| rank(a).partial_cmp(&rank(b)).unwrap_or(std::cmp::Ordering::Equal);
    let top = (0..copies.len()).max_by(cmp)?;
    let pref = (0..copies.len()).filter(|&i| copies[i].preferred && copies[i].clean_s() >= best * PREFERRED_SHARE).max_by(cmp);
    let k = pref.unwrap_or(top);
    // (What sets it above the next best.)
    let why = match (0..copies.len()).filter(|&i| i != k).max_by(cmp) {
        None => CopyFate::Only,
        Some(_) if k != top => CopyFate::Preferred,
        Some(next) => match (rank(&k), rank(&next)) {
            (a, b) if a.0 > b.0 => CopyFate::MostAudio,
            (a, b) if a.1 > b.1 => CopyFate::FewestErrors,
            _ => CopyFate::Earliest,
        },
    };
    Some((k, why))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trunk::calls::{CallManager, CallSource};
    use crate::mbe::{Kind, FRAME_SAMPLES, SAMPLE_RATE};
    use crate::trunk::frames::{Codec, VoiceFrame};
    use crate::trunk::inband::InBandSpec;

    fn call(id: CallId, site: u16, start_s: f64) -> Call {
        Call { id, site: Some(site), start_s, ..Default::default() }
    }

    /// [`pick`] of `copies`, those `preferred` preferred.
    fn picked(copies: &[Held], preferred: &[bool]) -> Option<(usize, CopyFate)> {
        let copies: Vec<Held> = copies.iter().zip(preferred).map(|(h, &p)| Held { preferred: p, ..h.clone() }).collect();
        pick(&copies)
    }

    /// `good` clean frames then `bad` repeated ones, `errs` bit errors each.
    fn held(id: CallId, site: u16, good: usize, bad: usize, errs: u32) -> Held {
        let mut rec = Recorded::new(InBandSpec::default());
        for k in 0..good + bad {
            let kind = if k < good { Kind::Voice } else { Kind::Repeat };
            rec.frames.push(&VoiceFrame { codec: Codec::Imbe, bits: vec![0; 88], e0: 0, errs, erased: false, kind, tone: None, lost: None, air: None });
        }
        rec.audio = vec![0.1; (good + bad) * FRAME_SAMPLES];
        Held::new(call(id, site, id as f64 * 0.1), rec, Default::default())
    }

    /// Copy `c` begins, linked.
    fn begin(m: &mut MultiSite, c: Call) -> Option<Event> {
        m.start(&c, true)
    }

    #[test]
    fn copies_are_the_same_talkgroup_granted_close_together() {
        let tg = |id, site, talkgroup, start_s| Call { talkgroup, ..call(id, site, start_s) };
        let mut m = MultiSite::default();
        for c in [tg(1, 0, 101, 8.0), tg(2, 0, 102, 10.0), tg(3, 0, 101, 5.0)] {
            begin(&mut m, c);
        }
        begin(&mut m, tg(5, 1, 101, 10.0));
        assert_eq!(m.twins(5), [(1, 0)], "another talkgroup, or granted too long before, isn't a copy");
    }

    /// A copy that two calls going on could take joins the one begun nearest
    /// it, not the older (#231: the transmission after another begins at
    /// every site while the last one's copies are still going).
    #[test]
    fn a_copy_joins_the_call_begun_nearest_it() {
        let mut m = MultiSite::default();
        begin(&mut m, call(1, 0, 0.0));
        begin(&mut m, call(2, 1, 0.1));
        // The next transmission, on site 0 and 1 again (their last copies still going): a call of its own.
        begin(&mut m, call(3, 0, 2.0));
        begin(&mut m, call(4, 1, 2.05));
        // Site 2's copy of it, which the first call (no copy from site 2 yet) could take too.
        begin(&mut m, call(5, 2, 2.1));
        assert_eq!(m.call_of(5), 3, "the second call's");
        assert_eq!(m.call_of(4), 3);
    }

    /// One copy from each site: a talkgroup's next transmission on a site
    /// isn't drawn into the last one's conversation through another site's
    /// copy begun in between (copies never chain one into the next).
    #[test]
    fn a_conversation_has_one_copy_from_each_site() {
        let tg = |id, site, start_s| Call { talkgroup: 145, ..call(id, site, start_s) };
        let mut m = MultiSite::default();
        begin(&mut m, tg(1, 0, 0.0));
        begin(&mut m, tg(2, 1, 0.2));
        // Site 1's next transmission, 1.5 s on: site 0's copy already has a site 1 copy.
        begin(&mut m, tg(3, 1, 1.5));
        assert!(m.twins(3).is_empty());
        // Site 0's next, 2.5 s on, goes with it, not with the first.
        begin(&mut m, tg(4, 0, 2.5));
        assert_eq!((m.twins(4), m.twins(1)), (vec![(3, 1)], vec![(2, 1)]));
    }

    /// A copy is a duplicate of one saved only when that holds all of it:
    /// anything it missed is saved too.
    #[test]
    fn a_copy_is_a_duplicate_only_of_one_that_holds_it() {
        let copy = |id, site: u16, start_s: f64, until_s: f64, talkers: &[u32], good: usize| {
            let mut h = held(id, site, good, 0, 0);
            h.call = Call { start_s, last_audio_s: until_s, sources: talkers.iter().map(|&src| CallSource { src, ..Default::default() }).collect(), ..h.call };
            h
        };
        let kept = Kept::of(&copy(1, 0, 0.0, 5.0, &[7], 100));
        assert!(kept.holds(&copy(2, 1, 0.3, 5.1, &[7], 100)), "the same transmission, decoded as well");
        assert!(kept.holds(&copy(3, 1, 0.3, 5.1, &[], 100)), "no talker known on it");
        assert!(!kept.holds(&copy(4, 0, 0.3, 5.1, &[7], 100)), "the same site: another transmission");
        assert!(!kept.holds(&copy(5, 1, 0.3, 12.0, &[7], 100)), "it went on after this one ended");
        assert!(!kept.holds(&copy(6, 1, 0.3, 5.1, &[9], 100)), "another talker");
        assert!(!kept.holds(&copy(7, 1, 0.3, 5.1, &[7], 120)), "it decoded more: a part this lost");
    }

    /// Site `site`'s copy, its audio heard over `stretches` (s), with `talkers` named (unit, when).
    fn heard_over(id: CallId, site: u16, stretches: &[(f64, f64)], talkers: &[(u32, f64)]) -> Held {
        heard_over_kept(id, site, stretches, talkers, 0.0)
    }

    /// [`heard_over`], trimmed as a system keeping transmissions of `min_tx_s` or more would save it.
    fn heard_over_kept(id: CallId, site: u16, stretches: &[(f64, f64)], talkers: &[(u32, f64)], min_tx_s: f64) -> Held {
        let mut rec = Recorded::new(InBandSpec::default());
        for &(from, to) in stretches {
            let mut t = from;
            while t <= to + 1e-9 {
                rec.tx.note(rec.audio.len(), t, false);
                for _ in 0..9 {
                    rec.frames.push(&VoiceFrame { codec: Codec::Imbe, bits: vec![0; 88], e0: 0, errs: 0, erased: false, kind: Kind::Voice, tone: None, lost: None, air: None });
                }
                rec.audio.extend(std::iter::repeat_n(0.1, 9 * FRAME_SAMPLES));
                t += 0.18;
            }
        }
        let sources = talkers.iter().map(|&(src, time_s)| CallSource { src, time_s, ..Default::default() }).collect();
        let call = Call { talkgroup: 2030, start_s: stretches[0].0, sources, ..call(id, site, stretches[0].0) };
        let mut h = Held::new(call, rec, Default::default());
        h.trim(min_tx_s);
        h
    }

    /// Audio a copy couldn't decode is nothing the saved one missed (#451): a lone Phase 2 burst (2 or 4 frames)
    /// read as voice seconds after the transmission, or a long stretch too weak to make out. Voice it did decode is,
    /// however little. The saved copy's own junk takes nothing from what it holds.
    #[test]
    fn what_a_copy_couldnt_decode_doesnt_make_it_its_own() {
        // A copy's pieces of audio: when, and how many of its frames were decoded, of how many.
        let copy = |id, site, pieces: &[(f64, usize, usize)]| {
            let mut rec = Recorded::new(InBandSpec::default());
            for &(t, good, frames) in pieces {
                for k in 0..frames {
                    let kind = if k < good { Kind::Voice } else { Kind::Repeat };
                    let f = VoiceFrame { codec: Codec::Ambe, bits: vec![0; 49], e0: 0, errs: 0, erased: false, kind, tone: None, lost: None, air: None };
                    rec.push(&[0.1; FRAME_SAMPLES], &[f], t);
                }
            }
            let start_s = pieces[0].0;
            Held::new(Call { talkgroup: 2030, start_s, ..call(id, site, start_s) }, rec, Default::default())
        };
        let voice = [(0.0, 4, 4), (0.4, 4, 4), (0.8, 4, 4), (1.2, 4, 4)];
        let and = |more: &[(f64, usize, usize)]| [&voice[..], more].concat();
        let saved = copy(1, 0, &voice);
        for junk in [&[(3.3, 0, 2)][..], &[(3.3, 0, 4)], &[(2.0, 0, 25), (2.4, 0, 24)]] {
            let h = copy(2, 1, &and(junk));
            assert!(Kept::of(&saved).holds(&h), "{junk:?}");
            assert!(SoFar::ended(&saved).could_hold(SoFar::ended(&h)), "so it's waited for");
            assert!(Kept::of(&h).holds(&saved), "nor is it in the way when it's the one saved");
        }
        let more = copy(3, 1, &and(&[(3.3, 1, 4)]));
        assert!(!Kept::of(&saved).holds(&more), "a word the saved one missed");
        assert!(!SoFar::ended(&saved).could_hold(SoFar::ended(&more)));
        // None of it decoded: as with no audio, by when it was heard.
        assert!(Kept::of(&saved).holds(&copy(4, 1, &[(0.1, 0, 4), (1.3, 0, 4)])));
        assert!(!Kept::of(&saved).holds(&copy(5, 1, &[(9.0, 0, 4)])));
    }

    /// A copy is weighed by the audio it's saved with: a scrap too short to
    /// keep doesn't make it a copy of something the saved one missed.
    #[test]
    fn a_scrap_left_out_doesnt_make_a_copy_its_own() {
        // 309467/309468: waseca heard 169026 for 0.7 s; rice, weak, the same 0.5 s, then (ending on the next
        // transmission) 0.2 s of the next talker 4.5 s later, which minTransmissionS 0.3 leaves out of its call.
        let waseca = Kept::of(&heard_over_kept(1, 0, &[(0.0, 0.54)], &[(169026, -0.1)], 0.3));
        let rice = heard_over_kept(2, 2, &[(0.04, 0.58), (4.5, 4.5)], &[(169026, -0.1)], 0.3);
        assert_eq!(rice.rec.audio.len(), 4 * 9 * FRAME_SAMPLES, "saved without the scrap");
        assert!(waseca.holds(&rice), "so it's a duplicate");
        // Kept, the same piece is a transmission waseca missed.
        let rice = heard_over_kept(3, 2, &[(0.04, 0.58), (4.5, 4.5)], &[(169026, -0.1)], 0.0);
        assert!(!waseca.holds(&rice), "a transmission it didn't hear");
    }

    /// Copies with audio are the same when heard at the same time, whoever
    /// their control channels named: a talkgroup has one talker at a time.
    #[test]
    fn a_copy_heard_while_one_saved_was_heard_is_held_by_it() {
        // 221629/221630: waseca heard 169028 for 14 s; waterville, weak, the first 2.2 s of it, with the next talker's grant 1.6 s in.
        let waseca = Kept::of(&heard_over(1, 0, &[(0.0, 14.0)], &[(169028, -0.1)]));
        assert!(waseca.holds(&heard_over(2, 1, &[(0.04, 2.2)], &[(169028, -0.1), (158586, 1.66)])));
        // 261534/261535: rice, weak, heard 0.7 s of it with the next talker's grant before its audio came.
        let waseca = Kept::of(&heard_over(3, 0, &[(0.0, 4.7)], &[(169027, -0.1)]));
        assert!(waseca.holds(&heard_over(4, 2, &[(0.7, 1.4)], &[(169027, -0.1), (158646, 0.0)])));
        // A transmission it didn't hear (in its gap), or a part it lost to a fade, isn't held.
        let gappy = Kept::of(&heard_over(5, 0, &[(0.0, 3.0), (8.0, 11.0)], &[(7, 0.0)]));
        assert!(!gappy.holds(&heard_over(6, 1, &[(4.0, 6.0)], &[(7, 4.0)])), "one it missed");
        assert!(!gappy.holds(&heard_over(7, 1, &[(0.0, 11.0)], &[(7, 0.0)])), "the fade");
        assert!(gappy.holds(&heard_over(8, 1, &[(0.1, 2.9), (8.2, 10.9)], &[(9, 0.0)])), "the same two");
    }

    /// Site 0's copy of transmission 2 begins as a call of its own (site
    /// 0's copy of transmission 1 still going); site 1's goes with
    /// transmission 1, its own copy of transmission 2 having joined the
    /// other. (#231: sites whose calls begin out of step.)
    fn out_of_step() -> (MultiSite, [Call; 4]) {
        let tg = |id, site, start_s, until_s| Call { talkgroup: 101, last_audio_s: until_s, ..call(id, site, start_s) };
        let (a0, long, q1, short) = (tg(1, 0, 0.0, 1.9), tg(2, 0, 2.0, 14.0), tg(3, 1, 2.0, 2.5), tg(4, 1, 2.04, 2.6));
        let mut m = MultiSite::default();
        for c in [&a0, &long, &q1, &short] {
            begin(&mut m, c.clone());
        }
        assert_eq!((m.call_of(4), m.call_of(3)), (1, 2), "site 1's cut-short copy went with transmission 1");
        (m, [a0, long, q1, short])
    }

    fn ids(v: &[Saving]) -> Vec<CallId> {
        v.iter().map(|s| s.call).collect()
    }

    /// A call's copies, all ended, aren't saved while another's copy that
    /// may hold one of them is going; then the one with the best copy is
    /// saved first, so the copy cut short is found to be held by it.
    #[test]
    fn a_call_waits_for_copies_that_may_hold_its_own() {
        let (mut m, [a0, long, q1, short]) = out_of_step();
        let none = |_: &Call| false;
        let with = |c: &Call, good| {
            let mut h = held(c.id as CallId, c.site.unwrap(), good, 0, 0);
            h.call = c.clone();
            h
        };
        assert!(m.conclude(&short, Some(with(&short, 30)), none).0.is_empty());
        let (v, told) = m.conclude(&a0, Some(with(&a0, 100)), none);
        assert!(matches!(told, Some(Event::CallEnd(c)) if c.id == 1), "it ended");
        assert!(v.is_empty(), "but site 0's whole copy of transmission 2 may hold one of its copies");
        assert!(m.conclude(&q1, Some(with(&q1, 25)), none).0.is_empty(), "still going");
        let (v, _) = m.conclude(&long, Some(with(&long, 700)), none);
        assert_eq!(ids(&v), [2, 1], "the best first");
        let kept = Kept::of(&v[0].copies[0]);
        let cut = v[1].copies.iter().find(|h| h.call.id == 4).unwrap();
        assert!(kept.holds(cut), "so the copy cut short is a duplicate");
        assert!(m.is_empty());
    }

    /// Whether one copy could still turn out to hold another is weighed as the verdict weighs
    /// it, from what each has heard so far: begun in time, and the other ended within the
    /// verdict's slack of it (half a second of audio, else the twin window); one still going
    /// has no end yet.
    #[test]
    fn a_copy_could_hold_another_as_the_verdict_would() {
        let ended = |start_s: f64, end_s: f64, audio: bool| {
            let mut h = held(1, 0, if audio { 10 } else { 0 }, 0, 0);
            h.call = Call { start_s, last_update_s: end_s, ..h.call };
            h.audio = audio.then_some(Span { start_s, end_s });
            h.voice = h.audio.into_iter().collect();
            SoFar::ended(&h)
        };
        let going = |start_s: f64, last_audio_s: f64| SoFar::going(&Call { start_s, last_audio_s, ..call(2, 1, start_s) });
        assert!(ended(0.0, 5.0, true).could_hold(going(0.2, 5.3)), "within half a second of its audio");
        assert!(!ended(0.0, 5.0, true).could_hold(going(0.2, 6.0)), "its audio went on past");
        assert!(ended(0.0, 5.0, false).could_hold(going(0.2, 6.0)), "no audio on the holder: the twin window");
        assert!(ended(0.0, 5.0, true).could_hold(going(4.0, 0.0)), "no audio yet: it may begin any time");
        assert!(!ended(4.0, 9.0, true).could_hold(going(0.0, 0.0)), "begun after it");
        assert!(going(0.0, 1.0).could_hold(ended(2.0, 60.0, true)), "going on: no end yet");
    }

    /// A call whose copy another site's copy, begun later as a call of its
    /// own, may be a duplicate of waits for it, so both are weighed together
    /// and the duplicate is told on the call that holds it (#394, MARCS:
    /// Reynoldsburg's 1.3 s of TG 61033 inside Johnstown's 5.7 s). One whose
    /// audio has gone on past the call's isn't waited for.
    #[test]
    fn a_call_waits_for_a_later_copy_it_may_hold() {
        let none = |_: &Call| false;
        let tg = |id, site, start_s, until_s| Call { talkgroup: 61033, last_audio_s: until_s, last_update_s: until_s, ..call(id, site, start_s) };
        let with = |c: &Call, good| {
            let mut h = held(c.id as CallId, c.site.unwrap(), good, 0, 0);
            h.call = c.clone();
            h
        };
        let (johnstown, reynoldsburg) = (tg(1, 0, 23.15, 28.85), tg(2, 1, 27.46, 28.75));
        let mut m = MultiSite::default();
        for c in [&johnstown, &reynoldsburg] {
            begin(&mut m, c.clone());
        }
        assert_eq!(m.call_of(2), 2, "begun too late to be a copy: a call of its own");
        let (v, _) = m.conclude(&johnstown, Some(with(&johnstown, 280)), none);
        assert!(v.is_empty(), "Reynoldsburg's copy, still going, may be a duplicate of it");
        let (v, _) = m.conclude(&reynoldsburg, Some(with(&reynoldsburg, 60)), none);
        assert_eq!(ids(&v), [1, 2], "saved together, the best first");
        assert!(Kept::of(&v[0].copies[0]).holds(&v[1].copies[0]));
        assert!(m.is_empty());
        // Its audio already past Johnstown's: another transmission, not waited for.
        let (johnstown, next) = (tg(3, 0, 23.15, 28.85), tg(4, 1, 27.46, 33.0));
        let mut m = MultiSite::default();
        for c in [&johnstown, &next] {
            begin(&mut m, c.clone());
        }
        let (v, _) = m.conclude(&johnstown, Some(with(&johnstown, 280)), none);
        assert_eq!(ids(&v), [3]);
    }

    /// A talkgroup's call that ends while one begun before it is still going
    /// waits for it: saved first, it would be played first. Here (as on a
    /// live system) the first missed its terminator and ran on to its
    /// timeout, and the next ended first; and a call held for another
    /// site's copy holds those begun after it the same way.
    #[test]
    fn a_call_waits_for_its_talkgroups_calls_begun_before_it() {
        let none = |_: &Call| false;
        let tg = |id, site, start_s, end_s| Call { talkgroup: 74, last_audio_s: end_s, last_update_s: end_s, ..call(id, site, start_s) };
        let with = |c: &Call, good| {
            let mut h = held(c.id as CallId, c.site.unwrap(), good, 0, 0);
            h.call = c.clone();
            h
        };
        let sorted = |v: &[Saving]| {
            let mut s = ids(v);
            s.sort();
            s
        };
        // One site: the first runs on to its timeout.
        let mut m = MultiSite::default();
        let (first, next) = (tg(1, 0, 0.0, 5.7), tg(2, 0, 3.6, 5.2));
        for c in [&first, &next] {
            begin(&mut m, c.clone());
        }
        assert!(m.conclude(&next, Some(with(&next, 50)), none).0.is_empty(), "the call begun before it is still going");
        let (v, _) = m.conclude(&first, Some(with(&first, 50)), none);
        assert_eq!(sorted(&v), [1, 2], "both at once, for the engine to save oldest first");
        assert!(m.is_empty());
        // Two sites: the page's copies end, but it waits for a call that may hold one; the answer waits for the page.
        let mut m = MultiSite::default();
        let (page, page_far, answer) = (tg(1, 0, 0.0, 4.0), tg(2, 1, 0.1, 9.0), tg(3, 0, 5.0, 6.0));
        for c in [&page, &page_far, &answer] {
            begin(&mut m, c.clone());
        }
        assert!(m.conclude(&page, Some(with(&page, 200)), none).0.is_empty(), "its other copy is going");
        assert!(m.conclude(&answer, Some(with(&answer, 50)), none).0.is_empty());
        let (v, _) = m.conclude(&page_far, Some(with(&page_far, 150)), none);
        assert_eq!(sorted(&v), [1, 3]);
        assert!(m.is_empty());
    }

    /// Not for ever: a busy talkgroup's calls could chain on.
    #[test]
    fn a_call_waits_no_longer_than_save_wait_s() {
        let (mut m, [a0, long, _, short]) = out_of_step();
        let none = |_: &Call| false;
        m.conclude(&short, Some(held(4, 1, 30, 0, 0)), none);
        assert!(m.conclude(&a0, Some(held(1, 0, 100, 0, 0)), none).0.is_empty());
        // Another talkgroup's call ends, long after.
        let other = Call { talkgroup: 202, ..call(9, 2, 30.0) };
        begin(&mut m, other.clone());
        let (v, _) = m.conclude(&Call { last_update_s: 1.9 + SAVE_WAIT_S, ..other }, None, none);
        assert_eq!(ids(&v), [1, 9]);
        let _ = long;
    }

    /// A call whose copies no copy going may hold is saved at once: one
    /// begun after its audio (and a moment more), or of another talkgroup.
    #[test]
    fn a_call_waits_only_for_copies_begun_with_its_own() {
        let mut m = MultiSite::default();
        let none = |_: &Call| false;
        let tg = |id, site, talkgroup, start_s| Call { talkgroup, last_audio_s: start_s + 1.0, ..call(id, site, start_s) };
        let (first, later, other) = (tg(1, 0, 101, 0.0), tg(2, 1, 101, 3.5), tg(3, 1, 202, 0.5));
        for c in [&first, &later, &other] {
            begin(&mut m, c.clone());
        }
        let (v, _) = m.conclude(&first, Some(held(1, 0, 10, 0, 0)), none);
        assert_eq!(ids(&v), [1]);
    }

    #[test]
    fn a_call_to_a_radio_is_no_copy_of_a_talkgroup_call_of_its_number() {
        let tg = |id, site, u2u| Call { talkgroup: 1234, unit_to_unit: u2u, ..call(id, site, 0.0) };
        let mut m = MultiSite::default();
        begin(&mut m, tg(1, 0, false));
        begin(&mut m, tg(2, 1, true));
        assert!(m.twins(2).is_empty());
        begin(&mut m, tg(3, 0, true));
        assert_eq!(m.twins(3), [(2, 1)], "the same radio called on two sites is one call");
    }

    #[test]
    fn the_last_copy_to_end_hands_over_every_recording_and_ends_the_call() {
        let mut m = MultiSite::default();
        let (c1, c2, c3) = (call(1, 0, 0.0), call(2, 1, 0.1), call(3, 2, 0.2));
        assert!(matches!(begin(&mut m, c1.clone()), Some(Event::CallStart(c)) if c.id == 1));
        assert!(begin(&mut m, c2.clone()).is_none(), "the same call");
        begin(&mut m, c3.clone());
        assert_eq!(m.twins(1), vec![(2, 1), (3, 2)]);
        let none = |_: &Call| false;
        let (v, told) = m.conclude(&c1, Some(held(1, 0, 10, 0, 0)), none);
        assert!(v.is_empty() && !matches!(told, Some(Event::CallEnd(_))), "two copies go on");
        let (v, told) = m.conclude(&c3, None, none);
        assert!(v.is_empty() && !matches!(told, Some(Event::CallEnd(_))), "one goes on");
        let (v, told) = m.conclude(&c2, Some(held(2, 1, 12, 0, 0)), none);
        assert_eq!(v.len(), 1, "one call");
        assert_eq!(v[0].copies.iter().map(|h| h.call.id).collect::<Vec<_>>(), [2, 1]);
        assert!(matches!(told, Some(Event::CallEnd(c)) if c.id == 1), "by the id it was told by");
        assert!(m.is_empty());
    }

    /// The call's told by a copy being recorded, wherever that is, from
    /// the first copy's start to the last one's end, with what any copy heard.
    #[test]
    fn a_call_is_told_as_its_copies_together_have_it() {
        let src = |src, time_s| CallSource { src, time_s, ..Default::default() };
        let mut m = MultiSite::default();
        let first = Call { reason: Some(crate::trunk::calls::NotRecorded::NoSource), sources: vec![src(7, 0.0)], ..call(1, 0, 0.0) };
        begin(&mut m, first.clone());
        let second = Call { recording: true, freq_hz: 851_000_000, sources: vec![src(9, 0.5)], ..call(2, 1, 0.4) };
        let Some(Event::CallUpdate(c)) = begin(&mut m, second.clone()) else { panic!("it's being recorded after all") };
        assert_eq!((c.id, c.recording, c.reason, c.site, c.freq_hz, c.start_s), (1, true, None, Some(1), 851_000_000, 0.0));
        assert_eq!(c.sources.iter().map(|s| s.src).collect::<Vec<_>>(), [7, 9]);
        assert!(m.update(&Call { last_update_s: 3.0, ..second.clone() }).is_none(), "time passing isn't news");
        let none = |_: &Call| false;
        m.conclude(&first, None, none);
        let (_, told) = m.conclude(&Call { last_update_s: 9.0, ..second }, None, none);
        assert!(matches!(told, Some(Event::CallEnd(c)) if c.id == 1 && c.recording && c.last_update_s == 9.0));
    }

    fn key(system: u16, talkgroup: u32) -> LiveKey {
        LiveKey { system, talkgroup, unit_to_unit: false }
    }

    #[test]
    fn live_audio_stays_with_one_site_until_it_goes_quiet() {
        let mut m = MultiSite::default();
        let tg = key(0, 101);
        assert!(m.audio_lead(tg, 0, 0.0));
        assert!(!m.audio_lead(tg, 1, 0.1));
        assert!(m.audio_lead(tg, 0, 0.3));
        assert!(m.audio_lead(tg, 1, 0.9), "site 0 went quiet");
        assert!(!m.audio_lead(tg, 0, 1.0));
        assert!(m.audio_lead(key(0, 102), 0, 1.0), "another talkgroup");
        assert!(m.audio_lead(key(1, 101), 0, 1.0), "another system");
        assert!(m.audio_lead(LiveKey { unit_to_unit: true, ..tg }, 0, 1.0), "a call to a radio of that number");
    }

    /// Issue 151: one site keeps one long call while another ends its call and starts a new one.
    /// Nothing links the second site's new call to the long one, and only one site is still heard.
    #[test]
    fn live_audio_is_one_site_however_the_sites_divide_it_into_calls() {
        let mut m = MultiSite::default();
        let tg = key(0, 101);
        begin(&mut m, Call { talkgroup: 101, ..call(1, 0, 0.0) });
        begin(&mut m, Call { talkgroup: 101, ..call(2, 1, 20.0) });
        assert!(m.twins(2).is_empty(), "begun too far apart to be copies");
        assert!(m.audio_lead(tg, 0, 20.0));
        assert!(!m.audio_lead(tg, 1, 20.1), "the same air, from another site");
        assert!(m.leads(tg, 0, 20.2) && !m.leads(tg, 1, 20.2));
        assert!(m.leads(tg, 1, 21.0), "free once it's quiet");
    }

    #[test]
    fn keeps_the_cleanest_copy_unless_a_preferred_one_is_nearly_as_good() {
        let copies = [held(1, 0, 100, 20, 0), held(2, 1, 110, 0, 5), held(3, 2, 110, 0, 1)];
        assert_eq!(picked(&copies, &[false; 3]), Some((2, CopyFate::FewestErrors)), "ties go to fewer FEC errors");
        assert_eq!(picked(&copies, &[true, false, false]), Some((0, CopyFate::Preferred)), "100 of 110 clean is enough");
        assert_eq!(picked(&copies, &[false, false, true]), Some((2, CopyFate::FewestErrors)), "the best anyway: for what makes it so");
        let copies = [held(1, 0, 50, 70, 0), held(2, 1, 110, 0, 0)];
        assert_eq!(picked(&copies, &[true, false]), Some((1, CopyFate::MostAudio)), "a preferred site that faded loses");
        let mut silent = held(1, 0, 0, 0, 0);
        silent.call.encrypted = true;
        assert_eq!(picked(&[silent.clone(), held(2, 0, 0, 0, 0)], &[false, false]), Some((0, CopyFate::Earliest)), "nothing to choose by: the first to start");
        assert_eq!(picked(&[held(1, 0, 10, 0, 0)], &[false]), Some((0, CopyFate::Only)));
        assert_eq!(picked(&[], &[]), None);
    }

    #[test]
    fn copies_are_ranked_by_the_audio_they_keep() {
        let frame_s = FRAME_SAMPLES as f64 / SAMPLE_RATE as f64;
        // The good frames are in a transmission left out (encrypted, no key).
        let mut h = held(1, 0, 0, 0, 0);
        for k in 0..100 {
            let kind = if k < 50 { Kind::Repeat } else { Kind::Voice };
            h.rec.frames.push(&VoiceFrame { codec: Codec::Imbe, bits: vec![0; 88], e0: 0, errs: 0, erased: false, kind, tone: None, lost: None, air: None });
        }
        h.rec.audio = vec![0.1; 100 * FRAME_SAMPLES];
        h.rec.tx.note(0, 0.0, false);
        h.rec.tx.note(50 * FRAME_SAMPLES, 5.0, false);
        h.rec.tx.mark_encrypted(5.0);
        h.trim(0.0);
        assert_eq!(h.clean_s(), 0.0);
        // Decrypted from its second transmission only: half of it, which loses to a whole clear copy even preferred.
        let mut late = held(1, 0, 100, 0, 0);
        late.rec.tx.note(0, 0.0, false);
        late.rec.tx.mark_encrypted(0.0);
        late.rec.tx.note(50 * FRAME_SAMPLES, 5.0, false);
        late.rec.tx.mark_encrypted(5.0);
        late.rec.tx.mark_decrypted(5.0);
        late.trim(0.0);
        assert!((late.clean_s() - 50.0 * frame_s).abs() < 1e-9);
        assert_eq!(picked(&[late.clone(), held(2, 1, 100, 0, 0)], &[true, false]).map(|p| p.0), Some(1));
        // A burst under the site's minimum isn't counted.
        let mut burst = held(1, 0, 10, 50, 0);
        burst.rec.tx.note(0, 0.0, false);
        burst.rec.tx.note(10 * FRAME_SAMPLES, 5.0, false);
        burst.trim(20.0 * frame_s);
        assert_eq!(burst.clean_s(), 0.0);
        assert_eq!(burst.rec.audio.len(), 50 * FRAME_SAMPLES);
        // Trimmed once: saving it again changes nothing.
        let before = burst.rec.audio.len();
        burst.trim(20.0 * frame_s);
        assert_eq!(burst.rec.audio.len(), before);
    }

    /// A transmission is divided where the system names another radio: a carrier held between talkers, or one keying
    /// up as another unkeys.
    #[test]
    fn a_transmission_is_divided_by_its_talkers() {
        let talks = |starts: &[usize], sources: &[(u32, usize)]| {
            let mut h = held(1, 0, 0, 0, 0);
            h.rec.audio = vec![0.1; 80_000];
            h.call.sources = sources.iter().map(|&(src, at)| CallSource { src, audio_pos: Some(at), ..Default::default() }).collect();
            for (i, &at) in starts.iter().enumerate() {
                h.rec.tx.note(at, i as f64 * 10.0, false);
            }
            h.talks()
        };
        assert_eq!(talks(&[0], &[(7, 0), (9, 40_000)]), [0, 40_000]);
        assert_eq!(talks(&[], &[(7, 0), (9, 40_000)]), [40_000], "none noted");
        assert_eq!(talks(&[0, 20_000, 60_000], &[(7, 0), (9, 40_000)]), [0, 20_000, 40_000, 60_000]);
        // Named just after a transmission began, or just before the next: that one's.
        assert_eq!(talks(&[0, 40_000], &[(7, 2000), (9, 43_000)]), [0, 40_000]);
        assert_eq!(talks(&[0, 40_000], &[(7, 0), (9, 37_600)]), [0, 40_000]);
        // As the audio ends: its own would be in the next call.
        assert_eq!(talks(&[0], &[(7, 0), (9, 77_600)]), [0]);
        // The same radio again, whoever keyed up for a moment or wasn't told of between.
        assert_eq!(talks(&[0], &[(7, 0), (9, 40_000), (7, 41_000)]), [0]);
        assert_eq!(talks(&[0], &[(7, 0), (0, 20_000), (7, 40_000)]), [0]);
        assert_eq!(talks(&[0], &[(7, 24_000)]), [0], "the first named: who else it was isn't known");
    }

    /// An ID in the audio divides nothing (it can come as its radio unkeys), nor is its radio another talker when
    /// it's the same one's other number; but one the system named is that, whatever its audio said after.
    #[test]
    fn an_id_in_the_audio_doesnt_divide_a_transmission() {
        use crate::dsp::inband::units::{Kind, UnitId};
        enum By {
            System(u32),
            Mdc(u32),
        }
        let talks = |named: &[(f64, By)]| {
            let mut h = held(1, 0, 0, 0, 0);
            h.call.sources.clear();
            for k in 0..100 {
                let t = k as f64 * 0.1;
                for (_, by) in named.iter().filter(|(at, _)| (at - t).abs() < 0.05) {
                    _ = match *by {
                        By::System(src) => CallManager::note_source(&mut h.call, Some(src), t, Default::default()),
                        By::Mdc(unit) => CallManager::note_units(&mut h.call, &mut h.rec.tx, &[UnitId { kind: Kind::Mdc1200, unit, emergency: false }], t),
                    };
                }
                h.rec.push(&[0.1; 800], &[], t);
            }
            h.trim(0.0);
            h.talks()
        };
        use By::*;
        assert_eq!(talks(&[(0.0, Mdc(7)), (4.9, Mdc(9))]), [0]);
        assert_eq!(talks(&[(0.0, System(70_123)), (1.0, Mdc(123)), (3.0, System(70_123))]), [0]);
        assert_eq!(talks(&[(0.0, System(7)), (5.0, System(9)), (5.2, Mdc(9))]), [0, 40_000]);
    }

    #[test]
    fn sources_are_placed_by_where_they_are_in_the_audio() {
        use crate::trunk::calls::CallSource;
        // Three transmissions with dead air between: 2 s at 0 s, a 0.4 s key-up at 10 s, 3 s at 20 s.
        let mut h = held(1, 0, 0, 0, 0);
        for (t0, secs) in [(0.0, 2.0), (10.0, 0.4), (20.0, 3.0)] {
            let mut t = t0;
            let end = h.rec.audio.len() + (secs * SAMPLE_RATE as f64) as usize;
            while h.rec.audio.len() < end {
                h.rec.tx.note(h.rec.audio.len(), t, false);
                h.rec.audio.extend(std::iter::repeat_n(0.1, FRAME_SAMPLES * 9));
                t += 0.18;
            }
        }
        // Granted at -0.5 s; one source heard mid-way through the first, one at the key-up, one in the gap before the last.
        let src = |src, time_s| CallSource { src, time_s, ..Default::default() };
        h.call.start_s = -0.5;
        h.call.sources = vec![src(7, -0.5), src(8, 1.0), src(9, 10.0), src(10, 15.0)];
        let mut all = h.clone();
        all.trim(0.0);
        let at: Vec<_> = all.call.sources.iter().map(|s| s.audio_pos.unwrap()).collect();
        // (Audio comes 9 frames, 1440 samples, at a time: the first transmission is 12 of those, the key-up 3.)
        let chunk = 9 * FRAME_SAMPLES;
        assert_eq!(at, [0, 6 * chunk, 12 * chunk, 15 * chunk], "the key-up starts where the first transmission ends, not 10.5 s in");
        // The key-up left out: who keyed it starts where the next kept audio does.
        h.trim(1.0);
        let at: Vec<_> = h.call.sources.iter().map(|s| s.audio_pos.unwrap()).collect();
        assert_eq!(at, [0, 6 * chunk, 12 * chunk, 12 * chunk]);
        assert_eq!(h.rec.audio.len(), 12 * chunk + 17 * chunk);
    }
}
