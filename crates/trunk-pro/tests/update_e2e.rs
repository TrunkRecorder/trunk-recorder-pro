//! Updating, against the real program: what a build says at its trial, and that one that isn't a release's installs nothing,
//! whatever it's told. (The whole of an update, from the button to the new version recording, is tested in
//! `src/update/e2e.rs`: that takes a platform and releases of the test's own, which a build has no way to be given. That
//! it hasn't is tested here.)

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_trunk-pro");

/// A folder of the test's own, emptied first and removed after.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let p = std::env::temp_dir().join(format!("trunk-pro-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `trunk-pro update <args>`, told all that the tests' own platform goes by: whether it worked, its stdout and its stderr.
fn update(args: &[&str]) -> (bool, String, String) {
    let told = [("TRP_TEST_VERSION", "0.0.1"), ("TRP_TEST_FROM", "someone/trunk-pro"), ("TRP_TEST_GITHUB", "http://127.0.0.1:9"), ("TRP_TEST_PROGRAM", "/bin/sh"), ("TRP_TEST_RESTART", "inPlace"), ("TRP_UPDATES_FROM", "someone/trunk-pro")];
    let out = Command::new(BIN).arg("update").args(args).envs(told).output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// Every file under `dir`, and what's in it.
fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut all: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().flat_map(|e| if e.path().is_dir() { files(&e.path()) } else { vec![(e.path(), std::fs::read(e.path()).unwrap())] }).collect();
    all.sort();
    all
}

/// The trial, as the version that's being replaced asks for it: its answer is a line of JSON, and nothing is written, though
/// a start would take this config's talkgroups out into a file of their own.
#[test]
fn a_trial_answers_and_writes_nothing() {
    let dir = Dir::new("trial");
    let config = dir.0.join("config.json");
    std::fs::write(&config, r#"{ "sources": [], "systems": [{ "shortName": "a", "controlChannelsHz": [851000000], "talkgroupsCsv": "Decimal,Alpha Tag\n1,One\n" }] }"#).unwrap();
    let before = files(&dir.0);
    let trial = |config: &Path| {
        let (ok, out, err) = update(&["trial", "--config", config.to_str().unwrap()]);
        assert!(ok, "{err}");
        serde_json::from_str::<Value>(out.trim()).unwrap_or_else(|e| panic!("{e}: {out}"))
    };
    let v = trial(&config);
    assert_eq!((&v["version"], &v["config"], &v["misfits"]), (&json!(env!("CARGO_PKG_VERSION")), &Value::Null, &json!([])));
    let (schema, upgrades) = (v["schema"]["version"].as_u64().unwrap(), v["schema"]["upgrades"].as_array().unwrap());
    assert!(!upgrades.is_empty() && upgrades.iter().all(|u| u.as_u64().unwrap() < schema), "{v}");
    assert!(v["start"].as_str().unwrap().contains("source"), "{v}");
    assert_eq!(files(&dir.0), before);
    std::fs::write(&config, "{ not a config").unwrap();
    assert!(trial(&config)["config"].is_string());
}

/// A build that no release's workflow made installs nothing and says so, before it asks the network anything. (A release's
/// own isn't asked here: it would.)
#[test]
fn a_build_that_is_not_a_releases_installs_nothing() {
    if option_env!("TRP_UPDATES_FROM").is_some_and(|r| !r.is_empty()) {
        return;
    }
    let (dir, before) = (Dir::new("unofficial"), std::fs::metadata(BIN).unwrap().modified().unwrap());
    let (ok, out, err) = update(&["--config", dir.0.join("config.json").to_str().unwrap()]);
    assert!(!ok && out.is_empty() && err.contains("isn't from a release") || err.contains("in a container"), "{out}{err}");
    assert!(files(&dir.0).is_empty());
    assert_eq!(std::fs::metadata(BIN).unwrap().modified().unwrap(), before);
}

/// What the tests' own platform goes by isn't in a build, not even its names.
#[test]
fn the_tests_own_platform_is_not_in_a_build() {
    let program = std::fs::read(BIN).unwrap();
    let has = |s: &str| program.windows(s.len()).any(|w| w == s.as_bytes());
    assert!(has("isn't from a release"), "the program is what's searched");
    assert!(!has("TRP_TEST_"));
}
