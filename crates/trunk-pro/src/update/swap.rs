//! Putting a new version in place, once it's ready ([`super::ready`]): the note first, then the call store's copy when its
//! format changes, then the program. Whatever fails before the last of them is undone ([`undo`]).

use std::path::{Path, PathBuf};

use super::note::{Note, StoreCopy};
use super::ready::{self, Now, Ready};
use super::{given, Platform};
use crate::db::sqlite::beside;

/// The note for putting `ready` in place, written to `file`: from here on, the next start knows of it. `recording`: what
/// the new version is to do ([`Note::recording`]).
pub fn note(now: &Now, ready: &Ready, recording: Option<bool>, file: &Path) -> Result<Note, String> {
    let note = Note {
        from: given::version().into(),
        to: ready.version.clone(),
        program: now.install.program.clone(),
        folder: ready.folder.clone(),
        old: ready.folder.join("old"),
        recording,
        wait_s: ready.wait_s(),
        by: Some(std::process::id()),
        by_root: ready.staging.is_none(),
        ..Default::default()
    };
    note.write(file)?;
    Ok(note)
}

/// Copy the call store, if the new version changes it and it's in files: to `<its name>.before-<version>` beside it, for
/// going back. (On PostgreSQL there's none; that was said before.)
pub fn copy_store(now: &Now, ready: &Ready, note: &mut Note, file: &Path) -> Result<(), String> {
    let Some(files) = ready.changes.as_ref().filter(|f| !f.is_empty()) else { return Ok(()) };
    // (Again: recording has gone on since it was looked at.)
    ready::room(files)?;
    let kept = StoreCopy { store: files[0].clone(), copy: copy_of(&files[0], &ready.version) };
    // (In the note before it's made, so it's never left behind unknown.)
    note.store = Some(kept.clone());
    note.write(file)?;
    now.db.copy(&kept.copy).map_err(|e| format!("The call store couldn't be copied: {e}"))
}

/// Where the store `store` is copied to before an update to `version`.
fn copy_of(store: &Path, version: &str) -> PathBuf {
    beside(store, &format!(".before-{version}"))
}

/// Put `ready`'s program where the install is. Err: the install is as it was.
pub fn replace(now: &Now, ready: &Ready, note: &Note) -> Result<(), String> {
    if now.install.replaced_since() {
        return Err(format!("{} was replaced by something else meanwhile.", now.install.program.display()));
    }
    let platform: &dyn Platform = given::platform();
    platform.replace(now.install, &ready.new, &note.old).map_err(|e| format!("The new version couldn't be put in place: {e}"))
}

/// It came to nothing before the program was replaced: the store's copy and the note go. (The new version's folder goes
/// with its [`Ready`].)
pub fn undo(note: &Note, file: &Path) {
    let copy = note.store.iter().flat_map(|s| [s.copy.clone(), beside(&s.copy, ".tmp")]);
    for p in copy.chain([file.to_path_buf()]) {
        if let Err(p) = trunk_app::files::remove_file(&p) {
            log::warn!("Left by an update that wasn't made: {p}");
        }
    }
}
