//! USRP through UHD's C API (uhd.h), loaded at run time. Needs UHD installed:
//! `brew install uhd`, `apt install libuhd4.x` (Debian/Ubuntu: `libuhd-dev`
//! or the Ettus PPA), or the Ettus installer on Windows — plus the FPGA
//! images (`uhd_images_downloader`) that UHD needs to open a device.

use trunk_core::dsp::iq16::I16Scale;
use std::ffi::{c_char, c_int, c_void, CString};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use libloading::Library;
use trunk_app::config::WireFormat;

use super::{cstr, ppm_corrected, Deadline, DriverState, Handed};
use crate::backoff::Backoff;
use crate::sdr::{pump, Block, Control, Gain, Regained, Retuned, Silence, Sink, Tunable};

type Handle = *mut c_void;
type Err = c_int;

#[repr(C)]
struct TuneRequest {
    target_freq: f64,
    rf_freq_policy: c_int,
    rf_freq: f64,
    dsp_freq_policy: c_int,
    dsp_freq: f64,
    args: *mut c_char,
}
#[repr(C)]
#[derive(Default)]
struct TuneResult {
    clipped_rf_freq: f64,
    target_rf_freq: f64,
    actual_rf_freq: f64,
    target_dsp_freq: f64,
    actual_dsp_freq: f64,
}
#[repr(C)]
struct StreamArgs {
    cpu_format: *mut c_char,
    otw_format: *mut c_char,
    args: *mut c_char,
    channel_list: *mut usize,
    n_channels: c_int,
}
#[repr(C)]
struct StreamCmd {
    stream_mode: c_int,
    num_samps: usize,
    stream_now: bool,
    time_spec_full_secs: i64,
    time_spec_frac_secs: f64,
}

/// uhd_usrp_rx_info_t: strings UHD allocates (freed by uhd_usrp_rx_info_free).
#[repr(C)]
struct RxInfo {
    mboard_id: *mut c_char,
    mboard_name: *mut c_char,
    mboard_serial: *mut c_char,
    rx_id: *mut c_char,
    rx_subdev_name: *mut c_char,
    rx_subdev_spec: *mut c_char,
    rx_serial: *mut c_char,
    rx_antenna: *mut c_char,
}

const POLICY_AUTO: c_int = 65;
const MODE_START: c_int = 97;
const MODE_STOP: c_int = 111;
const MD_NONE: c_int = 0x0;
const MD_TIMEOUT: c_int = 0x1;
const MD_OVERFLOW: c_int = 0x8;

struct Api {
    _lib: Library,
    get_last_error: unsafe extern "C" fn(*mut c_char, usize) -> Err,
    get_version_string: Option<unsafe extern "C" fn(*mut c_char, usize) -> Err>,
    string_vector_make: unsafe extern "C" fn(*mut Handle) -> Err,
    string_vector_free: unsafe extern "C" fn(*mut Handle) -> Err,
    string_vector_size: unsafe extern "C" fn(Handle, *mut usize) -> Err,
    string_vector_at: unsafe extern "C" fn(Handle, usize, *mut c_char, usize) -> Err,
    usrp_find: unsafe extern "C" fn(*const c_char, *mut Handle) -> Err,
    usrp_make: unsafe extern "C" fn(*mut Handle, *const c_char) -> Err,
    usrp_free: unsafe extern "C" fn(*mut Handle) -> Err,
    set_rx_rate: unsafe extern "C" fn(Handle, f64, usize) -> Err,
    get_rx_rate: unsafe extern "C" fn(Handle, usize, *mut f64) -> Err,
    set_rx_freq: unsafe extern "C" fn(Handle, *mut TuneRequest, usize, *mut TuneResult) -> Err,
    set_rx_gain: unsafe extern "C" fn(Handle, f64, usize, *const c_char) -> Err,
    /// What it's set to: the gain asked for on the device's steps, within its range.
    get_rx_gain: Option<unsafe extern "C" fn(Handle, usize, *const c_char, *mut f64) -> Err>,
    /// Not in every UHD (nor on every device).
    set_rx_agc: Option<unsafe extern "C" fn(Handle, bool, usize) -> Err>,
    set_rx_antenna: unsafe extern "C" fn(Handle, *const c_char, usize) -> Err,
    rx_streamer_make: unsafe extern "C" fn(*mut Handle) -> Err,
    rx_streamer_free: unsafe extern "C" fn(*mut Handle) -> Err,
    get_rx_stream: unsafe extern "C" fn(Handle, *mut StreamArgs, Handle) -> Err,
    rx_streamer_max_num_samps: unsafe extern "C" fn(Handle, *mut usize) -> Err,
    rx_streamer_issue_stream_cmd: unsafe extern "C" fn(Handle, *const StreamCmd) -> Err,
    rx_streamer_recv: unsafe extern "C" fn(Handle, *mut *mut c_void, usize, *mut Handle, f64, bool, *mut usize) -> Err,
    rx_metadata_make: unsafe extern "C" fn(*mut Handle) -> Err,
    rx_metadata_free: unsafe extern "C" fn(*mut Handle) -> Err,
    rx_metadata_error_code: unsafe extern "C" fn(Handle, *mut c_int) -> Err,
    rx_metadata_has_time_spec: unsafe extern "C" fn(Handle, *mut bool) -> Err,
    rx_metadata_time_spec: unsafe extern "C" fn(Handle, *mut i64, *mut f64) -> Err,
    /// Not in every UHD.
    set_master_clock_rate: Option<unsafe extern "C" fn(Handle, f64, usize) -> Err>,
    get_master_clock_rate: Option<unsafe extern "C" fn(Handle, usize, *mut f64) -> Err>,
    get_rx_info: Option<unsafe extern "C" fn(Handle, usize, *mut RxInfo) -> Err>,
    rx_info_free: Option<unsafe extern "C" fn(*mut RxInfo) -> Err>,
}

// SAFETY: the function pointers are plain C entry points; UHD objects are
// used from one thread at a time.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

fn api() -> Result<&'static Api, String> {
    static API: OnceLock<Result<(Api, String), String>> = OnceLock::new();
    API.get_or_init(|| {
        let names = super::candidates("libuhd.so", "libuhd.dylib", &["uhd.dll", r"C:\Program Files\UHD\bin\uhd.dll"]);
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let (lib, path) = super::load("TRUNK_PRO_UHD", &names, "uhd", false, "")?;
        // SAFETY: the signatures are UHD's C API (uhd.h, UHD 3.15 – 4.x).
        unsafe {
            macro_rules! f {
                ($n:literal) => {
                    *lib.get(concat!($n, "\0").as_bytes()).map_err(|e| format!("{path}: {} missing: {e}", $n))?
                };
            }
            let api = Api {
                get_last_error: f!("uhd_get_last_error"),
                get_version_string: lib.get(b"uhd_get_version_string\0").ok().map(|s| *s),
                string_vector_make: f!("uhd_string_vector_make"),
                string_vector_free: f!("uhd_string_vector_free"),
                string_vector_size: f!("uhd_string_vector_size"),
                string_vector_at: f!("uhd_string_vector_at"),
                usrp_find: f!("uhd_usrp_find"),
                usrp_make: f!("uhd_usrp_make"),
                usrp_free: f!("uhd_usrp_free"),
                set_rx_rate: f!("uhd_usrp_set_rx_rate"),
                get_rx_rate: f!("uhd_usrp_get_rx_rate"),
                set_rx_freq: f!("uhd_usrp_set_rx_freq"),
                set_rx_gain: f!("uhd_usrp_set_rx_gain"),
                get_rx_gain: lib.get(b"uhd_usrp_get_rx_gain\0").ok().map(|s| *s),
                set_rx_agc: lib.get(b"uhd_usrp_set_rx_agc\0").ok().map(|s| *s),
                set_rx_antenna: f!("uhd_usrp_set_rx_antenna"),
                rx_streamer_make: f!("uhd_rx_streamer_make"),
                rx_streamer_free: f!("uhd_rx_streamer_free"),
                get_rx_stream: f!("uhd_usrp_get_rx_stream"),
                rx_streamer_max_num_samps: f!("uhd_rx_streamer_max_num_samps"),
                rx_streamer_issue_stream_cmd: f!("uhd_rx_streamer_issue_stream_cmd"),
                rx_streamer_recv: f!("uhd_rx_streamer_recv"),
                rx_metadata_make: f!("uhd_rx_metadata_make"),
                rx_metadata_free: f!("uhd_rx_metadata_free"),
                rx_metadata_error_code: f!("uhd_rx_metadata_error_code"),
                rx_metadata_has_time_spec: f!("uhd_rx_metadata_has_time_spec"),
                rx_metadata_time_spec: f!("uhd_rx_metadata_time_spec"),
                set_master_clock_rate: lib.get(b"uhd_usrp_set_master_clock_rate\0").ok().map(|s| *s),
                get_master_clock_rate: lib.get(b"uhd_usrp_get_master_clock_rate\0").ok().map(|s| *s),
                get_rx_info: lib.get(b"uhd_usrp_get_rx_info\0").ok().map(|s| *s),
                rx_info_free: lib.get(b"uhd_usrp_rx_info_free\0").ok().map(|s| *s),
                _lib: lib,
            };
            Ok((api, path))
        }
    })
    .as_ref()
    .map(|(a, _)| a)
    .map_err(|e| e.clone())
}

/// Whether UHD could be loaded, and which (for the interface).
pub fn info() -> DriverState {
    match api() {
        Ok(a) => {
            let mut buf = [0 as c_char; 128];
            let v = a.get_version_string.map(|f| {
                // SAFETY: buffer and its length.
                unsafe { f(buf.as_mut_ptr(), buf.len()) };
                unsafe { cstr(buf.as_ptr()) }
            });
            DriverState { available: true, detail: format!("UHD {}", v.unwrap_or_else(|| "(version unknown)".into())), searched: false }
        }
        Err(e) => DriverState { available: false, detail: format!("UHD {e}"), searched: false },
    }
}

fn check(a: &Api, what: &str, e: Err) -> Result<(), String> {
    if e == 0 {
        return Ok(());
    }
    let mut buf = [0 as c_char; 512];
    // SAFETY: buffer and its length.
    unsafe { (a.get_last_error)(buf.as_mut_ptr(), buf.len()) };
    let msg = unsafe { cstr(buf.as_ptr()) };
    Err(format!("USRP {what}: {}", if msg.is_empty() { format!("UHD error {e}") } else { msg }))
}

/// USRPs UHD can see, as device-argument strings ("type=b200,serial=…,…").
/// This is a real device search (USB and network broadcast): it can take a
/// few seconds, so it runs only when asked.
pub fn find(args: &str) -> Result<Vec<String>, String> {
    let a = api()?;
    let c = CString::new(args).map_err(|e| e.to_string())?;
    let mut v: Handle = std::ptr::null_mut();
    // SAFETY: C API calls with valid handles and buffers.
    unsafe {
        check(a, "find", (a.string_vector_make)(&mut v))?;
        let r = check(a, "find", (a.usrp_find)(c.as_ptr(), &mut v));
        let mut n = 0usize;
        (a.string_vector_size)(v, &mut n);
        let mut out = Vec::new();
        for i in 0..n {
            let mut buf = [0 as c_char; 512];
            if (a.string_vector_at)(v, i, buf.as_mut_ptr(), buf.len()) == 0 {
                out.push(cstr(buf.as_ptr()));
            }
        }
        (a.string_vector_free)(&mut v);
        r.map(|_| out)
    }
}

#[derive(Clone, Debug)]
pub struct UsrpConfig {
    pub args: String,
    pub center_hz: f64,
    pub rate_hz: f64,
    pub gain_db: f64,
    /// The device's AGC (B200 / B210, E3xx) instead of `gain_db`.
    pub agc: bool,
    pub antenna: String,
    pub ppm: f64,
    /// Samples on the wire; Auto chooses ([`wire_format`]).
    pub wire_format: WireFormat,
}

impl crate::sdr::Radio for UsrpConfig {
    const BACKOFF: Backoff = Backoff::fixed(Duration::from_secs(3));
    fn rate_hz(&self) -> f64 {
        self.rate_hz
    }
    fn retune_to(&mut self, hz: f64) {
        self.center_hz = hz;
    }
    fn gain_to(&mut self, g: Gain) {
        if let Gain::Db(db) = g {
            self.gain_db = db as f64;
        }
    }
    fn stream_once(&self, sink: &mut Sink, stop: &Arc<AtomicBool>, ctl: Option<&Control>) -> Result<(), String> {
        stream_once(self, sink, stop, ctl)
    }
}

/// UHD's default USB buffer (16 frames on a B200: ~4 ms at 8 MSPS) overflows
/// whenever the receive thread waits a few ms for the CPU; 1024 frames hold
/// ~260 ms (256 still lost ~100 ms an hour on a Mac). Kept when `args` sets its own.
const RECV_FRAMES: usize = 1024;

pub(crate) fn device_args(args: &str) -> String {
    if args.split(',').any(|kv| kv.trim().starts_with("num_recv_frames=")) {
        return args.to_string();
    }
    let sep = if args.trim().is_empty() { "" } else { "," };
    format!("{args}{sep}num_recv_frames={RECV_FRAMES}")
}

/// The AD9364's highest master clock (a B2xx's).
const MAX_MASTER_CLOCK_HZ: f64 = 61.44e6;

/// The format on the wire, as set or chosen: sc16, unless a B2xx sits on a
/// USB 2.0 link (`usb2`) above 8 MSPS — sc16 is then most of what the link
/// carries, with no room to catch up after the host stalls — where sc12
/// (the AD9364's ADC is 12-bit: nothing real is lost) takes a quarter less
/// (sdr-uhd's policy).
fn wire_format(set: WireFormat, b2xx: bool, usb2: bool, rate_hz: f64) -> WireFormat {
    match set {
        WireFormat::Auto if b2xx && usb2 && rate_hz > 8e6 => WireFormat::Sc12,
        WireFormat::Auto => WireFormat::Sc16,
        f => f,
    }
}

/// Owns the UHD objects so every exit path frees them.
struct Session {
    a: &'static Api,
    usrp: Handle,
    rx: Handle,
    md: Handle,
    streaming: bool,
    ppm: f64,
}

// SAFETY: UHD's objects are used from one thread at a time ([`super::open`]'s hands it over).
unsafe impl Send for Session {}

impl Session {
    /// The motherboard's id ("B210") and serial, when this UHD says.
    fn board(&self) -> (String, String) {
        let (Some(get), Some(free)) = (self.a.get_rx_info, self.a.rx_info_free) else { return Default::default() };
        // SAFETY: UHD fills the struct with strings it allocated; freed here.
        unsafe {
            let mut info: RxInfo = std::mem::zeroed();
            if get(self.usrp, 0, &mut info) != 0 {
                return Default::default();
            }
            let r = (cstr(info.mboard_id), cstr(info.mboard_serial));
            free(&mut info);
            r
        }
    }
}

impl Tunable for Session {
    fn tune(&mut self, hz: f64) -> Result<Retuned, String> {
        let mut req = TuneRequest {
            target_freq: ppm_corrected(hz, self.ppm),
            rf_freq_policy: POLICY_AUTO,
            rf_freq: 0.0,
            dsp_freq_policy: POLICY_AUTO,
            dsp_freq: 0.0,
            args: std::ptr::null_mut(),
        };
        let mut res = TuneResult::default();
        // SAFETY: an open USRP; the request and result are live locals.
        check(self.a, "tune", unsafe { (self.a.set_rx_freq)(self.usrp, &mut req, 0, &mut res) })?;
        Ok(Retuned { hz, gap: 0 })
    }
    /// A manual gain (AGC on or off waits for the next start).
    fn set_gain(&mut self, g: Gain) -> Result<Regained, String> {
        let Gain::Db(db) = g else { return Ok(Regained::LEFT_ALONE) };
        // SAFETY: an open USRP.
        check(self.a, "set gain", unsafe { (self.a.set_rx_gain)(self.usrp, db as f64, 0, c"".as_ptr()) })?;
        Ok(Regained { gap: 0, gain: self.gain_set() })
    }
}

impl Session {
    /// The manual gain it's set to, when this UHD can say.
    fn gain_set(&self) -> Option<Gain> {
        let get = self.a.get_rx_gain?;
        let mut db = 0.0;
        // SAFETY: an open USRP; the out-pointer is a live local.
        (unsafe { get(self.usrp, 0, c"".as_ptr(), &mut db) } == 0).then_some(Gain::Db(db as f32))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: handles made by this session (or null).
        unsafe {
            if self.streaming {
                let cmd = StreamCmd { stream_mode: MODE_STOP, num_samps: 0, stream_now: true, time_spec_full_secs: 0, time_spec_frac_secs: 0.0 };
                (self.a.rx_streamer_issue_stream_cmd)(self.rx, &cmd);
            }
            if !self.md.is_null() {
                (self.a.rx_metadata_free)(&mut self.md);
            }
            if !self.rx.is_null() {
                (self.a.rx_streamer_free)(&mut self.rx);
            }
            if !self.usrp.is_null() {
                (self.a.usrp_free)(&mut self.usrp);
            }
        }
    }
}

fn stream_once(cfg: &UsrpConfig, sink: &mut Sink, stop: &AtomicBool, ctl: Option<&Control>) -> Result<(), String> {
    let a = api()?;
    let args = CString::new(device_args(&cfg.args)).map_err(|e| e.to_string())?;
    let name = format!("USRP {}", if cfg.args.is_empty() { "(first)" } else { &cfg.args });
    // (Loading an FPGA image over USB, or a search of the network, takes
    // seconds. UHD serializes its own opens: not under the shared lock.)
    let mut s = super::open(&name, Deadline::Slow, false, move || {
        let mut s = Session { a, usrp: std::ptr::null_mut(), rx: std::ptr::null_mut(), md: std::ptr::null_mut(), streaming: false, ppm: 0.0 };
        // SAFETY: UHD makes the USRP; the Session frees it.
        check(a, "open", unsafe { (a.usrp_make)(&mut s.usrp, args.as_ptr()) })?;
        Ok(Handed(s))
    })?
    .0;
    s.ppm = cfg.ppm;
    let (board, serial) = s.board();
    sink.opened(serial.as_str(), board.as_str());
    // (As a search lists it, by the device arguments that open it: its serial's, else as the source gives them.)
    sink.holds("usrp", &if serial.is_empty() { cfg.args.clone() } else { format!("serial={serial}") });
    let b2xx = board.starts_with("B2");
    // SAFETY: UHD C API calls on handles this session owns.
    unsafe {
        check(a, "set rate", (a.set_rx_rate)(s.usrp, cfg.rate_hz, 0))?;
        // Left to itself UHD can run a B2xx's master clock at the rate itself
        // (decimation 1), where the AD9364 puts sidebands ±270–310 kHz around
        // every strong carrier, −18 to −40 dBc (sdr-uhd's measurement): then
        // it's doubled. A clock set in the device arguments is left alone.
        if b2xx
            && !cfg.args.contains("master_clock_rate")
            && let (Some(get), Some(set)) = (a.get_master_clock_rate, a.set_master_clock_rate)
        {
            let mut mcr = 0.0;
            if get(s.usrp, 0, &mut mcr) == 0 && (mcr - cfg.rate_hz).abs() < 1.0 && 2.0 * cfg.rate_hz <= MAX_MASTER_CLOCK_HZ {
                check(a, "master clock", set(s.usrp, 2.0 * cfg.rate_hz, 0))?;
                check(a, "set rate", (a.set_rx_rate)(s.usrp, cfg.rate_hz, 0))?;
            }
        }
        let mut actual = 0.0;
        check(a, "get rate", (a.get_rx_rate)(s.usrp, 0, &mut actual))?;
        if (actual - cfg.rate_hz).abs() > 1.0 {
            return Err(format!("USRP can't run at {:.6} MSPS (it offers {:.6}); set that sample rate", cfg.rate_hz / 1e6, actual / 1e6));
        }
        if !cfg.antenna.is_empty() {
            let ant = CString::new(cfg.antenna.as_str()).map_err(|e| e.to_string())?;
            check(a, "set antenna", (a.set_rx_antenna)(s.usrp, ant.as_ptr(), 0))?;
        }
        if cfg.agc {
            let Some(agc) = a.set_rx_agc else { return Err("this UHD has no AGC: set a gain instead".into()) };
            check(a, "AGC", agc(s.usrp, true, 0))?;
        } else {
            if let Some(agc) = a.set_rx_agc {
                // (Devices without one say so: nothing to turn off.)
                agc(s.usrp, false, 0);
            }
            check(a, "set gain", (a.set_rx_gain)(s.usrp, cfg.gain_db, 0, c"".as_ptr()))?;
        }
        s.tune(cfg.center_hz)?;
        if !cfg.agc {
            sink.gained(s.gain_set());
        }

        // A B2xx on USB 2.0 (a port, a hub, a cable) is the usual cause of overflows at high rates.
        let usb2 = b2xx && super::usb_speed::slowest(super::usb_speed::ETTUS_VID).is_some_and(super::usb_speed::is_usb2_class);
        let otw = wire_format(cfg.wire_format, b2xx, usb2, cfg.rate_hz).as_str();
        log::info!(
            "{} {}{}: {:.3} MSPS, {otw} on the wire{}",
            if board.is_empty() { "USRP" } else { &board },
            if serial.is_empty() { String::new() } else { format!("SN {serial}") },
            if usb2 { " on USB 2.0" } else { "" },
            actual / 1e6,
            if usb2 && cfg.rate_hz > 8e6 && otw == "sc16" { " — USB 2.0 has little room for that: expect overflows (a USB 3 port, or wire format sc12)" } else { "" }
        );
        // 16-bit on the host whatever the wire carries (UHD scales sc12 and sc8 up): sent as such
        // ([`Block::I16`]), not made float here.
        let (cpu, otw, sargs) = (c"sc16".to_owned(), CString::new(otw).map_err(|e| e.to_string())?, c"".to_owned());
        let mut chan = [0usize];
        let mut sa = StreamArgs {
            cpu_format: cpu.as_ptr() as *mut c_char,
            otw_format: otw.as_ptr() as *mut c_char,
            args: sargs.as_ptr() as *mut c_char,
            channel_list: chan.as_mut_ptr(),
            n_channels: 1,
        };
        check(a, "streamer", (a.rx_streamer_make)(&mut s.rx))?;
        check(a, "stream", (a.get_rx_stream)(s.usrp, &mut sa, s.rx))?;
        check(a, "metadata", (a.rx_metadata_make)(&mut s.md))?;
        let mut max = 0usize;
        check(a, "stream", (a.rx_streamer_max_num_samps)(s.rx, &mut max))?;
        // ~10 ms blocks, a whole number of packets.
        let per = max.max(1) * ((cfg.rate_hz / 100.0) as usize / max.max(1)).max(1);
        let cmd = StreamCmd { stream_mode: MODE_START, num_samps: 0, stream_now: true, time_spec_full_secs: 0, time_spec_frac_secs: 0.0 };
        check(a, "start", (a.rx_streamer_issue_stream_cmd)(s.rx, &cmd))?;
        s.streaming = true;

        let mut next_t: Option<f64> = None;
        // (A USRP that has sent no samples for this long has stopped.)
        pump(sink, stop, ctl, Silence::new(Silence::LINK), &mut s, |s, c, sink| c.apply(s, cfg.center_hz, sink), |s, sink, silence, _| {
            let mut buf = sink.i16_buffer(per * 2);
            let mut ptr = buf.vec().as_mut_ptr() as *mut c_void;
            let mut n = 0usize;
            check(a, "receive", (a.rx_streamer_recv)(s.rx, &mut ptr, per, &mut s.md, 1.0, false, &mut n))?;
            let mut code = 0;
            (a.rx_metadata_error_code)(s.md, &mut code);
            // A read without samples, timed out or not, is nothing yet: only a quiet spell of them is an error.
            // (One that came back at once with none, MD_NONE, used to count as samples.)
            match code {
                MD_NONE | MD_OVERFLOW | MD_TIMEOUT if n == 0 => return silence.check("USRP", Instant::now()).map(|()| true),
                MD_NONE | MD_OVERFLOW => silence.heard(Instant::now()),
                c => return Err(format!("USRP: receive error 0x{c:x}")),
            }
            // Samples lost (an overflow, 'O') show as a jump in the packet time.
            let mut dropped = 0u64;
            let mut has = false;
            (a.rx_metadata_has_time_spec)(s.md, &mut has);
            if has {
                let (mut full, mut frac) = (0i64, 0.0f64);
                (a.rx_metadata_time_spec)(s.md, &mut full, &mut frac);
                let t = full as f64 + frac;
                if let Some(want) = next_t {
                    let gap = ((t - want) * cfg.rate_hz).round();
                    if gap > 0.0 {
                        dropped = gap as u64;
                    }
                }
                next_t = Some(t + n as f64 / cfg.rate_hz);
            }
            // SAFETY: its capacity is per × 2 values (i16_buffer), and the read filled n ≤ per samples of two.
            buf.vec().set_len(n.min(per) * 2);
            Ok(sink.send(Block::I16 { iq: buf, scale: I16Scale::BITS16 }, dropped, Instant::now()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{device_args, wire_format, WireFormat};

    #[test]
    fn recv_frames_added_unless_set() {
        assert_eq!(device_args(""), "num_recv_frames=1024");
        assert_eq!(device_args("serial=31A"), "serial=31A,num_recv_frames=1024");
        assert_eq!(device_args("serial=31A, num_recv_frames=64"), "serial=31A, num_recv_frames=64");
    }

    #[test]
    fn wire_format_chosen_for_the_link() {
        assert_eq!(wire_format(WireFormat::Auto, true, true, 10e6), WireFormat::Sc12, "a B2xx on USB 2.0 above 8 MSPS");
        assert_eq!(wire_format(WireFormat::Auto, true, true, 8e6), WireFormat::Sc16);
        assert_eq!(wire_format(WireFormat::Auto, true, false, 20e6), WireFormat::Sc16, "USB 3");
        assert_eq!(wire_format(WireFormat::Auto, false, true, 10e6), WireFormat::Sc16, "not a B2xx");
        assert_eq!(wire_format(WireFormat::Sc8, true, false, 1e6), WireFormat::Sc8, "as set");
    }
}
