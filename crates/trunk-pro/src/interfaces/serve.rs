//! A listener for each interface to be served, kept as the config says:
//! [`reconcile`] starts the new ones, stops those turned off or removed, and
//! moves those whose port changed. Each serves its folder and the recorder's
//! API ([`crate::server::interface_app`]). Stopping one closes its pages'
//! connections too. Those with `underPath` are kept the same way for the
//! built-in interface's port, which finds them with [`under_path`].

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use crate::config::Interface;
use crate::runtime::{publish, Ctx};

/// Stops what's served, and closes its connections, when dropped.
struct Stop(watch::Sender<bool>);

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = self.0.send(true);
    }
}

/// An interface being served on its port.
pub struct Serving {
    pub port: u16,
    _stop: Stop,
}

/// An interface being served on the built-in interface's port, under [`Interface::path_of`].
pub struct UnderPath {
    app: axum::Router,
    _stop: Stop,
}

/// What of an interface a path on the built-in interface's port is.
pub enum Under {
    /// `/ui/<id>`: its pages' relative links need the slash.
    NoSlash(String),
    /// The interface's server, and the path (and query) it's asked for there.
    In(axum::Router, String),
}

/// The interface `path` (with its query) on the built-in interface's port is of, if one is served there.
pub fn under_path(ctx: &Ctx, path: &str) -> Option<Under> {
    let rest = path.strip_prefix(Interface::PATHS)?;
    let (id, rest) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    let served = ctx.interfaces.under_path.lock().unwrap();
    let u = served.get(id)?;
    Some(if rest.starts_with('/') { Under::In(u.app.clone(), rest.to_string()) } else { Under::NoSlash(format!("{}{rest}", Interface::path_of(id))) })
}

/// Serve what the config says now, then tell the browsers how that went
/// (an `interfaces` message). Called at start and whenever the interfaces
/// may have changed.
pub async fn reconcile(ctx: Arc<Ctx>) {
    // One at a time: two at once could both start the same one.
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = ONE.lock().await;
    let cfg = ctx.config.lock().unwrap().clone();
    let want: BTreeMap<String, u16> = ctx
        .interfaces
        .all(&cfg, &ctx.config_path)
        .into_iter()
        .filter(|(id, (i, _))| i.enabled && ctx.interfaces.problem(&cfg, id).is_none())
        .map(|(id, (i, _))| (id, i.port))
        .collect();
    ctx.interfaces.serving.lock().unwrap().retain(|id, s| {
        let keep = want.get(id) == Some(&s.port);
        if !keep {
            log::info!("Interface {id}: no longer served on port {}", s.port);
        }
        keep
    });
    reconcile_under_path(&ctx, &cfg);
    let mut problems = BTreeMap::new();
    for (id, port) in want {
        if ctx.interfaces.serving.lock().unwrap().contains_key(&id) {
            continue;
        }
        let addr = SocketAddr::new(ctx.bind, port);
        match bind(addr).await {
            Ok(listener) => {
                let (stop, stopped) = watch::channel(false);
                let host = ctx.config.lock().unwrap().server.url_host(&ctx.bind.to_string());
                log::info!("Interface {id}: {}://{host}:{port}/", ctx.scheme());
                tokio::spawn(run(ctx.clone(), id.clone(), listener, stopped));
                ctx.interfaces.serving.lock().unwrap().insert(id, Serving { port, _stop: Stop(stop) });
            }
            Err(e) => {
                log::warn!("Interface {id}: can't serve it on port {port}: {e}");
                problems.insert(id, e);
            }
        }
    }
    *ctx.interfaces.problems.lock().unwrap() = problems;
    publish(&ctx.hub, ctx.interfaces.list(&cfg, &ctx.config_path));
}

/// Those served on the built-in interface's port, as `cfg` says. (Their own ports don't matter to it: one taken leaves this.)
pub(crate) fn reconcile_under_path(ctx: &Arc<Ctx>, cfg: &crate::config::Config) {
    let want = |id: &str| cfg.server.interfaces.get(id).is_some_and(|i| i.enabled && i.under_path) && ctx.interfaces.dev.as_ref().is_none_or(|d| d.id != id);
    let mut served = ctx.interfaces.under_path.lock().unwrap();
    served.retain(|id, _| {
        let keep = want(id);
        if !keep {
            log::info!("Interface {id}: no longer served at {}", Interface::path_of(id));
        }
        keep
    });
    for id in cfg.server.interfaces.keys().filter(|id| Interface::valid_id(id) && want(id)) {
        served.entry(id.clone()).or_insert_with(|| {
            log::info!("Interface {id}: at {} on the recorder's port too", Interface::path_of(id));
            let (stop, stopped) = watch::channel(false);
            UnderPath { app: crate::server::interface_app(ctx.clone(), id.clone(), stopped, ctx.bind.is_loopback()), _stop: Stop(stop) }
        });
    }
}

/// Stop serving them all (the app is quitting).
pub fn stop_all(ctx: &Ctx) {
    ctx.interfaces.serving.lock().unwrap().clear();
    ctx.interfaces.under_path.lock().unwrap().clear();
}

/// Bind `addr`; a port just let go of may take a moment to be free again.
async fn bind(addr: SocketAddr) -> Result<std::net::TcpListener, String> {
    let mut tries = 0;
    loop {
        match std::net::TcpListener::bind(addr) {
            Ok(l) => return Ok(l),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && tries < 10 => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => return Err(format!("Port {} is in use by another program.", addr.port())),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return Err(format!("Port {} needs administrator rights here: pick one above 1023.", addr.port())),
            Err(e) => return Err(format!("Port {}: {e}", addr.port())),
        }
    }
}

async fn run(ctx: Arc<Ctx>, id: String, listener: std::net::TcpListener, stop: watch::Receiver<bool>) {
    let loopback = ctx.bind.is_loopback();
    let listener = match listener.set_nonblocking(true).and_then(|_| tokio::net::TcpListener::from_std(listener)) {
        Ok(l) => l,
        Err(e) => return log::warn!("Interface {id}: {e}"),
    };
    let app = crate::server::interface_app(ctx.clone(), id.clone(), stop.clone(), loopback);
    let mut until = stop;
    let shutdown = async move {
        let _ = until.wait_for(|stopped| *stopped).await;
    };
    if let Err(e) = crate::tls::serve(listener, ctx.tls.get(), app, shutdown).await {
        log::warn!("Interface {id}: {e}");
    }
}
