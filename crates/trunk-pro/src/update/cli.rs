//! `trunk-pro update`: what the interface's button does, from the command line. With a recorder running on the config, it's
//! asked to update itself (`installUpdate`, as a browser would) and followed; with none, the program is replaced here, and
//! its next start is the new version's first ([`super::back`]). `--check` only says what there is.

use std::io::{IsTerminal, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::time::{Duration, Instant};

use trunk_app::protocol::{UpdateStage, UpdateState};

use super::install::{self, Kind};
use super::ready::{self, Now};
use super::{answering, given, note, stage_said, swap, trial};
use crate::config::Config;
use crate::tune::Conn;
use crate::{die, Args};

const HELP: &str = "\
trunk-pro update [--config file.json] [--yes]
    Install the latest release in place of this program, where it can be. A
    recorder that's running does it itself: it saves the calls in progress,
    starts again on the new version and goes on recording; if that doesn't
    work, the version before is put back. --yes: don't ask first when there's
    something to know (a plugin that won't work with it).
sudo trunk-pro update [--yes]
    The same on Linux where the program is root's, as install.sh puts it: root
    replaces it, and every recorder that runs from it, whoever's it is, starts
    again on the new version (or on the version before, if one doesn't work).
trunk-pro update --check
    The version this is, the latest release, and how this copy is updated.
";

/// How long the recorder may take to come back once it has closed the connection.
const BACK: Duration = Duration::from_secs(30 * 60);

pub fn run(a: &Args) {
    if a.flag("help") || a.positional.first().is_some_and(|p| p == "help") {
        return print!("{HELP}");
    }
    let done = match a.positional.first().map(String::as_str) {
        Some("trial") => return trial::cli(a),
        Some(_) => return print!("{HELP}"),
        None if a.flag("check") => check(),
        None => update(a),
    };
    if let Err(e) = done {
        die(&e);
    }
}

/// `--check`.
fn check() -> Result<(), String> {
    let how = install::how(install::this());
    println!("This is {}.", given::version());
    let latest = crate::store::latest_release(super::repository());
    match &latest {
        Ok((tag, url)) if crate::store::newer(tag, given::version()) => println!("The latest release is {}: {url}", tag.trim_start_matches('v')),
        Ok((tag, _)) => println!("The latest release is {}: there's nothing newer.", tag.trim_start_matches('v')),
        Err(e) => eprintln!("The latest release couldn't be looked up. {e}"),
    }
    match how.kind {
        Kind::Here if as_root() => println!("trunk-pro update, as root, installs a newer one, and has each recorder that runs from this program go over to it."),
        Kind::Here => println!("trunk-pro update installs a newer one, and so does the interface."),
        _ => println!("{}", instead(&how)),
    }
    latest.map(|_| ()).map_err(|_| "Try again later.".into())
}

/// Whether it's root's command to have recorders go over to a new version ([`super::by_root`]).
fn as_root() -> bool {
    #[cfg(any(target_os = "linux", all(test, unix)))]
    return given::root();
    #[cfg(not(any(target_os = "linux", all(test, unix))))]
    false
}

/// What to do where this copy doesn't install one itself.
fn instead(how: &install::How) -> String {
    let command = how.command.as_ref().map(|c| format!("\n  {c}")).unwrap_or_default();
    format!("{}{command}", how.why.as_deref().unwrap_or_default())
}

fn update(a: &Args) -> Result<(), String> {
    let how = install::how(install::this());
    // (Root has every recorder that runs from this program go over, and none of its own to go by. Where not even root can
    // write, it's told what the system says.)
    #[cfg(any(target_os = "linux", all(test, unix)))]
    if as_root() && matches!(how.kind, Kind::Here | Kind::Folder) {
        if let Some(given) = ["config", "port", "bind"].iter().find(|k| a.get(k).is_some()) {
            return Err(format!("As root this updates every recorder that runs from {}: leave --{given} out.", install::this().map(|i| i.program.display().to_string()).unwrap_or_default()));
        }
        return super::by_root::root::update(a);
    }
    if how.kind != Kind::Here {
        return Err(instead(&how));
    }
    let path = crate::paths::config_path(a.get("config"));
    let path = std::path::absolute(&path).unwrap_or(path);
    crate::paths::init(&path);
    let cfg = Config::read(&path)?;
    let port = a.get("port").and_then(|p| p.parse().ok()).unwrap_or(cfg.server.port);
    // (Where it listens: this computer's own address, unless the config has it on one alone.)
    let ip = trunk_app::config::Server::bind_ip(a.get("bind").unwrap_or(&cfg.server.bind)).filter(|ip| !ip.is_unspecified()).unwrap_or(Ipv4Addr::LOCALHOST.into());
    let addr = SocketAddr::new(ip, port);
    match answering(addr) {
        Some(_) => ask(a, addr, &path),
        None => here(a, &path, &cfg),
    }
}

/// Have the recorder at `addr` update itself, and say how it goes.
fn ask(a: &Args, addr: SocketAddr, path: &Path) -> Result<(), String> {
    let by_hand = "Update it in its interface, or quit it and run this again.";
    let (mut c, _, hello) = Conn::greeted(&format!("http://{addr}")).map_err(|e| format!("The recorder that's running at {addr} can't be asked from here ({e}). {by_hand}"))?;
    let config = hello["configPath"].as_str().map(Path::new);
    if config.is_some_and(|c| std::path::absolute(c).is_ok_and(|c| !crate::paths::same(&c, path))) {
        return Err(format!("The recorder that's running at {addr} uses another config, {}: give that with --config.", config.unwrap_or(path).display()));
    }
    if !hello["capabilities"].as_array().is_some_and(|c| c.iter().any(|c| c == "update")) {
        return Err(format!("The recorder that's running at {addr} ({}) can't install an update. Quit it and run this again.", hello["version"].as_str().unwrap_or("?")));
    }
    let install = serde_json::json!({ "type": "installUpdate" });
    c.send(install.clone())?;
    let mut to = String::new();
    loop {
        let m = match c.next() {
            Ok(Some(m)) => m,
            Ok(None) => continue,
            // (It ends to start again; anything else that closed it is seen by what answers next.)
            Err(_) if !to.is_empty() => break,
            Err(e) => return Err(e),
        };
        if m["type"] == "error" {
            return Err(m["message"].as_str().unwrap_or("The recorder said no.").into());
        }
        let Some(s) = (m["type"] == "update").then(|| serde_json::from_value::<UpdateState>(m).ok()).flatten() else { continue };
        to = s.version.clone().unwrap_or(to);
        match s.stage {
            UpdateStage::Failed => return Err(s.message.unwrap_or_default()),
            UpdateStage::Ready => {
                agreed(a, &to, &s.findings)?;
                c.send(install.clone())?;
            }
            stage => progress(stage, &to),
        }
    }
    drop(c);
    // It's back once it answers: as the new version, which is then to be well, or as the old one saying why.
    let (by, mut said) = (Instant::now() + BACK, false);
    while Instant::now() < by {
        std::thread::sleep(Duration::from_millis(500));
        // (Looked at before who answers: with no note any more, it's a new version that's well that answers next.)
        let on_trial = note::Note::read(&note::file()).is_some_and(|n| !n.well);
        let Some(version) = answering(addr) else { continue };
        if version == to {
            if !on_trial {
                println!("The recorder is running {to}.");
                return Ok(());
            }
            if !std::mem::replace(&mut said, true) {
                println!("{to} has started: making sure that it works");
            }
            continue;
        }
        // (Not the one that's still closing.)
        let Ok((_, greeting, _)) = Conn::greeted(&format!("http://{addr}")) else { continue };
        let failed = greeting.into_iter().filter(|m| m["type"] == "update").find_map(|m| serde_json::from_value::<UpdateState>(m).ok()).filter(|s| s.stage == UpdateStage::Failed);
        if let Some(s) = failed {
            return Err(s.message.unwrap_or_default());
        }
    }
    Err(format!("The recorder didn't come back at {addr}: see its log."))
}

/// Replace this program with the latest release, no recorder running on the config at `path`.
fn here(a: &Args, path: &Path, cfg: &Config) -> Result<(), String> {
    let install = install::this().ok_or("Its own program wasn't found.")?;
    let file = note::file();
    if let Some(n) = note::Note::read(&file).filter(|n| !n.well) {
        return Err(format!("The update to {} hasn't been started yet: start the recorder, and once that works, update again.", n.to));
    }
    // (A new recorder has no store yet: none is made here.)
    let has_store = cfg.storage.backend == trunk_app::config::StorageBackend::Postgres || crate::paths::data_dir().join("trunk-pro.sqlite").is_file();
    let db = if has_store { crate::db::Db::from_settings(&cfg.storage, &crate::paths::data_dir()) } else { crate::db::Db::failed("there's none yet") };
    if let Some(why) = db.failure().filter(|w| w.contains(crate::db::HELD)) {
        return Err(format!("A recorder is running on this config ({why}): quit it first, or give the --port it's on."));
    }
    let now = Now { install, config_path: path, db: &db, recording: false };
    let ready = ready::get(&now, &|stage, version| progress(stage, version.unwrap_or_default()))?;
    if !ready.findings.is_empty() {
        agreed(a, &ready.version, &ready.findings)?;
    }
    let mut note = swap::note(&now, &ready, None, &file)?;
    let done = swap::copy_store(&now, &ready, &mut note, &file).and_then(|()| {
        progress(UpdateStage::Installing, &ready.version);
        swap::replace(&now, &ready, &note)
    });
    if let Err(e) = done {
        swap::undo(&note, &file);
        return Err(e);
    }
    println!("{} is installed. Start the recorder: if it doesn't work, {} is put back.", ready.version, note.from);
    ready.keep();
    Ok(())
}

pub fn progress(stage: UpdateStage, version: &str) {
    out(format!("{} {version}", stage_said(stage)).trim_end());
}

/// Say `text`. (The terminal may have gone, which println! ends the program for: not in the middle of this.)
pub fn out(text: &str) {
    let _ = writeln!(std::io::stdout(), "{text}");
}

/// Say what there is to know about `version`, and ask whether to go on (`--yes`: it was).
pub fn agreed(a: &Args, version: &str, findings: &[String]) -> Result<(), String> {
    println!("Before {version} is installed:");
    findings.iter().for_each(|f| println!("  - {f}"));
    if a.flag("yes") {
        return Ok(());
    }
    if std::io::stdin().is_terminal() {
        println!("Go on? [y/N]");
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        if matches!(line.trim(), "y" | "Y" | "yes") {
            return Ok(());
        }
        return Err("Not installed.".into());
    }
    Err("Not installed: run it again with --yes to go on.".into())
}
