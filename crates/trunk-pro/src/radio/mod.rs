//! Radios. Some have a driver built in (RTL-SDR, HackRF, and [`airspy`]: Airspy and HydraSDR);
//! the others' drivers are vendor C libraries — USRP (UHD), bladeRF (libbladeRF) and anything
//! with a SoapySDR module. Nothing links against those: each library is looked for at run
//! time, so the same binary records from the built-in radios out of the box and from these
//! once their driver is installed. `TRUNK_PRO_UHD` / `TRUNK_PRO_BLADERF` / `TRUNK_PRO_SOAPY`
//! name a library file to use instead of searching.
//! An RTL-SDR on another machine (through `rtl_tcp`, [`rtl`]) and a SpyServer ([`spyserver`]) are
//! radios on the network, over plain TCP ([`net`]): nothing to install either.

pub mod airspy;
pub mod bladerf;
pub mod hackrf;
pub mod net;
pub mod priority;
pub mod rtl;
pub mod rtltcp;
mod sdrplay;
pub mod soapy;
pub mod soapyremote;
pub mod spyserver;
pub mod stream;
pub mod uhd;
mod usb_speed;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

/// Held while a radio opens, and while a driver searches for radios. The Airspy driver,
/// librtlsdr and libhackrf find a radio by opening every one of theirs to read its
/// serial and skip any they can't open (on macOS an open is exclusive), so a
/// search or an open beside another radio's open could miss it: "not found" until
/// the retry. The SDRplay API wants its device selection kept apart too. UHD keeps
/// its own lock, so a USRP opens without this one. Taken by [`open`].
fn opening() -> MutexGuard<'static, ()> {
    static OPENING: Mutex<()> = Mutex::new(());
    OPENING.lock().unwrap_or_else(|e| e.into_inner())
}

/// How long an open (or a driver's search for radios) may take, by what it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Deadline {
    /// A radio that opens in well under a second (RTL-SDR, HackRF, Airspy, HydraSDR) or a search: 5 s.
    Quick,
    /// One that loads firmware or an FPGA image as it opens (bladeRF, a SoapySDR module): 15 s.
    Loads,
    /// A USRP: an FPGA image over USB, or a search of the network: 30 s.
    Slow,
}

impl Deadline {
    fn duration(self) -> Duration {
        Duration::from_secs(match self {
            Deadline::Quick => 5,
            Deadline::Loads => 15,
            Deadline::Slow => 30,
        })
    }
}

/// Radios whose open passed its deadline and hasn't returned yet, by name.
static STUCK: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Open the radio `name` ("RTL-SDR 00000050") with `f`, or search for radios,
/// on a thread of its own, under [`opening`] when `shared` (every driver but
/// UHD), given up at the `deadline`.
///
/// A radio whose firmware is stuck (often across a reboot) still enumerates
/// but never answers; the open — usbfs and IOKit calls, a vendor library's —
/// then waits in the kernel for ever, and under [`opening`] no other radio
/// could reopen either (sdr-core's `open_with_deadline`). Given up, the thread
/// is left behind (it holds nothing the program needs: whatever it returns
/// late is dropped, closing it) and `name` is refused at once until it
/// returns, so two opens never talk to one radio together. Other radios open
/// as usual.
pub fn open<T: Send + 'static>(name: &str, deadline: Deadline, shared: bool, f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    open_within(name, deadline.duration(), shared, f)
}

fn open_within<T: Send + 'static>(name: &str, deadline: Duration, shared: bool, f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    let wedged = || format!("{name} isn't answering (its firmware is stuck): unplug it and plug it back in, or power-cycle its USB hub");
    if STUCK.lock().unwrap().iter().any(|s| s == name) {
        return Err(wedged());
    }
    let _one = shared.then(opening);
    let (tx, rx) = std::sync::mpsc::channel();
    let given_up = Arc::new(AtomicBool::new(false));
    let (gave_up, key) = (Arc::clone(&given_up), name.to_string());
    std::thread::Builder::new()
        .name("radio-open".into())
        .spawn(move || {
            let r = f();
            let mut stuck = STUCK.lock().unwrap();
            if gave_up.load(Ordering::SeqCst) {
                stuck.retain(|s| *s != key);
            }
            let _ = tx.send(r);
        })
        .map_err(|e| format!("open {name}: {e}"))?;
    match rx.recv_timeout(deadline) {
        Ok(r) => r,
        Err(_) => {
            // (Under STUCK's lock, so the thread's own check can't come between.)
            let mut stuck = STUCK.lock().unwrap();
            if let Ok(r) = rx.try_recv() {
                return r;
            }
            given_up.store(true, Ordering::SeqCst);
            stuck.push(name.to_string());
            log::error!("{} (no answer in {} s)", wedged(), deadline.as_secs());
            Err(wedged())
        }
    }
}

/// Why one radio a source may take didn't open ([`open_taken`]).
pub enum Refused {
    /// Something else has it (another program, another recorder): noted ([`taken`]), and the next
    /// is tried.
    Taken(String),
    /// It wouldn't open now for another reason, or a source of this recorder's has it: the next
    /// is tried, nothing noted.
    Passed(String),
    /// What no other radio would open either (a tuner the driver doesn't drive): said at once.
    Failed(String),
}

/// Open the radio a source takes (`takes`, [`Config::takes`](trunk_app::config::Config::takes))
/// among those its driver found now: `ids`, theirs in the driver's order ("" for one with none),
/// of `kind` (a source's `type`). Each it may take ([`Takes::order`]) is tried with `open` (its
/// place in `ids`) until one opens, one refused passed over for the next; else the last refusal,
/// or why there was none to try ([`Takes::none_left`]). Each tried forgets what was noted of it,
/// and one something else has is noted again, with the time ([`taken`]). The one way a driver of
/// radios found by serial (RTL-SDR, Airspy, HydraSDR, HackRF, bladeRF) picks its radio, so two
/// sources on First available don't take one radio, nor one another source names.
pub fn open_taken<T>(kind: &str, name: &str, takes: &Takes, ids: &[&str], mut open: impl FnMut(usize) -> Result<T, Refused>) -> Result<T, String> {
    let mut last = format!("open {name}: {}", takes.none_left(ids.len()));
    for place in takes.order(ids) {
        let tried = open(place);
        let note = match &tried {
            Err(Refused::Taken(e)) => Some(e.as_str()),
            _ => None,
        };
        noted(kind, ids[place], note);
        match tried {
            Ok(t) => return Ok(t),
            Err(Refused::Taken(e) | Refused::Passed(e)) => last = e,
            Err(Refused::Failed(e)) => return Err(e),
        }
    }
    Err(last)
}

/// A value from a vendor library (a device handle) that may be handed to the
/// thread that asked for it: the libraries are thread-safe per handle, and
/// [`open`]'s thread only ever passes it on.
pub struct Handed<T>(pub T);
// SAFETY: see above — one thread uses it at a time.
unsafe impl<T> Send for Handed<T> {}

/// What a USB transfer refused for lack of memory means, when it does: Linux
/// gives usbfs 16 MB by default, and every radio keeps ~2 MB in flight.
pub fn usb_memory_hint(e: &str) -> String {
    if cfg!(target_os = "linux") && (e.contains("ENOMEM") || e.contains("out of memory") || e.contains("Cannot allocate memory")) {
        format!("{e} — Linux's USB memory (usbfs_memory_mb, 16 MB by default) is used up by the radios' transfers: raise it with `echo 0 | sudo tee /sys/module/usbcore/parameters/usbfs_memory_mb` (0 = no limit; add usbcore.usbfs_memory_mb=0 to the kernel command line to keep it)")
    } else {
        e.to_string()
    }
}

/// The sample rates a radio runs at, as it said when opened (trunk-app's: Setup and advice read it too).
pub use trunk_app::rates::Rates;
/// What a radio said it is when it was opened, a found radio, a driver's state: the `radios` message's.
pub use trunk_app::protocol::{Caps, DriverState, FoundRadio, Taken};
use trunk_app::config::{Device, Source, SourceId, SourceKind, Takes};
use trunk_app::gain::Reported;
use trunk_app::protocol::{Drivers, ToClient};

/// A radio's key in what's kept of it ([`known`], [`taken`], [`held`]): its kind (a source's `type`:
/// "airspy", "rtlsdr" behind `rtl_tcp`, "soapy") and what names it there (its serial, a server's
/// `host:port`, SoapySDR device arguments), in lower case (a hex serial or a host name is the same in
/// any case). The one key for every kind.
type Key = (String, String);

fn key(kind: &str, id: &str) -> Key {
    // (A hex serial as sources name it, `0x` and leading zeros aside: SourceInfo::id_form.)
    let id = match trunk_app::config::SourceInfo::of(kind) {
        Some(info) if info.hex_id => info.id_form(id),
        _ => id.trim().to_lowercase(),
    };
    (kind.to_string(), id)
}

/// What each radio said when it was last opened in this run, by [`key`].
static KNOWN: LazyLock<Mutex<HashMap<Key, Caps>>> = LazyLock::new(Default::default);

/// Remember what the radio `id` of `kind` ([`key`]) said when opened: a list of radios then
/// shows it while it records (when it can't be opened to ask), and doesn't open it to ask again.
pub fn remember(kind: &str, id: &str, caps: Caps) {
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).insert(key(kind, id), caps);
}

/// What the radio `id` of `kind` ([`key`]) said when it was last opened in this run.
pub fn known(kind: &str, id: &str) -> Option<Caps> {
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get(&key(kind, id)).cloned()
}

/// The radios something else had when this recorder last tried to open them, by [`key`]: when, and what the driver said.
static TAKEN: LazyLock<Mutex<HashMap<Key, Taken>>> = LazyLock::new(Default::default);

/// What a try to open the radio `id` of `kind` ([`key`]) found: something else has it (`why`, what
/// its driver said: noted, with the time), or not (none: what was noted is forgotten). Every open
/// of a radio a driver can tell this of says so ([`open_taken`], [`hold`]).
pub fn noted(kind: &str, id: &str, taken: Option<&str>) {
    let mut t = TAKEN.lock().unwrap_or_else(|e| e.into_inner());
    match taken {
        Some(why) => t.insert(key(kind, id), Taken { at: crate::clock::unix_s() as u64, why: why.to_string() }),
        None => t.remove(&key(kind, id)),
    };
}

/// Whether something else had the radio `id` of `kind` ([`key`]) when this recorder last tried to open it: when, and why.
pub fn taken(kind: &str, id: &str) -> Option<Taken> {
    TAKEN.lock().unwrap_or_else(|e| e.into_inner()).get(&key(kind, id)).cloned()
}

/// The radios a source of this recorder's has open now, by [`key`] (an RTL-SDR on USB by where it's
/// plugged in: [`rtl`]): which source.
static HELD: LazyLock<Mutex<HashMap<Key, SourceId>>> = LazyLock::new(Default::default);

/// A radio a source has open ([`hold`]): let go of when dropped.
pub struct Held(Key);

impl Drop for Held {
    fn drop(&mut self) {
        HELD.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
    }
}

/// Source `by` has the radio `id` of `kind` ([`key`]) open, until the [`Held`] is dropped: what was
/// noted of it being taken is forgotten (it opened).
pub fn hold(kind: &str, id: &str, by: SourceId) -> Held {
    noted(kind, id, None);
    HELD.lock().unwrap_or_else(|e| e.into_inner()).insert(key(kind, id), by);
    Held(key(kind, id))
}

/// The source of this recorder's that has the radio `id` of `kind` ([`key`]) open now.
pub fn held(kind: &str, id: &str) -> Option<SourceId> {
    HELD.lock().unwrap_or_else(|e| e.into_inner()).get(&key(kind, id)).copied()
}

/// A source's refusal of a rate its radio doesn't run at, the same for every kind:
/// "this Airspy R2 runs at 10 / 2.5 MSPS, not 6: pick one of those in Setup → Radios".
pub fn rate_refusal(what: &str, rates: &Rates, want_hz: f64) -> String {
    let pick = match rates {
        Rates::List(_) => "pick one of those",
        Rates::Range { .. } => "pick one in that range",
    };
    format!("this {what} runs at {rates} MSPS, not {}: {pick} in Setup → Radios", want_hz / 1e6)
}

/// The frequency to ask a radio for: a reference off by `ppm` makes a
/// requested f come out at f·(1 + ppm).
pub fn ppm_corrected(hz: f64, ppm: f64) -> f64 {
    hz / (1.0 + ppm * 1e-6)
}

/// A C string from a driver ("" for null).
///
/// SAFETY (callers): `p` is null or NUL-terminated.
pub unsafe fn cstr(p: *const std::ffi::c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: as the caller promises.
    unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

use std::path::PathBuf;

use libloading::Library;

/// Open the first library that loads: `env` if set, else each candidate
/// name (the system's search path), else versioned files in the usual
/// install folders (`lib<stem>.so.<version>`, highest first). `global`: its
/// symbols resolve the plug-ins it loads itself (SoapySDR's modules).
/// `win_needs`: what it needs beside it on Windows, said when it's there but
/// one of those isn't (": bladeRF.dll needs libusb-1.0.dll beside it").
pub fn load(env: &str, names: &[&str], stem: &str, global: bool, win_needs: &str) -> Result<(Library, String), String> {
    let try_one = |p: &str| -> Result<Library, String> {
        // SAFETY: loading a vendor driver runs its initialisers; that is the point.
        #[cfg(unix)]
        if global {
            use libloading::os::unix::{Library as Unix, RTLD_GLOBAL, RTLD_NOW};
            return unsafe { Unix::open(Some(p), RTLD_NOW | RTLD_GLOBAL) }.map(Library::from).map_err(|e| load_error(&e, win_needs));
        }
        let _ = global;
        unsafe { Library::new(p) }.map_err(|e| load_error(&e, win_needs))
    };
    if let Ok(p) = std::env::var(env) {
        return try_one(&p).map(|l| (l, p.clone())).map_err(|e| format!("{env}={p}: {e}"));
    }
    let mut tried: Vec<String> = Vec::new();
    // A library that exists but won't load (wrong architecture, refused by
    // code signing, missing its own dependencies) says more than "not found".
    let mut refused: Option<String> = None;
    let mut note = |p: &str, e: String| {
        tried.push(p.to_string());
        if refused.is_none() && beside_or_here(p) {
            refused = Some(e);
        }
    };
    for n in names {
        match try_one(n) {
            Ok(l) => return Ok((l, n.to_string())),
            Err(e) => note(n, e),
        }
    }
    for dir in lib_dirs() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut found: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.file_name().and_then(|f| f.to_str()).is_some_and(|f| f.starts_with(&format!("lib{stem}.so.")))).collect();
        found.sort();
        for p in found.iter().rev() {
            let s = p.display().to_string();
            match try_one(&s) {
                Ok(l) => return Ok((l, s)),
                Err(e) => note(&s, e),
            }
        }
    }
    match refused {
        Some(e) => Err(format!("found but couldn't be loaded: {e}")),
        None => Err(format!("not found (looked for {})", tried.join(", "))),
    }
}

/// Whether library `p` is there: as given, or (a bare name, on Windows) beside the program, the
/// first place Windows looks, whatever folder it was started from.
fn beside_or_here(p: &str) -> bool {
    let path = std::path::Path::new(p);
    path.exists() || (cfg!(windows) && path.components().count() == 1 && std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(p).exists())).unwrap_or(false))
}

/// Why a library didn't load, all of it: on Windows libloading says only "LoadLibraryExW failed",
/// the system's reason being its source. With that reason, what it means there: a DLL it needs
/// is missing (126: `win_needs` says which), or it's not a 64-bit Windows DLL (193).
fn load_error(e: &libloading::Error, win_needs: &str) -> String {
    let mut text = e.to_string();
    let mut code = None;
    let mut src = std::error::Error::source(e);
    while let Some(c) = src {
        text.push_str(&format!(": {c}"));
        code = code.or_else(|| c.downcast_ref::<std::io::Error>().and_then(std::io::Error::raw_os_error));
        src = c.source();
    }
    let hint = if cfg!(windows) { code.map_or(String::new(), |c| windows_hint(c, win_needs)) } else { String::new() };
    text + &hint
}

/// What Windows' error `code` loading a DLL that's there means: a DLL it needs is missing (126,
/// `win_needs` says which), or it isn't a 64-bit Windows DLL (193, a 32-bit one say).
fn windows_hint(code: i32, win_needs: &str) -> String {
    match code {
        126 => format!(" — a DLL it needs is missing{win_needs}"),
        193 => " — it isn't a 64-bit Windows DLL: take the x64 one".to_string(),
        _ => String::new(),
    }
}

fn lib_dirs() -> Vec<PathBuf> {
    ["/usr/lib", "/usr/lib64", "/usr/local/lib", "/usr/lib/x86_64-linux-gnu", "/usr/lib/aarch64-linux-gnu", "/usr/lib/arm-linux-gnueabihf"]
        .iter()
        .map(PathBuf::from)
        .collect()
}

/// Where a driver usually lives, per platform, after the bare names.
pub fn candidates(unix_name: &str, mac_name: &str, win_names: &[&'static str]) -> Vec<String> {
    if cfg!(target_os = "macos") {
        ["", "/opt/homebrew/lib/", "/usr/local/lib/", "/opt/local/lib/"].iter().map(|d| format!("{d}{mac_name}")).collect()
    } else if cfg!(windows) {
        win_names.iter().map(|s| s.to_string()).collect()
    } else {
        vec![unix_name.to_string()]
    }
}

/// Every radio found, of every kind, and each driver's state: the `radios` message. USRPs and
/// SoapySDR devices are searched for only with `search` (a search can take seconds); the radios on
/// the network `sources` name are asked with `ask` ([`network`]). Each says which source of this
/// recorder's has it open ([`held`]) and whether something else had it the last time it was tried
/// ([`taken`]): never found out by opening it here. What was noted of one no longer found is forgotten.
pub fn radios(search: bool, sources: &[Source], ask: bool) -> ToClient {
    let built_in = || DriverState { available: true, detail: "built in".into(), searched: true };
    let mut drivers = Drivers { hackrf: built_in(), airspy: built_in(), hydrasdr: built_in(), bladerf: bladerf::info(), usrp: uhd::info(), ..Default::default() };
    let mut found = rtl::found();
    found.extend(hackrf::found());
    for lib in airspy::Lib::ALL {
        found.extend(airspy::found(lib));
    }
    // (Listed whenever its library is there: no search needed.)
    if drivers.bladerf.available {
        drivers.bladerf.searched = true;
        found.extend(bladerf::found());
    }
    if search && drivers.usrp.available {
        drivers.usrp.searched = true;
        match uhd::find("") {
            Ok(v) => found.extend(v.iter().map(|s| usrp_found(s))),
            Err(e) => drivers.usrp.detail = e,
        }
    }
    let soapy;
    (soapy, drivers.soapy) = soapy::found(search);
    found.extend(soapy);
    told(found, drivers, sources, ask)
}

/// The `radios` message of the radios the drivers found (`found`, each driver's state in `drivers`:
/// a kind searched for is listed whole) and those on the network `sources` name ([`network`], asked
/// with `ask`): each with which source has it open and what was noted of it being taken. What was
/// noted of a radio of a kind listed whole that isn't among them is forgotten.
fn told(mut found: Vec<FoundRadio>, drivers: Drivers, sources: &[Source], ask: bool) -> ToClient {
    for f in found.iter_mut() {
        f.taken = taken(&f.kind, &f.id);
        f.open_by = f.open_by.or_else(|| held(&f.kind, &f.id));
    }
    found.extend(network(sources, ask));
    let mut whole = vec!["rtlsdr", "hackrf", "airspy", "hydrasdr", "spyserver"];
    whole.extend([("bladerf", drivers.bladerf.searched), ("usrp", drivers.usrp.searched), ("soapy", drivers.soapy.driver.searched)].into_iter().filter(|(_, l)| *l).map(|(k, _)| k));
    // (A radio on the network is kept by the server its source names.)
    let here: std::collections::HashSet<Key> = found.iter().filter(|f| f.by != Device::Address).map(|f| key(&f.kind, &f.id)).chain(sources.iter().filter_map(on_network).map(|n| key(n.kind, &n.server))).collect();
    TAKEN.lock().unwrap_or_else(|e| e.into_inner()).retain(|k, _| !whole.contains(&k.0.as_str()) || here.contains(k));
    ToClient::Radios { radios: found, drivers }
}

/// The `radios` message of `found` and `sources`' radios on the network, as [`radios`] sends it, for tests.
#[cfg(test)]
pub(crate) fn told_of(found: Vec<FoundRadio>, sources: &[Source]) -> ToClient {
    let built_in = || DriverState { available: true, detail: "built in".into(), searched: true };
    let missing = |what: &str| DriverState { available: false, detail: format!("{what} not found (looked for lib{what}.so)"), searched: false };
    let soapy = trunk_app::protocol::SoapyState { driver: missing("SoapySDR"), ..Default::default() };
    told(found, Drivers { usrp: missing("uhd"), hackrf: built_in(), airspy: built_in(), hydrasdr: built_in(), bladerf: missing("bladeRF"), soapy }, sources, true)
}

/// A source's radio on the network, if it is one ([`Source::server`]).
pub struct OnNetwork<'a> {
    /// "rtlsdr", "spyserver".
    pub kind: &'static str,
    /// As the source gives it (what Setup matches its listing by).
    pub address: &'a str,
    /// `host:port`: what it's kept by ([`key`]).
    pub server: String,
}

pub fn on_network(src: &Source) -> Option<OnNetwork<'_>> {
    let server = src.server()?;
    let (SourceKind::Rtlsdr { address, .. } | SourceKind::Spyserver { address, .. }) = &src.kind else { return None };
    let kind = src.kind.info().key;
    Some(OnNetwork { kind, address: address.trim(), server })
}

/// The radios on the network `sources` name (an RTL-SDR's `rtl_tcp` server, a SpyServer), by the
/// address the source gives: what each said when it was last opened in this run, or (`ask`, and not
/// opened yet) what it says when asked now; `error` when it can't be. (Asked only when wanted: a
/// server another client has may take seconds to say it won't answer, and one `rtl_tcp` serves one
/// client.)
pub fn network(sources: &[Source], ask: bool) -> Vec<FoundRadio> {
    let mut seen = std::collections::HashSet::new();
    sources
        .iter()
        .filter_map(on_network)
        .filter(|n| seen.insert((n.kind, n.server.to_lowercase())))
        .map(|n| {
            let caps = match known(n.kind, &n.server) {
                Some(c) => Ok(c),
                None if ask => match n.kind {
                    "rtlsdr" => rtltcp::ask(&n.server),
                    _ => spyserver::ask(&n.server),
                },
                None => Err(String::new()),
            };
            let label = match &caps {
                Ok(c) => format!("{} at {}", c.model, n.address),
                Err(_) => n.address.to_string(),
            };
            let (caps, error) = match caps {
                Ok(c) => (Some(c), None),
                Err(e) => (None, Some(e).filter(|e| !e.is_empty())),
            };
            let (taken, open_by) = (taken(n.kind, &n.server), held(n.kind, &n.server));
            FoundRadio { kind: n.kind.into(), by: Device::Address, id: n.address.into(), label, caps, error, taken, open_by, ..Default::default() }
        })
        .collect()
}

/// The gains `src`'s radio said it can be set to when it was last opened, where they aren't its kind's own (an
/// RTL-SDR's tuner behind `rtl_tcp`, a SpyServer's steps, a SoapySDR radio's gain elements): what the gain-tuning
/// tool walks. Empty: not opened yet in this run, or its kind's own.
pub fn reported_gains(src: &Source) -> Reported {
    let caps = match &src.kind {
        SourceKind::Soapy { args, .. } => known("soapy", args),
        _ => on_network(src).and_then(|n| known(n.kind, &n.server)),
    };
    caps.map(|c| c.gains).unwrap_or_default()
}

/// A USRP UHD found ("type=b200,name=,serial=3070E68,product=B200"): named by the device arguments
/// that open exactly that one ("serial=3070E68"), with what it said when last opened.
pub(crate) fn usrp_found(found: &str) -> FoundRadio {
    let kv = |k: &str| found.split(',').find_map(|p| p.strip_prefix(&format!("{k}=")).filter(|v| !v.is_empty()).map(str::to_string));
    let id = kv("serial").map(|s| format!("serial={s}")).or_else(|| kv("addr").map(|a| format!("addr={a}"))).unwrap_or_else(|| found.to_string());
    let product = kv("product").or_else(|| kv("type")).unwrap_or_else(|| "USRP".into());
    let label = match (kv("serial"), kv("addr")) {
        (Some(s), _) => format!("{product} · SN {s}"),
        (None, Some(a)) => format!("{product} · {a}"),
        _ => product,
    };
    FoundRadio { kind: "usrp".into(), by: Device::Args, caps: known("usrp", &id), id, label, ..Default::default() }
}

/// " · 10 / 2.5 MSPS" for a found radio whose rates are known (`trunk-pro devices`), else "".
pub fn rates_shown(found: &FoundRadio) -> String {
    found.caps.as_ref().and_then(|c| c.rates.as_ref()).map_or(String::new(), |rates| format!(" · {rates} MSPS"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #219: a Windows DLL that's there but won't load says why, not only "LoadLibraryExW failed".
    #[test]
    fn a_driver_that_wont_load_says_why() {
        let needs = ": bladeRF.dll needs libusb-1.0.dll and pthreadVC2.dll beside it";
        assert_eq!(windows_hint(126, needs), " — a DLL it needs is missing: bladeRF.dll needs libusb-1.0.dll and pthreadVC2.dll beside it");
        assert_eq!(windows_hint(193, needs), " — it isn't a 64-bit Windows DLL: take the x64 one");
        assert_eq!(windows_hint(5, needs), "");
        // A library that isn't there at all: not found, with where it was looked for.
        let e = load("TRUNK_PRO_TEST_NONE", &["libtrunk-pro-none.so.0"], "trunk-pro-none", false, needs).err().unwrap();
        assert!(e.starts_with("not found (looked for libtrunk-pro-none.so.0"), "{e}");
        // One that's there but isn't a library: refused, with the system's reason.
        let dir = std::env::temp_dir().join(format!("trp-load-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("libbad.so.0");
        std::fs::write(&bad, b"not a library").unwrap();
        let e = load("TRUNK_PRO_TEST_NONE", &[bad.to_str().unwrap()], "bad", false, needs).err().unwrap();
        assert!(e.starts_with("found but couldn't be loaded: ") && e.len() > "found but couldn't be loaded: ".len() + 10, "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An open that hangs is given up at its deadline, the radio refused at
    /// once while it stays stuck, others opened meanwhile, and it opens again
    /// once the stuck open returns.
    #[test]
    fn a_hung_open_is_given_up_and_the_radio_refused_until_it_returns() {
        let ms = Duration::from_millis;
        let t = std::time::Instant::now();
        let e = open_within("test-wedged", ms(50), true, move || {
            std::thread::sleep(ms(400));
            Ok(())
        })
        .unwrap_err();
        assert!(t.elapsed() < ms(300) && e.contains("isn't answering"), "{e}");
        let t = std::time::Instant::now();
        assert!(open_within("test-wedged", ms(1000), true, || Ok(())).is_err());
        assert!(t.elapsed() < ms(50), "refused at once");
        assert_eq!(open_within("test-other", ms(1000), true, || Ok(7)), Ok(7), "other radios open");
        std::thread::sleep(ms(500));
        assert_eq!(open_within("test-wedged", ms(1000), true, || Ok(8)), Ok(8));
    }

    #[test]
    fn rate_refusal_names_the_radio_and_the_fix() {
        let r2 = Rates::List(vec![10_000_000, 2_500_000]);
        assert!(r2.allows(2.5e6) && !r2.allows(6e6));
        assert_eq!(rate_refusal("Airspy R2", &r2, 6e6), "this Airspy R2 runs at 10 / 2.5 MSPS, not 6: pick one of those in Setup → Radios");
        let blade = Rates::Range { min: 520_834.0, max: 61_440_000.0 };
        assert!(blade.allows(10e6) && !blade.allows(0.5e6) && !blade.allows(80e6));
        assert_eq!(rate_refusal("bladeRF 2.0", &blade, 80e6), "this bladeRF 2.0 runs at 0.521–61.44 MSPS, not 80: pick one in that range in Setup → Radios");
        let caps = Caps { model: "bladeRF 2.0".into(), rates: Some(blade), ..Default::default() };
        assert_eq!(serde_json::json!(caps), serde_json::json!({ "model": "bladeRF 2.0", "rateRange": [520_834.0, 61_440_000.0] }), "as it's sent");
        assert_eq!(serde_json::from_value::<Caps>(serde_json::json!(caps)).unwrap(), caps, "and read back (the browser's rules)");
    }

    #[test]
    fn usrp_found_strings() {
        let b200 = usrp_found("type=b200,name=MyB200,serial=3070E68,product=B200");
        assert_eq!((b200.by, b200.id.as_str(), b200.label.as_str()), (Device::Args, "serial=3070E68", "B200 · SN 3070E68"));
        let n = usrp_found("type=usrp2,addr=192.168.10.2,name=,serial=");
        assert_eq!((n.id.as_str(), n.label.as_str()), ("addr=192.168.10.2", "usrp2 · 192.168.10.2"));
    }

    /// Taken is what an open found, with when: forgotten when the radio is tried again or opens, and
    /// when it's no longer found. Which source has a radio open is said while it does, and not as taken.
    #[test]
    fn taken_is_what_an_open_found_and_open_is_what_is_held() {
        let takes = |id: &str| Takes::named(&trunk_app::config::SourceInfo::AIRSPY, id, None);
        // A radio something else has: passed over, noted with the time and why; the next opens.
        let t0 = crate::clock::unix_s() as u64;
        let opened = open_taken("test-airspy", "Test", &takes(""), &["AA", "BB"], |place| if place == 0 { Err(Refused::Taken("busy".into())) } else { Ok(place) });
        assert_eq!(opened, Ok(1));
        let t = taken("test-airspy", "aa").expect("noted, in any case");
        assert!(t.at >= t0 && t.why == "busy", "{t:?}");
        assert_eq!(taken("test-airspy", "BB"), None);
        // Tried again and it fails another way: forgotten (it wasn't seen taken this time).
        let _ = open_taken("test-airspy", "Test", &takes("AA"), &["AA", "BB"], |_| Err::<(), _>(Refused::Passed("no".into())));
        assert_eq!(taken("test-airspy", "AA"), None);
        // Held: said as open by the source, forgotten as taken, and let go of when dropped.
        noted("test-airspy", "AA", Some("busy"));
        let h = hold("test-airspy", "aa", SourceId(3));
        assert_eq!((held("test-airspy", "AA"), taken("test-airspy", "AA")), (Some(SourceId(3)), None));
        drop(h);
        assert_eq!(held("test-airspy", "AA"), None);
    }
}
