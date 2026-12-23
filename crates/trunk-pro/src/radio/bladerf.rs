//! bladeRF (bladeRF 2.0 micro xA4 / xA9, and the original bladeRF x40 /
//! x115) through libbladeRF, loaded at run time. Needs libbladeRF 2.x
//! installed: `apt install libbladerf2` (plus `bladerf-fpga-hostedxa4` or
//! the FPGA image for your board — Nuand's PPA has them), `brew install
//! libbladerf`, or bladeRF.dll from Nuand's Windows installer. Samples come
//! through the synchronous interface as SC16 Q11 or SC8 Q7 with metadata, so
//! overruns show as gaps in the sample timestamps and are reported as
//! dropped, or as SC16 Q11 packed into 12 bits on the USB, which has no
//! metadata. A bladeRF 2.0 can oversample: the AD9361 at twice its rate, up
//! to 122.88 MSPS, with 8-bit or packed samples, given firmware 2.5.0, FPGA
//! 0.16.0 and libbladeRF 2.6.0.

use trunk_core::dsp::iq16::I16Scale;
use std::ffi::{c_char, c_int, c_uint, c_void, CString};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use libloading::Library;
use trunk_app::config::{Takes, WireFormat, OVERSAMPLE_NOT_SC16};

use super::{cstr, ppm_corrected, Caps, Deadline, DriverState, FoundRadio, Handed, Rates, Refused};
use crate::backoff::Backoff;
use crate::sdr::{pump, Applied, Control, Gain, Regained, Retuned, Silence, Sink, Tunable, Wire};

type Dev = *mut c_void;

const SERIAL_LEN: usize = 33;
const DESC_LEN: usize = 33;

#[repr(C)]
struct DevInfo {
    backend: c_int,
    serial: [c_char; SERIAL_LEN],
    usb_bus: u8,
    usb_addr: u8,
    instance: c_uint,
    manufacturer: [c_char; DESC_LEN],
    product: [c_char; DESC_LEN],
}

/// struct bladerf_range: each value is `field * scale`.
#[repr(C)]
struct Range {
    min: i64,
    max: i64,
    step: i64,
    scale: f32,
}

#[repr(C)]
struct Version {
    major: u16,
    minor: u16,
    patch: u16,
    describe: *const c_char,
}

#[repr(C)]
struct Metadata {
    timestamp: u64,
    flags: u32,
    status: u32,
    actual_count: c_uint,
    reserved: [u8; 32],
}

/// BLADERF_CHANNEL_RX(0).
const RX0: c_int = 0;
/// BLADERF_RX_X1.
const RX_X1: c_int = 0;
/// BLADERF_FEATURE_OVERSAMPLE.
const FEATURE_OVERSAMPLE: c_int = 1;
/// FPGA images whose 8-bit samples have right RX timestamps (0.15.1), and that pack 12-bit samples (0.16.0).
const FPGA_SC8: (u16, u16, u16) = (0, 15, 1);
const FPGA_SC12: (u16, u16, u16) = (0, 16, 0);
/// Oversampling: FPGA 0.16.0 and firmware 2.5.0 have the larger USB buffers (with older ones the
/// board drops samples at its rates), and libbladeRF 2.6.0 is the first to use them.
const OVERSAMPLE_LIB: (u16, u16, u16) = (2, 6, 0);
const OVERSAMPLE_FW: (u16, u16, u16) = (2, 5, 0);
const OVERSAMPLE_FPGA: (u16, u16, u16) = (0, 16, 0);

/// libbladeRF's numbers for the sample formats used here. 2.6.0 put SC16_Q11_PACKED at 1 and
/// moved the others up one, keeping its soname: the numbers are asked of the library by name
/// ([`Formats::named`], 2.6.0 on) or else told by its version ([`Formats::of_version`]).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Formats {
    sc16_meta: c_int,
    sc12: Option<c_int>,
    sc8_meta: Option<c_int>,
    /// A development build between 2.5.0 and 2.6.0, which may number them either way.
    unsure: bool,
}

impl Formats {
    fn named(name: impl Fn(c_int) -> String) -> Option<Formats> {
        let find = |n: &str| (0..16).find(|&i| name(i) == n);
        Some(Formats { sc16_meta: find("BLADERF_FORMAT_SC16_Q11_META")?, sc12: find("BLADERF_FORMAT_SC16_Q11_PACKED"), sc8_meta: find("BLADERF_FORMAT_SC8_Q7_META"), unsure: false })
    }

    fn of_version(v: (u16, u16, u16)) -> Formats {
        match v {
            v if v >= (2, 6, 0) => Formats { sc16_meta: 2, sc12: Some(1), sc8_meta: Some(5), unsure: false },
            (2, 5, 0) => Formats { sc16_meta: 1, sc12: None, sc8_meta: Some(4), unsure: false },
            (2, 5, _) => Formats { sc16_meta: 1, sc12: None, sc8_meta: None, unsure: true },
            _ => Formats { sc16_meta: 1, sc12: None, sc8_meta: None, unsure: false },
        }
    }
}

/// The format numbers this board, its FPGA image and libbladeRF take, or why not.
#[derive(Clone, Debug, PartialEq)]
struct Can {
    sc16: c_int,
    sc12: Result<c_int, String>,
    sc8: Result<c_int, String>,
}

fn dotted(v: (u16, u16, u16)) -> String {
    format!("{}.{}.{}", v.0, v.1, v.2)
}

/// `lib`: libbladeRF's version as it says it; `bladerf2`: a bladeRF 2.0; `fpga`: its FPGA image's version.
fn can(f: &Formats, lib: &str, bladerf2: bool, fpga: Option<(u16, u16, u16)>) -> Can {
    let check = |what: &str, number: Option<c_int>, since_lib: &str, since_fpga: (u16, u16, u16)| {
        // Must stay ahead of bladerf_sync_config: on a bladeRF 1, libbladeRF 2.6.0 refuses 8-bit
        // formats there with the device lock still held, so bladerf_close then deadlocks.
        if !bladerf2 {
            return Err(format!("{what} samples need a bladeRF 2.0: the original bladeRF's FPGA doesn't send them"));
        }
        let Some(n) = number else {
            return Err(if f.unsure {
                format!("this libbladeRF ({lib}, a development build) can't say how it numbers its sample formats: {what} samples need libbladeRF {since_lib} or later")
            } else {
                format!("{what} samples need libbladeRF {since_lib} or later; this is {lib}")
            });
        };
        match fpga {
            Some(v) if v >= since_fpga => Ok(n),
            Some(v) => Err(format!("{what} samples need the bladeRF's FPGA image {} or later; it has {}: install a newer one (Nuand's hostedxA4 / hostedxA9 image)", dotted(since_fpga), dotted(v))),
            None => Err(format!("{what} samples need the bladeRF's FPGA image {} or later, and its version couldn't be read", dotted(since_fpga))),
        }
    };
    Can {
        sc16: f.sc16_meta,
        sc12: check("sc12 (packed)", f.sc12, "2.6.0 (release 2025.10)", FPGA_SC12),
        sc8: check("sc8", f.sc8_meta, "2.5.0 (release 2023.02)", FPGA_SC8),
    }
}

/// Whether a bladeRF 2.0 can oversample with this libbladeRF (`lib`, and as it says it), firmware and
/// FPGA image, or what to update.
fn oversampling(lib: (u16, u16, u16), lib_says: &str, fw: Option<(u16, u16, u16)>, fpga: Option<(u16, u16, u16)>) -> Result<(), String> {
    let has = |v: Option<(u16, u16, u16)>| v.map_or("an unknown version".to_string(), dotted);
    let mut old = Vec::new();
    let mut update = Vec::new();
    if lib < OVERSAMPLE_LIB {
        old.push(format!("libbladeRF {lib_says}"));
        update.push("libbladeRF 2.6.0 (release 2025.10)");
    }
    let fw_old = fw.is_none_or(|v| v < OVERSAMPLE_FW);
    if fw_old {
        old.push(format!("firmware {}", has(fw)));
        update.push("firmware 2.6.0");
    }
    let fpga_old = fpga.is_none_or(|v| v < OVERSAMPLE_FPGA);
    if fpga_old {
        old.push(format!("FPGA image {}", has(fpga)));
        update.push("FPGA image 0.16.0 (Nuand's hostedxA4 / hostedxA9)");
    }
    if old.is_empty() {
        return Ok(());
    }
    let both = if fw_old && fpga_old { ", flashing both before power-cycling the board (libbladeRF won't open it with only one of them new)" } else { "" };
    Err(format!(
        "oversampling needs libbladeRF {}, firmware {} and FPGA image {} or later (with older ones the board drops samples at its rates); this has {}: update to {}{both}",
        dotted(OVERSAMPLE_LIB),
        dotted(OVERSAMPLE_FW),
        dotted(OVERSAMPLE_FPGA),
        old.join(", "),
        update.join(", "),
    ))
}

/// The wire format `set` (Auto chooses: sc16, or sc8 oversampling, as libbladeRF has it) and its
/// number, or why the board can't.
fn wire(set: WireFormat, oversample: bool, can: &Can) -> Result<(WireFormat, c_int), String> {
    match (set, oversample) {
        (WireFormat::Auto | WireFormat::Sc16, false) => Ok((WireFormat::Sc16, can.sc16)),
        (WireFormat::Sc16, true) => Err(OVERSAMPLE_NOT_SC16.into()),
        (WireFormat::Sc12, _) => can.sc12.clone().map(|n| (WireFormat::Sc12, n)),
        (WireFormat::Sc8, _) => can.sc8.clone().map(|n| (WireFormat::Sc8, n)),
        (WireFormat::Auto, true) => match (&can.sc8, &can.sc12) {
            (Ok(n), _) => Ok((WireFormat::Sc8, *n)),
            (Err(_), Ok(n)) => Ok((WireFormat::Sc12, *n)),
            (Err(e), Err(_)) => Err(format!("oversampling needs sc8 or sc12 samples: {e}")),
        },
    }
}
/// BLADERF_GAIN_DEFAULT (the board's AGC) and BLADERF_GAIN_MGC (manual).
const GAIN_DEFAULT: c_int = 0;
const GAIN_MGC: c_int = 1;
const META_FLAG_RX_NOW: u32 = 1 << 31;
const META_STATUS_OVERRUN: u32 = 1 << 0;
const ERR_TIMEOUT: c_int = -6;
const ERR_NODEV: c_int = -7;
const ERR_UPDATE_FPGA: c_int = -12;
const ERR_UPDATE_FW: c_int = -13;

struct Api {
    _lib: Library,
    version: unsafe extern "C" fn(*mut Version),
    strerror: unsafe extern "C" fn(c_int) -> *const c_char,
    get_device_list: unsafe extern "C" fn(*mut *mut DevInfo) -> c_int,
    free_device_list: unsafe extern "C" fn(*mut DevInfo),
    open: unsafe extern "C" fn(*mut Dev, *const c_char) -> c_int,
    close: unsafe extern "C" fn(Dev),
    get_board_name: unsafe extern "C" fn(Dev) -> *const c_char,
    get_devinfo: unsafe extern "C" fn(Dev, *mut DevInfo) -> c_int,
    get_sample_rate_range: unsafe extern "C" fn(Dev, c_int, *mut *const Range) -> c_int,
    set_sample_rate: unsafe extern "C" fn(Dev, c_int, c_uint, *mut c_uint) -> c_int,
    set_bandwidth: unsafe extern "C" fn(Dev, c_int, c_uint, *mut c_uint) -> c_int,
    set_frequency: unsafe extern "C" fn(Dev, c_int, u64) -> c_int,
    set_gain_mode: unsafe extern "C" fn(Dev, c_int, c_int) -> c_int,
    set_gain: unsafe extern "C" fn(Dev, c_int, c_int) -> c_int,
    /// To read back what the board runs at (in every libbladeRF 2.x; optional all the same).
    get_gain: Option<unsafe extern "C" fn(Dev, c_int, *mut c_int) -> c_int>,
    get_gain_mode: Option<unsafe extern "C" fn(Dev, c_int, *mut c_int) -> c_int>,
    /// bladeRF 2.0 only (and libbladeRF 2.x).
    set_bias_tee: Option<unsafe extern "C" fn(Dev, c_int, bool) -> c_int>,
    /// libbladeRF 2.5.0 on.
    enable_feature: Option<unsafe extern "C" fn(Dev, c_int, bool) -> c_int>,
    fpga_version: Option<unsafe extern "C" fn(Dev, *mut Version) -> c_int>,
    fw_version: Option<unsafe extern "C" fn(Dev, *mut Version) -> c_int>,
    sync_config: unsafe extern "C" fn(Dev, c_int, c_int, c_uint, c_uint, c_uint, c_uint) -> c_int,
    enable_module: unsafe extern "C" fn(Dev, c_int, bool) -> c_int,
    sync_rx: unsafe extern "C" fn(Dev, *mut c_void, c_uint, *mut Metadata, c_uint) -> c_int,
    /// Its version as it says it ("2.6.0-2025.10").
    describe: String,
    numbers: (u16, u16, u16),
    formats: Formats,
}

// SAFETY: plain C entry points; each device is used from one thread.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

fn api() -> Result<&'static Api, String> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(|| {
        let mut names = super::candidates("libbladeRF.so.2", "libbladeRF.dylib", &["bladeRF.dll", r"C:\Program Files\bladeRF\x64\bladeRF.dll"]);
        if !cfg!(target_os = "macos") && !cfg!(windows) {
            names.push("libbladeRF.so".into());
        }
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let (lib, path) = super::load("TRUNK_PRO_BLADERF", &names, "bladeRF", false, "")?;
        // SAFETY: the signatures are libbladeRF's (libbladeRF.h / bladeRF2.h, 2.x).
        unsafe {
            macro_rules! f {
                ($n:literal) => {
                    *lib.get(concat!($n, "\0").as_bytes()).map_err(|e| format!("{path}: {} missing (libbladeRF 2.x is needed): {e}", $n))?
                };
            }
            let version: unsafe extern "C" fn(*mut Version) = f!("bladerf_version");
            let mut v = Version { major: 0, minor: 0, patch: 0, describe: std::ptr::null() };
            version(&mut v);
            let numbers = (v.major, v.minor, v.patch);
            let describe = Some(cstr(v.describe)).filter(|d| !d.is_empty()).unwrap_or_else(|| dotted(numbers));
            let to_string: Option<unsafe extern "C" fn(c_int) -> *const c_char> = lib.get(b"bladerf_format_to_string\0").ok().map(|s| *s);
            let formats = to_string.and_then(|name| Formats::named(|i| cstr(name(i)))).unwrap_or_else(|| Formats::of_version(numbers));
            if formats.unsure {
                log::warn!("libbladeRF {describe} is a development build that may number its sample formats either way: dropped samples may go uncounted. libbladeRF 2.6.0 (release 2025.10) or 2.5.0 can say");
            }
            Ok(Api {
                version,
                strerror: f!("bladerf_strerror"),
                get_device_list: f!("bladerf_get_device_list"),
                free_device_list: f!("bladerf_free_device_list"),
                open: f!("bladerf_open"),
                close: f!("bladerf_close"),
                get_board_name: f!("bladerf_get_board_name"),
                get_devinfo: f!("bladerf_get_devinfo"),
                get_sample_rate_range: f!("bladerf_get_sample_rate_range"),
                set_sample_rate: f!("bladerf_set_sample_rate"),
                set_bandwidth: f!("bladerf_set_bandwidth"),
                set_frequency: f!("bladerf_set_frequency"),
                set_gain_mode: f!("bladerf_set_gain_mode"),
                set_gain: f!("bladerf_set_gain"),
                get_gain: lib.get(b"bladerf_get_gain\0").ok().map(|s| *s),
                get_gain_mode: lib.get(b"bladerf_get_gain_mode\0").ok().map(|s| *s),
                set_bias_tee: lib.get(b"bladerf_set_bias_tee\0").ok().map(|s| *s),
                enable_feature: lib.get(b"bladerf_enable_feature\0").ok().map(|s| *s),
                fpga_version: lib.get(b"bladerf_fpga_version\0").ok().map(|s| *s),
                fw_version: lib.get(b"bladerf_fw_version\0").ok().map(|s| *s),
                sync_config: f!("bladerf_sync_config"),
                enable_module: f!("bladerf_enable_module"),
                sync_rx: f!("bladerf_sync_rx"),
                describe,
                numbers,
                formats,
                _lib: lib,
            })
        }
    })
    .as_ref()
    .map_err(|e| e.clone())
}

/// The gain as `cfg` says: the board's AGC, or manual at `gain_db`.
///
/// SAFETY (callers): `dev` is open.
unsafe fn set_gain(a: &Api, dev: Dev, cfg: &BladerfConfig) -> Result<(), String> {
    unsafe {
        if cfg.agc {
            check(a, "AGC", (a.set_gain_mode)(dev, RX0, GAIN_DEFAULT))
        } else {
            check(a, "manual gain", (a.set_gain_mode)(dev, RX0, GAIN_MGC))?;
            check(a, "gain", (a.set_gain)(dev, RX0, cfg.gain_db.round() as c_int))
        }
    }
}

/// What the board runs at — its AGC, or a manual gain in whole dB within its
/// range at this frequency — when this libbladeRF can say.
///
/// SAFETY (callers): `dev` is open.
unsafe fn gain_set(a: &Api, dev: Dev) -> Option<Gain> {
    let (gm, gg) = (a.get_gain_mode?, a.get_gain?);
    let (mut mode, mut gain): (c_int, c_int) = (0, 0);
    // SAFETY: the out-pointers are live locals.
    let read = unsafe { gm(dev, RX0, &mut mode) == 0 && gg(dev, RX0, &mut gain) == 0 };
    read.then(|| if mode != GAIN_MGC { Gain::Agc } else { Gain::Db(gain as f32) })
}

fn carr(a: &[c_char]) -> String {
    let bytes: Vec<u8> = a.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Whether libbladeRF could be loaded, and which (for the interface).
pub fn info() -> DriverState {
    match api() {
        Ok(a) => {
            let mut v = Version { major: 0, minor: 0, patch: 0, describe: std::ptr::null() };
            // SAFETY: fills the struct.
            unsafe { (a.version)(&mut v) };
            // SAFETY: libbladeRF's static version string (or null).
            let d = unsafe { cstr(v.describe) };
            DriverState { available: true, detail: format!("libbladeRF {}", if d.is_empty() { format!("{}.{}.{}", v.major, v.minor, v.patch) } else { d }), searched: false }
        }
        Err(e) => DriverState { available: false, detail: format!("libbladeRF {e}"), searched: false },
    }
}

/// What to do when libbladeRF won't open a board whose firmware and FPGA image don't go together
/// (firmware 2.5.0 and FPGA 0.16.0 brought larger USB buffers, each needing the other).
fn update(r: c_int) -> &'static str {
    match r {
        ERR_UPDATE_FW => ": its FPGA image needs newer firmware. Flash Nuand's current firmware (bladeRF_fw_v2.6.0.img) with `bladeRF-cli -f bladeRF_fw_v2.6.0.img`, which works on a board in this state, then power-cycle it",
        ERR_UPDATE_FPGA => ": its firmware needs a newer FPGA image. Install Nuand's current one (0.16.0: hostedxA4.rbf, hostedxA9.rbf, hostedx40.rbf or hostedx115.rbf), or flash it with `bladeRF-cli -L` if the board loads its own, then power-cycle it",
        _ => "",
    }
}

fn check(a: &Api, what: &str, r: c_int) -> Result<(), String> {
    if r == 0 {
        return Ok(());
    }
    Err(format!("bladeRF {what}: {}", unsafe { cstr((a.strerror)(r)) }))
}

/// The bladeRFs plugged in, for a list of radios ([`super::radios`]): by serial, and the rates one
/// runs at once it has opened in this run (a bladeRF 2.0 runs at 0.52–61.44 MSPS, 6.25–122.88
/// oversampling; the original at up to 40).
pub fn found() -> Vec<FoundRadio> {
    let Ok(a) = api() else { return vec![] };
    search(a).unwrap_or_default().into_iter().map(|(serial, product)| found_radio(&serial, &product)).collect()
}

/// The bladeRFs plugged in, in libbladeRF's order: each one's serial and product, with a deadline ([`super::open`]).
fn search(a: &'static Api) -> Result<Vec<(String, String)>, String> {
    super::open("bladeRF search", Deadline::Quick, true, move || {
        let mut list: *mut DevInfo = std::ptr::null_mut();
        // SAFETY: libbladeRF allocates `n` entries, freed below.
        let n = unsafe { (a.get_device_list)(&mut list) };
        if n <= 0 || list.is_null() {
            return Ok(vec![]);
        }
        // SAFETY: n entries.
        let out = unsafe { std::slice::from_raw_parts(list, n as usize) }.iter().map(|d| (carr(&d.serial), carr(&d.product))).collect::<Vec<_>>();
        // SAFETY: the list get_device_list returned.
        unsafe { (a.free_device_list)(list) };
        Ok(out)
    })
}

/// One of [`found`]: its serial and product as libbladeRF lists them, labelled by the start of its serial.
pub fn found_radio(serial: &str, product: &str) -> FoundRadio {
    let product = if product.is_empty() { "bladeRF" } else { product };
    let short = if serial.len() > 12 { &serial[..12] } else { serial };
    FoundRadio { kind: "bladerf".into(), id: serial.into(), label: format!("{product} · SN {short}…"), caps: super::known("bladerf", serial), ..Default::default() }
}

#[derive(Clone, Debug)]
pub struct BladerfConfig {
    /// Serial (all 32 hex digits, or enough of the start to be unique; "" = the first available),
    /// or a libbladeRF device identifier ("libusb:instance=1"), opened as it says.
    pub serial: String,
    /// Which of the bladeRFs plugged in it opens, named by serial ([`super::open_taken`]).
    pub takes: Takes,
    pub center_hz: f64,
    pub rate_hz: f64,
    /// The analog low-pass filter; 0 = as wide as the sample rate.
    pub bandwidth_hz: f64,
    /// Overall RX gain in dB (bladeRF 2.0: about -15..60 depending on frequency); ignored with `agc`.
    pub gain_db: f64,
    /// The board's AGC instead of `gain_db`.
    pub agc: bool,
    /// Power an LNA over the RX coax (bladeRF 2.0 only).
    pub bias_tee: bool,
    /// The AD9361 at twice its rate, to 122.88 MSPS, with sc8 or sc12 samples (bladeRF 2.0 only).
    pub oversample: bool,
    /// Auto chooses ([`wire`]).
    pub wire_format: WireFormat,
    pub ppm: f64,
}

/// A bladeRF, streamed by [`crate::sdr::run_with`]: reopened after errors with a short back-off.
impl crate::sdr::Radio for BladerfConfig {
    const BACKOFF: Backoff = Backoff::fixed(Duration::from_secs(3));
    fn retune_to(&mut self, hz: f64) {
        self.center_hz = hz;
    }
    fn gain_to(&mut self, g: Gain) {
        if let Gain::Db(db) = g {
            self.gain_db = db as f64;
        }
    }
    fn rate_hz(&self) -> f64 {
        self.rate_hz
    }
    fn stream_once(&self, sink: &mut Sink, stop: &Arc<AtomicBool>, ctl: Option<&Control>) -> Result<(), String> {
        stream_once(self, sink, stop, ctl)
    }
}

/// Owns the open device so every exit path disables RX and closes it.
struct Device {
    a: &'static Api,
    dev: Dev,
    enabled: bool,
    ppm: f64,
}

impl Tunable for Device {
    fn tune(&mut self, hz: f64) -> Result<Retuned, String> {
        // SAFETY: an open device.
        check(self.a, "tune", unsafe { (self.a.set_frequency)(self.dev, RX0, ppm_corrected(hz, self.ppm).round() as u64) })?;
        Ok(Retuned { hz, gap: 0 })
    }
    /// A manual gain (AGC on or off waits for the next start).
    fn set_gain(&mut self, g: Gain) -> Result<Regained, String> {
        let Gain::Db(db) = g else { return Ok(Regained::LEFT_ALONE) };
        // SAFETY: an open device.
        let set = unsafe {
            check(self.a, "manual gain", (self.a.set_gain_mode)(self.dev, RX0, GAIN_MGC))?;
            check(self.a, "gain", (self.a.set_gain)(self.dev, RX0, db.round() as c_int))?;
            gain_set(self.a, self.dev)
        };
        // (A libbladeRF that can't say: the whole dB it was given.)
        Ok(Regained { gap: 0, gain: set.or(Some(Gain::Db(db.round()))) })
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: a device opened by this struct.
        unsafe {
            if self.enabled {
                (self.a.enable_module)(self.dev, RX0, false);
            }
            if let (Some(f), true) = (self.a.set_bias_tee, self.enabled) {
                f(self.dev, RX0, false);
            }
            (self.a.close)(self.dev);
        }
    }
}

/// A libbladeRF device identifier a source gives as its serial ("*:serial=…", "libusb:instance=1"):
/// opened as it says, not looked for among those plugged in.
fn identifier(serial: &str) -> Option<&str> {
    let s = serial.trim();
    (s.contains(':') || s.contains('=')).then_some(s)
}

impl BladerfConfig {
    /// How it's named in the log and its errors: "bladeRF (first)", "bladeRF SN f12ce103".
    fn name(&self) -> String {
        match identifier(&self.serial) {
            Some(id) => format!("bladeRF {id}"),
            None => format!("bladeRF {}", self.takes.said()),
        }
    }
}

/// Open the bladeRF libbladeRF's device identifier `id` names, as `name`: its result, and libbladeRF's
/// code when it failed. (Loading its FPGA image can take seconds.)
fn open_id(a: &'static Api, name: &str, id: String) -> Result<Handed<Device>, (c_int, String)> {
    let id = CString::new(id).map_err(|e| (0, e.to_string()))?;
    super::open(name, Deadline::Loads, true, move || {
        let mut dev: Dev = std::ptr::null_mut();
        // SAFETY: libbladeRF fills `dev`; the Device closes it.
        let r = unsafe { (a.open)(&mut dev, id.as_ptr()) };
        Ok(check(a, "open", r).map_err(|e| (r, e + update(r))).map(|()| Handed(Device { a, dev, enabled: false, ppm: 0.0 })))
    })
    .map_err(|e| (0, e))?
}

fn stream_once(cfg: &BladerfConfig, sink: &mut Sink, stop: &AtomicBool, ctl: Option<&Control>) -> Result<(), String> {
    let a = api()?;
    let name = cfg.name();
    let dev = match identifier(&cfg.serial) {
        Some(id) => open_id(a, &name, id.to_string()).map_err(|(_, e)| e)?,
        None => {
            let found = search(a)?;
            let ids: Vec<&str> = found.iter().map(|(serial, _)| serial.as_str()).collect();
            // (libbladeRF has no "busy": a board just listed that it then finds no device to open is
            // one something else has claimed.)
            super::open_taken("bladerf", &name, &cfg.takes, &ids, |place| {
                open_id(a, &name, format!("*:serial={}", ids[place])).map_err(|(r, e)| if r == ERR_NODEV { Refused::Taken(e) } else { Refused::Passed(e) })
            })?
        }
    };
    let mut d = dev.0;
    d.ppm = cfg.ppm;
    // SAFETY: libbladeRF calls on the device opened above.
    unsafe {
        let board = cstr((a.get_board_name)(d.dev));
        let bladerf2 = board == "bladerf2";

        // What it is and the rates it runs at, plain and oversampling, for the list of radios and
        // the refusal. Oversampling is set before the rate: libbladeRF halves the rate it gives the
        // AD9361 then, and reports the oversampling range.
        let mut info: DevInfo = std::mem::zeroed();
        let known = (a.get_devinfo)(d.dev, &mut info) == 0;
        sink.opened(if known { carr(&info.serial) } else { String::new() }, if known && !carr(&info.product).is_empty() { carr(&info.product) } else { board.clone() });
        if known {
            sink.holds("bladerf", &carr(&info.serial));
        }
        let what = if known && !carr(&info.product).is_empty() { carr(&info.product) } else { "bladeRF".to_string() };
        let range = |d: &Device| {
            let mut r: *const Range = std::ptr::null();
            ((a.get_sample_rate_range)(d.dev, RX0, &mut r) == 0 && !r.is_null()).then(|| Rates::Range { min: (*r).min as f64 * (*r).scale as f64, max: (*r).max as f64 * (*r).scale as f64 })
        };
        let rates = range(&d);
        let version_of = |f: Option<unsafe extern "C" fn(Dev, *mut Version) -> c_int>| {
            f.and_then(|f| {
                let mut v = Version { major: 0, minor: 0, patch: 0, describe: std::ptr::null() };
                (f(d.dev, &mut v) == 0).then_some((v.major, v.minor, v.patch))
            })
        };
        let fpga = version_of(a.fpga_version);
        let can_oversample = if !bladerf2 {
            Err(format!("this {what} can't oversample: that takes a bladeRF 2.0 (its AD9361)"))
        } else {
            oversampling(a.numbers, &a.describe, version_of(a.fw_version), fpga).map_err(|e| format!("this {what}: {e}"))
        };
        let feature = a.enable_feature.filter(|_| can_oversample.is_ok());
        let mut oversample_rates = None;
        if let Some(f) = feature {
            if f(d.dev, FEATURE_OVERSAMPLE, true) == 0 {
                oversample_rates = range(&d);
            }
            if !cfg.oversample {
                check(a, "oversampling off", f(d.dev, FEATURE_OVERSAMPLE, false))?;
            }
        }
        if known {
            super::remember("bladerf", &carr(&info.serial), Caps { model: carr(&info.product), rates: rates.clone(), oversample_rates: oversample_rates.clone(), ..Default::default() });
        }
        if cfg.oversample {
            can_oversample?;
            let Some(f) = feature else {
                return Err(format!("libbladeRF {} has no bladerf_enable_feature, so it can't oversample", a.describe));
            };
            if oversample_rates.is_none() {
                check(a, "oversampling", f(d.dev, FEATURE_OVERSAMPLE, true))?;
            }
        }
        let in_use = if cfg.oversample { oversample_rates.as_ref() } else { rates.as_ref() };
        if let Some(r) = in_use.filter(|r| !r.allows(cfg.rate_hz)) {
            let mut e = super::rate_refusal(&what, r, cfg.rate_hz);
            if !cfg.oversample && oversample_rates.as_ref().is_some_and(|o| o.allows(cfg.rate_hz)) {
                e.push_str(", or turn on Oversample");
            }
            return Err(e);
        }

        let (wire, format) = wire(cfg.wire_format, cfg.oversample, &can(&a.formats, &a.describe, bladerf2, fpga)).map_err(|e| format!("this {what}: {e}"))?;

        let want = cfg.rate_hz.round() as c_uint;
        let mut actual: c_uint = 0;
        check(a, "sample rate", (a.set_sample_rate)(d.dev, RX0, want, &mut actual))?;
        if (actual as f64 - cfg.rate_hz).abs() > 1.0 {
            return Err(format!("bladeRF can't run at {:.6} MSPS (it gave {:.6}); choose another sample rate", cfg.rate_hz / 1e6, actual as f64 / 1e6));
        }
        // (Oversampling sets the AD9361's filters itself: libbladeRF warns a bandwidth set then gives unknown results.)
        let mut bw_actual: c_uint = 0;
        if !cfg.oversample {
            let bw = if cfg.bandwidth_hz > 0.0 { cfg.bandwidth_hz } else { cfg.rate_hz };
            check(a, "bandwidth", (a.set_bandwidth)(d.dev, RX0, bw.round() as c_uint, &mut bw_actual))?;
        }
        d.tune(cfg.center_hz)?;
        set_gain(a, d.dev, cfg)?;
        match a.set_bias_tee {
            Some(f) => {
                let r = f(d.dev, RX0, cfg.bias_tee);
                // The original bladeRF has none: only an error when it was asked for.
                if cfg.bias_tee {
                    check(a, "bias-T", r)?;
                }
            }
            None if cfg.bias_tee => return Err("this libbladeRF has no bias-T control (needs 2.x and a bladeRF 2.0)".into()),
            None => {}
        }

        // ~10 ms blocks, a multiple of 1024 samples (4096 packed, as libbladeRF unpacks them);
        // buffers of 8192 samples (a multiple of 1024, as the sync interface wants), 32 of them
        // with 16 in flight. Oversampling, 256 of 65,536 with 32 in flight: ~137 ms at 122.88 MSPS
        // (with 64, sc12 there overran now and then, unpacked on this thread as it is).
        let (buf, buffers, transfers): (c_uint, c_uint, c_uint) = if cfg.oversample { (65536, 256, 32) } else { (8192, 32, 16) };
        let unit = if wire == WireFormat::Sc12 { 4096 } else { 1024 };
        let per = ((cfg.rate_hz / 100.0) as usize).div_ceil(unit).max(1) * unit;
        check(a, "stream setup", (a.sync_config)(d.dev, RX_X1, format, buffers, buf, transfers, 3500))?;
        check(a, "enable RX", (a.enable_module)(d.dev, RX0, true))?;
        d.enabled = true;
        // Again now the receiver runs: enabling it can leave the RFIC's gain as
        // its own (its gain table is reloaded for the band), and then neither the
        // gain nor AGC set beforehand would hold. Then say what the board reports.
        set_gain(a, d.dev, cfg)?;
        sink.gained(gain_set(a, d.dev));
        log::info!(
            "{} ({board}): {:.4} MHz, {:.3} MSPS{}, {}, {}, {}",
            name,
            cfg.center_hz / 1e6,
            actual as f64 / 1e6,
            if cfg.oversample { " oversampling" } else { "" },
            if cfg.oversample { "bandwidth as oversampling sets it".to_string() } else { format!("bandwidth {:.3} MHz", bw_actual as f64 / 1e6) },
            if wire == WireFormat::Sc12 { "sc12 samples (no timestamps: dropped samples aren't counted)".to_string() } else { format!("{} samples", wire.as_str()) },
            if cfg.agc { "AGC".to_string() } else { format!("gain {} dB", cfg.gain_db) }
        );

        let meta = wire != WireFormat::Sc12;
        let mut raw = if wire == WireFormat::Sc8 { vec![0i16; per] } else { Vec::new() };
        let mut next_t: Option<u64> = None;
        // (A bladeRF that has sent no samples for this long has stopped: about three 3.5 s reads.)
        pump(
            sink,
            stop,
            ctl,
            Silence::new(Silence::SLOW),
            &mut d,
            |d, c, sink| c.apply(d, cfg.center_hz, sink),
            |d, sink, silence, applied| {
                // Samples already queued are from before the change: start over.
                if applied == Applied::Tuned {
                    next_t = None;
                }
                let mut md = Metadata { timestamp: 0, flags: META_FLAG_RX_NOW, status: 0, actual_count: 0, reserved: [0; 32] };
                // sc16 and sc12 straight into the block sent ([`Block::I16`]); sc8 into `raw`.
                let mut block = (wire != WireFormat::Sc8).then(|| sink.i16_buffer(per * 2));
                let into = block.as_mut().map_or(raw.as_mut_ptr(), |b| b.vec().as_mut_ptr());
                let r = (a.sync_rx)(d.dev, into as *mut c_void, per as c_uint, &mut md, 3500);
                if r == ERR_TIMEOUT {
                    return silence.check("bladeRF", Instant::now()).map_err(|e| format!("{e} (unplugged?)")).map(|()| true);
                }
                check(a, "receive", r)?;
                let at = Instant::now();
                silence.heard(at);
                let n = if meta && md.status & META_STATUS_OVERRUN != 0 { (md.actual_count as usize).min(per) } else { per };
                // Samples lost (an overrun) show as a jump in the sample counter.
                let mut dropped = 0u64;
                if meta {
                    if let Some(want) = next_t {
                        dropped = md.timestamp.saturating_sub(want);
                    }
                    next_t = Some(md.timestamp + per as u64);
                    if md.status & META_STATUS_OVERRUN != 0 {
                        // The rest of this block is missing: counted with the next one.
                        next_t = Some(md.timestamp + n as u64);
                    }
                }
                if n == 0 {
                    return Ok(true);
                }
                if wire == WireFormat::Sc8 {
                    // SAFETY: the read filled n × 2 bytes of `raw`'s storage.
                    let bytes = std::slice::from_raw_parts(raw.as_ptr() as *const u8, n * 2);
                    return Ok(sink.bytes(Wire::Signed, bytes, dropped, at));
                }
                let Some(mut iq) = block else { return Ok(true) };
                // SAFETY: its capacity is per × 2 values (i16_buffer), and the read filled n × 2 of them.
                iq.vec().set_len(n * 2);
                // (Q11: 12-bit values, sc12 unpacked to them too.)
                Ok(sink.send(crate::sdr::Block::I16 { iq, scale: I16Scale::BITS12 }, dropped, at))
            },
        )?;
        drop(d);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers() {
        assert_eq!(identifier(""), None);
        assert_eq!(identifier(" f12ce103 "), None, "a serial: looked for among those plugged in");
        assert_eq!(identifier("libusb:instance=1"), Some("libusb:instance=1"));
    }

    /// libbladeRF 2.6.0 renumbered its formats under the same soname: each library's own numbers.
    #[test]
    fn format_numbers() {
        let v26 = ["BLADERF_FORMAT_SC16_Q11", "BLADERF_FORMAT_SC16_Q11_PACKED", "BLADERF_FORMAT_SC16_Q11_META", "BLADERF_FORMAT_PACKET_META", "BLADERF_FORMAT_SC8_Q7", "BLADERF_FORMAT_SC8_Q7_META"];
        let named = |names: &[&str]| Formats::named(|i| names.get(i as usize).copied().unwrap_or("Unknown").to_string());
        let new = Formats { sc16_meta: 2, sc12: Some(1), sc8_meta: Some(5), unsure: false };
        assert_eq!(named(&v26), Some(new));
        assert_eq!(Formats::of_version((2, 6, 0)), new, "2.6.0 without its names");
        assert_eq!(named(&["BLADERF_FORMAT_SC16_Q11", "BLADERF_FORMAT_SC16_Q11_META"]), Some(Formats { sc16_meta: 1, sc12: None, sc8_meta: None, unsure: false }));
        assert_eq!(named(&["Unknown"]), None, "names that don't say: by version instead");
        assert_eq!(Formats::of_version((2, 5, 0)), Formats { sc16_meta: 1, sc12: None, sc8_meta: Some(4), unsure: false });
        assert_eq!(Formats::of_version((2, 4, 1)), Formats { sc16_meta: 1, sc12: None, sc8_meta: None, unsure: false });
        assert!(Formats::of_version((2, 5, 1)).unsure);
    }

    /// Every wire format, oversampling or not, on its own: what the board, its FPGA image and
    /// libbladeRF take, and the reason when they don't.
    #[test]
    fn wire_formats() {
        let new = Formats::of_version((2, 6, 0));
        let ok = can(&new, "2.6.0", true, Some((0, 16, 0)));
        assert_eq!(ok, Can { sc16: 2, sc12: Ok(1), sc8: Ok(5) });
        use WireFormat::{Auto, Sc12, Sc16, Sc8};
        for (set, oversample, want) in [(Auto, false, (Sc16, 2)), (Sc16, false, (Sc16, 2)), (Sc12, false, (Sc12, 1)), (Sc8, false, (Sc8, 5)), (Auto, true, (Sc8, 5)), (Sc12, true, (Sc12, 1)), (Sc8, true, (Sc8, 5))] {
            assert_eq!(wire(set, oversample, &ok), Ok(want), "{set:?} oversampling {oversample}");
        }
        assert_eq!(wire(Sc16, true, &ok).unwrap_err(), OVERSAMPLE_NOT_SC16);

        let fpga15 = can(&new, "2.6.0", true, Some((0, 15, 3)));
        assert_eq!(fpga15.sc8, Ok(5));
        assert_eq!(fpga15.sc12.clone().unwrap_err(), "sc12 (packed) samples need the bladeRF's FPGA image 0.16.0 or later; it has 0.15.3: install a newer one (Nuand's hostedxA4 / hostedxA9 image)");
        assert!(can(&new, "2.6.0", true, Some((0, 15, 0))).sc8.unwrap_err().contains("0.15.1 or later; it has 0.15.0"), "8-bit RX timestamps were fixed in 0.15.1");
        assert!(can(&new, "2.6.0", true, None).sc12.unwrap_err().contains("couldn't be read"));
        assert_eq!(wire(Auto, true, &can(&new, "2.6.0", true, Some((0, 15, 0)))).unwrap_err(), "oversampling needs sc8 or sc12 samples: sc8 samples need the bladeRF's FPGA image 0.15.1 or later; it has 0.15.0: install a newer one (Nuand's hostedxA4 / hostedxA9 image)");
        let v25 = can(&Formats::of_version((2, 5, 0)), "2.5.0-2023.02", true, Some((0, 16, 0)));
        assert_eq!(v25.sc12.clone().unwrap_err(), "sc12 (packed) samples need libbladeRF 2.6.0 (release 2025.10) or later; this is 2.5.0-2023.02");
        assert_eq!(wire(Auto, true, &v25), Ok((WireFormat::Sc8, 4)));
        assert_eq!(wire(Auto, false, &v25), Ok((WireFormat::Sc16, 1)));
        assert!(can(&Formats::of_version((2, 5, 1)), "2.5.1-git", true, Some((0, 16, 0))).sc8.unwrap_err().contains("can't say how it numbers"));
        let x40 = can(&new, "2.6.0", false, Some((0, 16, 0)));
        assert!(x40.sc12.unwrap_err().contains("need a bladeRF 2.0") && x40.sc8.unwrap_err().contains("need a bladeRF 2.0"));
        assert_eq!(wire(Auto, false, &can(&new, "2.6.0", false, None)), Ok((WireFormat::Sc16, 2)), "sc16 needs nothing more");
    }

    /// Oversampling takes libbladeRF 2.6.0, firmware 2.5.0 and FPGA 0.16.0; a refusal names what to update.
    #[test]
    fn oversampling_versions() {
        assert_eq!(oversampling((2, 6, 0), "2.6.0-2025.10", Some((2, 6, 0)), Some((0, 16, 0))), Ok(()));
        assert_eq!(oversampling((2, 6, 1), "2.6.1", Some((2, 5, 0)), Some((0, 16, 1))), Ok(()));
        assert_eq!(
            oversampling((2, 6, 0), "2.6.0-2025.10", Some((2, 4, 0)), Some((0, 15, 3))).unwrap_err(),
            "oversampling needs libbladeRF 2.6.0, firmware 2.5.0 and FPGA image 0.16.0 or later (with older ones the board drops samples at its rates); this has firmware 2.4.0, FPGA image 0.15.3: update to firmware 2.6.0, FPGA image 0.16.0 (Nuand's hostedxA4 / hostedxA9), flashing both before power-cycling the board (libbladeRF won't open it with only one of them new)"
        );
        let lib = oversampling((2, 5, 0), "2.5.0-2023.02", Some((2, 6, 0)), Some((0, 16, 0))).unwrap_err();
        assert!(lib.ends_with("this has libbladeRF 2.5.0-2023.02: update to libbladeRF 2.6.0 (release 2025.10)"), "{lib}");
        let unread = oversampling((2, 6, 0), "2.6.0", None, Some((0, 16, 0))).unwrap_err();
        assert!(unread.ends_with("this has firmware an unknown version: update to firmware 2.6.0"), "{unread}");
    }

    #[test]
    fn mismatch_says_what_to_update() {
        assert!(update(ERR_UPDATE_FW).contains("bladeRF-cli -f bladeRF_fw_v2.6.0.img"));
        assert!(update(ERR_UPDATE_FPGA).contains("0.16.0"));
        assert_eq!(update(-1), "");
    }

    #[test]
    fn layouts() {
        // libbladeRF.h 2.x: these sizes are what the C compiler gives.
        assert_eq!(std::mem::size_of::<DevInfo>(), 112);
        assert_eq!(std::mem::size_of::<Metadata>(), 56);
    }
}
