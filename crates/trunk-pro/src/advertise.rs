//! Announcing the built-in interface on the local network: an mDNS / DNS-SD
//! (Bonjour, Zeroconf) service of type `_trunk-pro._tcp` (the recorder's
//! [`crate::server::APP_ID`]) on its port, so an app on the same network
//! lists it without an address typed in. Only while it listens on more than
//! this computer ([`crate::reach::Listen`]), not inside a container (its
//! network isn't the local one), and unless `server.advertise` is `false`.
//! Sent with the reach figures (`platform.reach.advertised`): Setup → Access
//! shows the name it's listed by.
//!
//! The instance name is `server.name`, else this computer's
//! ([`crate::platform::computer_name`]). Two recorders here with one name:
//! the one announced second is renamed `<name> (2)`, as Bonjour does with any
//! name already taken on the network, and says so. Its host name is its own
//! (`trunk-pro-<host>.local.`), never the computer's `<host>.local.`, which
//! the system's responder (mDNSResponder, Avahi) owns and gives up when
//! another answers for it.
//!
//! The TXT record says how to talk to it:
//!
//! | Key | Value |
//! |---|---|
//! | `txtvers` | `1`: this record's layout |
//! | `id` | this install's, made once and kept in its data folder: the same recorder whatever its name or address |
//! | `version` | this program's version (`0.6.2`) |
//! | `api` | the interface protocol's version, as `GET /api/version`'s `api` |
//! | `tls` | `1` over HTTPS (this run), else `0` |
//! | `hostname` | `server.hostname`'s name (no port), when set: the name an HTTPS certificate is for |
//!
//! Nothing more: who may connect, and with what, is the recorder's to say
//! once asked. Withdrawn with a goodbye when it's turned off or the recorder
//! quits ([`Advertiser::stop`]).

use std::net::{IpAddr, SocketAddr};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use mdns_sd::{DaemonEvent, IfKind, Receiver, ServiceInfo};
use trunk_app::config::Server;

use crate::reach::{Bind, Listen};

/// The service type: the recorder's app id, as `GET /api/version` says it.
pub const SERVICE: &str = "_trunk-pro._tcp.local.";
/// The TXT record's layout.
const TXT_VERSION: &str = "1";
/// An instance name's longest (DNS-SD: one label).
const NAME_MAX: usize = 63;

/// What's announced on the local network, while it is (`Ctx::advertiser`).
#[derive(Default)]
pub struct Advertiser {
    live: Mutex<Option<Live>>,
}

struct Live {
    wanted: Wanted,
    events: Receiver<DaemonEvent>,
    /// The service's full name now (another's name taken: renamed).
    fullname: String,
}

/// What to announce.
#[derive(Clone, Debug, PartialEq)]
struct Wanted {
    name: String,
    host: String,
    ip: IpAddr,
    port: u16,
    txt: Vec<(&'static str, String)>,
}

impl Advertiser {
    /// Announce the built-in interface, listening on `addr` (`tls`: over HTTPS this run), as `server`
    /// says now: started, changed (its name, its TXT record) or withdrawn. Nothing done when that's
    /// what's announced already. Blocks up to a second withdrawing one: not from async code.
    pub fn sync(&self, server: &Server, addr: SocketAddr, tls: bool) {
        let wanted = wanted(server, addr, tls, crate::platform::container().is_some(), &install_id());
        let mut live = self.live.lock().unwrap();
        if live.as_ref().map(|l| &l.wanted) == wanted.as_ref() {
            return;
        }
        if let Some(l) = live.take() {
            l.withdraw();
            if wanted.is_none() {
                log::info!("No longer announced on the local network");
            }
        }
        *live = wanted.and_then(|w| match Live::start(w) {
            Ok(l) => Some(l),
            Err(e) => {
                log::warn!("Not announced on the local network ({SERVICE}): {e}");
                None
            }
        });
    }

    /// The name apps on the local network list it by now, while it's announced (renamed when another
    /// recorder here, or on the network, has the name: said once in the log).
    pub fn name(&self) -> Option<String> {
        let mut live = self.live.lock().unwrap();
        let l = live.as_mut()?;
        for e in l.events.try_iter() {
            if let DaemonEvent::NameChange(c) = e {
                if c.original.eq_ignore_ascii_case(&l.fullname) && !c.new_name.eq_ignore_ascii_case(&l.fullname) {
                    l.fullname = c.new_name;
                    log::info!("Announced on the local network as \"{}\": \"{}\" is another's", instance(&l.fullname), l.wanted.name);
                }
            }
        }
        Some(instance(&l.fullname).to_string())
    }

    /// Withdraw it (the recorder quits).
    pub fn stop(&self) {
        if let Some(l) = self.live.lock().unwrap().take() {
            l.withdraw();
        }
    }
}

impl Live {
    fn start(w: Wanted) -> Result<Live, String> {
        let daemon = crate::mdns::daemon()?;
        let txt: Vec<(&str, &str)> = w.txt.iter().map(|(k, v)| (*k, v.as_str())).collect();
        // All addresses: each of this computer's, as its network interfaces come and go. One: that one.
        let info = if w.ip.is_unspecified() { ServiceInfo::new(SERVICE, &w.name, &w.host, "", w.port, &txt[..]).map(ServiceInfo::enable_addr_auto) } else { ServiceInfo::new(SERVICE, &w.name, &w.host, w.ip, w.port, &txt[..]) };
        let mut info = info.map_err(|e| e.to_string())?;
        if w.ip.is_ipv4() {
            // (Bound to IPv4 alone: no AAAA records for addresses it doesn't answer on.)
            info.set_interfaces(vec![IfKind::IPv4]);
        }
        let fullname = info.get_fullname().to_string();
        let events = daemon.monitor().map_err(|e| e.to_string())?;
        daemon.register(info).map_err(|e| e.to_string())?;
        log::info!("Announced on the local network as \"{}\" ({SERVICE}, port {})", w.name, w.port);
        Ok(Live { wanted: w, events, fullname })
    }

    /// The goodbye, so apps drop it from their lists at once.
    fn withdraw(self) {
        if let Ok(done) = crate::mdns::daemon().and_then(|d| d.unregister(&self.fullname).map_err(|e| e.to_string())) {
            let _ = done.recv_timeout(Duration::from_secs(1));
        }
    }
}

/// What to announce for the built-in interface on `addr` (this install's `id`), if anything: not while
/// it listens on this computer alone, inside a `container`, or turned off.
fn wanted(server: &Server, addr: SocketAddr, tls: bool, container: bool, id: &str) -> Option<Wanted> {
    if !server.advertise || container || Bind::of(&addr.ip().to_string()).listen == Listen::ThisComputer {
        return None;
    }
    let machine = sysinfo::System::host_name().unwrap_or_default();
    let mut txt = vec![("txtvers", TXT_VERSION.to_string()), ("id", id.to_string()), ("version", env!("CARGO_PKG_VERSION").to_string()), ("api", crate::interfaces::API_VERSION.to_string()), ("tls", if tls { "1" } else { "0" }.to_string())];
    if let Some(h) = server.host() {
        txt.push(("hostname", h));
    }
    let name = if server.name.trim().is_empty() { crate::platform::computer_name() } else { server.name.clone() };
    Some(Wanted { name: instance_name(&name), host: host_name(&machine), ip: addr.ip(), port: addr.port(), txt })
}

/// What apps list it as: `name`, trimmed, at most 63 bytes (cut between characters); "Trunk Recorder Pro" when empty.
fn instance_name(name: &str) -> String {
    let mut name = name.trim().to_string();
    if name.is_empty() {
        name = "Trunk Recorder Pro".into();
    }
    while name.len() > NAME_MAX {
        name.pop();
    }
    name
}

/// Its own host name in `.local`: `trunk-pro-` and the computer's host name's first label, lowercase,
/// letters, digits and `-` (anything else a `-`), one label of at most 63 bytes.
fn host_name(machine: &str) -> String {
    let first = machine.split('.').next().unwrap_or("");
    let l: String = first.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let l = l.trim_matches('-');
    let label = if l.is_empty() { crate::server::APP_ID.to_string() } else { format!("{}-{l}", crate::server::APP_ID) };
    format!("{}.local.", label.chars().take(NAME_MAX).collect::<String>().trim_end_matches('-'))
}

/// A service's full name's instance (`Shack (2)._trunk-pro._tcp.local.` → `Shack (2)`).
fn instance(fullname: &str) -> &str {
    fullname.len().checked_sub(SERVICE.len() + 1).filter(|&n| fullname.is_char_boundary(n)).map_or(fullname, |n| &fullname[..n])
}

/// This install's id (16 hex digits), made the first time and kept in its data folder: two recorders
/// with configs of their own have two. Not the directory's recorder id, which no one here should tie to it.
fn install_id() -> String {
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(|| {
        let path = crate::paths::data_dir().join("network-id");
        if let Ok(s) = std::fs::read_to_string(&path) {
            let s = s.trim();
            if s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
                return s.to_string();
            }
        }
        let mut b = [0u8; 8];
        if getrandom::fill(&mut b).is_err() {
            return String::new();
        }
        let id: String = b.iter().map(|x| format!("{x:02x}")).collect();
        if let Err(p) = trunk_app::files::write(&path, &id) {
            log::warn!("Couldn't keep the network id. {p}");
        }
        id
    })
    .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_is_the_app_id() {
        assert_eq!(SERVICE, format!("_{}._tcp.local.", crate::server::APP_ID));
    }

    #[test]
    fn names() {
        assert_eq!(instance_name("  Luke's Mac mini "), "Luke's Mac mini");
        assert_eq!(instance_name(""), "Trunk Recorder Pro");
        let long = instance_name(&"é".repeat(40));
        assert!(long.len() <= NAME_MAX && long.chars().all(|c| c == 'é'));
        assert_eq!(host_name("Shack's Mac mini.lan"), "trunk-pro-shack-s-mac-mini.local.");
        assert_eq!(host_name("Radio-Box"), "trunk-pro-radio-box.local.");
        assert_eq!(host_name("…"), "trunk-pro.local.");
        assert!(host_name(&"x".repeat(80)).len() <= NAME_MAX + ".local.".len());
        assert_eq!(instance("Shack (2)._trunk-pro._tcp.local."), "Shack (2)");
    }

    #[test]
    fn announced_when_others_can_connect() {
        let s = Server::default();
        let at = |a: &str| a.parse::<SocketAddr>().unwrap();
        assert!(wanted(&s, at("127.0.0.1:8080"), false, false, "x").is_none());
        assert!(wanted(&s, at("[::1]:8080"), false, false, "x").is_none());
        assert!(wanted(&s, at("0.0.0.0:8080"), false, true, "x").is_none(), "not in a container");
        assert!(wanted(&Server { advertise: false, ..Default::default() }, at("0.0.0.0:8080"), false, false, "x").is_none());
        let named = Server { name: "Shack".into(), hostname: "Radio.Example.com:8443".into(), ..Default::default() };
        let w = wanted(&named, at("0.0.0.0:8191"), true, false, "0123456789abcdef").unwrap();
        assert_eq!((w.name.as_str(), w.port), ("Shack", 8191));
        let txt: std::collections::BTreeMap<_, _> = w.txt.iter().map(|(k, v)| (*k, v.as_str())).collect();
        assert_eq!(txt["id"], "0123456789abcdef");
        assert_eq!((txt["txtvers"], txt["tls"], txt["hostname"], txt["api"]), ("1", "1", "radio.example.com", "1"));
        assert!(txt.keys().all(|k| k.len() <= 9), "DNS-SD keys: 9 characters at most");
    }
}
