//! Getting a new version ready while the one that's here goes on recording: found, downloaded and checked against the
//! release's checksums, unpacked beside the install, checked as the platform checks one, and tried ([`super::trial`]). Until
//! it's put in place ([`super::swap`]) nothing of the install, its config or its store is touched, and whatever goes wrong
//! says why and leaves nothing behind.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use trunk_app::protocol::{StoreKind, UpdateStage};

use super::install::Install;
use super::trial::{self, Misfit, Schema};
use super::{given, Platform};
use crate::config::Config;
use crate::db::{schema, Db};
use crate::store::{newer, valid_version, Release, Staging};

/// Most a release's file may be, and how long it may take to come: on a slow line, a while.
const LARGEST: u64 = 400 << 20;
const DOWNLOAD: Duration = Duration::from_secs(30 * 60);
/// What the update's own folder beside the install is called (and something of its own after it).
pub const FOLDER: &str = ".trunk-pro-update-";
/// A folder left by an update that was cut short is removed once it's this old: not one another recorder is using.
const LEFT: Duration = Duration::from_secs(24 * 3600);
/// Room to leave on the disk the call store is copied to.
const SPARE: u64 = 100 << 20;

/// A new version as its release has it: downloaded, checked, and unpacked beside the install. Nothing in it has been run.
pub struct Unpacked {
    pub version: String,
    /// Its folder beside the install, removed when this goes.
    pub folder: Staging,
    /// What [`Platform::unpack`] made in it.
    pub new: PathBuf,
}

/// A new version, checked and tried, to be put in place.
pub struct Ready {
    pub version: String,
    /// Its folder beside the install, and what removes that when this goes (none: another's to).
    pub folder: PathBuf,
    pub staging: Option<Staging>,
    /// What [`Platform::unpack`] made in it.
    pub new: PathBuf,
    /// The call store changes with it: its files, to copy first (none: a server's, which isn't copied).
    pub changes: Option<Vec<PathBuf>>,
    /// What to know before it's put in place, in words.
    pub findings: Vec<String>,
}

impl Ready {
    /// How long it has to be well once it's started: longer when it changes the call store, by how big that is.
    pub fn wait_s(&self) -> u64 {
        let store = self.changes.as_ref().map_or(0, |files| 600 + size(files) / (50 << 20) * 60);
        given::wait().as_secs() + store
    }

    /// It's in place: its folder, with the version before it, stays till the new one is well.
    pub fn keep(self) {
        if let Some(s) = self.staging {
            s.keep();
        }
    }
}

/// What the recorder is doing that a new version is held to.
pub struct Now<'a> {
    pub install: &'a Install,
    pub config_path: &'a Path,
    pub db: &'a Db,
    /// It's recording: the new version has to be able to.
    pub recording: bool,
}

/// The latest release, ready to be put in place. `say` hears each stage, and the version once it's known.
pub fn get(now: &Now, say: &dyn Fn(UpdateStage, Option<&str>)) -> Result<Ready, String> {
    let Unpacked { version, folder, new } = unpacked(now.install, say)?;
    say(UpdateStage::Trying, Some(&version));
    let (changes, mut findings) = tried(now, &version, &new)?;
    findings.extend(given::platform().loses(now.install));
    Ok(Ready { version, folder: folder.path().to_path_buf(), staging: Some(folder), new, changes, findings })
}

/// The latest release, downloaded, checked and unpacked beside `install`. `say`, as for [`get`].
pub fn unpacked(install: &Install, say: &dyn Fn(UpdateStage, Option<&str>)) -> Result<Unpacked, String> {
    let platform: &dyn Platform = given::platform();
    say(UpdateStage::Finding, None);
    let from = given::from().ok_or("This copy isn't from a release, so it isn't replaced.")?;
    if install.replaced_since() {
        return Err(format!("{} was replaced since the recorder started: restart it to run the one that's there.", install.program.display()));
    }
    let release = Release::of(from, None, "the project's release workflow")?;
    let version = release.tag.trim_start_matches('v').to_string();
    if !valid_version(&version) || !newer(&version, given::version()) {
        return Err(format!("There's nothing newer to install: the latest release is {}, and this is {}.", release.tag, given::version()));
    }
    say(UpdateStage::Downloading, Some(&version));
    let data = release.fetch(&platform.asset(&version), LARGEST, DOWNLOAD)?;
    say(UpdateStage::Checking, Some(&version));
    sweep(install.folder());
    let folder = Staging::new(install.folder().join(format!("{FOLDER}{}", trunk_app::files::unique())))?;
    let into = folder.path().join("new");
    trunk_app::files::make_dir(&into)?;
    let new = platform.unpack(&data, &into)?;
    drop(data);
    let program = platform.program_in(&new);
    // (Itself a file, in there: what's run next.)
    if !program.symlink_metadata().is_ok_and(|m| m.is_file()) || crate::paths::confined(folder.path(), program.strip_prefix(folder.path()).unwrap_or(&program)).is_none() {
        return Err(format!("The release's {} has no {} in it.", platform.asset(&version), program.file_name().unwrap_or_default().to_string_lossy()));
    }
    platform.check(&new, &version, install)?;
    Ok(Unpacked { version, folder, new })
}

/// `version`, unpacked at `new`, tried for this recorder: the files of the store it changes ([`Ready::changes`]), and what
/// to know first. Err: it can't take over.
pub fn tried(now: &Now, version: &str, new: &Path) -> Result<(Option<Vec<PathBuf>>, Vec<String>), String> {
    let trial = trial::of(&given::platform().program_in(new), version, now.config_path)?;
    let cfg = Config::read(now.config_path)?;
    if let Some(why) = trial.start.as_ref().filter(|_| now.recording) {
        return Err(format!("{version} wouldn't record with this config: {why}"));
    }
    let (changes, mut findings) = match now.db.is_disabled() {
        // (It's off: the new version may well open it, and there's nothing here to lose by that.)
        true => (None, Vec::new()),
        false => store(version, &trial.schema, now.db.files(), schema::SCHEMA_VERSION)?,
    };
    if let Some(files) = &changes {
        room(files)?;
    }
    // (Not recording now, so it may be put in place all the same: said, unless this version wouldn't either.)
    if let Some(why) = trial.start.as_ref().filter(|_| cfg.problem().is_none()) {
        findings.push(format!("{version} wouldn't record with this config: {why}"));
    }
    let already = trial::misfits(&cfg, now.config_path);
    findings.extend(trial.misfits.iter().filter(|m| !already.iter().any(|a| (a.kind, &a.id) == (m.kind, &m.id))).map(misfit));
    Ok((changes, findings))
}

/// What version `version`, whose store is `theirs`, does with this one's: kept in `files` (none: PostgreSQL), at format `ours`.
fn store(version: &str, theirs: &Schema, files: Vec<PathBuf>, ours: u32) -> Result<(Option<Vec<PathBuf>>, Vec<String>), String> {
    if theirs.version == ours {
        return Ok((None, Vec::new()));
    }
    if theirs.version < ours {
        return Err(format!("{version} doesn't read this version's call store (its format is version {ours}; that one reads up to {})", theirs.version));
    }
    let mut findings = Vec::new();
    let kept = !files.is_empty();
    if !theirs.upgrades.contains(&ours) {
        let what = if kept { "The one there is now is kept beside it." } else { "The tables there are now are dropped: back the database up first if you want them." };
        findings.push(format!("{version} starts the call store afresh: the calls' files stay, but the list of calls, talkgroups, radio names and the dashboard's history start empty. {what}"));
    }
    if !kept {
        findings.push(format!("{version} changes the call store's format, which is on a PostgreSQL server: this version can't use it after that, so there's no going back to it with the store as it was. Back the database up first."));
    }
    Ok((Some(files), findings))
}

fn misfit(m: &Misfit) -> String {
    let what = if m.kind == StoreKind::Plugin { "plugin" } else { "interface" };
    let name = if m.name.is_empty() { &m.id } else { &m.name };
    format!("The {what} {name} won't work with it. {}", m.why)
}

/// How big `files` are together.
pub fn size(files: &[PathBuf]) -> u64 {
    files.iter().filter_map(|f| Some(std::fs::metadata(f).ok()?.len())).sum()
}

/// Err: there's no room for a copy of the call store, `files`, beside it.
pub fn room(files: &[PathBuf]) -> Result<(), String> {
    let Some(dir) = files.first().and_then(|f| f.parent()) else { return Ok(()) };
    let (needs, free) = (size(files) + SPARE, crate::platform::free_space(dir));
    match free.filter(|free| *free < needs) {
        Some(free) => Err(format!("The call store is copied first, as its format changes, and there's no room for that: it takes {} MB in {}, which has {} MB free.", needs >> 20, dir.display(), free >> 20)),
        None => Ok(()),
    }
}

/// Remove what an update that was cut short left in `dir` (the machine lost power in the middle, say).
pub fn sweep(dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(FOLDER)) {
        let old = e.metadata().is_ok_and(|m| m.is_dir() && m.modified().is_ok_and(|t| SystemTime::now().duration_since(t).is_ok_and(|age| age > LEFT)));
        if old {
            if let Err(p) = trunk_app::files::remove_dir_all(&e.path()) {
                log::info!("What an update left isn't removed. {p}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a new version does with the store is said before it does it, and one that can't read it isn't installed.
    #[test]
    fn what_becomes_of_the_store() {
        let file = || vec![PathBuf::from("/c/trunk-pro.sqlite")];
        let (v11, bare) = (Schema { version: 11, upgrades: vec![9, 10] }, Schema { version: 11, upgrades: vec![] });
        let same = Schema { version: 10, upgrades: vec![9] };
        assert_eq!(store("2.0.0", &same, file(), 10), Ok((None, vec![])));
        assert_eq!(store("2.0.0", &same, vec![], 10), Ok((None, vec![])));
        // Brought up: copied where it's a file, so nothing to know; else said that there's no going back.
        assert_eq!(store("2.0.0", &v11, file(), 10), Ok((Some(file()), vec![])));
        let (changes, findings) = store("2.0.0", &v11, vec![], 10).unwrap();
        assert!(changes == Some(vec![]) && findings.len() == 1 && findings[0].contains("no going back"), "{findings:?}");
        // Not brought up: it starts afresh.
        let (changes, findings) = store("2.0.0", &bare, file(), 10).unwrap();
        assert!(changes == Some(file()) && findings.len() == 1 && findings[0].contains("starts the call store afresh") && findings[0].contains("kept beside it"), "{findings:?}");
        let (_, findings) = store("2.0.0", &bare, vec![], 10).unwrap();
        assert!(findings.len() == 2 && findings[0].contains("dropped"), "{findings:?}");
        assert!(store("2.0.0", &same, file(), 11).unwrap_err().contains("doesn't read this version's call store"));
    }

    /// (A big file with nothing in it takes no room on Unix; Windows gives it all of its own at once.)
    #[cfg(unix)]
    #[test]
    fn the_store_s_copy_needs_room() {
        let dir = crate::db::TestDir::new("update-room");
        let file = dir.join("s.sqlite");
        std::fs::write(&file, "x").unwrap();
        assert_eq!(room(&[file.clone(), dir.join("s.sqlite-wal")]), Ok(()));
        // (A file as big as no disk is: its size without its blocks.)
        std::fs::File::create(&file).unwrap().set_len(1 << 40).unwrap();
        assert!(room(&[file]).unwrap_err().contains("no room for that"));
        assert_eq!(room(&[]), Ok(()));
    }

    /// Windows' launcher looks in the same folder for a recorder that lost its place.
    #[test]
    fn the_launcher_knows_the_folder() {
        assert!(include_str!("../../../trunk-pro-launcher/src/main.rs").contains(&format!("const UPDATE: &str = \"{FOLDER}\";")));
    }

    /// What's swept is an update's own folder, and only one left long ago. (Windows opens no folder as a file, to set its time.)
    #[cfg(unix)]
    #[test]
    fn only_an_update_s_old_folder_is_swept() {
        let dir = crate::db::TestDir::new("update-sweep");
        let days = |n: u64| SystemTime::now() - Duration::from_secs(n * 24 * 3600);
        for (name, age) in [(".trunk-pro-update-1-0", 3), (".trunk-pro-update-2-0", 0), ("trunk-pro", 3), ("something", 3)] {
            std::fs::create_dir_all(dir.join(name).join("in")).unwrap();
            std::fs::File::open(dir.join(name)).unwrap().set_modified(days(age)).unwrap();
        }
        sweep(&dir);
        let mut left: Vec<_> = std::fs::read_dir(&*dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, [".trunk-pro-update-2-0", "something", "trunk-pro"]);
    }
}
