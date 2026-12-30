//! Root's side: `sudo trunk-pro update`, where the program is root's.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use trunk_app::files;
use trunk_app::protocol::UpdateStage;

use super::{Door, Line, Running, Says, Told, CALL};
use crate::store::Staging;
use crate::update::install::{self, Install};
use crate::update::ready::{self, Unpacked};
use crate::update::cli::{agreed, out, progress};
use crate::update::given;
use crate::Args;

/// How long a recorder may take to come when it's called.
const COMES: Duration = Duration::from_secs(10);
/// How long it may take over the trial: longer than that may itself.
const TRIAL: Duration = Duration::from_secs(150);
/// How long it may take to stop: its store is copied, if the new version changes that.
const STOPS: Duration = Duration::from_secs(30 * 60);
/// How long one that was stopped before it was well has to come back: its service may be starting it again.
const RESTARTS: Duration = Duration::from_secs(20);

/// A recorder that came when it was called.
struct Recorder {
    /// For the person: "joe's recorder".
    who: String,
    uid: u32,
    note: PathBuf,
    line: Line,
    findings: Vec<String>,
    wait_s: u64,
    is: Is,
}

enum Is {
    /// Not heard of since it was told to start again.
    Out,
    Well(Line),
    /// Stopped before it was known to be well, since when.
    Stopped(Instant),
    /// Told that the old version is back.
    Back,
}

pub fn update(a: &Args) -> Result<(), String> {
    let install = install::this().ok_or("Its own program wasn't found.")?;
    let folder = install.folder();
    let owner = std::fs::metadata(folder).map_err(|e| format!("{}: {e}", folder.display()))?.uid();
    if !given::is_root(owner) {
        let name = files::user_name(owner);
        return Err(format!("{} belongs to {name}, not to root: update it as {name}, without sudo.", folder.display()));
    }
    // (What's made is for everyone to read and run, whatever root's own files are: the recorders' users try it.)
    // SAFETY: sets a number of this process.
    unsafe { libc::umask(0o022) };
    let door = Door::open()?;
    let new = ready::unpacked(install, &|stage, v| progress(stage, v.unwrap_or_default()))?;
    // (Here too: with no recorder running it's all that's tried.)
    is_version(&given::platform().program_in(&new.new), &new.version)?;
    let (mut recorders, others) = call(&door, given::running(&install.program));
    let done = go(a, install, &door, new, &mut recorders);
    if let Err(why) = &done {
        // (Those that went back know. The rest record on.)
        recorders.iter_mut().for_each(|r| drop(r.line.say(&Told::Never { why: why.clone() })));
        return done.map(|_| ());
    }
    for r in &others {
        out(&format!("{} (process {}) goes on as it is, and can't be told to start again: restart it to run the new version.", whose(r.uid), r.pid));
    }
    Ok(())
}

/// Try `new` on the `recorders` that came, put it in place, and see them over to it. Err: it's as it was, or is again.
fn go(a: &Args, install: &Install, door: &Door, new: Unpacked, recorders: &mut [Recorder]) -> Result<(), String> {
    let Unpacked { version, folder, new } = new;
    if !recorders.is_empty() {
        progress(UpdateStage::Trying, &version);
    }
    let offer = Told::Try { version: version.clone(), program: install.program.clone(), folder: folder.path().into(), new: new.clone() };
    // (All at once, then each heard.)
    recorders.iter_mut().for_each(|r| drop(r.line.say(&offer)));
    for r in recorders.iter_mut() {
        match r.line.hear(TRIAL) {
            Ok(Says::Can { findings, wait_s }) => (r.findings, r.wait_s) = (findings, wait_s),
            other => return Err(format!("{} can't go over to {version}: {}. Nothing was changed.", r.who, no(other))),
        }
    }
    let findings: Vec<String> = recorders.iter().flat_map(|r| r.findings.iter().map(|f| format!("{}: {}", r.who, plain(f)))).collect();
    if !findings.is_empty() {
        agreed(a, &version, &findings).inspect_err(|_| {
            recorders.iter_mut().for_each(|r| drop(r.line.say(&Told::Never { why: format!("Installing {version} was called off, where sudo trunk-pro update was run.") })));
        })?;
    }
    see_it_through();
    if !recorders.is_empty() {
        progress(UpdateStage::Stopping, &version);
    }
    recorders.iter_mut().for_each(|r| drop(r.line.say(&Told::GoOn)));
    for r in recorders.iter_mut() {
        match r.line.hear(STOPS) {
            Ok(Says::Stopped) => {}
            other => return Err(format!("{} didn't stop for {version}: {}. Nothing was changed.", r.who, no(other))),
        }
    }
    progress(UpdateStage::Installing, &version);
    let (platform, old) = (given::platform(), folder.path().join("old"));
    let back = || -> Result<(), String> { Ok(files::rename(&platform.program_in(&old), &install.program)?) };
    platform.replace(install, &new, &old).map_err(|e| format!("The new version couldn't be put in place: {e}"))?;
    if let Err(e) = is_version(&install.program, &version) {
        return Err(match back() {
            Ok(()) => e,
            Err(p) => format!("{e}. The version before it isn't back either: {p}"),
        });
    }
    if recorders.is_empty() {
        out(&format!("{version} is installed. No recorder was running from {}: start it when you're ready.", install.program.display()));
        return Ok(());
    }
    progress(UpdateStage::Restarting, &version);
    recorders.iter_mut().for_each(|r| drop(r.line.say(&Told::Restart)));
    see_over(door, recorders, &version, &back)?;
    let stopped: Vec<&str> = recorders.iter().filter(|r| matches!(r.is, Is::Stopped(_))).map(|r| r.who.as_str()).collect();
    if stopped.is_empty() {
        recorders.iter().for_each(|r| out(&format!("{} is running {version}.", r.who)));
    } else {
        out(&format!("{version} is installed. {} stopped before it was known to work with it, so the version before is kept, in {}.", stopped.join(" and "), folder.path().display()));
        Staging::keep(folder);
    }
    Ok(())
}

/// Wait until every recorder is well on `version`. Err: one isn't, and all have the old version `back`.
fn see_over(door: &Door, recorders: &mut [Recorder], version: &str, back: &dyn Fn() -> Result<(), String>) -> Result<(), String> {
    let mut by = Instant::now() + Duration::from_secs(recorders.iter().map(|r| r.wait_s).max().unwrap_or(0)) + given::LONGER;
    // (What went wrong, as the recorders are told, and what's said of it at the end.)
    let mut failed: Option<(String, String)> = None;
    // (What went wrong is said to who's well too: they go back with it.)
    let fail = |recorders: &mut [Recorder], why: String| -> (String, Result<(), String>) {
        out(&format!("{why}. Going back."));
        let done = back();
        for r in recorders {
            if let Is::Well(line) = &mut r.is {
                let _ = line.say(&Told::GoBack { why: why.clone() });
                r.is = Is::Out;
            }
        }
        match &done {
            Ok(()) => (format!("{why}. The version before it is back."), done),
            Err(e) => (format!("{why}. The version before it isn't back: {e}"), done),
        }
    };
    loop {
        // (Only from whose recorders are waited for: anybody can come to the socket.)
        if let Some(mut line) = door.next(Duration::from_millis(200)).filter(|l| recorders.iter().any(|r| r.uid == l.peer.uid)) {
            let heard = line.hear::<Says>(COMES);
            let (Ok(Says::Well { note } | Says::NotWell { note, .. } | Says::Quit { note }), uid) = (&heard, line.peer.uid) else { continue };
            // (Only who was there from the start has a say.)
            let Some(at) = recorders.iter().position(|r| r.uid == uid && r.note == *note) else { continue };
            match heard {
                Ok(Says::Well { .. }) => match &failed {
                    None => recorders[at].is = Is::Well(line),
                    Some((why, _)) => drop(line.say(&Told::GoBack { why: why.clone() })),
                },
                Ok(Says::NotWell { why, .. }) => {
                    if failed.is_none() {
                        let why = format!("{} isn't well with {version}: {}", recorders[at].who, plain(&why).trim_end_matches('.'));
                        let (said, done) = fail(recorders, why.clone());
                        failed = Some((why, said.clone()));
                        by = Instant::now() + given::LONGER;
                        done.map_err(|_| said)?;
                    }
                    let _ = line.say(&Told::IsBack);
                    recorders[at].is = Is::Back;
                }
                _ if matches!(recorders[at].is, Is::Out) => recorders[at].is = Is::Stopped(Instant::now()),
                _ => {}
            }
        }
        let settled = |r: &Recorder| match &r.is {
            Is::Out => false,
            Is::Well(_) | Is::Back => true,
            Is::Stopped(at) => at.elapsed() > RESTARTS,
        };
        let all = recorders.iter().all(settled);
        match &failed {
            None if all => {
                recorders.iter_mut().for_each(|r| if let Is::Well(line) = &mut r.is { let _ = line.say(&Told::Done); });
                return Ok(());
            }
            Some((_, said)) if all || Instant::now() > by => return Err(said.clone()),
            None if Instant::now() > by => {
                let late: Vec<&str> = recorders.iter().filter(|r| !settled(r)).map(|r| r.who.as_str()).collect();
                let why = format!("{} didn't come back with {version}", late.join(" and "));
                let (said, done) = fail(recorders, why.clone());
                failed = Some((why, said.clone()));
                by = Instant::now() + given::LONGER;
                done.map_err(|_| said)?;
            }
            _ => {}
        }
    }
}

/// Call those that `are` there: who came, and those that can't be told (or didn't come).
fn call(door: &Door, are: Vec<Running>) -> (Vec<Recorder>, Vec<Running>) {
    let (mut called, mut others): (Vec<Running>, Vec<Running>) = are.into_iter().partition(|r| r.knows);
    let mut here: Vec<Recorder> = Vec::new();
    let (by, mut again) = (Instant::now() + COMES, Instant::now());
    while !called.is_empty() && Instant::now() < by {
        if Instant::now() >= again {
            for r in &called {
                // SAFETY: a signal that's ignored by who doesn't listen for it.
                unsafe { libc::kill(r.pid as i32, CALL) };
            }
            again = Instant::now() + Duration::from_secs(1);
        }
        let Some(mut line) = door.next(Duration::from_millis(100)) else { continue };
        let Some(at) = called.iter().position(|r| (r.pid, r.uid) == (line.peer.pid, line.peer.uid)) else { continue };
        if let Ok(Says::Here { note, .. }) = line.hear(COMES) {
            let r = called.remove(at);
            here.push(Recorder { who: whose(r.uid), uid: r.uid, note, line, findings: Vec::new(), wait_s: 0, is: Is::Out });
        }
    }
    others.append(&mut called);
    // (Told apart by where they keep their things, where one user has several.)
    let alone: Vec<bool> = here.iter().map(|r| here.iter().filter(|o| o.uid == r.uid).count() == 1).collect();
    for (r, _) in here.iter_mut().zip(alone).filter(|(_, alone)| !alone) {
        r.who = format!("{} in {}", r.who, plain(&r.note.parent().unwrap_or(&r.note).to_string_lossy()));
    }
    (here, others)
}

fn whose(uid: u32) -> String {
    format!("{}'s recorder", files::user_name(uid))
}

/// Why `heard` isn't the yes it should be.
fn no(heard: Result<Says, String>) -> String {
    match heard {
        Ok(Says::Cannot { why }) => plain(&why).trim_end_matches('.').to_string(),
        Ok(_) => "it answered something else".into(),
        Err(e) => e,
    }
}

/// `text` as a recorder gave it, for root's terminal: what a terminal would act on is left out.
fn plain(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(2000).collect()
}

/// Err: `program` doesn't run here, or isn't `version`.
fn is_version(program: &Path, version: &str) -> Result<(), String> {
    let ran = crate::child::run(Command::new(program).arg("--version"), COMES).map_err(|e| format!("{version} can't be run here ({e})"))?;
    let says = format!("trunk-pro {version}");
    match ran.status {
        Some(s) if s.success() && ran.out.lines().any(|l| l.ends_with(&says)) => Ok(()),
        _ => Err(format!("The new version was run here and didn't say it's {version}: {}", plain(format!("{} {}", ran.out, ran.err).trim()))),
    }
}

/// From here on recorders are stopped and the program is replaced: that's seen through, whatever becomes of the terminal (a
/// Ctrl-C, a lost connection). Ending it with SIGTERM still does; the recorders then go by what's there.
fn see_it_through() {
    for s in [libc::SIGINT, libc::SIGHUP, libc::SIGQUIT, libc::SIGTSTP] {
        // SAFETY: has the system ignore a signal; no handler of ours.
        unsafe { libc::signal(s, libc::SIG_IGN) };
    }
}
