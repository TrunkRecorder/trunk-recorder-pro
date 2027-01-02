//! The vocoder frames files ([`super::archive::FRAMES_EXT`]) written for plugins and not settled
//! yet, written down as they're made, so one a crash or a power cut left behind is deleted at the
//! next start ([`FramesLog::drop_orphans`]).
//!
//! By this list, not by looking for `*.frames.jsonl`: one a plugin's failure kept
//! (`archiveFilesOnFailure`), or one somebody copied beside a call to replay, has the same name and
//! belongs there. And the recordings folder may be years of calls on a network share.
//!
//! The file is JSON lines, added to: a [`Line`] as a frames file is about to be written, another
//! once it's deleted or kept. (Not synced to the disk each time: a power cut can lose the last
//! seconds' lines, and at worst leaves those calls' files.)

use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use trunk_app::files;

use super::archive::FRAMES_EXT;
use super::host::with_ext;

/// Lines of files settled since, before the list is written afresh without them.
const SPENT: usize = 1000;

#[derive(Serialize, Deserialize)]
struct Line {
    /// The call's files, without the extension, as its [`super::archive::Ticket`] has them.
    base: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    spooled: Option<PathBuf>,
    /// Its frames file is deleted, or kept for good.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    settled: bool,
}

#[derive(Default)]
struct State {
    file: Option<PathBuf>,
    /// Those not settled, by `base`: where each is in the spool, if it's there.
    open: BTreeMap<PathBuf, Option<PathBuf>>,
    /// Lines in the file.
    lines: usize,
}

#[derive(Default)]
pub struct FramesLog(Mutex<State>);

/// Where the frames file of the call at `base` (and `spooled`) may be.
fn places(base: &Path, spooled: Option<&PathBuf>) -> Vec<PathBuf> {
    [Some(base), spooled.map(PathBuf::as_path)].into_iter().flatten().map(|b| with_ext(b, FRAMES_EXT)).collect()
}

impl State {
    fn add(&mut self, l: &Line) {
        let Some(file) = &self.file else { return };
        let Ok(mut text) = serde_json::to_string(l) else { return };
        text.push('\n');
        // (One write, so a line is there whole or at the end of the file in part.)
        let added = files::append(file).map_err(String::from).and_then(|mut f| f.write_all(text.as_bytes()).map_err(|e| e.to_string()));
        if let Err(e) = added {
            log::debug!("A call's frames file isn't written down ({e}): it stays if the recorder ends before its plugins are done");
        }
        self.lines += 1;
        if self.lines > self.open.len() + SPENT {
            self.rewrite();
        }
    }

    /// The file afresh, of those not settled (none: no file).
    fn rewrite(&mut self) {
        let Some(file) = &self.file else { return };
        let text: String = self.open.iter().filter_map(|(base, spooled)| serde_json::to_string(&Line { base: base.clone(), spooled: spooled.clone(), settled: false }).ok()).map(|l| l + "\n").collect();
        let done = if text.is_empty() { files::remove_file(file) } else { files::write_atomic(file, text) };
        if let Err(e) = done {
            log::warn!("The list of calls' frames files couldn't be written. {e}");
        }
        self.lines = self.open.len();
    }
}

impl FramesLog {
    /// Keep the list in `file` from now on, with what the run before left there.
    pub fn keep_in(&self, file: &Path) {
        let mut st = self.0.lock().unwrap();
        st.file = Some(file.to_path_buf());
        // (By the bytes: a line cut short by a crash is passed over, and none after it is.)
        for l in std::fs::read(file).unwrap_or_default().split(|&b| b == b'\n').filter_map(|l| serde_json::from_slice::<Line>(l).ok()) {
            if l.settled {
                st.open.remove(&l.base);
            } else {
                st.open.insert(l.base, l.spooled);
            }
        }
        st.rewrite();
    }

    /// The frames file of the call at `base` (and `spooled`) is about to be written.
    pub fn writing(&self, base: &Path, spooled: Option<&Path>) {
        let mut st = self.0.lock().unwrap();
        st.open.insert(base.to_path_buf(), spooled.map(Path::to_path_buf));
        st.add(&Line { base: base.to_path_buf(), spooled: spooled.map(Path::to_path_buf), settled: false });
    }

    /// The call at `base` is done with: its frames file is `kept`, or deleted. (One that couldn't be
    /// deleted, open in a program on Windows, is tried again at the next start.)
    pub fn settled(&self, base: &Path, kept: bool) {
        let mut st = self.0.lock().unwrap();
        let Some(spooled) = st.open.get(base) else { return };
        if kept || !places(base, spooled.as_ref()).iter().any(|p| p.exists()) {
            st.open.remove(base);
            st.add(&Line { base: base.to_path_buf(), spooled: None, settled: true });
        }
    }

    /// At startup, before any call is saved: delete the files the run before left that no call in
    /// `owned` (their `base`s: still at a plugin, or held back from one) is to settle. With the
    /// recordings folder `dir` not there (its drive not mounted yet), they wait for the next start.
    pub fn drop_orphans(&self, owned: &HashSet<PathBuf>, dir: &Path) {
        let mut st = self.0.lock().unwrap();
        if st.open.keys().all(|b| owned.contains(b)) || !dir.is_dir() {
            return;
        }
        let mut deleted = 0;
        st.open.retain(|base, spooled| {
            if owned.contains(base) {
                return true;
            }
            let there: Vec<PathBuf> = places(base, spooled.as_ref()).into_iter().filter(|p| p.exists()).collect();
            let failed = there.iter().filter_map(|p| files::remove_file(p).err()).inspect(|e| log::warn!("Couldn't delete a call's frames file, left when the recorder last ended: {e}")).count();
            deleted += there.len() - failed;
            failed > 0
        });
        if deleted > 0 {
            log::info!("{deleted} frames file(s) deleted: the recorder ended before their calls' plugins were done");
        }
        st.rewrite();
    }

    #[cfg(test)]
    pub fn open(&self) -> usize {
        self.0.lock().unwrap().open.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line v0.8.2 wrote is read whole.
    #[test]
    fn a_line_of_an_earlier_release_is_read_whole() {
        crate::saved::read_whole::<Line>(r#"{ "base": "/calls/c", "spooled": "/spool/c", "settled": true }"#, &[]);
    }

    /// What's in the list follows the files through a crash (nothing said at the end), a line cut
    /// short and the list written afresh.
    #[test]
    fn the_list_is_of_the_files_not_settled() {
        let dir = crate::db::TestDir::new("frames-log");
        let file = dir.join("plugin-frames.jsonl");
        let a = FramesLog::default();
        a.keep_in(&file);
        let base = |n: usize| dir.join(format!("c{n}"));
        for n in 0..SPENT {
            a.writing(&base(n), None);
            if n > 2 {
                a.settled(&base(n), false);
            }
        }
        assert_eq!(a.open(), 3);
        assert!(std::fs::read_to_string(&file).unwrap().lines().count() <= SPENT + 3, "it doesn't grow with every call");
        files::append(&file).unwrap().write_all(b"{\"base\":\"/cut").unwrap();
        let b = FramesLog::default();
        b.keep_in(&file);
        assert_eq!(b.open(), 3);
        for n in 0..3 {
            b.settled(&base(n), false);
        }
        let c = FramesLog::default();
        c.keep_in(&file);
        assert!(c.open() == 0 && !file.exists(), "none: no file");
    }
}
