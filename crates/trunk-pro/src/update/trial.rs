//! The trial: the new version run once beside the one that's recording, before anything is replaced, as
//! `trunk-pro update trial --config <file>`. It says in one line of JSON ([`Trial`]) which version it is, what it would do
//! with the call store, whether it reads this config and could record with it, and which plugins and interfaces don't work
//! with it. It writes nothing, and opens no radio, port or store. That it runs at all is half of what's asked.
//!
//! Both sides are here: what the new version says ([`cli`]) and how the old one asks ([`of`]).

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use trunk_app::protocol::StoreKind;

use super::given;
use crate::config::Config;
use crate::db::schema;
use crate::{die, Args};

/// How long a trial may take: a plugin asked what it is has 40 s of it ([`crate::plugins::try_describe`]).
const LIMIT: Duration = Duration::from_secs(120);

/// What a version says of itself and this recorder's setup. (Read by every version from the first that had it on: what's
/// added is optional.)
#[derive(Debug, Serialize, Deserialize)]
pub struct Trial {
    pub version: String,
    pub schema: Schema,
    /// Why it wouldn't start with the config.
    #[serde(default)]
    pub config: Option<String>,
    /// Why it wouldn't record with it.
    #[serde(default)]
    pub start: Option<String>,
    #[serde(default)]
    pub misfits: Vec<Misfit>,
}

/// The call store it keeps: its format's version, and the older ones it brings up to that. (Any other it starts afresh.)
#[derive(Debug, Serialize, Deserialize)]
pub struct Schema {
    pub version: u32,
    #[serde(default)]
    pub upgrades: Vec<u32>,
}

/// A plugin or an interface that's set up and doesn't work with a version.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Misfit {
    pub kind: StoreKind,
    pub id: String,
    pub name: String,
    pub why: String,
}

/// `trunk-pro update trial --config <file>`.
pub fn cli(a: &Args) {
    let path = a.get("config").unwrap_or_else(|| die("update trial: --config <file>"));
    println!("{}", serde_json::to_string(&here(Path::new(path))).unwrap_or_default());
}

/// What this version says of the config at `path`.
fn here(path: &Path) -> Trial {
    let path = &std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    // (For what's beside it: the plugins and interfaces installed.)
    crate::paths::init(path);
    let mut t = Trial { version: given::version().into(), schema: Schema { version: schema::SCHEMA_VERSION, upgrades: schema::upgrades() }, config: None, start: None, misfits: Vec::new() };
    let mut cfg = match Config::read(path) {
        Ok(cfg) => cfg,
        Err(e) => return Trial { config: Some(e), ..t },
    };
    cfg.hold_to_limits();
    t.config = cfg.server.tls.as_ref().and_then(|s| crate::tls::Tls::new(s, path).err()).map(|e| format!("HTTPS: {e}"));
    t.start = cfg.problem();
    t.misfits = misfits(&cfg, path);
    t
}

/// The plugins and interfaces turned on in `cfg` that don't work with this version. (One that can't be asked isn't one: it
/// may be busy, or broken already.)
pub fn misfits(cfg: &Config, config_path: &Path) -> Vec<Misfit> {
    // (All at once: one that hangs is given up on after its time, and there may be a few.)
    let mut found: Vec<Misfit> = std::thread::scope(|s| {
        let asked: Vec<_> = cfg.plugins.iter().filter(|(_, p)| p.enabled()).map(|(id, p)| (id, s.spawn(|| crate::plugins::fits(&crate::plugins::executable(id, p))))).collect();
        asked
            .into_iter()
            .filter_map(|(id, h)| {
                let (name, why) = h.join().ok().flatten()?;
                Some(Misfit { kind: StoreKind::Plugin, id: id.clone(), name, why })
            })
            .collect()
    });
    for (id, i) in cfg.server.interfaces.iter().filter(|(_, i)| i.enabled) {
        let Ok(Some(m)) = crate::interfaces::Manifest::read(&crate::interfaces::folder(config_path, id, i)) else { continue };
        if let Some(why) = crate::interfaces::API.why(m.api) {
            found.push(Misfit { kind: StoreKind::Interface, id: id.clone(), name: m.name, why });
        }
    }
    found
}

/// Run the new version's program `program` for its trial with the config at `config`: what it said. Err: why it can't
/// take over (it didn't run, isn't `version`, or doesn't read the config).
pub fn of(program: &Path, version: &str, config: &Path) -> Result<Trial, String> {
    let config = std::path::absolute(config).unwrap_or_else(|_| config.to_path_buf());
    let ran = crate::child::run(Command::new(program).args(["update", "trial", "--config"]).arg(&config), LIMIT).map_err(|e| format!("{version} can't be run here ({e})"))?;
    let said = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect::<String>();
    match ran.status {
        None => return Err(format!("{version} was tried here and didn't finish in {} s", LIMIT.as_secs())),
        Some(s) if !s.success() => return Err(format!("{version} was tried here and failed ({s}): {}", said(&ran.err))),
        Some(_) => {}
    }
    let t: Trial = ran.out.lines().rev().find_map(|l| serde_json::from_str(l).ok()).ok_or_else(|| format!("{version} was tried here and its answer couldn't be read: {}", said(&ran.out)))?;
    if t.version != version {
        return Err(format!("the release is {version}, but the program in it says it's {}", t.version));
    }
    match &t.config {
        Some(why) => Err(format!("{version} wouldn't start with this config: {why}")),
        None => Ok(t),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Everything in `dir`, and what's in it.
    fn files(dir: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
        let mut all = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().is_dir() {
                all.extend(files(&e.path()));
            } else {
                all.push((e.path(), std::fs::read(e.path()).unwrap()));
            }
        }
        all.sort();
        all
    }

    /// An old config that a start would take apart (its talkgroups moved to files of their own) is read and left as it is,
    /// and what's wrong with one is said.
    #[test]
    fn a_trial_reads_the_config_and_writes_nothing() {
        let dir = crate::db::TestDir::new("update-trial");
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{ "sources": [], "systems": [{ "shortName": "a", "controlChannelsHz": [851000000], "talkgroupsCsv": "Decimal,Alpha Tag\n1,One\n" }] }"#).unwrap();
        let before = files(&dir);
        let t = here(&path);
        assert_eq!((t.version.as_str(), t.schema.version, t.config.as_deref()), (given::version(), schema::SCHEMA_VERSION, None));
        assert!(t.schema.upgrades.iter().all(|v| *v < schema::SCHEMA_VERSION) && !t.schema.upgrades.is_empty());
        assert!(t.start.is_some(), "there's no radio in it");
        assert_eq!(files(&dir), before);
        std::fs::write(&path, r#"{ "configVersion": 999 }"#).unwrap();
        assert!(here(&path).config.unwrap().contains("newer Trunk Recorder Pro"));
        // (A new recorder's: no config yet.)
        assert_eq!(here(&dir.join("none.json")).config, None);
    }

    /// Interfaces and plugins that this version doesn't take are named, those turned off or that fit aren't.
    #[cfg(unix)]
    #[test]
    fn what_no_longer_fits_is_named() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::db::TestDir::new("update-misfits");
        let plugin = |id: &str, api: u32| {
            let exe = dir.join(id);
            std::fs::write(&exe, format!("#!/bin/sh\necho '{{\"id\":\"{id}\",\"name\":\"The {id}\",\"version\":\"1.0.0\",\"api\":{api}}}'\n")).unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
            exe
        };
        let page = |id: &str, api: u32| {
            std::fs::create_dir_all(dir.join(id)).unwrap();
            std::fs::write(dir.join(id).join("interface.json"), format!(r#"{{ "id": "{id}", "name": "The {id}", "version": "1.0.0", "api": {api} }}"#)).unwrap();
        };
        let (fits, not) = (crate::plugins::API.version, crate::plugins::API.version + 1);
        page("wall", crate::interfaces::API.version + 1);
        page("fine", crate::interfaces::API.version);
        let on = |exe: std::path::PathBuf, on: bool| serde_json::json!({ "path": exe, "copies": [{ "id": 1, "enabled": on }] });
        let cfg = Config::from_value(serde_json::json!({
            "plugins": { "old": on(plugin("old", 0), true), "ahead": on(plugin("ahead", not), true), "good": on(plugin("good", fits), true), "off": on(plugin("off", not), false), "gone": on(dir.join("gone"), true) },
            "server": { "interfaces": { "wall": { "path": "wall" }, "fine": { "path": "fine" }, "none": { "path": "none" } } }
        }))
        .unwrap();
        let found: Vec<_> = misfits(&cfg, &dir.join("config.json")).into_iter().map(|m| (m.id, m.name, m.why.starts_with("Needs a"))).collect();
        assert_eq!(found, [("ahead", "The ahead"), ("old", "The old"), ("wall", "The wall")].map(|(i, n)| (i.to_string(), n.to_string(), true)));
    }

    /// How a program does at its trial: it has to run, end, answer, be the version it's said to be and read the config.
    #[cfg(unix)]
    #[test]
    fn a_program_that_fails_its_trial_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::db::TestDir::new("update-trial-of");
        let config = dir.join("config.json");
        let of = |script: &str| {
            let exe = dir.join("trunk-pro");
            std::fs::write(&exe, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
            super::of(&exe, "1.2.3", &config)
        };
        let said = |version: &str, more: &str| format!(r#"echo 'something first'; echo '{{"version":"{version}","schema":{{"version":9}}{more}}}'"#);
        let t = of(&said("1.2.3", r#","start":"no radios","later":1"#)).unwrap();
        assert_eq!((t.schema.version, t.start.as_deref(), t.misfits.len()), (9, Some("no radios"), 0));
        for (script, why) in [
            (said("1.2.2", ""), "the program in it says it's 1.2.2"),
            (said("1.2.3", r#","config":"it reads no such config""#), "wouldn't start with this config: it reads no such config"),
            ("echo 'no such library' >&2; exit 127".into(), "no such library"),
            ("echo hello".into(), "couldn't be read: hello"),
            (r#"test "$1 $2 $3" = "update trial --config" && kill -KILL $$"#.into(), "failed (signal: 9"),
        ] {
            let e = of(&script).unwrap_err();
            assert!(e.contains(why), "{e}");
        }
        assert!(super::of(&dir.join("not-there"), "1.2.3", &config).unwrap_err().contains("can't be run here"));
    }
}
