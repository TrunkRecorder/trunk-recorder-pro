//! What a page may do with the recorder's API, by the port it came in on
//! and, with signing in on, the user it signed in as.
//!
//! The built-in interface's port is the recorder's own: whoever reaches it
//! runs the recorder (as do pages listed in `server.allowedOrigins`, and
//! programs that aren't browsers). Every other interface has a port of its
//! own ([`crate::interfaces`]), and its connections get the access the config
//! gives it:
//!
//! - **listen**: everything the recorder shows and plays (status, calls on
//!   the air, recorded calls, live audio, the dashboard's figures), and
//!   nothing it could change. The config it's sent is only what its pages
//!   show ([`view::listen_config`]): no plugin settings, key sources, users,
//!   addresses or folders; plugin and interface management messages aren't
//!   sent to it.
//! - **control**: what the built-in interface can do.
//!
//! Signing in (`server.auth`) is off unless enabled. On, a request also
//! gets no more than its user's role allows ([`Caller::access`]): a user
//! signs in with their access token, whose secret comes as `Authorization:
//! Bearer` or `?token=` (programs), or by way of the session cookie
//! `/api/login` sets (browsers: [`Sessions`]), or one of their passkeys
//! signing in sets ([`passkey`]); an app they allowed in the browser sends a
//! token of its own, the same two ways ([`app`]); without one it gets
//! `server.auth.anonymous` (none: it must sign in first). A secret is 32
//! random bytes; the config keeps only its SHA-256.
//!
//! Behind a reverse proxy that signs people in itself (`server.auth.proxy`),
//! a request none of those sign in is who the proxy's header says: from the
//! proxy's addresses alone, and only where the cookie would count (the header
//! is the proxy's stand-in for its own cookie). See [`proxied`]. Behind
//! Cloudflare Access (`proxy.cloudflare`), who its signed token says, from
//! anywhere ([`cloudflare`]).

use std::net::IpAddr;
use std::path::Path;

use axum::http::{header, HeaderMap};
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use trunk_app::config::{Auth, AuthCloudflare, AuthToken, AuthUser};
use trunk_app::protocol::Secret;

use crate::config::ApiAccess;
use crate::runtime::Ctx;
use crate::toolkit::{hex, percent_decode, percent_encode, sha256_hex, unhex};

pub mod app;
pub mod cli;
pub mod cloudflare;
pub mod passkey;
pub mod state;
pub mod view;

/// Which port a request came in on.
#[derive(Clone, Debug)]
pub enum Door {
    /// The built-in interface's.
    Builtin,
    /// Interface `id`'s; `stop` turns true when it's no longer served there.
    Interface { id: String, stop: tokio::sync::watch::Receiver<bool> },
}

/// Who a request says it is.
#[derive(Clone, Debug, PartialEq)]
pub enum Who {
    /// Not signed in (or signing in is off).
    Anonymous,
    /// Signed in as user `name` with `credential`: their access token's
    /// secret's hash (as a secret sent, or a session names it; a token made
    /// again is another sign-in), or `pk:` and the id of the passkey a
    /// session was signed in with ([`passkey_credential`]); `until`, a
    /// session's expiry (Unix s: a cookie's; none, a secret sent each time).
    User { name: String, credential: String, until: Option<u64> },
    /// Signed in by the proxy in front ([`proxied`]) `via` its header or
    /// Cloudflare's token, which named them `asserted`: recorder user `user`
    /// (the user it's mapped to), or by its own name, with `proxy.other`'s access.
    Proxy { asserted: String, user: String, via: Via },
    /// App `name` (`id`, as [`state::State`] keeps it), which `user` let sign
    /// in as them ([`app`]) `until` then: its token sent. It does what the
    /// user may and it was allowed, and never changes who signs in.
    App { user: String, id: String, name: String, until: u64 },
}

/// How the proxy in front said who.
#[derive(Clone, Debug, PartialEq)]
pub enum Via {
    /// Its header, from `peer`, one of its addresses.
    Header(IpAddr),
    /// A token Cloudflare Access signed, for this team and application, good `until` (Unix s, its leeway in).
    Cloudflare { app: AuthCloudflare, until: u64 },
}

/// A request (or a WebSocket, for as long as it lasts): its port and who it is.
#[derive(Clone, Debug)]
pub struct Caller {
    pub door: Door,
    pub who: Who,
}

impl Who {
    /// What its credential allows with signing in on (none: it must sign in),
    /// as the config has it now, and the clock: nothing once it's expired
    /// ([`Who::until`]), or a session signed in before its user was signed
    /// out everywhere (`sessions` keeps when).
    pub fn grants(&self, auth: &Auth, sessions: &Sessions) -> Option<ApiAccess> {
        if self.until().is_some_and(|t| crate::clock::unix_s() as u64 >= t) {
            return None;
        }
        match self {
            Who::Anonymous => auth.anonymous,
            // (A session signed in before they were signed out everywhere: nothing.)
            Who::User { name, credential, until } => auth.users.get(name).filter(|u| holds(u, credential) && !until.is_some_and(|t| sessions.signed_out(name, t))).map(|u| u.access),
            // (The proxy gone, or set as it can't be, `peer` no longer its (or Cloudflare's in its
            // place), Cloudflare's application another, or its name another user's now: nothing.)
            Who::Proxy { asserted, user, via } => {
                auth.proxy.as_ref().filter(|p| p.problem().is_none()).filter(|p| match via {
                    Via::Header(peer) => p.cloudflare.is_none() && p.trusts(*peer),
                    Via::Cloudflare { app, .. } => p.cloudflare.as_ref() == Some(app),
                })?;
                auth.proxied(asserted).filter(|(u, _)| u == user).map(|(_, a)| a)
            }
            // (Removed, or what its user allowed it with gone: nothing.)
            Who::App { id, .. } => sessions.state.app(id).and_then(|a| app::live(auth, sessions, &a, crate::clock::unix_s() as u64)),
        }
    }

    /// When it stops signing anyone in (Unix s): a session's cookie, or
    /// Cloudflare's token, expiring. A WebSocket it opened is closed then.
    pub fn until(&self) -> Option<u64> {
        match self {
            Who::User { until, .. } => *until,
            Who::Proxy { via: Via::Cloudflare { until, .. }, .. } => Some(*until),
            Who::App { until, .. } => Some(*until),
            _ => None,
        }
    }

    /// The user's name, if it signed in.
    pub fn user(&self) -> Option<&str> {
        match self {
            Who::Anonymous => None,
            Who::User { name, .. } | Who::Proxy { user: name, .. } | Who::App { user: name, .. } => Some(name),
        }
    }

    /// Whether it's a person: a user signed in themselves, or by the proxy
    /// in front. What only they do (allow an app, add a passkey, sign
    /// themselves out everywhere, change who signs in) an app's token doesn't.
    pub fn person(&self) -> bool {
        matches!(self, Who::User { .. } | Who::Proxy { .. })
    }

    /// How it signed in, in words for the log ([`Logged`]): "signed in with
    /// their access token", "… with passkey "iPhone"" (its name as `auth` has
    /// it), "… by the proxy", "… by Cloudflare Access", "as app "Trunk
    /// Monitor"", or "not signed in". Never the credential itself.
    pub fn how(&self, auth: &Auth) -> String {
        match self {
            Who::Anonymous => "not signed in".into(),
            Who::User { name, credential, .. } => match credential.strip_prefix("pk:") {
                Some(id) => match auth.users.get(name).and_then(|u| u.passkeys.iter().find(|p| p.id == id)) {
                    Some(p) => format!("signed in with passkey \"{}\"", p.name),
                    None => "signed in with a passkey since removed".into(),
                },
                None => "signed in with their access token".into(),
            },
            Who::Proxy { via: Via::Header(_), .. } => "signed in by the proxy".into(),
            Who::Proxy { via: Via::Cloudflare { .. }, .. } => "signed in by Cloudflare Access".into(),
            Who::App { name, .. } => format!("as app \"{name}\""),
        }
    }
}

/// What the log says of signing in and passkeys: user and passkey names, and
/// how the one doing it signed in ([`Who::how`]); never a secret, nor where
/// from — View users can watch the log (its topic, and every warning), and
/// plugins taking it are handed every line.
pub enum Logged<'a> {
    /// `user` signed in `how`: a browser's session made (`/api/login`, a passkey's sign-in).
    SignedIn { user: &'a str, how: String },
    /// `user`, signed in `how`, let app `app` sign in as them with `access` ([`app`]).
    AppSignedIn { user: &'a str, app: &'a str, access: ApiAccess, how: String },
    /// App `app` of `user`'s removed, `by` another user (None: by them, or the app itself).
    AppRemoved { user: &'a str, app: &'a str, by: Option<&'a str> },
    /// A sign-in refused, of `what` (debug: anyone may try, again and again).
    Refused { what: &'a str },
    /// Passkey `passkey` added to `user`'s, by them signed in `how`.
    PasskeyAdded { user: &'a str, passkey: &'a str, how: String },
    /// Passkey `passkey` of `user`'s removed, `by` another user (None: by
    /// themselves, or nobody signed in), signed in `how`.
    PasskeyRemoved { user: &'a str, passkey: &'a str, by: Option<&'a str>, how: String },
}

impl std::fmt::Display for Logged<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Logged::SignedIn { user, how } => write!(f, "User {user}: {how}"),
            Logged::AppSignedIn { user, app, access, how } => write!(f, "User {user}: app \"{app}\" signed in, {} (allowed by them, {how})", role(*access)),
            Logged::AppRemoved { user, app, by } => write!(f, "User {user}: app \"{app}\" removed{}", by.map(|b| format!(" by {b}")).unwrap_or_default()),
            Logged::Refused { what } => write!(f, "Signing in: refused {what}"),
            Logged::PasskeyAdded { user, passkey, how } => write!(f, "User {user}: passkey \"{passkey}\" added ({how})"),
            Logged::PasskeyRemoved { user, passkey, by, how } => write!(f, "User {user}: passkey \"{passkey}\" removed{} ({how})", by.map(|b| format!(" by {b}")).unwrap_or_default()),
        }
    }
}

/// What a role is called on the Access page.
pub fn role(access: ApiAccess) -> &'static str {
    match access {
        ApiAccess::Listen => "View",
        ApiAccess::Control => "Admin",
    }
}

impl Caller {
    /// What it may do now, by the config as it is now: its port's access
    /// (None once its interface is gone or off) and, with signing in on, no
    /// more than its credential's.
    pub fn access(&self, ctx: &Ctx) -> Option<ApiAccess> {
        let cfg = ctx.config.lock().unwrap();
        let door = self.port_access(ctx, &cfg);
        if !cfg.server.auth.enabled {
            return door;
        }
        Some(door?.min(self.who.grants(&cfg.server.auth, &ctx.sessions)?))
    }

    /// Its port's access, by `cfg` (None once its interface is gone or off), whoever it is.
    pub fn port_access(&self, ctx: &Ctx, cfg: &crate::config::Config) -> Option<ApiAccess> {
        match &self.door {
            Door::Builtin => Some(ApiAccess::Control),
            Door::Interface { id, .. } => ctx.interfaces.access(cfg, id),
        }
    }
}

// Which commands a listen-only page may send, and which messages only
// control access hears, are the protocol's to say:
// [`trunk_app::protocol::Command::needs`], [`trunk_app::protocol::ToClient::audience`].

/// The user whose access token's secret `secret` is, by name. (The secret
/// is 256 random bits, so a plain SHA-256 needs no slowing down, and
/// comparing digests with `==` tells a guesser nothing of use: no
/// constant-time compare.)
pub fn user_of<'a>(auth: &'a Auth, secret: &str) -> Option<(&'a String, &'a AuthUser)> {
    let hash = sha256_hex(secret.trim().as_bytes());
    auth.users.iter().find(|(_, u)| u.token.as_ref().is_some_and(|t| t.hash == hash))
}

/// Who signs in with `secret`: [`Who::User`], or None.
pub fn signs_in(auth: &Auth, secret: &str) -> Option<Who> {
    let (name, u) = user_of(auth, secret)?;
    Some(Who::User { name: name.clone(), credential: u.token.as_ref()?.hash.clone(), until: None })
}

/// A session's credential when signed in with the passkey whose id is `id`.
pub fn passkey_credential(id: &str) -> String {
    format!("pk:{id}")
}

/// Whether user `u` still has `credential`: their token's hash, or a passkey of theirs ([`passkey_credential`]).
pub fn holds(u: &AuthUser, credential: &str) -> bool {
    match credential.strip_prefix("pk:") {
        Some(id) => u.passkeys.iter().any(|p| p.id == id),
        None => u.token.as_ref().is_some_and(|t| t.hash == credential),
    }
}

/// The sign-in routes whose POST bodies are credentials: a password or token (`/api/login`),
/// a passkey's answer, an app's code and verifier (`/api/app/token`), its approval or its token
/// to revoke.
const SIGN_IN: &[&str] = &["/api/login", "/api/passkey/", "/api/app/token", "/api/app/approve", "/api/app/revoke"];

/// What credential a request (`method`, `target`, its `headers`) carries, if it does: the
/// things [`identify`] takes as who sends it (an `Authorization` header, `?token=`, this
/// recorder's session cookie `trp_…`, Cloudflare Access's token), or signing in itself (its
/// body, [`SIGN_IN`]). A configured proxy's header isn't one: it says nothing a request can't
/// say of itself. The one test of what must not cross the network readable
/// ([`crate::tls`]'s plain HTTP refusal).
pub fn carries_credential<'a>(method: &str, target: &str, headers: impl Iterator<Item = (&'a str, &'a str)> + Clone) -> Option<&'static str> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let header = |name: &'static str| headers.clone().filter(move |(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v);
    if header("authorization").next().is_some() {
        Some("an Authorization header")
    } else if query.split('&').any(|kv| kv.starts_with("token=")) {
        Some("an access token (?token=)")
    } else if header("cookie").flat_map(|c| c.split(';')).any(|c| c.trim().starts_with("trp_")) {
        Some("a session cookie")
    } else if header(cloudflare::HEADER).next().is_some() {
        Some("a Cloudflare Access token")
    } else if method == "POST" && SIGN_IN.iter().any(|r| if r.ends_with('/') { path.starts_with(r) } else { path == *r }) {
        Some("signing in")
    } else {
        None
    }
}

/// Who a request from `peer` is: the first valid secret of its
/// `Authorization: Bearer` and its `token=` query parameter (a user's access
/// token, or an app's: [`app::signs_in`]), else
/// (`cookie_ok`) a valid session in this recorder's cookie whose user still
/// has its credential, else (`cookie_ok` too) who the proxy in front says
/// ([`proxied`]; Cloudflare's token checked with `keys`). Signing in off, or none valid: anonymous.
/// A secret sent that's none of them, with nothing else saying who, is [`Unknown`], not
/// anonymous: a token removed, made again or mistyped says so, where anonymous View would
/// quietly answer in its place. (A session or the proxy still says who: a proxy in front may
/// send a bearer token of its own.)
pub fn identify(auth: &Auth, sessions: &Sessions, keys: &cloudflare::Keys, headers: &HeaderMap, query: Option<&str>, cookie_ok: bool, peer: Option<IpAddr>) -> Result<Who, Unknown> {
    if !auth.enabled {
        return Ok(Who::Anonymous);
    }
    // The scheme's case is anyone's (RFC 9110), and one space or more follows it.
    let bearer = headers.get_all(header::AUTHORIZATION).into_iter().filter_map(|v| {
        let (scheme, secret) = v.to_str().ok()?.trim().split_once(' ')?;
        scheme.eq_ignore_ascii_case("bearer").then(|| secret.trim_start().to_string())
    });
    let param = query.into_iter().flat_map(|q| q.split('&')).filter_map(|kv| kv.strip_prefix("token=").map(str::to_string));
    let sent: Vec<String> = bearer.chain(param).filter(|s| !s.is_empty()).collect();
    let secret = sent.iter().find_map(|s| signs_in(auth, s).or_else(|| app::signs_in(sessions, s)));
    // (A session's user removed, or their token made again since: nobody.)
    let session = || if cookie_ok { sessions.of(headers).filter(|w| w.grants(auth, sessions).is_some()) } else { None };
    // (A browser sends the proxy its cookie from another site's page too: the header counts where the cookie would.)
    let proxy = || if cookie_ok { proxied(auth, keys, headers, peer) } else { None };
    match secret.or_else(session).or_else(proxy) {
        Some(who) => Ok(who),
        None if sent.is_empty() => Ok(Who::Anonymous),
        None => Err(Unknown),
    }
}

/// A request sent a secret ([`identify`]) that isn't one of this recorder's
/// users' or apps': refused (401), whatever anonymous access allows.
#[derive(Debug, PartialEq)]
pub struct Unknown;

/// Who the proxy in front (`server.auth.proxy`) says a request from `peer`
/// is: the name in its header (one, not empty), if `peer` is one of the
/// proxy's addresses, as [`Auth::proxied`] has it. From any other address
/// the header is no one's (anyone can send it), and that's told once an
/// address: a proxy at an address not listed shows in the log. Behind
/// Cloudflare Access, the email in its token (one), checked ([`cloudflare`]),
/// from any address; the header and its email header are no one's. A proxy
/// set as it can't be ([`trunk_app::config::AuthProxy::problem`]: written so by hand, as the
/// interface won't save it; the log says why as the recorder starts) says
/// nobody: `from` with every address in it would let anyone say who they are.
fn proxied(auth: &Auth, keys: &cloudflare::Keys, headers: &HeaderMap, peer: Option<IpAddr>) -> Option<Who> {
    let p = auth.proxy.as_ref().filter(|p| p.problem().is_none())?;
    if let Some(cf) = &p.cloudflare {
        let mut sent = headers.get_all(cloudflare::HEADER).iter();
        let (Some(v), None) = (sent.next(), sent.next()) else { return None };
        let (asserted, until) = match keys.email(cf, v.to_str().ok()?) {
            Ok(said) => said,
            Err(why) => {
                // (Once a reason: a misconfigured Audience tag shows in the log, a stream of forgeries doesn't.)
                static TOLD: std::sync::Mutex<Vec<&str>> = std::sync::Mutex::new(Vec::new());
                let mut told = TOLD.lock().unwrap();
                if !told.contains(&why.says()) {
                    log::warn!("Signing in: a Cloudflare Access token that {}{}: ignored", why.says(), peer.map(|p| format!(", from {p}")).unwrap_or_default());
                    told.push(why.says());
                }
                return None;
            }
        };
        let (user, _) = auth.proxied(&asserted)?;
        return Some(Who::Proxy { asserted, user, via: Via::Cloudflare { app: cf.clone(), until } });
    }
    let peer = peer?;
    let mut sent = headers.get_all(p.header.as_str()).iter();
    let (Some(v), None) = (sent.next(), sent.next()) else { return None };
    if !p.trusts(peer) {
        static TOLD: std::sync::Mutex<Vec<IpAddr>> = std::sync::Mutex::new(Vec::new());
        let mut told = TOLD.lock().unwrap();
        if told.len() < 50 && !told.contains(&peer) {
            log::warn!("Signing in: {} from {peer}, which isn't one of the proxy's addresses (server.auth.proxy.from): ignored", p.header);
            told.push(peer);
        }
        return None;
    }
    // (UTF-8: a proxy's names needn't be ASCII.)
    let asserted = std::str::from_utf8(v.as_bytes()).ok()?.trim();
    if asserted.is_empty() {
        return None;
    }
    let (user, _) = auth.proxied(asserted)?;
    Some(Who::Proxy { asserted: asserted.to_string(), user, via: Via::Header(peer) })
}

/// How long a browser stays signed in: 30 days.
pub const SESSION_S: u64 = 30 * 24 * 3600;

/// The file beside the config the session key is kept in.
pub const SESSION_KEY_FILE: &str = "session-key";

/// Browsers' sessions: a browser signed in keeps a cookie saying who, with
/// what credential (an access token's hash, or a passkey's id) and until
/// when, signed with this recorder's key, which nothing else knows (it's
/// never in the config, which control pages are sent). Removing the user,
/// making their token again, removing the passkey or signing them out
/// everywhere (after it was signed in) ends the session (it no longer
/// [`Who::grants`] anything); so does a new key, and its expiry.
pub struct Sessions {
    /// What signing in keeps beside the key: who was signed out everywhere
    /// and when, and passkeys' counts ([`state::State`]).
    pub state: state::State,
    key: [u8; 32],
    /// The cookie's name: this key's, so recorders on one host name (other
    /// ports: cookies don't keep to one) don't take each other's.
    cookie: String,
}

impl Sessions {
    /// The recorder's: its key kept in [`SESSION_KEY_FILE`] in `dir`, made the
    /// first time (readable by its owner alone). One that can't be read or
    /// kept is made for this run alone: signing out every browser when it
    /// ends. Its state, kept beside it ([`state::STATE_FILE`]).
    pub fn load(dir: &Path) -> Sessions {
        Sessions { state: state::State::load(dir), ..Sessions::key_in(dir) }
    }

    fn key_in(dir: &Path) -> Sessions {
        let path = dir.join(SESSION_KEY_FILE);
        match std::fs::read_to_string(&path) {
            Ok(s) => match unhex(s.trim()).and_then(|b| <[u8; 32]>::try_from(b).ok()) {
                Some(key) => return Sessions::with_key(key),
                None => log::warn!("{} isn't a session key: making another (browsers sign in again)", path.display()),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                log::warn!("Couldn't read the session key {} ({e}): browsers that sign in are signed out when the recorder stops", path.display());
                return Sessions::fresh();
            }
        }
        let s = Sessions::fresh();
        if let Err(p) = trunk_app::files::write_private(&path, hex(&s.key)) {
            log::warn!("Couldn't keep the session key: browsers that sign in are signed out when the recorder stops. {p}");
        }
        s
    }

    /// One with a new key, kept nowhere (nor its state).
    pub fn fresh() -> Sessions {
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).expect("No random numbers to make the session key with");
        Sessions::with_key(key)
    }

    /// One with a new key, kept nowhere; its state kept in `dir`.
    #[cfg(test)]
    pub fn fresh_in(dir: &Path) -> Sessions {
        Sessions { state: state::State::load(dir), ..Sessions::fresh() }
    }

    fn with_key(key: [u8; 32]) -> Sessions {
        Sessions { state: Default::default(), cookie: format!("trp_{}", &hex(&Sha256::digest(key))[..8]), key }
    }

    /// Whether a session of `user`'s that expires at `until` was signed in
    /// when (or before) they were signed out everywhere: it was signed in
    /// [`SESSION_S`] before it expires.
    fn signed_out(&self, user: &str, until: u64) -> bool {
        self.state.signed_out(user).is_some_and(|at| (until.saturating_sub(SESSION_S) as i64) <= at)
    }

    /// Sign `user` out everywhere: every session of theirs signed in until
    /// now ends. Kept ([`state::State`]), or why not. Blocking.
    pub fn sign_out(&self, auth: &Auth, user: &str) -> Result<(), String> {
        self.state.sign_out(auth, user, crate::clock::unix_s() as i64)
    }

    /// A session for `user` signed in with `credential`, for [`SESSION_S`]
    /// from now: the cookie's value, `<user>.<credential>.<expires, Unix
    /// s>.<HMAC-SHA256 of the rest, hex>` (user and credential
    /// percent-encoded: no dots in them).
    pub fn issue(&self, user: &str, credential: &str) -> String {
        self.issue_until(user, credential, crate::clock::unix_s() as u64 + SESSION_S)
    }

    pub(crate) fn issue_until(&self, user: &str, credential: &str, expires: u64) -> String {
        let body = format!("{}.{}.{expires}", percent_encode(user), percent_encode(credential));
        let mac = hex(&self.mac(&body).finalize().into_bytes());
        format!("{body}.{mac}")
    }

    /// Who session `value` says, if this key signed it and it hasn't expired.
    pub fn verify(&self, value: &str) -> Option<Who> {
        self.verify_at(value, crate::clock::unix_s() as u64)
    }

    fn verify_at(&self, value: &str, now: u64) -> Option<Who> {
        let (body, mac) = value.rsplit_once('.')?;
        self.mac(body).verify_slice(&unhex(mac)?).ok()?;
        let mut parts = body.split('.');
        let (user, credential, expires) = (parts.next()?, parts.next()?, parts.next()?.parse::<u64>().ok()?);
        (parts.next().is_none() && now < expires).then_some(())?;
        Some(Who::User { name: percent_decode(user)?, credential: percent_decode(credential)?, until: Some(expires) })
    }

    fn mac(&self, body: &str) -> Hmac<Sha256> {
        let mut m = Hmac::<Sha256>::new_from_slice(&self.key).expect("HMAC takes a key of any length");
        m.update(body.as_bytes());
        m
    }

    /// `body` signed for `purpose` (a passkey sign-in waiting, [`passkey`]):
    /// `<body>.<HMAC-SHA256, hex>`, with a key made from this one for that
    /// purpose alone, so it's never a session (nor a session one of these).
    pub fn seal(&self, purpose: &str, body: &str) -> String {
        format!("{body}.{}", hex(&self.purpose_mac(purpose, body).finalize().into_bytes()))
    }

    /// The body of `value`, if it's one [`Sessions::seal`] signed for `purpose`.
    pub fn unseal<'a>(&self, purpose: &str, value: &'a str) -> Option<&'a str> {
        let (body, mac) = value.rsplit_once('.')?;
        self.purpose_mac(purpose, body).verify_slice(&unhex(mac)?).ok()?;
        Some(body)
    }

    fn purpose_mac(&self, purpose: &str, body: &str) -> Hmac<Sha256> {
        let mut m = Hmac::<Sha256>::new_from_slice(&self.purpose_key(purpose)).expect("HMAC takes a key of any length");
        m.update(body.as_bytes());
        m
    }

    /// A key made from this one for `purpose` alone.
    fn purpose_key(&self, purpose: &str) -> [u8; 32] {
        self.mac(&format!("trunk-pro key for: {purpose}")).finalize().into_bytes().into()
    }

    fn cipher(&self, purpose: &str) -> ring::aead::LessSafeKey {
        ring::aead::LessSafeKey::new(ring::aead::UnboundKey::new(&ring::aead::CHACHA20_POLY1305, &self.purpose_key(purpose)).expect("a 32-byte key"))
    }

    /// `body` locked for `purpose` (an app's code, [`app`]): unreadable and
    /// unchangeable without this recorder's key, in characters a URL takes
    /// as they are (base64url of a nonce made for it, then the ciphertext).
    pub fn lock(&self, purpose: &str, body: &[u8]) -> String {
        let mut nonce = [0u8; ring::aead::NONCE_LEN];
        getrandom::fill(&mut nonce).expect("No random numbers to lock with");
        let mut out = body.to_vec();
        self.cipher(purpose).seal_in_place_append_tag(ring::aead::Nonce::assume_unique_for_key(nonce), ring::aead::Aad::empty(), &mut out).expect("a body far under the cipher's limit");
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([&nonce[..], &out].concat())
    }

    /// The body of `value`, if it's one [`Sessions::lock`] locked for `purpose`.
    pub fn unlock(&self, purpose: &str, value: &str) -> Option<Vec<u8>> {
        let mut raw = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(value).ok()?;
        let mut rest = raw.split_off(ring::aead::NONCE_LEN.min(raw.len()));
        let nonce = ring::aead::Nonce::try_assume_unique_for_key(&raw).ok()?;
        self.cipher(purpose).open_in_place(nonce, ring::aead::Aad::empty(), &mut rest).ok().map(|plain| plain.to_vec())
    }

    /// Who a request's cookie of this recorder's says (the first valid, if it carries several).
    fn of(&self, headers: &HeaderMap) -> Option<Who> {
        let all = headers.get_all(header::COOKIE).into_iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';'));
        all.filter_map(|c| c.trim().split_once('=')).filter(|(n, _)| *n == self.cookie).find_map(|(_, v)| self.verify(v.trim_matches('"')))
    }

    /// The `Set-Cookie` signing a browser in as `user` with `credential`
    /// ([`Sessions::issue`]); `secure` when it came over https.
    pub fn set_cookie(&self, user: &str, credential: &str, secure: bool) -> String {
        format!("{}={}; Path=/; Max-Age={SESSION_S}; HttpOnly; SameSite=Lax{}", self.cookie, self.issue(user, credential), if secure { "; Secure" } else { "" })
    }

    /// The `Set-Cookie` signing a browser out (of this recorder alone).
    pub fn clear_cookie(&self) -> String {
        format!("{}=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax", self.cookie)
    }
}

/// Make user `name` (trimmed) with `access` in `auth`, and an access token
/// for them: its secret, which is had this once, or why not (a bad name, or
/// one taken).
pub fn add_user(auth: &mut Auth, name: &str, access: ApiAccess) -> Result<Secret, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
        return Err("A name is 1 to 64 characters (no control characters).".into());
    }
    if auth.users.contains_key(name) {
        return Err(format!("There's a user named \"{name}\" already."));
    }
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| format!("No random numbers to make a secret with: {e}"))?;
    let secret = format!("trp_{}", hex(&b));
    let token = AuthToken { hash: sha256_hex(secret.as_bytes()), created: crate::clock::unix_s() as i64 };
    auth.users.insert(name.into(), AuthUser { access, token: Some(token), passkeys: vec![] });
    Ok(Secret::new(secret))
}

/// Why `caller` (with listen access) can't send a `ty` command: its interface's access, or its user's.
pub fn refusal(ctx: &Ctx, caller: &Caller, ty: &str) -> String {
    let port_listens = match &caller.door {
        Door::Interface { id, .. } => ctx.interfaces.access(&ctx.config.lock().unwrap(), id) == Some(ApiAccess::Listen),
        Door::Builtin => false,
    };
    match caller.who.user() {
        _ if port_listens => format!("This interface may only listen, so it can't send \"{ty}\". Give it control access on the recorder's Interfaces page if it should."),
        Some(name) if matches!(caller.who, Who::App { .. }) && ctx.config.lock().unwrap().server.auth.users.get(name).is_none_or(|u| u.access == ApiAccess::Control) => format!("This app was allowed to view only, so it can't send \"{ty}\". Sign it in again as Admin if it should."),
        Some(name) => format!("The user \"{name}\" may only listen, so they can't send \"{ty}\". Give them control access if they should."),
        None => format!("Not signed in, this page may only listen, so it can't send \"{ty}\". Sign in as a user with control access."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn listen_changes_nothing() {
        let parse = |t: &str| trunk_app::protocol::Command::parse(t).unwrap();
        assert!(parse(r#"{"type":"listen","on":true}"#).needs() == ApiAccess::Listen && parse(r#"{"type":"callsQuery","id":1}"#).needs() == ApiAccess::Listen);
        for c in [r#"{"type":"setConfig","config":{},"version":1}"#, r#"{"type":"start"}"#, r#"{"type":"quit"}"#, r#"{"type":"install","kind":"plugin","id":"x","approval":"test"}"#, r#"{"type":"store","kind":"interface"}"#, r#"{"type":"listDir"}"#, r#"{"type":"unlockKeys","source":"a","password":"b"}"#, r#"{"type":"createToken","id":1,"name":"a","access":"listen"}"#] {
            assert_eq!(parse(c).needs(), ApiAccess::Control, "{c}");
        }
    }

    /// A secret is found by its hash wherever it comes: the Authorization
    /// header, `?token=`, a cookie (only when cookies count); anything else,
    /// or signing in off, is anonymous.
    #[test]
    fn a_request_is_who_its_secret_says() {
        let mut auth = Auth { enabled: true, ..Default::default() };
        let secret = add_user(&mut auth, " luke ", ApiAccess::Control).unwrap();
        let s = secret.expose();
        assert!(s.starts_with("trp_") && s.len() == 4 + 64, "{s}");
        let luke = Who::User { name: "luke".into(), credential: sha256_hex(s.as_bytes()), until: None };
        let hash = auth.users["luke"].token.as_ref().unwrap().hash.clone();
        assert_eq!(hash, sha256_hex(s.as_bytes()), "the config keeps its hash, by its trimmed name");
        let with = |name: header::HeaderName, v: String| {
            let mut h = HeaderMap::new();
            h.insert(name, HeaderValue::from_str(&v).unwrap());
            h
        };
        let none = HeaderMap::new();
        let sessions = Sessions::fresh();
        let keys = cloudflare::Keys::from(|_| Err("offline".into()));
        assert_eq!(identify(&auth, &sessions, &keys, &with(header::AUTHORIZATION, format!("Bearer {s}")), None, false, None).unwrap(), luke);
        for v in [format!("bearer {s}"), format!("BEARER   {s}")] {
            assert_eq!(identify(&auth, &sessions, &keys, &with(header::AUTHORIZATION, v.clone()), None, false, None).unwrap(), luke, "{v}: any case, any spaces");
        }
        assert_eq!(identify(&auth, &sessions, &keys, &with(header::AUTHORIZATION, format!("Basic {s}")), None, false, None).unwrap(), Who::Anonymous, "another scheme");
        assert_eq!(identify(&auth, &sessions, &keys, &none, Some(&format!("a=1&token={s}")), false, None).unwrap(), luke);
        let cookie = with(header::COOKIE, format!("other=1; trp_00000000=nope; {}={}", sessions.cookie, sessions.issue("luke", &hash)));
        let session = identify(&auth, &sessions, &keys, &cookie, None, true, None).unwrap();
        assert!(matches!(&session, Who::User { name, credential, until: Some(_) } if *name == "luke" && *credential == hash), "a session in this recorder's cookie, until it expires: {session:?}");
        assert_eq!(identify(&auth, &sessions, &keys, &with(header::COOKIE, format!("{}={s}", sessions.cookie)), None, true, None).unwrap(), Who::Anonymous, "a secret is no session");
        assert_eq!(identify(&auth, &sessions, &keys, &cookie, None, false, None).unwrap(), Who::Anonymous, "a cookie from another site's page doesn't count");
        assert_eq!(identify(&auth, &sessions, &keys, &with(header::AUTHORIZATION, "Bearer trp_0123".into()), Some("token=trp_4567"), true, None), Err(Unknown), "unknown secrets");
        assert_eq!(identify(&Auth { enabled: false, ..auth.clone() }, &sessions, &keys, &with(header::AUTHORIZATION, format!("Bearer {s}")), None, true, None).unwrap(), Who::Anonymous, "signing in off");
        assert!(add_user(&mut auth, "luke", ApiAccess::Listen).unwrap_err().contains("already"));
        for bad in ["", "  ", "a\nb", &"x".repeat(65)] {
            assert!(add_user(&mut auth, bad, ApiAccess::Listen).is_err(), "{bad:?}");
        }
        // A user with no token signs in with nothing.
        auth.users.get_mut("luke").unwrap().token = None;
        assert_eq!(identify(&auth, &sessions, &keys, &with(header::AUTHORIZATION, format!("Bearer {s}")), None, false, None), Err(Unknown), "no token");
        assert_eq!(luke.grants(&auth, &sessions), None);
    }

    /// What the log says of signing in and passkeys: who, which passkey (by
    /// name) and how the one doing it signed in, and never a secret, its
    /// hash, a passkey's id or key, nor the address it came from (View users
    /// can watch the log).
    #[test]
    fn the_log_says_who_and_how_and_no_secret() {
        let mut auth = Auth { enabled: true, ..Default::default() };
        let secret = add_user(&mut auth, "luke", ApiAccess::Control).unwrap();
        add_user(&mut auth, "kiosk", ApiAccess::Listen).unwrap();
        let hash = auth.users["luke"].token.as_ref().unwrap().hash.clone();
        auth.users.get_mut("luke").unwrap().passkeys.push(trunk_app::config::AuthPasskey { name: "Mac".into(), created: 1, id: "PKID-42".into(), key: serde_json::json!({ "cred": "KEY-43" }) });
        let peer: IpAddr = "203.0.113.7".parse().unwrap();
        let app = AuthCloudflare { team: "radio".into(), aud: "aud".into() };
        let token = Who::User { name: "luke".into(), credential: hash.clone(), until: Some(9) };
        let passkey = Who::User { name: "luke".into(), credential: passkey_credential("PKID-42"), until: Some(9) };
        let gone = Who::User { name: "luke".into(), credential: passkey_credential("other"), until: Some(9) };
        let proxy = Who::Proxy { asserted: "luke@example.com".into(), user: "luke".into(), via: Via::Header(peer) };
        let cf = Who::Proxy { asserted: "luke@example.com".into(), user: "luke".into(), via: Via::Cloudflare { app, until: 9 } };
        let hows: Vec<String> = [&token, &passkey, &gone, &proxy, &cf, &Who::Anonymous].iter().map(|w| w.how(&auth)).collect();
        assert_eq!(hows, ["signed in with their access token", "signed in with passkey \"Mac\"", "signed in with a passkey since removed", "signed in by the proxy", "signed in by Cloudflare Access", "not signed in"]);
        let lines = [
            Logged::SignedIn { user: "luke", how: token.how(&auth) }.to_string(),
            Logged::SignedIn { user: "luke", how: passkey.how(&auth) }.to_string(),
            Logged::Refused { what: "an access token that isn't one of this recorder's" }.to_string(),
            Logged::PasskeyAdded { user: "luke", passkey: "iPhone", how: passkey.how(&auth) }.to_string(),
            Logged::PasskeyRemoved { user: "kiosk", passkey: "Wall tablet", by: Some("luke"), how: proxy.how(&auth) }.to_string(),
            Logged::PasskeyRemoved { user: "luke", passkey: "Mac", by: None, how: cf.how(&auth) }.to_string(),
        ];
        assert_eq!(lines[0], "User luke: signed in with their access token");
        assert_eq!(lines[1], "User luke: signed in with passkey \"Mac\"");
        assert_eq!(lines[2], "Signing in: refused an access token that isn't one of this recorder's");
        assert_eq!(lines[3], "User luke: passkey \"iPhone\" added (signed in with passkey \"Mac\")");
        assert_eq!(lines[4], "User kiosk: passkey \"Wall tablet\" removed by luke (signed in by the proxy)");
        assert_eq!(lines[5], "User luke: passkey \"Mac\" removed (signed in by Cloudflare Access)");
        for l in lines.iter().chain(&hows) {
            for secret in [secret.expose(), &hash, &hash[..16], "PKID-42", "KEY-43", "203.0.113.7", "luke@example.com"] {
                assert!(!l.contains(secret), "{l}: {secret}");
            }
        }
    }

    /// The proxy's header is who it says from the proxy's addresses alone,
    /// where the cookie would count, when no secret or session says who; its
    /// name is a user's (or mapped to one), else `other`'s; and it's checked
    /// again against the config as it is now, as any sign-in is.
    #[test]
    fn a_proxy_says_who_from_its_addresses_alone() {
        use trunk_app::config::AuthProxy;
        let mut auth = Auth { enabled: true, ..Default::default() };
        let secret = add_user(&mut auth, "kiosk", ApiAccess::Listen).unwrap();
        auth.users.insert("luke".into(), AuthUser { access: ApiAccess::Control, token: None, passkeys: vec![] });
        let mut proxy = AuthProxy { from: vec!["127.0.0.1".into(), "fd00::/8".into()], ..Default::default() };
        proxy.users.insert("luke@example.com".into(), "luke".into());
        auth.proxy = Some(proxy);
        let sessions = Sessions::fresh();
        let keys = cloudflare::Keys::from(|_| Err("offline".into()));
        let (local, v6, elsewhere): (IpAddr, IpAddr, IpAddr) = ("127.0.0.1".parse().unwrap(), "fd00::5".parse().unwrap(), "192.168.1.9".parse().unwrap());
        let named = |pairs: &[(&str, &str)]| {
            let mut h = HeaderMap::new();
            for (n, v) in pairs {
                h.append(header::HeaderName::from_bytes(n.as_bytes()).unwrap(), HeaderValue::from_bytes(v.as_bytes()).unwrap());
            }
            h
        };
        let who = |auth: &Auth, h: &HeaderMap, cookie_ok: bool, peer: IpAddr| identify(auth, &sessions, &keys, h, None, cookie_ok, Some(peer)).unwrap();
        let luke = Who::Proxy { asserted: "luke@example.com".into(), user: "luke".into(), via: Via::Header(local) };
        let h = named(&[("remote-user", "luke@example.com")]);
        assert_eq!(who(&auth, &h, true, local), luke, "mapped to luke");
        assert_eq!((luke.user(), luke.grants(&auth, &sessions)), (Some("luke"), Some(ApiAccess::Control)), "luke's role, no token needed");
        assert_eq!(who(&auth, &named(&[("Remote-User", " luke ")]), true, v6), Who::Proxy { asserted: "luke".into(), user: "luke".into(), via: Via::Header(v6) }, "the same name, trimmed; a v6 block");
        assert_eq!(who(&auth, &h, true, elsewhere), Who::Anonymous, "from another address: anyone could send it");
        assert_eq!(who(&auth, &h, false, local), Who::Anonymous, "another site's page: as the cookie, it doesn't count");
        assert_eq!(identify(&auth, &sessions, &keys, &h, None, true, None).unwrap(), Who::Anonymous, "no peer known");
        assert_eq!(who(&auth, &named(&[("Remote-User", "luke"), ("Remote-User", "kiosk")]), true, local), Who::Anonymous, "two names: neither");
        assert_eq!(who(&auth, &named(&[("Remote-User", " ")]), true, local), Who::Anonymous, "no name");
        assert_eq!(who(&auth, &named(&[("X-Forwarded-User", "luke")]), true, local), Who::Anonymous, "another header");
        // A secret, or a session, says who first.
        let kiosk = signs_in(&auth, secret.expose()).unwrap();
        let both = named(&[("Remote-User", "luke"), ("Authorization", &format!("Bearer {}", secret.expose()))]);
        assert_eq!(who(&auth, &both, true, local), kiosk, "a token wins");
        let cookie = format!("{}={}", sessions.cookie, sessions.issue("kiosk", &auth.users["kiosk"].token.as_ref().unwrap().hash));
        let session = who(&auth, &named(&[("Remote-User", "luke"), ("Cookie", &cookie)]), true, local);
        assert!(session.user() == Some("kiosk") && session.until().is_some(), "a session wins: {session:?}");
        assert_eq!(who(&auth, &named(&[("Remote-User", "luke"), ("Authorization", "Bearer trp_00")]), true, local).user(), Some("luke"), "a secret that's nobody's: the header");
        // Names that are no user here: other's, by their own name (none: nobody).
        let stranger = named(&[("Remote-User", "Zoë")]);
        assert_eq!(who(&auth, &stranger, true, local), Who::Anonymous);
        auth.proxy.as_mut().unwrap().other = Some(ApiAccess::Listen);
        let zoe = who(&auth, &stranger, true, local);
        assert_eq!((zoe.user(), zoe.grants(&auth, &sessions)), (Some("Zoë"), Some(ApiAccess::Listen)), "UTF-8, as sent");
        // As the config is now: a mapping changed, the address no longer the proxy's, the proxy or the user gone.
        let mut a = auth.clone();
        a.proxy.as_mut().unwrap().users.insert("luke@example.com".into(), "kiosk".into());
        assert_eq!(luke.grants(&a, &sessions), None, "its name is another user's now");
        let mut a = auth.clone();
        a.proxy.as_mut().unwrap().from = vec!["10.0.0.1".into()];
        assert_eq!(luke.grants(&a, &sessions), None, "not the proxy's address now");
        assert_eq!(luke.grants(&Auth { proxy: None, ..auth.clone() }, &sessions), None, "no proxy");
        auth.users.remove("luke");
        assert_eq!(luke.grants(&auth, &sessions), None, "luke removed");
        assert_eq!(identify(&Auth { enabled: false, ..auth.clone() }, &sessions, &keys, &h, None, true, Some(local)).unwrap(), Who::Anonymous, "signing in off");
    }

    /// Behind Cloudflare Access: who its token says, checked, from any
    /// address, mapped as the header's name is; its email header alone, or a
    /// token that won't check, is nobody; a token or a session first; only
    /// where the cookie would count; and again by the config as it is now.
    #[test]
    fn cloudflare_says_who_by_its_token() {
        use cloudflare::tests::{certs, claims, TestKey, AUD};
        use trunk_app::config::AuthProxy;
        let a = TestKey::new("a");
        let served = certs(&[&a]);
        let keys = cloudflare::Keys::from(move |_| Ok(served.clone()));
        let mut auth = Auth { enabled: true, ..Default::default() };
        let secret = add_user(&mut auth, "kiosk", ApiAccess::Listen).unwrap();
        auth.users.insert("luke".into(), AuthUser { access: ApiAccess::Control, token: None, passkeys: vec![] });
        let cf = AuthCloudflare { team: "radio".into(), aud: AUD.into() };
        let mut proxy = AuthProxy { cloudflare: Some(cf.clone()), from: vec!["127.0.0.1".into()], ..Default::default() };
        proxy.users.insert("luke@example.com".into(), "luke".into());
        auth.proxy = Some(proxy);
        keys.refresh(&cf);
        let sessions = Sessions::fresh();
        let now = crate::clock::unix_s() as u64;
        let token = a.sign(&claims("luke@example.com", now));
        let named = |pairs: &[(&str, &str)]| {
            let mut h = HeaderMap::new();
            for (n, v) in pairs {
                h.append(header::HeaderName::from_bytes(n.as_bytes()).unwrap(), HeaderValue::from_bytes(v.as_bytes()).unwrap());
            }
            h
        };
        let elsewhere: IpAddr = "203.0.113.9".parse().unwrap();
        let who = |auth: &Auth, h: &HeaderMap, cookie_ok: bool| identify(auth, &sessions, &keys, h, None, cookie_ok, Some(elsewhere)).unwrap();
        let luke = Who::Proxy { asserted: "luke@example.com".into(), user: "luke".into(), via: Via::Cloudflare { app: cf.clone(), until: now + 3600 + 60 } };
        let h = named(&[("Cf-Access-Jwt-Assertion", &token)]);
        assert_eq!(who(&auth, &h, true), luke, "from an address not listed: the signature is the proof");
        assert_eq!(identify(&auth, &sessions, &keys, &h, None, true, None).unwrap(), luke, "no peer known");
        assert_eq!(luke.grants(&auth, &sessions), Some(ApiAccess::Control));
        assert_eq!(who(&auth, &h, false), Who::Anonymous, "another site's page: as the cookie, it doesn't count");
        for (pairs, why) in [(vec![("Cf-Access-Authenticated-User-Email", "luke@example.com")], "the email header alone"), (vec![("Remote-User", "luke")], "the proxy's header: not Cloudflare's"),
                             (vec![("Cf-Access-Jwt-Assertion", "nope")], "not a token"), (vec![("Cf-Access-Jwt-Assertion", token.as_str()), ("Cf-Access-Jwt-Assertion", token.as_str())], "two tokens")] {
            assert_eq!(identify(&auth, &sessions, &keys, &named(&pairs), None, true, Some("127.0.0.1".parse().unwrap())).unwrap(), Who::Anonymous, "{why}");
        }
        let mut c = claims("luke@example.com", now);
        c["aud"] = serde_json::json!(["another application"]);
        assert_eq!(who(&auth, &named(&[("Cf-Access-Jwt-Assertion", &a.sign(&c))]), true), Who::Anonymous, "another application's");
        // A stranger: other's, by their email.
        let ann = named(&[("Cf-Access-Jwt-Assertion", &a.sign(&claims("ann@example.com", now)))]);
        assert_eq!(who(&auth, &ann, true), Who::Anonymous, "other none");
        auth.proxy.as_mut().unwrap().other = Some(ApiAccess::Listen);
        assert_eq!(who(&auth, &ann, true).grants(&auth, &sessions), Some(ApiAccess::Listen));
        // A token says who first.
        let both = named(&[("Cf-Access-Jwt-Assertion", &token), ("Authorization", &format!("Bearer {}", secret.expose()))]);
        assert_eq!(who(&auth, &both, true), signs_in(&auth, secret.expose()).unwrap(), "a token wins");
        // As the config is now: Cloudflare's application another, or Cloudflare gone (the header's way instead).
        let mut b = auth.clone();
        b.proxy.as_mut().unwrap().cloudflare.as_mut().unwrap().aud = "another".into();
        assert_eq!(luke.grants(&b, &sessions), None, "another application");
        let mut b = auth.clone();
        b.proxy.as_mut().unwrap().cloudflare = None;
        assert_eq!(luke.grants(&b, &sessions), None, "no Cloudflare");
        let by_header = Who::Proxy { asserted: "luke".into(), user: "luke".into(), via: Via::Header("127.0.0.1".parse().unwrap()) };
        assert_eq!((by_header.grants(&b, &sessions), by_header.grants(&auth, &sessions)), (Some(ApiAccess::Control), None), "the header's sign-in, with Cloudflare set: nobody");
    }

    /// Signing in off, a request may do what its port allows; on, no more
    /// than its user's role (or anonymous) allows either, by the config as it
    /// is now: a user removed, or made again under their name, gives nothing.
    #[test]
    fn access_is_the_lower_of_the_port_and_the_user() {
        let dir = crate::db::TestDir::new("access-caller");
        let ctx = crate::runtime::test_ctx(&dir.join("access-caller-cap"));
        let (_tx, stop) = tokio::sync::watch::channel(false);
        let wall = Door::Interface { id: "wall".into(), stop };
        let as_ = |door: &Door, who: &Who| Caller { door: door.clone(), who: who.clone() }.access(&ctx);
        ctx.config.lock().unwrap().server.interfaces.insert("wall".into(), trunk_app::config::Interface { port: 8081, ..Default::default() });
        let (control, listen) = {
            let mut c = ctx.config.lock().unwrap();
            let auth = &mut c.server.auth;
            (add_user(auth, "luke", ApiAccess::Control).unwrap(), add_user(auth, "kiosk", ApiAccess::Listen).unwrap())
        };
        let who = |s: &Secret| signs_in(&ctx.config.lock().unwrap().server.auth, s.expose()).unwrap();
        let (luke, kiosk) = (who(&control), who(&listen));
        for w in [&Who::Anonymous, &luke, &kiosk] {
            assert_eq!((as_(&Door::Builtin, w), as_(&wall, w)), (Some(ApiAccess::Control), Some(ApiAccess::Listen)), "off: the port's, whoever");
        }
        ctx.config.lock().unwrap().server.auth.enabled = true;
        assert_eq!((as_(&Door::Builtin, &Who::Anonymous), as_(&wall, &Who::Anonymous)), (None, None));
        assert_eq!((as_(&Door::Builtin, &luke), as_(&wall, &luke)), (Some(ApiAccess::Control), Some(ApiAccess::Listen)), "a listen interface stays listen");
        assert_eq!((as_(&Door::Builtin, &kiosk), as_(&wall, &kiosk)), (Some(ApiAccess::Listen), Some(ApiAccess::Listen)));
        ctx.config.lock().unwrap().server.auth.anonymous = Some(ApiAccess::Listen);
        assert_eq!(as_(&Door::Builtin, &Who::Anonymous), Some(ApiAccess::Listen));
        assert!(refusal(&ctx, &Caller { door: Door::Builtin, who: kiosk.clone() }, "start").contains("\"kiosk\""));
        assert!(refusal(&ctx, &Caller { door: wall.clone(), who: luke.clone() }, "start").contains("This interface"));
        // Removed, then made again under their name: the old secret is nobody.
        ctx.config.lock().unwrap().server.auth.users.remove("luke");
        assert_eq!(as_(&Door::Builtin, &luke), None);
        add_user(&mut ctx.config.lock().unwrap().server.auth, "luke", ApiAccess::Control).unwrap();
        assert_eq!(as_(&Door::Builtin, &luke), None, "the new luke has another token");
    }

    /// A session is who it says only as this key signed it, until it
    /// expires, and while the user still has the credential it names; the
    /// key is kept beside the config, for its owner alone, and read back;
    /// signing out clears this recorder's cookie alone.
    #[test]
    fn a_session_is_signed_and_ends() {
        let sessions = Sessions::fresh();
        let now = crate::clock::unix_s() as u64;
        let mut auth = Auth { enabled: true, ..Default::default() };
        add_user(&mut auth, "luke.b ÿ", ApiAccess::Control).unwrap();
        let hash = auth.users["luke.b ÿ"].token.as_ref().unwrap().hash.clone();
        let v = sessions.issue("luke.b ÿ", &hash);
        let luke = Who::User { name: "luke.b ÿ".into(), credential: hash.clone(), until: v.split('.').nth(2).and_then(|t| t.parse().ok()) };
        assert!(v.starts_with("luke%2Eb%20%C3%BF.") && v.split('.').count() == 4, "{v}");
        assert_eq!(sessions.verify(&v), Some(luke.clone()), "dots and more in a name");
        assert_eq!(luke.grants(&auth, &sessions), Some(ApiAccess::Control));
        let parts: Vec<&str> = v.split('.').collect();
        let with = |i: usize, p: &str| parts.iter().enumerate().map(|(j, x)| if j == i { p } else { *x }).collect::<Vec<_>>().join(".");
        let expires = parts[2].parse::<u64>().unwrap();
        assert!(expires.abs_diff(now + SESSION_S) <= 2, "30 days");
        for (bad, why) in [(with(0, "kiosk"), "another user"), (with(1, &"0".repeat(64)), "another credential"), (with(2, &(expires + 1).to_string()), "a later expiry"),
                           (with(3, &"0".repeat(64)), "another mac"), (with(3, "zz"), "not hex"), (parts[..3].join("."), "no mac"), (format!("x.{v}"), "a part more"), (String::new(), "nothing")] {
            assert_eq!(sessions.verify(&bad), None, "{why}");
        }
        assert_eq!(sessions.verify_at(&v, expires), None, "expired");
        assert_eq!(sessions.verify_at(&sessions.issue_until("luke.b ÿ", &hash, now - 1), now), None, "expired");
        assert_eq!(Sessions::fresh().verify(&v), None, "another key's");
        // Its token made again: the session names a credential it no longer has.
        auth.users.get_mut("luke.b ÿ").unwrap().token = Some(AuthToken { hash: sha256_hex(b"another"), created: 2 });
        assert_eq!(sessions.verify(&v).unwrap().grants(&auth, &sessions), None, "remade: signed out");
        // The key file: made once, private, read back (the same cookie name); another folder, another recorder.
        let (dir, elsewhere) = (crate::db::TestDir::new("session-key"), crate::db::TestDir::new("session-key-2"));
        let (a, b, other) = (Sessions::load(&dir), Sessions::load(&dir), Sessions::load(&elsewhere));
        assert_eq!((a.key, &a.cookie), (b.key, &b.cookie));
        assert!(a.cookie != other.cookie && a.cookie.starts_with("trp_") && a.cookie.len() == 12, "{}", a.cookie);
        assert_eq!(b.verify(&a.issue("luke", "h")).and_then(|w| w.user().map(str::to_string)), Some("luke".into()), "a restart keeps sessions");
        let kept = std::fs::read_to_string(dir.join(SESSION_KEY_FILE)).unwrap();
        assert_eq!(kept, hex(&a.key), "the key, in hex");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir.join(SESSION_KEY_FILE)).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::write(dir.join(SESSION_KEY_FILE), "nope").unwrap();
        assert!(Sessions::load(&dir).key != a.key, "not a key: another made");
        let set = a.set_cookie("luke", "h", true);
        assert!(set.starts_with(&format!("{}=luke.h.", a.cookie)) && set.contains("; Path=/; Max-Age=2592000; HttpOnly; SameSite=Lax; Secure"), "{set}");
        assert_eq!(a.clear_cookie(), format!("{}=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax", a.cookie));
    }

    /// Every change to a session's cookie, or to a passkey sign-in sealed with
    /// the same key, is refused: each character replaced (by a digit, a letter
    /// that's no hex digit, a separator, `+`, which `u8::from_str_radix` would
    /// take for a sign), taken out or one put in, and every part of it short.
    /// A sign-in sealed for one purpose is nothing for another.
    #[test]
    fn no_change_to_a_session_or_a_sealed_sign_in_is_taken() {
        let sessions = Sessions::fresh();
        let changed = |s: &str| {
            let chars: Vec<char> = s.chars().collect();
            let mut out: Vec<String> = (0..chars.len()).map(|n| chars[..n].iter().collect()).collect();
            for i in 0..=chars.len() {
                for c in ['0', '9', 'f', 'z', '.', '%', '+', '-', ' ', '"'] {
                    let mut put = chars.clone();
                    put.insert(i, c);
                    out.push(put.into_iter().collect());
                    if i < chars.len() && chars[i] != c {
                        let mut swapped = chars.clone();
                        swapped[i] = c;
                        out.push(swapped.into_iter().collect());
                    }
                }
                if i < chars.len() {
                    let mut gone = chars.clone();
                    gone.remove(i);
                    out.push(gone.into_iter().collect());
                }
            }
            out.retain(|m| m != s);
            out
        };
        let v = sessions.issue("luke.b", &sha256_hex(b"secret"));
        assert!(sessions.verify(&v).is_some());
        let tried = changed(&v);
        assert!(tried.len() > 2000, "{}", tried.len());
        for m in &tried {
            assert_eq!(sessions.verify(m), None, "{m}");
        }
        let sealed = sessions.seal("passkey sign-in", "eyJycCI6ImxvY2FsaG9zdCJ9");
        assert_eq!(sessions.unseal("passkey sign-in", &sealed), Some("eyJycCI6ImxvY2FsaG9zdCJ9"));
        for m in changed(&sealed) {
            assert_eq!(sessions.unseal("passkey sign-in", &m), None, "{m}");
        }
        assert_eq!(sessions.unseal("another purpose", &sealed), None);
        // (Hex of either case is the same MAC: the one spelling of it that isn't refused.)
        let (body, mac) = v.rsplit_once('.').unwrap();
        assert!(sessions.verify(&format!("{body}.{}", mac.to_ascii_uppercase())).is_some());
    }

    /// Signed out everywhere at `t`: a session signed in at `t` or before is
    /// ended, one signed in a second later counts.
    #[test]
    fn signed_out_everywhere_ends_sessions_signed_in_until_then() {
        let mut auth = Auth { enabled: true, ..Default::default() };
        add_user(&mut auth, "luke", ApiAccess::Control).unwrap();
        let hash = auth.users["luke"].token.as_ref().unwrap().hash.clone();
        let now = crate::clock::unix_s() as u64;
        let signed_in_at = |t: u64| Who::User { name: "luke".into(), credential: hash.clone(), until: Some(t + SESSION_S) };
        let sessions = Sessions::fresh();
        assert_eq!(signed_in_at(now - 100).grants(&auth, &sessions), Some(ApiAccess::Control), "never signed out");
        sessions.state.sign_out(&auth, "luke", now as i64).unwrap();
        assert_eq!(signed_in_at(now - 100).grants(&auth, &sessions), None, "before");
        assert_eq!(signed_in_at(now).grants(&auth, &sessions), None, "at the same second");
        assert_eq!(signed_in_at(now + 1).grants(&auth, &sessions), Some(ApiAccess::Control), "after");
        let token = Who::User { name: "luke".into(), credential: hash, until: None };
        assert_eq!(token.grants(&auth, &sessions), Some(ApiAccess::Control), "a secret sent with each request: not a session");
    }

    /// What a request carries that isn't a credential signs nobody in: a
    /// header that isn't UTF-8, a scheme with no secret, the config's hash of
    /// a secret sent as the secret (a control user sees the config), a secret
    /// 64 KiB long; of several, the first that is one signs in, wherever it
    /// came in, and the spaces around one are no part of it.
    #[test]
    fn what_isnt_a_credential_signs_nobody_in() {
        let mut auth = Auth { enabled: true, ..Default::default() };
        let secret = add_user(&mut auth, "luke", ApiAccess::Control).unwrap();
        let s = secret.expose();
        let hash = auth.users["luke"].token.as_ref().unwrap().hash.clone();
        let sessions = Sessions::fresh();
        let keys = cloudflare::Keys::from(|_| Err("offline".into()));
        let who = |pairs: &[(&str, &[u8])], query: Option<&str>| {
            let mut h = HeaderMap::new();
            for (n, v) in pairs {
                h.append(header::HeaderName::from_bytes(n.as_bytes()).unwrap(), HeaderValue::from_bytes(v).unwrap());
            }
            identify(&auth, &sessions, &keys, &h, query, true, None).map(|w| w.user().map(str::to_string))
        };
        let luke = Ok(Some("luke".to_string()));
        let bearer = format!("Bearer {s}");
        assert_eq!(who(&[("authorization", bearer.as_bytes())], None), luke);
        assert_eq!(who(&[("authorization", format!("Bearer \t {s}  ").as_bytes())], None), luke, "spaces around it");
        let mut not_utf8 = bearer.clone().into_bytes();
        not_utf8.push(0xff);
        assert_eq!(who(&[("authorization", &not_utf8)], None), Ok(None), "not UTF-8");
        for v in ["Bearer", "Bearer ", "Bearer  ", s, &format!("Token {s}"), &format!("Bearer{s}")] {
            assert_eq!(who(&[("authorization", v.as_bytes())], None), Ok(None), "{v:?}");
        }
        assert_eq!(who(&[("authorization", format!("Bearer {hash}").as_bytes())], Some(&format!("token={hash}"))), Err(Unknown), "its hash is no secret");
        assert_eq!(who(&[("authorization", format!("Bearer {}", "a".repeat(64 << 10)).as_bytes())], None), Err(Unknown), "64 KiB");
        assert_eq!(who(&[("authorization", b"Bearer trp_00"), ("authorization", bearer.as_bytes())], None), luke, "the second of two");
        assert_eq!(who(&[("authorization", b"Bearer trp_00")], Some(&format!("token=trp_11&token={s}"))), luke, "the first that's one");
        assert_eq!(who(&[("authorization", b"Bearer trp_00")], Some("token=trp_11")), Err(Unknown), "none that's one");
        assert_eq!(who(&[], Some(&format!("xtoken={s}&token_={s}"))), Ok(None), "another parameter");
        let mut cookie = format!("{}={}", sessions.cookie, sessions.issue("luke", &hash)).into_bytes();
        assert_eq!(who(&[("cookie", &cookie)], None), luke);
        cookie.push(0xff);
        assert_eq!(who(&[("cookie", &cookie)], None), Ok(None), "a cookie header that isn't UTF-8");
    }

    /// A proxy set as it can't be (written so by hand: the interface won't
    /// save it) signs nobody in: `from` with every address in it, `other`
    /// control. Set as it can be, the same request is who it says.
    #[test]
    fn a_proxy_set_as_it_cant_be_signs_nobody_in() {
        use trunk_app::config::AuthProxy;
        let mut auth = Auth { enabled: true, ..Default::default() };
        add_user(&mut auth, "luke", ApiAccess::Control).unwrap();
        let sessions = Sessions::fresh();
        let keys = cloudflare::Keys::from(|_| Err("offline".into()));
        let anyone: IpAddr = "203.0.113.9".parse().unwrap();
        let mut h = HeaderMap::new();
        h.insert("remote-user", HeaderValue::from_static("luke"));
        let forged = Who::Proxy { asserted: "luke".into(), user: "luke".into(), via: Via::Header(anyone) };
        for (from, other) in [("0.0.0.0/0", None), ("::/0", None), ("203.0.113.0/24", Some(ApiAccess::Control)), ("203.0.113.9/40", None)] {
            auth.proxy = Some(AuthProxy { from: vec![from.into()], other, ..Default::default() });
            assert!(auth.problem().is_some(), "{from}");
            for peer in [anyone, "::ffff:203.0.113.9".parse().unwrap()] {
                assert_eq!(identify(&auth, &sessions, &keys, &h, None, true, Some(peer)).unwrap(), Who::Anonymous, "{from} {peer}");
            }
            assert_eq!(forged.grants(&auth, &sessions), None, "{from}");
        }
        auth.proxy = Some(AuthProxy { from: vec!["203.0.113.0/24".into()], ..Default::default() });
        assert_eq!(identify(&auth, &sessions, &keys, &h, None, true, Some(anyone)).unwrap(), forged, "as it can be");
        assert_eq!(forged.grants(&auth, &sessions), Some(ApiAccess::Control));
    }
}
