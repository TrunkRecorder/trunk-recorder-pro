//! The update agent (`trunk-pro update-agent`): in Docker, a second container of the same image,
//! beside the recorder's, with the Docker socket, that installs a new release when Setup →
//! General's **Install update** asks: it pulls the image the recorder's container runs and makes
//! that container again from it ([`docker::replace`]), putting the old one back if the new one
//! doesn't come up. docs/install/docker.md says how to run it.
//!
//! It and the recorder share the data folder (`/data`), and talk through two files in
//! `update-agent/` there, so the agent listens on no port and needs no token: whoever can write
//! the data folder has the recorder already.
//! - `status.json` ([`AgentStatus`]), written by the agent every [`BEAT`]: it's running, the image,
//!   why it can't install (a pinned image), what it's doing, and how its last install went.
//! - `request.json` ([`Request`]), written by the recorder ([`crate::updates::install`]): install
//!   now. The agent takes it (deletes it) and installs.
//!
//! It acts on one container, `--target` (default `trunk-pro`, the compose file's), and only ever
//! pulls the image that container was made from: nothing it's sent names an image.

#[cfg(unix)]
pub mod docker;

use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};


/// How often the agent says it's running.
#[cfg(unix)]
const BEAT: Duration = Duration::from_secs(5);
/// A status older than this: the agent isn't running.
const ALIVE_S: i64 = 30;
/// How often the target is looked at again (its image, and whether it's pinned).
#[cfg(unix)]
const LOOK_EVERY: Duration = Duration::from_secs(60);

/// The agent's folder in the data folder.
fn folder(data: &Path) -> PathBuf {
    data.join("update-agent")
}

/// How an install went.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    /// When it ended, Unix s.
    pub at: i64,
    pub ok: bool,
    /// What it installed ("Installed v0.7.0"), or why not.
    pub message: String,
}

/// What the agent says of itself (`update-agent/status.json`), and what the dashboard shows of it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AgentStatus {
    /// When it wrote it, Unix s.
    pub at: i64,
    /// The image the target runs.
    pub image: Option<String>,
    /// Why it can't install (no target, a pinned image).
    pub blocked: Option<String>,
    /// What it's doing now.
    pub installing: Option<String>,
    pub last: Option<Outcome>,
}

impl AgentStatus {
    /// As the agent last wrote it in data folder `data` (none: it never has).
    pub fn read(data: &Path) -> Option<AgentStatus> {
        serde_json::from_slice(&std::fs::read(folder(data).join("status.json")).ok()?).ok()
    }

    #[cfg_attr(not(unix), allow(dead_code))]
    fn write(&self, data: &Path) -> Result<(), String> {
        let dir = folder(data);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        trunk_app::files::write_atomic(&dir.join("status.json"), serde_json::to_vec_pretty(self).unwrap_or_default()).map_err(|e| e.to_string())
    }

    /// It's running: it said so within [`ALIVE_S`] of `now`.
    pub fn alive(&self, now: i64) -> bool {
        (now - self.at).abs() < ALIVE_S
    }
}

/// The recorder's ask to install (`update-agent/request.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    /// The release asked for (GitHub's latest): the image pulled is said against it.
    pub version: String,
    /// When it was asked, Unix s.
    pub at: i64,
}

impl Request {
    pub fn write(&self, data: &Path) -> Result<(), String> {
        let dir = folder(data);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        trunk_app::files::write_atomic(&dir.join("request.json"), serde_json::to_vec(self).unwrap_or_default()).map_err(|e| e.to_string())
    }

    #[cfg(unix)]
    /// The ask waiting in data folder `data`, taken (it's gone once read). One that can't be read is dropped.
    fn take(data: &Path) -> Option<Request> {
        let path = folder(data).join("request.json");
        let bytes = std::fs::read(&path).ok()?;
        let _ = std::fs::remove_file(&path);
        serde_json::from_slice(&bytes).inspect_err(|e| log::warn!("Update agent: {} not read ({e})", path.display())).ok()
    }
}

/// `trunk-pro update-agent [--target <container>] [--config <file>]`: run until stopped.
#[cfg(unix)]
pub fn cli(a: &crate::Args) {
    let config_path = crate::paths::config_path(a.get("config"));
    crate::paths::init(&config_path);
    let data = crate::paths::data_dir();
    let target = a.get("target").map(str::to_string).or_else(|| std::env::var("TRP_UPDATE_TARGET").ok()).unwrap_or_else(|| "trunk-pro".into());
    let docker = docker::Docker::from_env();
    println!("Update agent: container {target}, through {}; talking to it in {}", docker.socket.display(), folder(&data).display());
    run(&docker, &target, &data);
}

#[cfg(unix)]
fn run(docker: &docker::Docker, target: &str, data: &Path) {
    let status = Arc::new(Mutex::new(AgentStatus { last: AgentStatus::read(data).and_then(|s| s.last), ..Default::default() }));
    let mut looked: Option<std::time::Instant> = None;
    let mut worker: Option<std::thread::JoinHandle<()>> = None;
    loop {
        let busy = worker.as_ref().is_some_and(|w| !w.is_finished());
        if !busy && looked.is_none_or(|t| t.elapsed() >= LOOK_EVERY) {
            looked = Some(std::time::Instant::now());
            let (image, blocked) = match docker.inspect_container(target) {
                Ok(c) => {
                    let image = c["Config"]["Image"].as_str().unwrap_or("").to_string();
                    (Some(image.clone()), docker::pinned(&image))
                }
                Err(e) => (None, Some(format!("The update agent can't see the container {target} ({e}). Its name is the compose file's container_name; give another with --target."))),
            };
            let mut s = status.lock().unwrap();
            (s.image, s.blocked) = (image, blocked);
        }
        if !busy && let Some(req) = Request::take(data) {
            let blocked = status.lock().unwrap().blocked.clone();
            match blocked {
                Some(why) => finish(&status, data, false, why),
                None => {
                    let (docker, target, status, data) = (docker.clone(), target.to_string(), status.clone(), data.to_path_buf());
                    // (Looked at again once it's done: the image may be another now.)
                    looked = None;
                    worker = std::thread::Builder::new()
                        .name("install".into())
                        .spawn(move || {
                            let said = status.clone();
                            let r = docker::replace(&docker, &target, &req.version, &|doing| {
                                log::info!("Update agent: {doing}");
                                said.lock().unwrap().installing = Some(doing.to_string());
                            });
                            let (ok, message) = match r {
                                Ok(m) => (true, m),
                                Err(e) => (false, e),
                            };
                            finish(&status, &data, ok, message);
                        })
                        .ok();
                }
            }
        }
        let mut s = status.lock().unwrap();
        s.at = crate::clock::unix_s() as i64;
        if let Err(e) = s.write(data) {
            log::warn!("Update agent: couldn't write its status in {} ({e})", folder(data).display());
        }
        drop(s);
        std::thread::sleep(BEAT);
    }
}

/// An install over: said, and the status written at once.
#[cfg(unix)]
fn finish(status: &Mutex<AgentStatus>, data: &Path, ok: bool, message: String) {
    if ok {
        println!("Update agent: {message}");
    } else {
        eprintln!("Update agent: {message}");
    }
    let mut s = status.lock().unwrap();
    s.installing = None;
    s.last = Some(Outcome { at: crate::clock::unix_s() as i64, ok, message });
    s.at = crate::clock::unix_s() as i64;
    let _ = s.write(data);
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// The two files: the status reads back as written, and is alive while fresh; a request is
    /// taken once.
    #[test]
    fn the_agent_and_the_recorder_talk_through_the_data_folder() {
        let dir = crate::db::TestDir::new("update-agent");
        assert_eq!(AgentStatus::read(&dir), None);
        let s = AgentStatus { at: 1_000, image: Some("robotastic/trunk-recorder-pro:latest".into()), blocked: None, installing: Some("Pulling".into()), last: None };
        s.write(&dir).unwrap();
        assert_eq!(AgentStatus::read(&dir), Some(s.clone()));
        assert!(s.alive(1_010) && !s.alive(1_000 + ALIVE_S));
        let r = Request { version: "0.7.0".into(), at: 1_001 };
        r.write(&dir).unwrap();
        assert_eq!(Request::take(&dir), Some(r));
        assert_eq!(Request::take(&dir), None, "taken once");
    }
}
