//! Plugins as the interface sees them: what's installed and what each is
//! (`plugins` messages), how each is doing while recording (`pluginRuntime`),
//! installing and removing them. Their settings are in the config (see
//! [`super`]); when a saved config changes them while recording, the server
//! calls [`Plugins::reload`], which swaps in a new [`PluginHost`].
//!
//! Browser → server: `plugins` (the list), `addPlugin {path}`, `removePlugin
//! {id}` (the server forgets it in the config), `store {kind: "plugin",
//! refresh?}` (the registry's list), `install {kind: "plugin", id}` (from the
//! registry; also an update) or `install {kind: "plugin", repository, tag?}`
//! (a GitHub release that isn't in it). Server → browser: `plugins`,
//! `pluginRuntime {id, runtime}` (its state, counts and recent log, as they
//! change), `store`, and `installProgress {kind, key, id, stage, message?}`
//! as an install goes ("finding", "downloading", "checking", "installing",
//! then "done" or "failed").

use trunk_app::delay::Delays;
use trunk_app::protocol::{body, Install, StoreKind, ToClient};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;
use serde_json::{json, Value};
use trunk_core::metrics::{key_part, Sink};
use trunk_recorder_plugin::{Level, Manifest, Metrics, Outcome, State};

use super::hold::Hold;
use super::host::{Notes, SAY_EVERY};
use super::launch::{takes_live, Launch, Unset};
use super::store::{self, Catalog};
use crate::store::Shelf;
use super::{executable, plugins_dir, try_describe, DescribeError, Archive, Encoder, Note, PluginHost, Spec};
use crate::config::{Config, CopyId, PluginSetup};
use crate::runtime::{publish, Hub};

/// How a plugin is doing, for the interface.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Runtime {
    /// Off (not recording, or disabled), starting, or what it said, worst of its copies' and notices'.
    pub state: State,
    pub message: String,
    /// Calls handled since recording started.
    pub ok: u64,
    /// Not for it.
    pub skipped: u64,
    /// The service turned it away, as it means to.
    pub declined: u64,
    pub failed: u64,
    pub last_failure: String,
    /// Why calls were skipped, declined or failed (what the plugin said of each), most first.
    pub reasons: Vec<Reason>,
    /// Its recent log lines.
    pub log: VecDeque<LogEntry>,
    /// What it last said of its work (queue, timing, services), if it says.
    pub metrics: Option<Metrics>,
    /// Unix s of its last result, last success, last failure.
    pub last_result: Option<f64>,
    pub last_ok: Option<f64>,
    pub last_fail: Option<f64>,
    /// Its process: restarts, events dropped (it fell behind), up for (s).
    pub restarts: u64,
    pub dropped: u64,
    pub uptime_s: Option<f64>,
    /// Finished calls waiting out a delay for it (its copies' too).
    pub held: usize,
    /// Calls it was given and never reported on within the hour the recorder waits: none of
    /// the counts above, which are what it said.
    pub unreported: u64,
    /// Results per minute, the last hour: (minute start, Unix s; [ok, skipped, declined, failed,
    /// unreported]).
    pub minutes: VecDeque<(i64, [u32; 5])>,
    /// What it says stays true until it says otherwise (settings to fix), beside `message`:
    /// `state` is the worst of its status and these.
    pub notices: Vec<RuntimeNotice>,
    /// The keys of its own required settings some copy that's on leaves empty ([`Launch::stops`]):
    /// that copy isn't started until they're filled in, and the interface says the plugin needs
    /// setting up. Which copy, and what its systems need: [`CopyRuntime::needs`].
    pub needs: Vec<String>,
    /// Each copy's own state, counts and figures ([`CopyRuntime`]), by its number: the plugin's
    /// `state`, `message`, counts and `metrics` are what its copies' come to.
    #[serde(serialize_with = "copy_runtimes")]
    copies: BTreeMap<CopyId, CopyRuntime>,
    /// Each copy's notices, by key.
    #[serde(skip)]
    copy_notices: BTreeMap<(CopyId, String), (State, String)>,
    /// What each copy is called in what the card says of it ([`super::copy_title`]): none for
    /// a plugin's only copy.
    #[serde(skip)]
    titles: BTreeMap<CopyId, String>,
    /// When its log last said how many calls it never reported on.
    #[serde(skip)]
    unreported_said: Option<Instant>,
}

/// [`Runtime::copies`] for the interface: a list, by number.
fn copy_runtimes<S: serde::Serializer>(copies: &BTreeMap<CopyId, CopyRuntime>, s: S) -> Result<S::Ok, S::Error> {
    s.collect_seq(copies.values())
}

/// One copy of a plugin, how it's doing (`runtime.copies[]`): what its card's block for it shows,
/// and what its problem is judged from. Its words are its own (not said to be the copy's).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyRuntime {
    /// Its number ([`CopyId`]).
    pub copy: u32,
    pub state: State,
    pub message: String,
    /// Its results since recording started, as the plugin's.
    pub ok: u64,
    pub skipped: u64,
    pub declined: u64,
    pub failed: u64,
    pub unreported: u64,
    pub last_failure: String,
    /// What it last said of its work (queue, timing, services), if it says.
    pub metrics: Option<Metrics>,
    /// Its required settings left empty, its own and its systems' ([`Launch::unset`]). Judged from
    /// the config as it is ([`Plugins::judge`]), the copy on or off, recording or not.
    pub needs: Vec<Unset>,
    /// A change to its own settings is taken as it runs ([`takes_live`]); else it restarts with it.
    pub live: bool,
    /// Its results per minute, the last hour (as the plugin's `minutes`): what its problem goes by.
    #[serde(skip)]
    minutes: VecDeque<(i64, [u32; 5])>,
}

impl CopyRuntime {
    fn new(copy: CopyId, state: State) -> CopyRuntime {
        CopyRuntime { copy: copy.0, state, message: String::new(), ok: 0, skipped: 0, declined: 0, failed: 0, unreported: 0, last_failure: String::new(), metrics: None, needs: Vec::new(), live: false, minutes: VecDeque::new() }
    }

    /// This copy as its plugin starts: nothing said or counted yet, but what the config says of it.
    fn afresh(&self, state: State) -> CopyRuntime {
        CopyRuntime { needs: self.needs.clone(), live: self.live, ..CopyRuntime::new(CopyId(self.copy), state) }
    }
}

/// One of a plugin's notices: its state (warning, error, or ok), and what it says.
#[derive(Clone, Debug, Serialize)]
pub struct RuntimeNotice {
    pub state: State,
    pub message: String,
}

impl Default for Runtime {
    fn default() -> Self {
        Runtime {
            state: State::Off,
            message: String::new(),
            ok: 0,
            skipped: 0,
            declined: 0,
            failed: 0,
            last_failure: String::new(),
            reasons: Vec::new(),
            log: VecDeque::new(),
            metrics: None,
            last_result: None,
            last_ok: None,
            last_fail: None,
            restarts: 0,
            dropped: 0,
            uptime_s: None,
            held: 0,
            unreported: 0,
            minutes: VecDeque::new(),
            notices: Vec::new(),
            needs: Vec::new(),
            copies: BTreeMap::new(),
            copy_notices: BTreeMap::new(),
            titles: BTreeMap::new(),
            unreported_said: None,
        }
    }
}

/// A reason a plugin gave for calls it skipped, declined or failed (its `call.result` message, as it
/// said it), and how many. None: it gave none. `rest`: the calls of all the reasons past those kept apart.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Reason {
    pub outcome: Outcome,
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub rest: bool,
    pub calls: u64,
}

/// Reasons kept apart for each outcome; the rest are counted together.
const REASONS: usize = 8;

impl Runtime {
    /// Copy `copy`'s part ([`CopyRuntime`]).
    fn copy(&mut self, copy: CopyId) -> &mut CopyRuntime {
        self.copies.entry(copy).or_insert_with(|| CopyRuntime::new(copy, State::Starting))
    }

    /// Copy `copy`'s result: counted, in its minute, and (all but done) by what the plugin said;
    /// the copy's too. `failure`: what a failure is said to be (with which call).
    fn count(&mut self, copy: CopyId, outcome: Outcome, message: &str, failure: &str) {
        let t = crate::clock::unix_s();
        // (A copy removed since: the plugin's alone.)
        if let Some(k) = self.copies.get_mut(&copy) {
            minute(&mut k.minutes, t)[outcome as usize] += 1;
            match outcome {
                Outcome::Ok => k.ok += 1,
                Outcome::Skipped => k.skipped += 1,
                Outcome::Declined => k.declined += 1,
                Outcome::Failed => (k.failed, k.last_failure) = (k.failed + 1, failure.to_string()),
            }
        }
        self.last_result = Some(t);
        minute(&mut self.minutes, t)[outcome as usize] += 1;
        match outcome {
            Outcome::Ok => {
                self.ok += 1;
                self.last_ok = Some(t);
                return;
            }
            Outcome::Skipped => self.skipped += 1,
            Outcome::Declined => self.declined += 1,
            Outcome::Failed => {
                self.failed += 1;
                self.last_fail = Some(t);
            }
        }
        let said = Some(message.trim()).filter(|m| !m.is_empty());
        let apart = |r: &Reason| r.outcome == outcome && !r.rest;
        let known = self.reasons.iter().any(|r| apart(r) && r.reason.as_deref() == said);
        let rest = !known && self.reasons.iter().filter(|r| apart(r)).count() >= REASONS;
        match self.reasons.iter_mut().find(|r| r.outcome == outcome && if rest { r.rest } else { !r.rest && r.reason.as_deref() == said }) {
            Some(r) => r.calls += 1,
            None => self.reasons.push(Reason { outcome, reason: said.filter(|_| !rest).map(String::from), rest, calls: 1 }),
        }
        self.reasons.sort_by_key(|r| std::cmp::Reverse(r.calls));
    }

    /// A call it never reported on: unreported, in its minute (its last result and failures stay
    /// what it said); its log says how many, at most every [`SAY_EVERY`].
    fn no_result(&mut self, copy: CopyId) -> Option<String> {
        let t = crate::clock::unix_s();
        if let Some(k) = self.copies.get_mut(&copy) {
            minute(&mut k.minutes, t)[4] += 1;
            k.unreported += 1;
        }
        minute(&mut self.minutes, t)[4] += 1;
        self.unreported += 1;
        if self.unreported_said.is_some_and(|s| s.elapsed() <= SAY_EVERY) {
            return None;
        }
        self.unreported_said = Some(Instant::now());
        let text = format!("didn't report on {} call(s) within an hour, so far", self.unreported);
        self.add_log(copy, Level::Warning, text.clone());
        Some(text)
    }

    /// A line in its log (none at Debug), the newest [`LOG_LINES`].
    fn add_log(&mut self, copy: CopyId, level: Level, text: String) {
        if level != Level::Debug {
            self.log.push_back(LogEntry { time: crate::clock::unix_s(), copy: copy.0, level, text });
            if self.log.len() > LOG_LINES {
                self.log.pop_front();
            }
        }
    }

    /// Copy `copy`'s state: the plugin's is the worst of its copies' and their notices.
    fn set_state(&mut self, copy: CopyId, state: State, message: &str) {
        let k = self.copy(copy);
        (k.state, k.message) = (state, message.to_string());
        self.fold();
    }

    /// Copy `copy`'s notice `key`, or with no `state`, none.
    fn set_notice(&mut self, copy: CopyId, key: &str, state: Option<State>, message: &str) {
        let k = (copy, key.to_string());
        match state {
            Some(st) => drop(self.copy_notices.insert(k, (st, message.to_string()))),
            None => drop(self.copy_notices.remove(&k)),
        }
        self.fold();
    }

    /// Copy `copy`'s process ended: what it said stays true (its notices, its figures) goes with
    /// it. Its state stays, for whoever ended it to say; its counts are the recording's.
    fn ended(&mut self, copy: CopyId) {
        self.copy_notices.retain(|(c, _), _| *c != copy);
        if let Some(k) = self.copies.get_mut(&copy) {
            k.metrics = None;
        }
        self.sum_metrics();
        self.fold();
    }

    /// The plugins stopped with the recording: each copy's run ended, and it's off, but for one
    /// that failed (why stays).
    fn stopped(&mut self) {
        for c in self.copies.keys().copied().collect::<Vec<_>>() {
            self.ended(c);
        }
        for k in self.copies.values_mut().filter(|k| k.state != State::Error || k.message.is_empty()) {
            k.state = State::Off;
            k.message.clear();
        }
        (self.state, self.uptime_s) = (State::Off, None);
        self.message.clear();
        self.fold();
    }

    /// `state` and `message`: the worst of the copies' states and notices (of equals, a state
    /// before a notice, and the first copy's).
    fn fold(&mut self) {
        let titles = &self.titles;
        let said = |c: CopyId, m: &str| match titles.get(&c) {
            Some(t) if !m.is_empty() => format!("{t}: {m}"),
            _ => m.to_string(),
        };
        let states = self.copies.iter().map(|(c, k)| (*c, k.state, &k.message));
        let notices = self.copy_notices.iter().map(|((c, _), (s, m))| (*c, *s, m));
        let all: Vec<_> = states.chain(notices).collect();
        if let Some((c, st, msg)) = all.into_iter().rev().max_by_key(|(_, s, _)| *s) {
            self.state = st;
            self.message = said(c, msg);
        }
        self.notices = self.copy_notices.iter().map(|((c, _), (s, m))| RuntimeNotice { state: *s, message: said(*c, m) }).collect();
    }

    /// Copy `copy`'s worst: its state or one of its notices (of equals, its state), and its words.
    fn copy_worst(&self, copy: CopyId) -> Option<(State, &str)> {
        let own = self.copies.get(&copy).map(|k| (k.state, k.message.as_str()));
        let notices = self.copy_notices.iter().filter(|((c, _), _)| *c == copy).map(|(_, (s, m))| (*s, m.as_str()));
        own.into_iter().chain(notices).rev().max_by_key(|(s, _)| *s)
    }

    /// Copy `copy`'s figures, and the plugin's with them.
    fn set_metrics(&mut self, copy: CopyId, m: Metrics) {
        self.copy(copy).metrics = Some(m);
        self.sum_metrics();
    }

    /// The plugin's figures: its copies' together (none has any: none).
    fn sum_metrics(&mut self) {
        let mut all = self.copies.values().filter_map(|k| k.metrics.as_ref());
        let Some(mut sum) = all.next().cloned() else {
            self.metrics = None;
            return;
        };
        let add = |a: &mut Option<u64>, b: Option<u64>| {
            if b.is_some() {
                *a = Some(a.unwrap_or(0) + b.unwrap_or(0));
            }
        };
        let max = |a: &mut Option<f64>, b: Option<f64>| {
            if b > *a {
                *a = b;
            }
        };
        for m in all {
            add(&mut sum.queued, m.queued);
            add(&mut sum.retrying, m.retrying);
            add(&mut sum.in_flight, m.in_flight);
            add(&mut sum.retries, m.retries);
            add(&mut sum.bytes_sent, m.bytes_sent);
            max(&mut sum.latency_ms, m.latency_ms);
            max(&mut sum.last_ok, m.last_ok);
            if m.last_error > sum.last_error {
                (sum.last_error, sum.last_error_text) = (m.last_error, m.last_error_text.clone());
            }
            sum.endpoints.extend(m.endpoints.iter().cloned());
        }
        self.metrics = Some(sum);
    }

    /// For the dashboard's series: 0 ok, 1 warning, 2 error (off: nothing).
    fn state_code(&self) -> Option<f64> {
        match self.state {
            State::Ok | State::Starting => Some(0.0),
            State::Warning => Some(1.0),
            State::Error => Some(2.0),
            State::Off => None,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct LogEntry {
    /// Unix seconds.
    pub time: f64,
    /// The copy that said it, by its number ([`CopyId`]).
    pub copy: u32,
    pub level: Level,
    pub text: String,
}

const LOG_LINES: usize = 50;

/// The minute `t` (Unix s) is in, its counts in `minutes`: the newest, the last hour kept.
fn minute(minutes: &mut VecDeque<(i64, [u32; 5])>, t: f64) -> &mut [u32; 5] {
    let m = (t as i64).div_euclid(60) * 60;
    if minutes.back().is_none_or(|b| b.0 != m) {
        minutes.push_back((m, [0; 5]));
        while minutes.front().is_some_and(|f| f.0 <= m - 3600) {
            minutes.pop_front();
        }
    }
    &mut minutes.back_mut().unwrap().1
}

/// What `minutes` come to in the hour up to `t` (Unix s): those older are only let go of when the
/// next result comes, which may be never.
fn last_hour(minutes: &VecDeque<(i64, [u32; 5])>, t: f64) -> [u64; 5] {
    let from = (t as i64).div_euclid(60) * 60 - 3600;
    minutes.iter().filter(|m| m.0 > from).fold([0; 5], |a, (_, b)| std::array::from_fn(|i| a[i] + b[i] as u64))
}

/// An executable's modification time, and what `--describe` said then.
type Described = (Option<SystemTime>, Result<Manifest, String>);

/// `h` once nothing else uses it (the engine or finish thread may hold it
/// for the call in hand), to shut it down.
fn alone(mut h: Arc<PluginHost>) -> PluginHost {
    loop {
        match Arc::try_unwrap(h) {
            Ok(h) => return h,
            Err(back) => {
                h = back;
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

/// What a recording's plugins start with: the systems and radios (as the run has them: a change to
/// either waits for the next Start), the capture folder, what answers their `calls.query` and what
/// saves their `settings.save`.
type StartEnv = (Vec<super::RunSystem>, Vec<trunk_recorder_plugin::SourceScope>, PathBuf, super::Calls, super::Saves, super::Products);

/// Each plugin's [`Runtime`], by its id, and which host's plugins they're of.
#[derive(Default)]
struct Runtimes {
    of: BTreeMap<String, Runtime>,
    /// Counts the hosts started: one replaced still finishes in the background, and what its
    /// plugins say of themselves meanwhile isn't how the new ones are ([`Plugins::notes`]).
    host: u64,
}

impl std::ops::Deref for Runtimes {
    type Target = BTreeMap<String, Runtime>;
    fn deref(&self) -> &Self::Target {
        &self.of
    }
}

impl std::ops::DerefMut for Runtimes {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.of
    }
}

/// The plugins' part of the app's shared state.
pub struct Plugins {
    /// The plugins running while recording ([`Plugins::host`]: a clone, used without the lock).
    host: Mutex<Option<Arc<PluginHost>>>,
    /// Calls whose files wait on the plugins' results.
    pub archive: Arc<Archive>,
    /// What plugins are to have late (their delays), until it's due.
    pub hold: Arc<Hold>,
    /// What the running recording's plugins were started with, to restart them.
    env: Mutex<Option<StartEnv>>,
    /// Set once the plugins last started may run: those before them have exited. Locked while they're
    /// swapped, so each waits for the ones just before it.
    go: Mutex<Arc<AtomicBool>>,
    runtime: Arc<Mutex<Runtimes>>,
    /// Manifests by executable (and its modification time): `--describe` runs once per build.
    manifests: Mutex<HashMap<PathBuf, Described>>,
    /// The registry's list, and the installs under way.
    shelf: Shelf<store::Index>,
    hub: Hub,
    /// Where health changes go as events (the dashboard's feed, alert watchers).
    monitor: Arc<trunk_app::stats::Shared>,
}

impl Plugins {
    pub fn new(hub: Hub, monitor: Arc<trunk_app::stats::Shared>) -> Plugins {
        let archive: Arc<Archive> = Arc::default();
        let p = Plugins {
            monitor,
            host: Mutex::new(None),
            hold: Hold::new(archive.clone()),
            archive,
            env: Mutex::new(None),
            go: Mutex::new(Arc::new(AtomicBool::new(true))),
            runtime: Arc::default(),
            manifests: Mutex::new(HashMap::new()),
            shelf: Shelf::new(&store::REGISTRY),
            hub,
        };
        p.hold.set_notes(p.notes(None));
        p.archive.set_notes(p.card_notes(None));
        p
    }

    /// Keep held calls on disk from now on, take back those the run before
    /// left there, and time them by `cfg`'s delays. The same for the calls a plugin
    /// still had when the run before stopped ([`Archive::keep_in`]); then the frames files of calls
    /// neither has are deleted ([`Archive::keep_frames_in`]).
    pub fn open_hold(&self, cfg: &Config) {
        self.set_delays(cfg);
        self.archive.keep_in(&crate::paths::data_dir().join("plugin-waiting.json"));
        self.hold.open(&crate::paths::data_dir().join("plugin-hold"));
        self.archive.keep_frames_in(&crate::paths::data_dir().join("plugin-frames.jsonl"), Path::new(&cfg.recording.capture_dir));
    }

    /// The config's plugin delays changed (or may have): what's held is timed by them.
    pub fn set_delays(&self, cfg: &Config) {
        self.hold.set_delays(Delays::of(cfg));
    }

    /// The longest plugin delay: how long a call's files may wait for its plugins, besides their own time.
    pub fn longest_delay(&self) -> Duration {
        self.hold.longest()
    }

    /// The installed plugins (in the plugins folder) and those the config names.
    fn entries(cfg: &Config) -> BTreeMap<String, PluginSetup> {
        let mut all = cfg.plugins.clone();
        if let Ok(rd) = std::fs::read_dir(plugins_dir()) {
            for d in rd.flatten() {
                let id = d.file_name().to_string_lossy().to_string();
                if store::valid_id(&id) && executable(&id, &PluginSetup::default()).is_file() {
                    all.entry(id).or_default();
                }
            }
        }
        all
    }

    /// What `cfg` says of each copy of each plugin, by the rules it's run by ([`Launch`]), recording
    /// or not: its required settings left empty ([`CopyRuntime::needs`], and the plugin's
    /// [`Runtime::needs`]) and whether it takes changes live ([`CopyRuntime::live`]). Every copy the
    /// config has is there with its answer. The `pluginRuntime` of each plugin whose answer changed.
    fn judge(&self, cfg: &Config) -> Vec<ToClient> {
        let systems = super::systems_of(cfg);
        let mut changed = Vec::new();
        for (id, e) in Self::entries(cfg) {
            let Ok(m) = self.manifest(&executable(&id, &e)) else { continue };
            let mut keys: BTreeSet<String> = BTreeSet::new();
            let mut copies: BTreeMap<CopyId, (Vec<Unset>, bool)> = BTreeMap::new();
            for s in Spec::of(cfg, &id, &e) {
                let l = Launch::of(&s, &m, &systems);
                if e.copy(s.copy).is_some_and(|c| c.enabled) {
                    keys.extend(l.stops().map(|u| u.key.clone()));
                }
                copies.insert(s.copy, (l.unset, takes_live(&m, &l.told)));
            }
            let keys: Vec<String> = keys.into_iter().collect();
            let mut rt = self.runtime.lock().unwrap();
            let r = rt.entry(id.clone()).or_default();
            let same = r.needs == keys && r.copies.len() == copies.len() && copies.iter().all(|(c, (needs, live))| r.copies.get(c).is_some_and(|k| (&k.needs, k.live) == (needs, *live)));
            if same {
                continue;
            }
            r.needs = keys;
            r.copies.retain(|c, _| copies.contains_key(c));
            for (c, (needs, live)) in copies {
                let k = r.copies.entry(c).or_insert_with(|| CopyRuntime::new(c, State::Off));
                (k.needs, k.live) = (needs, live);
            }
            changed.push(ToClient::PluginRuntime { id, runtime: json!(r) });
        }
        changed
    }

    fn manifest(&self, exe: &Path) -> Result<Manifest, String> {
        let mtime = std::fs::metadata(exe).and_then(|m| m.modified()).ok();
        if let Some((t, m)) = self.manifests.lock().unwrap().get(exe) {
            if *t == mtime {
                return m.clone();
            }
        }
        let m = if exe.is_file() { try_describe(exe) } else { Err(DescribeError { text: format!("{} isn't there", exe.display()), timed_out: false }) };
        // (Not finishing in time is the machine's state, not the build's: asked again next time.)
        if !matches!(&m, Err(e) if e.timed_out) {
            self.manifests.lock().unwrap().insert(exe.to_path_buf(), (mtime, m.clone().map_err(|e| e.text)));
        }
        m.map_err(|e| e.text)
    }

    /// The `plugins` message: what's installed and what each is. (Their
    /// settings are in the config.)
    pub fn list(&self, cfg: &Config) -> ToClient {
        let all = Self::entries(cfg);
        // (Told as it's changed by a config change; here, as it is now.)
        self.judge(cfg);
        let runtime = self.runtime.lock().unwrap().clone();
        let plugins: Vec<Value> = all
            .iter()
            .map(|(id, e)| {
                let exe = executable(id, e);
                let (manifest, problem) = match self.manifest(&exe) {
                    Ok(m) => (Some(m), None),
                    Err(p) => (None, Some(p)),
                };
                json!({
                    "id": id,
                    "path": exe,
                    // A build of the user's own (not installed in the plugins folder).
                    "custom": !e.path.is_empty(),
                    // Installed from this GitHub repository, not the registry.
                    "unlistedFrom": if e.path.is_empty() { store::unlisted_from(id) } else { None },
                    "manifest": manifest,
                    "problem": problem,
                    "runtime": runtime.get(id).cloned().unwrap_or_default(),
                })
            })
            .collect();
        let found = Encoder::find(cfg.recording.m4a.encoder).map(|e| e.name());
        ToClient::Plugins(body(json!({ "plugins": plugins, "encoderFound": found })))
    }

    /// The problems of each copy of a plugin that's on ([`trunk_app::problems::plugin`], by its
    /// label): it can't be run, or while it runs, a service it talks to down, its own word, or too
    /// many of its last hour's calls failed. Each copy is judged by its own.
    pub fn problems(&self, cfg: &Config) -> Vec<trunk_app::problems::Problem> {
        use trunk_app::problems::{plugin, PluginFacts};
        let now = crate::clock::unix_s();
        let facts: Vec<(PluginFacts, PathBuf)> = {
            let rt = self.runtime.lock().unwrap();
            let on = cfg.plugins.iter().flat_map(|(id, e)| e.copies.iter().filter(|c| c.enabled).map(move |c| (id, e, c.id)));
            on.map(|(id, e, copy)| {
                let mut f = PluginFacts { id: copy.label(id), ..Default::default() };
                if let Some((r, k)) = rt.get(id).and_then(|r| Some((r, r.copies.get(&copy)?))).filter(|(_, k)| k.state != State::Off) {
                    f.state = match r.copy_worst(copy) {
                        Some((State::Warning, m)) => Some((Level::Warning, m.to_string())),
                        Some((State::Error, m)) => Some((Level::Error, m.to_string())),
                        _ => None,
                    };
                    let down = k.metrics.as_ref().and_then(|m| m.endpoints.iter().find(|x| x.state == trunk_recorder_plugin::EndpointState::Down));
                    f.down = down.map(|x| (x.name.clone(), x.last_error.clone()));
                    let [ok, _, _, failed, unreported] = last_hour(&k.minutes, now);
                    (f.failed, f.tries, f.unreported) = (failed, ok + failed, unreported);
                }
                (f, executable(id, e))
            })
            .collect()
        };
        facts.into_iter().filter_map(|(mut f, exe)| {
            f.problem = self.manifest(&exe).err();
            plugin(&f)
        })
        .collect()
    }

    /// Whether a plugin that's on takes an .m4a of each call ([`super::takes_m4a`]).
    pub fn wants_m4a(&self, cfg: &Config) -> bool {
        cfg.plugins.iter().filter(|(_, e)| e.enabled()).any(|(id, e)| self.manifest(&executable(id, e)).is_ok_and(|m| super::takes_m4a(&m)))
    }

    /// Start the config's enabled plugins for a recording.
    /// `calls`: answers the plugins' `calls.query`; `saves`: saves their `settings.save`;
    /// `products`: takes their `call.product`.
    pub fn start(&self, cfg: &Config, calls: super::Calls, saves: super::Saves, products: super::Products) {
        let mut last = self.go.lock().unwrap();
        *self.env.lock().unwrap() = Some((super::systems_of(cfg), super::sources_of(cfg), PathBuf::from(&cfg.recording.capture_dir), calls, saves, products));
        self.set_delays(cfg);
        self.archive.resume();
        let go = Arc::new(AtomicBool::new(false));
        let host = self.new_host(cfg, true, go.clone());
        self.swap(&mut last, host, go);
    }

    /// The plugins are `new` from now on: they start (`go`) once the ones they replace have finished,
    /// and any before those that are still at it (`last`).
    fn swap(&self, last: &mut Arc<AtomicBool>, new: Option<PluginHost>, go: Arc<AtomicBool>) {
        // What's held goes to the new plugins (queued until they start).
        self.hold.attach(new.as_ref().map(PluginHost::outlet));
        let old = std::mem::replace(&mut *self.host.lock().unwrap(), new.map(Arc::new));
        let before = std::mem::replace(last, go.clone());
        if old.is_none() && before.load(Ordering::Acquire) {
            return go.store(true, Ordering::Release);
        }
        std::thread::spawn(move || {
            if let Some(h) = old {
                alone(h).shutdown(Duration::from_secs(10));
            }
            while !before.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(20));
            }
            go.store(true, Ordering::Release);
        });
    }

    /// The plugins running now, if recording: held only as long as used, so
    /// swapping them (a reload) never waits on a call being finished.
    pub fn host(&self) -> Option<Arc<PluginHost>> {
        self.host.lock().unwrap().clone()
    }

    /// Stop the plugins (recording ended): they get `grace` to finish.
    pub fn stop(&self, grace: Duration) {
        let old = {
            // (Not in the middle of a reload, whose plugins would run on.)
            let _last = self.go.lock().unwrap();
            *self.env.lock().unwrap() = None;
            // (Before it stops: what's due meanwhile waits for the next recording.)
            self.hold.detach();
            self.host.lock().unwrap().take()
        };
        // (Before their grace: the recorder may be ended during it.)
        self.archive.closing();
        if let Some(h) = old {
            alone(h).shutdown(grace);
        }
        // (After they've had their grace to report.)
        self.archive.pause();
        let mut rt = self.runtime.lock().unwrap();
        for r in rt.values_mut() {
            r.stopped();
        }
        drop(rt);
        self.publish_all_runtime();
    }

    /// The config went from `old` to `new`: a plugin whose settings changed takes them as it runs
    /// if it can ([`PluginHost::settle`]), else restarts alone with them ([`PluginHost::renew`]);
    /// the others carry on. A change to which plugins run, or to what they all run with, restarts
    /// them all ([`Plugins::reload`]).
    pub fn apply(&self, old: &Config, new: &Config) {
        for changed in self.judge(new) {
            publish(&self.hub, changed);
        }
        match super::change(old, new) {
            super::Change::None => {}
            super::Change::Plugins(changed) => {
                // (Not recording, or none running: they start with it.)
                let Some(h) = self.host() else { return self.reload(new) };
                self.name_copies(new);
                let alone = changed.into_iter().all(|c| {
                    c.settings.as_ref().is_some_and(|v| h.settle(&c.label, v)) || super::Spec::enabled(new).into_iter().find(|s| s.label() == c.label).is_some_and(|s| h.renew(s))
                });
                if !alone {
                    self.reload(new);
                }
            }
            super::Change::Restart => self.reload(new),
        }
    }

    /// While recording: restart the plugins with `cfg`'s settings. The old
    /// ones finish in the background; the new ones start once they have
    /// exited (each plugin's data folder, its saved queue, is theirs until
    /// then), and events wait for them meanwhile.
    pub fn reload(&self, cfg: &Config) {
        let mut last = self.go.lock().unwrap();
        if self.env.lock().unwrap().is_none() {
            return;
        }
        let go = Arc::new(AtomicBool::new(false));
        self.set_delays(cfg);
        let new = self.new_host(cfg, false, go.clone());
        self.swap(&mut last, new, go);
    }

    /// Each plugin's runtime as the host starts: each copy starting (or off), with nothing it said
    /// before. `fresh`: the plugin's counts start over too; else a restart within one recording.
    /// The new host's number ([`Runtimes::host`]).
    fn reset_runtime(&self, cfg: &Config, fresh: bool) -> u64 {
        let mut rt = self.runtime.lock().unwrap();
        rt.host += 1;
        for (id, e) in &cfg.plugins {
            let r = rt.entry(id.clone()).or_default();
            let was = std::mem::take(&mut r.copies);
            if fresh {
                *r = Runtime { log: std::mem::take(&mut r.log), needs: std::mem::take(&mut r.needs), ..Default::default() };
            }
            r.state = if e.enabled() { State::Starting } else { State::Off };
            r.message.clear();
            r.copies = e
                .copies
                .iter()
                .map(|c| {
                    let state = if c.enabled { State::Starting } else { State::Off };
                    (c.id, was.get(&c.id).map_or_else(|| CopyRuntime::new(c.id, state), |k| k.afresh(state)))
                })
                .collect();
            r.sum_metrics();
            r.uptime_s = None;
            r.copy_notices.clear();
            r.notices.clear();
        }
        rt.host
    }

    /// `fresh`: a new recording (counts start over); else a restart within one.
    /// `go`: when the processes may start (`PluginHost::start_when`).
    fn new_host(&self, cfg: &Config, fresh: bool, go: Arc<AtomicBool>) -> Option<PluginHost> {
        let (systems, sources, capture_dir, calls, saves, products) = self.env.lock().unwrap().clone()?;
        let specs = Spec::enabled(cfg);
        let notes = self.notes(Some(self.reset_runtime(cfg, fresh)));
        self.name_copies(cfg);
        self.publish_all_runtime();
        if specs.is_empty() {
            return None;
        }
        super::host::set_recorder_name(&cfg.server);
        let host = PluginHost::start_when(specs, &cfg.recording.m4a, &systems, &sources, &capture_dir, notes, go, Some(self.hold.clone()), Some(calls), Some(saves), Some(products));
        (!host.is_empty()).then_some(host)
    }

    /// What each plugin's copies are called in what its card says ([`super::copy_title`]).
    fn name_copies(&self, cfg: &Config) {
        let mut rt = self.runtime.lock().unwrap();
        for (id, e) in &cfg.plugins {
            let r = rt.entry(id.clone()).or_default();
            r.titles = e.copies.iter().filter_map(|c| Some((c.id, super::copy_title(cfg, id, c.id)?))).collect();
        }
    }

    /// Each plugin's figures into the dashboard's series (`plg/<id>/…`), with
    /// its process's restarts, drops and uptime folded into its runtime.
    pub fn report(&self, sink: &mut dyn Sink) {
        let procs = self.host().map(|h| h.process_stats()).unwrap_or_default();
        let mut held: BTreeMap<String, usize> = BTreeMap::new();
        for (label, n) in self.hold.calls() {
            *held.entry(CopyId::parse(&label).0.to_string()).or_default() += n;
        }
        let mut rt = self.runtime.lock().unwrap();
        // (Told as it changes: it moves without the plugin saying anything.)
        let mut changed = Vec::new();
        for (id, r) in rt.iter_mut() {
            let n = held.remove(id).unwrap_or(0);
            if r.held != n {
                r.held = n;
                changed.push(ToClient::PluginRuntime { id: id.clone(), runtime: json!(r) });
            }
        }
        // (One removed has no card; its processes, and what's held for it, may be a moment going.)
        for (id, n) in held {
            let Some(r) = rt.get_mut(&id) else { continue };
            r.held = n;
            changed.push(ToClient::PluginRuntime { id: id.clone(), runtime: json!(r) });
        }
        for v in changed {
            publish(&self.hub, v);
        }
        // Copies of a plugin: their restarts and drops together, up for as long as the newest.
        let mut seen = BTreeSet::new();
        for p in procs {
            let (id, _) = CopyId::parse(&p.id);
            let Some(r) = rt.get_mut(id) else { continue };
            if seen.insert(id.to_string()) {
                (r.restarts, r.dropped, r.uptime_s) = (p.restarts, p.dropped, p.uptime_s);
            } else {
                (r.restarts, r.dropped) = (r.restarts + p.restarts, r.dropped + p.dropped);
                r.uptime_s = match (r.uptime_s, p.uptime_s) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    _ => None,
                };
            }
        }
        for (id, r) in rt.iter() {
            let k = format!("plg/{}", key_part(id));
            let Some(code) = r.state_code() else { continue };
            sink.gauge(&format!("{k}/state"), code);
            sink.counter(&format!("{k}/ok"), r.ok);
            sink.counter(&format!("{k}/skipped"), r.skipped);
            sink.counter(&format!("{k}/declined"), r.declined);
            sink.counter(&format!("{k}/failed"), r.failed);
            sink.counter(&format!("{k}/unreported"), r.unreported);
            sink.counter(&format!("{k}/dropped"), r.dropped);
            sink.counter(&format!("{k}/restarts"), r.restarts);
            sink.gauge(&format!("{k}/held"), r.held as f64);
            if let Some(m) = &r.metrics {
                if let Some(q) = m.queued {
                    sink.gauge(&format!("{k}/queued"), q as f64);
                }
                if let Some(l) = m.latency_ms {
                    sink.gauge(&format!("{k}/latency"), l);
                }
                if let Some(b) = m.bytes_sent {
                    sink.counter(&format!("{k}/bytes"), b);
                }
            }
        }
        drop(rt);
        self.archive.report(sink);
    }

    fn publish_all_runtime(&self) {
        let rt = self.runtime.lock().unwrap().of.clone();
        for (id, r) in rt {
            publish(&self.hub, ToClient::PluginRuntime { id: id.clone(), runtime: json!(r) });
        }
    }

    /// What plugins say, as log lines, runtime updates and results for the interface; a result
    /// is also the plugin's report on its call to the archive. One that comes after the call was
    /// given up on is logged, not counted again: it was counted then, as no result. `host`: the
    /// number of the host whose plugins say it ([`Runtimes::host`]): once that's been replaced, only
    /// their results and log lines are taken, not how they are. None: the recorder says it.
    fn notes(&self, host: Option<u64>) -> Notes {
        let (archive, card, log) = (self.archive.clone(), self.card_notes(host), super::notes_to_log());
        Arc::new(move |n: Note| {
            if let Note::Result { plugin, path, outcome, took_ms, .. } = &n
                && archive.result(path, plugin, *outcome, *took_ms)
            {
                return log(n);
            }
            card(n);
        })
    }

    /// The same, for the interface and the log alone: these are what the archive says of a
    /// plugin ([`Archive::set_notes`]), so they don't hold the archive themselves.
    fn card_notes(&self, host: Option<u64>) -> Notes {
        let (hub, runtime, monitor) = (self.hub.clone(), self.runtime.clone(), self.monitor.clone());
        let log = super::notes_to_log();
        Arc::new(move |n: Note| {
            let label = match &n {
                Note::Log { plugin, .. }
                | Note::State { plugin, .. }
                | Note::Notice { plugin, .. }
                | Note::Ended { plugin }
                | Note::Result { plugin, .. }
                | Note::NoResult { plugin, .. }
                | Note::Metrics { plugin, .. }
                | Note::Alert { plugin, .. } => plugin.clone(),
            };
            // A copy's notes are its plugin's, said to be the copy's.
            let (id, copy) = CopyId::parse(&label);
            let id = id.to_string();

            // An alert is the feed's, by its plugin (a copy's too), not the plugin's card's.
            if let Note::Alert { system, alert, .. } = &n {
                let e = trunk_app::stats::MonitorEvent::Alert { plugin: id.clone(), system: system.clone(), alert: alert.clone() };
                if let Some(v) = monitor.emit(crate::clock::unix_s(), e) {
                    publish(&hub, ToClient::MonitorEvent(body(v)));
                }
                log(n);
                return;
            }
            let mut said = None;
            let mut rt = runtime.lock().unwrap();
            let replaced = host.is_some_and(|h| h != rt.host) && matches!(n, Note::State { .. } | Note::Notice { .. } | Note::Ended { .. } | Note::Metrics { .. });
            // (Not for a plugin removed since: it has no card.)
            if let Some(r) = rt.get_mut(&id).filter(|_| !replaced) {
                let title = r.titles.get(&copy).cloned();
                let tell = |text: &str| match &title {
                    Some(t) => format!("{t}: {text}"),
                    None => text.to_string(),
                };
                match &n {
                    Note::Log { level, text, .. } => r.add_log(copy, *level, tell(text)),
                    // (Its health is its problem, `pluginState`: the monitor's list tells its events.)
                    Note::State { state, message, .. } => r.set_state(copy, *state, message),
                    Note::Notice { key, state, message, .. } => r.set_notice(copy, key, *state, message),
                    Note::Ended { .. } => r.ended(copy),
                    Note::Result { outcome, message, path, .. } => {
                        let failure = format!("{path}: {message}");
                        r.count(copy, *outcome, message, &failure);
                        if *outcome == Outcome::Failed {
                            r.last_failure = tell(&failure);
                        }
                    }
                    Note::NoResult { .. } => said = r.no_result(copy),
                    Note::Metrics { metrics, .. } => r.set_metrics(copy, metrics.clone()),
                    Note::Alert { .. } => {}
                }
                publish(&hub, ToClient::PluginRuntime { id: id.clone(), runtime: json!(r) });
            }
            // (Once the runtimes are let go: the log is given to plugins too.)
            drop(rt);
            if let Some(text) = said {
                log(Note::Log { plugin: id, level: Level::Warning, text });
            }
            log(n);
        })
    }

    /// `addPlugin {path}`: a plugin executable of the user's own (a build).
    /// Returns its id and path, for the server to put in the config, and a
    /// notice. The same file again (rebuilt) is a reinstall: its settings stay.
    pub fn add(&self, path: &str, cfg: &Config) -> Result<(String, PathBuf, String), String> {
        let path = Some(path.trim()).filter(|p| !p.is_empty()).ok_or("Which executable?")?;
        let path = PathBuf::from(shellexpand_home(path));
        let path = std::fs::canonicalize(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let before = self.manifests.lock().unwrap().remove(&path).and_then(|(_, m)| m.ok()).map(|m| m.version);
        let m = self.manifest(&path)?;
        let id = m.id.clone();
        let existing = executable(&id, cfg.plugins.get(&id).unwrap_or(&PluginSetup::default()));
        if existing.is_file() && existing != path {
            return Err(format!("There's already a plugin called {id} ({})", existing.display()));
        }
        let (name, version) = (&m.name, &m.version);
        let notice = match before {
            _ if existing != path => format!("Added {name} {version}. Set it up, then turn it on."),
            Some(old) if &old != version => format!("Reinstalled {name} {version} in place of {old}."),
            _ => format!("Reinstalled {name} {version}."),
        };
        Ok((id, path, notice))
    }

    /// `removePlugin {id}`: an installed copy is deleted (a build of the
    /// user's own isn't). Its data folder stays. The server then forgets it
    /// in the config; returns its id.
    pub fn remove(&self, id: &str, cfg: &Config) -> Result<String, String> {
        let id = id.to_string();
        if !store::valid_id(&id) {
            return Err(format!("bad plugin id {id:?}"));
        }
        if cfg.plugins.get(&id).is_none_or(|p| p.path.is_empty()) {
            let dir = plugins_dir().join(&id);
            if dir.is_dir() {
                trunk_app::files::remove_dir_all(&dir).map_err(|p| format!("Couldn't delete {}. {p}", dir.display()))?;
            }
        }
        self.runtime.lock().unwrap().remove(&id);
        Ok(id)
    }

    /// The registry's list: fetched again when it's old, or when `refresh`.
    pub fn catalog(&self, refresh: bool) -> Catalog {
        self.shelf.catalog(refresh)
    }

    /// The `store` message for plugins.
    pub fn store(&self, refresh: bool) -> ToClient {
        store_message(&self.catalog(refresh))
    }

    /// `install {kind: "plugin", id}` or `{…, repository, tag?}`: says how it
    /// goes to `report`; blocks until done. A new plugin is off (nothing in
    /// the config changes); after an update the server reloads the plugins,
    /// so a running one restarts with it.
    pub fn install(&self, what: &Install, cfg: &Config, report: &dyn Fn(crate::store::Progress)) {
        self.shelf.install(what.key(), report, |id, stage| self.install_one(what, cfg, id, stage));
    }

    fn install_one(&self, what: &Install, cfg: &Config, id_out: &mut String, stage: &dyn Fn(&str, &'static str)) -> Result<String, String> {
        let listing = match what {
            Install::Listed { id } => self.catalog(false).find(id).cloned().ok_or_else(|| format!("{id} isn't in the plugin registry"))?,
            Install::Release { repository, tag } => {
                let repo = Some(repository.trim()).filter(|r| !r.is_empty()).ok_or("Which plugin? Its GitHub repository, or its release's page.")?;
                let l = store::release_listing(repo, tag.as_deref())?;
                // A listed plugin's id is its own.
                if let Some(listed) = self.catalog(false).find(&l.id) {
                    if !listed.repository.eq_ignore_ascii_case(&l.repository) {
                        return Err(format!("{} is the id of {} in the plugin registry ({}). Install that one from the list.", l.id, listed.name, listed.repository));
                    }
                }
                l
            }
        };
        let id = listing.id.clone();
        *id_out = id.clone();
        if let Some(e) = cfg.plugins.get(&id) {
            if !e.path.is_empty() {
                return Err(format!("{} is your build at {}: remove it from the list first.", id, e.path));
            }
        }
        let exe = executable(&id, &PluginSetup::default());
        let before = self.manifest(&exe).ok().map(|m| m.version);
        store::install(&listing, &|s| stage(&id, s))?;
        self.manifests.lock().unwrap().remove(&exe);
        let (name, version) = (&listing.name, &listing.version);
        Ok(match before {
            Some(old) if store::newer(version, &old) => format!("Updated {name} from {old} to {version}."),
            Some(old) if &old != version => format!("Installed {name} {version} in place of {old}."),
            Some(_) => format!("Reinstalled {name} {version}."),
            None => format!("Installed {name} {version}. Set it up, then turn it on."),
        })
    }
}

fn shellexpand_home(p: &str) -> String {
    match (p.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(h)) => format!("{}/{rest}", Path::new(&h).display()),
        _ => p.to_string(),
    }
}


/// The plugins' `store` message for a catalog.
pub(crate) fn store_message(cat: &store::Catalog) -> ToClient {
    let plugins: Vec<Value> = cat
        .index
        .plugins
        .iter()
        .map(|l| {
            let mut v = serde_json::to_value(l).unwrap_or_default();
            v["unavailable"] = json!(l.unavailable());
            v
        })
        .collect();
    ToClient::Store { kind: StoreKind::Plugin, list: body(json!({ "source": cat.source, "fetched": cat.fetched, "problem": cat.problem, "target": store::target(), "listings": plugins })) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plugin that runs ("up", a script that only describes itself), on, its host started, in a
    /// folder of its own named for the test.
    #[cfg(unix)]
    fn started(test: &str) -> (Plugins, Config, u64) {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("trunk-pro-manage-{test}"));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("up");
        std::fs::write(&exe, "#!/bin/sh\necho '{\"id\":\"up\",\"name\":\"Up\",\"version\":\"1.0.0\",\"api\":2,\"subscribe\":[\"tone_pattern\"]}'\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let p = Plugins::new(tokio::sync::broadcast::channel(8).0, trunk_app::stats::Shared::new());
        let cfg = Config::from_value(json!({ "configVersion": 1, "plugins": { "up": { "path": exe, "nextCopyId": 3, "copies": [{ "id": 1, "enabled": true }, { "id": 2, "enabled": true }] } } })).unwrap();
        let host = p.reset_runtime(&cfg, true);
        (p, cfg, host)
    }

    /// Copy 1 runs, and says a service is down and that a setting needs fixing; copy 2 runs well.
    #[cfg(unix)]
    fn say_trouble(notes: &Notes) {
        use trunk_recorder_plugin::{Endpoint, EndpointState};
        let end = |name: &str, state| Metrics { endpoints: vec![Endpoint { name: name.into(), state, latency_ms: None, last_ok: None, last_error: String::new() }], ..Default::default() };
        for plugin in ["up", "up#2"] {
            notes(Note::State { plugin: plugin.into(), state: State::Ok, message: "running".into() });
        }
        notes(Note::Notice { plugin: "up".into(), key: "sites".into(), state: Some(State::Warning), message: "two sites".into() });
        notes(Note::Metrics { plugin: "up".into(), metrics: end("gone", EndpointState::Down) });
        notes(Note::Metrics { plugin: "up#2".into(), metrics: end("fine", EndpointState::Up) });
    }

    /// The services on the plugin's card.
    #[cfg(unix)]
    fn services(p: &Plugins) -> Vec<String> {
        p.runtime.lock().unwrap()["up"].metrics.iter().flat_map(|m| m.endpoints.iter().map(|e| e.name.clone())).collect()
    }

    /// However a copy's run ends (new settings, a crash, all of them restarted, the recording
    /// stopped), what it said stays true goes with it: from the card, the sum and its problem.
    #[test]
    #[cfg(unix)]
    fn what_a_copy_said_goes_with_its_run() {
        for how in ["ended", "restarted", "started afresh", "stopped"] {
            let (p, cfg, host) = started("run");
            let notes = p.card_notes(Some(host));
            say_trouble(&notes);
            assert_eq!((services(&p).len(), p.problems(&cfg).len()), (2, 1), "{how}: to begin with");
            let left: &[&str] = match how {
                "ended" => {
                    notes(Note::Ended { plugin: "up".into() });
                    &["fine"]
                }
                "stopped" => {
                    p.stop(Duration::ZERO);
                    &[]
                }
                _ => {
                    p.reset_runtime(&cfg, how == "started afresh");
                    &[]
                }
            };
            assert_eq!(services(&p), left, "{how}");
            assert_eq!(p.problems(&cfg), [], "{how}");
            assert!(p.runtime.lock().unwrap()["up"].notices.is_empty(), "{how}");
        }
    }

    /// Once the recording stops each copy is off; one that failed still says why.
    #[test]
    #[cfg(unix)]
    fn stopped_copies_are_off_but_for_one_that_failed() {
        let (p, cfg, host) = started("stopped");
        say_trouble(&p.card_notes(Some(host)));
        p.card_notes(Some(host))(Note::State { plugin: "up#2".into(), state: State::Error, message: "no key".into() });
        p.runtime.lock().unwrap().get_mut("up").unwrap().uptime_s = Some(5.0);
        p.stop(Duration::ZERO);
        {
            let rt = p.runtime.lock().unwrap();
            let r = &rt["up"];
            assert_eq!(r.copies.values().map(|k| (k.state, k.message.as_str())).collect::<Vec<_>>(), [(State::Off, ""), (State::Error, "no key")]);
            assert_eq!((r.state, r.message.contains("no key"), r.uptime_s), (State::Error, true, None));
        }
        assert_eq!(p.problems(&cfg).len(), 1);
        p.reset_runtime(&cfg, true);
        p.stop(Duration::ZERO);
        let rt = p.runtime.lock().unwrap();
        assert_eq!((rt["up"].state, rt["up"].message.as_str()), (State::Off, ""), "none failed: off, nothing said");
    }

    /// Plugins replaced finish in the background: their results count, but how they are isn't how
    /// the new ones are, and a copy or a plugin removed meanwhile isn't brought back.
    #[test]
    #[cfg(unix)]
    fn plugins_replaced_only_report_their_calls() {
        let (p, mut cfg, host) = started("replaced");
        let old = p.card_notes(Some(host));
        let result = |plugin: &str| Note::Result { plugin: plugin.into(), path: "sys/a".into(), outcome: Outcome::Ok, message: String::new(), url: String::new(), took_ms: None };
        cfg.plugins.get_mut("up").unwrap().copies.pop();
        let new = p.card_notes(Some(p.reset_runtime(&cfg, false)));
        say_trouble(&old);
        old(result("up"));
        old(result("up#2"));
        {
            let rt = p.runtime.lock().unwrap();
            let r = &rt["up"];
            assert_eq!((r.state, r.metrics.is_none(), r.notices.len(), r.copies.len()), (State::Starting, true, 0, 1));
            assert_eq!((r.ok, r.copies[&CopyId(1)].ok), (2, 1), "the removed copy's call is the plugin's");
        }
        new(Note::State { plugin: "up".into(), state: State::Ok, message: "running".into() });
        assert_eq!(p.runtime.lock().unwrap()["up"].state, State::Ok);
        p.remove("up", &cfg).unwrap();
        new(Note::State { plugin: "up".into(), state: State::Ok, message: "running".into() });
        new(result("up"));
        assert!(!p.runtime.lock().unwrap().contains_key("up"), "removed: no card");
    }

    /// The last hour's failed and unreported calls are a problem for an hour, whether or not
    /// another call comes.
    #[test]
    #[cfg(unix)]
    fn failed_calls_are_a_problem_for_an_hour() {
        for unreported in [false, true] {
            let (p, cfg, host) = started("hour");
            let notes = p.card_notes(Some(host));
            for _ in 0..50 {
                notes(if unreported {
                    Note::NoResult { plugin: "up".into(), path: "sys/a".into() }
                } else {
                    Note::Result { plugin: "up".into(), path: "sys/a".into(), outcome: Outcome::Failed, message: "401".into(), url: String::new(), took_ms: None }
                });
            }
            assert_eq!(p.problems(&cfg).len(), 1);
            for m in &mut p.runtime.lock().unwrap().get_mut("up").unwrap().copies.get_mut(&CopyId(1)).unwrap().minutes {
                m.0 -= 3660;
            }
            assert_eq!(p.problems(&cfg), [], "unreported {unreported}: over an hour ago");
        }
    }

    /// A notice stays beside the status: a later "ok" doesn't hide it, its health is the worst of
    /// the two, and it goes when taken away or when its copy stops.
    #[test]
    fn a_notice_outlasts_the_status() {
        let mut r = Runtime::default();
        r.titles.insert(CopyId(2), "County".into());
        r.set_state(CopyId(1), State::Ok, "running");
        r.set_notice(CopyId(1), "sites", Some(State::Warning), "system 77 is uploading 2 sites");
        assert_eq!((r.state, r.message.as_str()), (State::Warning, "system 77 is uploading 2 sites"));
        r.set_state(CopyId(1), State::Ok, "retries cleared");
        assert_eq!(r.state, State::Warning, "an ok status doesn't hide it");
        r.set_state(CopyId(1), State::Error, "refused");
        assert_eq!((r.state, r.message.as_str()), (State::Error, "refused"));
        assert_eq!(r.notices.len(), 1, "still shown beside it");
        r.set_state(CopyId(1), State::Ok, "running");
        r.set_notice(CopyId(2), "sites", Some(State::Warning), "the other");
        assert_eq!(r.notices.iter().map(|n| n.message.as_str()).collect::<Vec<_>>(), ["system 77 is uploading 2 sites", "County: the other"]);
        r.set_notice(CopyId(1), "sites", None, "");
        assert_eq!((r.state, r.message.as_str()), (State::Warning, "County: the other"));
        r.ended(CopyId(2));
        assert_eq!((r.state, r.message.as_str(), r.notices.len()), (State::Ok, "running", 0));
    }

    /// What needs setting up is the host's answer, judged from the config, recording or not: the
    /// required settings left empty, and told again only when the answer changes.
    #[cfg(unix)]
    #[test]
    fn what_a_plugin_needs_is_judged_from_the_config() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("trunk-pro-needs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("needy");
        let manifest = r#"{"id":"needy","name":"Needy","version":"1.0.0","api":1,"subscribe":["call.concluded"],"config":{"type":"object","properties":{"server":{"type":"string","title":"Server","x-required":true},"note":{"type":"string"}}},"system_config":{"type":"object","required":["key"],"properties":{"key":{"type":"string","title":"Key"}}},"live_settings":true}"#;
        std::fs::write(&exe, format!("#!/bin/sh\nif [ \"$1\" = --describe ]; then echo '{manifest}'; exit 0; fi\n")).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let with = |copies: Value| Config::from_value(json!({ "configVersion": 1, "plugins": { "needy": { "path": exe.display().to_string(), "nextCopyId": 3, "copies": copies } }, "systems": [{ "shortName": "a", "id": 1, "enabled": true, "sites": [{ "controlChannelsHz": [851000000] }] }] })).unwrap();
        let config = |settings: Value| with(json!([{ "id": 1, "enabled": true, "settings": settings }]));
        let p = Plugins::new(tokio::sync::broadcast::channel(8).0, trunk_app::stats::Shared::new());
        let runtime = |cfg: &Config| -> Value {
            let ToClient::Plugins(b) = p.list(cfg) else { panic!("the list") };
            serde_json::to_value(&b).unwrap()["plugins"].as_array().unwrap().iter().find(|x| x["id"] == "needy").unwrap()["runtime"].clone()
        };
        let needs = |cfg: &Config| runtime(cfg)["needs"].clone();
        let (empty, filled) = (config(json!({ "note": "x" })), config(json!({ "server": "https://s" })));
        assert_eq!(needs(&empty), json!(["server"]), "not recording, and it says so");
        assert!(p.judge(&empty).is_empty(), "the same answer isn't told again");
        let told = p.judge(&filled);
        assert_eq!(told.len(), 1, "the answer changed: told");
        assert_eq!(needs(&filled), json!([]));
        // Copy by copy: one that's off and not set up isn't the plugin's need, nor another copy's.
        let two = |on: bool| with(json!([{ "id": 1, "name": "a", "enabled": true, "settings": { "server": "https://s", "key": "k" } }, { "id": 2, "name": "b", "enabled": on }]));
        let of = |r: &Value| (r["needs"].clone(), r["copies"].as_array().unwrap().iter().map(|k| k["needs"].as_array().unwrap().iter().map(|n| n["key"].as_str().unwrap().to_string()).collect::<Vec<_>>()).collect::<Vec<_>>());
        let own = vec![vec![], vec!["server".to_string(), "key".to_string()]];
        assert_eq!(of(&runtime(&two(false))), (json!([]), own.clone()));
        assert_eq!(of(&runtime(&two(true))), (json!(["server"]), own.clone()), "on: the plugin's too; what a system needs doesn't stop it");
        assert_eq!(runtime(&two(true))["copies"][1]["needs"][1], json!({ "key": "key", "title": "Key", "perSystem": true, "systems": [1] }));
        assert_eq!(runtime(&two(true))["copies"][0]["live"], true);
        // It's the config's, not the run's: a start keeps it.
        p.reset_runtime(&two(true), true);
        assert_eq!(of(&json!(p.runtime.lock().unwrap()["needy"])), (json!(["server"]), own));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A call a plugin never reported on is counted on its card as unreported, in its minute and on
    /// Health, and not as a failure: its failures, reasons and last result stay what it said; its log
    /// says how many, not once a call; a report that comes after isn't counted again; and a plugin
    /// removed since has nothing counted.
    /// Each copy of a plugin has its own counts, figures and log lines (`runtime.copies`, each
    /// line's `copy`), and its own problem, about its label: two servers' troubles stay apart.
    #[test]
    fn each_copy_has_its_own_figures_and_problem() {
        let p = Plugins::new(tokio::sync::broadcast::channel(8).0, trunk_app::stats::Shared::new());
        let cfg = Config::from_value(json!({ "configVersion": 1, "plugins": { "up": { "path": "/nowhere/up", "nextCopyId": 3,
            "copies": [{ "id": 1, "name": "Home", "enabled": true }, { "id": 2, "name": "Club", "enabled": true }] } } })).unwrap();
        p.reset_runtime(&cfg, true);
        p.name_copies(&cfg);
        let notes = p.card_notes(None);
        let result = |plugin: &str, outcome| Note::Result { plugin: plugin.into(), path: "sys/a".into(), outcome, message: "401".into(), url: String::new(), took_ms: None };
        notes(result("up", Outcome::Ok));
        notes(result("up#2", Outcome::Failed));
        notes(Note::Metrics { plugin: "up#2".into(), metrics: Metrics { queued: Some(3), ..Default::default() } });
        notes(Note::Log { plugin: "up#2".into(), level: Level::Warning, text: "key refused".into() });
        let v = json!(p.runtime.lock().unwrap()["up"]);
        assert_eq!((v["ok"].as_u64(), v["failed"].as_u64()), (Some(1), Some(1)), "the plugin's: its copies' together");
        let copies = v["copies"].as_array().unwrap();
        assert_eq!(copies.iter().map(|k| (k["copy"].as_u64().unwrap(), k["ok"].as_u64().unwrap(), k["failed"].as_u64().unwrap())).collect::<Vec<_>>(), [(1, 1, 0), (2, 0, 1)]);
        assert_eq!((copies[1]["lastFailure"].as_str(), copies[1]["metrics"]["queued"].as_u64(), copies[0]["metrics"].is_null()), (Some("sys/a: 401"), Some(3), true));
        assert_eq!((v["log"][0]["copy"].as_u64(), v["log"][0]["text"].as_str()), (Some(2), Some("Club: key refused")));
        // (It can't be run here: each copy is said to be wrong, by its own label.)
        let about: Vec<_> = p.problems(&cfg).into_iter().map(|x| x.about).collect();
        assert_eq!(about, [trunk_recorder_plugin::About::Plugin("up".into()), trunk_recorder_plugin::About::Plugin("up#2".into())]);
    }

    #[test]
    fn a_call_never_reported_on_counts_as_unreported() {
        use crate::plugins::archive::FileRules;
        let p = Plugins::new(tokio::sync::broadcast::channel(8).0, trunk_app::stats::Shared::new());
        let rules = FileRules { archive_wav: false, archive_m4a: false, call_log: false, archive_files_on_failure: false };
        let base = std::env::temp_dir().join("trunk-pro-never-none");
        p.runtime.lock().unwrap().insert("mcp".into(), Runtime::default());
        for rel in ["sys/a", "sys/b"] {
            p.archive.expect(rel, &["mcp".to_string(), "gone".to_string()].into(), rules, &base, None, false, None);
            p.archive.overdue(rel);
        }
        p.archive.give_up();
        let late = |path: &str| Note::Result { plugin: "mcp".into(), path: path.into(), outcome: Outcome::Failed, message: "timed out".into(), url: String::new(), took_ms: None };
        p.notes(None)(late("sys/a"));
        let rt = p.runtime.lock().unwrap();
        let r = &rt["mcp"];
        assert_eq!((r.ok, r.failed, r.unreported), (0, 0, 2), "each call once, as unreported: the late report isn't counted again");
        assert_eq!((r.last_result, r.last_fail, r.last_failure.as_str(), r.reasons.len()), (None, None, "", 0), "it said nothing");
        assert_eq!(r.minutes.back().map(|m| m.1), Some([0, 0, 0, 0, 2]));
        assert_eq!(r.log.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["didn't report on 1 call(s) within an hour, so far"], "once, not for each call");
        assert!(!rt.contains_key("gone"), "removed since: no card for it");
    }

    /// The hour each plugin has to report on a call stops when the plugins do, after their grace,
    /// and goes on when they start again.
    #[test]
    fn the_hour_stops_with_the_plugins() {
        let p = Plugins::new(tokio::sync::broadcast::channel(8).0, trunk_app::stats::Shared::new());
        p.stop(Duration::ZERO);
        assert!(p.archive.paused(), "stopped");
        p.start(&Config::default(), Arc::new(|_| Default::default()), Arc::new(|_, _| Ok(())), Arc::new(|_, _| {}));
        assert!(!p.archive.paused(), "started again");
        p.stop(Duration::ZERO);
    }

    /// Skipped and failed calls are counted by what the plugin said, each outcome apart, most
    /// first; past the reasons kept apart, the rest are one.
    #[test]
    fn results_are_counted_by_reason() {
        let mut r = Runtime::default();
        let results = [
            (Outcome::Skipped, "talkgroup filter"),
            (Outcome::Skipped, "already received"),
            (Outcome::Ok, ""),
            (Outcome::Skipped, "already received"),
            (Outcome::Failed, "talkgroup filter"),
            (Outcome::Skipped, " "),
            (Outcome::Skipped, "already received"),
            (Outcome::Declined, "already received"),
        ];
        for (o, m) in results {
            r.count(CopyId::FIRST, o, m, "");
        }
        let got: Vec<(Outcome, Option<&str>, u64)> = r.reasons.iter().map(|x| (x.outcome, x.reason.as_deref(), x.calls)).collect();
        let want = [
            (Outcome::Skipped, Some("already received"), 3),
            (Outcome::Skipped, Some("talkgroup filter"), 1),
            (Outcome::Failed, Some("talkgroup filter"), 1),
            (Outcome::Skipped, None, 1),
            (Outcome::Declined, Some("already received"), 1),
        ];
        assert_eq!(got, want);
        assert_eq!((r.ok, r.skipped, r.declined, r.failed), (1, 5, 1, 1), "skipped and declined are counted apart");
        for i in 0..REASONS + 3 {
            r.count(CopyId::FIRST, Outcome::Failed, &format!("reason {i}"), "");
        }
        let failed: Vec<&Reason> = r.reasons.iter().filter(|x| x.outcome == Outcome::Failed).collect();
        assert_eq!(failed.len(), REASONS + 1, "the first reason and 7 more apart, the rest together");
        assert_eq!(failed.iter().find(|x| x.rest).map(|x| (x.reason.clone(), x.calls)), Some((None, 4)), "the rest, which no reason names");
        assert_eq!(failed.iter().map(|x| x.calls).sum::<u64>(), r.failed);
        assert_eq!(r.reasons.iter().filter(|x| x.outcome == Outcome::Skipped).count(), 3, "skips keep their own");
    }
}
