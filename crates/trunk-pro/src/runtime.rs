//! A running recorder: one thread per source (RTL-SDR, USRP, Airspy, SoapySDR or capture file) and an
//! engine thread that decodes, writes calls to disk in Trunk Recorder's layout
//! (`<captureDir>/<shortName>/<YYYY>/<M>/<D>/<tg>-<epoch>_<freq>.wav|json`, a folder per system) and
//! publishes what happens to the browser interface through the [`Hub`].

use trunk_core::dsp::iq16::I16Scale;
use crate::kept;
use trunk_app::config::{edit_names, NameLists, SystemNames};
use trunk_app::protocol::TalkgroupEdit;
use trunk_core::trunk::{edit_rows, edit_unit_names, replace_rows, NameRow, NotSaved, Origin, SourceId, SystemId, TalkgroupRow, UnitNameRow};
use trunk_app::saving::Kind;
use std::collections::VecDeque;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chrono::{Local, Offset, TimeZone};
use serde_json::Value;
use tokio::sync::broadcast;
use trunk_app::protocol::{body, Audience, Closing, DroppedCall, Frame, ToClient};
use trunk_app::saving::Saved;
use trunk_recorder_plugin::Topic;
use trunk_app::{Feeder, Output, Session};

use crate::db::Change;
use trunk_app::calls::{CallsPage, CallsQuery, StoredCall};
use crate::config::{Config, SampleFormat, Source, SourceKind, Takes};
use trunk_app::protocol::Phase;
use crate::plugins::{self, FileRules, PluginHost};
use crate::radio::{airspy, bladerf, hackrf, rtl, soapy, spyserver, stream, uhd};
use crate::sdr::{self, Block, Control, Gain, Inbox, SoapyGain, SourceMsg};
use trunk_app::gain::hackrf_stages;

/// A message's JSON as the connections are sent it: made once for all of them, and
/// compressed at most once, by the first that asked for that ([`Frame::DeflatedText`]).
pub struct Said {
    text: String,
    deflated: std::sync::OnceLock<Option<axum::body::Bytes>>,
}

impl Said {
    /// Its compressed frame, made now if no connection has wanted it yet; none: it's
    /// short enough to go as text.
    pub fn deflated(&self) -> Option<&axum::body::Bytes> {
        self.deflated.get_or_init(|| Frame::deflated(&self.text).map(Into::into)).as_ref()
    }

    /// Whether [`Said::deflated`] has nothing left to make.
    pub fn deflate_made(&self) -> bool {
        self.text.len() <= Frame::DEFLATE_OVER || self.deflated.get().is_some()
    }
}

impl From<String> for Said {
    fn from(text: String) -> Said {
        Said { text, deflated: Default::default() }
    }
}

impl std::fmt::Display for Said {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::ops::Deref for Said {
    type Target = str;
    fn deref(&self) -> &str {
        &self.text
    }
}

/// A message for the connected browsers, serialized once for all of them.
pub enum Out {
    /// For every connection.
    Text(Said),
    /// Only for connections with control access ([`Audience::Control`]).
    Control(Said),
    /// As it is, and as a listen-only connection sees it: the config, and the host's figures
    /// without where on the computer things are kept ([`crate::access::view`]).
    Split { full: Said, listen: Said },
    /// Only for browsers that subscribed to `topic` (see [`trunk_app::stats::Topics`]).
    Topic { topic: String, text: Said },
    /// Live audio (binary frame) for talkgroup `tg` of the system with id
    /// `system` (the frame carries the system's number this run);
    /// `opus`: the same as a type 3 frame for connections that asked for Opus (none: not made, they
    /// get `frame`; empty: no whole packet yet, they get nothing);
    /// `voice`: its vocoder frames as a `voice` message, sent just before it
    /// to connections listening with `voice` (none: no one is, or analog).
    Audio { system: SystemId, tg: u32, frame: Vec<u8>, opus: Option<Vec<u8>>, voice: Option<Said> },
    /// The recorder is going: every connection is closed, saying why ([`Ctx::leaving`]).
    Leave(Closing),
}

impl Out {
    /// `m`, as each kind of connection may hear it.
    pub fn of(m: &ToClient) -> Out {
        let json = |m: &ToClient| Said::from(m.to_json());
        match m {
            ToClient::Config { config, version } => {
                let listen = ToClient::Config { config: Box::new(crate::access::view::listen_config(config)), version: *version };
                Out::Split { full: json(m), listen: json(&listen) }
            }
            ToClient::Host(body) => {
                let listen = ToClient::Host(crate::access::view::listen_host(body));
                Out::Split { full: json(m), listen: json(&listen) }
            }
            ToClient::MonitorEvent(body) => match crate::access::view::listen_event(body) {
                Some(listen) => Out::Split { full: json(m), listen: json(&ToClient::MonitorEvent(listen)) },
                None => Out::Control(json(m)),
            },
            // (Each second: made twice only when there's something of theirs in it.)
            ToClient::Stats { t, values, problems } => match crate::access::view::listen_stats(problems) {
                Some(problems) => Out::Split { full: json(m), listen: json(&ToClient::Stats { t: *t, values: values.clone(), problems }) },
                None => Out::Text(json(m)),
            },
            _ if m.audience() == Audience::Control => Out::Control(json(m)),
            _ => Out::Text(json(m)),
        }
    }
}

pub type Hub = broadcast::Sender<Arc<Out>>;

/// Send `m` to the browsers that may have it. Every message to all of them
/// goes this way.
pub fn publish(hub: &Hub, m: ToClient) {
    let _ = hub.send(Arc::new(Out::of(&m)));
}

/// Send `m` to the browsers subscribed to `topic`, and only those (the way `Output::Topic` goes).
pub fn publish_on(hub: &Hub, topic: &Topic, m: ToClient) {
    let _ = hub.send(Arc::new(Out::Topic { topic: topic.name(), text: m.to_json().into() }));
}

#[derive(Clone, Debug, Default)]
pub struct PhaseInfo {
    pub phase: Phase,
    pub error: Option<String>,
    pub ended: bool,
    /// The config waits for the next Start ([`Ctx::restart_check`]).
    pub restart_needed: bool,
    /// The storage settings that wait for the app's next start ([`Ctx::restart_check`]).
    pub app_restart: Vec<trunk_app::config::StoreSetting>,
}

impl PhaseInfo {
    pub fn message(&self) -> ToClient {
        ToClient::State { phase: self.phase, error: self.error.clone(), ended: self.ended, restart_needed: self.restart_needed, app_restart: self.app_restart.clone() }
    }
}

/// Shared between the web server and the runtime.
pub struct Ctx {
    pub config_path: PathBuf,
    pub config: Mutex<Config>,
    /// The config's version: one more each time it changes ([`Ctx::config_changed`]).
    pub config_version: AtomicU64,
    /// Each system's talkgroups and radio names, as kept ([`kept::load_names`]).
    pub names: Mutex<NameLists>,
    pub hub: Hub,
    /// What the radios are doing ([`Lifecycle`]): changed only through its
    /// methods on `Ctx`, each holding the lock throughout, so two never
    /// interleave (two Starts at once would leave a recorder nothing stops).
    pub lifecycle: Mutex<Lifecycle>,
    /// The phase the browsers are told (the engine thread reports it as it goes).
    pub phase: Mutex<PhaseInfo>,
    /// The config the recording started with, and what its radios took
    /// since (a gain set live): what an edit is held against
    /// ([`Config::needs_restart`], [`Ctx::live_sources`]). None when idle.
    /// (Never held while another lock is taken.)
    pub run: Mutex<Option<Config>>,
    /// The calls concluded lately (newest first), as sent to the browser:
    /// the live list (`history`, `callFiles`), kept whether or not the call
    /// store is open. The store keeps the record; queries merge the two.
    pub recent: Mutex<VecDeque<StoredCall>>,
    /// This run's calls lost lately (newest first), as sent: the greeting's `history.dropped`.
    pub dropped: Mutex<VecDeque<DroppedCall>>,
    /// The call store: every finished call, indexed (off when it can't be opened).
    pub db: crate::db::Db,
    /// The storage settings the store and the dashboard's history opened with, when the
    /// app started: what they go by until the next ([`trunk_app::config::StorageSettings::waits_for_app_start`]).
    pub opened_storage: trunk_app::config::StorageSettings,
    /// Signalled by a browser's `quit`, and by an update once the new version is in place.
    pub quit: tokio::sync::Notify,
    /// The recorder is on its way out, and what its connections are told ([`Closing::Quit`], or
    /// [`Closing::Update`]): one made from now on is closed with it, not greeted.
    pub leaving: std::sync::OnceLock<Closing>,
    /// The recorder's update of itself ([`crate::update`]).
    pub updater: crate::update::Updater,
    /// The interfaces the config serves changed: the server serves them so ([`crate::interfaces::serve::reconcile`]).
    pub interfaces_due: tokio::sync::Notify,
    /// The survey's latest snapshot, for browsers that connect meanwhile.
    pub survey_last: Mutex<Option<ToClient>>,
    pub plugins: plugins::manage::Plugins,
    /// The address every interface listens on (`--bind`, else `server.bind`).
    pub bind: std::net::IpAddr,
    /// `bind` came from `--bind` on the command line: `server.bind` isn't used while it's given.
    pub bind_flag: bool,
    /// The names Setup → Access's routes reach it by, as last looked ([`crate::reach::Found::names`]):
    /// the Host check answers to them.
    pub reach_names: Mutex<Vec<String>>,
    /// The interfaces besides the built-in one, and their listeners.
    pub interfaces: crate::interfaces::Interfaces,
    /// The radio registry, the event monitor, the heard codes and the signals found: outlive recordings.
    pub shared: Arc<trunk_app::stats::Shared>,
    /// The dashboard's minute history (a week), and where new minutes go.
    pub series: Arc<Mutex<trunk_app::stats::History>>,
    pub store: crate::statstore::Store,
    /// How many connected browsers watch each topic (the recording is told as it changes).
    pub topics: Mutex<std::collections::BTreeMap<String, usize>>,
    /// Live audio as Opus: how many connections want it, and the encoders it takes for them ([`crate::opus_live`]).
    pub opus: crate::opus_live::Opus,
    /// The recording's engine thread, while there is one: everything it's told comes this way ([`Ctx::tell_engine`]).
    pub engine: Mutex<Option<mpsc::Sender<EngineCmd>>>,
    /// The latest `host` message (the computer and plugins), for browsers that connect.
    pub host_last: Mutex<Option<ToClient>>,
    /// The problems as last judged, the dashboard's and `GET /api/v1/problems`'s.
    pub problems: Mutex<Judged>,
    /// The calls on the air, as the recording's last `status` had them (0 while it isn't recording).
    pub calls_now: AtomicUsize,
    /// The latest `reach` message (control access only), for browsers that connect.
    pub reach_last: Mutex<Option<ToClient>>,
    /// The RAM spool (`recording.ramSpool`), as last opened.
    pub spool: Mutex<Option<Arc<crate::spool::Spool>>>,
    /// The folders calls are written to, and how writing to them goes ([`crate::folder`]).
    pub folders: crate::folder::Folders,
    /// The signal taps' streams being saved to files.
    pub taps: crate::taps::TapFiles,
    /// The computer's clock, watched (#61): what calls' `clock_off` and the dashboard go by.
    pub clock: Arc<crate::clock::Clock>,
    /// Key containers unlocked from the interface ([`crate::unlock`]).
    pub unlocked: crate::unlock::Unlocked,
    /// Recordings of what the radios receive ([`crate::iq_capture`]).
    pub iq: crate::iq_capture::Captures,
    /// What browsers' sign-in cookies are signed with ([`crate::access::Sessions`]).
    pub sessions: crate::access::Sessions,
    /// Passkey sign-ins and adds started and not yet finished ([`crate::access::passkey`]).
    pub passkeys: crate::access::passkey::Ceremonies,
    /// The keys Cloudflare Access's tokens are checked with, as last fetched ([`crate::access::cloudflare`]).
    pub cloudflare: crate::access::cloudflare::Keys,
    /// HTTPS, when it's served (`server.tls` as the app started): every port's.
    pub tls: std::sync::OnceLock<crate::tls::Tls>,
    /// The built-in interface, announced on the local network while others can connect ([`Ctx::announce`]).
    pub advertiser: crate::advertise::Advertiser,
    /// A radio's gain being tuned ([`crate::tune`]), and its last report (for browsers that connect).
    pub tune: crate::tune::Slot,
    /// What plugins make of calls, on its way to the call each is of ([`crate::products`]).
    pub products: crate::products::Products,
    /// What's been taken from RadioReference, and what keeps failing ([`crate::radioreference`]).
    pub radioreference: crate::radioreference::Updates,
    /// The lists of radios asked for as the config's radios on the network change ([`crate::server::apply_config`]).
    pub radios_asked: crate::newest::Newest,
    /// TETRA's speech codec tables: where they're looked for, and what's found there (Setup's and the engine's alike).
    pub tetra_codec: trunk_app::tetra_codec::TetraCodec,
}

/// Something for the running session to do: the one way into the engine
/// thread, which waits on it ([`Ctx::engine`]).
/// The problems as last judged ([`trunk_app::problems`]): the recording's, as its last `stats` had
/// them (none while it isn't recording), and the computer's, the store's and the plugins', as the
/// last `host` had them.
#[derive(Default)]
pub struct Judged {
    pub session: Vec<trunk_app::problems::Problem>,
    pub host: Vec<trunk_app::problems::Problem>,
}

impl Judged {
    /// Every one: the recording's, then the computer's.
    pub fn all(&self) -> Vec<trunk_app::problems::Problem> {
        self.session.iter().chain(&self.host).cloned().collect()
    }
}

pub enum EngineCmd {
    /// A source's error or end, by way of its decoding thread.
    Source(SourceMsg),
    /// What the connected browsers watch changed.
    Topics(trunk_app::stats::Topics),
    /// A system's talkgroups changed (loaded, pasted, edited in Setup).
    Talkgroups { system: SystemId, rows: Vec<TalkgroupRow> },
    /// One talkgroup of a system's file changed (an Ignore flag set from the dashboard).
    Talkgroup { system: SystemId, number: u32, row: Option<trunk_core::trunk::TalkgroupRow> },
    /// A system's own names for its radios changed (loaded, or one named on its page).
    UnitNames { system: SystemId, rows: Vec<UnitNameRow> },
    /// A system's keys changed (a key container unlocked or locked): calls in progress take them too.
    Keys { system: SystemId, ring: Option<Arc<trunk_core::p25::crypt::Keyring>> },
    /// A system's config changed: what sharing uses of it, its switch, directory link and licenses ([`trunk_app::share::sync`]).
    ShareSystem(trunk_app::config::System),
    /// The user asked for a system's share that failed to be tried again now.
    ShareNow(SystemId),
    /// How a system's share went.
    Shared { short_name: String, result: Result<Option<trunk_app::share::Linked>, String> },
    /// A call the engine saved wasn't kept after all (its files couldn't be written; a data-only
    /// one nothing was decoded from): lost as any call is ([`Session::lost_by_platform`]).
    Lost(Box<trunk_app::session::LostCall>),
    /// A call's audio (`bytes`, as a WAV) is on disk, filed at `path` (its record's `call_num`): counted as saved ([`Session::saved`]).
    Saved { call: Box<trunk_core::trunk::Call>, call_num: u64, path: String, bytes: u64 },
    /// Forget system `system`'s (none: every system's) talker aliases and
    /// radio registry, as `units` and `registry` say (deleted in Setup →
    /// Data): here, so nothing the session holds of them is saved after.
    /// Answered with the radios and talkgroups the registry forgot.
    Forget { system: Option<SystemId>, units: bool, registry: bool, done: mpsc::Sender<(usize, usize)> },
    /// What a capture of the radios keeps of the session.
    IqLive { done: mpsc::Sender<crate::iq_capture::Live> },
    /// The voice channels' tapes that have finished.
    IqTapes { done: mpsc::Sender<Vec<trunk_core::trunk::tape::VoiceTape>> },
    /// Tape channels from now on, or stop.
    IqKeepTapes { on: bool },
    /// The control channels' latest tapes, and what a capture keeps of the session.
    IqControl { done: mpsc::Sender<(Vec<trunk_core::trunk::tape::ControlTape>, crate::iq_capture::Live)> },
    /// The sites running, each with the source its control channel is on (the gain tuner's systems),
    /// and source `source`'s series key, once its radio is known (what the tuner reads its radio's figures by).
    Sites { source: usize, done: mpsc::Sender<(Vec<trunk_core::trunk::SiteStatus>, Option<String>)> },
    /// The radio the gain tuner found no better gain for ([`trunk_app::tune::TuneReport::vouches`]).
    GainTuned(Option<SourceId>),
    /// A system switched off (`on` false) or on again while the rest goes on ([`Session::set_system_enabled`]).
    SystemEnabled { system: SystemId, on: bool, done: mpsc::Sender<Result<(), String>> },
}

impl Ctx {
    /// "https" while HTTPS is served, else "http": the URLs of its ports.
    pub fn scheme(&self) -> &'static str {
        if self.tls.get().is_some() { "https" } else { "http" }
    }

    /// What the connected browsers watch.
    pub fn topics(&self) -> trunk_app::stats::Topics {
        trunk_app::stats::Topics::new(self.topics.lock().unwrap().keys().cloned())
    }

    /// A browser now watches `add` and no longer `remove`.
    pub fn retopic(&self, add: &[String], remove: &[String]) {
        let mut t = self.topics.lock().unwrap();
        for r in remove {
            if let Some(n) = t.get_mut(r) {
                *n -= 1;
                if *n == 0 {
                    t.remove(r);
                }
            }
        }
        for a in add {
            *t.entry(a.clone()).or_default() += 1;
        }
        // (The snapshot is taken under the lock: the engine hears the changes in their order.)
        let topics = trunk_app::stats::Topics::new(t.keys().cloned());
        crate::logging::log_watched(t.contains_key("log"));
        drop(t);
        self.tell_engine(EngineCmd::Topics(topics));
    }

    /// Tell the recording's engine thread, if there is one.
    pub fn tell_engine(&self, c: EngineCmd) {
        if let Some(tx) = &*self.engine.lock().unwrap() {
            let _ = tx.send(c);
        }
    }

    /// Hand an event to the monitor, and to the browsers when it's one for the feed.
    pub fn event(&self, e: trunk_app::stats::MonitorEvent) {
        let t = crate::clock::unix_s();
        if let Some(v) = self.shared.emit(t, e) {
            publish(&self.hub, ToClient::MonitorEvent(body(v)));
        }
    }

    /// Announce the built-in interface on the local network as the config says now, or withdraw
    /// it ([`crate::advertise`]). Blocks up to a second: not from async code.
    pub fn announce(&self) {
        let server = self.config.lock().unwrap().server.clone();
        self.advertiser.sync(&server, std::net::SocketAddr::new(self.bind, self.interfaces.builtin_port()), self.tls.get().is_some());
    }

    /// The config is now `c` (call with its lock held, so versions follow
    /// the changes in order): a new version, told to every browser. Returns it.
    pub fn config_changed(&self, c: &Config) -> u64 {
        self.db.set_systems(c);
        let names = self.names.lock().unwrap().clone();
        self.shared.set_config(c, &names);
        let version = self.config_version.fetch_add(1, Ordering::SeqCst) + 1;
        publish(&self.hub, ToClient::Config { config: Box::new(c.clone()), version });
        self.restart_check(c);
        version
    }

    /// Whether the config as it is now (`now`) waits for the next Start, and which of its
    /// storage settings for the app's next start: told the browsers, with the phase, when
    /// that changes.
    pub fn restart_check(&self, now: &Config) {
        let need = self.run.lock().unwrap().as_ref().is_some_and(|run| now.needs_restart(run));
        let app = now.storage.waits_for_app_start(&self.opened_storage);
        let mut p = self.phase.lock().unwrap();
        if p.restart_needed != need || p.app_restart != app {
            (p.restart_needed, p.app_restart) = (need, app);
            publish(&self.hub, p.message());
        }
    }

    pub fn set_phase(&self, phase: Phase, error: Option<String>, ended: bool) {
        // A gain being tuned stops with the recording (the radio is closed: nothing to put back), and its problems go.
        if phase != Phase::Running {
            self.tune.recording_ended();
            self.problems.lock().unwrap().session.clear();
            self.calls_now.store(0, Ordering::Relaxed);
        }
        if phase == Phase::Idle {
            *self.run.lock().unwrap() = None;
        }
        let mut p = self.phase.lock().unwrap();
        // (Starting: the config is the run's.)
        let restart_needed = p.restart_needed && !matches!(phase, Phase::Idle | Phase::Starting);
        *p = PhaseInfo { phase, error, ended, restart_needed, app_restart: std::mem::take(&mut p.app_restart) };
        publish(&self.hub, p.message());
    }

    /// Start recording with the config, in place of whatever the radios were
    /// doing (nothing once quitting). The engine thread reports the phase.
    /// A survey goes on only on a spare radio the new config doesn't use.
    pub fn begin_recording(self: &Arc<Self>) -> Result<(), String> {
        let mut l = self.lifecycle.lock().unwrap();
        if l.quitting {
            return Ok(());
        }
        l.free()?;
        if let Some(r) = l.recording.take() {
            r.stop();
        }
        // (Taken once the run before has stopped: an edit made meanwhile is the one run.)
        let cfg = self.config.lock().unwrap().clone();
        if l.survey.as_ref().is_some_and(|s| s.uses_any(&cfg.sources)) {
            self.end_survey(&mut l);
        }
        self.set_phase(Phase::Starting, None, false);
        // (A run's lost calls are its own.)
        self.dropped.lock().unwrap().clear();
        match start(self.clone(), cfg) {
            Ok(r) => {
                l.recording = Some(r);
                crate::db::backfill::start(self.clone());
                Ok(())
            }
            Err(e) => {
                self.set_phase(Phase::Idle, Some(e.clone()), false);
                Err(e)
            }
        }
    }

    /// The run whose stop flag is `run` stopped by a panic ([`Session::broken`]): started again,
    /// the calls in progress lost at most, unless that happened [`CRASHES`] times in
    /// [`CRASH_WINDOW`] (then it stays stopped, saying why: a panic each time is no recording
    /// either). Not if it was stopped meanwhile, or another run started.
    fn crashed(self: &Arc<Self>, run: Arc<AtomicBool>, why: String) {
        let ctx = self.clone();
        // (On a thread of its own: starting again stops the run, which joins the thread that crashed.)
        let again = move || {
            let again = {
                let mut l = ctx.lifecycle.lock().unwrap();
                if l.quitting || !l.recording.as_ref().is_some_and(|r| Arc::ptr_eq(&r.stop, &run)) {
                    return;
                }
                let now = Instant::now();
                l.crashes.retain(|&t| now.duration_since(t) < CRASH_WINDOW);
                l.crashes.push(now);
                l.crashes.len() <= CRASHES
            };
            if !again {
                let mins = CRASH_WINDOW.as_secs() / 60;
                log::error!("Recording stopped by a panic again, started again {CRASHES} times in {mins} minutes already: not started again");
                ctx.set_phase(Phase::Idle, Some(format!("Stopped by a panic again (started again {CRASHES} times in {mins} minutes): {why}")), false);
                return;
            }
            log::warn!("Recording started again after a panic");
            if let Err(e) = ctx.begin_recording() {
                log::error!("Recording couldn't start again after a panic: {e}");
            }
        };
        if let Err(e) = std::thread::Builder::new().name("restart".into()).spawn(again) {
            log::error!("Recording couldn't start again after a panic: {e}");
        }
    }

    /// Start a survey, in place of one running: on a source once the radios
    /// are free ([`Ctx::free_radios`]), on a spare radio (one no source
    /// names) beside the recording.
    pub fn begin_survey(self: &Arc<Self>, cfg: Config, mut req: trunk_app::survey::Request) -> Result<(), String> {
        let mut l = self.lifecycle.lock().unwrap();
        if l.quitting {
            return Ok(());
        }
        l.free()?;
        self.end_survey(&mut l);
        match &req.radio {
            Some(r) => {
                if let Some(i) = cfg.sources.iter().position(|s| s.may_be(r)) {
                    return Err(format!("{} is {} of the recorder: scan with that source, or pick a radio no source uses.", r.label(), cfg.sources[i].title(i)));
                }
            }
            None => self.free_radios(&mut l, "the scan")?,
        }
        // Half the computer's cores (the recorder needs the rest), 1–8.
        req.threads = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 8);
        l.survey = Some(crate::survey::start(self.clone(), cfg, req)?);
        Ok(())
    }

    /// `f` with the radios to itself (profiling a source): nothing starts
    /// meanwhile. None once quitting; Err while recording.
    pub fn with_radios<T>(&self, what: &str, f: impl FnOnce() -> T) -> Option<Result<T, String>> {
        let mut l = self.lifecycle.lock().unwrap();
        if l.quitting {
            return None;
        }
        Some(l.free().and_then(|()| self.free_radios(&mut l, what)).map(|()| {
            self.end_survey(&mut l);
            f()
        }))
    }

    /// The sources free for `what`: a survey on one ends, a recording whose
    /// capture files ended too, but one still recording isn't stopped for it.
    fn free_radios(&self, l: &mut Lifecycle, what: &str) -> Result<(), String> {
        if l.recording.as_ref().is_some_and(|r| !r.finished()) {
            return Err(format!("Stop recording first — {what} needs the radio to itself (or scan with a spare radio)."));
        }
        if let Some(r) = l.recording.take() {
            r.stop();
        }
        if l.survey.as_ref().is_some_and(|s| !s.spare()) {
            self.end_survey(l);
        }
        Ok(())
    }

    /// For an update to put the new version in place ([`crate::update`]): the recording stopped, its calls saved,
    /// a survey ended, and nothing starts until [`Ctx::update_over`].
    pub fn stop_for_update(&self) {
        let mut l = self.lifecycle.lock().unwrap();
        l.updating = true;
        if let Some(r) = l.recording.take() {
            r.stop();
        }
        self.end_survey(&mut l);
    }

    /// The update came to nothing: things may start again, and what was recording does (`resume`).
    pub fn update_over(self: &Arc<Self>, resume: bool) {
        self.lifecycle.lock().unwrap().updating = false;
        if resume {
            if let Err(e) = self.begin_recording() {
                log::error!("Not started again: {e}");
            }
        }
    }

    /// Whether it's recording (not a run whose capture files have ended).
    pub fn recording(&self) -> bool {
        self.lifecycle.lock().unwrap().recording.as_ref().is_some_and(|r| !r.finished())
    }

    /// Stop recording, if it is (a survey on a spare radio goes on).
    pub fn stop_recording(&self) {
        if let Some(r) = self.lifecycle.lock().unwrap().recording.take() {
            r.stop();
        }
    }

    /// Stop (`on` false) or start again system `id` while recording goes on, the other systems
    /// recording on: its calls end and are saved and its channels close; started, its sites hunt
    /// as at Start. Its radios stay open. Ok(false): not recording, so nothing to do now (Start
    /// takes the config). Err: it isn't part of this recording (off at Start, or new: the next
    /// Start has it), or it couldn't start.
    pub fn set_system_enabled(&self, id: SystemId, on: bool) -> Result<bool, String> {
        if !self.lifecycle.lock().unwrap().recording.as_ref().is_some_and(|r| !r.finished()) {
            return Ok(false);
        }
        let (done, answer) = mpsc::channel();
        let told = self.engine.lock().unwrap().as_ref().is_some_and(|tx| tx.send(EngineCmd::SystemEnabled { system: id, on, done }).is_ok());
        if !told {
            return Ok(false);
        }
        answer.recv_timeout(Duration::from_secs(10)).map_err(|_| "the recording didn't answer".to_string())??;
        Ok(true)
    }

    /// Systems switched on or off (`enabled`) from `old` to `now` while recording: each that's
    /// part of the recording stops or starts at once ([`Ctx::set_system_enabled`]), and the run
    /// then has it so (no restart waits for it). One turned on that isn't part of it (off at
    /// Start) waits for the next Start, and the restart banner says so.
    pub fn live_systems(&self, old: &Config, now: &Config) {
        let flips: Vec<(SystemId, String, bool)> = now
            .system_ids()
            .filter_map(|(id, name)| Some((id, name, now.system_enabled(id)?)))
            .filter(|&(id, _, on)| old.system_enabled(id) == Some(!on))
            .map(|(id, name, on)| (id, name.to_string(), on))
            .collect();
        // (Nothing switched: no lock taken. The engine thread edits the config too, a call sign heard.)
        for (id, name, on) in flips {
            match self.set_system_enabled(id, on) {
                Ok(true) => {
                    log::info!("{name}: {} while recording goes on", if on { "recording again" } else { "not recording" });
                    // (The one field of a system the run takes live, and only when the engine did: see [`Config::live_parts`].)
                    if let Some(sw) = self.run.lock().unwrap().as_mut().and_then(|run| run.system_enabled_mut(id)) {
                        *sw = on;
                    }
                }
                Ok(false) => {}
                Err(e) => log::info!("{name}: {e}"),
            }
        }
    }

    /// The `setSystemEnabled` command: system `id`'s switch (`enabled`, Setup's **Record**) set
    /// to `on` and saved, as a config edit ([`edit_config`]); while recording it acts at once
    /// ([`Ctx::live_systems`]). Err: no such system. Blocks (a config edit): not from async code.
    pub fn switch_system(&self, id: SystemId, on: bool) -> Result<(), String> {
        let mut found = false;
        crate::server::edit_config(self, |c| {
            if let Some(sw) = c.system_enabled_mut(id) {
                (*sw, found) = (on, true);
            }
        })?;
        if found { Ok(()) } else { Err(format!("no system has id {}", id.0)) }
    }

    /// End a running survey (frees its radio) and tell the browsers.
    pub fn stop_survey(&self) {
        self.end_survey(&mut self.lifecycle.lock().unwrap());
    }

    /// Something for the running survey (a frequency to monitor, a rescan).
    pub fn survey_send(&self, c: crate::survey::UserCmd) {
        if let Some(r) = &self.lifecycle.lock().unwrap().survey {
            r.send(c);
        }
    }

    /// Stop everything, for good: nothing starts once quitting.
    pub fn quit(&self) {
        let mut l = self.lifecycle.lock().unwrap();
        if let Some(r) = l.recording.take() {
            r.stop();
        }
        self.end_survey(&mut l);
        l.quitting = true;
    }

    /// The survey stops, if one is running (the lock held).
    fn end_survey(&self, l: &mut Lifecycle) {
        if let Some(r) = l.survey.take() {
            r.stop();
            *self.survey_last.lock().unwrap() = None;
            publish(&self.hub, crate::survey::idle());
        }
    }
}

/// What the radios are doing: recording, a survey, or both (the survey on a
/// spare radio no source uses).
#[derive(Default)]
pub struct Lifecycle {
    pub recording: Option<Runner>,
    pub survey: Option<crate::survey::SurveyRunner>,
    /// The recorder is exiting: nothing starts any more.
    quitting: bool,
    /// An update is putting the new version in place: nothing starts meanwhile ([`Ctx::stop_for_update`]).
    updating: bool,
    /// When recording last stopped by a panic and was started again ([`Ctx::crashed`]).
    crashes: Vec<Instant>,
}

impl Lifecycle {
    /// Whether something may start: Err while an update is under way.
    fn free(&self) -> Result<(), String> {
        if self.updating { Err("The recorder is being updated: it starts again in a moment.".into()) } else { Ok(()) }
    }
}

pub struct Runner {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    /// Each source's live controls (a gain changed in Setup goes through them).
    controls: Vec<Arc<Control>>,
}

/// The gain to set on a source running with `old` now that it is `new`:
/// when the gain is all that changed and the radio takes it while running.
/// The gain in dB always; AGC on or off only on an RTL-SDR, an Airspy or a
/// HydraSDR (an RTL-SDR on USB or behind `rtl_tcp`; the others take that at the next start).
pub fn live_gain(old: &Source, new: &Source) -> Option<Gain> {
    // `old` with `new`'s gain, where the radio takes it live: equal to `new` when only the gain differs (a name aside).
    let (mut o, new) = (old.radio(), &new.radio());
    match (&mut o.kind, &new.kind) {
        (SourceKind::Rtlsdr { gain_db, agc, .. }, SourceKind::Rtlsdr { gain_db: g, agc: a, .. }) => (*gain_db, *agc) = (*g, *a),
        (SourceKind::Airspy { gains, .. }, SourceKind::Airspy { gains: g, .. }) | (SourceKind::Hydrasdr { gains, .. }, SourceKind::Hydrasdr { gains: g, .. }) => *gains = *g,
        (SourceKind::Usrp { gain_db, agc: false, .. }, SourceKind::Usrp { gain_db: g, agc: false, .. })
        | (SourceKind::Bladerf { gain_db, agc: false, .. }, SourceKind::Bladerf { gain_db: g, agc: false, .. }) => *gain_db = *g,
        (SourceKind::Spyserver { gain, .. }, SourceKind::Spyserver { gain: g, .. }) => *gain = *g,
        (SourceKind::Hackrf { lna_db, vga_db, amp, .. }, SourceKind::Hackrf { lna_db: l, vga_db: v, amp: a, .. }) => (*lna_db, *vga_db, *amp) = (*l, *v, *a),
        // Without an overall gain, what the new gain doesn't set can't be put back: an element dropped, or the
        // overall gain itself, waits for the start.
        (SourceKind::Soapy { gain_db, gains, agc: false, .. }, SourceKind::Soapy { gain_db: g, gains: gs, agc: false, .. }) => {
            if g.is_none() && (gain_db.is_some() || gains.keys().any(|k| !gs.contains_key(k))) {
                return None;
            }
            (*gain_db, *gains) = (*g, gs.clone());
        }
        _ => return None,
    }
    if o != *new {
        return None;
    }
    match &new.kind {
        // Its whole gain, overall and elements by name (the gain tuner's trials, and the setting it had after them).
        SourceKind::Soapy { gain_db, gains, .. } => SoapyGain::new(*gain_db, gains).map(Gain::Soapy),
        _ => new.gain(),
    }
}

impl Ctx {
    /// Setup's sources went from `old` to `now` while recording: each this
    /// edit changed, by its place in `now`, with the gain its radio took at
    /// once or None when the change waits for the next Start. A source is
    /// matched to the run's by its id ([`Config::source_at`]), wherever
    /// either list has it, and is held against what it runs with: a gain it
    /// can take live ([`live_gain`]) is set, and the run then has it.
    pub fn live_sources(&self, old: &Config, now: &Config) -> Vec<(usize, Option<Gain>)> {
        // (No radio changed: nothing to take, and no lock taken. The engine thread edits the config
        // too, a call sign heard, and Stop waits for it with the lifecycle held.)
        let unchanged = |s: &Source| old.source_at(s.id).is_some_and(|j| old.sources[j].radio() == s.radio());
        if now.sources.iter().all(unchanged) {
            return vec![];
        }
        let l = self.lifecycle.lock().unwrap();
        let Some(r) = l.recording.as_ref().filter(|r| !r.finished()) else { return vec![] };
        let mut run = self.run.lock().unwrap();
        let Some(run) = run.as_mut() else { return vec![] };
        let mut out = Vec::new();
        for (i, s) in now.sources.iter().enumerate() {
            if unchanged(s) {
                continue;
            }
            let Some(k) = run.source_at(s.id) else {
                out.push((i, None));
                continue;
            };
            // (The run has it already: a gain the tuner kept.)
            if run.sources[k].radio() == s.radio() {
                continue;
            }
            let gain = live_gain(&run.sources[k], s).zip(r.controls.get(k)).map(|(g, c)| {
                *c.gain.lock().unwrap() = Some(g);
                run.sources[k] = s.clone();
                g
            });
            out.push((i, gain));
        }
        out
    }
}

impl Ctx {
    /// Put `src` (the run's source `k`, its gain changed) on the air as a
    /// trial: the radio takes it now, and nothing is saved or told — the run
    /// still has what it had ([`Ctx::run`]), which is what it goes back to.
    pub fn trial_gain(&self, k: usize, src: &Source) -> Result<Gain, String> {
        let l = self.lifecycle.lock().unwrap();
        let Some(r) = l.recording.as_ref().filter(|r| !r.finished()) else { return Err("recording stopped".into()) };
        let run = self.run.lock().unwrap();
        let now = run.as_ref().and_then(|c| c.sources.get(k)).ok_or("the radio isn't recording")?;
        let gain = live_gain(now, src).ok_or("this radio takes that gain only at the next start")?;
        *r.controls.get(k).ok_or("the radio isn't recording")?.gain.lock().unwrap() = Some(gain);
        Ok(gain)
    }

    /// Release the run's source numbered `id` (`on`) or resume it, while recording: a radio closed so it can
    /// be swapped or looked at while the others record on, then opened again as it was
    /// ([`Control::hold`]). Not saved: Stop, or the next Start, takes it back.
    pub fn release_radio(&self, id: SourceId, on: bool) -> Result<(), String> {
        let l = self.lifecycle.lock().unwrap();
        let Some(r) = l.recording.as_ref().filter(|r| !r.finished()) else { return Err("not recording".into()) };
        let run = self.run.lock().unwrap();
        let k = run.as_ref().and_then(|c| c.source_at(id)).ok_or("the radio isn't recording")?;
        let src = &run.as_ref().ok_or("the radio isn't recording")?.sources[k];
        if !src.kind.info().radio {
            return Err(format!("{}: only a radio can be released", src.title(k)));
        }
        r.controls.get(k).ok_or("the radio isn't recording")?.hold(on);
        if on {
            self.tune.released(src.id);
        }
        Ok(())
    }

    /// Whether the run's source `k` is released ([`Ctx::release_radio`]).
    pub fn radio_released(&self, k: usize) -> bool {
        self.lifecycle.lock().unwrap().recording.as_ref().and_then(|r| r.controls.get(k)).is_some_and(|c| c.held())
    }
}

impl Runner {
    /// The engine has stopped by itself (every capture file ended).
    pub fn finished(&self) -> bool {
        self.threads.last().is_some_and(|t| t.is_finished())
    }

    pub fn stop(self) {
        self.stop.store(true, Ordering::Relaxed);
        for t in self.threads {
            let _ = t.join();
        }
    }
}

/// Start recording with `cfg`. The engine thread reports the phase.
/// A run's session, before it starts: on the platform's registry and monitor ([`Ctx::shared`]),
/// which outlive the run, so its calls are numbered on from the last run's (#406); told the keys it
/// decrypts with, the codec tables, and what earlier runs kept (units, heard codes, sharing, gains).
fn run_session(ctx: &Arc<Ctx>, cfg: &Config, keys: Vec<trunk_app::config::LoadedKeys>, epoch_ms: f64) -> Result<Session, String> {
    let names = ctx.names.lock().unwrap().clone();
    let mut session = Session::on(ctx.shared.clone(), cfg.clone(), &names, epoch_ms, &|name| kept::read(&ctx.db, Kind::Bandplan, name), local_offset)?;
    // (A gain the tuner found none better than, the radio unchanged since: small samples aren't a low gain.)
    session.gain_tuned(ctx.tune.vouched());
    if cfg.systems.iter().any(|s| s.share) {
        session.set_recorder(&crate::directory::recorder_id());
    }
    // (Testing sharing on a short capture: share after this many seconds of decoding, not 5 minutes.)
    if let Some(s) = std::env::var("TRUNK_PRO_SHARE_AFTER_S").ok().and_then(|v| v.parse::<f64>().ok()) {
        session.share_after(s * 1000.0);
    }
    for k in keys {
        for s in &k.skipped {
            log::warn!("Key source {}: key left out: {s}", k.name);
        }
        let Some(ring) = k.ring else {
            log::warn!("Key source {} is locked: unlock it in Setup → Recording to decrypt {}", k.name, k.systems.join(", "));
            continue;
        };
        for w in ring.warnings() {
            log::warn!("Key source {}: {w}", k.name);
        }
        let n = ring.keys().len();
        log::info!("Key source {}: {n} encryption key{} loaded, for {}", k.name, if n == 1 { "" } else { "s" }, k.systems.join(", "));
        for id in k.systems.iter().filter_map(|s| cfg.id_of(s)) {
            session.set_keys(id, Some(ring.clone()));
        }
    }
    // TETRA's speech codec: its tables (its owner's copy: none come with the app), as looked for
    // now and again while it runs ([`crate::monitor`]): calls are recorded once they're found, and
    // till then each TETRA system has a problem saying so (`noCodec`).
    if cfg.active_systems().any(|s| s.is_tetra()) {
        ctx.tetra_codec.look();
    }
    session.share_codecs(ctx.tetra_codec.tables());
    session.load_units(&|id| kept::read_units(&ctx.db, id));
    session.load_sharing(&kept::read(&ctx.db, Kind::Sharing, "").unwrap_or_default());
    session.load_tune(&kept::read(&ctx.db, Kind::Tune, "").unwrap_or_default());
    Ok(session)
}

pub fn start(ctx: Arc<Ctx>, mut cfg: Config) -> Result<Runner, String> {
    // Linked channel files are read afresh, so a spreadsheet's edits apply.
    if cfg.conventional.iter().any(|v| !v.channel_file.is_empty()) {
        let errors: Vec<String> = (0..cfg.conventional.len()).filter_map(|k| cfg.load_channel_file(k, &ctx.config_path).err()).collect();
        let mut shared = ctx.config.lock().unwrap();
        for (mine, read) in shared.conventional.iter_mut().zip(&cfg.conventional) {
            if !read.channel_file.is_empty() && mine.channel_file == read.channel_file {
                mine.channels = read.channels.clone();
                mine.channel_file_status = read.channel_file_status.clone();
            }
        }
        ctx.config_changed(&shared);
        if let Some(e) = errors.into_iter().next() {
            return Err(e);
        }
    }
    if let Some(p) = cfg.problem() {
        return Err(p);
    }
    // What edits from here are held against ([`Ctx::restart_check`], [`Ctx::live_sources`]): the config
    // as it is, even with something left out of the run (Session::new, #216).
    *ctx.run.lock().unwrap() = Some(cfg.clone());
    // Encryption keys: a file that can't be read, or a bad key in it, stops the start.
    let keys = cfg.load_keys(&ctx.config_path, &|name| crate::unlock::held(&ctx, &cfg, name))?;
    warn_readable_keys(&ctx, &cfg);
    open_spool(&ctx, &cfg);
    // The wall clock now, and a monotonic clock from now: the session's
    // `now_ms` is the one plus the other (wall time that never jumps).
    let epoch_ms = crate::clock::unix_ms() as f64;
    let epoch_at = Instant::now();
    let session = run_session(&ctx, &cfg, keys, epoch_ms)?;
    ctx.plugins.start(&cfg, plugin_calls(&ctx), plugin_saves(&ctx), plugin_products(&ctx));
    let stop = Arc::new(AtomicBool::new(false));
    // Each source's samples queue for its own decoding thread ([`feed_source`]).
    let mut queues = Vec::new();
    let centers = cfg.resolved_centers();
    let controls: Vec<Arc<Control>> = cfg.sources.iter().map(|_| Arc::default()).collect();
    let mut threads = Vec::new();
    // A thread that can't be made: what was started is stopped again.
    let undo = |threads: Vec<JoinHandle<()>>, e: std::io::Error| {
        stop.store(true, Ordering::Relaxed);
        for t in threads {
            let _ = t.join();
        }
        ctx.plugins.stop(Duration::from_secs(2));
        e.to_string()
    };
    for (i, (src, center)) in cfg.sources.iter().zip(&centers).enumerate() {
        let (tx, rx) = mpsc::sync_channel::<SourceMsg>(QUEUE_BLOCKS);
        queues.push(rx);
        let (stop, center) = (stop.clone(), *center);
        let spawned = spawn_source(&src, cfg.takes(Some(i), src), i, center, tx, stop, Some(controls[i].clone()), &format!("source-{i}"));
        match spawned {
            Ok(t) => threads.push(t),
            Err(e) => return Err(undo(threads, e)),
        }
    }
    let (ctx2, stop2) = (ctx.clone(), stop.clone());
    // The engine's commands: open before its thread is, so none sent meanwhile is lost.
    let ctl = mpsc::channel::<EngineCmd>();
    *ctx.engine.lock().unwrap() = Some(ctl.0.clone());
    let spawned = std::thread::Builder::new().name("engine".into()).spawn(move || engine_thread(ctx2, cfg, session, queues, stop2, (epoch_ms, epoch_at), ctl));
    match spawned {
        Ok(t) => threads.push(t),
        Err(e) => {
            *ctx.engine.lock().unwrap() = None;
            return Err(undo(threads, e));
        }
    }
    Ok(Runner { stop, threads, controls })
}

/// Where a system's band plan is kept between runs.
/// Warn about a keys file others can read (the keys are as secret as the radios').
fn warn_readable_keys(ctx: &Ctx, cfg: &Config) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for p in cfg.key_files(&ctx.config_path) {
            if fs::metadata(&p).is_ok_and(|m| m.permissions().mode() & 0o077 != 0) {
                log::warn!("Keys file {} can be read by other users (chmod 600 it)", p.display());
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (ctx, cfg);
}

/// A list of each system's names ([`SystemNames`]), as the recorder keeps
/// it, tells the recording, and tells the interfaces.
pub trait NameList: NameRow + Sized {
    fn of(n: &mut SystemNames) -> &mut Vec<Self>;
    /// Keep system `system`'s, in place of what's kept.
    fn keep(db: &crate::db::Db, system: SystemId, rows: Vec<Self>);
    /// System `system`'s as kept.
    fn stored(db: &crate::db::Db, system: SystemId) -> Result<Vec<Self>, String>;
    fn engine(system: SystemId, rows: Vec<Self>) -> EngineCmd;
    fn told(system: String, rows: Vec<Self>) -> ToClient;
}

impl NameList for TalkgroupRow {
    fn of(n: &mut SystemNames) -> &mut Vec<Self> {
        &mut n.talkgroups
    }
    fn keep(db: &crate::db::Db, system: SystemId, rows: Vec<Self>) {
        kept::write_talkgroups(db, system, rows);
    }
    fn stored(db: &crate::db::Db, system: SystemId) -> Result<Vec<Self>, String> {
        db.talkgroups(system)
    }
    fn engine(system: SystemId, rows: Vec<Self>) -> EngineCmd {
        EngineCmd::Talkgroups { system, rows }
    }
    fn told(system: String, talkgroups: Vec<Self>) -> ToClient {
        ToClient::Talkgroups { system, talkgroups }
    }
}

impl NameList for UnitNameRow {
    fn of(n: &mut SystemNames) -> &mut Vec<Self> {
        &mut n.unit_names
    }
    fn keep(db: &crate::db::Db, system: SystemId, rows: Vec<Self>) {
        kept::write_unit_names(db, system, rows);
    }
    fn stored(db: &crate::db::Db, system: SystemId) -> Result<Vec<Self>, String> {
        db.unit_names(system)
    }
    fn engine(system: SystemId, rows: Vec<Self>) -> EngineCmd {
        EngineCmd::UnitNames { system, rows }
    }
    fn told(system: String, unit_names: Vec<Self>) -> ToClient {
        ToClient::UnitNames { system, unit_names }
    }
}

/// The system named `short_name` in the config now: how a name the
/// interface gives is resolved. Err: no system has it.
pub fn system_named(ctx: &Ctx, short_name: &str) -> Result<SystemId, String> {
    ctx.config.lock().unwrap().id_of(short_name).ok_or_else(|| format!("no system is named {short_name:?}"))
}

/// System `system`'s short name in the config now ("": gone from it).
pub fn short_name(ctx: &Ctx, system: SystemId) -> String {
    ctx.config.lock().unwrap().system_ids().find(|(id, _)| *id == system).map_or_else(String::new, |(_, n)| n.to_string())
}

/// The names the dashboard answers with follow the names kept (the config
/// first, then the names: as config_changed takes them).
fn names_changed(ctx: &Ctx) {
    let (cfg, names) = (ctx.config.lock().unwrap().clone(), ctx.names.lock().unwrap().clone());
    ctx.shared.set_config(&cfg, &names);
}

/// The unix second now: an origin's time.
fn origin_now() -> i64 {
    crate::clock::unix_s() as i64
}

/// System `system`'s talkgroups or radio names are now `rows` (none: it
/// has none): kept, told to every browser, and taken by the recording at
/// once; written in the background. `from`: where they came from, the
/// origin of the rows that change ([`replace_rows`]; none: as they come).
pub fn set_names<R: NameList>(ctx: &Ctx, system: SystemId, rows: Vec<R>, from: Option<Origin>) -> Result<(), String> {
    let from = from.map(|f| f.at(origin_now()));
    change_names(ctx, system, |list: &[R]| (replace_rows(list, rows, from.as_ref()), ()));
    Ok(())
}

/// A talkgroup list from elsewhere (`from`: RadioReference) taken into system `system`'s
/// without losing what's the user's ([`merge_rows`]): kept, told and taken as
/// [`set_names`] does. What it did.
pub fn merge_talkgroups(ctx: &Ctx, system: SystemId, rows: Vec<TalkgroupRow>, from: Origin) -> trunk_core::trunk::Merged {
    let from = from.at(origin_now());
    change_names(ctx, system, |list: &[TalkgroupRow]| {
        let (rows, changes) = trunk_core::trunk::merge_rows(list, rows, &from);
        (rows, trunk_core::trunk::Merged::of(&changes))
    })
}

/// What [`merge_talkgroups`] would make of system `system`'s talkgroups, nothing kept: the
/// rows, and each talkgroup it would do something with.
pub fn preview_talkgroups(ctx: &Ctx, system: SystemId, rows: Vec<TalkgroupRow>, from: Origin) -> (Vec<TalkgroupRow>, Vec<trunk_core::trunk::RowChange>) {
    let list = ctx.names.lock().unwrap().get(&system).map(|n| n.talkgroups.clone()).unwrap_or_default();
    trunk_core::trunk::merge_rows(&list, rows, &from.at(origin_now()))
}

/// System `system`'s list of `R` made anew by `f` from what it is: kept, told to every
/// browser, and taken by the recording at once; written in the background. What `f` said.
fn change_names<R: NameList, T>(ctx: &Ctx, system: SystemId, f: impl FnOnce(&[R]) -> (Vec<R>, T)) -> T {
    // (Handed to the writer with the lock held: two browsers' edits are written in the order they're kept.)
    let (rows, said) = edit_names(&mut ctx.names.lock().unwrap(), system, |n| {
        let list = R::of(n);
        let (next, said) = f(list);
        *list = next;
        R::keep(&ctx.db, system, list.clone());
        (list.clone(), said)
    });
    ctx.tell_engine(R::engine(system, rows.clone()));
    names_changed(ctx);
    publish(&ctx.hub, R::told(short_name(ctx, system), rows));
    said
}

/// One talkgroup of system `system`'s edited by hand: only the cells `edit`
/// sets change. Kept, taken by the recording and told to every browser at
/// once (the row alone, not the list); written in the background.
pub fn set_talkgroup(ctx: &Ctx, system: SystemId, number: u32, edit: TalkgroupEdit) -> Result<(), String> {
    let origin = Origin::edited(origin_now());
    // (Edited and handed to the writer with the lock held: edits are written in the order they're kept.)
    let row = edit_names(&mut ctx.names.lock().unwrap(), system, |n| {
        let rows = &mut n.talkgroups;
        let edited = edit_rows(rows, number, &edit.cells(), &origin);
        let order = rows.iter().position(|r| r.tg.number == number).unwrap_or(rows.len());
        if let Some(r) = &edited {
            kept::write_talkgroup(&ctx.db, system, r.clone(), order);
        }
        edited
    });
    ctx.shared.names.lock().unwrap().set_talkgroup(system, number, row.as_ref().map(|r| r.tg.clone()));
    ctx.tell_engine(EngineCmd::Talkgroup { system, number, row });
    publish(&ctx.hub, ToClient::TalkgroupEdited { system: short_name(ctx, system), talkgroup: number, edit, origin });
    Ok(())
}

/// Radio `unit` of system `system` named `name` by hand (blank: its own name
/// taken out): kept, taken by the recording and told to every browser at
/// once (the name alone); written in the background.
pub fn set_unit_name(ctx: &Ctx, system: SystemId, unit: u32, name: String) -> Result<(), String> {
    let origin = Origin::edited(origin_now());
    let rows = edit_names(&mut ctx.names.lock().unwrap(), system, |n| {
        edit_unit_names(&mut n.unit_names, unit, &name, &origin);
        kept::write_unit_names(&ctx.db, system, n.unit_names.clone());
        n.unit_names.clone()
    });
    ctx.tell_engine(EngineCmd::UnitNames { system, rows });
    names_changed(ctx);
    publish(&ctx.hub, ToClient::UnitNameEdited { system: short_name(ctx, system), unit, name, origin });
    Ok(())
}

/// Forget system `system`'s (none: every system's) talker aliases and radio
/// registry, as `units` and `registry` say, from what the recorder holds:
/// the recording's session first, if one is running, so it saves nothing of
/// them after ([`EngineCmd::Forget`]). The radios and talkgroups the
/// registry forgot.
pub fn forget(ctx: &Ctx, system: Option<SystemId>, units: bool, registry: bool) -> (usize, usize) {
    let (done, answer) = mpsc::channel();
    let told = ctx.engine.lock().unwrap().as_ref().is_some_and(|tx| tx.send(EngineCmd::Forget { system, units, registry, done }).is_ok());
    let by_session = if told { answer.recv_timeout(Duration::from_secs(10)).unwrap_or_default() } else { (0, 0) };
    // (Between runs, or the run ended meanwhile: what outlives it.)
    if units {
        let cfg = ctx.config.lock().unwrap().clone();
        let mut book = ctx.shared.names.lock().unwrap();
        for (id, _) in cfg.system_ids().filter(|(id, _)| system.is_none_or(|s| s == *id)) {
            book.set_units(id, "");
        }
    }
    let gone = if registry { ctx.shared.radio.lock().unwrap().forget(system) } else { (0, 0) };
    (by_session.0 + gone.0, by_session.1 + gone.1)
}

/// Hand what's due to be kept between runs ([`Session::due`]: it says when
/// each is) to the store's writer ([`kept`]); `all`:
/// everything that changed (the recording's end).
fn save_due(ctx: &Ctx, session: &mut Session, now_ms: f64, all: bool) {
    session.due(now_ms, all).into_iter().for_each(|saved| save(ctx, saved));
}

/// The heard codes and the signals found, where they changed: now (a scan ended, one was ignored),
/// recording or not.
pub fn save_lists(ctx: &Ctx) {
    ctx.shared.unsaved_lists().into_iter().for_each(|saved| save(ctx, saved));
}

fn save(ctx: &Ctx, saved: Saved) {
    let (kind, key) = (saved.kind(), saved.key().to_string());
    match saved {
        Saved::Units { system, csv } => kept::write_units(&ctx.db, system, &csv),
        Saved::Registry { system, changes } => kept::write_registry(&ctx.db, system, changes),
        Saved::Sharing(text) | Saved::Bandplan { plan: text, .. } | Saved::Heard(text) | Saved::Found(text) | Saved::Tune(text) => kept::write(&ctx.db, kind, &key, text),
    }
}

/// The names the radio registry answers with, as saved: each system's
/// talkgroups (`cfg` with its talkgroup files) and talker aliases; and the
/// registry's caps. A recording keeps them current from then on.
pub fn load_names(shared: &trunk_app::stats::Shared, cfg: &Config, names: &NameLists, db: &crate::db::Db) {
    shared.set_config(cfg, names);
    let mut book = shared.names.lock().unwrap();
    for (id, _) in cfg.system_ids() {
        if let Some(csv) = kept::read_units(db, id) {
            book.set_units(id, &csv);
        }
    }
}

/// Replay a capture file as a source, paced to real time or as fast as possible.
/// A thread named `name` streaming source `src` (number `i`) into `tx` at
/// `center` until `stop`; `ctl`: retune and gain requests (the survey). A
/// capture file plays at its own centre. Recording and the survey both
/// start their sources this way. `takes`: which of the radios found it
/// opens ([`Config::takes`]; an RTL-SDR, Airspy, HydraSDR, bladeRF or
/// HackRF: [`crate::radio::open_taken`]).
pub(crate) fn spawn_source(src: &Source, takes: Takes, i: usize, center: f64, tx: SyncSender<SourceMsg>, stop: Arc<AtomicBool>, ctl: Option<Arc<sdr::Control>>, name: &str) -> std::io::Result<JoinHandle<()>> {
    let src = src.clone();
    let asked = src.gain();
    std::thread::Builder::new().name(name.to_string()).spawn(move || {
        // (A radio on the network by its server, `host:port`: Source::server.)
        let server = src.server();
        let net = src.on_network();
        let Source { id, kind, rate_hz, ppm, .. } = src;
        match kind {
            SourceKind::Rtlsdr { gain_db, agc, bias_tee, buf_len, buffers, .. } => {
                sdr::run_with(i, id, net, rtl::RtlConfig { takes, server: server.clone(), center_hz: center as u64, rate_hz: rate_hz as u32, gain_db: (!agc).then_some(gain_db as f32), ppm, buf_len, buffers, bias_tee }, asked, tx, stop, ctl)
            }
            SourceKind::Usrp { args, gain_db, agc, antenna, wire_format } => {
                sdr::run_with(i, id, net, uhd::UsrpConfig { args, center_hz: center, rate_hz, gain_db, agc, antenna, ppm, wire_format }, asked, tx, stop, ctl)
            }
            SourceKind::Hackrf { lna_db, vga_db, amp, bias_tee, .. } => {
                sdr::run_with(i, id, net, hackrf::HackrfConfig { takes, center_hz: center, rate_hz, gain: hackrf_stages(lna_db, vga_db, amp), bias_tee, ppm }, asked, tx, stop, ctl)
            }
            SourceKind::Spyserver { iq_format, gain, digital_gain_db, .. } => {
                sdr::run_with(i, id, net, spyserver::SpyserverConfig { server: server.clone().unwrap_or_default(), center_hz: center, rate_hz, format: iq_format, gain, digital_gain_db }, asked, tx, stop, ctl)
            }
            SourceKind::Airspy { gains, bias_tee, packing, .. } => {
                sdr::run_with(i, id, net, airspy::AirspyConfig { lib: airspy::Lib::Airspy, takes, center_hz: center, rate_hz, gain: gains.gain(), bias_tee, packing, rf_port: 0, ppm }, asked, tx, stop, ctl)
            }
            SourceKind::Hydrasdr { gains, bias_tee, packing, rf_port, .. } => {
                sdr::run_with(i, id, net, airspy::AirspyConfig { lib: airspy::Lib::Hydrasdr, takes, center_hz: center, rate_hz, gain: gains.gain(), bias_tee, packing, rf_port, ppm }, asked, tx, stop, ctl)
            }
            SourceKind::Bladerf { serial, bandwidth_hz, gain_db, agc, bias_tee, oversample, wire_format } => {
                sdr::run_with(i, id, net, bladerf::BladerfConfig { serial, takes, center_hz: center, rate_hz, bandwidth_hz, gain_db, agc, bias_tee, oversample, wire_format, ppm }, asked, tx, stop, ctl)
            }
            SourceKind::Soapy { args, agc, gain_db, gains, antenna, settings } => {
                let gains = gains.into_iter().collect();
                sdr::run_with(i, id, net, soapy::SoapyConfig { args, center_hz: center, rate_hz, agc, gain_db, gains, antenna, settings, ppm }, asked, tx, stop, ctl)
            }
            SourceKind::File { path, realtime, format } => run_file(i, &path, rate_hz, realtime, SampleFormat::of(format, &path), tx, stop),
            SourceKind::Stream { url } => sdr::run_with(i, id, net, stream::StreamConfig { url }, asked, tx, stop, ctl),
        }
    })
}

pub(crate) fn run_file(source: usize, path: &str, rate_hz: f64, realtime: bool, format: SampleFormat, tx: SyncSender<SourceMsg>, stop: Arc<AtomicBool>) {
    let mut f = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) => {
            let _ = tx.send(SourceMsg::Error { source, error: format!("{path}: {e}"), retry: None });
            let _ = tx.send(SourceMsg::End { source });
            return;
        }
    };
    let bps = format.bytes_per_sample();
    let chunk = 32768 * bps;
    let t0 = Instant::now();
    let mut sent = 0u64;
    // (Waits for room: a capture loses nothing, whatever its pace.)
    let mut sink = sdr::Sink::new(source, tx.clone(), rate_hz, false);
    let mut buf = vec![0u8; chunk];
    while !stop.load(Ordering::Relaxed) {
        buf.resize(chunk, 0);
        let n = read_full(&mut f, &mut buf);
        if n < bps {
            break;
        }
        buf.truncate(n - n % bps);
        sent += (buf.len() / bps) as u64;
        let open = match format {
            SampleFormat::Cu8 => sink.bytes(sdr::Wire::Offset, &buf, 0, Instant::now()),
            SampleFormat::Cs16 => {
                let mut v = sink.i16_buffer(buf.len() / 2);
                v.vec().extend(trunk_app::samples::i16s(&buf));
                sink.send(sdr::Block::I16 { iq: v, scale: I16Scale::BITS16 }, 0, Instant::now())
            }
            SampleFormat::Cf32 => sink.iq(&trunk_app::samples::to_iq(format, &buf), 0, Instant::now()),
        };
        if !open {
            return;
        }
        if realtime {
            let due = Duration::from_secs_f64(sent as f64 / rate_hz);
            if let Some(wait) = due.checked_sub(t0.elapsed()) {
                std::thread::sleep(wait);
            }
        }
    }
    drop(sink);
    let _ = tx.send(SourceMsg::End { source });
}

/// Fill `buf` unless the file ends first; bytes read.
fn read_full(f: &mut fs::File, buf: &mut [u8]) -> usize {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) {
            Ok(0) | Err(_) => break,
            Ok(k) => n += k,
        }
    }
    n
}

pub(crate) fn local_offset(t: i64) -> i32 {
    Local.timestamp_opt(t, 0).single().unwrap_or_else(Local::now).offset().fix().local_minus_utc()
}

/// The RAM spool as the config has it: made (or found again), or, when it's
/// off, the one the app made emptied into the recordings folder and removed.
/// One that can't be made leaves calls going to the recordings folder.
fn open_spool(ctx: &Ctx, cfg: &Config) {
    let want = &cfg.recording.ram_spool;
    ctx.folders.follow(cfg);
    if !want.enabled || !want.dir.is_empty() {
        crate::spool::retire(&crate::paths::data_dir(), &ctx.folders.recordings);
    }
    let spool = if want.enabled {
        match crate::spool::Spool::open(want, &crate::paths::data_dir()) {
            Ok(s) => Some(Arc::new(s)),
            Err(e) => {
                log::warn!("No RAM spool ({e}): calls go to the recordings folder");
                None
            }
        }
    } else {
        None
    };
    ctx.folders.spool.follow(spool.as_ref().map_or(Path::new(""), |s| s.dir.as_path()), Vec::new());
    *ctx.spool.lock().unwrap() = spool;
}

/// One source's decoding thread: its samples into the engine as they come
/// (each source on a core of its own), anything else to the engine thread.
/// On stop, what the source had already sent is decoded first (up to the
/// queue's 256 blocks: about 2.5 s of 10 ms USRP / Soapy blocks, about 14 s
/// of RTL-SDR's at 2.4 MSPS): calls in progress keep it.
fn iq_live(session: &Session) -> crate::iq_capture::Live {
    let (status, bandplans) = session.status_and_bandplans();
    crate::iq_capture::Live { status, bandplans, sources: session.source_counts() }
}

/// Blocks a source's queue to its decoding thread holds ([`feed_source`]): once it's full, a
/// radio's blocks are dropped there and counted ([`crate::sdr::Sink`]).
const QUEUE_BLOCKS: usize = 256;

/// Recording started again after a panic at most this many times in [`CRASH_WINDOW`] ([`Ctx::crashed`]).
const CRASHES: usize = 3;
const CRASH_WINDOW: Duration = Duration::from_secs(600);

fn feed_source(feeder: Feeder, rx: mpsc::Receiver<SourceMsg>, ctl: mpsc::Sender<EngineCmd>, stop: Arc<AtomicBool>, epoch: (f64, Instant), air: Air, tap: Arc<crate::iq_capture::Tap>) {
    let now_ms = || epoch.0 + epoch.1.elapsed().as_secs_f64() * 1000.0;
    // An instant on the same clock (when a driver handed samples over).
    let at_ms = |at: Instant| epoch.0 + at.saturating_duration_since(epoch.1).as_secs_f64() * 1000.0;
    // (An Airspy's real samples go to the channelizer as they are: its FFT makes them I/Q.)
    let mut rx = Inbox::new(rx);
    rx.timed(feeder.busy());
    rx.keep_real();
    let take = |m: SourceMsg| match m {
        SourceMsg::Samples { source, block, dropped, queue_lost, queued, mut slot, at } => {
            debug_assert_eq!(source, feeder.source());
            slot.taken();
            // How full its queue was as it went in, and how long since its driver handed it over.
            feeder.took(queued, QUEUE_BLOCKS, at.elapsed());
            feeder.queue_lost(queue_lost);
            air.keep_up(&stop);
            tap.samples(&block, dropped, at);
            match (&block, block.iq()) {
                (_, Some(iq)) => feeder.push_iq(iq, dropped, at_ms(at)),
                (Block::Audio { samples, channels }, None) => feeder.push_audio(samples, *channels, dropped, at_ms(at)),
                (_, None) => {}
            }
            air.fed(block.len() as u64 + dropped);
        }
        // A change the radio halted for: quiet, not loss (recording ignores the retune itself).
        SourceMsg::Tuned { center_hz, gap } => {
            tap.tuned(center_hz, gap);
            feeder.quiet(gap);
        }
        SourceMsg::Reopened => feeder.reopened(),
        m => {
            let _ = ctl.send(EngineCmd::Source(m));
        }
    };
    loop {
        if stop.load(Ordering::Relaxed) {
            while let Ok(m) = rx.try_recv() {
                take(m);
            }
            return;
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(m) => take(m),
            Err(RecvTimeoutError::Timeout) => feeder.idle(now_ms()),
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    air.done();
}

/// How far into its air each capture played as fast as it goes is, ms
/// (`u64::MAX`: done, or a source that keeps time by itself). Such a capture
/// has no clock to keep it in step with the others: it waits while it's
/// more than [`Air::LEAD_MS`] ahead of the slowest of them, as sources on the
/// air never are by much (a grant on one source opens a channel on another
/// where that one is). Sources on the air never wait, nor are waited for.
struct Air {
    at_ms: Arc<Vec<AtomicU64>>,
    me: usize,
    rate_hz: f64,
    samples: std::cell::Cell<u64>,
    paced: bool,
}

impl Air {
    const LEAD_MS: u64 = 100;

    fn fed(&self, n: u64) {
        if self.paced {
            return;
        }
        self.samples.set(self.samples.get() + n);
        self.at_ms[self.me].store((self.samples.get() as f64 / self.rate_hz * 1000.0) as u64, Ordering::Relaxed);
    }

    fn keep_up(&self, stop: &AtomicBool) {
        if self.paced {
            return;
        }
        let mine = self.at_ms[self.me].load(Ordering::Relaxed);
        while !stop.load(Ordering::Relaxed) && self.at_ms.iter().enumerate().any(|(i, a)| i != self.me && a.load(Ordering::Relaxed).saturating_add(Self::LEAD_MS) < mine) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn done(&self) {
        self.at_ms[self.me].store(u64::MAX, Ordering::Relaxed);
    }
}

/// The wall clock now less `recording_ms`, the recording's clock now, ms:
/// what the session corrects the times it gives out by
/// ([`Session::correct_wall_clock`]). The recording's clock never jumps and,
/// on macOS, runs at the crystal's rate; the wall clock is the one its time
/// service keeps right.
fn wall_less(recording_ms: f64) -> f64 {
    crate::clock::unix_s() * 1000.0 - recording_ms
}

/// `queues`: each source's samples. `epoch`: the wall clock (Unix ms) at an
/// instant, for the session's clock. `ctl`: everything for this thread — the
/// sources' errors and ends (by way of their decoding threads), and the
/// browsers' and the server's changes ([`Ctx::engine`] holds its sender).
fn engine_thread(ctx: Arc<Ctx>, cfg: Config, mut session: Session, queues: Vec<mpsc::Receiver<SourceMsg>>, stop: Arc<AtomicBool>, epoch: (f64, Instant), ctl: (mpsc::Sender<EngineCmd>, mpsc::Receiver<EngineCmd>)) {
    // (Running, with what the config left out said: set to receive on a source that isn't one.)
    ctx.set_phase(Phase::Running, session.left_out(), false);
    // Calls are stamped by this clock: the clock's health watches it against the wall clock.
    ctx.clock.recording(Some(epoch));
    let mut radio_at = Instant::now();
    let (ctl_tx, rx) = ctl;
    session.set_topics(ctx.topics());
    let at_ms: Arc<Vec<AtomicU64>> = Arc::new(cfg.sources.iter().map(|_| AtomicU64::new(0)).collect());
    let taps = ctx.iq.session_began(&cfg);
    ctx.iq.set_rules(crate::iq_rules::spawn(ctx.clone(), &cfg));
    session.want_facts = ctx.iq.has_rules();
    // A decoding thread's panic, if one had one (the engine's own are caught in it: [`Session::broken`]).
    let crash: Arc<std::sync::OnceLock<String>> = Default::default();
    let feeders: Vec<JoinHandle<()>> = queues
        .into_iter()
        .enumerate()
        .map(|(i, q)| {
            let (f, ctl, stop) = (session.feeder(i), ctl_tx.clone(), stop.clone());
            let src = &cfg.sources[i];
            let paced = !matches!(src.kind, SourceKind::File { realtime: false, .. });
            if paced {
                at_ms[i].store(u64::MAX, Ordering::Relaxed);
            }
            let air = Air { at_ms: at_ms.clone(), me: i, rate_hz: src.rate_hz, samples: Default::default(), paced };
            let (tap, crash) = (taps[i].clone(), crash.clone());
            let run = move || {
                if let Err(e) = trunk_core::panics::caught(|| feed_source(f, q, ctl, stop, epoch, air, tap)) {
                    let _ = crash.set(e);
                }
            };
            std::thread::Builder::new().name(format!("dsp-{i}")).spawn(run).expect("thread")
        })
        .collect();
    // (The finishers' too: they tell it which calls were kept.)
    let told = ctl_tx;
    let dir = PathBuf::from(&cfg.recording.capture_dir);
    // Each system's file rules, by a call's `system` (trunked or conventional), and its id as this
    // run's config has it: what the store files its calls under, a rename meanwhile or not.
    let rules = {
        let of = |r: &crate::config::Recording| (FileRules::of(r), r.data_only);
        let (each, all) = (cfg.recordings().iter().map(of).collect::<Vec<_>>(), of(&cfg.recording));
        let ids: Vec<SystemId> = cfg.call_systems().iter().map(|s| s.id).collect();
        move |system: u16| (each.get(system as usize).copied().unwrap_or(all), ids.get(system as usize).copied())
    };
    let spool = ctx.spool.lock().unwrap().clone();
    let encoder = plugins::Encoder::find(cfg.recording.m4a.encoder).map(|e| (e, cfg.recording.m4a.bitrate_kbps));
    if encoder.is_none() && cfg.recordings().iter().any(|r| r.archive_m4a) {
        log::warn!("{}", if cfg.recording.m4a.encoder == crate::config::M4aEncoder::None { "M4A encoding is off: calls are kept as WAV only" } else { "No M4A encoder found (install ffmpeg): calls are kept as WAV only" });
    }
    // Calls are finished on threads of their own (each may be encoding an
    // .m4a), so a slow disk or encoder doesn't hold up decoding. A talkgroup's
    // calls all go to the same one ([`finisher_for`]), so they're stored and
    // handed to the plugins in the order the engine saved them: a short call
    // doesn't get ahead of a longer one said before it while that's encoding.
    let waiting: Arc<Mutex<FinishWaiting>> = Default::default();
    let (fin_tx, finishers): (Vec<mpsc::Sender<Finish>>, Vec<JoinHandle<()>>) = (0..finishers())
        .map(|i| {
            let (tx, rx) = mpsc::channel::<Finish>();
            let (ctx, dir, spool, encoder, told, waiting) = (ctx.clone(), dir.clone(), spool.clone(), encoder.clone(), told.clone(), waiting.clone());
            (tx, std::thread::Builder::new().name(format!("finish-{i}")).spawn(move || finish_calls(&ctx, &dir, spool.as_deref(), &rx, encoder.as_ref(), &told, &waiting)).expect("thread"))
        })
        .unzip();
    let fin = |f: Finish| {
        // Behind on writing or encoding: decoding is on the sources' own
        // threads, so this waits a while; past that, it's finished here (by
        // the same plan) rather than dropped, unless its talkgroup has calls
        // waiting, which it would get ahead of ([`FinishWaiting::admit`]).
        let key = (f.call.system, f.call.talkgroup);
        let until = Instant::now() + FINISH_WAIT;
        loop {
            let admit = waiting.lock().unwrap().admit(key, Instant::now() >= until);
            match admit {
                Admit::Queue => {
                    if fin_tx[finisher_for(key.0, key.1, fin_tx.len())].send(f).is_err() {
                        waiting.lock().unwrap().done(key);
                    }
                    return;
                }
                Admit::Wait => std::thread::sleep(Duration::from_millis(10)),
                Admit::Here => return finish_one(&ctx, &dir, spool.as_deref(), f, encoder.as_ref(), &told),
            }
        }
    };
    let now_ms = || epoch.0 + epoch.1.elapsed().as_secs_f64() * 1000.0;
    let mut out = Vec::new();
    let mut ended_all = false;
    // What stopped it if not Stop or its sources' end: a panic, in the engine or on this thread.
    let crashed = trunk_core::panics::caught(|| loop {
        if stop.load(Ordering::Relaxed) {
            break None;
        }
        if let Some(why) = session.broken().or_else(|| crash.get().cloned()) {
            break Some(why);
        }
        // (What the sources decoded meanwhile is collected below, every 20 ms at most.)
        // (What the sources decoded meanwhile is collected below, every 20 ms at most.)
        let mut next = rx.recv_timeout(Duration::from_millis(20)).ok();
        while let Some(c) = next {
            // (Not "ended" when the user stopped it: the file thread ends on stop too.)
            ended_all |= command(&ctx, &mut session, c, now_ms(), &mut out) && !stop.load(Ordering::Relaxed);
            next = rx.try_recv().ok();
        }
        if ended_all {
            break None;
        }
        // (The plugins can be swapped meanwhile: their settings changed. This iteration's, held by no lock.)
        let plugins = ctx.plugins.host();
        session.plugin_topics = plugins.as_ref().map_or(Default::default(), |p| p.topics());
        session.want_audio = ctx.hub.receiver_count() > 0 || plugins.as_ref().is_some_and(|p| p.live);
        session.correct_wall_clock(wall_less(now_ms()));
        session.poll(now_ms(), &mut out);
        deliver(&ctx, &mut out, plugins.as_deref(), &rules, &fin);
        drop(plugins);
        // (Learned band plans and DMR channel tables, talker aliases, …: a crash or kill loses little.)
        save_due(&ctx, &mut session, now_ms(), false);
        if radio_at.elapsed() >= Duration::from_secs(5) {
            radio_at = Instant::now();
            ctx.clock.set_radio(session.radio_clocks());
            session.clock_sync = ctx.clock.sync_kind().map(str::to_string);
        }
    })
    .unwrap_or_else(Some);
    if let Some(why) = &crashed {
        log::error!("Recording stopped by a panic: {why}");
        // (The sources stop, and with them their decoding threads.)
        stop.store(true, Ordering::Relaxed);
    }
    *ctx.engine.lock().unwrap() = None;
    ctx.set_phase(Phase::Stopping, None, false);
    // The decoding threads finish what their sources had already sent
    // ([`feed_source`]); once the sources are gone (stopped, or files at their end).
    for f in feeders {
        let _ = f.join();
    }
    ctx.iq.session_ended();
    // (After a panic the calls in progress are saved if they can be: the engine's state is the panic's.)
    let ended = trunk_core::panics::caught(|| {
        session.correct_wall_clock(wall_less(now_ms()));
        session.poll(now_ms(), &mut out);
        session.finish(&mut out);
        deliver(&ctx, &mut out, ctx.plugins.host().as_deref(), &rules, &fin);
    });
    if let Err(e) = ended {
        log::error!("Calls in progress lost: {e}");
        out.clear();
    }
    drop(fin_tx);
    for f in finishers {
        let _ = f.join();
    }
    // (What the finishers said of their calls meanwhile: a call lost as it stopped is still lost.)
    while let Ok(c) = rx.try_recv() {
        command(&ctx, &mut session, c, now_ms(), &mut out);
    }
    session.flush(&mut out);
    deliver(&ctx, &mut out, None, &rules, &|_| {});
    // Uploads in flight get a moment to finish.
    ctx.plugins.stop(Duration::from_secs(10));
    save_due(&ctx, &mut session, now_ms(), true);
    // (All of it in the store before recording is said to have stopped.)
    if let Err(e) = ctx.db.flush() {
        log::warn!("Call store: {e}");
    }
    ctx.clock.recording(None);
    stop.store(true, Ordering::Relaxed);
    ctx.set_phase(Phase::Idle, crashed.as_ref().map(|why| format!("Stopped by a panic: {why}")), ended_all);
    if let Some(why) = crashed {
        ctx.crashed(stop, why);
    }
}

/// One command for the running session. True when it was its last source's end.
fn command(ctx: &Ctx, session: &mut Session, c: EngineCmd, now_ms: f64, out: &mut Vec<Output>) -> bool {
    match c {
        EngineCmd::Source(SourceMsg::Error { source, error, retry }) => session.source_error(source, &error, retry),
        // (The one place a radio's gain set is weighed against the gain asked for.)
        EngineCmd::Source(SourceMsg::Gain { source, asked, set }) => session.source_gain(source, &asked.to_string(), (!asked.same(&set)).then(|| set.to_string())),
        EngineCmd::Source(SourceMsg::Released { source, released }) => session.source_released(source, released),
        EngineCmd::Source(SourceMsg::Opened { source, radio }) => session.source_opened(source, radio),
        EngineCmd::Source(SourceMsg::End { source }) => return session.source_ended(source),
        EngineCmd::Source(_) => {}
        EngineCmd::Topics(t) => session.set_topics(t),
        EngineCmd::Talkgroups { system, rows } => {
            if session.set_talkgroups(system, &rows) {
                log::info!("[{}] Talkgroups updated", session.short_name(system));
            }
        }
        EngineCmd::Talkgroup { system, number, row } => {
            session.set_talkgroup(system, number, row);
        }
        EngineCmd::UnitNames { system, rows } => {
            if session.set_unit_names(system, &rows) {
                log::info!("[{}] Radio names updated", session.short_name(system));
            }
        }
        EngineCmd::Keys { system, ring } => {
            session.set_keys(system, ring);
        }
        EngineCmd::ShareSystem(sys) => {
            if sys.share {
                session.set_recorder(&crate::directory::recorder_id());
            }
            session.set_share(&sys);
        }
        EngineCmd::ShareNow(system) => session.share_now(system),
        EngineCmd::Shared { short_name, result } => session.share_done(&short_name, now_ms, result),
        EngineCmd::GainTuned(source) => session.gain_tuned(source),
        EngineCmd::Lost(l) => session.lost_by_platform(*l, out),
        EngineCmd::Saved { call, call_num, path, bytes } => session.saved(&call, call_num, &path, bytes),
        EngineCmd::Forget { system, units, registry, done } => {
            if units {
                session.forget_units(system);
            }
            let gone = if registry { ctx.shared.radio.lock().unwrap().forget(system) } else { (0, 0) };
            let _ = done.send(gone);
        }
        EngineCmd::IqLive { done } => {
            let _ = done.send(iq_live(&session));
        }
        EngineCmd::IqTapes { done } => {
            let _ = done.send(session.take_voice_tapes());
        }
        EngineCmd::IqControl { done } => {
            let _ = done.send((session.control_tapes(), iq_live(&session)));
        }
        EngineCmd::IqKeepTapes { on } => session.keep_tapes(on),
        EngineCmd::Sites { source, done } => {
            let _ = done.send((session.sites(), session.source_key(source)));
        }
        EngineCmd::SystemEnabled { system, on, done } => {
            let _ = done.send(session.set_system_enabled(system, on));
        }
    }
    false
}

/// A concluded call, for [`finish_calls`] to store.
struct Finish {
    rel: String,
    /// The call as the engine had it (`call.decrypted`: some of it was decrypted with our keys, so
    /// only plugins with `shareDecrypted` take it).
    call: trunk_core::trunk::Call,
    /// Its system's id (none: not one of the run's config).
    system_id: Option<SystemId>,
    wav: Vec<u8>,
    /// Its .m4a is made from a cleaned copy, made here if an .m4a is (none: from `wav`).
    cleaning: Option<trunk_core::denoise::Cleaning>,
    /// Its vocoder frames, for the plugins that take them (none: not asked for, or analog).
    frames: Option<Vec<trunk_recorder_plugin::CallFrame>>,
    record: trunk_recorder_plugin::CallRecord,
    rules: FileRules,
    /// Its system's calls are data (`dataOnly`): kept for what was decoded from it, without its audio.
    data_only: bool,
}

/// How many calls are finished at once (each may be encoding an .m4a).
fn finishers() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 3)
}

/// How long a data-only call waits past its end for something decoded from it.
const DATA_WAIT: Duration = Duration::from_millis(if cfg!(test) { 50 } else { 2000 });

/// How long decoding waits for a place in the finish queue before finishing a call itself.
const FINISH_WAIT: Duration = Duration::from_secs(5);
/// The most calls waiting for the finish threads, all of them together, before decoding waits for a place.
const FINISH_CAP: usize = 1024;

/// The calls handed to the finish threads and not finished yet: how many, and how many of each
/// talkgroup's (system, talkgroup).
#[derive(Default)]
struct FinishWaiting {
    total: usize,
    by: std::collections::HashMap<(u16, u32), usize>,
}

/// What's done with a call to finish ([`FinishWaiting::admit`]).
#[derive(Debug, PartialEq)]
enum Admit {
    /// To its talkgroup's thread (counted as waiting).
    Queue,
    /// Not yet: the queue is full.
    Wait,
    /// Finished by the caller: the queue stayed full, and none of its talkgroup's calls wait.
    Here,
}

impl FinishWaiting {
    /// A call of `key` to finish, with [`FINISH_WAIT`] `over` or not: queued while there's room. Full past
    /// the wait, it's finished by the caller, unless calls of its talkgroup are waiting: then it's queued
    /// after them all the same (past the cap), finished in the order it was said.
    fn admit(&mut self, key: (u16, u32), over: bool) -> Admit {
        let mine = self.by.get(&key).copied().unwrap_or(0);
        if self.total < FINISH_CAP || over && mine > 0 {
            self.total += 1;
            *self.by.entry(key).or_default() += 1;
            Admit::Queue
        } else if over {
            Admit::Here
        } else {
            Admit::Wait
        }
    }

    /// A call of `key` queued is finished.
    fn done(&mut self, key: (u16, u32)) {
        self.total = self.total.saturating_sub(1);
        if let Some(n) = self.by.get_mut(&key) {
            *n -= 1;
            if *n == 0 {
                self.by.remove(&key);
            }
        }
    }
}

/// Which of `n` finish threads finishes a call of `system`'s `talkgroup`: always the same one, so
/// its calls are finished one at a time, in the order they were saved.
fn finisher_for(system: u16, talkgroup: u32, n: usize) -> usize {
    ((u64::from(system) << 32 | u64::from(talkgroup)) % n.max(1) as u64) as usize
}

/// A finish thread: each call it's given, until the recording ends.
fn finish_calls(ctx: &Ctx, dir: &Path, spool: Option<&crate::spool::Spool>, rx: &mpsc::Receiver<Finish>, encoder: Option<&(plugins::Encoder, u32)>, told: &mpsc::Sender<EngineCmd>, waiting: &Mutex<FinishWaiting>) {
    while let Ok(f) = rx.recv() {
        let key = (f.call.system, f.call.talkgroup);
        finish_one(ctx, dir, spool, f, encoder, told);
        waiting.lock().unwrap().done(key);
    }
}

/// A call's files, all of them, as its [`plugins::plan`] says: what's kept
/// goes to the recordings folder, what only the plugins need to the spool
/// when there is one with room; the .m4a (to keep, or for a plugin; its WAV
/// instead should that fail). Once its audio is on disk: the `concluded`
/// message and history, the capture rules' `call.end`, the session's count
/// of it as saved, and the plugins, handed the files as they are; their
/// results settle what's kept ([`crate::plugins::Archive`]). A call whose
/// files can't be had is lost, as any is ([`lose`]). `told`: the engine's
/// commands.
fn finish_one(ctx: &Ctx, dir: &Path, spool: Option<&crate::spool::Spool>, mut f: Finish, encoder: Option<&(plugins::Encoder, u32)>, told: &mpsc::Sender<EngineCmd>) {
    let mut host = ctx.plugins.host();
    let mut r = f.rules;
    if f.data_only {
        // Kept for what a plugin decoded from it (it may be a moment behind the call's end),
        // or not at all; its audio is for nobody, the plugins that upload calls included.
        if !ctx.products.wait(f.record.call_num, DATA_WAIT) {
            log::debug!("Call {} not saved: no data", f.rel);
            return lose(told, f, NotSaved::NoData, None);
        }
        (r.archive_wav, r.archive_m4a, host) = (false, false, None);
    }
    let to_plugins = host.as_ref().map_or(Default::default(), |h| h.plugin_audio(&f.record));
    let p = plugins::plan(r, &to_plugins, f.frames.is_some(), encoder.is_some());
    let (keep_wav, keep_m4a, keep_json, keep_audio) = (p.keep_wav, p.keep_m4a, p.keep_json, p.keep_audio);
    let base = dir.join(&f.rel);
    // Stamped while the clock was off: said with it, for whoever matches it with others' calls.
    f.record.clock_off = ctx.clock.off();
    let bytes = f.wav.len() as u64;
    // (The record written once, as the .json file has it.)
    let json = f.record.to_json();
    // Tags on its audio: the WAV's here, the .m4a's as it's made.
    let tags = trunk_app::tags::Tags::of(&f.record, local_offset(f.record.start_time));
    tags.onto_wav(&mut f.wav);
    let frames = f.frames.take().filter(|_| p.write_frames).map(|l| trunk_recorder_plugin::CallFrame::to_jsonl(&l));
    let need = json.len() + frames.as_ref().map_or(0, String::len) + f.wav.len() / 4 + if p.write_wav && !keep_wav { f.wav.len() } else { 0 };
    let spooled = spool.filter(|s| p.spool && s.room_for(need as u64)).map(|s| s.dir.join(&f.rel));
    // Each file through the folder it goes to, which says why when one can't
    // be written (crate::folder); what the spool can't take goes to the
    // recordings folder (the archive looks in both).
    let folders = &ctx.folders;
    let mut spool_ok = spooled.is_some();
    let at = |b: &Path, ext: &str| PathBuf::from(format!("{}.{ext}", b.display()));
    let mut put = |kept: bool, ext: &str, bytes: &[u8]| -> Result<PathBuf, trunk_app::files::Problem> {
        if let Some(s) = spooled.as_ref().filter(|_| !kept && spool_ok) {
            let p = at(s, ext);
            if folders.spool.write(&p, bytes).is_ok() {
                return Ok(p);
            }
            spool_ok = false;
        }
        let p = at(&base, ext);
        folders.recordings.write(&p, bytes).map(|_| p)
    };
    // (The first that fails ends it: the folder says why, once, and counts it.)
    let written = 'w: {
        let wav = match p.write_wav.then(|| put(keep_wav, "wav", &f.wav)).transpose() {
            Err(e) => break 'w Err(e),
            Ok(w) => w,
        };
        let json = match p.write_json.then(|| put(keep_json, "json", json.as_bytes())).transpose() {
            Err(e) => break 'w Err(e),
            Ok(j) => j,
        };
        // (Without them the call is still a call: the folder said why, and the plugins go without.)
        let frames = frames.and_then(|l| {
            ctx.plugins.archive.frames.writing(&base, spooled.as_deref());
            put(false, plugins::FRAMES_EXT, l.as_bytes()).ok()
        });
        Ok((wav, json, frames))
    };
    let (wav_at, json_at, frames) = match written {
        Ok(w) => w,
        // Not saved after all.
        Err(e) => {
            log::debug!("Call {} not saved", f.rel);
            return lose(told, f, NotSaved::WriteFailed, Some(e.to_string()));
        }
    };
    // Where the rest goes (made later, or not at all): the folder, and the path.
    let place = |kept: bool, ext: &str| match spooled.as_ref().filter(|_| !kept && spool_ok) {
        Some(s) => (&folders.spool, at(s, ext)),
        None => (&folders.recordings, at(&base, ext)),
    };
    let (wav_at, json_at) = (wav_at.unwrap_or_else(|| place(keep_wav, "wav").1), json_at.unwrap_or_else(|| place(keep_json, "json").1));
    let (m4a_folder, m4a_at) = place(keep_m4a, "m4a");
    let mut wav_written = p.write_wav;
    let mut wav_error = None;
    let mut m4a = None;
    if let Some((e, kbps)) = encoder.filter(|_| p.make_m4a) {
        // (Its folder not made: the folder said why; "" here.)
        // (Cleaned here, off the engine's thread, and only for an .m4a: the WAV stays as received.)
        let cleaned = f.cleaning.as_ref().map(|c| trunk_core::wav::encode(&c.cleaned(), trunk_core::mbe::SAMPLE_RATE));
        let made = m4a_folder.prepare(&m4a_at).map_err(|_| String::new()).and_then(|_| e.m4a(cleaned.as_deref().unwrap_or(&f.wav), &m4a_at, *kbps, &tags));
        match made {
            Ok(()) => m4a = Some(m4a_at),
            Err(err) => {
                if !err.is_empty() {
                    m4a_failed(&f.rel, &err);
                }
                // The call's audio is then the WAV.
                if !wav_written {
                    let (folder, wav_at) = place(keep_wav, "wav");
                    match folder.write(&wav_at, &f.wav) {
                        Ok(_) => wav_written = true,
                        Err(e) => wav_error = Some(e.to_string()),
                    }
                }
            }
        }
    }
    // Saved is when its audio is: not a WAV that failed after an .m4a that did.
    if (p.write_wav || p.make_m4a) && !wav_written && m4a.is_none() {
        log::debug!("Call {} not saved: no audio", f.rel);
        // (Its JSON, if it was written, doesn't make a call of it.)
        if let Some(j) = p.write_json.then_some(&json_at) {
            let _ = fs::remove_file(j);
        }
        if let Some(l) = &frames {
            let _ = fs::remove_file(l);
        }
        ctx.plugins.archive.frames.settled(&base, false);
        return lose(told, f, NotSaved::WriteFailed, wav_error);
    }
    // Whether its audio and JSON stay once the plugins are done (a plugin's failure may keep them after all: archive::settle).
    let call = index_call(ctx, f.system_id, &f.rel, &f.record, keep_audio, keep_json);
    publish(&ctx.hub, ToClient::Concluded { entry: serde_json::to_value(&call).unwrap_or_default() });
    // (After the call is listed: what was made of it while it ran goes on its entry.)
    ctx.products.concluded(ctx, f.system_id.unwrap_or(SystemId(f.record.system_id)), &f.rel, &f.record, keep_json);
    ctx.iq.fact(crate::iq_rules::Fact { on: "call.end", facts: crate::iq_rules::call_facts(&f.record) });
    let _ = told.send(EngineCmd::Saved { call: Box::new(f.call.clone()), call_num: f.record.call_num, path: call.path.clone(), bytes });
    ctx.plugins.archive.expect(&f.rel, &to_plugins.takers, r, &base, spooled.as_deref(), wav_written, Some(f.record.stop_time_ms.max(0) as u64));
    if let Some(h) = host {
        // (A plugin that can't be given it after all has skipped it, its scope having changed since,
        // or failed on it, too far behind to take it.)
        for (label, outcome) in h.concluded(f.call.system, &f.rel, f.record, trunk_recorder_plugin::CallFiles { json: json_at, wav: wav_at, m4a, frames }, &to_plugins.takers) {
            ctx.plugins.archive.result(&f.rel, &label, outcome, None);
        }
    }
}

/// A call whose audio couldn't be kept (`why`: its files couldn't be written, or nothing was
/// decoded from a data-only one): lost, as any call is, and the engine told ([`Session::lost_by_platform`]).
fn lose(told: &mpsc::Sender<EngineCmd>, f: Finish, why: NotSaved, detail: Option<String>) {
    let _ = told.send(EngineCmd::Lost(Box::new(trunk_app::session::LostCall { call: f.call, record: f.record, why, detail, frames: None })));
}

/// An .m4a couldn't be made: said, at most once a minute.
fn m4a_failed(rel: &str, err: &str) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if last.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
        *last = Some(Instant::now());
        log::warn!("M4A of {rel}: {err} (its audio is the WAV)");
    }
}

/// Share a system with the directory; tell the engine how it went.
fn share(ctx: &Arc<Ctx>, short_name: String, observation: serde_json::Value, site_names: Vec<String>) {
    let base = ctx.config.lock().unwrap().server.trp_api_base().to_string();
    // The config gets the link only when it's new (a first share, a site new to
    // the directory): edit_config leaves it alone when nothing changed.
    let result = crate::directory::share(&base, &observation).and_then(|d| {
        if d.system.is_empty() {
            return Ok(None);
        }
        crate::server::edit_config(ctx, |c| {
            c.link_shared(&short_name, &d.system, &site_names, &d.sites);
        })
        .map_err(|e| format!("Shared, but the directory link couldn't be kept: {e}"))?;
        Ok(Some(trunk_app::share::Linked { id: d.system, rev: d.rev }))
    });
    match &result {
        Ok(_) => log::info!("{short_name}: shared with the directory"),
        Err(e) => log::warn!("{short_name}: not shared with the directory: {e}"),
    }
    ctx.tell_engine(EngineCmd::Shared { short_name, result });
}

/// Forward everything to the browsers and plugins; calls go to be stored.
fn deliver(ctx: &Arc<Ctx>, out: &mut Vec<Output>, plugins: Option<&PluginHost>, rules: &dyn Fn(u16) -> ((FileRules, bool), Option<SystemId>), finish: &dyn Fn(Finish)) {
    for o in out.drain(..) {
        match o {
            Output::Fact { on, facts } => ctx.iq.fact(crate::iq_rules::Fact { on, facts }),
            Output::Message(ToClient::CallDropped(d)) => call_dropped(ctx, d),
            Output::Message(m) => {
                if let ToClient::Stats { t, values, problems } = &m {
                    ctx.tune.stats(*t, values);
                    ctx.problems.lock().unwrap().session = problems.clone();
                }
                if let ToClient::Status { calls, .. } = &m {
                    ctx.calls_now.store(calls.len(), Ordering::Relaxed);
                }
                publish(&ctx.hub, m)
            }
            Output::Audio { system, short_name, audio, voice, voice_listened } => {
                if let Some(p) = plugins {
                    p.live(system, &short_name, &audio, voice.as_ref());
                }
                let voice = voice.filter(|_| voice_listened).map(|chunk| ToClient::Voice { chunk }.to_json().into());
                let opus = ctx.opus.frame(audio.system, system, audio.call_id, audio.talkgroup, &audio.samples);
                let _ = ctx.hub.send(Arc::new(Out::Audio { system, tg: audio.talkgroup, frame: trunk_app::session::audio_frame(&audio), opus, voice }));
            }
            Output::Plugin(mut m) => {
                if let Some(p) = plugins {
                    // A plugin's `status` carries what's wrong now: the one list the dashboard and the API have.
                    if let trunk_recorder_plugin::HostMessage::Status(st) = &mut m {
                        st.problems = ctx.problems.lock().unwrap().all();
                    }
                    p.event(&m);
                }
            }
            Output::Tap { chunk, save } => {
                if let Some(p) = plugins {
                    p.tap(&chunk);
                }
                if let Some(rel) = save {
                    ctx.taps.take(&ctx.folders.recordings, rel, chunk);
                }
            }
            Output::Log(r) => crate::logging::record(&r),
            Output::Topic { topic, msg } => {
                let _ = ctx.hub.send(Arc::new(Out::Topic { topic, text: msg.to_json().into() }));
            }
            Output::Rollup(r) => ctx.store.add(r),
            // Into the config where it has none, saved and sent to the browsers.
            Output::CallSign { short_name, freq_hz, call_sign } => {
                let mut learned = false;
                let saved = crate::server::edit_config(ctx, |c| learned = c.learn_call_sign(&short_name, freq_hz, &call_sign));
                let mhz = freq_hz / 1e6;
                match saved {
                    Err(e) => log::warn!("{short_name}: heard call sign {call_sign} on {mhz:.4} MHz, but {e}"),
                    Ok(()) if learned => log::info!("{short_name}: FCC call sign {call_sign} for {mhz:.4} MHz, from the air"),
                    Ok(()) => {}
                }
            }
            // To the directory, on a thread of its own; its answer links the system in the config.
            Output::Share { short_name, observation, site_names } => {
                let ctx = ctx.clone();
                let _ = std::thread::Builder::new().name("share".into()).spawn(move || share(&ctx, short_name, observation, site_names));
            }
            Output::File { rel, call, wav, cleaning, frames, record } => {
                let ((rules, data_only), system_id) = rules(call.system);
                finish(Finish { rel, call, system_id, wav, cleaning, frames, record, rules, data_only })
            }
        }
    }
}

/// A finished call of system `system` (none: the one its record names now):
/// put at the front of the live list and handed to the store (`audio` and
/// `json` say what of it is kept so far). Gives the call.
pub fn index_call(ctx: &Ctx, system: Option<SystemId>, rel: &str, record: &trunk_recorder_plugin::CallRecord, audio: bool, json: bool) -> StoredCall {
    let call = StoredCall { path: rel.replace('\\', "/"), record: record.clone(), audio, json, products: Vec::new() };
    {
        let mut r = ctx.recent.lock().unwrap();
        r.push_front(call.clone());
        r.truncate(RECENT_KEPT);
    }
    let mut row = crate::db::row::call_row(rel, record, audio, json, ctx.db.recorder(), crate::clock::unix_ms() as i64);
    row.system_id = system.map_or(0, i64::from);
    ctx.db.send(Change::Call { row, live: true });
    call
}

/// A call's plugins are done: what of it was kept (`audio`, `json`). The
/// live list follows, and the interface is told at once when that's not what
/// the entry said (an upload failed and the files were kept after all); the
/// store's row follows with its next commit.
pub fn call_files(ctx: &Ctx, rel: &str, audio: bool, json: bool) {
    let rel = rel.replace('\\', "/");
    ctx.db.send(Change::CallFiles { path: rel.clone(), audio, json });
    let mut r = ctx.recent.lock().unwrap();
    let Some(c) = r.iter_mut().find(|c| c.path == rel) else { return };
    if (c.audio, c.json) == (audio, json) {
        return;
    }
    (c.audio, c.json) = (audio, json);
    drop(r);
    publish(&ctx.hub, ToClient::CallFiles { path: rel, audio, json });
}

/// Calls the interface's history list is given.
pub const HISTORY: usize = 300;
/// Lost calls the greeting gives: at most this many, lost in the last [`DROPPED_FOR_S`].
const DROPPED_KEPT: usize = 200;
const DROPPED_FOR_S: f64 = 30.0 * 60.0;

/// A call lost (`callDropped`): to the interfaces, and kept for the greeting.
fn call_dropped(ctx: &Ctx, d: DroppedCall) {
    {
        let mut l = ctx.dropped.lock().unwrap();
        l.push_front(d.clone());
        l.truncate(DROPPED_KEPT);
    }
    ctx.products.dropped(d.call_num);
    publish(&ctx.hub, ToClient::CallDropped(d));
}
/// Calls kept in the live list.
const RECENT_KEPT: usize = 500;

/// With the call store off: fill the live list with the newest calls already
/// on disk, in the background (a capture folder with years of calls takes a
/// while to walk). Calls concluded meanwhile stay in front.
pub fn load_recent(ctx: Arc<Ctx>) {
    let dir = PathBuf::from(&ctx.config.lock().unwrap().recording.capture_dir);
    let _ = std::thread::Builder::new().name("recent".into()).spawn(move || {
        let found = scan_recent(&dir, HISTORY);
        let mut r = ctx.recent.lock().unwrap();
        let known: std::collections::HashSet<String> = r.iter().map(|c| c.path.clone()).collect();
        r.extend(found.into_iter().filter(|c| !known.contains(&c.path)));
        r.truncate(RECENT_KEPT);
    });
}

/// The newest `limit` calls already on disk, by when their records were written.
fn scan_recent(dir: &Path, limit: usize) -> VecDeque<StoredCall> {
    let mut found: Vec<(SystemTime, PathBuf)> = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "json") {
                found.push((e.metadata().and_then(|m| m.modified()).unwrap_or(UNIX_EPOCH), p));
            }
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found
        .into_iter()
        .take(limit)
        .filter_map(|(_, p)| {
            let record = serde_json::from_str(&fs::read_to_string(&p).ok()?).ok()?;
            let rel = p.strip_prefix(dir).ok()?.with_extension("");
            let audio = ["wav", "m4a"].iter().any(|x| p.with_extension(x).exists());
            Some(StoredCall { path: rel.to_string_lossy().replace('\\', "/"), record, audio, json: true, products: Vec::new() })
        })
        .collect()
}

/// A read of the call store failed: a warning, but only a debug line when
/// the store is off (said once, at open), since every connection asks.
fn store_error(ctx: &Ctx, what: &str, e: &str) {
    if ctx.db.is_disabled() {
        log::debug!("{what}: {e}");
    } else {
        log::warn!("{what}: {e}");
    }
}

/// The `history` message: the newest calls ([`calls`]), and this run's lost lately.
pub fn history(ctx: &Ctx) -> ToClient {
    let page = calls(ctx, &CallsQuery { limit: Some(HISTORY), ..Default::default() });
    let since = crate::clock::unix_s() - DROPPED_FOR_S;
    let dropped = ctx.dropped.lock().unwrap().iter().take_while(|d| d.lost_at() >= since).cloned().collect();
    ToClient::History { entries: page.entries, next: page.next, dropped }
}

/// Calls by `q` (system, talkgroup, radio, time; paged by its cursor),
/// newest first: the one query behind `callsQuery`, the greeting's history,
/// `/api/v1/calls` and the plugins'. From the store, with the live list's
/// calls it hasn't committed yet merged in; with the store off (or
/// failing), from the live list alone, and the page's `error` says why.
pub fn calls(ctx: &Ctx, q: &CallsQuery) -> CallsPage {
    use trunk_app::calls::{page_of, with_live};
    let (systems, names) = match q.system.as_deref() {
        // (A name not the config's: no calls, rather than every system's.)
        Some(name) => (vec![ctx.db.system_id(name).unwrap_or(-1)], systems_for(&ctx.config.lock().unwrap(), name)),
        // (Talkgroup and radio numbers are a system's own: asked without one, each system's.)
        None if q.talkgroup.is_some() || q.unit.is_some() => (ctx.db.system_ids(), Vec::new()),
        None => (Vec::new(), Vec::new()),
    };
    // (The live list first: a call committed meanwhile is then in one or the other.)
    let live: Vec<StoredCall> = ctx.recent.lock().unwrap().iter().cloned().collect();
    if !ctx.db.indexes_calls() {
        let why = if ctx.db.is_disabled() { "the call store is off: only the recent calls" } else { "low-write mode keeps no call index: only the recent calls" };
        return CallsPage { error: Some(why.into()), ..page_of(&live, q, &names) };
    }
    // (A page walks one index: a radio's, or else a talkgroup's. Without it,
    // the recent calls rather than a walk through all of a system's.)
    if q.unit.is_some() && !ctx.db.indexes_radios() {
        return CallsPage { error: Some("the store doesn't index calls by radio (Setup → Data): only the recent calls".into()), ..page_of(&live, q, &names) };
    }
    if q.unit.is_none() && q.talkgroup.is_some() && !ctx.db.indexes_talkgroups() {
        return CallsPage { error: Some("the store doesn't index calls by talkgroup (Setup → Data): only the recent calls".into()), ..page_of(&live, q, &names) };
    }
    match ctx.db.calls(q, &systems) {
        Ok(stored) => with_live(stored, &live, q, &names),
        Err(e) => {
            store_error(ctx, "calls", &e);
            CallsPage { error: Some(format!("{e}: only the recent calls")), ..page_of(&live, q, &names) }
        }
    }
}

/// The plugins' `calls.query`: [`calls`]. (A weak hold on the context: the
/// plugins are part of it.)
fn plugin_calls(ctx: &Arc<Ctx>) -> crate::plugins::Calls {
    let ctx = Arc::downgrade(ctx);
    Arc::new(move |q| match ctx.upgrade() {
        Some(ctx) => calls(&ctx, q),
        None => CallsPage { error: Some("the recorder is stopping".into()), ..Default::default() },
    })
}

/// The plugins' `call.product`: [`crate::products::Products::take`].
fn plugin_products(ctx: &Arc<Ctx>) -> crate::plugins::Products {
    let ctx = Arc::downgrade(ctx);
    Arc::new(move |label, product| {
        if let Some(ctx) = ctx.upgrade() {
            ctx.products.take(&ctx, label, product);
        }
    })
}

/// What saves a plugin's `settings.save`: into its settings in the config, as an edit of the
/// application's own ([`crate::server::edit_config`]): saved, sent to every browser, and to the
/// plugin as its new settings.
fn plugin_saves(ctx: &Arc<Ctx>) -> crate::plugins::Saves {
    let ctx = Arc::downgrade(ctx);
    Arc::new(move |label, given| {
        let ctx = ctx.upgrade().ok_or("TRP is stopping")?;
        let (id, copy) = trunk_app::config::CopyId::parse(label);
        let mut keys: Vec<String> = Vec::new();
        let mut there = false;
        crate::server::edit_config(&ctx, |cfg| {
            let Some(c) = cfg.plugins.get_mut(id).and_then(|p| p.copy_mut(copy)) else { return };
            there = true;
            keys = crate::plugins::merge_settings(&mut c.settings, given);
        })?;
        if !there {
            return Err(format!("the config has no plugin \"{label}\""));
        }
        if !keys.is_empty() {
            crate::logging::plugin_note(label, trunk_app::log::Level::Info, &format!("saved its settings: {}", keys.join(", ")));
        }
        Ok(())
    })
}

/// `callsQuery`: [`calls`].
pub fn calls_query(ctx: &Ctx, id: Value, q: &CallsQuery) -> ToClient {
    ToClient::CallsResult { id, page: calls(ctx, q) }
}

/// System `name` and the names its sites had as systems of their own, which
/// older calls are recorded under.
pub fn systems_for(cfg: &Config, name: &str) -> Vec<String> {
    let old = cfg.systems.iter().find(|s| s.short_name == name).map(trunk_app::migrate::old_names).unwrap_or_default();
    std::iter::once(name.to_string()).chain(old).collect()
}

#[cfg(test)]
mod live_tests {
    use super::*;
    use crate::config::{AirspyGain, AirspyGains};
    use crate::sdr::Preset;
    use serde_json::json;

    /// Recording stopped and started again (Stop/Start, or a change in Setup that restarts it) is a
    /// new run on the same platform: its calls are numbered on from the last run's (#406). What the
    /// platform keeps past a run (the radio registry's tones, the plugins, the web) keeps calls by
    /// their numbers, so a run numbering from 1 again had a later call taken for an earlier one.
    #[test]
    fn a_run_started_again_numbers_its_calls_on() {
        let cfg = crate::protocol_tests::conventional_config();
        let dir = std::env::temp_dir().join(format!("trunk-pro-runs-{}", std::process::id()));
        let ctx = crate::protocol_tests::ctx(cfg.clone(), &dir);
        let first = run_session(&ctx, &cfg, Vec::new(), 1.75e12).unwrap();
        let a = [first.call_ids().next(), first.call_ids().next()];
        drop(first);
        let second = run_session(&ctx, &cfg, Vec::new(), 1.75e12).unwrap();
        let b = second.call_ids().next();
        assert!(a.iter().all(|&a| b > a), "the second run's first call {b} after the first's {a:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A source of kind `kind` with the keys in `v`.
    fn src(kind: &str, mut v: serde_json::Value) -> Source {
        v["type"] = kind.into();
        serde_json::from_value(v).unwrap()
    }

    /// A recorder recording `run` (no radios open: their controls to look at).
    fn recording(run: &Config, name: &str) -> (Arc<Ctx>, Vec<Arc<Control>>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("trunk-pro-live-{name}-{}", std::process::id()));
        let ctx = crate::protocol_tests::ctx(run.clone(), &dir);
        *ctx.run.lock().unwrap() = Some(run.clone());
        ctx.phase.lock().unwrap().phase = Phase::Running;
        let controls: Vec<Arc<Control>> = run.sources.iter().map(|_| Arc::default()).collect();
        ctx.lifecycle.lock().unwrap().recording = Some(Runner { stop: Arc::default(), threads: Vec::new(), controls: controls.clone() });
        (ctx, controls, dir)
    }

    /// While recording, a gain edit reaches the radio it names, wherever
    /// Setup has moved it since Start, and the run then has it: no restart.
    /// What waits for the next Start says so, edit after edit.
    #[test]
    fn live_edits_go_to_the_radio_they_name() {
        let rtl = |serial: &str, gain: f64| src("rtlsdr", json!({ "id": serial.parse::<u32>().unwrap(), "serial": serial, "centerHz": 851000000, "rateHz": 2400000, "gainDb": gain }));
        let run = Config { sources: vec![rtl("1", 30.0), rtl("2", 30.0)], ..Default::default() };
        let (ctx, controls, dir) = recording(&run, "rtl");
        let needs = |c: &Config| {
            ctx.restart_check(c);
            ctx.phase.lock().unwrap().restart_needed
        };
        // SN 2's gain, in the same edit as a name: applied to SN 2.
        let named = Config { sources: vec![rtl("1", 30.0), Source { name: "Roof".into(), ..rtl("2", 20.0) }], ..Default::default() };
        assert_eq!(ctx.live_sources(&run, &named), [(1, Some(Gain::Db(20.0)))]);
        assert_eq!((*controls[0].gain.lock().unwrap(), *controls[1].gain.lock().unwrap()), (None, Some(Gain::Db(20.0))));
        assert!(!needs(&named), "taken live: nothing waits");
        // Moved in Setup (that waits for the next Start), then SN 2's gain again: still SN 2's radio.
        let moved = Config { sources: vec![named.sources[1].clone(), rtl("1", 30.0)], ..Default::default() };
        assert!(needs(&moved));
        let lower = Config { sources: vec![Source { name: "Roof".into(), ..rtl("2", 10.0) }, rtl("1", 30.0)], ..Default::default() };
        assert_eq!(ctx.live_sources(&moved, &lower), [(0, Some(Gain::Db(10.0)))]);
        assert_eq!(*controls[1].gain.lock().unwrap(), Some(Gain::Db(10.0)), "the run's SN 2");
        assert!(*controls[0].gain.lock().unwrap() != Some(Gain::Db(10.0)));
        // Idle: nothing is held against the config.
        ctx.set_phase(Phase::Idle, None, false);
        assert!(!needs(&lower) && ctx.run.lock().unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Release / Resume reach the radio's controls while recording; a capture file or a stream
    /// can't be released, and nothing can be when not recording.
    /// A system switched while recording that's part of the run: told to the engine, and the run
    /// takes the switch, so nothing waits for a restart. One off at Start, turned on: the engine
    /// can't, so the run keeps it off and the restart banner says so.
    #[test]
    fn a_systems_switch_acts_live_while_recording() {
        let rtl = src("rtlsdr", json!({ "serial": "1", "centerHz": 851000000, "rateHz": 2400000 }));
        // (Ids as assign_system_ids gives them: what a switch finds its system by.)
        let system = |id: u32, name: &str, on: bool| -> trunk_app::config::System {
            serde_json::from_value(json!({ "id": id, "shortName": name, "enabled": on, "sites": [{ "controlChannelsHz": [851012500] }] })).unwrap()
        };
        let run = Config { sources: vec![rtl.clone()], systems: vec![system(1, "a", true), system(2, "b", false)], ..Default::default() };
        let (ctx, _, dir) = recording(&run, "switch");
        let (a, b) = (run.systems[0].id, run.systems[1].id);
        // The engine thread, as the session answers: "a" is the run's, "b" isn't.
        let (tx, rx) = mpsc::channel::<EngineCmd>();
        *ctx.engine.lock().unwrap() = Some(tx);
        let told = std::thread::spawn(move || {
            let mut told = Vec::new();
            while let Ok(EngineCmd::SystemEnabled { system, on, done }) = rx.recv() {
                told.push((system, on));
                let _ = done.send(if system == a { Ok(()) } else { Err("it isn't part of this recording".into()) });
            }
            told
        });
        let needs = |c: &Config| {
            ctx.restart_check(c);
            ctx.phase.lock().unwrap().restart_needed
        };
        let off = Config { systems: vec![system(1, "a", false), system(2, "b", false)], ..run.clone() };
        ctx.live_systems(&run, &off);
        assert!(!ctx.run.lock().unwrap().as_ref().unwrap().systems[0].enabled, "the run has it off");
        assert!(!needs(&off), "taken live: nothing waits");
        let both = Config { systems: off.systems.iter().map(|s| trunk_app::config::System { enabled: true, ..s.clone() }).collect(), ..off.clone() };
        ctx.live_systems(&off, &both);
        let now = ctx.run.lock().unwrap().clone().unwrap();
        assert!(now.systems[0].enabled && !now.systems[1].enabled, "a started; b, off at Start, waits");
        assert!(needs(&both), "b: the restart banner");
        *ctx.engine.lock().unwrap() = None;
        assert_eq!(told.join().unwrap(), [(a, false), (a, true), (b, true)]);
        // Not recording: nothing is told.
        ctx.lifecycle.lock().unwrap().recording = None;
        assert_eq!(ctx.set_system_enabled(a, false), Ok(false));
        // The command: a system by its id, saved; an id no system has, refused.
        ctx.switch_system(b, true).unwrap();
        assert_eq!(ctx.config.lock().unwrap().system_enabled(b), Some(true));
        assert!(ctx.switch_system(SystemId(99), true).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_radio_is_released_and_resumed_while_recording() {
        let run = Config {
            sources: vec![
                src("rtlsdr", json!({ "id": 1, "serial": "1", "centerHz": 851000000, "rateHz": 2400000 })),
                src("file", json!({ "id": 2, "path": "x.cu8", "centerHz": 851000000, "rateHz": 2400000, "realtime": true })),
            ],
            ..Default::default()
        };
        let (ctx, controls, dir) = recording(&run, "release");
        ctx.release_radio(SourceId(1), true).unwrap();
        assert!(controls[0].held());
        // (A gain tuned on a released radio would be scored on nothing.)
        let tune = crate::tune::start(&ctx, trunk_app::tune::TuneRequest { source: SourceId(1), ..Default::default() });
        assert!(tune.unwrap_err().contains("released"));
        ctx.release_radio(SourceId(1), false).unwrap();
        assert!(!controls[0].held());
        assert!(ctx.release_radio(SourceId(2), true).unwrap_err().contains("only a radio"));
        assert!(!controls[1].held());
        assert!(ctx.release_radio(SourceId(3), true).is_err(), "no such source");
        ctx.lifecycle.lock().unwrap().recording = None;
        assert_eq!(ctx.release_radio(SourceId(1), true), Err("not recording".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An Airspy's stages set by hand.
    fn manual(lna_step: u8, mixer_step: u8, vga_step: u8, agc: bool) -> Gain {
        AirspyGains { gain_mode: AirspyGain::Manual, lna_step, mixer_step, vga_step, agc, ..Default::default() }.gain()
    }

    #[test]
    fn a_gain_change_goes_live_when_the_radio_can_take_it() {
        let rtl = |gain: f64, agc: bool| src("rtlsdr", json!({ "serial": "1000", "centerHz": 453e6, "rateHz": 2.4e6, "gainDb": gain, "agc": agc, "ppm": 0 }));
        assert_eq!(live_gain(&rtl(33.8, false), &rtl(22.9, false)), Some(Gain::Db(22.9)));
        assert_eq!(live_gain(&rtl(33.8, false), &rtl(33.8, true)), Some(Gain::Agc), "an RTL-SDR's AGC, live");
        let named = trunk_app::config::Source { name: "Whip".into(), ..rtl(22.9, false) };
        assert_eq!(live_gain(&rtl(33.8, false), &named), Some(Gain::Db(22.9)), "named in the same edit: still live");
        let spy = |gain: u32| src("spyserver", json!({ "address": "pi:5555", "centerHz": 154e6, "rateHz": 2.5e6, "gain": gain }));
        assert_eq!(live_gain(&spy(14), &spy(9)), Some(Gain::Step(9)), "a SpyServer's gain step, live");
        let usrp = |gain: f64, agc: bool| src("usrp", json!({ "args": "", "antenna": "", "centerHz": 853e6, "rateHz": 8e6, "gainDb": gain, "agc": agc, "ppm": 0 }));
        assert_eq!(live_gain(&usrp(40.0, false), &usrp(30.0, false)), Some(Gain::Db(30.0)));
        assert_eq!(live_gain(&usrp(40.0, false), &usrp(40.0, true)), None, "USRP AGC waits for the start");
        let blade = |gain: f64, agc: bool| src("bladerf", json!({ "serial": "f12ce103", "centerHz": 857e6, "rateHz": 8e6, "gainDb": gain, "agc": agc }));
        assert_eq!(live_gain(&blade(30.0, false), &blade(42.0, false)), Some(Gain::Db(42.0)), "a bladeRF's gain, live");
        assert_eq!(live_gain(&blade(30.0, false), &blade(30.0, true)), None, "bladeRF AGC waits for the start");
        let air = |lna: u8| src("airspy", json!({ "serial": "", "centerHz": 852e6, "rateHz": 6e6, "gainMode": "manual", "lnaStep": lna, "ppm": 0 }));
        assert_eq!(live_gain(&air(10), &air(12)), Some(manual(12, 10, 10, false)), "an Airspy's LNA, live");
        let hydra = |agc: bool| src("hydrasdr", json!({ "serial": "", "centerHz": 852e6, "rateHz": 5e6, "gainMode": "manual", "agc": agc, "vgaStep": 7 }));
        assert_eq!(live_gain(&hydra(false), &hydra(true)), Some(manual(0, 0, 7, true)), "a HydraSDR's AGC, live");
        assert_eq!(live_gain(&air(10), &hydra(false)), None, "an Airspy and a HydraSDR are other radios");
        let hackrf = |lna: u16, amp: bool| src("hackrf", json!({ "serial": "", "centerHz": 852e6, "rateHz": 8e6, "lnaDb": lna, "vgaDb": 20, "amp": amp }));
        let g = live_gain(&hackrf(16, false), &hackrf(24, true));
        assert_eq!(g, Some(Gain::Stages(hackrf_stages(24, 20, true))), "a HackRF's stages, live");
        assert_eq!(g.unwrap().to_string(), "AMP on · LNA 24 · VGA 20");
        assert_eq!(manual(0, 0, 7, true).to_string(), "AGC · VGA 7");
        // SoapySDR: its whole gain, overall and elements by their own names (the tuner's trials, and back).
        let soapy = |gain: Option<f64>, gains: serde_json::Value| src("soapy", json!({ "args": "driver=remote,remote:driver=airspy", "centerHz": 852e6, "rateHz": 10e6, "agc": false, "gainDb": gain, "gains": gains }));
        let whole = |gain: Option<f64>, gains: serde_json::Value| Gain::Soapy(SoapyGain::new(gain, &serde_json::from_value(gains).unwrap()).unwrap());
        assert_eq!(live_gain(&soapy(Some(31.0), json!({})), &soapy(Some(25.0), json!({}))), Some(whole(Some(25.0), json!({}))), "its overall gain, live");
        let trial = json!({ "LNA": 9, "MIXER": 6, "TIA": 10 });
        assert_eq!(live_gain(&soapy(Some(31.0), json!({})), &soapy(Some(31.0), trial.clone())), Some(whole(Some(31.0), trial.clone())), "its elements, by name");
        assert_eq!(live_gain(&soapy(Some(31.0), json!({})), &soapy(Some(31.0), json!({}))), Some(whole(Some(31.0), json!({}))), "as it was: the overall gain alone, so a trial's elements are filled again");
        assert_eq!(live_gain(&soapy(Some(31.0), json!({})), &soapy(Some(20.0), json!({ "LNA": 9 }))), Some(whole(Some(20.0), json!({ "LNA": 9 }))), "both at once");
        assert_eq!(live_gain(&soapy(None, json!({ "LNA": 9, "IFGR": 40 })), &soapy(None, json!({ "LNA": 11, "IFGR": 30 }))), Some(whole(None, json!({ "LNA": 11, "IFGR": 30 }))), "elements alone");
        assert_eq!(live_gain(&soapy(None, json!({ "LNA": 9 })), &soapy(None, json!({}))), None, "no overall gain: an element dropped can't be put back live");
        assert_eq!(live_gain(&soapy(Some(31.0), json!({})), &soapy(None, json!({ "LNA": 9 }))), None, "nor the overall gain");
        let long = json!({ "AN_ELEMENT_NAMED_TOO_LONG": 1 });
        assert_eq!(live_gain(&soapy(Some(31.0), json!({})), &soapy(Some(31.0), long)), None, "a name a gain can't carry waits");
        assert_eq!(whole(Some(31.0), trial).to_string(), "31 dB · LNA 9 · MIXER 6 · TIA 10");
    }

    #[test]
    fn anything_besides_the_gain_waits_for_the_start() {
        let rtl_at = |center: f64, gain: f64| src("rtlsdr", json!({ "serial": "1000", "centerHz": center, "rateHz": 2.4e6, "gainDb": gain, "ppm": 0 }));
        assert_eq!(live_gain(&rtl_at(453e6, 33.8), &rtl_at(460e6, 22.9)), None, "a retune with it");
        let air_at = |center: f64| src("airspy", json!({ "serial": "", "centerHz": center, "rateHz": 6e6, "gainMode": "manual", "lnaStep": 10, "ppm": 0 }));
        assert_eq!(live_gain(&air_at(852e6), &air_at(853e6)), None, "an Airspy retune waits");
        let rtl = src("rtlsdr", json!({ "serial": "", "centerHz": 453e6, "rateHz": 2.4e6, "gainDb": 30, "ppm": 0 }));
        assert_eq!(live_gain(&rtl, &air_at(852e6)), None, "another kind of radio");
    }

    #[test]
    fn several_airspys_each_take_their_own_gain() {
        let air = |serial: &str, lna: u8| src("airspy", json!({ "id": serial.as_bytes()[0] - b'A' + 1, "serial": serial, "centerHz": 852e6, "rateHz": 6e6, "gainMode": "manual", "lnaStep": lna, "ppm": 0 }));
        let lin = |serial: &str, step: u8| src("airspy", json!({ "id": serial.as_bytes()[0] - b'A' + 1, "serial": serial, "centerHz": 852e6, "rateHz": 6e6, "gainMode": "linearity", "gainStep": step, "ppm": 0 }));
        let cfg = |sources: Vec<Source>| Config { sources, ..Default::default() };
        let old = cfg(vec![air("A1", 10), air("B2", 10), air("C3", 10)]);
        let (ctx, controls, dir) = recording(&old, "airspy");
        let pending = |i: usize| *controls[i].gain.lock().unwrap();
        // The second's LNA: only it.
        let one = ctx.live_sources(&old, &cfg(vec![air("A1", 10), air("B2", 14), air("C3", 10)]));
        assert_eq!(one, vec![(1, Some(manual(14, 10, 10, false)))]);
        assert_eq!((pending(0), pending(2)), (None, None), "the others are left alone");
        controls[1].take();
        // Three in one save, one of them to another mode: each its own (B2 back to 10 from the 14 it took).
        let now = cfg(vec![lin("A1", 18), air("B2", 10), air("C3", 6)]);
        let two = ctx.live_sources(&cfg(vec![air("A1", 10), air("B2", 14), air("C3", 10)]), &now);
        assert_eq!(two.len(), 3);
        assert_eq!(pending(0), Some(Gain::Preset(Preset::Linearity, 18)));
        assert_eq!(pending(1), Some(manual(10, 10, 10, false)));
        assert_eq!(pending(2), Some(manual(6, 10, 10, false)));
        (controls[0].take(), controls[1].take(), controls[2].take());
        // Two swapped in Setup: the same radios, nothing to set (the swap waits for the start).
        let swapped = cfg(vec![air("B2", 10), lin("A1", 18), air("C3", 6)]);
        assert!(ctx.live_sources(&now, &swapped).is_empty());
        assert!((0..3).all(|i| pending(i).is_none()));
        // One added: it waits for the start; a gain beside it is still set at once.
        let added = cfg(vec![air("B2", 10), lin("A1", 12), air("C3", 6), air("D4", 10)]);
        assert_eq!(ctx.live_sources(&swapped, &added), vec![(1, Some(Gain::Preset(Preset::Linearity, 12))), (3, None)]);
        assert_eq!(pending(0), Some(Gain::Preset(Preset::Linearity, 12)), "A1, wherever Setup has it");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A recorder context for tests: one system, `ohmarcs`, with one site named
/// `ohmarcs-butler`, recording under `capture_dir`.
#[cfg(test)]
pub fn test_ctx(capture_dir: &Path) -> Arc<Ctx> {
    crate::protocol_tests::ctx(test_config(capture_dir), capture_dir)
}

/// As [`test_ctx`], with the call store at `store`, opened as the app opens
/// it: off if it cannot be opened.
#[cfg(test)]
pub fn test_ctx_with_store(capture_dir: &Path, store: &Path) -> Arc<Ctx> {
    crate::protocol_tests::ctx_with(test_config(capture_dir), capture_dir, |_| crate::db::Db::open_or_off(store, std::time::Duration::from_secs(1), 0))
}

/// As [`test_ctx`], committing the call store every `batch`.
#[cfg(test)]
pub fn test_ctx_with_batch(capture_dir: &Path, batch: std::time::Duration) -> Arc<Ctx> {
    let name = format!("ctx-batch-{}", capture_dir.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned()));
    crate::protocol_tests::ctx_with(test_config(capture_dir), capture_dir, |_| crate::db::Db::for_test_with_batch(&name, batch).0)
}

#[cfg(test)]
fn test_config(capture_dir: &Path) -> Config {
    let mut cfg = Config::default();
    cfg.recording.capture_dir = capture_dir.display().to_string();
    cfg.systems = vec![trunk_app::config::System::one_site(
        "ohmarcs",
        trunk_app::config::Site { name: "ohmarcs-butler".into(), ..Default::default() },
    )];
    cfg
}

#[cfg(test)]
mod finish_tests {
    use super::*;

    #[test]
    fn a_finished_call_is_in_history_and_pages() {
        let dir = crate::db::TestDir::new("finish");
        let ctx = test_ctx(&dir);
        let names = trunk_app::migrate::old_names(&ctx.config.lock().unwrap().systems[0]);
        assert_eq!(names, ["ohmarcs-butler"]);
        let r = crate::db::row::tests::record(9179, 1_700_000_000_000);
        let rel = "ohmarcs/2026/10/26/9179-1700000000_851350000";
        let entry = index_call(&ctx, None, rel, &r, true, true);
        ctx.db.flush().unwrap();
        let ToClient::History { entries, .. } = history(&ctx) else { panic!() };
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0], entry, "the entry on the wire is the entry in the store");
        let page = calls(&ctx, &CallsQuery::default());
        assert_eq!((page.entries.len(), page.next), (1, None));
        // The writer tells the interface when the files kept are not what the entry said.
        let mut heard = ctx.hub.subscribe();
        call_files(&ctx, rel, false, true);
        ctx.db.flush().unwrap();
        let out = heard.try_recv().expect("a callFiles message");
        let text = crate::server::text_for(&out, true).expect("text");
        let m: Value = serde_json::from_str(&text).unwrap();
        assert_eq!((m["type"].as_str(), m["path"].as_str(), m["audio"].as_bool()), (Some("callFiles"), Some(rel), Some(false)));
    }
}

#[cfg(test)]
mod names_tests {
    use super::*;
    use trunk_core::trunk::{read_unit_names, OriginKind};

    /// A list loaded and a row edited: kept with where each row came from
    /// (the recorder's time), in the store and in the names the dashboard
    /// answers with; a radio named by hand names it at once, ahead of a pattern.
    #[test]
    fn names_are_kept_with_their_origins_and_name_at_once() {
        let dir = crate::db::TestDir::new("names");
        let ctx = test_ctx(&dir.join("capture"));
        // (A system being recorded: the dashboard names its radios.)
        ctx.config.lock().unwrap().systems[0].sites[0].control_channels_hz = vec![851_012_500.0];
        let oh = system_named(&ctx, "ohmarcs").unwrap();
        let before = origin_now();
        set_names(&ctx, oh, trunk_core::trunk::parse_rows("Decimal,Alpha Tag\n101,Fire\n102,EMS\n"), Some(Origin { kind: OriginKind::RadioReference, ..Default::default() })).unwrap();
        let at = |n: usize| ctx.names.lock().unwrap()[&oh].talkgroups[n].origin.clone().unwrap();
        assert!(at(0).kind == OriginKind::RadioReference && at(0).at >= before, "the recorder's time: {:?}", at(0));
        set_talkgroup(&ctx, oh, 102, TalkgroupEdit { alpha_tag: Some("EMS 2".into()), ..Default::default() }).unwrap();
        assert_eq!((at(0).kind, at(1).kind), (OriginKind::RadioReference, OriginKind::Edited));
        assert_eq!(ctx.shared.names.lock().unwrap().tg(oh, 102).map(|t| t.alpha_tag), Some("EMS 2".into()));
        set_names(&ctx, oh, read_unit_names("/^7(\\d{3})$/,Medic $1\n").unit_names, Some(Origin { name: "units.csv".into(), ..Default::default() })).unwrap();
        assert_eq!(ctx.shared.names.lock().unwrap().unit(oh, 7042).as_deref(), Some("Medic 042"));
        let mut told = ctx.hub.subscribe();
        set_unit_name(&ctx, oh, 7042, "Bus 14".into()).unwrap();
        assert!(told.try_recv().is_ok(), "unitNameEdited, to every browser");
        assert_eq!(ctx.shared.names.lock().unwrap().unit(oh, 7042).as_deref(), Some("Bus 14"), "named at once, ahead of the pattern");
        ctx.db.flush().unwrap();
        let cfg = ctx.config.lock().unwrap().clone();
        assert_eq!(kept::load_names(&ctx.db, &cfg), *ctx.names.lock().unwrap(), "kept as held");
        set_unit_name(&ctx, oh, 7042, String::new()).unwrap();
        assert_eq!(ctx.shared.names.lock().unwrap().unit(oh, 7042).as_deref(), Some("Medic 042"), "its own taken out: the pattern's again");
        assert!(system_named(&ctx, "../x").is_err(), "a name no system has");
    }
}

#[cfg(test)]
mod live_list_tests {
    use super::*;

    /// With the call store off, the live list still answers `history`, and a
    /// call's kept files are told at once (not at the store's next commit).
    #[test]
    fn the_live_list_answers_without_the_store() {
        let dir = crate::db::TestDir::new("live-off");
        let store = dir.join("trunk-pro.sqlite");
        crate::db::seed_unopenable(&store);
        let ctx = test_ctx_with_store(&dir.join("capture"), &store);
        assert!(ctx.db.is_disabled());
        let r = crate::db::row::tests::record(9179, 1_700_000_000_000);
        let rel = "ohmarcs/2026/10/26/9179-1700000000_851350000";
        let entry = index_call(&ctx, None, rel, &r, true, true);
        let ToClient::History { entries, .. } = history(&ctx) else { panic!() };
        assert_eq!(entries, [entry]);
        let mut heard = ctx.hub.subscribe();
        call_files(&ctx, rel, false, true);
        assert!(heard.try_recv().is_ok(), "callFiles is sent at once");
        call_files(&ctx, rel, false, true);
        assert!(heard.try_recv().is_err(), "and not again when nothing changed");
    }
}

#[cfg(test)]
mod pending_tests {
    use super::*;

    #[test]
    fn history_shows_a_call_before_its_batch_commits() {
        let dir = crate::db::TestDir::new("hist-pending");
        let ctx = test_ctx_with_batch(&dir, std::time::Duration::from_secs(60));
        let r = crate::db::row::tests::record(9179, 1_700_000_000_000);
        ctx.db.send(crate::db::Change::Meta { key: "warm".into(), value: "1".into() });
        ctx.db.flush().unwrap();
        let entry = index_call(&ctx, None, "ohmarcs/pending", &r, true, true);
        let ToClient::History { entries, .. } = history(&ctx) else { panic!() };
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0], entry);
        ctx.db.flush().unwrap();
        let ToClient::History { entries, .. } = history(&ctx) else { panic!() };
        assert_eq!(entries.len(), 1, "no duplicate once committed");
    }

    #[test]
    fn history_is_newest_first_across_pending_and_committed() {
        let dir = crate::db::TestDir::new("hist-merge");
        let ctx = test_ctx_with_batch(&dir, std::time::Duration::from_secs(60));
        let old = crate::db::row::tests::record(1, 1000);
        let new = crate::db::row::tests::record(1, 2000);
        index_call(&ctx, None, "ohmarcs/old", &old, true, true);
        ctx.db.flush().unwrap();
        index_call(&ctx, None, "ohmarcs/new", &new, true, true);
        let ToClient::History { entries, .. } = history(&ctx) else { panic!() };
        let paths: Vec<_> = entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["ohmarcs/new", "ohmarcs/old"]);
    }
}

#[cfg(test)]
mod calls_query_tests {
    use super::*;

    #[test]
    fn calls_query_honours_old_system_names() {
        let dir = crate::db::TestDir::new("cq");
        let ctx = test_ctx(&dir);
        let mut r = crate::db::row::tests::record(1, 1000);
        r.short_name = "ohmarcs-butler".into();
        index_call(&ctx, None, "ohmarcs-butler/x", &r, true, true);
        ctx.db.flush().unwrap();
        let q = CallsQuery { system: Some("ohmarcs".into()), ..Default::default() };
        assert_eq!(calls(&ctx, &q).entries.len(), 1);
    }

    #[test]
    fn calls_query_clamps_the_limit() {
        let dir = crate::db::TestDir::new("cq2");
        let ctx = test_ctx(&dir);
        for i in 0..501 {
            let r = crate::db::row::tests::record(1, 1000 + i);
            index_call(&ctx, None, &format!("ohmarcs/{i}"), &r, true, true);
        }
        ctx.db.flush().unwrap();
        let page = calls(&ctx, &CallsQuery { limit: Some(9999), ..Default::default() });
        assert_eq!((page.entries.len(), page.next.is_some()), (500, true));
        let page = calls(&ctx, &CallsQuery { limit: Some(0), ..Default::default() });
        assert_eq!((page.entries.len(), page.next.is_some()), (1, true));
        let ToClient::CallsResult { id, page } = calls_query(&ctx, serde_json::json!(3), &CallsQuery::default()) else { panic!() };
        assert_eq!((id, page.entries.len()), (serde_json::json!(3), 100));
    }

    /// A system renamed while it records: the run's calls still file under
    /// its id (the run goes by the name it had at Start), and its names stay
    /// its own under the new name; the old name is nobody's.
    #[test]
    fn a_rename_while_recording_keeps_the_systems_calls_and_names() {
        let dir = crate::db::TestDir::new("cq-rename");
        let ctx = crate::protocol_tests::ctx_with(test_config(&dir), &dir, |_| crate::db::Db::for_test_with_batch("cq-rename", Duration::from_millis(10)).0);
        let id = system_named(&ctx, "ohmarcs").unwrap();
        set_names(&ctx, id, trunk_core::trunk::parse_rows("Decimal,Alpha Tag\n101,Fire\n"), None).unwrap();
        let mut cfg = ctx.config.lock().unwrap().clone();
        cfg.systems[0].short_name = "renamed".into();
        *ctx.config.lock().unwrap() = cfg.clone();
        ctx.config_changed(&cfg);
        // (Its record still says the name the run began with.)
        let r = crate::db::row::tests::record(7, 1000);
        assert_eq!(r.short_name, "ohmarcs");
        index_call(&ctx, Some(id), "ohmarcs/a", &r, true, true);
        index_call(&ctx, None, "ohmarcs/b", &r, true, true);
        ctx.db.flush().unwrap();
        assert_eq!(ctx.db.count(&format!("select count(*) from calls where system_id = {id}")), 1, "filed under its id; one by the old name alone is nobody's");
        assert_eq!(system_named(&ctx, "renamed"), Ok(id));
        assert!(system_named(&ctx, "ohmarcs").is_err());
        assert_eq!(ctx.names.lock().unwrap()[&id].talkgroups.len(), 1, "its names went with it");
    }

    /// Without the radio or talkgroup index, a radio's or talkgroup's list
    /// is its recent calls, and says so; with them, the store's.
    #[test]
    fn without_an_index_a_list_is_the_recent_calls() {
        let dir = crate::db::TestDir::new("cq-indexes");
        let storage = trunk_app::config::StorageSettings { radio_index: false, talkgroup_index: false, ..Default::default() };
        let ctx = crate::protocol_tests::ctx_with(test_config(&dir), &dir, |_| crate::db::Db::from_settings(&storage, &dir));
        let r = crate::db::row::tests::record(7, 1000);
        index_call(&ctx, None, "ohmarcs/a", &r, true, true);
        ctx.db.flush().unwrap();
        let by_tg = calls(&ctx, &CallsQuery { talkgroup: Some(7), ..Default::default() });
        assert!(by_tg.error.as_deref().is_some_and(|e| e.contains("by talkgroup")), "{:?}", by_tg.error);
        assert_eq!(by_tg.entries.len(), 1, "the recent call");
        let by_unit = calls(&ctx, &CallsQuery { unit: Some(r.src_list[0].src), ..Default::default() });
        assert!(by_unit.error.as_deref().is_some_and(|e| e.contains("by radio")), "{:?}", by_unit.error);
        assert_eq!(calls(&ctx, &CallsQuery::default()).error, None, "every call: by time, always indexed");
    }

    #[test]
    fn an_empty_answer_has_no_next() {
        let dir = crate::db::TestDir::new("cq3");
        let ctx = test_ctx(&dir);
        let page = calls(&ctx, &CallsQuery::default());
        assert_eq!((page.entries.len(), page.next, page.error), (0, None, None));
    }

    /// A store from a newer build is refused: the recorder starts with the
    /// store off, and every call-store message answers from the live list.
    #[test]
    fn a_store_that_cannot_be_opened_leaves_the_recorder_running() {
        let dir = crate::db::TestDir::new("store-off");
        let store = dir.join("trunk-pro.sqlite");
        crate::db::seed_unopenable(&store);
        let ctx = test_ctx_with_store(&dir.join("capture"), &store);
        assert!(ctx.db.is_disabled());
        let ToClient::History { entries, .. } = history(&ctx) else { panic!() };
        assert!(entries.is_empty());
        let r = crate::db::row::tests::record(1, 1000);
        index_call(&ctx, None, "ohmarcs/x", &r, true, true);
        call_files(&ctx, "ohmarcs/x", false, true);
        ctx.db.flush().unwrap();
        // (The live list answers: the calls since the recorder started.)
        let page = calls(&ctx, &CallsQuery::default());
        assert_eq!((page.entries.len(), page.next), (1, None));
        assert!(page.error.is_some_and(|e| e.contains("only the recent calls")), "and says why it's only those");
    }
}

#[cfg(test)]
mod folder_tests {
    use super::*;

    /// A call the recordings folder can't take: the folder says why, counts
    /// its file, and the call isn't listed as saved; once the folder takes
    /// files again, the next call is saved and listed.
    #[test]
    fn a_call_the_recordings_folder_cant_take_is_counted_and_not_listed() {
        let root = std::env::temp_dir().join(format!("trunk-pro-finish-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("calls");
        let ctx = test_ctx(&dir);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&root).unwrap();
        fs::write(&dir, b"in the way").unwrap();
        ctx.folders.recordings.set_path(&dir);
        let rules = FileRules { archive_wav: true, archive_m4a: false, call_log: true, archive_files_on_failure: true };
        let call = |n: u32| Finish { rel: format!("ohmarcs/2026/11/22/{n}-1"), call: Default::default(), system_id: None, wav: b"RIFF".to_vec(), cleaning: None, frames: None, record: Default::default(), rules, data_only: false };
        let (told, said) = mpsc::channel();
        finish_one(&ctx, &dir, None, call(1), None, &told);
        let r = ctx.folders.report();
        assert_eq!((r[0]["ok"].as_bool(), r[0]["why"].as_str(), r[0]["lost"].as_u64()), (Some(false), Some("Not a folder"), Some(1)));
        assert!(ctx.recent.lock().unwrap().is_empty(), "not listed as a call kept");
        assert!(matches!(said.try_recv(), Ok(EngineCmd::Lost(l)) if l.why == NotSaved::WriteFailed && l.detail.is_some()), "lost, and says why");
        fs::remove_file(&dir).unwrap();
        finish_one(&ctx, &dir, None, call(2), None, &told);
        assert!(matches!(said.try_recv(), Ok(EngineCmd::Saved { bytes: 4, .. })), "saved once its audio is");
        assert_eq!(ctx.folders.report()[0]["ok"], true);
        assert!(dir.join("ohmarcs/2026/11/22/2-1.wav").exists() && dir.join("ohmarcs/2026/11/22/2-1.json").exists());
        assert_eq!(ctx.recent.lock().unwrap().len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    /// A talkgroup's calls are all finished by the same thread, so one can't be
    /// stored or sent to the plugins before a call said ahead of it on that
    /// talkgroup; the talkgroups are still spread over the threads.
    #[test]
    fn a_talkgroups_calls_are_finished_by_one_thread() {
        for n in 1..=3 {
            for (system, tg) in [(0, 74), (0, 2030), (1, 2030), (0, 21851), (2, 34020)] {
                let t = finisher_for(system, tg, n);
                assert!(t < n);
                assert_eq!(t, finisher_for(system, tg, n));
            }
        }
        let used: std::collections::BTreeSet<usize> = (2030..2036).map(|tg| finisher_for(0, tg, 3)).collect();
        assert_eq!(used.len(), 3);
        assert_eq!(finisher_for(0, 2030, 0), 0);
    }

    /// The finish threads take FINISH_CAP calls between them. Full past FINISH_WAIT, a call is finished
    /// by the engine itself, unless its talkgroup has calls waiting, which it would get ahead of.
    #[test]
    fn behind_a_talkgroups_calls_are_still_finished_in_order() {
        let mut w = FinishWaiting::default();
        let (busy, quiet) = ((0, 2030), (0, 74));
        for _ in 0..FINISH_CAP {
            assert_eq!(w.admit(busy, false), Admit::Queue);
        }
        assert_eq!(w.admit(quiet, false), Admit::Wait, "full: it waits for a place");
        assert_eq!(w.admit(quiet, true), Admit::Here, "none of its talkgroup's wait: finished here, in order");
        assert_eq!(w.admit(busy, true), Admit::Queue, "after its talkgroup's calls, past the cap");
        assert_eq!(w.total, FINISH_CAP + 1);
        for _ in 0..=FINISH_CAP {
            w.done(busy);
        }
        assert!(w.by.is_empty() && w.total == 0);
        assert_eq!(w.admit(quiet, false), Admit::Queue);
    }
}

#[cfg(test)]
mod audio_tests {
    use super::*;

    /// A call is saved once its audio is on disk: with its .m4a failing, as its WAV; with the WAV
    /// failing too, not at all (lost, not listed, not told as concluded, its JSON gone).
    #[test]
    fn a_call_is_saved_only_with_its_audio() {
        let dir = crate::db::TestDir::new("finish-audio");
        let ctx = test_ctx(&dir);
        ctx.folders.recordings.set_path(&dir);
        let rules = FileRules { archive_wav: false, archive_m4a: true, call_log: true, archive_files_on_failure: true };
        let call = |n: u32| Finish { rel: format!("ohmarcs/2026/11/29/{n}-1"), call: Default::default(), system_id: None, wav: b"RIFF".to_vec(), cleaning: None, frames: None, record: Default::default(), rules, data_only: false };
        // (An encoder that isn't there.)
        let encoder = (plugins::Encoder::Ffmpeg(PathBuf::from("/nonexistent/ffmpeg")), 64);
        let (told, said) = mpsc::channel();
        finish_one(&ctx, &dir, None, call(1), Some(&encoder), &told);
        assert!(dir.join("ohmarcs/2026/11/29/1-1.wav").exists(), "the WAV is its audio then");
        assert!(matches!(said.try_recv(), Ok(EngineCmd::Saved { bytes: 4, .. })));
        assert_eq!(ctx.recent.lock().unwrap().len(), 1);
        // The WAV's place taken by a folder: it can't be written there either.
        fs::create_dir_all(dir.join("ohmarcs/2026/11/29/2-1.wav")).unwrap();
        finish_one(&ctx, &dir, None, call(2), Some(&encoder), &told);
        assert!(matches!(said.try_recv(), Ok(EngineCmd::Lost(l)) if l.why == NotSaved::WriteFailed && l.detail.is_some()));
        assert!(said.try_recv().is_err(), "and not saved as well");
        assert_eq!(ctx.recent.lock().unwrap().len(), 1, "not listed");
        assert!(!dir.join("ohmarcs/2026/11/29/2-1.json").exists(), "its JSON doesn't make a call of it");
    }

    /// A digital call's vocoder frames go to disk with it for a plugin that takes them, and the plugin is
    /// told where; not an analog call's (it has none), nor for a plugin that didn't ask.
    #[cfg(unix)]
    #[test]
    fn frames_are_written_for_a_plugin_that_takes_them() {
        use std::os::unix::fs::PermissionsExt;
        use trunk_recorder_plugin::{CallFrame, Codec, FrameKind, VoiceFrame};
        let frame = VoiceFrame { codec: Codec::Imbe, bits: vec![1; 88], e0: 0, errs: 2, erased: false, kind: FrameKind::Voice, tone: None, lost: None, air: None };
        let frames: Vec<CallFrame> = (0..3).map(|k| CallFrame { pos_ms: k * 20, unit: 7, frame: frame.clone() }).collect();
        for asks in [true, false] {
            let dir = crate::db::TestDir::new(if asks { "finish-frames" } else { "finish-no-frames" });
            let ctx = test_ctx(&dir);
            ctx.folders.recordings.set_path(&dir);
            let (exe, got) = (dir.join("taker"), dir.join("got.jsonl"));
            let formats = if asks { r#""frames""# } else { "" };
            let manifest = format!(r#"{{"id":"taker","name":"Taker","version":"1.0.0","api":2,"subscribe":["call.concluded"],"audio_formats":[{formats}]}}"#);
            fs::write(&exe, format!("#!/bin/sh\nif [ \"$1\" = --describe ]; then echo '{manifest}'; exit 0; fi\necho '{{\"type\":\"ready\"}}'\ncat >> '{}'\n", got.display())).unwrap();
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
            let mut cfg = ctx.config.lock().unwrap().clone();
            cfg.systems[0].sites[0].control_channels_hz = vec![851_350_000.0];
            cfg.plugins = serde_json::from_value(serde_json::json!({ "taker": { "path": exe, "copies": [{ "id": 1, "enabled": true }] } })).unwrap();
            ctx.plugins.start(&cfg, plugin_calls(&ctx), plugin_saves(&ctx), plugin_products(&ctx));
            let host = ctx.plugins.host().expect("it runs");
            assert_eq!(host.topics().frames.contains(&cfg.systems[0].id), asks, "the engine keeps them only when asked");
            drop(host);
            let rules = FileRules { archive_wav: true, archive_m4a: false, call_log: true, archive_files_on_failure: true };
            let (told, _said) = mpsc::channel();
            for (n, frames) in [(1, Some(frames.clone())), (2, None)] {
                let f = Finish { rel: format!("ohmarcs/2026/12/25/{n}-1"), call: Default::default(), system_id: None, wav: b"RIFF".to_vec(), cleaning: None, frames, record: trunk_recorder_plugin::CallRecord { short_name: "ohmarcs".into(), system_id: cfg.systems[0].id.0, ..Default::default() }, rules, data_only: false };
                finish_one(&ctx, &dir, None, f, None, &told);
            }
            let lines = || fs::read_to_string(&got).unwrap_or_default();
            let t0 = Instant::now();
            while lines().matches("call.concluded").count() < 2 && t0.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(10));
            }
            let sent: Vec<serde_json::Value> = lines().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
            let hello = sent.iter().find(|m| m["type"] == "hello").unwrap();
            assert_eq!(hello["audio_formats"], if asks { serde_json::json!(["wav", "frames"]) } else { serde_json::json!(["wav"]) });
            let files: Vec<&serde_json::Value> = sent.iter().filter(|m| m["type"] == "call.concluded").map(|m| &m["files"]).collect();
            let at = dir.join("ohmarcs/2026/12/25/1-1.frames.jsonl");
            assert_eq!((files.len(), files[0]["frames"].as_str()), (2, asks.then(|| at.to_str().unwrap())));
            assert_eq!(fs::read_to_string(&at).ok(), asks.then(|| CallFrame::to_jsonl(&frames)));
            assert!(files[1].get("frames").is_none() && !dir.join("ohmarcs/2026/12/25/2-1.frames.jsonl").exists(), "analog");
            ctx.plugins.stop(Duration::from_secs(1));
        }
    }

    /// Plugins restarted again before the restart under way is done (two edits in Setup, or one turned
    /// off and on): never two processes of one at once, as they share its data folder, and what was
    /// queued for one that hadn't started yet still reaches it.
    #[cfg(unix)]
    #[test]
    fn plugins_restarted_twice_never_overlap_nor_lose_events() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::db::TestDir::new("restarted-twice");
        let ctx = test_ctx(&dir);
        let (exe, did) = (dir.join("slow"), dir.join("did"));
        let manifest = r#"{"id":"slow","name":"Slow","version":"1.0.0","api":2,"subscribe":["log"]}"#;
        // (It takes a while to stop, as one finishing an upload does.)
        fs::write(&exe, format!("#!/bin/sh\nif [ \"$1\" = --describe ]; then echo '{manifest}'; exit 0; fi\necho start >> '{0}'\necho '{{\"type\":\"ready\"}}'\ngrep --line-buffered -o 'restart-test: [a-z]*' >> '{0}'\nsleep 1\necho end >> '{0}'\n", did.display())).unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        let mut on = ctx.config.lock().unwrap().clone();
        on.plugins = serde_json::from_value(serde_json::json!({ "slow": { "path": exe, "copies": [{ "id": 1, "enabled": true }] } })).unwrap();
        let mut off = on.clone();
        off.plugins.get_mut("slow").unwrap().copies[0].enabled = false;
        let lines = || fs::read_to_string(&did).unwrap_or_default().lines().map(String::from).collect::<Vec<_>>();
        let until = |what: &str, n: usize| {
            let t0 = Instant::now();
            while lines().iter().filter(|l| *l == what).count() < n && t0.elapsed() < Duration::from_secs(15) {
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let say = |what: &str| crate::logging::text(trunk_app::log::Level::Warning, "info", &format!("restart-test: {what}"));
        ctx.plugins.start(&on, plugin_calls(&ctx), plugin_saves(&ctx), plugin_products(&ctx));
        until("start", 1);
        ctx.plugins.reload(&on);
        say("between");
        ctx.plugins.reload(&on);
        say("after");
        until("restart-test: after", 1);
        // Off, and on again while it's still stopping.
        ctx.plugins.reload(&off);
        ctx.plugins.reload(&on);
        say("again");
        until("restart-test: again", 1);
        ctx.plugins.stop(Duration::from_secs(5));
        let did = lines();
        let runs: Vec<&str> = did.iter().map(String::as_str).filter(|l| ["start", "end"].contains(l)).collect();
        assert!(runs.chunks(2).all(|r| r == ["start", "end"]), "one at a time: {did:?}");
        let said: Vec<&str> = did.iter().filter_map(|l| l.strip_prefix("restart-test: ")).collect();
        // (One said as they're swapped may reach both.)
        assert!(["between", "after", "again"].iter().all(|w| said.contains(w)), "{did:?}");
    }

    /// An .m4a is made from the call's cleaned audio, if it has some, else from its WAV; the WAV is as
    /// recorded either way, in place of an .m4a that can't be made too.
    #[cfg(unix)]
    #[test]
    fn an_m4a_is_made_from_the_cleaned_audio() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::db::TestDir::new("finish-cleaned");
        let ctx = test_ctx(&dir);
        ctx.folders.recordings.set_path(&dir);
        // (An encoder that writes what it's given: its output is ffmpeg's last argument.)
        let script = |name: &str, body: &str| {
            let p = dir.join(name);
            fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
            (plugins::Encoder::Ffmpeg(p), 64)
        };
        let copies = script("copies", "for out; do :; done; cat > \"$out\"");
        let fails = script("fails", "cat > /dev/null; exit 1");
        let (told, _said) = mpsc::channel();
        // (A call in hiss, and the request its channel's denoiseDb makes of it.)
        let audio: Vec<f32> = (0..16_000u32).map(|i| 0.01 * ((i.wrapping_mul(2_654_435_761) >> 8) as f32 / 8_388_608.0 - 1.0)).collect();
        let wav = trunk_core::wav::encode(&audio, 8000);
        let cleaning = trunk_core::denoise::Cleaning { audio, max_db: 12.0, tones: Vec::new(), level: trunk_core::loudness::Level { normalize: false, gain_db: 0.0 } };
        let clean = trunk_core::wav::encode(&cleaning.cleaned(), 8000);
        assert_ne!(clean, wav);
        let made = |n: u32, archive_wav: bool, cleaning: Option<&trunk_core::denoise::Cleaning>, encoder| {
            let rules = FileRules { archive_wav, archive_m4a: true, call_log: true, archive_files_on_failure: true };
            let rel = format!("fire/2026/12/22/{n}-1");
            let f = Finish { rel: rel.clone(), call: Default::default(), system_id: None, wav: wav.clone(), cleaning: cleaning.cloned(), frames: None, record: Default::default(), rules, data_only: false };
            finish_one(&ctx, &dir, None, f, Some(encoder), &told);
            // Each file there, and whether it's the cleaned audio.
            ["m4a", "wav"].map(|ext| fs::read(dir.join(format!("{rel}.{ext}"))).ok().map(|b| b == clean))
        };
        assert_eq!(made(1, true, Some(&cleaning), &copies), [Some(true), Some(false)]);
        assert_eq!(made(2, true, None, &copies), [Some(false), Some(false)]);
        assert_eq!(made(3, false, Some(&cleaning), &copies), [Some(true), None]);
        assert_eq!(made(4, false, Some(&cleaning), &fails), [None, Some(false)], "no .m4a: the call as recorded");
    }
}

#[cfg(test)]
mod product_tests {
    use super::*;
    use trunk_recorder_plugin::{CallRecord, Page, Product, Transcript};

    const RULES: FileRules = FileRules { archive_wav: true, archive_m4a: false, call_log: true, archive_files_on_failure: true };

    fn call(n: u64, rules: FileRules, data_only: bool) -> Finish {
        let record = CallRecord { call_num: n, transmission_id: format!("ohmarcs-1-0-{n}"), short_name: "ohmarcs".into(), talkgroup: 1, start_time: 1000 + n as i64, ..Default::default() };
        Finish { rel: format!("ohmarcs/2026/11/28/{n}-1"), call: Default::default(), system_id: None, wav: b"RIFF".to_vec(), cleaning: None, frames: None, record, rules, data_only }
    }

    fn page(text: &str) -> Page {
        Page { protocol: "POCSAG".into(), baud: 1200, address: 1234, text: text.into(), ..Default::default() }
    }

    /// (kind, plugin, text) of what the store has for the call at `rel`.
    fn stored(ctx: &Ctx, rel: &str) -> Vec<(String, String, String)> {
        ctx.db.flush().unwrap();
        ctx.db.one(rel).unwrap().map_or(Vec::new(), |c| c.products.iter().map(|p| (p.kind().to_string(), p.by.clone(), p.text().to_string())).collect())
    }

    fn was(kind: &str, by: &str, text: &str) -> (String, String, String) {
        (kind.into(), by.into(), text.into())
    }

    /// What a decoder made of a call while it ran waits for it to conclude and is filed under
    /// its transmission id: in the store, beside its JSON and in the live list. What comes after
    /// (a decoder's last piece by call id, a transcript by transmission id) joins it.
    #[test]
    fn products_are_filed_with_their_call_whenever_they_come() {
        let dir = crate::db::TestDir::new("products-filed");
        let ctx = test_ctx(&dir);
        ctx.folders.recordings.set_path(&dir);
        ctx.products.take(&ctx, "pager", Product::live(7, 1007.5, page("ENGINE 4 RESPOND")));
        ctx.products.take(&ctx, "pager", Product::live(8, 1008.5, page("another call's")));
        assert!(ctx.recent.lock().unwrap().is_empty());
        let f = call(7, RULES, false);
        let (rel, tx) = (f.rel.clone(), f.record.transmission_id.clone());
        finish_one(&ctx, &dir, None, f, None, &mpsc::channel().0);
        assert_eq!(stored(&ctx, &rel), [was("page", "pager", "ENGINE 4 RESPOND")]);

        ctx.products.take(&ctx, "pager#2", Product::live(7, 1009.0, page("LAST ONE")));
        ctx.products.take(&ctx, "whisper", Product::of(tx.clone(), Transcript { text: "engine four".into(), ..Default::default() }));
        ctx.products.take(&ctx, "whisper", Product::of("ohmarcs-1-0-999", Transcript { text: "no such call".into(), ..Default::default() }));
        let all = [was("page", "pager", "ENGINE 4 RESPOND"), was("page", "pager", "LAST ONE"), was("transcript", "whisper", "engine four")];
        assert_eq!(stored(&ctx, &rel), all);

        let listed: Vec<_> = ctx.recent.lock().unwrap()[0].products.iter().map(|p| (p.kind().to_string(), p.by.clone(), p.text().to_string())).collect();
        assert_eq!(listed, all, "the live list's entry");
        let beside = fs::read_to_string(dir.join(format!("{rel}.{}", crate::products::SIDECAR))).unwrap();
        let lines: Vec<Product> = beside.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines.iter().map(|p| (p.kind(), p.transmission_id.as_str(), p.call_id)).collect::<Vec<_>>(), [("page", tx.as_str(), None), ("page", tx.as_str(), None), ("transcript", tx.as_str(), None)]);
    }

    /// What a plugin made of a call is told only to the browsers that subscribed to `product`.
    #[test]
    fn a_product_goes_to_those_subscribed_to_it() {
        let dir = crate::db::TestDir::new("products-topic");
        let ctx = test_ctx(&dir);
        ctx.folders.recordings.set_path(&dir);
        let mut heard = ctx.hub.subscribe();
        let f = call(4, RULES, false);
        let tx = f.record.transmission_id.clone();
        finish_one(&ctx, &dir, None, f, None, &mpsc::channel().0);
        ctx.products.take(&ctx, "whisper", Product::of(tx, Transcript { text: "hello".into(), ..Default::default() }));
        let mut on = Vec::new();
        while let Ok(o) = heard.try_recv() {
            if let Out::Topic { topic, text } = &*o {
                on.push((topic.clone(), text.contains("\"type\":\"product\"")));
            }
        }
        assert_eq!(on, [("product".to_string(), true)]);
        assert!(!ctx.topics().wants(&Topic::Product(None)), "(nobody here asked)");
    }

    /// With the call's JSON not kept, nothing is written beside it; the store still has it.
    #[test]
    fn no_file_beside_a_call_whose_json_is_not_kept() {
        let dir = crate::db::TestDir::new("products-no-json");
        let ctx = test_ctx(&dir);
        ctx.folders.recordings.set_path(&dir);
        let f = call(3, FileRules { call_log: false, ..RULES }, false);
        let (rel, tx) = (f.rel.clone(), f.record.transmission_id.clone());
        finish_one(&ctx, &dir, None, f, None, &mpsc::channel().0);
        ctx.products.take(&ctx, "whisper", Product::of(tx, Transcript { text: "hello".into(), ..Default::default() }));
        assert_eq!(stored(&ctx, &rel), [was("transcript", "whisper", "hello")]);
        assert!(!dir.join(format!("{rel}.{}", crate::products::SIDECAR)).exists());
    }

    /// A call from before this run (not one of the last concluded) is found in the store where
    /// the plugin says it is, if it is the call the product names.
    #[test]
    fn an_older_call_is_found_by_its_path() {
        let dir = crate::db::TestDir::new("products-older");
        let ctx = test_ctx(&dir);
        ctx.folders.recordings.set_path(&dir);
        let record = call(5, RULES, false).record;
        ctx.db.send(crate::db::Change::Call { row: crate::db::row::call_row("s/old", &record, true, true, None, 0), live: true });
        ctx.db.flush().unwrap();
        ctx.products.take(&ctx, "whisper", Product::of(record.transmission_id.clone(), Transcript { text: "no path".into(), ..Default::default() }));
        let other = CallRecord { transmission_id: "ohmarcs-1-0-6".into(), ..record.clone() };
        ctx.products.take(&ctx, "whisper", Product::of_call("s/old", &other, Transcript { text: "another call's path".into(), ..Default::default() }));
        ctx.products.take(&ctx, "whisper", Product::of_call("s/old", &record, Transcript { text: "found".into(), ..Default::default() }));
        assert_eq!(stored(&ctx, "s/old"), [was("transcript", "whisper", "found")]);
    }

    /// A call that isn't saved takes what was made of it along.
    #[test]
    fn a_dropped_calls_products_go_with_it() {
        let dir = crate::db::TestDir::new("products-dropped");
        let ctx = test_ctx(&dir);
        ctx.folders.recordings.set_path(&dir);
        ctx.products.take(&ctx, "pager", Product::live(4, 0.0, page("x")));
        assert!(ctx.products.wait(4, Duration::ZERO));
        call_dropped(&ctx, DroppedCall::of(&call(4, RULES, false).record, None, trunk_core::trunk::CallLoss::NotSaved(NotSaved::WriteFailed), None));
        assert!(!ctx.products.wait(4, Duration::ZERO));
    }

    /// A data-only call is kept for what was decoded from it, without its audio; with nothing
    /// decoded it isn't kept, and says why.
    #[test]
    fn a_data_only_call_is_kept_only_with_data() {
        let dir = crate::db::TestDir::new("products-data-only");
        let ctx = test_ctx(&dir);
        ctx.folders.recordings.set_path(&dir);
        let silent = call(1, RULES, true);
        let rel = silent.rel.clone();
        let (told, said) = mpsc::channel();
        finish_one(&ctx, &dir, None, silent, None, &told);
        assert!(ctx.recent.lock().unwrap().is_empty());
        assert!(!dir.join(format!("{rel}.json")).exists() && !dir.join(format!("{rel}.wav")).exists());
        assert!(matches!(said.try_recv(), Ok(EngineCmd::Lost(l)) if l.why == NotSaved::NoData && l.record.call_num == 1), "lost, and says why");

        ctx.products.take(&ctx, "pager", Product::live(2, 1002.5, page("MEDIC 9")));
        let heard = call(2, RULES, true);
        let rel = heard.rel.clone();
        finish_one(&ctx, &dir, None, heard, None, &told);
        assert!(dir.join(format!("{rel}.json")).exists() && !dir.join(format!("{rel}.wav")).exists(), "its JSON, not its audio");
        assert_eq!(stored(&ctx, &rel), [was("page", "pager", "MEDIC 9")]);
        let listed = ctx.recent.lock().unwrap()[0].clone();
        assert_eq!((listed.audio, listed.products.len()), (false, 1));
    }
}

#[cfg(test)]
mod file_tests {
    use super::*;

    /// A cs16 capture comes as 16-bit blocks, its values as they are in the file; a cf32 one as float.
    #[test]
    fn a_16_bit_capture_comes_as_16_bit_blocks() {
        let dir = std::env::temp_dir().join(format!("trunk-pro-file-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let values: [i16; 6] = [-32768, 32767, 1, -1, 300, -300];
        let cs16 = dir.join("x.cs16");
        fs::write(&cs16, values.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        let cf32 = dir.join("x.cf32");
        fs::write(&cf32, [0.5f32, -0.25].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        let first = |path: &std::path::Path, format| {
            let (tx, rx) = mpsc::sync_channel(8);
            run_file(0, path.to_str().unwrap(), 1e6, false, format, tx, Arc::default());
            rx.try_iter().find_map(|m| match m {
                SourceMsg::Samples { block, .. } => Some(block),
                _ => None,
            })
        };
        match first(&cs16, SampleFormat::Cs16) {
            Some(Block::I16 { iq, scale: I16Scale::BITS16 }) => assert_eq!(&iq[..], &values),
            _ => panic!("cs16: not 16-bit"),
        }
        assert!(matches!(first(&cf32, SampleFormat::Cf32), Some(Block::Iq(iq)) if iq[..] == [trunk_core::Complex32::new(0.5, -0.25)]));
        fs::remove_dir_all(&dir).unwrap();
    }
}
