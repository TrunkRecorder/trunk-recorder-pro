//! Is Spotlight indexing the recordings folder? (macOS.) It reads every file
//! saved there into its index: disk writes for calls nobody searches for.
//! Its exclusion list (System Settings → Spotlight → Search Privacy) is
//! private to the system, so this asks Spotlight itself, as any program may:
//! a folder whose name ends in `.noindex` never is; one on a disk with
//! indexing off isn't; one where a search finds files (or a file written
//! for the purpose, given a couple of minutes) is. A search that finds
//! nothing proves nothing (Spotlight may be busy, or not answer this
//! process), so that's "unknown".

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

/// The file written for the purpose: this, the process's number, `-`, the check's, `.txt`
/// (up to v0.9.0, the process's alone).
const PROBE: &str = "trunk-pro-spotlight-check-";
/// Spotlight is asked for it this many times, this far apart.
const ASKS: u32 = 24;
const ASK_EVERY: Duration = Duration::from_secs(5);

/// The number of the newest check. One before it is for a folder calls no longer go to (or a day
/// old): it stops, and its answer isn't taken.
static NEWEST: AtomicU32 = AtomicU32::new(0);

/// The files there now, for [`quit`].
static WRITTEN: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// A check's own file, gone when it's done with.
struct Probe(PathBuf);

impl Probe {
    fn write(dir: &Path, check: u32) -> Result<Probe, String> {
        let probe = Probe(dir.join(format!("{PROBE}{}-{check}.txt", std::process::id())));
        WRITTEN.lock().unwrap().push(probe.0.clone());
        trunk_app::files::write(&probe.0, "Trunk Recorder checks whether Spotlight indexes this folder. Safe to delete.\n").map_err(|p| p.to_string())?;
        Ok(probe)
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        let _ = trunk_app::files::remove_file(&self.0);
        WRITTEN.lock().unwrap().retain(|p| *p != self.0);
    }
}

/// The recorder is quitting, maybe in the middle of a check: its file goes.
pub fn quit() {
    for p in std::mem::take(&mut *WRITTEN.lock().unwrap()) {
        let _ = trunk_app::files::remove_file(&p);
    }
}

/// Check `dir` on a thread of its own, the answer ([`check`]'s) put in `out`. One still going on is
/// given up.
pub fn start(dir: PathBuf, out: Arc<Mutex<Option<Value>>>) {
    let me = NEWEST.fetch_add(1, Ordering::Relaxed) + 1;
    let wanted = move || NEWEST.load(Ordering::Relaxed) == me;
    let _ = std::thread::Builder::new().name("spotlight".into()).spawn(move || {
        let answer = check(&dir, me, &wanted);
        let mut out = out.lock().unwrap();
        if wanted() {
            *out = answer;
        }
    });
}

/// Files that checks cut short left in `dir` (a crash, a kill, versions that didn't take theirs away when
/// quitting): those older than `age`, which is longer than a check, as another recorder may be at one.
fn clear_leftovers(dir: &Path, age: Duration) {
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = f.file_name();
        let ours = name.to_str().and_then(|n| n.strip_prefix(PROBE)?.strip_suffix(".txt")).is_some_and(|id| id.split('-').all(|n| n.parse::<u32>().is_ok()));
        let old = || f.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|a| a >= age));
        if ours && old() {
            let _ = trunk_app::files::remove_file(&f.path());
        }
    }
}

/// `{path, state: "indexed" | "excluded" | "unknown", why}`; None off macOS
/// or when the folder isn't there, or when the check (number `me`) is no longer `wanted`.
fn check(dir: &Path, me: u32, wanted: &dyn Fn() -> bool) -> Option<Value> {
    if !cfg!(target_os = "macos") || !dir.is_dir() {
        return None;
    }
    clear_leftovers(dir, ASKS * ASK_EVERY * 2);
    let (state, why) = state(dir, me, wanted)?;
    Some(json!({ "path": dir.display().to_string(), "state": state, "why": why }))
}

fn state(dir: &Path, me: u32, wanted: &dyn Fn() -> bool) -> Option<(&'static str, String)> {
    if dir.components().any(|c| c.as_os_str().to_string_lossy().ends_with(".noindex")) {
        return Some(("excluded", "its name ends in .noindex".into()));
    }
    let s = run("/usr/bin/mdutil", &["-s", &dir.to_string_lossy()]).unwrap_or_default();
    if s.contains("Indexing disabled") {
        return Some(("excluded", "Spotlight is off for its disk".into()));
    }
    let query = "kMDItemFSName == \"*.json\" || kMDItemFSName == \"*.wav\" || kMDItemFSName == \"*.m4a\"";
    let n: u64 = run("/usr/bin/mdfind", &["-onlyin", &dir.to_string_lossy(), "-count", query]).and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    if n > 0 {
        return Some(("indexed", format!("Spotlight finds {n} of its calls")));
    }
    // Nothing found (an empty folder, or one excluded): a file of our own.
    ask(dir, me, wanted)
}

/// Whether Spotlight finds a file written to `dir` for the purpose.
fn ask(dir: &Path, me: u32, wanted: &dyn Fn() -> bool) -> Option<(&'static str, String)> {
    let probe = match Probe::write(dir, me) {
        Ok(p) => p,
        Err(p) => return Some(("unknown", format!("couldn't write to it. {p}"))),
    };
    let query = format!("kMDItemFSName == \"{}\"", probe.0.file_name()?.to_string_lossy());
    for _ in 0..ASKS {
        if !wanted() {
            return None;
        }
        std::thread::sleep(ASK_EVERY);
        if run("/usr/bin/mdfind", &["-onlyin", &dir.to_string_lossy(), &query]).is_some_and(|s| !s.trim().is_empty()) {
            return Some(("indexed", "Spotlight indexed a file written to it".into()));
        }
    }
    Some(("unknown", "Spotlight didn't find a file written to it within two minutes: it's probably excluded, but macOS doesn't let apps read the list".into()))
}

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let o = std::process::Command::new(cmd).args(args).stderr(std::process::Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Leftovers go, and nothing else: not a check's going on now, not a file of somebody's.
    #[test]
    fn files_of_checks_cut_short_are_cleared() {
        let dir = crate::db::TestDir::new("spotlight");
        let there = |n: &str| dir.join(n).exists();
        let kept = ["trunk-pro-spotlight-check-notes.txt", "trunk-pro-spotlight-check-12.json", "trunk-pro-spotlight-check-12-old.txt", "call.wav"];
        for n in ["trunk-pro-spotlight-check-1201.txt", "trunk-pro-spotlight-check-3309-2.txt"].iter().chain(&kept) {
            std::fs::write(dir.join(n), "x").unwrap();
        }
        clear_leftovers(&dir, Duration::from_secs(60));
        assert!(there("trunk-pro-spotlight-check-1201.txt"), "new: a check may be at it");
        clear_leftovers(&dir, Duration::ZERO);
        assert!(!there("trunk-pro-spotlight-check-1201.txt") && !there("trunk-pro-spotlight-check-3309-2.txt"));
        assert!(kept.iter().all(|n| there(n)));
    }

    /// Checks that overlap (#531: the folder changed during one, and maybe back) each take away their own
    /// file and no other's; one no longer wanted stops with no answer; quitting takes what's left.
    #[test]
    fn each_check_takes_away_its_own_file() {
        let (a, b) = (crate::db::TestDir::new("spotlight-a"), crate::db::TestDir::new("spotlight-b"));
        let first = Probe::write(&a, 1).unwrap();
        let second = Probe::write(&b, 2).unwrap();
        let third = Probe::write(&a, 3).unwrap();
        let there = [first.0.clone(), second.0.clone(), third.0.clone()];
        let now = || there.each_ref().map(|p| p.exists());
        assert_eq!(now(), [true, true, true]);
        drop(first);
        assert_eq!(now(), [false, true, true]);
        assert!(ask(&a, 4, &|| false).is_none());
        assert_eq!(std::fs::read_dir(&*a).unwrap().count(), 1, "only the third's");
        drop(second);
        assert_eq!(now(), [false, false, true]);
        quit();
        assert_eq!(now(), [false, false, false]);
    }
}
