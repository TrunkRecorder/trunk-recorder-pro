//! The recorder updating itself: `installUpdate` from the interface, or `trunk-pro update`. It installs the latest release
//! of the project it was made by, nothing else, and only when asked.
//!
//! 1. **Ready** ([`ready`]), while recording goes on: the release found, its file downloaded and checked, unpacked beside the
//!    install, checked as the platform does, and tried ([`trial`]). If there's something to know first, it waits for a yes.
//! 2. **The swap** ([`swap`]): a note of what's under way ([`note`]), recording stopped, the call store copied if its format
//!    changes, the new program put where the old was.
//! 3. **The restart** ([`restart`]): the recorder ends in good order, as for Quit, and the new version starts: in the same
//!    process, or in one of its own while the old one waits.
//! 4. **The new version's first run** ([`back`]): it takes up from the run before, and is watched until it's well. If it
//!    isn't, the old version is put back, its store with it, and records again; the interface says what happened.
//!
//! Whatever fails before the swap leaves the install as it was, recording. What differs between platforms is behind
//! [`Platform`] (`linux.rs`, `macos.rs`, `windows.rs`). `e2e.rs` tests all of it with real processes, on a platform made for
//! that (`stand_in.rs`), which isn't in a build.

mod back;
pub mod cli;
#[cfg(unix)]
mod crash;
#[cfg(any(windows, test))]
mod exchange;
#[cfg(not(test))]
mod given;
pub mod install;
#[cfg_attr(test, allow(dead_code))]
#[cfg(target_os = "linux")]
mod linux;
#[cfg_attr(test, allow(dead_code))]
#[cfg(target_os = "macos")]
mod macos;
mod note;
mod platform;
mod ready;
pub mod restart;
#[cfg(test)]
mod stand_in;
mod swap;
mod trial;
#[cfg(windows)]
mod windows;

#[cfg(all(test, any(unix, windows)))]
mod e2e;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use trunk_app::protocol::{Closing, ToClient, UpdateStage, UpdateState};

pub use back::{answering, begin, gone_wrong, running, trying};
pub use given::version;
use install::{How, Install, Kind};
pub use platform::{Platform, Restart};
use ready::{Now, Ready};
#[cfg(test)]
use stand_in as given;

use crate::runtime::{publish, Ctx};

/// How long what's known of the install is gone by (whether its folder can be written may change).
const HOW_FOR: Duration = Duration::from_secs(60);
/// Where the project's releases are, for a build that isn't one of them: what it's told of, not what it installs.
const PROJECT: &str = "TrunkRecorder/trunk-recorder-pro";
/// How long a recorder that's quit waits for an update to notice and undo what it has begun.
const NOTICED: Duration = Duration::from_secs(5);

/// The repository whose latest release is the newer version there may be (`monitor.checkUpdates`).
pub fn repository() -> &'static str {
    given::from().unwrap_or(PROJECT)
}

/// GitHub's API ([`crate::store`]).
pub fn github() -> &'static str {
    given::github()
}

/// Said in the log; on stderr while there's none yet (an update is seen to before the config, which says where it goes, is read).
fn say(level: log::Level, text: &str) {
    if log::max_level() == log::LevelFilter::Off {
        eprintln!("{text}");
    } else {
        log::log!(level, "{text}");
    }
}

/// The recorder's update of itself, as it runs ([`Ctx::updater`]).
#[derive(Default)]
pub struct Updater {
    /// How it's going, or how the last one failed: what's told as it changes, and to a connection as it's greeted.
    state: Mutex<Option<UpdateState>>,
    work: Mutex<Work>,
    /// Held while the program is replaced, and while the recorder decides to quit: it's one or the other.
    deciding: Mutex<()>,
    how: Mutex<Option<(Instant, How)>>,
}

#[derive(Default)]
enum Work {
    #[default]
    None,
    Going,
    /// Ready, and what there is to know was said: it goes on when it's asked for again.
    Asked(Box<Ready>),
}

impl Updater {
    /// How this copy gets a newer version.
    pub fn how(&self) -> How {
        let mut how = self.how.lock().unwrap();
        match how.as_ref().filter(|(at, _)| at.elapsed() < HOW_FOR) {
            Some((_, h)) => h.clone(),
            None => how.insert((Instant::now(), install::how(install::this()))).1.clone(),
        }
    }

    /// Whether `installUpdate` can do anything here ([`trunk_app::protocol::Capability::Update`]).
    pub fn can(&self) -> bool {
        self.how().kind == Kind::Here
    }

    /// How it's going, for a connection that's greeted.
    pub fn last(&self) -> Option<ToClient> {
        self.state.lock().unwrap().clone().map(ToClient::Update)
    }

    /// It's at `state` now: kept, and told to the browsers.
    pub fn tell(&self, ctx: &Ctx, state: UpdateState) {
        *self.state.lock().unwrap() = Some(state.clone());
        publish(&ctx.hub, ToClient::Update(state));
    }
}

/// `installUpdate`: get the latest release and put it in place, on a thread of its own (`update` tells how it goes); asked
/// again once it waits for a yes, go on. Err: it can't, or is at it already.
pub fn ask(ctx: &Arc<Ctx>) -> Result<(), String> {
    let how = ctx.updater.how();
    if how.kind != Kind::Here {
        let command = how.command.map(|c| format!(" {c}")).unwrap_or_default();
        return Err(format!("This recorder can't install an update. {}{command}", how.why.unwrap_or_default()));
    }
    let install = install::this().ok_or("The recorder couldn't tell where its own program is.")?;
    let asked = begun(ctx)?;
    let started = {
        let ctx = ctx.clone();
        std::thread::Builder::new().name("update".into()).spawn(move || at_it(&ctx, || go(&ctx, install, asked)))
    };
    if let Err(e) = started {
        *ctx.updater.work.lock().unwrap() = Work::None;
        return Err(format!("The update couldn't be started: {e}"));
    }
    Ok(())
}

/// An update begins: one that was ready and waited for a yes, if there was one. Err: there can't be one now.
fn begun(ctx: &Ctx) -> Result<Option<Box<Ready>>, String> {
    if ctx.leaving.get().is_some() {
        return Err("The recorder is quitting.".into());
    }
    if back::trying() {
        return Err("This version was only just installed, and isn't known to be well yet: try again in a minute.".into());
    }
    match std::mem::replace(&mut *ctx.updater.work.lock().unwrap(), Work::Going) {
        Work::Going => Err("An update is being installed already.".into()),
        Work::None => Ok(None),
        Work::Asked(ready) => Ok(Some(ready)),
    }
}

/// Do what has [`begun`]: what's left of it is kept, and why it came to nothing is told.
fn at_it(ctx: &Ctx, work: impl FnOnce() -> Result<Work, Failed>) {
    // (A panic in it is an update that failed, not one that's under way for good.)
    let done = trunk_core::panics::caught(work).unwrap_or_else(|e| Err(Failed { version: None, why: format!("The update stopped: {e}") }));
    let next = done.unwrap_or_else(|f| {
        log::error!("Update: {}", f.why);
        ctx.updater.tell(ctx, UpdateState { stage: UpdateStage::Failed, version: f.version, message: Some(f.why), findings: Vec::new() });
        Work::None
    });
    *ctx.updater.work.lock().unwrap() = next;
}

/// An update that came to nothing: to which version, once that was known, and why.
struct Failed {
    version: Option<String>,
    why: String,
}

/// Get the latest release ready (`asked`: it is, and was asked for again) and put it in place. What's left to do.
fn go(ctx: &Arc<Ctx>, install: &Install, asked: Option<Box<Ready>>) -> Result<Work, Failed> {
    let now = Now { install, config_path: &ctx.config_path, db: &ctx.db, recording: ctx.recording() };
    let ready = match asked {
        Some(ready) => *ready,
        None => {
            let to: Mutex<Option<String>> = Mutex::new(None);
            let say = |stage: UpdateStage, version: Option<&str>| {
                *to.lock().unwrap() = version.map(String::from);
                log::info!("Update: {}{}", stage_said(stage), version.map(|v| format!(" {v}")).unwrap_or_default());
                ctx.updater.tell(ctx, UpdateState { stage, version: version.map(String::from), ..Default::default() });
            };
            let ready = ready::get(&now, &say).map_err(|why| Failed { version: to.lock().unwrap().clone(), why })?;
            if !ready.findings.is_empty() {
                log::info!("Update: {} is ready, and waits to be asked for again: {}", ready.version, ready.findings.join(" "));
                ctx.updater.tell(ctx, UpdateState { stage: UpdateStage::Ready, version: Some(ready.version.clone()), message: None, findings: ready.findings.clone() });
                return Ok(Work::Asked(Box::new(ready)));
            }
            ready
        }
    };
    let version = ready.version.clone();
    put_in_place(ctx, &now, ready, &mut |ready, note| swap::replace(&now, ready, note)).map_err(|why| Failed { version: Some(version), why })?;
    // (Going, till the process ends.)
    Ok(Work::Going)
}

/// Stop recording, have `put` put `ready` where the install is, and have the recorder end to start again on it. Err: it's as
/// it was, recording again if it was.
fn put_in_place(ctx: &Arc<Ctx>, now: &Now, ready: Ready, put: &mut dyn FnMut(&Ready, &note::Note) -> Result<(), String>) -> Result<(), String> {
    let at = |stage: UpdateStage| {
        log::info!("Update: {} {}", stage_said(stage), ready.version);
        ctx.updater.tell(ctx, UpdateState { stage, version: Some(ready.version.clone()), ..Default::default() });
    };
    let (file, recording) = (note::file(), ctx.recording());
    let mut note = swap::note(now, &ready, Some(recording), &file)?;
    at(UpdateStage::Stopping);
    ctx.stop_for_update();
    let done = trunk_core::panics::caught(|| {
        if ready.changes.as_ref().is_some_and(|files| !files.is_empty()) {
            at(UpdateStage::Copying);
            swap::copy_store(now, &ready, &mut note, &file)?;
        }
        at(UpdateStage::Installing);
        let _deciding = ctx.updater.deciding.lock().unwrap();
        if ctx.leaving.get().is_some() {
            return Err("The recorder was quit before the new version was put in place.".into());
        }
        put(&ready, &note)?;
        let _ = ctx.leaving.set(Closing::Update);
        Ok(())
    });
    if let Err(why) = done.unwrap_or_else(|e| Err(format!("The update stopped: {e}"))) {
        swap::undo(&note, &file);
        ctx.update_over(recording);
        return Err(why);
    }
    at(UpdateStage::Restarting);
    ready.keep();
    ctx.quit.notify_one();
    Ok(())
}

/// A stage, as the log and the command line say it before the version.
fn stage_said(stage: UpdateStage) -> &'static str {
    match stage {
        UpdateStage::Finding => "looking for the latest release",
        UpdateStage::Downloading => "downloading",
        UpdateStage::Checking => "checking",
        UpdateStage::Trying => "trying",
        UpdateStage::Ready => "ready to install",
        UpdateStage::Stopping => "stopping the recording for",
        UpdateStage::Copying => "copying the call store before",
        UpdateStage::Installing => "installing",
        UpdateStage::Restarting => "starting again on",
        UpdateStage::Failed => "failed to install",
    }
}

/// The recorder is asked to end: what its connections are told, decided once ([`Ctx::leaving`]). From here on an update
/// that hasn't replaced the program doesn't. Blocks while one is doing so.
pub fn leave(ctx: &Ctx) -> Closing {
    let _deciding = ctx.updater.deciding.lock().unwrap();
    *ctx.leaving.get_or_init(|| Closing::Quit)
}

/// The recorder has ended in good order (its server closed, its store written): the last thing it does. After an update,
/// this starts the new version, and may not return.
pub fn end(ctx: &Ctx) {
    back::ended();
    let file = note::file();
    if ctx.leaving.get() != Some(&Closing::Update) {
        // (Quit while an update was at the swap: it notices, and undoes it. If it doesn't in time, the next start does; and
        // starts as it's told, as this was somebody's Quit.)
        let by = Instant::now() + NOTICED;
        while matches!(*ctx.updater.work.lock().unwrap(), Work::Going) && file.exists() {
            if Instant::now() > by {
                if let Some(note) = note::Note::read(&file) {
                    let _ = note::Note { recording: None, ..note }.write(&file);
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // (One that was ready and not asked for again goes, folder and all.)
        let mut work = ctx.updater.work.lock().unwrap();
        if matches!(*work, Work::Asked(_)) {
            *work = Work::None;
        }
        return;
    }
    let Some(install) = install::this() else { return };
    match given::platform().restart() {
        Restart::InPlace => {
            let why = restart::in_place(&install.program, &install.args);
            if let Some(note) = note::Note::read(&file) {
                let note = note::Note { failed: Some(why), ..note };
                let _ = note.write(&file);
                back::put_back(install, &note, false);
            }
        }
        Restart::HandOver => {
            ctx.db.let_go();
            crate::desktop::over();
            restart::hand_over(install, &file);
        }
    }
}
