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
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{json, Value};

/// The file written for the purpose: this, the process's number, `.txt`.
const PROBE: &str = "trunk-pro-spotlight-check-";
/// Spotlight is asked for it this many times, this far apart.
const ASKS: u32 = 24;
const ASK_EVERY: Duration = Duration::from_secs(5);

/// The one there now, for [`quit`].
static WRITTEN: Mutex<Option<PathBuf>> = Mutex::new(None);

/// The check's file goes: it's done, or the recorder is quitting in the middle of it.
pub fn quit() {
    if let Some(p) = WRITTEN.lock().unwrap().take() {
        let _ = trunk_app::files::remove_file(&p);
    }
}

/// Files that checks cut short left in `dir` (a crash, a kill, versions that didn't take theirs away when
/// quitting): those older than `age`, which is longer than a check, as another recorder may be at one.
fn clear_leftovers(dir: &Path, age: Duration) {
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = f.file_name();
        let ours = name.to_str().and_then(|n| n.strip_prefix(PROBE)?.strip_suffix(".txt")).is_some_and(|id| id.parse::<u32>().is_ok());
        let old = || f.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|a| a >= age));
        if ours && old() {
            let _ = trunk_app::files::remove_file(&f.path());
        }
    }
}

/// `{path, state: "indexed" | "excluded" | "unknown", why}`; None off macOS
/// or when the folder isn't there.
pub fn check(dir: &Path) -> Option<Value> {
    if !cfg!(target_os = "macos") || !dir.is_dir() {
        return None;
    }
    clear_leftovers(dir, ASKS * ASK_EVERY * 2);
    let (state, why) = state(dir);
    Some(json!({ "path": dir.display().to_string(), "state": state, "why": why }))
}

fn state(dir: &Path) -> (&'static str, String) {
    if dir.components().any(|c| c.as_os_str().to_string_lossy().ends_with(".noindex")) {
        return ("excluded", "its name ends in .noindex".into());
    }
    let s = run("/usr/bin/mdutil", &["-s", &dir.to_string_lossy()]).unwrap_or_default();
    if s.contains("Indexing disabled") {
        return ("excluded", "Spotlight is off for its disk".into());
    }
    let query = "kMDItemFSName == \"*.json\" || kMDItemFSName == \"*.wav\" || kMDItemFSName == \"*.m4a\"";
    let n: u64 = run("/usr/bin/mdfind", &["-onlyin", &dir.to_string_lossy(), "-count", query]).and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    if n > 0 {
        return ("indexed", format!("Spotlight finds {n} of its calls"));
    }
    // Nothing found (an empty folder, or one excluded): a file of our own.
    let name = format!("{PROBE}{}.txt", std::process::id());
    let probe = dir.join(&name);
    *WRITTEN.lock().unwrap() = Some(probe.clone());
    if let Err(p) = trunk_app::files::write(&probe, "Trunk Recorder checks whether Spotlight indexes this folder. Safe to delete.\n") {
        quit();
        return ("unknown", format!("couldn't write to it. {p}"));
    }
    let query = format!("kMDItemFSName == \"{name}\"");
    let mut found = false;
    for _ in 0..ASKS {
        std::thread::sleep(ASK_EVERY);
        if run("/usr/bin/mdfind", &["-onlyin", &dir.to_string_lossy(), &query]).is_some_and(|s| !s.trim().is_empty()) {
            found = true;
            break;
        }
    }
    quit();
    if found {
        ("indexed", "Spotlight indexed a file written to it".into())
    } else {
        ("unknown", "Spotlight didn't find a file written to it within two minutes: it's probably excluded, but macOS doesn't let apps read the list".into())
    }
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
        let kept = ["trunk-pro-spotlight-check-notes.txt", "trunk-pro-spotlight-check-12.json", "call.wav"];
        for n in ["trunk-pro-spotlight-check-1201.txt", "trunk-pro-spotlight-check-3309.txt"].iter().chain(&kept) {
            std::fs::write(dir.join(n), "x").unwrap();
        }
        clear_leftovers(&dir, Duration::from_secs(60));
        assert!(there("trunk-pro-spotlight-check-1201.txt"), "new: a check may be at it");
        clear_leftovers(&dir, Duration::ZERO);
        assert!(!there("trunk-pro-spotlight-check-1201.txt") && !there("trunk-pro-spotlight-check-3309.txt"));
        assert!(kept.iter().all(|n| there(n)));
        // Quitting in the middle of a check.
        let mine = dir.join("trunk-pro-spotlight-check-7.txt");
        std::fs::write(&mine, "x").unwrap();
        *WRITTEN.lock().unwrap() = Some(mine.clone());
        quit();
        assert!(!mine.exists());
    }
}
