//! What's wrong now, as the recorder judges it: one list of [`Problem`]s, each
//! about something by its id ([`About`]), of a kind with its figures ([`What`]),
//! and how serious it is (the SDK's [`Level`]: `Info` a suggestion, `Warning`,
//! `Error`). This module is the one place that judges: its thresholds are here,
//! its judges take plain facts (so they're tested as they are), and the page
//! only shows the list, drawing a threshold where it needs one from
//! `web/src/problems.gen.ts`, which is written from [`THRESHOLDS`].
//!
//! The session judges its sources, sites and systems ([`source`], [`site`],
//! [`system`]) into each `stats` message. Events are the list's edges
//! ([`List::set`]): what appeared or got worse, and what went.

use serde::Serialize;
use trunk_core::trunk::{SiteId, SourceId, SystemId};
pub use trunk_recorder_plugin::Level;

/// A source clipping more than this share of samples, %, has its gain too high
/// (and a gain the tuner tries that clips so is refused, [`crate::tune`]).
pub const CLIP_PCT: f64 = 0.5;
/// A source whose samples peak over this, dBFS, is at full scale: its gain is too high.
pub const FULL_SCALE_DB: f64 = -1.0;
/// A source's frequency error this far from what's applied, ppm, wants its ppm set (AutoTune off).
pub const PPM_OFF: f64 = 2.0;
/// A source delivering its samples this far off its rate (a share) isn't keeping up.
pub const RATE_OFF: f64 = 0.05;
/// A radio's error is a problem this long after it, s.
pub const RADIO_ERROR_S: f64 = 60.0;
/// Seconds of a source's drops and clipping averaged.
pub const RECENT_S: usize = 10;
/// Seconds of a control channel's rate averaged, and of its messages that its share lost is judged over.
pub const RATE_S: usize = 30;
pub const CONTROL_S: usize = 60;
/// A control channel losing more than this share of its messages, %: a warning, then an error.
pub const CONTROL_POOR_PCT: f64 = 10.0;
pub const CONTROL_BAD_PCT: f64 = 30.0;
/// A control channel decoding under this share of its usual rate, once that's over
/// [`USUAL_MIN`] messages a second.
pub const UNDER_USUAL: f64 = 0.6;
pub const USUAL_MIN: f64 = 5.0;
/// A system that lost a call for want of a recorder or a source is missing calls this long after, s.
pub const MISSED_S: f64 = 300.0;

/// The thresholds the page draws by (a meter's zones, a figure's colour), as `web/src/problems.gen.ts` has them.
pub const THRESHOLDS: &[(&str, f64)] = &[("fullScaleDb", FULL_SCALE_DB)];

/// What a problem is about, by id: `{"of": "source", "id": 3}`. Its name is the page's to show.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "of", content = "id", rename_all = "camelCase")]
pub enum About {
    Source(SourceId),
    Site(SiteId),
    System(SystemId),
}

/// A problem's kind and its figures: `{"kind": "clipping", "pct": 2.5}`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum What {
    // ── a source ──
    /// Samples lost, a second: calls lose audio.
    Dropping { per_s: f64 },
    /// What its radio said went wrong.
    RadioError { error: String },
    /// Samples at full scale, %.
    Clipping { pct: f64 },
    /// Its peaks, dBFS, at full scale.
    FullScale { peak_db: f64 },
    /// Its samples a few ADC steps tall for a minute, and no call on it for a day: its gain may be low
    /// (a suggestion: a band can be that quiet at a working gain). `peak_db`: that minute's average.
    GainLow { peak_db: f64 },
    /// Its frequency error, ppm, and the ppm that removes it.
    PpmOff { ppm: f64, apply: Option<f64> },
    /// The rate it delivers samples at, and its own, Hz.
    RateOff { measured_hz: f64, rate_hz: f64 },
    // ── a site ──
    /// Its control channel isn't in any source's band.
    NoControlChannel,
    /// The control channel heard is another system's or site's: why.
    OtherSystem { why: String },
    /// Its control channel stopped decoding: hunting.
    ControlLost,
    /// Control messages lost, %.
    ControlPoor { lost_pct: f64 },
    /// Messages a second, against its usual.
    UnderUsual { rate: f64, usual: f64 },
    // ── a system ──
    /// Calls lost lately for want of a free recorder.
    NoRecorder,
    /// Calls lost lately outside every source's band.
    OutOfBand,
}

impl What {
    /// Its name, as `kind` spells it.
    pub fn kind(&self) -> String {
        serde_json::to_value(self).ok().and_then(|v| v["kind"].as_str().map(str::to_string)).unwrap_or_default()
    }
}

/// Something wrong now.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    pub about: About,
    pub level: Level,
    pub what: What,
    /// Since when, Unix s ([`List::set`]: when it was first judged so).
    pub since: f64,
}

impl Problem {
    fn new(about: &About, (level, what): (Level, What)) -> Problem {
        Problem { about: about.clone(), level, what, since: 0.0 }
    }

    /// The same problem (its kind, about the same thing), however its figures or level changed.
    pub fn same(&self, o: &Problem) -> bool {
        self.about == o.about && std::mem::discriminant(&self.what) == std::mem::discriminant(&o.what)
    }
}

/// One decimal: figures change less often, and read as the page shows them.
fn r1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// A change in the list: a problem that appeared or got worse, or one gone.
#[derive(Clone, Debug, PartialEq)]
pub enum Edge {
    Raised(Problem),
    Gone(Problem),
}

/// The list as last judged, each problem's `since` kept.
#[derive(Clone, Debug, Default)]
pub struct List {
    now: Vec<Problem>,
}

impl List {
    /// The list is now `next` (judged at `t`, Unix s): each problem that was there keeps its
    /// `since`. Its edges: each new one or one more serious than it was, then each gone.
    pub fn set(&mut self, mut next: Vec<Problem>, t: f64) -> Vec<Edge> {
        let mut edges = Vec::new();
        for p in &mut next {
            match self.now.iter().find(|q| q.same(p)) {
                Some(q) => {
                    p.since = q.since;
                    if p.level > q.level {
                        edges.push(Edge::Raised(p.clone()));
                    }
                }
                None => {
                    p.since = t;
                    edges.push(Edge::Raised(p.clone()));
                }
            }
        }
        edges.extend(self.now.drain(..).filter(|q| !next.iter().any(|p| p.same(q))).map(Edge::Gone));
        self.now = next;
        edges
    }

    pub fn problems(&self) -> &[Problem] {
        &self.now
    }

    /// Whether there's a problem of `what`'s kind about `about`.
    pub fn has(&self, about: &About, what: fn(&What) -> bool) -> bool {
        self.now.iter().any(|p| p.about == *about && what(&p.what))
    }
}

// ───────────────────────────── the session's ─────────────────────────────

/// What's known of a running source this second.
#[derive(Clone, Debug, Default)]
pub struct SourceFacts {
    pub id: SourceId,
    /// Samples dropped a second, and the share clipped, %: averages of the last [`RECENT_S`].
    pub drops: f64,
    pub clip_pct: f64,
    /// Its samples' peak this second, dBFS.
    pub peak_db: Option<f64>,
    /// Quiet ([`crate::stats::SampleMeter::quiet`]): its peaks' average, dBFS.
    pub quiet_db: Option<f64>,
    /// The gain tuner found no gain better than the one it has ([`crate::tune::TuneReport::vouches`]).
    pub tuned: bool,
    /// Its last error, and how long ago, s.
    pub error: Option<(String, f64)>,
    /// Its frequency error measured, the correction AutoTune applies, ppm, whether AutoTune is on,
    /// and the ppm that removes the error.
    pub error_ppm: Option<f64>,
    pub applied_ppm: f64,
    pub auto_tune: bool,
    pub ppm_apply: Option<f64>,
    pub rate_hz: f64,
    pub rate_measured: f64,
    pub released: bool,
    pub ended: bool,
}

/// A source's problems: none while it's released or has ended (nothing it should be doing).
pub fn source(f: &SourceFacts) -> Vec<Problem> {
    if f.released || f.ended {
        return Vec::new();
    }
    let mut out = Vec::new();
    if f.drops > 0.0 {
        out.push((Level::Error, What::Dropping { per_s: f.drops.round() }));
    }
    if let Some((e, _)) = f.error.as_ref().filter(|(_, ago)| *ago < RADIO_ERROR_S) {
        out.push((Level::Error, What::RadioError { error: e.clone() }));
    }
    if f.clip_pct > CLIP_PCT {
        out.push((Level::Warning, What::Clipping { pct: r1(f.clip_pct) }));
    } else if let Some(p) = f.peak_db.filter(|p| *p > FULL_SCALE_DB) {
        out.push((Level::Warning, What::FullScale { peak_db: r1(p) }));
    } else if let Some(db) = f.quiet_db.filter(|_| !f.tuned) {
        out.push((Level::Info, What::GainLow { peak_db: db.round() }));
    }
    if let Some(e) = f.error_ppm.filter(|e| !f.auto_tune && (e - f.applied_ppm).abs() > PPM_OFF) {
        out.push((Level::Warning, What::PpmOff { ppm: r1(e), apply: f.ppm_apply }));
    }
    if f.rate_measured > 0.0 && f.rate_hz > 0.0 && (f.rate_measured / f.rate_hz - 1.0).abs() > RATE_OFF {
        out.push((Level::Warning, What::RateOff { measured_hz: f.rate_measured.round(), rate_hz: f.rate_hz }));
    }
    let about = About::Source(f.id);
    out.into_iter().map(|w| Problem::new(&about, w)).collect()
}

/// What's known of a trunked site this second.
#[derive(Clone, Debug, Default)]
pub struct SiteFacts {
    pub id: SiteId,
    /// Its control channel is open (it's among the running sites).
    pub running: bool,
    /// The radio its control channel is on is released.
    pub released: bool,
    pub mismatch: Option<String>,
    /// Decoding this second (none: not said yet).
    pub locked: Option<bool>,
    /// Messages a second: decoded, averaged over [`RATE_S`]; decoded and lost, over [`CONTROL_S`].
    pub rate: Option<f64>,
    pub good: f64,
    pub bad: f64,
    /// Its usual rate decoded (none: not known yet).
    pub usual: Option<f64>,
}

/// A site's problem, its worst only: one lost isn't also poor.
pub fn site(f: &SiteFacts) -> Option<Problem> {
    let w = if !f.running {
        (Level::Error, What::NoControlChannel)
    } else if f.released {
        return None;
    } else if let Some(why) = &f.mismatch {
        (Level::Error, What::OtherSystem { why: why.clone() })
    } else if f.locked == Some(false) {
        (Level::Error, What::ControlLost)
    } else {
        let rate = f.rate?;
        let lost = if f.good + f.bad > 0.0 { 100.0 * f.bad / (f.good + f.bad) } else { 0.0 };
        match f.usual {
            Some(u) if u > USUAL_MIN && rate < u * UNDER_USUAL => (Level::Warning, What::UnderUsual { rate: r1(rate), usual: r1(u) }),
            _ if lost > CONTROL_BAD_PCT => (Level::Error, What::ControlPoor { lost_pct: lost.round() }),
            _ if lost > CONTROL_POOR_PCT => (Level::Warning, What::ControlPoor { lost_pct: lost.round() }),
            _ => return None,
        }
    };
    Some(Problem::new(&About::Site(f.id), w))
}

/// A system's problems: calls lost for want of a recorder, or outside every band, within [`MISSED_S`]
/// (`no_recorder`, `no_source`: when the last was, Unix s) of `now`.
pub fn system(id: SystemId, no_recorder: Option<f64>, no_source: Option<f64>, now: f64) -> Vec<Problem> {
    let lately = |at: Option<f64>| at.is_some_and(|t| now - t < MISSED_S);
    let about = About::System(id);
    let mut out = Vec::new();
    if lately(no_recorder) {
        out.push(Problem::new(&about, (Level::Warning, What::NoRecorder)));
    }
    if lately(no_source) {
        out.push(Problem::new(&about, (Level::Warning, What::OutOfBand)));
    }
    out
}

/// A control channel's usual rate: the average of its last day's quarter hours, once there are
/// six ([`Usual::rate`]), as the dashboard's history shows it.
#[derive(Clone, Debug, Default)]
pub struct Usual {
    /// The quarter hours' averages, oldest first, and the one being filled (sum, minutes).
    quarters: std::collections::VecDeque<f64>,
    filling: (f64, u32),
}

impl Usual {
    /// Quarter hours kept (a day), and needed before it's known.
    const KEPT: usize = 96;
    const NEEDED: usize = 6;

    /// One minute's average rate.
    pub fn minute(&mut self, rate: f64) {
        self.filling.0 += rate;
        self.filling.1 += 1;
        if self.filling.1 == 15 {
            if self.quarters.len() == Self::KEPT {
                self.quarters.pop_front();
            }
            self.quarters.push_back(self.filling.0 / 15.0);
            self.filling = (0.0, 0);
        }
    }

    pub fn rate(&self) -> Option<f64> {
        (self.quarters.len() >= Self::NEEDED).then(|| self.quarters.iter().sum::<f64>() / self.quarters.len() as f64)
    }
}

/// The page's table of thresholds (`web/src/problems.gen.ts`), from [`THRESHOLDS`].
#[cfg(test)]
fn thresholds_ts() -> String {
    let mut ts = String::from("// Written from the recorder's thresholds (trunk-app problems.rs, THRESHOLDS): don't edit.\n// `TRP_WRITE=1 cargo test -p trunk-app the_webs_thresholds_are_these` writes it again.\n\n/** The levels the recorder judges problems by, for drawing (a meter's zones, a figure's colour): the recorder judges, the page draws. */\nexport const THRESHOLDS = {\n");
    for (k, v) in THRESHOLDS {
        ts += &format!("  {k}: {v},\n");
    }
    ts += "} as const;\n";
    ts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(ps: &[Problem]) -> Vec<String> {
        ps.iter().map(|p| format!("{}:{}", p.what.kind(), p.level.name())).collect()
    }

    #[test]
    fn the_webs_thresholds_are_these() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/src/problems.gen.ts");
        let ts = thresholds_ts();
        if std::env::var_os("TRP_WRITE").is_some() {
            std::fs::write(&path, &ts).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), ts, "web/src/problems.gen.ts is out of date: TRP_WRITE=1 cargo test -p trunk-app the_webs_thresholds_are_these");
    }

    /// A problem names what it's about by id, its kind and figures apart.
    #[test]
    fn a_problem_in_json() {
        let p = Problem { about: About::Source(SourceId(3)), level: Level::Warning, what: What::Clipping { pct: 2.5 }, since: 100.0 };
        assert_eq!(serde_json::to_value(&p).unwrap(), serde_json::json!({ "about": { "of": "source", "id": 3 }, "level": "warning", "what": { "kind": "clipping", "pct": 2.5 }, "since": 100.0 }));
        let p = Problem { about: About::Site(SiteId(2)), level: Level::Error, what: What::NoControlChannel, since: 1.0 };
        assert_eq!(serde_json::to_value(&p).unwrap()["what"], serde_json::json!({ "kind": "noControlChannel" }));
        assert_eq!(What::PpmOff { ppm: 1.0, apply: None }.kind(), "ppmOff");
    }

    /// A source: drops and errors are errors; clipping, then full scale, then quiet (unless the
    /// tuner found its gain as good as any) say its gain; a ppm off with AutoTune off; a rate off.
    #[test]
    fn a_sources_problems() {
        let f = SourceFacts { id: SourceId(1), rate_hz: 2_400_000.0, rate_measured: 2_400_000.0, ..Default::default() };
        assert!(source(&f).is_empty(), "clean");
        assert_eq!(kinds(&source(&SourceFacts { drops: 1.0, clip_pct: 0.6, ..f.clone() })), ["dropping:error", "clipping:warning"]);
        assert!(source(&SourceFacts { clip_pct: CLIP_PCT, ..f.clone() }).is_empty(), "at the line: fine");
        assert_eq!(kinds(&source(&SourceFacts { peak_db: Some(-0.5), ..f.clone() })), ["fullScale:warning"]);
        assert!(source(&SourceFacts { peak_db: Some(-1.0), ..f.clone() }).is_empty());
        assert_eq!(kinds(&source(&SourceFacts { quiet_db: Some(-34.0), ..f.clone() })), ["gainLow:info"], "a suggestion");
        assert!(source(&SourceFacts { quiet_db: Some(-34.0), tuned: true, ..f.clone() }).is_empty(), "the tuner found none better");
        assert_eq!(kinds(&source(&SourceFacts { error: Some(("USB gone".into(), 30.0)), ..f.clone() })), ["radioError:error"]);
        assert!(source(&SourceFacts { error: Some(("USB gone".into(), 61.0)), ..f.clone() }).is_empty(), "long past");
        assert_eq!(kinds(&source(&SourceFacts { error_ppm: Some(3.1), ..f.clone() })), ["ppmOff:warning"]);
        assert!(source(&SourceFacts { error_ppm: Some(3.1), auto_tune: true, ..f.clone() }).is_empty(), "AutoTune corrects it");
        assert!(source(&SourceFacts { error_ppm: Some(3.1), applied_ppm: 2.0, ..f.clone() }).is_empty());
        assert_eq!(kinds(&source(&SourceFacts { rate_measured: 2_200_000.0, ..f.clone() })), ["rateOff:warning"]);
        assert!(source(&SourceFacts { drops: 5.0, released: true, ..f.clone() }).is_empty(), "released: nothing to judge");
    }

    /// A site: no control channel, another's, lost, then under its usual or losing messages.
    #[test]
    fn a_sites_problem() {
        let f = SiteFacts { id: SiteId(4), running: true, locked: Some(true), rate: Some(20.0), good: 95.0, bad: 5.0, ..Default::default() };
        assert_eq!(site(&f), None);
        let k = |f: SiteFacts| site(&f).map(|p| format!("{}:{}", p.what.kind(), p.level.name()));
        assert_eq!(k(SiteFacts { running: false, ..f.clone() }).as_deref(), Some("noControlChannel:error"));
        assert_eq!(k(SiteFacts { released: true, locked: Some(false), ..f.clone() }), None, "its radio released: not a red light");
        assert_eq!(k(SiteFacts { mismatch: Some("NAC 293".into()), ..f.clone() }).as_deref(), Some("otherSystem:error"));
        assert_eq!(k(SiteFacts { locked: Some(false), bad: 95.0, ..f.clone() }).as_deref(), Some("controlLost:error"), "lost, not also poor");
        assert_eq!(k(SiteFacts { rate: None, ..f.clone() }), None, "starting");
        assert_eq!(k(SiteFacts { good: 85.0, bad: 15.0, ..f.clone() }).as_deref(), Some("controlPoor:warning"));
        assert_eq!(k(SiteFacts { good: 60.0, bad: 40.0, ..f.clone() }).as_deref(), Some("controlPoor:error"));
        assert_eq!(k(SiteFacts { usual: Some(40.0), ..f.clone() }).as_deref(), Some("underUsual:warning"));
        assert_eq!(k(SiteFacts { usual: Some(30.0), ..f.clone() }), None, "20 of 30 is two thirds");
        assert_eq!(k(SiteFacts { rate: Some(1.0), usual: Some(4.0), ..f.clone() }), None, "a channel that quiet has no usual to fall from");
    }

    #[test]
    fn a_system_missing_calls() {
        let k = |r, s| kinds(&system(SystemId(1), r, s, 1000.0));
        assert_eq!(k(Some(900.0), None), ["noRecorder:warning"]);
        assert_eq!(k(Some(600.0), Some(999.0)), ["outOfBand:warning"], "five minutes on, no longer");
    }

    #[test]
    fn usual_is_the_days_quarter_hours() {
        let mut u = Usual::default();
        for _ in 0..(15 * 5) {
            u.minute(10.0);
        }
        assert_eq!(u.rate(), None, "five quarter hours");
        for _ in 0..15 {
            u.minute(40.0);
        }
        assert_eq!(u.rate(), Some(15.0));
    }

    /// The list keeps each problem's since; its edges are what appeared or got worse, and what went.
    #[test]
    fn the_lists_edges() {
        let p = |what: What, level| Problem { about: About::Source(SourceId(1)), level, what, since: 0.0 };
        let mut l = List::default();
        let e = l.set(vec![p(What::Clipping { pct: 1.0 }, Level::Warning)], 10.0);
        assert!(matches!(&e[..], [Edge::Raised(x)] if x.since == 10.0));
        assert!(l.set(vec![p(What::Clipping { pct: 3.0 }, Level::Warning)], 11.0).is_empty(), "its figures changed: no news");
        assert_eq!(l.problems()[0].since, 10.0);
        let e = l.set(vec![p(What::Clipping { pct: 3.0 }, Level::Error), p(What::Dropping { per_s: 5.0 }, Level::Error)], 12.0);
        assert_eq!(e.len(), 2, "worse, and new");
        let e = l.set(vec![p(What::Dropping { per_s: 5.0 }, Level::Error)], 13.0);
        assert!(matches!(&e[..], [Edge::Gone(x)] if x.what.kind() == "clipping"));
        assert!(l.has(&About::Source(SourceId(1)), |w| matches!(w, What::Dropping { .. })));
    }
}
