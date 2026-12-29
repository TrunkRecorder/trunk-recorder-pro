//! Running plugins: one process each, kept running (restarted with backoff
//! when one dies), fed the events it subscribed to.
//!
//! Nothing here blocks the engine: each event is serialized once and offered
//! to each subscriber's queue, and a plugin that falls behind loses events
//! (counted and reported) rather than holding up the recorder. A call reaches
//! the plugins once the finish threads have written its files (an .m4a made
//! for them too, [`super::plan`]). What a plugin is to have
//! late (its delays) goes to the [`Hold`] instead, which gives it to the
//! plugin when it's due.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::Value;
use trunk_app::backoff::Backoff;
use trunk_app::PluginTopics;
use trunk_recorder_plugin::{
    format, Action, Alert, AudioChunk, CallFiles, CallRecord, CallsPage, CallsQuery, ConcludedCall, Hello, HostInfo, HostMessage, Level, LogLine, Manifest, Metrics, Outcome, PluginMessage, Product, Shutdown, State,
    SourceScope, Status, TapChunk, Topic, Totals, VoiceChunk, API_VERSION, EXIT_CONFIG,
};
use trunk_core::trunk::{LiveAudio, SiteId, SystemId};

use crate::config::CopyId;
use crate::pause::pause;

use super::subject::Subject;
use super::launch::{takes_live, unset_required, Launch};
use super::hold::{Filed, Hold, Offer, Outlet};
use super::{describe, executable, Encoder, RunSystem};

/// What the plugins are up to, for the interface (or the terminal).
#[derive(Clone, Debug)]
pub enum Note {
    Log { plugin: String, level: Level, text: String },
    State { plugin: String, state: State, message: String },
    /// One of its notices (`key`), or taken away (no `state`).
    Notice { plugin: String, key: String, state: Option<State>, message: String },
    /// Its process ended, its host still running: what it said stays true (its notices, its
    /// figures) goes with it.
    Ended { plugin: String },
    /// `took_ms`: the plugin's own time on it, when it said (SDK 0.6 and later).
    Result { plugin: String, path: String, outcome: Outcome, message: String, url: String, took_ms: Option<u64> },
    /// A call it was given and never reported on within the hour the archive waits: said by the
    /// recorder, not the plugin ([`super::archive::Archive::set_notes`]).
    NoResult { plugin: String, path: String },
    /// Its figures (queue, timing, the services it talks to).
    Metrics { plugin: String, metrics: Metrics },
    /// Something it tells the people watching, for the event feed; `system` the short name of the
    /// system it names by id, as the run has it ("": none).
    Alert { plugin: String, system: String, alert: Alert },
}

/// A plugin's process as the host sees it.
#[derive(Clone, Debug, Default)]
pub struct ProcessStats {
    pub id: String,
    /// Events it was too far behind to be given.
    pub dropped: u64,
    /// Times it was started again after exiting.
    pub restarts: u64,
    /// Since it was last started, s (None: not running).
    pub uptime_s: Option<f64>,
}

pub type Notes = Arc<dyn Fn(Note) + Send + Sync>;

/// How often a plugin's trouble that repeats (events dropped, calls never reported on) is said in
/// its log, at most.
pub(super) const SAY_EVERY: Duration = Duration::from_secs(30);

/// Answers a plugin's `calls.query` (the recorder's [`crate::runtime::calls`]).
pub type Calls = Arc<dyn Fn(&CallsQuery) -> CallsPage + Send + Sync>;

/// Saves a plugin's `settings.save` (by its id: the settings it gives, each key replacing that
/// setting) to the config, as TRP's own edits are saved. Err: why it wasn't.
pub type Saves = Arc<dyn Fn(&str, serde_json::Map<String, Value>) -> Result<(), String> + Send + Sync>;

/// Takes a plugin's `call.product` (by the plugin's label): the recorder's
/// [`crate::products::Products::take`], which files it with its call.
pub type Products = Arc<dyn Fn(&str, Product) + Send + Sync>;

/// Messages waiting for a plugin; beyond this it's behind, and loses them.
const QUEUE: usize = 1024;

/// What this recorder is called (`hello.host.recorder`), as last said by [`set_recorder_name`].
static RECORDER: RwLock<String> = RwLock::new(String::new());

/// Says what plugins started from now on are told this recorder is called: its name in the
/// config (`server.name`), else this computer's, as the tab title and the network listing have it.
pub fn set_recorder_name(server: &trunk_app::config::Server) {
    let name = if server.name.trim().is_empty() { crate::platform::computer_name() } else { server.name.trim().to_string() };
    *RECORDER.write().unwrap() = name;
}

/// A call's start or end, by its id. A plugin keeps track of what's going by
/// these, so one isn't lost as other events are when the plugin falls behind;
/// nor is an answer to something it asked, which it waits for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Life {
    Start(u32),
    End(u32),
    Answer,
}

/// Starts, ends and answers a plugin's queue had no room for, in order.
#[derive(Default)]
struct Owed(VecDeque<(Life, Arc<str>)>);

impl Owed {
    /// Owe it `l`. A call that begins and ends before the plugin has heard
    /// of it needn't be told at all, so what's owed is at most the calls going.
    fn add(&mut self, life: Life, l: &Arc<str>) {
        if let Life::End(id) = life {
            if let Some(i) = self.0.iter().position(|(o, _)| *o == Life::Start(id)) {
                self.0.remove(i);
                return;
            }
        }
        self.0.push_back((life, l.clone()));
    }
}

/// What of the run a plugin is given: calls decrypted with our keys (`shareDecrypted`), and not
/// the systems and sites it's turned off for (`systemsOff`, `sitesOff`: nothing about those
/// systems, nor what's of those sites alone).
#[derive(Default)]
pub struct Scope {
    share_decrypted: bool,
    off: BTreeSet<SystemId>,
    sites_off: BTreeSet<SiteId>,
}

impl Scope {
    pub fn of(s: &Spec) -> Scope {
        Scope { share_decrypted: s.share_decrypted, off: s.off.clone(), sites_off: s.sites_off.clone() }
    }

    /// Whether the plugin is off for `system`, or (`site` isn't 0) for that site of it: the one
    /// rule for what's sent ([`Shared::may_take`]), what's told in `hello` ([`systems_for`]) and
    /// what's left out of `status` and `totals`.
    pub fn off(&self, system: SystemId, site: SiteId) -> bool {
        self.off.contains(&system) || (site.0 != 0 && self.sites_off.contains(&site))
    }
}

impl Plugin {
    /// What of the run it's given now.
    fn scope(&self) -> RwLockReadGuard<'_, Scope> {
        self.scope.read().unwrap()
    }

    /// Start, or go on, with `launch`: its settings and systems (told to it at its next start), and
    /// what of the run it's given. The one place a plugin takes them, as it starts and as its
    /// settings are renewed. (What's been said of it not being given decrypted calls is said afresh.)
    fn adopt(&self, launch: Launch) {
        {
            let mut h = self.hello.lock().unwrap();
            h.config = launch.config;
            h.systems = launch.told;
            h.copy = launch.copy;
        }
        *self.scope.write().unwrap() = launch.scope;
        self.withheld_said.store(false, Ordering::Relaxed);
    }
}

struct Plugin {
    id: String,
    manifest: Manifest,
    exe: PathBuf,
    data_dir: PathBuf,
    /// What it starts with (changed by new settings it took live).
    hello: Mutex<Hello>,
    tx: Mutex<Option<SyncSender<Arc<str>>>>,
    /// Something was queued for it.
    given: AtomicBool,
    child: Mutex<Option<Child>>,
    /// Given to it once its queue has emptied.
    owed: Arc<Mutex<Owed>>,
    dropped: AtomicU64,
    last_drop_note: Mutex<Option<Instant>>,
    restarts: AtomicU64,
    started: Mutex<Option<Instant>>,
    /// When everything queued for it, `shutdown` last, was written to it.
    drained_at: Arc<Mutex<Option<Instant>>>,
    /// What of the run it's given (new with its settings: [`PluginHost::renew`]).
    scope: RwLock<Scope>,
    /// Its settings changed: its process is to finish what's queued and start again ([`PluginHost::renew`]).
    renew: Arc<AtomicBool>,
    /// It was told to stop for that: its exit is no failure, and it starts again at once.
    renewing: Arc<AtomicBool>,
    /// Whether it was said when a decrypted call was withheld.
    withheld_said: AtomicBool,
    /// Whether it was said that it isn't streamed the live media of calls it's delayed for.
    audio_held_said: AtomicBool,
}

struct Shared {
    plugins: Vec<Plugin>,
    /// The run's systems.
    systems: Vec<RunSystem>,
    stopping: AtomicBool,
    /// Plugins may start (false: wait for the ones they replace to exit).
    go: Arc<AtomicBool>,
    notes: Notes,
    /// Where what's delayed waits (None: nothing is).
    hold: Option<Arc<Hold>>,
    /// Buttons pressed ([`PluginHost::action`]) waiting for the plugin's
    /// answer, by the request number it was given.
    answers: Mutex<HashMap<u64, mpsc::Sender<(bool, String)>>>,
    requests: AtomicU64,
    /// Answers `calls.query` (None: no recorder to ask, as in `plugin test`).
    calls: Option<Calls>,
    /// Saves `settings.save` (None: no config to save it to, as in `plugin test`).
    saves: Option<Saves>,
    /// Takes `call.product` (None: no recorder to keep it, as in `plugin test`).
    products: Option<Products>,
}

/// How long `shutdown` waits for a plugin to read what was queued before
/// `shutdown` (its grace counts from then).
const DRAIN_MAX: Duration = Duration::from_secs(30);

/// How long a plugin restarting for new settings ([`PluginHost::renew`]) has to finish and exit,
/// as a reload gives the plugins it replaces.
const RENEW_GRACE: Duration = Duration::from_secs(10);

pub struct PluginHost {
    shared: Arc<Shared>,
    /// The M4A encoder this host's plugins are told of (the finish threads encode).
    encoder: Option<(Encoder, u32)>,
    supervisors: Vec<JoinHandle<()>>,
    /// What the session should build for plugins, but for what goes by each one's systems ([`Self::topics`]).
    topics: PluginTopics,
    /// Some plugin wants calls' live media ([`Topic::is_live`]: audio, voice).
    pub live: bool,
    /// The log's tap that hands its lines to the plugins taking `log` ([`crate::logging::tap`]).
    log_tap: Option<u64>,
    done: bool,
}

/// A copy of a plugin to run: what the config says of it (the copy's entry and each system's
/// settings for it), resolved.
pub struct Spec {
    pub id: String,
    /// Which copy of it ([`crate::config::CopyId`]).
    pub copy: CopyId,
    /// Its name (empty: one copy, not named).
    pub name: String,
    pub exe: PathBuf,
    pub config: Value,
    /// Its settings for each system, by id; [`crate::config::OVERRIDE`] in one
    /// overrides some of `config` for that system.
    pub systems: BTreeMap<SystemId, Value>,
    /// Its data folder (None: the usual, in the config folder).
    pub data_dir: Option<PathBuf>,
    /// It may be given calls decrypted with our keys (`shareDecrypted`, when a system has keys).
    pub share_decrypted: bool,
    /// The systems it's turned off for (`systemsOff`).
    pub off: BTreeSet<SystemId>,
    /// The sites it's turned off for (`sitesOff`).
    pub sites_off: BTreeSet<SiteId>,
}

impl Spec {
    /// The config's copies of plugins that are on.
    pub fn enabled(cfg: &crate::config::Config) -> Vec<Spec> {
        cfg.plugins.iter().flat_map(|(id, p)| Spec::of(cfg, id, p)).filter(|s| cfg.plugins[&s.id].copy(s.copy).is_some_and(|c| c.enabled)).collect()
    }

    /// Plugin `id`'s entry `p` of the config, each copy of it (on or not).
    pub fn of(cfg: &crate::config::Config, id: &str, p: &crate::config::PluginSetup) -> Vec<Spec> {
        p.copies
            .iter()
            .map(|c| Spec {
                id: id.to_string(),
                copy: c.id,
                name: c.name.trim().to_string(),
                exe: executable(id, p),
                config: c.settings.clone(),
                systems: super::system_settings(cfg, id, c.id),
                data_dir: None,
                share_decrypted: c.share_decrypted && cfg.has_keys(),
                off: c.systems_off.iter().copied().collect(),
                sites_off: c.sites_off.iter().copied().collect(),
            })
            .collect()
    }

    /// Its label ([`CopyId::label`]).
    pub fn label(&self) -> String {
        self.copy.label(&self.id)
    }
}

impl PluginHost {
    /// Start `specs`. `systems`: every system calls come from (their `config` is filled in here);
    /// `sources`: the radios ([`super::sources_of`]). A plugin that can't start is reported and left out.
    pub fn start(specs: Vec<Spec>, audio: &super::AudioSettings, systems: &[RunSystem], sources: &[SourceScope], capture_dir: &Path, notes: Notes) -> PluginHost {
        Self::start_when(specs, audio, systems, sources, capture_dir, notes, Arc::new(AtomicBool::new(true)), None, None, None, None)
    }

    /// `start`, with the processes held back until `go` is set (events queue
    /// meanwhile): the plugins they replace share their data folders. What
    /// a plugin is to have late goes to `hold` (None: everything goes now).
    /// `calls` answers the plugins' `calls.query`, `saves` their `settings.save`, `products` takes
    /// their `call.product`.
    #[allow(clippy::too_many_arguments)]
    pub fn start_when(
        specs: Vec<Spec>,
        audio: &super::AudioSettings,
        systems: &[RunSystem],
        sources: &[SourceScope],
        capture_dir: &Path,
        notes: Notes,
        go: Arc<AtomicBool>,
        hold: Option<Arc<Hold>>,
        calls: Option<Calls>,
        saves: Option<Saves>,
        products: Option<Products>,
    ) -> PluginHost {
        let mut ready = Vec::new();
        for mut s in specs {
            // (It runs in its data folder: a relative path would be from there.)
            s.exe = std::fs::canonicalize(&s.exe).unwrap_or(s.exe);
            match describe(&s.exe) {
                Ok(m) => {
                    if m.id != s.id && s.copy == CopyId::FIRST {
                        notes(Note::Log { plugin: s.id.clone(), level: Level::Warning, text: format!("{} says it is \"{}\"", s.exe.display(), m.id) });
                    }
                    let launch = Launch::of(&s, &m, systems);
                    // From here on a copy goes by its label: its notes, its data folder.
                    s.id = s.label();
                    // Said every time it starts.
                    if s.share_decrypted {
                        notes(Note::Log { plugin: s.id.clone(), level: Level::Warning, text: "is given calls decrypted with your keys (shareDecrypted)".into() });
                    }
                    let site_props = m.system_config.as_ref().and_then(|c| c.get("properties")).and_then(Value::as_object);
                    for k in m.site_overrides.iter().filter(|k| !site_props.is_some_and(|p| p.contains_key(*k))) {
                        notes(Note::Log { plugin: s.id.clone(), level: Level::Warning, text: format!("says a site can set \"{k}\" again, but it has no such setting for a system") });
                    }
                    let props = m.config.as_ref().and_then(|c| c.get("properties")).and_then(Value::as_object);
                    for k in m.system_overrides.iter().filter(|k| !props.is_some_and(|p| p.contains_key(*k))) {
                        notes(Note::Log { plugin: s.id.clone(), level: Level::Warning, text: format!("says a system can set \"{k}\" again, but it has no such setting") });
                    }
                    match launch.ready(&s.id, &notes) {
                        Ok(launch) => ready.push((s, m, launch)),
                        // Not set up yet (the interface says so too): it would only fail.
                        Err(text) => {
                            notes(Note::State { plugin: s.id.clone(), state: State::Warning, message: text.clone() });
                            notes(Note::Log { plugin: s.id, level: Level::Warning, text });
                        }
                    }
                }
                Err(e) => {
                    notes(Note::State { plugin: s.label(), state: State::Error, message: e.clone() });
                    notes(Note::Log { plugin: s.label(), level: Level::Error, text: e });
                }
            }
        }
        let wants_m4a = ready.iter().any(|(_, m, _)| super::takes_m4a(m));
        let encoder = if wants_m4a { Encoder::find(audio.encoder) } else { None };
        if wants_m4a && encoder.is_none() {
            let who: Vec<&str> = ready.iter().filter(|(_, m, _)| m.wants_format(format::M4A)).map(|(s, _, _)| s.id.as_str()).collect();
            let text = if audio.encoder == crate::config::M4aEncoder::None {
                format!("M4A encoding is off: {} get WAV only", who.join(", "))
            } else {
                format!("No M4A encoder found (install ffmpeg): {} get WAV only", who.join(", "))
            };
            notes(Note::Log { plugin: String::new(), level: Level::Warning, text });
        }
        let mut topics = PluginTopics::default();
        let mut live = false;
        let mut plugins = Vec::new();
        let mut queues = Vec::new();
        for (s, m, launch) in ready {
            m.subscribe.iter().for_each(|t| topics.add(t));
            live |= m.subscribe.iter().any(Topic::is_live);
            let data_dir = s.data_dir.clone().unwrap_or_else(|| super::data_dir(&s.id));
            if let Err(p) = trunk_app::files::make_dir(&data_dir) {
                log::warn!("Plugin {}: its data folder can't be made, so it may not keep its state. {p}", s.id);
            }
            let mut formats = vec!["wav".to_string()];
            if encoder.is_some() && m.wants_format(format::M4A) {
                formats.push(format::M4A.into());
            }
            if m.wants_format(format::FRAMES) {
                formats.push(format::FRAMES.into());
            }
            let hello = Hello {
                api: API_VERSION,
                host: HostInfo { name: "trunk-pro".into(), version: env!("CARGO_PKG_VERSION").into(), recorder: RECORDER.read().unwrap().clone() },
                capture_dir: capture_dir.to_path_buf(),
                data_dir: data_dir.clone(),
                audio_formats: formats,
                sources: sources.to_vec(),
                copy: launch.copy.clone(),
                ..Default::default()
            };
            // The queue outlives the process: events wait through a (re)start.
            let (tx, rx) = mpsc::sync_channel::<Arc<str>>(QUEUE);
            queues.push(rx);
            let plugin = Plugin {
                id: s.id,
                manifest: m,
                exe: s.exe,
                data_dir,
                hello: Mutex::new(hello),
                tx: Mutex::new(Some(tx)),
                child: Mutex::new(None),
                owed: Default::default(),
                dropped: AtomicU64::new(0),
                last_drop_note: Mutex::new(None),
                restarts: AtomicU64::new(0),
                started: Mutex::new(None),
                drained_at: Arc::new(Mutex::new(None)),
                scope: RwLock::new(Scope::default()),
                renew: Default::default(),
                renewing: Default::default(),
                given: AtomicBool::new(false),
                withheld_said: AtomicBool::new(false),
                audio_held_said: AtomicBool::new(false),
            };
            plugin.adopt(launch);
            plugins.push(plugin);
        }
        let shared = Arc::new(Shared { plugins, systems: systems.to_vec(), stopping: AtomicBool::new(false), go, notes, hold, answers: Default::default(), requests: AtomicU64::new(0), calls, saves, products });
        let supervisors = queues
            .into_iter()
            .enumerate()
            .map(|(i, rx)| {
                let sh = shared.clone();
                std::thread::Builder::new().name(format!("plugin-{}", sh.plugins[i].id)).spawn(move || supervise(&sh, i, rx)).expect("thread")
            })
            .collect();
        let encoder = encoder.map(|e| (e, audio.bitrate_kbps));
        // (These plugins' from now on: the ones they replace stop taking the lines.)
        let log_tap = shared.plugins.iter().any(|p| p.manifest.subscribes(&Topic::Log)).then(|| {
            let sh = Arc::downgrade(&shared);
            crate::logging::tap(Arc::new(move |t: &crate::logging::Tapped| {
                if let Some(sh) = sh.upgrade() {
                    sh.log_line(t);
                }
            }))
        });
        PluginHost { shared, encoder, supervisors, topics, live, log_tap, done: false }
    }

    /// Each plugin's process: drops, restarts, uptime.
    pub fn process_stats(&self) -> Vec<ProcessStats> {
        self.shared
            .plugins
            .iter()
            .map(|p| ProcessStats {
                id: p.id.clone(),
                dropped: p.dropped.load(Ordering::Relaxed),
                restarts: p.restarts.load(Ordering::Relaxed),
                uptime_s: p.started.lock().unwrap().map(|t| t.elapsed().as_secs_f64()),
            })
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.shared.plugins.is_empty()
    }

    /// Its plugins, for the hold to give what's due to.
    pub fn outlet(&self) -> Arc<dyn Outlet> {
        self.shared.clone()
    }

    /// The M4A encoder in use (its name).
    pub fn encoder(&self) -> Option<&'static str> {
        self.encoder.as_ref().map(|(e, _)| e.name())
    }

    /// An event from the session.
    pub fn event(&self, m: &HostMessage) {
        let sh = &self.shared;
        let t = match m {
            HostMessage::CallStart(_) => Topic::CallStart,
            HostMessage::CallUpdate(_) => Topic::CallUpdate,
            HostMessage::CallEnd(_) => Topic::CallEnd,
            HostMessage::Unit(_) => Topic::Unit,
            HostMessage::TonePattern(_) => Topic::TonePattern,
            // (Every site's: each plugin is sent those it's on for. Never delayed.)
            HostMessage::Status(st) => {
                let all = line(m);
                for p in sh.plugins.iter().filter(|p| p.manifest.subscribes(&Topic::Status)) {
                    let sc = p.scope();
                    let on = |x: &&trunk_recorder_plugin::SystemStatus| !sc.off(SystemId(x.scope.system_id), SiteId(x.scope.site_id));
                    let told = |q: &&trunk_recorder_plugin::Problem| sh.known(Subject::problem(&q.about, &sh.systems)).is_some_and(|a| sh.may_take_scoped(&sc, &a));
                    let l = if st.systems.iter().all(|x| on(&x)) && st.problems.iter().all(|q| told(&q)) {
                        all.clone()
                    } else {
                        let systems = st.systems.iter().filter(on).cloned().collect();
                        let problems = st.problems.iter().filter(told).cloned().collect();
                        line(&HostMessage::Status(Status { systems, problems, ..st.clone() }))
                    };
                    sh.offer(p, &Topic::Status, &l, &Subject::default(), None, None);
                }
                return;
            }
            // (Every system's figures: each plugin is sent those of the systems and sites it's on for.)
            HostMessage::Totals(totals) => {
                if !sh.wants(&Topic::Totals) {
                    return;
                }
                let all = line(m);
                for p in sh.plugins.iter().filter(|p| p.manifest.subscribes(&Topic::Totals)) {
                    let l = match totals_for(totals, &p.scope()) {
                        None => all.clone(),
                        Some(t) => line(&HostMessage::Totals(t)),
                    };
                    sh.offer(p, &Topic::Totals, &l, &Subject::default(), None, None);
                }
                return;
            }
            // (Live media and concluded calls may be decrypted ones: they go only by `live` and
            // `concluded`, which know.)
            _ => return,
        };
        let life = match m {
            HostMessage::CallStart(c) => Some(Life::Start(c.id)),
            HostMessage::CallEnd(c) => Some(Life::End(c.id)),
            _ => None,
        };
        if sh.wants(&t) {
            sh.send_of(&t, m, life);
        }
    }

    /// A copy's settings changed (`s`, as the config has it now): it's told to stop behind
    /// what's already queued for it, and its process starts again at once with them, while the
    /// other plugins carry on. What comes meanwhile waits in its queue. False when that won't do
    /// (it isn't running, or can't start as set): restart them all.
    pub fn renew(&self, s: Spec) -> bool {
        let label = s.label();
        let Some(i) = self.shared.plugins.iter().position(|p| p.id == label) else { return false };
        let p = &self.shared.plugins[i];
        // (Given up on: its supervisor has gone.)
        if p.tx.lock().unwrap().is_none() {
            return false;
        }
        let Ok(launch) = Launch::of(&s, &p.manifest, &self.shared.systems).ready(&label, &self.shared.notes) else { return false };
        p.adopt(launch);
        p.renew.store(true, Ordering::Relaxed);
        let sh = self.shared.clone();
        std::thread::Builder::new().name(format!("renew-{}", p.id)).spawn(move || sh.renew_watch(i)).expect("thread");
        true
    }

    /// Plugin `id` takes `config` as its settings while it runs, if it can
    /// ([`Shared::live`]). False: it has to be restarted for them, as one
    /// that stopped over its settings (exit 78) waits to be.
    pub fn settle(&self, id: &str, config: &Value) -> bool {
        let Ok(p) = self.shared.live(id, config) else { return false };
        let mut hello = p.hello.lock().unwrap();
        let h = Hello { config: config.clone(), ..hello.clone() };
        if self.shared.give(p, &line(&HostMessage::Settings(h.clone()))) != Offer::Sent {
            return false;
        }
        // (Restarted after a crash, it starts with them.)
        *hello = h;
        true
    }

    /// Someone pressed one of a plugin's buttons (`id`: the label of the
    /// copy whose form it's on): hand it `action` on `value`, and wait (`wait` at most) for its
    /// answer, ok or not and what it said. Err: there's none to give.
    pub fn action(&self, id: &str, action: String, value: Value, wait: Duration) -> Result<(bool, String), String> {
        let sh = &self.shared;
        let p = sh.plugins.iter().find(|p| p.id == id).ok_or("It isn't running: plugins run while recording")?;
        let request = sh.requests.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = mpsc::channel();
        sh.answers.lock().unwrap().insert(request, tx);
        let answer = match sh.give(p, &line(&HostMessage::Action(Action { request, action, value }))) {
            Offer::Sent => rx.recv_timeout(wait).map_err(|_| "No answer from the plugin".to_string()),
            Offer::Full => Err("It's too far behind to take that now".into()),
            Offer::Gone => Err("It isn't running".into()),
        };
        sh.answers.lock().unwrap().remove(&request);
        answer
    }

    /// A call's live audio, to the plugins that take it: its PCM as an `audio` chunk, its vocoder frames
    /// (`voice`, built as [`PluginTopics::voice`] asks) as a `voice` one. One decrypted with our keys
    /// goes only to plugins with `shareDecrypted`.
    pub fn live(&self, system: SystemId, short_name: &str, a: &LiveAudio, voice: Option<&VoiceChunk>) {
        if !self.live {
            return;
        }
        if self.shared.wants(&Topic::Audio) {
            let pcm = trunk_recorder_plugin::base64::encode(&trunk_core::wav::pcm16(&a.samples));
            let chunk = HostMessage::Audio(AudioChunk { call_id: a.call_id, system: a.system, system_id: system.0, short_name: short_name.to_string(), talkgroup: a.talkgroup, decrypted: a.decrypted, sample_rate: 8000, pcm });
            self.shared.send_of(&Topic::Audio, &chunk, None);
        }
        if let Some(chunk) = voice.filter(|_| self.topics.voice) {
            self.shared.send_of(&Topic::Voice, &HostMessage::Voice(chunk.clone()), None);
        }
    }

    /// A piece of a signal tap's stream, to the plugins subscribed to its topic (`tap.<id>`). Never
    /// late: a plugin delayed for its system or talkgroup isn't sent it, as with a call's live
    /// audio. (A stream of voice we decrypted, [`TapChunk::decrypted`], goes only to plugins with
    /// `shareDecrypted`, as that call's audio does; the rest is of the air, or of how it decoded.)
    pub fn tap(&self, chunk: &TapChunk) {
        let t = chunk.tap.topic();
        if !self.shared.wants(&t) {
            return;
        }
        self.shared.send_of(&t, &HostMessage::Tap(chunk.clone()), None);
    }

    /// What a plugin made of a call (`about`: the call; `rel`: where it's filed), to the plugins
    /// subscribed to its kind (`product.<kind>`, or `product` for all): by the rules of the call
    /// itself (its system, a plugin's delays, `shareDecrypted`). Not back to the plugin it's by.
    pub fn product(&self, about: &Subject, rel: &str, product: &Product) {
        let sh = &self.shared;
        let t = product.data.topic();
        let mut l = None;
        for p in sh.plugins.iter().filter(|p| CopyId::parse(&p.id).0 != product.by) {
            if p.manifest.subscribe.iter().any(|s| s.takes_product(product.kind())) {
                let l = l.get_or_insert_with(|| line(&HostMessage::Product(product.clone())));
                sh.offer(p, &t, l, about, Some(Filed::product(rel)), None);
            }
        }
    }

    /// What the session should build for plugins now: frames only for the systems whose calls go to a
    /// plugin that takes them (its systems change with its settings, [`Self::renew`]).
    pub fn topics(&self) -> PluginTopics {
        let sh = &self.shared;
        let of = |id: SystemId| Subject { system: id, ..Default::default() };
        let taking: Vec<&Plugin> = sh.plugins.iter().filter(|p| super::takes_frames(&p.manifest)).collect();
        let frames = sh.systems.iter().map(|s| s.id).filter(|&id| taking.iter().any(|p| sh.takes_call(p, &of(id)))).collect();
        PluginTopics { frames, ..self.topics.clone() }
    }

    /// What the plugins take of finished call `record`: which (their labels: each reports on it,
    /// and it's given to these alone: nobody else is waited on, whatever changes meanwhile), and
    /// whether one takes the WAV, one wants an .m4a, one its vocoder frames ([`super::archive::plan`] says what's written
    /// for them). Not a plugin that gave up (a config error), nor one off for its system, nor, for
    /// a call decrypted with our keys, one without `shareDecrypted`.
    pub fn plugin_audio(&self, record: &CallRecord) -> super::archive::PluginAudio {
        let sh = &self.shared;
        let about = sh.known(Subject::record(record));
        let takers: Vec<&Plugin> = sh
            .plugins
            .iter()
            .filter(|p| about.as_ref().is_some_and(|a| sh.takes_call(p, a)))
            .collect();
        super::archive::PluginAudio { takers: takers.iter().map(|p| p.id.clone()).collect(), wav: takers.iter().any(|p| takes_wav(&p.manifest)), m4a: takers.iter().any(|p| p.manifest.wants_format(format::M4A)), frames: takers.iter().any(|p| super::takes_frames(&p.manifest)) }
    }

    /// The encoder and bitrate this host's plugins get .m4a files from, if any.
    pub fn encoder_settings(&self) -> Option<&(Encoder, u32)> {
        self.encoder.as_ref()
    }

    /// A concluded call (`rel`: relative to the capture folder, no
    /// extension), its record and its files as they are on disk now (the
    /// finish thread wrote what [`super::archive::plan`] said): to the `takers` of
    /// [`Self::plugin_audio`] (their labels), and no others. `system`: its system's
    /// [`SystemInfo::index`]. The takers it can't give the call to after all are returned, each
    /// with the report the caller makes for it: skipped, a plugin that is off for its system now
    /// or isn't running; failed, one too far behind to take it, or whose process ended in between
    /// (so the call's files are kept as for any failure).
    pub fn concluded(&self, system: u16, rel: &str, record: CallRecord, files: CallFiles, takers: &BTreeSet<String>) -> Vec<(String, Outcome)> {
        let sh = &self.shared;
        if takers.is_empty() {
            if record.decrypted {
                sh.say_all_withheld(&Topic::CallConcluded);
            }
            return Vec::new();
        }
        let call = HostMessage::CallConcluded(ConcludedCall { path: rel.to_string(), system, call: record, files });
        let Some(about) = sh.about(&call) else { return takers.iter().map(|t| (t.clone(), Outcome::Skipped)).collect() };
        let l = line(&call);
        takers
            .iter()
            .filter_map(|label| {
                let report = match sh.plugins.iter().find(|p| &p.id == label && p.tx.lock().unwrap().is_some()) {
                    Some(p) => sh.offer(p, &Topic::CallConcluded, &l, &about, Some(Filed::call(rel)), None)?,
                    None => Outcome::Skipped,
                };
                Some((label.clone(), report))
            })
            .collect()
    }

    /// Tell every plugin to stop, and give each `grace` to
    /// exit from when it has read `shutdown` (behind what was queued, for up
    /// to `DRAIN_MAX`). One still waiting to start (for those it replaces to exit) is
    /// started for what was queued for it, if anything was; so this waits for those too.
    pub fn shutdown(&mut self, grace: Duration) {
        if std::mem::replace(&mut self.done, true) {
            return;
        }
        if let Some(id) = self.log_tap.take() {
            crate::logging::untap(id);
        }
        let sh = &self.shared;
        sh.stopping.store(true, Ordering::Relaxed);
        let bye = line(&HostMessage::Shutdown(Shutdown { grace_s: grace.as_secs_f64() }));
        for p in &sh.plugins {
            // Queued behind whatever's still waiting; then stdin closes (which
            // means the same, if the queue is full).
            if let Some(tx) = p.tx.lock().unwrap().take() {
                let _ = tx.try_send(bye.clone());
            }
        }
        while !sh.go.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let asked = Instant::now();
        let mut killed = vec![false; sh.plugins.len()];
        while self.supervisors.iter().any(|t| !t.is_finished()) {
            let now = Instant::now();
            for (i, p) in sh.plugins.iter().enumerate() {
                let drained = *p.drained_at.lock().unwrap();
                let deadline = drained.map_or(asked + DRAIN_MAX + grace, |t| t + grace);
                if killed[i] || self.supervisors[i].is_finished() || now < deadline {
                    continue;
                }
                killed[i] = true;
                if let Some(c) = p.child.lock().unwrap().as_mut() {
                    if c.try_wait().ok().flatten().is_none() {
                        sh.note_log(&p.id, Level::Warning, "didn't stop in time: killed");
                        let _ = c.kill();
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        for t in self.supervisors.drain(..) {
            let _ = t.join();
        }
    }
}

impl Drop for PluginHost {
    fn drop(&mut self) {
        self.shutdown(Duration::from_secs(2));
    }
}

/// `t` without the systems and sites a plugin is off for ([`Scope::off`]): their sites
/// and channels, and every series under their keys. A radio's stay, shared as it may be. (A
/// system's own series, of all its sites, stay with a site off.) None: nothing is left out.
fn totals_for(t: &Totals, scope: &Scope) -> Option<Totals> {
    // A system's key: its site's or channel's, up to the site or frequency.
    let system_key = |key: &str| key.split_once("/site/").or_else(|| key.split_once("/ch/")).map_or(key, |(k, _)| k).to_string();
    let mut gone: BTreeSet<String> = BTreeSet::new();
    for s in &t.sites {
        let system = SystemId(s.system_id);
        if scope.off(system, SiteId(0)) {
            gone.insert(system_key(&s.key));
        } else if scope.off(system, SiteId(s.site_id)) {
            gone.insert(s.key.clone());
        }
    }
    gone.extend(t.channels.iter().filter(|c| scope.off(SystemId(c.system_id), SiteId(0))).map(|c| system_key(&c.key)));
    gone.retain(|k| !k.is_empty());
    if gone.is_empty() {
        return None;
    }
    let under = |key: &str| gone.iter().any(|g| key.strip_prefix(g.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')));
    Some(Totals {
        series: t.series.iter().filter(|(k, _)| !under(k)).map(|(k, v)| (k.clone(), v.clone())).collect(),
        sites: t.sites.iter().filter(|s| !under(&s.key)).cloned().collect(),
        channels: t.channels.iter().filter(|c| !under(&c.key)).cloned().collect(),
        ..t.clone()
    })
}

/// A plugin uses the WAV file even with an .m4a made: it doesn't ask for
/// M4A, or asks for the WAV too ([`format::WAV`]: what a plugin that hands the WAV on, as
/// upload-script does, says in its manifest).
fn takes_wav(m: &Manifest) -> bool {
    !m.wants_format(format::M4A) || m.wants_format(format::WAV)
}

/// The files of a call already on disk at `base` (its path without the extension).
pub fn files_on_disk(base: &Path) -> CallFiles {
    let m4a = Some(with_ext(base, "m4a")).filter(|p| p.exists());
    let frames = Some(with_ext(base, super::archive::FRAMES_EXT)).filter(|p| p.exists());
    CallFiles { json: with_ext(base, "json"), wav: with_ext(base, "wav"), m4a, frames }
}

pub(super) fn with_ext(base: &Path, ext: &str) -> PathBuf {
    PathBuf::from(format!("{}.{ext}", base.display()))
}

fn line(m: &HostMessage) -> Arc<str> {
    let mut s = serde_json::to_string(m).unwrap_or_default();
    s.push('\n');
    s.into()
}

impl Shared {
    /// Plugin `i` was renewed ([`PluginHost::renew`]): once it's told to stop, it has
    /// [`RENEW_GRACE`] to exit, or is stopped.
    fn renew_watch(&self, i: usize) {
        let p = &self.plugins[i];
        while p.renew.load(Ordering::Relaxed) && !self.stopping.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(50));
        }
        // (Not running when asked: it starts with them, nothing to wait for.)
        if !p.renewing.load(Ordering::Relaxed) {
            return;
        }
        let was = *p.started.lock().unwrap();
        let same = || *p.started.lock().unwrap() == was;
        pause(RENEW_GRACE, || !same() || self.stopping.load(Ordering::Relaxed));
        if same() && !self.stopping.load(Ordering::Relaxed) && let Some(c) = p.child.lock().unwrap().as_mut() {
            self.note_log(&p.id, Level::Warning, format!("didn't stop within {} s for its new settings; stopped", RENEW_GRACE.as_secs()));
            let _ = c.kill();
        }
    }

    fn note_log(&self, plugin: &str, level: Level, text: impl Into<String>) {
        (self.notes)(Note::Log { plugin: plugin.to_string(), level, text: text.into() });
    }

    /// Say, once a run, that `p` is not given decrypted calls, and how to allow it.
    fn say_withheld(&self, p: &Plugin) {
        if !p.scope().share_decrypted && !p.withheld_said.swap(true, Ordering::Relaxed) {
            self.note_log(&p.id, Level::Info, "is not given calls decrypted with your keys (Share decrypted calls, on its card in Setup → Plugins, allows it)");
        }
    }

    /// A decrypted call came and no plugin that takes calls may have it: say so for each (they are
    /// otherwise passed over without a word, as nothing is sent to them at all).
    fn say_all_withheld(&self, t: &Topic) {
        for p in self.plugins.iter().filter(|p| p.manifest.subscribes(t)) {
            self.say_withheld(p);
        }
    }

    /// What `m` is about ([`Subject::of`]), unless it's of a system the run doesn't have: a message
    /// of one is sent to no plugin.
    fn about(&self, m: &HostMessage) -> Option<Subject> {
        self.known(Subject::of(m))
    }

    /// Plugin `plugin`'s alert, for the feed, with its system (by id) as the run has it. One the
    /// run doesn't have is none, its id cleared, and the alert still shown: it is the plugin's own
    /// news, maybe an emergency, and tells the plugin nothing of the run.
    fn alert(&self, plugin: &str, mut alert: Alert) -> Note {
        let system = self.systems.iter().find(|s| alert.system_id != 0 && s.id.0 == alert.system_id).map(|s| s.info.short_name.clone());
        if system.is_none() {
            alert.system_id = 0;
        }
        Note::Alert { plugin: plugin.to_string(), system: system.unwrap_or_default(), alert }
    }

    /// `about`, if its system is one of the run's (or none) and its site one of that system's (or none).
    fn known(&self, about: Subject) -> Option<Subject> {
        let system = (about.system != SystemId::default()).then(|| self.systems.iter().find(|y| y.id == about.system));
        let site_ok = |y: &RunSystem| y.info.sites.iter().any(|x| x.id == about.site.0);
        let ok = match system {
            None => about.site.0 == 0 || self.systems.iter().any(site_ok),
            Some(None) => false,
            Some(Some(y)) => about.site.0 == 0 || site_ok(y),
        };
        ok.then_some(about)
    }

    /// Message `m` (of topic `t`) to the plugins, by what it's about.
    fn send_of(&self, t: &Topic, m: &HostMessage, life: Option<Life>) {
        if let Some(about) = self.about(m) {
            self.dispatch(t, &line(m), &about, None, life);
        }
    }

    /// Some plugin subscribes to topic `t`.
    fn wants(&self, t: &Topic) -> bool {
        self.plugins.iter().any(|p| p.manifest.subscribes(t))
    }

    /// Send `l` (of topic `t`) to each plugin that subscribed to it, now or,
    /// when its delays say so, later (by the hold). `about`: what it's about —
    /// a call decrypted with our keys (or its live media) goes only to plugins with
    /// `shareDecrypted`; `filed`: it's of that finished call; `life`: it's a
    /// call's start or end, which a plugin is never left without.
    fn dispatch(&self, t: &Topic, l: &Arc<str>, about: &Subject, filed: Option<Filed>, life: Option<Life>) {
        for p in self.plugins.iter().filter(|p| p.manifest.subscribes(t)) {
            self.offer(p, t, l, about, filed, life);
        }
    }

    /// [`Self::dispatch`]'s rules for one plugin: the one way anything about a
    /// system reaches a plugin. Some: it isn't given it, now or later, and what that is as its
    /// report on it: skipped, it may not have it (or it's live media of a call it's delayed for);
    /// failed, it couldn't take it ([`Self::send`]).
    fn offer(&self, p: &Plugin, t: &Topic, l: &Arc<str>, about: &Subject, filed: Option<Filed>, life: Option<Life>) -> Option<Outcome> {
        if !self.may_take(p, about) {
            let withheld = about.decrypted && {
                let sc = p.scope();
                !sc.share_decrypted && !sc.off(about.system, about.site)
            };
            if withheld {
                self.say_withheld(p);
            }
            return Some(Outcome::Skipped);
        }
        if let Some(h) = self.hold.as_ref().filter(|h| !h.delay(&p.id, about).is_zero()) {
            // Live media late isn't live: a delayed call's isn't streamed at all.
            if t.is_live() {
                if !p.audio_held_said.swap(true, Ordering::Relaxed) {
                    self.note_log(&p.id, Level::Info, "isn't given the live audio or voice of calls it's delayed for");
                }
                return Some(Outcome::Skipped);
            } else if life.is_some() {
                h.keep(&p.id, about, l, filed);
            } else if !h.push(&p.id, about, l, filed) {
                self.dropped(p);
                return Some(Outcome::Failed);
            }
            return None;
        }
        self.send(p, t.is_live(), l, life)
    }

    /// Give `l` to `p` now. What's owed comes after what's queued, so a
    /// call's end never passes its start; until it's caught up, it's spared
    /// the live audio, the bulk of what fills its queue. Some(failed): it's dropped (it's too far
    /// behind, or its process ended).
    fn send(&self, p: &Plugin, live: bool, l: &Arc<str>, life: Option<Life>) -> Option<Outcome> {
        let mut owed = p.owed.lock().unwrap();
        match life {
            Some(life) if !owed.0.is_empty() || self.give(p, l) == Offer::Full => owed.add(life, l),
            Some(_) => {}
            None if live && !owed.0.is_empty() => {
                drop(owed);
                self.dropped(p);
                return Some(Outcome::Failed);
            }
            None => {
                drop(owed);
                match self.give(p, l) {
                    Offer::Sent => {}
                    Offer::Full => {
                        self.dropped(p);
                        return Some(Outcome::Failed);
                    }
                    Offer::Gone => return Some(Outcome::Failed),
                }
            }
        }
        None
    }

    /// Whether copy `label` of a plugin can take `config` as its settings while it runs, rather
    /// than be restarted for them: it takes settings live (`live_settings`), its systems don't
    /// override them, and every setting it needs is set. Err: why not. The one rule for
    /// [`PluginHost::settle`] and a plugin's own [`Self::save`].
    fn live(&self, label: &str, config: &Value) -> Result<&Plugin, String> {
        let p = self.plugins.iter().find(|p| p.id == label).ok_or("it isn't running")?;
        if !p.manifest.live_settings {
            return Err("it doesn't take settings as it runs (live_settings)".into());
        }
        let unset = unset_required(p.manifest.config.as_ref(), config);
        if !unset.is_empty() {
            return Err(format!("{} would be unset", unset.into_iter().map(|(_, title)| title).collect::<Vec<_>>().join(", ")));
        }
        if !takes_live(&p.manifest, &p.hello.lock().unwrap().systems) {
            return Err("its systems have settings of their own".into());
        }
        Ok(p)
    }

    /// `p`'s `settings.save`: only what it can take as it runs ([`Self::live`], on its settings
    /// as the save leaves them), so a plugin is never restarted by its own save.
    fn save(&self, p: &Plugin, settings: serde_json::Map<String, Value>) -> Result<(), String> {
        let mut merged = p.hello.lock().unwrap().config.clone();
        super::merge_settings(&mut merged, settings.clone());
        self.live(&p.id, &merged).map_err(|e| format!("saving would restart it: {e}"))?;
        let saves = self.saves.as_ref().ok_or("there's no config to save them to here")?;
        saves(&p.id, settings)
    }

    /// A line TRP logged: to each plugin taking `log`, but not its own notes.
    /// One about a system, or a call of it, is delayed as that system's (that
    /// talkgroup's) calls are for the plugin, and goes to none that's off for it
    /// or its site; one about a system the run doesn't have goes to none.
    fn log_line(&self, t: &crate::logging::Tapped) {
        let m = HostMessage::Log(LogLine {
            time: t.time,
            level: t.level,
            system: t.system.map_or("", |s| &s.label).into(),
            system_id: t.system.map_or(0, |s| s.id.0),
            site_id: t.system.map_or(0, |s| s.site.0),
            talkgroup: t.talkgroup,
            text: t.text.into(),
            line: t.line.into(),
        });
        let Some(about) = self.about(&m) else { return };
        let l = line(&m);
        for p in self.plugins.iter().filter(|p| p.manifest.subscribes(&Topic::Log)) {
            if t.plugin == Some(p.id.as_str()) {
                continue;
            }
            self.offer(p, &Topic::Log, &l, &about, None, None);
        }
    }

    /// Answer something `p` asked (`calls.query`, `settings.save`): never
    /// lost, and never waited for (the answer is given from the thread that
    /// reads what it says).
    fn answer(&self, p: &Plugin, l: &Arc<str>) {
        self.send(p, false, l, Some(Life::Answer));
    }

    /// Whether `p` may be given what's `about`, ever: not of a system it's
    /// off for, and a decrypted call (or its media) only with `shareDecrypted`.
    /// The one rule for what's sent ([`Self::offer`]), held ([`Outlet::offer`]),
    /// queried ([`Self::may_have`]) and waited on ([`PluginHost::call_takers`]).
    fn may_take(&self, p: &Plugin, about: &Subject) -> bool {
        self.may_take_scoped(&p.scope(), about)
    }

    /// Whether `p` takes a finished call about `about`: not once it has given up (a config error).
    fn takes_call(&self, p: &Plugin, about: &Subject) -> bool {
        p.manifest.subscribes(&Topic::CallConcluded) && p.tx.lock().unwrap().is_some() && self.may_take(p, about)
    }

    /// [`Self::may_take`] for a plugin of scope `sc` (its lock already held).
    fn may_take_scoped(&self, sc: &Scope, about: &Subject) -> bool {
        (!about.decrypted || sc.share_decrypted) && !sc.off(about.system, about.site)
    }

    /// Whether `p` may be given stored call `c` now, as it would have been
    /// sent it ([`Self::may_take`]), a delayed one only once its delay since
    /// the call ended has passed.
    fn may_have(&self, p: &Plugin, c: &trunk_recorder_plugin::StoredCall, now_s: i64) -> bool {
        let r = &c.record;
        let Some(about) = self.known(Subject::record(r)) else { return false };
        if !self.may_take(p, &about) {
            return false;
        }
        let delay = self.hold.as_ref().map_or(Duration::ZERO, |h| h.delay(&p.id, &about));
        delay.is_zero() || r.stop_time + delay.as_secs() as i64 <= now_s
    }

    /// Put `l` in `p`'s queue.
    fn give(&self, p: &Plugin, l: &Arc<str>) -> Offer {
        let Some(tx) = p.tx.lock().unwrap().clone() else {
            return Offer::Gone;
        };
        p.given.store(true, Ordering::Relaxed);
        match tx.try_send(l.clone()) {
            Ok(()) => Offer::Sent,
            Err(TrySendError::Full(_)) => Offer::Full,
            Err(TrySendError::Disconnected(_)) => Offer::Gone,
        }
    }

    /// `p` lost an event: it's too far behind.
    fn dropped(&self, p: &Plugin) {
        let n = p.dropped.fetch_add(1, Ordering::Relaxed) + 1;
        let mut last = p.last_drop_note.lock().unwrap();
        if last.is_none_or(|t| t.elapsed() > SAY_EVERY) {
            *last = Some(Instant::now());
            self.note_log(&p.id, Level::Warning, format!("is falling behind: {n} event(s) dropped so far"));
        }
    }
}

impl Outlet for Shared {
    fn offer(&self, label: &str, line: &Arc<str>, about: &Subject) -> Offer {
        match self.plugins.iter().find(|p| p.id == label) {
            Some(p) if self.may_take(p, about) => self.give(p, line),
            _ => Offer::Gone,
        }
    }
}

/// Keep plugin `i` running until the host stops, feeding it from `rx`.
fn supervise(sh: &Shared, i: usize, mut rx: Receiver<Arc<str>>) {
    let p = &sh.plugins[i];
    while !sh.go.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(50));
    }
    // Replaced again before it started: only what was queued for it meanwhile is left to give it.
    if sh.stopping.load(Ordering::Relaxed) && p.tx.lock().unwrap().is_none() && !p.given.load(Ordering::Relaxed) && p.owed.lock().unwrap().0.is_empty() {
        return;
    }
    let mut retry = Backoff::doubling(Duration::from_secs(1), Duration::from_secs(60));
    loop {
        let started = Instant::now();
        let (exit, back) = run_once(sh, p, rx);
        rx = back;
        *p.started.lock().unwrap() = None;
        let wait = retry.failed(started.elapsed());
        let stopping = sh.stopping.load(Ordering::Relaxed);
        let renewed = p.renewing.swap(false, Ordering::Relaxed);
        // What it said stays true goes with it (a host replacing this one starts afresh).
        if !stopping {
            (sh.notes)(Note::Ended { plugin: p.id.clone() });
        }
        match exit {
            _ if stopping => return,
            // Everything's been sent and the host is stopping.
            Ok(Ended::Drained) => return,
            // It stopped for new settings: it starts again with them, at once.
            _ if renewed => {
                sh.note_log(&p.id, Level::Info, "restarting with its new settings");
                retry.reset();
                continue;
            }
            Err(e) => sh.note_log(&p.id, Level::Error, e),
            Ok(Ended::Exited(Some(EXIT_CONFIG))) => {
                // It said why (in its status); retrying won't help until the next run.
                drop(p.tx.lock().unwrap().take());
                return;
            }
            Ok(Ended::Exited(code)) => {
                let how = code.map_or("was killed".to_string(), |c| format!("exited ({c})"));
                sh.note_log(&p.id, Level::Error, format!("{how}; restarting in {} s", wait.as_secs()));
                (sh.notes)(Note::State { plugin: p.id.clone(), state: State::Error, message: format!("{how}, restarting") });
            }
        }
        pause(wait, || sh.stopping.load(Ordering::Relaxed));
        if sh.stopping.load(Ordering::Relaxed) {
            return;
        }
        p.restarts.fetch_add(1, Ordering::Relaxed);
    }
}

/// A pipe's lines until it closes; bytes that aren't UTF-8 become U+FFFD
/// (a stray one mustn't stop the reading, leaving the plugin blocked).
fn lossy_lines(r: impl Read) -> impl Iterator<Item = String> {
    let mut r = BufReader::new(r);
    std::iter::from_fn(move || {
        let mut buf = Vec::new();
        match r.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => None,
            Ok(_) => {
                while buf.last().is_some_and(|&b| b == b'\n' || b == b'\r') {
                    buf.pop();
                }
                Some(String::from_utf8_lossy(&buf).into_owned())
            }
        }
    })
}

enum Ended {
    /// The process exited (its code; None: killed).
    Exited(Option<i32>),
    /// The queue was closed and emptied: the host is stopping.
    Drained,
}

/// One run of a plugin's process. Gives the queue back.
fn run_once(sh: &Shared, p: &Plugin, rx: Receiver<Arc<str>>) -> (Result<Ended, String>, Receiver<Arc<str>>) {
    let mut cmd = Command::new(&p.exe);
    cmd.current_dir(&p.data_dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // Its own process group: a Ctrl-C in the terminal stops the recorder,
    // which then stops it (saving its queue), not both at once.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let spawned = cmd.spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => return (Err(format!("couldn't start {}: {e}", p.exe.display())), rx),
    };
    let (mut stdin, stdout, stderr) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
    *p.child.lock().unwrap() = Some(child);
    *p.started.lock().unwrap() = Some(Instant::now());
    let dead = Arc::new(AtomicBool::new(false));
    // (Starting now, it starts with the settings renewed meanwhile: no need to stop it for them.)
    p.renew.store(false, Ordering::Relaxed);
    let hello = line(&HostMessage::Hello(p.hello.lock().unwrap().clone()));
    let bye = line(&HostMessage::Shutdown(Shutdown { grace_s: RENEW_GRACE.as_secs_f64() }));
    let (renew, renewing) = (p.renew.clone(), p.renewing.clone());
    let dead2 = dead.clone();
    let drained_at = p.drained_at.clone();
    let owed = p.owed.clone();
    let writer = std::thread::spawn(move || {
        let mut ok = stdin.write_all(hello.as_bytes()).and_then(|_| stdin.flush()).is_ok();
        let mut drained = false;
        while ok && !dead2.load(Ordering::Relaxed) {
            // New settings: it stops behind what it was given, and what's queued waits for the next one.
            if renew.swap(false, Ordering::Relaxed) {
                renewing.store(true, Ordering::Relaxed);
                let _ = stdin.write_all(bye.as_bytes()).and_then(|_| stdin.flush());
                break;
            }
            let wait = if owed.lock().unwrap().0.is_empty() { Duration::from_millis(100) } else { Duration::ZERO };
            match rx.recv_timeout(wait) {
                Ok(l) => ok = stdin.write_all(l.as_bytes()).and_then(|_| stdin.flush()).is_ok(),
                // (Its queue is empty: what it's owed comes after all of that.)
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    while ok {
                        let Some((_, l)) = owed.lock().unwrap().0.pop_front() else { break };
                        ok = stdin.write_all(l.as_bytes()).and_then(|_| stdin.flush()).is_ok();
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    *drained_at.lock().unwrap() = Some(Instant::now());
                    drained = true;
                    break;
                }
            }
        }
        // (stdin closes here.)
        (rx, drained)
    });
    let (notes, id) = (sh.notes.clone(), p.id.clone());
    let err_reader = std::thread::spawn(move || {
        for l in lossy_lines(stderr) {
            if !l.trim().is_empty() {
                notes(Note::Log { plugin: id.clone(), level: Level::Info, text: l });
            }
        }
    });
    for l in lossy_lines(stdout) {
        if l.trim().is_empty() {
            continue;
        }
        let note = match serde_json::from_str::<PluginMessage>(&l) {
            Ok(PluginMessage::Ready) => Note::State { plugin: p.id.clone(), state: State::Ok, message: "running".into() },
            Ok(PluginMessage::Log { level, message }) => Note::Log { plugin: p.id.clone(), level, text: message },
            Ok(PluginMessage::Status { state, message }) => Note::State { plugin: p.id.clone(), state, message },
            Ok(PluginMessage::Notice { key, state, message }) => Note::Notice { plugin: p.id.clone(), key, state, message },
            Ok(PluginMessage::CallResult { path, outcome, message, url, took_ms }) => Note::Result { plugin: p.id.clone(), path, outcome, message, url, took_ms },
            Ok(PluginMessage::Metrics(metrics)) => Note::Metrics { plugin: p.id.clone(), metrics },
            Ok(PluginMessage::Alert(alert)) => sh.alert(&p.id, alert),
            // (To the button that was pressed, waiting in `action`.)
            Ok(PluginMessage::ActionResult { request, ok, message }) => {
                if let Some(tx) = sh.answers.lock().unwrap().remove(&request) {
                    let _ = tx.send((ok, message));
                }
                continue;
            }
            // (Answered on its own queue, behind what's already waiting for it: only the calls it would
            // have been sent by now.)
            Ok(PluginMessage::CallsQuery { request, query }) => {
                let mut page = match &sh.calls {
                    Some(answer) => answer(&query),
                    None => CallsPage { error: Some("no recorder to ask".into()), ..Default::default() },
                };
                let now_s = crate::clock::unix_s() as i64;
                page.entries.retain(|c| sh.may_have(p, c, now_s));
                sh.answer(p, &line(&HostMessage::Calls { request, page }));
                continue;
            }
            // (Answered on its own queue, behind the settings the save sends it.)
            Ok(PluginMessage::SettingsSave { request, settings }) => {
                let saved = sh.save(p, settings);
                if let Err(e) = &saved {
                    sh.note_log(&p.id, Level::Warning, format!("couldn't save its settings: {e}"));
                }
                let (ok, message) = match saved {
                    Ok(()) => (true, String::new()),
                    Err(e) => (false, e),
                };
                sh.answer(p, &line(&HostMessage::SettingsSaved { request, ok, message }));
                continue;
            }
            Ok(PluginMessage::CallProduct(product)) => {
                if let Some(take) = &sh.products {
                    take(&p.id, product);
                }
                continue;
            }
            Ok(PluginMessage::Unknown) => continue,
            // Not the protocol (a stray print): keep it as a log line.
            Err(_) => Note::Log { plugin: p.id.clone(), level: Level::Info, text: l },
        };
        (sh.notes)(note);
    }
    // Its stdout closed: it's exiting (or has).
    dead.store(true, Ordering::Relaxed);
    let status = loop {
        let mut c = p.child.lock().unwrap();
        match c.as_mut().map(|c| c.try_wait()) {
            Some(Ok(Some(s))) => {
                *c = None;
                break s.code();
            }
            Some(Ok(None)) => {}
            _ => {
                *c = None;
                break None;
            }
        }
        drop(c);
        std::thread::sleep(Duration::from_millis(20));
    };
    let (rx, drained) = writer.join().expect("writer");
    let _ = err_reader.join();
    (Ok(if drained && status == Some(0) { Ended::Drained } else { Ended::Exited(status) }), rx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trunk_recorder_plugin::{SiteInfo, SystemInfo};

    #[test]
    fn who_takes_the_wav_with_an_m4a_made() {
        let m = |id: &str, formats: &[&str]| Manifest { id: id.into(), audio_formats: formats.iter().map(|f| f.to_string()).collect(), ..Default::default() };
        assert!(takes_wav(&m("rdioscanner", &[])));
        assert!(!takes_wav(&m("openmhz", &[format::M4A])));
        assert!(takes_wav(&m("mine", &[format::M4A, format::WAV])));
        // No plugin is known by its id: one that passes the WAV on says so, as upload-script's manifest does.
        assert!(!takes_wav(&m("upload-script", &[format::M4A])));
        assert!(takes_wav(&m("upload-script", &[format::M4A, format::WAV])));
    }

    /// A call's frames file beside its others is found, and none is none; only a plugin that takes
    /// finished calls takes them.
    #[test]
    fn a_calls_frames_file_is_found_on_disk() {
        let dir = crate::db::TestDir::new("frames-on-disk");
        let base = dir.join("101-1_851012500.0");
        assert_eq!(files_on_disk(&base).frames, None);
        let at = dir.join("101-1_851012500.0.frames.jsonl");
        std::fs::write(&at, "").unwrap();
        assert_eq!(files_on_disk(&base).frames, Some(at));
        let m = |t: Topic, formats: &[&str]| Manifest { subscribe: vec![t], audio_formats: formats.iter().map(|f| f.to_string()).collect(), ..Default::default() };
        assert!(super::super::takes_frames(&m(Topic::CallConcluded, &[format::FRAMES])));
        assert!(!super::super::takes_frames(&m(Topic::Audio, &[format::FRAMES])) && !super::super::takes_frames(&m(Topic::CallConcluded, &[format::M4A])));
        assert!(takes_wav(&m(Topic::CallConcluded, &[format::FRAMES])), "with its audio");
    }

    /// A call concluded, to the plugins that take it as its planning decides.
    fn conclude(host: &PluginHost, rel: &str, record: CallRecord) {
        let takers = host.plugin_audio(&record).takers;
        host.concluded(0, rel, record, CallFiles::default(), &takers);
    }

    fn test_plugin(id: &str, share_decrypted: bool) -> (Plugin, Receiver<Arc<str>>) {
        let (tx, rx) = mpsc::sync_channel::<Arc<str>>(8);
        let manifest = Manifest { id: id.into(), subscribe: vec![Topic::CallConcluded, Topic::Audio], ..Default::default() };
        let p = Plugin {
            id: id.into(),
            manifest,
            exe: PathBuf::new(),
            data_dir: PathBuf::new(),
            hello: Mutex::new(Hello::default()),
            tx: Mutex::new(Some(tx)),
            child: Mutex::new(None),
            owed: Default::default(),
            dropped: AtomicU64::new(0),
            last_drop_note: Mutex::new(None),
            restarts: AtomicU64::new(0),
            started: Mutex::new(None),
            drained_at: Arc::new(Mutex::new(None)),
            scope: RwLock::new(Scope { share_decrypted, ..Default::default() }),
            renew: Default::default(),
            renewing: Default::default(),
            given: AtomicBool::new(false),
            withheld_said: AtomicBool::new(false),
            audio_held_said: AtomicBool::new(false),
        };
        (p, rx)
    }

    /// A plugin too far behind loses events, but not a call's start or end.
    #[test]
    fn a_full_queue_owes_a_plugin_its_calls_starts_and_ends() {
        let mut o = Owed::default();
        let l: Arc<str> = "x\n".into();
        o.add(Life::Start(1), &l);
        o.add(Life::End(2), &l);
        o.add(Life::Start(3), &l);
        o.add(Life::End(1), &l);
        assert_eq!(o.0.iter().map(|x| x.0).collect::<Vec<_>>(), [Life::End(2), Life::Start(3)], "begun and ended unheard: nothing to tell");
    }

    /// A decrypted call (or its live audio) reaches only the plugins allowed it; a clear one reaches all.
    #[test]
    fn a_decrypted_call_goes_only_to_the_plugins_allowed_it() {
        let (allowed, local_rx) = test_plugin("rdioscanner", true);
        let (public, public_rx) = test_plugin("openmhz", false);
        let said = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = said.clone();
        let sh = Shared {
            plugins: vec![allowed, public],
            systems: Vec::new(),
            stopping: AtomicBool::new(false),
            go: Arc::new(AtomicBool::new(true)),
            notes: Arc::new(move |n| {
                if let Note::Log { plugin, text, .. } = n {
                    log.lock().unwrap().push(format!("{plugin}: {text}"));
                }
            }),
            hold: None,
            answers: Default::default(),
            requests: AtomicU64::new(0),
            calls: None,
            saves: None,
            products: None,
        };
        let msg: Arc<str> = "x\n".into();
        let (clear, decrypted) = (Subject { system: SystemId(1), ..Default::default() }, Subject { system: SystemId(1), decrypted: true, ..Default::default() });
        sh.dispatch(&Topic::CallConcluded, &msg, &clear, None, None);
        assert!(local_rx.try_recv().is_ok() && public_rx.try_recv().is_ok(), "a clear call goes to both");
        sh.dispatch(&Topic::CallConcluded, &msg, &decrypted, None, None);
        sh.dispatch(&Topic::Audio, &msg, &decrypted, None, None);
        sh.say_all_withheld(&Topic::CallConcluded);
        assert!(local_rx.try_recv().is_ok() && local_rx.try_recv().is_ok(), "the plugin that was allowed gets the call and its audio");
        assert!(public_rx.try_recv().is_err(), "the public one gets neither");
        // It is told once, with how to allow it, never the key.
        let said = said.lock().unwrap();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].starts_with("openmhz: is not given calls decrypted"), "{said:?}");
    }

    /// A plugin off for a system is given nothing about it: not its calls or
    /// their media, nor its entry in the status; nor waited on for its calls.
    #[test]
    fn a_plugin_off_for_a_system_hears_nothing_of_it() {
        let (mut all, all_rx) = test_plugin("mqtt", false);
        let (mut some, some_rx) = test_plugin("notify", false);
        for p in [&mut all, &mut some] {
            p.manifest.subscribe.extend([Topic::Status, Topic::CallStart, Topic::Unit, Topic::Totals]);
        }
        some.scope.get_mut().unwrap().off.insert(SystemId(2));
        some.scope.get_mut().unwrap().sites_off.insert(SiteId(5));
        // (a has sites 5 and 6; b, one of its own, 9.)
        let sites = |ids: &[u32]| ids.iter().map(|&id| trunk_recorder_plugin::SiteInfo { id, ..Default::default() }).collect();
        let systems: Vec<RunSystem> = [("a", &[5, 6][..]), ("b", &[9][..])].iter().enumerate().map(|(i, (n, s))| RunSystem { id: SystemId(i as u32 + 1), info: SystemInfo { index: i as u16, short_name: n.to_string(), sites: sites(s), ..Default::default() } }).collect();
        let sh = Shared {
            plugins: vec![all, some],
            systems,
            stopping: AtomicBool::new(false),
            go: Arc::new(AtomicBool::new(true)),
            notes: Arc::new(|_| {}),
            hold: None,
            answers: Default::default(),
            requests: AtomicU64::new(0),
            calls: None,
            saves: None,
            products: None,
        };
        let host = PluginHost { shared: Arc::new(sh), encoder: None, supervisors: Vec::new(), topics: Default::default(), live: true, log_tap: None, done: true };
        let got = |rx: &Receiver<Arc<str>>| -> Vec<serde_json::Value> { rx.try_iter().map(|l| serde_json::from_str(&l).unwrap()).collect() };
        // (A call of a site it's off for still comes: calls are the system's.)
        for (system, system_id) in [(0, 1), (1, 2)] {
            host.event(&HostMessage::CallStart(trunk_recorder_plugin::CallInfo { system, system_id, site_id: 5, talkgroup: 5, ..Default::default() }));
        }
        // (Of a system the run doesn't have, to no one.)
        host.event(&HostMessage::CallStart(trunk_recorder_plugin::CallInfo { system: 0, system_id: 9, talkgroup: 5, ..Default::default() }));
        let scope = |index: u16| trunk_recorder_plugin::SiteScope { index, system_id: index as u32 + 1, ..Default::default() };
        let problem = |about| trunk_recorder_plugin::Problem { about, level: trunk_recorder_plugin::Level::Error, what: trunk_recorder_plugin::What::ControlLost { hz: None }, since: 0.0 };
        // (Site 7 and system 3 aren't the run's: their problems go to no one, as their messages.)
        let problems = [3, 1, 2, 5, 6, 7, 0].map(|i| match i {
            0 => trunk_recorder_plugin::About::Computer,
            1..=3 => trunk_recorder_plugin::About::System(i),
            _ => trunk_recorder_plugin::About::Site(i),
        });
        let problems = problems.map(problem).to_vec();
        host.event(&HostMessage::Status(Status { time: 1.0, systems: vec![trunk_recorder_plugin::SystemStatus { scope: scope(0), ..Default::default() }, trunk_recorder_plugin::SystemStatus { scope: scope(1), ..Default::default() }], problems }));
        let (to_all, to_some) = (got(&all_rx), got(&some_rx));
        assert_eq!(to_all.iter().map(|m| m["type"].as_str().unwrap()).collect::<Vec<_>>(), ["call.start", "call.start", "status"]);
        assert_eq!(to_all[2]["systems"].as_array().unwrap().len(), 2);
        assert_eq!(to_some.len(), 2, "{to_some:?}");
        assert_eq!((&to_some[0]["system"], &to_some[1]["type"]), (&serde_json::json!(0), &serde_json::json!("status")));
        assert_eq!(to_some[1]["systems"].as_array().unwrap().iter().map(|x| x["index"].as_u64().unwrap()).collect::<Vec<_>>(), [0], "only the systems it's on for");
        // Its problems: all of them to one on for everything; not the system's or the site's it's off for.
        let about = |m: &serde_json::Value| m["problems"].as_array().unwrap().iter().map(|q| q["about"].clone()).collect::<Vec<_>>();
        assert_eq!(about(&to_all[2]).len(), 5, "not of a system or site the run doesn't have");
        assert_eq!(about(&to_some[1]), [serde_json::json!({ "of": "system", "id": 1 }), serde_json::json!({ "of": "site", "id": 6 }), serde_json::json!({ "of": "computer" })]);
        // Its calls aren't waited on, or encoded, for it.
        let rec = |system_id| CallRecord { system_id, ..Default::default() };
        let takers = |system_id| host.plugin_audio(&rec(system_id)).takers.into_iter().collect::<Vec<_>>();
        assert_eq!((takers(1), takers(2)), (["mqtt", "notify"].map(String::from).to_vec(), vec!["mqtt".to_string()]));
        // Off for a site: its calls are still the system's (decided 2026-11-29), whichever sites heard them.
        let heard = |ids: &[u32]| CallRecord { system_id: 1, site_id: ids[0], copies: ids.iter().map(|&site_id| trunk_recorder_plugin::CallCopy { site_id, ..Default::default() }).collect(), ..Default::default() };
        assert_eq!((host.plugin_audio(&heard(&[5])).takers.len(), host.plugin_audio(&heard(&[5, 6])).takers.len()), (2, 2));
        // A system the run doesn't have has no takers.
        assert!(takers(9).is_empty());
        // Nor its unit events.
        host.event(&HostMessage::Unit(trunk_recorder_plugin::UnitEvent { system: 0, system_id: 1, site_id: 5, ..Default::default() }));
        host.event(&HostMessage::Unit(trunk_recorder_plugin::UnitEvent { system: 0, system_id: 1, site_id: 6, ..Default::default() }));
        assert_eq!((got(&all_rx).len(), got(&some_rx).len()), (2, 1));
        // Of the totals, the figures of the systems and sites it's on for, and every radio's.
        let site = |index: u16, site_id: u32, key: &str| trunk_recorder_plugin::SiteScope { index, system_id: index as u32 + 1, site_id, key: key.into(), ..Default::default() };
        let keys = ["sys/a/calls/started", "sys/a/site/north/cc/good", "sys/a/site/south/cc/good", "sys/b/cc/good", "sys/b/ch/1/open", "sys/bb/cc/good", "src/800/samples"];
        let totals = Totals {
            series: keys.iter().map(|k| (k.to_string(), Default::default())).collect(),
            sites: vec![site(0, 5, "sys/a/site/north"), site(0, 6, "sys/a/site/south"), site(1, 9, "sys/b")],
            channels: vec![trunk_recorder_plugin::ChannelScope { key: "sys/b/ch/1".into(), index: 1, system_id: 2, ..Default::default() }],
            ..Default::default()
        };
        host.event(&HostMessage::Totals(totals));
        let (to_all, to_some) = (got(&all_rx), got(&some_rx));
        let series = |m: &serde_json::Value| m["series"].as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        assert_eq!(series(&to_all[0]).len(), keys.len());
        assert_eq!(series(&to_some[0]), ["src/800/samples", "sys/a/calls/started", "sys/a/site/south/cc/good", "sys/bb/cc/good"]);
        assert_eq!(to_some[0]["sites"].as_array().unwrap().iter().map(|x| x["key"].as_str().unwrap()).collect::<Vec<_>>(), ["sys/a/site/south"]);
        assert!(to_some[0]["channels"].as_array().unwrap().is_empty());
        // Held, then off for its system: not given.
        let off = Subject { system: SystemId(2), ..Default::default() };
        assert_eq!(Outlet::offer(&*host.shared, "notify", &"x\n".into(), &off), Offer::Gone);
        // An alert names its system by id, as the run has it; one the run doesn't have, none.
        let alert = |system_id| host.shared.alert("notify", Alert { title: "Emergency".into(), system_id, ..Default::default() });
        assert!(matches!(alert(2), Note::Alert { system, alert, .. } if system == "b" && alert.system_id == 2));
        assert!(matches!(alert(3), Note::Alert { system, alert, .. } if system.is_empty() && alert.system_id == 0 && alert.title == "Emergency"));
        assert_eq!(Outlet::offer(&*host.shared, "mqtt", &"x\n".into(), &off), Offer::Sent);
    }

    /// The engine keeps calls' frames for the systems a plugin that takes them is on for, as its
    /// settings are now, and for none once it has given up.
    #[test]
    fn frames_are_asked_for_by_system() {
        let (mut taker, _rx) = test_plugin("taker", false);
        taker.manifest.audio_formats = vec![format::FRAMES.into()];
        let (other, _other_rx) = test_plugin("other", false);
        let systems = [1, 2].map(|id| RunSystem { id: SystemId(id), info: SystemInfo::default() }).to_vec();
        let sh = Shared { plugins: vec![taker, other], systems, stopping: AtomicBool::new(false), go: Arc::new(AtomicBool::new(true)), notes: Arc::new(|_| {}), hold: None, answers: Default::default(), requests: AtomicU64::new(0), calls: None, saves: None, products: None };
        let host = PluginHost { shared: Arc::new(sh), encoder: None, supervisors: Vec::new(), topics: Default::default(), live: true, log_tap: None, done: true };
        let asked = || host.topics().frames.into_iter().map(|s| s.0).collect::<Vec<_>>();
        assert_eq!(asked(), [1, 2]);
        host.shared.plugins[0].scope.write().unwrap().off.insert(SystemId(1));
        assert_eq!(asked(), [2], "not one it's off for, though another plugin takes its calls");
        drop(host.shared.plugins[0].tx.lock().unwrap().take());
        assert!(asked().is_empty());
    }

    /// A finished call is given to the plugins decided as takers when its files were planned, and
    /// to no others, and one that can't be given it after all (its settings renewed between: off
    /// for the system now) is named, to be reported skipped; the call isn't waiting on a count.
    #[test]
    fn a_call_goes_to_those_decided_at_plan_time() {
        let (a, a_rx) = test_plugin("alpha", false);
        let (b, b_rx) = test_plugin("beta", false);
        let (late, late_rx) = test_plugin("late", false);
        let systems = vec![RunSystem { id: SystemId(1), info: SystemInfo { index: 0, short_name: "a".into(), ..Default::default() } }];
        let sh = Shared { plugins: vec![a, b, late], systems, stopping: AtomicBool::new(false), go: Arc::new(AtomicBool::new(true)), notes: Arc::new(|_| {}), hold: None, answers: Default::default(), requests: AtomicU64::new(0), calls: None, saves: None, products: None };
        let host = PluginHost { shared: Arc::new(sh), encoder: None, supervisors: Vec::new(), topics: Default::default(), live: true, log_tap: None, done: true };
        let record = CallRecord { system_id: 1, talkgroup: 5, ..Default::default() };
        // "late" is not a taker when the call is planned (it was off for the system), "beta" is.
        host.shared.plugins[2].scope.write().unwrap().off.insert(SystemId(1));
        let planned = host.plugin_audio(&record).takers;
        assert_eq!(planned.iter().map(String::as_str).collect::<Vec<_>>(), ["alpha", "beta"]);
        // Then the settings are renewed: "late" is on for it now, and "beta" off.
        host.shared.plugins[2].scope.write().unwrap().off.clear();
        host.shared.plugins[1].scope.write().unwrap().off.insert(SystemId(1));
        let unserved = host.concluded(0, "a/x", record, CallFiles::default(), &planned);
        assert_eq!(unserved, [("beta".to_string(), Outcome::Skipped)], "it can't be given it any more: it owes nothing it can't do");
        assert_eq!((a_rx.try_iter().count(), b_rx.try_iter().count(), late_rx.try_iter().count()), (1, 0, 0), "given to alpha alone: not to beta, nor to late, which wasn't decided on");
        // No takers: nothing is given, nothing owed.
        assert!(host.concluded(0, "a/y", CallRecord { system_id: 1, ..Default::default() }, CallFiles::default(), &Default::default()).is_empty());
        assert_eq!(a_rx.try_iter().count(), 0);
    }

    /// A call a plugin can't be given (it's too far behind, or its process is gone) is named, to
    /// be reported failed at once (its files kept as for any failure): it isn't left owing a
    /// report on a call it never had.
    #[test]
    fn a_call_not_given_is_named() {
        let (behind, _behind_rx) = test_plugin("behind", false);
        let (gone, gone_rx) = test_plugin("gone", false);
        let (fine, fine_rx) = test_plugin("fine", false);
        drop(gone_rx);
        let full = behind.tx.lock().unwrap().clone().unwrap();
        while full.try_send("x\n".into()).is_ok() {}
        let systems = vec![RunSystem { id: SystemId(1), info: SystemInfo { index: 0, short_name: "a".into(), ..Default::default() } }];
        let sh = Shared { plugins: vec![behind, gone, fine], systems, stopping: AtomicBool::new(false), go: Arc::new(AtomicBool::new(true)), notes: Arc::new(|_| {}), hold: None, answers: Default::default(), requests: AtomicU64::new(0), calls: None, saves: None, products: None };
        let host = PluginHost { shared: Arc::new(sh), encoder: None, supervisors: Vec::new(), topics: Default::default(), live: true, log_tap: None, done: true };
        let record = CallRecord { system_id: 1, talkgroup: 5, ..Default::default() };
        let takers = host.plugin_audio(&record).takers;
        let failed = |l: &str| (l.to_string(), Outcome::Failed);
        assert_eq!(host.concluded(0, "a/x", record, CallFiles::default(), &takers), [failed("behind"), failed("gone")]);
        assert_eq!(fine_rx.try_iter().count(), 1);
        assert_eq!(host.shared.plugins[0].dropped.load(Ordering::Relaxed), 1, "counted as dropped, as before");
    }

    /// A plugin (a shell script) that keeps the hello it's sent.
    #[cfg(unix)]
    fn hello_keeper(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let exe = dir.join("keeper");
        let manifest = r#"{"id":"keeper","name":"Keeper","version":"1.0.0","api":1,"subscribe":["call.concluded"],"system_overrides":["server"],"site_overrides":["k"],
            "system_config":{"type":"object","properties":{"k":{"type":"integer"},"name":{"type":"string"}}},
            "config":{"type":"object","properties":{"server":{"type":"string","title":"Server","x-required":true}}}}"#.replace('\n', " ");
        std::fs::write(&exe, format!("#!/bin/sh\nif [ \"$1\" = --describe ]; then echo '{manifest}'; exit 0; fi\nread line\necho \"$line\" > hello.json\necho '{{\"type\":\"ready\"}}'\ncat > /dev/null\n")).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        exe
    }

    /// A plugin's `calls.query` is answered on its own queue, for its
    /// request number, by what the host was given to answer with.
    #[cfg(unix)]
    #[test]
    fn a_plugins_calls_query_is_answered() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("trunk-pro-host-calls-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = r#"{"id":"asker","name":"Asker","version":"1.0.0","api":1,"subscribe":["call.concluded"]}"#;
        let exe = dir.join("asker");
        std::fs::write(&exe, format!("#!/bin/sh\nif [ \"$1\" = --describe ]; then echo '{manifest}'; exit 0; fi\nread line\necho '{{\"type\":\"ready\"}}'\necho '{{\"type\":\"calls.query\",\"request\":7,\"talkgroup\":101}}'\nwhile read l; do case \"$l\" in *'\"type\":\"calls\"'*) echo \"$l\" > answer.json;; esac; done\n")).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let spec = Spec { id: "asker".into(), copy: CopyId::FIRST, name: String::new(), exe, config: Value::Null, systems: BTreeMap::new(), data_dir: Some(dir.join("data")), share_decrypted: false, off: Default::default(), sites_off: Default::default() };
        let calls: Calls = Arc::new(|q| CallsPage { next: (q.talkgroup == Some(101)).then(|| "42:x".into()), ..Default::default() });
        let mut host = PluginHost::start_when(vec![spec], &super::super::AudioSettings::default(), &[], &[], &dir, Arc::new(|_| {}), Arc::new(AtomicBool::new(true)), None, Some(calls), None, None);
        let answer = dir.join("data/answer.json");
        let t0 = Instant::now();
        while !answer.exists() && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        host.shutdown(Duration::from_secs(1));
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&answer).expect("answered")).unwrap();
        assert_eq!((v["request"].as_u64(), v["next"].as_str()), (Some(7), Some("42:x")), "{v}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// New settings for one plugin restart it alone: it's told to stop behind what it was given,
    /// starts again at once with them (no failure, no restart counted), and a call that came
    /// meanwhile reaches the new process. The other plugin's process carries on.
    #[cfg(unix)]
    #[test]
    fn renewed_settings_restart_that_plugin_alone() {
        use serde_json::json;
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("trunk-pro-host-renew-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = |id: &str| {
            let exe = dir.join(id);
            let manifest = format!(r#"{{"id":"{id}","name":"{id}","version":"1.0.0","api":1,"subscribe":["call.concluded"]}}"#);
            let script = format!("#!/bin/sh\nif [ \"$1\" = --describe ]; then echo '{manifest}'; exit 0; fi\nread line\necho \"$line\" >> hellos.jsonl\necho '{{\"type\":\"ready\"}}'\nwhile read l; do case \"$l\" in *'\"type\":\"shutdown\"'*) exit 0;; *) echo \"$l\" >> got.jsonl;; esac; done\n");
            std::fs::write(&exe, script).unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
            exe
        };
        let spec = |id: &str, server: &str| Spec { id: id.into(), copy: CopyId::FIRST, name: String::new(), exe: exe(id), config: json!({ "server": server }), systems: BTreeMap::new(), data_dir: Some(dir.join(format!("{id}-data"))), share_decrypted: false, off: Default::default(), sites_off: Default::default() };
        let systems = vec![RunSystem { id: SystemId(1), info: SystemInfo { index: 0, short_name: "dcfd".into(), kind: trunk_recorder_plugin::SystemKind::P25, ..Default::default() } }];
        let ended: Arc<Mutex<Vec<String>>> = Arc::default();
        let ended2 = ended.clone();
        let notes: Notes = Arc::new(move |n| if let Note::Ended { plugin } = n { ended2.lock().unwrap().push(plugin) });
        let mut host = PluginHost::start_when(vec![spec("a", "1"), spec("b", "1")], &super::super::AudioSettings::default(), &systems, &[], &dir, notes, Arc::new(AtomicBool::new(true)), None, None, None, None);
        let read = |id: &str, f: &str| std::fs::read_to_string(dir.join(format!("{id}-data/{f}"))).unwrap_or_default();
        let until = |what: &dyn Fn() -> bool| {
            let t0 = Instant::now();
            while !what() && t0.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        until(&|| !read("a", "hellos.jsonl").is_empty() && !read("b", "hellos.jsonl").is_empty());
        assert!(host.renew(spec("a", "2")));
        conclude(&host, "dcfd/after", CallRecord { talkgroup: 5, short_name: "dcfd".into(), system_id: 1, ..Default::default() });
        until(&|| read("a", "hellos.jsonl").lines().count() == 2 && read("a", "got.jsonl").contains("dcfd/after"));
        let hellos: Vec<Value> = read("a", "hellos.jsonl").lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(hellos.iter().map(|h| h["config"]["server"].as_str().unwrap()).collect::<Vec<_>>(), ["1", "2"], "started again with its new settings");
        assert!(read("a", "got.jsonl").contains("dcfd/after"), "the call that came meanwhile reached the new process");
        assert_eq!(read("b", "hellos.jsonl").lines().count(), 1, "the other plugin carried on");
        assert!(host.process_stats().iter().all(|p| p.restarts == 0), "no failure, no restart counted");
        assert_eq!(*ended.lock().unwrap(), ["a"], "its first run is said to have ended");
        // One that isn't running can't be renewed: they all restart.
        assert!(!host.renew(spec("c", "1")));
        host.shutdown(Duration::from_secs(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A plugin delayed for a talkgroup: that talkgroup's calls wait in the
    /// hold (their live audio isn't sent), others go at once; once the delay
    /// is lifted, what waited goes too.
    #[cfg(unix)]
    #[test]
    fn a_delayed_talkgroup_waits_in_the_hold() {
        use serde_json::json;
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("trunk-pro-host-delay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("taker");
        let manifest = r#"{"id":"taker","name":"Taker","version":"1.0.0","api":1,"subscribe":["call.concluded","audio"]}"#;
        std::fs::write(&exe, format!("#!/bin/sh\nif [ \"$1\" = --describe ]; then echo '{manifest}'; exit 0; fi\necho '{{\"type\":\"ready\"}}'\ncat >> got.jsonl\n")).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let hold = Hold::new(Arc::default());
        let cfg = json!({ "systems": [{ "shortName": "dcfd", "pluginDelays": [{ "talkgroups": { "talkgroupMode": "only", "talkgroupAllow": ["5"] }, "delayS": 3600 }] }] });
        hold.set_delays(trunk_app::delay::Delays::of(&trunk_app::Config::from_value(cfg).unwrap()));
        let systems = vec![RunSystem { id: SystemId(1), info: SystemInfo { index: 0, short_name: "dcfd".into(), kind: trunk_recorder_plugin::SystemKind::P25, ..Default::default() } }];
        let spec = Spec { id: "taker".into(), copy: CopyId::FIRST, name: String::new(), exe, config: Value::Null, systems: BTreeMap::new(), data_dir: Some(dir.join("data")), share_decrypted: false, off: Default::default(), sites_off: Default::default() };
        let notes: Notes = Arc::new(|_| {});
        let mut host = PluginHost::start_when(vec![spec], &super::super::AudioSettings::default(), &systems, &[], &dir, notes, Arc::new(AtomicBool::new(true)), Some(hold.clone()), None, None, None);
        hold.attach(Some(host.outlet()));
        let call = |rel: &str, tg: u32| {
            conclude(&host, rel, CallRecord { talkgroup: tg, short_name: "dcfd".into(), system_id: 1, ..Default::default() });
        };
        call("dcfd/held", 5);
        call("dcfd/now", 6);
        let frame = trunk_core::trunk::frames::VoiceFrame { codec: trunk_recorder_plugin::Codec::Imbe, bits: vec![0; 88], e0: 0, errs: 0, erased: false, kind: trunk_recorder_plugin::FrameKind::Voice, tone: None, lost: None, air: None };
        let audio = LiveAudio { call_id: 1, system: 0, talkgroup: 5, unit: 0, samples: vec![0.0; 160], frames: vec![frame], decrypted: false };
        host.live(SystemId(1), "dcfd", &audio, trunk_app::session::voice_chunk(1, "dcfd", "", &audio).as_ref());
        let got = dir.join("data/got.jsonl");
        let lines = || std::fs::read_to_string(&got).unwrap_or_default();
        let t0 = Instant::now();
        while !lines().contains("dcfd/now") && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(lines().contains("dcfd/now") && !lines().contains("dcfd/held"), "{}", lines());
        assert!(!lines().contains("\"audio\""), "a delayed call's live audio isn't sent");
        assert_eq!(hold.calls().get("taker"), Some(&1));
        hold.set_delays(Default::default());
        while !lines().contains("dcfd/held") && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        host.shutdown(Duration::from_secs(1));
        assert!(lines().contains("dcfd/held"), "it goes once the delay is lifted");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each system gets the plugin's settings with its overrides; a required
    /// one may come from the systems instead of the plugin's own settings.
    #[cfg(unix)]
    #[test]
    fn systems_get_the_settings_they_override() {
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!("trunk-pro-host-override-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = hello_keeper(&dir);
        let notes_seen = Arc::new(Mutex::new(Vec::new()));
        let seen = notes_seen.clone();
        let notes: Notes = Arc::new(move |n| seen.lock().unwrap().push(n));
        let site = |id: u32, name: &str| SiteInfo { id, name: name.into(), config: Value::Null };
        let systems: Vec<RunSystem> = ["a", "b"]
            .iter()
            .enumerate()
            .map(|(i, n)| RunSystem { id: SystemId(i as u32 + 1), info: SystemInfo { index: i as u16, short_name: n.to_string(), kind: trunk_recorder_plugin::SystemKind::P25, sites: vec![site(7 + 2 * i as u32, "north"), site(8 + 2 * i as u32, "south")], ..Default::default() } })
            .collect();
        let spec = |config: Value, a: Value, b: Value, data: &str| Spec {
            id: "keeper".into(),
            copy: CopyId::FIRST,
            name: String::new(),
            exe: exe.clone(),
            config,
            systems: BTreeMap::from([(SystemId(1), a), (SystemId(2), b)]),
            data_dir: Some(dir.join(data)),
            share_decrypted: false,
            off: Default::default(),
            sites_off: Default::default(),
        };
        let audio = super::super::AudioSettings::default();

        // No server for the recorder, but each system names one.
        let s = spec(Value::Null, json!({ "k": 1, "name": "A", "override": { "server": "https://a" }, "perSite": { "8": { "k": 5, "name": "not offered" } } }), json!({ "override": { "server": "https://b" } }), "both");
        let mut host = PluginHost::start(vec![s], &audio, &systems, &[], &dir, notes.clone());
        assert!(!host.is_empty(), "{:?}", notes_seen.lock().unwrap());
        let hello = dir.join("both/hello.json");
        let t0 = Instant::now();
        while !hello.exists() && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        host.shutdown(Duration::from_secs(1));
        let h: Value = serde_json::from_str(&std::fs::read_to_string(&hello).unwrap()).unwrap();
        assert_eq!(h["systems"][0]["config"], json!({ "k": 1, "name": "A" }), "the override and the sites' aren't the system's own settings");
        // Each site's: the system's with what it sets again of those the plugin offers (south's k, not its name).
        assert_eq!((&h["systems"][0]["sites"][0]["id"], h["systems"][0]["sites"][0].get("config")), (&json!(7), None), "north sets none");
        assert_eq!(h["systems"][0]["sites"][1]["config"], json!({ "k": 5, "name": "A" }));
        assert_eq!(h["systems"][0]["settings"], json!({ "server": "https://a" }));
        assert_eq!(h["systems"][1]["settings"], json!({ "server": "https://b" }));

        // Off for b: it isn't told of it, nor asked to be set up for it.
        let mut s = spec(Value::Null, json!({ "override": { "server": "https://a" } }), json!({ "k": 2 }), "off");
        s.off.insert(SystemId(2));
        let mut host = PluginHost::start(vec![s], &audio, &systems, &[], &dir, notes.clone());
        assert!(!host.is_empty(), "{:?}", notes_seen.lock().unwrap());
        let hello = dir.join("off/hello.json");
        let t0 = Instant::now();
        while !hello.exists() && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        host.shutdown(Duration::from_secs(1));
        let h: Value = serde_json::from_str(&std::fs::read_to_string(&hello).unwrap()).unwrap();
        assert_eq!(h["systems"].as_array().unwrap().iter().map(|x| x["short_name"].as_str().unwrap()).collect::<Vec<_>>(), ["a"]);

        // One system without: not started, and it's named.
        let s = spec(Value::Null, json!({ "override": { "server": "https://a" } }), json!({ "k": 2 }), "one");
        let host = PluginHost::start(vec![s], &audio, &systems, &[], &dir, notes.clone());
        assert!(host.is_empty());
        let said = notes_seen.lock().unwrap().iter().rev().find_map(|n| if let Note::State { message, .. } = n { Some(message.clone()) } else { None });
        assert_eq!(said.as_deref(), Some("not started: Server (for b) isn't set"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A plugin that takes new settings as it runs is sent them (and starts
    /// with them after a crash); settings leaving one it needs empty, or a
    /// plugin that stopped over its settings, take a restart instead.
    #[cfg(unix)]
    #[test]
    fn live_settings_reach_a_running_plugin() {
        use serde_json::json;
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("trunk-pro-host-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // It keeps every line after its hello; with "stop" for a server, it stops over its settings.
        let exe = dir.join("live");
        let manifest = r#"{"id":"live","name":"Live","version":"1.0.0","api":1,"subscribe":["tone_pattern"],"live_settings":true,
            "config":{"type":"object","properties":{"server":{"type":"string","title":"Server","x-required":true}}}}"#.replace('\n', " ");
        std::fs::write(
            &exe,
            format!("#!/bin/sh\nif [ \"$1\" = --describe ]; then echo '{manifest}'; exit 0; fi\nread line\ncase \"$line\" in *stop*) exit 78;; esac\necho '{{\"type\":\"ready\"}}'\nwhile read l; do echo \"$l\" >> lines.jsonl; done\n"),
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let notes: Notes = Arc::new(|_| {});
        let audio = super::super::AudioSettings::default();
        let spec = |server: &str, data: &str| Spec {
            id: "live".into(),
            copy: CopyId::FIRST,
            name: String::new(),
            exe: exe.clone(),
            config: json!({ "server": server }),
            systems: BTreeMap::new(),
            data_dir: Some(dir.join(data)),
            share_decrypted: false,
            off: Default::default(),
            sites_off: Default::default(),
        };
        let wait = |cond: &dyn Fn() -> bool| {
            let t0 = Instant::now();
            while !cond() && t0.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(10));
            }
        };

        let mut host = PluginHost::start(vec![spec("https://a", "on")], &audio, &[], &[], &dir, notes.clone());
        let lines = dir.join("on/lines.jsonl");
        assert!(host.settle("live", &json!({ "server": "https://b" })));
        wait(&|| std::fs::read_to_string(&lines).is_ok_and(|t| t.contains("https://b")));
        let sent: Value = serde_json::from_str(std::fs::read_to_string(&lines).unwrap().lines().next().unwrap()).unwrap();
        assert_eq!((sent["type"].as_str(), sent["config"]["server"].as_str()), (Some("settings"), Some("https://b")));
        assert!(!host.settle("live", &json!({ "server": "" })), "a setting it needs left empty: restarted, to say so");
        host.shutdown(Duration::from_secs(1));

        // Stopped over its settings: only a restart starts it again.
        let host = PluginHost::start(vec![spec("stop", "stopped")], &audio, &[], &[], &dir, notes);
        wait(&|| host.shared.plugins[0].tx.lock().unwrap().is_none());
        assert!(!host.settle("live", &json!({ "server": "https://c" })));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A plugin taking `log` is sent TRP's lines, not its own; of a system it is off for or delayed
    /// for (a site with a name of its own too), or one the run doesn't have, it is sent none.
    #[cfg(unix)]
    #[test]
    fn the_log_reaches_plugins_that_take_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("trunk-pro-host-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("logger");
        let manifest = r#"{"id":"logger","name":"L","version":"1.0.0","api":1,"subscribe":["log"]}"#;
        std::fs::write(&exe, format!("#!/bin/sh\nif [ \"$1\" = --describe ]; then echo '{manifest}'; exit 0; fi\nread line\necho '{{\"type\":\"ready\"}}'\nwhile read l; do echo \"$l\" >> lines.jsonl; done\n")).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let spec = Spec { id: "logger".into(), copy: CopyId::FIRST, name: String::new(), exe, config: Value::Null, systems: BTreeMap::new(), data_dir: Some(dir.join("data")), share_decrypted: false, off: [SystemId(2)].into(), sites_off: [SiteId(7)].into() };
        let hold = Hold::new(Arc::default());
        let cfg = serde_json::json!({ "systems": [{ "shortName": "held", "pluginDelays": [{ "delayS": 3600 }] }] });
        hold.set_delays(trunk_app::delay::Delays::of(&trunk_app::Config::from_value(cfg).unwrap()));
        let sites = |ids: &[u32]| ids.iter().map(|&id| trunk_recorder_plugin::SiteInfo { id, ..Default::default() }).collect();
        let system = |id, index, name: &str, s: &[u32]| RunSystem { id: SystemId(id), info: SystemInfo { index, short_name: name.into(), kind: trunk_recorder_plugin::SystemKind::P25, sites: sites(s), ..Default::default() } };
        let held = [system(1, 0, "held", &[9]), system(2, 1, "gone", &[5]), system(3, 2, "open", &[7, 8])];
        let mut host = PluginHost::start_when(vec![spec], &super::super::AudioSettings::default(), &held, &[], &dir, super::super::notes_to_log(), Arc::new(AtomicBool::new(true)), Some(hold.clone()), None, None, None);
        hold.attach(Some(host.outlet()));
        crate::logging::text(trunk_app::log::Level::Warning, "info", "log-topic-test: TRP said");
        // One about a system the plugin is delayed for waits as its calls do.
        let about = |id, site, label: &str, text: &str| crate::logging::record(&trunk_app::log::Record::text(trunk_app::log::Level::Warning, Some(trunk_app::log::LogSystem { id: SystemId(id), site: SiteId(site), label: label.into() }), text));
        about(1, 0, "held", "log-topic-test: of a delayed system");
        // (By id: a site with a name of its own isn't the system's name.)
        about(1, 9, "held/south", "log-topic-test: of a delayed system's site");
        about(2, 0, "gone", "log-topic-test: of a system it is off for");
        about(2, 5, "gone/north", "log-topic-test: of a site of a system it is off for");
        about(3, 7, "open/east", "log-topic-test: of a site it is off for");
        about(99, 0, "nowhere", "log-topic-test: of a system the run doesn't have");
        about(3, 6, "open/old", "log-topic-test: of a site the run doesn't have");
        crate::logging::plugin_note("logger", trunk_app::log::Level::Info, "log-topic-test: its own");
        about(3, 8, "open/west", "log-topic-test: of a site it is on for");
        let t0 = Instant::now();
        let lines = || std::fs::read_to_string(dir.join("data/lines.jsonl")).unwrap_or_default();
        while !lines().contains("it is on for") && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        host.shutdown(Duration::from_secs(1));
        let got: Vec<Value> = lines().lines().filter(|l| l.contains("log-topic-test")).filter_map(|l| serde_json::from_str(l).ok()).collect();
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got[0]["text"].as_str().unwrap().ends_with("TRP said") && got[1]["text"].as_str().unwrap().ends_with("of a site it is on for"), "{got:?}");
        assert_eq!((got[0]["type"].as_str(), got[0]["level"].as_str(), got[1]["system"].as_str()), (Some("log"), Some("warning"), Some("open/west")));
        assert!(got[0]["line"].as_str().unwrap().contains("(warning)   log-topic-test"));
        // Known by id: the system's and the site's, whatever its name is.
        assert_eq!((got[1]["system_id"].as_u64(), got[1]["site_id"].as_u64(), got[0].get("system_id")), (Some(3), Some(8), None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A plugin saves some of its settings: they're handed to what saves them, and it's told how
    /// that went (by the request number it gave). One the save would restart is refused: one
    /// without live settings, or a save that unsets a setting it needs.
    #[cfg(unix)]
    #[test]
    fn a_plugin_saves_its_settings() {
        use serde_json::json;
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("trunk-pro-host-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = |name: &str, live: bool, save: &str| {
            let exe = dir.join(name);
            let schema = r#"{"type":"object","properties":{"token":{"type":"string"}},"required":["token"]}"#;
            let manifest = format!(r#"{{"id":"{name}","name":"N","version":"1.0.0","api":1,"subscribe":["tone_pattern"],"live_settings":{live},"config":{schema}}}"#);
            let save = format!(r#"{{"type":"settings.save","request":7,"settings":{save}}}"#);
            std::fs::write(&exe, format!("#!/bin/sh\nif [ \"$1\" = --describe ]; then echo '{manifest}'; exit 0; fi\nread line\necho '{{\"type\":\"ready\"}}'\necho '{save}'\nwhile read l; do echo \"$l\" >> lines.jsonl; done\n")).unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
            Spec { id: name.into(), copy: CopyId::FIRST, name: String::new(), exe, config: json!({ "token": "t" }), systems: BTreeMap::new(), data_dir: Some(dir.join(name).with_extension("d")), share_decrypted: false, off: Default::default(), sites_off: Default::default() }
        };
        let saved: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
        let s2 = saved.clone();
        let saves: Saves = Arc::new(move |id, m| {
            s2.lock().unwrap().push((id.to_string(), Value::Object(m)));
            Ok(())
        });
        let audio = super::super::AudioSettings::default();
        let named = r#"{"serverName":"LolWut","old":null}"#;
        let specs = vec![script("namer", true, named), script("fixed", false, named), script("needy", true, r#"{"token":null}"#)];
        let mut host = PluginHost::start_when(specs, &audio, &[], &[], &dir, Arc::new(|_| {}), Arc::new(AtomicBool::new(true)), None, None, Some(saves), None);
        let answer = |name: &str| -> Option<Value> {
            let t0 = Instant::now();
            while t0.elapsed() < Duration::from_secs(5) {
                let lines = std::fs::read_to_string(dir.join(name).with_extension("d").join("lines.jsonl")).unwrap_or_default();
                if let Some(l) = lines.lines().find(|l| l.contains("settings.saved")) {
                    return serde_json::from_str(l).ok();
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            None
        };
        assert_eq!(answer("namer"), Some(json!({ "type": "settings.saved", "request": 7, "ok": true })));
        let refused = answer("fixed").expect("answered");
        assert_eq!((refused["request"].as_u64(), refused["ok"].as_bool()), (Some(7), Some(false)));
        assert!(refused["message"].as_str().unwrap().contains("live_settings"), "{refused}");
        let needy = answer("needy").expect("answered");
        assert_eq!(needy["ok"].as_bool(), Some(false));
        assert!(needy["message"].as_str().unwrap().contains("token would be unset"), "{needy}");
        assert_eq!(*saved.lock().unwrap(), [("namer".to_string(), json!({ "serverName": "LolWut", "old": null }))], "only the plugin that may");
        host.shutdown(Duration::from_secs(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A button pressed: the plugin is handed it and its answer comes back to
    /// whoever pressed it; one that isn't running, or doesn't answer, says so.
    #[cfg(unix)]
    #[test]
    fn a_button_pressed_waits_for_the_plugins_answer() {
        use serde_json::json;
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("trunk-pro-host-action-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // It answers "test" with what it was given, and nothing else at all.
        let exe = dir.join("act");
        let manifest = r#"{"id":"act","name":"Act","version":"1.0.0","api":1,"subscribe":["tone_pattern"]}"#;
        let answer = r#"r=$(echo "$l" | sed 's/.*"request":\([0-9]*\).*/\1/'); echo "{\"type\":\"action.result\",\"request\":$r,\"ok\":true,\"message\":\"sent to $(echo "$l" | sed 's/.*"to":"\([^"]*\)".*/\1/')\"}""#;
        std::fs::write(&exe, format!("#!/bin/sh\nif [ \"$1\" = --describe ]; then echo '{manifest}'; exit 0; fi\nread line\necho '{{\"type\":\"ready\"}}'\nwhile read l; do case \"$l\" in *'\"action\":\"test\"'*) {answer};; esac; done\n")).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let spec = Spec { id: "act".into(), copy: CopyId::FIRST, name: String::new(), exe, config: Value::Null, systems: BTreeMap::new(), data_dir: Some(dir.join("data")), share_decrypted: false, off: Default::default(), sites_off: Default::default() };
        let mut host = PluginHost::start(vec![spec], &super::super::AudioSettings::default(), &[], &[], &dir, Arc::new(|_| {}));
        let wait = Duration::from_secs(5);
        assert_eq!(host.action("act", "test".into(), json!({ "to": "discord" }), wait), Ok((true, "sent to discord".into())));
        assert_eq!(host.action("act", "other".into(), json!({}), Duration::from_millis(200)), Err("No answer from the plugin".into()));
        assert!(host.action("nope", "test".into(), json!({}), wait).is_err());
        assert!(host.shared.answers.lock().unwrap().is_empty(), "nothing left waiting");
        host.shutdown(Duration::from_secs(1));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
