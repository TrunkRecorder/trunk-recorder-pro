//! The archive: what of a call stays in the recordings folder once the
//! plugins are done with it (Trunk Recorder's audioArchive and compressWav,
//! here a setting for each kind of audio file, callLog and
//! archiveFilesOnFailure).
//!
//! | Setting | On | Off |
//! |---|---|---|
//! | Keep the WAV (`archiveWav`) | kept once the plugins are done | deleted once the plugins are done |
//! | Keep an M4A (`archiveM4a`) | one is made, and kept | one made for a plugin is deleted once the plugins are done |
//! | Keep call JSON (`callLog`) | kept | deleted |
//! | Keep when a plugin fails (`archiveFilesOnFailure`) | any plugin's failure keeps every file written | failures change nothing |
//!
//! Every plugin that takes a finished call reports on it: Ok,
//! Skipped and Declined all mean it's done, Failed that it gave up. The archive knows who owes
//! a report (the labels of the plugins the call goes to, decided once, when its files are
//! planned) and a report from any other changes nothing. A plugin that doesn't report within
//! [`GIVE_UP`] has failed: the recorder says so on its card ([`Archive::set_notes`]), and a
//! report that comes after that isn't counted again. The hour stops while nothing is recording
//! ([`Archive::pause`]). A plugin the host can't give the call to after all is reported for at
//! once: skipped, or failed when it's too far behind to take it. With no plugin taking
//! calls there's nothing to wait for: the two Keep settings alone decide
//! ([`plan`] writes nothing that won't be kept). One kind of audio kept and
//! not there (no .m4a could be made), the other is kept in its place: a
//! call whose audio is to be kept never loses it all.
//!
//! The vocoder frames written for a plugin that takes them ([`FRAMES_EXT`]) have no Keep setting
//! of their own: they're deleted once the plugins are done, but for a failure that keeps every file.
//! Each is written down until then ([`super::frames`]), so one left by a crash goes at the next start.
//!
//! With a RAM spool ([`crate::spool`]), the files that may be deleted wait
//! there: those kept after all (a failure) move to the recordings folder.
//!
//! A call held back from a plugin ([`super::hold`]) isn't given up on while
//! it waits: that plugin's [`GIVE_UP`] counts from when it's given the call.
//! The hold keeps what the archive needs of it ([`Ticket`]) with the call,
//! so it's settled the same after a restart, one a plugin failed on meanwhile too ([`Archive::on_failed`]).
//!
//! The calls still waiting when recording stops are written down ([`Archive::keep_in`]), and
//! taken up again by the next run: their plugins have the hour again from the next recording, and
//! what isn't kept of them is deleted then, not left in the recordings folder for good.
//!
//! It follows every finished call to every plugin it goes to, so it's also
//! where a call's delivery is timed ([`super::timing`]): from the call's end,
//! less what the hold kept it, to each plugin's Ok.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use trunk_recorder_plugin::Outcome;
use trunk_core::metrics::Sink;

use super::frames::FramesLog;
use super::host::{with_ext, Note, Notes};
use super::timing::Totals;

/// A call not settled after this counts as failed (a plugin lost it).
const GIVE_UP: Duration = Duration::from_secs(3600);

/// A call's file rules (its system's recording settings).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileRules {
    /// Keep the WAV.
    pub archive_wav: bool,
    /// Keep an .m4a.
    pub archive_m4a: bool,
    /// Keep the JSON.
    pub call_log: bool,
    /// Keep every file when a plugin fails.
    pub archive_files_on_failure: bool,
}

/// Where a finished call's files go, decided before the plugins have it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Kept whatever the plugins say (written to the recordings folder).
    pub keep_wav: bool,
    pub keep_m4a: bool,
    pub keep_json: bool,
    /// Some audio is kept.
    pub keep_audio: bool,
    /// Written at all: what's kept, and what the plugins have.
    pub write_wav: bool,
    pub write_json: bool,
    /// An .m4a is encoded: to keep (archiveM4a), or for a plugin that wants
    /// one. Should that fail, the WAV is written instead, when it wasn't.
    pub make_m4a: bool,
    /// Its vocoder frames, for a plugin that takes them (never kept for themselves).
    pub write_frames: bool,
    /// What isn't kept may go to the RAM spool.
    pub spool: bool,
}

/// What the plugins take of a finished call ([`super::PluginHost::plugin_audio`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PluginAudio {
    /// The plugins it goes to, by label: each will report on it, and it's given to these alone.
    pub takers: BTreeSet<String>,
    /// One takes the WAV file.
    pub wav: bool,
    /// One wants an .m4a.
    pub m4a: bool,
    /// One takes its vocoder frames.
    pub frames: bool,
}

/// The extension of a call's vocoder frames file ([`trunk_recorder_plugin::CallFiles::frames`]).
pub const FRAMES_EXT: &str = "frames.jsonl";

/// A call's [`Plan`], the one place that says which of its files are
/// written: by its system's `rules`, what its `plugins` take, whether it has
/// `frames` (an analog call has none), and whether there's an `encoder` (for
/// an .m4a). The finish thread writes them, and the plugins are handed them
/// as they are.
pub fn plan(rules: FileRules, plugins: &PluginAudio, frames: bool, encoder: bool) -> Plan {
    let to_plugins = !plugins.takers.is_empty();
    let write_frames = to_plugins && plugins.frames && frames;
    let (keep_wav, keep_m4a, keep_json) = (rules.archive_wav, rules.archive_m4a, rules.call_log);
    let keep_audio = keep_wav || keep_m4a;
    Plan {
        keep_wav,
        keep_m4a,
        keep_json,
        keep_audio,
        // (With no .m4a to be made, the WAV in its place: kept, or for a plugin that wants one.)
        write_wav: keep_wav || (keep_m4a && !encoder) || (to_plugins && (plugins.wav || (plugins.m4a && !encoder))),
        write_json: keep_json || to_plugins,
        make_m4a: encoder && (keep_m4a || (to_plugins && plugins.m4a)),
        write_frames,
        spool: to_plugins && (write_frames || !rules.keeps_all()),
    }
}

impl FileRules {
    pub fn of(r: &crate::config::Recording) -> FileRules {
        FileRules { archive_wav: r.archive_wav, archive_m4a: r.archive_m4a, call_log: r.call_log, archive_files_on_failure: r.archive_files_on_failure }
    }
    /// Nothing to do once the plugins are done.
    fn keeps_all(&self) -> bool {
        self.archive_wav && self.archive_m4a && self.call_log
    }
}

struct Pending {
    /// The plugins (their labels) still to report.
    owed: BTreeSet<String>,
    /// Of those, the ones it's held back from (not given up on meanwhile).
    held: BTreeSet<String>,
    failed: bool,
    rules: FileRules,
    /// The files, without the extension.
    base: PathBuf,
    /// The same in the spool, where the ones only for the plugins are.
    spooled: Option<PathBuf>,
    /// Whether a WAV was written.
    wav: bool,
    since: Instant,
    /// When the call ended, Unix ms (None: not known).
    ended_ms: Option<u64>,
    /// How long it was held back from each plugin it was then given to, ms, by label.
    held_ms: Vec<(String, u64)>,
}

impl Pending {
    /// The call of ticket `t`, no plugin owing it yet.
    fn of(t: Ticket) -> Pending {
        Pending { owed: BTreeSet::new(), held: BTreeSet::new(), failed: t.failed, rules: t.rules, base: t.base, spooled: t.spooled, wav: t.wav, since: Instant::now(), ended_ms: t.ended_ms, held_ms: Vec::new() }
    }
    /// A plugin failed on it, and its rules keep every file then.
    fn keeps_every_file(&self) -> bool {
        self.failed && self.rules.archive_files_on_failure
    }
    /// What the next run needs of it.
    fn ticket(&self) -> Ticket {
        Ticket { rules: self.rules, base: self.base.clone(), spooled: self.spooled.clone(), wav: self.wav, ended_ms: self.ended_ms, failed: self.failed }
    }
}

/// What the archive is to do with a call's files once its plugins are done,
/// kept with a held call so that's done after a restart too ([`Archive::restore`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ticket {
    pub rules: FileRules,
    pub base: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spooled: Option<PathBuf>,
    /// A WAV was written.
    pub wav: bool,
    /// When the call ended, Unix ms, so its delivery is timed after a restart too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<u64>,
    /// A plugin has failed on it, so its files are kept after a restart too (`archiveFilesOnFailure`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
}

/// A call still waiting for its plugins as recording stopped, as it's written down for the
/// next run ([`Archive::keep_in`]).
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "SavedWaiting")]
struct Waiting {
    ticket: Ticket,
    /// The plugins still to report (not those it's held back from: the hold keeps them).
    owed: BTreeSet<String>,
}

/// [`Waiting`] as any release wrote it: v0.8.1 had `failed` beside the ticket, not in it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedWaiting {
    ticket: Ticket,
    owed: BTreeSet<String>,
    #[serde(default)]
    failed: bool,
}

impl From<SavedWaiting> for Waiting {
    fn from(s: SavedWaiting) -> Waiting {
        let failed = s.ticket.failed || s.failed;
        Waiting { ticket: Ticket { failed, ..s.ticket }, owed: s.owed }
    }
}

/// Told what a call kept once its plugins are done: (its path, audio kept, JSON kept).
pub type OnSettle = Box<dyn Fn(&str, bool, bool) + Send + Sync>;

/// Told of a call (its path) a plugin failed on while it's still held back from another.
pub type OnFailed = Box<dyn Fn(&str) + Send + Sync>;

#[derive(Default)]
pub struct Archive {
    pending: Mutex<HashMap<String, Pending>>,
    on_settle: Mutex<Option<OnSettle>>,
    on_failed: Mutex<Option<OnFailed>>,
    /// The recordings folder, which what's kept is moved into out of the
    /// spool (none: moved as it is, as in tests).
    folder: Mutex<Option<Arc<crate::folder::Folder>>>,
    /// Each plugin's delivery timing, by id (its copies together).
    timing: Mutex<BTreeMap<String, Totals>>,
    /// Who to tell of the calls a plugin never reported on.
    notes: Mutex<Option<Notes>>,
    /// The calls given up on, by (path, plugin label), and when: a report that comes late is
    /// known as one, until it's been [`GIVE_UP`] again.
    given_up: Mutex<HashMap<(String, String), Instant>>,
    /// Since when nothing has been recording (the plugins stopped).
    paused: Mutex<Option<Instant>>,
    /// The file the calls still waiting are written to while nothing records ([`Self::keep_in`]).
    kept_in: Mutex<Option<PathBuf>>,
    /// They're written down now ([`Self::closing`]): each report that comes meanwhile writes them again.
    written: std::sync::atomic::AtomicBool,
    /// The calls' frames files, until they're deleted or kept.
    pub frames: FramesLog,
}

impl Archive {
    /// Who to tell what each call kept (the history list).
    pub fn on_settle(&self, f: OnSettle) {
        *self.on_settle.lock().unwrap() = Some(f);
    }

    /// Who to tell of a call a plugin failed on while others are still to be given it (the hold,
    /// which keeps its [`Ticket`] on disk).
    pub fn on_failed(&self, f: OnFailed) {
        *self.on_failed.lock().unwrap() = Some(f);
    }

    /// Who to tell of the calls a plugin never reported on ([`GIVE_UP`]): a `Note::NoResult`
    /// for each plugin that owed it.
    pub fn set_notes(&self, notes: Notes) {
        *self.notes.lock().unwrap() = Some(notes);
    }

    /// Nothing is recording: the hour each plugin has to report on a call stops, as the plugins
    /// have (one that saves its queue reports on them when it's started again). The calls still
    /// waiting are written down, should the recorder be closed before the next recording.
    pub fn pause(&self) {
        self.paused.lock().unwrap().get_or_insert_with(Instant::now);
        self.closing();
    }

    /// The plugins are being stopped: the calls still waiting are written down now, and again as
    /// each report comes while they finish, so the next run has them even if this one is ended
    /// before they have (Windows gives a closed console window about 5 s).
    pub fn closing(&self) {
        self.written.store(true, std::sync::atomic::Ordering::Relaxed);
        self.save();
    }

    /// Write the calls still waiting to `file` whenever recording stops, and take up those the
    /// run before left there: nothing is recording yet, so their hour starts with the next
    /// recording ([`Self::resume`]). Their plugins are owed as they were, by label; one that's
    /// held back from a plugin is the hold's to bring back ([`Self::restore`]).
    pub fn keep_in(&self, file: &Path) {
        *self.kept_in.lock().unwrap() = Some(file.to_path_buf());
        // (It stays until the next recording follows them, [`Self::resume`]: closed before that, they're read again.)
        let Ok(text) = std::fs::read_to_string(file) else { return };
        let left: BTreeMap<String, Waiting> = match serde_json::from_str(&text) {
            Ok(l) => l,
            Err(e) => {
                let _ = trunk_app::files::remove_file(file);
                return log::warn!("The calls that waited for their plugins ({}) can't be read: {e}", file.display());
            }
        };
        if left.is_empty() {
            return;
        }
        log::info!("{} call(s) still waited for their plugins: followed again", left.len());
        self.paused.lock().unwrap().get_or_insert_with(Instant::now);
        let mut p = self.pending.lock().unwrap();
        for (rel, w) in left {
            Self::take_up(&mut p, rel, w.ticket).owed.extend(w.owed);
        }
    }

    /// Keep the list of calls' frames files in `file`, and delete those the run before left for no
    /// call followed again: once every one is ([`Self::keep_in`], [`Self::restore`]). `dir`: the recordings folder.
    pub fn keep_frames_in(&self, file: &Path, dir: &Path) {
        self.frames.keep_in(file);
        let owned = self.pending.lock().unwrap().values().map(|x| x.base.clone()).collect();
        self.frames.drop_orphans(&owned, dir);
    }

    /// Call `rel` of the run before, as ticket `t` says it was: followed already or not (it may be
    /// both written down and held, [`Self::keep_in`] and [`Self::restore`], and either come first).
    fn take_up(p: &mut HashMap<String, Pending>, rel: String, t: Ticket) -> &mut Pending {
        let failed = t.failed;
        let x = p.entry(rel).or_insert_with(|| Pending::of(t));
        x.failed |= failed;
        x
    }

    /// Write down the calls still waiting ([`Self::keep_in`]): none, no file. One only waiting to be
    /// given to a plugin is the hold's, its [`Ticket`] with it.
    fn save(&self) {
        let Some(file) = self.kept_in.lock().unwrap().clone() else { return };
        let left: BTreeMap<String, Waiting> = self
            .pending
            .lock()
            .unwrap()
            .iter()
            .map(|(rel, x)| (rel.clone(), Waiting { ticket: x.ticket(), owed: x.owed.difference(&x.held).cloned().collect() }))
            .filter(|(_, w)| !w.owed.is_empty())
            .collect();
        let done = if left.is_empty() { trunk_app::files::remove_file(&file) } else { trunk_app::files::write_atomic(&file, serde_json::to_vec(&left).unwrap_or_default()) };
        if let Err(e) = done {
            log::warn!("The calls still waiting for their plugins couldn't be written down, so their files stay if the recorder is closed now. {e}");
        }
    }

    /// Recording again: each call's hour goes on from where it stopped.
    pub fn resume(&self) {
        // (They're followed here again: what's written down would be old by the next start.)
        self.written.store(false, std::sync::atomic::Ordering::Relaxed);
        if let Some(file) = self.kept_in.lock().unwrap().as_ref() {
            let _ = trunk_app::files::remove_file(file);
        }
        let Some(at) = self.paused.lock().unwrap().take() else { return };
        let stopped = at.elapsed();
        for x in self.pending.lock().unwrap().values_mut() {
            x.since += stopped;
        }
        for t in self.given_up.lock().unwrap().values_mut() {
            *t += stopped;
        }
    }

    /// The recordings folder: files kept are moved into it through it ([`crate::folder`]).
    pub fn writes_to(&self, f: Arc<crate::folder::Folder>) {
        *self.folder.lock().unwrap() = Some(f);
    }

    fn settle(&self, x: &Pending) -> (bool, bool) {
        let kept = x.keeps_every_file();
        // (Said before they're moved: ended in between, what's in the spool is moved by its sweep, not deleted.)
        if kept {
            self.frames.settled(&x.base, true);
        }
        let done = settle(x, self.folder.lock().unwrap().clone().as_deref());
        if !kept {
            self.frames.settled(&x.base, false);
        }
        done
    }

    fn settled(&self, rel: &str, audio: bool, json: bool) {
        if let Some(f) = self.on_settle.lock().unwrap().as_ref() {
            f(rel, audio, json);
        }
    }

    /// Call `rel` (at `base`, and `spooled`; `wav`: whether a WAV was
    /// written; `ended_ms`: when it ended, Unix ms) goes to the plugins `owed`
    /// (by label), each of which will report on it. With none, it's settled now.
    #[allow(clippy::too_many_arguments)]
    pub fn expect(&self, rel: &str, owed: &BTreeSet<String>, rules: FileRules, base: &Path, spooled: Option<&Path>, wav: bool, ended_ms: Option<u64>) {
        let x = Pending { owed: owed.clone(), ..Pending::of(Ticket { rules, base: base.to_path_buf(), spooled: spooled.map(Path::to_path_buf), wav, ended_ms, failed: false }) };
        self.give_up();
        // (Followed even when nothing waits on its files: its delivery is timed.)
        if owed.is_empty() {
            // (Nothing waits on it, and its entry already says what it keeps.)
            self.settle(&x);
        } else {
            self.pending.lock().unwrap().insert(rel.to_string(), x);
        }
    }

    /// The calls a plugin hasn't reported on in [`GIVE_UP`]: settled as failed, and each plugin
    /// that owed one told ([`Self::set_notes`]). Run as each call is planned and on the monitor's
    /// tick (a quiet system's calls aren't kept longer); not while nothing records ([`Self::pause`]).
    pub fn give_up(&self) {
        if self.paused.lock().unwrap().is_some() {
            return;
        }
        let mut p = self.pending.lock().unwrap();
        let mut lost: Vec<(String, Pending)> = p.extract_if(|_, x| x.held.is_empty() && x.since.elapsed() >= GIVE_UP).collect();
        if lost.is_empty() {
            return;
        }
        {
            // (Before `pending` is let go: a report that comes meanwhile is known to be late.)
            let mut given_up = self.given_up.lock().unwrap();
            given_up.retain(|_, t| t.elapsed() < GIVE_UP);
            // (Those still owing it: the others reported.)
            given_up.extend(lost.iter().flat_map(|(k, x)| x.owed.iter().map(|l| ((k.clone(), l.clone()), Instant::now()))));
        }
        drop(p);
        let notes = self.notes.lock().unwrap().clone();
        // (Oldest first, as they were given.)
        lost.sort_by(|a, b| a.1.since.cmp(&b.1.since).then_with(|| a.0.cmp(&b.0)));
        for (k, mut x) in lost {
            x.failed = true;
            let (audio, json) = self.settle(&x);
            self.settled(&k, audio, json);
            if let Some(n) = &notes {
                for label in x.owed {
                    n(Note::NoResult { plugin: label, path: k.clone() });
                }
            }
        }
    }
    /// What's to be done with call `rel`'s files (None: nothing waits on its plugins).
    pub fn ticket(&self, rel: &str) -> Option<Ticket> {
        self.pending.lock().unwrap().get(rel).map(Pending::ticket)
    }

    /// Call `rel` is held back from its plugin `label`.
    pub fn hold(&self, rel: &str, label: &str) {
        if let Some(x) = self.pending.lock().unwrap().get_mut(rel) {
            x.held.insert(label.to_string());
        }
    }

    /// Call `rel` was given to plugin `label` after it was held back `held_ms`
    /// (whose hour to report starts now).
    pub fn release(&self, rel: &str, label: &str, held_ms: u64) {
        if let Some(x) = self.pending.lock().unwrap().get_mut(rel) {
            x.held.remove(label);
            x.since = Instant::now();
            x.held_ms.push((label.to_string(), held_ms));
        }
    }

    /// After a restart: call `rel` is still held back from the plugins `held` (by label), with
    /// those that had it already, if they were written down ([`Self::keep_in`]: either may come first).
    pub fn restore(&self, rel: &str, held: BTreeSet<String>, t: Ticket) {
        let mut p = self.pending.lock().unwrap();
        let x = Self::take_up(&mut p, rel.to_string(), t);
        x.owed.extend(held.iter().cloned());
        x.held.extend(held);
    }

    /// Plugin `label` (a copy's: `openmhz#2`) reported on call `rel`, its own
    /// time on it `took_ms` when it said. A report from one that doesn't owe it (not a plugin the
    /// call went to, or one that has reported already) changes nothing. True: it's late, the call
    /// given up on already (and said to have no result).
    pub fn result(&self, rel: &str, label: &str, outcome: Outcome, took_ms: Option<u64>) -> bool {
        self.result_at(rel, label, outcome, took_ms, crate::clock::unix_ms())
    }

    /// The same, at `now_ms` (Unix ms).
    fn result_at(&self, rel: &str, label: &str, outcome: Outcome, took_ms: Option<u64>, now_ms: u64) -> bool {
        let mut p = self.pending.lock().unwrap();
        let Some(x) = p.get_mut(rel).filter(|x| x.owed.contains(label)) else {
            // (With `pending` still held, as [`Self::expect`] gives up: never neither.)
            return self.given_up.lock().unwrap().remove(&(rel.to_string(), label.to_string())).is_some();
        };
        x.owed.remove(label);
        let held = x.held_ms.iter().position(|(l, _)| l == label).map_or(0, |i| x.held_ms.swap_remove(i).1);
        if let (Outcome::Ok, Some(ended)) = (outcome, x.ended_ms) {
            let id = trunk_app::config::CopyId::parse(label).0.to_string();
            self.timing.lock().unwrap().entry(id).or_default().delivered(now_ms.saturating_sub(ended), held, took_ms);
        }
        x.failed |= outcome == Outcome::Failed;
        let failed_held = outcome == Outcome::Failed && !x.held.is_empty();
        let done = x.owed.is_empty().then(|| p.remove(rel).unwrap());
        drop(p);
        if failed_held && let Some(f) = self.on_failed.lock().unwrap().as_ref() {
            f(rel);
        }
        if let Some(x) = done {
            let (audio, json) = self.settle(&x);
            self.settled(rel, audio, json);
        }
        if self.written.load(std::sync::atomic::Ordering::Relaxed) {
            self.save();
        }
        false
    }
}

impl Archive {
    /// Each plugin's delivery timing into `sink` ([`Totals::report`]).
    pub fn report(&self, sink: &mut dyn Sink) {
        for (id, t) in self.timing.lock().unwrap().iter_mut() {
            t.report(id, sink);
        }
    }

    #[cfg(test)]
    pub fn timing(&self, id: &str) -> Totals {
        self.timing.lock().unwrap().get(id).copied().unwrap_or_default()
    }

    /// Call `rel` has waited [`GIVE_UP`] already.
    #[cfg(test)]
    pub fn overdue(&self, rel: &str) {
        if let Some(x) = self.pending.lock().unwrap().get_mut(rel) {
            x.since = Instant::now() - GIVE_UP;
        }
    }

    /// Whether the hour is stopped ([`Self::pause`]).
    #[cfg(test)]
    pub fn paused(&self) -> bool {
        self.paused.lock().unwrap().is_some()
    }
}

/// Delete what isn't kept, and move what is out of the spool (into
/// `folder`, which says when it can't be); (audio kept, JSON kept).
fn settle(x: &Pending, folder: Option<&crate::folder::Folder>) -> (bool, bool) {
    let r = x.rules;
    let keep_all = x.keeps_every_file();
    let at = with_ext;
    let places = |ext: &str| [Some(at(&x.base, ext)), x.spooled.as_ref().map(|s| at(s, ext))].into_iter().flatten().collect::<Vec<_>>();
    let m4a = places("m4a").iter().any(|p| p.exists());
    // One kind of audio kept and not there: the other in its place.
    let (keep_wav, keep_m4a) = (r.archive_wav || keep_all || (r.archive_m4a && !m4a), r.archive_m4a || keep_all || (r.archive_wav && !x.wav));
    let audio = r.archive_wav || r.archive_m4a || keep_all;
    let json = r.call_log || keep_all;
    let keep = [("wav", keep_wav), ("m4a", keep_m4a), ("json", json), (FRAMES_EXT, keep_all)];
    for (ext, kept) in keep {
        if !kept {
            for p in places(ext) {
                // (Said: a file that can't be deleted, one a program has open on Windows, stays.)
                if let Err(e) = trunk_app::files::remove_file(&p) {
                    log::warn!("Couldn't delete a call's file it isn't to keep: {e}");
                }
            }
        } else if let Some(s) = x.spooled.as_ref().map(|s| at(s, ext)).filter(|p| p.exists()) {
            match folder {
                Some(f) => {
                    let _ = f.move_in(&s, &at(&x.base, ext));
                }
                None => {
                    if let Err(e) = crate::spool::move_file(&s, &at(&x.base, ext)) {
                        log::warn!("Couldn't move {} out of the spool: {e}", s.display());
                    }
                }
            }
        }
    }
    (audio, json)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder for one test.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("trunk-pro-archive-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    /// A call's files at `base`, those of `exts`.
    fn write(base: &Path, exts: &[&str]) {
        std::fs::create_dir_all(base.parent().unwrap()).unwrap();
        for ext in exts {
            std::fs::write(format!("{}.{ext}", base.display()), b"x").unwrap();
        }
    }
    fn left(base: &Path) -> Vec<&'static str> {
        ["wav", "m4a", "json", FRAMES_EXT].into_iter().filter(|e| Path::new(&format!("{}.{e}", base.display())).exists()).collect()
    }
    /// The plugins `labels`, owing a report.
    fn owe(labels: &[&str]) -> BTreeSet<String> {
        labels.iter().map(|l| l.to_string()).collect()
    }
    /// `n` plugins, `p0`, `p1`, ….
    fn plugins(n: usize) -> BTreeSet<String> {
        (0..n).map(|i| format!("p{i}")).collect()
    }
    fn rules(wav: bool, m4a: bool, json: bool, on_failure: bool) -> FileRules {
        FileRules { archive_wav: wav, archive_m4a: m4a, call_log: json, archive_files_on_failure: on_failure }
    }
    /// The archive follows each call to every plugin, so it times each
    /// delivery: from the call's end, the hold's part, to each plugin's Ok.
    #[test]
    fn deliveries_are_timed_as_the_call_is_followed() {
        let a = Archive::default();
        let keep = rules(true, true, true, false);
        let base = std::env::temp_dir().join("trunk-pro-archive-timed");
        a.expect("dcfd/a", &owe(&["broadcastify", "openmhz#2", "rdioscanner"]), keep, &base, None, false, Some(10_000));
        a.result_at("dcfd/a", "broadcastify", Outcome::Ok, Some(400), 12_500);
        a.release("dcfd/a", "openmhz#2", 60_000);
        a.result_at("dcfd/a", "openmhz#2", Outcome::Ok, Some(300), 71_200);
        a.result_at("dcfd/a", "rdioscanner", Outcome::Failed, Some(9), 13_000);
        let b = a.timing("broadcastify");
        assert_eq!((b.delivered, b.age_ms, b.held_ms, b.upload_ms, b.wait_ms), (1, 2500, 0, 400, 2100));
        let o = a.timing("openmhz");
        assert_eq!((o.age_ms, o.held_ms, o.upload_ms, o.wait_ms), (61_200, 60_000, 300, 900), "a copy counts as its plugin");
        assert_eq!(a.timing("rdioscanner").delivered, 0, "only a delivery is timed");
        assert!(a.ticket("dcfd/a").is_none(), "every plugin has said: settled, though nothing waited on its files");
        // Held through a restart: the ticket keeps when it ended.
        a.expect("dcfd/b", &owe(&["openmhz"]), keep, &base, None, false, Some(20_000));
        let t = a.ticket("dcfd/b").unwrap();
        assert_eq!(t.ended_ms, Some(20_000));
        let next = Archive::default();
        next.restore("dcfd/b", owe(&["openmhz"]), t);
        next.release("dcfd/b", "openmhz", 5000);
        next.result_at("dcfd/b", "openmhz", Outcome::Ok, None, 26_000);
        assert_eq!((next.timing("openmhz").age_ms, next.timing("openmhz").held_ms, next.timing("openmhz").uploads), (6000, 5000, 0));
    }

    const BOOLS: [bool; 2] = [false, true];

    /// What a plugin may answer, or (None) never answer.
    const ANSWERS: [&[Option<Outcome>]; 10] = [
        &[Some(Outcome::Ok)],
        &[Some(Outcome::Skipped)],
        &[Some(Outcome::Declined)],
        &[Some(Outcome::Failed)],
        &[Some(Outcome::Ok), Some(Outcome::Skipped)],
        &[Some(Outcome::Ok), Some(Outcome::Failed)],
        &[Some(Outcome::Skipped), Some(Outcome::Failed)],
        &[Some(Outcome::Failed), Some(Outcome::Failed)],
        &[None],
        &[Some(Outcome::Ok), None],
    ];

    /// The rules, as the documentation's table states them: (WAV, M4A, JSON) kept.
    fn kept(r: FileRules, failed: bool) -> (bool, bool, bool) {
        let rescue = failed && r.archive_files_on_failure;
        (r.archive_wav || rescue, r.archive_m4a || rescue, r.call_log || rescue)
    }

    /// Run a call with the WAV, M4A and JSON written past every
    /// pattern of answers, for every combination of the settings: what's
    /// left is what the table says, and the history is told the same.
    #[test]
    fn what_is_kept_follows_the_table_for_every_case() {
        let dir = folder("table");
        let mut n = 0;
        for (wav, m4a, json, on_failure) in BOOLS.iter().flat_map(|&w| BOOLS.iter().flat_map(move |&m| BOOLS.iter().flat_map(move |&j| BOOLS.map(|f| (w, m, j, f))))) {
            let r = rules(wav, m4a, json, on_failure);
            for answers in ANSWERS {
                n += 1;
                let rel = format!("c{n}");
                let base = dir.join(&rel);
                write(&base, &["wav", "m4a", "json", FRAMES_EXT]);
                let a = Archive::default();
                let told = std::sync::Arc::new(Mutex::new(None));
                let t = told.clone();
                a.on_settle(Box::new(move |_, audio, json| *t.lock().unwrap() = Some((audio, json))));
                a.expect(&rel, &plugins(answers.len()), r, &base, None, true, None);
                for (i, o) in answers.iter().enumerate() {
                    if let Some(o) = o {
                        a.result(&rel, &format!("p{i}"), *o, None);
                    }
                }
                let failed = answers.iter().any(|o| !matches!(o, Some(Outcome::Ok | Outcome::Skipped | Outcome::Declined)));
                if answers.contains(&None) {
                    // A plugin that never answers: an hour on, the next call settles it.
                    a.overdue(&rel);
                    a.expect("next", &owe(&[]), rules(true, true, true, true), &dir.join("next"), None, false, None);
                }
                let (keep_wav, keep_m4a, keep_json) = kept(r, failed);
                let want: Vec<&str> = [("wav", keep_wav), ("m4a", keep_m4a), ("json", keep_json), (FRAMES_EXT, failed && on_failure)].into_iter().filter(|x| x.1).map(|x| x.0).collect();
                let case = format!("wav {wav} m4a {m4a} json {json} keep-on-failure {on_failure}, answers {answers:?}");
                assert_eq!(left(&base), want, "{case}");
                assert_eq!(*told.lock().unwrap(), Some((keep_wav || keep_m4a, keep_json)), "{case}");
                assert!(a.pending.lock().unwrap().is_empty(), "{case}: settled");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #432: the recorder closed with calls still at their plugins. The next run follows them
    /// again, so what isn't kept of them is deleted (a report, or the hour), not left for good;
    /// with a call the hold brings back, whichever comes first.
    #[test]
    fn calls_still_waiting_are_followed_by_the_next_run() {
        let dir = folder("waiting");
        let file = dir.join("plugin-waiting.json");
        let only_m4a = rules(false, true, true, true);
        let a = Archive::default();
        a.keep_in(&file);
        for call in ["reported", "lost", "done", "held"] {
            write(&dir.join(call), &["wav", "m4a", "json"]);
            a.expect(call, &owe(&["quick", "slow"]), only_m4a, &dir.join(call), None, true, None);
            a.result(call, "quick", Outcome::Ok, None);
        }
        a.hold("held", "slow");
        // The plugins are given their time to finish: written down before, and as each reports.
        a.closing();
        let down = || std::fs::read_to_string(&file).unwrap();
        assert!(down().contains("\"done\""), "ended now, the next run has them all");
        a.result("done", "slow", Outcome::Ok, None);
        assert!(!down().contains("\"done\"") && down().contains("\"lost\""), "one reported on meanwhile isn't");
        a.pause();
        assert_eq!(left(&dir.join("done")), ["m4a", "json"]);
        assert_eq!(left(&dir.join("lost")), ["wav", "m4a", "json"], "its plugin still has it");
        // The next run, the hold's call brought back before or after.
        for hold_first in BOOLS {
            let b = Archive::default();
            let held = || b.restore("held", owe(&["slow"]), a.ticket("held").unwrap());
            if hold_first {
                held();
            }
            b.keep_in(&file);
            if !hold_first {
                held();
            }
            assert!(b.paused(), "nothing records yet: their hour hasn't started");
            let waiting: Vec<String> = b.pending.lock().unwrap().iter().map(|(k, x)| format!("{k}:{}", x.owed.iter().cloned().collect::<Vec<_>>().join("+"))).collect::<BTreeSet<_>>().into_iter().collect();
            assert_eq!(waiting, ["held:slow", "lost:slow", "reported:slow"], "those owed still, and no others");
            assert!(file.exists(), "closed again before recording: still written down");
        }
        let b = Archive::default();
        b.keep_in(&file);
        b.resume();
        assert!(!file.exists(), "followed here now");
        b.result("reported", "slow", Outcome::Ok, None);
        assert_eq!(left(&dir.join("reported")), ["m4a", "json"], "a plugin that kept its queue reports: the WAV goes");
        b.overdue("lost");
        b.give_up();
        assert_eq!(left(&dir.join("lost")), ["wav", "m4a", "json"], "never reported: failed, and Keep when a plugin fails is on");
        // Nothing waiting as recording stops: nothing written down.
        b.pause();
        assert!(!file.exists());
        // Recording stops and starts in one run: followed in memory, nothing read twice.
        b.resume();
        b.expect("again", &owe(&["slow"]), only_m4a, &dir.join("again"), None, true, None);
        b.pause();
        assert!(file.exists());
        b.resume();
        assert!(!file.exists());
        assert_eq!(b.pending.lock().unwrap()["again"].owed, owe(&["slow"]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #497: the calls still waiting, as v0.8.1 wrote them (`failed` beside the ticket) and as later
    /// releases do, are taken up whole: one a plugin had failed on keeps its files.
    #[test]
    fn calls_an_earlier_release_left_waiting_keep_that_a_plugin_failed() {
        let dir = folder("releases");
        let ticket = |base: &Path, failed: &str| format!(r#""ticket": {{ "rules": {{ "archiveWav": false, "archiveM4a": false, "callLog": true, "archiveFilesOnFailure": true }}, "base": {base:?}, "spooled": "/spool/c", "wav": true, "endedMs": 1766600000000{failed} }}, "owed": ["openmhz"]"#);
        for (release, in_ticket, beside) in [("0.8.1", "", r#", "failed": true"#), ("0.8.2", r#", "failed": true"#, ""), ("fine", "", "")] {
            let base = dir.join(release);
            let text = format!("{{ {}{beside} }}", ticket(&base, in_ticket));
            let w: Waiting = crate::saved::read_whole(&text, &[("/failed", "/ticket/failed")]);
            assert_eq!(w.ticket.failed, release != "fine", "{release}");
            write(&base, &["wav", "json"]);
            let file = dir.join("plugin-waiting.json");
            std::fs::write(&file, format!(r#"{{ "c": {text} }}"#)).unwrap();
            let a = Archive::default();
            a.keep_in(&file);
            a.resume();
            a.result("c", "openmhz", Outcome::Ok, None);
            assert_eq!(left(&base), if release == "fine" { vec!["json"] } else { vec!["wav", "json"] }, "{release}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The recorder ended without stopping (a crash, a power cut) with calls at their plugins: the next
    /// run deletes the frames files of those nobody follows any more, in the recordings folder and the
    /// spool, and no other: not one a call still waiting has, one a failure kept, nor one it didn't write.
    #[test]
    fn frames_files_a_crash_left_are_deleted_at_the_next_start() {
        let dir = folder("crash");
        let (file, waiting) = (dir.join("plugin-frames.jsonl"), dir.join("plugin-waiting.json"));
        let (capture, spool) = (dir.join("capture"), dir.join("spool"));
        let a = Archive::default();
        a.keep_in(&waiting);
        a.keep_frames_in(&file, &capture);
        let r = rules(true, false, true, true);
        let call = |name: &str, spooled: bool| {
            let (b, s) = (capture.join(name), spooled.then(|| spool.join(name)));
            write(&b, &["wav", "json"]);
            a.frames.writing(&b, s.as_deref());
            write(s.as_ref().unwrap_or(&b), &[FRAMES_EXT]);
            a.expect(name, &owe(&["p"]), r, &b, s.as_deref(), true, None);
        };
        for (name, spooled) in [("done", false), ("kept", true), ("lost", false), ("lost-spooled", true), ("held", false)] {
            call(name, spooled);
        }
        a.result("done", "p", Outcome::Ok, None);
        a.result("kept", "p", Outcome::Failed, None);
        write(&capture.join("copied"), &[FRAMES_EXT]);
        assert_eq!(a.frames.open(), 3, "deleted, or kept: done with");
        // (No pause: nothing is written down of those waiting. The hold has its own, with its ticket.)
        let next = |dir: &Path| {
            let b = Archive::default();
            b.keep_in(&waiting);
            b.restore("held", owe(&["p"]), a.ticket("held").unwrap());
            b.keep_frames_in(&file, dir);
            b
        };
        let there = || ["done", "kept", "copied", "lost", "held"].map(|n| left(&capture.join(n)).contains(&FRAMES_EXT));
        assert_eq!(next(&dir.join("not mounted")).frames.open(), 3, "its drive isn't there: at the next start");
        assert_eq!((there(), left(&spool.join("lost-spooled"))), ([false, true, true, true, true], vec![FRAMES_EXT]));
        let b = next(&capture);
        assert_eq!((there(), left(&spool.join("lost-spooled"))), ([false, true, true, false, true], vec![]));
        assert_eq!(left(&capture.join("lost")), ["wav", "json"], "its other files as they were");
        b.result("held", "p", Outcome::Ok, None);
        assert!(!there()[4] && b.frames.open() == 0, "settled as any call");
        // Stopped, not crashed: the calls written down keep theirs.
        call("waits", false);
        a.pause();
        let b = Archive::default();
        b.keep_in(&waiting);
        b.keep_frames_in(&file, &capture);
        assert_eq!(left(&capture.join("waits")), ["wav", "json", FRAMES_EXT]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Skipped and Declined are the same as Ok, whatever the settings.
    #[test]
    fn skipped_counts_as_done() {
        let dir = folder("skipped");
        for (audio, json, on_failure) in BOOLS.iter().flat_map(|&a| BOOLS.iter().flat_map(move |&j| BOOLS.map(|f| (a, j, f)))) {
            let r = rules(audio, false, json, on_failure);
            let mut got = Vec::new();
            for o in [Outcome::Ok, Outcome::Skipped, Outcome::Declined] {
                let base = dir.join(format!("{audio}{json}{on_failure}{o:?}"));
                write(&base, &["wav", "json"]);
                let a = Archive::default();
                a.expect("x", &owe(&["p"]), r, &base, None, true, None);
                a.result("x", "p", o, None);
                got.push(left(&base));
            }
            assert_eq!((&got[0], &got[0]), (&got[1], &got[2]), "audio {audio} json {json} keep-on-failure {on_failure}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A call given up on is said to have had no result from each plugin that never reported on
    /// it, and from none of those that did; a report that comes after is known to be late.
    #[test]
    fn a_plugin_that_never_reports_is_said_to_have_failed() {
        let dir = folder("never");
        let base = dir.join("a");
        write(&base, &["wav"]);
        let said = Arc::new(Mutex::new(Vec::new()));
        let a = Archive::default();
        let s = said.clone();
        a.set_notes(Arc::new(move |n| {
            if let Note::NoResult { plugin, path } = n {
                s.lock().unwrap().push((plugin, path));
            }
        }));
        let r = rules(false, false, false, false);
        a.expect("sys/a", &owe(&["openmhz", "mcp", "zello#2"]), r, &base, None, true, None);
        assert!(!a.result("sys/a", "openmhz", Outcome::Ok, None), "on time");
        a.expect("sys/b", &owe(&[]), r, &dir.join("b"), None, false, None);
        assert!(said.lock().unwrap().is_empty(), "not before the hour");
        a.overdue("sys/a");
        a.expect("sys/c", &owe(&[]), r, &dir.join("c"), None, false, None);
        let none = |p: &str| (p.to_string(), "sys/a".to_string());
        assert_eq!(*said.lock().unwrap(), [none("mcp"), none("zello#2")]);
        assert!(left(&base).is_empty(), "settled as before");
        assert!(a.result("sys/a", "mcp", Outcome::Failed, None), "late");
        assert!(!a.result("sys/a", "mcp", Outcome::Failed, None), "late once: it owes nothing now");
        assert!(!a.result("sys/a", "openmhz", Outcome::Ok, None), "it reported in time");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// While nothing records, a call's hour stops: it goes on from where it was.
    #[test]
    fn the_hour_stops_while_nothing_records() {
        let dir = folder("paused");
        let a = Archive::default();
        let r = rules(false, false, false, false);
        a.expect("sys/a", &owe(&["mcp"]), r, &dir.join("a"), None, false, None);
        a.overdue("sys/a");
        a.pause();
        a.give_up();
        assert!(a.ticket("sys/a").is_some(), "not on the monitor's tick while stopped");
        // Stopped as long as it had already waited: it had the whole hour still, had it not.
        *a.paused.lock().unwrap() = Some(Instant::now() - GIVE_UP);
        a.resume();
        a.expect("sys/b", &owe(&[]), r, &dir.join("b"), None, false, None);
        assert!(a.ticket("sys/a").is_some(), "not given up on: its hour stopped with the recording");
        a.overdue("sys/a");
        a.give_up();
        assert!(a.ticket("sys/a").is_none(), "an hour of recording on, it is, on the tick: no call need come");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Nothing is deleted until every plugin has answered.
    #[test]
    fn files_wait_for_every_plugin() {
        let dir = folder("wait");
        let base = dir.join("a");
        write(&base, &["wav", "json"]);
        let a = Archive::default();
        a.expect("a", &plugins(3), rules(false, false, false, true), &base, None, true, None);
        a.result("a", "p0", Outcome::Ok, None);
        a.result("a", "p1", Outcome::Skipped, None);
        assert_eq!(left(&base), ["wav", "json"]);
        a.result("a", "p2", Outcome::Ok, None);
        assert!(left(&base).is_empty());
        // An answer about a call that isn't waiting changes nothing.
        a.result("a", "p0", Outcome::Failed, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Who owes a report is the set decided when the call was planned: one from any other plugin,
    /// or a second from one that reported, changes nothing, nor does a report once it's settled.
    #[test]
    fn only_a_plugin_that_owes_a_report_counts() {
        let dir = folder("owed");
        let base = dir.join("a");
        write(&base, &["wav", "json"]);
        let a = Archive::default();
        a.expect("a", &owe(&["openmhz", "rdioscanner"]), rules(false, false, false, true), &base, None, true, None);
        a.result("a", "broadcastify", Outcome::Failed, None);
        a.result("a", "openmhz", Outcome::Ok, None);
        a.result("a", "openmhz", Outcome::Ok, None);
        assert_eq!(left(&base), ["wav", "json"], "a stranger's failure, and openmhz twice, don't settle it or fail it");
        a.result("a", "rdioscanner", Outcome::Skipped, None);
        assert!(left(&base).is_empty() && a.ticket("a").is_none(), "settled by the two it waited on, as if all was well");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// No plugin takes calls: the two Keep settings alone decide, at once,
    /// and nothing that won't be kept is written in the first place.
    #[test]
    fn with_no_plugin_the_keep_settings_alone_decide() {
        let dir = folder("none");
        for (audio, json, on_failure) in BOOLS.iter().flat_map(|&a| BOOLS.iter().flat_map(move |&j| BOOLS.map(|f| (a, j, f)))) {
            let r = rules(audio, false, json, on_failure);
            let base = dir.join(format!("{audio}{json}{on_failure}"));
            write(&base, &["wav", "json"]);
            let a = Archive::default();
            a.expect("x", &owe(&[]), r, &base, None, true, None);
            let want: Vec<&str> = [("wav", audio), ("json", json)].into_iter().filter(|x| x.1).map(|x| x.0).collect();
            assert_eq!(left(&base), want, "audio {audio} json {json} keep-on-failure {on_failure}");
            assert!(a.pending.lock().unwrap().is_empty());
            for (wav, m4a, encoder) in [(false, false, false), (true, true, true), (false, true, true)] {
                let p = plan(r, &PluginAudio { takers: owe(&[]), wav, m4a, frames: true }, true, encoder);
                assert_eq!((p.write_wav, p.write_json, p.make_m4a, p.write_frames, p.spool), (audio, json, false, false, false));
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What's written, and where, before the plugins have the call: the
    /// Keep settings exactly (the WAV for an M4A that can't be made); with
    /// plugins, also what they take (the JSON, the WAV or an M4A made for
    /// them); the spool only when something may be deleted.
    #[test]
    fn the_plan_for_every_case() {
        for (wav, m4a, json, on_failure) in BOOLS.iter().flat_map(|&w| BOOLS.iter().flat_map(move |&m| BOOLS.iter().flat_map(move |&j| BOOLS.map(|f| (w, m, j, f))))) {
            let r = rules(wav, m4a, json, on_failure);
            for takers in [0, 1, 2] {
                for (takes_wav, wants_m4a, encoder) in BOOLS.iter().flat_map(|&w| BOOLS.iter().flat_map(move |&m| BOOLS.map(|e| (w, m, e)))) {
                    let asked = PluginAudio { takers: plugins(takers), wav: takes_wav, m4a: wants_m4a, frames: false };
                    let p = plan(r, &asked, true, encoder);
                    let plugins = takers > 0;
                    let case = format!("wav {wav} m4a {m4a} json {json} keep-on-failure {on_failure}, {takers} plugins taking WAV {takes_wav} M4A {wants_m4a}, encoder {encoder}: {p:?}");
                    assert_eq!((p.keep_wav, p.keep_m4a, p.keep_json, p.keep_audio), (wav, m4a, json, wav || m4a), "{case}");
                    // The WAV: kept, in place of an M4A that can't be made, or a plugin's.
                    assert_eq!(p.write_wav, wav || (m4a && !encoder) || (plugins && (takes_wav || (wants_m4a && !encoder))), "{case}");
                    assert_eq!(p.write_json, json || plugins, "{case}");
                    assert_eq!(p.make_m4a, encoder && (m4a || (plugins && wants_m4a)), "{case}");
                    assert_eq!(p.spool, plugins && !(wav && m4a && json), "{case}");
                    // With its frames asked for: they're all that changes, never kept, so there's always something for the spool.
                    let asked = PluginAudio { frames: true, ..asked };
                    let f = plan(r, &asked, true, encoder);
                    assert_eq!((p.write_frames, f), (false, Plan { write_frames: plugins, spool: plugins, ..p }), "{case}");
                    // Asked for of an analog call, which has none: as if they weren't.
                    assert_eq!(plan(r, &asked, false, encoder), p, "{case}");
                }
            }
        }
    }

    /// With a RAM spool: what may be deleted waits there, and what's kept
    /// after all (a failure) moves to the recordings folder.
    #[test]
    fn spooled_files_go_or_move_to_the_recordings_folder() {
        let dir = folder("spool");
        let (capture, spool) = (dir.join("capture"), dir.join("spool"));
        let a = Archive::default();
        let plugins_only = rules(false, false, false, true);
        let call = |name: &str, kept: &[&str], spooled: &[&str]| {
            let (b, s) = (capture.join("sys").join(name), spool.join("sys").join(name));
            write(&b, kept);
            write(&s, spooled);
            (b, s)
        };
        // Done: nothing is left anywhere.
        let (b, s) = call("a", &[], &["json", "m4a"]);
        a.expect("a", &owe(&["p"]), plugins_only, &b, Some(&s), false, None);
        a.result("a", "p", Outcome::Ok, None);
        assert!(left(&b).is_empty() && left(&s).is_empty());
        // Failed: the M4A (the only audio) and the JSON move to the recordings folder.
        let (b, s) = call("b", &[], &["json", "m4a"]);
        a.expect("b", &owe(&["p"]), plugins_only, &b, Some(&s), false, None);
        a.result("b", "p", Outcome::Failed, None);
        assert_eq!((left(&b), left(&s)), (vec!["m4a", "json"], vec![]));
        // Failed, but failures change nothing: gone.
        let (b, s) = call("c", &[], &["json", "m4a"]);
        a.expect("c", &owe(&["p"]), rules(false, false, false, false), &b, Some(&s), false, None);
        a.result("c", "p", Outcome::Failed, None);
        assert!(left(&b).is_empty() && left(&s).is_empty());
        // The JSON kept, written to the recordings folder; the spooled M4A goes.
        let (b, s) = call("d", &["json"], &["m4a"]);
        a.expect("d", &owe(&["p"]), rules(false, false, true, true), &b, Some(&s), false, None);
        a.result("d", "p", Outcome::Skipped, None);
        assert_eq!((left(&b), left(&s)), (vec!["json"], vec![]));
        // Never answered: after an hour it has failed, so it moves to the recordings folder…
        let (b, s) = call("e", &[], &["json", "m4a"]);
        a.expect("e", &owe(&["p"]), plugins_only, &b, Some(&s), false, None);
        a.pending.lock().unwrap().get_mut("e").unwrap().since = Instant::now() - GIVE_UP;
        a.expect("next", &owe(&[]), plugins_only, &capture.join("sys/next"), None, false, None);
        assert_eq!((left(&b), left(&s)), (vec!["m4a", "json"], vec![]));
        // …or, with failures changing nothing, goes.
        let (b, s) = call("f", &[], &["json", "m4a"]);
        a.expect("f", &owe(&["p"]), rules(false, false, false, false), &b, Some(&s), false, None);
        a.pending.lock().unwrap().get_mut("f").unwrap().since = Instant::now() - GIVE_UP;
        a.expect("next", &owe(&[]), plugins_only, &capture.join("sys/next"), None, false, None);
        assert!(left(&b).is_empty() && left(&s).is_empty() && a.pending.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
