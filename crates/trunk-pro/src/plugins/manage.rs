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

use super::delay::Delays;
use super::hold::Hold;
use super::host::{Notes, SAY_EVERY};
use super::launch::Launch;
use super::store::{self, Catalog};
use crate::store::Shelf;
use super::{executable, plugins_dir, try_describe, DescribeError, Archive, Encoder, Note, PluginHost, Spec};
use crate::config::{Config, PluginSetup};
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
    /// The keys of its required settings left empty, for the whole recorder or for some system it's
    /// on for ([`Launch::unset`]): it isn't started until they're filled in, and the interface
    /// says it needs setting up. Judged from the config as it is, recording or not.
    pub needs: Vec<String>,
    /// With copies of it running (a system with several): each copy's state
    /// and message, and figures, by copy (0: the first). `state`, `message`
    /// and `metrics` are what they come to.
    #[serde(skip)]
    copies: BTreeMap<usize, (State, String)>,
    #[serde(skip)]
    copy_metrics: BTreeMap<usize, Metrics>,
    /// Each copy's notices, by key.
    #[serde(skip)]
    copy_notices: BTreeMap<(usize, String), (State, String)>,
    /// When its log last said how many calls it never reported on.
    #[serde(skip)]
    unreported_said: Option<Instant>,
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
            copy_metrics: BTreeMap::new(),
            copy_notices: BTreeMap::new(),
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
    /// A result: counted, in its minute, and (all but done) by what the plugin said.
    fn count(&mut self, outcome: Outcome, message: &str) {
        let t = crate::clock::unix_s();
        self.last_result = Some(t);
        self.minute(t)[outcome as usize] += 1;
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

    /// The minute `t` (Unix s) is in, its counts: the newest, the last hour kept.
    fn minute(&mut self, t: f64) -> &mut [u32; 5] {
        let m = (t as i64).div_euclid(60) * 60;
        if self.minutes.back().is_none_or(|b| b.0 != m) {
            self.minutes.push_back((m, [0; 5]));
            while self.minutes.front().is_some_and(|f| f.0 <= m - 3600) {
                self.minutes.pop_front();
            }
        }
        &mut self.minutes.back_mut().unwrap().1
    }

    /// A call it never reported on: unreported, in its minute (its last result and failures stay
    /// what it said); its log says how many, at most every [`SAY_EVERY`].
    fn no_result(&mut self) -> Option<String> {
        self.minute(crate::clock::unix_s())[4] += 1;
        self.unreported += 1;
        if self.unreported_said.is_some_and(|s| s.elapsed() <= SAY_EVERY) {
            return None;
        }
        self.unreported_said = Some(Instant::now());
        let text = format!("didn't report on {} call(s) within an hour, so far", self.unreported);
        self.add_log(Level::Warning, text.clone());
        Some(text)
    }

    /// A line in its log (none at Debug), the newest [`LOG_LINES`].
    fn add_log(&mut self, level: Level, text: String) {
        if level != Level::Debug {
            self.log.push_back(LogEntry { time: crate::clock::unix_s(), level, text });
            if self.log.len() > LOG_LINES {
                self.log.pop_front();
            }
        }
    }

    /// Copy `copy`'s state: the plugin's is the worst of its copies' and their notices.
    fn set_state(&mut self, copy: usize, state: State, message: &str) {
        self.copies.insert(copy, (state, message.to_string()));
        self.fold();
    }

    /// Copy `copy`'s notice `key` (None: its notices, all of them), or with no `state`, none.
    fn set_notice(&mut self, copy: usize, key: Option<&str>, state: Option<State>, message: &str) {
        match (key, state) {
            (Some(k), Some(st)) => {
                self.copy_notices.insert((copy, k.to_string()), (st, message.to_string()));
            }
            (Some(k), None) => {
                self.copy_notices.remove(&(copy, k.to_string()));
            }
            (None, _) => self.copy_notices.retain(|(c, _), _| *c != copy),
        }
        self.fold();
    }

    /// `state` and `message`: the worst of the copies' states and notices (of equals, a state
    /// before a notice, and the first copy's).
    fn fold(&mut self) {
        let said = |c: usize, m: &str| if c == 0 { m.to_string() } else { format!("copy {}: {m}", c + 1) };
        let states = self.copies.iter().map(|(c, (s, m))| (*c, *s, m));
        let notices = self.copy_notices.iter().map(|((c, _), (s, m))| (*c, *s, m));
        let all: Vec<_> = states.chain(notices).collect();
        if let Some((c, st, msg)) = all.into_iter().rev().max_by_key(|(_, s, _)| *s) {
            self.state = st;
            self.message = said(c, msg);
        }
        self.notices = self.copy_notices.iter().map(|((c, _), (s, m))| RuntimeNotice { state: *s, message: said(*c, m) }).collect();
    }

    /// Copy `copy`'s figures: the plugin's are its copies' together.
    fn set_metrics(&mut self, copy: usize, m: Metrics) {
        self.copy_metrics.insert(copy, m);
        let mut all = self.copy_metrics.values();
        let mut sum = all.next().cloned().unwrap_or_default();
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
    pub level: Level,
    pub text: String,
}

const LOG_LINES: usize = 50;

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
    runtime: Arc<Mutex<BTreeMap<String, Runtime>>>,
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
            runtime: Arc::new(Mutex::new(BTreeMap::new())),
            manifests: Mutex::new(HashMap::new()),
            shelf: Shelf::new(&store::REGISTRY),
            hub,
        };
        p.hold.set_notes(p.notes());
        p.archive.set_notes(p.card_notes());
        p
    }

    /// Keep held calls on disk from now on, take back those the run before
    /// left there, and time them by `cfg`'s delays.
    pub fn open_hold(&self, cfg: &Config) {
        self.set_delays(cfg);
        self.hold.open(&crate::paths::data_dir().join("plugin-hold"));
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

    /// Which of each plugin's required settings `cfg` leaves empty ([`Runtime::needs`]), by the rule
    /// that decides whether it starts ([`Launch`]), for every plugin there is, recording or not. The
    /// `pluginRuntime` of each whose answer changed.
    fn judge(&self, cfg: &Config) -> Vec<ToClient> {
        let systems = super::systems_of(cfg);
        let mut changed = Vec::new();
        for (id, e) in Self::entries(cfg) {
            let Ok(m) = self.manifest(&executable(&id, &e)) else { continue };
            let mut keys: BTreeSet<String> = BTreeSet::new();
            for s in Spec::of(cfg, &id, &e) {
                keys.extend(Launch::of(&s, &m, &systems).unset.into_iter().map(|u| u.key));
            }
            let keys: Vec<String> = keys.into_iter().collect();
            let mut rt = self.runtime.lock().unwrap();
            let r = rt.entry(id.clone()).or_default();
            if r.needs != keys {
                r.needs = keys;
                changed.push(ToClient::PluginRuntime { id, runtime: json!(r) });
            }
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

    /// The problems of each plugin that's on ([`trunk_app::problems::plugin`]): it can't be run, or
    /// while it runs, a service it talks to down, its own word, or too many of its last hour's calls failed.
    pub fn problems(&self, cfg: &Config) -> Vec<trunk_app::problems::Problem> {
        use trunk_app::problems::{plugin, PluginFacts};
        let facts: Vec<(PluginFacts, PathBuf)> = {
            let rt = self.runtime.lock().unwrap();
            let on = cfg.plugins.iter().filter(|(_, e)| e.enabled);
            on.map(|(id, e)| {
                let mut f = PluginFacts { id: id.clone(), ..Default::default() };
                if let Some(r) = rt.get(id).filter(|r| r.state != State::Off) {
                    f.state = match r.state {
                        State::Warning => Some((Level::Warning, r.message.clone())),
                        State::Error => Some((Level::Error, r.message.clone())),
                        _ => None,
                    };
                    let down = r.metrics.as_ref().and_then(|m| m.endpoints.iter().find(|x| x.state == trunk_recorder_plugin::EndpointState::Down));
                    f.down = down.map(|x| (x.name.clone(), x.last_error.clone()));
                    let [ok, failed, unreported] = r.minutes.iter().fold([0u64; 3], |a, (_, b)| [a[0] + b[0] as u64, a[1] + b[3] as u64, a[2] + b[4] as u64]);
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
        cfg.plugins.iter().filter(|(_, e)| e.enabled).any(|(id, e)| self.manifest(&executable(id, e)).is_ok_and(|m| super::takes_m4a(&m)))
    }

    /// Start the config's enabled plugins for a recording.
    /// `calls`: answers the plugins' `calls.query`; `saves`: saves their `settings.save`;
    /// `products`: takes their `call.product`.
    pub fn start(&self, cfg: &Config, calls: super::Calls, saves: super::Saves, products: super::Products) {
        *self.env.lock().unwrap() = Some((super::systems_of(cfg), super::sources_of(cfg), PathBuf::from(&cfg.recording.capture_dir), calls, saves, products));
        self.set_delays(cfg);
        self.archive.resume();
        let host = self.new_host(cfg, true, Arc::new(AtomicBool::new(true)));
        self.hold.attach(host.as_ref().map(PluginHost::outlet));
        *self.host.lock().unwrap() = host.map(Arc::new);
    }

    /// The plugins running now, if recording: held only as long as used, so
    /// swapping them (a reload) never waits on a call being finished.
    pub fn host(&self) -> Option<Arc<PluginHost>> {
        self.host.lock().unwrap().clone()
    }

    /// Stop the plugins (recording ended): they get `grace` to finish.
    pub fn stop(&self, grace: Duration) {
        *self.env.lock().unwrap() = None;
        // (Before it stops: what's due meanwhile waits for the next recording.)
        self.hold.detach();
        let old = self.host.lock().unwrap().take();
        if let Some(h) = old {
            alone(h).shutdown(grace);
        }
        // (After they've had their grace to report.)
        self.archive.pause();
        let mut rt = self.runtime.lock().unwrap();
        for r in rt.values_mut() {
            if r.state != State::Error || r.message.is_empty() {
                r.state = State::Off;
                r.message.clear();
            }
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
                let alone = changed.into_iter().all(|c| {
                    c.settings.as_ref().is_some_and(|v| h.settle(&c.id, v)) || h.renew(super::Spec::enabled(new).into_iter().filter(|s| s.id == c.id).collect())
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
        if self.env.lock().unwrap().is_none() {
            return;
        }
        let go = Arc::new(AtomicBool::new(false));
        self.set_delays(cfg);
        let new = self.new_host(cfg, false, go.clone());
        // What's held goes to the new plugins (queued until they start).
        self.hold.attach(new.as_ref().map(PluginHost::outlet));
        let old = std::mem::replace(&mut *self.host.lock().unwrap(), new.map(Arc::new));
        match old {
            Some(h) => {
                std::thread::spawn(move || {
                    alone(h).shutdown(Duration::from_secs(10));
                    go.store(true, Ordering::Relaxed);
                });
            }
            None => go.store(true, Ordering::Relaxed),
        }
    }

    /// Each plugin's runtime as the host starts: starting (or off), with nothing its copies said
    /// before. `fresh`: its counts start over too; else a restart within one recording.
    fn reset_runtime(&self, cfg: &Config, fresh: bool) {
        let mut rt = self.runtime.lock().unwrap();
        for (id, e) in &cfg.plugins {
            let r = rt.entry(id.clone()).or_default();
            if fresh {
                *r = Runtime { log: std::mem::take(&mut r.log), needs: std::mem::take(&mut r.needs), ..Default::default() };
            }
            r.state = if e.enabled { State::Starting } else { State::Off };
            r.message.clear();
            r.copies.clear();
            // The sum goes with what it sums: left, a service the copies said was down (or a
            // destination since removed) still raises the plugin's problem until one reports again.
            r.copy_metrics.clear();
            r.metrics = None;
            r.copy_notices.clear();
            r.notices.clear();
        }
    }

    /// `fresh`: a new recording (counts start over); else a restart within one.
    /// `go`: when the processes may start (`PluginHost::start_when`).
    fn new_host(&self, cfg: &Config, fresh: bool, go: Arc<AtomicBool>) -> Option<PluginHost> {
        let (systems, sources, capture_dir, calls, saves, products) = self.env.lock().unwrap().clone()?;
        let notes = self.notes();
        let specs = Spec::enabled(cfg);
        self.reset_runtime(cfg, fresh);
        self.publish_all_runtime();
        if specs.is_empty() {
            return None;
        }
        let host = PluginHost::start_when(specs, &cfg.recording.m4a, &systems, &sources, &capture_dir, notes, go, Some(self.hold.clone()), Some(calls), Some(saves), Some(products));
        (!host.is_empty()).then_some(host)
    }

    /// Each plugin's figures into the dashboard's series (`plg/<id>/…`), with
    /// its process's restarts, drops and uptime folded into its runtime.
    pub fn report(&self, sink: &mut dyn Sink) {
        let procs = self.host().map(|h| h.process_stats()).unwrap_or_default();
        let mut held: BTreeMap<String, usize> = BTreeMap::new();
        for (label, n) in self.hold.calls() {
            *held.entry(super::parse_label(&label).0.to_string()).or_default() += n;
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
        for (id, n) in held {
            let r = rt.entry(id.clone()).or_default();
            r.held = n;
            changed.push(ToClient::PluginRuntime { id: id.clone(), runtime: json!(r) });
        }
        for v in changed {
            publish(&self.hub, v);
        }
        // Copies of a plugin: their restarts and drops together, up for as long as the newest.
        let mut seen = BTreeSet::new();
        for p in procs {
            let (id, _) = super::parse_label(&p.id);
            let r = rt.entry(id.to_string()).or_default();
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
        let rt = self.runtime.lock().unwrap().clone();
        for (id, r) in rt {
            publish(&self.hub, ToClient::PluginRuntime { id: id.clone(), runtime: json!(r) });
        }
    }

    /// What plugins say, as log lines, runtime updates and results for the interface; a result
    /// is also the plugin's report on its call to the archive. One that comes after the call was
    /// given up on is logged, not counted again: it was counted then, as no result.
    fn notes(&self) -> Notes {
        let (archive, card, log) = (self.archive.clone(), self.card_notes(), super::notes_to_log());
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
    fn card_notes(&self) -> Notes {
        let (hub, runtime, monitor) = (self.hub.clone(), self.runtime.clone(), self.monitor.clone());
        let log = super::notes_to_log();
        Arc::new(move |n: Note| {
            let label = match &n {
                Note::Log { plugin, .. }
                | Note::State { plugin, .. }
                | Note::Notice { plugin, .. }
                | Note::Result { plugin, .. }
                | Note::NoResult { plugin, .. }
                | Note::Metrics { plugin, .. }
                | Note::Alert { plugin, .. } => plugin.clone(),
            };
            // A copy's notes are its plugin's, said to be the copy's.
            let (id, copy) = super::parse_label(&label);
            let id = id.to_string();
            let tell = |text: &str| if copy == 0 { text.to_string() } else { format!("copy {}: {text}", copy + 1) };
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
            if !id.is_empty() {
                let mut rt = runtime.lock().unwrap();
                // (Not for a plugin removed since it was given the call: it has no card.)
                if matches!(n, Note::NoResult { .. }) && !rt.contains_key(&id) {
                    return;
                }
                let r = rt.entry(id.clone()).or_default();
                match &n {
                    // Another copy skips the calls of every system it isn't for: not worth counting.
                    Note::Result { outcome: Outcome::Skipped, .. } if copy > 0 => {
                        drop(rt);
                        log(n);
                        return;
                    }
                    Note::Log { level, text, .. } => r.add_log(*level, tell(text)),
                    // (Its health is its problem, `pluginState`: the monitor's list tells its events.)
                    Note::State { state, message, .. } => r.set_state(copy, *state, message),
                    Note::Notice { key, state, message, .. } => r.set_notice(copy, key.as_deref(), *state, message),
                    Note::Result { outcome, message, path, .. } => {
                        r.count(*outcome, message);
                        if *outcome == Outcome::Failed {
                            r.last_failure = tell(&format!("{path}: {message}"));
                        }
                    }
                    Note::NoResult { .. } => said = r.no_result(),
                    Note::Metrics { metrics, .. } => r.set_metrics(copy, metrics.clone()),
                    Note::Alert { .. } => {}
                }
                publish(&hub, ToClient::PluginRuntime { id: id.clone(), runtime: json!(r) });
            }
            // (Once the runtimes are let go: the log is given to plugins too.)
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

    /// A restart forgets what the copies said, the sum of their figures too: a service they said
    /// was down, or a destination removed since, is not a problem of the new run until it's told.
    #[test]
    fn a_restart_forgets_the_sum_of_the_copies_figures() {
        use trunk_recorder_plugin::{Endpoint, EndpointState};
        let p = Plugins::new(tokio::sync::broadcast::channel(8).0, trunk_app::stats::Shared::new());
        let cfg = Config::from_value(json!({ "plugins": { "mcp": { "enabled": true } } })).unwrap();
        let down = Metrics { endpoints: vec![Endpoint { name: "gone".into(), state: EndpointState::Down, latency_ms: None, last_ok: None, last_error: "refused".into() }], ..Default::default() };
        for fresh in [true, false] {
            {
                let mut rt = p.runtime.lock().unwrap();
                let r = rt.entry("mcp".into()).or_default();
                r.set_state(0, State::Ok, "running");
                r.set_metrics(0, down.clone());
                assert_eq!(r.metrics.as_ref().map(|m| m.endpoints.len()), Some(1));
            }
            p.reset_runtime(&cfg, fresh);
            let rt = p.runtime.lock().unwrap();
            let r = &rt["mcp"];
            assert!(r.metrics.is_none() && r.copy_metrics.is_empty(), "fresh {fresh}: nothing left of the old copies' figures");
            assert_eq!(r.state, State::Starting);
        }
    }

    /// A notice stays beside the status: a later "ok" doesn't hide it, its health is the worst of
    /// the two, and it goes when taken away or when its copy stops.
    #[test]
    fn a_notice_outlasts_the_status() {
        let mut r = Runtime::default();
        r.set_state(0, State::Ok, "running");
        r.set_notice(0, Some("sites"), Some(State::Warning), "system 77 is uploading 2 sites");
        assert_eq!((r.state, r.message.as_str()), (State::Warning, "system 77 is uploading 2 sites"));
        r.set_state(0, State::Ok, "retries cleared");
        assert_eq!(r.state, State::Warning, "an ok status doesn't hide it");
        r.set_state(0, State::Error, "refused");
        assert_eq!((r.state, r.message.as_str()), (State::Error, "refused"));
        assert_eq!(r.notices.len(), 1, "still shown beside it");
        r.set_state(0, State::Ok, "running");
        r.set_notice(1, Some("sites"), Some(State::Warning), "the other");
        assert_eq!(r.notices.iter().map(|n| n.message.as_str()).collect::<Vec<_>>(), ["system 77 is uploading 2 sites", "copy 2: the other"]);
        r.set_notice(0, Some("sites"), None, "");
        assert_eq!((r.state, r.message.as_str()), (State::Warning, "copy 2: the other"));
        r.set_notice(1, None, None, "");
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
        let manifest = r#"{"id":"needy","name":"Needy","version":"1.0.0","api":1,"subscribe":["call.concluded"],"config":{"type":"object","properties":{"server":{"type":"string","title":"Server","x-required":true},"note":{"type":"string"}}}}"#;
        std::fs::write(&exe, format!("#!/bin/sh\nif [ \"$1\" = --describe ]; then echo '{manifest}'; exit 0; fi\n")).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = |settings: Value| Config::from_value(json!({ "plugins": { "needy": { "enabled": true, "path": exe.display().to_string(), "settings": settings } } })).unwrap();
        let p = Plugins::new(tokio::sync::broadcast::channel(8).0, trunk_app::stats::Shared::new());
        let needs = |cfg: &Config| -> Value {
            let ToClient::Plugins(b) = p.list(cfg) else { panic!("the list") };
            serde_json::to_value(&b).unwrap()["plugins"].as_array().unwrap().iter().find(|x| x["id"] == "needy").unwrap()["runtime"]["needs"].clone()
        };
        let (empty, filled) = (config(json!({ "note": "x" })), config(json!({ "server": "https://s" })));
        assert_eq!(needs(&empty), json!(["server"]), "not recording, and it says so");
        assert!(p.judge(&empty).is_empty(), "the same answer isn't told again");
        let told = p.judge(&filled);
        assert_eq!(told.len(), 1, "the answer changed: told");
        assert_eq!(needs(&filled), json!([]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A call a plugin never reported on is counted on its card as unreported, in its minute and on
    /// Health, and not as a failure: its failures, reasons and last result stay what it said; its log
    /// says how many, not once a call; a report that comes after isn't counted again; and a plugin
    /// removed since has nothing counted.
    #[test]
    fn a_call_never_reported_on_counts_as_unreported() {
        use crate::plugins::archive::FileRules;
        let p = Plugins::new(tokio::sync::broadcast::channel(8).0, trunk_app::stats::Shared::new());
        let rules = FileRules { archive_wav: false, archive_m4a: false, call_log: false, archive_files_on_failure: false };
        let base = std::env::temp_dir().join("trunk-pro-never-none");
        p.runtime.lock().unwrap().insert("mcp".into(), Runtime::default());
        for rel in ["sys/a", "sys/b"] {
            p.archive.expect(rel, &["mcp".to_string(), "gone".to_string()].into(), rules, &base, None, Some(false), None);
            p.archive.overdue(rel);
        }
        p.archive.give_up();
        let late = |path: &str| Note::Result { plugin: "mcp".into(), path: path.into(), outcome: Outcome::Failed, message: "timed out".into(), url: String::new(), took_ms: None };
        p.notes()(late("sys/a"));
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
            r.count(o, m);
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
            r.count(Outcome::Failed, &format!("reason {i}"));
        }
        let failed: Vec<&Reason> = r.reasons.iter().filter(|x| x.outcome == Outcome::Failed).collect();
        assert_eq!(failed.len(), REASONS + 1, "the first reason and 7 more apart, the rest together");
        assert_eq!(failed.iter().find(|x| x.rest).map(|x| (x.reason.clone(), x.calls)), Some((None, 4)), "the rest, which no reason names");
        assert_eq!(failed.iter().map(|x| x.calls).sum::<u64>(), r.failed);
        assert_eq!(r.reasons.iter().filter(|x| x.outcome == Outcome::Skipped).count(), 3, "skips keep their own");
    }
}
