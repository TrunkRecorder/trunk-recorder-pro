//! The log's routing: every line goes, as the config's `log` section says,
//! to the console (stderr, so it can be redirected on its own), to files,
//! and to the system log. What a line says is the session's
//! ([`trunk_app::log::Record`]) or a plain message from anywhere in the app
//! through the `log` crate (`log::info!`, …); how it reads is
//! [`trunk_app::log::full_line`]'s. Nothing here knows what is logged.
//!
//! Files are Trunk Recorder's: `<dir>/%m-%d-%Y_%H%M_<n>.log`, a new one each
//! day and at 100 MB; with `syslogFriendly`, one `<dir>/trunk-pro.log`
//! appended to, for logrotate (SIGHUP reopens it).

use std::fs::File;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, RwLock};

use chrono::{Datelike, Local};
use trunk_app::config::LogSettings;
use trunk_app::log::{full_line, Format, Level, LogSystem, Record};

const ROTATE_BYTES: u64 = 100 * 1024 * 1024;

struct Settings {
    level: Level,
    console: bool,
    console_color: bool,
    file: bool,
    file_color: bool,
    syslog: bool,
    format: Format,
}

struct FileSink {
    dir: PathBuf,
    /// One file for logrotate (syslogFriendly), else daily / 100 MB.
    single: bool,
    file: Option<File>,
    written: u64,
    /// The day the file was opened (yyyymmdd).
    day: u32,
    /// Its not opening has been said (on stderr: the log can't say it).
    said: bool,
}

pub struct Logger {
    settings: RwLock<Settings>,
    file: Mutex<Option<FileSink>>,
    syslog: Mutex<Option<Syslog>>,
    /// The plugins taking the `log` topic ([`tap`]), with its id.
    tap: RwLock<Option<(u64, Tap)>>,
    taps: std::sync::atomic::AtomicU64,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

fn logger() -> &'static Logger {
    LOGGER.get_or_init(|| Logger {
        settings: RwLock::new(Settings {
            level: Level::Info,
            console: true,
            console_color: false,
            file: false,
            file_color: false,
            syslog: false,
            format: Format::default(),
        }),
        file: Mutex::new(None),
        syslog: Mutex::new(None),
        tap: RwLock::new(None),
        taps: std::sync::atomic::AtomicU64::new(0),
    })
}

/// `--log-level`: wins over the config's.
static LEVEL_OVERRIDE: Mutex<Option<Level>> = Mutex::new(None);

/// Start logging with `s` (`config_dir`: where a relative `dir` is) and take
/// the `log` crate's messages; `level`: `--log-level`, over the config's.
/// `hub`: the browsers, who are shown what the recorder itself logs
/// ([`text`]): warnings and errors to every one, the rest to those
/// watching the log (topic `log`).
pub fn init(s: &LogSettings, config_dir: &Path, level: Option<Level>, hub: crate::runtime::Hub) {
    *LEVEL_OVERRIDE.lock().unwrap() = level;
    let _ = HUB.set(hub);
    configure(s, config_dir);
}

static HUB: OnceLock<crate::runtime::Hub> = OnceLock::new();

/// Some browser watches the log (topic `log`): lines below a warning are
/// only serialised and sent while one does.
static LOG_WATCHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn log_watched(watched: bool) {
    LOG_WATCHED.store(watched, std::sync::atomic::Ordering::Relaxed);
}

/// A line the recorder logged, on the browsers' log (`kind`: "plugin" for a
/// plugin's note, "error" for a warning or error, else "info"), with its
/// clock time and level.
fn to_browsers(level: Level, kind: &str, text: &str) {
    use trunk_app::protocol::{LogLine, ToClient};
    let Some(hub) = HUB.get() else { return };
    if level < Level::Warning && !LOG_WATCHED.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let time = crate::clock::unix_s();
    let line = LogLine { time: Some((time * 10.0).round() / 10.0), level: Some(level), kind: kind.into(), text: text.into(), ..Default::default() };
    let m = ToClient::Log { lines: vec![line] };
    if level >= Level::Warning {
        crate::runtime::publish(hub, m);
    } else {
        let _ = hub.send(std::sync::Arc::new(crate::runtime::Out::Topic { topic: "log".into(), text: m.to_json().into() }));
    }
}

/// The settings changed (the config was saved).
pub fn configure(s: &LogSettings, config_dir: &Path) {
    let l = logger();
    let level_override = *LEVEL_OVERRIDE.lock().unwrap();
    let no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
    // Trunk Recorder's logColor (its default "console", "none" under NO_COLOR); unset: colour only on a terminal.
    use crate::config::LogColor;
    let color = match s.color {
        LogColor::Auto if no_color => LogColor::None,
        LogColor::Auto if std::io::stderr().is_terminal() => LogColor::Console,
        LogColor::Auto => LogColor::None,
        c => c,
    };
    let dir = if s.dir.trim().is_empty() { config_dir.join("logs") } else { config_dir.join(s.dir.trim()) };
    let level = level_override.unwrap_or(s.level);
    *l.settings.write().unwrap() = Settings {
        level,
        console: s.console,
        console_color: matches!(color, LogColor::Console | LogColor::All),
        file: s.file,
        file_color: matches!(color, LogColor::Logfile | LogColor::All),
        syslog: s.syslog,
        format: s.format(),
    };
    {
        let mut f = l.file.lock().unwrap();
        let keep = f.as_ref().is_some_and(|f| f.dir == dir && f.single == s.syslog_friendly);
        if !s.file {
            *f = None;
        } else if !keep {
            *f = Some(FileSink { dir, single: s.syslog_friendly, file: None, written: 0, day: 0, said: false });
        }
    }
    {
        let mut y = l.syslog.lock().unwrap();
        if !s.syslog {
            *y = None;
        } else if y.is_none() {
            *y = Syslog::connect();
            if y.is_none() {
                drop(y);
                record(&Record::text(Level::Warning, None, "No system log on this platform: log to a file instead"));
            }
        }
    }
    let _ = log::set_logger(l);
    log::set_max_level(match level {
        Level::Trace => log::LevelFilter::Trace,
        Level::Debug => log::LevelFilter::Debug,
        Level::Info => log::LevelFilter::Info,
        Level::Warning => log::LevelFilter::Warn,
        Level::Error | Level::Fatal => log::LevelFilter::Error,
    });
}

/// Reopen the log file (SIGHUP, after logrotate moved it).
pub fn reopen() {
    if let Some(f) = logger().file.lock().unwrap().as_mut() {
        f.file = None;
    }
}

/// A line logged, as the tap is handed it.
pub struct Tapped<'a> {
    /// When it was logged, Unix seconds: the time its `line` shows.
    pub time: f64,
    pub level: Level,
    /// The system (and site) it's about.
    pub system: Option<&'a LogSystem>,
    /// The talkgroup of the call it's about.
    pub talkgroup: Option<u32>,
    /// The plugin whose note it is ([`plugin_note`]).
    pub plugin: Option<&'a str>,
    /// What it says, after the time and level.
    pub text: &'a str,
    /// The whole line, as the console prints it without colour.
    pub line: &'a str,
}

/// What's handed every line logged, as one more of the log's sinks: the plugins that take
/// the `log` topic.
pub type Tap = std::sync::Arc<dyn Fn(&Tapped) + Send + Sync>;

thread_local! {
    /// This thread is handing a line to the tap: what's logged meanwhile (a plugin fallen
    /// behind, say) isn't handed to it again.
    static TAPPING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Hand every line logged from now on to `f` (in place of any before it). The id to [`untap`] it with.
pub fn tap(f: Tap) -> u64 {
    let l = logger();
    let id = l.taps.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    *l.tap.write().unwrap() = Some((id, f));
    id
}

/// Stop handing lines to tap `id` (if it's still the one).
pub fn untap(id: u64) {
    let mut t = logger().tap.write().unwrap();
    if t.as_ref().is_some_and(|(i, _)| *i == id) {
        *t = None;
    }
}

/// Log a record from the session (or anywhere).
pub fn record(r: &Record) {
    record_from(r, None);
}

/// [`record`], of plugin `plugin`'s note (the tap is told whose: a plugin isn't sent its own).
fn record_from(r: &Record, plugin: Option<&str>) {
    let l = logger();
    let s = l.settings.read().unwrap();
    if r.level < s.level {
        return;
    }
    let now = Local::now();
    let time = now.format("%Y-%m-%d %H:%M:%S%.6f").to_string();
    let tapped = l.tap.read().unwrap().as_ref().map(|(_, f)| f.clone()).filter(|_| !TAPPING.with(|t| t.get()));
    let tapped = tapped.map(|f| (f, trunk_app::log::line(r, &s.format, false), full_line(&time, r, &s.format, false)));
    if s.console {
        let _ = writeln!(std::io::stderr().lock(), "{}", full_line(&time, r, &s.format, s.console_color));
    }
    if s.file {
        if let Some(f) = l.file.lock().unwrap().as_mut() {
            f.write(&full_line(&time, r, &s.format, s.file_color));
        }
    }
    if s.syslog {
        if let Some(y) = l.syslog.lock().unwrap().as_ref() {
            // The system log has its own time and severity.
            y.send(r.level, &trunk_app::log::line(r, &s.format, false));
        }
    }
    drop(s);
    // (No lock held: what it does may log.)
    if let Some((f, text, line)) = tapped {
        TAPPING.with(|t| t.set(true));
        f(&Tapped { time: now.timestamp_micros() as f64 / 1e6, level: r.level, system: r.system.as_ref(), talkgroup: r.call.as_ref().map(|c| c.talkgroup), plugin, text: &text, line: &line });
        TAPPING.with(|t| t.set(false));
    }
}

/// Plugin `plugin`'s note ("" for the plugins as a whole), logged as "[its id] …": to the log
/// and the browsers, as [`text`] (`kind` "plugin"), marked as its for the tap.
pub fn plugin_note(plugin: &str, level: Level, note: &str) {
    if level < logger().settings.read().unwrap().level {
        return;
    }
    let line = if plugin.is_empty() { format!("Plugins: {note}") } else { format!("[{plugin}] {note}") };
    to_browsers(level, if level >= Level::Warning { "error" } else { "plugin" }, &line);
    record_from(&Record::text(level, None, line), Some(plugin).filter(|p| !p.is_empty()));
}

/// A plain message (what `log::info!` and friends make).
/// What the recorder itself says (by way of `log::…!`): to the log, and the browsers.
pub fn text(level: Level, kind: &str, text: impl Into<String>) {
    let text = text.into();
    to_browsers(level, kind, &text);
    record(&Record::text(level, None, text));
}

impl log::Log for Logger {
    fn enabled(&self, m: &log::Metadata) -> bool {
        level_of(m.level()) >= self.settings.read().unwrap().level
    }
    fn log(&self, r: &log::Record) {
        // (The audio decoder warns of each frame it can't use as a stream is joined mid-way, as one
        // always is: its own diagnostics, not the recorder's.)
        if r.target().starts_with("symphonia") && r.level() > log::Level::Error {
            return log::Log::log(self, &log::Record::builder().args(*r.args()).level(log::Level::Debug.max(r.level())).target("decoder").build());
        }
        if self.enabled(r.metadata()) {
            let level = level_of(r.level());
            let kind = if level >= Level::Warning { "error" } else if r.target() == "plugin" { "plugin" } else { "info" };
            text(level, kind, r.args().to_string());
        }
    }
    fn flush(&self) {}
}

fn level_of(l: log::Level) -> Level {
    match l {
        log::Level::Trace => Level::Trace,
        log::Level::Debug => Level::Debug,
        log::Level::Info => Level::Info,
        log::Level::Warn => Level::Warning,
        log::Level::Error => Level::Error,
    }
}

impl FileSink {
    /// The log file can't be written: said once until it can.
    fn not_opened(&mut self, p: trunk_app::files::Problem) {
        if !std::mem::replace(&mut self.said, true) {
            eprintln!("The log file can't be written, so the log goes to the console only. {p}");
        }
    }

    fn write(&mut self, line: &str) {
        let now = Local::now();
        let day = now.year() as u32 * 10000 + now.month() * 100 + now.day();
        let rotate = !self.single && (day != self.day || self.written >= ROTATE_BYTES);
        if self.file.is_none() || rotate {
            self.open(&now, day);
        }
        if let Some(f) = self.file.as_mut() {
            if writeln!(f, "{line}").is_ok() {
                self.written += line.len() as u64 + 1;
            }
        }
    }

    fn open(&mut self, now: &chrono::DateTime<Local>, day: u32) {
        self.file = None;
        if let Err(p) = trunk_app::files::make_dir(&self.dir) {
            return self.not_opened(p);
        }
        let path = if self.single {
            self.dir.join("trunk-pro.log")
        } else {
            // Trunk Recorder's name: %m-%d-%Y_%H%M_%2N.log, N counting up.
            let stem = now.format("%m-%d-%Y_%H%M").to_string();
            (0..100).map(|n| self.dir.join(format!("{stem}_{n:02}.log"))).find(|p| !p.exists()).unwrap_or_else(|| self.dir.join(format!("{stem}_99.log")))
        };
        match trunk_app::files::append(&path) {
            Ok(f) => (self.file, self.said) = (Some(f), false),
            Err(p) => return self.not_opened(p),
        }
        self.written = self.file.as_ref().and_then(|f| f.metadata().ok()).map_or(0, |m| m.len());
        self.day = day;
    }
}

/// The system log, through the C library's syslog(3): journald / rsyslog
/// on Linux, the unified log on macOS (`log show --predicate 'process == "trunk-pro"'`).
struct Syslog;

#[cfg(unix)]
mod libc_syslog {
    use std::os::raw::{c_char, c_int};
    unsafe extern "C" {
        pub fn openlog(ident: *const c_char, option: c_int, facility: c_int);
        pub fn syslog(priority: c_int, format: *const c_char, ...);
    }
    /// LOG_PID; LOG_USER.
    pub const LOG_PID: c_int = 0x01;
    pub const LOG_USER: c_int = 1 << 3;
}

impl Syslog {
    #[cfg(unix)]
    fn connect() -> Option<Syslog> {
        // SAFETY: openlog keeps the pointer: a static string.
        unsafe { libc_syslog::openlog(c"trunk-pro".as_ptr(), libc_syslog::LOG_PID, libc_syslog::LOG_USER) };
        Some(Syslog)
    }
    #[cfg(not(unix))]
    fn connect() -> Option<Syslog> {
        None
    }

    #[cfg(unix)]
    fn send(&self, level: Level, line: &str) {
        let Ok(msg) = std::ffi::CString::new(line.replace('\0', "")) else { return };
        // SAFETY: a "%s" format and one C string.
        unsafe { libc_syslog::syslog(trunk_app::log::syslog_severity(level) as std::os::raw::c_int | libc_syslog::LOG_USER, c"%s".as_ptr(), msg.as_ptr()) };
    }
    #[cfg(not(unix))]
    fn send(&self, _: Level, _: &str) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Every line logged is handed to the tap, as the console has it; what the tap logs itself isn't
    /// handed back to it; untapped, nothing more is.
    #[test]
    fn lines_logged_reach_the_tap_once() {
        let seen: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
        let s2 = seen.clone();
        let id = tap(Arc::new(move |t: &Tapped| {
            if t.text.contains("tap-test") {
                s2.lock().unwrap().push((format!("{} {} {}", t.level.name(), t.system.map_or("-", |s| &s.label), t.plugin.unwrap_or("-")), t.line.to_string()));
                record(&Record::text(Level::Warning, None, "tap-test: from inside the tap"));
            }
        }));
        record(&Record::text(Level::Info, Some(LogSystem { label: "clmrn-I".into(), ..Default::default() }), "tap-test: a line"));
        record(&Record::text(Level::Debug, None, "tap-test: below the log's level"));
        plugin_note("mqtt", Level::Info, "tap-test: a plugin's note");
        untap(id);
        record(&Record::text(Level::Info, None, "tap-test: after"));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2, "{seen:?}");
        assert_eq!(seen[0].0, "info clmrn-I -");
        assert_eq!(seen[1].0, "info - mqtt", "whose note it is");
        assert!(seen[1].1.ends_with("[mqtt] tap-test: a plugin's note"), "{}", seen[1].1);
        assert!(seen[0].1.ends_with("(info)   [clmrn-I]\ttap-test: a line"), "{}", seen[0].1);
    }
}
