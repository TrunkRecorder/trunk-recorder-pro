//! The hold: what plugins are given late, kept until their delay is up
//! ([`trunk_app::delay`] says how long).
//!
//! The host hands the hold what a plugin is to have late instead of putting
//! it in the plugin's queue, and the hold gives it to that plugin (by its
//! label) when the time comes, to whichever host is running then: plugins
//! restart when their settings change, and the hold outlives them. A
//! finished call is also kept on disk until it's given (one file each, in
//! `<data>/plugin-hold/`, gone or emptied once it's given), so it's still given after the recorder restarts;
//! what's live (a call starting, a unit's event) is kept in memory only.
//!
//! Each thing's delay counts from when it came, and is asked again whenever
//! the delays change: shortening one lets what's waiting go sooner. When
//! it's due and the plugin is behind (its queue full), it's tried again a
//! second later; when that plugin isn't running any more (turned off,
//! removed, set up wrong) or may no longer have it (`shareDecrypted` turned
//! off), it's dropped, and said. While nothing is recording, finished calls
//! wait for the next recording, and live events are dropped.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use trunk_recorder_plugin::Level;

use super::archive::{Archive, Ticket};
use trunk_app::delay::Delays;

use super::subject::Subject;
use super::host::{Note, Notes};

/// What happened to something offered to a plugin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offer {
    Sent,
    /// It's behind: try again later.
    Full,
    /// It isn't running, or may not have it.
    Gone,
}

/// Where held things go when they're due: the running plugins.
pub trait Outlet: Send + Sync {
    /// Give plugin `label` the line `line`, which is `about` that (Gone: it may not have it).
    fn offer(&self, label: &str, line: &Arc<str>, about: &Subject) -> Offer;
}

/// Live things held, at most; beyond this they're dropped (counted as the plugin's queue's are).
const LIVE_MAX: usize = 100_000;
/// A plugin that's behind is offered what's due again after this.
const RETRY: Duration = Duration::from_secs(1);

/// What a finished thing held for a plugin is: only a call is the archive's to follow (it
/// reports on it, and its files wait for that); what a plugin made of one isn't.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    #[default]
    Call,
    Product,
}

/// A finished thing held, for the hold to keep on disk: the path of its call, and what it is.
#[derive(Clone, Copy, Debug)]
pub struct Filed<'a> {
    pub rel: &'a str,
    pub kind: Kind,
}

impl<'a> Filed<'a> {
    pub fn call(rel: &'a str) -> Filed<'a> {
        Filed { rel, kind: Kind::Call }
    }
    pub fn product(rel: &'a str) -> Filed<'a> {
        Filed { rel, kind: Kind::Product }
    }
}

/// Something held for a plugin.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    /// Its plugin's label (`openmhz`, `openmhz#2`).
    plugin: String,
    about: Subject,
    /// When it came, Unix ms (its delay counts from then).
    at_ms: u64,
    /// The message, as the plugin is to read it (a JSON line).
    #[serde(with = "shared_str")]
    line: Arc<str>,
    /// A finished call, or a product of one (the call's path): kept on disk, given after a restart.
    #[serde(skip_serializing_if = "Option::is_none")]
    call: Option<String>,
    /// What `call` is of.
    #[serde(default, skip_serializing_if = "is_call")]
    kind: Kind,
    /// What the archive does with its files (a call's only).
    #[serde(skip_serializing_if = "Option::is_none")]
    ticket: Option<Ticket>,
    /// Its file in the hold folder.
    #[serde(skip)]
    file: Option<PathBuf>,
}

fn is_call(k: &Kind) -> bool {
    *k == Kind::Call
}

/// An `Arc<str>` as a string.
mod shared_str {
    use serde::{Deserialize, Deserializer, Serializer};
    use std::sync::Arc;
    pub fn serialize<S: Serializer>(v: &Arc<str>, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(v)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Arc<str>, D::Error> {
        Ok(String::deserialize(d)?.into())
    }
}

enum To {
    /// Not recording: finished calls wait.
    Nobody,
    /// Recording, with these plugins (None: none running).
    Host(Option<Arc<dyn Outlet>>),
}

struct State {
    /// By when it's due (Unix ms), then order of coming.
    waiting: BTreeMap<(u64, u64), Item>,
    delays: Delays,
    to: To,
    next: u64,
    /// Finished calls held, by plugin label.
    calls: BTreeMap<String, usize>,
    live: usize,
    started: bool,
}

pub struct Hold {
    state: Mutex<State>,
    wake: Condvar,
    /// Where finished calls are kept (None: in memory only).
    dir: Mutex<Option<PathBuf>>,
    /// The files of calls given or dropped that could be neither deleted nor emptied: tried again ([`Self::done_with`]).
    spent: Mutex<Vec<PathBuf>>,
    archive: Arc<Archive>,
    notes: Mutex<Option<Notes>>,
}


impl Hold {
    pub fn new(archive: Arc<Archive>) -> Arc<Hold> {
        let state = State { waiting: BTreeMap::new(), delays: Delays::default(), to: To::Nobody, next: 0, calls: BTreeMap::new(), live: 0, started: false };
        let hold = Arc::new(Hold { state: Mutex::new(state), wake: Condvar::new(), dir: Mutex::new(None), spent: Mutex::default(), archive: archive.clone(), notes: Mutex::new(None) });
        let me = Arc::downgrade(&hold);
        archive.on_failed(Box::new(move |rel| {
            if let Some(h) = me.upgrade() {
                h.failed(rel);
            }
        }));
        hold
    }

    /// Who to tell of what's dropped.
    pub fn set_notes(&self, notes: Notes) {
        *self.notes.lock().unwrap() = Some(notes);
    }

    fn note(&self, plugin: &str, level: Level, text: String) {
        if let Some(n) = self.notes.lock().unwrap().as_ref() {
            n(Note::Log { plugin: plugin.to_string(), level, text });
        }
    }

    /// Keep finished calls in `dir`, and take back those kept there by the run before.
    pub fn open(self: &Arc<Self>, dir: &Path) {
        if let Err(p) = trunk_app::files::make_dir(dir) {
            log::warn!("Plugin hold: held calls can't be kept on disk, so they're lost if the recorder restarts. {p}");
        }
        *self.dir.lock().unwrap() = Some(dir.to_path_buf());
        let mut items = Vec::new();
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = e.path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let text = std::fs::read(&path);
            match text.as_ref().ok().and_then(|b| serde_json::from_slice::<Item>(b).ok()).filter(|i| i.call.is_some()) {
                Some(i) => items.push(Item { file: Some(path), ..i }),
                None => {
                    // (An empty one was given, and couldn't be deleted then: [`Self::done_with`].)
                    if !text.is_ok_and(|b| b.is_empty()) {
                        log::warn!("Plugin hold: {} isn't a held call; removed", path.display());
                    }
                    self.done_with([path]);
                }
            }
        }
        if items.is_empty() {
            return;
        }
        // The archive forgot them with the run before: what's to be done with each call's files, once its plugins have it.
        let mut by_call: BTreeMap<&str, (BTreeSet<String>, Option<&Ticket>)> = BTreeMap::new();
        for i in items.iter().filter(|i| i.kind == Kind::Call) {
            let e = by_call.entry(i.call.as_deref().unwrap()).or_default();
            e.0.insert(i.plugin.clone());
            e.1 = e.1.or(i.ticket.as_ref());
        }
        for (rel, (held, t)) in by_call {
            if let Some(t) = t {
                self.archive.restore(rel, held, t.clone());
            }
        }
        log::info!("Plugin hold: {} call(s) still held for plugins", items.len());
        let mut st = self.state.lock().unwrap();
        for i in items {
            Self::insert(&mut st, i);
        }
        self.start(&mut st);
    }

    /// The delays now (what's waiting is timed again by them).
    pub fn set_delays(self: &Arc<Self>, delays: Delays) {
        let mut st = self.state.lock().unwrap();
        if st.delays == delays {
            return;
        }
        st.delays = delays;
        let items: Vec<Item> = std::mem::take(&mut st.waiting).into_values().collect();
        for i in items {
            Self::insert(&mut st, i);
        }
        self.wake.notify_all();
    }

    /// How long plugin `label` waits for something about `about`.
    pub fn delay(&self, label: &str, about: &Subject) -> Duration {
        self.state.lock().unwrap().delays.delay(label, about.system, about.talkgroup)
    }

    /// The longest any delay is (how long a held call's files may wait).
    pub fn longest(&self) -> Duration {
        self.state.lock().unwrap().delays.longest()
    }

    /// Finished calls held, by plugin label.
    pub fn calls(&self) -> BTreeMap<String, usize> {
        self.state.lock().unwrap().calls.clone()
    }

    /// Recording, with these plugins (None: none running): what's due goes to them.
    pub fn attach(self: &Arc<Self>, to: Option<Arc<dyn Outlet>>) {
        let mut st = self.state.lock().unwrap();
        st.to = To::Host(to);
        self.start(&mut st);
        self.wake.notify_all();
    }

    /// Not recording: finished calls wait for the next recording.
    pub fn detach(&self) {
        self.state.lock().unwrap().to = To::Nobody;
        self.wake.notify_all();
        self.done_with([]);
    }

    /// Hold `line` for plugin `label` (`filed`: it's of that finished call).
    /// False: too much is held already, and it's dropped.
    pub fn push(self: &Arc<Self>, label: &str, about: &Subject, line: &Arc<str>, filed: Option<Filed>) -> bool {
        if filed.is_none() && self.state.lock().unwrap().live >= LIVE_MAX {
            return false;
        }
        self.keep(label, about, line, filed);
        true
    }

    /// As [`push`](Self::push), but never refused: a call's start or end.
    pub fn keep(self: &Arc<Self>, label: &str, about: &Subject, line: &Arc<str>, filed: Option<Filed>) {
        let mut item = Item { plugin: label.to_string(), about: about.clone(), at_ms: crate::clock::unix_ms(), line: line.clone(), call: filed.map(|f| f.rel.to_string()), kind: filed.map_or(Kind::Call, |f| f.kind), ticket: None, file: None };
        if let Some(f) = filed {
            if f.kind == Kind::Call {
                item.ticket = self.archive.ticket(f.rel);
                self.archive.hold(f.rel, label);
            }
            item.file = self.save(&item);
        }
        let ticket = item.ticket.is_some();
        let mut st = self.state.lock().unwrap();
        Self::insert(&mut st, item);
        self.start(&mut st);
        self.wake.notify_all();
        drop(st);
        // (Another plugin may have failed on it before it was among those waiting.)
        if let Some(f) = filed.filter(|f| ticket && self.archive.ticket(f.rel).is_some_and(|t| t.failed)) {
            self.failed(f.rel);
        }
    }

    /// A plugin failed on call `rel`, still held for others: its ticket says so from now on, on
    /// disk too, so the next run keeps its files as this one would.
    fn failed(&self, rel: &str) {
        let mut st = self.state.lock().unwrap();
        for i in st.waiting.values_mut().filter(|i| i.call.as_deref() == Some(rel)) {
            if let Some(t) = i.ticket.as_mut().filter(|t| !t.failed) {
                t.failed = true;
                // (With the lock held: not written again once it's given, and its file deleted.)
                if let Some(Err(e)) = i.file.as_ref().map(|f| Self::write(f, i)) {
                    self.note(&i.plugin, Level::Warning, format!("couldn't write down that a plugin failed on a held call ({e}): its files may not be kept if the recorder restarts first"));
                }
            }
        }
    }

    /// Write `item` to its file `path`.
    fn write(path: &Path, item: &Item) -> Result<(), String> {
        let line = serde_json::to_vec(item).map_err(|e| e.to_string())?;
        Ok(trunk_app::files::write_atomic(path, line)?)
    }

    /// The hold is done with `files`: deleted. One that can't be (a program has it open on Windows)
    /// is emptied, so the next run doesn't give its call again; failing that too, it's tried again
    /// with the next ones, and when recording stops.
    fn done_with(&self, files: impl IntoIterator<Item = PathBuf>) {
        let mut spent = self.spent.lock().unwrap();
        let mut left = std::mem::take(&mut *spent);
        let again = left.len();
        left.extend(files);
        for (k, f) in left.into_iter().enumerate() {
            let Err(e) = trunk_app::files::remove_file(&f) else { continue };
            if trunk_app::files::write(&f, "").is_ok() {
                log::warn!("Plugin hold: a call's file isn't needed any more and couldn't be deleted; emptied instead. {e}");
                continue;
            }
            if k >= again {
                log::warn!("Plugin hold: a call's file isn't needed any more and couldn't be deleted: if it's still there when the recorder restarts, its plugin is given the call again. {e}");
            }
            spent.push(f);
        }
    }

    /// Write a finished call's item to the hold folder; its file.
    fn save(&self, item: &Item) -> Option<PathBuf> {
        let dir = self.dir.lock().unwrap().clone()?;
        let name: String = item.plugin.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = dir.join(format!("{}-{n}-{name}.json", item.at_ms));
        match Self::write(&path, item) {
            Ok(()) => Some(path),
            Err(e) => {
                self.note(&item.plugin, Level::Warning, format!("couldn't keep a held call on disk ({e}): it's lost if the recorder restarts first"));
                None
            }
        }
    }

    fn insert(st: &mut State, item: Item) {
        let due = item.at_ms + st.delays.delay(&item.plugin, item.about.system, item.about.talkgroup).as_millis() as u64;
        Self::insert_at(st, due, item);
    }

    fn insert_at(st: &mut State, due: u64, item: Item) {
        st.next += 1;
        match &item.call {
            Some(_) => *st.calls.entry(item.plugin.clone()).or_default() += 1,
            None => st.live += 1,
        }
        st.waiting.insert((due, st.next), item);
    }

    fn take(st: &mut State, key: (u64, u64)) -> Item {
        let item = st.waiting.remove(&key).unwrap();
        match &item.call {
            Some(_) => {
                if let Some(n) = st.calls.get_mut(&item.plugin) {
                    *n -= 1;
                    if *n == 0 {
                        st.calls.remove(&item.plugin);
                    }
                }
            }
            None => st.live -= 1,
        }
        item
    }

    fn start(self: &Arc<Self>, st: &mut State) {
        if !std::mem::replace(&mut st.started, true) {
            let me = self.clone();
            std::thread::Builder::new().name("plugin-hold".into()).spawn(move || me.run()).expect("thread");
        }
    }

    fn run(&self) {
        let mut st = self.state.lock().unwrap();
        loop {
            let now = crate::clock::unix_ms();
            let due: Vec<(u64, u64)> = st.waiting.range(..(now + 1, 0)).map(|(k, _)| *k).collect();
            let mut given = Vec::new();
            let mut dropped = Vec::new();
            let mut retry = Vec::new();
            for k in due {
                let item = Self::take(&mut st, k);
                let offer = match &st.to {
                    To::Nobody if item.call.is_some() => {
                        retry.push(item);
                        continue;
                    }
                    To::Nobody | To::Host(None) => Offer::Gone,
                    To::Host(Some(o)) => o.offer(&item.plugin, &item.line, &item.about),
                };
                match offer {
                    Offer::Sent => given.push(item),
                    Offer::Full => retry.push(item),
                    Offer::Gone => dropped.push(item),
                }
            }
            let nobody = matches!(st.to, To::Nobody);
            for item in retry {
                Self::insert_at(&mut st, now + RETRY.as_millis() as u64, item);
            }
            let wait = if nobody && st.waiting.values().all(|i| i.call.is_some()) {
                // Nothing to give until a recording starts (or something live comes).
                None
            } else {
                st.waiting.keys().next().map(|k| Duration::from_millis(k.0.saturating_sub(now)))
            };
            if !given.is_empty() || !dropped.is_empty() {
                drop(st);
                self.settle(given, dropped);
                st = self.state.lock().unwrap();
                continue;
            }
            st = match wait {
                Some(w) => self.wake.wait_timeout(st, w.max(Duration::from_millis(5))).unwrap().0,
                None => self.wake.wait(st).unwrap(),
            };
        }
    }

    /// What was given and dropped: its files go, and the archive is told.
    fn settle(&self, given: Vec<Item>, dropped: Vec<Item>) {
        let now = crate::clock::unix_ms();
        for i in given.iter().filter(|i| i.kind == Kind::Call) {
            if let Some(rel) = &i.call {
                // (How long it was held is its part of the call's delivery time.)
                self.archive.release(rel, &i.plugin, now.saturating_sub(i.at_ms));
            }
        }
        // Dropped calls, by plugin, to say once each.
        let mut said: BTreeMap<&str, usize> = BTreeMap::new();
        for i in &dropped {
            if let Some(rel) = &i.call {
                if i.kind == Kind::Call {
                    self.archive.release(rel, &i.plugin, 0);
                    self.archive.result(rel, &i.plugin, trunk_recorder_plugin::Outcome::Skipped, None);
                }
                *said.entry(&i.plugin).or_default() += 1;
            }
        }
        self.done_with(given.iter().chain(&dropped).filter_map(|i| i.file.clone()));
        for (plugin, n) in said {
            self.note(plugin, Level::Warning, format!("{n} held call(s) dropped: it isn't running, or may no longer have them"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Instant;

    /// Plugins that take everything, or are full, or aren't there.
    struct Plugins {
        got: Mutex<Vec<(String, String)>>,
        full: Mutex<bool>,
    }
    impl Outlet for Plugins {
        fn offer(&self, label: &str, line: &Arc<str>, about: &Subject) -> Offer {
            if label == "gone" || (about.decrypted && label != "trusted") {
                return Offer::Gone;
            }
            if *self.full.lock().unwrap() {
                return Offer::Full;
            }
            self.got.lock().unwrap().push((label.to_string(), line.to_string()));
            Offer::Sent
        }
    }

    /// A held call's file, as v0.8.1 and later releases wrote it, is read whole.
    #[test]
    fn a_held_call_of_an_earlier_release_is_read_whole() {
        let ticket = r#""rules": { "archiveWav": true, "archiveM4a": true, "callLog": true, "archiveFilesOnFailure": true }, "base": "/calls/c", "spooled": "/spool/c", "wav": true, "endedMs": 1766600000000"#;
        let item = |ticket: &str| format!(r#"{{ "plugin": "openmhz#2", "about": {{ "system": 1, "talkgroup": 101, "decrypted": true, "site": 3 }}, "atMs": 1766600000000, "line": "{{}}", "call": "c", "kind": "product", "ticket": {{ {ticket} }} }}"#);
        for t in [ticket.to_string(), format!(r#"{ticket}, "failed": true"#)] {
            let i: Item = crate::saved::read_whole(&item(&t), &[]);
            assert_eq!((i.plugin.as_str(), i.call.as_deref()), ("openmhz#2", Some("c")));
        }
    }

    fn delays(v: serde_json::Value) -> Delays {
        Delays::of(&serde_json::from_value(v).unwrap())
    }
    fn about(tg: u32) -> Subject {
        Subject { system: trunk_app::config::SystemId(1), talkgroup: Some(tg), ..Default::default() }
    }
    fn wait_for(f: impl Fn() -> bool) -> bool {
        let t0 = Instant::now();
        while !f() {
            if t0.elapsed() > Duration::from_secs(5) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("trunk-pro-hold-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Held until its delay is up; shortening the delay lets it go now.
    #[test]
    fn held_until_due_and_retimed() {
        let hold = Hold::new(Arc::default());
        hold.set_delays(delays(json!({ "pluginDelays": [{ "delayS": 3600 }] })));
        let out = Arc::new(Plugins { got: Mutex::default(), full: Mutex::new(false) });
        hold.attach(Some(out.clone()));
        assert_eq!(hold.delay("openmhz", &about(1)), Duration::from_secs(3600));
        assert!(hold.push("openmhz", &about(1), &"a\n".into(), None));
        std::thread::sleep(Duration::from_millis(50));
        assert!(out.got.lock().unwrap().is_empty(), "an hour to wait");
        hold.set_delays(delays(json!({ "pluginDelays": [{ "delayS": 3600, "plugins": ["other"] }] })));
        assert!(wait_for(|| out.got.lock().unwrap().len() == 1), "no delay for it now");
        assert_eq!(out.got.lock().unwrap()[0], ("openmhz".to_string(), "a\n".to_string()));
    }

    /// A plugin that's behind gets it a moment later; one not there loses it.
    #[test]
    fn behind_is_retried_and_gone_is_dropped() {
        let archive: Arc<Archive> = Arc::default();
        let hold = Hold::new(archive);
        let out = Arc::new(Plugins { got: Mutex::default(), full: Mutex::new(true) });
        hold.attach(Some(out.clone()));
        hold.push("openmhz", &about(1), &"a\n".into(), Some(Filed::call("dcfd/a")));
        hold.push("gone", &about(1), &"b\n".into(), Some(Filed::call("dcfd/b")));
        hold.push("openmhz", &Subject { decrypted: true, ..about(1) }, &"c\n".into(), Some(Filed::call("dcfd/c")));
        assert!(wait_for(|| !hold.calls().contains_key("gone") && hold.calls().get("openmhz") == Some(&1)), "the one not there, and the decrypted one, dropped");
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(hold.calls().get("openmhz"), Some(&1), "the full one waits");
        *out.full.lock().unwrap() = false;
        assert!(wait_for(|| hold.calls().is_empty()));
        assert_eq!(out.got.lock().unwrap().iter().map(|(_, l)| l.as_str()).collect::<Vec<_>>(), ["a\n"], "a decrypted call isn't given to a plugin that may not have it");
    }

    /// The time a delay rule held a call is told to the delivery timing, as
    /// its part of the call's age.
    #[test]
    fn the_time_held_is_timed() {
        let archive: Arc<Archive> = Arc::default();
        let hold = Hold::new(archive.clone());
        hold.set_delays(delays(json!({ "pluginDelays": [{ "delayS": 1 }] })));
        let out = Arc::new(Plugins { got: Mutex::default(), full: Mutex::new(false) });
        hold.attach(Some(out.clone()));
        let rules = super::super::FileRules { archive_wav: true, archive_m4a: true, call_log: true, archive_files_on_failure: false };
        archive.expect("dcfd/a", &["openmhz".to_string()].into(), rules, &std::env::temp_dir().join("trunk-pro-hold-timed"), None, false, Some(crate::clock::unix_ms()));
        hold.push("openmhz", &about(1), &"call\n".into(), Some(Filed::call("dcfd/a")));
        assert!(wait_for(|| out.got.lock().unwrap().len() == 1));
        std::thread::sleep(Duration::from_millis(200));
        archive.result("dcfd/a", "openmhz", trunk_recorder_plugin::Outcome::Ok, Some(150));
        let t = archive.timing("openmhz");
        assert!((1000..1500).contains(&t.held_ms), "held about the second its rule says: {t:?}");
        assert!(t.age_ms >= t.held_ms + t.upload_ms && t.wait_ms < 500, "{t:?}");
    }

    /// Not recording: a finished call waits for the next recording, live events don't.
    #[test]
    fn calls_wait_for_a_recording() {
        let hold = Hold::new(Arc::default());
        hold.push("openmhz", &about(1), &"call\n".into(), Some(Filed::call("dcfd/a")));
        hold.push("openmhz", &about(1), &"live\n".into(), None);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(hold.calls().get("openmhz"), Some(&1));
        let out = Arc::new(Plugins { got: Mutex::default(), full: Mutex::new(false) });
        hold.attach(Some(out.clone()));
        assert!(wait_for(|| out.got.lock().unwrap().len() == 1));
        assert_eq!(out.got.lock().unwrap()[0].1, "call\n");
    }

    /// A product held for its call's rel isn't the call: dropped, it reports nothing for it, so
    /// the call's files wait for the plugins that really owe a result.
    #[test]
    fn a_held_product_is_not_a_held_call() {
        let archive: Arc<Archive> = Arc::default();
        let hold = Hold::new(archive.clone());
        let rules = super::super::FileRules { archive_wav: false, archive_m4a: false, call_log: false, archive_files_on_failure: false };
        archive.expect("dcfd/a", &["taker".to_string()].into(), rules, &std::env::temp_dir().join("trunk-pro-hold-product"), None, false, None);
        let out = Arc::new(Plugins { got: Mutex::default(), full: Mutex::new(false) });
        hold.attach(Some(out.clone()));
        hold.push("gone", &about(1), &"product\n".into(), Some(Filed::product("dcfd/a")));
        hold.push("openmhz", &about(1), &"product\n".into(), Some(Filed::product("dcfd/a")));
        assert!(wait_for(|| hold.calls().is_empty() && out.got.lock().unwrap().len() == 1), "one dropped, one given");
        std::thread::sleep(Duration::from_millis(50));
        assert!(archive.ticket("dcfd/a").is_some(), "the call still waits for its plugin");
        archive.result("dcfd/a", "taker", trunk_recorder_plugin::Outcome::Ok, None);
        assert!(archive.ticket("dcfd/a").is_none(), "its plugin's report settles it");
    }

    /// Finished calls are kept on disk, and a new run takes them back, with
    /// the archive told what to do with their files.
    #[test]
    fn calls_held_through_a_restart() {
        let dir = folder("restart");
        let archive: Arc<Archive> = Arc::default();
        let rules = super::super::FileRules { archive_wav: false, archive_m4a: false, call_log: false, archive_files_on_failure: false };
        let base = dir.join("rec/dcfd/a");
        std::fs::create_dir_all(base.parent().unwrap()).unwrap();
        std::fs::write(base.with_extension("wav"), b"x").unwrap();
        archive.expect("dcfd/a", &["openmhz".to_string()].into(), rules, &base, None, true, None);
        let hold = Hold::new(archive);
        hold.open(&dir.join("hold"));
        hold.set_delays(delays(json!({ "pluginDelays": [{ "delayS": 3600 }] })));
        hold.push("openmhz", &about(1), &"call\n".into(), Some(Filed::call("dcfd/a")));
        assert_eq!(std::fs::read_dir(dir.join("hold")).unwrap().count(), 1);

        // The next run.
        let archive: Arc<Archive> = Arc::default();
        let hold = Hold::new(archive.clone());
        hold.set_delays(delays(json!({ "pluginDelays": [{ "delayS": 3600 }] })));
        hold.open(&dir.join("hold"));
        assert_eq!(hold.calls().get("openmhz"), Some(&1));
        assert_eq!(archive.ticket("dcfd/a").map(|t| t.base), Some(base.clone()));
        hold.set_delays(Delays::default());
        let out = Arc::new(Plugins { got: Mutex::default(), full: Mutex::new(false) });
        hold.attach(Some(out.clone()));
        assert!(wait_for(|| out.got.lock().unwrap().len() == 1));
        assert!(wait_for(|| std::fs::read_dir(dir.join("hold")).unwrap().count() == 0), "its file goes once it's given");
        // The plugin reports: nothing keeps the call, so its files go.
        archive.result("dcfd/a", "openmhz", trunk_recorder_plugin::Outcome::Ok, None);
        assert!(!base.with_extension("wav").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A plugin fails on a call still held for another, and the recorder restarts, however it
    /// ended: written down as it stopped, or killed. The files are kept as in one run
    /// (`archiveFilesOnFailure`), whenever the failure came.
    #[test]
    fn a_failure_is_remembered_through_a_restart() {
        use trunk_recorder_plugin::Outcome;
        let dir = folder("failed");
        let mut n = 0;
        for (on_failure, first, before_held, stopped) in (0..24).map(|k| (k % 2 == 0, [Outcome::Failed, Outcome::Ok, Outcome::Skipped][k / 2 % 3], k / 6 % 2 == 0, k / 12 == 0)) {
            n += 1;
            let case = format!("keep on failure {on_failure}, {first:?}, before it was held {before_held}, stopped {stopped}");
            let dir = dir.join(n.to_string());
            let base = dir.join("rec/a");
            trunk_app::files::make_dir(base.parent().unwrap()).unwrap();
            std::fs::write(base.with_extension("wav"), b"x").unwrap();
            let rules = super::super::FileRules { archive_wav: false, archive_m4a: false, call_log: false, archive_files_on_failure: on_failure };
            let run = || {
                let archive: Arc<Archive> = Arc::default();
                let hold = Hold::new(archive.clone());
                hold.set_delays(delays(json!({ "pluginDelays": [{ "delayS": 3600, "plugins": ["late"] }] })));
                archive.keep_in(&dir.join("waiting.json"));
                hold.open(&dir.join("hold"));
                (archive, hold)
            };
            let (archive, hold) = run();
            archive.expect("dcfd/a", &["now".to_string(), "late".to_string()].into(), rules, &base, None, true, None);
            if before_held {
                archive.result("dcfd/a", "now", first, None);
            }
            hold.push("late", &about(1), &"call\n".into(), Some(Filed::call("dcfd/a")));
            if !before_held {
                archive.result("dcfd/a", "now", first, None);
            }
            if stopped {
                hold.detach();
                archive.pause();
            }
            // The next run: the other plugin has it, and is done with it.
            let (archive, hold) = run();
            archive.resume();
            hold.set_delays(Delays::default());
            let out = Arc::new(Plugins { got: Mutex::default(), full: Mutex::new(false) });
            hold.attach(Some(out.clone()));
            assert!(wait_for(|| out.got.lock().unwrap().len() == 1), "{case}");
            archive.result("dcfd/a", "late", Outcome::Ok, None);
            assert!(archive.ticket("dcfd/a").is_none(), "{case}: settled");
            assert_eq!(base.with_extension("wav").exists(), on_failure && first == Outcome::Failed, "{case}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A call given whose file can't be deleted isn't given again by the next run: the file is
    /// emptied, or, when that can't be done either, deleted once it can.
    #[test]
    fn a_file_that_cant_be_deleted_isnt_given_again() {
        let dir = folder("undeletable");
        let held = dir.join("hold");
        let run = || {
            let hold = Hold::new(Arc::default());
            hold.open(&held);
            hold
        };
        let files = || std::fs::read_dir(&held).unwrap().flatten().map(|e| e.path()).collect::<Vec<_>>();
        let give = |hold: &Arc<Hold>| {
            let out = Arc::new(Plugins { got: Mutex::default(), full: Mutex::new(false) });
            hold.attach(Some(out.clone()));
            assert!(wait_for(|| out.got.lock().unwrap().len() == 1));
        };
        // Neither deleted nor emptied (a folder stands in for a file another program has locked).
        let hold = run();
        hold.push("openmhz", &about(1), &"call\n".into(), Some(Filed::call("dcfd/a")));
        let f = files().remove(0);
        std::fs::remove_file(&f).unwrap();
        std::fs::create_dir(&f).unwrap();
        give(&hold);
        assert!(wait_for(|| !hold.spent.lock().unwrap().is_empty()), "remembered");
        std::fs::remove_dir(&f).unwrap();
        std::fs::write(&f, b"let go of").unwrap();
        hold.detach();
        assert!(files().is_empty(), "deleted once it can be");
        // Not deleted, but emptied.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let lock = |mode| std::fs::set_permissions(&held, std::fs::Permissions::from_mode(mode)).unwrap();
            let hold = run();
            hold.push("openmhz", &about(1), &"call\n".into(), Some(Filed::call("dcfd/b")));
            let f = files().remove(0);
            lock(0o555);
            give(&hold);
            // (Root deletes it all the same.)
            assert!(wait_for(|| std::fs::metadata(&f).map_or(true, |m| m.len() == 0)), "emptied");
            assert!(run().calls().is_empty(), "the next run has nothing to give");
            lock(0o755);
            run();
            assert!(files().is_empty(), "and deletes it when it can");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
