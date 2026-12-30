//! A new version's first run, until it's well, and going back when it isn't. The note ([`super::note`]) says at each start
//! what's what ([`begin`]):
//!
//! - **The new version, for the first time**: it's on trial. A watch of its own looks whether its web server answers and, if
//!   it was recording, whether it records again; once that has been so for a while, the version it replaced goes
//!   ([`well`]). If it ends in [`crate::fatal`], a panic, a crash ([`super::crash`]) or a recording that doesn't start before
//!   that, or isn't well in time, it goes back ([`gone_wrong`]).
//! - **The new version, again**: it stopped before it was well and something started it again (systemd, a person): it goes back.
//! - **The old version**: the update failed and it's back, or it was cut short before anything was replaced. It puts the
//!   store's copy back, clears up, says what happened and records again.
//!
//! (Where a platform wants a new version watched from beside it, its first start with no old one there to do that starts it
//! again in a process of its own, and does: [`Platform::watches`].)
//!
//! Going back is: the reason in the note, the recording ended and its calls saved, the old program put back, and that
//! started ([`super::restart`]). The old version sees to the rest as it starts, whoever starts it.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use trunk_app::files;
use trunk_app::protocol::{Phase, UpdateStage, UpdateState};

use super::install::{self, Install, REPLACES};
use super::note::{self, Note, StoreCopy};
use super::{given, say, Platform};
use crate::db::sqlite::beside;
use crate::runtime::Ctx;
use crate::Args;

/// How often the watch looks.
const LOOK: Duration = Duration::from_millis(250);
/// How long the recording may take to end, and the store to be written, before it goes back all the same.
const ENDING: Duration = Duration::from_secs(20);
/// How long clearing up is tried again (Windows keeps a program's file while it runs: the old version's, till it has ended).
const CLEARING: Duration = Duration::from_secs(60);
/// What a new version ends with when the one it replaces, still there, puts itself back.
const GIVEN_UP: i32 = 3;

/// What this start is, by the note an update left.
#[derive(Default)]
pub struct Began {
    /// It takes up from the run before: whether to record (over `--start` and `server.autoStart`). None: as it's told.
    pub resume: Option<bool>,
    /// The port and the store may still be held for a moment by the version it takes over from: they're waited for. (In the
    /// same process too: on a Mac, what the program before had open can outlast the exec by as long as its threads take to end.)
    pub waits: bool,
    /// The update that failed, for the interface.
    pub failed: Option<UpdateState>,
}

/// The new version on trial.
struct Trying {
    note: Note,
    file: PathBuf,
    install: Install,
    /// The process it takes over from, when that waits for it ([`super::restart::hand_over`]).
    waited: Option<u32>,
    /// The recorder and its address, once it's there.
    ctx: Option<(Weak<Ctx>, SocketAddr)>,
}

/// Whether this version is on trial.
enum Held {
    Not,
    Trying(Box<Trying>),
    /// It's going back: nothing else ends the program meanwhile.
    Going,
}

static HELD: Mutex<Held> = Mutex::new(Held::Not);

fn held() -> std::sync::MutexGuard<'static, Held> {
    HELD.lock().unwrap_or_else(|e| e.into_inner())
}

/// This version is no longer on trial. None: it wasn't (or it's going back already, which goes on).
fn over() -> Option<Box<Trying>> {
    let mut held = held();
    match std::mem::replace(&mut *held, Held::Not) {
        Held::Trying(t) => Some(t),
        was => {
            *held = was;
            None
        }
    }
}

/// How it ends is this version's own affair again.
fn disarm() {
    #[cfg(unix)]
    super::crash::disarm();
    given::platform().on_trial(false);
}

/// What's to do about an update as the recorder starts (`a`: its arguments), before it reads its config: see above. It
/// may not return: a new version that didn't do goes back here.
pub fn begin(a: &Args) -> Began {
    let file = note::file();
    let replaces: Option<u32> = a.get(REPLACES).and_then(|p| p.parse().ok());
    let mut began = Began { waits: replaces.is_some(), ..Default::default() };
    let Some(install) = install::this() else { return began };
    let Some(mut note) = left_to_this(&file, replaces) else {
        super::ready::sweep(install.folder());
        return began;
    };
    // (The old version, run from where it's kept as it couldn't be put back.)
    let aside = install.program.ancestors().any(|a| a.file_name() == note.folder.file_name() && crate::paths::same(a, &note.folder));
    if !crate::paths::same(&install.program, &note.program) && !aside {
        say(log::Level::Info, &format!("{} is about {}, not this copy: left as it is", file.display(), note.program.display()));
        return began;
    }
    if note.well {
        clear(&note, &file);
        return began;
    }
    began.waits = true;
    let (version, from, to) = (given::version(), note.from.clone(), note.to.clone());
    if version == to {
        let first = note.starts == 0 && note.failed.is_none();
        if first && replaces.is_none() && given::platform().watches() {
            // (As the old version does that was running when it was updated.)
            note.by = Some(std::process::id());
            if let Err(e) = note.write(&file) {
                say(log::Level::Warn, &format!("The update's note isn't written: {e}"));
            }
            super::restart::hand_over(install, &file);
            std::process::exit(0);
        }
        let why = note.failed.clone().unwrap_or_else(|| "it stopped before it was ready".into());
        (note.starts, note.pid) = (note.starts + 1, Some(std::process::id()));
        note.by = replaces;
        if let Err(e) = note.write(&file) {
            say(log::Level::Warn, &format!("The update's note isn't written: {e}"));
        }
        began.resume = note.recording;
        #[cfg(unix)]
        if first && given::platform().restart() == super::Restart::InPlace {
            // (Root's to put back: it's only started again, and goes back as a second start does.)
            let put_back = if note.by_root { Some(Box::new(|| {}) as _) } else { given::platform().put_back_crashed(install, &note.old) };
            if let Some(put_back) = put_back {
                super::crash::arm(put_back, &note.program, &install.args);
            }
        }
        given::platform().on_trial(true);
        let by = Instant::now() + Duration::from_secs(note.wait_s);
        *held() = Held::Trying(Box::new(Trying { note, file, install: install.clone(), waited: replaces, ctx: None }));
        if first {
            say(log::Level::Info, &format!("Updated from {from}. That one is kept until this one is well"));
            let _ = std::thread::Builder::new().name("update-watch".into()).spawn(move || watch(by));
        } else {
            gone_wrong(&why);
        }
        return began;
    }
    if version != from {
        say(log::Level::Warn, &format!("The update from {from} to {to} was never finished, and this is {version}: what was kept of {from} is removed"));
        if let Some(s) = &note.store {
            say(log::Level::Warn, &format!("The call store as {from} had it is {}", s.copy.display()));
        }
        note.store = None;
        clear(&note, &file);
        return began;
    }
    // The old version. (The new one may have run without having got to say how it went. One that has let go of everything
    // already isn't waited for: it may stay.)
    if let Some(pid) = replaces.filter(|_| note.by == replaces) {
        super::restart::wait_gone(pid);
    }
    if !aside {
        given::platform().put_back_rest(install, &note.old);
    }
    if note.failed.is_some() || note.starts > 0 || note.pid.is_some() {
        if let Some(s) = note.store.take() {
            match restore(&s) {
                Ok(()) => say(log::Level::Info, "The call store is back as it was before the update"),
                Err(e) => say(log::Level::Error, &format!("The call store isn't back as it was before the update: {e}. The copy is {}", s.copy.display())),
            }
        }
        let why = note.failed.clone().unwrap_or_else(|| "it stopped before it was ready".into());
        let message = format!("Trunk Recorder Pro {to} didn't work here, so {from} is back: {why}");
        say(log::Level::Error, &message);
        began.failed = Some(UpdateState { stage: UpdateStage::Failed, version: Some(to), message: Some(message), findings: Vec::new() });
    } else {
        say(log::Level::Info, &format!("The update to {to} was cut short before anything was replaced"));
    }
    began.resume = note.recording;
    if aside {
        // (Kept, with what's in it: the next start of the program at its place tries to put it back again.)
        let _ = note.write(&file);
    } else if !clear(&note, &file) {
        // (What's here already has been said and done: there's only that left.)
        note.well = true;
        let _ = std::thread::Builder::new().name("update-clear".into()).spawn(move || clear_all(&note, &file));
    }
    began
}

/// The note, once no other process is at the update it's about. The recorder may be opened again in the middle of one (its page
/// or its icon went, for a moment): that start isn't the new version's second, and has nothing to put back or to clear up. It
/// waits for the others, and then finds the recorder running. `replaces`: the process this one was started by, to take over.
fn left_to_this(file: &std::path::Path, replaces: Option<u32>) -> Option<Note> {
    let (started, mut said) = (Instant::now(), false);
    loop {
        let note = Note::read(file)?;
        let other = |p: &&u32| **p != std::process::id() && Some(**p) != replaces && Note::is_at_it(**p, file);
        let at_it = [&note.by, &note.pid].into_iter().flatten().find(other).filter(|_| !note.well);
        let Some(pid) = at_it.filter(|_| started.elapsed() < super::restart::longest(&note)) else { return Some(note) };
        if !std::mem::replace(&mut said, true) {
            say(log::Level::Info, &format!("The recorder is being updated to {} (process {pid}): waiting for that", note.to));
        }
        std::thread::sleep(LOOK);
    }
}

/// The copy of the store back in the store's place, without what the new version's had pending. (Not there: it's back already.)
fn restore(s: &StoreCopy) -> Result<(), String> {
    if !s.copy.is_file() {
        return Ok(());
    }
    for end in ["-wal", "-shm"] {
        files::remove_file(&beside(&s.store, end))?;
    }
    Ok(files::rename(&s.copy, &s.store)?)
}

/// Remove what an update kept, then its note. False: something is still there (and the note, for the next start to try).
fn clear(note: &Note, file: &std::path::Path) -> bool {
    let copy = note.store.iter().try_for_each(|s| [s.copy.clone(), beside(&s.copy, ".tmp")].iter().try_for_each(|p| files::remove_file(p)));
    if let Err(p) = copy.and_then(|()| if note.by_root { Ok(()) } else { files::remove_dir_all(&note.folder) }) {
        log::debug!("What an update kept isn't removed yet. {p}");
        return false;
    }
    if let Err(p) = files::remove_file(file) {
        say(log::Level::Warn, &format!("The update's note is left. {p}"));
        return false;
    }
    true
}

/// Say in the note that there's only clearing up left, and do it, tried again for a while.
fn clear_all(note: &Note, file: &std::path::Path) {
    if let Err(e) = note.write(file) {
        say(log::Level::Warn, &format!("The update's note isn't written: {e}"));
    }
    let until = Instant::now() + CLEARING;
    while !clear(note, file) && Instant::now() < until {
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// The recorder is there, listening on `addr`: what's shown of an update that failed, and, on trial, what the watch looks at.
pub fn running(ctx: &Arc<Ctx>, began: &Began, addr: SocketAddr) {
    if let Some(state) = &began.failed {
        ctx.updater.tell(ctx, state.clone());
    }
    if let Held::Trying(t) = &mut *held() {
        t.ctx = Some((Arc::downgrade(ctx), addr));
    }
}

/// Watch this version until it's well, or its time (`by`) is up.
fn watch(by: Instant) {
    let mut since: Option<Instant> = None;
    loop {
        std::thread::sleep(LOOK);
        let (ctx, recording) = match &*held() {
            Held::Trying(t) => (t.ctx.as_ref().and_then(|(c, a)| Some((c.upgrade()?, *a))), t.note.recording == Some(true)),
            _ => return,
        };
        let is = match ctx {
            None => Err("it hasn't got as far as its web server".to_string()),
            Some((ctx, addr)) => is_well(&ctx, addr, recording),
        };
        match is {
            Ok(()) if since.get_or_insert_with(Instant::now).elapsed() >= given::settled() => {
                return match given::platform().settled() {
                    Ok(()) => well(),
                    Err(why) => gone_wrong(&why),
                };
            }
            Ok(()) => {}
            Err(why) => {
                since = None;
                if Instant::now() > by {
                    return gone_wrong(&why);
                }
            }
        }
    }
}

/// Whether the recorder does what it's there for: its web server answers and, if it's to be `recording`, it is. Err: what
/// it doesn't do yet.
fn is_well(ctx: &Arc<Ctx>, addr: SocketAddr, recording: bool) -> Result<(), String> {
    let p = ctx.phase.lock().unwrap().clone();
    // (Idle with nothing said is somebody's Stop, or a run of capture files that ended.)
    let records = !recording || p.phase == Phase::Running || (p.phase == Phase::Idle && p.error.is_none());
    if !records {
        return Err(p.error.map_or_else(|| "it didn't start recording".into(), |e| format!("it didn't record: {e}")));
    }
    if answering(addr).as_deref() != Some(given::version()) {
        return Err("its web server didn't answer".into());
    }
    Ok(())
}

/// The version of the recorder that answers at `addr` (over HTTP: an HTTPS port answers this over it too). None: nothing
/// does, or it isn't one.
pub fn answering(addr: SocketAddr) -> Option<String> {
    use std::io::{Read, Write};
    // (Listening on every address: asked on this computer's own.)
    let ip = match addr.ip() {
        ip if !ip.is_unspecified() => ip,
        IpAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
        IpAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
    };
    let mut s = std::net::TcpStream::connect_timeout(&SocketAddr::new(ip, addr.port()), Duration::from_secs(1)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    s.write_all(b"GET /api/version HTTP/1.0\r\nHost: localhost\r\n\r\n").ok()?;
    let mut said = String::new();
    let _ = s.take(64 << 10).read_to_string(&mut said);
    let v: serde_json::Value = serde_json::from_str(said.split_once("\r\n\r\n")?.1).ok()?;
    (v["app"] == crate::server::APP_ID).then(|| v["version"].as_str().unwrap_or_default().to_string())
}

/// This version is well: the one it replaced goes.
fn well() {
    let Some(mut t) = over() else { return };
    disarm();
    say(log::Level::Info, &format!("Updated to {}, and well: {} is removed", t.note.to, t.note.from));
    t.note.well = true;
    clear_all(&t.note, &t.file);
}

/// The recorder ended in good order before it was known to be well (Quit, a stop of its service): its next start is a
/// first one again.
pub fn ended() {
    let Some(mut t) = over() else { return };
    disarm();
    t.note.starts = 0;
    if let Err(e) = t.note.write(&t.file) {
        log::warn!("The update's note isn't written: {e}");
    }
    given::platform().stopped();
}

/// Whether this version is on trial.
pub fn trying() -> bool {
    matches!(&*held(), Held::Trying(_))
}

/// The program is about to end, or do no good, because of `why`: if it's a new version on trial, go back to the one before
/// it, which doesn't return. Else nothing (nor when there's nothing to go back to: this one is all there is).
pub fn gone_wrong(why: &str) {
    let was = std::mem::replace(&mut *held(), Held::Going);
    let t = match was {
        Held::Trying(t) => t,
        Held::Not => {
            *held() = Held::Not;
            return;
        }
        // (Another thread is at it: the program doesn't end under it.)
        Held::Going => loop {
            std::thread::sleep(Duration::from_secs(1));
        },
    };
    let Trying { mut note, file, install, waited, ctx } = *t;
    let done = ctx.is_none();
    say(log::Level::Error, &format!("Trunk Recorder Pro {} isn't well: {why}. Going back to {}", note.to, note.from));
    note.failed.get_or_insert_with(|| why.to_string());
    if let Err(e) = note.write(&file) {
        say(log::Level::Error, &format!("The update's note isn't written: {e}"));
    }
    if let Some((ctx, _)) = ctx.and_then(|(c, a)| Some((c.upgrade()?, a))) {
        // (On a thread of its own, for so long: what's wrong may be that it can't end.)
        let (done, ended) = mpsc::channel();
        std::thread::spawn(move || {
            ctx.quit();
            ctx.db.checkpoint();
            let _ = ctx.db.flush();
            let _ = done.send(());
        });
        let _ = ended.recv_timeout(ENDING);
    }
    disarm();
    if waited.is_some_and(crate::platform::process_runs) {
        // (It puts itself back: this one's port and store are free once it has ended.)
        std::process::exit(GIVEN_UP);
    }
    put_back(&install, &note, done);
    *held() = Held::Not;
}

/// Put the old version back and start it, as this process or in its place: it doesn't return, unless there's no old version
/// to go back to. `done`: nothing is open here any more ([`super::restart::relaunch`]).
pub fn put_back(install: &Install, note: &Note, done: bool) {
    let platform: &dyn Platform = given::platform();
    // (Who sees to it from here: the old version, once this process has ended, or at once.)
    let by = Some(std::process::id()).filter(|_| !(done && platform.stays()));
    if let Err(e) = (Note { by, ..note.clone() }).write(&note::file()) {
        say(log::Level::Error, &format!("The update's note isn't written: {e}"));
    }
    let failed = match platform.put_back(install, &note.old) {
        Ok(()) => super::restart::relaunch(install, done),
        Err(e) => e,
    };
    say(log::Level::Error, &format!("{} isn't back in its place: {failed}", note.from));
    let program = platform.program_in(&note.old);
    if program.is_file() {
        // (Run from where it's kept: better than none.)
        let e = super::restart::relaunch(&install.kept_at(program, note.old.clone()), done);
        say(log::Level::Error, &format!("{} can't be started from {} either: {e}", note.from, note.old.display()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What answers as a recorder does says its version, whatever else is listening doesn't.
    #[test]
    fn a_recorder_is_known_by_its_answer() {
        let at = |body: &'static str| crate::http::answering(200, body).trim_start_matches("http://").parse::<SocketAddr>().unwrap();
        assert_eq!(answering(at(r#"{"app":"trunk-pro","version":"1.2.3","api":3}"#)).as_deref(), Some("1.2.3"));
        assert_eq!(answering(at(r#"{"app":"other","version":"1.2.3"}"#)), None);
        assert_eq!(answering(at("hello")), None);
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert_eq!(answering(closed), None);
    }

    /// The store's copy goes back whole: what the new version had pending in its own isn't taken for the copy's.
    #[test]
    fn the_store_goes_back_whole() {
        let dir = crate::db::TestDir::new("update-restore");
        let s = StoreCopy { store: dir.join("s.sqlite"), copy: dir.join("s.sqlite.before-2.0.0") };
        for (f, text) in [("s.sqlite", "new"), ("s.sqlite-wal", "new"), ("s.sqlite-shm", "new"), ("s.sqlite.before-2.0.0", "old")] {
            std::fs::write(dir.join(f), text).unwrap();
        }
        restore(&s).unwrap();
        assert_eq!(std::fs::read_to_string(&s.store).unwrap(), "old");
        assert_eq!(std::fs::read_dir(&*dir).unwrap().count(), 1);
        restore(&s).unwrap();
        assert_eq!(std::fs::read_to_string(&s.store).unwrap(), "old", "again: there's nothing more to do");
    }

    /// A program that isn't on trial has nothing to go back to: what ends it ends it.
    #[test]
    fn a_version_that_isn_t_on_trial_stays() {
        gone_wrong("whatever");
        ended();
        assert!(!trying());
        // (One that's going back is, whatever is found of it meanwhile.)
        *held() = Held::Going;
        assert!(over().is_none() && matches!(*held(), Held::Going));
        *held() = Held::Not;
    }
}
