//! The recorder's side: called by root's command, it tries the new version, stops for it, starts again on it, and says how that went.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use trunk_app::protocol::{UpdateStage, UpdateState};

use super::{Line, Says, Told};
use crate::runtime::Ctx;
use crate::update::install::{self, Install};
use crate::update::note::{self, Note};
use crate::update::ready::{self, Now, Ready};
use crate::update::{at_it, begun, given, put_in_place, stage_said, Failed, Work};

/// How long root's command may take to say what there is.
const WHAT: Duration = Duration::from_secs(30);
/// How long the person may take to say yes. (Recording goes on.)
const YES: Duration = Duration::from_secs(3600);
/// How long the program may take to be replaced once this recorder has stopped: the others may have a store to copy.
const PUT: Duration = Duration::from_secs(10 * 60);
/// How long the others may take to be well.
const OTHERS: Duration = Duration::from_secs(3600);
/// How long root's command may take to put the old version back.
const BACK: Duration = Duration::from_secs(60);

/// Come to root's command each time it calls.
pub async fn called(ctx: Arc<Ctx>) {
    use tokio::signal::unix::{signal, SignalKind};
    static AT_IT: AtomicBool = AtomicBool::new(false);
    let Ok(mut calls) = signal(SignalKind::from_raw(super::CALL)) else { return };
    while calls.recv().await.is_some() {
        let ctx = ctx.clone();
        // (It calls till it's answered.)
        if !AT_IT.swap(true, Ordering::SeqCst) {
            // (A thread of its own: the server's would be waited for by a Quit.)
            let went = std::thread::Builder::new().name("update".into()).spawn(move || {
                come(&ctx);
                AT_IT.store(false, Ordering::SeqCst);
            });
            if went.is_err() {
                AT_IT.store(false, Ordering::SeqCst);
            }
        }
    }
}

fn come(ctx: &Arc<Ctx>) {
    let (Some(install), Some(mut root)) = (install::this(), Line::to_root()) else { return };
    if root.say(&Says::Here { note: note::file(), version: given::version().into() }).is_err() {
        return;
    }
    let Ok(Told::Try { version, program, folder, new }) = root.hear(WHAT) else { return };
    log::info!("Update: root's trunk-pro update has {version}");
    if let Err(why) = begun(ctx) {
        let _ = root.say(&Says::Cannot { why });
        return;
    }
    at_it(ctx, || {
        take(ctx, install, &mut root, &version, &program, &folder, &new).map_err(|why| {
            let _ = root.say(&Says::Cannot { why: why.clone() });
            Failed { version: Some(version.clone()), why }
        })
    });
}

/// Try `version`, and once root's command says so go over to it.
fn take(ctx: &Arc<Ctx>, install: &Install, root: &mut Line, version: &str, program: &Path, folder: &Path, new: &Path) -> Result<Work, String> {
    if program != install.program || install.replaced_since() {
        return Err(format!("It runs from {}, which isn't what's being updated: restart it.", install.program.display()));
    }
    let mine = folder.parent() == Some(install.folder()) && folder.file_name().is_some_and(|n| n.to_string_lossy().starts_with(ready::FOLDER));
    if !mine || new.strip_prefix(folder).is_err() || crate::paths::confined(folder, new.strip_prefix(folder).unwrap_or(new)).is_none() {
        return Err(format!("The new version isn't beside {}.", install.program.display()));
    }
    log::info!("Update: {} {version}", stage_said(UpdateStage::Trying));
    ctx.updater.tell(ctx, UpdateState { stage: UpdateStage::Trying, version: Some(version.into()), ..Default::default() });
    let now = Now { install, config_path: &ctx.config_path, db: &ctx.db, recording: ctx.recording() };
    let (changes, findings) = ready::tried(&now, version, new)?;
    // (Its folder is root's to remove.)
    let ready = Ready { version: version.into(), folder: folder.into(), staging: None, new: new.into(), changes, findings };
    root.say(&Says::Can { findings: ready.findings.clone(), wait_s: ready.wait_s() })?;
    match root.hear(YES) {
        Ok(Told::GoOn) => {}
        Ok(Told::Never { why }) => return Err(why),
        _ => return Err("Root's trunk-pro update ended before it was installed.".into()),
    }
    put_in_place(ctx, &now, ready, &mut |_, _| {
        root.say(&Says::Stopped)?;
        match root.hear(PUT) {
            Ok(Told::Restart) => Ok(()),
            Ok(Told::Never { why }) => Err(why),
            // (Root's command died: it's in place or it isn't.)
            _ if install.replaced_since() => Ok(()),
            _ => Err("Root's trunk-pro update ended before it was installed.".into()),
        }
    })?;
    // (Going, till the process ends.)
    Ok(Work::Going)
}

/// The update this start is of, where it was root's.
fn by_root() -> Option<Note> {
    Note::read(&note::file()).filter(|n| n.by_root)
}

/// This version is well, as far as it can tell: whether the others are too. Err: it's to go back with one that isn't.
/// (Root's command has died: there's only this one to go by.)
pub fn settled() -> Result<(), String> {
    let Some(mut root) = by_root().and_then(|_| Line::to_root()) else { return Ok(()) };
    let _ = root.say(&Says::Well { note: note::file() });
    match root.hear(OTHERS) {
        Ok(Told::GoBack { why }) => Err(why),
        _ => Ok(()),
    }
}

/// This version isn't well: have root's command put the old one back. False: it isn't root's to do, or its command has died.
pub fn put_back() -> bool {
    let Some((note, mut root)) = by_root().and_then(|n| Some((n, Line::to_root()?))) else { return false };
    root.say(&Says::NotWell { note: note::file(), why: note.failed.unwrap_or_default() }).is_ok() && matches!(root.hear(BACK), Ok(Told::IsBack))
}

/// This version was stopped before it was known to be well.
pub fn stopped() {
    if let Some(mut root) = by_root().and_then(|_| Line::to_root()) {
        let _ = root.say(&Says::Quit { note: note::file() });
    }
}
