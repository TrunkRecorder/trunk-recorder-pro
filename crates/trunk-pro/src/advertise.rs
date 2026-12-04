//! Saying on the local network that the recorder is here: an mDNS / DNS-SD
//! (Bonjour, Zeroconf) service of type `_trunk-pro._tcp` for the built-in
//! interface's port, so an app on the same network lists it without an
//! address typed in. Only while it listens on more than this computer
//! (`server.bind`, `--bind`), and unless `server.advertise` is `false`.
//!
//! The service's TXT record says how to talk to it:
//!
//! | Key | Value |
//! |---|---|
//! | `version` | this program's version (`0.6.2`) |
//! | `api` | the interface protocol's version, as `GET /api/version`'s `api` |
//! | `tls` | `1` over HTTPS (`server.tls`), else `0` |
//! | `hostname` | `server.hostname`'s name (no port), when set: the name an HTTPS certificate is for |
//!
//! Nothing more: who may connect, and with what, is the recorder's to say
//! once asked. A goodbye is sent when the recorder quits ([`Advertised`]'s drop).

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use mdns_sd::{ServiceDaemon, ServiceInfo};
use trunk_app::config::Server;

/// The service type.
pub const SERVICE: &str = "_trunk-pro._tcp.local.";

/// The advertisement, while it's kept: dropped, it says goodbye.
pub struct Advertised {
    daemon: ServiceDaemon,
    fullname: String,
}

/// Advertise the built-in interface, listening on `addr`, as `server` says.
/// `None` when it isn't (bound to loopback, turned off) or can't be (said in the log).
pub fn start(server: &Server, addr: SocketAddr) -> Option<Advertised> {
    if !server.advertise || addr.ip().is_loopback() {
        return None;
    }
    let machine = sysinfo::System::host_name().unwrap_or_default();
    let name = instance_name(&machine, addr.port());
    let host = format!("{}.local.", dns_label(&machine));
    let mut txt = vec![
        ("version", env!("CARGO_PKG_VERSION").to_string()),
        ("api", crate::interfaces::API_VERSION.to_string()),
        ("tls", if server.tls.is_some() { "1" } else { "0" }.to_string()),
    ];
    if let Some(h) = server.host() {
        txt.push(("hostname", h));
    }
    let txt: Vec<(&str, &str)> = txt.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let fail = |e: mdns_sd::Error| log::warn!("Not advertised on the local network ({SERVICE}): {e}");
    // All addresses: each of this computer's, as its network interfaces come and go. One: that one.
    let ip = addr.ip();
    let info = if ip.is_unspecified() { ServiceInfo::new(SERVICE, &name, &host, "", addr.port(), &txt[..]).map(ServiceInfo::enable_addr_auto) } else { ServiceInfo::new(SERVICE, &name, &host, ip, addr.port(), &txt[..]) };
    let info = info.map_err(fail).ok()?;
    let fullname = info.get_fullname().to_string();
    let daemon = ServiceDaemon::new().map_err(fail).ok()?;
    if let IpAddr::V4(_) = ip {
        // (Bound to IPv4 alone: no AAAA records for addresses it doesn't answer on.)
        let _ = daemon.disable_interface(mdns_sd::IfKind::IPv6);
    }
    daemon.register(info).map_err(fail).ok()?;
    log::info!("Advertised on the local network as \"{name}\" ({SERVICE})");
    Some(Advertised { daemon, fullname })
}

impl Drop for Advertised {
    fn drop(&mut self) {
        // The goodbye, so apps drop it from their lists at once, then the daemon's thread ends.
        if let Ok(done) = self.daemon.unregister(&self.fullname) {
            let _ = done.recv_timeout(Duration::from_secs(1));
        }
        let _ = self.daemon.shutdown();
    }
}

/// What apps list it as: "Trunk Recorder Pro on <computer>", and its port when that isn't
/// the default 8080 (two recorders on one computer are two names).
fn instance_name(machine: &str, port: u16) -> String {
    let machine = machine.split('.').next().unwrap_or("").trim();
    let mut name = if machine.is_empty() { "Trunk Recorder Pro".to_string() } else { format!("Trunk Recorder Pro on {machine}") };
    if port != 8080 {
        name.push_str(&format!(" ({port})"));
    }
    // (A DNS-SD instance name is at most 63 bytes.)
    while name.len() > 63 {
        name.pop();
    }
    name
}

/// The computer's name as a host name in `.local`: its first label, lowercase, letters, digits
/// and `-` (anything else a `-`), at most 63 bytes; `trunk-pro` when nothing is left.
fn dns_label(machine: &str) -> String {
    let first = machine.split('.').next().unwrap_or("");
    let l: String = first.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).take(63).collect();
    let l = l.trim_matches('-');
    if l.is_empty() { "trunk-pro".into() } else { l.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(instance_name("Radio-Box.local", 8080), "Trunk Recorder Pro on Radio-Box");
        assert_eq!(instance_name("radiobox", 8095), "Trunk Recorder Pro on radiobox (8095)");
        assert_eq!(instance_name("", 8080), "Trunk Recorder Pro");
        assert!(instance_name(&"x".repeat(80), 8080).len() <= 63);
        assert_eq!(dns_label("Shack's Mac mini.lan"), "shack-s-mac-mini");
        assert_eq!(dns_label("Radio-Box"), "radio-box");
        assert_eq!(dns_label("…"), "trunk-pro");
    }

    #[test]
    fn not_on_loopback_or_when_off() {
        let s = Server::default();
        assert!(start(&s, "127.0.0.1:8080".parse().unwrap()).is_none());
        assert!(start(&s, "[::1]:8080".parse().unwrap()).is_none());
        let off = Server { advertise: false, ..Default::default() };
        assert!(start(&off, "0.0.0.0:8080".parse().unwrap()).is_none());
    }
}
