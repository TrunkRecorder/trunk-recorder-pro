//! The recorder's one mDNS / DNS-SD (Bonjour, Zeroconf) daemon: what it
//! announces on the local network ([`crate::advertise`]) and what it looks
//! for there ([`crate::radio::soapyremote`]), on one thread and one socket,
//! started the first time either needs it. Pure Rust (`mdns-sd`), beside the
//! system's own responder (mDNSResponder, Avahi, Windows'), whose names it
//! leaves alone.

use std::sync::OnceLock;

use mdns_sd::ServiceDaemon;

static DAEMON: OnceLock<Result<ServiceDaemon, String>> = OnceLock::new();

/// The daemon, started now if it isn't yet; why it can't be (no network, the socket refused).
pub fn daemon() -> Result<&'static ServiceDaemon, String> {
    if cfg!(all(test, windows)) {
        // (Windows' firewall would ask whoever is at the screen about each program a test makes.)
        return Err("not in a test".into());
    }
    DAEMON.get_or_init(|| ServiceDaemon::new().map_err(|e| e.to_string())).as_ref().map_err(Clone::clone)
}

/// Stopped as the recorder quits, after what it announced is withdrawn (if it was started).
pub fn shutdown() {
    if let Some(Ok(d)) = DAEMON.get() {
        let _ = d.shutdown();
    }
}
