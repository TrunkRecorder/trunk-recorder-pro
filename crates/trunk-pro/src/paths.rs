//! Where the app keeps what it learns and installs: the folder its config
//! file is in. With the default config that is the app's config folder
//! ([`crate::config::config_dir`]); with `--config elsewhere/config.json`,
//! `elsewhere/` — so two recorders with their own configs never share band
//! plans, talker aliases, heard codes or plugin data.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// The config file `--config` names, or the default one.
pub fn config_path(arg: Option<&str>) -> PathBuf {
    arg.map(PathBuf::from).unwrap_or_else(|| crate::config::config_dir().join("config.json"))
}

/// TETRA's speech codec tables: where `--tetra-codec` says, else the folder beside the
/// config ([`trunk_app::tetra_codec`]). The one place a command finds them.
pub fn tetra_codec(a: &crate::Args) -> trunk_app::tetra_codec::TetraCodec {
    use trunk_app::tetra_codec::TetraCodec;
    match a.get("tetra-codec") {
        Some(p) => TetraCodec::new(p.into()),
        None => TetraCodec::beside(&config_path(a.get("config"))),
    }
}

/// Keep everything beside `config_path` from now on. Called once, when the
/// config is known (a later call is ignored).
pub fn init(config_path: &Path) {
    let dir = match config_path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    // Absolute: plugins run in their own data folders, where a relative path would point elsewhere.
    let _ = DATA_DIR.set(std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf()));
}

/// `rel` under `root`, as it is on disk (links followed): none when it isn't there, or when
/// it leads out of `root`. The one test for a path that came from a request or a manifest.
pub fn confined(root: &Path, rel: &Path) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let real = root.join(rel).canonicalize().ok()?;
    real.starts_with(&root).then_some(real)
}

/// Whether `a` and `b` are one file or folder, however each is written (links; on Windows, a letter's case and short names too).
pub fn same(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// The folder band plans, talker aliases, heard codes and plugins are kept in.
pub fn data_dir() -> PathBuf {
    DATA_DIR.get().cloned().unwrap_or_else(crate::config::config_dir)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A path is under its root as it is on disk: a link out of it, a `..`, and what isn't there aren't.
    #[test]
    fn a_path_is_confined_to_its_root() {
        let base = crate::db::TestDir::new("confined");
        let (root, outside) = (base.join("root"), base.join("outside"));
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("sub/a.wav"), b"a").unwrap();
        std::fs::write(outside.join("secret"), b"s").unwrap();
        std::os::unix::fs::symlink(outside.join("secret"), root.join("link")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("dir")).unwrap();
        std::os::unix::fs::symlink(root.join("sub/a.wav"), root.join("inside")).unwrap();
        assert_eq!(confined(&root, Path::new("sub/a.wav")), Some(root.canonicalize().unwrap().join("sub/a.wav")));
        assert!(confined(&root, Path::new("inside")).is_some(), "a link that stays in");
        for out in ["link", "dir/secret", "../outside/secret", "missing"] {
            assert_eq!(confined(&root, Path::new(out)), None, "{out}");
        }
        assert_eq!(confined(&root.join("gone"), Path::new("x")), None);
        // One file, by two ways to it; one that isn't there is only itself.
        assert!(same(&root.join("inside"), &root.join("sub/a.wav")) && !same(&root.join("inside"), &outside.join("secret")));
        assert!(same(Path::new("/not/there"), Path::new("/not/there")) && !same(Path::new("/not/there"), Path::new("/nor/there")));
    }
}
