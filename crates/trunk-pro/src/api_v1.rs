//! The call store over HTTP: `GET /api/v1/calls`, `/api/v1/calls/{path}` and
//! `/api/v1/storage`, for interfaces and tools on other machines (and
//! `/api/v1/export/{table}`, Setup → Data's CSV files: `crate::data`). They answer
//! as `callsQuery` does ([`runtime::calls`]: the store, the latest calls
//! included). `GET /api/v1/talkgroups/{system}/{talkgroup}/sites` is where a talkgroup is heard
//! ([`trunk_app::stats::radio`]). `GET /api/v1/problems` is what's wrong now, the list the
//! dashboard shows ([`trunk_app::problems`]). Every door that serves the API
//! serves these, with the access the WebSocket there has ([`Caller::access`]).

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::json;

use crate::access::Caller;
use crate::config::ApiAccess;
use trunk_app::protocol::{CallsPage, CallsQuery};
use crate::runtime::{self, Ctx};

/// The routes, to be mounted ahead of the `/api/{*path}` docs catch-all.
pub fn router() -> Router<Arc<Ctx>> {
    Router::new().nest(
        "/api/v1",
        Router::new()
            .route("/calls", get(calls))
            .route("/calls/{*path}", get(call))
            .route("/storage", get(storage))
            .route("/problems", get(problems))
            .route("/talkgroups/{system}/{talkgroup}/sites", get(talkgroup_sites))
            .route("/export/{table}", get(crate::data::export)),
    )
}

/// A refusal: its status and `{ "error": message }`.
struct Fail(StatusCode, String);

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

fn error(code: StatusCode, msg: &str) -> Fail {
    Fail(code, msg.to_string())
}

/// Why a request may not go on: it may do nothing (its door is gone or off), or the store is.
fn hidden(ctx: &Ctx, caller: &Caller) -> Option<Response> {
    caller.access(ctx).is_none().then(|| StatusCode::NOT_FOUND.into_response())
}

/// [`hidden`], or the store is off (503).
fn refused(ctx: &Ctx, caller: &Caller) -> Option<Response> {
    hidden(ctx, caller).or_else(|| ctx.db.is_disabled().then(|| error(StatusCode::SERVICE_UNAVAILABLE, "the call store is off").into_response()))
}

/// Parameter `name`, trimmed; one that is empty is as if not given.
fn param<'a>(q: &'a HashMap<String, String>, name: &str) -> Option<&'a str> {
    q.get(name).map(|v| v.trim()).filter(|v| !v.is_empty())
}

/// Parameter `name` as a number, if given.
fn number<T: std::str::FromStr>(
    q: &HashMap<String, String>,
    name: &str,
) -> Result<Option<T>, Fail> {
    match param(q, name) {
        None => Ok(None),
        Some(v) => v
            .parse()
            .map(Some)
            .map_err(|_| error(StatusCode::BAD_REQUEST, &format!("{name} must be a number"))),
    }
}

/// The query the parameters ask: `callsQuery`'s, by its names.
fn query(q: &HashMap<String, String>) -> Result<CallsQuery, Fail> {
    Ok(CallsQuery {
        system: param(q, "system").map(str::to_string),
        talkgroup: number(q, "talkgroup")?,
        unit: number(q, "unit")?,
        from: number(q, "from")?,
        to: number(q, "to")?,
        cursor: param(q, "cursor").map(str::to_string),
        limit: number(q, "limit")?,
        path: param(q, "path").map(str::to_string),
    })
}

/// Run a store read off the async threads: its answer, or a 500.
async fn read<T: Send + 'static>(ctx: &Arc<Ctx>, f: impl FnOnce(&crate::db::Db) -> Result<T, String> + Send + 'static) -> Result<T, Fail> {
    let ctx = ctx.clone();
    match tokio::task::spawn_blocking(move || f(&ctx.db)).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(error(StatusCode::INTERNAL_SERVER_ERROR, &e)),
        Err(e) => Err(error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string())),
    }
}

async fn calls(
    State(ctx): State<Arc<Ctx>>,
    Extension(caller): Extension<Caller>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    // (With the store off: the recent calls, as callsQuery answers; the page's `error` says so.)
    if let Some(r) = hidden(&ctx, &caller) {
        return r;
    }
    let q = match query(&q) {
        Ok(q) => q,
        Err(r) => return r.into_response(),
    };
    // (The same query as callsQuery: the store, with calls not committed yet.)
    let ctx2 = ctx.clone();
    match tokio::task::spawn_blocking(move || runtime::calls(&ctx2, &q)).await {
        Ok(page) => Json(page).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()).into_response(),
    }
}

async fn call(
    State(ctx): State<Arc<Ctx>>,
    Extension(caller): Extension<Caller>,
    Path(path): Path<String>,
) -> Response {
    if let Some(r) = hidden(&ctx, &caller) {
        return r;
    }
    // (The same query as callsQuery's `path`: the store, with calls not committed yet.)
    let q = CallsQuery { path: Some(path.replace('\\', "/")), limit: Some(1), ..Default::default() };
    let ctx2 = ctx.clone();
    match tokio::task::spawn_blocking(move || runtime::calls(&ctx2, &q)).await {
        Ok(CallsPage { mut entries, error: stored, .. }) => match entries.pop() {
            Some(entry) => Json(entry).into_response(),
            None if stored.is_some() => error(StatusCode::NOT_FOUND, "no such call among the recent calls (no call index)").into_response(),
            None => error(StatusCode::NOT_FOUND, "no such call").into_response(),
        },
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()).into_response(),
    }
}

async fn storage(State(ctx): State<Arc<Ctx>>, Extension(caller): Extension<Caller>) -> Response {
    if let Some(r) = refused(&ctx, &caller) {
        return r;
    }
    // (What the store goes by: the settings it opened with, Ctx::opened_storage.)
    let (retention_days, commit_seconds) = (ctx.opened_storage.retention_days, ctx.opened_storage.commit_seconds);
    match read(&ctx, |db| db.info()).await {
        Ok(i) => {
            let mut v = json!({
                "backend": ctx.db.backend(),
                "path": i.location,
                "schemaVersion": i.schema_version,
                "calls": i.calls,
                "oldestMs": i.oldest_ms,
                "newestMs": i.newest_ms,
                "retentionDays": retention_days,
                "commitSeconds": commit_seconds,
            });
            // (Where the store is on the computer, or its server and login: for control access alone.)
            if caller.access(&ctx) != Some(ApiAccess::Control) {
                v.as_object_mut().map(|m| m.remove("path"));
            }
            Json(v).into_response()
        }
        Err(r) => r.into_response(),
    }
}

/// What's wrong now: the recording's problems and the computer's, the store's and the plugins'
/// (not to listen access: the plugins are control access's), as the dashboard has them.
async fn problems(State(ctx): State<Arc<Ctx>>, Extension(caller): Extension<Caller>) -> Response {
    if let Some(r) = hidden(&ctx, &caller) {
        return r;
    }
    let mut all: Vec<serde_json::Value> = ctx.problems.lock().unwrap().all().iter().filter_map(|p| serde_json::to_value(p).ok()).collect();
    if caller.access(&ctx) != Some(ApiAccess::Control) {
        crate::access::view::listen_problems(&mut all);
    }
    Json(json!({ "problems": all })).into_response()
}

/// `GET /api/v1/talkgroups/{system}/{talkgroup}/sites?hours=24`: the sites of system `system` (its short
/// name) that talkgroup `talkgroup` was heard on in the last `hours` (1 to 168), most active first, with
/// the radios affiliated at each now: the dashboard's table, as `radioQuery` answers it. Empty for
/// a system of one site; 404 for a talkgroup the registry hasn't heard.
async fn talkgroup_sites(State(ctx): State<Arc<Ctx>>, Extension(caller): Extension<Caller>, Path((system, talkgroup)): Path<(String, u32)>, Query(q): Query<HashMap<String, String>>) -> Response {
    if let Some(r) = hidden(&ctx, &caller) {
        return r;
    }
    let hours = match number::<i64>(&q, "hours") {
        Ok(h) => h.unwrap_or(24).clamp(1, 168),
        Err(f) => return f.into_response(),
    };
    let ask = json!({ "what": "sites", "system": system, "key": talkgroup, "hours": hours });
    let mut answer = ctx.shared.radio_query(&ask, crate::clock::unix_s() as i64).to_value();
    if answer["sites"].is_null() {
        return error(StatusCode::NOT_FOUND, "that talkgroup hasn't been heard on that system").into_response();
    }
    Json(json!({ "system": system, "talkgroup": talkgroup, "hours": hours, "sites": answer["sites"].take() })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::Door;
    use crate::db::TestDir;

    /// `GET path` on a server of `ctx` as `door`: the status and body.
    async fn get_as(ctx: &Arc<Ctx>, door: Door, path: &str) -> (u16, String) {
        let url = format!("http://{}{path}", crate::server::test_server(ctx, door).await);
        tokio::task::spawn_blocking(move || {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .build()
                .into();
            let mut r = agent.get(&url).call().unwrap();
            (r.status().as_u16(), r.body_mut().read_to_string().unwrap())
        })
        .await
        .unwrap()
    }

    async fn get(ctx: &Arc<Ctx>, path: &str) -> (u16, String) {
        get_as(ctx, Door::Builtin, path).await
    }

    fn json_of(body: &str) -> serde_json::Value {
        serde_json::from_str(body).unwrap()
    }

    #[tokio::test]
    async fn calls_routes_answer_from_the_store() {
        let dir = TestDir::new("api-v1");
        let ctx = runtime::test_ctx(&dir.join("api-v1-cap"));
        let store = get(&ctx, "/api/v1/storage").await;
        assert_eq!(store.0, 200, "{}", store.1);
        let v = json_of(&store.1);
        assert_eq!(
            (
                v["calls"].as_u64(),
                v["oldestMs"].is_null(),
                v["newestMs"].is_null()
            ),
            (Some(0), true, true)
        );
        let r = crate::db::row::tests::record(9179, 1_700_000_000_000);
        runtime::index_call(&ctx, None, "ohmarcs/a", &r, true, true);
        ctx.db.flush().unwrap();
        let (code, body) = get(&ctx, "/api/v1/calls?talkgroup=9179").await;
        assert_eq!(code, 200, "not the docs 404: {body}");
        let v = json_of(&body);
        assert_eq!(v["entries"].as_array().unwrap().len(), 1);
        assert!(v.get("next").is_none(), "no more: {v}");
        assert_eq!(
            json_of(&get(&ctx, "/api/v1/calls?talkgroup=1").await.1)["entries"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
        let every = "system=ohmarcs&from=0&to=1700000001000&cursor=1700000001000:zzz&limit=5";
        let (code, body) = get(&ctx, &format!("/api/v1/calls?{every}")).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(json_of(&body)["entries"].as_array().unwrap().len(), 1);
        let (code, body) = get(&ctx, "/api/v1/calls/ohmarcs/a").await;
        assert_eq!(code, 200);
        assert_eq!(json_of(&body)["record"]["talkgroup"], 9179);
        assert_eq!(
            get(&ctx, "/api/v1/calls/ohmarcs%5Ca").await.0,
            200,
            "a backslash is a slash"
        );
        let (code, body) = get(&ctx, "/api/v1/calls/ohmarcs/none").await;
        assert_eq!(
            (code, json_of(&body)["error"].as_str()),
            (404, Some("no such call"))
        );
        let (code, body) = get(&ctx, "/api/v1/calls?limit=x").await;
        assert_eq!(
            (code, json_of(&body)["error"].as_str()),
            (400, Some("limit must be a number"))
        );
        assert_eq!(get(&ctx, "/api/v1/calls?talkgroup=-1").await.0, 400);
        let (code, body) = get(&ctx, "/api/v1/storage").await;
        assert_eq!(code, 200);
        let v = json_of(&body);
        assert_eq!(
            (v["schemaVersion"].as_u64(), v["calls"].as_u64()),
            (Some(u64::from(crate::db::schema::SCHEMA_VERSION)), Some(1))
        );
        assert_eq!(
            (v["oldestMs"].as_i64(), v["newestMs"].as_i64()),
            (Some(1_700_000_000_000), Some(1_700_000_000_000))
        );
        assert_eq!(
            (v["retentionDays"].as_u64(), v["commitSeconds"].as_u64()),
            (Some(120), Some(300))
        );
        assert!(v["path"].as_str().unwrap().ends_with("trunk-pro.sqlite"));
    }

    #[tokio::test]
    async fn an_empty_parameter_is_absent() {
        let dir = TestDir::new("api-v1-empty");
        let ctx = runtime::test_ctx(&dir.join("api-v1-empty-cap"));
        let r = crate::db::row::tests::record(9179, 1_700_000_000_000);
        runtime::index_call(&ctx, None, "ohmarcs/a", &r, true, true);
        ctx.db.flush().unwrap();
        for q in [
            "talkgroup=",
            "system=",
            "system=%20",
            "unit=",
            "from=&to=",
            "before=%20",
            "limit=",
            "talkgroup=&system=&unit=&from=&to=&before=&limit=",
        ] {
            let (code, body) = get(&ctx, &format!("/api/v1/calls?{q}")).await;
            assert_eq!(code, 200, "{q}: {body}");
            assert_eq!(
                json_of(&body)["entries"].as_array().unwrap().len(),
                1,
                "{q}"
            );
        }
    }

    #[tokio::test]
    async fn an_interface_door_reads_with_listen_and_is_404_when_disabled() {
        use trunk_app::config::{ApiAccess, Interface};
        let dir = TestDir::new("api-v1-iface");
        let ctx = runtime::test_ctx(&dir.join("api-v1-iface-cap"));
        let (_tx, stop) = tokio::sync::watch::channel(false);
        let door = Door::Interface {
            id: "wall".into(),
            stop,
        };
        let set = |enabled| {
            ctx.config.lock().unwrap().server.interfaces.insert(
                "wall".into(),
                Interface {
                    port: 8081,
                    enabled,
                    access: ApiAccess::Listen,
                    ..Default::default()
                },
            )
        };
        set(true);
        for p in ["/api/v1/calls", "/api/v1/storage"] {
            let (code, body) = get_as(&ctx, door.clone(), p).await;
            assert_eq!(code, 200, "{p}: {body}");
        }
        // Where the store is, for control access alone.
        let (_, listen) = get_as(&ctx, door.clone(), "/api/v1/storage").await;
        let (_, control) = get(&ctx, "/api/v1/storage").await;
        assert!(json_of(&listen).get("path").is_none() && json_of(&listen)["backend"].is_string(), "{listen}");
        assert!(json_of(&control)["path"].is_string(), "{control}");
        set(false);
        for p in ["/api/v1/calls", "/api/v1/calls/ohmarcs/a", "/api/v1/storage"] {
            let (code, body) = get_as(&ctx, door.clone(), p).await;
            assert_eq!((code, body.as_str()), (404, ""), "{p}");
        }
    }

    /// What's wrong now, the dashboard's list: the recording's and the computer's; the plugins' to control access alone.
    #[tokio::test]
    async fn problems_are_the_dashboards_list() {
        use trunk_app::config::{ApiAccess, Interface};
        use trunk_app::problems::{About, Level, Problem, What};
        let dir = TestDir::new("api-v1-problems");
        let ctx = runtime::test_ctx(&dir.join("api-v1-problems-cap"));
        let (code, body) = get(&ctx, "/api/v1/problems").await;
        assert_eq!((code, json_of(&body)), (200, json!({ "problems": [] })));
        let at = |about, level, what| Problem { about, level, what, since: 1.0 };
        *ctx.problems.lock().unwrap() = runtime::Judged {
            session: vec![at(About::Source(1), Level::Warning, What::Clipping { pct: 2.5 })],
            host: vec![at(About::Plugin("openmhz".into()), Level::Error, What::ServiceDown { name: "OpenMHz".into(), error: String::new() }), at(About::Store, Level::Warning, What::BackupFailed { error: "no room".into() })],
        };
        let v = json_of(&get(&ctx, "/api/v1/problems").await.1);
        assert_eq!(v["problems"].as_array().map(Vec::len), Some(3));
        assert_eq!(v["problems"][0], json!({ "about": { "of": "source", "id": 1 }, "level": "warning", "what": { "kind": "clipping", "pct": 2.5 }, "since": 1.0 }));
        let (_tx, stop) = tokio::sync::watch::channel(false);
        ctx.config.lock().unwrap().server.interfaces.insert("wall".into(), Interface { port: 8081, enabled: true, access: ApiAccess::Listen, ..Default::default() });
        let listen = json_of(&get_as(&ctx, Door::Interface { id: "wall".into(), stop }, "/api/v1/problems").await.1);
        let kinds: Vec<&str> = listen["problems"].as_array().unwrap().iter().filter_map(|p| p["what"]["kind"].as_str()).collect();
        assert_eq!(kinds, ["clipping", "backupFailed"], "listen access: not the plugins'");
    }

    #[tokio::test]
    async fn a_talkgroups_sites_are_the_registrys() {
        let dir = TestDir::new("api-v1-sites");
        let ctx = runtime::test_ctx(&dir.join("api-v1-sites-cap"));
        use trunk_core::trunk::{SiteConfig, SiteId};
        let site = |id, name: &str| SiteConfig { id: SiteId(id), name: name.into(), ..Default::default() };
        let sys = trunk_core::trunk::SystemConfig::trunked("njt", vec![site(1, "Mainline"), site(2, "Pilesgrove")]);
        ctx.shared.names.lock().unwrap().set_systems(std::slice::from_ref(&sys));
        let now = crate::clock::unix_s() as i64;
        let copy = |site| trunk_core::trunk::Call { talkgroup: 5, site: Some(site), start_s: 0.0, last_update_s: 30.0, ..Default::default() };
        {
            let mut r = ctx.shared.radio.lock().unwrap();
            r.copy_end(sys.id, &copy(0), SiteId(1), now);
            r.copy_end(sys.id, &copy(1), SiteId(2), now);
            r.copy_end(sys.id, &copy(0), SiteId(1), now);
        }
        let (code, body) = get(&ctx, "/api/v1/talkgroups/njt/5/sites?hours=6").await;
        assert_eq!(code, 200, "{body}");
        let v = json_of(&body);
        assert_eq!((v["system"].clone(), v["talkgroup"].clone(), v["hours"].clone()), (json!("njt"), json!(5), json!(6)));
        assert_eq!((v["sites"][0]["site"].clone(), v["sites"][0]["calls"].clone(), v["sites"][0]["top"].clone()), (json!("Mainline"), json!(2), json!(true)));
        assert_eq!(v["sites"][0]["siteId"], 1, "and its id, which a rename keeps");
        assert_eq!(v["sites"][1]["site"], "Pilesgrove");
        assert_eq!(get(&ctx, "/api/v1/talkgroups/njt/6/sites").await.0, 404);
        assert_eq!(get(&ctx, "/api/v1/talkgroups/nowhere/5/sites").await.0, 404);
        assert_eq!(get(&ctx, "/api/v1/talkgroups/njt/x/sites").await.0, 400);
        assert_eq!(get(&ctx, "/api/v1/talkgroups/njt/5/sites?hours=x").await.0, 400);
    }

    /// With the store off: the calls are the recent calls, as callsQuery
    /// answers (the page's `error` says so); the storage route is 503.
    #[tokio::test]
    async fn a_store_that_is_off_answers_from_the_recent_calls() {
        let dir = TestDir::new("api-v1-off");
        let store = dir.join("trunk-pro.sqlite");
        crate::db::seed_unopenable(&store);
        let ctx = runtime::test_ctx_with_store(&dir.join("cap"), &store);
        let r = crate::db::row::tests::record(9179, 1_700_000_000_000);
        runtime::index_call(&ctx, None, "ohmarcs/a", &r, true, true);
        let (code, body) = get(&ctx, "/api/v1/calls").await;
        let v = json_of(&body);
        assert_eq!((code, v["entries"].as_array().map(Vec::len)), (200, Some(1)), "{body}");
        assert!(v["error"].as_str().is_some_and(|e| e.contains("only the recent calls")));
        assert_eq!(get(&ctx, "/api/v1/calls/ohmarcs/a").await.0, 200, "a recent call");
        assert_eq!(get(&ctx, "/api/v1/calls/ohmarcs/b").await.0, 404);
        let (code, body) = get(&ctx, "/api/v1/storage").await;
        assert_eq!((code, json_of(&body)["error"].as_str()), (503, Some("the call store is off")));
    }

    #[tokio::test]
    async fn a_door_that_is_off_answers_404() {
        let dir = TestDir::new("api-v1-door");
        let ctx = runtime::test_ctx(&dir.join("api-v1-door-cap"));
        let (_tx, stop) = tokio::sync::watch::channel(false);
        let door = Door::Interface {
            id: "gone".into(),
            stop,
        };
        for p in ["/api/v1/calls", "/api/v1/calls/ohmarcs/a", "/api/v1/storage"] {
            assert_eq!(get_as(&ctx, door.clone(), p).await.0, 404, "{p}");
        }
    }
}
