//! SoapyRemote servers on the local network, found as they announce
//! themselves (`SoapySDRServer` registers `_soapy._tcp` through Avahi or
//! Bonjour), and the radios each offers: in Setup's SoapySDR device list
//! without a search, with the arguments that open them
//! ([`super::soapy::find_remote`]). Browsed on the recorder's mDNS daemon
//! ([`crate::mdns`]) for as long as it runs.
//!
//! Each server is asked for its radios once, when it's found, unless a source
//! uses it already (the server may open its radios to list them, and one
//! that's streaming is left alone); Find asks every server again, through
//! SoapyRemote's own search. Without SoapyRemote's client module here, a
//! server found says what to install.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use mdns_sd::{RecvTimeoutError, ScopedIp, ServiceEvent};
use serde::Serialize;
use trunk_app::config::{soapy_remote, Source, SourceKind};

/// The service type SoapyRemote's servers announce.
pub const SERVICE: &str = "_soapy._tcp.local.";

/// A server found on the network.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Server {
    /// Its host name ("radiopi.local").
    pub host: String,
    /// Where it's reached, `host:port` (its IPv4 address: SoapyRemote's own search uses those).
    pub server: String,
    /// The radios it offers, as asked when it was found; none: not asked (a source uses it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radios: Option<usize>,
    /// Why they couldn't be listed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip)]
    devices: Vec<serde_json::Value>,
}

/// The servers found, by their service's full name.
static SERVERS: Mutex<BTreeMap<String, Server>> = Mutex::new(BTreeMap::new());

/// How long a server's resolutions are gathered before it's asked: one comes from each of this
/// computer's network interfaces it's heard on, each with the addresses there.
const GATHER: Duration = Duration::from_secs(1);
/// Network interfaces of containers and virtual machines on this computer (Docker's bridges and their
/// veths, libvirt's, VirtualBox's, LXD's): an address on one is reached from this computer alone.
const VIRTUAL: &[&str] = &["docker", "br-", "veth", "virbr", "vmnet", "vboxnet", "lxcbr", "lxdbr", "cni", "podman"];

/// A server being heard, before it's asked: its host, port and addresses (each with the interfaces it came on).
struct Heard {
    since: Instant,
    host: String,
    port: u16,
    addrs: BTreeMap<Ipv4Addr, Vec<String>>,
}

/// Look for SoapyRemote servers from now on, on a thread of its own: `sources` are the config's (a server
/// a source uses isn't asked), and `changed` is called when the list of servers or their radios changes.
pub fn watch(sources: impl Fn() -> Vec<Source> + Send + 'static, changed: impl Fn() + Send + 'static) {
    let events = match crate::mdns::daemon().and_then(|d| d.browse(SERVICE).map_err(|e| e.to_string())) {
        Ok(e) => e,
        Err(e) => {
            log::warn!("Not looking for SoapyRemote servers on the local network: {e}");
            return;
        }
    };
    let _ = std::thread::Builder::new().name("soapyremote".into()).spawn(move || {
        let mut heard: BTreeMap<String, Heard> = BTreeMap::new();
        loop {
            match events.recv_timeout(Duration::from_millis(250)) {
                Ok(ServiceEvent::ServiceResolved(s)) => {
                    if SERVERS.lock().unwrap().contains_key(&s.fullname) {
                        continue;
                    }
                    let h = heard.entry(s.fullname.clone()).or_insert_with(|| Heard { since: Instant::now(), host: s.host.trim_end_matches('.').to_string(), port: s.port, addrs: BTreeMap::new() });
                    for a in &s.addresses {
                        if let ScopedIp::V4(v4) = a {
                            h.addrs.entry(*v4.addr()).or_default().extend(v4.interface_ids().iter().map(|i| i.name.clone()));
                        }
                    }
                }
                Ok(ServiceEvent::ServiceRemoved(_, fullname)) => {
                    heard.remove(&fullname);
                    // (Let go of before `changed`, which lists them.)
                    let gone = SERVERS.lock().unwrap().remove(&fullname);
                    if let Some(gone) = gone {
                        log::info!("SoapyRemote server at {} is gone", gone.server);
                        changed();
                    }
                }
                Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            let due: Vec<String> = heard.iter().filter(|(_, h)| h.since.elapsed() >= GATHER).map(|(f, _)| f.clone()).collect();
            for fullname in due {
                let Some(h) = heard.remove(&fullname) else { continue };
                let Some(ip) = address(&h.addrs) else { continue };
                let mut found = Server { host: h.host, server: format!("{ip}:{}", h.port), radios: None, error: None, devices: vec![] };
                if !sources().iter().any(|src| uses(src, &found)) {
                    match super::soapy::find_remote(&found.server) {
                        Ok(d) => (found.radios, found.devices) = (Some(d.len()), d),
                        Err(e) => found.error = Some(e),
                    }
                }
                let what = found.error.clone().unwrap_or_else(|| found.radios.map_or("in use".into(), |n| format!("{n} radio{}", if n == 1 { "" } else { "s" })));
                log::info!("SoapyRemote server found at {} ({}): {what}", found.server, found.host);
                SERVERS.lock().unwrap().insert(fullname, found);
                changed();
            }
        }
    });
}

/// The servers found, for the interface (Setup's SoapySDR source).
pub fn servers() -> Vec<Server> {
    SERVERS.lock().unwrap().values().cloned().collect()
}

/// The radios the servers found offer, as SoapySDR lists devices ([`super::soapy::json`]).
pub fn devices() -> Vec<serde_json::Value> {
    SERVERS.lock().unwrap().values().flat_map(|s| s.devices.clone()).collect()
}

/// The address a server is reached at: an IPv4 one (SoapyRemote's own search uses those), not link-local,
/// on a network interface that isn't a container's or a virtual machine's if it has one; the lowest.
fn address(addrs: &BTreeMap<Ipv4Addr, Vec<String>>) -> Option<Ipv4Addr> {
    let usable = addrs.iter().filter(|(ip, _)| !ip.is_link_local() && !ip.is_loopback());
    let real = |ifaces: &Vec<String>| ifaces.is_empty() || ifaces.iter().any(|i| !VIRTUAL.iter().any(|v| i.starts_with(v)));
    usable.clone().find(|(_, i)| real(i)).or_else(|| usable.clone().next()).map(|(ip, _)| *ip)
}

/// Whether `src` opens a radio on `server` (by its address or its host name).
fn uses(src: &Source, server: &Server) -> bool {
    let SourceKind::Soapy { args, .. } = &src.kind else { return false };
    let Some(at) = soapy_remote(args) else { return false };
    let port = server.server.rsplit_once(':').map_or("", |(_, p)| p);
    at == server.server || at == format!("{}:{port}", server.host.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn soapy(args: &str) -> Source {
        serde_json::from_value(serde_json::json!({ "type": "soapy", "args": args, "centerHz": 0, "rateHz": 2e6 })).unwrap()
    }

    #[test]
    fn its_address_on_the_network() {
        let at = |list: &[(&str, &str)]| list.iter().map(|(ip, i)| (ip.parse().unwrap(), vec![i.to_string()])).collect::<BTreeMap<Ipv4Addr, Vec<String>>>();
        // A Pi with Docker, heard on each of its bridges too (as from the Pi itself): its LAN address.
        let pi = at(&[("172.17.0.1", "docker0"), ("172.18.0.1", "br-69cc77e947b5"), ("192.168.1.104", "eth0"), ("169.254.3.1", "eth0")]);
        assert_eq!(address(&pi), Some("192.168.1.104".parse().unwrap()));
        assert_eq!(address(&at(&[("172.17.0.1", "docker0")])), Some("172.17.0.1".parse().unwrap()), "a bridge's alone: that one");
        assert_eq!(address(&at(&[("169.254.3.1", "en0")])), None);
    }

    #[test]
    fn a_source_on_the_server() {
        let found = Server { host: "radiopi.local".into(), server: "192.168.1.20:55132".into(), radios: None, error: None, devices: vec![] };
        assert!(uses(&soapy("driver=remote,remote=tcp://192.168.1.20:55132,remote:driver=airspy"), &found));
        assert!(uses(&soapy("driver=remote,remote=192.168.1.20"), &found), "the port left off is 55132");
        assert!(uses(&soapy("driver=remote,remote=tcp://RadioPi.local,remote:driver=airspy"), &found), "by its host name");
        assert!(!uses(&soapy("driver=remote,remote=tcp://192.168.1.21:55132"), &found));
        assert!(!uses(&soapy("driver=airspy"), &found));
    }
}
