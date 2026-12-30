//! Files of an install exchanged for others, all of them or none, where one that's a running program can't be replaced or
//! removed, only given another name (Windows). Only files and names here, so it's tested on every system.

use std::io::{self, ErrorKind};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use trunk_app::files::{Doing, Problem};

/// How long a file another program has open is tried again: an antivirus looks at each new program, a big one for seconds.
const HELD: Duration = Duration::from_secs(20);

/// A file of an install, what's to take its place, and where it's kept then (nothing is there yet).
#[derive(Clone, Debug, PartialEq)]
pub struct Exchange {
    pub at: PathBuf,
    pub new: PathBuf,
    pub kept: PathBuf,
}

impl Exchange {
    /// `new` at its place, and what was there at `kept`. Err: it's as it was.
    pub fn once(&self) -> io::Result<()> {
        // (One that isn't running, in a step: there's one at its place whatever happens.)
        let runs = std::fs::OpenOptions::new().write(true).open(&self.at).is_err();
        if !runs && std::fs::hard_link(&self.at, &self.kept).is_ok() {
            if std::fs::rename(&self.new, &self.at).is_ok() {
                return Ok(());
            }
            std::fs::remove_file(&self.kept)?;
        }
        let was = match std::fs::rename(&self.at, &self.kept) {
            // (Gone: an antivirus took it.)
            Err(e) if e.kind() == ErrorKind::NotFound => false,
            done => done.map(|()| true)?,
        };
        std::fs::rename(&self.new, &self.at).inspect_err(|_| {
            if let Err(e) = if was { again(|| std::fs::rename(&self.kept, &self.at)) } else { Ok(()) } {
                log::error!("{} couldn't be put back ({e}): it's {}", self.at.display(), self.kept.display());
            }
        })
    }

    /// [`Exchange::once`], tried again while another program has one of the files.
    pub fn done(&self) -> Result<(), Problem> {
        again(|| self.once()).map_err(|e| Problem::of(Doing::Move, &self.at, &e))
    }

    /// The other way round: what was kept back at its place.
    fn back(&self) -> Exchange {
        Exchange { at: self.at.clone(), new: self.kept.clone(), kept: self.new.clone() }
    }
}

/// Make each of `all`, in order. Err: those made are undone, so all are as they were.
pub fn all(all: &[Exchange]) -> Result<(), Problem> {
    for (i, one) in all.iter().enumerate() {
        if let Err(p) = one.done() {
            for made in all[..i].iter().rev() {
                if let Err(p) = made.back().done() {
                    log::error!("Not put back as it was. {p}");
                }
            }
            return Err(p);
        }
    }
    Ok(())
}

/// `f`, tried again for [`HELD`] at most while what it needs is held by another program.
pub fn again<T>(mut f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let by = Instant::now() + HELD;
    loop {
        match f() {
            Err(e) if held(&e) && Instant::now() < by => std::thread::sleep(Duration::from_millis(100)),
            done => return done,
        }
    }
}

/// What Windows says of a file another program has open: ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION, and
/// ERROR_ACCESS_DENIED (of one to be renamed over, or that's being deleted; and of one there's no right to, where trying again is no use).
fn held(e: &io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::TestDir;
    use std::path::Path;

    /// `names`, each installed with "old" in it and there anew with "new".
    fn install(dir: &Path, names: &[&str]) -> Vec<Exchange> {
        let of = |folder: &str, name: &str| dir.join(folder).join(name);
        for f in ["new", "old"] {
            std::fs::create_dir_all(dir.join(f)).unwrap();
        }
        names.iter().map(|n| {
            std::fs::write(dir.join(n), format!("old {n}")).unwrap();
            std::fs::write(of("new", n), format!("new {n}")).unwrap();
            Exchange { at: dir.join(n), new: of("new", n), kept: of("old", n) }
        }).collect()
    }

    fn said(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap_or_else(|_| "nothing".into())
    }

    #[test]
    fn all_are_exchanged_and_go_back() {
        let dir = TestDir::new("exchange");
        let files = install(&dir, &["a", "b"]);
        all(&files).unwrap();
        for (f, n) in files.iter().zip(["a", "b"]) {
            assert_eq!((said(&f.at), said(&f.kept), said(&f.new)), (format!("new {n}"), format!("old {n}"), "nothing".into()));
            f.back().done().unwrap();
            assert_eq!((said(&f.at), said(&f.kept), said(&f.new)), (format!("old {n}"), "nothing".into(), format!("new {n}")));
        }
    }

    /// The second can't be: the first is as it was too.
    #[test]
    fn one_that_can_t_be_undoes_the_rest() {
        let dir = TestDir::new("exchange-undone");
        let files = install(&dir, &["a", "b"]);
        std::fs::remove_file(&files[1].new).unwrap();
        let p = all(&files).unwrap_err();
        assert!(p.detail.contains(&files[1].at.display().to_string()), "{p}");
        assert_eq!((said(&files[0].at), said(&files[1].at)), ("old a".into(), "old b".into()));
        assert_eq!((said(&files[0].new), files[0].kept.exists(), files[1].kept.exists()), ("new a".into(), false, false));
    }

    /// What's put back where nothing is any more (an antivirus took it) goes there all the same.
    #[test]
    fn one_that_is_gone_is_replaced() {
        let dir = TestDir::new("exchange-gone");
        let files = install(&dir, &["a"]);
        std::fs::remove_file(&files[0].at).unwrap();
        files[0].done().unwrap();
        assert_eq!((said(&files[0].at), files[0].kept.exists()), ("new a".into(), false));
    }

    /// One another program has open is waited for; one that stays held leaves both files as they were.
    #[cfg(windows)]
    #[test]
    fn one_that_is_held_is_waited_for() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = TestDir::new("exchange-held");
        let files = install(&dir, &["a", "b"]);
        // (As an antivirus has it: others may read it, not move it.)
        let hold = |p: &Path| std::fs::OpenOptions::new().read(true).share_mode(1).open(p).unwrap();
        for which in [&files[0].at, &files[1].new, &files[1].at] {
            let (held, t) = (hold(which), Instant::now());
            std::thread::scope(|s| {
                s.spawn(move || {
                    std::thread::sleep(Duration::from_secs(2));
                    drop(held)
                });
                all(&files).unwrap();
            });
            assert!((1..HELD.as_secs()).contains(&t.elapsed().as_secs()), "{:?}", t.elapsed());
            files.iter().for_each(|f| f.back().done().unwrap());
        }
        let _held = hold(&files[1].new);
        all(&files).unwrap_err();
        assert_eq!((said(&files[0].at), said(&files[1].at), said(&files[0].new), said(&files[1].new)), ("old a".into(), "old b".into(), "new a".into(), "new b".into()));
    }
}
