//! The browser interface: an embedded web UI, recorded calls under /calls/,
//! and a WebSocket (/api/ws) carrying JSON messages both ways plus binary
//! live-audio frames `[2][u16 system][u32 call id][u32 talkgroup][i16…]`
//! (8 kHz) to connections that asked to listen.
//!
//! The messages are defined in web/src/protocol.ts and documented for
//! anyone writing their own interface in docs/api/, which the server also
//! serves: /api/docs (README.md), /api/llms.txt, /api/client.js,
//! /api/examples/…, /api/protocol.ts and /api/schema (its JSON Schema; the
//! tests in protocol_tests.rs check what is sent against it). GET
//! /api/version identifies a running instance.
//!
//! With `server.tls` set, every port is served over HTTPS ([`crate::tls`]).
//!
//! The built-in interface is served on the recorder's port (`server.port`);
//! every other interface on a port of its own ([`crate::interfaces`]), with
//! the same API beside it ([`api`]) and what its access allows
//! ([`crate::access`]): which port a request came in on is its [`Door`].
//! One with `underPath` is on the recorder's port as well, under /ui/<id>/
//! ([`by_path`]), through the same door as on its own.
//!
//! A connection gets `hello`, then (with control access) `plugins` and
//! `interfaces`; then
//! what everyone hears (`state`, `status` ~2/s, `spectrum` ~7/s per source,
//! `log`, `concluded`, …) and the answers to its own commands.
//!
//! Every request passes [`guard`]: pages from other sites are refused unless
//! listed in `server.allowedOrigins`, and with signing in on (`server.auth`)
//! a request without a user's access token that gives it access (or the
//! say-so of a proxy in front, from its addresses, or Cloudflare Access's signed token) gets the sign-in page (or a 401). GET /signin is that page; POST /api/login and
//! /api/logout set and clear the cookie a browser signs in with, as do
//! /api/passkey/login/… with a passkey (/api/passkey/register/… adds one,
//! [`crate::access::passkey`]); GET /app/sign-in, POST /api/app/approve and
//! /api/app/token sign an app in by way of the browser, with a token of its
//! own that GET /api/apps lists and POST /api/app/revoke ends ([`crate::access::app`]);
//! GET /api/session says who this request is, and may do.

use trunk_app::protocol::{body, Body, Closing, Command, ListenFilter, StatsQuery, StoreKind, ToClient};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Extension, Path as UrlPath, RawQuery, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::Router;
use rust_embed::RustEmbed;
use serde_json::{json, Value};

use crate::access::{self, passkey, Caller, Door, Who};
use crate::config::{ApiAccess, Config};
use crate::radioreference::Link;
use crate::runtime::{self, publish, Ctx, Out, Said};

#[derive(RustEmbed)]
#[folder = "../../web/dist/"]
#[allow_missing = true]
struct Ui;

/// The API's documentation, client and examples, served under /api/.
#[derive(RustEmbed)]
#[folder = "../../docs/api/"]
struct ApiDocs;

const PROTOCOL: &str = include_str!("../../../web/src/protocol.ts");

/// What a browser that must sign in is shown, in place of the page it asked
/// for (or at /signin, asked for).
const SIGN_IN: &str = include_str!("signin.html");

/// Where a user signed in allows an app to sign in as them (/app/sign-in).
const APP_SIGN_IN: &str = include_str!("app-signin.html");

/// What a request that must sign in may still ask for: who's running (a
/// second launch asks), signing in, and (see [`open`]) the API's docs.
const OPEN: &[&str] = &["/api/version", "/api/login", "/api/logout", "/api/session", "/api/passkey/login/start", "/api/passkey/login/finish", "/api/app/token", "/api/app/revoke", "/.well-known/oauth-authorization-server", "/signin"];

/// Whether a request for `path` needs no access: [`OPEN`], and the API's
/// static files (the docs, schema, types, client.js, examples: nothing of
/// the recorder's, and a page on another origin imports client.js before it
/// has signed in). Everything else, the WebSocket, `/api/v1/` and
/// `/calls/` included, is guarded.
fn open(path: &str) -> bool {
    OPEN.contains(&path) || matches!(path, "/api/docs" | "/api/schema" | "/api/protocol.ts") || path.strip_prefix("/api/").is_some_and(|p| ApiDocs::get(p).is_some())
}

/// What `GET /api/version` answers — how a second launch recognises us.
pub const APP_ID: &str = "trunk-pro";

/// Serve until `quit` from a browser, Ctrl-C or SIGTERM. Recording is stopped
/// first either way, so calls in progress are written out.
pub async fn serve(ctx: Arc<Ctx>, listener: std::net::TcpListener) -> std::io::Result<()> {
    listener.set_nonblocking(true)?;
    let loopback = listener.local_addr()?.ip().is_loopback();
    ctx.interfaces.listening_on(listener.local_addr()?.port());
    let listener = tokio::net::TcpListener::from_std(listener)?;
    let app = builtin_app(ctx.clone(), loopback);
    let tls = ctx.tls.get().cloned();
    // The interfaces the config serves: now, and each time they change.
    let ctx3 = ctx.clone();
    tokio::spawn(async move {
        loop {
            crate::interfaces::serve::reconcile(ctx3.clone()).await;
            ctx3.interfaces_due.notified().await;
        }
    });
    // Systems kept updated from RadioReference, each when it's due ([`crate::radioreference::keep_updated`]):
    // looked at every minute, the first a minute after starting.
    let ctx4 = ctx.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            let ctx5 = ctx4.clone();
            let _ = tokio::task::spawn_blocking(move || crate::radioreference::keep_updated(&ctx5)).await;
        }
    });
    #[cfg(unix)]
    tokio::spawn(reopen_log_on_hangup());
    let ctx2 = ctx.clone();
    let shutdown = async move {
        tokio::select! {
            _ = ctx2.quit.notified() => {}
            _ = tokio::signal::ctrl_c() => log::info!("Caught an Exit Signal..."),
            _ = terminate() => log::info!("Caught an Exit Signal..."),
        }
        let ctx3 = ctx2.clone();
        let _ = tokio::task::spawn_blocking(move || ctx3.quit()).await;
        let _ = ctx2.hub.send(Arc::new(Out::Quit));
        // Let the sessions close theirs, saying why, before the server stops.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        crate::interfaces::serve::stop_all(&ctx2);
    };
    crate::tls::serve(listener, tls.as_ref(), app, shutdown).await
}

/// The built-in interface's server: its pages, the API, and the Interfaces page's screenshots.
fn builtin_app(ctx: Arc<Ctx>, loopback: bool) -> Router {
    api(Router::new())
        .route("/store/screenshots/{sha256}", get(store_screenshot))
        .route("/interfaces/{id}/screenshots/{n}", get(interface_screenshot))
        .fallback(|uri: Uri, asked: HeaderMap| async move { builtin::<Ui>(uri.path().trim_start_matches('/'), &asked).await })
        .layer(middleware::from_fn_with_state((ctx.clone(), loopback, Door::Builtin), guard))
        .layer(middleware::from_fn_with_state(ctx.clone(), by_path))
        .with_state(ctx)
}

/// Ahead of the built-in interface's [`guard`]: a request for an interface
/// served under a path here (`/ui/<id>/…`) goes to that interface's own
/// server ([`interface_app`], its guard and [`Door`] with it), as if asked
/// for on its port; anything else, on.
async fn by_path(State(ctx): State<Arc<Ctx>>, mut req: Request, next: Next) -> Response {
    use crate::interfaces::serve::{under_path, Under};
    match req.uri().path_and_query().and_then(|p| under_path(&ctx, p.as_str())) {
        None => next.run(req).await,
        Some(Under::NoSlash(to)) => {
            let mut res = Redirect::temporary(&to).into_response();
            safe_headers(&ctx, &mut res);
            res
        }
        Some(Under::In(app, path)) => {
            let mut uri = req.uri().clone().into_parts();
            uri.path_and_query = path.parse().ok();
            let Ok(uri) = Uri::from_parts(uri) else { return StatusCode::BAD_REQUEST.into_response() };
            *req.uri_mut() = uri;
            match tower::ServiceExt::oneshot(app, req).await {
                Ok(res) => res,
                Err(never) => match never {},
            }
        }
    }
}

/// What `GET /api/version` answers (plain HTTP to an HTTPS port too, [`crate::tls`]).
pub(crate) fn version() -> Value {
    json!({ "app": APP_ID, "version": env!("CARGO_PKG_VERSION"), "api": crate::interfaces::API_VERSION })
}

/// The recorder's API, served on every interface's port: the WebSocket,
/// signing in (its page at /signin too), the docs and client beside it,
/// and the recorded calls.
fn api(r: Router<Arc<Ctx>>) -> Router<Arc<Ctx>> {
    r.route("/api/ws", get(ws))
        .route("/api/version", get(|| async { axum::Json(version()) }))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/session", get(signed_in))
        .route("/api/passkey/register/start", post(passkey_add_start))
        .route("/api/passkey/register/finish", post(passkey_add_finish))
        .route("/api/passkey/login/start", post(passkey_sign_in_start))
        .route("/api/passkey/login/finish", post(passkey_sign_in_finish))
        .route("/api/app/ask", get(app_ask))
        .route("/api/app/approve", post(app_approve))
        .route("/api/app/token", post(app_token))
        .route("/api/app/revoke", post(app_revoke))
        .route("/api/apps", get(apps))
        .route("/.well-known/oauth-authorization-server", get(app_metadata))
        .route("/app/sign-in", get(app_sign_in))
        .route("/signin", get(|| async { sign_in_page(StatusCode::OK) }))
        .route("/api/docs", get(|| async { api_file("README.md") }))
        .route("/api/schema", get(|| async { api_file("protocol.schema.json") }))
        .route("/api/protocol.ts", get(|| async { ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], PROTOCOL).into_response() }))
        .merge(crate::api_v1::router())
        .route("/api/{*path}", get(|UrlPath(p): UrlPath<String>| async move { api_file(&p) }))
        .route("/calls/{*path}", get(call_file))
}

/// Interface `id`'s server: its folder, and the API with its access.
pub(crate) fn interface_app(ctx: Arc<Ctx>, id: String, stop: tokio::sync::watch::Receiver<bool>, loopback: bool) -> Router {
    let name = id.clone();
    api(Router::new())
        .fallback(move |State(ctx): State<Arc<Ctx>>, uri: Uri| {
            let id = name.clone();
            async move { interface_file(&ctx, &id, &uri).await }
        })
        .layer(middleware::from_fn_with_state((ctx.clone(), loopback, Door::Interface { id, stop }), guard))
        .with_state(ctx)
}

/// A server of `ctx` through `door`, as the recorder serves it (bound to
/// localhost, through [`guard`]; over HTTPS when `ctx.tls` is set), for tests: its address.
#[cfg(test)]
pub(crate) async fn test_server(ctx: &Arc<Ctx>, door: Door) -> std::net::SocketAddr {
    let builtin = matches!(door, Door::Builtin);
    let app = match door {
        Door::Builtin => builtin_app(ctx.clone(), true),
        Door::Interface { id, stop } => interface_app(ctx.clone(), id, stop, true),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    if builtin {
        ctx.interfaces.listening_on(addr.port());
    }
    let tls = ctx.tls.get().cloned();
    tokio::spawn(async move { crate::tls::serve(listener, tls.as_ref(), app, std::future::pending()).await });
    addr
}

/// SIGHUP: reopen the log file (logrotate moved it).
#[cfg(unix)]
async fn reopen_log_on_hangup() {
    let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup()) else { return };
    while s.recv().await.is_some() {
        crate::logging::reopen();
        log::info!("Received SIGHUP signal - log file reopened");
    }
}

#[cfg(unix)]
async fn terminate() {
    match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        Ok(mut s) => {
            s.recv().await;
        }
        Err(_) => std::future::pending().await,
    }
}
/// The console window closed, Ctrl-Break, or the user logging off or
/// Windows shutting down. For a close, logoff or shutdown tokio's handler
/// holds the event (Windows waits ~5 s on a close) until we exit, so calls
/// in progress are saved as for Ctrl-C.
#[cfg(windows)]
async fn terminate() {
    use tokio::signal::windows::{ctrl_break, ctrl_close, ctrl_logoff, ctrl_shutdown};
    let (Ok(mut close), Ok(mut brk), Ok(mut logoff), Ok(mut shutdown)) = (ctrl_close(), ctrl_break(), ctrl_logoff(), ctrl_shutdown()) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = close.recv() => {}
        _ = brk.recv() => {}
        _ = logoff.recv() => {}
        _ = shutdown.recv() => {}
    }
}
#[cfg(not(any(unix, windows)))]
async fn terminate() {
    std::future::pending::<()>().await
}

/// Who may use the interface. Any web page a browser shows can reach
/// ws://localhost:8080 too, and must not drive the recorder (change its
/// config, list its folders, quit it). What a page asks for carries its
/// `Origin`: it must be this server's own, or in `server.allowedOrigins` (a
/// custom interface served elsewhere — its requests then get CORS headers).
/// Programs that aren't browsers send no Origin and are let in. Bound to
/// localhost, the `Host` must be localhost (or an allowed origin's host) as
/// well: a site whose name was pointed at 127.0.0.1 (DNS rebinding) is
/// still another site.
///
/// Let in, the request is identified ([`access::identify`]) and handed on
/// as a [`Caller`] of `door`, which every handler asks what it may do. With
/// signing in on, one whose credential gives it nothing may only ask for
/// what's [`open`]; a browser asking for a page gets the sign-in page.
/// Every answer carries [`safe_headers`].
async fn guard(State((ctx, loopback, door)): State<(Arc<Ctx>, bool, Door)>, req: Request, next: Next) -> Response {
    let mut res = admitted(&ctx, loopback, door, req, next).await;
    safe_headers(&ctx, &mut res);
    res
}

/// What every answer [`guard`] gives carries: no `Referer` sent on from its
/// pages (a `?token=` in their URL stays there), no type sniffed; and, over
/// HTTPS here with `server.tls.hsts` set, browsers told to keep to HTTPS
/// for a year (every port of the host name: why it's off unless set).
fn safe_headers(ctx: &Ctx, res: &mut Response) {
    let h = res.headers_mut();
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    if ctx.tls.get().is_some() && ctx.config.lock().unwrap().server.tls.as_ref().is_some_and(|t| t.hsts) {
        h.insert(header::STRICT_TRANSPORT_SECURITY, HeaderValue::from_static("max-age=31536000"));
    }
}

async fn admitted(ctx: &Arc<Ctx>, loopback: bool, door: Door, mut req: Request, next: Next) -> Response {
    // (In a block: a closure borrowing the request mustn't live across the await.)
    let (host, origin) = {
        let header = |name| req.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        (header(header::HOST), header(header::ORIGIN))
    };
    let (allowed, auth, mut names) = {
        let cfg = ctx.config.lock().unwrap();
        (cfg.server.allowed_origins.clone(), cfg.server.auth.clone(), cfg.server.host().into_iter().collect::<Vec<_>>())
    };
    // Names it answers to as well: `server.hostname` (a proxy in front), and the ones its routes
    // were found to reach it by (the tailnet's, `tailscale serve`'s, a tunnel's).
    names.extend(ctx.reach_names.lock().unwrap().iter().cloned());
    match admit_as(loopback, &names, host.as_deref(), origin.as_deref(), &allowed) {
        Ok(cors) => {
            // Cookies don't keep to a port: without this, a listen interface's page on :8081 (or
            // any page `allowedOrigins: "*"` lets in) could use a signed-in browser's cookie on
            // the recorder's own port. A link followed to here (trunkrecorder.pro's `#import=…`,
            // an interface's link to the dashboard) still arrives signed in.
            let cookie_ok = !cors && cookies_count(req.headers());
            let peer = req.extensions().get::<ConnectInfo<crate::tls::Peer>>().map(|c| c.0 .0.ip());
            // Behind Cloudflare Access: its team's keys, fetched first if its token's isn't kept (off the runtime: it blocks).
            let cf = auth.proxy.as_ref().and_then(|p| p.cloudflare.clone()).filter(|_| auth.enabled && cookie_ok);
            let token = req.headers().get(access::cloudflare::HEADER).and_then(|v| v.to_str().ok());
            if let (Some(cf), Some(token)) = (cf, token) {
                if ctx.cloudflare.wanted(&cf, token) {
                    let ctx2 = ctx.clone();
                    let token = token.to_string();
                    let _ = tokio::task::spawn_blocking(move || ctx2.cloudflare.ready(&cf, &token)).await;
                }
            }
            let who = access::identify(&auth, &ctx.sessions, &ctx.cloudflare, req.headers(), req.uri().query(), cookie_ok, peer);
            // An allowed origin's page sending `Authorization` asks first, with no credentials:
            // answered here, token or not. (No Allow-Credentials: its cookies stay unusable.)
            let mut res = if cors && req.method() == Method::OPTIONS && req.headers().contains_key(header::ACCESS_CONTROL_REQUEST_METHOD) {
                let allow = [(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, POST"), (header::ACCESS_CONTROL_ALLOW_HEADERS, "Authorization, Content-Type"), (header::ACCESS_CONTROL_MAX_AGE, "600")];
                (StatusCode::NO_CONTENT, allow).into_response()
            } else {
                match who {
                    // (A token sent that's no one's, and no one else's say: refused, not anonymous. Pages open to anyone still answer.)
                    Err(access::Unknown) if !open(req.uri().path()) => {
                        log::debug!("{}", access::Logged::Refused { what: "an access token that isn't one of this recorder's" });
                        unknown_token()
                    }
                    who => {
                        let who = who.unwrap_or(Who::Anonymous);
                        if auth.enabled && who.grants(&auth, &ctx.sessions).is_none() && !open(req.uri().path()) {
                            sign_in(&req)
                        } else {
                            req.extensions_mut().insert(Caller { door, who });
                            next.run(req).await
                        }
                    }
                }
            };
            if let (true, Some(v)) = (cors, origin.and_then(|o| HeaderValue::from_str(&o).ok())) {
                res.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
                res.headers_mut().append(header::VARY, HeaderValue::from_static("Origin"));
            }
            res
        }
        Err(why) => {
            // Once each: a refused page may keep reconnecting.
            static TOLD: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
            let mut told = TOLD.lock().unwrap();
            if told.len() < 50 && !told.contains(&why) {
                log::warn!("Refused {why}");
                told.push(why.clone());
            }
            (StatusCode::FORBIDDEN, format!("Refused {why}\n")).into_response()
        }
    }
}

/// Whether a request's cookies are its own: from a page of this origin, typed
/// in, or a link followed to a page here (`Sec-Fetch-*`; a program that sends
/// none is no page of another site's).
fn cookies_count(headers: &HeaderMap) -> bool {
    let h = |n: &str| headers.get(n).and_then(|v| v.to_str().ok()).unwrap_or("");
    matches!(h("sec-fetch-site"), "" | "same-origin" | "none") || (h("sec-fetch-mode") == "navigate" && h("sec-fetch-dest") == "document")
}

/// The answer to a request that must sign in first: a browser asking for a
/// page gets the sign-in page in its place (no redirect: the URL, its `#…`
/// with it, stays as it was); anything else, a 401.
fn sign_in(req: &Request) -> Response {
    let accept = req.headers().get(header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("");
    if req.method() == Method::GET && accept.contains("text/html") && !req.uri().path().starts_with("/api/") {
        return sign_in_page(StatusCode::UNAUTHORIZED);
    }
    (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer")], "Sign in first: an access token as Authorization: Bearer, ?token=, or POST /api/login.\n").into_response()
}

/// The answer to a request whose access token ([`access::identify`]) is
/// none of this recorder's: a 401, whatever anonymous access allows, so a
/// token removed or mistyped says so (a WebSocket is refused before it opens).
fn unknown_token() -> Response {
    (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, r#"Bearer error="invalid_token""#)], "That access token isn't one of this recorder's.\n").into_response()
}

/// The sign-in page, as `status`: 401 in place of a page asked for, 200 at
/// /signin. Never in another page's frame (nothing here frames it): typed
/// into, or clicked, under a page made to look like something else.
fn sign_in_page(status: StatusCode) -> Response {
    (status, [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store"), (header::X_FRAME_OPTIONS, "DENY")], SIGN_IN).into_response()
}

/// `POST /api/login`: `{"token": secret}` (or the secret alone), a user's
/// access token — the browser keeps a session signed in with it in this
/// recorder's cookie ([`access::Sessions`]) for 30 days, and the answer says
/// who signed in: `{access, user}` (the user's role and name, whether
/// signing in is on or not).
async fn login(State(ctx): State<Arc<Ctx>>, headers: HeaderMap, body: String) -> Response {
    let secret = serde_json::from_str::<Value>(&body).ok().and_then(|v| v["token"].as_str().map(str::to_string)).unwrap_or(body);
    let secret = secret.trim();
    let found = access::user_of(&ctx.config.lock().unwrap().server.auth, secret).and_then(|(name, u)| Some((name.clone(), u.access, u.token.as_ref()?.hash.clone())));
    let Some((user, role, hash)) = found else {
        log::debug!("{}", access::Logged::Refused { what: "an access token that isn't one of this recorder's" });
        return (StatusCode::UNAUTHORIZED, "That isn't an access token of this recorder.\n").into_response();
    };
    signed_in_as(&ctx, &headers, &user, role, &hash)
}

/// A browser signed in as `user` (with `role`) with `credential`: its session's cookie, and `{access, user}`; logged, and how.
fn signed_in_as(ctx: &Ctx, headers: &HeaderMap, user: &str, role: ApiAccess, credential: &str) -> Response {
    let cookie = ctx.sessions.set_cookie(user, credential, https(ctx, headers));
    match HeaderValue::from_str(&cookie) {
        Ok(v) => {
            let how = Who::User { name: user.into(), credential: credential.into(), until: None }.how(&ctx.config.lock().unwrap().server.auth);
            log::info!("{}", access::Logged::SignedIn { user, how });
            ([(header::SET_COOKIE, v)], axum::Json(json!({ "access": role, "user": user }))).into_response()
        }
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}

/// Whether a request came over HTTPS: served so here, or by a proxy in front
/// that says so (`X-Forwarded-Proto`, or the page's `Origin`). It decides one
/// thing, the session cookie's `Secure`, so it's believed from anyone (a
/// Cloudflare Tunnel or Docker in front needs no `auth.proxy`): a forged
/// one only has the forger's own browser drop its cookie over plain HTTP.
/// Passkeys' origin never comes from it ([`passkey::Rp::of`]).
fn https(ctx: &Ctx, headers: &HeaderMap) -> bool {
    let h = |n: header::HeaderName| headers.get(n).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    ctx.tls.get().is_some() || h(header::ORIGIN).starts_with("https://") || h(header::HeaderName::from_static("x-forwarded-proto")) == "https"
}

/// Where passkeys are for a request, if a browser allows them on the host it's
/// for (its `Host` picks localhost's or the host name's, no more), at the
/// built-in interface's origin ([`passkey::Rp::of`]).
fn passkey_rp(ctx: &Ctx, headers: &HeaderMap) -> Option<passkey::Rp> {
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    passkey::Rp::of(&ctx.config.lock().unwrap().server, ctx.interfaces.builtin_port(), ctx.tls.get().is_some(), host)
}

/// A passkey request's relying party: on the built-in interface's port alone
/// (an interface's page could otherwise have a passkey answer for it, its
/// session good on every port), from a page of this origin's (or no page:
/// none of another's, even one `allowedOrigins` lets in), on a host passkeys
/// work on. Else the answer to it.
fn passkey_request(ctx: &Ctx, caller: &Caller, headers: &HeaderMap) -> Result<passkey::Rp, Response> {
    if let Door::Interface { .. } = caller.door {
        let at = passkey_rp(ctx, headers).map(|rp| format!(": {}/signin", rp.origin())).unwrap_or_default();
        return Err((StatusCode::FORBIDDEN, format!("Passkeys are on the recorder's own page{at}\n")).into_response());
    }
    let h = |n| headers.get(n).and_then(|v| v.to_str().ok());
    if !own_page(h(header::HOST), h(header::ORIGIN)) {
        return Err((StatusCode::FORBIDDEN, "Passkeys: from this recorder's own pages only.\n").into_response());
    }
    passkey_rp(ctx, headers).ok_or_else(|| (StatusCode::BAD_REQUEST, "Passkeys work on localhost, or on the host name in server.hostname over HTTPS.\n").into_response())
}

/// A passkey route's answer: its JSON, or why not (400).
fn passkey_answer<T: serde::Serialize>(r: Result<T, String>) -> Response {
    match r {
        Ok(v) => axum::Json(v).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e}\n")).into_response(),
    }
}

/// Who may add a passkey: a user signed in (they add one for themselves, on
/// their device; by the proxy in front too), on a port with control access — a listen interface's page
/// could otherwise give its own key to whoever's signed in there. Their name, or the answer.
fn passkey_adder(ctx: &Ctx, caller: &Caller) -> Result<String, Response> {
    let Some(name) = caller.who.user().filter(|_| caller.who.person()) else { return Err((StatusCode::UNAUTHORIZED, "Sign in first (signing in on), then add a passkey.\n").into_response()) };
    let port = caller.port_access(ctx, &ctx.config.lock().unwrap());
    if port != Some(ApiAccess::Control) || caller.access(ctx).is_none() {
        return Err((StatusCode::FORBIDDEN, "Passkeys are added on the recorder's own page.\n").into_response());
    }
    Ok(name.to_string())
}

/// `POST /api/passkey/register/start`: `{name}` (what to call it: "iPhone"),
/// for the user signed in: `{id, options}` ([`passkey::add_start`]).
async fn passkey_add_start(State(ctx): State<Arc<Ctx>>, Extension(caller): Extension<Caller>, headers: HeaderMap, body: String) -> Response {
    let rp = match passkey_request(&ctx, &caller, &headers) {
        Ok(rp) => rp,
        Err(r) => return r,
    };
    let user = match passkey_adder(&ctx, &caller) {
        Ok(u) => u,
        Err(r) => return r,
    };
    let name = serde_json::from_str::<Value>(&body).ok().and_then(|v| v["name"].as_str().map(str::to_string)).unwrap_or_default();
    let auth = ctx.config.lock().unwrap().server.auth.clone();
    passkey_answer(passkey::add_start(&ctx.passkeys, &rp, &auth, &user, &name))
}

/// `POST /api/passkey/register/finish`: `{id, credential}` (what
/// `navigator.credentials.create` made, as JSON, binary values base64url):
/// added to the user's passkeys and saved; `{name, id}` (its name, made theirs alone; its id).
/// Logged, with how the one adding it signed in: one added with a stolen session shows there.
async fn passkey_add_finish(State(ctx): State<Arc<Ctx>>, Extension(caller): Extension<Caller>, headers: HeaderMap, body: String) -> Response {
    let rp = match passkey_request(&ctx, &caller, &headers) {
        Ok(rp) => rp,
        Err(r) => return r,
    };
    let user = match passkey_adder(&ctx, &caller) {
        Ok(u) => u,
        Err(r) => return r,
    };
    let v = serde_json::from_str::<Value>(&body).unwrap_or_default();
    let p = match passkey::add_finish(&ctx.passkeys, &rp, &user, v["id"].as_str().unwrap_or(""), v["credential"].clone()) {
        Ok(p) => p,
        Err(e) => return passkey_answer::<()>(Err(e)),
    };
    let id = p.id.clone();
    let (ctx2, user2) = (ctx.clone(), user.clone());
    let added = tokio::task::spawn_blocking(move || {
        let mut added = Err(String::new());
        edit_config(&ctx2, |c| added = passkey::add(&mut c.server.auth, &user2, p))?;
        added
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    if let Ok(name) = &added {
        let how = caller.who.how(&ctx.config.lock().unwrap().server.auth);
        log::info!("{}", access::Logged::PasskeyAdded { user: &user, passkey: name, how });
    }
    passkey_answer(added.map(|name| json!({ "name": name, "id": id })))
}

/// `POST /api/passkey/login/start`: `{id, options}` ([`passkey::sign_in_start`]). Open: it signs in.
async fn passkey_sign_in_start(State(ctx): State<Arc<Ctx>>, Extension(caller): Extension<Caller>, headers: HeaderMap) -> Response {
    match passkey_request(&ctx, &caller, &headers) {
        Ok(rp) => passkey_answer(passkey::sign_in_start(&ctx.sessions, &rp)),
        Err(r) => r,
    }
}

/// `POST /api/passkey/login/finish`: `{id, credential}` (what
/// `navigator.credentials.get` answered): signed in as the passkey's user, as
/// `/api/login` signs in — the cookie, and `{access, user}`.
async fn passkey_sign_in_finish(State(ctx): State<Arc<Ctx>>, Extension(caller): Extension<Caller>, headers: HeaderMap, body: String) -> Response {
    let rp = match passkey_request(&ctx, &caller, &headers) {
        Ok(rp) => rp,
        Err(r) => return r,
    };
    let v = serde_json::from_str::<Value>(&body).unwrap_or_default();
    let auth = ctx.config.lock().unwrap().server.auth.clone();
    let signed = match passkey::sign_in_finish(&ctx.passkeys, &ctx.sessions, &rp, &auth, v["id"].as_str().unwrap_or(""), v["credential"].clone()) {
        Ok(s) => s,
        Err(e) => {
            // (Not why: the answer's the browser's to make up, and its words could pass for the log's.)
            log::debug!("{}", access::Logged::Refused { what: "a passkey's answer" });
            return (StatusCode::UNAUTHORIZED, format!("{e}\n")).into_response();
        }
    };
    if signed.counted.is_some() {
        // (Its count, kept against the record as it is then, beside the config: see
        // passkey::keep_count. Not kept, a copy of the passkey could count from the old number: no sign-in.)
        let (ctx2, signed2) = (ctx.clone(), signed.clone());
        let kept = tokio::task::spawn_blocking(move || passkey::keep_count(&ctx2.sessions, &auth, &signed2)).await.unwrap_or_else(|e| Err(e.to_string()));
        if let Err(e) = kept {
            log::warn!("Passkey {} of {}: its counter couldn't be kept ({e}): not signed in", signed.id, signed.user);
            return (StatusCode::SERVICE_UNAVAILABLE, format!("Not signed in: the passkey's count couldn't be saved ({e}).\n")).into_response();
        }
    }
    let Some(role) = ctx.config.lock().unwrap().server.auth.users.get(&signed.user).map(|u| u.access) else { return (StatusCode::UNAUTHORIZED, "Not a passkey of this recorder's (removed?).\n").into_response() };
    signed_in_as(&ctx, &headers, &signed.user, role, &access::passkey_credential(&signed.id))
}

/// `GET /app/sign-in?client_id=…&code_challenge=…&redirect_uri=…`: the page
/// an app opens in the browser to be signed in ([`access::app`]): whoever's
/// signed in allows it there. Not signed in (anonymous access lets the
/// request this far; an app's own token is no person's): the sign-in page
/// first, which comes back here. Never in another page's frame, and on the
/// built-in interface's port alone, as allowing is.
async fn app_sign_in(State(ctx): State<Arc<Ctx>>, Extension(caller): Extension<Caller>) -> Response {
    if !matches!(caller.door, Door::Builtin) {
        return (StatusCode::FORBIDDEN, "Apps are signed in on the recorder's own page.\n").into_response();
    }
    if ctx.config.lock().unwrap().server.auth.enabled && !caller.who.person() {
        return sign_in_page(StatusCode::UNAUTHORIZED);
    }
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store"), (header::X_FRAME_OPTIONS, "DENY")], APP_SIGN_IN).into_response()
}

/// Who allows an app, and what the app asked (`query`, as its page was
/// opened): the user signed in, a person, on the built-in interface's port
/// (an interface's page could otherwise allow itself, as whoever's signed
/// in there). Their name and role with it; or the answer.
fn app_asked(ctx: &Ctx, caller: &Caller, query: &str) -> Result<(access::app::Ask, String, ApiAccess), Response> {
    if !matches!(caller.door, Door::Builtin) {
        return Err((StatusCode::FORBIDDEN, "Apps are signed in on the recorder's own page.\n").into_response());
    }
    let (enabled, allowed) = {
        let c = ctx.config.lock().unwrap();
        (c.server.auth.enabled, c.server.allowed_origins.clone())
    };
    if !enabled {
        return Err((StatusCode::BAD_REQUEST, "Signing in is off: an app needs none.\n").into_response());
    }
    let (Some(role), Some(user), true) = (caller.access(ctx), caller.who.user(), caller.who.person()) else { return Err((StatusCode::UNAUTHORIZED, "Sign in first.\n").into_response()) };
    match access::app::Ask::of(query, &allowed) {
        Ok(ask) => Ok((ask, user.to_string(), role)),
        Err(e) => Err((StatusCode::BAD_REQUEST, format!("{e}\n")).into_response()),
    }
}

/// `GET /api/app/ask?<what /app/sign-in was opened with>`, from that page:
/// what the app asks, as the recorder reads it (the one reading: allowing
/// reads it the same). `{app, user, role, access, returns, host?, cancel?}`:
/// the app's name, who'd allow it and their role, the most it would get
/// (what it asked, no more than the role), where the code goes ("device":
/// an app on the device the browser's on; "web": another site's page, at
/// `host`; "paste": nowhere, the page shows it), and where the browser goes
/// if the user says no. 400: no ask the recorder takes, and why.
async fn app_ask(State(ctx): State<Arc<Ctx>>, Extension(caller): Extension<Caller>, RawQuery(query): RawQuery) -> Response {
    let (ask, user, role) = match app_asked(&ctx, &caller, query.as_deref().unwrap_or("")) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let mut answer = json!({ "app": ask.name, "user": user, "role": role, "access": ask.access.min(role), "returns": ask.back.kind() });
    if let Some(host) = ask.back.host() {
        answer["host"] = host.into();
    }
    if let Some(cancel) = ask.denied() {
        answer["cancel"] = cancel.into();
    }
    ([(header::CACHE_CONTROL, "no-store")], axum::Json(answer)).into_response()
}

/// `POST /api/app/approve`: `{request, access?}`, from the page at
/// /app/sign-in: the user signed in allows the app whose ask `request` is
/// (the page's own query), to do `access` (less than it asked, if they
/// chose so; never more). `{to}`: where the browser goes next, the app's
/// link with the code ([`access::app::approve`]); `{code}` when the app
/// gave no link: the page shows it. From the recorder's own pages alone (as
/// passkeys are).
async fn app_approve(State(ctx): State<Arc<Ctx>>, Extension(caller): Extension<Caller>, headers: HeaderMap, body: String) -> Response {
    let h = |n| headers.get(n).and_then(|v| v.to_str().ok());
    if !own_page(h(header::HOST), h(header::ORIGIN)) {
        return (StatusCode::FORBIDDEN, "Apps are signed in on the recorder's own page.\n").into_response();
    }
    let v = serde_json::from_str::<Value>(&body).unwrap_or_default();
    let (ask, _, _) = match app_asked(&ctx, &caller, v["request"].as_str().unwrap_or("")) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let chosen = serde_json::from_value::<ApiAccess>(v["access"].clone()).unwrap_or(ask.access).min(ask.access);
    let auth = ctx.config.lock().unwrap().server.auth.clone();
    match access::app::approve(&ctx.sessions, &auth, &caller.who, &ask, chosen, crate::clock::unix_s() as u64) {
        Ok((_, Some(to))) => ([(header::CACHE_CONTROL, "no-store")], axum::Json(json!({ "to": to }))).into_response(),
        Ok((code, None)) => ([(header::CACHE_CONTROL, "no-store")], axum::Json(json!({ "code": code }))).into_response(),
        Err(e) => (StatusCode::FORBIDDEN, format!("{e}\n")).into_response(),
    }
}

/// What an app sent: a JSON object's strings, or a form's (OAuth's way).
fn app_fields(body: &str) -> Vec<(String, String)> {
    match serde_json::from_str::<Value>(body) {
        Ok(Value::Object(o)) => o.into_iter().filter_map(|(k, v)| Some((k, v.as_str()?.to_string()))).collect(),
        _ => access::app::form(body),
    }
}

/// `POST /api/app/token`: `{code, code_verifier}` (JSON, or a form as
/// OAuth has it; `grant_type`: authorization_code, `redirect_uri`: checked
/// if sent), from the app: the code it was handed, and the secret whose
/// hash was its challenge. `{access_token, token_type, expires_in, scope,
/// user, access, until, id}`: its own token (sent as an access token is:
/// `Authorization: Bearer`, `?token=`), who it's signed in as and what it
/// may do, when that ends (Unix s; the app signs in again), and its id in
/// `GET /api/apps`. Open: it signs in. 400 `{error, error_description}`
/// ("invalid_grant"): not a code for that verifier, used, or past its two
/// minutes.
async fn app_token(State(ctx): State<Arc<Ctx>>, body: String) -> Response {
    let fields = app_fields(&body);
    let field = |k: &str| fields.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let refuse = |error: &str, why: &str| (StatusCode::BAD_REQUEST, [(header::CACHE_CONTROL, "no-store")], axum::Json(json!({ "error": error, "error_description": why }))).into_response();
    if !matches!(field("grant_type").as_deref(), None | Some("authorization_code")) {
        return refuse("unsupported_grant_type", "A code is what's traded here (authorization_code).");
    }
    let (code, verifier, back) = (field("code").unwrap_or_default(), field("code_verifier").unwrap_or_default(), field("redirect_uri"));
    let ctx2 = ctx.clone();
    // (Off the runtime: what's kept of the app is written before it's answered.)
    let traded = tokio::task::spawn_blocking(move || {
        let auth = ctx2.config.lock().unwrap().server.auth.clone();
        if !auth.enabled {
            return Err(("invalid_request", "Signing in is off: an app needs none.".to_string()));
        }
        let got = access::app::redeem(&ctx2.sessions, &auth, &code, &verifier, back.as_deref(), crate::clock::unix_s() as u64)?;
        log::info!("{}", access::Logged::AppSignedIn { user: &got.app.user, app: &got.app.name, access: got.app.access, how: access::app::how(&auth, &got.app) });
        Ok(got)
    })
    .await
    .unwrap_or_else(|e| Err(("server_error", e.to_string())));
    match traded {
        Ok(got) => {
            let a = &got.app;
            let answer = json!({ "access_token": got.token.expose(), "token_type": "Bearer", "expires_in": a.until - a.created, "scope": a.access.name(), "user": a.user, "access": a.access, "until": a.until, "id": got.id });
            ([(header::CACHE_CONTROL, "no-store")], axum::Json(answer)).into_response()
        }
        Err((error, why)) => {
            log::debug!("{}", access::Logged::Refused { what: "an app's code" });
            refuse(error, &why)
        }
    }
}

/// `POST /api/app/revoke`: an app signed out for good. `{token}` (JSON or
/// a form, RFC 7009's way), from the app itself or whoever holds its token:
/// 200 whether it was one or not. `{id}` (as `GET /api/apps` lists it): by
/// its user, signed in; or by a user with control access, on the built-in
/// interface's port. Its open WebSockets close.
async fn app_revoke(State(ctx): State<Arc<Ctx>>, Extension(caller): Extension<Caller>, body: String) -> Response {
    let fields = app_fields(&body);
    let field = |k: &str| fields.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    let (id, by) = match (field("token"), field("id")) {
        (Some(token), _) => match ctx.sessions.state.app_of(&crate::toolkit::sha256_hex(token.trim().as_bytes())) {
            Some((id, _)) => (id, None),
            None => return StatusCode::OK.into_response(),
        },
        (None, Some(id)) => {
            let Some(app) = ctx.sessions.state.app(id) else { return (StatusCode::NOT_FOUND, "No app by that id.\n").into_response() };
            let access = caller.access(&ctx);
            let own = access.is_some() && caller.who.user() == Some(&app.user) && (caller.who.person() || matches!(&caller.who, Who::App { id: mine, .. } if mine == id));
            let admin = access == Some(ApiAccess::Control) && matches!(caller.door, Door::Builtin) && !matches!(caller.who, Who::App { .. });
            if !own && !admin {
                return (StatusCode::FORBIDDEN, "An app is removed by its user, or by a user with control access on the recorder's own page.\n").into_response();
            }
            (id.to_string(), caller.who.user().filter(|u| *u != app.user).map(str::to_string))
        }
        (None, None) => return (StatusCode::BAD_REQUEST, "Which app: its token, or its id.\n").into_response(),
    };
    app_removed(&ctx, id, by).await
}

/// App `id` removed (by user `by`, if not its own doing), and logged: 200, or why not.
async fn app_removed(ctx: &Arc<Ctx>, id: String, by: Option<String>) -> Response {
    let ctx2 = ctx.clone();
    let done = tokio::task::spawn_blocking(move || {
        let auth = ctx2.config.lock().unwrap().server.auth.clone();
        ctx2.sessions.state.remove_app(&auth, &id)
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    match done {
        Ok(gone) => {
            if let Some(a) = gone {
                log::info!("{}", access::Logged::AppRemoved { user: &a.user, app: &a.name, by: by.as_deref() });
            }
            StatusCode::OK.into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e}\n")).into_response(),
    }
}

/// `GET /api/apps`: the apps signed in by way of the browser, `{id, name,
/// user, access, created, until}` each (what it may do now; Unix s), oldest
/// first: the user's own; every user's for control access on the built-in
/// interface's port; an app's token lists itself. Never their tokens.
async fn apps(State(ctx): State<Arc<Ctx>>, Extension(caller): Extension<Caller>) -> Response {
    axum::Json(apps_seen(&ctx, &caller)).into_response()
}

/// The apps `caller` is shown ([`apps`]).
fn apps_seen(ctx: &Ctx, caller: &Caller) -> Vec<Value> {
    let access = caller.access(ctx);
    let auth = ctx.config.lock().unwrap().server.auth.clone();
    let every = access == Some(ApiAccess::Control) && matches!(caller.door, Door::Builtin) && caller.who.person();
    let now = crate::clock::unix_s() as u64;
    let mut list: Vec<(String, access::state::App, ApiAccess)> = ctx
        .sessions
        .state
        .apps()
        .into_iter()
        .filter(|(id, a)| match &caller.who {
            Who::App { id: mine, .. } => mine == id,
            who => every || (who.person() && who.user() == Some(&a.user)),
        })
        .filter_map(|(id, a)| access::app::live(&auth, &ctx.sessions, &a, now).map(|may| (id, a, may)))
        .collect();
    list.sort_by(|a, b| (a.1.created, &a.0).cmp(&(b.1.created, &b.0)));
    list.iter().map(|(id, a, may)| json!({ "id": id, "name": a.name, "user": a.user, "access": may, "created": a.created, "until": a.until })).collect()
}

/// `GET /.well-known/oauth-authorization-server` (RFC 8414): where an
/// OAuth library finds all of the above, by the host it asked. On the
/// built-in interface's port, where apps sign in.
async fn app_metadata(State(ctx): State<Arc<Ctx>>, Extension(caller): Extension<Caller>, headers: HeaderMap) -> Response {
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).filter(|_| matches!(caller.door, Door::Builtin));
    let Some(host) = host else { return StatusCode::NOT_FOUND.into_response() };
    let at = format!("{}://{host}", if https(&ctx, &headers) { "https" } else { "http" });
    axum::Json(json!({
        "issuer": at,
        "authorization_endpoint": format!("{at}/app/sign-in"),
        "token_endpoint": format!("{at}/api/app/token"),
        "revocation_endpoint": format!("{at}/api/app/revoke"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "scopes_supported": ApiAccess::ALL,
    }))
    .into_response()
}

/// `POST /api/logout`: this recorder's cookie, expired (other recorders' on
/// the same host name are theirs). `{"all": true}`: signed out everywhere
/// too, every browser's session of the user's signed in until now
/// (kept beside the config; their access token's still good: made again, it isn't), on
/// the built-in interface's port; `{"all": true, "user": name}` another
/// user, by a user with control access. An app's token: the app is signed
/// out for good (as `POST /api/app/revoke` with it).
async fn logout(State(ctx): State<Arc<Ctx>>, Extension(caller): Extension<Caller>, body: String) -> Response {
    let v = serde_json::from_str::<Value>(&body).unwrap_or_default();
    let signed_out = |clear: bool| {
        let mut res = StatusCode::NO_CONTENT.into_response();
        if let (true, Ok(v)) = (clear, HeaderValue::from_str(&ctx.sessions.clear_cookie())) {
            res.headers_mut().insert(header::SET_COOKIE, v);
        }
        res
    };
    if let Who::App { id, .. } = &caller.who {
        return match app_removed(&ctx, id.clone(), None).await {
            r if r.status() == StatusCode::OK => StatusCode::NO_CONTENT.into_response(),
            r => r,
        };
    }
    if v["all"] != true {
        return signed_out(true);
    }
    if !matches!(caller.door, Door::Builtin) {
        return (StatusCode::FORBIDDEN, "Signing out everywhere is on the recorder's own page.\n").into_response();
    }
    let me = match &caller.who {
        Who::User { name, .. } if caller.who.grants(&ctx.config.lock().unwrap().server.auth, &ctx.sessions).is_some() => Some(name.clone()),
        _ => None,
    };
    let user = match v["user"].as_str() {
        Some(u) if me.as_deref() != Some(u) && caller.access(&ctx) != Some(ApiAccess::Control) => return (StatusCode::FORBIDDEN, "Another user is signed out everywhere by a user with control access.\n").into_response(),
        Some(u) => u.to_string(),
        None => match me.clone() {
            Some(u) => u,
            None if matches!(caller.who, Who::Proxy { .. }) => return (StatusCode::FORBIDDEN, "Signed in by the proxy in front: signing out is the proxy's.\n").into_response(),
            None => return (StatusCode::UNAUTHORIZED, "Sign in first.\n").into_response(),
        },
    };
    let (ctx2, who) = (ctx.clone(), user.clone());
    let done = tokio::task::spawn_blocking(move || {
        let auth = ctx2.config.lock().unwrap().server.auth.clone();
        if !auth.users.contains_key(&who) {
            return Err(format!("There's no user named \"{who}\"."));
        }
        ctx2.sessions.sign_out(&auth, &who)
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    match done {
        Err(e) => (StatusCode::BAD_REQUEST, format!("{e}\n")).into_response(),
        Ok(()) => {
            let by = caller.who.user().filter(|u| *u != user).map(|u| format!(" by {u}")).unwrap_or_default();
            log::info!("User {user}: signed out everywhere{by}");
            signed_out(me.as_deref() == Some(&user))
        }
    }
}

/// `GET /api/session`: whether signing in is on, what this request may do
/// on this port as whom (a page's WebSocket can't see a 401: this is how it
/// learns it must sign in), whether the proxy in front signed it in (then
/// it's the proxy's to sign out of), whether passkeys work here (the built-in
/// interface's port, on a host they work on) and the one origin they work
/// at (`passkeyOrigin`, from any port: a page elsewhere links there), and
/// the user's own passkeys (`ownPasskeys`: `{id, name, created}` each, never
/// their keys; left out when none, or not signed in as a user), whether
/// an app is signed in by way of the browser here (`appSignIn`: signing in
/// on, the built-in interface's port; its page is /app/sign-in), the apps
/// signed in so (`apps`, as `GET /api/apps` lists them; left out when
/// none), and, asked with an app's token, which app (`app`: `{id, name, until}`).
async fn signed_in(State(ctx): State<Arc<Ctx>>, Extension(caller): Extension<Caller>, headers: HeaderMap) -> Response {
    let access = caller.access(&ctx);
    let (enabled, own) = {
        let c = ctx.config.lock().unwrap();
        let user = access.and(caller.who.user()).filter(|_| caller.who.person()).and_then(|u| c.server.auth.users.get(u));
        let own: Vec<Value> = user.map(|u| u.passkeys.iter().map(|p| json!({ "id": p.id, "name": p.name, "created": p.created })).collect()).unwrap_or_default();
        (c.server.auth.enabled, own)
    };
    let proxy = matches!(caller.who, Who::Proxy { .. });
    let rp = passkey_rp(&ctx, &headers);
    let builtin = matches!(caller.door, Door::Builtin);
    let mut answer = json!({ "auth": enabled, "access": access, "user": caller.who.user(), "proxy": proxy, "passkeys": builtin && rp.is_some(), "appSignIn": builtin && enabled });
    if let Who::App { id, name, until, .. } = &caller.who {
        answer["app"] = json!({ "id": id, "name": name, "until": until });
    }
    if let Some(rp) = rp {
        answer["passkeyOrigin"] = rp.origin().into();
    }
    if !own.is_empty() {
        answer["ownPasskeys"] = Value::Array(own);
    }
    let apps = apps_seen(&ctx, &caller);
    if !apps.is_empty() {
        answer["apps"] = Value::Array(apps);
    }
    axum::Json(answer).into_response()
}

/// [`admit_as`], answering to no names of its own.
#[cfg(test)]
fn admit(loopback: bool, host: Option<&str>, origin: Option<&str>, allowed: &[String]) -> Result<bool, String> {
    admit_as(loopback, &[], host, origin, allowed)
}

/// [`guard`]'s verdict: Ok(whether the answer needs CORS headers) or Err(why not).
///
/// The `Host` a request names is checked as DNS rebinding needs: another site points its own name
/// at this machine, its page then "same origin". Bound to localhost, only localhost names are
/// answered; bound to every address, this machine's addresses and names no other site can have
/// ([`is_local_name`]). Either way, `names` (`server.hostname`, the names its routes were found
/// to reach it by) and the host of an `allowedOrigins` entry too.
fn admit_as(loopback: bool, names: &[String], host: Option<&str>, origin: Option<&str>, allowed: &[String]) -> Result<bool, String> {
    let norm = |o: &str| o.trim().trim_end_matches('/').to_ascii_lowercase();
    let allowed: Vec<String> = allowed.iter().map(|o| norm(o)).collect();
    if let Some(host) = host {
        let name = host_name(host);
        let named = names.iter().any(|n| n.eq_ignore_ascii_case(&name)) || allowed.iter().any(|o| o.split_once("://").is_some_and(|(_, a)| host_name(a) == name));
        if loopback && !is_loopback_name(&name) && !named {
            return Err(format!("a request for {host}: this server only answers to localhost (add the page's origin to server.allowedOrigins in the config to allow it)."));
        }
        if !loopback && !is_local_name(&name) && !named {
            return Err(format!("a request for {host}: not a name of this machine's network (set server.hostname to it, or add the page's origin to server.allowedOrigins, to answer to it)."));
        }
    }
    let Some(origin) = origin else { return Ok(false) };
    let o = norm(origin);
    if host.is_some_and(|h| o.split_once("://").is_some_and(|(_, a)| a.eq_ignore_ascii_case(h))) {
        return Ok(false);
    }
    if allowed.iter().any(|a| *a == o || a == "*") {
        return Ok(true);
    }
    Err(format!("a page from {origin}: add it to server.allowedOrigins in the config to let it use the interface."))
}

/// "Localhost:8080" → "localhost", "[::1]:8080" → "::1".
pub(crate) fn host_name(host: &str) -> String {
    let h = host.trim().to_ascii_lowercase();
    let h = match h.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or("").to_string(),
        None if h.matches(':').count() == 1 => h.split(':').next().unwrap_or("").to_string(),
        None => h,
    };
    h.trim_end_matches('.').to_string()
}

pub(crate) fn is_loopback_name(name: &str) -> bool {
    name == "localhost" || name.ends_with(".localhost") || name.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// A name no other site can point at this machine: an address, a localhost name, a name with no
/// dot (the local network's), one in a domain kept for local networks (.local: mDNS; .home.arpa;
/// .internal; and the common .lan and .localdomain, never delegated), or a tailnet's (.ts.net:
/// Tailscale answers for it, with its own addresses only).
pub(crate) fn is_local_name(name: &str) -> bool {
    const LOCAL: &[&str] = &[".local", ".home.arpa", ".internal", ".lan", ".localdomain", ".ts.net"];
    name.parse::<std::net::IpAddr>().is_ok() || is_loopback_name(name) || !name.contains('.') || LOCAL.iter().any(|d| name.ends_with(d))
}

/// A request from a page of this origin, or from no page (a program): [`admit`]'s origin check
/// alone, with nothing allowed. The request has been admitted (its `Host` checked) by the guard.
fn own_page(host: Option<&str>, origin: Option<&str>) -> bool {
    let Some(origin) = origin else { return true };
    let o = origin.trim().trim_end_matches('/').to_ascii_lowercase();
    host.is_some_and(|h| o.split_once("://").is_some_and(|(_, a)| a.eq_ignore_ascii_case(h)))
}

/// The built-in interface's file `path` (its index.html for anything else:
/// it routes with the URL's #), sent as [`embedded`] sends it. Only on its
/// own port. Its page is never in another page's frame, as the sign-in page
/// isn't ([`sign_in_page`]).
async fn builtin<E: RustEmbed>(path: &str, asked: &HeaderMap) -> Response {
    let path = if path.is_empty() { "index.html" } else { path };
    let Some((name, f)) = E::get(path).map(|f| (path, f)).or_else(|| E::get("index.html").map(|f| ("index.html", f))) else {
        return (
            [(header::CONTENT_TYPE, "text/html; charset=utf-8".to_string()), (header::X_FRAME_OPTIONS, "DENY".to_string())],
            "<h1>Trunk Recorder Pro</h1><p>The web interface wasn't built into this binary. Run <code>npm run build</code> in <code>web/</code>, then rebuild.</p>",
        )
            .into_response();
    };
    let mime = mime_guess::from_path(name).first_or_octet_stream();
    let mut res = embedded(name, &mime, f.data, f.metadata.sha256_hash(), asked).await;
    if mime.essence_str() == "text/html" {
        res.headers_mut().insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    }
    res
}

/// A file built into the binary, `name` with contents `data` (`sha256` theirs), as a browser
/// can keep it and as small as it takes it:
/// - Kept: a file under `assets/` for a year, never asked for again (`immutable`): vite names
///   them by their contents, so a new build's are new names. Anything else (index.html, which
///   names them) is asked for again each time (`no-cache`), and answered 304 Not Modified while
///   the browser's copy's ETag still matches.
/// - Gzipped, when the request's `Accept-Encoding` takes gzip and the file is text, a script or
///   WebAssembly of 1 KiB or more ([`compressible`]): compressed once, when first asked for, and
///   kept for later requests. The wasm the interface runs shrinks to about a third.
async fn embedded(name: &str, mime: &mime_guess::Mime, data: std::borrow::Cow<'static, [u8]>, sha256: [u8; 32], asked: &HeaderMap) -> Response {
    let negotiable = compressible(mime, data.len());
    let gzip = negotiable && takes_gzip(asked);
    let etag = format!("\"{}{}\"", crate::toolkit::hex(&sha256[..16]), if gzip { "-gzip" } else { "" });
    let cache = if name.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    let mut headers = HeaderMap::new();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    headers.insert(header::ETAG, HeaderValue::from_str(&etag).expect("hex"));
    if negotiable {
        headers.insert(header::VARY, HeaderValue::from_static("accept-encoding"));
    }
    if none_match(asked, &etag) {
        return (StatusCode::NOT_MODIFIED, headers).into_response();
    }
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_str(mime.as_ref()).expect("a MIME type"));
    if !gzip {
        return (headers, data).into_response();
    }
    match gzipped(sha256, data).await {
        Some(body) => {
            headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
            (headers, body).into_response()
        }
        None => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// Worth gzipping ([`embedded`]): text, JavaScript, JSON, SVG and WebAssembly, of 1 KiB or more.
fn compressible(mime: &mime_guess::Mime, len: usize) -> bool {
    len >= 1024 && (mime.type_() == mime_guess::mime::TEXT || matches!(mime.essence_str(), "application/javascript" | "application/json" | "application/wasm" | "image/svg+xml"))
}

/// Whether a request's `Accept-Encoding` takes gzip: named (or as x-gzip) with a q above 0, or
/// not named and `*` is, with a q above 0. No header: no.
fn takes_gzip(asked: &HeaderMap) -> bool {
    let (mut named, mut any) = (None, None);
    for coding in asked.get_all(header::ACCEPT_ENCODING).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(',')) {
        let mut parts = coding.split(';').map(str::trim);
        let name = parts.next().unwrap_or("").to_ascii_lowercase();
        let q = parts.find_map(|p| p.strip_prefix("q=").or_else(|| p.strip_prefix("Q="))).map_or(1.0, |q| q.parse::<f32>().unwrap_or(0.0));
        match name.as_str() {
            "gzip" | "x-gzip" => named = Some(named.map_or(q, |n: f32| n.max(q))),
            "*" => any = Some(q),
            _ => {}
        }
    }
    named.or(any).is_some_and(|q| q > 0.0)
}

/// Whether a request's `If-None-Match` matches `etag` (or is `*`), as weakly as RFC 9110 has it.
fn none_match(asked: &HeaderMap, etag: &str) -> bool {
    asked.get_all(header::IF_NONE_MATCH).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(',')).map(|t| t.trim()).any(|t| t == "*" || t.strip_prefix("W/").unwrap_or(t) == etag)
}

/// `data` gzipped, made once for its `sha256` (on a blocking thread: the wasm takes a moment)
/// and kept, so the files a browser fetches are compressed once each.
async fn gzipped(sha256: [u8; 32], data: std::borrow::Cow<'static, [u8]>) -> Option<axum::body::Bytes> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    type Kept = Mutex<HashMap<[u8; 32], Arc<OnceLock<axum::body::Bytes>>>>;
    static KEPT: OnceLock<Kept> = OnceLock::new();
    let one = KEPT.get_or_init(Default::default).lock().unwrap().entry(sha256).or_default().clone();
    if let Some(body) = one.get() {
        return Some(body.clone());
    }
    tokio::task::spawn_blocking(move || {
        one.get_or_init(|| {
            use std::io::Write;
            let mut gz = flate2::write::GzEncoder::new(Vec::with_capacity(data.len() / 2), flate2::Compression::default());
            gz.write_all(&data).expect("writing to memory");
            gz.finish().expect("writing to memory").into()
        })
        .clone()
    })
    .await
    .ok()
}

/// A screenshot of an interface in the store (the Interfaces page shows
/// them), fetched and checked by the recorder, so the page needn't reach
/// GitHub. Built-in interface's port only, control access.
async fn store_screenshot(State(ctx): State<Arc<Ctx>>, Extension(caller): Extension<Caller>, UrlPath(sha): UrlPath<String>) -> Response {
    if caller.access(&ctx) != Some(ApiAccess::Control) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match tokio::task::spawn_blocking(move || ctx.interfaces.store_screenshot(&sha)).await {
        Ok(Ok((data, mime))) => ([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "max-age=86400, immutable")], data).into_response(),
        Ok(Err(e)) => (StatusCode::NOT_FOUND, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Screenshot `n` of an installed interface (its interface.json's), from its folder. Control access.
async fn interface_screenshot(State(ctx): State<Arc<Ctx>>, Extension(caller): Extension<Caller>, UrlPath((id, n)): UrlPath<(String, usize)>) -> Response {
    if caller.access(&ctx) != Some(ApiAccess::Control) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let found = {
        let cfg = ctx.config.lock().unwrap();
        ctx.interfaces.screenshot(&cfg, &ctx.config_path, &id, n)
    };
    let Some((file, mime)) = found else { return StatusCode::NOT_FOUND.into_response() };
    match tokio::fs::read(&file).await {
        Ok(data) => ([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "no-cache")], data).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

/// A file of interface `id`, on its port.
async fn interface_file(ctx: &Ctx, id: &str, uri: &Uri) -> Response {
    let dir = {
        let cfg = ctx.config.lock().unwrap();
        ctx.interfaces.all(&cfg, &ctx.config_path).remove(id).map(|(_, dir)| dir)
    };
    match (dir, crate::toolkit::percent_decode(uri.path().trim_start_matches('/'))) {
        (Some(dir), Some(rel)) => folder_file(&dir, &rel, uri).await,
        (None, _) => not_found(&format!("There's no interface {id} any more.")),
        (_, None) => StatusCode::BAD_REQUEST.into_response(),
    }
}

/// File `rel` of an interface's folder, as it is on disk now (edits show on
/// reload): a folder's index.html, and the root's index.html for a path
/// that isn't a file and has no extension (a page that routes itself).
/// Nothing outside the folder, links included, and no hidden files (its
/// `.install.json`, a `.git`).
async fn folder_file(root: &Path, rel: &str, uri: &Uri) -> Response {
    let rel = Path::new(rel);
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if rel.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.')) {
        return not_found(&format!("{} is hidden.", uri.path()));
    }
    let Ok(root) = tokio::fs::canonicalize(root).await else {
        return not_found(&format!("The interface's folder {} isn't there.", root.display()));
    };
    let found = |p: PathBuf| {
        let root = root.clone();
        async move { tokio::task::spawn_blocking(move || crate::paths::confined(&root, &p)).await.ok().flatten() }
    };
    let mut want = rel.to_path_buf();
    let there = found(want.clone()).await;
    if there.as_ref().is_some_and(|r| r.is_dir()) {
        // Its pages' relative links need the slash. (Relative itself: the interface may be under a path, [`by_path`].)
        if !uri.path().ends_with('/') {
            return Redirect::permanent(&format!("./{}/", uri.path().rsplit('/').next().unwrap_or_default())).into_response();
        }
        want = want.join("index.html");
    } else if rel.extension().is_none() && there.is_none() {
        want = PathBuf::from("index.html");
    }
    let Some(real) = found(want).await else {
        return not_found(&format!("{} isn't in the interface's folder {}.", uri.path(), root.display()));
    };
    match tokio::fs::read(&real).await {
        Ok(bytes) => {
            let headers = [(header::CONTENT_TYPE, mime_of(&real.to_string_lossy())), (header::CACHE_CONTROL, "no-cache".to_string()), (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string())];
            (headers, bytes).into_response()
        }
        Err(e) => not_found(&format!("{}: {e}", real.display())),
    }
}

fn not_found(why: &str) -> Response {
    let page = format!(
        "<!doctype html><meta charset=utf-8><title>Not found</title><body style=\"font:15px system-ui;margin:40px\"><h1>Not found</h1><p>{}</p>\
         <p><a href=\"/\">Home</a> · <a href=\"/api/docs\">The API</a></p>",
        html_escape(why)
    );
    (StatusCode::NOT_FOUND, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], page).into_response()
}

/// A file of docs/api (built in): /api/docs is its README.md.
fn api_file(path: &str) -> Response {
    match ApiDocs::get(path) {
        Some(f) => ([(header::CONTENT_TYPE, mime_of(path))], f.data).into_response(),
        None => not_found(&format!("/api/{path}: no such file.")),
    }
}

fn mime_of(path: &str) -> String {
    let lower = path.to_ascii_lowercase();
    let mime = if lower.ends_with(".md") {
        "text/markdown".to_string()
    } else if lower.ends_with(".mjs") || lower.ends_with(".js") {
        "text/javascript".to_string()
    } else {
        mime_guess::from_path(path).first_or_octet_stream().essence_str().to_string()
    };
    let text = mime.starts_with("text/") || mime.ends_with("json") || mime.ends_with("javascript");
    if text { format!("{mime}; charset=utf-8") } else { mime }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A recorded file, confined to the capture folder (or the RAM spool, while
/// it waits there for the plugins). A call's .wav that was never written
/// (only uploaded) is its .m4a, and an .m4a not (yet) encoded its .wav.
/// Byte ranges are served: Safari plays audio only from a server that does.
async fn call_file(State(ctx): State<Arc<Ctx>>, Extension(caller): Extension<Caller>, UrlPath(path): UrlPath<String>, req: Request) -> Response {
    if caller.access(&ctx).is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut dirs = vec![PathBuf::from(&ctx.config.lock().unwrap().recording.capture_dir)];
    dirs.extend(ctx.spool.lock().unwrap().as_ref().map(|s| s.dir.clone()));
    let rel = Path::new(&path);
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let mut tries: Vec<PathBuf> = vec![rel.to_path_buf()];
    match rel.extension().and_then(|x| x.to_str()) {
        Some("wav") => tries.push(rel.with_extension("m4a")),
        Some("m4a") => tries.push(rel.with_extension("wav")),
        _ => {}
    }
    let range = req.headers().get(header::RANGE).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("bytes=")).map(String::from);
    for r in &tries {
        for d in &dirs {
            let (root, rel) = (d.clone(), r.clone());
            let Some(real) = tokio::task::spawn_blocking(move || crate::paths::confined(&root, &rel)).await.ok().flatten() else { continue };
            if let Ok(bytes) = tokio::fs::read(real).await {
                let mime = mime_guess::from_path(r).first_or_octet_stream().as_ref().to_string();
                let len = bytes.len();
                let Some(spec) = range.as_deref() else {
                    return ([(header::CONTENT_TYPE, mime), (header::ACCEPT_RANGES, "bytes".into())], bytes).into_response();
                };
                // One range: `a-b`, `a-` or `-n` (the last n bytes).
                let (a, b) = spec.split(',').next().unwrap_or("").split_once('-').unwrap_or(("", ""));
                let (start, end) = match (a.trim().parse::<usize>().ok(), b.trim().parse::<usize>().ok()) {
                    (Some(s), Some(e)) => (s, e.min(len.saturating_sub(1))),
                    (Some(s), None) => (s, len.saturating_sub(1)),
                    (None, Some(n)) => (len.saturating_sub(n), len.saturating_sub(1)),
                    (None, None) => (1, 0),
                };
                if start > end || start >= len {
                    return (StatusCode::RANGE_NOT_SATISFIABLE, [(header::CONTENT_RANGE, format!("bytes */{len}"))]).into_response();
                }
                let headers = [(header::CONTENT_TYPE, mime), (header::ACCEPT_RANGES, "bytes".into()), (header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"))];
                return (StatusCode::PARTIAL_CONTENT, headers, bytes[start..=end].to_vec()).into_response();
            }
        }
    }
    StatusCode::NOT_FOUND.into_response()
}

async fn ws(State(ctx): State<Arc<Ctx>>, Extension(caller): Extension<Caller>, RawQuery(query): RawQuery, up: WebSocketUpgrade) -> Response {
    // Asked in the address, not by a command, so the greeting is compressed too (`Capability::DeflateText`).
    let deflate = access::app::form(query.as_deref().unwrap_or("")).iter().any(|(k, v)| k == "deflate" && v == "1");
    up.on_upgrade(move |socket| session(ctx, socket, caller, deflate))
}

/// `s` as this connection is sent it: compressed ([`trunk_app::protocol::Frame::DeflatedText`]) when it asked
/// (`deflate`) and it's long, else as text.
fn wire(s: &Said, deflate: bool) -> Message {
    match deflate.then(|| s.deflated()).flatten() {
        Some(packed) => Message::Binary(packed.clone()),
        None => Message::Text(s.to_string().into()),
    }
}

/// `s` with what [`wire`] sends this connection made off the async threads: for a greeting's
/// and a reply's text, which is this connection's alone (a long one takes a while to compress).
/// What the hub carries is compressed once for every connection, as it's sent.
async fn compressed(s: Said, deflate: bool) -> Said {
    if !deflate || s.deflate_made() {
        return s;
    }
    tokio::task::spawn_blocking(move || {
        s.deflated();
        s
    })
    .await
    .expect("compressing in memory")
}

/// The `dir` message, for the interface's folder picker: a folder on this
/// computer, its subfolders and its .json files (a Trunk Recorder config to
/// import); "" = the home folder. A path that doesn't exist yet lists the
/// nearest folder above it that does.
pub(crate) fn dir(path: &str) -> ToClient {
    let home = trunk_app::config::home();
    let want = if path.trim().is_empty() { home.clone() } else { PathBuf::from(path.trim()) };
    let mut at = want.as_path();
    while !at.is_dir() {
        match at.parent() {
            Some(p) if !p.as_os_str().is_empty() => at = p,
            _ => {
                at = home.as_path();
                break;
            }
        }
    }
    let at = at.canonicalize().unwrap_or_else(|_| at.to_path_buf());
    let (mut dirs, mut files, mut error) = (vec![], vec![], None);
    match std::fs::read_dir(&at) {
        Ok(rd) => {
            for e in rd.filter_map(|e| e.ok()) {
                let Ok(name) = e.file_name().into_string() else { continue };
                if name.starts_with('.') {
                    continue;
                }
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    dirs.push(name);
                } else if name.to_lowercase().ends_with(".json") {
                    files.push(name);
                }
            }
        }
        Err(e) => error = Some(e.to_string()),
    }
    dirs.sort_by_key(|n| n.to_lowercase());
    files.sort_by_key(|n| n.to_lowercase());
    ToClient::Dir(body(json!({
        "path": at.display().to_string(),
        "parent": at.parent().map(|p| p.display().to_string()),
        "dirs": dirs,
        "files": files,
        "home": home.display().to_string(),
        "sep": std::path::MAIN_SEPARATOR.to_string(),
        "error": error,
    })))
}

/// The `trConfig` message: a Trunk Recorder config.json (the file, or a folder
/// holding one) with every file its systems name (each `…File` key: talkgroups,
/// unit tags, channels), read here so the browser imports them in one go. A
/// name resolves beside the config (as Trunk Recorder run from its folder
/// does), else by its file name there.
pub(crate) fn tr_config(path: &str) -> ToClient {
    let p = PathBuf::from(path.trim());
    let file = if p.is_dir() { p.join("config.json") } else { p };
    let shown = file.display().to_string();
    let fail = |e: String| ToClient::TrConfig(body(json!({ "path": shown, "error": e })));
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) => return fail(format!("Couldn't read {shown}: {e}")),
    };
    let j: Value = match serde_json::from_str(&text) {
        Ok(j) => j,
        Err(e) => return fail(format!("{shown} isn't a Trunk Recorder config: {e}")),
    };
    if !j["systems"].is_array() && !j["sources"].is_array() {
        return fail(format!("{shown} has no systems or sources — is it a Trunk Recorder config?"));
    }
    let dir = file.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut files = serde_json::Map::new();
    for sys in j["systems"].as_array().into_iter().flatten() {
        for (key, value) in sys.as_object().into_iter().flatten() {
            let Some(name) = value.as_str().filter(|n| key.ends_with("File") && !n.is_empty()) else { continue };
            let named = Path::new(name);
            let tries = [if named.is_absolute() { named.to_path_buf() } else { dir.join(named) }, dir.join(named.file_name().unwrap_or_default())];
            // A talkgroup file is small; anything huge is not one.
            let read = tries.iter().find_map(|t| std::fs::metadata(t).ok().filter(|m| m.is_file() && m.len() < 8 << 20).and_then(|_| std::fs::read_to_string(t).ok()));
            if let Some(t) = read {
                files.insert(name.to_string(), Value::String(t));
            }
        }
    }
    ToClient::TrConfig(body(json!({ "path": shown, "text": text, "files": files, "error": null })))
}

/// What a connection is told first, as ordinary messages: how the recorder
/// is now, then `hello` (it's caught up), with its `access` and `user` (who
/// it signed in as). Control access gets what only it does
/// (the radios found, key containers, plugins, interfaces); a listen-only connection
/// gets the config without secrets ([`Out::of`]).
pub(crate) async fn greeting(ctx: &Arc<Ctx>, access: ApiAccess, user: Option<String>) -> Vec<ToClient> {
    let control = access == ApiAccess::Control;
    let ctx2 = ctx.clone();
    let found = tokio::task::spawn_blocking(move || {
        let sources = ctx2.config.lock().unwrap().sources.clone();
        (control.then(|| crate::radio::radios(false, &sources, false)), runtime::history(&ctx2), kept_now(&ctx2), crate::platform::computer_name())
    })
    .await;
    let (radios, history, kept, computer) = found.unwrap_or((None, ToClient::History { entries: Vec::new(), next: None, dropped: Vec::new() }, Vec::new(), String::new()));
    let mut m = greeting_now(ctx, radios, history, kept);
    if control {
        m.push(plugins_list(ctx).await);
        let cfg = ctx.config.lock().unwrap().clone();
        m.push(ctx.interfaces.list(&cfg, &ctx.config_path));
    }
    m.push(ToClient::Hello {
        version: env!("CARGO_PKG_VERSION").into(),
        platform: std::env::consts::OS.into(),
        computer,
        started_at: Some(crate::platform::started_at()),
        api: crate::interfaces::API_VERSION,
        config_path: control.then(|| ctx.config_path.display().to_string()),
        survey_bands: trunk_app::survey::bands_json(),
        capabilities: capabilities(ctx),
        access,
        user,
    });
    m
}

/// What `hello` says the recorder can do: everything, but `calls` and
/// `history` only while the call store is open.
fn capabilities(ctx: &Ctx) -> Vec<trunk_app::protocol::Capability> {
    use trunk_app::protocol::Capability;
    Capability::ALL.iter().copied().filter(|c| match c {
        Capability::Calls => ctx.db.indexes_calls(),
        Capability::History => !ctx.db.is_disabled(),
        _ => true,
    }).collect()
}

/// The greeting's messages from what's kept between runs (the store, or
/// files: so it blocks): each system's talker aliases.
fn kept_now(ctx: &Ctx) -> Vec<ToClient> {
    use crate::kept;
    let config = ctx.config.lock().unwrap().clone();
    config.system_ids().filter_map(|(id, n)| Some(ToClient::Units { system: n.to_string(), csv: kept::read_units(&ctx.db, id)? })).collect()
}

/// A browser's whole list of the system named `system` ([`runtime::set_names`]).
/// None for a name no system has is nothing to do: a browser clears the old
/// name's list after a rename or a removal, and the names went with the id.
fn set_list<R: runtime::NameList>(ctx: &Ctx, system: &str, rows: Vec<R>, from: Option<trunk_core::trunk::Origin>) -> Result<(), String> {
    match runtime::system_named(ctx, system) {
        Ok(id) => runtime::set_names(ctx, id, rows, from),
        Err(_) if rows.is_empty() => Ok(()),
        Err(e) => Err(e),
    }
}

/// The greeting's messages that need nothing found or listed: `radios` (the radios found) for
/// control access only, and with it the key containers; `kept` from [`kept_now`].
pub(crate) fn greeting_now(ctx: &Ctx, radios: Option<ToClient>, history: ToClient, kept: Vec<ToClient>) -> Vec<ToClient> {
    let config = ctx.config.lock().unwrap().clone();
    let mut m = vec![ctx.phase.lock().unwrap().message(), ToClient::Config { config: Box::new(config.clone()), version: ctx.config_version.load(Ordering::SeqCst) }];
    for (id, n) in ctx.names.lock().unwrap().iter() {
        // (A system gone from the config: its names are kept, not shown.)
        let Some((_, system)) = config.system_ids().find(|(i, _)| i == id) else { continue };
        m.push(ToClient::Talkgroups { system: system.to_string(), talkgroups: n.talkgroups.clone() });
        m.push(ToClient::UnitNames { system: system.to_string(), unit_names: n.unit_names.clone() });
    }
    m.extend(kept);
    // Each system's MDC1200 radios, as the registry has them (their IDs shown in hex).
    {
        let radio = ctx.shared.radio.lock().unwrap();
        for (id, system) in config.system_ids() {
            let units = radio.mdc_units(id);
            if !units.is_empty() {
                m.push(ToClient::MdcUnits { system: system.to_string(), units });
            }
        }
    }
    // The codes conventional frequencies carried, and the signals found.
    m.extend(ctx.shared.lists());
    m.push(history);
    let control = radios.is_some();
    m.extend(radios);
    m.push(ctx.survey_last.lock().unwrap().clone().unwrap_or_else(crate::survey::idle));
    m.extend(ctx.tune.last());
    // The dashboard: recent notable events (oldest first), the computer as last sampled.
    m.extend(ctx.shared.recent_events().into_iter().map(|e| ToClient::MonitorEvent(body(e))));
    m.extend(ctx.host_last.lock().unwrap().clone());
    m.extend(ctx.reach_last.lock().unwrap().clone());
    // Key containers waiting for a password, and which are unlocked.
    if control {
        m.push(crate::unlock::status(ctx));
        m.push(crate::radioreference::status(ctx));
    }
    m
}

/// A message as a connection with (or without) control access hears it, if it may.
pub(crate) fn text_for(out: &Out, control: bool) -> Option<&Said> {
    match out {
        Out::Text(s) => Some(s),
        Out::Control(s) => control.then_some(s),
        Out::Split { full, listen } => Some(if control { full } else { listen }),
        Out::Topic { .. } | Out::Audio { .. } | Out::Quit => None,
    }
}

/// What one connection watches ([`trunk_app::stats::Topics`]); counted in
/// the shared tally while it lasts.
struct Subs {
    ctx: Arc<Ctx>,
    topics: std::collections::BTreeSet<String>,
}

impl Subs {
    fn new(ctx: &Arc<Ctx>, topics: std::collections::BTreeSet<String>) -> Subs {
        let mut s = Subs { ctx: ctx.clone(), topics: Default::default() };
        s.set(topics);
        s
    }

    fn set(&mut self, topics: std::collections::BTreeSet<String>) {
        let add: Vec<String> = topics.difference(&self.topics).cloned().collect();
        let remove: Vec<String> = self.topics.difference(&topics).cloned().collect();
        self.ctx.retopic(&add, &remove);
        self.topics = topics;
    }
}

impl Drop for Subs {
    fn drop(&mut self) {
        let all: Vec<String> = self.topics.iter().cloned().collect();
        self.ctx.retopic(&[], &all);
    }
}


/// `statsQuery`: the minute history.
/// `statsQuery`: within what memory keeps (a week with no store; with one,
/// a day and a bit), from memory; further back, the store's hours before the
/// last day and memory's minutes since, added into one grid of whole hours:
/// each answer a few hundred points a series, whatever the span. Blocks: run
/// it under `spawn_blocking`.
pub(crate) fn stats_query(ctx: &Ctx, q: &StatsQuery) -> ToClient {
    use trunk_app::stats::{Bucket, Buckets, Span};
    let now = crate::clock::unix_s() as i64;
    let (from, to) = q.span(now);
    // How far back the history goes: the store's first hour, else memory's first minute.
    let stored = if ctx.db.is_disabled() { None } else { ctx.db.stats_first().unwrap_or_else(|e| {
        log::warn!("Call store: the dashboard's history not read ({e})");
        None
    }) };
    let h = ctx.series.lock().unwrap();
    let since = stored.into_iter().chain(h.first()).min();
    let kept = h.cap_minutes() as i64 * 60;
    if ctx.db.is_disabled() || from >= now - kept + 60 {
        return q.answer(&h, now, h.loading, since);
    }
    let (patterns, loading) = (q.patterns(), h.loading);
    let span = Span::of(from, to, q.points, 60);
    // (On the hour, at least two hours inside what memory keeps.)
    let split = (now - kept + 2 * 3600).div_euclid(3600) * 3600 + 3600;
    let mut b = Buckets::new();
    h.fill(&patterns, &span, split.div_euclid(60), &mut b);
    drop(h);
    let hours = crate::db::store::HoursQuery { patterns: &patterns, span, from: span.m0 * 60, before: split };
    match ctx.db.stats_hours(&hours) {
        Ok(rows) => {
            for (k, i, h) in rows {
                if let Some(i) = usize::try_from(i).ok().filter(|i| *i < span.n) {
                    b.entry(k).or_insert_with(|| vec![Bucket::default(); span.n])[i].add(h.sum, h.n, h.lo, h.hi);
                }
            }
        }
        Err(e) => log::warn!("Call store: the dashboard's history not read ({e})"),
    }
    q.result(from, to, loading, since, span.answer(b))
}

/// `radioQuery`: the registry, with talkgroup names from the config and radio names as saved.
pub(crate) fn radio_query(ctx: &Ctx, q: &Body) -> ToClient {
    ctx.shared.radio_query(&Value::Object(q.clone()), crate::clock::unix_s() as i64)
}

/// How long a connection may take to take one message. One that doesn't
/// read (a tab frozen in the background) is closed rather than waited on, and
/// gets everything afresh when it reconnects.
const SEND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// A plugin's button waits this long for its answer (the browser's `ask` gives up at 20 s).
const PLUGIN_ACTION_WAIT: std::time::Duration = std::time::Duration::from_secs(15);

/// One message to a connection, within [`SEND_TIMEOUT`]: false when it's
/// gone or isn't reading, and is to be dropped.
async fn send(socket: &mut WebSocket, m: Message) -> bool {
    matches!(tokio::time::timeout(SEND_TIMEOUT, socket.send(m)).await, Ok(Ok(())))
}

/// Close a connection, saying why: the close frame's code and reason ([`Closing`]).
async fn close(socket: &mut WebSocket, why: Closing) {
    send(socket, Message::Close(Some(CloseFrame { code: why.code(), reason: why.reason().into() }))).await;
}

/// One WebSocket, with the access `caller` had when it connected. Once that
/// changes (the config's interfaces or users did), or what it signed in
/// with expires (a session's cookie, Cloudflare's token: [`Who::until`]),
/// it's closed: it reconnects, and is greeted afresh with what it has now.
async fn session(ctx: Arc<Ctx>, mut socket: WebSocket, caller: Caller, deflate: bool) {
    let mut rx = ctx.hub.subscribe();
    let Some(access) = caller.access(&ctx) else {
        close(&mut socket, Closing::Refused).await;
        return;
    };
    let control = access == ApiAccess::Control;
    for m in greeting(&ctx, access, caller.who.user().map(str::to_string)).await {
        let out = Out::of(&m);
        let Some(text) = text_for(&out, control) else { continue };
        let text = compressed(Said::from(text.to_string()), deflate).await;
        if !send(&mut socket, wire(&text, deflate)).await {
            return;
        }
    }
    // An interface's connections close when it's no longer served on its port.
    let mut stop = match &caller.door {
        Door::Interface { stop, .. } => Some(stop.clone()),
        Door::Builtin => None,
    };
    // Live audio: off until the browser asks; optionally one system and/or talkgroup only.
    let mut listen: Option<Listen> = None;
    let mut subs = Subs::new(&ctx, Default::default());
    // Its user signed out everywhere: no config changes, so told of it here.
    let mut signed_out = ctx.sessions.state.changes();
    loop {
        tokio::select! {
            msg = rx.recv() => match msg {
                Ok(out) => {
                    let m = match &*out {
                        // The config changed: so may this connection's access.
                        Out::Split { .. } if caller.access(&ctx) != Some(access) => {
                            close(&mut socket, Closing::Access).await;
                            return;
                        }
                        Out::Topic { topic, text } if subs.topics.contains(topic) => wire(text, deflate),
                        Out::Topic { .. } => continue,
                        Out::Audio { short_name, tg, frame, opus, voice } => match &listen {
                            Some(l) if l.wants(short_name, *tg) => {
                                if let (Some(_), Some(v)) = (&l.voice, voice)
                                    && !send(&mut socket, wire(v, deflate)).await
                                {
                                    close(&mut socket, Closing::Behind).await;
                                    return;
                                }
                                match l.audio_for(frame, opus.as_deref()) {
                                    Some(bytes) => Message::Binary(bytes.to_vec().into()),
                                    None => continue,
                                }
                            }
                            _ => continue,
                        },
                        // After whatever came before it: the close says why.
                        Out::Quit => {
                            close(&mut socket, Closing::Quit).await;
                            return;
                        }
                        out => match text_for(out, control) {
                            Some(text) => wire(text, deflate),
                            None => continue,
                        },
                    };
                    if !send(&mut socket, m).await {
                        close(&mut socket, Closing::Behind).await;
                        return;
                    }
                }
                // It fell behind and missed messages: what it shows is no
                // longer so. Closed, it reconnects and is greeted afresh.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    close(&mut socket, Closing::Behind).await;
                    return;
                }
                Err(_) => return,
            },
            _ = async {
                match stop.as_mut() {
                    Some(s) => drop(s.wait_for(|stopped| *stopped).await),
                    None => std::future::pending().await,
                }
            } => {
                close(&mut socket, Closing::Unserved).await;
                return;
            },
            _ = expiry(caller.who.until()) => {
                close(&mut socket, Closing::Access).await;
                return;
            },
            Ok(()) = signed_out.changed() => {
                if caller.access(&ctx) != Some(access) {
                    close(&mut socket, Closing::Access).await;
                    return;
                }
            },
            msg = socket.recv() => match msg {
                Some(Ok(Message::Text(t))) => {
                    // As it is now, not as the last config message this connection saw.
                    if caller.access(&ctx) != Some(access) {
                        close(&mut socket, Closing::Access).await;
                        return;
                    }
                    let reply = match Command::parse(&t) {
                        // (An app does what its user may, but for who signs in: that's a person's.)
                        Ok(c) if matches!(caller.who, Who::App { .. }) && access >= c.needs() && access::app::changes_sign_in(&ctx.config.lock().unwrap(), &c) => {
                            Some(ToClient::error(format!("An app's token doesn't change who signs in (\"{}\"): that's done signed in on the recorder's own page.", c.kind())))
                        }
                        Ok(c) if access >= c.needs() => {
                            // (Who changed what: by its kind alone, never what it carries.)
                            match (&caller.who, c.needs()) {
                                (Who::User { name, .. }, ApiAccess::Control) => log::info!("User {name}: {}", c.kind()),
                                (Who::Proxy { user, .. }, ApiAccess::Control) => log::info!("User {user} (by the proxy): {}", c.kind()),
                                (Who::App { user, name, .. }, ApiAccess::Control) => log::info!("User {user} (app \"{name}\"): {}", c.kind()),
                                _ => {}
                            }
                            // (Passkeys removed by an edit of the config: whose, and by whom, signed in how.)
                            let before = matches!(c, Command::SetConfig { .. }).then(|| ctx.config.lock().unwrap().server.auth.clone());
                            let reply = command(&ctx, c, &mut listen, &mut subs).await;
                            if let Some(before) = before {
                                let auth = ctx.config.lock().unwrap().server.auth.clone();
                                for (user, name) in passkey::removed(&before, &auth) {
                                    let by = caller.who.user().filter(|u| *u != user);
                                    log::info!("{}", access::Logged::PasskeyRemoved { user: &user, passkey: &name, by, how: caller.who.how(&before) });
                                }
                            }
                            reply
                        }
                        Ok(c) => Some(ToClient::error(access::refusal(&ctx, &caller, c.kind()))),
                        Err(e) => Some(ToClient::error(e)),
                    };
                    if let Some(reply) = reply {
                        let reply = compressed(Said::from(reply.to_json()), deflate).await;
                        if !send(&mut socket, wire(&reply, deflate)).await {
                            return;
                        }
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                _ => {}
            },
        }
    }
}

/// Until `until` (Unix s) has passed; None: never.
async fn expiry(until: Option<u64>) {
    match until {
        Some(t) => tokio::time::sleep(std::time::Duration::from_secs(t.saturating_sub(crate::clock::unix_s() as u64))).await,
        None => std::future::pending().await,
    }
}

/// Change the config on the recorder's side (a plugin added or removed, a
/// call sign heard, a gain tuned): committed as a browser's edit is
/// ([`commit_config`]); one that can't be saved is told to every browser.
/// Err: the change isn't accepted (nothing changed).
pub(crate) fn edit_config(ctx: &Ctx, f: impl FnOnce(&mut Config)) -> Result<(), String> {
    if let Some(why) = commit_config(ctx, None, f)?.unsaved {
        publish(&ctx.hub, ToClient::save_error(why));
    }
    Ok(())
}

/// What [`commit_config`] did: the config's version now, and why it isn't saved if it isn't
/// (it is the one running all the same).
pub(crate) struct Committed {
    pub version: u64,
    pub unsaved: Option<String>,
}

/// The one way a config changes while running, whoever changes it (a browser's `setConfig`, the
/// recorder's own [`edit_config`]): `edit` made of the config as it is (a change of version
/// `expect`, when said: another's since isn't lost), [`accept`]ed, saved, told to every browser
/// ([`Ctx::config_changed`]) and applied ([`apply_config`]). A save that fails doesn't stop it: the new config is
/// the one that runs, and `unsaved` says why it isn't kept. Err: the change isn't accepted.
/// Blocks (plugins may restart, files are read and written): not from async code.
pub(crate) fn commit_config(ctx: &Ctx, expect: Option<u64>, edit: impl FnOnce(&mut Config)) -> Result<Committed, String> {
    let mut cur = ctx.config.lock().unwrap();
    let at = ctx.config_version.load(Ordering::SeqCst);
    if expect.is_some_and(|v| v != at) {
        return Err("The config was changed elsewhere meanwhile, so this edit wasn't saved: here it is as it is now.".into());
    }
    let mut new = cur.clone();
    edit(&mut new);
    if new == *cur {
        return Ok(Committed { version: at, unsaved: None });
    }
    if let Some(why) = accept(&mut new, Some(&cur), &ctx.config_path, ctx.db.first_free_system_id()).into_iter().next() {
        return Err(why);
    }
    let unsaved = new.save(&ctx.config_path).err().map(|e| format!("Couldn't save the config: {e}. It runs as edited, but is as it was when Trunk Recorder Pro next starts."));
    let old = std::mem::replace(&mut *cur, new.clone());
    let version = ctx.config_changed(&cur);
    drop(cur);
    apply_config(ctx, &old, &new);
    Ok(Committed { version, unsaved })
}

/// The one way a config comes in, whichever way (read at startup, a browser's edit, the
/// recorder's own): made right, then judged. It is made right for what it runs in: new
/// systems numbered above every one the call store keeps anything for (one restored from before
/// a system was removed would give that system's id, and its calls, again; `floor`), a conventional
/// system's linked channel file read again (a spreadsheet may have changed it), interfaces without
/// a port given one, each number held to its range. What's wrong with it then, that
/// `cur` (the config it changes) hadn't (all of it: None, at startup, where it can only be said): its recording rules,
/// how people sign in, its HTTPS files, its systems' names. Whoever changes it refuses what this says.
pub(crate) fn accept(new: &mut Config, cur: Option<&Config>, config_path: &Path, floor: u32) -> Vec<String> {
    if new.keep_ids_from(floor) {
        log::info!("{}: new systems are numbered from {floor}, above those the call store keeps", config_path.display());
        new.numbered = true;
    }
    new.load_channel_files(config_path);
    new.server.assign_ports();
    new.drop_gone_copies();
    hold_to_limits(new, config_path);
    let had = cur.map(|c| problems(c, config_path)).unwrap_or_default();
    let mut found = problems(new, config_path);
    found.retain(|p| !had.contains(p));
    found
}

/// `cfg`'s numbers held to their ranges ([`Config::hold_to_limits`]), each one held said in the log. The
/// config an edit changes was held when it came in, so an edit says only what it brings.
pub(crate) fn hold_to_limits(cfg: &mut Config, config_path: &Path) {
    for line in cfg.hold_to_limits() {
        log::warn!("{}: {line}", config_path.display());
    }
}

/// What's wrong with `cfg` that a recording can't make up for ([`accept`]), in the order it's said.
fn problems(cfg: &Config, config_path: &Path) -> Vec<String> {
    let rules = crate::iq_rules::check_all(&cfg.diagnostics).err();
    let signing_in = cfg.server.auth.problem().map(|why| format!("Signing in: {why}"));
    rules.into_iter().chain(signing_in).chain(crate::tls::problem(cfg, config_path)).chain(cfg.name_problem()).collect()
}

/// The config, saved and told ([`Ctx::config_changed`]), went from `old` to
/// `new`: what takes it at once does. The one way a change is applied,
/// whoever made it ([`commit_config`]).
/// Blocks (plugins may restart): not from async code.
pub(crate) fn apply_config(ctx: &Ctx, old: &crate::config::Config, new: &crate::config::Config) {
    if old.log != new.log {
        crate::logging::configure(&new.log, ctx.config_path.parent().unwrap_or(std::path::Path::new(".")));
    }
    if old.keys != new.keys || old.systems != new.systems || old.conventional != new.conventional {
        crate::unlock::config_changed(ctx, new);
    }
    // A new recordings folder, or new folders in it calls go to: checked at once (made, if not there), and said if they can't take calls.
    ctx.folders.follow(new);
    // A radio on the network named anew: asked what it is (its model, rates and gains), in the background, and the
    // list of radios sent again, as a search would (Setup shows them; nothing else asks).
    let network = |c: &crate::config::Config| c.sources.iter().filter_map(crate::radio::on_network).map(|n| (n.kind, n.server.to_lowercase())).collect::<Vec<_>>();
    if network(old) != network(new) {
        let (hub, sources) = (ctx.hub.clone(), new.sources.clone());
        std::thread::spawn(move || crate::runtime::publish(&hub, crate::radio::radios(false, &sources, true)));
    }
    // What a system deleted had taken from RadioReference goes with it.
    ctx.radioreference.forget_removed(&ctx.db, new);
    // Their delays apply at once, to what's waiting too (no restart).
    ctx.plugins.set_delays(new);
    // Sharing switched on or off (or what it uses changed, like licenses): at once too.
    for sys in &new.systems {
        if old.systems.iter().find(|o| o.id == sys.id) != Some(sys) {
            ctx.tell_engine(crate::runtime::EngineCmd::ShareSystem(sys.clone()));
        }
    }
    // A radio's gain changed while recording: it takes it now (the ones that can), the
    // rest at the next start, which the log says; the banner says whether a restart waits.
    for (i, g) in ctx.live_sources(old, new) {
        // A radio whose gain is being tuned: the edit wins.
        ctx.tune.edited(ctx, &new.sources[i]);
        if let Some(g) = g {
            log::info!("{}: gain changed while recording, applied now: {g}", new.sources[i].title(i));
        } else {
            log::info!("{}: changed while recording; the change applies when recording starts next (Stop, then Start)", new.sources[i].title(i));
        }
    }
    // A system switched on or off while recording: it stops or starts now, the others recording on.
    ctx.live_systems(old, new);
    ctx.restart_check(new);
    // Announced on the local network or not, by another name, with another host name: at once.
    if (&old.server.advertise, &old.server.name, &old.server.hostname) != (&new.server.advertise, &new.server.name, &new.server.hostname) {
        ctx.announce();
    }
    // Interfaces turned on or off, moved, added: served so at once.
    if old.server.interfaces != new.server.interfaces {
        ctx.interfaces_due.notify_one();
    }
    // Plugins' settings changed while recording: sent to those that take them as
    // they run, else they restart with them.
    ctx.plugins.apply(old, new);
}

fn void<T>(_: T) {}

/// System `system` (by short name, trunked or conventional) switched on or off, as Setup's switch
/// does: saved, and while recording, stopped or started at once ([`apply_config`]).
/// The `plugins` message (asking plugins who they are can take a moment).
async fn plugins_list(ctx: &Arc<Ctx>) -> ToClient {
    let ctx2 = ctx.clone();
    tokio::task::spawn_blocking(move || {
        let cfg = ctx2.config.lock().unwrap().clone();
        ctx2.plugins.list(&cfg)
    })
    .await
    .unwrap_or_else(|e| ToClient::error(e.to_string()))
}

/// What live audio a connection asked for: calls matching any of its filters (a system's, by short
/// name, whichever of its sites a call plays from, and / or a talkgroup's), or everything.
struct Listen {
    filters: Vec<ListenFilter>,
    /// The audio: PCM (type 2), or Opus (type 3) with `opus`.
    audio: bool,
    /// The vocoder frames (`voice` messages): watched as topic `voice`, so
    /// they're built while it lasts.
    voice: Option<Subs>,
    /// The audio is wanted as Opus: known while it lasts, with its filters, so only the calls it wants are
    /// encoded ([`crate::opus_live`]). A call that isn't encoded (too many at once) is sent as PCM.
    opus: Option<crate::opus_live::Listener>,
}

impl Listen {
    fn wants(&self, short_name: &str, tg: u32) -> bool {
        ListenFilter::wanted(&self.filters, short_name, tg)
    }

    /// What to send this connection of a chunk it wants: `frame` (PCM), or `opus` (as [`Out::Audio`] has it)
    /// to one that asked for Opus and was made it; nothing when it doesn't want audio, or the chunk isn't
    /// yet a whole packet. A chunk that wasn't encoded goes as PCM to all, so a client handles both for every call.
    fn audio_for<'a>(&self, frame: &'a [u8], opus: Option<&'a [u8]>) -> Option<&'a [u8]> {
        if !self.audio {
            return None;
        }
        match (&self.opus, opus) {
            (Some(_), Some([])) => None,
            (Some(_), Some(o)) => Some(o),
            _ => Some(frame),
        }
    }

    /// `listen on` as asked: Opus only when the codec is the one named (`opus`; any other, PCM) and the audio is wanted.
    fn of(ctx: &Arc<Ctx>, filters: Vec<ListenFilter>, audio: bool, voice: bool, codec: Option<&str>) -> Listen {
        Listen {
            opus: (audio && codec == Some("opus")).then(|| crate::opus_live::Listener::new(ctx, filters.clone())),
            filters,
            audio,
            voice: voice.then(|| Subs::new(ctx, ["voice".to_string()].into())),
        }
    }
}

/// `msg` as an error message, if there is one.
fn failed(msg: Result<(), String>) -> Option<ToClient> {
    msg.err().map(ToClient::error)
}

/// Do what a connection asked (its access allows it); its answer, if any, is for it alone.
async fn command(ctx: &Arc<Ctx>, cmd: Command, listen: &mut Option<Listen>, subs: &mut Subs) -> Option<ToClient> {
    match cmd {
        // What this connection watches: costly messages (waterfalls, the
        // control channel log, detail views) only go to those that ask.
        Command::Subscribe { topics } => {
            subs.set(topics.into_iter().take(64).collect());
            Some(ToClient::Subscribed { topics: subs.topics.iter().cloned().collect() })
        }
        Command::StatsQuery(q) => {
            let ctx2 = ctx.clone();
            tokio::task::spawn_blocking(move || stats_query(&ctx2, &q)).await.ok()
        }
        // (Answered to this connection alone, once the plugin says how it went.)
        Command::PluginAction { id, plugin, action, value } => {
            let host = ctx.plugins.host();
            let answer = tokio::task::spawn_blocking(move || host.ok_or("It isn't running: plugins run while recording".to_string())?.action(&plugin, action, value, PLUGIN_ACTION_WAIT))
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
            let (ok, message) = answer.unwrap_or_else(|e| (false, e));
            Some(ToClient::PluginActionResult { id, ok, message })
        }
        Command::RadioQuery(q) => {
            let ctx2 = ctx.clone();
            tokio::task::spawn_blocking(move || radio_query(&ctx2, &q)).await.ok()
        }
        Command::CallsQuery { id, query } => {
            let ctx2 = ctx.clone();
            tokio::task::spawn_blocking(move || runtime::calls_query(&ctx2, id, &query)).await.ok()
        }
        Command::SetConfig { config, version } => {
            let ctx2 = ctx.clone();
            let done = tokio::task::spawn_blocking(move || match Config::from_value(config) {
                Ok(c) => commit_config(&ctx2, Some(version), |cur| *cur = c),
                Err(e) => Err(format!("Bad config: {e}")),
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
            Some(match done {
                Ok(c) => ToClient::ConfigSaved { version: c.version, error: c.unsaved },
                Err(error) => ToClient::ConfigSaved { version: ctx.config_version.load(Ordering::SeqCst), error: Some(error) },
            })
        }
        // (Written beside the config; a recording takes it at once.)
        // (Off the async workers: the store's queue can be full, and the edit holds the talkgroups' lock while it hands over.)
        Command::SetTalkgroups { system, talkgroups, from } => {
            let ctx2 = ctx.clone();
            failed(tokio::task::spawn_blocking(move || set_list(&ctx2, &system, talkgroups, from)).await.unwrap_or_else(|e| Err(e.to_string())))
        }
        Command::SetUnitNames { system, unit_names, from } => {
            let ctx2 = ctx.clone();
            failed(tokio::task::spawn_blocking(move || set_list(&ctx2, &system, unit_names, from)).await.unwrap_or_else(|e| Err(e.to_string())))
        }
        Command::SetUnitName { system, unit, name } => {
            let ctx2 = ctx.clone();
            failed(tokio::task::spawn_blocking(move || runtime::set_unit_name(&ctx2, runtime::system_named(&ctx2, &system)?, unit, name)).await.unwrap_or_else(|e| Err(e.to_string())))
        }
        // (Captures read and write the disk: off the async workers.)
        Command::IqCaptures { id } => {
            let ctx2 = ctx.clone();
            tokio::task::spawn_blocking(move || crate::iq_capture::listing(&ctx2, id, None)).await.ok()
        }
        Command::IqCaptureStart { id, seconds, note, what, problem } => {
            let ctx2 = ctx.clone();
            tokio::task::spawn_blocking(move || {
                let error = crate::iq_capture::start(&ctx2, what, seconds, &note, problem).err();
                crate::iq_capture::listing(&ctx2, id, error)
            })
            .await
            .ok()
        }
        Command::IqCaptureReview { id, name } => {
            let ctx2 = ctx.clone();
            tokio::task::spawn_blocking(move || crate::iq_capture::review(&ctx2, id, &name)).await.ok()
        }
        Command::IqCaptureSend { id, name } => {
            let ctx2 = ctx.clone();
            tokio::task::spawn_blocking(move || {
                let error = crate::iq_capture::send(&ctx2, &name).err();
                crate::iq_capture::listing(&ctx2, id, error)
            })
            .await
            .ok()
        }
        Command::IqCaptureWithdraw { id, name } => {
            let ctx2 = ctx.clone();
            tokio::task::spawn_blocking(move || {
                let error = crate::iq_capture::withdraw(&ctx2, &name).err();
                crate::iq_capture::listing(&ctx2, id, error)
            })
            .await
            .ok()
        }
        Command::IqRuleCheck { id, rule } => Some(ToClient::IqRuleChecked {
            id,
            error: serde_json::from_value::<trunk_app::config::CaptureRule>(rule).map_err(|e| e.to_string()).and_then(|r| crate::iq_rules::check(&r)).err(),
        }),
        Command::IqCaptureCancel { id, key } => {
            crate::iq_capture::cancel(&ctx, key);
            Some(crate::iq_capture::listing(&ctx, id, None))
        }
        Command::IqCaptureDelete { id, name } => {
            let ctx2 = ctx.clone();
            tokio::task::spawn_blocking(move || {
                let error = crate::iq_capture::delete(&ctx2, &name).err();
                crate::iq_capture::listing(&ctx2, id, error)
            })
            .await
            .ok()
        }
        // (Counting and deleting read and write the store: off the async workers.)
        Command::DataSummary { id } => {
            let ctx2 = ctx.clone();
            tokio::task::spawn_blocking(move || crate::data::summary(&ctx2, id)).await.ok()
        }
        Command::DeleteData { id, kinds, system } => {
            let ctx2 = ctx.clone();
            tokio::task::spawn_blocking(move || crate::data::delete(&ctx2, id, &kinds, system)).await.ok()
        }
        Command::CompactData { id } => {
            let ctx2 = ctx.clone();
            tokio::task::spawn_blocking(move || crate::data::compact(&ctx2, id)).await.ok()
        }
        Command::SetTalkgroup { system, talkgroup, edit } => {
            let ctx2 = ctx.clone();
            failed(tokio::task::spawn_blocking(move || runtime::set_talkgroup(&ctx2, runtime::system_named(&ctx2, &system)?, talkgroup, edit)).await.unwrap_or_else(|e| Err(e.to_string())))
        }
        // A key container with no passwordFile, unlocked with a password typed in, or locked again
        // (docs/configuration/systems.md). The password is never kept.
        Command::UnlockKeys { source, password } => {
            let (ctx2, password) = (ctx.clone(), zeroize::Zeroizing::new(password));
            let r = tokio::task::spawn_blocking(move || crate::unlock::unlock(&ctx2, &source, &password)).await.unwrap_or_else(|e| Err(e.to_string()));
            failed(r)
        }
        Command::LockKeys { source } => {
            crate::unlock::lock(ctx, &source);
            None
        }
        // Link conventional system `index`'s channels to a CSV (created from
        // its list if new), reload it (the same path again), or unlink ("").
        Command::ChannelFile { index, path } => {
            let mut r = Ok(());
            // (A failed link that left the channels unlinked is no edit.)
            let saved = edit_config(&ctx, |c| {
                let before = c.clone();
                r = c.link_channel_file(index, &ctx.config_path, &path);
                if r.is_err() && c.conventional.get(index).is_none_or(|x| x.channel_file.is_empty()) {
                    *c = before;
                }
            });
            if let Err(e) = saved {
                return Some(ToClient::save_error(e));
            }
            failed(r)
        }
        Command::UndoRestart => {
            // (The run's config taken first: `run` is never held while another lock is.)
            let Some(run) = ctx.run.lock().unwrap().clone() else { return Some(ToClient::error("Not recording: nothing waits for a restart.")) };
            let ctx2 = ctx.clone();
            let saved = tokio::task::spawn_blocking(move || edit_config(&ctx2, |c| *c = c.live_parts(&run))).await.unwrap_or_else(|e| Err(e.to_string()));
            saved.err().map(ToClient::save_error)
        }
        Command::Start => {
            let ctx2 = ctx.clone();
            tokio::task::spawn_blocking(move || ctx2.begin_recording()).await.ok().and_then(Result::err).map(ToClient::error)
        }
        Command::Stop => {
            let ctx2 = ctx.clone();
            let _ = tokio::task::spawn_blocking(move || ctx2.stop_recording()).await;
            None
        }
        c @ (Command::ListRadios | Command::FindRadios) => {
            let sources = ctx.config.lock().unwrap().sources.clone();
            let search = matches!(c, Command::FindRadios);
            tokio::task::spawn_blocking(move || crate::radio::radios(search, &sources, search)).await.ok()
        }
        Command::Quit => {
            let ctx2 = ctx.clone();
            let _ = tokio::task::spawn_blocking(move || ctx2.stop_survey()).await;
            ctx.quit.notify_one();
            None
        }
        Command::SurveyStart(b) => {
            let cfg = ctx.config.lock().unwrap().clone();
            let req = trunk_app::survey::Request::from_json(&Value::Object(b));
            let ctx2 = ctx.clone();
            tokio::task::spawn_blocking(move || ctx2.begin_survey(cfg, req)).await.ok().and_then(Result::err).map(ToClient::error)
        }
        // (Behind the lifecycle lock, which a start or stop may hold for seconds.)
        Command::SurveyListen { freq_hz } => {
            let ctx2 = ctx.clone();
            let _ = tokio::task::spawn_blocking(move || ctx2.survey_send(crate::survey::UserCmd::Listen(freq_hz))).await;
            None
        }
        Command::SurveyRescan => {
            let ctx2 = ctx.clone();
            let _ = tokio::task::spawn_blocking(move || ctx2.survey_send(crate::survey::UserCmd::Rescan)).await;
            None
        }
        Command::FoundIgnore { freq_hz, ignore } => {
            if !ctx.shared.found.lock().unwrap().ignore(freq_hz, ignore) {
                return Some(ToClient::error("That signal is no longer on the list."));
            }
            ctx.shared.changed_lists().for_each(|m| runtime::publish(&ctx.hub, m));
            runtime::save_lists(ctx);
            None
        }
        // (The request takes up to 15 s: off the connection's task.)
        Command::LicenseQuery { id, lat, lon, radius_m, signals } => {
            let api_base = ctx.config.lock().unwrap().server.trp_api_base().to_string();
            let answer = tokio::task::spawn_blocking(move || trunk_app::licenses::request(lat, lon, radius_m, &signals).and_then(|req| crate::licenses::identify(&api_base, &req)))
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
            Some(match answer {
                Ok(v) => ToClient::LicenseResult { id, results: v["results"].as_array().cloned().unwrap_or_default(), error: None },
                Err(e) => ToClient::LicenseResult { id, results: vec![], error: Some(e) },
            })
        }
        Command::CallSignQuery { id, call_signs } => {
            let api_base = ctx.config.lock().unwrap().server.trp_api_base().to_string();
            let mut calls: Vec<String> = call_signs.iter().map(|c| c.trim().to_uppercase()).filter(|c| crate::config::plausible_call_sign(c)).collect();
            calls.sort();
            calls.dedup();
            calls.truncate(64);
            if calls.is_empty() {
                return Some(ToClient::CallSignResult { id, results: vec![], error: Some("No call signs to look up.".into()) });
            }
            let answer = tokio::task::spawn_blocking(move || crate::licenses::call_signs(&api_base, &calls)).await.unwrap_or_else(|e| Err(e.to_string()));
            Some(match answer {
                Ok(v) => ToClient::CallSignResult { id, results: v["results"].as_array().cloned().unwrap_or_default(), error: None },
                Err(e) => ToClient::CallSignResult { id, results: vec![], error: Some(e) },
            })
        }
        // RadioReference (radioreference.rs): its requests take seconds, off the connection's task.
        // The password goes no further than the login file.
        Command::RadioReferenceSignIn { id, username, password, app_key } => {
            let (ctx2, password) = (ctx.clone(), zeroize::Zeroizing::new(password));
            let r = tokio::task::spawn_blocking(move || crate::radioreference::sign_in(&ctx2, &username, &password, &app_key)).await.unwrap_or_else(|e| Err(e.to_string()));
            Some(ToClient::RadioReferenceDone { id, error: r.err() })
        }
        Command::RadioReferenceSignOut { id } => Some(ToClient::RadioReferenceDone { id, error: crate::radioreference::sign_out(ctx).err() }),
        Command::RadioReferenceFind { id, sys_id } => {
            let r = tokio::task::spawn_blocking(move || crate::radioreference::find(sys_id)).await.unwrap_or_else(|e| Err(e.to_string()));
            Some(match r {
                Ok(systems) => ToClient::RadioReferenceFound { id, systems, error: None },
                Err(e) => ToClient::RadioReferenceFound { id, systems: vec![], error: Some(e) },
            })
        }
        Command::RadioReferenceSystem { id, sid } => {
            let r = tokio::task::spawn_blocking(move || crate::radioreference::to_add(sid)).await.unwrap_or_else(|e| Err(e.to_string()));
            Some(match r {
                Ok(s) => ToClient::RadioReferenceSystem { id, system: Some(Box::new(s)), error: None },
                Err(e) => ToClient::RadioReferenceSystem { id, system: None, error: Some(e) },
            })
        }
        Command::RadioReferencePreview { id, system, sid } => {
            let ctx2 = ctx.clone();
            let r = tokio::task::spawn_blocking(move || crate::radioreference::preview(&ctx2, system, sid)).await.unwrap_or_else(|e| Err(e.to_string()));
            Some(match r {
                Ok(p) => ToClient::RadioReferencePreview { id, preview: Some(Box::new(p)), error: None },
                Err(e) => ToClient::RadioReferencePreview { id, preview: None, error: Some(e) },
            })
        }
        Command::RadioReferenceUpdate { id, system, sid } => {
            let ctx2 = ctx.clone();
            let r = tokio::task::spawn_blocking(move || crate::radioreference::update(&ctx2, system, &Link::System(sid))).await.unwrap_or_else(|e| Err(e.to_string()));
            Some(ToClient::RadioReferenceDone { id, error: r.err() })
        }
        Command::RadioReferenceChannels { id, system, subcats } => {
            let ctx2 = ctx.clone();
            let r = tokio::task::spawn_blocking(move || crate::radioreference::update(&ctx2, system, &Link::Subcats(subcats))).await.unwrap_or_else(|e| Err(e.to_string()));
            Some(ToClient::RadioReferenceDone { id, error: r.err() })
        }
        // (The plan asks the engine for its sites: off the async workers.)
        Command::TuneGain(req) => {
            let ctx2 = ctx.clone();
            match tokio::task::spawn_blocking(move || crate::tune::start(&ctx2, req)).await {
                Ok(Ok(reply)) => reply,
                Ok(Err(e)) => Some(ToClient::error(e)),
                Err(e) => Some(ToClient::error(e.to_string())),
            }
        }
        Command::TuneStop => {
            ctx.tune.stop("asked to stop");
            None
        }
        // A system's switch, from the dashboard or another interface: while recording it stops or
        // starts at once, the others recording on ([`Ctx::live_systems`], by way of the config edit).
        Command::SetSystemEnabled { system, enabled } => {
            let ctx = ctx.clone();
            failed(tokio::task::spawn_blocking(move || ctx.switch_system(system, enabled)).await.unwrap_or_else(|e| Err(e.to_string())))
        }
        Command::ReleaseRadio { source } => failed(ctx.release_radio(source, true)),
        Command::ResumeRadio { source } => failed(ctx.release_radio(source, false)),
        Command::SurveyStop => {
            let ctx2 = ctx.clone();
            let _ = tokio::task::spawn_blocking(move || ctx2.stop_survey()).await;
            None
        }
        // A moment with the radio alone (nothing may start meanwhile); the answer is this connection's.
        Command::ProfileSource(b) => {
            let cfg = ctx.config.lock().unwrap().clone();
            let req = trunk_app::profile::Request::from_json(&Value::Object(b));
            let ctx2 = ctx.clone();
            let answer = tokio::task::spawn_blocking(move || {
                let source = req.source;
                ctx2.with_radios("profiling", || crate::profile::run(&cfg, &req)).map(|r| r.unwrap_or_else(|e| trunk_app::profile::error_json(source, &e)))
            })
            .await
            .ok()
            .flatten();
            answer.map(|v| ToClient::SourceProfile(body(v)))
        }
        Command::ReadTrConfig { path } => tokio::task::spawn_blocking(move || tr_config(&path)).await.ok(),
        Command::ListDir { path } => tokio::task::spawn_blocking(move || dir(&path)).await.ok(),
        Command::Plugins => Some(plugins_list(ctx).await),
        Command::Store { kind, refresh } => {
            let ctx2 = ctx.clone();
            tokio::task::spawn_blocking(move || match kind {
                StoreKind::Plugin => ctx2.plugins.store(refresh),
                StoreKind::Interface => ctx2.interfaces.store(refresh),
            })
            .await
            .ok()
        }
        // In the background: it takes a while, and this connection should
        // hear how it goes (installProgress), as everyone does. An update of
        // a running plugin restarts it with the new version; a new interface
        // is served at once, on a port of its own, with the access its
        // listing asks.
        Command::Install { kind: StoreKind::Plugin, what } => {
            let ctx2 = ctx.clone();
            tokio::spawn(async move {
                let ctx3 = ctx2.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    let cfg = ctx3.config.lock().unwrap().clone();
                    ctx3.plugins.install(&what, &cfg, &crate::store::announce(&ctx3.hub, StoreKind::Plugin));
                    let cfg = ctx3.config.lock().unwrap().clone();
                    ctx3.plugins.reload(&cfg);
                })
                .await;
                publish(&ctx2.hub, plugins_list(&ctx2).await);
            });
            None
        }
        Command::Install { kind: StoreKind::Interface, what } => {
            let ctx2 = ctx.clone();
            tokio::spawn(async move {
                let ctx3 = ctx2.clone();
                let r = tokio::task::spawn_blocking(move || {
                    let cfg = ctx3.config.lock().unwrap().clone();
                    let done = ctx3.interfaces.install(&what, &cfg, &crate::store::announce(&ctx3.hub, StoreKind::Interface))?;
                    let taken = ctx3.interfaces.taken();
                    edit_config(&ctx3, |c| done.apply(c, &taken)).err()
                })
                .await;
                if let Ok(Some(e)) = r {
                    publish(&ctx2.hub, ToClient::save_error(e));
                }
                crate::interfaces::serve::reconcile(ctx2).await;
            });
            None
        }
        Command::AddPlugin { path } => {
            let ctx2 = ctx.clone();
            let r = tokio::task::spawn_blocking(move || {
                let cfg = ctx2.config.lock().unwrap().clone();
                let (id, path, notice) = ctx2.plugins.add(&path, &cfg)?;
                // A rebuilt copy of one that's on (the config doesn't change): it restarts with it.
                if cfg.plugins.get(&id).is_some_and(|p| p.enabled() && Path::new(&p.path) == path) {
                    ctx2.plugins.reload(&cfg);
                }
                edit_config(&ctx2, |c| c.plugins.entry(id).or_default().path = path.display().to_string())?;
                Ok(notice)
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
            // Everyone sees the change (or the list as it still is).
            publish(&ctx.hub, plugins_list(ctx).await);
            Some(r.map_or_else(ToClient::error, ToClient::notice))
        }
        Command::RemovePlugin { id } => {
            let ctx2 = ctx.clone();
            let r = tokio::task::spawn_blocking(move || {
                let cfg = ctx2.config.lock().unwrap().clone();
                let id = ctx2.plugins.remove(&id, &cfg)?;
                edit_config(&ctx2, |c| c.forget_plugin(&id))
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
            publish(&ctx.hub, plugins_list(ctx).await);
            failed(r)
        }
        Command::Interfaces => {
            let cfg = ctx.config.lock().unwrap().clone();
            Some(ctx.interfaces.list(&cfg, &ctx.config_path))
        }
        Command::AddInterface { path } => {
            let ctx2 = ctx.clone();
            let r = tokio::task::spawn_blocking(move || {
                let cfg = ctx2.config.lock().unwrap().clone();
                let (id, entry) = ctx2.interfaces.add(&path, &cfg, &ctx2.config_path)?;
                let notice = format!("Added {id}, on port {}.", entry.port);
                edit_config(&ctx2, |c| void(c.server.interfaces.insert(id, entry)))?;
                Ok(notice)
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
            crate::interfaces::serve::reconcile(ctx.clone()).await;
            Some(r.map_or_else(ToClient::error, ToClient::notice))
        }
        Command::RemoveInterface { id } => {
            let ctx2 = ctx.clone();
            let r = tokio::task::spawn_blocking(move || {
                let cfg = ctx2.config.lock().unwrap().clone();
                ctx2.interfaces.remove(&id, &cfg)?;
                edit_config(&ctx2, |c| void(c.server.interfaces.remove(&id)))
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
            crate::interfaces::serve::reconcile(ctx.clone()).await;
            failed(r)
        }
        // (Works with signing in off too: that's how the first user is made, before it's turned on.)
        Command::CreateToken { id, name, access } => {
            let (ctx2, asked) = (ctx.clone(), name.clone());
            let made = tokio::task::spawn_blocking(move || {
                let mut made = Err(String::new());
                edit_config(&ctx2, |c| made = crate::access::add_user(&mut c.server.auth, &asked, access))?;
                made
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
            Some(match made {
                Ok(secret) => ToClient::TokenCreated { id, name: name.trim().to_string(), secret: Some(secret), error: None },
                Err(e) => ToClient::TokenCreated { id, name, secret: None, error: Some(e) },
            })
        }
        Command::Listen { on, filters, voice, audio, codec } => {
            // (The old one is dropped, and its count with it, only once the new one has been made.)
            *listen = on.then(|| Listen::of(ctx, filters, audio, voice, codec.as_deref()));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{admit, admit_as, folder_file, own_page, Listen, ListenFilter};
    use crate::toolkit::percent_decode;
    use axum::http::{header, StatusCode, Uri};
    use std::path::Path;

    async fn get(root: &Path, rel: &str, uri: &str) -> (StatusCode, String, String) {
        let r = folder_file(root, rel, &uri.parse::<Uri>().unwrap()).await;
        let status = r.status();
        let h = |n| r.headers().get(n).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
        let (mime, location) = (h(header::CONTENT_TYPE), h(header::LOCATION));
        let body = String::from_utf8_lossy(&axum::body::to_bytes(r.into_body(), usize::MAX).await.unwrap()).to_string();
        (status, if location.is_empty() { mime } else { location }, body)
    }

    /// A built interface for the tests (fixtures/ui): an index.html, and a script named by its
    /// contents as vite names them.
    #[derive(rust_embed::RustEmbed)]
    #[folder = "fixtures/ui/"]
    struct TestUi;

    const SCRIPT: &str = "assets/app-T3stHash.js";

    fn asking(asked: &[(&str, &str)]) -> axum::http::HeaderMap {
        asked.iter().map(|(k, v)| (axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(), v.parse().unwrap())).collect()
    }

    /// The built-in interface's `path`, asked for with headers `asked`: its status, headers and body.
    async fn fetch(path: &str, asked: &[(&str, &str)]) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        let r = super::builtin::<TestUi>(path, &asking(asked)).await;
        let (status, headers) = (r.status(), r.headers().clone());
        (status, headers, axum::body::to_bytes(r.into_body(), usize::MAX).await.unwrap().to_vec())
    }

    /// The interface's scripts are sent gzipped to a browser that takes gzip, and a file under
    /// assets/ (named by its contents) is kept for a year without asking again.
    #[tokio::test]
    async fn the_interface_is_gzipped_for_a_browser_that_takes_it() {
        use std::io::Read;
        let script = <TestUi as rust_embed::RustEmbed>::get(SCRIPT).unwrap().data;
        let (status, h, body) = fetch(SCRIPT, &[("accept-encoding", "gzip, deflate, br, zstd")]).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(h[header::CONTENT_ENCODING], "gzip");
        assert_eq!(h[header::VARY], "accept-encoding");
        assert_eq!(h[header::CONTENT_TYPE], "text/javascript");
        assert_eq!(h[header::CACHE_CONTROL], "public, max-age=31536000, immutable");
        let mut plain = Vec::new();
        flate2::read::GzDecoder::new(&body[..]).read_to_end(&mut plain).unwrap();
        assert_eq!(plain, &script[..], "the same script, gunzipped");
        assert!(body.len() < script.len() / 2, "{} B gzipped, from {} B", body.len(), script.len());
        assert_eq!(fetch(SCRIPT, &[("accept-encoding", "gzip")]).await.2, body, "asked again: the same");
        for asked in ["*", "x-gzip", "GZIP;Q=0.5", "br;q=1, gzip;q=0.1"] {
            assert!(super::takes_gzip(&asking(&[("accept-encoding", asked)])), "{asked}");
        }
        assert!(super::compressible(&"application/wasm".parse().unwrap(), 4_759_592), "the interface's wasm");
    }

    /// A browser that doesn't take gzip gets the file as it is: one that sends no
    /// Accept-Encoding, names only others, or refuses gzip (q=0, also with `*` taken). So does a
    /// file that gzip wouldn't help: under 1 KiB, or an image.
    #[tokio::test]
    async fn the_interface_isnt_gzipped_for_a_browser_that_doesnt_take_it() {
        let script = <TestUi as rust_embed::RustEmbed>::get(SCRIPT).unwrap().data;
        let refusals: [&[(&str, &str)]; 6] = [
            &[],
            &[("accept-encoding", "identity")],
            &[("accept-encoding", "br, zstd")],
            &[("accept-encoding", "gzip;q=0")],
            &[("accept-encoding", "gzip; q=0, *")],
            &[("accept-encoding", "*;q=0")],
        ];
        for asked in refusals {
            let (status, h, body) = fetch(SCRIPT, asked).await;
            assert_eq!(status, StatusCode::OK, "{asked:?}");
            assert!(h.get(header::CONTENT_ENCODING).is_none(), "{asked:?}");
            assert_eq!(h[header::VARY], "accept-encoding", "{asked:?}: a cache keeps the two apart");
            assert_eq!(body, &script[..], "{asked:?}");
        }
        let (_, h, _) = fetch("index.html", &[("accept-encoding", "gzip")]).await;
        assert!(h.get(header::CONTENT_ENCODING).is_none() && h.get(header::VARY).is_none(), "index.html, under 1 KiB");
        assert!(!super::compressible(&"image/png".parse().unwrap(), 1 << 20), "an image");
    }

    /// index.html, which is also what any other path gets (the interface routes with the URL's
    /// #), is asked for again each time and confirmed with 304 Not Modified while the browser's
    /// copy's ETag matches. Each encoding has its own ETag, so a gzipped copy is never
    /// confirmed to a browser that doesn't take gzip.
    #[tokio::test]
    async fn the_interface_s_index_is_confirmed_by_its_etag() {
        let index = <TestUi as rust_embed::RustEmbed>::get("index.html").unwrap().data;
        for path in ["", "index.html", "settings/radios"] {
            let (status, h, body) = fetch(path, &[]).await;
            assert_eq!((status, &body[..]), (StatusCode::OK, &index[..]), "{path:?}");
            assert_eq!(h[header::CACHE_CONTROL], "no-cache", "{path:?}");
            assert_eq!(h[header::CONTENT_TYPE], "text/html", "{path:?}");
            assert_eq!(h[header::X_FRAME_OPTIONS], "DENY", "{path:?}");
            let etag = h[header::ETAG].to_str().unwrap().to_string();
            let (status, h, body) = fetch(path, &[("if-none-match", &etag)]).await;
            assert_eq!((status, body.len()), (StatusCode::NOT_MODIFIED, 0), "{path:?}");
            assert_eq!(h[header::ETAG], etag.as_str(), "{path:?}");
            assert_eq!(h[header::CACHE_CONTROL], "no-cache", "{path:?}");
            assert_eq!(fetch(path, &[("if-none-match", &format!("\"other\", W/{etag}"))]).await.0, StatusCode::NOT_MODIFIED, "weakly, in a list");
            assert_eq!(fetch(path, &[("if-none-match", "\"other\"")]).await.0, StatusCode::OK, "{path:?}");
        }
        let gzip_tag = fetch(SCRIPT, &[("accept-encoding", "gzip")]).await.1[header::ETAG].to_str().unwrap().to_string();
        let plain_tag = fetch(SCRIPT, &[]).await.1[header::ETAG].to_str().unwrap().to_string();
        assert_ne!(gzip_tag, plain_tag);
        let (status, h, body) = fetch(SCRIPT, &[("accept-encoding", "gzip"), ("if-none-match", &gzip_tag)]).await;
        assert_eq!((status, body.len()), (StatusCode::NOT_MODIFIED, 0));
        assert_eq!(h[header::VARY], "accept-encoding");
        assert_eq!(fetch(SCRIPT, &[("if-none-match", &gzip_tag)]).await.0, StatusCode::OK, "the gzipped copy's tag, from a browser that doesn't take gzip");
    }

    /// A chart further back than memory keeps (a day and a bit, with the
    /// store): the store's hours and memory's minutes in one grid of whole
    /// hours; within it, memory alone.
    #[test]
    fn a_long_chart_is_the_store_s_hours_and_memory_s_minutes() {
        use trunk_app::stats::{HourRow, Rollup};
        let dir = crate::db::TestDir::new("stats-query");
        let ctx = crate::runtime::test_ctx_with_store(&dir.join("cap"), &dir.join("trunk-pro.sqlite"));
        let now = crate::clock::unix_s() as i64;
        let old = (now - 30 * 86_400).div_euclid(3600) * 3600;
        ctx.db.send(crate::db::Change::StatsHours(vec![HourRow { series: "a".into(), t: old, avg: 10.0, lo: 5.0, hi: 20.0, n: 60 }]));
        ctx.db.flush().unwrap();
        ctx.series.lock().unwrap().insert(&Rollup { t: now.div_euclid(60) * 60 - 3600, values: [("a".to_string(), [1.0, 0.0, 2.0])].into() });
        let ask = |range: &str| {
            let q = trunk_app::protocol::StatsQuery { series: vec!["a".into()], range: Some(range.into()), points: 90, ..Default::default() };
            match super::stats_query(&ctx, &q) {
                trunk_app::protocol::ToClient::StatsResult(b) => serde_json::Value::Object(b),
                m => panic!("{m:?}"),
            }
        };
        let r = ask("90d");
        assert_eq!(r["since"], old, "how far back it goes: the stored hour");
        let a = &r["series"]["a"];
        assert_eq!(a["stepS"], 24 * 3600, "90 days in about 90 points: a day each");
        let n: Vec<u64> = a["n"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
        assert_eq!((n.iter().sum::<u64>(), n.iter().filter(|v| **v > 0).count()), (61, 2), "the stored hour and the minute in memory");
        assert_eq!(a["hi"].as_array().unwrap().iter().filter_map(|v| v.as_f64()).fold(0.0, f64::max), 20.0);
        let day = ask("24h");
        assert_eq!(day["since"], old, "from memory too, the store's first hour");
        assert_eq!(day["series"]["a"]["n"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).sum::<u64>(), 1, "a day: memory's");
        assert_eq!(day["series"]["a"]["stepS"], 17 * 60, "by the minute: memory's grid (a day in 90 points)");
        assert_eq!(ctx.series.lock().unwrap().cap_minutes(), crate::statstore::STORE_MEMORY_MINUTES, "a day and a bit in memory");
        let week = ask("7d");
        assert_eq!(week["series"]["a"]["stepS"], 2 * 3600, "a week: whole hours, as the store has them (two each, in 90 points)");
        assert_eq!(week["series"]["a"]["n"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).sum::<u64>(), 1, "memory's minute in it");
    }

    /// `hello` lists `calls` and `history` while the call store is open, and not when it
    /// could not be opened.
    #[tokio::test]
    async fn hello_lists_calls_only_while_the_store_is_open() {
        use trunk_app::protocol::{Capability, ToClient};
        async fn capabilities(ctx: &std::sync::Arc<crate::runtime::Ctx>) -> Vec<Capability> {
            match super::greeting(ctx, crate::config::ApiAccess::Listen, None).await.pop() {
                Some(ToClient::Hello { capabilities, .. }) => capabilities,
                _ => panic!("hello comes last"),
            }
        }
        let dir = crate::db::TestDir::new("hello-calls");
        let open = crate::runtime::test_ctx(&dir.join("open"));
        assert_eq!(capabilities(&open).await, Capability::ALL);
        let store = dir.join("trunk-pro.sqlite");
        crate::db::seed_unopenable(&store);
        let off = crate::runtime::test_ctx_with_store(&dir.join("off"), &store);
        let caps = capabilities(&off).await;
        assert!(!caps.contains(&Capability::Calls) && !caps.contains(&Capability::History), "{caps:?}");
        assert_eq!(caps.len(), Capability::ALL.len() - 2);
    }

    /// A change the recorder makes itself is applied as a browser's is: a
    /// system's sharing switched on reaches the recording at once.
    #[test]
    fn the_recorders_own_edit_is_applied_as_a_browsers() {
        let dir = crate::db::TestDir::new("own-edit");
        let ctx = crate::runtime::test_ctx(&dir);
        let (tx, rx) = std::sync::mpsc::channel();
        *ctx.engine.lock().unwrap() = Some(tx);
        super::edit_config(&ctx, |c| c.systems[0].share = true).unwrap();
        assert!(rx.try_iter().any(|m| matches!(m, crate::runtime::EngineCmd::ShareSystem(s) if s.share)), "told the recording");
        super::edit_config(&ctx, |c| c.systems[0].share = true).unwrap();
        assert!(rx.try_recv().is_err(), "nothing changed, nothing told");
    }

    /// An edit of the config as it was before someone else's change is
    /// refused (and told the version now); one of the config as it is, saved.
    #[tokio::test]
    async fn a_config_edit_names_the_version_it_edits() {
        use super::{command, Subs};
        use trunk_app::protocol::{Command, ToClient};
        let dir = std::env::temp_dir().join(format!("trunk-pro-cfgver-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = crate::protocol_tests::ctx(crate::protocol_tests::conventional_config(), &dir);
        let (mut listen, mut subs) = (None, Subs { ctx: ctx.clone(), topics: Default::default() });
        let mut edited = serde_json::to_value(crate::protocol_tests::conventional_config()).unwrap();
        edited["recording"]["minCallS"] = 3.into();
        let set = |version| Command::SetConfig { config: edited.clone(), version };
        match command(&ctx, set(1), &mut listen, &mut subs).await {
            Some(ToClient::ConfigSaved { version: 2, error: None }) => {}
            r => panic!("not saved: {:?}", r.map(|m| m.to_value())),
        }
        assert_eq!(ctx.config.lock().unwrap().recording.min_call_s, 3.0);
        match command(&ctx, set(1), &mut listen, &mut subs).await {
            Some(ToClient::ConfigSaved { version: 2, error: Some(_) }) => {}
            r => panic!("not refused: {:?}", r.map(|m| m.to_value())),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Undo, while recording: what waits for the next Start goes back as the run started with
    /// it, saved and told like any edit, and no restart is needed; a live edit stays. Not
    /// recording: nothing to undo.
    #[tokio::test]
    async fn undo_restart_puts_back_what_waits_for_the_next_start() {
        use super::{command, Subs};
        use trunk_app::protocol::{Command, ToClient};
        use std::sync::atomic::Ordering;
        let dir = std::env::temp_dir().join(format!("trunk-pro-undo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = crate::protocol_tests::ctx(crate::protocol_tests::conventional_config(), &dir);
        let (mut listen, mut subs) = (None, Subs { ctx: ctx.clone(), topics: Default::default() });
        assert!(matches!(command(&ctx, Command::UndoRestart, &mut listen, &mut subs).await, Some(ToClient::Error { .. })), "not recording");
        *ctx.run.lock().unwrap() = Some(ctx.config.lock().unwrap().clone());
        let was = ctx.config.lock().unwrap().recording.min_call_s;
        super::edit_config(&ctx, |c| {
            c.recording.min_call_s = was + 3.0;
            c.conventional[0].plugins.insert("rdio".into(), [(crate::config::CopyId::FIRST, serde_json::json!({ "key": "k" }))].into());
        })
        .unwrap();
        assert!(ctx.phase.lock().unwrap().restart_needed);
        let version = ctx.config_version.load(Ordering::SeqCst);
        assert!(command(&ctx, Command::UndoRestart, &mut listen, &mut subs).await.is_none());
        let c = ctx.config.lock().unwrap().clone();
        assert_eq!(c.recording.min_call_s, was, "put back");
        assert!(c.conventional[0].plugins.contains_key("rdio"), "the plugin's settings stay");
        assert!(!ctx.phase.lock().unwrap().restart_needed, "no restart needed");
        assert_eq!(ctx.config_version.load(Ordering::SeqCst), version + 1, "told as an edit");
        assert_eq!(trunk_app::Config::from_json(&std::fs::read_to_string(&ctx.config_path).unwrap()).unwrap().recording.min_call_s, was, "saved");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A storage setting the store reads only when the app starts, saved, is told as waiting
    /// for that (recording or not), and no longer once it's put back as the store opened with it.
    #[test]
    fn a_store_setting_saved_waits_for_the_next_start_of_the_app() {
        use trunk_app::config::StoreSetting;
        let dir = std::env::temp_dir().join(format!("trunk-pro-app-restart-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = crate::protocol_tests::ctx(crate::protocol_tests::conventional_config(), &dir);
        super::edit_config(&ctx, |c| (c.storage.low_write, c.storage.registry_days) = (true, 30)).unwrap();
        let p = ctx.phase.lock().unwrap().clone();
        assert_eq!((p.app_restart, p.restart_needed), (vec![StoreSetting::LowWrite], false), "the registry's limit applies at once");
        super::edit_config(&ctx, |c| c.storage.low_write = false).unwrap();
        assert!(ctx.phase.lock().unwrap().app_restart.is_empty(), "as the store opened");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A system added to a config restored from before another was removed
    /// isn't given the removed one's id, which the call store still keeps its
    /// calls, names and history under: it's numbered above every stored one.
    #[tokio::test]
    async fn a_new_system_isnt_given_a_removed_ones_id() {
        use super::{command, Subs};
        use trunk_app::protocol::{Command, ToClient};
        let dir = std::env::temp_dir().join(format!("trunk-pro-freeid-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = crate::protocol_tests::conventional_config();
        let ctx = crate::protocol_tests::ctx(cfg, &dir);
        // The store keeps system 2, gone from the config, whose next id is still 2.
        let before = trunk_app::Config::from_json(r#"{"conventional":[{"shortName":"conv","id":1,"channels":[]},{"shortName":"gone","id":2,"channels":[]}]}"#).unwrap();
        ctx.db.set_systems(&before);
        ctx.db.set_systems(&ctx.config.lock().unwrap());
        ctx.db.flush().unwrap();
        assert_eq!(ctx.config.lock().unwrap().next_system_id, 2);
        assert_eq!(ctx.db.first_free_system_id(), 3);
        let (mut listen, mut subs) = (None, Subs { ctx: ctx.clone(), topics: Default::default() });
        let mut edited = serde_json::to_value(&*ctx.config.lock().unwrap()).unwrap();
        edited["conventional"].as_array_mut().unwrap().push(serde_json::json!({ "shortName": "new", "channels": [{ "freqHz": 155300000 }] }));
        match command(&ctx, Command::SetConfig { config: edited, version: 1 }, &mut listen, &mut subs).await {
            Some(ToClient::ConfigSaved { error: None, .. }) => {}
            r => panic!("not saved: {:?}", r.map(|m| m.to_value())),
        }
        let c = ctx.config.lock().unwrap();
        let id = |name: &str| c.conventional.iter().find(|s| s.short_name == name).map(|s| s.id.0);
        assert_eq!((id("conv"), id("new"), c.next_system_id), (Some(1), Some(3), 4));
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A config that comes in with a number outside its range (a client of the API, a hand edit) is held
    /// to it: what runs and what's saved is the nearest end of the range, and it isn't refused.
    #[tokio::test]
    async fn a_config_coming_in_is_held_to_its_ranges() {
        use super::{command, Subs};
        use trunk_app::protocol::{Command, ToClient};
        let dir = std::env::temp_dir().join(format!("trunk-pro-held-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = crate::protocol_tests::ctx(crate::protocol_tests::conventional_config(), &dir);
        let (mut listen, mut subs) = (None, Subs { ctx: ctx.clone(), topics: Default::default() });
        let mut edited = serde_json::to_value(crate::protocol_tests::conventional_config()).unwrap();
        edited["recording"]["maxRecorders"] = 500.into();
        edited["conventional"][0]["demod"] = serde_json::json!({ "squelchHangMs": 5000 });
        match command(&ctx, Command::SetConfig { config: edited, version: 1 }, &mut listen, &mut subs).await {
            Some(ToClient::ConfigSaved { error: None, .. }) => {}
            r => panic!("not saved: {:?}", r.map(|m| m.to_value())),
        }
        let held = |c: &trunk_app::Config| (c.recording.max_recorders, c.conventional[0].demod.squelch_hang_ms);
        assert_eq!(held(&ctx.config.lock().unwrap()), (256, Some(1000.0)), "runs held");
        assert_eq!(held(&trunk_app::Config::from_json(&std::fs::read_to_string(&ctx.config_path).unwrap()).unwrap()), (256, Some(1000.0)), "saved held");
        let mut cfg = trunk_app::Config::from_json(r#"{"storage":{"commitSeconds":1}}"#).unwrap();
        assert!(super::accept(&mut cfg, None, &ctx.config_path, 1).is_empty(), "held, not refused");
        assert_eq!(cfg.storage.commit_seconds, 10, "at startup too");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A config that can't be saved is the one that runs all the same, by either way it changes: the
    /// failure is told to the one who set it (`configSaved`), or, of the recorder's own edit, to every browser.
    #[tokio::test]
    async fn a_config_that_cant_be_saved_runs_all_the_same() {
        use super::{command, Subs};
        use trunk_app::protocol::{Command, ToClient};
        let dir = std::env::temp_dir().join(format!("trunk-pro-unsaved-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("config.json")).unwrap();
        let ctx = crate::protocol_tests::ctx(crate::protocol_tests::conventional_config(), &dir);
        let (mut listen, mut subs) = (None, Subs { ctx: ctx.clone(), topics: Default::default() });
        let mut edited = serde_json::to_value(crate::protocol_tests::conventional_config()).unwrap();
        edited["recording"]["minCallS"] = 3.into();
        match command(&ctx, Command::SetConfig { config: edited, version: 1 }, &mut listen, &mut subs).await {
            Some(ToClient::ConfigSaved { version: 2, error: Some(e) }) => assert!(e.contains("Couldn't save the config"), "{e}"),
            r => panic!("not told: {:?}", r.map(|m| m.to_value())),
        }
        assert_eq!(ctx.config.lock().unwrap().recording.min_call_s, 3.0, "the new config runs");
        let mut rx = ctx.hub.subscribe();
        super::edit_config(&ctx, |c| c.recording.min_call_s = 4.0).unwrap();
        assert_eq!(ctx.config.lock().unwrap().recording.min_call_s, 4.0, "so does the recorder's own edit");
        let mut told = false;
        while let Ok(m) = rx.try_recv() {
            told |= matches!(&*m, crate::runtime::Out::Text(t) if t.contains(r#""type":"error""#) && t.contains(r#""save":true"#));
        }
        assert!(told, "told to every browser");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A config comes in one way: a change that brings a problem (two systems with a name) is refused
    /// whoever makes it, one the config had already isn't a reason to refuse an edit that leaves it alone, and
    /// the recorder's own edit numbers new systems above those the call store keeps, as a browser's does.
    #[tokio::test]
    async fn a_config_is_accepted_one_way() {
        use super::{command, Subs};
        use trunk_app::protocol::{Command, ToClient};
        let dir = std::env::temp_dir().join(format!("trunk-pro-accept-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = crate::protocol_tests::ctx(crate::protocol_tests::conventional_config(), &dir);
        let (mut listen, mut subs) = (None, Subs { ctx: ctx.clone(), topics: Default::default() });
        let system = |name: &str| trunk_app::Config::from_json(&format!(r#"{{"conventional":[{{"shortName":"{name}","channels":[]}}]}}"#)).unwrap().conventional.remove(0);
        let e = super::edit_config(&ctx, |c| c.conventional.push(system("conv"))).unwrap_err();
        assert!(e.contains("Two systems are named \"conv\""), "{e}");
        assert_eq!(ctx.config.lock().unwrap().conventional.len(), 1, "nothing changed");
        let mut edited = ctx.config.lock().unwrap().clone();
        edited.conventional.push(system("conv"));
        match command(&ctx, Command::SetConfig { config: serde_json::to_value(&edited).unwrap(), version: 1 }, &mut listen, &mut subs).await {
            Some(ToClient::ConfigSaved { version: 1, error: Some(e) }) => assert!(e.contains("Two systems are named"), "{e}"),
            r => panic!("not refused: {:?}", r.map(|m| m.to_value())),
        }
        // Already so (a hand-edited file, read at startup): an edit that doesn't touch it goes through.
        *ctx.config.lock().unwrap() = edited;
        super::edit_config(&ctx, |c| c.recording.min_call_s = 5.0).unwrap();
        assert_eq!(ctx.config.lock().unwrap().recording.min_call_s, 5.0);
        super::edit_config(&ctx, |c| c.conventional[1].short_name = "other".into()).unwrap();
        // A system new in the recorder's own edit, with the store keeping system 9 for one gone from the config.
        let before = trunk_app::Config::from_json(r#"{"conventional":[{"shortName":"gone","id":9,"channels":[]}]}"#).unwrap();
        ctx.db.set_systems(&before);
        ctx.db.flush().unwrap();
        let mut json = serde_json::to_value(&*ctx.config.lock().unwrap()).unwrap();
        json["conventional"].as_array_mut().unwrap().push(serde_json::json!({ "shortName": "new", "channels": [] }));
        let grown = trunk_app::Config::from_value(json).unwrap();
        super::edit_config(&ctx, |c| *c = grown).unwrap();
        let ids: Vec<(String, u32)> = ctx.config.lock().unwrap().conventional.iter().map(|v| (v.short_name.clone(), v.id.0)).collect();
        assert!(ids[2].0 == "new" && ids[2].1 >= 10, "{ids:?}: above every one the store keeps");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A connection that falls behind (a tab frozen in the background) is
    /// closed, not carried on with gaps as if what it shows were live: it
    /// reconnects and is greeted afresh (#54).
    #[tokio::test]
    async fn a_connection_that_falls_behind_is_closed_to_start_afresh() {
        use futures_util::StreamExt;
        use tokio_tungstenite::tungstenite::Message as Ws;
        let dir = std::env::temp_dir().join(format!("trunk-pro-lag-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = crate::protocol_tests::ctx(crate::protocol_tests::conventional_config(), &dir);
        let url = format!("ws://{}/api/ws", super::test_server(&ctx, super::Door::Builtin).await);
        // Connected and greeted: everything up to hello.
        let greeted = || async {
            let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
            while let Some(Ok(m)) = ws.next().await {
                if m.to_text().is_ok_and(|t| t.contains(r#""type":"hello""#)) {
                    return ws;
                }
            }
            panic!("no hello");
        };
        let mut ws = greeted().await;
        // More than the hub holds, published before its session runs (this test's runtime is one thread).
        for i in 0..100 {
            crate::runtime::publish(&ctx.hub, trunk_app::protocol::ToClient::notice(format!("n{i}")));
        }
        let mut stale = 0;
        let closed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                match ws.next().await {
                    Some(Ok(Ws::Close(_))) | None | Some(Err(_)) => return,
                    Some(Ok(m)) if m.to_text().is_ok_and(|t| t.contains(r#""type":"notice""#)) => stale += 1,
                    _ => {}
                }
            }
        })
        .await;
        assert!(closed.is_ok(), "closed, not carried on");
        assert_eq!(stale, 0, "none of what it fell behind on");
        greeted().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the hub carries is compressed once for every connection that asked, and short text not at all.
    #[test]
    fn said_is_compressed_once() {
        use std::io::Read;
        let long = super::Said::from(format!("{{\"type\":\"status\",\"x\":\"{}\"}}", "a".repeat(4000)));
        let first = super::wire(&long, true);
        let again = super::wire(&long, true);
        let (axum::extract::ws::Message::Binary(a), axum::extract::ws::Message::Binary(b)) = (&first, &again) else { panic!("{first:?}") };
        assert_eq!(a.as_ptr(), b.as_ptr(), "made once, shared");
        assert!(a.len() < 200, "{}", a.len());
        let mut text = String::new();
        flate2::read::DeflateDecoder::new(&a[1..]).read_to_string(&mut text).unwrap();
        assert_eq!(text, &*long);
        assert!(matches!(super::wire(&long, false), axum::extract::ws::Message::Text(_)), "not asked: text");
        let short = super::Said::from(r#"{"type":"phase"}"#.to_string());
        assert!(short.deflate_made() && matches!(super::wire(&short, true), axum::extract::ws::Message::Text(_)), "short: text");
    }

    /// `?deflate=1` compresses long text messages, the greeting's too; without it all is text.
    #[tokio::test]
    async fn text_is_compressed_only_when_asked() {
        use futures_util::StreamExt;
        use std::io::Read;
        use tokio_tungstenite::tungstenite::Message as Ws;
        let dir = std::env::temp_dir().join(format!("trunk-pro-deflate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = crate::protocol_tests::ctx(crate::protocol_tests::conventional_config(), &dir);
        let url = format!("ws://{}/api/ws", super::test_server(&ctx, super::Door::Builtin).await);
        for (query, deflate) in [("", false), ("?deflate=1", true)] {
            let (mut ws, _) = tokio_tungstenite::connect_async(format!("{url}{query}")).await.unwrap();
            let mut compressed = 0;
            let hello = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while let Some(Ok(m)) = ws.next().await {
                    let text = match m {
                        Ws::Text(t) => t.to_string(),
                        Ws::Binary(b) => {
                            assert_eq!(b[0], trunk_app::protocol::Frame::DeflatedText as u8);
                            let mut s = String::new();
                            flate2::read::DeflateDecoder::new(&b[1..]).read_to_string(&mut s).unwrap();
                            compressed += 1;
                            s
                        }
                        _ => continue,
                    };
                    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
                    if v["type"] == "hello" {
                        return true;
                    }
                }
                false
            })
            .await;
            assert_eq!(hello, Ok(true));
            assert_eq!(compressed > 0, deflate);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A recorder that quits says so in the close itself (`Closing::Quit`), and with nothing else.
    #[tokio::test]
    async fn a_quit_closes_saying_so() {
        use futures_util::StreamExt;
        use tokio_tungstenite::tungstenite::Message as Ws;
        let dir = std::env::temp_dir().join(format!("trunk-pro-close-quit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = crate::protocol_tests::ctx(crate::protocol_tests::conventional_config(), &dir);
        let url = format!("ws://{}/api/ws", super::test_server(&ctx, super::Door::Builtin).await);
        let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        let seen = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let mut seen = vec![];
            while let Some(Ok(m)) = ws.next().await {
                match m {
                    Ws::Text(t) => {
                        let v: serde_json::Value = serde_json::from_str(&t).unwrap();
                        if v["type"] == "hello" {
                            let _ = ctx.hub.send(std::sync::Arc::new(crate::runtime::Out::Quit));
                        }
                        seen.push(v["type"].as_str().unwrap_or_default().to_string());
                    }
                    Ws::Close(f) => {
                        let f = f.unwrap();
                        seen.push(format!("{} {}", u16::from(f.code), f.reason));
                        break;
                    }
                    _ => {}
                }
            }
            seen
        })
        .await
        .unwrap();
        assert_eq!(seen.last().map(String::as_str), Some("4000 quit"), "{seen:?}");
        assert!(seen.contains(&"hello".to_string()) && !seen.contains(&"quit".to_string()), "no quit message: {seen:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A connection subscribed to `unit` gets its `unitEvent`s, and the
    /// engine is told someone wants them; one that didn't subscribe gets none.
    /// (Test from PR #110, by auggiesoft.)
    #[tokio::test]
    async fn the_unit_topic_goes_to_its_subscribers_alone() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message as Ws;
        let dir = std::env::temp_dir().join(format!("trunk-pro-unit-topic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = crate::protocol_tests::ctx(crate::protocol_tests::conventional_config(), &dir);
        let url = format!("ws://{}/api/ws", super::test_server(&ctx, super::Door::Builtin).await);
        // Connected and greeted: everything up to hello.
        let greeted = || async {
            let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
            while let Some(Ok(m)) = ws.next().await {
                if m.to_text().is_ok_and(|t| t.contains(r#""type":"hello""#)) {
                    return ws;
                }
            }
            panic!("no hello");
        };
        // The units each connection hears, up to the notice `until`.
        let units_until = |mut ws: tokio_tungstenite::WebSocketStream<_>, until: &'static str| async move {
            let mut units = Vec::new();
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while let Some(Ok(Ws::Text(t))) = ws.next().await {
                    let v: serde_json::Value = serde_json::from_str(&t).unwrap();
                    if v["type"] == "notice" && v["message"] == until {
                        break;
                    }
                    if v["type"] == "unitEvent" {
                        units.push(v["event"]["unit"].as_u64().unwrap());
                    }
                }
            })
            .await
            .expect("the notice came");
            units
        };
        let mut subscriber = greeted().await;
        let plain = greeted().await;
        subscriber.send(Ws::Text(r#"{"type":"subscribe","topics":["unit"]}"#.into())).await.unwrap();
        loop {
            let m = subscriber.next().await.unwrap().unwrap();
            if m.to_text().is_ok_and(|t| t.contains(r#""type":"subscribed""#)) {
                break;
            }
        }
        assert!(ctx.topics().wants(&trunk_recorder_plugin::Topic::Unit), "the engine is told");
        let e = trunk_recorder_plugin::UnitEvent { short_name: "dcfd".into(), unit: 7, ..Default::default() };
        let msg = trunk_app::protocol::ToClient::UnitEvent { event: e };
        let _ = ctx.hub.send(std::sync::Arc::new(crate::runtime::Out::Topic { topic: trunk_recorder_plugin::Topic::Unit.name(), text: msg.to_json().into() }));
        crate::runtime::publish(&ctx.hub, trunk_app::protocol::ToClient::notice("after".to_string()));
        assert_eq!(units_until(subscriber, "after").await, [7]);
        assert!(units_until(plain, "after").await.is_empty(), "not for a connection that didn't ask");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Live audio goes to each connection as it asked: Opus to one that did, when it was made; PCM to one that didn't,
    /// and to the one that did for a chunk that wasn't encoded; nothing to one whose filters don't match, nor, of an
    /// Opus chunk, before it makes a whole packet. And the encoders are wanted only while a connection asks for Opus.
    #[tokio::test]
    async fn live_audio_goes_to_each_connection_as_it_asked() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message as Ws;
        let dir = std::env::temp_dir().join(format!("trunk-pro-opus-listen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = crate::protocol_tests::ctx(crate::protocol_tests::conventional_config(), &dir);
        let url = format!("ws://{}/api/ws", super::test_server(&ctx, super::Door::Builtin).await);
        let greeted = || async {
            let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
            while let Some(Ok(m)) = ws.next().await {
                if m.to_text().is_ok_and(|t| t.contains(r#""type":"hello""#)) {
                    return ws;
                }
            }
            panic!("no hello");
        };
        // Ask, and wait for `subscribed`: a connection takes what it's sent in order, so the `listen` is taken.
        let ask = |mut ws: tokio_tungstenite::WebSocketStream<_>, listen: &'static str| async move {
            ws.send(Ws::Text(listen.into())).await.unwrap();
            ws.send(Ws::Text(r#"{"type":"subscribe","topics":[]}"#.into())).await.unwrap();
            while let Some(Ok(m)) = ws.next().await {
                if m.to_text().is_ok_and(|t| t.contains(r#""type":"subscribed""#)) {
                    return ws;
                }
            }
            panic!("not subscribed");
        };
        // The binary frames a connection gets, up to the notice `until`.
        let frames_until = |mut ws: tokio_tungstenite::WebSocketStream<_>, until: &'static str| async move {
            let mut frames: Vec<Vec<u8>> = Vec::new();
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while let Some(Ok(m)) = ws.next().await {
                    match m {
                        Ws::Binary(b) => frames.push(b.to_vec()),
                        Ws::Text(t) => {
                            let v: serde_json::Value = serde_json::from_str(&t).unwrap();
                            if v["type"] == "notice" && v["message"] == until {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
            })
            .await
            .expect("the notice came");
            (ws, frames)
        };
        let samples = vec![0.1f32; 400];
        let publish = |tg: u32, opus: Option<Vec<u8>>| {
            let a = trunk_core::trunk::LiveAudio { call_id: 9, system: 1, talkgroup: tg, unit: 0, samples: samples.clone(), frames: Vec::new(), decrypted: false };
            let _ = ctx.hub.send(std::sync::Arc::new(crate::runtime::Out::Audio { short_name: "dcfd".into(), tg, frame: trunk_app::session::audio_frame(&a), opus, voice: None }));
        };
        let notice = |m: &str| crate::runtime::publish(&ctx.hub, trunk_app::protocol::ToClient::notice(m.to_string()));

        let opus_one = r#"{"type":"listen","on":true,"filters":[{"system":"dcfd","talkgroup":101}],"codec":"opus"}"#;
        let a = ask(greeted().await, opus_one).await;
        let b = ask(greeted().await, r#"{"type":"listen","on":true,"filters":[{"system":"dcfd"}]}"#).await;
        let c = ask(greeted().await, r#"{"type":"listen","on":true,"filters":[{"system":"wmata"}],"codec":"opus"}"#).await;
        assert!(ctx.opus.wanted());

        // Encoded: Opus (two whole packets of 400 samples) for the one that asked, PCM for the other, nothing for the third.
        publish(101, ctx.opus.frame(1, "dcfd", 9, 101, &samples));
        notice("one");
        let ((a, fa), (b, fb), (c, fc)) = (frames_until(a, "one").await, frames_until(b, "one").await, frames_until(c, "one").await);
        assert_eq!(fa.len(), 1);
        assert_eq!((fa[0][0], u16::from_le_bytes([fa[0][11], fa[0][12]])), (3, 2), "type 3, two packets");
        assert_eq!(fb.len(), 1);
        assert_eq!((fb[0][0], fb[0].len()), (2, 11 + 800), "the PCM");
        assert!(fc.is_empty(), "its filters don't match");

        // Not encoded (too many calls, or it failed): the PCM to both.
        publish(101, None);
        notice("two");
        let ((a, fa), (b, fb)) = (frames_until(a, "two").await, frames_until(b, "two").await);
        assert_eq!((fa.len(), fa[0][0], fa[0].len()), (1, 2, 11 + 800));
        assert_eq!((fb.len(), fb[0][0]), (1, 2));

        // Not yet a whole packet: nothing for the one that asked for Opus; the PCM is what the other is sent.
        publish(101, Some(Vec::new()));
        notice("three");
        let ((a, fa), (b, fb)) = (frames_until(a, "three").await, frames_until(b, "three").await);
        assert!(fa.is_empty());
        assert_eq!((fb.len(), fb[0][0]), (1, 2));
        // (A talkgroup its filters don't name, and no one wants as Opus: not encoded.)
        let opus = ctx.opus.frame(1, "dcfd", 9, 205, &samples);
        assert!(opus.is_none());
        publish(205, opus);
        notice("four");
        let (a, fa) = frames_until(a, "four").await;
        assert!(fa.is_empty());
        drop(b);

        // Wanted while one connection asks: c stops, a still does; then a asks for PCM, and nothing does.
        let c = ask(c, r#"{"type":"listen","on":false}"#).await;
        assert!(ctx.opus.wanted(), "a still does");
        let a = ask(a, r#"{"type":"listen","on":true,"filters":[{"system":"dcfd"}],"codec":"opus"}"#).await;
        assert!(ctx.opus.wanted(), "asking again isn't counting twice and then not at all");
        let a = ask(a, r#"{"type":"listen","on":true,"filters":[{"system":"dcfd"}]}"#).await;
        assert!(!ctx.opus.wanted(), "PCM now: no encoder is wanted");
        let a = ask(a, opus_one).await;
        assert!(ctx.opus.wanted());
        // Closing the connection is the end of it, too.
        drop((a, c));
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while ctx.opus.wanted() {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("a closed connection no longer wants it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `method path` to a test server at `addr` with `headers` (and a body): its status, headers and body.
    async fn http(addr: std::net::SocketAddr, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&str>) -> (u16, axum::http::HeaderMap, String) {
        let (url, method, body) = (format!("http://{addr}{path}"), method.to_string(), body.map(str::to_string));
        let headers: Vec<(String, String)> = headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        tokio::task::spawn_blocking(move || {
            let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
            let mut r = match (method.as_str(), body) {
                ("POST", body) => headers.iter().fold(agent.post(&url), |r, (k, v)| r.header(k, v)).send(body.unwrap_or_default()),
                ("OPTIONS", _) => headers.iter().fold(agent.options(&url), |r, (k, v)| r.header(k, v)).call(),
                _ => headers.iter().fold(agent.get(&url), |r, (k, v)| r.header(k, v)).call(),
            }
            .unwrap();
            (r.status().as_u16(), r.headers().clone(), r.body_mut().read_to_string().unwrap_or_default())
        })
        .await
        .unwrap()
    }

    /// A recorder with signing in on and no anonymous access, and two users: control `luke`'s token's secret, listen `kiosk`'s.
    fn signed_in_ctx(dir: &crate::db::TestDir, name: &str) -> (std::sync::Arc<crate::runtime::Ctx>, String, String) {
        use crate::config::ApiAccess;
        let ctx = crate::runtime::test_ctx(&dir.join(&format!("{name}-cap")));
        let mut c = ctx.config.lock().unwrap();
        let luke = crate::access::add_user(&mut c.server.auth, "luke", ApiAccess::Control).unwrap().expose().to_string();
        let kiosk = crate::access::add_user(&mut c.server.auth, "kiosk", ApiAccess::Listen).unwrap().expose().to_string();
        c.server.auth.enabled = true;
        drop(c);
        (ctx, luke, kiosk)
    }

    /// An app is signed in by way of the browser: the page for whoever's
    /// signed in, their say-so on the recorder's own port alone, and a token
    /// of its own for the app that made the challenge: listed, removed, and
    /// no person's.
    #[tokio::test]
    async fn an_app_signs_in_by_way_of_the_browser() {
        use base64::Engine;
        use futures_util::{SinkExt, StreamExt};
        use sha2::Digest;
        use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message as Ws};
        let dir = crate::db::TestDir::new("app-signin-http");
        let (ctx, luke, kiosk) = signed_in_ctx(&dir, "app-signin-http");
        let addr = super::test_server(&ctx, super::Door::Builtin).await;
        let json = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap_or_default();
        let page = [("accept", "text/html")];
        let verifier = "the-apps-own-secret-43-characters-or-more-0";
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()));
        let back = "http://127.0.0.1:49152/cb";
        let query = format!("client_id=Trunk%20Monitor&redirect_uri={}&code_challenge={challenge}&scope=control&state=s1", crate::toolkit::percent_encode(back));
        // The page: signing in first, then who allows.
        let (code, _, body) = http(addr, "GET", &format!("/app/sign-in?{query}"), &page, None).await;
        assert!(code == 401 && body.contains("/api/login"), "not signed in: the sign-in page, in its place");
        let (_, h, _) = http(addr, "POST", "/api/login", &[], Some(&kiosk)).await;
        let cookie = h["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
        let (code, h, body) = http(addr, "GET", &format!("/app/sign-in?{query}"), &[("accept", "text/html"), ("cookie", &cookie)], None).await;
        assert!(code == 200 && body.contains("/api/app/approve") && h["x-frame-options"] == "DENY", "{code}");
        // What it asks, as the recorder reads it: no more than the user may.
        let (code, _, asked) = http(addr, "GET", &format!("/api/app/ask?{query}"), &[("cookie", &cookie)], None).await;
        assert_eq!((code, json(&asked)), (200, serde_json::json!({ "app": "Trunk Monitor", "user": "kiosk", "role": "listen", "access": "listen", "returns": "device", "cancel": format!("{back}?error=access_denied&state=s1") })));
        let (code, _, why) = http(addr, "GET", &format!("/api/app/ask?code_challenge={challenge}&redirect_uri=https://evil.example/cb"), &[("cookie", &cookie)], None).await;
        assert!(code == 400 && why.contains("allowedOrigins"), "a code goes nowhere a link could send it: {why}");
        // Allowed: by the user signed in, from the recorder's own page.
        let ask = serde_json::json!({ "request": query }).to_string();
        assert_eq!(http(addr, "POST", "/api/app/approve", &[], Some(&ask)).await.0, 401, "nobody signed in");
        assert_eq!(http(addr, "POST", "/api/app/approve", &[("cookie", &cookie), ("sec-fetch-site", "same-site")], Some(&ask)).await.0, 401, "another port's page: its cookie doesn't count");
        assert_eq!(http(addr, "POST", "/api/app/approve", &[("cookie", &cookie)], Some(r#"{"request":"code_challenge=x"}"#)).await.0, 400, "no challenge");
        let (code, _, to) = http(addr, "POST", "/api/app/approve", &[("cookie", &cookie)], Some(&ask)).await;
        let to = json(&to)["to"].as_str().unwrap().to_string();
        assert!(code == 200 && to.ends_with("&state=s1"), "{to}");
        let code_of = |to: &str| percent_decode(to.strip_prefix(&format!("{back}?code=")).unwrap().strip_suffix("&state=s1").unwrap()).unwrap();
        // The app: the code and its verifier for a token of its own, as JSON or OAuth's form.
        let redeem = |code: String, verifier: &'static str| async move {
            let body = serde_json::json!({ "code": code, "code_verifier": verifier }).to_string();
            let (status, _, got) = http(addr, "POST", "/api/app/token", &[], Some(&body)).await;
            (status, serde_json::from_str::<serde_json::Value>(&got).unwrap_or_default())
        };
        let refused = (400, serde_json::json!("invalid_grant"));
        let no = |(status, got): (u16, serde_json::Value)| (status, got["error"].clone());
        assert_eq!(no(redeem(code_of(&to), "another-apps-secret-43-characters-or-more-0").await), refused, "the code alone is nothing");
        assert_eq!(no(redeem("nope".into(), verifier).await), refused);
        let form = format!("grant_type=authorization_code&code={}&code_verifier={verifier}&redirect_uri={}&client_id=Trunk+Monitor", code_of(&to), crate::toolkit::percent_encode(back));
        let (status, h, got) = http(addr, "POST", "/api/app/token", &[("content-type", "application/x-www-form-urlencoded")], Some(&form)).await;
        let got = json(&got);
        assert_eq!((status, &got["user"], &got["access"], &got["scope"], &got["token_type"], &h["cache-control"]), (200, &serde_json::json!("kiosk"), &serde_json::json!("listen"), &serde_json::json!("listen"), &serde_json::json!("Bearer"), &"no-store".parse().unwrap()), "{got}");
        assert_eq!(got["expires_in"], crate::access::SESSION_S);
        assert!(got["until"].as_u64().unwrap() > crate::clock::unix_s() as u64 + 29 * 86400);
        assert!(!got.to_string().contains(&kiosk), "never their token");
        assert_eq!(no(redeem(code_of(&to), verifier).await), refused, "once");
        let token = got["access_token"].as_str().unwrap().to_string();
        let app = [("authorization", format!("Bearer {token}"))];
        let app: Vec<(&str, &str)> = app.iter().map(|(k, v)| (*k, v.as_str())).collect();
        assert_eq!(http(addr, "GET", "/api/v1/calls", &app, None).await.0, 200);
        assert_eq!(http(addr, "GET", &format!("/api/v1/calls?token={token}"), &[], None).await.0, 200);
        assert_eq!(http(addr, "GET", "/api/v1/export/calls", &app, None).await.0, 403, "a View user's");
        let who = json(&http(addr, "GET", "/api/session", &app, None).await.2);
        assert_eq!((&who["user"], &who["access"], &who["app"]["name"], &who["app"]["id"]), (&serde_json::json!("kiosk"), &serde_json::json!("listen"), &serde_json::json!("Trunk Monitor"), &got["id"]));
        assert!(!std::fs::read_to_string(dir.join("access-state.json")).unwrap_or_default().contains(&token) && !serde_json::to_string(&*ctx.config.lock().unwrap()).unwrap().contains(&token), "kept by its hash, and not in the config");
        // What a person does, an app's token doesn't: allow another, add a passkey.
        assert_eq!(http(addr, "POST", "/api/app/approve", &app, Some(&ask)).await.0, 401, "an app allows no app");
        let local = format!("localhost:{}", addr.port());
        assert_eq!(http(addr, "POST", "/api/passkey/register/start", &[app[0], ("host", &local)], Some(r#"{"name":"Key"}"#)).await.0, 401);
        assert_eq!(http(addr, "POST", "/api/passkey/register/start", &[("cookie", &cookie), ("host", &local)], Some(r#"{"name":"Key"}"#)).await.0, 200, "its user does");
        assert_eq!(http(addr, "GET", &format!("/app/sign-in?{query}&token={token}"), &page, None).await.0, 401);
        // Listed: for its user, for itself, and every user's for an admin.
        let listed = |headers: Vec<(&'static str, String)>| async move {
            let h: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
            let list = serde_json::from_str::<serde_json::Value>(&http(addr, "GET", "/api/apps", &h, None).await.2).unwrap_or_default();
            list.as_array().unwrap().iter().map(|a| format!("{} {} {}", a["user"].as_str().unwrap(), a["name"].as_str().unwrap(), a["access"].as_str().unwrap())).collect::<Vec<_>>()
        };
        let admin = format!("Bearer {luke}");
        assert_eq!(listed(vec![("cookie", cookie.clone())]).await, ["kiosk Trunk Monitor listen"]);
        assert_eq!(listed(vec![("authorization", format!("Bearer {token}"))]).await, ["kiosk Trunk Monitor listen"]);
        assert_eq!(listed(vec![("authorization", admin.clone())]).await, ["kiosk Trunk Monitor listen"]);
        // No link given: the page shows the code. A token sent says who as well: a program allows an app of its own.
        let paste = serde_json::json!({ "request": format!("client_id=Script&code_challenge={challenge}&scope=control") }).to_string();
        let (code, _, shown) = http(addr, "POST", "/api/app/approve", &[("authorization", &admin)], Some(&paste)).await;
        assert_eq!(code, 200, "{shown}");
        let (_, script) = redeem(json(&shown)["code"].as_str().unwrap().to_string(), verifier).await;
        let script_token = script["access_token"].as_str().unwrap().to_string();
        let script_auth = format!("Bearer {script_token}");
        assert_eq!((script["access"].as_str(), http(addr, "GET", "/api/v1/export/calls", &[("authorization", &script_auth)], None).await.0), (Some("control"), 200), "luke's: control");
        assert_eq!(listed(vec![("authorization", admin.clone())]).await.len(), 2);
        assert_eq!(listed(vec![("cookie", cookie.clone())]).await.len(), 1, "a View user's own");
        assert_eq!(listed(vec![("authorization", script_auth.clone())]).await, ["luke Script control"], "itself, admin or not");
        // An admin's app does what an admin does, but for who signs in.
        let mut req = format!("ws://{addr}/api/ws").into_client_request().unwrap();
        req.headers_mut().insert("authorization", script_auth.parse().unwrap());
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        ws.send(Ws::Text(r#"{"type":"createToken","id":1,"name":"mine","access":"control"}"#.into())).await.unwrap();
        let mut config = serde_json::to_value(&*ctx.config.lock().unwrap()).unwrap();
        config["server"]["auth"]["anonymous"] = "listen".into();
        ws.send(Ws::Text(serde_json::json!({ "type": "setConfig", "config": config, "version": 1 }).to_string().into())).await.unwrap();
        let mut refusals = 0;
        while refusals < 2 {
            let m = tokio::time::timeout(std::time::Duration::from_secs(10), ws.next()).await.unwrap().unwrap().unwrap();
            let v: serde_json::Value = m.to_text().ok().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
            assert_ne!(v["type"], "token", "no token made by an app");
            refusals += (v["type"] == "error" && v.to_string().contains("An app's token doesn't change who signs in")) as usize;
        }
        let auth = ctx.config.lock().unwrap().server.auth.clone();
        assert!(!auth.users.contains_key("mine") && auth.anonymous.is_none());
        // Removed: by another user, never; by its user, by its id; its socket closes.
        let by_id = |id: &serde_json::Value| serde_json::json!({ "id": id }).to_string();
        assert_eq!(http(addr, "POST", "/api/app/revoke", &[("cookie", &cookie)], Some(&by_id(&script["id"]))).await.0, 403, "another user's, by a View user");
        assert_eq!(http(addr, "POST", "/api/app/revoke", &app, Some(&by_id(&script["id"]))).await.0, 403, "by another app");
        assert_eq!(http(addr, "POST", "/api/app/revoke", &[], Some(&by_id(&script["id"]))).await.0, 403, "by nobody");
        assert_eq!(http(addr, "POST", "/api/app/revoke", &[("authorization", &admin)], Some(&by_id(&script["id"]))).await.0, 200);
        let closed = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                if let Some(Ok(Ws::Close(_))) | None | Some(Err(_)) = ws.next().await {
                    return;
                }
            }
        });
        assert!(closed.await.is_ok(), "its socket closed");
        assert_eq!(http(addr, "GET", "/api/v1/calls", &[("authorization", &script_auth)], None).await.0, 401, "removed");
        // By whoever holds its token (the app, signing out): and that's told nothing either way.
        assert_eq!(http(addr, "POST", "/api/app/revoke", &[], Some(r#"{"token":"trpa_nope"}"#)).await.0, 200);
        assert_eq!(http(addr, "POST", "/api/app/revoke", &[], Some(&format!("token={token}"))).await.0, 200);
        assert_eq!(http(addr, "GET", "/api/v1/calls", &app, None).await.0, 401, "signed out");
        assert!(listed(vec![("authorization", admin.clone())]).await.is_empty());
        // Signing out with an app's token is the same; so is its user signed out everywhere.
        let again = || async {
            let (_, _, to) = http(addr, "POST", "/api/app/approve", &[("cookie", &cookie)], Some(&ask)).await;
            redeem(code_of(serde_json::from_str::<serde_json::Value>(&to).unwrap()["to"].as_str().unwrap()), verifier).await.1["access_token"].as_str().unwrap().to_string()
        };
        let token = format!("Bearer {}", again().await);
        assert_eq!(http(addr, "POST", "/api/logout", &[("authorization", &token)], Some("")).await.0, 204);
        assert_eq!(http(addr, "GET", "/api/v1/calls", &[("authorization", &token)], None).await.0, 401, "signed out");
        let token = format!("Bearer {}", again().await);
        let (_, _, to) = http(addr, "POST", "/api/app/approve", &[("cookie", &cookie)], Some(&ask)).await;
        ctx.sessions.sign_out(&ctx.config.lock().unwrap().server.auth.clone(), "kiosk").unwrap();
        assert_eq!(http(addr, "GET", "/api/v1/calls", &[("authorization", &token)], None).await.0, 401, "signed out everywhere");
        assert_eq!(no(redeem(code_of(json(&to)["to"].as_str().unwrap()), verifier).await), refused, "a code from before then, too");
        // An interface's page allows nobody (as whoever's signed in there); another origin's neither.
        ctx.config.lock().unwrap().server.interfaces.insert("wall".into(), trunk_app::config::Interface { port: 8081, ..Default::default() });
        let (_tx, stop) = tokio::sync::watch::channel(false);
        let wall = super::test_server(&ctx, super::Door::Interface { id: "wall".into(), stop }).await;
        let kiosk_token = format!("Bearer {kiosk}");
        assert_eq!(http(wall, "POST", "/api/app/approve", &[("authorization", &kiosk_token)], Some(&ask)).await.0, 403, "an interface's port");
        assert_eq!(json(&http(wall, "GET", "/api/session", &[], None).await.2)["appSignIn"], false);
        assert_eq!(http(addr, "POST", "/api/app/approve", &[("authorization", &kiosk_token), ("origin", "https://evil.example")], Some(&ask)).await.0, 403, "another origin's page");
        // Where an OAuth library finds it all.
        let meta = json(&http(addr, "GET", "/.well-known/oauth-authorization-server", &[], None).await.2);
        assert_eq!((meta["authorization_endpoint"].as_str(), meta["token_endpoint"].as_str(), &meta["code_challenge_methods_supported"]), (Some(format!("http://{addr}/app/sign-in").as_str()), Some(format!("http://{addr}/api/app/token").as_str()), &serde_json::json!(["S256"])));
        assert_eq!(http(wall, "GET", "/.well-known/oauth-authorization-server", &[], None).await.0, 404);
        // Signing in off: nothing to allow.
        ctx.config.lock().unwrap().server.auth.enabled = false;
        assert_eq!(http(addr, "POST", "/api/app/approve", &[], Some(&ask)).await.0, 400);
        assert_eq!(json(&http(addr, "GET", "/api/session", &[], None).await.2)["appSignIn"], false);
        assert_eq!(http(addr, "GET", "/app/sign-in", &page, None).await.0, 200, "the page says so");
    }

    /// With signing in on, a request without a token gets nothing but the
    /// version, signing in, who it is and the API's static files (a browser
    /// asking for a page, the sign-in page); one with a token gets what its
    /// user's role allows; a session cookie counts only from this origin's
    /// pages, or a link followed here.
    #[tokio::test]
    async fn signing_in_guards_every_route() {
        let dir = crate::db::TestDir::new("signin-http");
        let (ctx, luke, kiosk) = signed_in_ctx(&dir, "signin-http");
        let addr = super::test_server(&ctx, super::Door::Builtin).await;
        let get = |path: &'static str, headers: Vec<(&'static str, String)>| async move {
            let h: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
            http(addr, "GET", path, &h, None).await
        };
        let bearer = |s: &str| vec![("authorization", format!("Bearer {s}"))];
        for p in ["/api/v1/calls", "/calls/x.wav", "/api/ws", "/api/v1/export/calls", "/api/v1/storage", "/api/nothing.js", "/store/screenshots/00"] {
            let (code, h, _) = get(p, vec![]).await;
            assert_eq!((code, h.get("www-authenticate").map(|v| v.to_str().unwrap())), (401, Some("Bearer")), "{p}");
        }
        // The API's static files hold nothing of the recorder's: a page on another origin imports client.js before signing in.
        for p in ["/api/client.js", "/api/docs", "/api/schema", "/api/protocol.ts", "/api/llms.txt", "/api/calls.openapi.yaml", "/api/examples/wall.html"] {
            assert_eq!(get(p, vec![]).await.0, 200, "{p}");
        }
        let (code, h, page) = get("/", vec![("accept", "text/html,*/*".into())]).await;
        assert!(code == 401 && page.contains("/api/login") && h["content-type"].to_str().unwrap().starts_with("text/html"), "{code} {page}");
        let (code, h, page) = get("/signin", vec![]).await;
        assert!(code == 200 && page.contains("/api/login"), "/signin: the page, asked for");
        // Every answer: no Referer from its pages, no sniffing; the sign-in page in no frame; HSTS never over plain HTTP.
        ctx.config.lock().unwrap().server.tls = Some(trunk_app::config::Tls { cert: "c.pem".into(), key: "k.pem".into(), hsts: true });
        let hv = |h: &axum::http::HeaderMap, n: &str| h.get(n).map(|v| v.to_str().unwrap().to_string());
        assert_eq!((hv(&h, "referrer-policy"), hv(&h, "x-content-type-options"), hv(&h, "x-frame-options")), (Some("no-referrer".into()), Some("nosniff".into()), Some("DENY".into())));
        for (p, headers) in [("/api/v1/calls", vec![]), ("/api/version", vec![]), ("/api/session", vec![("origin", "https://evil.example".to_string())])] {
            let (code, h, _) = get(p, headers).await;
            assert_eq!((hv(&h, "referrer-policy"), hv(&h, "x-content-type-options"), hv(&h, "x-frame-options"), hv(&h, "strict-transport-security")), (Some("no-referrer".into()), Some("nosniff".into()), None, None), "{p} ({code})");
        }
        ctx.config.lock().unwrap().server.tls = None;
        assert_eq!(get("/signin", bearer(&luke)).await.0, 200, "signed in too");
        assert_eq!(get("/api/version", vec![]).await.0, 200, "a second launch still finds it");
        let (code, _, who) = get("/api/session", vec![]).await;
        assert_eq!((code, serde_json::from_str::<serde_json::Value>(&who).unwrap()), (200, serde_json::json!({ "auth": true, "access": null, "user": null, "proxy": false, "passkeys": false, "appSignIn": true })));
        // A token: what its user's role allows.
        assert_eq!(get("/api/v1/calls", bearer(&luke)).await.0, 200);
        assert_eq!(get("/calls/x.wav", bearer(&luke)).await.0, 404, "no such file, but let in");
        assert_eq!(get("/api/v1/calls", vec![("authorization", "Bearer trp_00".into())]).await.0, 401, "not a token");
        assert_eq!(get("/api/v1/calls", bearer(&kiosk)).await.0, 200);
        assert_eq!(get("/api/v1/export/calls", bearer(&kiosk)).await.0, 403, "exporting is control's");
        assert_eq!(get("/store/screenshots/00", bearer(&kiosk)).await.0, 403);
        assert_eq!(get("/api/v1/calls?token=", vec![]).await.0, 401);
        let q = format!("/api/v1/calls?token={kiosk}");
        let (code, _, _) = http(addr, "GET", &q, &[], None).await;
        assert_eq!(code, 200, "?token=");
        // Signing in: this recorder's cookie, holding a session (not the secret), and who signed in.
        let (code, h, who) = http(addr, "POST", "/api/login", &[("content-type", "application/json")], Some(&format!(r#"{{"token":"{luke}"}}"#))).await;
        let set = h.get("set-cookie").map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
        let (name, value) = set.split_once(';').and_then(|(c, _)| c.split_once('=')).map(|(n, v)| (n.to_string(), v.to_string())).unwrap_or_default();
        assert_eq!((code, serde_json::from_str::<serde_json::Value>(&who).unwrap()), (200, serde_json::json!({ "access": "control", "user": "luke" })));
        assert!(name.starts_with("trp_") && value.starts_with("luke.") && !set.contains(&luke), "{set}");
        assert!(set.contains("; Path=/; Max-Age=2592000; HttpOnly; SameSite=Lax") && !set.contains("Secure"), "{set}");
        assert!(matches!(ctx.sessions.verify(&value), Some(super::Who::User { name, credential, until: Some(_) }) if name == "luke" && credential == crate::toolkit::sha256_hex(luke.as_bytes())));
        let (_, h, _) = http(addr, "POST", "/api/login", &[("x-forwarded-proto", "https")], Some(&luke)).await;
        assert!(h["set-cookie"].to_str().unwrap().ends_with("; Secure"), "behind https; and the secret alone is a body too");
        let (_, _, who) = http(addr, "POST", "/api/login", &[], Some(&kiosk)).await;
        assert_eq!(serde_json::from_str::<serde_json::Value>(&who).unwrap(), serde_json::json!({ "access": "listen", "user": "kiosk" }));
        assert_eq!(http(addr, "POST", "/api/login", &[], Some(r#"{"token":"trp_nope"}"#)).await.0, 401);
        let cookie = format!("{name}={value}");
        let session = |extra: Vec<(&'static str, String)>| {
            let mut h = vec![("cookie", cookie.clone())];
            h.extend(extra);
            async move { serde_json::from_str::<serde_json::Value>(&get("/api/session", h).await.2).unwrap() }
        };
        assert_eq!(session(vec![]).await, serde_json::json!({ "auth": true, "access": "control", "user": "luke", "proxy": false, "passkeys": false, "appSignIn": true }), "127.0.0.1: no passkeys");
        assert_eq!(session(vec![("sec-fetch-site", "same-origin".into())]).await["access"], "control");
        // The user's own passkeys, by name and when added: never another's, never a key.
        {
            let mut c = ctx.config.lock().unwrap();
            let pk = |name: &str, id: &str| crate::config::AuthPasskey { name: name.into(), created: 1_763_200_000, id: id.into(), key: serde_json::json!({ "secret": "public key" }) };
            c.server.auth.users.get_mut("luke").unwrap().passkeys = vec![pk("Mac Safari", "BAUG")];
            c.server.auth.users.get_mut("kiosk").unwrap().passkeys = vec![pk("Wall tablet", "AQID")];
        }
        let own = session(vec![]).await;
        assert_eq!(own["ownPasskeys"], serde_json::json!([{ "id": "BAUG", "name": "Mac Safari", "created": 1_763_200_000 }]));
        assert!(!own.to_string().contains("Wall tablet") && !own.to_string().contains("public key"), "{own}");
        let anon = serde_json::from_str::<serde_json::Value>(&get("/api/session", vec![]).await.2).unwrap();
        assert!(anon.get("ownPasskeys").is_none(), "not signed in: none");
        let (_, _, viewer) = get("/api/session", bearer(&kiosk)).await;
        assert_eq!(serde_json::from_str::<serde_json::Value>(&viewer).unwrap()["ownPasskeys"][0]["name"], "Wall tablet", "a View user: theirs");
        for u in ["luke", "kiosk"] {
            ctx.config.lock().unwrap().server.auth.users.get_mut(u).unwrap().passkeys.clear();
        }
        assert_eq!(session(vec![("sec-fetch-site", "same-site".into())]).await["access"], serde_json::Value::Null, "another port's page: its cookie doesn't count");
        let link = vec![("sec-fetch-site", "cross-site".into()), ("sec-fetch-mode", "navigate".into()), ("sec-fetch-dest", "document".into())];
        assert_eq!(session(link).await["user"], "luke", "a link followed here arrives signed in");
        assert_eq!(get("/api/v1/calls", vec![("cookie", format!("{name}={luke}"))]).await.0, 401, "a secret in the cookie is no session");
        // Signing out: this recorder's cookie alone (another recorder on this host name keeps its own).
        let (code, h, _) = http(addr, "POST", "/api/logout", &[("cookie", &format!("other=1; trp_0badc0de=x; {cookie}"))], None).await;
        let cleared: Vec<&str> = h.get_all("set-cookie").iter().map(|v| v.to_str().unwrap()).collect();
        assert_eq!((code, cleared), (204, vec![format!("{name}=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax").as_str()]));
        // The user's token made again: the session no longer signs in.
        let remade = ctx.config.lock().unwrap().server.auth.users["luke"].clone();
        ctx.config.lock().unwrap().server.auth.users.get_mut("luke").unwrap().token.as_mut().unwrap().hash = crate::toolkit::sha256_hex(b"another");
        assert_eq!(session(vec![]).await["user"], serde_json::Value::Null, "remade: signed out");
        ctx.config.lock().unwrap().server.auth.users.insert("luke".into(), remade);
        // An allowed origin's page: its preflight is answered without a token, then its Bearer
        // token counts and its cookie doesn't; another origin's preflight is refused as ever.
        ctx.config.lock().unwrap().server.allowed_origins = vec!["https://app.example".into()];
        let ask = |origin: &str| vec![("origin", origin.to_string()), ("access-control-request-method", "GET".to_string()), ("access-control-request-headers", "authorization".to_string())];
        let options = |headers: Vec<(&'static str, String)>| async move {
            let h: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
            http(addr, "OPTIONS", "/api/v1/calls", &h, None).await
        };
        let (code, h, _) = options(ask("https://app.example")).await;
        let hv = |n: &str| h.get(n).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
        assert_eq!((code, hv("access-control-allow-origin"), hv("access-control-allow-methods"), hv("access-control-allow-headers"), hv("access-control-max-age"), hv("vary")),
                   (204, "https://app.example".into(), "GET, POST".into(), "Authorization, Content-Type".into(), "600".into(), "Origin".into()));
        assert!(h.get("access-control-allow-credentials").is_none(), "its cookies stay unusable");
        let from_app = |mut extra: Vec<(&'static str, String)>| {
            extra.push(("origin", "https://app.example".into()));
            extra
        };
        let (code, h, _) = get("/api/v1/calls", from_app(bearer(&luke))).await;
        assert_eq!((code, h.get("access-control-allow-origin").map(|v| v.to_str().unwrap())), (200, Some("https://app.example")));
        assert_eq!(get("/api/v1/calls", from_app(vec![("cookie", cookie.clone())])).await.0, 401, "another origin's page: its cookie doesn't count");
        assert_eq!(options(ask("https://evil.example")).await.0, 403);
        ctx.config.lock().unwrap().server.allowed_origins = vec![];
        // Anonymous listen: reading, but not exporting.
        ctx.config.lock().unwrap().server.auth.anonymous = Some(crate::config::ApiAccess::Listen);
        assert_eq!(get("/api/v1/calls", vec![]).await.0, 200);
        assert_eq!(get("/api/v1/export/calls", vec![]).await.0, 403);
        // A token sent that's no one's (removed, mistyped), nothing else saying who, is refused, not taken as anonymous; the WebSocket too.
        let wrong = format!("trp_{}", "0".repeat(64));
        for (p, h) in [("/api/v1/calls", bearer(&wrong)), ("/api/ws", bearer(&wrong)), ("/calls/x.wav", bearer(&wrong))] {
            let (code, h, _) = get(p, h).await;
            assert_eq!((code, h.get("www-authenticate").map(|v| v.to_str().unwrap())), (401, Some(r#"Bearer error="invalid_token""#)), "{p}");
        }
        assert_eq!(http(addr, "GET", &format!("/api/v1/calls?token={wrong}"), &[], None).await.0, 401, "?token=");
        assert_eq!(get("/api/v1/calls", [bearer(&wrong), vec![("cookie", cookie.clone())]].concat()).await.0, 200, "a session still says who");
        assert_eq!(get("/api/schema", bearer(&wrong)).await.0, 200, "what's open to anyone still answers");
        assert_eq!(get("/api/v1/calls", vec![("authorization", "Bearer ".into())]).await.0, 200, "no secret in it: none sent");
        // Off: the port's access, as ever; signing in still says who (the user's role, not the port's).
        ctx.config.lock().unwrap().server.auth.enabled = false;
        assert_eq!(get("/api/v1/export/calls", vec![]).await.0, 200);
        let (code, _, who) = http(addr, "POST", "/api/login", &[], Some(&kiosk)).await;
        assert_eq!((code, serde_json::from_str::<serde_json::Value>(&who).unwrap()), (200, serde_json::json!({ "access": "listen", "user": "kiosk" })));
        assert_eq!(get("/signin", vec![]).await.0, 200);
    }

    /// Passkeys: usable on localhost or the host name, on the built-in
    /// interface's port alone (the session says, and where they are); signing
    /// in with one is open, adding one is for a user signed in; an
    /// interface's port refuses both, another origin's page may do neither; a
    /// bogus answer signs nobody in. Then the whole of it over HTTP, with a
    /// software key: added (saved), signed in with (the cookie), an answer
    /// made on the interface's page refused, and signed out once removed.
    #[tokio::test]
    async fn passkeys_add_and_sign_in() {
        let dir = crate::db::TestDir::new("passkey-http");
        let (ctx, luke, kiosk) = signed_in_ctx(&dir, "passkey-http");
        ctx.config.lock().unwrap().server.interfaces.insert("wall".into(), trunk_app::config::Interface { port: 8081, ..Default::default() });
        let (_tx, stop) = tokio::sync::watch::channel(false);
        let addr = super::test_server(&ctx, super::Door::Builtin).await;
        let wall = super::test_server(&ctx, super::Door::Interface { id: "wall".into(), stop }).await;
        let (local, port) = (format!("localhost:{}", addr.port()), addr.port());
        let json = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap_or_default();
        let session = |headers: Vec<(&'static str, String)>| async move {
            let h: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
            serde_json::from_str::<serde_json::Value>(&http(addr, "GET", "/api/session", &h, None).await.2).unwrap()
        };
        assert_eq!(session(vec![]).await["passkeys"], false, "127.0.0.1");
        assert!(session(vec![]).await.get("passkeyOrigin").is_none());
        let here = session(vec![("host", local.clone())]).await;
        assert_eq!((&here["passkeys"], &here["passkeyOrigin"]), (&true.into(), &format!("http://localhost:{port}").into()), "localhost, at this port");
        let on_wall = |extra: Vec<(&'static str, String)>| {
            let mut h = vec![("host", format!("localhost:{}", wall.port()))];
            h.extend(extra);
            h
        };
        let h: Vec<(String, String)> = on_wall(vec![]).into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        let hr: Vec<(&str, &str)> = h.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let there = json(&http(wall, "GET", "/api/session", &hr, None).await.2);
        assert_eq!((&there["passkeys"], &there["passkeyOrigin"]), (&false.into(), &format!("http://localhost:{port}").into()), "an interface's port: none there, but where they are");
        let named = vec![("host", format!("radio.ts.net:{port}")), ("x-forwarded-proto", "https".to_string())];
        assert_eq!(http(addr, "GET", "/api/session", &[("host", "radio.ts.net")], None).await.0, 403, "bound to localhost, another name is refused");
        ctx.config.lock().unwrap().server.hostname = "radio.ts.net".into();
        let at_name = session(named.clone()).await;
        assert_eq!((&at_name["passkeys"], &at_name["passkeyOrigin"]), (&true.into(), &"https://radio.ts.net".into()), "the host name: https, at 443 (no HTTPS here: a proxy's in front)");
        let plain = session(vec![("host", format!("radio.ts.net:{port}"))]).await;
        assert_eq!(plain["passkeyOrigin"], "https://radio.ts.net", "what the request says is no say");
        ctx.config.lock().unwrap().server.hostname = format!("radio.ts.net:{port}");
        assert_eq!(session(named.clone()).await["passkeyOrigin"], format!("https://radio.ts.net:{port}"), "the port written in server.hostname");
        ctx.config.lock().unwrap().server.hostname = "radio.ts.net".into();
        // Signing in starts for anyone, on a host passkeys work on.
        let post = |path: &'static str, headers: Vec<(&'static str, String)>, body: Option<String>| async move {
            let h: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
            http(addr, "POST", path, &h, body.as_deref()).await
        };
        let host = vec![("host", local.clone())];
        let (code, _, started) = post("/api/passkey/login/start", host.clone(), None).await;
        let started = json(&started);
        assert!(code == 200 && started["id"].is_string() && started["options"]["publicKey"]["challenge"].is_string(), "{code} {started}");
        assert_eq!(post("/api/passkey/login/start", vec![], None).await.0, 400, "127.0.0.1: no passkeys");
        let (code, _, why) = post("/api/passkey/login/finish", host.clone(), Some(format!(r#"{{"id":{},"credential":{{"id":"x"}}}}"#, started["id"]))).await;
        assert!(code == 401 && why.contains("Not a passkey"), "{code} {why}");
        // Adding: signed in, on a control port.
        let name = Some(r#"{"name":"Test key"}"#.to_string());
        assert_eq!(post("/api/passkey/register/start", host.clone(), name.clone()).await.0, 401, "nobody signed in");
        let as_ = |secret: &str| vec![("host", local.clone()), ("authorization", format!("Bearer {secret}"))];
        assert_eq!(post("/api/passkey/register/start", as_(&kiosk), name.clone()).await.0, 200, "a View user adds their own");
        // An interface's port: none of it (its page could have an answer made for the built-in port's sign-in).
        let wall_post = |path: &'static str, extra: Vec<(&'static str, String)>, body: Option<String>| {
            let h = on_wall(extra);
            async move {
                let h: Vec<(&str, &str)> = h.iter().map(|(k, v)| (*k, v.as_str())).collect();
                http(wall, "POST", path, &h, body.as_deref()).await
            }
        };
        assert_eq!(wall_post("/api/passkey/register/start", vec![("authorization", format!("Bearer {luke}"))], name.clone()).await.0, 403, "not through an interface's port");
        let (code, _, why) = wall_post("/api/passkey/login/start", vec![], None).await;
        assert!(code == 403 && why.contains(&format!("http://localhost:{port}/signin")), "{code} {why}");
        assert_eq!(wall_post("/api/passkey/login/finish", vec![], Some(format!(r#"{{"id":{},"credential":{{}}}}"#, started["id"]))).await.0, 403);
        // Another origin's page: not even one allowedOrigins lets in.
        ctx.config.lock().unwrap().server.allowed_origins = vec!["https://app.example".into()];
        let mut from_app = as_(&luke);
        from_app.push(("origin", "https://app.example".into()));
        assert_eq!(post("/api/passkey/register/start", from_app, name.clone()).await.0, 403);
        assert_eq!(post("/api/passkey/login/start", vec![("host", local.clone()), ("origin", "https://app.example".into())], None).await.0, 403);
        let mut same = as_(&luke);
        same.push(("origin", format!("http://{local}")));
        // The whole of it, from this recorder's own page.
        let key = crate::access::passkey::soft::Key::new();
        let (code, _, started) = post("/api/passkey/register/start", same.clone(), name.clone()).await;
        let started = json(&started);
        assert_eq!(code, 200, "{started}");
        let made = key.create(&started["options"]["publicKey"], &format!("http://{local}"), 0);
        let (code, _, added) = post("/api/passkey/register/finish", same.clone(), Some(serde_json::json!({ "id": started["id"], "credential": made }).to_string())).await;
        assert_eq!((code, json(&added)["name"].clone()), (200, "Test key".into()), "{added}");
        let saved = ctx.config.lock().unwrap().server.auth.users["luke"].passkeys.clone();
        assert!(saved.len() == 1 && std::fs::read_to_string(&ctx.config_path).unwrap().contains(&saved[0].id), "saved");
        // The interface's page, its server having started a sign-in on the built-in port: its answer's origin is the interface's. Refused.
        let (_, _, started) = post("/api/passkey/login/start", host.clone(), None).await;
        let started = json(&started);
        let relayed = key.get(&started["options"]["publicKey"], &format!("http://localhost:{}", wall.port()), 0, "luke");
        let (code, h, why) = post("/api/passkey/login/finish", host.clone(), Some(serde_json::json!({ "id": started["id"], "credential": relayed }).to_string())).await;
        assert!(code == 401 && h.get("set-cookie").is_none() && why.contains(&format!("work at http://localhost:{port} alone")), "{code} {why}");
        let (_, _, started) = post("/api/passkey/login/start", host.clone(), None).await;
        let started = json(&started);
        let answer = key.get(&started["options"]["publicKey"], &format!("http://{local}"), 0, "luke");
        let finish = Some(serde_json::json!({ "id": started["id"], "credential": answer }).to_string());
        let (code, h, who) = post("/api/passkey/login/finish", host.clone(), finish.clone()).await;
        assert_eq!((code, json(&who)), (200, serde_json::json!({ "access": "control", "user": "luke" })));
        let cookie = h["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
        assert_eq!(ctx.sessions.verify(cookie.split_once('=').unwrap().1).unwrap().grants(&ctx.config.lock().unwrap().server.auth, &ctx.sessions), Some(crate::config::ApiAccess::Control));
        let signed = session(vec![("cookie", cookie.clone())]).await;
        assert_eq!((&signed["user"], &signed["access"]), (&"luke".into(), &"control".into()));
        let (code, _, why) = post("/api/passkey/login/finish", host.clone(), finish).await;
        assert!(code == 401 && why.contains("used already"), "the same answer again: {code} {why}");
        // Removed (a config edit, as Setup makes it): signed out.
        ctx.config.lock().unwrap().server.auth.users.get_mut("luke").unwrap().passkeys.clear();
        assert_eq!(session(vec![("cookie", cookie)]).await["user"], serde_json::Value::Null);
    }

    /// A passkey that counts its uses: its count kept as it goes up, beside
    /// the config (which doesn't change: nobody's edit is refused for a
    /// sign-in); when it can't be (its file can't be written), no sign-in.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_passkey_s_count_unsaved_signs_nobody_in() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::db::TestDir::new("passkey-count");
        let (ctx, luke, _) = signed_in_ctx(&dir, "passkey-count");
        let addr = super::test_server(&ctx, super::Door::Builtin).await;
        let local = format!("localhost:{}", addr.port());
        let origin = format!("http://{local}");
        let json = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap_or_default();
        let post = |path: &'static str, extra: Vec<(&'static str, String)>, body: Option<String>| {
            let mut h = vec![("host", local.clone()), ("origin", origin.clone())];
            h.extend(extra);
            async move {
                let h: Vec<(&str, &str)> = h.iter().map(|(k, v)| (*k, v.as_str())).collect();
                http(addr, "POST", path, &h, body.as_deref()).await
            }
        };
        let key = crate::access::passkey::soft::Key::new();
        let as_luke = vec![("authorization", format!("Bearer {luke}"))];
        let started = json(&post("/api/passkey/register/start", as_luke.clone(), Some(r#"{"name":"Key"}"#.into())).await.2);
        let made = key.create(&started["options"]["publicKey"], &origin, 1);
        assert_eq!(post("/api/passkey/register/finish", as_luke, Some(serde_json::json!({ "id": started["id"], "credential": made }).to_string())).await.0, 200);
        let sign_in = |n: u32| {
            let post = post.clone();
            let key = &key;
            let origin = origin.clone();
            async move {
                let started = json(&post("/api/passkey/login/start", vec![], None).await.2);
                let answer = key.get(&started["options"]["publicKey"], &origin, n, "luke");
                post("/api/passkey/login/finish", vec![], Some(serde_json::json!({ "id": started["id"], "credential": answer }).to_string())).await
            }
        };
        let before = ctx.config.lock().unwrap().clone();
        let counter = || ctx.sessions.state.passkey(&ctx.config.lock().unwrap().server.auth.users["luke"].passkeys[0])["cred"]["counter"].clone();
        let id = before.server.auth.users["luke"].passkeys[0].id.clone();
        let on_disk = || json(&std::fs::read_to_string(ctx.config_path.with_file_name(crate::access::state::STATE_FILE)).unwrap())["passkeys"][&id]["cred"]["counter"].clone();
        let (code, h, _) = sign_in(5).await;
        assert!(code == 200 && h.get("set-cookie").is_some());
        assert_eq!((counter(), on_disk()), (5.into(), 5.into()), "kept");
        let folder = ctx.config_path.parent().unwrap().to_path_buf();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
        let (code, h, why) = sign_in(6).await;
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(code == 503 && h.get("set-cookie").is_none() && why.contains("count couldn't be saved"), "{code} {why}");
        // Not saved, not kept: the count in use is what's on disk.
        assert_eq!((counter(), on_disk()), (5.into(), 5.into()), "as on disk");
        let (code, _, _) = sign_in(6).await;
        assert_eq!(code, 200, "saved now");
        assert_eq!((counter(), on_disk()), (6.into(), 6.into()));
        assert_eq!(*ctx.config.lock().unwrap(), before, "no config changed");
    }

    /// An interface with `underPath` is on the built-in interface's port
    /// under /ui/<id>/, with its own access, guarded as on its own port; and
    /// gone from there, its sockets closed, once that's off.
    #[tokio::test]
    async fn an_interface_under_a_path_has_its_own_access() {
        use futures_util::StreamExt;
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let dir = crate::db::TestDir::new("under-path");
        let (ctx, luke, _) = signed_in_ctx(&dir, "under-path");
        let ui = dir.join("wall-ui");
        std::fs::create_dir_all(ui.join("sub")).unwrap();
        std::fs::write(ui.join("index.html"), "the wall").unwrap();
        std::fs::write(ui.join("sub/index.html"), "its sub").unwrap();
        let set = |under_path: bool| {
            let wall = trunk_app::config::Interface { port: 8081, path: ui.display().to_string(), under_path, ..Default::default() };
            ctx.config.lock().unwrap().server.interfaces.insert("wall".into(), wall);
            let cfg = ctx.config.lock().unwrap().clone();
            crate::interfaces::serve::reconcile_under_path(&ctx, &cfg);
        };
        set(false);
        let addr = super::test_server(&ctx, super::Door::Builtin).await;
        let bearer = format!("Bearer {luke}");
        let signed = [("authorization", bearer.as_str())];
        let get = |path: &'static str| http(addr, "GET", path, &signed, None);
        assert_ne!(get("/ui/wall/").await.2, "the wall", "off unless asked for");
        set(true);
        // (Signing in off for these: the client here drops its token as it's sent on to the slash.)
        ctx.config.lock().unwrap().server.auth.enabled = false;
        for (path, page) in [("/ui/wall/", "the wall"), ("/ui/wall", "the wall"), ("/ui/wall?x=1", "the wall"), ("/ui/wall/sub", "its sub"), ("/ui/wall/sub/", "its sub")] {
            let (code, h, body) = get(path).await;
            assert_eq!((code, body.as_str(), h["x-content-type-options"].to_str().unwrap()), (200, page, "nosniff"), "{path}");
        }
        ctx.config.lock().unwrap().server.auth.enabled = true;
        assert_ne!(get("/ui/wallet/").await.2, "the wall");
        assert_ne!(get("/ui/nope/").await.2, "the wall");
        // Its door, not the built-in interface's: an Admin only listens through it.
        assert_eq!((get("/api/v1/export/calls").await.0, get("/ui/wall/api/v1/export/calls").await.0), (200, 403));
        assert_eq!((get("/ui/wall/api/v1/calls").await.0, get("/ui/wall/api/client.js").await.0), (200, 200));
        assert_eq!(http(addr, "POST", "/ui/wall/api/passkey/login/start", &signed, Some("")).await.0, 403);
        // Guarded: signing in, and other sites' pages.
        let (code, _, page) = http(addr, "GET", "/ui/wall/", &[("accept", "text/html")], None).await;
        assert!(code == 401 && page.contains("/api/login"), "{code}");
        assert_eq!(http(addr, "GET", "/ui/wall/api/v1/calls", &[], None).await.0, 401);
        assert_eq!(http(addr, "GET", "/ui/wall/", &[signed[0], ("origin", "https://evil.example")], None).await.0, 403);
        assert_eq!(http(addr, "GET", "/ui/wall/", &[signed[0], ("host", "evil.example")], None).await.0, 403);
        // Its WebSocket.
        let mut req = format!("ws://{addr}/ui/wall/api/ws").into_client_request().unwrap();
        req.headers_mut().insert("authorization", bearer.parse().unwrap());
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        let hello = loop {
            let m = ws.next().await.expect("a hello").unwrap();
            let v: serde_json::Value = m.to_text().ok().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
            if v["type"] == "hello" {
                break v;
            }
        };
        assert_eq!((&hello["access"], &hello["user"]), (&"listen".into(), &"luke".into()));
        set(false);
        let closed = async { while let Some(Ok(m)) = ws.next().await { if m.is_close() { break } } };
        tokio::time::timeout(std::time::Duration::from_secs(5), closed).await.expect("closed once it's off");
        assert_ne!(get("/ui/wall/").await.2, "the wall");
    }

    /// A WebSocket is greeted with what it may do and as whom; a listen
    /// user can't change anything; through a listen interface's port, a
    /// control user only listens; and a user removed closes their sockets.
    /// The sign-in page is on every port.
    #[tokio::test]
    async fn a_socket_has_its_users_access_until_it_changes() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message as Ws};
        let dir = crate::db::TestDir::new("signin-ws");
        let (ctx, luke, kiosk) = signed_in_ctx(&dir, "signin-ws");
        ctx.config.lock().unwrap().server.interfaces.insert("wall".into(), trunk_app::config::Interface { port: 8081, ..Default::default() });
        let (_tx, stop) = tokio::sync::watch::channel(false);
        let builtin = super::test_server(&ctx, super::Door::Builtin).await;
        let wall = super::test_server(&ctx, super::Door::Interface { id: "wall".into(), stop }).await;
        // Connected with `secret` and greeted: the socket and its hello.
        let greeted = |addr: std::net::SocketAddr, secret: String| async move {
            let mut req = format!("ws://{addr}/api/ws").into_client_request().unwrap();
            req.headers_mut().insert("authorization", format!("Bearer {secret}").parse().unwrap());
            let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
            while let Some(Ok(m)) = ws.next().await {
                let v: serde_json::Value = m.to_text().ok().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
                if v["type"] == "hello" {
                    return (ws, v);
                }
            }
            panic!("no hello");
        };
        assert!(tokio_tungstenite::connect_async(format!("ws://{builtin}/api/ws")).await.is_err(), "no token: no socket");
        let (_, hello) = greeted(builtin, luke.clone()).await;
        assert_eq!((&hello["access"], &hello["user"]), (&"control".into(), &"luke".into()));
        assert!(hello["configPath"].is_string());
        let (_, hello) = greeted(wall, luke.clone()).await;
        assert_eq!(hello["access"], "listen", "the lower of the port's and the user's");
        let (code, h, page) = http(wall, "GET", "/signin", &[], None).await;
        assert!(code == 200 && page.contains("/api/login"), "an interface's port has it too, before its own folder");
        assert_eq!((h["referrer-policy"].to_str().unwrap(), h["x-content-type-options"].to_str().unwrap()), ("no-referrer", "nosniff"), "an interface's port's answers too");
        let (mut ws, hello) = greeted(builtin, kiosk.clone()).await;
        assert_eq!((&hello["access"], &hello["user"]), (&"listen".into(), &"kiosk".into()));
        ws.send(Ws::text(r#"{"type":"start"}"#)).await.unwrap();
        let refused = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while let Some(Ok(m)) = ws.next().await {
                let v: serde_json::Value = m.to_text().ok().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
                if v["type"] == "error" {
                    return v["message"].as_str().unwrap_or("").to_string();
                }
            }
            String::new()
        })
        .await
        .unwrap();
        assert!(refused.contains("\"kiosk\" may only listen") && refused.contains("\"start\""), "{refused}");
        // Removed: their socket is closed (it would be greeted afresh, but can't sign in now).
        let ctx2 = ctx.clone();
        tokio::task::spawn_blocking(move || super::edit_config(&ctx2, |c| drop(c.server.auth.users.remove("kiosk")))).await.unwrap().unwrap();
        let closed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                match ws.next().await {
                    Some(Ok(Ws::Close(_))) | None | Some(Err(_)) => return,
                    _ => {}
                }
            }
        })
        .await;
        assert!(closed.is_ok(), "closed once their user went");
    }

    /// Behind a proxy that signs people in: its header is who it says from
    /// its addresses alone (the test server's peer is 127.0.0.1), a token
    /// says who first, a name mapped is that user, one that's no user gets
    /// `other`'s; a socket signed in so is greeted as them, and closed once
    /// they're removed; a proxy set as it can't be isn't saved.
    #[tokio::test]
    async fn a_proxy_in_front_signs_people_in() {
        use futures_util::StreamExt;
        use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message as Ws};
        use trunk_app::config::AuthProxy;
        let dir = crate::db::TestDir::new("signin-proxy");
        let (ctx, _, kiosk) = signed_in_ctx(&dir, "signin-proxy");
        let proxy = |from: &str| {
            let mut p = AuthProxy { from: vec![from.into()], ..Default::default() };
            p.users.insert("luke@example.com".into(), "luke".into());
            p
        };
        ctx.config.lock().unwrap().server.auth.proxy = Some(proxy("127.0.0.0/8"));
        let addr = super::test_server(&ctx, super::Door::Builtin).await;
        let session = |headers: Vec<(&'static str, String)>| async move {
            let h: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
            serde_json::from_str::<serde_json::Value>(&http(addr, "GET", "/api/session", &h, None).await.2).unwrap()
        };
        let as_ = |name: &str| vec![("remote-user", name.to_string())];
        assert_eq!(session(as_("luke@example.com")).await, serde_json::json!({ "auth": true, "access": "control", "user": "luke", "proxy": true, "passkeys": false, "appSignIn": true }), "mapped");
        assert_eq!((session(as_("kiosk")).await["user"].clone(), session(as_("kiosk")).await["access"].clone()), ("kiosk".into(), "listen".into()), "the same name");
        assert_eq!(http(addr, "GET", "/api/v1/export/calls", &[("remote-user", "luke@example.com")], None).await.0, 200, "control's, let in");
        let mut both = as_("luke@example.com");
        both.push(("authorization", format!("Bearer {kiosk}")));
        assert_eq!((session(both.clone()).await["user"].clone(), session(both).await["proxy"].clone()), ("kiosk".into(), false.into()), "a token says who first");
        assert_eq!(session(as_("stranger")).await["access"], serde_json::Value::Null, "no user, other none: not signed in");
        assert_eq!(http(addr, "GET", "/api/v1/calls", &[("remote-user", "stranger")], None).await.0, 401);
        ctx.config.lock().unwrap().server.auth.proxy.as_mut().unwrap().other = Some(crate::config::ApiAccess::Listen);
        assert_eq!(session(as_("stranger")).await["access"], "listen", "other's");
        let mut cross = as_("luke@example.com");
        cross.push(("sec-fetch-site", "cross-site".into()));
        assert_eq!(session(cross).await["access"], serde_json::Value::Null, "another site's page: the header counts where the cookie would, so it's anonymous");
        // Not from the proxy's addresses: ignored.
        ctx.config.lock().unwrap().server.auth.proxy = Some(proxy("10.0.0.1"));
        assert_eq!(session(as_("luke@example.com")).await["user"], serde_json::Value::Null, "127.0.0.1 isn't the proxy now");
        ctx.config.lock().unwrap().server.auth.proxy = Some(proxy("127.0.0.1"));
        // A socket: greeted as them; closed once they're removed.
        let mut req = format!("ws://{addr}/api/ws").into_client_request().unwrap();
        req.headers_mut().insert("remote-user", "luke@example.com".parse().unwrap());
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        let hello = loop {
            let v: serde_json::Value = ws.next().await.unwrap().unwrap().to_text().ok().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
            if v["type"] == "hello" {
                break v;
            }
        };
        assert_eq!((&hello["access"], &hello["user"]), (&"control".into(), &"luke".into()));
        let ctx2 = ctx.clone();
        tokio::task::spawn_blocking(move || super::edit_config(&ctx2, |c| {
            // (Another who can sign in stays: a config nobody could turn signing in off again isn't accepted.)
            c.server.auth.users.remove("luke");
            drop(crate::access::add_user(&mut c.server.auth, "admin", crate::config::ApiAccess::Control));
        }))
        .await
        .unwrap()
        .unwrap();
        let closed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                match ws.next().await {
                    Some(Ok(Ws::Close(_))) | None | Some(Err(_)) => return,
                    _ => {}
                }
            }
        })
        .await;
        assert!(closed.is_ok(), "closed once luke went");
        // A proxy set as it can't be: not saved, and said why.
        use super::{command, Subs};
        use trunk_app::protocol::{Command, ToClient};
        let (mut listen, mut subs) = (None, Subs { ctx: ctx.clone(), topics: Default::default() });
        let version = ctx.config_version.load(std::sync::atomic::Ordering::SeqCst);
        let mut c = serde_json::to_value(ctx.config.lock().unwrap().clone()).unwrap();
        c["server"]["auth"]["proxy"]["from"] = serde_json::json!(["127.0.0.1", "10.0.0.0/40"]);
        match command(&ctx, Command::SetConfig { config: c, version }, &mut listen, &mut subs).await {
            Some(ToClient::ConfigSaved { error: Some(e), .. }) => assert!(e.contains("10.0.0.0/40"), "{e}"),
            r => panic!("not refused: {:?}", r.map(|m| m.to_value())),
        }
        assert_eq!(ctx.config.lock().unwrap().server.auth.proxy.as_ref().unwrap().from, vec!["127.0.0.1".to_string()]);
    }

    /// Behind Cloudflare Tunnel (cloudflared on this computer, plain HTTP to
    /// localhost, the browser on https://radio.example.com): let in once
    /// `server.hostname` names it, signed in with a `Secure` cookie, and
    /// passkeys there (its relying party the host name, its origin https with
    /// no port). With Access in front too (`proxy.cloudflare`): who its token
    /// says, from any address; its email header alone nobody; a token first;
    /// another site's page nobody; a socket as them.
    #[tokio::test]
    async fn behind_cloudflare_tunnel_and_access() {
        use crate::access::cloudflare::tests::{certs, claims, TestKey, AUD};
        use futures_util::StreamExt;
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let dir = crate::db::TestDir::new("signin-cloudflare");
        let (ctx, luke, kiosk) = signed_in_ctx(&dir, "signin-cloudflare");
        let addr = super::test_server(&ctx, super::Door::Builtin).await;
        let json = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap_or_default();
        let call = |method: &'static str, path: &'static str, headers: Vec<(&'static str, String)>, body: Option<String>| async move {
            let h: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
            http(addr, method, path, &h, body.as_deref()).await
        };
        // What cloudflared passes on: the browser's Host and Origin, and that it came over https.
        let tunnel = |mut extra: Vec<(&'static str, String)>| {
            extra.extend([("host", "radio.example.com".to_string()), ("origin", "https://radio.example.com".to_string()), ("x-forwarded-proto", "https".to_string()), ("cf-connecting-ip", "203.0.113.9".to_string())]);
            extra
        };
        let (code, _, why) = call("GET", "/api/session", tunnel(vec![]), None).await;
        assert!(code == 403 && why.contains("only answers to localhost"), "no server.hostname: refused ({code} {why})");
        ctx.config.lock().unwrap().server.hostname = "radio.example.com".into();
        let (code, _, who) = call("GET", "/api/session", tunnel(vec![]), None).await;
        assert_eq!((code, json(&who)), (200, serde_json::json!({ "auth": true, "access": null, "user": null, "proxy": false, "passkeys": true, "passkeyOrigin": "https://radio.example.com", "appSignIn": true })), "named: let in, passkeys there");
        let (code, h, _) = call("POST", "/api/login", tunnel(vec![]), Some(luke.clone())).await;
        assert!(code == 200 && h["set-cookie"].to_str().unwrap().ends_with("; Secure"), "{code} {h:?}");
        // Passkeys over the tunnel: added and signed in with, from https://radio.example.com (no port).
        let key = crate::access::passkey::soft::Key::new();
        let name = Some(r#"{"name":"Phone"}"#.to_string());
        let (code, _, started) = call("POST", "/api/passkey/register/start", tunnel(vec![("authorization", format!("Bearer {luke}"))]), name).await;
        let started = json(&started);
        assert_eq!((code, &started["options"]["publicKey"]["rp"]["id"]), (200, &"radio.example.com".into()), "{started}");
        let made = key.create(&started["options"]["publicKey"], "https://radio.example.com", 0);
        let (code, _, added) = call("POST", "/api/passkey/register/finish", tunnel(vec![("authorization", format!("Bearer {luke}"))]), Some(serde_json::json!({ "id": started["id"], "credential": made }).to_string())).await;
        assert_eq!(code, 200, "{added}");
        let (_, _, started) = call("POST", "/api/passkey/login/start", tunnel(vec![]), None).await;
        let started = json(&started);
        assert_eq!(started["options"]["publicKey"]["rpId"], "radio.example.com", "{started}");
        let plain = key.get(&started["options"]["publicKey"], "http://radio.example.com", 1, "luke");
        let (code, _, _) = call("POST", "/api/passkey/login/finish", tunnel(vec![]), Some(serde_json::json!({ "id": started["id"], "credential": plain }).to_string())).await;
        assert_eq!(code, 401, "an http:// origin isn't the page's");
        let (_, _, started) = call("POST", "/api/passkey/login/start", tunnel(vec![]), None).await;
        let started = json(&started);
        let answer = key.get(&started["options"]["publicKey"], "https://radio.example.com", 2, "luke");
        let (code, h, who) = call("POST", "/api/passkey/login/finish", tunnel(vec![]), Some(serde_json::json!({ "id": started["id"], "credential": answer }).to_string())).await;
        assert_eq!((code, json(&who)), (200, serde_json::json!({ "access": "control", "user": "luke" })));
        assert!(h["set-cookie"].to_str().unwrap().ends_with("; Secure"));
        // Access in front: its token, checked against the team's keys (served here, not fetched), from an address not listed.
        let a = TestKey::new("a");
        let served = certs(&[&a]);
        ctx.cloudflare.use_source(move |team| if team == "https://radio.cloudflareaccess.com" { Ok(served.clone()) } else { Err("another team".into()) });
        let mut proxy = trunk_app::config::AuthProxy { from: vec!["10.0.0.1".into()], cloudflare: Some(trunk_app::config::AuthCloudflare { team: "radio".into(), aud: AUD.into() }), ..Default::default() };
        proxy.users.insert("luke@example.com".into(), "luke".into());
        ctx.config.lock().unwrap().server.auth.proxy = Some(proxy);
        let now = crate::clock::unix_s() as u64;
        let token = a.sign(&claims("luke@example.com", now));
        let session = |extra: Vec<(&'static str, String)>| async move { json(&call("GET", "/api/session", tunnel(extra), None).await.2) };
        let mapped = session(vec![("cf-access-jwt-assertion", token.clone())]).await;
        assert_eq!((&mapped["access"], &mapped["user"], &mapped["proxy"], &mapped["passkeys"]), (&"control".into(), &"luke".into(), &true.into(), &true.into()), "mapped, from 127.0.0.1 (not proxy.from): {mapped}");
        assert_eq!(call("GET", "/api/v1/export/calls", tunnel(vec![("cf-access-jwt-assertion", token.clone())]), None).await.0, 200, "control's, let in");
        assert_eq!(session(vec![("cf-access-authenticated-user-email", "luke@example.com".into())]).await["user"], serde_json::Value::Null, "its email header alone: anyone's to send");
        assert_eq!(session(vec![("remote-user", "luke@example.com".into())]).await["user"], serde_json::Value::Null, "nor the proxy's header");
        let forged = TestKey::new("b").sign_with(serde_json::json!({ "kid": "a" }), &claims("luke@example.com", now));
        assert_eq!(session(vec![("cf-access-jwt-assertion", forged)]).await["user"], serde_json::Value::Null, "not the team's key");
        let both = vec![("cf-access-jwt-assertion", token.clone()), ("authorization", format!("Bearer {kiosk}"))];
        assert_eq!((session(both.clone()).await["user"].clone(), session(both).await["proxy"].clone()), ("kiosk".into(), false.into()), "a token says who first");
        assert_eq!(session(vec![("cf-access-jwt-assertion", token.clone()), ("sec-fetch-site", "cross-site".into())]).await["user"], serde_json::Value::Null, "another site's page");
        // A socket over the tunnel: greeted as them.
        let mut req = format!("ws://{addr}/api/ws").into_client_request().unwrap();
        for (k, v) in tunnel(vec![("cf-access-jwt-assertion", token.clone())]) {
            req.headers_mut().insert(k, v.parse().unwrap());
        }
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        let hello = loop {
            let v: serde_json::Value = ws.next().await.unwrap().unwrap().to_text().ok().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
            if v["type"] == "hello" {
                break v;
            }
        };
        assert_eq!((&hello["access"], &hello["user"]), (&"control".into(), &"luke".into()));
        // One whose token is about to expire (its minute's leeway nearly gone): closed when it does.
        let mut c = claims("luke@example.com", now);
        c["exp"] = serde_json::json!(crate::clock::unix_s() as u64 + 2 - 60);
        let mut req = format!("ws://{addr}/api/ws").into_client_request().unwrap();
        for (k, v) in tunnel(vec![("cf-access-jwt-assertion", a.sign(&c))]) {
            req.headers_mut().insert(k, v.parse().unwrap());
        }
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        let closed = tokio::time::timeout(std::time::Duration::from_secs(6), async {
            let mut greeted = false;
            loop {
                match ws.next().await {
                    Some(Ok(m)) if !m.is_close() => greeted |= m.to_text().is_ok_and(|t| t.contains(r#""type":"hello""#)),
                    _ => return greeted,
                }
            }
        })
        .await;
        assert_eq!(closed, Ok(true), "greeted, then closed as its token expired");
        // Keys that can't be had: nobody.
        ctx.cloudflare.use_source(|_| Err("offline".into()));
        assert_eq!(session(vec![("cf-access-jwt-assertion", token)]).await["user"], serde_json::Value::Null, "no keys: no fallback");
    }

    /// A session ends when its cookie expires (a socket it opened is closed
    /// then), and when its user is signed out everywhere: by themselves (on
    /// the built-in interface's port), or by a user with control; sessions
    /// signed in later, and access tokens sent with each request, still count.
    #[tokio::test]
    async fn sessions_end_when_they_expire_or_are_signed_out_everywhere() {
        use futures_util::StreamExt;
        use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message as Ws};
        let dir = crate::db::TestDir::new("signin-expiry");
        let (ctx, luke, kiosk) = signed_in_ctx(&dir, "signin-expiry");
        ctx.config.lock().unwrap().server.interfaces.insert("wall".into(), trunk_app::config::Interface { port: 8081, ..Default::default() });
        let (_tx, stop) = tokio::sync::watch::channel(false);
        let addr = super::test_server(&ctx, super::Door::Builtin).await;
        let wall = super::test_server(&ctx, super::Door::Interface { id: "wall".into(), stop }).await;
        let json = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap_or_default();
        let hash = |u: &str| ctx.config.lock().unwrap().server.auth.users[u].token.as_ref().unwrap().hash.clone();
        let name = ctx.sessions.set_cookie("x", "y", false).split('=').next().unwrap().to_string();
        let cookie = |u: &str, expires: u64| format!("{name}={}", ctx.sessions.issue_until(u, &hash(u), expires));
        let user = |headers: Vec<(&'static str, String)>| async move {
            let h: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
            json(&http(addr, "GET", "/api/session", &h, None).await.2)["user"].clone()
        };
        let now = crate::clock::unix_s() as u64;
        assert_eq!(user(vec![("cookie", cookie("luke", now + 60))]).await, "luke");
        assert_eq!(user(vec![("cookie", cookie("luke", now - 1))]).await, serde_json::Value::Null, "expired");
        // A socket opened with a session: closed when it expires.
        let socket = |cookie: String| async move {
            let mut req = format!("ws://{addr}/api/ws").into_client_request().unwrap();
            req.headers_mut().insert("cookie", cookie.parse().unwrap());
            let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
            loop {
                let v: serde_json::Value = ws.next().await.unwrap().unwrap().to_text().ok().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
                if v["type"] == "hello" {
                    assert_eq!(v["user"], "luke");
                    return ws;
                }
            }
        };
        // Closed within `within` s, saying why: its close code (0: none).
        let closes = |mut ws: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>, within: u64| async move {
            tokio::time::timeout(std::time::Duration::from_secs(within), async {
                loop {
                    match ws.next().await {
                        Some(Ok(Ws::Close(f))) => return f.map_or(0, |f| u16::from(f.code)),
                        None | Some(Err(_)) => return 0,
                        _ => {}
                    }
                }
            })
            .await
            .ok()
        };
        let access = Some(trunk_app::protocol::Closing::Access.code());
        let t = std::time::Instant::now();
        let ws = socket(cookie("luke", crate::clock::unix_s() as u64 + 2)).await;
        assert!(closes(ws, 6).await == access && t.elapsed() >= std::time::Duration::from_millis(900), "closed as it expired, saying so");
        // Signed out everywhere, by luke: this browser's cookie cleared, every session of theirs until now ended (an open socket too).
        let (_, h, _) = http(addr, "POST", "/api/login", &[], Some(&luke)).await;
        let signed = h["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
        let ws = socket(signed.clone()).await;
        let all = Some(r#"{"all":true}"#);
        let before = ctx.config.lock().unwrap().clone();
        assert_eq!(http(wall, "POST", "/api/logout", &[("cookie", &signed)], all).await.0, 403, "not through an interface's port");
        assert_eq!(http(addr, "POST", "/api/logout", &[], all).await.0, 401, "nobody signed in");
        let (code, h, _) = http(addr, "POST", "/api/logout", &[("cookie", &signed)], all).await;
        assert!(code == 204 && h["set-cookie"].to_str().unwrap().contains("Max-Age=0"), "{code}");
        let at = ctx.sessions.state.signed_out("luke").unwrap();
        assert!(at.abs_diff(crate::clock::unix_s() as i64) <= 2, "kept");
        assert_eq!(*ctx.config.lock().unwrap(), before, "beside the config: no config changed (nor its version: nobody's edit refused)");
        assert_eq!(user(vec![("cookie", signed.clone())]).await, serde_json::Value::Null, "signed out");
        assert_eq!(user(vec![("cookie", cookie("luke", now + 60))]).await, serde_json::Value::Null, "every session signed in before");
        assert_eq!(closes(ws, 5).await, access, "its socket closed, saying why");
        assert_eq!(user(vec![("cookie", cookie("luke", crate::clock::unix_s() as u64 + crate::access::SESSION_S + 2))]).await, "luke", "one signed in since");
        assert_eq!(user(vec![("authorization", format!("Bearer {luke}"))]).await, "luke", "the access token: made again, it wouldn't be");
        // Another user: by an Admin alone.
        let bearer = |s: &str| format!("Bearer {s}");
        let kiosk_cookie = cookie("kiosk", now + 60);
        assert_eq!(http(addr, "POST", "/api/logout", &[("authorization", &bearer(&kiosk))], Some(r#"{"all":true,"user":"luke"}"#)).await.0, 403, "a View user: themselves alone");
        let (code, h, _) = http(addr, "POST", "/api/logout", &[("authorization", &bearer(&luke))], Some(r#"{"all":true,"user":"kiosk"}"#)).await;
        assert!(code == 204 && h.get("set-cookie").is_none(), "an Admin's own cookie stays");
        assert_eq!(user(vec![("cookie", kiosk_cookie)]).await, serde_json::Value::Null);
        assert_eq!(http(addr, "POST", "/api/logout", &[("authorization", &bearer(&luke))], Some(r#"{"all":true,"user":"nobody"}"#)).await.0, 400);
        // Plain sign out: as ever.
        assert_eq!(http(addr, "POST", "/api/logout", &[], None).await.0, 204);
    }

    /// `createToken` makes a user with a token and answers with its secret
    /// (once: the config keeps its hash), with signing in off too; a name
    /// taken is refused. A config that would turn signing in on with no
    /// control user isn't taken.
    #[tokio::test]
    async fn a_user_is_made_and_signing_in_needs_one_with_control() {
        use super::{command, Subs};
        use crate::config::ApiAccess;
        use trunk_app::protocol::{Command, ToClient};
        let dir = crate::db::TestDir::new("signin-token");
        let ctx = crate::protocol_tests::ctx(crate::protocol_tests::conventional_config(), &dir.join("x"));
        std::fs::create_dir_all(dir.join("x")).unwrap();
        let (mut listen, mut subs) = (None, Subs { ctx: ctx.clone(), topics: Default::default() });
        let create = |name: &str| Command::CreateToken { id: 7, name: name.into(), access: ApiAccess::Listen };
        let made = command(&ctx, create(" wall "), &mut listen, &mut subs).await.unwrap();
        assert!(!format!("{made:?}").contains("trp_"), "no secret in its Debug: {made:?}");
        let ToClient::TokenCreated { id: 7, name, secret: Some(secret), error: None } = made else { panic!("{:?}", made.to_value()) };
        let hash = ctx.config.lock().unwrap().server.auth.users["wall"].token.as_ref().unwrap().hash.clone();
        assert_eq!((name.as_str(), crate::toolkit::sha256_hex(secret.expose().as_bytes())), ("wall", hash.clone()));
        assert!(std::fs::read_to_string(dir.join("x/config.json")).unwrap().contains(&format!("\"hash\": \"{hash}\"")), "saved");
        match command(&ctx, create("wall"), &mut listen, &mut subs).await {
            Some(ToClient::TokenCreated { secret: None, error: Some(e), .. }) => assert!(e.contains("already"), "{e}"),
            r => panic!("not refused: {:?}", r.map(|m| m.to_value())),
        }
        let version = ctx.config_version.load(std::sync::atomic::Ordering::SeqCst);
        let mut on = serde_json::to_value(ctx.config.lock().unwrap().clone()).unwrap();
        on["server"]["auth"]["enabled"] = true.into();
        match command(&ctx, Command::SetConfig { config: on.clone(), version }, &mut listen, &mut subs).await {
            Some(ToClient::ConfigSaved { error: Some(e), .. }) => assert!(e.contains("control"), "{e}"),
            r => panic!("not refused: {:?}", r.map(|m| m.to_value())),
        }
        assert!(!ctx.config.lock().unwrap().server.auth.enabled);
        on["server"]["auth"]["users"]["wall"]["access"] = "control".into();
        assert!(matches!(command(&ctx, Command::SetConfig { config: on, version }, &mut listen, &mut subs).await, Some(ToClient::ConfigSaved { error: None, .. })));
        assert!(ctx.config.lock().unwrap().server.auth.enabled);
    }

    /// Served over HTTPS, every port is (the API, signing in with a `Secure`
    /// cookie, an interface's); a config whose certificate won't do isn't saved.
    #[tokio::test]
    async fn over_https_signing_in_is_secure() {
        use super::{command, Subs};
        use crate::tls::tests::{config_of, fixture, http, https};
        use std::sync::atomic::Ordering;
        use trunk_app::protocol::{Command, ToClient};
        let dir = crate::db::TestDir::new("signin-https");
        let (ctx, luke, _) = signed_in_ctx(&dir, "signin-https");
        let (cert, key) = fixture("a");
        assert!(ctx.tls.set(crate::tls::Tls::new(&config_of(&cert, &key), &ctx.config_path).unwrap()).is_ok());
        assert_eq!(ctx.scheme(), "https");
        let addr = super::test_server(&ctx, super::Door::Builtin).await;
        let (res, _) = https(addr, &format!("POST /api/login HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{luke}", luke.len())).await;
        let set = res.lines().find_map(|l| l.strip_prefix("set-cookie: ")).unwrap_or_default();
        assert!(res.starts_with("HTTP/1.1 200") && set.ends_with("; HttpOnly; SameSite=Lax; Secure"), "{res}");
        let (res, _) = https(addr, "GET /api/v1/calls HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").await;
        assert!(res.starts_with("HTTP/1.1 401"), "guarded as ever: {res}");
        // The socket over TLS (wss://): signed in with a token, greeted as them; without one, refused.
        let wss = |secret: Option<String>| async move {
            use futures_util::StreamExt;
            use tokio_tungstenite::tungstenite::client::IntoClientRequest;
            let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
            let tls = crate::tls::tests::client().connect("localhost".try_into().unwrap(), tcp).await.unwrap();
            let mut req = format!("wss://localhost:{}/api/ws", addr.port()).into_client_request().unwrap();
            if let Some(s) = secret {
                req.headers_mut().insert("authorization", format!("Bearer {s}").parse().unwrap());
            }
            let (mut ws, _) = tokio_tungstenite::client_async(req, tls).await.ok()?;
            while let Some(Ok(m)) = ws.next().await {
                let v: serde_json::Value = m.to_text().ok().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
                if v["type"] == "hello" {
                    return Some(v);
                }
            }
            None
        };
        let hello = wss(Some(luke.clone())).await.expect("greeted over wss://");
        assert_eq!((&hello["access"], &hello["user"]), (&"control".into(), &"luke".into()));
        assert!(wss(None).await.is_none(), "no token: no socket");
        // HSTS: told only when server.tls.hsts is set (it binds every port of the name).
        assert!(!res.contains("strict-transport-security"), "off unless set: {res}");
        ctx.config.lock().unwrap().server.tls = Some(trunk_app::config::Tls { hsts: true, ..config_of(&cert, &key) });
        for path in ["/api/v1/calls", "/signin", "/api/version"] {
            let (res, _) = https(addr, &format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")).await;
            assert!(res.contains("\r\nstrict-transport-security: max-age=31536000\r\n"), "{path}: {res}");
        }
        assert!(!http(addr, "GET /api/version HTTP/1.0\r\nHost: localhost\r\n\r\n").await.contains("strict-transport-security"), "never over plain HTTP");
        ctx.config.lock().unwrap().server.tls = None;
        let (res, _) = https(addr, &format!("GET /api/v1/calls HTTP/1.1\r\nHost: localhost:{0}\r\nAuthorization: Bearer {luke}\r\nOrigin: https://localhost:{0}\r\nConnection: close\r\n\r\n", addr.port())).await;
        assert!(res.starts_with("HTTP/1.1 200"), "its own https:// page: {res}");
        assert!(http(addr, "GET /api/version HTTP/1.0\r\nHost: localhost\r\n\r\n").await.contains("\"app\":\"trunk-pro\""), "a second launch still finds it");
        let (_stop, stopped) = tokio::sync::watch::channel(false);
        let iface = super::test_server(&ctx, super::Door::Interface { id: "wall".into(), stop: stopped }).await;
        assert!(https(iface, "GET /api/version HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").await.0.starts_with("HTTP/1.1 200"), "an interface's port too");
        // A proxy in front: over HTTPS too, the connection's address is known.
        ctx.config.lock().unwrap().server.auth.proxy = Some(trunk_app::config::AuthProxy { from: vec!["127.0.0.1".into()], ..Default::default() });
        let (res, _) = https(addr, "GET /api/session HTTP/1.1\r\nHost: localhost\r\nRemote-User: luke\r\nConnection: close\r\n\r\n").await;
        assert!(res.contains(r#""user":"luke""#) && res.contains(r#""proxy":true"#), "{res}");
        ctx.config.lock().unwrap().server.auth.proxy = None;
        // A certificate that won't do: not saved.
        let (mut listen, mut subs) = (None, Subs { ctx: ctx.clone(), topics: Default::default() });
        let version = ctx.config_version.load(Ordering::SeqCst);
        let mut c = serde_json::to_value(ctx.config.lock().unwrap().clone()).unwrap();
        c["server"]["tls"] = serde_json::json!({ "cert": cert, "key": fixture("b").1 });
        match command(&ctx, Command::SetConfig { config: c, version }, &mut listen, &mut subs).await {
            Some(ToClient::ConfigSaved { error: Some(e), .. }) => assert!(e.starts_with("HTTPS: the key") && e.contains("isn't the certificate"), "{e}"),
            r => panic!("not refused: {:?}", r.map(|m| m.to_value())),
        }
        assert!(ctx.config.lock().unwrap().server.tls.is_none());
    }

    /// A WebSocket to `addr` with `headers`, greeted: it, and its `hello`.
    async fn socket(addr: std::net::SocketAddr, headers: &[(&str, &str)]) -> (tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>, serde_json::Value) {
        use futures_util::StreamExt;
        use tokio_tungstenite::tungstenite::{client::IntoClientRequest, http::HeaderName};
        let mut req = format!("ws://{addr}/api/ws").into_client_request().unwrap();
        for (k, v) in headers {
            req.headers_mut().insert(HeaderName::from_bytes(k.as_bytes()).unwrap(), v.parse().unwrap());
        }
        let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
        while let Some(Ok(m)) = ws.next().await {
            let v: serde_json::Value = m.to_text().ok().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
            if v["type"] == "hello" {
                return (ws, v);
            }
        }
        panic!("no hello from {addr}");
    }

    /// Every command, as an interface sends it, and the access it takes:
    /// listen for looking, control for everything else. A command that's new
    /// fails [`every_command_has_a_decided_role`] until it has its row here.
    fn commands() -> Vec<(&'static str, crate::config::ApiAccess)> {
        use crate::config::ApiAccess::{Control as C, Listen as L};
        vec![
            (r#"{"type":"setConfig","config":{},"version":1}"#, C),
            (r#"{"type":"setTalkgroups","system":"x","talkgroups":[]}"#, C),
            (r#"{"type":"setUnitNames","system":"x","unitNames":[]}"#, C),
            (r#"{"type":"setUnitName","system":"x","unit":1,"name":"a"}"#, C),
            (r#"{"type":"setTalkgroup","system":"x","talkgroup":1,"edit":{}}"#, C),
            (r#"{"type":"undoRestart"}"#, C),
            (r#"{"type":"start"}"#, C),
            (r#"{"type":"stop"}"#, C),
            (r#"{"type":"listRadios"}"#, C),
            (r#"{"type":"findRadios"}"#, C),
            (r#"{"type":"listDir"}"#, C),
            (r#"{"type":"readTrConfig","path":"/"}"#, C),
            (r#"{"type":"listen","on":true}"#, L),
            (r#"{"type":"unlockKeys","source":"a","password":"b"}"#, C),
            (r#"{"type":"lockKeys","source":"a"}"#, C),
            (r#"{"type":"channelFile","index":0,"path":""}"#, C),
            (r#"{"type":"surveyStart"}"#, C),
            (r#"{"type":"surveyListen","freqHz":1.0}"#, C),
            (r#"{"type":"surveyRescan"}"#, C),
            (r#"{"type":"surveyStop"}"#, C),
            (r#"{"type":"foundIgnore","freqHz":1.0,"ignore":true}"#, C),
            (r#"{"type":"tuneGain","source":0}"#, C),
            (r#"{"type":"tuneStop"}"#, C),
            (r#"{"type":"releaseRadio","source":1}"#, C),
            (r#"{"type":"resumeRadio","source":1}"#, C),
            (r#"{"type":"setSystemEnabled","system":1,"enabled":false}"#, C),
            (r#"{"type":"licenseQuery","id":1,"lat":0,"lon":0,"radiusM":1,"signals":[]}"#, C),
            (r#"{"type":"callSignQuery","id":1,"callSigns":[]}"#, C),
            (r#"{"type":"profileSource"}"#, C),
            (r#"{"type":"plugins"}"#, C),
            (r#"{"type":"addPlugin","path":"/x"}"#, C),
            (r#"{"type":"removePlugin","id":"x"}"#, C),
            (r#"{"type":"interfaces"}"#, C),
            (r#"{"type":"store","kind":"plugin"}"#, C),
            (r#"{"type":"install","kind":"plugin","id":"x"}"#, C),
            (r#"{"type":"addInterface","path":"/x"}"#, C),
            (r#"{"type":"removeInterface","id":"x"}"#, C),
            (r#"{"type":"subscribe","topics":["log"]}"#, L),
            (r#"{"type":"statsQuery","id":1,"series":["a"]}"#, L),
            (r#"{"type":"radioQuery"}"#, L),
            (r#"{"type":"callsQuery","id":1}"#, L),
            (r#"{"type":"pluginAction","id":1,"plugin":"x","action":"y"}"#, C),
            (r#"{"type":"iqCaptures","id":1}"#, C),
            (r#"{"type":"iqCaptureStart","id":1,"seconds":1}"#, C),
            (r#"{"type":"iqCaptureCancel","id":1,"key":1}"#, C),
            (r#"{"type":"iqCaptureReview","id":1,"name":"x"}"#, C),
            (r#"{"type":"iqCaptureSend","id":1,"name":"x"}"#, C),
            (r#"{"type":"iqCaptureWithdraw","id":1,"name":"x"}"#, C),
            (r#"{"type":"iqRuleCheck","id":1,"rule":{}}"#, C),
            (r#"{"type":"iqCaptureDelete","id":1,"name":"x"}"#, C),
            (r#"{"type":"dataSummary","id":1}"#, C),
            (r#"{"type":"deleteData","id":1,"kinds":[]}"#, C),
            (r#"{"type":"compactData","id":1}"#, C),
            (r#"{"type":"createToken","id":1,"name":"intruder","access":"control"}"#, C),
            (r#"{"type":"radioReferenceSignIn","id":1,"username":"u","password":"p"}"#, C),
            (r#"{"type":"radioReferenceSignOut","id":1}"#, C),
            (r#"{"type":"radioReferenceFind","id":1,"sysId":937}"#, C),
            (r#"{"type":"radioReferenceUpdate","id":1,"system":1,"sid":6999}"#, C),
            (r#"{"type":"radioReferenceChannels","id":1,"system":2,"subcats":[1234]}"#, C),
            (r#"{"type":"radioReferenceSystem","id":1,"sid":6999}"#, C),
            (r#"{"type":"radioReferencePreview","id":1,"system":1,"sid":6999}"#, C),
            (r#"{"type":"quit"}"#, C),
        ]
    }

    /// Every command the recorder takes is in [`commands`], with the access
    /// `Command::needs` gives it: a new one can't be sent by a View user
    /// unnoticed (it needs control until it's listed as looking, and this
    /// test fails until it's decided).
    #[test]
    fn every_command_has_a_decided_role() {
        use trunk_app::protocol::Command;
        let listed: std::collections::BTreeSet<&str> = commands().iter().map(|(j, _)| Command::parse(j).unwrap_or_else(|e| panic!("{j}: {e}")).kind()).collect();
        let all: std::collections::BTreeSet<&str> = Command::TYPES.iter().copied().collect();
        assert_eq!(listed, all, "every command, once: a new one needs its row in commands()");
        for (j, needs) in commands() {
            assert_eq!(Command::parse(j).unwrap().needs(), needs, "{j}");
        }
    }

    /// Whoever may only listen (a View user; nobody signed in, anonymous
    /// View; an Admin through a listen interface's port; anyone there with
    /// signing in off) is refused every command but looking, over a real
    /// socket, and told why; what it may send is answered. Nothing refused
    /// was done (no user made).
    #[tokio::test]
    async fn a_listen_socket_is_refused_every_command_but_looking() {
        use crate::config::ApiAccess;
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message as Ws;
        let dir = crate::db::TestDir::new("ws-matrix");
        let (ctx, luke, kiosk) = signed_in_ctx(&dir, "ws-matrix");
        ctx.config.lock().unwrap().server.interfaces.insert("wall".into(), trunk_app::config::Interface { port: 8081, ..Default::default() });
        let (_tx, stop) = tokio::sync::watch::channel(false);
        let builtin = super::test_server(&ctx, super::Door::Builtin).await;
        let wall = super::test_server(&ctx, super::Door::Interface { id: "wall".into(), stop }).await;
        let (looking, changing): (Vec<_>, Vec<_>) = commands().into_iter().partition(|(_, a)| *a == ApiAccess::Listen);
        let kind = |j: &str| trunk_app::protocol::Command::parse(j).unwrap().kind();
        let want: std::collections::BTreeSet<&str> = changing.iter().map(|(j, _)| kind(j)).collect();
        let (bearer_kiosk, bearer_luke) = (format!("Bearer {kiosk}"), format!("Bearer {luke}"));
        let cases: [(&str, std::net::SocketAddr, Vec<(&str, &str)>, bool, Option<ApiAccess>, &str); 4] = [
            ("a View user", builtin, vec![("authorization", &bearer_kiosk)], true, None, "The user \"kiosk\" may only listen"),
            ("anonymous View", builtin, vec![], true, Some(ApiAccess::Listen), "Not signed in, this page may only listen"),
            ("an Admin on a listen port", wall, vec![("authorization", &bearer_luke)], true, None, "This interface may only listen"),
            ("signing in off, a listen port", wall, vec![], false, None, "This interface may only listen"),
        ];
        for (who, addr, headers, enabled, anonymous, says) in cases {
            {
                let mut c = ctx.config.lock().unwrap();
                c.server.auth.enabled = enabled;
                c.server.auth.anonymous = anonymous;
            }
            let (mut ws, hello) = socket(addr, &headers).await;
            assert_eq!(hello["access"], "listen", "{who}");
            for (j, _) in looking.iter().chain(&changing) {
                ws.send(Ws::text(*j)).await.unwrap();
            }
            let (mut refused, mut answered) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
            let heard = tokio::time::timeout(std::time::Duration::from_secs(20), async {
                while refused.len() < want.len() {
                    let Some(Ok(m)) = ws.next().await else { return false };
                    let v: serde_json::Value = m.to_text().ok().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
                    let message = v["message"].as_str().unwrap_or("");
                    if v["type"] == "error" && message.contains("may only listen") {
                        assert!(message.starts_with(says), "{who}: {message}");
                        refused.insert(message.split("send \"").nth(1).and_then(|r| r.split('"').next()).unwrap_or("").to_string());
                    } else if let Some(t) = v["type"].as_str() {
                        answered.insert(t.to_string());
                    }
                }
                true
            })
            .await;
            assert_eq!(heard, Ok(true), "{who}: refused {refused:?}");
            assert_eq!(refused.iter().map(String::as_str).collect::<std::collections::BTreeSet<_>>(), want, "{who}: every command but looking, and no more");
            for t in ["subscribed", "statsResult", "radioResult", "callsResult"] {
                assert!(answered.contains(t), "{who}: {t} answered ({answered:?})");
            }
        }
        let users: Vec<String> = ctx.config.lock().unwrap().server.auth.users.keys().cloned().collect();
        assert_eq!(users, ["kiosk", "luke"], "nothing refused was done");
        assert_eq!(ctx.phase.lock().unwrap().message().kind(), "state");
    }

    /// Every route the recorder serves, on both kinds of port (the built-in
    /// interface's; a listen interface's), for each kind of caller: signing
    /// in off; on, and nobody signed in; on, anonymous View; a View user's
    /// token; an Admin's. "g" is the guard's 401 (sign in first); anything
    /// else, the status the route answers with. The routes are read from
    /// the source, so a route that's new fails this test until it's decided.
    #[tokio::test]
    async fn every_route_is_decided_for_every_caller_on_both_ports() {
        use crate::config::ApiAccess;
        let dir = crate::db::TestDir::new("route-matrix");
        let (ctx, luke, kiosk) = signed_in_ctx(&dir, "route-matrix");
        let ui = dir.join("wall-ui");
        std::fs::create_dir_all(&ui).unwrap();
        std::fs::write(ui.join("index.html"), "wall").unwrap();
        let cap = std::path::PathBuf::from(&ctx.config.lock().unwrap().recording.capture_dir);
        std::fs::create_dir_all(&cap).unwrap();
        std::fs::write(cap.join("x.wav"), b"RIFF").unwrap();
        ctx.config.lock().unwrap().server.interfaces.insert("wall".into(), trunk_app::config::Interface { port: 8081, path: ui.display().to_string(), ..Default::default() });
        let (_tx, stop) = tokio::sync::watch::channel(false);
        let builtin = super::test_server(&ctx, super::Door::Builtin).await;
        let wall = super::test_server(&ctx, super::Door::Interface { id: "wall".into(), stop }).await;
        // (route as the source writes it, method, path asked, body, extra header; then by caller: off, anonymous, anonymous View, View, Admin.)
        type Row = (&'static str, &'static str, &'static str, Option<&'static str>, Option<(&'static str, &'static str)>, [&'static str; 5], Option<[&'static str; 5]>);
        const ALL: fn(&'static str) -> [&'static str; 5] = |s| [s; 5];
        let rows: Vec<Row> = vec![
            ("/api/ws", "GET", "/api/ws", None, None, ["400", "g", "400", "400", "400"], Some(["400", "g", "400", "400", "400"])),
            ("/api/version", "GET", "/api/version", None, None, ALL("200"), Some(ALL("200"))),
            ("/api/login", "POST", "/api/login", Some(""), None, ALL("401"), Some(ALL("401"))),
            ("/api/logout", "POST", "/api/logout", Some(""), None, ALL("204"), Some(ALL("204"))),
            ("/api/session", "GET", "/api/session", None, None, ALL("200"), Some(ALL("200"))),
            ("/api/passkey/register/start", "POST", "/api/passkey/register/start", Some(r#"{"name":"Key"}"#), None, ["401", "g", "401", "200", "200"], Some(["403", "g", "403", "403", "403"])),
            ("/api/passkey/register/finish", "POST", "/api/passkey/register/finish", Some("{}"), None, ["401", "g", "401", "400", "400"], Some(["403", "g", "403", "403", "403"])),
            ("/api/passkey/login/start", "POST", "/api/passkey/login/start", Some(""), None, ALL("200"), Some(ALL("403"))),
            ("/api/passkey/login/finish", "POST", "/api/passkey/login/finish", Some("{}"), None, ALL("401"), Some(ALL("403"))),
            ("/signin", "GET", "/signin", None, None, ALL("200"), Some(ALL("200"))),
            ("/app/sign-in", "GET", "/app/sign-in", None, None, ["200", "g", "401", "200", "200"], Some(["403", "g", "403", "403", "403"])),
            ("/api/app/ask", "GET", "/api/app/ask?code_challenge=47DEQpj8HBSa-_TImW-5JCeuQeRkm5NMpJWZG3hSuFU", None, None, ["400", "g", "401", "200", "200"], Some(["403", "g", "403", "403", "403"])),
            ("/api/app/approve", "POST", "/api/app/approve", Some(r#"{"request":"code_challenge=47DEQpj8HBSa-_TImW-5JCeuQeRkm5NMpJWZG3hSuFU"}"#), None, ["400", "g", "401", "200", "200"], Some(["403", "g", "403", "403", "403"])),
            ("/api/app/token", "POST", "/api/app/token", Some("{}"), None, ALL("400"), Some(ALL("400"))),
            ("/api/app/revoke", "POST", "/api/app/revoke", Some("{}"), None, ALL("400"), Some(ALL("400"))),
            ("/api/apps", "GET", "/api/apps", None, None, ["200", "g", "200", "200", "200"], Some(["200", "g", "200", "200", "200"])),
            ("/.well-known/oauth-authorization-server", "GET", "/.well-known/oauth-authorization-server", None, None, ALL("200"), Some(ALL("404"))),
            ("/api/docs", "GET", "/api/docs", None, None, ALL("200"), Some(ALL("200"))),
            ("/api/schema", "GET", "/api/schema", None, None, ALL("200"), Some(ALL("200"))),
            ("/api/protocol.ts", "GET", "/api/protocol.ts", None, None, ALL("200"), Some(ALL("200"))),
            ("/api/{*path}", "GET", "/api/client.js", None, None, ALL("200"), Some(ALL("200"))),
            ("/api/{*path}", "GET", "/api/nothing.js", None, None, ["404", "g", "404", "404", "404"], Some(["404", "g", "404", "404", "404"])),
            ("/api/v1/calls", "GET", "/api/v1/calls", None, None, ["200", "g", "200", "200", "200"], Some(["200", "g", "200", "200", "200"])),
            ("/api/v1/calls/{*path}", "GET", "/api/v1/calls/nope.json", None, None, ["404", "g", "404", "404", "404"], Some(["404", "g", "404", "404", "404"])),
            ("/api/v1/storage", "GET", "/api/v1/storage", None, None, ["200", "g", "200", "200", "200"], Some(["200", "g", "200", "200", "200"])),
            ("/api/v1/problems", "GET", "/api/v1/problems", None, None, ["200", "g", "200", "200", "200"], Some(["200", "g", "200", "200", "200"])),
            ("/api/v1/talkgroups/{system}/{talkgroup}/sites", "GET", "/api/v1/talkgroups/x/1/sites", None, None, ["404", "g", "404", "404", "404"], Some(["404", "g", "404", "404", "404"])),
            ("/api/v1/export/{table}", "GET", "/api/v1/export/calls", None, None, ["200", "g", "403", "403", "200"], Some(["403", "g", "403", "403", "403"])),
            ("/calls/{*path}", "GET", "/calls/x.wav", None, None, ["200", "g", "200", "200", "200"], Some(["200", "g", "200", "200", "200"])),
            ("/store/screenshots/{sha256}", "GET", "/store/screenshots/00", None, None, ["404", "g", "403", "403", "404"], None),
            ("/interfaces/{id}/screenshots/{n}", "GET", "/interfaces/wall/screenshots/0", None, None, ["404", "g", "403", "403", "404"], None),
            ("fallback", "GET", "/", None, None, ["200", "g", "200", "200", "200"], Some(["200", "g", "200", "200", "200"])),
            ("fallback", "GET", "/", None, Some(("accept", "text/html")), ["200", "401", "200", "200", "200"], Some(["200", "401", "200", "200", "200"])),
        ];
        // Every route the source has: the API's (the call store's under /api/v1), the built-in interface's.
        let routes = |src: &str, prefix: &str| src.split(".route(\"").skip(1).map(|r| format!("{prefix}{}", r.split('"').next().unwrap())).collect::<Vec<_>>();
        let mut served: std::collections::BTreeSet<String> = routes(include_str!("server.rs"), "").into_iter().chain(routes(include_str!("api_v1.rs"), "/api/v1")).collect();
        served.insert("fallback".into());
        assert_eq!(rows.iter().map(|r| r.0.to_string()).collect::<std::collections::BTreeSet<_>>(), served, "every route, decided: a new one needs its row here");
        let callers: [(&str, bool, Option<ApiAccess>, Option<String>); 5] =
            [("off", false, None, None), ("anonymous", true, None, None), ("anonymous View", true, Some(ApiAccess::Listen), None), ("View", true, None, Some(kiosk.clone())), ("Admin", true, None, Some(luke.clone()))];
        let mut wrong = vec![];
        for (i, (caller, enabled, anonymous, secret)) in callers.iter().enumerate() {
            {
                let mut c = ctx.config.lock().unwrap();
                c.server.auth.enabled = *enabled;
                c.server.auth.anonymous = *anonymous;
            }
            for (route, method, path, body, extra, on_builtin, on_wall) in &rows {
                for (door, addr, expect) in [("built-in", builtin, Some(on_builtin)), ("wall", wall, on_wall.as_ref())] {
                    let Some(expect) = expect else { continue };
                    let host = format!("localhost:{}", addr.port());
                    let bearer = secret.as_ref().map(|s| format!("Bearer {s}"));
                    let mut h: Vec<(&str, &str)> = vec![("host", &host)];
                    h.extend(bearer.as_deref().map(|b| ("authorization", b)));
                    h.extend(*extra);
                    let (code, headers, _) = http(addr, method, path, &h, *body).await;
                    let got = if code == 401 && headers.get("www-authenticate").is_some() { "g".to_string() } else { code.to_string() };
                    if got != expect[i] {
                        wrong.push(format!("{method} {path} ({route}) on the {door} port, {caller}: {got}, not {}", expect[i]));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
    }

    /// Nothing secret reaches a View user: not in what a socket is greeted
    /// with, nor a config sent later, nor the session, nor the call store's
    /// routes. The secrets: plugins' settings (the recorder's and a
    /// system's), key sources (files and passwords' files), the database's
    /// connection string, the users (their tokens' hashes, passkeys' records),
    /// the proxy and Cloudflare's settings. (Paths that are no credential, the
    /// HTTPS files' among them, are the config as a View user sees it.)
    /// An Admin is sent them: they were there to find.
    #[tokio::test]
    async fn a_view_user_is_sent_no_secret() {
        use crate::config::ApiAccess;
        let dir = crate::db::TestDir::new("redaction");
        let (ctx, luke, kiosk) = signed_in_ctx(&dir, "redaction");
        {
            let mut c = ctx.config.lock().unwrap();
            let mut v = serde_json::to_value(&*c).unwrap();
            v["plugins"] = serde_json::json!({ "openmhz": { "copies": [{ "id": 1, "settings": { "apiKey": "SECRET-1" } }] } });
            v["keys"] = serde_json::json!({ "radio": { "file": "SECRET-2.json", "passwordFile": "SECRET-3.txt" } });
            v["systems"][0]["keys"] = "SECRET-4".into();
            v["systems"][0]["plugins"] = serde_json::json!({ "openmhz": { "1": { "apiKey": "SECRET-5" } } });
            v["conventional"] = serde_json::json!([{ "shortName": "conv", "plugins": { "openmhz": { "1": { "apiKey": "SECRET-6" } } } }]);
            v["storage"]["url"] = "postgres://trp:SECRET-7@db/trunk".into();
            v["server"]["auth"]["proxy"] = serde_json::json!({ "cloudflare": { "team": "secret8team", "aud": "SECRET9aud" }, "users": { "SECRET-10@example.com": "luke" } });
            v["server"]["auth"]["users"]["luke"]["passkeys"] = serde_json::json!([{ "name": "SECRET-11", "created": 1, "id": "SECRET-12", "key": { "cred": "SECRET-13" } }]);
            *c = crate::config::Config::from_value(v).unwrap();
        }
        let hashes: Vec<String> = ctx.config.lock().unwrap().server.auth.users.values().filter_map(|u| u.token.as_ref().map(|t| t.hash.clone())).collect();
        let secret_in = |text: &str| text.contains("SECRET") || text.to_ascii_lowercase().contains("secret8team") || hashes.iter().any(|h| text.contains(h.as_str())) || text.contains(&luke) || text.contains(&kiosk);
        let sent = |access: ApiAccess| {
            let ctx = ctx.clone();
            async move {
                let m = super::greeting(&ctx, access, Some("kiosk".into())).await;
                m.iter().filter_map(|m| super::text_for(&crate::runtime::Out::of(m), access == ApiAccess::Control).map(|t| t.to_string())).collect::<Vec<_>>().join("\n")
            }
        };
        let view = sent(ApiAccess::Listen).await;
        assert!(view.contains(r#""type":"config""#) && view.contains(r#""shortName":"conv""#), "the config, without its secrets");
        assert!(!secret_in(&view), "{view}");
        let admin = sent(ApiAccess::Control).await;
        for n in 1..=13 {
            assert!(admin.contains(&format!("SECRET-{n}")) || (n == 8 || n == 9), "SECRET-{n} was there to find");
        }
        // A config sent later, as everyone hears it.
        let config = crate::runtime::Out::of(&trunk_app::protocol::ToClient::Config { config: Box::new(ctx.config.lock().unwrap().clone()), version: 2 });
        let later = super::text_for(&config, false).unwrap();
        assert!(later.contains(r#""shortName":"conv""#) && !secret_in(&later), "{later}");
        // Over the wire: the greeting, the session, the call store.
        let addr = super::test_server(&ctx, super::Door::Builtin).await;
        let bearer = format!("Bearer {kiosk}");
        let (mut ws, hello) = socket(addr, &[("authorization", &bearer)]).await;
        assert!(hello["configPath"].is_null() && !secret_in(&hello.to_string()), "{hello}");
        drop(ws.close(None).await);
        for path in ["/api/session", "/api/v1/storage", "/api/v1/calls"] {
            let (code, _, body) = http(addr, "GET", path, &[("authorization", &bearer)], None).await;
            assert!(code == 200 && !secret_in(&body), "{path}: {code} {body}");
        }
    }

    /// Which requests' cookies (and so the proxy's header) count: a page of
    /// this origin, one typed in or a bookmark, a program (no `Sec-Fetch-*`),
    /// a link followed to here; never another site's, another port's
    /// (same-site), or another site's frame or form.
    #[test]
    fn whose_cookies_count() {
        let h = |pairs: &[(&str, &str)]| {
            let mut m = HeaderMap::new();
            for (n, v) in pairs {
                m.insert(axum::http::HeaderName::from_bytes(n.as_bytes()).unwrap(), v.parse().unwrap());
            }
            super::cookies_count(&m)
        };
        use axum::http::HeaderMap;
        let site = |s: &str, mode: &str, dest: &str| h(&[("sec-fetch-site", s), ("sec-fetch-mode", mode), ("sec-fetch-dest", dest)]);
        assert!(h(&[]) && h(&[("sec-fetch-site", "same-origin")]) && h(&[("sec-fetch-site", "none")]));
        assert!(site("same-origin", "cors", "empty") && site("none", "navigate", "document"));
        assert!(site("cross-site", "navigate", "document") && site("same-site", "navigate", "document"), "a link followed here");
        for (s, mode, dest) in [("same-site", "cors", "empty"), ("cross-site", "cors", "empty"), ("cross-site", "no-cors", "image"), ("cross-site", "navigate", "iframe"), ("same-site", "websocket", "websocket"), ("cross-site", "navigate", "frame"), ("cross-site", "no-cors", "script"), ("CROSS-SITE", "cors", "empty")] {
            assert!(!site(s, mode, dest), "{s} {mode} {dest}");
        }
        assert!(!h(&[("sec-fetch-site", "garbage")]), "a value that's none of them");
    }

    /// What CORS lets in (`allowedOrigins`, `*` too) signs in with a token
    /// alone: never the browser's cookie, nor the proxy's header; its socket
    /// too. A page from an origin not allowed is refused, token or not.
    #[tokio::test]
    async fn what_cors_lets_in_signs_in_with_a_token_alone() {
        let dir = crate::db::TestDir::new("cors-token");
        let (ctx, luke, _) = signed_in_ctx(&dir, "cors-token");
        ctx.config.lock().unwrap().server.auth.proxy = Some(trunk_app::config::AuthProxy { from: vec!["127.0.0.1".into()], ..Default::default() });
        let addr = super::test_server(&ctx, super::Door::Builtin).await;
        let (_, h, _) = http(addr, "POST", "/api/login", &[], Some(&luke)).await;
        let cookie = h["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
        let bearer = format!("Bearer {luke}");
        let user = |headers: Vec<(&'static str, String)>| async move {
            let h: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
            let (code, h, body) = http(addr, "GET", "/api/session", &h, None).await;
            (code, h.get("access-control-allow-origin").map(|v| v.to_str().unwrap().to_string()), serde_json::from_str::<serde_json::Value>(&body).unwrap_or_default()["user"].clone())
        };
        let evil = || ("origin", "https://evil.example".to_string());
        assert_eq!(user(vec![("cookie", cookie.clone())]).await.2, "luke", "its own page");
        assert_eq!(user(vec![("remote-user", "luke".into())]).await.2, "luke", "the proxy, from its address");
        for allowed in [vec!["https://evil.example".to_string()], vec!["*".to_string()]] {
            ctx.config.lock().unwrap().server.allowed_origins = allowed.clone();
            assert_eq!(user(vec![evil(), ("cookie", cookie.clone())]).await, (200, Some("https://evil.example".into()), serde_json::Value::Null), "{allowed:?}: its cookie doesn't count");
            assert_eq!(user(vec![evil(), ("remote-user", "luke".into())]).await.2, serde_json::Value::Null, "{allowed:?}: nor the proxy's header");
            assert_eq!(user(vec![evil(), ("authorization", bearer.clone())]).await.2, "luke", "{allowed:?}: a token does");
            assert_eq!(http(addr, "GET", "/api/v1/calls", &[("origin", "https://evil.example"), ("cookie", &cookie)], None).await.0, 401);
            let mut req = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(format!("ws://{addr}/api/ws")).unwrap();
            req.headers_mut().insert("origin", "https://evil.example".parse().unwrap());
            req.headers_mut().insert("cookie", cookie.parse().unwrap());
            assert!(tokio_tungstenite::connect_async(req).await.is_err(), "{allowed:?}: no socket on its cookie");
            let (_, hello) = socket(addr, &[("origin", "https://evil.example"), ("authorization", &bearer)]).await;
            assert_eq!(hello["user"], "luke", "{allowed:?}: a socket on its token");
        }
        ctx.config.lock().unwrap().server.allowed_origins = vec![];
        assert_eq!(user(vec![evil(), ("authorization", bearer.clone())]).await.0, 403, "not allowed: refused, token or not");
        let mut req = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(format!("ws://{addr}/api/ws")).unwrap();
        req.headers_mut().insert("origin", "https://evil.example".parse().unwrap());
        req.headers_mut().insert("authorization", bearer.parse().unwrap());
        assert!(tokio_tungstenite::connect_async(req).await.is_err(), "nor its socket");
        // A proxy's user signs out at the proxy; signing out everywhere is refused them.
        let (code, _, why) = http(addr, "POST", "/api/logout", &[("remote-user", "luke")], Some(r#"{"all":true}"#)).await;
        assert!(code == 403 && why.contains("proxy"), "{code} {why}");
    }

    #[tokio::test]
    async fn an_interface_folder_is_served_and_nothing_outside_it() {
        let base = std::env::temp_dir().join(format!("trunk-pro-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("my ui");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("index.html"), "home").unwrap();
        std::fs::write(root.join("app.js"), "js").unwrap();
        std::fs::write(root.join("sub/index.html"), "sub").unwrap();
        std::fs::write(base.join("secret.txt"), "secret").unwrap();
        std::fs::write(root.join(".install.json"), "{}").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(base.join("secret.txt"), root.join("link.txt")).unwrap();

        assert_eq!(get(&root, "", "/ui/x/").await, (StatusCode::OK, "text/html; charset=utf-8".into(), "home".into()));
        assert_eq!(get(&root, "app.js", "/ui/x/app.js").await, (StatusCode::OK, "text/javascript; charset=utf-8".into(), "js".into()));
        // A folder: its index.html, after the slash its links need.
        assert_eq!(get(&root, "sub", "/ui/x/sub").await.0, StatusCode::PERMANENT_REDIRECT);
        assert_eq!(get(&root, "sub", "/ui/x/sub").await.1, "./sub/", "relative: right under a path too");
        assert_eq!(get(&root, "sub", "/ui/x/sub/").await.2, "sub");
        // A page's own route: the root's index.html; a missing file: not found.
        assert_eq!(get(&root, "calls/today", "/ui/x/calls/today").await.2, "home");
        assert_eq!(get(&root, "missing.js", "/ui/x/missing.js").await.0, StatusCode::NOT_FOUND);
        // Nothing outside.
        assert_eq!(get(&root, "../secret.txt", "/ui/x/../secret.txt").await.0, StatusCode::BAD_REQUEST);
        #[cfg(unix)]
        assert_eq!(get(&root, "link.txt", "/ui/x/link.txt").await.0, StatusCode::NOT_FOUND);
        assert_eq!(get(&root, ".install.json", "/.install.json").await.0, StatusCode::NOT_FOUND);
        // No folder: says so.
        assert!(get(&base.join("gone"), "", "/").await.2.contains("isn't there"));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Issue #328: every file a Trunk Recorder system names comes with its
    /// config, beside it or (a path from where Trunk Recorder ran) by its name.
    #[test]
    fn a_trunk_recorder_config_brings_every_file_its_systems_name() {
        let dir = std::env::temp_dir().join(format!("trunk-pro-trconfig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.json"),
            r#"{ "systems": [
                 { "shortName": "a", "type": "p25", "talkgroupsFile": "tg.csv", "unitTagsFile": "/home/radio/trunk-build/units.csv" },
                 { "shortName": "b", "type": "conventional", "channelFile": "channels.csv", "talkgroupsFile": "missing.csv" } ] }"#,
        )
        .unwrap();
        for f in ["tg.csv", "units.csv", "channels.csv"] {
            std::fs::write(dir.join(f), f).unwrap();
        }
        let trunk_app::protocol::ToClient::TrConfig(b) = super::tr_config(&dir.display().to_string()) else { panic!() };
        let v = serde_json::to_value(&b).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(v["error"].is_null(), "{v}");
        assert_eq!(v["files"], serde_json::json!({ "tg.csv": "tg.csv", "/home/radio/trunk-build/units.csv": "units.csv", "channels.csv": "channels.csv" }));
    }

    #[test]
    fn paths_and_escapes() {
        assert_eq!(percent_decode("my%20ui/a%2Bb.js").as_deref(), Some("my ui/a+b.js"));
        assert_eq!(percent_decode("bad%2"), None);
        assert_eq!(percent_decode("%FF"), None);
    }

    #[test]
    fn its_own_pages_and_programs_are_let_in() {
        assert_eq!(admit(true, Some("localhost:8080"), Some("http://localhost:8080"), &[]), Ok(false));
        assert_eq!(admit(true, Some("127.0.0.1:8080"), Some("http://127.0.0.1:8080"), &[]), Ok(false));
        assert_eq!(admit(true, Some("[::1]:8080"), Some("http://[::1]:8080"), &[]), Ok(false));
        // The Vite dev server proxies with the page's Host.
        assert_eq!(admit(true, Some("localhost:5173"), Some("http://localhost:5173"), &[]), Ok(false));
        // curl, scripts: no Origin.
        assert_eq!(admit(true, Some("localhost:8080"), None, &[]), Ok(false));
        assert_eq!(admit(true, None, None, &[]), Ok(false));
        // Bound to every address: reached by the machine's name or address.
        assert_eq!(admit(false, Some("radiobox.local:8080"), Some("http://radiobox.local:8080"), &[]), Ok(false));
        assert_eq!(admit(false, Some("192.168.1.20:8080"), Some("http://192.168.1.20:8080"), &[]), Ok(false));
    }

    #[test]
    fn other_sites_are_refused() {
        assert!(admit(true, Some("localhost:8080"), Some("https://evil.example"), &[]).is_err());
        assert!(admit(false, Some("192.168.1.20:8080"), Some("https://evil.example"), &[]).is_err());
        assert!(admit(true, Some("localhost:8080"), Some("null"), &[]).is_err());
        // DNS rebinding: evil.example resolved to 127.0.0.1, so the page is "same origin".
        assert!(admit(true, Some("evil.example:8080"), Some("http://evil.example:8080"), &[]).is_err());
        assert!(admit(true, Some("evil.example:8080"), None, &[]).is_err());
    }

    /// Bound to every address (the Docker image binds 0.0.0.0): DNS rebinding points another site's
    /// name at this machine's address, the page then "same origin". The machine's own names and
    /// addresses are still answered: an address, a name of the local network's, one listed.
    #[test]
    fn off_loopback_another_sites_name_is_refused() {
        assert!(admit(false, Some("evil.test:8080"), Some("http://evil.test:8080"), &[]).is_err());
        assert!(admit(false, Some("evil.test:8080"), None, &[]).is_err());
        assert!(admit(false, Some("rebind.example.com"), Some("http://rebind.example.com"), &[]).is_err());
        assert_eq!(admit(false, Some("192.168.1.20:8080"), Some("http://192.168.1.20:8080"), &[]), Ok(false));
        assert_eq!(admit(false, Some("[fd00::20]:8080"), Some("http://[fd00::20]:8080"), &[]), Ok(false));
        assert_eq!(admit(false, Some("localhost:8080"), Some("http://localhost:8080"), &[]), Ok(false));
        assert_eq!(admit(false, Some("radiobox.local:8080"), Some("http://radiobox.local:8080"), &[]), Ok(false));
        assert_eq!(admit(false, Some("radiobox:8080"), Some("http://radiobox:8080"), &[]), Ok(false));
        assert_eq!(admit(false, Some("radio.home.arpa:8080"), Some("http://radio.home.arpa:8080"), &[]), Ok(false));
        assert_eq!(admit(false, Some("radiobox.tail1234.ts.net:8080"), Some("http://radiobox.tail1234.ts.net:8080"), &[]), Ok(false));
        let listed = vec!["https://radio.example.com".to_string()];
        assert_eq!(admit(false, Some("radio.example.com"), Some("https://radio.example.com"), &listed), Ok(false));
    }

    /// `server.hostname` is answered bound either way (a proxy in front, `tailscale serve`); passkeys
    /// and app sign-in still ask only that the page be this origin's, as before.
    #[test]
    fn its_hostname_is_answered_and_its_own_pages_are_its_own() {
        let named = &["radio.example.com".to_string()];
        assert_eq!(admit_as(false, named, Some("radio.example.com"), Some("https://radio.example.com"), &[]), Ok(false));
        assert_eq!(admit_as(true, named, Some("radio.example.com:443"), Some("https://radio.example.com:443"), &[]), Ok(false));
        assert!(admit_as(false, named, Some("evil.test"), None, &[]).is_err());
        assert!(own_page(Some("radio.example.com"), Some("https://radio.example.com/")));
        assert!(own_page(Some("192.168.1.20:8080"), None));
        assert!(!own_page(Some("localhost:8080"), Some("https://evil.example")));
        assert!(!own_page(None, Some("http://localhost:8080")));
    }

    /// Every route Setup → Access shows is answered: the Host check takes the names `reach` found
    /// (the tailnet's, Tailscale Serve's, a tunnel's) and `server.hostname`, bound either way.
    #[test]
    fn every_route_shown_is_answered() {
        use crate::reach::{reach, Found};
        let found = Found {
            tailnet_name: Some("radiobox.tail1234.ts.net".into()),
            served: vec![("https://radiobox.tail1234.ts.net".into(), false)],
            tunnels: vec!["https://radio.example.com".into()],
        };
        let addrs: Vec<(String, std::net::IpAddr)> = [("en0", "192.168.1.100"), ("en1", "fd00::7"), ("utun4", "100.103.2.79")].iter().map(|(i, a)| (i.to_string(), a.parse().unwrap())).collect();
        for hostname in ["", "radio.myhouse.net:9443"] {
            let server = trunk_app::config::Server { port: 8080, hostname: hostname.into(), ..Default::default() };
            let names: Vec<String> = server.host().into_iter().chain(found.names()).collect();
            for bind in ["0.0.0.0", "::", "127.0.0.1"] {
                let bind: std::net::IpAddr = bind.parse().unwrap();
                let r = reach(&server, bind, 8080, false, &addrs, &found, false);
                assert!(r.routes.len() >= 3, "{bind}: {:?}", r.routes);
                for route in &r.routes {
                    let origin = route.url.trim_end_matches('/');
                    let host = origin.split_once("://").unwrap().1;
                    assert_eq!(admit_as(bind.is_loopback(), &names, Some(host), Some(origin), &[]), Ok(false), "{bind}, {:?} {}", route.via, route.url);
                }
            }
        }
        // (The names found are this computer's: not just any.)
        assert!(admit_as(true, &found.names(), Some("evil.test"), None, &[]).is_err());
    }

    #[test]
    fn allowed_origins_get_cors() {
        let allowed = vec!["http://192.168.1.50:3000/".to_string(), "null".to_string()];
        assert_eq!(admit(true, Some("localhost:8080"), Some("http://192.168.1.50:3000"), &allowed), Ok(true));
        assert_eq!(admit(true, Some("localhost:8080"), Some("null"), &allowed), Ok(true));
        assert!(admit(true, Some("localhost:8080"), Some("http://192.168.1.51:3000"), &allowed).is_err());
        assert_eq!(admit(true, Some("localhost:8080"), Some("https://anything.example"), &["*".to_string()]), Ok(true));
        // A reverse proxy that passes its own Host, its origin listed.
        let proxied = vec!["https://radio.example.com".to_string()];
        assert_eq!(admit(true, Some("radio.example.com"), Some("https://radio.example.com"), &proxied), Ok(false));
    }

    /// Live audio is asked for by a system's short name.
    #[test]
    fn listening_by_short_name() {
        let one = |system: Option<&str>, talkgroup| Listen { filters: vec![ListenFilter { system: system.map(String::from), talkgroup }], audio: true, voice: None, opus: None };
        let l = one(Some("dcfd"), None);
        assert!(l.wants("dcfd", 101) && !l.wants("wmata", 101));
        let l = one(Some("wmata"), Some(101));
        assert!(l.wants("wmata", 101) && !l.wants("wmata", 102) && !l.wants("dcfd", 101));
        assert!(one(None, None).wants("conv", 7));
        assert!(Listen { filters: Vec::new(), audio: true, voice: None, opus: None }.wants("conv", 7), "no filters: every call");
    }

    /// Several at once: a call is wanted when any filter matches.
    #[test]
    fn listening_to_several() {
        let f = |system: &str, talkgroup| ListenFilter { system: Some(system.into()), talkgroup };
        let l = Listen { filters: vec![f("dcfd", Some(101)), f("dcfd", Some(205)), f("wmata", None)], audio: true, voice: None, opus: None };
        assert!(l.wants("dcfd", 101) && l.wants("dcfd", 205) && l.wants("wmata", 1) && l.wants("wmata", 2));
        assert!(!l.wants("dcfd", 102) && !l.wants("conv", 101));
    }
}
