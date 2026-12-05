//! The app's updates (Setup → General): GitHub asked for the latest release as
//! often as `updates.check` says (and when **Check now** asks), what it said
//! kept in the store (`kept` "updates"), so the schedule and Setup's Current
//! release outlast a restart; and in Docker, the update agent
//! ([`crate::update_agent`]) asked to install it. Nothing is installed unasked.
//!
//! The monitor thread calls [`tick`] every [`crate::monitor::EVERY`]: it checks
//! when that's due and gives the `host` message's `platform.update`.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use trunk_app::saving::Kind;

use crate::runtime::Ctx;
use crate::update_agent::{AgentStatus, Request};

/// Where the app's releases are.
pub const APP_REPO: &str = "TrunkRecorder/trunk-recorder-pro";
/// After GitHub didn't answer (offline, rate-limited), how long before the schedule asks again.
const RETRY: Duration = Duration::from_secs(3600);

/// A release as GitHub described it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub version: String,
    pub url: String,
    /// When it was published, Unix s.
    pub published_at: Option<i64>,
}

/// What's kept between runs: the latest release and when GitHub said so.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Kept {
    latest: Option<Release>,
    /// Unix s.
    checked_at: Option<i64>,
}

#[derive(Default)]
struct State {
    kept: Kept,
    /// The store read (once, on the first tick).
    loaded: bool,
    checking: bool,
    /// When this run last asked, answered or not: the schedule's retry.
    asked: Option<Instant>,
    /// Why the last ask got no answer.
    error: Option<String>,
}

/// The updates' state ([`Ctx::updates`]).
#[derive(Default)]
pub struct Updates(Arc<Mutex<State>>);

/// Whether the schedule asks GitHub now: never answered, or answered `every` ago or longer;
/// and not asked within [`RETRY`] (an ask that got no answer isn't repeated every tick).
fn due(every: Option<Duration>, checked_at: Option<i64>, now: i64, asked: Option<Instant>) -> bool {
    let Some(every) = every else { return false };
    let stale = checked_at.is_none_or(|at| now.saturating_sub(at) >= every.as_secs() as i64);
    stale && asked.is_none_or(|a| a.elapsed() >= RETRY)
}

/// `latest` as the dashboard shows it, against `running`.
fn status(st: &State, running: &str) -> Value {
    let available = st.kept.latest.as_ref().is_some_and(|r| crate::store::newer(&r.version, running));
    json!({ "latest": st.kept.latest, "available": available, "checkedAt": st.kept.checked_at, "checking": st.checking, "error": st.error })
}

/// Ask GitHub now, on a thread of its own (unless it's being asked already).
pub fn check_now(ctx: &Arc<Ctx>) {
    let state = ctx.updates.0.clone();
    {
        let mut st = state.lock().unwrap();
        if st.checking {
            return;
        }
        (st.checking, st.asked) = (true, Some(Instant::now()));
    }
    let ctx = ctx.clone();
    let _ = std::thread::Builder::new().name("update-check".into()).spawn(move || {
        let answer = crate::store::latest_release(APP_REPO);
        let mut st = state.lock().unwrap();
        st.checking = false;
        match answer {
            Ok((tag, url, published_at)) => {
                st.kept = Kept { latest: Some(Release { version: tag.trim_start_matches('v').to_string(), url, published_at }), checked_at: Some(crate::clock::unix_s() as i64) };
                st.error = None;
                if let Ok(text) = serde_json::to_string(&st.kept) {
                    crate::kept::write(&ctx.db, Kind::Updates, "", text);
                }
            }
            // What was known stays: asked again after RETRY, or when Check now is pressed.
            Err(e) => st.error = Some(e),
        }
    });
}

/// Each monitor tick: what the store kept read (the first time), GitHub asked when the schedule
/// says so, and `platform.update` as it is now (with the update agent's, in Docker).
pub fn tick(ctx: &Arc<Ctx>) -> Value {
    let every = ctx.config.lock().unwrap().updates.check.every();
    let ask = {
        let mut st = ctx.updates.0.lock().unwrap();
        if !st.loaded {
            st.loaded = true;
            st.kept = crate::kept::read(&ctx.db, Kind::Updates, "").and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        }
        !st.checking && due(every, st.kept.checked_at, crate::clock::unix_s() as i64, st.asked)
    };
    if ask {
        check_now(ctx);
    }
    let mut v = status(&ctx.updates.0.lock().unwrap(), env!("CARGO_PKG_VERSION"));
    if crate::platform::container() == Some("docker") {
        v["agent"] = agent(&AgentStatus::read(&crate::paths::data_dir()), crate::clock::unix_s() as i64);
    }
    v
}

/// The update agent as the dashboard shows it (protocol.ts `UpdateAgent`): connected when it
/// has said so lately; none of the rest when it hasn't.
fn agent(s: &Option<AgentStatus>, now: i64) -> Value {
    match s {
        Some(s) if s.alive(now) => json!({ "connected": true, "image": s.image, "blocked": s.blocked, "installing": s.installing, "last": s.last }),
        // (Its last install's result outlasts it: told after an update the agent itself didn't survive.)
        s => json!({ "connected": false, "image": null, "blocked": null, "installing": null, "last": s.as_ref().and_then(|s| s.last.clone()) }),
    }
}

/// `installUpdate`: ask the update agent to install the latest release. Refused, saying why,
/// outside Docker, without a running agent, with the image pinned, while it's installing, and
/// with nothing newer than the one running.
pub fn install(ctx: &Arc<Ctx>) -> Result<String, String> {
    if crate::platform::container() != Some("docker") {
        return Err("Updates are installed from here only in Docker, by the update agent.".into());
    }
    let dir = crate::paths::data_dir();
    let now = crate::clock::unix_s() as i64;
    let agent = AgentStatus::read(&dir).filter(|s| s.alive(now)).ok_or("The update agent isn't running: see Run in Docker → Updates in the docs.")?;
    if let Some(why) = &agent.blocked {
        return Err(why.clone());
    }
    if let Some(doing) = &agent.installing {
        return Err(format!("The update agent is busy: {doing}."));
    }
    let latest = ctx.updates.0.lock().unwrap().kept.latest.clone();
    let latest = latest.filter(|r| crate::store::newer(&r.version, env!("CARGO_PKG_VERSION"))).ok_or("This is the latest release.")?;
    Request { version: latest.version.clone(), at: now }.write(&dir).map_err(|e| format!("Couldn't ask the update agent ({e})"))?;
    Ok(format!("Installing v{}: the recorder restarts once it's in place.", latest.version))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The schedule: never answered is due; answered less than its interval ago isn't; manual
    /// never is; an ask that got no answer waits RETRY before the next.
    #[test]
    fn the_schedule_asks_when_due_and_not_again_at_once() {
        let day = Some(Duration::from_secs(86_400));
        let now = 1_800_000_000;
        assert!(due(day, None, now, None), "never answered");
        assert!(!due(day, Some(now - 3600), now, None), "answered an hour ago");
        assert!(due(day, Some(now - 86_400), now, None), "a day ago");
        assert!(!due(None, None, now, None), "manual: only when asked");
        assert!(!due(day, None, now, Some(Instant::now())), "just asked, no answer: not again at once");
    }

    /// `available` only for a release newer than the one running; what's kept reads back.
    #[test]
    fn a_newer_release_is_available_and_no_other() {
        let rel = |v: &str| Release { version: v.into(), url: format!("https://github.com/{APP_REPO}/releases/tag/v{v}"), published_at: Some(1_765_000_000) };
        let st = |v: &str| State { kept: Kept { latest: Some(rel(v)), checked_at: Some(1) }, ..Default::default() };
        assert_eq!(status(&st("0.4.0"), "0.3.8")["available"], true);
        assert_eq!(status(&st("0.3.8"), "0.3.8")["available"], false, "the one running");
        assert_eq!(status(&st("0.3.7"), "0.3.8")["available"], false, "older");
        assert_eq!(status(&State::default(), "0.3.8"), json!({ "latest": null, "available": false, "checkedAt": null, "checking": false, "error": null }));
        let kept = Kept { latest: Some(rel("0.4.0")), checked_at: Some(1_765_000_100) };
        let text = serde_json::to_string(&kept).unwrap();
        assert!(text.contains("\"publishedAt\":1765000000"), "{text}");
        assert_eq!(serde_json::from_str::<Kept>(&text).unwrap(), kept);
    }

    /// The agent is connected while it says so; its last install's result is told after it's gone.
    #[test]
    fn the_agent_is_connected_while_it_says_so() {
        let last = crate::update_agent::Outcome { at: 100, ok: true, message: "Installed v0.4.0".into() };
        let s = AgentStatus { at: 1_000, image: Some("robotastic/trunk-recorder-pro:latest".into()), blocked: None, installing: None, last: Some(last.clone()) };
        assert_eq!(agent(&Some(s.clone()), 1_005)["connected"], true);
        let gone = agent(&Some(s), 1_000 + 120);
        assert_eq!((gone["connected"].as_bool(), gone["last"]["message"].as_str()), (Some(false), Some("Installed v0.4.0")));
        assert_eq!(agent(&None, 0)["connected"], false);
    }

    /// Asks the real GitHub API (needs the network): `cargo test -p trunk-pro -- --ignored live`.
    #[test]
    #[ignore]
    fn live_latest_release() {
        let (tag, url, published) = crate::store::latest_release(APP_REPO).unwrap();
        println!("latest: {tag} {url} {published:?}");
        assert!(url.starts_with("https://github.com/") && published.is_some());
    }
}
