//! Plugins: programs of their own that the recorder runs while it records and
//! tells what happens (see the `trunk-recorder-plugin` crate for the protocol).
//!
//! They're set up in the config as copies: each copy of a plugin a process of
//! its own, with its own settings for the whole recorder and its own systems
//! (`systemsOff`, `sitesOff`), at the top; its settings for each system in that
//! system, by the copy's number.
//!
//! ```json
//! {
//!   "plugins": { "openmhz": { "nextCopyId": 2, "copies": [{ "id": 1, "enabled": true, "settings": { "server": "https://api.openmhz.com" } }] } },
//!   "systems": [{ "shortName": "dcfd", …, "plugins": { "openmhz": { "1": { "apiKey": "…" } } } }],
//!   "recording": { …, "m4a": { "encoder": "auto", "bitrateKbps": 32 } }
//! }
//! ```
//!
//! Most plugins have one copy. Another is another server, say: a copy's
//! number is its own for good, and its label (`openmhz#2`) names it in delay
//! rules, notes and its data folder ([`copy_label`]). A system can set again
//! those of a copy's settings the plugin offers (`system_overrides` in its
//! manifest; never its server: another server is another copy):
//! `"openmhz": { "1": { "apiKey": "…", "override": { "minUploadS": 5 } } }`.
//! A copy is told of each system it's on for, with that system's settings
//! (the copy's with what it set again: [`host`] does the merging), or none
//! when it has none; nothing about a system it's off for reaches it ([`host`]'s
//! one rule for that, `may_take`). Each copy that takes `call.concluded` is a
//! taker the Archive waits on.
//!
//! An installed plugin is `<config dir>/plugins/<id>/<id>` (`.exe` on
//! Windows), put there by the plugin store ([`store`]) or by hand; `"path"`
//! in its entry runs another executable instead (a build of your own), for
//! every copy. Each copy gets `<config dir>/plugin-data/<label>/` for its state.

mod archive;
pub mod cli;
pub mod delay;
mod encode;
pub mod hold;
mod host;
mod launch;
pub mod manage;
pub mod store;
mod timing;

pub use archive::{plan, Archive, FileRules};
pub use encode::Encoder;
pub use host::{Calls, Note, PluginHost, Products, Saves, Spec};

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use trunk_core::trunk::SystemId;
use trunk_recorder_plugin::{Manifest, API_VERSION};

use crate::config::{Config, CopyId, PluginSetup};

/// Whether a plugin with manifest `m` takes an .m4a of each call (made for it whether or not it's kept).
pub fn takes_m4a(m: &Manifest) -> bool {
    m.subscribes(&trunk_recorder_plugin::Topic::CallConcluded) && m.wants_format(trunk_recorder_plugin::format::M4A)
}

/// The M4A settings (the config's `recording.m4a`).
pub type AudioSettings = crate::config::M4a;

/// Copy `copy` of plugin `id`'s settings for each system calls can come from that has some
/// (by the copy's number: [`CopyId`]).
pub fn system_settings(cfg: &Config, id: &str, copy: CopyId) -> BTreeMap<SystemId, Value> {
    cfg.call_systems().into_iter().filter_map(|s| Some((s.id, s.plugins.get(id)?.get(&copy)?.clone()))).collect()
}

/// What a copy of plugin `id` goes by in its notes, process stats, delay rules and data folder:
/// `id` for the first, `id#N` for copy N (its number, for good).
pub fn copy_label(id: &str, copy: CopyId) -> String {
    if copy == CopyId::FIRST {
        id.to_string()
    } else {
        format!("{id}#{}", copy.0)
    }
}

/// A label's plugin id and copy number ([`copy_label`]).
pub fn parse_label(label: &str) -> (&str, CopyId) {
    match label.rsplit_once('#') {
        Some((id, n)) => match n.parse::<u32>() {
            Ok(n) if n >= 2 => (id, CopyId(n)),
            _ => (label, CopyId::FIRST),
        },
        None => (label, CopyId::FIRST),
    }
}

/// What a copy is called where its plugin's notes say which copy (a card shows them all): its
/// name, or "copy N"; none for a plugin's only copy.
pub fn copy_title(cfg: &Config, id: &str, copy: CopyId) -> Option<String> {
    let p = cfg.plugins.get(id)?;
    if p.copies.len() < 2 {
        return None;
    }
    Some(p.copy(copy).map(|c| c.name.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("copy {}", copy.0)))
}

/// Forget plugin `id`: its entry, its settings for every system, and its
/// delays (a rule for it and others is for the others now; one for it alone
/// goes, rather than coming to be for every plugin).
pub fn forget(cfg: &mut Config, id: &str) {
    cfg.plugins.remove(id);
    let forget_delays = |rules: &mut Vec<crate::config::DelayRule>| {
        rules.retain_mut(|r| {
            let had = !r.plugins.is_empty();
            r.plugins.retain(|p| parse_label(p).0 != id);
            !had || !r.plugins.is_empty()
        })
    };
    forget_delays(&mut cfg.plugin_delays);
    for s in &mut cfg.systems {
        s.plugins.remove(id);
        forget_delays(&mut s.plugin_delays);
    }
    for c in &mut cfg.conventional {
        c.plugins.remove(id);
        forget_delays(&mut c.plugin_delays);
    }
}

/// What going from one config to another changes for plugins ([`change`]).
#[derive(Debug, PartialEq)]
pub enum Change {
    None,
    /// What some copies of plugins run with: those restart, alone, or take it as they run ([`Changed`]).
    Plugins(Vec<Changed>),
    /// Which plugins run (one added or removed, a build of one's own), or what they all run with
    /// (the M4A encoding): they all restart.
    Restart,
}

/// A copy of a plugin whose settings changed (its own, a system's or site's of it, the systems
/// and sites it's on for, or whether it's given decrypted calls), or that was turned on or off,
/// added or removed.
#[derive(Debug, PartialEq)]
pub struct Changed {
    /// The copy's label ([`copy_label`]).
    pub label: String,
    /// Its own new settings, when they're all that changed (a copy that takes them as it runs
    /// needn't restart); None: it restarts (or starts, or stops).
    pub settings: Option<Value>,
}

/// What going from `a` to `b` changes for plugins: copy by copy, by number.
pub fn change(a: &Config, b: &Config) -> Change {
    if a.recording.m4a != b.recording.m4a {
        return Change::Restart;
    }
    let ids: BTreeSet<&String> = a.plugins.keys().chain(b.plugins.keys()).collect();
    let mut changed = Vec::new();
    for id in ids {
        let (Some(pa), Some(pb)) = (a.plugins.get(id), b.plugins.get(id)) else { return Change::Restart };
        if pa.path != pb.path {
            return Change::Restart;
        }
        let numbers: BTreeSet<CopyId> = pa.copies.iter().chain(&pb.copies).map(|c| c.id).collect();
        for n in numbers {
            fn on(p: &PluginSetup, n: CopyId) -> Option<&crate::config::PluginCopy> {
                p.copy(n).filter(|c| c.enabled)
            }
            let label = copy_label(id, n);
            match (on(pa, n), on(pb, n)) {
                // (Off: nothing of it runs either way.)
                (None, None) => {}
                (Some(ca), Some(cb)) => {
                    let rest = system_settings(a, id, n) != system_settings(b, id, n) || ca.name != cb.name || ca.share_decrypted != cb.share_decrypted || ca.systems_off != cb.systems_off || ca.sites_off != cb.sites_off;
                    if rest {
                        changed.push(Changed { label, settings: None });
                    } else if ca.settings != cb.settings {
                        changed.push(Changed { label, settings: Some(cb.settings.clone()) });
                    }
                }
                // Turned on or off, added or removed.
                _ => changed.push(Changed { label, settings: None }),
            }
        }
    }
    if changed.is_empty() { Change::None } else { Change::Plugins(changed) }
}

pub fn plugins_dir() -> PathBuf {
    crate::paths::data_dir().join("plugins")
}

pub fn data_dir(id: &str) -> PathBuf {
    crate::paths::data_dir().join("plugin-data").join(id)
}

/// The executable of plugin `id`.
pub fn executable(id: &str, setup: &PluginSetup) -> PathBuf {
    if !setup.path.is_empty() {
        return PathBuf::from(&setup.path);
    }
    plugins_dir().join(id).join(executable_name(id))
}

/// `<id>`, or `<id>.exe` on Windows.
pub fn executable_name(id: &str) -> String {
    if cfg!(windows) {
        format!("{id}.exe")
    } else {
        id.to_string()
    }
}

/// How long `--describe` may take, try by try. The SDK prints the manifest
/// straight away, but a busy machine (one just booted, its disk cold) can be
/// slow to start a process, so one that runs out is asked again, for longer.
const DESCRIBE_LIMITS: [Duration; 2] = [Duration::from_secs(10), Duration::from_secs(30)];

/// Why an executable gave no manifest. `timed_out`: `--describe` didn't
/// finish, which says more about the machine than the plugin: worth asking
/// again later, not remembering.
#[derive(Debug, Clone)]
pub struct DescribeError {
    pub text: String,
    pub timed_out: bool,
}

/// Ask an executable for its manifest (`--describe`), and check that this
/// recorder can run it.
pub fn describe(exe: &Path) -> Result<Manifest, String> {
    try_describe(exe).map_err(|e| e.text)
}

/// [`describe`], saying whether it failed by running out of time.
pub fn try_describe(exe: &Path) -> Result<Manifest, DescribeError> {
    let fail = |text: String| DescribeError { text, timed_out: false };
    let mut late = Vec::new();
    let (status, out, err) = loop {
        match run_describe(exe, DESCRIBE_LIMITS[late.len()]) {
            Ok(r) => break r,
            Err(Run::Failed(e)) => return Err(fail(format!("{}: {e}", exe.display()))),
            Err(Run::TimedOut(what)) => {
                late.push(what);
                if late.len() == DESCRIBE_LIMITS.len() {
                    let text = format!("{}: --describe didn't finish ({}; {})", exe.display(), late.join("; asked again, "), machine_state());
                    return Err(DescribeError { text, timed_out: true });
                }
            }
        }
    };
    if !late.is_empty() {
        log::warn!("{}: --describe didn't finish the first time ({}; {}); it did when asked again", exe.display(), late.join("; "), machine_state());
    }
    if !status.success() {
        return Err(fail(format!("{}: --describe failed ({status}){}", exe.display(), said(&err))));
    }
    let m: Manifest = serde_json::from_str(&out).map_err(|e| fail(format!("{}: not a plugin manifest ({e}){}", exe.display(), said(&err))))?;
    if m.id.is_empty() {
        return Err(fail(format!("{}: its manifest has no id", exe.display())));
    }
    // Plugins built for API 1 still run: 2 changed how a plugin is set up
    // (copies), not the messages, so one whose settings didn't move (no
    // server or key per system) works as it did. Refuse older ones here once
    // one can't.
    if m.api == 0 {
        return Err(fail(format!("{}: its manifest doesn't say which plugin API it speaks (\"api\"; this recorder has {API_VERSION})", m.id)));
    }
    if m.api > API_VERSION {
        return Err(fail(format!("{} needs plugin API {}; this recorder has {API_VERSION} — update Trunk Recorder Pro", m.id, m.api)));
    }
    Ok(m)
}

/// How one run of `--describe` went wrong.
enum Run {
    /// It couldn't be started, or waited on.
    Failed(String),
    /// It ran past its limit and was killed: what it had done by then.
    TimedOut(String),
}

/// Run `exe --describe` for at most `limit`: its exit status, stdout and stderr.
fn run_describe(exe: &Path, limit: Duration) -> Result<(std::process::ExitStatus, String, String), Run> {
    let t0 = Instant::now();
    let mut child = Command::new(exe)
        .arg("--describe")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Run::Failed(e.to_string()))?;
    let spawned = t0.elapsed();
    // Both pipes are read as it goes, so neither can fill and stall it, and
    // what came is there even if something it started keeps a pipe open.
    type Pipe = (std::sync::Arc<std::sync::Mutex<Vec<u8>>>, std::sync::mpsc::Receiver<()>);
    let read = |pipe: Option<Box<dyn Read + Send>>| -> Pipe {
        let (buf, (tx, rx)) = (std::sync::Arc::new(std::sync::Mutex::new(Vec::new())), std::sync::mpsc::channel());
        if let Some(mut p) = pipe {
            let buf = buf.clone();
            std::thread::spawn(move || {
                let mut b = [0u8; 4096];
                while let Ok(n @ 1..) = p.read(&mut b) {
                    buf.lock().unwrap().extend_from_slice(&b[..n]);
                }
                let _ = tx.send(());
            });
        }
        (buf, rx)
    };
    let out = read(child.stdout.take().map(|p| Box::new(p) as _));
    let err = read(child.stderr.take().map(|p| Box::new(p) as _));
    // (The end of each pipe, waited on until `by`: not for whatever still holds one.)
    let got = |(buf, done): Pipe, by: Instant| {
        let _ = done.recv_timeout(by.saturating_duration_since(Instant::now()));
        let b = buf.lock().unwrap();
        String::from_utf8_lossy(&b).into_owned()
    };
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| Run::Failed(e.to_string()))? {
            break s;
        }
        if t0.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            let by = Instant::now() + Duration::from_secs(1);
            let (out, err) = (got(out, by), got(err, by));
            let printed = match out.len() {
                0 => "it printed nothing".to_string(),
                n => format!("it printed {n} bytes but didn't exit"),
            };
            return Err(Run::TimedOut(format!("killed after {:.1} s, started in {:.2} s, {printed}{}", limit.as_secs_f64(), spawned.as_secs_f64(), said(&err))));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let by = Instant::now() + Duration::from_secs(1);
    Ok((status, got(out, by), got(err, by)))
}

/// What a plugin wrote to stderr, the end of it, to add to an error ("" for nothing).
fn said(stderr: &str) -> String {
    let s = stderr.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.is_empty() {
        return String::new();
    }
    let n = s.chars().count();
    let tail: String = s.chars().skip(n.saturating_sub(300)).collect();
    format!("; it said \"{}{tail}\"", if n > 300 { "…" } else { "" })
}

/// How busy the machine is, for errors that may be its fault: load and
/// uptime where the system says (Linux), the CPU count everywhere.
fn machine_state() -> String {
    let cpus = std::thread::available_parallelism().map_or(0, |n| n.get());
    let load = std::fs::read_to_string("/proc/loadavg").ok().map(|l| l.split_whitespace().take(3).collect::<Vec<_>>().join(" "));
    let up = std::fs::read_to_string("/proc/uptime").ok().and_then(|u| u.split_whitespace().next()?.parse::<f64>().ok());
    let mut s = format!("{cpus} CPUs");
    if let Some(l) = load {
        s += &format!(", load average {l}");
    }
    if let Some(u) = up {
        let u = u as u64;
        s += &match u {
            0..=119 => format!(", the system up {u} s"),
            120..=7199 => format!(", the system up {} min", u / 60),
            _ => format!(", the system up {} h", u / 3600),
        };
    }
    s
}

/// A system calls can come from this run: its id, and as plugins know it.
#[derive(Clone, Debug)]
pub struct RunSystem {
    pub id: SystemId,
    pub info: trunk_recorder_plugin::SystemInfo,
}

/// The radios the recorder receives with, as plugins' `hello` tells them ([`crate::config::Source::scope`]):
/// every one of Setup's, in its order.
pub fn sources_of(cfg: &crate::config::Config) -> Vec<trunk_recorder_plugin::SourceScope> {
    cfg.sources.iter().enumerate().map(|(i, s)| s.scope(i, String::new())).collect()
}

/// Every system calls can come from, as plugins know them (settings not filled in).
pub fn systems_of(cfg: &crate::config::Config) -> Vec<RunSystem> {
    use crate::config::{fcc_primary, FccLicenses};
    cfg.call_systems()
        .into_iter()
        .map(|s| {
            // Name, FCC licenses and sites: a trunked system's or a conventional one's.
            let sys = cfg.systems.iter().find(|y| y.id == s.id && s.kind != trunk_recorder_plugin::SystemKind::Conventional);
            let conv = cfg.conventional.iter().find(|y| y.id == s.id && s.kind == trunk_recorder_plugin::SystemKind::Conventional);
            let (name, fcc, ccs): (String, FccLicenses, Vec<f64>) = match (sys, conv) {
                (Some(y), _) => (y.name.clone(), y.fcc.clone(), y.active_sites().flat_map(|t| t.control_channels_hz.iter().copied()).collect()),
                (None, Some(c)) => (c.name.clone(), c.fcc.clone(), vec![]),
                _ => Default::default(),
            };
            let primary = fcc_primary(&fcc, &ccs).cloned().unwrap_or_default();
            let info = trunk_recorder_plugin::SystemInfo {
                index: s.index,
                id: s.id.0,
                short_name: s.short_name.to_string(),
                kind: s.kind,
                name,
                fcc: fcc.into_iter().map(|(k, l)| (k, l.into())).collect(),
                fcc_call_sign: primary.call_sign,
                fcc_name: primary.name,
                sites: sys.map_or_else(Vec::new, |y| y.active_sites().map(|t| trunk_recorder_plugin::SiteInfo { id: t.id.0, name: y.site_name(t).to_string(), config: Value::Null }).collect()),
                ..Default::default()
            };
            RunSystem { id: s.id, info }
        })
        .collect()
}

/// A plugin's `settings.save` into its settings (`settings`, an object or null): each key given
/// replaces that setting, a null removes it, the others stay. The keys that changed.
pub fn merge_settings(settings: &mut serde_json::Value, given: serde_json::Map<String, serde_json::Value>) -> Vec<String> {
    use serde_json::Value;
    let mut have = match std::mem::take(settings) {
        Value::Object(m) => m,
        _ => serde_json::Map::new(),
    };
    let mut changed = Vec::new();
    for (k, v) in given {
        let was = if v.is_null() { have.remove(&k) } else { have.insert(k.clone(), v.clone()) };
        if was.as_ref() != Some(&v) && !(v.is_null() && was.is_none()) {
            changed.push(k);
        }
    }
    *settings = Value::Object(have);
    changed
}

/// Plugin notes as log lines, which the log shows the browsers too
/// ([`crate::logging::plugin_note`]; the plugins view follows each plugin's
/// state and results in its `pluginRuntime`).
pub fn notes_to_log() -> host::Notes {
    use trunk_recorder_plugin::{Level, Outcome, State};
    let log = |plugin: &str, error: bool, text: &str| {
        use trunk_app::log::Level as L;
        crate::logging::plugin_note(plugin, if error { L::Error } else { L::Info }, text);
    };
    std::sync::Arc::new(move |n: Note| match n {
        Note::Log { plugin, level, text } => {
            if level != Level::Debug {
                log(&plugin, level >= Level::Warning, &text);
            }
        }
        Note::State { plugin, state, message } | Note::Notice { plugin, state: Some(state), message, .. } => {
            if state == State::Error {
                log(&plugin, true, &message);
            }
        }
        Note::Notice { .. } | Note::Ended { .. } => {}
        Note::Result { plugin, path, outcome, message, .. } => {
            if outcome == Outcome::Failed {
                log(&plugin, true, &format!("{path}: {message}"));
            }
        }
        // (In the plugin's pluginRuntime; its card's log says how many calls had no result.)
        Note::Metrics { .. } | Note::NoResult { .. } => {}
        Note::Alert { plugin, alert, .. } => log(&plugin, false, &format!("alert: {}{}", alert.title, if alert.text.is_empty() { String::new() } else { format!(": {}", alert.text) })),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A plugin's save replaces the keys it gives, removes those it gives as null, keeps the rest.
    #[test]
    fn a_plugins_save_merges_into_its_settings() {
        let mut s = json!({ "token": "t", "servers": [{ "id": "1" }], "old": 1 });
        let given = json!({ "servers": [{ "id": "1", "name": "LolWut" }], "old": null, "gone": null, "token": "t" });
        let mut changed = merge_settings(&mut s, given.as_object().unwrap().clone());
        changed.sort();
        assert_eq!(s, json!({ "token": "t", "servers": [{ "id": "1", "name": "LolWut" }] }));
        assert_eq!(changed, ["old", "servers"], "only what changed is said");
        let mut none = serde_json::Value::Null;
        merge_settings(&mut none, json!({ "a": 1 }).as_object().unwrap().clone());
        assert_eq!(none, json!({ "a": 1 }));
    }

    /// A config in this shape, from `v` (`configVersion` 1).
    fn cfg(mut v: Value) -> Config {
        v["configVersion"] = 1.into();
        Config::from_value(v).unwrap()
    }

    /// Plugin `id`'s copy `n`, to change.
    fn copy<'a>(c: &'a mut Config, id: &str, n: u32) -> &'a mut crate::config::PluginCopy {
        c.plugins.get_mut(id).unwrap().copy_mut(CopyId(n)).unwrap()
    }

    /// Allowing a copy decrypted calls, or no longer, restarts it alone.
    #[test]
    fn a_change_to_share_decrypted_restarts_that_copy() {
        let a = cfg(json!({ "plugins": { "openmhz": { "nextCopyId": 3, "copies": [{ "id": 1, "enabled": true }, { "id": 2, "name": "b", "enabled": true }] }, "mqtt": { "copies": [{ "id": 1, "enabled": true }] } } }));
        let mut b = a.clone();
        copy(&mut b, "openmhz", 2).share_decrypted = true;
        let said = Change::Plugins(vec![Changed { label: "openmhz#2".into(), settings: None }]);
        assert_eq!((change(&a, &b), change(&b, &a)), (said, Change::Plugins(vec![Changed { label: "openmhz#2".into(), settings: None }])));
    }

    /// Each copy whose settings changed is said, the others aren't: its own settings alone may be
    /// sent to it as it runs; a system's or site's of it, the systems it's on for, its name, or
    /// turning it on or off, restart it alone. A build of one's own, or the M4A encoding they all
    /// take, restarts them all.
    #[test]
    fn only_the_copies_whose_settings_changed_are_said() {
        let a = cfg(json!({
            "systems": [{ "shortName": "dcfd", "sites": [{ "controlChannelsHz": [857987500] }], "plugins": { "openmhz": { "1": { "apiKey": "k" } } } }],
            "plugins": { "notify": { "copies": [{ "id": 1, "enabled": true, "settings": { "rules": [] } }] },
                         "openmhz": { "nextCopyId": 3, "copies": [{ "id": 1, "name": "a", "enabled": true }, { "id": 2, "name": "b", "enabled": true }] },
                         "mqtt": { "copies": [{ "id": 1, "enabled": true }] }, "idle": { "copies": [{ "id": 1 }] } }
        }));
        assert_eq!(change(&a, &a.clone()), Change::None);
        let mut b = a.clone();
        copy(&mut b, "notify", 1).settings = json!({ "rules": [{ "name": "Station 1" }] });
        assert_eq!(change(&a, &b), Change::Plugins(vec![Changed { label: "notify".into(), settings: Some(json!({ "rules": [{ "name": "Station 1" }] })) }]));
        b.systems[0].plugins.insert("openmhz".into(), [(CopyId(1), json!({ "apiKey": "new" }))].into());
        copy(&mut b, "mqtt", 1).systems_off = vec![crate::config::SystemId(3)];
        copy(&mut b, "openmhz", 2).name = "renamed".into();
        let said = |c: Change| match c {
            Change::Plugins(v) => v.into_iter().map(|x| (x.label, x.settings.is_some())).collect::<Vec<_>>(),
            c => panic!("{c:?}"),
        };
        assert_eq!(said(change(&a, &b)), [("mqtt".to_string(), false), ("notify".to_string(), true), ("openmhz".to_string(), false), ("openmhz#2".to_string(), false)]);
        // A copy that's off: nothing runs to restart.
        let mut idle = a.clone();
        copy(&mut idle, "idle", 1).settings = json!({ "x": 1 });
        assert_eq!(change(&a, &idle), Change::None);
        // A copy on or off, added or removed: that copy alone.
        let mut off = a.clone();
        copy(&mut off, "mqtt", 1).enabled = false;
        assert_eq!(said(change(&a, &off)), [("mqtt".to_string(), false)]);
        let mut more = a.clone();
        let n = more.plugins.get_mut("openmhz").unwrap().add_copy("c");
        copy(&mut more, "openmhz", n.0).enabled = true;
        assert_eq!(said(change(&a, &more)), [("openmhz#3".to_string(), false)]);
        // A build of one's own, what they all take: all of them.
        let mut own = a.clone();
        own.plugins.get_mut("mqtt").unwrap().path = "/b/mqtt".into();
        assert_eq!(change(&a, &own), Change::Restart);
        let mut m4a = a.clone();
        m4a.recording.m4a.bitrate_kbps += 32;
        assert_eq!(change(&a, &m4a), Change::Restart);
    }

    /// A system's name, FCC licenses (and the one that names it) and sites are told to plugins, a
    /// conventional system's licenses too; left out, they're absent.
    #[test]
    fn plugins_are_told_a_systems_fcc_licenses_and_sites() {
        let mut c: Config = serde_json::from_value(json!({
            "systems": [
                { "shortName": "dcfd", "name": "DC Fire",
                  "fcc": { "859087500": { "callSign": "KNJA391", "from": "air" }, "857987500": { "callSign": "WPXT459", "name": "DISTRICT OF COLUMBIA" } },
                  "sites": [{ "controlChannelsHz": [857987500] }, { "name": "south", "controlChannelsHz": [858987500] }] },
                { "shortName": "wmata", "sites": [{ "controlChannelsHz": [489087500] }] }
            ],
            "conventional": [{ "shortName": "county", "fcc": { "155475000": { "callSign": "KQX123" } }, "channels": [{ "freqHz": 155475000, "mode": "fm" }] }]
        }))
        .unwrap();
        c.assign_system_ids();
        let s = systems_of(&c);
        assert_eq!(s[0].info.name, "DC Fire");
        assert_eq!((s[0].info.fcc_call_sign.as_str(), s[0].info.fcc_name.as_str()), ("WPXT459", "DISTRICT OF COLUMBIA"));
        assert_eq!(s[0].info.fcc["859087500"], trunk_recorder_plugin::FccLicense { call_sign: "KNJA391".into(), name: String::new() });
        assert_eq!(s[0].info.sites.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["dcfd", "south"]);
        let wire = serde_json::to_value(&s[1].info).unwrap();
        assert!(wire.get("fcc").is_none() && wire.get("fcc_call_sign").is_none() && wire.get("name").is_none(), "{wire}");
        assert_eq!(wire["sites"][0]["name"], "wmata");
        let county = s.iter().find(|x| x.info.short_name == "county").unwrap();
        assert_eq!(county.info.fcc_call_sign, "KQX123");
    }

    #[test]
    fn what_plugins_get_from_the_config() {
        let mut c: Config = serde_json::from_value(json!({
            "systems": [
                { "shortName": "dcfd", "sites": [{ "controlChannelsHz": [857987500] }], "plugins": { "openmhz": { "1": { "apiKey": "k" } } } },
                { "shortName": "wmata", "sites": [{ "controlChannelsHz": [489087500] }] }
            ],
            "conventional": [{ "shortName": "conv", "plugins": { "openmhz": { "1": { "apiKey": "c" } } } }],
            "plugins": {
                "openmhz": { "copies": [{ "id": 1, "enabled": true, "settings": { "server": "s" } }] },
                "mine": { "path": "/builds/mine", "copies": [{ "id": 1 }] }
            }
        }))
        .unwrap();
        c.assign_system_ids();
        let specs = Spec::enabled(&c);
        assert_eq!(specs.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["openmhz"]);
        assert_eq!(specs[0].config, json!({ "server": "s" }));
        assert_eq!(specs[0].systems.get(&c.id_of("dcfd").unwrap()), Some(&json!({ "apiKey": "k" })));
        assert!(!specs[0].systems.contains_key(&c.id_of("wmata").unwrap()), "wmata has no settings");
        assert_eq!(specs[0].systems.len(), 1, "no conventional channels, so no conventional system");
        assert_eq!(executable("mine", &c.plugins["mine"]), PathBuf::from("/builds/mine"));
        let mut with_delays = c.clone();
        with_delays.plugin_delays = serde_json::from_value(json!([{ "plugins": ["openmhz"], "delayS": 60 }, { "plugins": ["openmhz#2", "mine"], "delayS": 60 }, { "delayS": 5 }])).unwrap();
        forget(&mut with_delays, "openmhz");
        assert_eq!(with_delays.plugin_delays, serde_json::from_value::<Vec<crate::config::DelayRule>>(json!([{ "plugins": ["mine"], "delayS": 60 }, { "delayS": 5 }])).unwrap(), "a rule for it alone goes; it leaves the others");
        let mut gone = c.clone();
        forget(&mut gone, "openmhz");
        assert!(!gone.plugins.contains_key("openmhz") && gone.systems[0].plugins.is_empty() && gone.conventional[0].plugins.is_empty());
        assert_eq!((change(&c, &gone), change(&c, &c.clone())), (Change::Restart, Change::None));
    }

    /// Plugins know systems by short name; the number events carry is the
    /// one calls carry. A system that isn't recorded (disabled, or no
    /// control channel) isn't one of them.
    #[test]
    fn plugins_know_systems_by_short_name() {
        let mut c: Config = serde_json::from_value(json!({
            "systems": [
                { "shortName": "old", "enabled": false, "sites": [{ "controlChannelsHz": [851000000] }], "plugins": { "openmhz": { "1": { "apiKey": "old" } } } },
                { "shortName": "draft", "plugins": { "openmhz": { "1": { "apiKey": "draft" } } } },
                { "shortName": "dcfd", "sites": [{ "controlChannelsHz": [857987500] }], "plugins": { "openmhz": { "1": { "apiKey": "dcfd" } } } }
            ],
            "conventional": [{ "shortName": "county", "channels": [{ "freqHz": 154430000 }], "plugins": { "openmhz": { "1": { "apiKey": "conv" } } } }],
            "plugins": { "openmhz": { "copies": [{ "id": 1, "enabled": true }] } }
        }))
        .unwrap();
        c.assign_system_ids();
        let systems = systems_of(&c);
        assert_eq!(systems.iter().map(|s| (s.info.index, s.info.short_name.as_str(), s.info.kind.name())).collect::<Vec<_>>(), [(0, "dcfd", "p25"), (1, "county", "conventional")]);
        let e = c.engine_config(0.0, &Default::default());
        assert_eq!(e.systems.iter().map(|s| s.short_name.as_str()).collect::<Vec<_>>(), ["dcfd", "county"], "the engine numbers them so too");
        let specs = Spec::enabled(&c);
        assert_eq!(specs[0].systems.get(&c.id_of("dcfd").unwrap()), Some(&json!({ "apiKey": "dcfd" })));
        assert_eq!(specs[0].systems.get(&c.id_of("county").unwrap()), Some(&json!({ "apiKey": "conv" })));
        assert_eq!(specs[0].systems.len(), 2);
    }

    /// Two copies of a plugin: two processes, each with its own settings, its own systems, and
    /// its systems' settings for it, and told which copy it is.
    #[test]
    fn each_copy_runs_with_its_own_settings_and_systems() {
        let mut c = cfg(json!({
            "systems": [
                { "id": 1, "shortName": "dcfd", "sites": [{ "controlChannelsHz": [857987500] }], "plugins": { "openmhz": { "1": { "apiKey": "a" }, "3": { "apiKey": "b" } } } },
                { "id": 2, "shortName": "wmata", "sites": [{ "controlChannelsHz": [489087500] }], "plugins": { "openmhz": { "1": { "apiKey": "w" } } } }
            ],
            "plugins": { "openmhz": { "nextCopyId": 4, "copies": [{ "id": 1, "name": "Main", "enabled": true, "settings": { "server": "s" } },
                                                                  { "id": 3, "name": "Mine", "enabled": true, "settings": { "server": "t" }, "systemsOff": [2] }] } }
        }));
        c.assign_system_ids();
        let specs = Spec::enabled(&c);
        assert_eq!(specs.iter().map(|s| (s.label(), s.name.as_str())).collect::<Vec<_>>(), [("openmhz".to_string(), "Main"), ("openmhz#3".to_string(), "Mine")], "a copy keeps its number");
        assert_eq!(specs[0].systems, BTreeMap::from([(SystemId(1), json!({ "apiKey": "a" })), (SystemId(2), json!({ "apiKey": "w" }))]));
        assert_eq!((specs[1].systems.clone(), specs[1].off.clone()), (BTreeMap::from([(SystemId(1), json!({ "apiKey": "b" }))]), [SystemId(2)].into()));
        assert_eq!((&specs[0].config, &specs[1].config), (&json!({ "server": "s" }), &json!({ "server": "t" })), "each copy its own server");
        assert_eq!(copy_label("openmhz", CopyId(3)), "openmhz#3");
        assert_eq!(parse_label("openmhz#3"), ("openmhz", CopyId(3)));
        assert_eq!(parse_label("openmhz"), ("openmhz", CopyId::FIRST));
        assert_eq!((copy_title(&c, "openmhz", CopyId(3)).as_deref(), copy_title(&c, "openmhz", CopyId(1)).as_deref()), (Some("Mine"), Some("Main")));
        // One off isn't run.
        copy(&mut c, "openmhz", 1).enabled = false;
        assert_eq!(Spec::enabled(&c).iter().map(Spec::label).collect::<Vec<_>>(), ["openmhz#3"]);
    }

    /// What names a removed copy goes: its systems' settings, and delay rules naming it (one for
    /// it alone, entirely).
    #[test]
    fn a_removed_copy_leaves_nothing_naming_it() {
        let mut c = cfg(json!({
            "systems": [{ "id": 1, "shortName": "a", "plugins": { "o": { "1": { "k": 1 }, "2": { "k": 2 } }, "notInstalled": { "1": { "k": 3 } } },
                          "pluginDelays": [{ "plugins": ["o#2"], "delayS": 60 }, { "plugins": ["o", "o#2"], "delayS": 30 }] }],
            "plugins": { "o": { "nextCopyId": 3, "copies": [{ "id": 1, "name": "x" }, { "id": 2, "name": "y" }] } },
            "pluginDelays": [{ "plugins": ["o#2"], "delayS": 5 }, { "delayS": 1 }]
        }));
        c.plugins.get_mut("o").unwrap().copies.retain(|x| x.id != CopyId(2));
        c.drop_gone_copies();
        assert_eq!(c.systems[0].plugins["o"].keys().collect::<Vec<_>>(), [&CopyId(1)]);
        assert!(c.systems[0].plugins.contains_key("notInstalled"), "a plugin with no entry keeps its settings");
        assert_eq!(c.systems[0].plugin_delays.iter().map(|r| r.plugins.clone()).collect::<Vec<_>>(), [vec!["o".to_string()]]);
        assert_eq!(c.plugin_delays.len(), 1, "the rule for every plugin stays");
    }

    /// A plugin that hangs on `--describe` is killed at the limit, and the
    /// error says what it had done (printed, said on stderr); one that fails
    /// says what it said too.
    #[cfg(unix)]
    #[test]
    fn describe_says_what_the_plugin_did() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("trunk-pro-describe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = |name: &str, body: &str| {
            let p = dir.join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let hangs = script("hangs", "echo '{\"id\":'; echo 'waiting on something' >&2; sleep 5");
        let t0 = Instant::now();
        let Err(Run::TimedOut(what)) = run_describe(&hangs, Duration::from_secs(2)) else { panic!("it should time out") };
        assert!(t0.elapsed() < Duration::from_secs(4), "killed, not waited out");
        assert!(what.contains("killed after") && what.contains("printed 7 bytes but didn't exit"), "{what}");
        assert!(what.contains("it said \"waiting on something\""), "{what}");
        let fails = script("fails", "echo 'no config here' >&2; exit 3");
        let e = try_describe(&fails).unwrap_err();
        assert!(!e.timed_out && e.text.contains("--describe failed") && e.text.contains("it said \"no config here\""), "{}", e.text);
        assert!(machine_state().contains("CPUs"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
