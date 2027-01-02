//! Writing a plugin: implement [`Plugin`] and call [`run`] from `main`.

use std::io::{self, BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::protocol::*;
use crate::schema;
use crate::unit::UnitEvent;

/// A plugin. Every method runs on the one thread that reads the recorder's
/// messages, one message at a time: return quickly, and hand slow work
/// (network, disk, other processes) to a thread of your own.
pub trait Plugin: Sized {
    /// The plugin's settings. `#[serde(default)]` on the struct lets a user
    /// leave any of them empty. The settings form is drawn from its schema
    /// (see [`crate::schema`]). [`NoConfig`] for none. A system can set
    /// again those [`Manifest::system_overrides`] names (another server for
    /// it, say): read those for a system from [`System::settings`].
    type Config: DeserializeOwned + JsonSchema;
    /// Settings for each system, when the plugin needs some (an API key per
    /// system, say). [`NoConfig`] for none.
    type SystemConfig: DeserializeOwned + JsonSchema;

    /// Who the plugin is and what it subscribes to — start from [`crate::manifest!`].
    /// `config` and `system_config` are filled in from the types above.
    fn manifest() -> Manifest;

    /// Start with the user's settings. An `Err` is shown to the user, and the
    /// plugin isn't started again until recording next starts.
    fn start(host: Host, setup: Setup<Self::Config, Self::SystemConfig>) -> Result<Self, String>;

    fn call_start(&mut self, _call: CallInfo) {}
    /// A call changed while it runs (another radio talking, an emergency, a patch, …: see
    /// [`Topic::CallUpdate`](crate::Topic::CallUpdate)): the call as it is now.
    fn call_update(&mut self, _call: CallInfo) {}
    fn call_end(&mut self, _call: CallInfo) {}
    /// A call is over and its files are written (subscribe to
    /// [`Topic::CallConcluded`](crate::Topic::CallConcluded)). What became of it: done with it
    /// now ([`Report::ok`], [`Report::skipped`] for one it doesn't want, …), sent for it; or
    /// [`Report::Later`], when the plugin reports itself with [`Host::call_result`] once its
    /// work is done ([`crate::CallQueue::push`] does, and says so). The recorder keeps the
    /// call's files until each plugin it went to has reported; one not reported on within the
    /// hour is counted on the plugin's card as unreported.
    fn call_concluded(&mut self, _call: ConcludedCall) -> Report {
        Report::skipped("")
    }
    fn unit(&mut self, _event: UnitEvent) {}
    fn audio(&mut self, _chunk: AudioChunk) {}
    /// Live voice as vocoder frames (subscribe to `voice`).
    fn voice(&mut self, _chunk: VoiceChunk) {}
    /// A piece of a signal tap's stream (subscribe to the tap's topic, `tap.<id>`:
    /// [`Tap::topic`](crate::Tap::topic)); `chunk.tap` says which tap's.
    fn tap(&mut self, _chunk: crate::TapChunk) {}
    /// What another plugin made of a call (subscribe to `product.<kind>`, or `product` for
    /// every kind): a transcript, a decoded page.
    fn product(&mut self, _product: crate::Product) {}
    fn status(&mut self, _status: Status) {}
    /// Every series the recorder measures, as running totals since recording started, every
    /// 10 s ([`Topic::Totals`](crate::Topic::Totals)). [`crate::health`] makes node health reports of them.
    fn totals(&mut self, _totals: Totals) {}
    /// A call's tones made a pattern: every one heard (subscribe to `tone_pattern`).
    fn tone_pattern(&mut self, _t: TonePatternEvent) {}
    /// A line TRP logged (subscribe to `log`): its own, not the plugin's. Don't log
    /// for each one, or two plugins that pass lines on can keep each other busy.
    fn log_line(&mut self, _line: LogLine) {}
    /// One of the plugin's buttons was pressed (`x-actions` in its settings
    /// schema). Answer through `reply`, now or from another thread once the
    /// work is done; a reply dropped unsent answers that it failed.
    fn action(&mut self, _a: Action, reply: Reply) {
        reply.fail("This plugin has no such action");
    }
    /// The answer to [`Host::calls`]: a page of recorded calls, for the
    /// `request` it gave.
    fn calls(&mut self, _request: u64, _page: CallsPage) {}
    /// The answer to [`Host::save_settings`], for the `request` it gave: saved, or why not.
    /// (Saved, the settings come to [`Plugin::settings`] first.)
    fn settings_saved(&mut self, _request: u64, _ok: bool, _message: String) {}
    /// Its settings changed while it runs (set [`Manifest::live_settings`]
    /// for this to be called rather than the plugin restarted). An `Err` is
    /// shown as its status, and the settings it had stay.
    fn settings(&mut self, _setup: Setup<Self::Config, Self::SystemConfig>) -> Result<(), String> {
        Err("it can't take new settings while it runs".into())
    }

    /// The recorder is stopping (or the plugin's stdin closed): finish or save
    /// what's in flight within `grace` — the process exits when this returns.
    fn shutdown(&mut self, _grace: std::time::Duration) {}
}

pub use crate::schema::NoConfig;

/// What [`Plugin::start`] gets.
#[derive(Clone, Debug)]
pub struct Setup<C, S> {
    /// The plugin's settings for the whole recorder (each system's, with
    /// what it sets again: [`System::settings`]).
    pub config: C,
    /// Every system, with the plugin's settings for it (not those it's turned off for).
    pub systems: Vec<System<C, S>>,
    pub host: HostInfo,
    /// Where calls are stored: always a full path, as are the paths of each call's files.
    pub capture_dir: PathBuf,
    /// The plugin's own folder, kept across restarts and upgrades.
    pub data_dir: PathBuf,
    /// Audio formats `call.concluded` will carry (always "wav").
    pub audio_formats: Vec<String>,
    /// The radios the recorder receives with, in Setup's order ([`Setup::source`]).
    pub sources: Vec<SourceScope>,
    /// Which copy of the plugin this is (most plugins needn't care: [`CopyInfo`]).
    pub copy: CopyInfo,
}

impl<C, S> Setup<C, S> {
    /// The source with this id (as a problem about it names it).
    pub fn source(&self, id: u32) -> Option<&SourceScope> {
        self.sources.iter().find(|s| s.id == id)
    }
    /// The system an event's `system` names. (Its number is for this run
    /// only; keep anything you store by [`System::id`].)
    pub fn system(&self, index: u16) -> Option<&System<C, S>> {
        self.systems.iter().find(|s| s.index == index)
    }
    /// The system with this short name: what users know it by, so what a
    /// setting they type names it by. (It changes when the system is renamed;
    /// store by [`System::id`].)
    pub fn system_named(&self, short_name: &str) -> Option<&System<C, S>> {
        self.systems.iter().find(|s| s.short_name == short_name)
    }
    /// Whether `call.concluded` will carry `format` ([`format`](mod@format)).
    pub fn has_format(&self, format: &str) -> bool {
        self.audio_formats.iter().any(|f| f == format)
    }
}

#[derive(Clone, Debug)]
pub struct System<C, S> {
    /// The number events carry for it, for this run only.
    pub index: u16,
    /// Its identity: the same across runs and renames ([`SystemInfo::id`]).
    pub id: u32,
    /// Unique among the recorder's systems, and what users know it by (it changes when it's renamed).
    pub short_name: String,
    /// Which kind of system it is ([`SystemInfo::kind`]).
    pub kind: SystemKind,
    /// What people call it; empty when the user gave no name.
    pub name: String,
    /// Its FCC licenses by frequency (Hz, as a string), and the call sign
    /// (and licensee) that names it: see [`SystemInfo::fcc`].
    pub fcc: std::collections::BTreeMap<String, FccLicense>,
    pub fcc_call_sign: String,
    pub fcc_name: String,
    /// Its sites (not those the plugin is off for), with the plugin's settings for each.
    pub sites: Vec<Site<S>>,
    /// The plugin's settings for this system (`None`: left empty).
    pub config: Option<S>,
    /// The plugin's own settings ([`Setup::config`]) as they are for this
    /// system, with those it sets again ([`Manifest::system_overrides`]).
    pub settings: C,
}

/// A site of a [`System`], and the plugin's settings for it.
#[derive(Clone, Debug)]
pub struct Site<S> {
    /// Its identity: the same across runs and renames ([`SiteInfo::id`]).
    pub id: u32,
    /// What calls carry as `site` (it changes when it's renamed).
    pub name: String,
    /// The plugin's settings for this site: the system's with those it sets
    /// again ([`Manifest::site_overrides`]). `None`: as the system's.
    pub config: Option<S>,
}

/// Settings a recorded call goes with ([`System::targets`]): a site's own, or the system's.
#[derive(Debug)]
pub struct Target<'a, S> {
    /// The site they're its own (None: the system's).
    pub site: Option<&'a Site<S>>,
    pub config: &'a S,
}

impl<C, S> System<C, S> {
    /// What recorded call `call` goes with, one for each place it's to go:
    /// the settings of each site that heard it (its [`CallRecord::copies`],
    /// else its kept copy's site) that has its own, and the system's once when one
    /// that heard it has none of its own (or it names no site). A site the
    /// plugin is off for counts for nothing; empty: it goes nowhere (no
    /// settings for it). Uploaders sending a site's calls to an account of
    /// its own, say, send it once for each.
    pub fn targets(&self, call: &CallRecord) -> Vec<Target<'_, S>> {
        let heard: Vec<(u32, &str)> = match call.copies.is_empty() {
            true => vec![(call.site_id, call.site.as_str())],
            false => call.copies.iter().map(|c| (c.site_id, c.site.as_str())).collect(),
        };
        // (By id; a call from before ids, by name.)
        let site_of = |(id, name): (u32, &str)| self.sites.iter().find(|s| if id != 0 { s.id == id } else { !name.is_empty() && s.name == name });
        let mut out: Vec<Target<'_, S>> = Vec::new();
        let mut system = heard.iter().all(|&(id, name)| id == 0 && name.is_empty());
        for site in heard.into_iter().filter_map(site_of) {
            match &site.config {
                Some(config) if !out.iter().any(|t| t.site.is_some_and(|s| s.id == site.id)) => out.push(Target { site: Some(site), config }),
                Some(_) => {}
                None => system = true,
            }
        }
        if let Some(config) = self.config.as_ref().filter(|_| system) {
            out.push(Target { site: None, config });
        }
        out
    }
}

/// The way back to the recorder: logs, health, results. Cheap to clone and
/// usable from any thread. (A plugin's stdout belongs to the protocol — never
/// `println!` in a plugin; use this, or `eprintln!` for the raw log.)
#[derive(Clone)]
pub struct Host {
    out: Arc<Mutex<Box<dyn Write + Send>>>,
    /// The last [`Host::calls`] request number.
    requests: Arc<std::sync::atomic::AtomicU64>,
}

impl Host {
    /// A host writing to `w` instead of stdout (see [`crate::testing`]).
    pub fn to_writer(w: impl Write + Send + 'static) -> Host {
        Host { out: Arc::new(Mutex::new(Box::new(w))), requests: Default::default() }
    }

    /// Ask the recorder for recorded calls ([`CallsQuery`]); the page comes
    /// to [`Plugin::calls`] with the request number this gives.
    pub fn calls(&self, query: CallsQuery) -> u64 {
        let request = self.requests.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        self.send(&PluginMessage::CallsQuery { request, query });
        request
    }

    /// Save some of its own settings, as if typed in on its form ([`PluginMessage::SettingsSave`]):
    /// each top-level key of `settings` replaces that setting, the others stay. Refused when it
    /// would restart the plugin (it needs [`Manifest::live_settings`], no system with settings of
    /// its own for it, and what it requires set); with several copies, it's this copy's settings. They come back to [`Plugin::settings`], and the answer to
    /// [`Plugin::settings_saved`] with the request number this gives. (Its `Config` type, whole,
    /// is fine; a value that isn't an object is answered as refused.)
    pub fn save_settings(&self, settings: &impl serde::Serialize) -> u64 {
        let request = self.requests.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let settings = match serde_json::to_value(settings) {
            Ok(Value::Object(m)) => m,
            _ => {
                self.warn("save_settings: its settings must be an object");
                return request;
            }
        };
        self.send(&PluginMessage::SettingsSave { request, settings });
        request
    }

    pub fn send(&self, m: &PluginMessage) {
        let mut line = serde_json::to_string(m).unwrap_or_default();
        line.push('\n');
        let mut o = self.out.lock().unwrap_or_else(|e| e.into_inner());
        // The recorder has gone when this fails; stdin's end will stop us.
        let _ = o.write_all(line.as_bytes()).and_then(|_| o.flush());
    }

    pub fn log(&self, level: Level, message: impl Into<String>) {
        self.send(&PluginMessage::Log { level, message: message.into() });
    }
    pub fn error(&self, message: impl Into<String>) {
        self.log(Level::Error, message)
    }
    pub fn warn(&self, message: impl Into<String>) {
        self.log(Level::Warning, message)
    }
    pub fn info(&self, message: impl Into<String>) {
        self.log(Level::Info, message)
    }
    pub fn debug(&self, message: impl Into<String>) {
        self.log(Level::Debug, message)
    }

    /// The plugin's health, shown in the interface until the next.
    pub fn status(&self, state: State, message: impl Into<String>) {
        self.send(&PluginMessage::Status { state, message: message.into() });
    }

    /// A notice (`key`: which), shown beside the status until it's cleared or replaced: a later
    /// `status` doesn't hide it. For what stays true while the plugin runs (settings to fix);
    /// the plugin's health is the worst of its status and its notices.
    pub fn notice(&self, key: impl Into<String>, state: State, message: impl Into<String>) {
        self.send(&PluginMessage::Notice { key: key.into(), state: Some(state), message: message.into() });
    }

    /// Takes the notice `key` away.
    pub fn clear_notice(&self, key: impl Into<String>) {
        self.send(&PluginMessage::Notice { key: key.into(), state: None, message: String::new() });
    }

    /// Tell the people watching the recorder something now (see [`crate::Alert`]): on its event feed.
    pub fn alert(&self, alert: crate::Alert) {
        self.send(&PluginMessage::Alert(alert));
    }

    /// How the plugin's work is going (see [`Metrics`]): queue, timing,
    /// the services it talks to. At most every few seconds.
    pub fn metrics(&self, m: &Metrics) {
        self.send(&PluginMessage::Metrics(m.clone()));
    }

    /// Something made of a call, for the recorder to keep with it ([`crate::Product::of`] a
    /// concluded call, [`crate::Product::live`] one still running).
    pub fn product(&self, product: crate::Product) {
        self.send(&PluginMessage::CallProduct(product));
    }

    /// What became of a concluded call.
    pub fn call_result(&self, path: &str, outcome: Outcome, message: impl Into<String>, url: impl Into<String>) {
        self.send(&PluginMessage::CallResult { path: path.to_string(), outcome, message: message.into(), url: url.into(), took_ms: None });
    }

    /// The same, and how long the work on it took (an upload's last try):
    /// the recorder tells waiting from uploading by it. [`crate::CallQueue`]
    /// says it for you.
    pub fn call_result_took(&self, path: &str, outcome: Outcome, message: impl Into<String>, url: impl Into<String>, took: std::time::Duration) {
        let took_ms = Some(took.as_millis() as u64);
        self.send(&PluginMessage::CallResult { path: path.to_string(), outcome, message: message.into(), url: url.into(), took_ms });
    }
}

/// What became of a concluded call, as [`Plugin::call_concluded`] returns it.
#[must_use = "the recorder keeps a call's files until each plugin reports on it"]
#[derive(Clone, Debug, PartialEq)]
pub enum Report {
    /// Its result, sent for it: `message` is the reason (short and the same every time: the
    /// card counts calls by it), `url` where it went, if it's anywhere.
    Now { outcome: Outcome, message: String, url: String },
    /// The plugin reports on it itself, with [`Host::call_result`], once its work is done.
    Later,
}

impl Report {
    /// Done with it (uploaded, sent, stored).
    pub fn ok() -> Report {
        Report::Now { outcome: Outcome::Ok, message: String::new(), url: String::new() }
    }
    /// Not for this plugin (a talkgroup it filters, a system it isn't set up for): why.
    pub fn skipped(reason: impl Into<String>) -> Report {
        Report::Now { outcome: Outcome::Skipped, message: reason.into(), url: String::new() }
    }
    /// The service turned it away, as it means to: why.
    pub fn declined(reason: impl Into<String>) -> Report {
        Report::Now { outcome: Outcome::Declined, message: reason.into(), url: String::new() }
    }
    /// Gave up on it: why.
    pub fn failed(reason: impl Into<String>) -> Report {
        Report::Now { outcome: Outcome::Failed, message: reason.into(), url: String::new() }
    }
    /// The same, where it went.
    pub fn at(self, url: impl Into<String>) -> Report {
        match self {
            Report::Now { outcome, message, .. } => Report::Now { outcome, message, url: url.into() },
            Report::Later => Report::Later,
        }
    }
}

/// The answer to an [`Action`]: send it once, with [`Reply::ok`] or
/// [`Reply::fail`]. It can be moved to another thread.
pub struct Reply {
    host: Host,
    request: u64,
    sent: bool,
}

impl Reply {
    pub fn ok(mut self, message: impl Into<String>) {
        self.send(true, message.into());
    }
    pub fn fail(mut self, message: impl Into<String>) {
        self.send(false, message.into());
    }
    fn send(&mut self, ok: bool, message: String) {
        self.sent = true;
        self.host.send(&PluginMessage::ActionResult { request: self.request, ok, message });
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        if !self.sent {
            self.send(false, "The plugin didn't answer".into());
        }
    }
}

/// The manifest with the settings schemas filled in.
pub fn describe<P: Plugin>() -> Manifest {
    let mut m = P::manifest();
    m.api = API_VERSION;
    let c = schema::schema_for::<P::Config>();
    m.config = (!schema::is_empty(&c)).then_some(c);
    let s = schema::schema_for::<P::SystemConfig>();
    m.system_config = (!schema::is_empty(&s)).then_some(s);
    m
}

/// Run the plugin: `--describe` prints its manifest; otherwise it talks to the
/// recorder on stdin/stdout until told to stop. Call from `main`.
pub fn run<P: Plugin>() {
    let arg = std::env::args().nth(1);
    match arg.as_deref() {
        Some("--describe") => {
            println!("{}", serde_json::to_string_pretty(&describe::<P>()).unwrap_or_default());
            return;
        }
        Some("--version" | "-V") => {
            println!("{}", P::manifest().version);
            return;
        }
        Some(a) => {
            eprintln!("unknown argument {a} (a plugin takes --describe or --version; the recorder runs it with none)");
            std::process::exit(2);
        }
        None => {}
    }
    let stdin = io::stdin();
    if stdin.is_terminal() {
        let m = P::manifest();
        eprintln!(
            "{} {} is a Trunk Recorder Pro plugin: the recorder runs it and talks to it over stdin/stdout.\n\
             `--describe` prints its manifest. Try it with `trunk-pro plugin run <this binary>`,\n\
             or paste protocol lines here (a hello first).",
            m.name, m.version
        );
    }
    let code = serve::<P>(stdin.lock(), Host::to_writer(io::stdout()));
    std::process::exit(code);
}

/// A message's `type`, of one the rest of which can't be read.
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct MessageType {
    #[serde(rename = "type")]
    kind: String,
}

/// The message loop over `input`; the process's exit status.
pub fn serve<P: Plugin>(input: impl BufRead, host: Host) -> i32 {
    let mut plugin: Option<P> = None;
    let mut grace = std::time::Duration::from_secs(10);
    let mut unreadable = std::collections::BTreeSet::new();
    for line in input.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let msg: HostMessage = match serde_json::from_str(&line) {
            Ok(m) => m,
            // Passed over, and said once for each type of message: a newer recorder that tells
            // one in a way this build can't read tells many.
            Err(e) => {
                let kind = serde_json::from_str::<MessageType>(&line).map(|m| m.kind).unwrap_or_default();
                if unreadable.insert(kind.clone()) {
                    host.warn(format!("a {kind:?} message from the recorder can't be read, and those are passed over ({e}): {line}"));
                }
                continue;
            }
        };
        let Some(p) = plugin.as_mut() else {
            let HostMessage::Hello(hello) = msg else {
                host.warn("a message before hello, ignored");
                continue;
            };
            match start::<P>(host.clone(), hello) {
                Ok(p) => {
                    plugin = Some(p);
                    host.send(&PluginMessage::Ready);
                }
                Err(e) => {
                    host.status(State::Error, e.clone());
                    host.error(e);
                    return EXIT_CONFIG;
                }
            }
            continue;
        };
        match msg {
            HostMessage::Hello(_) => host.warn("a second hello, ignored"),
            HostMessage::CallStart(c) => p.call_start(c),
            HostMessage::CallUpdate(c) => p.call_update(c),
            HostMessage::CallEnd(c) => p.call_end(c),
            HostMessage::CallConcluded(c) => {
                let path = c.path.clone();
                if let Report::Now { outcome, message, url } = p.call_concluded(c) {
                    host.call_result(&path, outcome, message, url);
                }
            }
            HostMessage::Unit(u) => p.unit(u),
            HostMessage::Audio(a) => p.audio(a),
            HostMessage::Voice(v) => p.voice(v),
            HostMessage::Tap(t) => p.tap(t),
            HostMessage::Product(pr) => p.product(pr),
            HostMessage::Status(s) => p.status(s),
            HostMessage::Totals(t) => p.totals(t),
            HostMessage::TonePattern(t) => p.tone_pattern(t),
            HostMessage::Log(l) => p.log_line(l),
            HostMessage::Action(a) => {
                let reply = Reply { host: host.clone(), request: a.request, sent: false };
                p.action(a, reply)
            }
            HostMessage::Calls { request, page } => p.calls(request, page),
            HostMessage::SettingsSaved { request, ok, message } => p.settings_saved(request, ok, message),
            HostMessage::Settings(h) => match setup::<P>(h).and_then(|s| p.settings(s)) {
                Ok(()) => host.status(State::Ok, ""),
                Err(e) => host.status(State::Error, format!("new settings not taken: {e}")),
            },
            HostMessage::Shutdown(s) => {
                grace = std::time::Duration::from_secs_f64(s.grace_s.max(0.0));
                break;
            }
            HostMessage::Unknown => {}
        }
    }
    if let Some(p) = plugin.as_mut() {
        p.shutdown(grace);
    }
    0
}

fn start<P: Plugin>(host: Host, hello: Hello) -> Result<P, String> {
    P::start(host, setup::<P>(hello)?)
}

/// What `hello` sets the plugin up with.
fn setup<P: Plugin>(hello: Hello) -> Result<Setup<P::Config, P::SystemConfig>, String> {
    if hello.api != 0 && hello.api < API_VERSION {
        return Err(format!("this plugin needs a newer recorder (plugin API {API_VERSION}, the recorder has {})", hello.api));
    }
    let config: P::Config = parse(hello.config.clone(), "settings")?;
    let mut systems = Vec::new();
    for s in hello.systems {
        let settings = match s.settings {
            Value::Null => parse::<P::Config>(hello.config.clone(), "settings")?,
            v => parse::<P::Config>(v, &format!("settings for {}", s.short_name))?,
        };
        let config = match s.config {
            Value::Null => None,
            v => Some(parse::<P::SystemConfig>(v, &format!("settings for {}", s.short_name))?),
        };
        let mut sites = Vec::new();
        for t in s.sites {
            let config = match t.config {
                Value::Null => None,
                v => Some(parse::<P::SystemConfig>(v, &format!("settings for {}'s site {}", s.short_name, t.name))?),
            };
            sites.push(Site { id: t.id, name: t.name, config });
        }
        systems.push(System { index: s.index, id: s.id, short_name: s.short_name, kind: s.kind, name: s.name, fcc: s.fcc, fcc_call_sign: s.fcc_call_sign, fcc_name: s.fcc_name, sites, config, settings });
    }
    Ok(Setup { config, systems, host: hello.host, capture_dir: hello.capture_dir, data_dir: hello.data_dir, audio_formats: hello.audio_formats, sources: hello.sources, copy: hello.copy })
}

/// Settings left out entirely count as `{}`, so `#[serde(default)]` applies.
fn parse<T: DeserializeOwned>(v: Value, what: &str) -> Result<T, String> {
    let v = if v.is_null() { Value::Object(Default::default()) } else { v };
    serde_json::from_value(v).map_err(|e| format!("bad {what}: {e}"))
}

/// A manifest with the id, version, description, homepage, repository,
/// authors and license from Cargo.toml; the name is the id until you set one:
///
/// ```ignore
/// fn manifest() -> Manifest {
///     Manifest { name: "OpenMHz".into(), subscribe: vec![Topic::CallConcluded], ..trunk_recorder_plugin::manifest!() }
/// }
/// ```
#[macro_export]
macro_rules! manifest {
    () => {{
        let authors: Vec<String> = env!("CARGO_PKG_AUTHORS").split(':').filter(|a| !a.is_empty()).map(String::from).collect();
        $crate::Manifest {
            id: env!("CARGO_PKG_NAME").to_string(),
            name: env!("CARGO_PKG_NAME").to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            description: env!("CARGO_PKG_DESCRIPTION").to_string(),
            api: $crate::API_VERSION,
            homepage: env!("CARGO_PKG_HOMEPAGE").to_string(),
            repository: env!("CARGO_PKG_REPOSITORY").to_string(),
            authors,
            license: env!("CARGO_PKG_LICENSE").to_string(),
            ..Default::default()
        }
    }};
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;
    use serde_json::json;

    #[derive(serde::Deserialize, schemars::JsonSchema, Default)]
    #[serde(default)]
    struct Config {
        server: String,
        retries: u32,
    }

    /// Says each system's server.
    struct Servers;

    impl Plugin for Servers {
        type Config = Config;
        type SystemConfig = NoConfig;
        fn manifest() -> Manifest {
            Manifest { id: "servers".into(), ..Default::default() }
        }
        fn start(host: Host, setup: Setup<Config, NoConfig>) -> Result<Self, String> {
            for s in &setup.systems {
                host.info(format!("{} {} {}", s.short_name, s.settings.server, s.settings.retries));
            }
            Ok(Servers)
        }
    }

    /// A recorded call goes with the settings of each site that heard it that
    /// has its own, and the system's once for those that don't.
    #[test]
    fn a_call_goes_by_the_sites_that_heard_it() {
        let site = |id: u32, name: &str, config: Option<u32>| Site { id, name: name.into(), config };
        let sys = System::<(), u32> {
            index: 0,
            id: 1,
            short_name: "s".into(),
            kind: SystemKind::P25,
            name: String::new(),
            fcc: Default::default(),
            fcc_call_sign: String::new(),
            fcc_name: String::new(),
            sites: vec![site(7, "north", None), site(8, "south", Some(77)), site(9, "east", Some(88))],
            config: Some(42),
            settings: (),
        };
        let heard = |ids: &[u32]| CallRecord { copies: ids.iter().map(|&site_id| CallCopy { site_id, ..Default::default() }).collect(), ..Default::default() };
        let to = |c: &CallRecord| sys.targets(c).iter().map(|t| (t.site.map(|s| s.id), *t.config)).collect::<Vec<_>>();
        assert_eq!(to(&heard(&[7, 8])), [(Some(8), 77), (None, 42)], "south's own, and the system's for north");
        assert_eq!(to(&heard(&[8, 9, 8])), [(Some(8), 77), (Some(9), 88)], "each once; none heard it without its own");
        assert_eq!(to(&heard(&[5])), [], "a site it's off for (not among its sites)");
        assert_eq!(to(&CallRecord::default()), [(None, 42)], "no site named: the system's");
        // From before ids: by name.
        assert_eq!(to(&CallRecord { site: "south".into(), ..Default::default() }), [(Some(8), 77)]);
    }

    /// A system's settings are the plugin's with what it overrides.
    #[test]
    fn a_system_can_override_the_plugins_settings() {
        let dir = testing::temp_dir("sdk");
        let mut h = testing::hello(&dir, json!({ "server": "https://a", "retries": 3 }));
        h.systems.push(SystemInfo { index: 1, short_name: "sys2".into(), kind: SystemKind::P25, settings: json!({ "server": "https://b", "retries": 3 }), ..Default::default() });
        let out = testing::run::<Servers>([HostMessage::Hello(h)]);
        assert!(out.ready());
        let said: Vec<String> = out.logs().into_iter().map(|(_, t)| t).collect();
        assert_eq!(said, ["sys1 https://a 3", "sys2 https://b 3"]);
    }

    /// Alerts on every call, naming its system by the call's `system_id`.
    struct Alerter(Host);

    impl Plugin for Alerter {
        type Config = NoConfig;
        type SystemConfig = NoConfig;
        fn manifest() -> Manifest {
            Manifest { id: "alerter".into(), ..Default::default() }
        }
        fn start(host: Host, _setup: Setup<NoConfig, NoConfig>) -> Result<Self, String> {
            Ok(Alerter(host))
        }
        fn call_concluded(&mut self, c: ConcludedCall) -> Report {
            let a = crate::Alert { title: "Heard".into(), system_id: c.call.system_id, talkgroup: Some(c.call.talkgroup), transmission_id: "t1".into(), path: c.path, ..Default::default() };
            self.0.alert(a);
            Report::ok()
        }
    }

    /// An alert names its system by id (the testing hello's "sys1" is 1, as its calls say), in
    /// camelCase as the recorder's feed has it.
    #[test]
    fn an_alert_names_its_system_by_id() {
        let dir = testing::temp_dir("sdk-alert");
        let call = testing::call(&dir, "sys1", 101);
        let out = testing::run::<Alerter>([HostMessage::Hello(testing::hello(&dir, json!({}))), HostMessage::CallConcluded(call)]);
        let a = out.alerts();
        assert_eq!((a.len(), a[0].system_id, a[0].talkgroup), (1, 1, Some(101)));
        let line = serde_json::to_value(PluginMessage::Alert(a[0].clone())).unwrap();
        assert_eq!((&line["systemId"], &line["transmissionId"]), (&json!(1), &json!("t1")), "{line}");
    }

    /// Reports by talkgroup: 1 done (with where it went), 2 skipped, 3 later (itself, at once).
    struct Reporter(Host);

    impl Plugin for Reporter {
        type Config = NoConfig;
        type SystemConfig = NoConfig;
        fn manifest() -> Manifest {
            Manifest { id: "reporter".into(), ..Default::default() }
        }
        fn start(host: Host, _setup: Setup<NoConfig, NoConfig>) -> Result<Self, String> {
            Ok(Reporter(host))
        }
        fn call_concluded(&mut self, c: ConcludedCall) -> Report {
            match c.call.talkgroup {
                1 => Report::ok().at("https://example.test/1"),
                2 => Report::skipped("talkgroup filtered"),
                _ => {
                    self.0.call_result(&c.path, Outcome::Failed, "itself", "");
                    Report::Later
                }
            }
        }
    }

    /// What `call_concluded` returns is sent as the call's result, once; `Later` sends nothing,
    /// the plugin's own report being the one.
    #[test]
    fn a_call_is_reported_as_call_concluded_returns() {
        let dir = testing::temp_dir("sdk-report");
        let calls = [1, 2, 3].map(|tg| testing::call(&dir, "sys1", tg));
        let paths: Vec<String> = calls.iter().map(|c| c.path.clone()).collect();
        let msgs = std::iter::once(HostMessage::Hello(testing::hello(&dir, json!({})))).chain(calls.into_iter().map(HostMessage::CallConcluded));
        let r = testing::run::<Reporter>(msgs).results();
        let says = |i: usize, o: Outcome, m: &str, u: &str| (paths[i].clone(), o, m.to_string(), u.to_string());
        assert_eq!(r, [says(0, Outcome::Ok, "", "https://example.test/1"), says(1, Outcome::Skipped, "talkgroup filtered", ""), says(2, Outcome::Failed, "itself", "")]);
    }

    /// Asks for a talkgroup's calls as it starts, and says what came back.
    struct Asker(Host);

    impl Plugin for Asker {
        type Config = NoConfig;
        type SystemConfig = NoConfig;
        fn manifest() -> Manifest {
            Manifest { id: "asker".into(), ..Default::default() }
        }
        fn start(host: Host, _setup: Setup<NoConfig, NoConfig>) -> Result<Self, String> {
            host.calls(CallsQuery { talkgroup: Some(101), limit: Some(10), ..Default::default() });
            Ok(Asker(host))
        }
        fn calls(&mut self, request: u64, page: CallsPage) {
            self.0.info(format!("request {request}: {} calls, next {:?}", page.entries.len(), page.next));
        }
    }

    /// A plugin asks for calls (`calls.query`, numbered), and the answer
    /// for that number reaches `Plugin::calls`.
    #[test]
    fn a_plugin_asks_for_calls_and_gets_the_page() {
        let dir = testing::temp_dir("sdk-calls");
        let call = StoredCall { path: "sys1/2026/10/27/101-1".into(), record: CallRecord { talkgroup: 101, ..Default::default() }, audio: true, json: true, products: Vec::new() };
        let page = CallsPage { entries: vec![call], next: Some("1000:sys1/x".into()), error: None };
        let out = testing::run::<Asker>([HostMessage::Hello(testing::hello(&dir, json!({}))), HostMessage::Calls { request: 1, page }]);
        let asked = out.messages.iter().find(|m| matches!(m, PluginMessage::CallsQuery { .. })).cloned().expect("calls.query sent");
        let PluginMessage::CallsQuery { request, query } = &asked else { unreachable!() };
        assert_eq!((*request, query.talkgroup, query.limit), (1, Some(101), Some(10)));
        let line = serde_json::to_string(&asked).unwrap();
        assert_eq!(line, r#"{"type":"calls.query","request":1,"talkgroup":101,"limit":10}"#, "only what was asked goes on the wire");
        let said: Vec<String> = out.logs().into_iter().map(|(_, t)| t).collect();
        assert_eq!(said, ["request 1: 1 calls, next Some(\"1000:sys1/x\")"]);
    }

    /// A message this build can't read (a vocoder it has no name for) is passed over and said
    /// once for its type; what comes after is still handled.
    #[test]
    fn a_message_that_cant_be_read_is_passed_over_and_said_once() {
        let dir = testing::temp_dir("sdk-unreadable");
        let line = |m: &HostMessage| serde_json::to_string(m).unwrap();
        let unreadable = r#"{"type":"voice","call_id":4,"frames":[{"codec":"codec3","bits":"00"}]}"#;
        let answer = HostMessage::SettingsSaved { request: 1, ok: true, message: String::new() };
        let input = [line(&HostMessage::Hello(testing::hello(&dir, json!({})))), unreadable.into(), unreadable.into(), "not json".into(), line(&answer)].join("\n");
        let (host, said) = testing::capture();
        assert_eq!(serve::<Namer>(std::io::Cursor::new(input), host), 0);
        let logs = said.output().logs();
        let warned: Vec<&str> = logs.iter().filter(|(l, _)| *l == Level::Warning).map(|(_, t)| t.as_str()).collect();
        assert_eq!(warned.len(), 2, "{warned:?}");
        assert!(warned[0].starts_with("a \"voice\" message from the recorder can't be read") && warned[1].starts_with("a \"\" message"), "{warned:?}");
        assert!(logs.iter().any(|(_, t)| t == "request 1: true "), "the next message is handled: {logs:?}");
    }

    /// Fills in a name it looked up, as it starts.
    struct Namer(Host);

    impl Plugin for Namer {
        type Config = NoConfig;
        type SystemConfig = NoConfig;
        fn manifest() -> Manifest {
            Manifest { id: "namer".into(), live_settings: true, ..Default::default() }
        }
        fn start(host: Host, _setup: Setup<NoConfig, NoConfig>) -> Result<Self, String> {
            host.save_settings(&json!({ "serverName": "LolWut" }));
            Ok(Namer(host))
        }
        fn settings_saved(&mut self, request: u64, ok: bool, message: String) {
            self.0.info(format!("request {request}: {ok} {message}"));
        }
    }

    /// A plugin saves some of its settings (`settings.save`, numbered), and the answer for that
    /// number reaches `Plugin::settings_saved`.
    #[test]
    fn a_plugin_saves_its_settings_and_hears_how_it_went() {
        let dir = testing::temp_dir("sdk-save");
        let answer = HostMessage::SettingsSaved { request: 1, ok: false, message: "no".into() };
        let out = testing::run::<Namer>([HostMessage::Hello(testing::hello(&dir, json!({}))), answer]);
        let sent = out.messages.iter().find(|m| matches!(m, PluginMessage::SettingsSave { .. })).cloned().expect("settings.save sent");
        assert_eq!(serde_json::to_string(&sent).unwrap(), r#"{"type":"settings.save","request":1,"settings":{"serverName":"LolWut"}}"#);
        let said: Vec<String> = out.logs().into_iter().map(|(_, t)| t).collect();
        assert_eq!(said, ["request 1: false no"]);
    }

    /// A plugin finds a radio a problem names by its id; an older recorder's hello, which has none,
    /// still reads (no radios).
    #[test]
    fn sources_by_id() {
        let dir = testing::temp_dir("sources");
        let now = setup::<Servers>(testing::hello(&dir, json!({}))).unwrap();
        assert_eq!(now.source(1).map(|s| (s.index, s.title.as_str())), Some((0, "Source 1")));
        assert!(now.source(2).is_none());
        let mut old = serde_json::to_value(testing::hello(&dir, json!({}))).unwrap();
        old.as_object_mut().unwrap().remove("sources");
        let old: Hello = serde_json::from_value(old).unwrap();
        assert!(setup::<Servers>(old).unwrap().sources.is_empty());
    }
}
