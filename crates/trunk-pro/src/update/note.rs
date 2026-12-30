//! The note an update leaves for whichever version starts next (`update.json`, beside the config): written before anything is
//! changed, so whatever happens from there (a crash, a power cut), the next start knows what was under way and finishes it
//! or puts it back. Both versions read and write it: what one of them doesn't know in it is kept.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use trunk_app::files;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    /// The version being replaced, and the one that takes its place.
    pub from: String,
    pub to: String,
    /// The program's file: another copy of the recorder with this config leaves the note alone.
    pub program: PathBuf,
    /// The update's own folder, beside the install.
    pub folder: PathBuf,
    /// Where what was installed is kept, in `folder` ([`super::Platform::replace`]).
    pub old: PathBuf,
    /// The call store copied before the new version changes its format.
    #[serde(default)]
    pub store: Option<StoreCopy>,
    /// Whether it was recording, so the next start does what it was doing, not what it's told to do at a start. None: not
    /// known (it was updated while it wasn't running).
    #[serde(default)]
    pub recording: Option<bool>,
    /// How long the new version has to be well, seconds.
    #[serde(default)]
    pub wait_s: u64,
    /// How many times the new version has started without having been well (0 again once it's quit in good order).
    #[serde(default)]
    pub starts: u32,
    /// Its process, once it has started.
    #[serde(default)]
    pub pid: Option<u32>,
    /// The process that sees to the update: the version being replaced, till the new one has only itself to go by. None: nobody
    /// does, and whoever starts next takes it up.
    #[serde(default)]
    pub by: Option<u32>,
    /// What went wrong with it: the old version is to be put back, or has been.
    #[serde(default)]
    pub failed: Option<String>,
    /// The new version is well: what's left is to clear away what was kept.
    #[serde(default)]
    pub well: bool,
    /// Root's `trunk-pro update` replaces the program, puts it back and removes `folder` ([`super::by_root`]).
    #[serde(default)]
    pub by_root: bool,
    /// What another version put here.
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}

/// A copy of the call store, to go back to with the version that made it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoreCopy {
    pub store: PathBuf,
    pub copy: PathBuf,
}

/// Where the note is for the recorder this process runs.
pub fn file() -> PathBuf {
    crate::paths::data_dir().join("update.json")
}

impl Note {
    /// The note in `file`. None: there's none, or it can't be read or names what no update makes (said: there's nothing to go
    /// by then).
    pub fn read(file: &Path) -> Option<Note> {
        let mut tries = 0;
        let text = loop {
            match std::fs::read_to_string(file) {
                Ok(t) => break t,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
                // (Held for a moment by another program, on Windows. Taken for gone, it would say that all is well.)
                Err(_) if tries < 40 => tries += 1,
                Err(e) => {
                    super::say(log::Level::Warn, &format!("{}: not read ({e})", file.display()));
                    return None;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        let note = serde_json::from_str::<Note>(&text).map_err(|e| e.to_string()).and_then(|n| n.sound().map(|()| n));
        note.inspect_err(|e| super::say(log::Level::Warn, &format!("{}: not gone by ({e}): the update it's about is left as it is", file.display()))).ok()
    }

    /// Whether the files it names are an update's own: what's removed, and what's put back, is by this note alone.
    fn sound(&self) -> Result<(), String> {
        let named = |p: &Path, start: &str| p.is_absolute() && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(start)) && !p.components().any(|c| c == std::path::Component::ParentDir);
        if !named(&self.folder, super::ready::FOLDER) || self.old != self.folder.join("old") {
            return Err(format!("{} isn't an update's folder", self.folder.display()));
        }
        match &self.store {
            Some(s) if s.copy.parent() != s.store.parent() || !named(&s.copy, &format!("{}.before-", s.store.file_name().unwrap_or_default().to_string_lossy())) => Err(format!("{} isn't a copy of the call store", s.copy.display())),
            _ => Ok(()),
        }
    }

    /// Whether process `pid`, which the note in `file` names, is still at it. (Not another that was given its number since, as
    /// after a power cut: that began after the note was last written.)
    pub fn is_at_it(pid: u32, file: &Path) -> bool {
        let written = std::fs::metadata(file).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
        // (To the second, as the system rounds it.)
        crate::platform::process_began(pid).is_some_and(|began| began > 0 && written.is_some_and(|w| began <= w.as_secs() + 1))
    }

    pub fn write(&self, file: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        Ok(files::write_atomic(file, text)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read whole, as each version that changed it wrote it: another version of the recorder may be the one that wrote it.
    #[test]
    fn a_note_is_read_whole() {
        let n = crate::saved::read_whole::<Note>(
            r#"{ "from": "0.9.2", "to": "0.10.0", "program": "/opt/trunk-pro", "folder": "/opt/.trunk-pro-update-1", "old": "/opt/.trunk-pro-update-1/old",
                 "store": { "store": "/c/trunk-pro.sqlite", "copy": "/c/trunk-pro.sqlite.before-0.10.0" }, "recording": true, "waitS": 180, "starts": 1, "pid": 12, "by": 11,
                 "failed": "why", "well": true, "byRoot": true, "later": { "of": "a version to come" } }"#,
            &[],
        );
        assert_eq!((n.from.as_str(), n.recording, n.wait_s, n.other.len()), ("0.9.2", Some(true), 180, 1));
        // The least there is of one.
        let n = crate::saved::read_whole::<Note>(r#"{ "from": "1", "to": "2", "program": "p", "folder": "f", "old": "o" }"#, &[]);
        assert_eq!((n.recording, n.starts, n.failed), (None, 0, None));
    }

    #[test]
    fn a_note_that_can_t_be_read_is_none() {
        let dir = crate::db::TestDir::new("update-note");
        let file = dir.join("update.json");
        assert_eq!(Note::read(&file), None);
        let (folder, copy) = (dir.join(".trunk-pro-update-1"), |c: &str| Some(StoreCopy { store: dir.join("s.sqlite"), copy: dir.join(c) }));
        let n = Note { from: "1".into(), to: "2".into(), old: folder.join("old"), folder, store: copy("s.sqlite.before-2"), ..Default::default() };
        n.write(&file).unwrap();
        assert_eq!(Note::read(&file), Some(n.clone()));
        // (What it names is removed: only what an update made is.)
        for odd in [
            Note { folder: dir.to_path_buf(), old: dir.join("old"), ..n.clone() },
            Note { folder: dir.join("a/../.trunk-pro-update-1"), old: dir.join("a/../.trunk-pro-update-1/old"), ..n.clone() },
            Note { old: dir.join("old"), ..n.clone() },
            Note { store: copy("s.sqlite"), ..n.clone() },
            Note { store: copy("other/s.sqlite.before-2"), ..n.clone() },
        ] {
            odd.write(&file).unwrap();
            assert_eq!(Note::read(&file), None, "{odd:?}");
        }
        std::fs::write(&file, "{").unwrap();
        assert_eq!(Note::read(&file), None);
    }
}
