//! The app's configuration: which sources (RTL-SDRs, USRPs, Airspys, bladeRFs, SoapySDR devices, radios on the network or capture files), which
//! trunked systems (sites) and/or conventional channels, recording rules and the web server. Stored as JSON in the platform
//! config folder; the browser interface reads and edits it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use trunk_core::dsp::inband::pattern::PatternKind;
use trunk_core::dsp::AnalogTuning;
use trunk_core::loudness::Normalize;
pub use trunk_core::dsp::audio_in::Stereo;
use trunk_core::p25::diversity::BankConfig;
use trunk_core::trunk::{
    check_channels, Access, CallConfig, Protocol, ConvChannel, Talkgroups, ConvConfig, ConvMode, EngineConfig, Identity, SaveRules, SourceConfig,
    SiteConfig, SystemConfig, Talkgroup, UnitTags, UnitTagsMode,
};
pub use trunk_core::trunk::{usable_half_width, SiteId, SourceId, SystemId, DEFAULT_GUARD_HZ};
use crate::protocol::FoundRadio;
use trunk_core::trunk::identity::site_fields;
use trunk_core::trunk::{may_name, IdField, Origin, OriginKind, Tap, TapSet};
use crate::limits;
use crate::place::{advise, coverage, place_sources, receiver, Advice, Choices, Coverage, Group, Placing, Targets, Weighted};
use trunk_core::trunk::Pins;
use trunk_core::identify::same_signal;
use crate::found::Reading;
use trunk_core::metrics::{self, DeviceId};
use trunk_recorder_plugin::Codec;

/// A source: the radio or capture it reads ([`SourceKind`]), where and how fast.
/// Stored flat — `{"type": "rtlsdr", "serial": "…", "centerHz": …}` — the
/// kind's own keys beside these.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    /// Its number, the same across edits (a serial, an address, a move in the list) and runs: what its
    /// series, events, kept tune and a system's `receiveOn` go by ([`Config::assign_system_ids`]). Never reused.
    #[serde(default, skip_serializing_if = "no_source_id")]
    pub id: SourceId,
    #[serde(flatten)]
    pub kind: SourceKind,
    /// Its centre, Hz; 0 = placed automatically over the channels it's for (a stream: none, it has no band).
    #[serde(default)]
    pub center_hz: f64,
    /// Its sample rate, Hz (a stream's: its audio's, [`Source::rate`]).
    #[serde(default)]
    pub rate_hz: f64,
    /// Its frequency error, ppm (a file's: 0).
    #[serde(default)]
    pub ppm: f64,
    /// Correct `ppm` from what's heard (AutoTune).
    #[serde(default)]
    pub auto_tune: bool,
    /// Left unused at each edge of the band, Hz (the anti-alias roll-off).
    #[serde(default = "guard_default")]
    pub guard_hz: f64,
    /// A name for it, shown beside its number ("Whip", "Multicoupler"); empty: none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
}

/// What a [`Source`] reads, and the settings only that kind has.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum SourceKind {
    /// An RTL-SDR dongle: on USB (`serial` "" = the first free one; or
    /// `device_index`, its place among the dongles plugged in, counted from 0,
    /// for one that can't be told apart by its serial), or on
    /// another machine through its `rtl_tcp` server (`address`: `host` or
    /// `host:port`, the port 1234 when left off; nothing to install). `agc`:
    /// the tuner's AGC instead of `gain_db`. `bias_tee`: power for an LNA on
    /// the antenna cable (an RTL-SDR Blog V3 / V4). `buf_len` and `buffers`
    /// are USB's; `rtl_tcp` answers nothing, so what a source on the network
    /// says it is set to is what it asked for.
    #[serde(rename_all = "camelCase")]
    Rtlsdr {
        #[serde(default)]
        serial: String,
        /// Its place in USB's order: unplugging one, a reboot or another hub can move it. A serial
        /// is steadier; this is for dongles with none, or one the same as another's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device_index: Option<u32>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        address: String,
        #[serde(default = "rtl_gain")]
        gain_db: f64,
        #[serde(default)]
        agc: bool,
        #[serde(default)]
        bias_tee: bool,
        /// Bytes per USB transfer (Trunk Recorder's `buflen`): a multiple of 512;
        /// 0 = the driver's 16384 (small ones interleave well with other dongles on one bus).
        #[serde(default)]
        buf_len: u32,
        /// USB transfers kept in flight; 0 = enough for about 2 MiB (the driver's 128 of 16 KiB).
        #[serde(default)]
        buffers: u32,
    },
    /// A USRP through UHD (installed separately; loaded at run time).
    /// `args`: UHD device arguments, "" = the first found ("serial=…",
    /// "type=b200", "addr=192.168.10.2"). `antenna` "" = the device's
    /// default. `agc`: the device's AGC (B200 / B210 / E3xx) instead of `gain_db`.
    #[serde(rename_all = "camelCase")]
    Usrp {
        #[serde(default)]
        args: String,
        #[serde(default = "usrp_gain")]
        gain_db: f64,
        #[serde(default)]
        agc: bool,
        #[serde(default)]
        antenna: String,
        /// Samples on the wire: sc12 for a B2xx only; Auto = sc16, or sc12
        /// for a B2xx on a USB 2.0 link above 8 MSPS.
        #[serde(default, skip_serializing_if = "WireFormat::is_auto")]
        wire_format: WireFormat,
    },
    /// An Airspy R2 / Mini, by the driver built in. `serial` hex, "" = the first.
    #[serde(rename_all = "camelCase")]
    Airspy {
        #[serde(default)]
        serial: String,
        #[serde(flatten)]
        gains: AirspyGains,
        #[serde(default)]
        bias_tee: bool,
        /// 12-bit samples packed on the USB (a quarter less of the bus: an
        /// Airspy at 10 MS/s nearly fills a USB 2.0 bus by itself).
        #[serde(default = "yes")]
        packing: bool,
    },
    /// A HydraSDR RFOne, by the driver built in (the Airspy's: the same USB
    /// protocol). Its tuner and gain stages are an Airspy R2's, so its gain is
    /// an Airspy's. `rf_port`: which input, 0 ANT (the one with the bias-T),
    /// 1 CABLE1, 2 CABLE2.
    #[serde(rename_all = "camelCase")]
    Hydrasdr {
        #[serde(default)]
        serial: String,
        #[serde(flatten)]
        gains: AirspyGains,
        /// On the ANT input only.
        #[serde(default)]
        bias_tee: bool,
        /// 12-bit samples packed on the USB.
        #[serde(default = "yes")]
        packing: bool,
        #[serde(default)]
        rf_port: u8,
    },
    /// A bladeRF (2.0 micro xA4 / xA9, or the original x40 / x115) through
    /// libbladeRF 2.x (installed separately; loaded at run time). `serial`
    /// "" = the first. `bandwidth_hz`: the analog filter, 0 = the sample
    /// rate. `agc`: the board's AGC instead of `gain_db`. `bias_tee`: power
    /// an LNA over the RX coax (bladeRF 2.0 only). `oversample`: the AD9361
    /// at twice its rate, 6.25–122.88 MSPS (bladeRF 2.0 only).
    #[serde(rename_all = "camelCase")]
    Bladerf {
        #[serde(default)]
        serial: String,
        #[serde(default)]
        bandwidth_hz: f64,
        #[serde(default = "bladerf_gain")]
        gain_db: f64,
        #[serde(default)]
        agc: bool,
        #[serde(default)]
        bias_tee: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        oversample: bool,
        /// Samples on the USB: sc12 and sc8 a bladeRF 2.0 only; Auto = sc16,
        /// or with `oversample` the best the board takes.
        #[serde(default, skip_serializing_if = "WireFormat::is_auto")]
        wire_format: WireFormat,
    },
    /// A HackRF One, natively (nothing to install). `serial` "" = the first.
    /// Gain by stage: the IF LNA 0–40 dB (8 dB steps), the baseband VGA 0–62
    /// dB (2 dB steps), the +14 dB RF amp. `bias_tee`: power an LNA over the
    /// antenna port.
    #[serde(rename_all = "camelCase")]
    Hackrf {
        #[serde(default)]
        serial: String,
        #[serde(default = "hackrf_lna")]
        lna_db: u16,
        #[serde(default = "hackrf_vga")]
        vga_db: u16,
        #[serde(default)]
        amp: bool,
        #[serde(default)]
        bias_tee: bool,
    },
    /// A receiver another machine publishes with Airspy's `spyserver` (an
    /// Airspy R2 / Mini / HF+, or an RTL-SDR behind it), over the network
    /// (nothing to install). `address`: `host` or `host:port` (5555 when left
    /// off). `iq_format`: how its I/Q travels, as a capture file's samples are
    /// (`cu8` takes the least of the link). `gain`: the server's own gain step (an index into the receiver's
    /// gain table, not dB; held to what the server has). `digital_gain_db`: what
    /// the server multiplies the stream by before it is quantised for the link
    /// (it is divided out again here); left out, the reference clients' rule:
    /// 3 dB per decimation stage, and an Airspy R2's gain steps below its top.
    /// Its rate is one the server offers: its top rate halved some number of times.
    #[serde(rename_all = "camelCase")]
    Spyserver {
        #[serde(default)]
        address: String,
        #[serde(default)]
        iq_format: SampleFormat,
        #[serde(default = "spyserver_gain")]
        gain: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        digital_gain_db: Option<u8>,
    },
    /// Any SDR with a SoapySDR module (SoapySDR installed separately; loaded
    /// at run time). `args`: device arguments, "" = the first found
    /// ("driver=hackrf", "driver=sdrplay,serial=…"). `agc`: the device's AGC;
    /// else `gain_db` overall (None: left as the device has it), then each
    /// stage in `gains` (HackRF LNA / VGA / AMP, SDRplay IFGR / RFGR, …);
    /// `settings` device settings ("biastee=true"); `antenna` "" = the default.
    #[serde(rename_all = "camelCase")]
    Soapy {
        #[serde(default)]
        args: String,
        #[serde(default = "yes")]
        agc: bool,
        #[serde(default)]
        gain_db: Option<f64>,
        #[serde(default)]
        gains: BTreeMap<String, f64>,
        #[serde(default)]
        antenna: String,
        #[serde(default)]
        settings: String,
    },
    /// A capture on this machine: `format` "cu8" (rtl_sdr), "cs16" or "cf32"
    /// (GNU Radio / UHD complex float); left out, by the file's extension
    /// ([`SampleFormat::of`]).
    #[serde(rename_all = "camelCase")]
    File {
        path: String,
        realtime: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<SampleFormat>,
    },
    /// An internet audio stream: the HTTP or HTTPS address of an MP3 or WAV feed (a scanner
    /// feed, Broadcastify's and the like), someone else's receiver with its audio demodulated
    /// already. It has no band and no gain: its conventional rows are the ones with no
    /// frequency, each recording its left channel, its right or both ([`Channel::stereo`]).
    /// `url` may carry a login (`https://user:password@host/feed`), which is never shown.
    #[serde(rename_all = "camelCase")]
    Stream { url: String },
}

choice! {
    /// How an Airspy's gain is set: libairspy's linearity or sensitivity
    /// tables (one 0..21 step for all three stages), or each stage by hand.
    pub enum AirspyGain {
        #[default]
        Linearity = "linearity",
        Sensitivity = "sensitivity",
        Manual = "manual",
    }
}

/// An Airspy's gain (a HydraSDR's too: the same tuner and tables): a 0..21
/// step of libairspy's linearity or sensitivity table, or (`gain_mode`
/// "manual") its three stages; `agc` hands the LNA and mixer stages to its AGC.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AirspyGains {
    #[serde(default)]
    pub gain_mode: AirspyGain,
    #[serde(default = "airspy_gain")]
    pub gain_step: u8,
    /// Manual: LNA 0..14, mixer 0..15, VGA (IF) 0..15.
    #[serde(default = "airspy_stage")]
    pub lna_step: u8,
    #[serde(default = "airspy_stage")]
    pub mixer_step: u8,
    #[serde(default = "airspy_stage")]
    pub vga_step: u8,
    #[serde(default)]
    pub agc: bool,
}

impl Default for AirspyGains {
    fn default() -> Self {
        AirspyGains { gain_mode: AirspyGain::default(), gain_step: airspy_gain(), lna_step: airspy_stage(), mixer_step: airspy_stage(), vga_step: airspy_stage(), agc: false }
    }
}

/// A HydraSDR RFOne's inputs, by `rf_port`: the bias-T is on the first, ANT.
pub const HYDRASDR_INPUTS: [&str; 3] = ["ANT", "CABLE1", "CABLE2"];

fn guard_default() -> f64 {
    DEFAULT_GUARD_HZ
}
fn rtl_gain() -> f64 {
    RTL_DEFAULT_GAIN_DB
}
fn airspy_gain() -> u8 {
    14
}
fn airspy_stage() -> u8 {
    10
}
fn bladerf_gain() -> f64 {
    30.0
}
/// Samples on a radio's link, a USRP's or bladeRF's `wireFormat`: 16-bit, 12-bit packed, or 8-bit
/// IQ. `Auto` ("", or absent) leaves it to the driver.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WireFormat {
    #[default]
    #[serde(rename = "")]
    Auto,
    Sc16,
    Sc12,
    Sc8,
}

impl WireFormat {
    pub fn is_auto(&self) -> bool {
        *self == WireFormat::Auto
    }

    /// As the config, UHD and the log say it ("sc12"; "auto").
    pub fn as_str(self) -> &'static str {
        match self {
            WireFormat::Auto => "auto",
            WireFormat::Sc16 => "sc16",
            WireFormat::Sc12 => "sc12",
            WireFormat::Sc8 => "sc8",
        }
    }
}

/// Why a bladeRF can't oversample with sc16 samples: the config check's, and the driver's.
pub const OVERSAMPLE_NOT_SC16: &str = "an oversampling bladeRF sends sc12 (packed) or sc8 samples, not sc16: pick one of those, or leave the wire format on Auto";
fn spyserver_gain() -> u32 {
    14
}
fn hackrf_lna() -> u16 {
    16
}
fn hackrf_vga() -> u16 {
    20
}

/// The port `rtl_tcp` listens on unless it is given `-p`.
pub const RTL_TCP_PORT: u16 = 1234;
/// The port `spyserver` listens on out of the box.
pub const SPYSERVER_PORT: u16 = 5555;

/// SoapySDR's `key=value,…` (a source's device arguments, or its device settings), trimmed;
/// a part without `=` or a key is left out.
pub fn soapy_pairs(s: &str) -> Vec<(String, String)> {
    s.split(',').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).filter(|(k, _)| !k.is_empty()).collect()
}

/// Whether SoapySDR device arguments `args` open a radio of `driver` (any case): `driver=…`,
/// or, with `remote`, also `remote:driver=…` (the driver behind SoapyRemote, on another machine).
pub fn soapy_driver_is(args: &str, driver: &str, remote: bool) -> bool {
    soapy_pairs(args).iter().any(|(k, v)| (k.eq_ignore_ascii_case("driver") || remote && k.eq_ignore_ascii_case("remote:driver")) && v.eq_ignore_ascii_case(driver))
}

/// SoapyRemote's server port, when `remote=` leaves it off.
pub const SOAPY_REMOTE_PORT: u16 = 55132;

/// The SoapyRemote server SoapySDR device arguments `args` open a radio on, `host:port` in lower
/// case without a login (`remote=tcp://host:port`; scheme, port and a trailing `/` may be left off),
/// if they name one. The one reading of `remote=`: a source's address ([`Source::network_address`]),
/// a found server's sources and a found radio's label all go by it.
pub fn soapy_remote(args: &str) -> Option<String> {
    let url = soapy_pairs(args).into_iter().find(|(k, _)| k.eq_ignore_ascii_case("remote"))?.1;
    let at = without_login(url.split_once("://").map_or(url.as_str(), |(_, a)| a).trim_end_matches('/'));
    (!at.is_empty()).then(|| endpoint(at, SOAPY_REMOTE_PORT).to_lowercase())
}

/// A network source's `address` as `host:port`: a port left off is `default_port`.
/// An IPv6 address is written in brackets (`[fe80::1]` or `[fe80::1]:5555`), as
/// anywhere else, so that its colons aren't taken for a port's.
pub fn endpoint(address: &str, default_port: u16) -> String {
    let a = address.trim();
    let has_port = match a.rfind(']') {
        Some(close) => a[close + 1..].starts_with(':'),
        None => a.contains(':'),
    };
    if has_port {
        a.to_string()
    } else {
        format!("{a}:{default_port}")
    }
}

/// What is wrong with a network source's `address` (`what`: "rtl_tcp"), or None.
fn address_problem(address: &str, what: &str) -> Option<String> {
    let a = address.trim();
    if a.is_empty() {
        return Some(format!("enter the {what} server's address (host or host:port)."));
    }
    if a.chars().any(char::is_whitespace) || a.contains("://") {
        return Some(format!("the {what} server's address is a host name or IP address, with a port after a colon if it isn't the usual one — not {a:?}."));
    }
    None
}

choice! {
    /// Sample format of a capture file.
    pub enum SampleFormat {
        /// Unsigned 8-bit I/Q (rtl_sdr).
        #[default]
        Cu8 = "cu8",
        /// Signed 16-bit I/Q, little-endian.
        Cs16 = "cs16",
        /// 32-bit float I/Q, little-endian (GNU Radio "complex", UHD fc32).
        Cf32 = "cf32",
    }
}

impl SampleFormat {
    /// As people say it: "8-bit", "16-bit", "32-bit float".
    pub fn describe(self) -> &'static str {
        match self {
            SampleFormat::Cu8 => "8-bit",
            SampleFormat::Cs16 => "16-bit",
            SampleFormat::Cf32 => "32-bit float",
        }
    }
    /// From a file name's extension (.cf32 / .cfile / .fc32 / .complex → cf32, .cs16 / .sc16 → cs16, else
    /// cu8, .raw included).
    pub fn from_path(path: &str) -> Self {
        let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        match ext.as_str() {
            "cf32" | "cfile" | "fc32" | "complex" => SampleFormat::Cf32,
            "cs16" | "sc16" => SampleFormat::Cs16,
            _ => SampleFormat::Cu8,
        }
    }
    /// A capture's format: as given, else by its extension.
    pub fn of(format: Option<SampleFormat>, path: &str) -> Self {
        format.unwrap_or_else(|| SampleFormat::from_path(path))
    }
    pub fn bytes_per_sample(self) -> usize {
        match self {
            SampleFormat::Cu8 => 2,
            SampleFormat::Cs16 => 4,
            SampleFormat::Cf32 => 8,
        }
    }
}

/// A frequency the config lists, and the source it is received on ([`Config::receivers`]).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Receiving {
    /// Its system's short name.
    pub system: String,
    pub hz: f64,
    /// Its source's position; None: none it may be received on reaches it.
    pub source: Option<usize>,
}

/// Whose a frequency is ([`Config::owner_of`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Owner<'a> {
    /// Its system's (trunked or conventional).
    pub short_name: &'a str,
    /// It's one a site listens to all the time ([`Site::followed_hz`]): a control channel, or one watched as one is.
    pub control: bool,
}

/// What each system was heard on, by short name: each frequency and how many
/// calls it carried (out of band too), as the radio registry counts them
/// ([`Config::targets_with`]).
pub type Heard = BTreeMap<String, Vec<Weighted>>;

/// Where a source goes ([`Config::placement`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    /// Its centre, Hz (0: nothing to place it by).
    pub center_hz: f64,
    /// The frequencies the config lists that it is the first to reach.
    pub listed: usize,
}

/// What names the radio a source opens, in its settings (and a found radio: [`FoundRadio::by`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Device {
    /// `serial`.
    #[default]
    Serial,
    /// `args`: device arguments.
    Args,
    /// `address`: a server's.
    Address,
}

impl Device {
    /// The settings' key for it.
    pub fn key(self) -> &'static str {
        match self {
            Device::Serial => "serial",
            Device::Args => "args",
            Device::Address => "address",
        }
    }
}

/// What a kind of source is, beside its settings: one table ([`SourceKind::info`]), which the
/// interface's `web/src/sourceKinds.gen.ts` is written from (the test `the_webs_source_kinds_are_these`
/// keeps it so), and which the rest of the recorder asks (its sample rates, how radios are told apart,
/// whether it has a gain, which port its server listens on).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceInfo {
    /// Its `type` in the config ("rtlsdr").
    pub key: &'static str,
    /// As people write it ("RTL-SDR"): Setup's choice of kind, and what its radios are called.
    pub label: &'static str,
    /// What names its radio ("" = the first found); none: it opens no radio a driver lists (a capture
    /// file, a stream).
    pub device: Option<Device>,
    /// Its radios' ids are hex, in any case: an Airspy's, a HydraSDR's, a bladeRF's, a HackRF's.
    pub hex_id: bool,
    /// A radio may be named by the start of its id (a bladeRF's serial).
    pub id_prefix: bool,
    /// The sample rates offered, the usual first. Any other can be typed when `free_rate`; the rest run
    /// at these.
    pub rates: &'static [u32],
    pub free_rate: bool,
    /// The highest rate it runs at dependably: an RTL-SDR past 2.4 MSPS loses blocks of samples without
    /// saying so once a second dongle streams beside it (measured on Pi, Mac and x86 hosts alike), which
    /// breaks decoding (on USB or behind `rtl_tcp`). Advice never goes past it. None: any it offers.
    pub steady_max: Option<u32>,
    /// The lowest rate advice goes to: one below it is so narrow (an RTL-SDR's 256 kS/s, a channel or
    /// a few) that it's chosen by hand. None: any it offers.
    pub advise_min: Option<u32>,
    /// A radio (a driver's, or a server's), not a capture file or a stream: it has a gain, a crystal
    /// error and a radio to release.
    pub radio: bool,
    /// The port its server listens on unless it's given one: where a source can be a radio on the
    /// network (`address`). An RTL-SDR's is `rtl_tcp`'s.
    pub port: Option<u16>,
    /// It is only ever a radio on the network (a SpyServer).
    pub network: bool,
    /// A driver of its own, built in: nothing to install (desktop app only).
    pub native: bool,
    /// The library it needs, loaded at run time (desktop app only).
    pub library: bool,
    /// The name SoapySDR lists it under, when this source drives it natively.
    pub soapy_driver: Option<&'static str>,
    /// Its AGC switches on or off while recording too (else only with AGC off is the gain live).
    pub live_agc: bool,
    /// It powers an LNA through the antenna cable when `bias_tee` is on.
    pub bias_t: bool,
    /// The range of its gain in dB (`gain_db`), lowest and highest: what Setup's slider spans. An
    /// RTL-SDR's is all it can be ([`Config::problem`]); another's is the usual models', and its driver holds what it's given to
    /// what the radio has. None: it's set some other way (in steps, by stage), or has none.
    pub gain_db: Option<(i16, i16)>,
    /// Its ppm is set in whole numbers (an RTL-SDR's driver takes no fractions).
    pub whole_ppm: bool,
    /// A radio may be named by its place among those of its kind plugged in (an RTL-SDR's
    /// `device_index`): one that can't be told apart by its serial still can be picked.
    pub by_place: bool,
    /// It gives audio, demodulated already (a stream): no band, gain or crystal; its rows have no frequency.
    pub audio: bool,
}

impl SourceInfo {
    /// The starting point of a kind that is a radio a driver lists, with the usual settings.
    const RADIO: SourceInfo = SourceInfo {
        key: "",
        label: "",
        device: Some(Device::Serial),
        hex_id: false,
        id_prefix: false,
        rates: &[],
        free_rate: false,
        steady_max: None,
        advise_min: None,
        radio: true,
        port: None,
        network: false,
        native: false,
        library: false,
        soapy_driver: None,
        live_agc: false,
        bias_t: false,
        gain_db: None,
        whole_ppm: false,
        by_place: false,
        audio: false,
    };

    pub const RTLSDR: SourceInfo = SourceInfo {
        key: "rtlsdr",
        label: "RTL-SDR",
        rates: &[2_400_000, 2_048_000, 2_560_000, 3_200_000, 1_920_000, 1_024_000, 256_000],
        steady_max: Some(2_400_000),
        advise_min: Some(1_024_000),
        port: Some(RTL_TCP_PORT),
        soapy_driver: Some("rtlsdr"),
        live_agc: true,
        bias_t: true,
        // (Most tuners' steps end at 49.6; the nearest is used.)
        gain_db: Some((0, 50)),
        whole_ppm: true,
        by_place: true,
        ..Self::RADIO
    };
    pub const USRP: SourceInfo = SourceInfo {
        key: "usrp",
        label: "USRP",
        device: Some(Device::Args),
        rates: &[2_400_000, 4_000_000, 5_000_000, 6_400_000, 8_000_000, 10_000_000, 12_500_000, 16_000_000, 20_000_000],
        free_rate: true,
        library: true,
        soapy_driver: Some("uhd"),
        // (A B200's and a B210's.)
        gain_db: Some((0, 76)),
        ..Self::RADIO
    };
    pub const AIRSPY: SourceInfo = SourceInfo {
        key: "airspy",
        label: "Airspy",
        hex_id: true,
        // R2: 10 / 2.5; Mini: 6 / 3 (and 10 with newer firmware).
        rates: &[10_000_000, 6_000_000, 3_000_000, 2_500_000],
        native: true,
        soapy_driver: Some("airspy"),
        live_agc: true,
        bias_t: true,
        ..Self::RADIO
    };
    pub const HYDRASDR: SourceInfo = SourceInfo {
        key: "hydrasdr",
        label: "HydraSDR",
        hex_id: true,
        // RFOne: its firmware's rates (the radio lists them).
        rates: &[10_000_000, 5_000_000, 2_500_000],
        native: true,
        soapy_driver: Some("hydrasdr"),
        live_agc: true,
        bias_t: true,
        ..Self::RADIO
    };
    pub const BLADERF: SourceInfo = SourceInfo {
        key: "bladerf",
        label: "bladeRF",
        hex_id: true,
        id_prefix: true,
        // (Up to 61.44 can be typed; past ~40 MSPS needs USB 3 and a fast CPU.)
        rates: &[2_400_000, 4_000_000, 5_000_000, 6_000_000, 8_000_000, 10_000_000, 12_500_000, 16_000_000, 20_000_000, 25_000_000, 30_720_000],
        free_rate: true,
        library: true,
        soapy_driver: Some("bladerf"),
        bias_t: true,
        // (A bladeRF 2.0's, about: it goes by the frequency.)
        gain_db: Some((-15, 60)),
        ..Self::RADIO
    };
    pub const HACKRF: SourceInfo = SourceInfo {
        key: "hackrf",
        label: "HackRF",
        hex_id: true,
        rates: &[8_000_000, 10_000_000, 4_000_000, 2_000_000, 16_000_000, 20_000_000],
        free_rate: true,
        native: true,
        soapy_driver: Some("hackrf"),
        // (It has no AGC: its gain, in stages, is always live.)
        live_agc: true,
        bias_t: true,
        ..Self::RADIO
    };
    pub const SPYSERVER: SourceInfo = SourceInfo {
        key: "spyserver",
        label: "SpyServer",
        device: Some(Device::Address),
        // A SpyServer offers its receiver's top rate halved (an Airspy R2: 10 / 5 / 2.5 / 1.25; a Mini: 6 / 3 / 1.5;
        // an RTL-SDR: 2.4 / 1.2); the server says, when it opens, and refuses what it doesn't offer.
        rates: &[2_500_000, 3_000_000, 2_400_000, 5_000_000, 6_000_000, 10_000_000, 1_250_000, 1_200_000],
        free_rate: true,
        port: Some(SPYSERVER_PORT),
        network: true,
        ..Self::RADIO
    };
    pub const SOAPY: SourceInfo = SourceInfo {
        key: "soapy",
        label: "SoapySDR",
        device: Some(Device::Args),
        rates: &[2_000_000, 2_400_000, 2_500_000, 3_000_000, 6_000_000, 8_000_000, 10_000_000],
        free_rate: true,
        library: true,
        ..Self::RADIO
    };
    pub const FILE: SourceInfo = SourceInfo {
        key: "file",
        label: "Capture file",
        device: None,
        rates: &[2_400_000, 2_048_000, 2_560_000, 3_200_000, 1_920_000, 1_024_000, 8_000_000, 10_000_000],
        radio: false,
        ..Self::RADIO
    };
    pub const STREAM: SourceInfo = SourceInfo {
        key: "stream",
        label: "Internet stream",
        device: None,
        rates: &[8000],
        radio: false,
        audio: true,
        ..Self::RADIO
    };

    /// Every kind, in the order Setup offers them.
    pub const ALL: [&'static SourceInfo; 10] = [&Self::RTLSDR, &Self::USRP, &Self::AIRSPY, &Self::HYDRASDR, &Self::BLADERF, &Self::HACKRF, &Self::SPYSERVER, &Self::SOAPY, &Self::FILE, &Self::STREAM];

    /// The kind whose `type` is `key`, in any case ("RTLSDR" is "rtlsdr").
    pub fn of(key: &str) -> Option<&'static SourceInfo> {
        Self::ALL.into_iter().find(|i| i.key.eq_ignore_ascii_case(key.trim()))
    }

    /// Whether its driver opens the radio [`Takes`] gives among those it found (a kind named by
    /// serial: RTL-SDR, Airspy, HydraSDR, bladeRF, HackRF). One named by device arguments (USRP,
    /// SoapySDR) is picked by its driver's own search.
    fn takes_by_serial(&self) -> bool {
        self.device == Some(Device::Serial)
    }

    /// Whether a source's radios are told apart by what a driver lists (its serial, or device arguments).
    fn listed(&self) -> bool {
        matches!(self.device, Some(Device::Serial | Device::Args))
    }

    /// A radio of this kind a driver found, by its id ("" when it has none), as ids are compared.
    fn found_id(&self, id: &str) -> Option<(Family, String)> {
        self.listed().then(|| ((self.key, false), self.id_form(id)))
    }
    /// An id as this kind's are compared (the web's `idForm` says the same). A hex id is a number:
    /// a leading `0x`, its case and its leading zeros don't tell two apart, so an Airspy's serial as
    /// `airspy_info` prints it (`0x735863DC2F650AE3`) or without its leading zeros names the radio
    /// found as `735863DC2F650AE3`. Any other id is itself.
    pub fn id_form(&self, id: &str) -> String {
        let id = id.trim();
        if !self.hex_id {
            return id.to_string();
        }
        let hex = id.strip_prefix("0x").or_else(|| id.strip_prefix("0X")).unwrap_or(id).to_lowercase();
        match hex.trim_start_matches('0') {
            "" if !hex.is_empty() => "0".to_string(),
            digits => digits.to_string(),
        }
    }
    /// The radio named `id` ("" = the first found) of this kind, as radios are compared ([`Source::radio_id`]).
    fn radio_id(&self, id: &str) -> Option<RadioId> {
        self.found_id(id).map(|(k, id)| (k, if id.is_empty() { Name::First } else { Name::Id(id) }))
    }
}

/// Which radios are the same family: a kind a driver opens, or (the `bool`) the same kind behind a server.
type Family = (&'static str, bool);

/// What a source names its radio by, among its family's.
#[derive(Clone, Debug, PartialEq)]
enum Name {
    /// The first found.
    First,
    /// Its id: a serial, device arguments, a server's address.
    Id(String),
    /// Its place among those of its kind plugged in ([`SourceInfo::by_place`]).
    At(usize),
}

/// A radio, as radios are compared: its family and what names it.
type RadioId = (Family, Name);

impl SourceKind {
    /// What this kind of source is: see [`SourceInfo`].
    pub fn info(&self) -> &'static SourceInfo {
        match self {
            SourceKind::Rtlsdr { .. } => &SourceInfo::RTLSDR,
            SourceKind::Usrp { .. } => &SourceInfo::USRP,
            SourceKind::Airspy { .. } => &SourceInfo::AIRSPY,
            SourceKind::Hydrasdr { .. } => &SourceInfo::HYDRASDR,
            SourceKind::Bladerf { .. } => &SourceInfo::BLADERF,
            SourceKind::Hackrf { .. } => &SourceInfo::HACKRF,
            SourceKind::Spyserver { .. } => &SourceInfo::SPYSERVER,
            SourceKind::Soapy { .. } => &SourceInfo::SOAPY,
            SourceKind::File { .. } => &SourceInfo::FILE,
            SourceKind::Stream { .. } => &SourceInfo::STREAM,
        }
    }
}

impl Source {
    /// How far from its centre a channel may be, Hz.
    pub fn usable_half_width(&self) -> f64 {
        usable_half_width(self.rate_hz, self.guard_hz)
    }
    /// What it's called, at `index` in `sources`: "Source 2", or "Source 2
    /// (Whip)" with a `name` — counted from 1, as Setup shows it. Every
    /// message and the interface (`configSources`) name a source so.
    pub fn title(&self, index: usize) -> String {
        match self.name.trim() {
            "" => format!("Source {}", index + 1),
            name => format!("Source {} ({name})", index + 1),
        }
    }
    /// It as the radio takes it: without what only names it (`name`, which
    /// changes nothing it records). A running radio, a restart and AutoTune's
    /// file go by this; its identity is [`Source::label`], which a name doesn't change.
    pub fn radio(&self) -> Source {
        Source { name: String::new(), ..self.clone() }
    }
    /// Whether tuned to `center` it reaches `hz`.
    pub fn reaches(&self, center: f64, hz: f64) -> bool {
        self.placing().reaches(center, hz)
    }
    /// `ppm` as it can be set on it: an RTL-SDR (on USB or `rtl_tcp`) takes whole ppm, the others hundredths.
    pub fn settable_ppm(&self, ppm: f64) -> f64 {
        if self.kind.info().whole_ppm {
            ppm.round()
        } else {
            (ppm * 100.0).round() / 100.0
        }
    }
    /// It to place: its centre stays when set.
    /// (A stream has no band to place: it stays where it is and reaches no frequency.)
    pub fn placing(&self) -> Placing {
        if self.audio() {
            return Placing { rate_hz: 0.0, guard_hz: 0.0, fixed_hz: Some(0.0), band: None };
        }
        Placing { rate_hz: self.rate_hz, guard_hz: self.guard_hz, fixed_hz: (self.center_hz > 0.0).then_some(self.center_hz), band: None }
    }
    /// It gives audio, demodulated already (a stream), not a radio's IQ ([`SourceConfig::audio`]).
    pub fn audio(&self) -> bool {
        self.kind.info().audio
    }
    /// Its sample rate, Hz: a stream's is its audio's, decoded to the rate every channel's audio is.
    pub fn rate(&self) -> f64 {
        if self.audio() { trunk_core::dsp::fm::AUDIO_RATE } else { self.rate_hz }
    }
    /// The engine's settings for it, tuned to `center_hz`.
    fn engine(&self, center_hz: f64) -> SourceConfig {
        SourceConfig { id: self.id, center_hz, rate_hz: self.rate(), auto_tune: self.auto_tune && !self.audio(), guard_hz: self.guard_hz, audio: self.audio() }
    }
    /// What advice may change about it ([`place::advise`]): a centre typed
    /// in, and the rates it may run at (`found`: what its radio said). A
    /// capture file's are the recording's: neither.
    pub fn choices(&self, found: Option<&crate::rates::Rates>) -> Choices {
        let info = self.kind.info();
        if !info.radio {
            return Choices::default();
        }
        Choices { movable: true, rates: crate::rates::offered(info, found), steady_max: info.steady_max, advise_min: info.advise_min }
    }
    /// Its server, `host:port`, when it's a radio on the network: an RTL-SDR behind `rtl_tcp` (a port
    /// left off is 1234), a SpyServer (5555). The one answer to whether a source is one, and where.
    pub fn server(&self) -> Option<String> {
        let (SourceKind::Rtlsdr { address, .. } | SourceKind::Spyserver { address, .. }) = &self.kind else { return None };
        let port = self.kind.info().port?;
        (!address.trim().is_empty()).then(|| endpoint(address, port))
    }

    /// The radio it opens, as radios are compared: its family (kinds one driver opens alike
    /// share one) and what names it there ("" = the first found). None: a capture file.
    fn radio_id(&self) -> Option<RadioId> {
        let info = self.kind.info();
        // (A radio on the network by its server: one `rtl_tcp` serves one client at a time; a SpyServer's
        // second client can't move its receiver.)
        if let Some(server) = self.server() {
            return Some(((info.key, true), Name::Id(server.to_lowercase())));
        }
        match &self.kind {
            SourceKind::Rtlsdr { device_index: Some(n), .. } => Some(((info.key, false), Name::At(*n as usize))),
            SourceKind::Rtlsdr { serial: id, .. } | SourceKind::Usrp { args: id, .. } | SourceKind::Airspy { serial: id, .. } | SourceKind::Hydrasdr { serial: id, .. } | SourceKind::Bladerf { serial: id, .. } | SourceKind::Soapy { args: id, .. } | SourceKind::Hackrf { serial: id, .. } => {
                info.radio_id(id)
            }
            SourceKind::Spyserver { .. } | SourceKind::File { .. } | SourceKind::Stream { .. } => None,
        }
    }

    /// Whether the two may open the same radio (one program at a time can):
    /// of a kind and naming one device, or either "the first found", or one
    /// by its place and the other by its serial (which is where isn't known
    /// until they're listed). (A bladeRF may be named by the start of its serial.)
    pub fn may_be(&self, other: &Source) -> bool {
        match (self.radio_id(), other.radio_id()) {
            (Some((k, a)), Some((j, b))) if k == j => match (a, b) {
                (Name::Id(a), Name::Id(b)) => names_one(k, &a, &b),
                (Name::At(a), Name::At(b)) => a == b,
                _ => true,
            },
            _ => false,
        }
    }

    /// It as plugins are told it, at `index` in `sources`, with its series' `key` (none until its
    /// radio opens): `hello`'s and `totals`' sources.
    pub fn scope(&self, index: usize, key: String) -> trunk_recorder_plugin::SourceScope {
        trunk_recorder_plugin::SourceScope { key, id: self.id.0, index, title: self.title(index), name: self.label(), driver: self.kind.info().key.to_string(), auto_tune: self.auto_tune }
    }
    /// How its radio is set, without what names it or where it is (a serial, an index, an address,
    /// device arguments and SoapySDR device settings, a file's path, a stream's URL) or its name, as
    /// the config writes it, a field left empty left out: what a capture's metadata and the
    /// diagnostics keep of a source. Every field of every kind is named here, kept or cleared, so
    /// one added doesn't compile until it's decided.
    pub fn radio_settings(&self) -> serde_json::Value {
        let Source { id, kind, center_hz, rate_hz, ppm, auto_tune, guard_hz, name: _ } = self.clone();
        let kind = match kind {
            SourceKind::Rtlsdr { serial: _, device_index: _, address: _, gain_db, agc, bias_tee, buf_len, buffers } => SourceKind::Rtlsdr { serial: String::new(), device_index: None, address: String::new(), gain_db, agc, bias_tee, buf_len, buffers },
            SourceKind::Usrp { args: _, gain_db, agc, antenna, wire_format } => SourceKind::Usrp { args: String::new(), gain_db, agc, antenna, wire_format },
            SourceKind::Airspy { serial: _, gains, bias_tee, packing } => SourceKind::Airspy { serial: String::new(), gains, bias_tee, packing },
            SourceKind::Hydrasdr { serial: _, gains, bias_tee, packing, rf_port } => SourceKind::Hydrasdr { serial: String::new(), gains, bias_tee, packing, rf_port },
            SourceKind::Bladerf { serial: _, bandwidth_hz, gain_db, agc, bias_tee, oversample, wire_format } => SourceKind::Bladerf { serial: String::new(), bandwidth_hz, gain_db, agc, bias_tee, oversample, wire_format },
            SourceKind::Hackrf { serial: _, lna_db, vga_db, amp, bias_tee } => SourceKind::Hackrf { serial: String::new(), lna_db, vga_db, amp, bias_tee },
            SourceKind::Spyserver { address: _, iq_format, gain, digital_gain_db } => SourceKind::Spyserver { address: String::new(), iq_format, gain, digital_gain_db },
            SourceKind::Soapy { args: _, agc, gain_db, gains, antenna, settings: _ } => SourceKind::Soapy { args: String::new(), agc, gain_db, gains, antenna, settings: String::new() },
            SourceKind::File { path: _, realtime, format } => SourceKind::File { path: String::new(), realtime, format },
            SourceKind::Stream { url: _ } => SourceKind::Stream { url: String::new() },
        };
        let mut v = serde_json::to_value(Source { id, kind, center_hz, rate_hz, ppm, auto_tune, guard_hz, name: String::new() }).unwrap_or_default();
        if let Some(o) = v.as_object_mut() {
            o.retain(|_, x| x.as_str() != Some(""));
        }
        v
    }

    /// For the interface: "RTL-SDR SN 200", "USRP serial=…", "file x.cu8".
    pub fn label(&self) -> String {
        let info = self.kind.info();
        if let Some(server) = self.server() {
            return format!("{} {server}", if info.network { info.label } else { "rtl_tcp" });
        }
        let first_or_sn = |serial: &str| format!("{} {}", info.label, if serial.is_empty() { "(first)".into() } else { format!("SN {serial}") });
        match &self.kind {
            SourceKind::Rtlsdr { device_index: Some(n), .. } => format!("{} index {n}", info.label),
            SourceKind::Rtlsdr { serial, .. } | SourceKind::Airspy { serial, .. } | SourceKind::Hydrasdr { serial, .. } | SourceKind::Bladerf { serial, .. } | SourceKind::Hackrf { serial, .. } => first_or_sn(serial),
            SourceKind::Usrp { args, .. } => {
                // Which device, not how it's driven: buffer sizes and the like would rename it.
                let which: Vec<&str> = args.split(',').map(str::trim).filter(|kv| ["serial=", "addr=", "type=", "product=", "name="].iter().any(|k| kv.starts_with(k))).collect();
                format!("{} {}", info.label, if which.is_empty() { "(first)".to_string() } else { which.join(",") })
            }
            SourceKind::Spyserver { .. } => format!("{} (no address)", info.label),
            SourceKind::Soapy { args, .. } => format!("{} {}", info.label, if args.is_empty() { "(first)" } else { args }),
            SourceKind::File { path, .. } => format!("file {}", path.rsplit(['/', '\\']).next().unwrap_or(path)),
            SourceKind::Stream { url } => format!("stream {}", stream_address(url)),
        }
    }

    /// The radio its series and its events go by ([`trunk_core::metrics::source_keys`]), once known: a
    /// radio on the network by its kind and address, without a login (an `rtl_tcp` or SpyServer server,
    /// a SoapyRemote one, a stream's host and path), known from the start; any other by its kind and
    /// the serial it opened (`opened`: None until it opens, "" when it gives none). Some(None): none to
    /// go by (a capture file, a radio that gives no serial). None: not known yet.
    pub fn device(&self, opened: Option<&str>) -> Option<Option<metrics::Device>> {
        let kind = self.kind.info().key.to_string();
        if let Some(address) = self.network_address() {
            return Some(Some(metrics::Device { kind, id: DeviceId::Address(address) }));
        }
        if matches!(self.kind, SourceKind::File { .. }) {
            return Some(None);
        }
        let serial = opened?.trim();
        Some((!serial.is_empty()).then(|| metrics::Device { kind, id: DeviceId::Serial(serial.to_string()) }))
    }

    /// Whether its samples come over the network ([`Source::network_address`], or a SoapyRemote server
    /// it finds itself: `driver=remote` without `remote=`). The one answer to it: what its samples are
    /// judged by on arrival.
    pub fn on_network(&self) -> bool {
        self.network_address().is_some() || matches!(&self.kind, SourceKind::Soapy { args, .. } if soapy_driver_is(args, "remote", false))
    }

    /// Where its samples come from over the network, without a login, when that's known: a radio's
    /// server ([`Source::server`]), a SoapyRemote one ([`soapy_remote`]), a stream's host and path (its series'
    /// key). None: from this computer, or from a SoapyRemote server it finds itself ([`Source::on_network`]).
    pub fn network_address(&self) -> Option<String> {
        let address = match &self.kind {
            _ if let Some(server) = self.server() => server,
            SourceKind::Stream { url } => stream_address(url),
            SourceKind::Soapy { args, .. } => soapy_remote(args)?,
            _ => return None,
        };
        Some(without_login(&address).to_string())
    }
}

/// An address without the login before its host (`user:password@host:port` → `host:port`).
fn without_login(address: &str) -> &str {
    address.trim().rsplit_once('@').map_or(address.trim(), |(_, host)| host)
}

/// Give every source without an id (or with one another has) the next from `next`, which stays above
/// them all, so an id is never given twice ([`Config::assign_system_ids`]). Whether any was given one.
pub fn assign_source_ids(sources: &mut [Source], next: &mut u32) -> bool {
    *next = free_source_id(sources, *next);
    let mut seen = std::collections::HashSet::new();
    let mut any = false;
    for s in sources {
        if s.id.0 == 0 || !seen.insert(s.id.0) {
            s.id = SourceId(*next);
            seen.insert(*next);
            *next += 1;
            any = true;
        }
    }
    any
}

/// The id the next source gets: above every one given, and `next` ([`Config::next_source_id`]).
fn free_source_id(sources: &[Source], next: u32) -> u32 {
    next.max(sources.iter().map(|s| s.id.0).max().unwrap_or(0) + 1)
}

/// The place of the source numbered `id` among `sources` (none: 0, or no such source).
pub fn source_at(sources: &[Source], id: SourceId) -> Option<usize> {
    (id.0 != 0).then(|| sources.iter().position(|s| s.id == id)).flatten()
}

/// A stream's address as it is shown: its host and path, without the scheme, a login or a query
/// (which may hold a password or a key) — `user:pw@feeds.example.com/123?key=…` → `feeds.example.com/123`.
pub fn stream_address(url: &str) -> String {
    let rest = url.trim();
    let rest = rest.split_once("://").map_or(rest, |(_, r)| r);
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let (host, path) = rest.split_once('/').map_or((rest, ""), |(h, p)| (h, p));
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let path = path.trim_end_matches('/');
    if path.is_empty() { host.to_string() } else { format!("{host}/{path}") }
}

/// What's wrong with a stream's address, if anything: an `http://` or `https://` one, with a host.
fn stream_url_problem(url: &str) -> Option<String> {
    let u = url.trim();
    let Some((scheme, rest)) = u.split_once("://") else { return Some("its address starts http:// or https://.".into()) };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return Some(format!("{scheme}:// isn't a stream's: its address starts http:// or https://."));
    }
    if u.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Some("its address has a space in it.".into());
    }
    stream_address(rest).split('/').next().filter(|h| !h.is_empty()).is_none().then(|| "its address has no host.".into())
}

/// Where a system's series go ([`Config::series_keys`]): its own (`sys/<short name>`), each
/// site's by its id ([`trunk_core::trunk::SiteKey::stats_key`]), and (conventional) each channel
/// it records ([`metrics::channel_key`]), in order.
#[derive(Clone, Debug, Serialize)]
pub struct SeriesKeys {
    pub id: SystemId,
    pub key: String,
    pub sites: Vec<(SiteId, String)>,
    pub channels: Vec<String>,
}

/// What a config sets to receive on a source that isn't one, left out of a run (the rest records):
/// each system or conventional channel by its name, with the source id it names; and the sources'
/// titles there are, said once however many were (#216).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Unreceivable {
    pub items: Vec<(String, SourceId)>,
    pub sources: Vec<String>,
}

impl Unreceivable {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// "dcfd is set to receive on source 7, which isn't a source — choose its sources again. The sources:
/// "Source 1"." For several: "a (on source 7), b (on source 8) are set to receive on sources that
/// aren't there — choose their sources again. The sources: …".
impl std::fmt::Display for Unreceivable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.items[..] {
            [] => return Ok(()),
            [(name, gone)] => write!(f, "{name} is set to receive on source {gone}, which isn't a source — choose its sources again.")?,
            items => {
                let each: Vec<String> = items.iter().map(|(name, gone)| format!("{name} (on source {gone})")).collect();
                write!(f, "{} are set to receive on sources that aren't there — choose their sources again.", each.join(", "))?
            }
        }
        let labels: Vec<String> = self.sources.iter().map(|l| format!("\"{l}\"")).collect();
        if labels.is_empty() { write!(f, " There are no sources.") } else { write!(f, " The sources: {}.", labels.join(", ")) }
    }
}

/// A trunked system: its talkgroups, radios, rules and plugin settings, and
/// the sites it is recorded from — each a control channel to follow. A call
/// heard on several of its sites is one call (saved once, from the site that
/// heard it best: see [`Recording::drop_duplicate_calls`]).
///
/// ```json
/// { "shortName": "dcfd", "type": "p25",
///   "sites": [ { "controlChannelsHz": [851012500] },
///              { "name": "dcfd-south", "controlChannelsHz": [852337500], "expect": { "rfss": 1, "site": 2 } } ] }
/// ```
fn no_site_id(v: &SiteId) -> bool {
    v.0 == 0
}

fn no_source_id(v: &SourceId) -> bool {
    v.0 == 0
}

fn no_id(v: &SystemId) -> bool {
    v.0 == 0
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct System {
    /// Its number, the same across renames: what the store keeps its calls,
    /// talkgroups and registry by ([`Config::assign_system_ids`]). Never reused.
    #[serde(skip_serializing_if = "no_id")]
    pub id: SystemId,
    pub short_name: String,
    /// What people call it ("County Public Safety"); the short name is its folder.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The sources its channels may be received on, by [`Source::id`] (wherever they are in
    /// `sources`, whatever they're set to); empty: any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub receive_on: Vec<SourceId>,
    /// Its FCC licenses by frequency: see [`FccLicenses`].
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub fcc: FccLicenses,
    /// Share it with the community directory (trunkrecorder.pro/directory):
    /// what this recorder hears of it, now and then while it's recorded
    /// ([`crate::share`]).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub share: bool,
    /// Its shares say the names its sites were given too ([`System::given_site_name`]): on, unless
    /// switched off. Nothing without `share`.
    #[serde(skip_serializing_if = "Clone::clone")]
    pub share_site_names: bool,
    /// Its shares say its talkgroups' names (alpha tags, descriptions, tags, groups, modes,
    /// priorities) and its own name too, each row with where it came from ([`crate::share`]):
    /// on, unless switched off. Nothing without `share`.
    #[serde(skip_serializing_if = "Clone::clone")]
    pub share_talkgroups: bool,
    /// Names for sites it isn't recorded from (the neighbours its control channels announce):
    /// see [`SiteName`]. A recorded site's name is its own ([`Site::name`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub site_names: Vec<SiteName>,
    /// The directory's record of it, once shared (or added from the directory).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directory: Option<DirectoryLink>,
    /// The RadioReference system its talkgroups are taken from (and its sites' names), with
    /// the user's own premium login; none: not linked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radio_reference: Option<RadioReferenceLink>,
    #[serde(rename = "type")]
    pub kind: SystemKind,
    pub enabled: bool,
    /// Which names its radios go by ([`UnitNames`]; the names are kept beside the config: [`SystemNames`]).
    #[serde(skip_serializing_if = "UnitNames::is_empty")]
    pub unit_names: UnitNames,
    /// Its own recording rules; what's left out is as in [`Config::recording`].
    #[serde(skip_serializing_if = "RecordingOverride::is_empty")]
    pub recording: RecordingOverride,
    /// Which of its talkgroups it records: every one (the default), only some, or all but
    /// some: numbers, ranges (`1000-1099`) and patterns (`2????`), as plugins pick theirs
    /// (the SDK's [`trunk_recorder_plugin::Talkgroups`]). One left out isn't recorded
    /// (`notPicked`) unless it's patched with one that isn't; the talkgroup file's Ignore
    /// rows are ignored whatever this says.
    #[serde(skip_serializing_if = "is_default")]
    pub record_talkgroups: trunk_recorder_plugin::Talkgroups,
    /// SmartNet: voice mode of a talkgroup never heard granted.
    #[serde(skip_serializing_if = "is_default")]
    pub default_mode: SmartnetMode,
    /// NXDN (`type` "nxdn"): a control channel (the default) or IDAS distributed (list every repeater).
    #[serde(skip_serializing_if = "is_default")]
    pub nxdn_type: NxdnType,
    /// The encryption keys it decrypts with (P25): a key source's name, in
    /// [`Config::keys`]. Empty: none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub keys: String,
    /// Plugins' settings for this system, by plugin id, then by copy ([`SystemPlugins`]).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub plugins: SystemPlugins,
    /// How long plugins wait for its calls (all, some talkgroups', some
    /// plugins'): see [`DelayRule`]. These come before the whole recorder's.
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::retired::list")]
    pub plugin_delays: Vec<DelayRule>,
    /// The tone signals it sends (pages, alerts, digit strings, Morse IDs): see [`SignalDef`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub signals: Vec<SignalDef>,
    /// Multi-site: the site (by its name) whose copy of a call is kept for
    /// the talkgroups whose file row names none (Preferred Site, Preferred NAC).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub preferred_site: String,
    /// Where it is recorded from: one site, or several of one system.
    pub sites: Vec<Site>,
    /// Keys this version doesn't know (a newer version's, a hand edit's):
    /// kept, and saved back as they were.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

/// A tone signal a system sends: a page (two tones), an alert, a warble, a
/// digit string, a Morse ID. Its `id` is unique within its system (written
/// `CLMRN:CSP_FIRE` where the system isn't said): calls carrying it list it
/// (the call JSON's `signals`), and plugins hear it named (topic `tone_pattern`).
///
/// ```json
/// { "id": "NORWALK_EMS", "name": "Norwalk EMS page", "pattern": "two_tone", "tonesHz": [788.5, 879.0], "talkgroups": ["20341"] }
/// ```
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SignalDef {
    pub id: String,
    /// What people call it (empty: its id).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The call JSON's `pattern` (one this version doesn't know: `Other`, a
    /// problem, and saved back as written).
    pub pattern: Kept<PatternKind>,
    /// Its tones, Hz, in order (as the call JSON's `tones`; digits: none).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tones_hz: Vec<f64>,
    /// Digits: the string; Morse: the text.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub digits: String,
    /// Digits: KNOX's tones, not DTMF's.
    #[serde(skip_serializing_if = "is_default")]
    pub knox: bool,
    /// How long each tone is, s, as the call JSON's `lengths` (for playing
    /// it back; not matched on).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lengths_s: Vec<f64>,
    /// How much further a heard tone may be than the recorder allows by
    /// itself ([`trunk_core::dsp::inband::tables::tolerance`], which the wasm
    /// `signalNote` says in figures), % of the tone. 0: no further.
    #[serde(skip_serializing_if = "is_default")]
    pub extra_tolerance_pct: f64,
    /// The talkgroups it's sent on: numbers, ranges (`1000-1099`) and
    /// patterns (`507*`), as [`trunk_recorder_plugin::filter::talkgroup_matches`] reads them. Empty: any.
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "trunk_recorder_plugin::filter::patterns")]
    pub talkgroups: Vec<String>,
    /// Keys this version doesn't know (a newer version's, a hand edit's):
    /// kept, and saved back as they were.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

impl SignalDef {
    /// The engine's matcher; none when it isn't one ([`SignalDef::problem`]).
    pub fn engine(&self) -> Option<trunk_core::dsp::inband::signal::Signal> {
        if self.problem().is_some() {
            return None;
        }
        Some(trunk_core::dsp::inband::signal::Signal {
            id: self.id.trim().to_string(),
            pattern: *self.pattern,
            hz: self.tones_hz.iter().map(|&f| f as f32).collect(),
            digits: self.digits.trim().to_string(),
            knox: self.knox,
            extra_pct: self.extra_tolerance_pct as f32,
            talkgroups: self.talkgroups.clone(),
        })
    }

    /// An id made from what people call a signal: letters and digits, upper
    /// case, runs of anything else one `_` ("Norwalk EMS page" → NORWALK_EMS_PAGE).
    pub fn id_from(text: &str) -> String {
        let mut id = String::new();
        for c in text.chars() {
            if c.is_ascii_alphanumeric() {
                id.push(c.to_ascii_uppercase());
            } else if !id.is_empty() && !id.ends_with('_') {
                id.push('_');
            }
        }
        id.trim_end_matches('_').chars().take(40).collect()
    }

    /// What's wrong with it, as Setup and Start say it. (A tone only a tone frame can carry is
    /// taken: [`trunk_core::dsp::inband::signal::tolerance_note`] says so.)
    pub fn problem(&self) -> Option<String> {
        use trunk_core::dsp::inband::{ToneReach, AUDIO_TONE_HZ, FRAME_TONE_HZ};
        let id = self.id.trim();
        let name = if id.is_empty() { "A signal" } else { id };
        if id.is_empty() {
            return Some("A signal needs an id (calls and plugins name it by that).".into());
        }
        if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            return Some(format!("Signal {id}: an id is letters, digits, _ and - (it is written SYSTEM:{id} where the system isn't said)."));
        }
        let kind = *self.pattern;
        if kind == PatternKind::Other {
            let called = self.pattern.unknown().map_or(String::new(), |v| format!(" {}", v.as_str().map_or_else(|| v.to_string(), str::to_string)));
            return Some(format!("Signal {name}: its pattern{called} isn't one this version knows."));
        }
        // (A tone no source can ever match.)
        let never = self.tones_hz.iter().find(|&&f| ToneReach::of(f as f32) == ToneReach::Nowhere);
        match kind {
            PatternKind::Digits | PatternKind::Morse if self.digits.trim().is_empty() => Some(format!("Signal {name}: which {} does it send?", if kind == PatternKind::Morse { "text" } else { "digits" })),
            PatternKind::Digits | PatternKind::Morse => None,
            _ if self.tones_hz.is_empty() => Some(format!("Signal {name}: its tones, Hz.")),
            _ if let Some(f) = never => {
                let ((a0, a1), (f0, f1)) = (AUDIO_TONE_HZ, FRAME_TONE_HZ);
                Some(format!("Signal {name}: {f} Hz is never heard: tones are heard from {a0} to {a1} Hz in the audio, and from {f0} to {f1} Hz in P25 Phase 2 tone frames."))
            }
            PatternKind::TwoTone | PatternKind::HiLow if self.tones_hz.len() != 2 => Some(format!("Signal {name}: a {} has two tones.", if kind == PatternKind::TwoTone { "two-tone page" } else { "hi-low warble" })),
            _ => None,
        }
    }
}

/// A system's signals for the engine.
fn engine_signals(defs: &[SignalDef]) -> Vec<trunk_core::dsp::inband::signal::Signal> {
    defs.iter().filter_map(SignalDef::engine).collect()
}

/// Whether two ids of family `k` name one radio: the same, or (a bladeRF's) one the start of the other.
fn names_one(k: Family, a: &str, b: &str) -> bool {
    a == b || (SourceInfo::of(k.0).is_some_and(|i| i.id_prefix) && !a.is_empty() && !b.is_empty() && (a.starts_with(b) || b.starts_with(a)))
}

/// Whether a source's `name` names the radio of family `k` found at `place` among its family's, with
/// id `a` ("" when it has none). The first found names none in particular: see [`Takes`].
fn names_found(k: Family, name: &Name, place: usize, a: &str) -> bool {
    match name {
        Name::Id(b) => !a.is_empty() && names_one(k, a, b),
        Name::At(p) => *p == place,
        Name::First => false,
    }
}

/// Which of the radios its driver finds a source opens, tried in this order ([`Config::takes`]):
/// those it names (by id: each found with it; by place, an RTL-SDR's [`SourceInfo::by_place`]:
/// that one), or on the first found those no other source names, from the one past those the
/// sources on the first found before it take. Every kind named by serial opens by it (trunk-pro's
/// `radio::open_taken`). So two on First
/// available don't both take the first found, nor one another's, and one another program holds
/// is passed over for the next.
#[derive(Clone, Debug)]
pub struct Takes {
    family: Family,
    name: Name,
    /// The sources of its family on the first found before it.
    rank: usize,
    /// What its family's other sources name.
    taken: Vec<Name>,
}

impl Takes {
    /// A radio a command names, by `serial` ("" none) or `index`: no source's but its own.
    pub fn named(kind: &SourceInfo, serial: &str, index: Option<usize>) -> Takes {
        let family = (kind.key, false);
        let name = match index {
            Some(n) => Name::At(n),
            None => kind.radio_id(serial).map_or(Name::First, |(_, n)| n),
        };
        Takes { family, name, rank: 0, taken: Vec::new() }
    }

    /// The places among its family's found to try, in order; `ids`: theirs ("" when one has none),
    /// in the driver's order.
    pub fn order(&self, ids: &[&str]) -> Vec<usize> {
        let ids: Vec<String> = ids.iter().map(|id| SourceInfo::of(self.family.0).and_then(|k| k.found_id(id)).map_or_else(|| id.trim().to_string(), |(_, id)| id)).collect();
        let places = ids.iter().enumerate();
        match &self.name {
            Name::First => places.filter(|(p, a)| !self.taken.iter().any(|b| names_found(self.family, b, *p, a))).map(|(p, _)| p).skip(self.rank).collect(),
            name => places.filter(|(p, a)| names_found(self.family, name, *p, a)).map(|(p, _)| p).collect(),
        }
    }

    /// Why [`Takes::order`] gave none, of the `found` plugged in.
    pub fn none_left(&self, found: usize) -> String {
        match (&self.name, found) {
            (Name::Id(id), _) => format!("none plugged in has serial {id}"),
            (Name::At(n), _) => format!("no index {n}: {found} plugged in, counted from 0"),
            (Name::First, 0) => "none plugged in".to_string(),
            (Name::First, n) => format!("none left for First available: the {n} plugged in are other sources'"),
        }
    }

    /// How it's named in the log: "(first)", "SN 200", "index 1".
    pub fn said(&self) -> String {
        match &self.name {
            Name::First => "(first)".into(),
            Name::Id(id) => format!("SN {id}"),
            Name::At(n) => format!("index {n}"),
        }
    }
}

/// A source, by its place in the config and its title.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SourceRef {
    pub index: usize,
    pub title: String,
}

/// Why a found radio can't be a source's own.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "why", rename_all = "camelCase")]
pub enum Unpickable {
    /// It has no serial, and another of its kind is plugged in: a source opens it only as "the
    /// first found". `twin`: the first found before it with none too (none: it's the first).
    NoSerial { twin: Option<usize> },
    /// Another plugged in has its serial: a source naming it opens whichever is found first.
    /// `twin`: the first found with it (none: it's the first).
    SameSerial { twin: Option<usize> },
    /// Another source names it.
    Source(SourceRef),
}

/// What each found radio is to one source ([`Config::radio_picks`]).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RadioPick {
    /// Why it can't be this source's, if it can't.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unpickable: Option<Unpickable>,
    /// Another source opens "the first found" of its kind and takes this one ([`Takes`]; a kind
    /// its driver picks, named by device arguments: maybe this one).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first: Option<SourceRef>,
    /// Its kind may be named by place ([`SourceInfo::by_place`]), and it can't be told apart by its
    /// serial (no serial, or the same as another's) or this source names it so: a source names it
    /// by this (`device_index`), its place among its kind's found.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<usize>,
}

/// The found radios as one source may pick them ([`Config::radio_picks`]).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RadioPicks {
    /// One for each found radio, in its order.
    pub radios: Vec<RadioPick>,
    /// When an RTL-SDR can't be told apart: a serial none of them has, to give it with `rtl_eeprom`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_serial: Option<String>,
    /// The found radio this source opens ([`Takes`]), by its place in `found`: none when none is
    /// plugged in, or it's on the first found of a kind its driver picks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own: Option<usize>,
}

/// What's wrong with a system's signals: one's own problem, or an id used twice.
fn signals_problem(system: &str, defs: &[SignalDef]) -> Option<String> {
    if let Some(p) = defs.iter().find_map(SignalDef::problem) {
        return Some(format!("{system}: {p}"));
    }
    let mut seen = BTreeSet::new();
    defs.iter().map(|d| d.id.trim()).find(|id| !seen.insert(*id)).map(|id| format!("{system}: two signals are called {id} (an id is the system's own)."))
}

/// One site of a [`System`]: a control channel to follow, and how.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Site {
    /// Its number, the same across renames and runs, never another site's
    /// (any system's): what plugins know it by ([`Config::assign_system_ids`]).
    #[serde(skip_serializing_if = "no_site_id")]
    pub id: SiteId,
    /// Its name, unique in its system (empty: the system's short name). The
    /// talkgroup file's Preferred Site names it; calls and plugins say it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The directory's ID for this site, once shared (or added from the directory).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub directory_id: String,
    /// Where its name came from, as a talkgroup's row says it (typed, a directory, RadioReference …): who may rename
    /// it ([`System::may_name_site`]), and what a share says of it. None: not known (yours), or no name was given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name_origin: Option<Origin>,
    pub enabled: bool,
    pub control_channels_hz: Vec<f64>,
    pub modulation: Modulation,
    /// Only follow a control channel with this identity (fields left out
    /// match anything) — this site, not its neighbour on a nearby frequency.
    pub expect: SiteIdentity,
    /// Voice channels: what the survey heard, or (DMR, NXDN) frequencies
    /// granted but not watched. For placing sources; nothing listens to them
    /// until a grant does.
    pub voice_channels_hz: Vec<f64>,
    /// SmartNet (`type` "smartnet"): the band plan, as Trunk Recorder names
    /// it — "800_standard", "800_reband", "800_splinter", "900", or
    /// "400_custom" with the four numbers below (Hz; offset is a channel number).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub bandplan: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub bandplan_base_hz: f64,
    #[serde(skip_serializing_if = "is_zero")]
    pub bandplan_spacing_hz: f64,
    #[serde(skip_serializing_if = "is_zero_u16")]
    pub bandplan_offset: u16,
    #[serde(skip_serializing_if = "is_zero")]
    pub bandplan_high_hz: f64,
    /// DMR / NXDN / EDACS / LTR: logical channel number → frequency, Hz (Trunk
    /// Recorder's `lcnTable`). DMR, NXDN and LTR learn channels left out from the
    /// air; EDACS checks the list against the air but needs it.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub lcn_table_hz: BTreeMap<String, f64>,
    /// DMR: voice frequencies to watch besides the control channels (Trunk
    /// Recorder's `channels`; Capacity Plus: every repeater of the site).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dmr_channels_hz: Vec<f64>,
    /// DMR: only this colour code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_code: Option<u8>,
    /// NXDN: the control channel's (Type-D: the repeaters') rate.
    #[serde(skip_serializing_if = "is_default")]
    pub nxdn_rate: NxdnRate,
    /// NXDN: voice frequencies to watch besides the control channels (Type-D:
    /// the repeaters). A grant to a channel number not in `lcnTableHz` is
    /// learned when its call comes up on one of them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub nxdn_channels_hz: Vec<f64>,
    /// NXDN: only this RAN.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ran: Option<u8>,
    /// EDACS: the system scrambles its control channel with ESK 0xA0.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub esk: bool,
    /// EDACS: the site uses Extended Addressing (EA): its control channel's messages are laid out another way.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub extended_addressing: bool,
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}
fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

fn is_zero_u16(v: &u16) -> bool {
    *v == 0
}
fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// A config value of a type that reads names this version doesn't know as
/// one of its own (an SDK enum's `Other`): read as that, and what was written
/// kept when `T` wouldn't write it back the same (a newer version's name), so
/// a save writes it as it was, as the config keeps every key it doesn't know.
/// Every such config field is one of these
/// (`every_unknown_name_is_refused_or_saved_as_written` tries each).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kept<T> {
    pub is: T,
    written: Option<serde_json::Value>,
}

impl<T> Kept<T> {
    /// What was written, when it isn't what `T` writes ("chirp", read as `Other`).
    pub fn unknown(&self) -> Option<&serde_json::Value> {
        self.written.as_ref()
    }
}

impl<T> std::ops::Deref for Kept<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.is
    }
}

impl<T> From<T> for Kept<T> {
    fn from(is: T) -> Self {
        Kept { is, written: None }
    }
}

impl<T: Serialize> Serialize for Kept<T> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match &self.written {
            Some(v) => v.serialize(s),
            None => self.is.serialize(s),
        }
    }
}

impl<'de, T: Serialize + serde::de::DeserializeOwned> Deserialize<'de> for Kept<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        let is: T = serde_json::from_value(v.clone()).map_err(serde::de::Error::custom)?;
        let written = (serde_json::to_value(&is).ok().as_ref() != Some(&v)).then_some(v);
        Ok(Kept { is, written })
    }
}

/// What a site a system announces is called, for the interface alone (nothing records by it, and
/// it's never shared):
///
/// ```json
/// "siteNames": [{ "site": { "wacn": 781824, "sysId": 1111, "rfss": 1, "site": 7 }, "name": "North Tower",
///                 "origin": { "kind": "directory", "name": "trunkrecorder.pro", "at": 1798000000 } },
///               { "site": { "wacn": 781824, "sysId": 1111, "rfss": 1, "site": 8 }, "near": "Huntington, WV" }]
/// ```
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SiteName {
    /// Its address, in the fields its kind's sites state (P25: `wacn`, `sysId`, `rfss`, `site`);
    /// a network field left out is the system's own.
    pub site: SiteIdentity,
    /// Its name; empty: only where it is ([`SiteName::near`]) is known.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The city or county of its licensed tower, as the directory places it (empty: not known). Not a name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub near: String,
    /// Where its name came from ([`Site::name_origin`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
}

/// A system's record in the community directory: its ID there. (What
/// changes as it's shared, the version and when, is kept beside the config,
/// not in it: [`crate::share::Ledger::unsaved`].)
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct DirectoryLink {
    pub id: String,
}

/// A system's RadioReference system (its `sid`, the number in its page's address), and
/// whether its talkgroups are taken again each day.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RadioReferenceLink {
    pub sid: u32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub keep_updated: bool,
}

/// A conventional system's RadioReference subcategories (each `scid`, the number in its page's
/// address), and whether their channels are taken again each day.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RadioReferenceChannels {
    pub subcats: Vec<u32>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub keep_updated: bool,
}

/// A system's FCC licenses, by frequency (Hz on the 6.25 kHz raster, as a
/// string: [`fcc_key`]): who is licensed on each of its control, voice and
/// conventional channels. Optional, for reference; plugins are told them.
/// A system's ID is its control channel's ([`fcc_primary`]).
///
/// ```json
/// "fcc": { "857987500": { "callSign": "WPXT459", "name": "DISTRICT OF COLUMBIA", "from": "lookup" },
///          "859087500": { "callSign": "KNJA391", "from": "air" } }
/// ```
pub type FccLicenses = BTreeMap<String, FccLicense>;

/// Who is licensed on a frequency.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct FccLicense {
    /// The license's call sign ("WPXT459").
    pub call_sign: String,
    /// Who holds it, as the FCC has it ("DISTRICT OF COLUMBIA"); empty: not looked up.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "is_default")]
    pub from: FccFrom,
}

impl From<FccLicense> for trunk_recorder_plugin::FccLicense {
    /// What plugins are told of it: who, not where we learned it.
    fn from(l: FccLicense) -> Self {
        Self { call_sign: l.call_sign, name: l.name }
    }
}

/// The frequency a license is looked up and kept by: Hz on the 6.25 kHz raster, on any band. A key, not the channel a
/// signal is on ([`crate::found::channel_hz`]).
pub fn fcc_hz(freq_hz: f64) -> f64 {
    (freq_hz / 6250.0).round() * 6250.0
}

/// A frequency's key in [`FccLicenses`] ([`fcc_hz`]).
pub fn fcc_key(freq_hz: f64) -> String {
    (fcc_hz(freq_hz) as u64).to_string()
}

/// The license that names a system: its control channels' (in order), else
/// the call sign on the most of its frequencies (a tie: the first in order).
pub fn fcc_primary<'a>(fcc: &'a FccLicenses, control_channels_hz: &[f64]) -> Option<&'a FccLicense> {
    let own = control_channels_hz.iter().find_map(|&f| fcc.get(&fcc_key(f)).filter(|l| !l.call_sign.is_empty()));
    own.or_else(|| {
        let mut n: BTreeMap<&str, (usize, &FccLicense)> = BTreeMap::new();
        for l in fcc.values().filter(|l| !l.call_sign.is_empty()) {
            n.entry(&l.call_sign).or_insert((0, l)).0 += 1;
        }
        n.values().rev().max_by_key(|(k, _)| *k).map(|(_, l)| *l)
    })
}

/// An FCC call sign as one can be: 3 to 8 letters and digits, with both.
pub fn plausible_call_sign(s: &str) -> bool {
    (3..=8).contains(&s.len())
        && s.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        && s.bytes().any(|c| c.is_ascii_digit())
        && s.bytes().any(|c| c.is_ascii_uppercase())
}

// The config's closed choices ([`choice!`](crate::choice)): a value not
// listed is an error when the file is read, as a wrong type is.

choice! {
    /// Where an [`FccLicense`] came from: the user (never replaced), heard
    /// on the air (a Motorola base station ID), or a license lookup.
    pub enum FccFrom {
        #[default]
        User = "user",
        Air = "air",
        Lookup = "lookup",
    }
}

choice! {
    /// A trunked system's protocol (`type`).
    pub enum SystemKind {
        #[default]
        P25 = "p25",
        Smartnet = "smartnet",
        Dmr = "dmr",
        Nxdn = "nxdn",
        /// EDACS Standard, Networked or Extended Addressing (analog and ProVoice voice).
        Edacs = "edacs",
        /// LTR Standard, LTR-Net or Passport (analog voice; every repeater listed).
        Ltr = "ltr",
        /// TETRA trunked mode (recorded with its speech codec's tables set up, else followed).
        Tetra = "tetra",
    }
}

impl From<SystemKind> for trunk_recorder_plugin::SystemKind {
    /// The kind plugins and call JSON name it (the config's are the trunked ones).
    fn from(k: SystemKind) -> Self {
        match k {
            SystemKind::P25 => Self::P25,
            SystemKind::Smartnet => Self::Smartnet,
            SystemKind::Dmr => Self::Dmr,
            SystemKind::Nxdn => Self::Nxdn,
            SystemKind::Edacs => Self::Edacs,
            SystemKind::Ltr => Self::Ltr,
            SystemKind::Tetra => Self::Tetra,
        }
    }
}

/// What a kind of system is, beside its name: one table, which the
/// interface's `web/src/systemKinds.gen.ts` is written from (the test
/// `the_webs_system_kinds_are_these` keeps it so).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KindInfo {
    /// As people write it ("SmartNet").
    pub label: &'static str,
    /// As Setup offers it, with what else it covers ("SmartNet / SmartZone").
    pub choice: &'static str,
    /// Its sites are watched whole, every frequency at once (DMR, NXDN,
    /// EDACS, LTR), not followed by one control channel.
    pub watched: bool,
    /// What its sites state about themselves ([`trunk_core::trunk::identity::site_fields`]): what the dashboard
    /// shows of a site, and (but its own fields, [`IdField::own_field`]) what Setup offers as its site lock
    /// ([`KindInfo::site_lock`]).
    pub site_fields: &'static [IdField],
    /// The codecs its digital voice comes in (none: its voice is analog).
    pub codecs: &'static [Codec],
    /// Its sites can be shared with the directory ([`crate::share`]).
    pub shareable: bool,
    /// A survey looking for it listens to each frequency this long when not asked otherwise, s: long enough for
    /// a control channel to say who it is; a DMR site without one (Capacity Plus) may only key up for a call.
    pub listen_s: f64,
}

impl SystemKind {
    pub fn info(self) -> KindInfo {
        let fields = site_fields(self.into());
        match self {
            SystemKind::P25 => KindInfo { label: "P25", choice: "P25", watched: false, site_fields: fields, codecs: &[Codec::Imbe, Codec::Ambe], shareable: true, listen_s: 5.0 },
            SystemKind::Smartnet => KindInfo { label: "SmartNet", choice: "SmartNet / SmartZone", watched: false, site_fields: fields, codecs: &[Codec::Imbe], shareable: true, listen_s: 5.0 },
            SystemKind::Dmr => KindInfo { label: "DMR", choice: "DMR (trunked)", watched: true, site_fields: fields, codecs: &[Codec::Ambe], shareable: true, listen_s: 60.0 },
            SystemKind::Nxdn => KindInfo { label: "NXDN", choice: "NXDN (trunked)", watched: true, site_fields: fields, codecs: &[Codec::Ambe], shareable: true, listen_s: 5.0 },
            SystemKind::Edacs => KindInfo { label: "EDACS", choice: "EDACS (analog / ProVoice)", watched: true, site_fields: fields, codecs: &[Codec::Imbe], shareable: false, listen_s: 5.0 },
            SystemKind::Ltr => KindInfo { label: "LTR", choice: "LTR / LTR-Net / Passport", watched: true, site_fields: fields, codecs: &[], shareable: false, listen_s: 5.0 },
            // (Its site is the cell's location area. Not shared with the directory yet.)
            SystemKind::Tetra => KindInfo { label: "TETRA", choice: "TETRA", watched: false, site_fields: fields, codecs: &[Codec::Acelp], shareable: false, listen_s: 5.0 },
        }
    }
}

impl KindInfo {
    /// The fields a site lock may name: what its sites state, but those a site has a field of its own for
    /// (DMR's colour code, NXDN's RAN). A lock field a site never states (a DMR Capacity Plus site's network,
    /// an LTR Standard one's site) is ignored, so it can't hold a system off for ever.
    pub fn site_lock(self) -> impl Iterator<Item = IdField> {
        self.site_fields.iter().copied().filter(|f| !f.own_field())
    }
}

choice! {
    /// SmartNet: the voice of a talkgroup never heard granted.
    pub enum SmartnetMode {
        /// P25.
        #[default]
        Digital = "digital",
        Analog = "analog",
    }
}

choice! {
    /// NXDN: a site with a control channel, or IDAS distributed (every repeater listed).
    pub enum NxdnType {
        #[default]
        TypeC = "typeC",
        TypeD = "typeD",
    }
}

choice! {
    /// A site's receivers: detect which decodes, or one of them only.
    pub enum Modulation {
        #[default]
        Auto = "auto",
        /// C4FM.
        Fsk4 = "fsk4",
        /// CQPSK (simulcast).
        Qpsk = "qpsk",
    }
}

choice! {
    /// NXDN: a control channel's (Type-D: the repeaters') rate.
    pub enum NxdnRate {
        #[default]
        Nxdn48 = "nxdn48" | "48" | "4800",
        Nxdn96 = "nxdn96" | "96" | "9600",
    }
}

impl NxdnRate {
    pub fn engine(self) -> trunk_core::nxdn::Rate {
        match self {
            NxdnRate::Nxdn48 => trunk_core::nxdn::Rate::N48,
            NxdnRate::Nxdn96 => trunk_core::nxdn::Rate::N96,
        }
    }
}

choice! {
    /// What can play decoded voice: P25, DMR, NXDN and ProVoice.
    pub enum Vocoder {
        /// The standard's synthesis (Trunk Recorder's softVocoder false).
        Standard = "standard",
        /// Shaped like the radios' own decoder.
        #[default]
        Radio = "radio",
        /// Trunk Recorder's float synthesis.
        Enhanced = "enhanced",
        Mbelib = "mbelib",
    }
}

impl Vocoder {
    pub fn engine(self) -> trunk_core::mbe::Profile {
        match self {
            Vocoder::Standard => trunk_core::mbe::Profile::Standard,
            Vocoder::Radio => trunk_core::mbe::Profile::Radio,
            Vocoder::Enhanced => trunk_core::mbe::Profile::Enhanced,
            Vocoder::Mbelib => trunk_core::mbe::Profile::Mbelib,
        }
    }
}

choice! {
    /// What is brought to one loudness by itself ([`trunk_core::loudness`]).
    pub enum NormalizeBy {
        /// A call: its talkers keep their levels against each other.
        #[default]
        Call = "call",
        /// Each transmission, and each page or other pattern of tones.
        Transmission = "transmission",
    }
}

choice! {
    /// What encodes M4A: the first found, one of them, or none.
    pub enum M4aEncoder {
        #[default]
        Auto = "auto",
        Ffmpeg = "ffmpeg",
        Afconvert = "afconvert",
        Fdkaac = "fdkaac",
        None = "none",
    }
}

choice! {
    /// Which names a radio gets (Trunk Recorder's unitTagsMode).
    pub enum UnitNamesMode {
        /// These names first, then the talker aliases heard.
        #[default]
        User = "user",
        /// The aliases heard first.
        Ota = "ota",
        UserOnly = "user_only",
        None = "none",
    }
}

impl UnitNamesMode {
    fn engine(self) -> UnitTagsMode {
        match self {
            UnitNamesMode::User => UnitTagsMode::UserFirst,
            UnitNamesMode::Ota => UnitTagsMode::OtaFirst,
            UnitNamesMode::UserOnly => UnitTagsMode::UserOnly,
            UnitNamesMode::None => UnitTagsMode::None,
        }
    }
}

choice! {
    /// ANSI colour in the log (Trunk Recorder's logColor).
    pub enum LogColor {
        /// The console's when it is a terminal and NO_COLOR isn't set.
        #[default]
        Auto = "",
        Console = "console",
        Logfile = "logfile",
        All = "all",
        None = "none",
    }
}

impl System {
    pub fn is_smartnet(&self) -> bool {
        self.kind == SystemKind::Smartnet
    }
    pub fn is_dmr(&self) -> bool {
        self.kind == SystemKind::Dmr
    }
    pub fn is_nxdn(&self) -> bool {
        self.kind == SystemKind::Nxdn
    }
    pub fn is_edacs(&self) -> bool {
        self.kind == SystemKind::Edacs
    }
    pub fn is_ltr(&self) -> bool {
        self.kind == SystemKind::Ltr
    }

    pub fn is_tetra(&self) -> bool {
        self.kind == SystemKind::Tetra
    }

    /// Recording it: enabled, with a site that is.
    pub fn active(&self) -> bool {
        self.enabled && self.sites.iter().any(Site::active)
    }

    /// The sites being recorded, in order.
    pub fn active_sites(&self) -> impl Iterator<Item = &Site> {
        self.sites.iter().filter(|s| self.enabled && s.active())
    }

    /// Site `site`'s name: its own, else the system's short name.
    pub fn site_name<'a>(&'a self, site: &'a Site) -> &'a str {
        if site.name.trim().is_empty() { &self.short_name } else { site.name.trim() }
    }

    /// The name someone gave `site`: not the system's short name, nor one made from it for a site
    /// added without one (`dcfd-1-3`, `dcfd-2`: the interface's newSiteName).
    pub fn given_site_name<'a>(&self, site: &'a Site) -> Option<&'a str> {
        let name = site.name.trim();
        let made = name.strip_prefix(self.short_name.as_str()).is_some_and(|rest| rest.is_empty() || (rest.starts_with('-') && rest.bytes().all(|b| b == b'-' || b.is_ascii_digit())));
        (!name.is_empty() && !made).then_some(name)
    }

    /// Whether a source of this kind may name `site` ([`may_name`]): it has no name given, or that source's own.
    pub fn may_name_site(&self, site: &Site, from: OriginKind) -> bool {
        may_name(self.given_site_name(site).is_some(), site.name_origin.as_ref(), from)
    }

    /// A system of one site, for code (and tests) that has only those fields.
    pub fn one_site(short_name: &str, site: Site) -> System {
        System { short_name: short_name.into(), sites: vec![site], ..Default::default() }
    }
}

impl Site {
    /// Recording it: enabled, with a control channel.
    pub fn active(&self) -> bool {
        self.enabled && !self.control_channels_hz.is_empty()
    }

    /// The NXDN settings (`lcnTableHz` is its channel table: channel number
    /// → frequency; Type-D: repeater number → frequency).
    pub fn nxdn(&self, sys: &System) -> trunk_core::nxdn::trunking::NxdnConfig {
        use trunk_core::nxdn::trunking::{Kind, NxdnConfig};
        NxdnConfig {
            kind: if sys.nxdn_type == NxdnType::TypeD { Kind::TypeD } else { Kind::TypeC },
            rate: self.nxdn_rate.engine(),
            channel_table: self.lcn_table(),
            channels: self.nxdn_channels_hz.clone(),
            ran: self.ran,
        }
    }

    /// Frequencies a watching protocol (DMR, NXDN, EDACS, LTR) needs besides the control channels.
    pub fn watched_channels(&self, sys: &System) -> Vec<f64> {
        if sys.is_dmr() {
            self.dmr().channels
        } else if sys.is_nxdn() {
            self.nxdn_channels_hz.clone()
        } else if sys.is_edacs() {
            self.edacs().lcns.values().map(|&f| f as f64).collect()
        } else if sys.is_ltr() {
            self.ltr().lcn_table.values().map(|&f| f as f64).collect()
        } else {
            vec![]
        }
    }

    /// The frequencies it listens to all the time: its control channels, and those it [watches](Site::watched_channels).
    pub fn followed_hz(&self, sys: &System) -> Vec<f64> {
        self.control_channels_hz.iter().copied().chain(self.watched_channels(sys)).collect()
    }

    /// Frequencies its calls may be granted on that it doesn't watch, for
    /// placing sources: its voice channels, and a DMR or NXDN site's channel
    /// table (a grant names a channel the table turns into a frequency, then
    /// a recorder follows it, as a P25 grant's).
    pub fn voice_hz(&self, sys: &System) -> Vec<f64> {
        let table = (sys.is_dmr() || sys.is_nxdn()).then(|| self.lcn_table::<u32>().into_values().map(|f| f as f64)).into_iter().flatten();
        let mut out: Vec<f64> = self.voice_channels_hz.iter().copied().chain(table).filter(|&f| f > 0.0).collect();
        out.sort_by(f64::total_cmp);
        out.dedup();
        out
    }

    /// The DMR settings.
    pub fn dmr(&self) -> trunk_core::dmr::DmrConfig {
        trunk_core::dmr::DmrConfig {
            lcn_table: self.lcn_table(),
            channels: self.dmr_channels_hz.clone(),
            color_code: self.color_code,
        }
    }

    /// `lcnTableHz` with numbers for keys and frequencies in Hz (the keys that parse).
    fn lcn_table<K: std::str::FromStr + Ord>(&self) -> BTreeMap<K, u64> {
        self.lcn_table_hz.iter().filter_map(|(k, &v)| Some((k.trim().parse().ok()?, v.round() as u64))).collect()
    }

    /// The EDACS settings: `lcnTableHz` is the site's channel list (LCNs 1–25).
    pub fn edacs(&self) -> trunk_core::edacs::EdacsConfig {
        let mut lcns = self.lcn_table::<u8>();
        lcns.retain(|l, &mut f| (1..=25).contains(l) && f > 0);
        trunk_core::edacs::EdacsConfig { lcns, esk: self.esk, extended: self.extended_addressing }
    }

    /// The LTR settings: `lcnTableHz` is the site's channel list (LCNs 1–20; Passport's up to 2047),
    /// its repeaters the control channels.
    pub fn ltr(&self) -> trunk_core::ltr::LtrConfig {
        let mut lcn_table = self.lcn_table::<u32>();
        lcn_table.retain(|&l, &mut f| (1..2048).contains(&l) && f > 0);
        trunk_core::ltr::LtrConfig { lcn_table }
    }

    /// What it, a site of `sys`, needs filled in that the air doesn't tell, before it can be recorded: Start refuses
    /// it till then, and Setup says it on the system's card.
    pub fn lacks(&self, sys: &System) -> Option<String> {
        match sys.kind {
            SystemKind::Smartnet => self.smartnet(sys).err(),
            SystemKind::Edacs if self.edacs().lcns.is_empty() => Some("an EDACS site needs its channel list — each LCN (1–25) and its frequency.".into()),
            _ => None,
        }
    }

    /// The SmartNet settings, or why they don't work.
    pub fn smartnet(&self, sys: &System) -> Result<trunk_core::trunk::SmartnetConfig, String> {
        let bandplan = trunk_core::smartnet::Bandplan::from_config(&self.bandplan, self.bandplan_base_hz, self.bandplan_spacing_hz, self.bandplan_offset, self.bandplan_high_hz)?;
        Ok(trunk_core::trunk::SmartnetConfig { bandplan, analog_default: sys.default_mode == SmartnetMode::Analog })
    }

    fn bank(&self) -> BankConfig {
        let m = self.modulation;
        BankConfig { cqpsk: m != Modulation::Fsk4, cqpsk_eq: m != Modulation::Fsk4, c4fm: m != Modulation::Qpsk, ..Default::default() }
    }

    /// The engine's protocol settings for it, as a site of `sys`.
    fn protocol(&self, sys: &System) -> Protocol {
        match sys.kind {
            SystemKind::P25 => Protocol::P25,
            SystemKind::Dmr => Protocol::Dmr(self.dmr()),
            SystemKind::Nxdn => Protocol::Nxdn(self.nxdn(sys)),
            SystemKind::Edacs => Protocol::Edacs(self.edacs()),
            SystemKind::Ltr => Protocol::Ltr(self.ltr()),
            SystemKind::Tetra => Protocol::Tetra,
            // (A band plan that doesn't work is [`Config::problem`]'s to say; the engine still gets a SmartNet site, on the standard 800 plan.)
            SystemKind::Smartnet => Protocol::SmartNet(self.smartnet(sys).unwrap_or_else(|_| trunk_core::trunk::SmartnetConfig {
                bandplan: trunk_core::smartnet::Bandplan::B800 { rebanded: false, splinter: false },
                analog_default: sys.default_mode == SmartnetMode::Analog,
            })),
        }
    }
}

/// A site's name from somewhere else as a config keeps one: on one line, without what a folder's name can't hold.
pub fn clean_site_name(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "-")
}

impl Default for System {
    fn default() -> Self {
        System {
            id: SystemId::default(),
            other: BTreeMap::new(),
            keys: String::new(),
            short_name: "sys1".into(),
            name: String::new(),
            receive_on: Vec::new(),
            share: false,
            share_site_names: true,
            share_talkgroups: true,
            site_names: vec![],
            directory: None,
            radio_reference: None,
            fcc: BTreeMap::new(),
            kind: SystemKind::P25,
            enabled: true,
            unit_names: UnitNames::default(),
            recording: RecordingOverride::default(),
            record_talkgroups: Default::default(),
            default_mode: SmartnetMode::default(),
            nxdn_type: NxdnType::default(),
            plugins: BTreeMap::new(),
            plugin_delays: vec![],
            signals: vec![],
            preferred_site: String::new(),
            sites: vec![],
        }
    }
}

impl Default for Site {
    fn default() -> Self {
        Site {
            id: SiteId::default(),
            name: String::new(),
            directory_id: String::new(),
            name_origin: None,
            enabled: true,
            control_channels_hz: vec![],
            modulation: Modulation::Auto,
            expect: SiteIdentity::default(),
            voice_channels_hz: vec![],
            bandplan: String::new(),
            bandplan_base_hz: 0.0,
            bandplan_spacing_hz: 0.0,
            bandplan_offset: 0,
            bandplan_high_hz: 0.0,
            lcn_table_hz: Default::default(),
            dmr_channels_hz: vec![],
            color_code: None,
            nxdn_rate: NxdnRate::default(),
            nxdn_channels_hz: vec![],
            ran: None,
            esk: false,
            extended_addressing: false,
            other: BTreeMap::new(),
        }
    }
}

/// A site's identity: what a site expects (`expect`), and what a control channel said of
/// itself in status and the survey. NAC, WACN and System ID are shown in hex. (The plugin
/// SDK's: plugins are told it too.)
pub use trunk_core::trunk::identity::SiteIdentity;

/// A conventional system (Trunk Recorder's `conventional`, `conventionalP25`
/// and `conventionalDMR` systems): channels of one frequency each, found by
/// energy detection, with their own short name (folder), call rules, unit
/// names and upload settings. Either listed here, or kept in a CSV file of
/// its own (`channelFile`, desktop) to edit in a spreadsheet — see
/// [`crate::channels`] for its columns. A frequency belongs to one system.
///
/// ```json
/// "conventional": [
///   { "shortName": "fire", "squelchDb": 8, "channels": [
///       { "freqHz": 154430000, "mode": "fm", "name": "County Fire Dispatch", "talkgroup": 1001 } ] },
///   { "shortName": "police", "channelFile": "police.csv" }
/// ]
/// ```
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Conventional {
    /// Its number, as a trunked system's ([`System::id`]): numbered together.
    #[serde(skip_serializing_if = "no_id")]
    pub id: SystemId,
    /// Folder and record name of its calls (Trunk Recorder's shortName).
    pub short_name: String,
    /// What people call it ("County Fire"); the short name is its folder.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Its channels' FCC licenses by frequency (they can be different
    /// licensees'): see [`FccLicenses`].
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub fcc: FccLicenses,
    /// The RadioReference subcategories (a county's or agency's Fire, Law Dispatch …) its
    /// channels are taken from, with the user's own premium login; none: not linked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radio_reference: Option<RadioReferenceChannels>,
    /// Record it.
    pub enabled: bool,
    /// Open threshold for every channel, dB above the measured noise floor.
    pub squelch_db: f64,
    /// Each channel learns its open threshold from what its openings carry: over the hiss and whistles
    /// (analog) or undecodable carriers (digital) it opens on, under the traffic it hears
    /// ([`trunk_core::trunk::auto_squelch`]); `squelch_db` the lowest it goes. Off: `squelch_db` as it is.
    #[serde(default = "yes")]
    pub auto_squelch: bool,
    /// How its analog channels are demodulated; what's left out is the default.
    #[serde(skip_serializing_if = "Demod::is_empty")]
    pub demod: Demod,
    /// A CSV the channels are read from, absolute or relative to the config
    /// file's folder; read when the app starts, when recording starts and
    /// on Reload. Empty: the channels are the list below.
    pub channel_file: String,
    /// The channels (while a channel file is linked: its contents, not saved here).
    pub channels: Vec<Channel>,
    /// How the channel file last read, for the interface (not saved: every
    /// read of the file sets it, and saving clears it).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub channel_file_status: String,
    /// Plugins' settings for the conventional channels (to plugins they're
    /// one more system), by plugin id, then by copy ([`SystemPlugins`]).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub plugins: SystemPlugins,
    /// How long plugins wait for their calls, as a trunked system's ([`System::plugin_delays`]).
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::retired::list")]
    pub plugin_delays: Vec<DelayRule>,
    /// The tone signals they send, as a trunked system's ([`System::signals`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub signals: Vec<SignalDef>,
    /// Their own recording rules; what's left out is as in [`Config::recording`].
    #[serde(skip_serializing_if = "RecordingOverride::is_empty")]
    pub recording: RecordingOverride,
    /// Which names the radios heard on them go by (as [`System::unit_names`]).
    #[serde(skip_serializing_if = "UnitNames::is_empty")]
    pub unit_names: UnitNames,
    /// The encryption keys its P25 channels decrypt with (as [`System::keys`]).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub keys: String,
    /// Keys this version doesn't know (a newer version's, a hand edit's):
    /// kept, and saved back as they were.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

/// Which names a system's radios go by — Trunk Recorder's unitTagsMode:
/// "user" (its own names first, then the talker aliases heard), "ota" (the
/// aliases first), "user_only" or "none". Its own names (Trunk Recorder's
/// unitTagsFile) are kept beside the config ([`SystemNames::unit_names`]).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct UnitNames {
    #[serde(skip_serializing_if = "is_default")]
    pub mode: UnitNamesMode,
}

impl UnitNames {
    pub fn is_empty(&self) -> bool {
        *self == UnitNames::default()
    }
}

impl Default for Conventional {
    fn default() -> Self {
        Conventional {
            id: SystemId::default(),
            other: BTreeMap::new(),
            keys: String::new(),
            short_name: "conv".into(),
            name: String::new(),
            fcc: BTreeMap::new(),
            radio_reference: None,
            enabled: true,
            squelch_db: ConvConfig::default().squelch_db,
            auto_squelch: true,
            demod: Demod::default(),
            channel_file: String::new(),
            channels: vec![],
            channel_file_status: String::new(),
            plugins: BTreeMap::new(),
            plugin_delays: vec![],
            signals: vec![],
            recording: RecordingOverride::default(),
            unit_names: UnitNames::default(),
        }
    }
}

/// How a conventional system's analog channels are demodulated: FM's
/// de-emphasis, AM's level and low cut, and the squelch gate's timing (each
/// channel picks its own bandwidth: [`Channel::bandwidth_khz`]). None: the default.
///
/// ```json
/// "demod": { "fmDeemphasis": false, "amLevel": "slow", "amLowCutHz": 300, "squelchOpenMs": 30, "squelchHangMs": 150 }
/// ```
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Demod {
    /// FM: undo the transmitter's 750 µs pre-emphasis (default true). Off
    /// for channels sent without it, which sound muffled with it on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fm_deemphasis: Option<bool>,
    /// AM: how fast the audio level follows the carrier: "fast" (50 ms,
    /// default) or "slow" (0.5 s, for steady signals: less pumping).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub am_level: Option<AmLevel>,
    /// AM: the audio high-pass's corner, Hz (default 200; 0 = none): carrier hum and flutter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub am_low_cut_hz: Option<f64>,
    /// How long the carrier must hold before the audio opens, ms (default 30).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub squelch_open_ms: Option<f64>,
    /// How long the audio stays open after the carrier goes, ms (default 2):
    /// longer bridges fades on weak signals.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub squelch_hang_ms: Option<f64>,
}

choice! {
    pub enum AmLevel {
        #[default]
        Fast = "fast",
        Slow = "slow",
    }
}

impl Demod {
    pub fn is_empty(&self) -> bool {
        *self == Demod::default()
    }

    /// Channel `c`'s tuning: the mode's (and frequency's) defaults, with these and its bandwidth.
    fn tuning(&self, c: &Channel) -> AnalogTuning {
        let mut t = if c.mode == ConvMode::Am { AnalogTuning::am(c.freq_hz) } else { AnalogTuning::default() };
        // (Its analog receiver's: an auto channel opens as wide as it.)
        if let Some(khz) = c.bandwidth_khz.filter(|_| c.mode.has_analog_receiver()) {
            t.half_bw_hz = khz * 500.0;
        }
        if self.fm_deemphasis == Some(false) {
            t.deemph_tau_s = 0.0;
        }
        if self.am_level == Some(AmLevel::Slow) {
            t.level_tau_s = trunk_core::dsp::am::LEVEL_SLOW_S;
        }
        if let Some(hz) = self.am_low_cut_hz {
            t.low_cut_hz = hz;
        }
        if let Some(ms) = self.squelch_open_ms {
            t.squelch.open_s = ms / 1000.0;
        }
        if let Some(ms) = self.squelch_hang_ms {
            t.squelch.hang_s = ms / 1000.0;
        }
        t
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Channel {
    /// None (0): a stream's row, received on a stream source ([`SourceKind::Stream`]).
    #[serde(default)]
    pub freq_hz: f64,
    #[serde(default)]
    pub mode: ConvMode,
    /// Short name (Trunk Recorder's alpha tag).
    #[serde(default)]
    pub name: String,
    /// Talkgroup number the calls are filed under (TG Number). None: the
    /// talkgroup the air names (P25, DMR, NXDN), else the frequency in kHz
    /// (further rows on the frequency: that and a digit, see
    /// [`ConvChannel::default_talkgroup_at`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub talkgroup: Option<u32>,
    /// The code it records: FM's CTCSS tone or DCS code in Trunk Recorder's
    /// form (`151.4`, `D023N`), P25's NAC (`293`), DMR's colour code (`1`),
    /// NXDN's RAN (`5`); empty: any. With `slot` and `matchTalkgroup`, the
    /// row's [`Access`] (none of them: any — beside rows with codes, the
    /// rest). (Was `tone`, all three in one: see [`crate::migrate`].)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub code: String,
    /// DMR: record only this slot (1, 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<u8>,
    /// P25, DMR, NXDN: record only transmissions naming this talkgroup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_talkgroup: Option<u32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tag: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    /// This channel's open threshold, dB above the noise floor (else the section's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub squelch_db: Option<f64>,
    /// Analog: the channel filter's width, kHz (else the mode's: FM 11 —
    /// 12.5 kHz channels, 16 for 25 kHz wide FM; AM 11, or 16 from 225 MHz;
    /// 6 for 8.33 kHz airband channels).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bandwidth_khz: Option<f64>,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// The sources it may be received on, by id (as [`System::receive_on`]);
    /// empty: any. Rows sharing a frequency share them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub receive_on: Vec<SourceId>,
    /// Its calls' carrier offsets score its source's AutoTune (digital rows;
    /// a repeater output to trust, not radios on simplex). Off by default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_tune: bool,
    /// A stream's row: which of its audio channels it records (both mixed, by default).
    #[serde(default, skip_serializing_if = "Stereo::is_mix")]
    pub stereo: Stereo,
    /// Analog (or auto, on an analog call): its calls' .m4a has its steady noise reduced by up to this, dB, in
    /// place of its system's [`Recording::denoise_db`]; 0 = not this channel's. None: as its system.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub denoise_db: Option<u32>,
}

/// A USRP's gain when none is given, dB (as the interface starts one).
fn usrp_gain() -> f64 {
    40.0
}

/// `true`, as a serde default.
pub(crate) fn yes() -> bool {
    true
}

/// What each channel files a call under when neither it nor the air names
/// a talkgroup: by its place among the rows on its frequency (enabled or
/// not, so switching one off renumbers nothing).
pub fn default_talkgroups(channels: &[Channel]) -> Vec<u32> {
    channels
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let k = channels[..i].iter().filter(|o| o.shares(c)).count();
            ConvChannel::default_talkgroup_at(c.freq_hz, k)
        })
        .collect()
}

/// Before v0.2.6 a P25 row on a frequency with others filed its calls
/// under its own number (the default, if it gave none), the air's thrown
/// away; now a row without one takes the air's. Writes that number in, so
/// an older config or channel file keeps filing the same. Returns how many.
pub fn keep_p25_numbers(channels: &mut [Channel]) -> usize {
    let defaults = default_talkgroups(channels);
    let mut n = 0;
    for i in 0..channels.len() {
        let c = &channels[i];
        let shared = channels.iter().filter(|o| (o.freq_hz - c.freq_hz).abs() < 1.0).count() > 1;
        if c.mode == ConvMode::P25 && shared && c.talkgroup.is_none() {
            channels[i].talkgroup = Some(defaults[i]);
            n += 1;
        }
    }
    n
}

impl Channel {
    /// A row on `freq_hz` in `mode`, recording anything it hears, named nothing.
    pub fn new(freq_hz: f64, mode: ConvMode) -> Channel {
        Channel {
            freq_hz,
            mode,
            name: String::new(),
            talkgroup: None,
            code: String::new(),
            slot: None,
            match_talkgroup: None,
            description: String::new(),
            tag: String::new(),
            group: String::new(),
            squelch_db: None,
            bandwidth_khz: None,
            enabled: true,
            receive_on: Vec::new(),
            auto_tune: false,
            stereo: Stereo::Mix,
            denoise_db: None,
        }
    }

    /// What it records (code, slot and talkgroup), read for its mode.
    pub fn parsed_access(&self) -> Result<Option<Access>, String> {
        Access::join(self.mode, &self.code, self.slot, self.match_talkgroup)
    }

    /// `code`, `slot` and `matchTalkgroup` from one string as people write
    /// it (`CC1 TS2 TG201`, `NAC 293 TG 1`, `151.4`): the old `tone`, a
    /// RadioReference paste. Left as it is if it doesn't read.
    pub fn set_access(&mut self, text: &str) -> Result<(), String> {
        let (code, slot, tg) = Access::parse(self.mode, text)?.map_or((String::new(), None, None), Access::parts);
        (self.code, self.slot, self.match_talkgroup) = (code, slot, tg);
        Ok(())
    }

    fn engine_channel(&self, default_talkgroup: u32) -> ConvChannel {
        let tg = self.talkgroup.unwrap_or(default_talkgroup);
        let named = !(self.name.is_empty() && self.description.is_empty() && self.tag.is_empty() && self.group.is_empty());
        ConvChannel {
            freq_hz: self.freq_hz,
            mode: self.mode,
            talkgroup: self.talkgroup,
            default_talkgroup,
            info: named.then(|| Talkgroup {
                number: tg,
                mode: self.mode.talkgroup_mode().into(),
                alpha_tag: self.name.clone(),
                description: self.description.clone(),
                tag: self.tag.clone(),
                group: self.group.clone(),
                priority: 1,
                preferred_nac: 0,
                preferred_site: String::new(),
                ignore: false,
            }),
            squelch_db: self.squelch_db,
            auto_squelch: true,
            tune_ref: self.auto_tune,
            access: self.parsed_access().ok().flatten(),
            system: 0,
            analog: Demod::default().tuning(self),
            pins: Default::default(),
            stereo: self.stereo,
            denoise_db: self.denoise_db.map(|db| db as f32),
        }
    }

    /// Where it is, as a message says ([`ConvChannel::place`]): "154.43000 MHz", "on a stream".
    pub fn place(&self) -> String {
        self.engine_channel(0).place()
    }

    /// Whether it and `other` are one channel, as the engine makes them ([`ConvChannel::same_place`]):
    /// rows on one frequency, or on a stream's same side and the same sources. Rows that share one
    /// share its mode, bandwidth and sources, and are told apart by their codes.
    pub fn shares(&self, other: &Channel) -> bool {
        self.engine_channel(0).same_place(&other.engine_channel(0)) && (self.freq_hz > 0.0 || self.receive_on == other.receive_on)
    }
}

/// Recording's settings, declared once: those each system can set again for
/// itself (`per_system`) make [`RecordingOverride`] and [`Recording::with`]
/// too (protocol.ts: `RecordingRules`, of which `RecordingOverride` is a
/// `Partial`).
/// A signal tap ([`trunk_core::trunk::taps`]) saved to files: each of its streams — a
/// transmission on a channel — under the recordings folder, with a sidecar of what's known
/// about it. (A plugin takes a tap by subscribing to its topic; it needs no row.)
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TapRoute {
    pub tap: Tap,
    /// The systems whose channels it's taken from; none: every system's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub systems: Vec<SystemId>,
}

impl Recording {
    /// The taps saved to files for system `system`.
    pub fn saved_taps(&self, system: SystemId) -> TapSet {
        TapSet::of(self.taps.iter().filter(|r| r.systems.is_empty() || r.systems.contains(&system)).map(|r| r.tap))
    }
}

macro_rules! recording {
    (
        $(#[$sm:meta])*
        pub struct Recording {
            per_system { $( $(#[$pm:meta])* pub $pf:ident: $pt:ty, )* }
            $( $(#[$om:meta])* pub $of:ident: $ot:ty, )*
        }
    ) => {
        $(#[$sm])*
        pub struct Recording {
            $( $(#[$pm])* pub $pf: $pt, )*
            $( $(#[$om])* pub $of: $ot, )*
        }

        /// One system's own recording rules (or the conventional channels'):
        /// each left out is as in [`Recording`].
        #[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
        #[serde(rename_all = "camelCase", default)]
        pub struct RecordingOverride {
            $( #[serde(skip_serializing_if = "Option::is_none")] pub $pf: Option<$pt>, )*
        }

        impl Recording {
            /// Its rules as a system's own would be, every one given.
            fn rules(&self) -> RecordingOverride {
                RecordingOverride { $( $pf: Some(self.$pf.clone()), )* }
            }

            /// These settings with a system's own on top.
            pub fn with(&self, o: &RecordingOverride) -> Recording {
                let mut r = self.clone();
                $( if let Some(v) = &o.$pf { r.$pf = v.clone(); } )*
                r
            }
        }
    };
}

recording! {
    /// How calls are recorded and saved. Those `per_system` can be set again
    /// on each system (and the conventional channels): [`RecordingOverride`].
    #[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
    #[serde(rename_all = "camelCase", default)]
    pub struct Recording {
        per_system {
            /// A call ends this long after its last grant or audio.
            pub call_timeout_s: f64,
            /// A call is the talkgroup's conversation: its transmissions until
            /// it's quiet for `call_timeout_s`. Off, each transmission is a call
            /// of its own: on a system with several sites, the best copy of each
            /// transmission is kept, and none is lost with another's duplicates.
            pub conversation_mode: bool,
            /// Talkgroups not in the talkgroup file.
            pub record_unknown: bool,
            pub record_encrypted: bool,
            pub record_unit_to_unit: bool,
            /// Keep calls with no audio (encrypted, nothing decoded).
            pub keep_silent_calls: bool,
            /// Keep an analog conventional call that held one steady sound throughout (hiss, a
            /// whistle), not speech ([`trunk_core::dsp::content`]). Off, it isn't saved (`noise`).
            pub keep_noise_calls: bool,
            /// Drop calls with less audio than this, s; 0 = keep all (Trunk
            /// Recorder's minDuration).
            pub min_call_s: f64,
            /// Save a call this long and carry on in a new one, s; 0 = parts of
            /// `STUCK_CALL_S` (600 s), so a stuck carrier never records without
            /// bound (maxDuration).
            pub max_call_s: f64,
            /// Leave out transmissions shorter than this, s; 0 = keep all
            /// (minTransmissionDuration).
            pub min_transmission_s: f64,
            /// Bring every call's speech to the same loudness (as Trunk
            /// Recorder's uploads were).
            pub normalize_audio: bool,
            /// What has a gain of its own then: the whole call, or each transmission in it.
            pub normalize_by: NormalizeBy,
            /// Then raise or lower digital / analog calls by this much, dB
            /// (Trunk Recorder's digitalLevels / analogLevels).
            pub digital_level_db: f64,
            pub analog_level_db: f64,
            /// Analog calls' steady noise (hiss, hum) reduced by up to this, dB, in the .m4a made of
            /// each ([`trunk_core::denoise`]); 0 = left as it is. The .wav stays as received. A
            /// conventional channel's own [`Channel::denoise_db`] wins.
            pub denoise_db: u32,
            /// How much a tone's level may vary, dB, and still count as one ([`limits::TONE_STEADY_DB`];
            /// the detector's own, 12, by default). A tone that fades or dips (a patched analog
            /// feed's) is missed at 6.
            pub tone_steady_db: f64,
            /// What plays its P25 Phase 1 and ProVoice calls (IMBE).
            pub vocoder: Vocoder,
            /// What plays its P25 Phase 2, DMR and NXDN calls (AMBE+2).
            pub ambe_vocoder: Vocoder,
            /// How far the background between words is turned down in digital voice, dB
            /// ([`trunk_core::mbe::Sound::quiet_db`]; 12, as radios do, by default); 0 = as it was sent.
            pub quiet_db: f64,
            /// Keep each call's .wav once every upload plugin has handled
            /// it; off, it's deleted then (with `archive_m4a`, Trunk
            /// Recorder's audioArchive and compressWav: [`crate::migrate`]).
            pub archive_wav: bool,
            /// Keep an .m4a of each call (made for it when no plugin wants one).
            pub archive_m4a: bool,
            /// Keep the call's JSON then (callLog).
            pub call_log: bool,
            /// When an upload failed, keep the files anyway (archiveFilesOnFailure).
            pub archive_files_on_failure: bool,
            /// Its calls are data (pagers, ACARS): what a plugin decodes from each is kept
            /// (a call product) with the call, and the audio isn't; a call nothing was
            /// decoded from isn't kept at all.
            pub data_only: bool,
            /// Where calls go under the recordings folder, and their names
            /// ([`crate::filename`]); empty = `<short name>/<year>/<month>/<day>/<talkgroup>-<epoch>_<freq>`.
            pub filename_format: String,
        }
        pub capture_dir: String,
        pub preroll_s: f64,
        pub max_recorders: usize,
        /// Signal taps saved to files ([`TapRoute`]).
        #[serde(skip_serializing_if = "Vec::is_empty")]
        pub taps: Vec<TapRoute>,
        /// A call heard on several sites of one system: save only the best copy
        /// (each is recorded; the one decoded most cleanly, or the talkgroup's
        /// preferred site, is kept). Trunk Recorder's multiSite.
        pub drop_duplicate_calls: bool,
        /// M4A for the plugins that upload it, encoded once per call.
        pub m4a: M4a,
        /// Calls waiting for the upload plugins kept in memory, not on the disk.
        pub ram_spool: RamSpool,
        /// Keys this version doesn't know (a newer version's, a hand edit's):
        /// kept, and saved back as they were.
        #[serde(flatten)]
        pub other: BTreeMap<String, serde_json::Value>,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct M4a {
    pub encoder: M4aEncoder,
    pub bitrate_kbps: u32,
}

impl Default for M4a {
    fn default() -> Self {
        M4a { encoder: M4aEncoder::Auto, bitrate_kbps: 32 }
    }
}

/// A RAM disk for the files only the upload plugins need: they go there
/// instead of the recordings folder, and to the recordings folder only when
/// they're kept after all (an upload failed). macOS: a RAM disk the app makes;
/// Linux: a folder in /dev/shm.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct RamSpool {
    pub enabled: bool,
    /// Its size (Linux: the most it may hold of /dev/shm), MB.
    pub size_mb: u32,
    /// A RAM-backed folder of your own instead (a tmpfs mount); empty = the usual.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub dir: String,
}

impl Default for RamSpool {
    fn default() -> Self {
        RamSpool { enabled: false, size_mb: 256, dir: String::new() }
    }
}

/// A plugin, as the config has it: each copy of it set up ([`PluginCopy`]),
/// on or off, with its settings for the whole recorder. A copy's settings
/// for each system are in that system's `plugins` ([`SystemPlugins`]).
///
/// ```json
/// "plugins": { "rdioscanner": { "nextCopyId": 3, "copies": [
///     { "id": 1, "name": "Home", "enabled": true, "settings": { "server": "https://a", "apiKey": "…" } },
///     { "id": 2, "name": "County", "enabled": true, "settings": { "server": "https://b", "apiKey": "…" }, "systemsOff": [3] } ] } }
/// ```
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct PluginSetup {
    /// Run this executable instead of the installed plugin (a build of your own): every copy.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
    /// The number the next copy added gets: above every copy's, so a removed
    /// copy's number is never given again ([`PluginSetup::add_copy`]).
    pub next_copy_id: u32,
    /// Each copy of it, each a process of its own.
    pub copies: Vec<PluginCopy>,
}

impl Default for PluginSetup {
    /// One copy, off.
    fn default() -> Self {
        PluginSetup { path: String::new(), next_copy_id: 2, copies: vec![PluginCopy { id: CopyId::FIRST, ..Default::default() }] }
    }
}

impl PluginSetup {
    /// Whether any copy of it is on.
    pub fn enabled(&self) -> bool {
        self.copies.iter().any(|c| c.enabled)
    }

    /// The copy numbered `id`.
    pub fn copy(&self, id: CopyId) -> Option<&PluginCopy> {
        self.copies.iter().find(|c| c.id == id)
    }

    /// The copy numbered `id`, to change.
    pub fn copy_mut(&mut self, id: CopyId) -> Option<&mut PluginCopy> {
        self.copies.iter_mut().find(|c| c.id == id)
    }

    /// Add a copy named `name`, off, with no settings: it gets the next number, which it returns.
    /// The one way a copy is added, whoever adds it (Setup, an import: rules.rs). A name another
    /// copy has already gets a number after it ("Home 2"): each has its own ([`Self::problem`]).
    pub fn add_copy(&mut self, name: &str) -> CopyId {
        let id = CopyId(self.next_copy_id.max(self.copies.iter().map(|c| c.id.0 + 1).max().unwrap_or(1)).max(1));
        self.next_copy_id = id.0 + 1;
        let name = name.trim();
        let taken = |n: &str| !n.is_empty() && self.copies.iter().any(|c| same_name(&c.name, n));
        let name = if taken(name) { (2..).map(|k| format!("{name} {k}")).find(|n| !taken(n)).unwrap_or_default() } else { name.to_string() };
        self.copies.push(PluginCopy { id, name, ..Default::default() });
        id
    }

    /// What's wrong with its copies, for plugin `id`: one with no number, two with one, a number
    /// at or above `nextCopyId`, or (with several) one without a name or two with one name.
    pub fn problem(&self, id: &str) -> Option<String> {
        let mut seen = BTreeSet::new();
        for c in &self.copies {
            if c.id.0 == 0 {
                return Some(format!("Plugin {id}: a copy has no number (\"id\")."));
            }
            if !seen.insert(c.id) {
                return Some(format!("Plugin {id}: two copies are numbered {}.", c.id.0));
            }
            if c.id.0 >= self.next_copy_id {
                return Some(format!("Plugin {id}: copy {} is numbered at or above nextCopyId ({}).", c.id.0, self.next_copy_id));
            }
        }
        if self.copies.len() > 1 {
            let mut names = BTreeSet::new();
            for c in &self.copies {
                let name = c.name.trim();
                if name.is_empty() {
                    return Some(format!("Plugin {id}: copy {} needs a name (a plugin with several copies names each).", c.id.0));
                }
                if !names.insert(name.to_lowercase()) {
                    return Some(format!("Plugin {id}: two copies are named \"{name}\"."));
                }
            }
        }
        None
    }
}

/// Two copies' names are one: written alike but for spaces around and case.
fn same_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// A copy of a plugin's number: 1 for the first. It's the copy's for good,
/// never another's once it's removed ([`PluginSetup::next_copy_id`]), so
/// what names a copy (a system's settings for it, a delay rule, its data
/// folder) stays right when copies are added or removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CopyId(pub u32);

impl CopyId {
    /// The first copy's.
    pub const FIRST: CopyId = CopyId(1);

    /// What this copy of plugin `id` goes by in its notes, process stats, delay rules, problems and
    /// data folder, its label: `id` for the first, `id#N` for copy N.
    pub fn label(self, id: &str) -> String {
        if self == CopyId::FIRST {
            id.to_string()
        } else {
            format!("{id}#{}", self.0)
        }
    }

    /// A label's plugin id and copy number ([`CopyId::label`]).
    pub fn parse(label: &str) -> (&str, CopyId) {
        match label.rsplit_once('#').and_then(|(id, n)| Some((id, n.parse::<u32>().ok().filter(|&n| n >= 2)?))) {
            Some((id, n)) => (id, CopyId(n)),
            None => (label, CopyId::FIRST),
        }
    }
}

/// One copy of a plugin: a process of its own, with its own settings (its own
/// server, say), on for the systems it isn't turned off for.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct PluginCopy {
    /// Its number ([`CopyId`]).
    pub id: CopyId,
    /// What it's called, needed once a plugin has several copies (each its own).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub enabled: bool,
    /// Its settings, as the plugin's `config` schema describes them.
    #[serde(skip_serializing_if = "serde_json::Value::is_null")]
    pub settings: serde_json::Value,
    /// Give it calls decrypted with the recorder's keys (their audio and files). Off: none are.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub share_decrypted: bool,
    /// The systems it's turned off for: nothing about them is sent to it (of `totals`, their
    /// sites' and channels' figures; the radios' still are).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub systems_off: Vec<SystemId>,
    /// The sites it's turned off for (as `systems_off`, by [`SiteId`]): their
    /// unit events and status aren't sent, nor a recorded call only they heard.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sites_off: Vec<SiteId>,
}

/// A system's settings for plugins: by plugin id, then by copy ([`CopyId`]),
/// what the plugin's `system_config` schema describes, with `override` (those
/// of the copy's own settings the plugin lets a system change, for this
/// system) and `perSite` (each site's own, by [`SiteId`]). A copy a system has
/// nothing for is told of it with no settings.
///
/// ```json
/// "plugins": { "rdioscanner": { "1": { "systemId": 12 }, "2": { "systemId": 40, "perSite": { "8": { "systemId": 41 } } } } }
/// ```
pub type SystemPlugins = BTreeMap<String, BTreeMap<CopyId, serde_json::Value>>;

/// The key in a system's settings for a plugin ([`SystemPlugins`]) that holds the copy's own
/// settings it sets again: `{ "apiKey": "…", "override": { "minUploadS": 5 } }`.
pub const OVERRIDE: &str = "override";

/// The key in a system's settings for a plugin that holds each of its sites'
/// own (by site id): `{ "apiKey": "…", "perSite": { "3": { "systemId": 77 } } }`.
pub const PER_SITE: &str = "perSite";

/// Plugins wait this long for some calls: those its fields pick, each left
/// out picking all. In the config's `pluginDelays` (every system) and in a
/// system's (that system).
///
/// ```json
/// "pluginDelays": [{ "plugins": ["openmhz"], "delayS": 120 }],
/// "systems": [{ "shortName": "dcfd", …, "pluginDelays": [
///     { "delayS": 600 },
///     { "talkgroups": { "talkgroupMode": "only", "talkgroupAllow": ["1000-1099", "2*"] }, "delayS": 1800 },
///     { "plugins": ["openmhz"], "delayS": 0 } ] }]
/// ```
///
/// When several apply, one that narrows another (picks only what it picks:
/// a system's over every system's, one talkgroup's over its system's)
/// replaces it, and of the rest the longest wins ([`crate::delay`] has the
/// rules and examples).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct DelayRule {
    /// The plugins it's for, by id (one copy of one: `openmhz#2`). Empty: every plugin.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub plugins: Vec<String>,
    /// The talkgroups it's for, picked as a system's recorded ones are: every one (and a system's
    /// events that have none), only some (less any excepted), or all but some.
    #[serde(skip_serializing_if = "is_default")]
    pub talkgroups: trunk_recorder_plugin::Talkgroups,
    /// How long, s (0: none, as for something it narrows).
    pub delay_s: f64,
    /// Keys this version doesn't know (a newer version's, a hand edit's):
    /// kept, and saved back as they were.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

impl crate::retired::Named for DelayRule {
    const NAME: &'static str = "DelayRule";
}

impl Default for Recording {
    fn default() -> Self {
        Recording {
            other: BTreeMap::new(),
            capture_dir: default_capture_dir().display().to_string(),
            preroll_s: 1.0,
            max_recorders: 32,
            call_timeout_s: 3.0,
            conversation_mode: true,
            record_unknown: true,
            record_encrypted: false,
            record_unit_to_unit: true,
            keep_silent_calls: false,
            keep_noise_calls: false,
            min_call_s: 0.0,
            max_call_s: 0.0,
            min_transmission_s: 0.0,
            taps: Vec::new(),
            normalize_audio: true,
            normalize_by: NormalizeBy::Call,
            digital_level_db: 0.0,
            analog_level_db: 0.0,
            denoise_db: 0,
            tone_steady_db: trunk_core::dsp::inband::audio::TONE_STEADY_DB as f64,
            vocoder: Vocoder::Radio,
            ambe_vocoder: Vocoder::Enhanced,
            quiet_db: trunk_core::mbe::Sound::QUIET_DB as f64,
            archive_wav: true,
            archive_m4a: false,
            call_log: true,
            archive_files_on_failure: true,
            data_only: false,
            filename_format: String::new(),
            drop_duplicate_calls: true,
            m4a: M4a::default(),
            ram_spool: RamSpool::default(),
        }
    }
}

impl RecordingOverride {
    pub fn is_empty(&self) -> bool {
        *self == RecordingOverride::default()
    }

    /// Holds the rules it gives that have a range to it ([`Config::hold_to_limits`]): which rule has which.
    fn hold_to_limits(&mut self, whose: &str, said: &mut Vec<String>) {
        use limits::*;
        let ranged = [
            (&mut self.call_timeout_s, CALL_TIMEOUT_S),
            (&mut self.min_call_s, MIN_CALL_S),
            (&mut self.max_call_s, MAX_CALL_S),
            (&mut self.min_transmission_s, MIN_TRANSMISSION_S),
            (&mut self.digital_level_db, DIGITAL_LEVEL_DB),
            (&mut self.analog_level_db, ANALOG_LEVEL_DB),
            (&mut self.tone_steady_db, TONE_STEADY_DB),
            (&mut self.quiet_db, QUIET_DB),
        ];
        said.extend(ranged.into_iter().filter_map(|(v, l)| l.hold(whose, v.as_mut())));
        said.extend(DENOISE_DB.hold(whose, self.denoise_db.as_mut()));
    }
}

impl Recording {
    /// How much a tone's level may vary and still be one, dB, for the engine: [`SystemConfig::tone_steady_db`].
    fn tone_steady_db(&self) -> f32 {
        self.tone_steady_db as f32
    }

    /// How its decoded voice sounds, for the engine: [`SystemConfig::sound`].
    fn sound(&self) -> trunk_core::mbe::Sound {
        trunk_core::mbe::Sound { imbe: self.vocoder.engine(), ambe: self.ambe_vocoder.engine(), quiet_db: self.quiet_db as f32 }
    }

    /// What the engine does with a finished call.
    fn save_rules(&self) -> SaveRules {
        SaveRules {
            keep_silent: self.keep_silent_calls,
            min_call_s: self.min_call_s,
            min_transmission_s: self.min_transmission_s,
            normalize: match self.normalize_by {
                _ if !self.normalize_audio => Normalize::Off,
                NormalizeBy::Call => Normalize::Call,
                NormalizeBy::Transmission => Normalize::Transmission,
            },
            digital_gain_db: self.digital_level_db as f32,
            analog_gain_db: self.analog_level_db as f32,
            analog_denoise_db: self.denoise_db as f32,
            // (A data channel's calls are kept for what's decoded from them: a data burst is steady too.)
            drop_noise: !self.keep_noise_calls && !self.data_only,
        }
    }

    fn call_config(&self) -> CallConfig {
        CallConfig {
            call_timeout_s: self.call_timeout_s,
            record_unknown: self.record_unknown,
            record_encrypted: self.record_encrypted,
            record_unit_to_unit: self.record_unit_to_unit,
            new_call_from_update: true,
            max_call_s: self.max_call_s,
            conversation: self.conversation_mode,
        }
    }
}

choice! {
    /// Where the Mac app has an icon while it runs (its menu: how the recording is, Start / Stop, Quit).
    pub enum MacIcon {
        #[default]
        MenuBar = "menuBar",
        Dock = "dock",
        Both = "both",
        None = "none",
    }
}

impl MacIcon {
    pub fn in_menu_bar(self) -> bool {
        matches!(self, MacIcon::MenuBar | MacIcon::Both)
    }

    pub fn in_dock(self) -> bool {
        matches!(self, MacIcon::Dock | MacIcon::Both)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Server {
    /// The address the recorder's interfaces listen on (all of them).
    pub bind: String,
    /// The built-in interface's port: the recorder's own, for whoever runs it.
    pub port: u16,
    /// Start recording when the app starts (headless machines, after a reboot).
    pub auto_start: bool,
    /// Web pages from other origins that may use the built-in interface's
    /// API (a page served elsewhere): "http://host:port" as the browser sends
    /// it, "null" a page opened from a file, "*" any. Its own pages and
    /// programs that aren't browsers always may.
    pub allowed_origins: Vec<String>,
    /// The other interfaces, by id: web pages installed from the interface
    /// store or folders of the user's own, each served on a port of its own
    /// with the recorder's API beside it (docs/interfaces).
    pub interfaces: BTreeMap<String, Interface>,
    /// Where the trunkrecorder.pro API is (the survey's license lookup):
    /// empty for https://trunkrecorder.pro; another for testing one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub trp_api: String,
    /// Who may use the API, on every interface's port: off unless enabled.
    #[serde(skip_serializing_if = "is_default")]
    pub auth: Auth,
    /// Serve HTTPS, on every interface's port: off (plain HTTP) unless set.
    /// Read as the app starts; a renewed certificate is picked up without a restart.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls: Option<Tls>,
    /// The name this computer is reached by over HTTPS (`radio.tail1234.ts.net`, the one its
    /// certificate is for): the URLs the recorder logs and opens, and where passkeys work
    /// besides `localhost` (browsers allow them on no IP address). Empty: none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hostname: String,
    /// Announce the built-in interface on the local network (mDNS / Bonjour, `_trunk-pro._tcp`)
    /// while it listens on more than this computer (`bind`), so apps there list it. Applies at once.
    #[serde(default = "yes", skip_serializing_if = "Clone::clone")]
    pub advertise: bool,
    /// What this recorder is called: the dashboard's tab title and rail, and what apps on the
    /// local network list it as. Empty: this computer's name.
    /// Two recorders here with one name: the second is "<name> (2)".
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The Mac app's icon: menu bar, Dock, both or none. Applies at once; nothing elsewhere.
    #[serde(skip_serializing_if = "is_default")]
    pub mac_icon: MacIcon,
    /// Keys this version doesn't know (a newer version's, a hand edit's):
    /// kept, and saved back as they were.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

impl Default for Server {
    fn default() -> Self {
        Server { bind: "127.0.0.1".into(), port: 8080, auto_start: false, allowed_origins: vec![], interfaces: BTreeMap::new(), trp_api: String::new(), auth: Auth::default(), tls: None, hostname: String::new(), advertise: true, name: String::new(), mac_icon: MacIcon::default(), other: BTreeMap::new() }
    }
}

/// HTTPS: a certificate (its chain, leaf first) and its private key, PEM
/// files, each absolute, `~/…` or relative to the config file's folder
/// (`tailscale cert`'s, Let's Encrypt's `fullchain.pem` and `privkey.pem`, mkcert's).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Tls {
    pub cert: String,
    pub key: String,
    /// Tell browsers to come back over HTTPS alone, for a year
    /// (`Strict-Transport-Security`): every port of this host name, other
    /// programs' plain HTTP on it too, so off unless set.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hsts: bool,
}

impl Tls {
    /// Where its certificate and key are, for the config at `config_path`.
    pub fn paths(&self, config_path: &Path) -> (PathBuf, PathBuf) {
        let at = |f: &str| {
            let f = f.trim();
            match f.strip_prefix("~/") {
                Some(rest) => home().join(rest),
                None if Path::new(f).is_absolute() => PathBuf::from(f),
                None => config_path.parent().unwrap_or(Path::new(".")).join(f),
            }
        };
        (at(&self.cert), at(&self.key))
    }
}

/// Signing in to the API: the people and programs who may, each with a role
/// and what they sign in with (an access token, passkeys). Enabled, a request
/// gets the lower of its port's access and its user's role (`anonymous`
/// without one; none: it must sign in); off, its port's alone.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Auth {
    pub enabled: bool,
    /// What a request without a user may do (control would be the same as off).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anonymous: Option<ApiAccess>,
    /// Who may sign in, by name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub users: BTreeMap<String, AuthUser>,
    /// Signed in by a reverse proxy in front, which says who in a header: off unless set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy: Option<AuthProxy>,
}

/// A reverse proxy that signs people in itself (Authelia, Authentik,
/// oauth2-proxy, `tailscale serve`) and says who in `header`: believed from
/// the addresses in `from` alone. Or Cloudflare Access (`cloudflare`): who
/// its signed token says, wherever the request comes from (the signature is
/// the proof; `from` and `header` aren't used). The name it gives is the
/// recorder's user of that name (or the one `users` maps it to), with their
/// role; a name that's no user here gets `other` (none: not signed in).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct AuthProxy {
    /// The proxy's addresses: IPs or CIDR blocks ("127.0.0.1", "10.0.0.0/8", "fd7a:115c:a1e0::/48").
    pub from: Vec<String>,
    pub header: String,
    /// Cloudflare Access in front: its token (`Cf-Access-Jwt-Assertion`), checked, says who.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cloudflare: Option<AuthCloudflare>,
    /// The proxy's names for recorder users, where they differ ("luke@example.com": "luke").
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub users: BTreeMap<String, String>,
    /// What a name that's no user here may do (control is refused).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other: Option<ApiAccess>,
}

impl Default for AuthProxy {
    fn default() -> Self {
        AuthProxy { from: vec![], header: "Remote-User".into(), cloudflare: None, users: BTreeMap::new(), other: None }
    }
}

/// Cloudflare Access's application in front: its team (the name, or
/// `https://<team>.cloudflareaccess.com`), whose keys sign its tokens, and the
/// application's Audience (AUD) tag, which its tokens are for.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct AuthCloudflare {
    pub team: String,
    pub aud: String,
}

impl AuthCloudflare {
    /// The team's URL, its tokens' issuer (`https://<team>.cloudflareaccess.com`), if `team` is a team name (or that URL).
    pub fn issuer(&self) -> Option<String> {
        let t = self.team.trim().to_ascii_lowercase();
        let t = t.trim_end_matches('/');
        let name = match t.strip_prefix("https://") {
            Some(host) => host.strip_suffix(".cloudflareaccess.com")?,
            None => t,
        };
        // (A DNS label: letters, digits and hyphens, not at either end.)
        let label = !name.is_empty() && name.len() <= 63 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') && !name.starts_with('-') && !name.ends_with('-');
        label.then(|| format!("https://{name}.cloudflareaccess.com"))
    }

    /// Why it can't be so, if it can't: a team that's no team name, or no Audience tag.
    fn problem(&self) -> Option<String> {
        if self.issuer().is_none() {
            return Some(format!("Cloudflare's team \"{}\" isn't a team name (the part before .cloudflareaccess.com, or that URL).", self.team.trim()));
        }
        if self.aud.trim().is_empty() || self.aud.trim().chars().any(char::is_whitespace) {
            return Some("Cloudflare needs the application's Audience (AUD) tag: its tokens are checked for it.".into());
        }
        None
    }
}

impl AuthProxy {
    /// Whether `ip` is one of the proxy's addresses (an IPv4 address as IPv6, `::ffff:a.b.c.d`, as itself).
    pub fn trusts(&self, ip: std::net::IpAddr) -> bool {
        self.from.iter().filter_map(|n| net(n).ok()).any(|(base, bits)| in_net(ip.to_canonical(), base, bits))
    }

    /// Why it can't be so, if it can't: Cloudflare's set as it can't be; else no addresses, one that isn't or a
    /// block of every address (`0.0.0.0/0`, `::/0`), a header that's no header name; or control for anyone.
    /// (One that can't be so, written into the config by hand, signs nobody in.)
    pub fn problem(&self) -> Option<String> {
        if self.other == Some(ApiAccess::Control) {
            return Some("Control access for whoever the proxy lets in is the same as signing in turned off: give others listen access or none.".into());
        }
        if let Some(cf) = &self.cloudflare {
            return cf.problem();
        }
        if self.from.is_empty() {
            return Some("The proxy needs its addresses (proxy from): the header is believed from them alone.".into());
        }
        if let Some(e) = self.from.iter().find_map(|n| net(n).err()) {
            return Some(format!("The proxy's addresses: {e}"));
        }
        // (Every address: anyone who sends the header is whoever it names.)
        if let Some(n) = self.from.iter().find(|n| net(n).is_ok_and(|(_, bits)| bits == 0)) {
            return Some(format!("The proxy's addresses: \"{}\" is every address, so anyone could say who they are: the same as signing in turned off.", n.trim()));
        }
        // (RFC 9110's token characters.)
        if self.header.is_empty() || !self.header.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)) {
            return Some(format!("The proxy's header \"{}\" isn't a header name (Remote-User, X-Forwarded-User…).", self.header));
        }
        None
    }
}

/// An address or CIDR block ("10.0.0.0/8", "::1"): its address and how many bits of it count, or why it isn't one.
fn net(s: &str) -> Result<(std::net::IpAddr, u8), String> {
    let s = s.trim();
    let (ip, bits) = match s.split_once('/') {
        Some((ip, bits)) => (ip, Some(bits)),
        None => (s, None),
    };
    let ip = ip.parse::<std::net::IpAddr>().map_err(|_| format!("\"{s}\" isn't an IP address or CIDR block (\"127.0.0.1\", \"10.0.0.0/8\", \"fd7a:115c:a1e0::/48\")."))?.to_canonical();
    let max = if ip.is_ipv4() { 32 } else { 128 };
    match bits {
        None => Ok((ip, max)),
        Some(b) => b.parse::<u8>().ok().filter(|b| *b <= max).map(|b| (ip, b)).ok_or_else(|| format!("\"{s}\": a block's bits are 0 to {max}.")),
    }
}

/// Whether `ip` is in the block of `base`'s first `bits` bits.
fn in_net(ip: std::net::IpAddr, base: std::net::IpAddr, bits: u8) -> bool {
    use std::net::IpAddr::{V4, V6};
    let keep = |width: u32| if bits == 0 { 0 } else { u128::MAX << (width - bits as u32) };
    match (ip, base) {
        (V4(a), V4(b)) => (u32::from(a) as u128 ^ u32::from(b) as u128) & keep(32) & u32::MAX as u128 == 0,
        (V6(a), V6(b)) => (u128::from(a) ^ u128::from(b)) & keep(128) == 0,
        _ => false,
    }
}

/// Someone (or a program) who may sign in: what they may do, and what they
/// sign in with. With neither a token nor a passkey they can't sign in (yet).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AuthUser {
    pub access: ApiAccess,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<AuthToken>,
    /// Their passkeys, each a device (or password manager) of theirs: added
    /// by them, signed in, from a browser.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub passkeys: Vec<AuthPasskey>,
}

/// An access token: its secret's SHA-256 (hex), never the secret.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AuthToken {
    pub hash: String,
    /// When it was made, Unix s.
    #[serde(default)]
    pub created: i64,
}

/// A passkey: what it's called, when it was added, its credential id
/// (base64url) and `key`, WebAuthn's record of it (webauthn-rs's `Passkey`,
/// as it serializes: its public key, counter and flags; nothing secret), which
/// the recorder alone reads, as it was added (its count of sign-ins since is
/// kept beside the config, not here: signing in changes no config).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AuthPasskey {
    pub name: String,
    /// When it was added, Unix s.
    #[serde(default)]
    pub created: i64,
    pub id: String,
    pub key: serde_json::Value,
}

impl AuthUser {
    /// Whether they have anything to sign in with: a token or a passkey.
    pub fn can_sign_in(&self) -> bool {
        self.token.is_some() || !self.passkeys.is_empty()
    }
}

impl Auth {
    /// Why it can't be so, if it can't: a proxy set as it can't be (on or
    /// off); enabled, someone must still be able to turn it off again (a
    /// control user who can sign in, or whom the proxy can name), and
    /// anonymous control is off. (Locked out all the same, the proxy gone
    /// wrong: `trunk-pro access off` on the recorder's computer.)
    pub fn problem(&self) -> Option<String> {
        if let Some(why) = self.proxy.as_ref().and_then(AuthProxy::problem) {
            return Some(why);
        }
        if !self.enabled {
            return None;
        }
        if self.anonymous == Some(ApiAccess::Control) {
            return Some("Anonymous control access is the same as signing in turned off: give anonymous listen access or none.".into());
        }
        if !self.users.values().any(|u| u.access == ApiAccess::Control && (u.can_sign_in() || self.proxy.is_some())) {
            return Some("Signing in needs a user with control access and an access token (or a passkey, or a proxy that signs them in) first, or nobody could turn it off again.".into());
        }
        None
    }

    /// Who the proxy's name `asserted` is here, and what they may do: the
    /// user it's mapped to (`proxy.users`), else the user of that name, with
    /// their role; else, by its own name, `proxy.other`'s. None: no proxy, or
    /// nothing for them.
    pub fn proxied(&self, asserted: &str) -> Option<(String, ApiAccess)> {
        let p = self.proxy.as_ref()?;
        let name = p.users.get(asserted).map_or(asserted, String::as_str);
        match self.users.get(name) {
            Some(u) => Some((name.to_string(), u.access)),
            None => Some((asserted.to_string(), p.other?)),
        }
    }
}

impl Server {
    /// "https" with `tls` set, else "http": its interfaces' URLs.
    pub fn scheme(&self) -> &'static str {
        if self.tls.is_some() { "https" } else { "http" }
    }

    /// `hostname` as a host name is compared (trimmed, lowercase, no final dot, no port), if set.
    pub fn host(&self) -> Option<String> {
        let (name, _) = self.hostname_parts();
        let h = name.trim_end_matches('.').to_ascii_lowercase();
        (!h.is_empty()).then_some(h)
    }

    /// The port written in `hostname` ("radio.example.com:8443": where the
    /// dashboard is reached, a proxy's port in front), if one is.
    pub fn host_port(&self) -> Option<u16> {
        self.hostname_parts().1
    }

    /// Where the dashboard is reached by `hostname`, if set: `https://<hostname>`, at the port
    /// written in it, else `port` when the recorder serves HTTPS itself (`tls`), else 443 (a
    /// proxy or tunnel in front serves the HTTPS); no port written when it's 443.
    pub fn hostname_url(&self, port: u16, tls: bool) -> Option<String> {
        let name = self.host()?;
        Some(match self.host_port().unwrap_or(if tls { port } else { 443 }) {
            443 => format!("https://{name}"),
            p => format!("https://{name}:{p}"),
        })
    }

    fn hostname_parts(&self) -> (&str, Option<u16>) {
        let h = self.hostname.trim();
        match h.rsplit_once(':') {
            Some((name, port)) => match port.parse::<u16>() {
                Ok(p) if p > 0 => (name, Some(p)),
                _ => (name, None),
            },
            None => (h, None),
        }
    }

    /// The address a `bind` (`server.bind`, `--bind`) names: an IPv4 address, or an IPv6 one with
    /// or without its brackets (`::`, `[::]`); None for anything else (a host name, a port).
    pub fn bind_ip(bind: &str) -> Option<std::net::IpAddr> {
        let b = bind.trim();
        let b = b.strip_prefix('[').and_then(|v6| v6.strip_suffix(']')).filter(|v6| v6.contains(':')).unwrap_or(b);
        b.parse().ok()
    }

    /// The host name of the URLs its ports are at, when it listens on `bind`:
    /// `hostname`, else localhost for all addresses or the loopback one, else
    /// the address.
    pub fn url_host(&self, bind: &str) -> String {
        match Server::bind_ip(bind) {
            _ if self.host().is_some() => self.host().unwrap_or_default(),
            Some(ip) if ip.is_unspecified() || ip.is_loopback() => "localhost".into(),
            Some(std::net::IpAddr::V6(ip)) => format!("[{ip}]"),
            _ => bind.trim().to_string(),
        }
    }

    /// The trunkrecorder.pro API's base URL (no trailing slash).
    pub fn trp_api_base(&self) -> &str {
        let t = self.trp_api.trim().trim_end_matches('/');
        if t.is_empty() { "https://trunkrecorder.pro" } else { t }
    }

    /// The first port above the built-in interface's that nothing in the
    /// config uses (nor `taken`).
    pub fn free_port(&self, taken: &[u16]) -> u16 {
        let used = |p: u16| p == self.port || taken.contains(&p) || self.interfaces.values().any(|i| i.port == p);
        (self.port.saturating_add(1)..=u16::MAX).chain(1024..self.port).find(|p| !used(*p)).unwrap_or(0)
    }

    /// Give each interface without a port (0: one written by hand, or from
    /// before ports) the next free one.
    pub fn assign_ports(&mut self) {
        let ids: Vec<String> = self.interfaces.iter().filter(|(_, i)| i.port == 0).map(|(id, _)| id.clone()).collect();
        for id in ids {
            let p = self.free_port(&[]);
            self.interfaces.get_mut(&id).unwrap().port = p;
        }
    }

    /// Why interface `id` can't be served as the config has it, if it can't
    /// (its id, or its port: the built-in one's, or another's before it).
    pub fn interface_problem(&self, id: &str) -> Option<String> {
        let i = self.interfaces.get(id)?;
        if !Interface::valid_id(id) {
            return Some(format!("\"{id}\" can't be an interface's id: use lowercase letters, digits and -."));
        }
        if i.port == 0 {
            return Some("It needs a port.".into());
        }
        if i.port == self.port {
            return Some(format!("Port {} is the built-in interface's.", i.port));
        }
        if let Some((other, _)) = self.interfaces.iter().find(|(o, x)| x.port == i.port && x.enabled && o.as_str() < id) {
            return Some(format!("Port {} is {other}'s too.", i.port));
        }
        None
    }
}

/// An interface served besides the built-in one: its own web page (static
/// files, run in the browser), on a port of its own. The recorder's API is
/// served beside it, so the page reaches it at `/api/` as it would on the
/// built-in interface's port, with what `access` allows.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Interface {
    /// Its port (0: the next free one is given it on load).
    pub port: u16,
    /// Served (false: kept, but not served).
    pub enabled: bool,
    /// What the page may do through the API.
    pub access: ApiAccess,
    /// A folder of the user's own, absolute, `~/…` or relative to the config
    /// file's folder; empty: the copy installed from the store.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
}

impl Default for Interface {
    fn default() -> Self {
        Interface { port: 0, enabled: true, access: ApiAccess::Listen, path: String::new() }
    }
}

impl Interface {
    /// An id is its folder's name too: lowercase letters, digits and -.
    pub fn valid_id(id: &str) -> bool {
        !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') && !id.starts_with('-')
    }
}

choice! {
    /// What a page may do with the recorder's API.
    #[derive(PartialOrd, Ord)]
    pub enum ApiAccess {
        /// See what the recorder does and play its calls, live and recorded;
        /// change nothing. Its settings for plugins and keys aren't shown.
        #[default]
        Listen = "listen",
        /// Everything the built-in interface can do: change the config, start
        /// and stop, install plugins, quit.
        Control = "control",
    }
}

/// A new RTL-SDR's gain, dB. Higher gains overload the front end near
/// strong transmitters without clipping the ADC: on an 858 MHz simulcast
/// system 38.6 dB gave ~3x the FEC errors (and 5 % repeated voice frames)
/// that 23–28 dB did.
pub const RTL_DEFAULT_GAIN_DB: f64 = 25.4;

/// A system calls can come from ([`Config::call_systems`]).
#[derive(Clone, Copy, Debug)]
pub struct CallSystem<'a> {
    /// The number its calls carry (`Call::system`).
    pub index: u16,
    /// Its number in the config: what's kept of it goes by.
    pub id: SystemId,
    pub short_name: &'a str,
    /// Which kind of system it is.
    pub kind: trunk_recorder_plugin::SystemKind,
    /// Its own recording rules (over the config's).
    pub recording: &'a RecordingOverride,
    /// Its plugin settings, by plugin id, then by copy.
    pub plugins: &'a SystemPlugins,
    /// How long plugins wait for its calls.
    pub plugin_delays: &'a [DelayRule],
}

/// Where a set of encryption keys comes from (see [`crate::keys`]). Only file
/// names: the keys themselves are never in the config.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct KeySource {
    /// A keys file (JSON) or a KFDtool key container (`.ekc`), absolute or
    /// relative to the config file's folder; which, is read from the file.
    pub file: String,
    /// A container's password, in a file of its own. Empty: none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub password_file: String,
    /// Keys this version doesn't know (a newer version's, a hand edit's):
    /// kept, and saved back as they were.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

/// A key source as [`Config::load_keys`] read it, and the systems that use it.
pub struct LoadedKeys {
    pub name: String,
    pub systems: Vec<String>,
    /// None: a container with no `passwordFile`, not unlocked yet (see [`Config::lockable`]).
    pub ring: Option<std::sync::Arc<trunk_core::p25::crypt::Keyring>>,
    /// Container keys left out, as "name (reason)" (never a key).
    pub skipped: Vec<String>,
}

/// The config's shape this recorder reads and writes (`configVersion`). Raise it when the shape
/// changes so an older recorder would misread a config (not for a key added that's off by
/// default): a config of a newer shape is refused, saying so, rather than read wrong, and
/// [`crate::migrate`] can tell an older one by it. 1: plugins' copies (`copies`, a system's
/// settings by copy number).
pub const CONFIG_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Its shape ([`CONFIG_VERSION`]): always this recorder's once read, so saved as that.
    pub config_version: u32,
    pub sources: Vec<Source>,
    /// The trunked systems, each with its sites.
    pub systems: Vec<System>,
    /// The conventional systems (numbered after the trunked ones: [`Config::call_systems`]).
    pub conventional: Vec<Conventional>,
    /// The next system id to give ([`Config::assign_system_ids`]): above every
    /// one given, so a removed system's id is never given again.
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub next_system_id: u32,
    /// The next site id to give, as [`Config::next_system_id`] (any system's sites).
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub next_site_id: u32,
    /// The next source id to give, as [`Config::next_system_id`] (a removed source's is never given again).
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub next_source_id: u32,
    pub recording: Recording,
    pub server: Server,
    /// The plugins, by id: on or off, and their settings for the whole recorder.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub plugins: BTreeMap<String, PluginSetup>,
    /// How long plugins wait for calls, for every system ([`DelayRule`]);
    /// a system's own come first.
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::retired::list")]
    pub plugin_delays: Vec<DelayRule>,
    /// Encryption key sources, by name; a system names one in its `keys`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub keys: BTreeMap<String, KeySource>,
    /// The log: how much, where to, and how lines read.
    pub log: LogSettings,
    /// What's kept on disk beside the config (desktop app): the call store.
    pub storage: StorageSettings,
    /// The dashboard's watch on the computer (desktop app).
    pub monitor: MonitorSettings,
    /// Find signals while recording ([`trunk_core::finder`]): transmissions on frequencies that aren't set
    /// up are named and listed ([`crate::found`]). Off, nothing of it runs. Takes effect at once.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub find_signals: bool,
    /// Rules that record what the radios receive when something happens (desktop app).
    #[serde(skip_serializing_if = "Diagnostics::is_empty")]
    pub diagnostics: Diagnostics,
    /// Keys this version doesn't know (a newer version's, a hand edit's):
    /// kept, and saved back as they were.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
    /// What reading it changed (an older config upgraded: [`crate::migrate`]), to log.
    #[serde(skip)]
    pub notes: Vec<String>,
    /// Reading it gave a system its id ([`Config::assign_system_ids`]): to
    /// be saved, so the ids stay the same from here on.
    #[serde(skip)]
    pub numbered: bool,
    /// The systems' ids given since it was read ([`Config::keep_ids_from`] may number them again).
    #[serde(skip)]
    pub fresh: Vec<u32>,
}

/// The log (desktop app), with Trunk Recorder's options: `logLevel`,
/// `consoleLog`, `logFile`, `logDir`, `syslogFriendly`, `logColor`,
/// `frequencyFormat`, `talkgroupDisplayFormat`, `statusAsString`,
/// `controlWarnRate` — and `syslog`, the system log too.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct LogSettings {
    pub level: crate::log::Level,
    /// To the console (stderr).
    pub console: bool,
    /// To files in `dir`: a new one each day and at 100 MB, as Trunk Recorder names them.
    pub file: bool,
    /// Absolute, or relative to the config file's folder; empty = `logs` there.
    pub dir: String,
    /// One file, `trunk-pro.log`, appended to and never rotated here (for
    /// logrotate: SIGHUP reopens it).
    pub syslog_friendly: bool,
    /// To the system log too (syslog; Linux and macOS).
    pub syslog: bool,
    /// ANSI colour.
    pub color: LogColor,
    pub frequency_format: crate::log::FrequencyFormat,
    pub talkgroup_display_format: crate::log::TalkgroupFormat,
    pub status_as_string: bool,
    /// A control channel decoding fewer messages a second than this is
    /// logged as an error; −1 logs the rate always.
    pub control_warn_rate_per_s: f64,
    /// Keys this version doesn't know (a newer version's, a hand edit's):
    /// kept, and saved back as they were.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

impl Default for LogSettings {
    fn default() -> Self {
        LogSettings {
            other: BTreeMap::new(),
            level: crate::log::Level::Info,
            console: true,
            file: false,
            dir: String::new(),
            syslog_friendly: false,
            syslog: false,
            color: LogColor::Auto,
            frequency_format: Default::default(),
            talkgroup_display_format: Default::default(),
            status_as_string: true,
            control_warn_rate_per_s: 10.0,
        }
    }
}

impl LogSettings {
    pub fn format(&self) -> crate::log::Format {
        crate::log::Format { frequency: self.frequency_format, talkgroup: self.talkgroup_display_format, status_as_string: self.status_as_string }
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            config_version: CONFIG_VERSION,
            other: BTreeMap::new(),
            sources: vec![Source { id: SourceId(0), kind: SourceKind::Rtlsdr { device_index: None, address: String::new(), bias_tee: false, serial: String::new(), gain_db: RTL_DEFAULT_GAIN_DB, agc: false, buf_len: 0, buffers: 0 }, center_hz: 0.0, rate_hz: 2_400_000.0, ppm: 0.0, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, name: String::new() }],
            systems: vec![],
            conventional: vec![],
            next_system_id: 0,
            next_site_id: 0,
            next_source_id: 0,
            recording: Recording::default(),
            server: Server::default(),
            plugins: BTreeMap::new(),
            plugin_delays: vec![],
            keys: BTreeMap::new(),
            log: LogSettings::default(),
            storage: StorageSettings::default(),
            find_signals: false,
            diagnostics: Diagnostics::default(),
            monitor: MonitorSettings::default(),
            notes: vec![],
            numbered: false,
            fresh: Vec::new(),
        }
    }
}

/// The store: what the recorder keeps (the call index, talkgroups, talker
/// aliases, the radio registry, the dashboard's history…), in a database
/// always (research/storage-redesign.md). The recordings and their `.json`
/// files are the calls' truth; the store mirrors them.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct StorageSettings {
    /// Which database: `sqlite` (a file beside the config: a Pi to a
    /// mid-size server) or `postgres` (a database server: years of history,
    /// the operator's backups and replication).
    pub backend: StorageBackend,
    /// Write as little as can be (an SD card): no call index (the call list
    /// is the recent calls), the dashboard's history by the hour only, and a
    /// commit an hour. Everything else is kept as ever.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub low_write: bool,
    /// PostgreSQL's connection string (`postgres://user:password@host/db`, or
    /// `host=… user=… dbname=…`); one recorder per database or schema for now.
    pub url: String,
    /// Days of calls the store indexes; 0 keeps them all. The calls' files on
    /// disk aren't touched.
    pub retention_days: u32,
    /// Seconds between the store's commits under load ([`limits::COMMIT_SECONDS`]
    /// bounds it). Each commit writes whole pages, so longer is gentler on
    /// flash: a page many calls change is written once per commit.
    pub commit_seconds: u32,
    /// Days of the dashboard's history kept, as hours; 0 keeps it all.
    pub stats_days: u32,
    /// Index each call by its radios, for a radio's call list (the Radio
    /// page, `callsQuery`/`/api/v1/calls`/plugins asking by `unit`), so it
    /// pages back as far as the store keeps calls; off, a radio's list is
    /// its recent calls. Most of what the call index writes on a busy
    /// system (on the Pi's eMMC, a call a second: 1.6 GB a day with it, 0.8
    /// without; `db::tests::day_write_budget`).
    pub radio_index: bool,
    /// Radios the radio registry keeps a system: past it, the least
    /// recently heard go (talkgroups a quarter as many, 5,000 at least).
    /// It's held in memory: about 2 kB a radio. 0: no cap (`registry_days`
    /// alone bounds it).
    pub registry_radios: u32,
    /// Days a talkgroup, radio or pair the registry hasn't heard is kept;
    /// 0 keeps it however old.
    pub registry_days: u32,
    /// Index each call by its talkgroup, for a talkgroup's call list (the
    /// same, asking by `talkgroup`); off, a talkgroup's list is its recent
    /// calls. About a third as costly as the radio index.
    pub talkgroup_index: bool,
    /// Keep where each talkgroup and radio is heard, for a system of several
    /// sites (a talkgroup's Sites card, its most active site): a little more
    /// of the registry written each time a talkgroup is heard. Off under
    /// `low_write` ([`StorageSettings::keeps_sites`]).
    pub site_activity: bool,
}

impl StorageSettings {
    /// Whether the registry keeps where talkgroups and radios are heard (a system of several sites).
    pub fn keeps_sites(&self) -> bool {
        self.site_activity && !self.low_write
    }

    /// Which of these settings, saved since the store opened with `opened` (at the
    /// app's start), wait for the app's next start: the store and the dashboard's
    /// history read them only when it starts. The registry's limits apply at once
    /// (the registry takes them with each config), and `siteActivity` at the next
    /// recording Start ([`Config::live_parts`]). The URL counts only for PostgreSQL.
    pub fn waits_for_app_start(&self, opened: &StorageSettings) -> Vec<StoreSetting> {
        let url = self.backend == StorageBackend::Postgres && self.url != opened.url;
        [
            (StoreSetting::Backend, self.backend != opened.backend),
            (StoreSetting::Url, url),
            (StoreSetting::LowWrite, self.low_write != opened.low_write),
            (StoreSetting::RadioIndex, self.radio_index != opened.radio_index),
            (StoreSetting::TalkgroupIndex, self.talkgroup_index != opened.talkgroup_index),
            (StoreSetting::CommitSeconds, self.commit_seconds != opened.commit_seconds),
            (StoreSetting::RetentionDays, self.retention_days != opened.retention_days),
            (StoreSetting::StatsDays, self.stats_days != opened.stats_days),
        ]
        .into_iter()
        .filter_map(|(s, changed)| changed.then_some(s))
        .collect()
    }
}

/// A storage setting read only when the app starts, by its config key
/// ([`StorageSettings::waits_for_app_start`]).
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum StoreSetting {
    Backend,
    Url,
    LowWrite,
    RadioIndex,
    TalkgroupIndex,
    CommitSeconds,
    RetentionDays,
    StatsDays,
}

impl Default for StorageSettings {
    fn default() -> Self {
        StorageSettings { backend: StorageBackend::Sqlite, low_write: false, url: String::new(), retention_days: 120, commit_seconds: 300, stats_days: 365, radio_index: true, talkgroup_index: true, site_activity: true, registry_radios: 20_000, registry_days: 365 }
    }
}

/// Which store keeps the call index ([`StorageSettings::backend`]).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum StorageBackend {
    #[default]
    Sqlite,
    Postgres,
}

/// What the dashboard watches on the computer.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct MonitorSettings {
    /// Hosts to check the network reaches (`host:port`, a TCP connect every
    /// `check_every_s`): the connection's history. Empty (the default): none,
    /// and the dashboard goes by the services the plugins report. Applies at once.
    pub check_hosts: Vec<String>,
    /// How often each of `check_hosts` is tried, s (5 at least).
    pub check_every_s: u64,
    /// Off: neither `check_hosts` nor the time server are asked, whatever's
    /// set (the dashboard's Network switch). Applies at once.
    pub network_checks: bool,
    /// The time server asked how far off the clock is (SNTP, every 15
    /// minutes; a name or address, port 123 unless given). It only measures:
    /// the operating system's time service keeps the clock. Empty: not asked.
    /// Applies at once.
    pub time_server: String,
    /// The clock off by this much or more, ms: a warning, and calls marked
    /// `clock_off` (a problem at 5 s, or 4 times this). Applies at once.
    pub clock_warn_ms: f64,
    /// Ask GitHub once a day for the app's latest release: the dashboard
    /// says when there's a newer one. Applies at once.
    pub check_updates: bool,
}

impl Default for MonitorSettings {
    fn default() -> Self {
        MonitorSettings { check_hosts: Vec::new(), check_every_s: 15, network_checks: true, time_server: "pool.ntp.org".into(), clock_warn_ms: 250.0, check_updates: true }
    }
}

impl MonitorSettings {
    /// The hosts to check now and how often: none while the checks are off.
    pub fn checks(&self) -> (Vec<String>, std::time::Duration) {
        let hosts = if self.network_checks { self.check_hosts.iter().map(|h| h.trim().to_string()).filter(|h| !h.is_empty()).collect() } else { Vec::new() };
        (hosts, std::time::Duration::from_secs(self.check_every_s.max(5)))
    }

    /// The time server to ask now: none while the checks are off.
    pub fn time_server(&self) -> Option<String> {
        Some(self.time_server.trim().to_string()).filter(|s| self.network_checks && !s.is_empty())
    }
}

/// The user's home folder.
pub fn home() -> PathBuf {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// `~/Library/Application Support/trunk-pro`, `%APPDATA%\trunk-pro`, or
/// `$XDG_CONFIG_HOME/trunk-pro` (`~/.config/trunk-pro`).
pub fn config_dir() -> PathBuf {
    if cfg!(target_os = "macos") {
        home().join("Library/Application Support/trunk-pro")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(home).join("trunk-pro")
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config")).join("trunk-pro")
    }
}

pub fn default_capture_dir() -> PathBuf {
    // (The browser build has no home folder, and writes no folder: the default stays as said.)
    if cfg!(target_arch = "wasm32") {
        return PathBuf::from("~/TrunkRecorderPro");
    }
    home().join("TrunkRecorderPro")
}

/// Why `path` can't be a folder the recorder writes to, or none. It must be a full path
/// (`/data/recordings`, `C:\Recordings`, `\\server\share`), or the home folder's (`~/…`, which a
/// config the recorder reads expands): not one relative to wherever the recorder was started,
/// which a plugin, run in a folder of its own, would read as somewhere else (#211). Judged the
/// same on every platform: Setup runs it in the browser.
pub fn folder_problem(path: &str) -> Option<String> {
    let p = path.trim();
    if p.is_empty() {
        return Some("Choose a folder.".into());
    }
    let b = p.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/');
    let full = drive || p.starts_with('/') || p.starts_with('\\') || p == "~" || p.starts_with("~/") || p.starts_with("~\\");
    (!full).then(|| format!("\"{p}\" isn't a full path: give one such as /data/recordings or ~/TrunkRecorderPro, not one that depends on the folder the recorder is started from."))
}

/// `~` or `~/…` as the home folder's own path (the recorder's: a config it reads).
fn expand_home(path: &mut String) {
    let p = path.trim();
    let rest = if p == "~" { Some("") } else { p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) };
    if let Some(rest) = rest {
        *path = if rest.is_empty() { home() } else { home().join(rest) }.display().to_string();
    }
}

/// A source's `type` names its kind (the tag of [`Source`]), read in any case
/// as the other closed choices are (`"RTLSDR"` is `"rtlsdr"`).
fn source_types(v: &mut serde_json::Value) {
    for s in v.get_mut("sources").and_then(serde_json::Value::as_array_mut).into_iter().flatten() {
        let Some(t) = s.get_mut("type") else { continue };
        if let Some(info) = t.as_str().and_then(SourceInfo::of) {
            *t = info.key.into();
        }
    }
}

impl Config {
    /// A call sign heard on the air on `freq_hz` (Motorola's base station
    /// ID: what a control channel says of a channel, or a voice channel of
    /// itself), into system `short_name`'s (trunked or conventional)
    /// [`FccLicenses`]: over a lookup's or another heard there, never over
    /// the user's. Whether it changed.
    /// The directory's answer to a share of system `short_name`: its ID and
    /// version there, when, and its sites' IDs (`site_ids`, in the order of
    /// the share's sites, named `site_names`). Whether the config changed.
    /// Link system `short_name` (and its sites, by name) to the directory's
    /// records, as a share's answer named them. True when that changed the
    /// config: only a first share, or a site new to the directory, does.
    pub fn link_shared(&mut self, short_name: &str, id: &str, site_names: &[String], site_ids: &[String]) -> bool {
        let Some(sys) = self.systems.iter_mut().find(|s| s.short_name == short_name) else { return false };
        let before = sys.clone();
        sys.directory = Some(DirectoryLink { id: id.to_string() });
        for (name, sid) in site_names.iter().zip(site_ids) {
            let names: Vec<String> = sys.sites.iter().map(|t| sys.site_name(t).to_string()).collect();
            if let Some(k) = names.iter().position(|n| n == name) {
                sys.sites[k].directory_id = sid.clone();
            }
        }
        *sys != before
    }

    pub fn learn_call_sign(&mut self, short_name: &str, freq_hz: f64, call_sign: &str) -> bool {
        if !plausible_call_sign(call_sign) || freq_hz <= 0.0 {
            return false;
        }
        let fcc = match self.systems.iter_mut().find(|s| s.short_name == short_name) {
            Some(s) => &mut s.fcc,
            None => match self.conventional.iter_mut().find(|c| c.short_name == short_name) {
                Some(c) => &mut c.fcc,
                None => return false,
            },
        };
        let e = fcc.entry(fcc_key(freq_hz)).or_default();
        if (e.from == FccFrom::User && !e.call_sign.is_empty()) || (e.from == FccFrom::Air && e.call_sign == call_sign) {
            return false;
        }
        // A lookup's name is the heard call sign's only when it named the same one.
        let name = if e.call_sign == call_sign { std::mem::take(&mut e.name) } else { String::new() };
        *e = FccLicense { call_sign: call_sign.to_string(), name, from: FccFrom::Air };
        true
    }

    /// The config at `path`, with a linked channel file read in; the
    /// defaults when there's no file yet. A file that isn't a config is an
    /// error, not the defaults (which would be saved over it).
    pub fn load(path: &Path) -> Result<Config, String> {
        // An older config's talkgroup files and unit names are written beside it first:
        // whoever reads it (the desktop app, its command lines) then saves it without them.
        crate::migrate::move_files_out(path).map_err(|e| format!("{}: couldn't move its talkgroup files or unit names out of it ({e})", path.display()))?;
        let mut c: Config = match std::fs::read_to_string(path) {
            Ok(s) => Config::from_json(&s).map_err(|e| format!("{}: not a config this version reads ({e})", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Config::default(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        c.numbered |= c.assign_system_ids();
        c.load_channel_files(path);
        c.server.assign_ports();
        Ok(c)
    }

    /// A config from its JSON, an older one upgraded ([`crate::migrate`];
    /// what that changed is in [`Config::notes`]).
    pub fn from_json(s: &str) -> Result<Config, serde_json::Error> {
        Config::from_value(serde_json::from_str(s)?)
    }

    /// [`Config::from_json`], from its JSON value.
    pub fn from_value(mut v: serde_json::Value) -> Result<Config, serde_json::Error> {
        let version = v.get("configVersion").and_then(serde_json::Value::as_u64).unwrap_or(0);
        if version > CONFIG_VERSION as u64 {
            return Err(serde::de::Error::custom(format!(
                "it was saved by a newer Trunk Recorder Pro (config version {version}; this one reads up to {CONFIG_VERSION}). Update Trunk Recorder Pro to use it."
            )));
        }
        let notes = crate::migrate::config(&mut v);
        source_types(&mut v);
        let mut c: Config = serde_json::from_value(v)?;
        c.config_version = CONFIG_VERSION;
        c.notes = notes;
        c.numbered = c.assign_system_ids();
        if !cfg!(target_arch = "wasm32") {
            expand_home(&mut c.recording.capture_dir);
            expand_home(&mut c.diagnostics.capture_dir);
        }
        Ok(c)
    }

    /// Give every system (trunked and conventional) without an id the next
    /// one, and a second with the same id one of its own; [`Config::next_system_id`]
    /// stays above them all, so an id is never given twice. Sites the same,
    /// from [`Config::next_site_id`], and sources, from [`Config::next_source_id`].
    /// Whether any was given one.
    pub fn assign_system_ids(&mut self) -> bool {
        let sources = assign_source_ids(&mut self.sources, &mut self.next_source_id);
        let sites = self.assign_site_ids();
        self.assign_ids_of_systems() || sites || sources
    }

    /// Number new systems at `floor` or above, as the config becomes the one
    /// running: ids under it are held elsewhere (the call store keeps what it
    /// has of systems gone from the config by their ids), and a config restored
    /// from before one was removed would give that id again. Those it gave ids
    /// since it was read are numbered again from there, and new ones from here
    /// on; the ids it already had stay. Whether any changed.
    pub fn keep_ids_from(&mut self, floor: u32) -> bool {
        let fresh = std::mem::take(&mut self.fresh);
        let mut next = self.next_system_id.max(floor);
        let mut changed = next != self.next_system_id;
        for id in self.systems.iter_mut().map(|s| &mut s.id.0).chain(self.conventional.iter_mut().map(|c| &mut c.id.0)) {
            if *id < floor && fresh.contains(id) {
                *id = next;
                next += 1;
                changed = true;
            }
        }
        self.next_system_id = next;
        changed
    }

    /// The place of the source numbered `id` in `sources`.
    pub fn source_at(&self, id: SourceId) -> Option<usize> {
        source_at(&self.sources, id)
    }

    /// The id a source added now is given (the browser numbers the ones it adds as the recorder does).
    pub fn free_source_id(&self) -> SourceId {
        SourceId(free_source_id(&self.sources, self.next_source_id))
    }

    fn assign_site_ids(&mut self) -> bool {
        let given = self.systems.iter().flat_map(|s| &s.sites).map(|s| s.id.0).max().unwrap_or(0);
        let mut next = self.next_site_id.max(given + 1);
        let mut seen = std::collections::HashSet::new();
        let mut any = false;
        for id in self.systems.iter_mut().flat_map(|s| &mut s.sites).map(|s| &mut s.id.0) {
            if *id == 0 || !seen.insert(*id) {
                *id = next;
                seen.insert(next);
                next += 1;
                any = true;
            }
        }
        self.next_site_id = next;
        any
    }

    fn assign_ids_of_systems(&mut self) -> bool {
        let given = self.systems.iter().map(|s| s.id.0).chain(self.conventional.iter().map(|c| c.id.0)).max().unwrap_or(0);
        let mut next = self.next_system_id.max(given + 1);
        let mut seen = std::collections::HashSet::new();
        let mut given = false;
        for id in self.systems.iter_mut().map(|s| &mut s.id.0).chain(self.conventional.iter_mut().map(|c| &mut c.id.0)) {
            if *id == 0 || !seen.insert(*id) {
                *id = next;
                seen.insert(next);
                self.fresh.push(next);
                next += 1;
                given = true;
            }
        }
        self.next_system_id = next;
        given
    }

    /// The id of the system (trunked or conventional) named `short_name` now:
    /// how a name given from outside (the interface, a plugin) is resolved.
    pub fn id_of(&self, short_name: &str) -> Option<SystemId> {
        self.system_ids().find(|(_, n)| *n == short_name).map(|(id, _)| id)
    }

    /// Each system's id and short name (trunked, then conventional).
    pub fn system_ids(&self) -> impl Iterator<Item = (SystemId, &str)> {
        self.systems.iter().map(|s| (s.id, s.short_name.as_str())).chain(self.conventional.iter().map(|c| (c.id, c.short_name.as_str())))
    }

    /// Where each system's series go, recording or not: the one answer the dashboard reads them
    /// by (the browser through wasm; while recording, the status sends each running site's `key`
    /// too). Trunked, then conventional.
    pub fn series_keys(&self) -> Vec<SeriesKeys> {
        let trunked = self.systems.iter().map(|s| SeriesKeys {
            id: s.id,
            key: metrics::system_key(&s.short_name),
            sites: s.sites.iter().map(|y| (y.id, trunk_core::trunk::SiteKey { system: &s.short_name, site: s.site_name(y) }.stats_key())).collect(),
            channels: Vec::new(),
        });
        let conventional = self.conventional.iter().map(|c| {
            let mut seen = BTreeSet::new();
            let channels: Vec<String> = c.channels.iter().filter(|x| x.enabled).map(|x| metrics::channel_key(&c.short_name, x.freq_hz)).filter(|k| seen.insert(k.clone())).collect();
            SeriesKeys { id: c.id, key: metrics::system_key(&c.short_name), sites: Vec::new(), channels }
        });
        trunked.chain(conventional).collect()
    }

    /// System `id`'s switch (`enabled`, Setup's **Record**), trunked or conventional; None: no such system.
    pub fn system_enabled(&self, id: SystemId) -> Option<bool> {
        self.systems.iter().find(|s| s.id == id).map(|s| s.enabled).or_else(|| self.conventional.iter().find(|c| c.id == id).map(|c| c.enabled))
    }

    /// System `id`'s switch to set ([`Config::system_enabled`]); None: no such system.
    pub fn system_enabled_mut(&mut self, id: SystemId) -> Option<&mut bool> {
        match self.systems.iter_mut().find(|s| s.id == id) {
            Some(s) => Some(&mut s.enabled),
            None => self.conventional.iter_mut().find(|c| c.id == id).map(|c| &mut c.enabled),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), crate::files::Problem> {
        crate::files::make_parent(path)?;
        let mut c = self.clone();
        for v in &mut c.conventional {
            v.channel_file_status.clear();
            if !v.channel_file.is_empty() {
                // The file holds them.
                v.channels.clear();
            }
        }
        crate::files::write_atomic(path, serde_json::to_string_pretty(&c).unwrap_or_default())
    }

    /// Conventional system `k`'s linked channel file's location (relative
    /// paths from the config file's folder), or None.
    pub fn channel_file_path(&self, k: usize, config_path: &Path) -> Option<PathBuf> {
        let f = self.conventional.get(k)?.channel_file.trim();
        if f.is_empty() {
            return None;
        }
        let p = PathBuf::from(f);
        Some(if p.is_absolute() { p } else { config_path.parent().unwrap_or(Path::new(".")).join(p) })
    }

    /// Some system that records names encryption keys.
    pub fn has_keys(&self) -> bool {
        self.key_users().next().is_some()
    }

    /// Read the key sources the systems name, each once: its keys and the
    /// systems that use them, for [`crate::session::Session::set_keys`]. A
    /// source no system names isn't read. An error names the source, the
    /// file and what is wrong in it (never a key). A container with no
    /// `passwordFile` is locked: its keys are `unlocked`'s, if it has them.
    pub fn load_keys(&self, config_path: &Path, unlocked: &dyn Fn(&str) -> Option<std::sync::Arc<trunk_core::p25::crypt::Keyring>>) -> Result<Vec<LoadedKeys>, String> {
        let mut out: Vec<LoadedKeys> = Vec::new();
        for (system, name) in self.key_users() {
            if let Some(l) = out.iter_mut().find(|l| l.name == name) {
                l.systems.push(system.clone());
                continue;
            }
            let src = self.keys.get(name).ok_or_else(|| format!("{system}: no key source \"{name}\" (keys)"))?;
            let file = crate::keys::path(&src.file, config_path).ok_or_else(|| format!("Key source {name}: no file"))?;
            let (ring, skipped) = if src.password_file.trim().is_empty() && crate::keys::is_container(&file) {
                (unlocked(name), vec![])
            } else {
                let l = crate::keys::load(&file, crate::keys::path(&src.password_file, config_path).as_deref()).map_err(|e| format!("Key source {name}: {e}"))?;
                (Some(std::sync::Arc::new(l.ring)), l.skipped)
            };
            out.push(LoadedKeys { name: name.to_string(), systems: vec![system.clone()], ring, skipped });
        }
        Ok(out)
    }

    /// (A system that records, the key source it names), for each that names one.
    fn key_users(&self) -> impl Iterator<Item = (&String, &str)> {
        let trunked = self.active_systems().map(|s| (&s.short_name, s.keys.trim()));
        trunked.chain(self.active_conventional().map(|c| (&c.short_name, c.keys.trim()))).filter(|(_, k)| !k.is_empty())
    }

    /// The key sources the systems name that are unlocked from the interface (a
    /// container with no `passwordFile`): name, file (resolved), the systems.
    pub fn lockable(&self, config_path: &Path) -> Vec<(String, PathBuf, Vec<String>)> {
        let mut out: Vec<(String, PathBuf, Vec<String>)> = Vec::new();
        for (system, name) in self.key_users() {
            if let Some(l) = out.iter_mut().find(|l| l.0 == name) {
                l.2.push(system.clone());
                continue;
            }
            let Some(src) = self.keys.get(name).filter(|s| s.password_file.trim().is_empty()) else { continue };
            if let Some(file) = crate::keys::path(&src.file, config_path).filter(|f| crate::keys::is_container(f)) {
                out.push((name.to_string(), file, vec![system.clone()]));
            }
        }
        out
    }

    /// The keys files of the key sources the systems name (absolute).
    pub fn key_files(&self, config_path: &Path) -> Vec<PathBuf> {
        let named: Vec<&str> = self.key_users().map(|(_, k)| k).collect();
        self.keys.iter().filter(|(n, _)| named.contains(&n.as_str())).filter_map(|(_, s)| crate::keys::path(&s.file, config_path)).collect()
    }

    /// Read every conventional system's linked channel file (errors are in
    /// each one's `channel_file_status`).
    pub fn load_channel_files(&mut self, config_path: &Path) {
        for k in 0..self.conventional.len() {
            let _ = self.load_channel_file(k, config_path);
        }
    }

    /// Read conventional system `k`'s linked channel file into its
    /// `channels` (a no-op when none is linked). On an error the channels
    /// are left as they were; either way `channel_file_status` says what happened.
    pub fn load_channel_file(&mut self, k: usize, config_path: &Path) -> Result<(), String> {
        let path = self.channel_file_path(k, config_path);
        let Some(v) = self.conventional.get_mut(k) else { return Err(format!("No conventional system {}", k + 1)) };
        let Some(p) = path else {
            v.channel_file_status.clear();
            return Ok(());
        };
        let r = std::fs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|t| crate::channels::parse(&t));
        match r {
            Ok(parsed) => {
                let n = parsed.channels.len();
                v.channels = parsed.channels;
                v.channel_file_status = format!("{n} channel{} read.{}", if n == 1 { "" } else { "s" }, parsed.notes.iter().map(|x| format!(" {x}")).collect::<String>());
                Ok(())
            }
            Err(e) => {
                let msg = format!("Channel file {}: {e}", p.display());
                v.channel_file_status = msg.clone();
                Err(msg)
            }
        }
    }

    /// Link conventional system `k`'s channels to a CSV at `path` (created
    /// from its current list if it doesn't exist yet), or unlink with "" —
    /// the channels then stay in the config, as last read.
    pub fn link_channel_file(&mut self, k: usize, config_path: &Path, path: &str) -> Result<(), String> {
        let Some(v) = self.conventional.get_mut(k) else { return Err(format!("No conventional system {}", k + 1)) };
        let old = std::mem::replace(&mut v.channel_file, path.trim().to_string());
        let Some(p) = self.channel_file_path(k, config_path) else {
            self.conventional[k].channel_file_status.clear();
            return Ok(());
        };
        if !p.exists() {
            let made = crate::files::make_parent(&p).and_then(|_| crate::files::write(&p, crate::channels::write(&self.conventional[k].channels)));
            if let Err(e) = made {
                self.conventional[k].channel_file = old;
                return Err(format!("Couldn't create {}: {e}", p.display()));
            }
        }
        if let Err(e) = self.load_channel_file(k, config_path) {
            self.conventional[k].channel_file = old;
            return Err(e);
        }
        Ok(())
    }

    /// The conventional channels being recorded: switched on, in a system that is.
    pub fn enabled_channels(&self) -> impl Iterator<Item = &Channel> {
        self.conventional.iter().filter(|v| v.enabled).flat_map(|v| v.channels.iter().filter(|c| c.enabled))
    }

    /// The engine's conventional channels: each with its system's number,
    /// and its system's squelch unless it has its own.
    /// The conventional channels being recorded, each with its system's
    /// number ([`Config::call_systems`]).
    fn engine_channels(&self) -> Vec<ConvChannel> {
        let mut out = Vec::new();
        let first = self.active_systems().count();
        for (k, v) in self.active_conventional().enumerate() {
            let tgs = default_talkgroups(&v.channels);
            for (c, tg) in v.channels.iter().zip(tgs).filter(|(c, _)| c.enabled) {
                let mut e = c.engine_channel(tg);
                e.system = first + k;
                e.squelch_db = Some(e.squelch_db.unwrap_or(v.squelch_db));
                e.auto_squelch = v.auto_squelch;
                e.analog = v.demod.tuning(c);
                e.pins = self.pins(&c.receive_on);
                out.push(e);
            }
        }
        out
    }

    /// What conventional rows name talkgroups known before a call is heard
    /// ([`ConvChannel::names_ahead`]), by system short name: the dashboard's
    /// names for them, ahead of the system's talkgroups', as a call's are. (A
    /// number that comes from the air is named by the calls that carry it.)
    pub fn row_talkgroups(&self) -> HashMap<SystemId, Talkgroups> {
        let ids: Vec<SystemId> = self.call_systems().iter().map(|s| s.id).collect();
        let mut out: HashMap<SystemId, Talkgroups> = HashMap::new();
        for c in self.engine_channels() {
            if let (Some(t), Some(id)) = (c.names_ahead(), ids.get(c.system)) {
                out.entry(*id).or_default().entry(t.number).or_insert_with(|| t.clone());
            }
        }
        out
    }

    /// The systems being recorded (enabled, with a site that is), in the
    /// engine's order — a call's `system` indexes this.
    pub fn active_systems(&self) -> impl Iterator<Item = &System> {
        self.systems.iter().filter(|s| s.active())
    }

    /// The conventional systems being recorded (enabled, with a channel
    /// that is), in order: numbered after the trunked ones.
    pub fn active_conventional(&self) -> impl Iterator<Item = &Conventional> {
        self.conventional.iter().filter(|v| v.enabled && v.channels.iter().any(|c| c.enabled))
    }

    /// The sites being recorded, each with its system, in the engine's order
    /// — a call's `site` indexes this.
    pub fn active_sites(&self) -> impl Iterator<Item = (&System, &Site)> {
        self.active_systems().flat_map(|s| s.active_sites().map(move |x| (s, x)))
    }

    /// The site a call's `site` names, with its system (None: conventional).
    pub fn site_of(&self, site: u16) -> Option<(&System, &Site)> {
        self.active_sites().nth(site as usize)
    }

    /// Each source's centre: as set, or (0 = auto) where [`place_sources`]
    /// puts it — over a site's control channels (or a conventional system's
    /// channels) not reached yet, then the most channels still out of reach,
    /// else alongside the others; 0 when there's nothing to place it by.
    pub fn resolved_centers(&self) -> Vec<f64> {
        self.placement().into_iter().map(|p| p.center_hz).collect()
    }

    /// Each source's centre ([`Config::resolved_centers`]) and how many of
    /// the frequencies the config lists it is the first to reach (where the
    /// engine opens them): 0 for one nothing listed needs.
    pub fn placement(&self) -> Vec<Placed> {
        let (centers, cov) = self.placed();
        centers.iter().zip(cov.listed).map(|(c, listed)| Placed { center_hz: c.unwrap_or(0.0), listed }).collect()
    }

    /// Each source's centre as Start places it ([`place_sources`]; None:
    /// nothing to place it by), and what they receive of [`Config::targets`]
    /// ([`coverage`]).
    pub fn placed(&self) -> (Vec<Option<f64>>, Coverage) {
        let sources: Vec<Placing> = self.sources.iter().map(Source::placing).collect();
        let t = self.targets();
        let centers = place_sources(&sources, &t);
        let mut cov = coverage(&sources, &centers, &t);
        // A stream places nothing; it is the first to receive the rows with no frequency it hears.
        let engine: Vec<SourceConfig> = self.sources.iter().map(|s| s.engine(0.0)).collect();
        for c in self.enabled_channels().filter(|c| c.freq_hz <= 0.0) {
            let e = ConvChannel { pins: self.pins(&c.receive_on), ..c.engine_channel(0) };
            if let Some(i) = e.pins.first(engine.len(), |i| e.heard_on(&engine[i])) {
                cov.listed[i] += 1;
            }
        }
        (centers, cov)
    }

    /// Better centres and rates for the sources than they have, if there are
    /// ([`place::advise`], for [`Config::targets_with`] what's `heard`):
    /// `found` is what each source's radio said it runs at (None, or
    /// missing: not known).
    pub fn advice(&self, found: &[Option<crate::rates::Rates>], heard: &Heard) -> Option<Advice> {
        let sources: Vec<Placing> = self.sources.iter().map(Source::placing).collect();
        let choices: Vec<Choices> = self.sources.iter().enumerate().map(|(k, s)| s.choices(found.get(k).and_then(Option::as_ref))).collect();
        advise(&sources, &choices, &self.targets_with(heard), &self.targets())
    }

    /// What the sources' advice ([`Config::advice`], by the config alone)
    /// sets to reach what Start found missed, to follow its message: "" when
    /// the advice doesn't reach more of what's needed. As Apply all takes it:
    /// a source on auto in the advice is set to auto.
    fn advice_fix(&self) -> String {
        let Some(a) = self.advice(&[], &Heard::new()).filter(|a| a.after.unmet < a.before.unmet) else { return String::new() };
        let what: Vec<String> = a
            .sources
            .iter()
            .enumerate()
            .filter(|(_, x)| x.changed)
            .map(|(k, x)| {
                let src = &self.sources[k];
                let mut set = Vec::new();
                if x.released && src.center_hz > 0.0 {
                    set.push("on auto".to_string());
                } else if let Some(c) = x.center_hz.filter(|c| if src.center_hz > 0.0 { (c - src.center_hz).abs() >= 1000.0 } else { !x.released }) {
                    set.push(format!("{:.4} MHz", c / 1e6));
                }
                if (x.rate_hz - src.rate_hz).abs() >= 1.0 {
                    set.push(format!("{} MSPS", x.rate_hz / 1e6));
                }
                format!("{} {}", src.title(k), set.join(" at "))
            })
            .collect();
        format!(" Suggested settings reach it: {} (Setup → Radios).", what.join("; "))
    }

    /// [`Config::targets`], and what each trunked system was heard on: a
    /// group of its own (needing nothing, on the system's sources), each
    /// frequency weighed by its calls — those no source covered too — so a
    /// voice channel granted on the air counts though the config doesn't
    /// list it, and a busy one more than a quiet one.
    pub fn targets_with(&self, heard: &Heard) -> Targets {
        let mut t = self.targets();
        for sys in self.active_systems() {
            if let Some(chans) = heard.get(&sys.short_name).filter(|c| !c.is_empty()) {
                t.groups.push(Group { channels: chans.clone(), pins: self.pins(&sys.receive_on), ..Default::default() });
            }
        }
        t
    }

    /// What the radios are placed to reach, and what Start needs reached:
    /// each active site's control (and watched) channels and its voice
    /// channels ([`Site::voice_hz`]) — one control channel needed (a DMR, NXDN, EDACS or LTR site:
    /// every frequency it watches) — then each conventional system's
    /// channels, every one needed (a group for each set of sources its rows
    /// may be received on). Each on its sources. The sites' groups come
    /// first, in [`Config::active_sites`]' order.
    pub fn targets(&self) -> Targets {
        let sites = self.active_sites().map(|(sys, s)| self.group(s.followed_hz(sys), sys.kind.info().watched, &s.voice_hz(sys), &sys.receive_on));
        Targets { groups: sites.chain(self.conventional_groups().map(|(_, g)| g)).collect() }
    }

    /// Channels to receive on the sources `receive_on`: those of `need` before the rest.
    fn group(&self, need: Vec<f64>, all: bool, more: &[f64], receive_on: &[SourceId]) -> Group {
        Group { channels: need.iter().chain(more).map(|&hz| Weighted { hz, weight: 1.0 }).collect(), need, all, pins: self.pins(receive_on) }
    }

    /// The groups of each conventional system that's on ([`Config::channel_groups`]), as [`Config::targets`] ends.
    fn conventional_groups(&self) -> impl Iterator<Item = (&Conventional, Group)> {
        self.conventional.iter().filter(|v| v.enabled).flat_map(|v| self.channel_groups(v.channels.iter()).into_iter().map(move |g| (v, g)))
    }

    /// What recording conventional `rows` takes: a group for each set of sources they may be received on, every
    /// channel of it needed. (Not rows switched off, nor a stream's.)
    pub(crate) fn channel_groups<'a>(&self, rows: impl Iterator<Item = &'a Channel>) -> Vec<Group> {
        let mut by: BTreeMap<&Vec<SourceId>, Vec<f64>> = BTreeMap::new();
        for c in rows.filter(|c| c.enabled && c.freq_hz > 0.0) {
            by.entry(&c.receive_on).or_default().push(c.freq_hz);
        }
        by.into_iter().map(|(on, hz)| self.group(hz, true, &[], on)).collect()
    }

    /// The sources numbered `receive_on`, by position ([`System::receive_on`]): any when empty.
    pub fn pins(&self, receive_on: &[SourceId]) -> Pins {
        if receive_on.is_empty() {
            return Pins::any();
        }
        Pins::only(self.sources.iter().enumerate().filter(|(_, s)| receive_on.contains(&s.id)).map(|(i, _)| i).collect())
    }

    /// Every frequency set up, switched on or not, and whose it is: each site's control and watched channels
    /// ([`Site::followed_hz`]), its voice channels ([`Site::voice_hz`]), then the conventional rows'.
    fn listed(&self) -> impl Iterator<Item = (f64, Owner<'_>)> {
        let trunked = self.systems.iter().flat_map(|sys| {
            sys.sites.iter().flat_map(move |s| {
                let of = move |control| move |hz| (hz, Owner { short_name: &sys.short_name, control });
                s.followed_hz(sys).into_iter().map(of(true)).chain(s.voice_hz(sys).into_iter().map(of(false)))
            })
        });
        let rows = self.conventional.iter().flat_map(|v| v.channels.iter().map(|c| (c.freq_hz, Owner { short_name: &v.short_name, control: false })));
        trunked.chain(rows).filter(|x| x.0 > 0.0)
    }

    /// Every frequency set up, switched on or not.
    pub fn listed_hz(&self) -> Vec<f64> {
        self.listed().map(|x| x.0).collect()
    }

    /// Whose the signal at `hz` is already: a control channel's before a voice channel's or a row's, then the
    /// nearest's. None: it isn't set up. The interface asks this too (`ownerOf` in rules.ts), of the config as it is
    /// being edited.
    pub fn owner_of(&self, hz: f64) -> Option<Owner<'_>> {
        let near = self.listed().filter(|x| same_signal(x.0, hz));
        near.min_by(|a, b| b.1.control.cmp(&a.1.control).then((a.0 - hz).abs().total_cmp(&(b.0 - hz).abs()))).map(|x| x.1)
    }

    /// The trunked system a voice channel found on the air may be one of (`ours` says whose it is when it's set up):
    /// of its kind, in its band, with the code one of its sites sends (its NAC, colour code or RAN), as set or as
    /// `heard` by the running recorder.
    pub fn maybe_of(&self, r: &Reading, heard: &BTreeMap<SystemId, Vec<SiteIdentity>>) -> Option<&System> {
        /// Near enough to one of a system's frequencies to be in its band, Hz.
        const BAND_HZ: f64 = 15e6;
        let (kind, false) = r.kind.system()? else { return None };
        use trunk_recorder_plugin::SystemKind as Sdk;
        let of = |x: &SiteIdentity| match kind {
            Sdk::P25 => x.nac,
            Sdk::Dmr => x.color_code.map(u16::from),
            Sdk::Nxdn => x.ran.map(u16::from),
            _ => None,
        };
        // (A DMR site's colour code and an NXDN one's RAN are set apart from what else it is expected to say.)
        let set = |s: &Site| [of(&s.expect), of(&SiteIdentity { color_code: s.color_code, ran: s.ran, ..Default::default() })];
        let its = of(&SiteIdentity { nac: r.identity.nac, color_code: r.dmr.as_ref().and_then(|d| d.color_code), ran: r.nxdn.as_ref().and_then(|n| n.ran), ..Default::default() });
        its?;
        self.systems.iter().filter(|sys| Sdk::from(sys.kind) == kind).find(|sys| {
            let near = sys.sites.iter().any(|s| s.followed_hz(sys).into_iter().chain(s.voice_hz(sys)).any(|f| (f - r.freq_hz).abs() < BAND_HZ));
            near && (sys.sites.iter().any(|s| set(s).contains(&its)) || heard.get(&sys.id).is_some_and(|ids| ids.iter().any(|x| of(x) == its)))
        })
    }

    /// The source each frequency the config lists is received on, as the
    /// engine will choose it ([`place::receiver`], with the centres Start
    /// places): a site's control, watched and voice channels by its system,
    /// a conventional system's channels by it.
    pub fn receivers(&self) -> Vec<Receiving> {
        let rx = self.receiving(&self.resolved_centers());
        let on = |system: &str, receive_on: &[SourceId], hz: f64| Receiving { system: system.to_string(), hz, source: rx(receive_on, hz) };
        let trunked = self.active_sites().flat_map(|(sys, s)| s.followed_hz(sys).into_iter().chain(s.voice_hz(sys)).map(move |hz| (sys, hz))).map(|(sys, hz)| on(&sys.short_name, &sys.receive_on, hz));
        let conv = self.active_conventional().flat_map(|v| v.channels.iter().filter(|c| c.enabled).map(move |c| (v, c))).map(|(v, c)| on(&v.short_name, &c.receive_on, c.freq_hz));
        trunked.chain(conv).collect()
    }

    /// Which source a frequency of something kept on `receive_on` is received
    /// on, the sources tuned to `centers` ([`place::receiver`]).
    fn receiving(&self, centers: &[f64]) -> impl Fn(&[SourceId], f64) -> Option<usize> + '_ {
        let sources: Vec<Placing> = self.sources.iter().map(Source::placing).collect();
        let placed: Vec<Option<f64>> = centers.iter().map(|&c| (c > 0.0).then_some(c)).collect();
        move |receive_on, hz| receiver(&sources, &placed, &self.pins(receive_on), hz)
    }

    /// `run` (the config recording started with, and what its radios have taken since:
    /// a gain set live) with what applies while recording as it is here: a system's
    /// plugins and their delays, sharing and its directory link, its neighbours' names, its FCC call signs (the
    /// recorder learns them as it hears them), a channel file's status, a source's name,
    /// and every other part of the config. What's left of the run's is what it reads only
    /// when it starts: its sources as the radios take them ([`Source::radio`]), the
    /// systems and conventional systems, the recording rules, and whether the registry keeps
    /// where things are heard (`storage.siteActivity`). A system's switch (`enabled`) is the
    /// run's too, not copied here: it is live only where the engine took it (a system off at
    /// Start can't start until the next), so the recorder sets it on the run when the engine
    /// answers (trunk-pro's `Ctx::live_systems`, by [`Config::system_enabled_mut`]). The one answer to what
    /// of an edit applies live: [`Config::needs_restart`] is when it isn't this config
    /// itself, and the restart banner's Undo takes it as the config.
    pub fn live_parts(&self, run: &Config) -> Config {
        let mut c = self.clone();
        c.recording = run.recording.clone();
        // (Whether the registry keeps where things are heard: the session reads it when it starts.)
        c.storage.site_activity = run.storage.site_activity;
        c.sources = run.sources.iter().map(|s| Source { name: self.source_at(s.id).map_or_else(|| s.name.clone(), |j| self.sources[j].name.clone()), ..s.clone() }).collect();
        // (A system by its number; one not numbered yet by its short name.)
        let same = |a: SystemId, b: SystemId, an: &str, bn: &str| if a.0 != 0 { a == b } else { an == bn };
        c.systems = run
            .systems
            .iter()
            .map(|r| {
                let mut s = r.clone();
                if let Some(now) = self.systems.iter().find(|x| same(r.id, x.id, &r.short_name, &x.short_name)) {
                    (s.plugins, s.plugin_delays, s.share, s.directory, s.fcc) = (now.plugins.clone(), now.plugin_delays.clone(), now.share, now.directory.clone(), now.fcc.clone());
                    (s.share_site_names, s.share_talkgroups, s.site_names, s.radio_reference) = (now.share_site_names, now.share_talkgroups, now.site_names.clone(), now.radio_reference.clone());
                    for site in &mut s.sites {
                        if let Some(n) = now.sites.iter().find(|x| if site.id.0 != 0 { x.id == site.id } else { x.name == site.name }) {
                            site.directory_id = n.directory_id.clone();
                            // (The name itself waits for the next Start: until then the one running came from where it did.)
                            if n.name == site.name {
                                site.name_origin = n.name_origin.clone();
                            }
                        }
                    }
                }
                s
            })
            .collect();
        c.conventional = run
            .conventional
            .iter()
            .map(|r| {
                let mut v = r.clone();
                if let Some(now) = self.conventional.iter().find(|x| same(r.id, x.id, &r.short_name, &x.short_name)) {
                    (v.plugins, v.plugin_delays, v.fcc, v.channel_file_status, v.radio_reference) = (now.plugins.clone(), now.plugin_delays.clone(), now.fcc.clone(), now.channel_file_status.clone(), now.radio_reference.clone());
                }
                v
            })
            .collect();
        c
    }

    /// Whether this config, edited since `run` (the one recording started with, and what
    /// its radios have taken since), waits for the next Start. The desktop recorder's
    /// server and the browser build's worker both say so ([`crate::protocol::ToClient::State`]).
    pub fn needs_restart(&self, run: &Config) -> bool {
        *self != self.live_parts(run)
    }

    /// How `src` takes its radio among those found ([`Takes`]): source `i` of this config, or (None)
    /// a radio that isn't one of them (a spare, to scan with), which takes none a source names.
    pub fn takes(&self, i: Option<usize>, src: &Source) -> Takes {
        let Some((family, name)) = src.radio_id() else { return Takes { family: (src.kind.info().key, false), name: Name::First, rank: 0, taken: Vec::new() } };
        let (mut rank, mut taken) = (0, Vec::new());
        for (j, (_, n)) in self.sources.iter().enumerate().filter(|&(j, _)| Some(j) != i).filter_map(|(j, s)| Some((j, s.radio_id()?))).filter(|(_, (k, _))| *k == family) {
            match n {
                Name::First => rank += usize::from(i.is_none_or(|i| j < i)),
                n => taken.push(n),
            }
        }
        Takes { family, name, rank, taken }
    }

    /// The radios found (`found`), as source `i` (None: a new one, or a radio to scan with) may be
    /// set to them: one that can't be told apart from another of its family (no serial, or the
    /// same serial, with more than one plugged in) can't, unless its kind is named by place, nor
    /// one another source names; and which each source on "the first found" takes ([`Takes`]; a
    /// kind not named by place: it may take any of them).
    pub fn radio_picks(&self, i: Option<usize>, found: &[FoundRadio]) -> RadioPicks {
        // (A radio on the network isn't one a driver lists: no source picks it from these.)
        let ids: Vec<Option<(Family, String)>> = found.iter().map(|f| SourceInfo::of(&f.kind).filter(|_| f.by != Device::Address).and_then(|k| k.found_id(&f.id))).collect();
        let others: Vec<(usize, RadioId)> = self.sources.iter().enumerate().filter(|(j, _)| Some(*j) != i).filter_map(|(j, s)| Some((j, s.radio_id()?))).collect();
        let source = |j: usize| SourceRef { index: j, title: self.sources[j].title(j) };
        let placed = |k: Family| SourceInfo::of(k.0).is_some_and(|i| i.by_place);
        let by_takes = |k: Family| SourceInfo::of(k.0).is_some_and(SourceInfo::takes_by_serial);
        // The found radio a source opens first ([`Takes::order`]): none when it's on the first found of a kind its driver picks.
        let opens = |j: Option<usize>, src: &Source| -> Option<usize> {
            let t = self.takes(j, src);
            if t.name == Name::First && !by_takes(t.family) {
                return None;
            }
            let kin: Vec<(usize, &str)> = ids.iter().enumerate().filter_map(|(n, id)| id.as_ref().filter(|(k, _)| *k == t.family).map(|(_, a)| (n, a.as_str()))).collect();
            t.order(&kin.iter().map(|(_, a)| *a).collect::<Vec<_>>()).first().map(|p| kin[*p].0)
        };
        let firsts: Vec<(usize, Option<usize>)> = others.iter().filter(|(_, (_, b))| *b == Name::First).map(|(j, _)| (*j, opens(Some(*j), &self.sources[*j]))).collect();
        let mine = i.and_then(|i| self.sources.get(i)).and_then(|s| s.radio_id());
        let radios: Vec<RadioPick> = ids
            .iter()
            .enumerate()
            .map(|(n, id)| {
                let Some((k, a)) = id else { return RadioPick { unpickable: None, first: None, at: None } };
                // The others of its family, and the first before it that can't be told from it.
                let kin: Vec<(usize, &String)> = ids.iter().enumerate().filter(|(m, _)| *m != n).filter_map(|(m, o)| o.as_ref().filter(|(j, _)| j == k).map(|(_, b)| (m, b))).collect();
                let twin = |same: &dyn Fn(&str) -> bool| kin.iter().find(|(m, b)| *m < n && same(b)).map(|(m, _)| *m);
                let twins = match kin.first() {
                    Some(_) if a.is_empty() => Some(Unpickable::NoSerial { twin: twin(&|b| b.is_empty()) }),
                    Some(_) if kin.iter().any(|(_, b)| names_one(*k, a, b)) => Some(Unpickable::SameSerial { twin: twin(&|b| names_one(*k, a, b)) }),
                    _ => None,
                };
                // Its place among its kind's found, as a driver counts them.
                let place = kin.iter().filter(|(m, _)| *m < n).count();
                let taken = others.iter().find(|(_, (j, b))| j == k && names_found(*k, b, place, a)).map(|(j, _)| Unpickable::Source(source(*j)));
                // By its place when its serial can't name it (shared, or none: even alone, "" is the
                // first found), or when this source names it so.
                let by_place = placed(*k) && (twins.is_some() || a.is_empty() || mine.as_ref().is_some_and(|(f, b)| f == k && *b == Name::At(place)));
                let first = firsts.iter().find(|(j, takes)| self.sources[*j].radio_id().is_some_and(|(f, _)| f == *k) && (!by_takes(*k) || *takes == Some(n))).map(|(j, _)| source(*j));
                RadioPick { unpickable: if by_place { taken } else { twins.or(taken) }, first, at: by_place.then_some(place) }
            })
            .collect();
        // A dongle with no serial or another's: one none has, to give it.
        let rtl: Vec<&str> = ids.iter().zip(found).filter(|(_, f)| f.kind == "rtlsdr").filter_map(|(id, _)| Some(id.as_ref()?.1.as_str())).collect();
        let free_serial = rtl.iter().enumerate().any(|(n, a)| a.is_empty() || rtl.iter().enumerate().any(|(m, b)| m != n && a == b)).then(|| {
            (2..).map(|n| format!("{n:08}")).find(|s| !rtl.contains(&s.as_str())).unwrap_or_default()
        });
        RadioPicks { radios, free_serial, own: i.and_then(|i| opens(Some(i), self.sources.get(i)?)) }
    }

    /// What names a copy of a plugin that's gone (removed, by any client) goes
    /// ([`Self::forget_copies`]). A plugin the config has no entry for keeps its settings (it may
    /// be installed again).
    pub fn drop_gone_copies(&mut self) {
        let plugins = std::mem::take(&mut self.plugins);
        self.forget_copies(|id, n| plugins.get(id).is_some_and(|p| p.copy(n).is_none()));
        self.plugins = plugins;
    }

    /// Forget plugin `id`, uninstalled: its entry, and what names any copy of it.
    pub fn forget_plugin(&mut self, id: &str) {
        self.plugins.remove(id);
        self.forget_copies(|p, _| p == id);
    }

    /// Take out what names the copies of plugins that are `gone` (by plugin id and copy number):
    /// each system's settings for one, and its label in a delay rule (a rule for it and others is
    /// for the others now; one for it alone goes, rather than come to be for every plugin). The
    /// one place that knows where a copy is named.
    fn forget_copies(&mut self, gone: impl Fn(&str, CopyId) -> bool) {
        let tidy = |rules: &mut Vec<DelayRule>| {
            rules.retain_mut(|r| {
                let had = !r.plugins.is_empty();
                r.plugins.retain(|l| {
                    let (id, n) = CopyId::parse(l);
                    !gone(id, n)
                });
                !had || !r.plugins.is_empty()
            })
        };
        tidy(&mut self.plugin_delays);
        let systems = self.systems.iter_mut().map(|s| (&mut s.plugins, &mut s.plugin_delays));
        for (settings, rules) in systems.chain(self.conventional.iter_mut().map(|c| (&mut c.plugins, &mut c.plugin_delays))) {
            tidy(rules);
            settings.retain(|id, copies| {
                copies.retain(|n, _| !gone(id, *n));
                !copies.is_empty()
            });
        }
    }

    /// A short name is a system's identity — its folder, its band plan and
    /// talker aliases, its plugin settings — so every system, trunked or
    /// conventional, on or off, has one of its own.
    pub fn name_problem(&self) -> Option<String> {
        let mut names = std::collections::HashSet::new();
        let all = self.systems.iter().map(|s| s.short_name.as_str()).chain(self.conventional.iter().map(|v| v.short_name.as_str()));
        for n in all {
            if n.trim().is_empty() {
                return Some("Every system needs a short name.".into());
            }
            if !names.insert(n) {
                return Some(format!("Two systems are named \"{n}\" — each needs a short name of its own (it is its folder, and how plugins know it)."));
            }
        }
        // A site's name is its own in its system (its band plan's file, the talkgroup file's Preferred Site).
        for sys in &self.systems {
            let mut seen = std::collections::HashSet::new();
            if let Some(site) = sys.sites.iter().find(|x| !seen.insert(sys.site_name(x))) {
                return Some(format!("Two sites of {} are named \"{}\" — each needs a name of its own.", sys.short_name, sys.site_name(site)));
            }
            // Nor another system's short name: what was kept under a site's name is still read as its system's (migrate::old_names).
            if let Some(n) = sys.sites.iter().map(|x| sys.site_name(x)).find(|n| *n != sys.short_name && names.contains(n)) {
                return Some(format!("A site of {} is named \"{n}\", which is another system's short name — one of them needs another name.", sys.short_name));
            }
        }
        // A plugin's copies: each its own number, and its own name when there are several.
        self.plugins.iter().find_map(|(id, p)| p.problem(id))
    }

    /// `want` as a name for a site of `sys` that [`Config::name_problem`] takes: cleaned ([`clean_site_name`]), and when
    /// another site of it has it (an unnamed one its short name), or another system has it as its short name, with
    /// `sep` and a number after it ("North 2"). `except`: the site it's for, when `sys` has it already. "": nothing
    /// was left of it.
    pub fn free_site_name(&self, sys: &System, except: Option<usize>, want: &str, sep: &str) -> String {
        let want = clean_site_name(want);
        let sites = sys.sites.iter().enumerate().filter(|(j, _)| Some(*j) != except).map(|(_, x)| sys.site_name(x));
        let taken: BTreeSet<&str> = sites.chain(self.system_ids().map(|(_, n)| n).filter(|n| *n != sys.short_name)).collect();
        if want.is_empty() || !taken.contains(want.as_str()) {
            return want;
        }
        (2..).map(|n| format!("{want}{sep}{n}")).find(|n| !taken.contains(n.as_str())).unwrap_or_default()
    }

    /// The first of `on` that isn't a source's id (one removed, or a hand-edited one), if any.
    fn missing_source(&self, on: &[SourceId]) -> Option<SourceId> {
        on.iter().copied().find(|&id| self.source_at(id).is_none())
    }

    /// What's set to receive on a source that isn't one: each system or conventional channel being
    /// recorded, with the id it names, and the sources there are (#216).
    pub fn unreceivable(&self) -> Unreceivable {
        let systems = self.active_systems().filter_map(|s| self.missing_source(&s.receive_on).map(|g| (s.short_name.clone(), g)));
        let channels = self.active_conventional().flat_map(|v| v.channels.iter().filter(|c| c.enabled).filter_map(move |c| self.missing_source(&c.receive_on).map(|g| (format!("{} {:.5} MHz", v.short_name, c.freq_hz / 1e6), g))));
        Unreceivable { items: systems.chain(channels).collect(), sources: self.sources.iter().enumerate().map(|(i, s)| s.title(i)).collect() }
    }

    /// This config to run with what's [`Config::unreceivable`] left out (a system, a conventional
    /// channel): the rest records. What was, to say.
    pub fn set_aside_unreceivable(&mut self) -> Unreceivable {
        let why = self.unreceivable();
        let off: Vec<bool> = self.systems.iter().map(|s| self.missing_source(&s.receive_on).is_some()).collect();
        let off_rows: Vec<bool> = self.conventional.iter().flat_map(|v| &v.channels).map(|c| self.missing_source(&c.receive_on).is_some()).collect();
        for (s, off) in self.systems.iter_mut().zip(off) {
            s.enabled &= !off;
        }
        for (c, off) in self.conventional.iter_mut().flat_map(|v| &mut v.channels).zip(off_rows) {
            c.enabled &= !off;
        }
        why
    }

    /// Why this config can't start, or None: as it would run, with what's [`Config::unreceivable`]
    /// left out (that alone doesn't stop the rest); when what's left can't, why both, and when
    /// nothing is left, only why it was left out.
    pub fn problem(&self) -> Option<String> {
        if self.unreceivable().is_empty() {
            return self.problem_as_it_runs();
        }
        let mut run = self.clone();
        let aside = run.set_aside_unreceivable();
        if run.records_nothing() {
            return Some(aside.to_string());
        }
        run.problem_as_it_runs().map(|p| format!("{aside} {p}"))
    }

    /// Holds each number that has a range ([`crate::limits`]) to it, in place: the one list of which
    /// setting has which. A value outside its range (a config edited by hand, sent by a client of the
    /// API) becomes the nearest end of it, which runs, is shown and is next saved. A line for each one
    /// changed ("recording.maxRecorders 300 is outside 1–256: 256 is used"), for the log: trunk-pro's
    /// `accept` holds every config that comes in.
    pub fn hold_to_limits(&mut self) -> Vec<String> {
        use limits::*;
        let mut said = Vec::new();
        let r = &mut self.recording;
        let mut rules = r.rules();
        rules.hold_to_limits("recording.", &mut said);
        *r = r.with(&rules);
        said.extend(PREROLL_S.hold("recording.", &mut r.preroll_s));
        said.extend(MAX_RECORDERS.hold("recording.", &mut r.max_recorders));
        said.extend(M4A_BITRATE_KBPS.hold("recording.", &mut r.m4a.bitrate_kbps));
        said.extend(RAM_SPOOL_MB.hold("recording.", &mut r.ram_spool.size_mb));
        said.extend(COMMIT_SECONDS.hold("storage.", &mut self.storage.commit_seconds));
        for s in &mut self.systems {
            s.recording.hold_to_limits(&format!("{}: recording.", s.short_name), &mut said);
        }
        for v in &mut self.conventional {
            v.recording.hold_to_limits(&format!("{}: recording.", v.short_name), &mut said);
            said.extend(SQUELCH_DB.hold(&format!("{}: ", v.short_name), &mut v.squelch_db));
            let demod = format!("{}: demod.", v.short_name);
            let d = &mut v.demod;
            said.extend([(&mut d.am_low_cut_hz, AM_LOW_CUT_HZ), (&mut d.squelch_open_ms, SQUELCH_OPEN_MS), (&mut d.squelch_hang_ms, SQUELCH_HANG_MS)].into_iter().filter_map(|(x, l)| l.hold(&demod, x.as_mut())));
            for c in &mut v.channels {
                let whose = format!("{}: channel {} ", v.short_name, c.place());
                said.extend(CHANNEL_SQUELCH_DB.hold(&whose, c.squelch_db.as_mut()));
                said.extend(BANDWIDTH_KHZ.hold(&whose, c.bandwidth_khz.as_mut()));
                said.extend(CHANNEL_DENOISE_DB.hold(&whose, c.denoise_db.as_mut()));
            }
        }
        said
    }

    /// No system and no conventional channel to record.
    fn records_nothing(&self) -> bool {
        self.active_systems().next().is_none() && self.enabled_channels().next().is_none()
    }

    /// [`Config::problem`] of a config as it is, nothing left out.
    fn problem_as_it_runs(&self) -> Option<String> {
        if self.sources.is_empty() {
            return Some("Add a source (a dongle, a capture file or a stream).".into());
        }
        if let Some(p) = folder_problem(&self.recording.capture_dir) {
            return Some(format!("Recordings folder: {p}"));
        }
        if let Some(p) = Some(&self.diagnostics.capture_dir).filter(|d| !d.trim().is_empty()).and_then(|d| folder_problem(d)) {
            return Some(format!("IQ capture folder: {p}"));
        }
        if self.sources.iter().any(|s| matches!(&s.kind, SourceKind::File { path, .. } if path.trim().is_empty())) {
            return Some("Choose the capture file to replay.".into());
        }
        // (A system or channel set to receive on a source that isn't one is left out of a run, not the
        // whole run: Config::set_aside_unreceivable.)
        for (i, s) in self.sources.iter().enumerate() {
            if !s.audio() && s.rate_hz <= 0.0 {
                return Some(format!("{}: set its sample rate.", s.title(i)));
            }
            match &s.kind {
                SourceKind::Stream { url } => {
                    if let Some(e) = stream_url_problem(url) {
                        return Some(format!("{}: {e}", s.title(i)));
                    }
                }
                SourceKind::Rtlsdr { address, serial, device_index, gain_db, buf_len, buffers, .. } => {
                    if device_index.is_some() && !serial.trim().is_empty() {
                        return Some(format!("{}: name its dongle by its serial or by its index, not both.", s.title(i)));
                    }
                    if let Some(e) = Some(address).filter(|a| !a.trim().is_empty()).and_then(|a| address_problem(a, "rtl_tcp")) {
                        return Some(format!("{}: {e}", s.title(i)));
                    }
                    // (An RTL2832U's two ranges, on USB or behind rtl_tcp: out of them rtl_tcp logs a refusal and
                    // goes on at its old rate, which would read as this one's.)
                    if !((225_001.0..=300_000.0).contains(&s.rate_hz) || (900_001.0..=3_200_000.0).contains(&s.rate_hz)) {
                        return Some(format!("{}: an RTL-SDR runs at 0.225–0.3 or 0.9–3.2 MSPS.", s.title(i)));
                    }
                    if let Some((lo, hi)) = SourceInfo::RTLSDR.gain_db.filter(|&(lo, hi)| !(f64::from(lo)..=f64::from(hi)).contains(gain_db)) {
                        return Some(format!("{}: an RTL-SDR's gain is {lo}–{hi} dB.", s.title(i)));
                    }
                    if buf_len % 512 != 0 || *buf_len > 16 << 20 {
                        return Some(format!("{}: the USB transfer size must be a multiple of 512 bytes, at most 16 MiB.", s.title(i)));
                    }
                    if *buffers > 256 {
                        return Some(format!("{}: at most 256 USB transfers in flight.", s.title(i)));
                    }
                }
                SourceKind::Hackrf { lna_db, vga_db, .. } => {
                    if !(1e6..=20e6).contains(&s.rate_hz) {
                        return Some(format!("{}: a HackRF runs at 1 to 20 MSPS.", s.title(i)));
                    }
                    let ((lna_max, lna_by), (vga_max, vga_by)) = (crate::gain::HACKRF_LNA, crate::gain::HACKRF_VGA);
                    if *lna_db > lna_max || lna_db % lna_by != 0 || *vga_db > vga_max || vga_db % vga_by != 0 {
                        return Some(format!("{}: a HackRF's LNA gain is 0–{lna_max} dB in {lna_by} dB steps, its VGA gain 0–{vga_max} dB in {vga_by} dB steps.", s.title(i)));
                    }
                }
                SourceKind::Spyserver { address, digital_gain_db, .. } => {
                    if let Some(e) = address_problem(address, "SpyServer") {
                        return Some(format!("{}: {e}", s.title(i)));
                    }
                    if digital_gain_db.is_some_and(|g| g > 60) {
                        return Some(format!("{}: a SpyServer's digital gain is 0–60 dB.", s.title(i)));
                    }
                }
                SourceKind::Hydrasdr { rf_port, bias_tee, .. } => {
                    let Some(input) = HYDRASDR_INPUTS.get(*rf_port as usize) else {
                        return Some(format!("{}: a HydraSDR's input is {}.", s.title(i), HYDRASDR_INPUTS.join(", ")));
                    };
                    if *bias_tee && *rf_port != 0 {
                        return Some(format!("{}: the HydraSDR's bias-T is on {} only, not {input}: turn the bias-T off, or use {0}.", s.title(i), HYDRASDR_INPUTS[0]));
                    }
                }
                SourceKind::Bladerf { wire_format, oversample, bandwidth_hz, .. } => {
                    if *oversample && *wire_format == WireFormat::Sc16 {
                        return Some(format!("{}: {OVERSAMPLE_NOT_SC16}.", s.title(i)));
                    }
                    if *oversample && *bandwidth_hz > 0.0 {
                        return Some(format!("{}: a bladeRF's filter bandwidth can't be set while it oversamples (libbladeRF leaves the AD9361's filters as oversampling needs them): leave it blank.", s.title(i)));
                    }
                }
                _ => {}
            }
        }
        if self.records_nothing() {
            return Some("Add a system with a control channel, or a conventional channel.".into());
        }
        if let Some(p) = self.name_problem() {
            return Some(p);
        }
        let signals = self.systems.iter().map(|s| (&s.short_name, &s.signals)).chain(self.conventional.iter().map(|c| (&c.short_name, &c.signals)));
        if let Some(p) = signals.filter_map(|(n, d)| signals_problem(n, d)).next() {
            return Some(p);
        }
        let (centers, cov) = self.placed();
        if let Some(i) = centers.iter().position(|c| c.is_none()) {
            return Some(format!(
                "Set a center frequency for source {} — it couldn't be placed automatically (nothing left for it to cover, or the channels don't fit one source).",
                i + 1
            ));
        }
        // (What's missed is the coverage's: the sites' groups first, in order.)
        for ((sys, s), g) in self.active_sites().zip(&cov.groups) {
            let sources = if sys.receive_on.is_empty() { "every source's bandwidth" } else { "the bandwidth of the sources it receives on" };
            // "dcfd", or "dcfd (site south)" for a site with its own name.
            let key = trunk_core::trunk::SiteKey { system: &sys.short_name, site: sys.site_name(s) };
            let name = key.own_name().map_or_else(|| sys.short_name.clone(), |n| format!("{} (site {n})", sys.short_name));
            if let Some(e) = s.lacks(sys) {
                return Some(format!("{name}: {e}"));
            }
            if sys.kind.info().watched {
                let out: Vec<String> = g.need_missed.iter().map(|f| format!("{:.5}", f / 1e6)).collect();
                if !out.is_empty() {
                    let what = sys.kind.info().label;
                    return Some(format!("{name}: {what} frequencies outside {sources}: {} MHz — move a center frequency or add a source.{}", out.join(", "), self.advice_fix()));
                }
            }
            if !s.control_channels_hz.iter().any(|f| !g.need_missed.contains(f)) {
                return Some(format!("No control channel of {name} falls inside {} — move a center frequency or add a source.{}", if sys.receive_on.is_empty() { "any source's bandwidth" } else { sources }, self.advice_fix()));
            }
        }
        // A frequency belongs to one conventional system (a stream's audio too: the engine's check).
        let mut owner: Vec<(f64, &str)> = Vec::new();
        for v in self.conventional.iter().filter(|v| v.enabled) {
            for c in v.channels.iter().filter(|c| c.enabled && c.freq_hz > 0.0) {
                if let Some((_, other)) = owner.iter().find(|(f, o)| (f - c.freq_hz).abs() < 1.0 && *o != v.short_name) {
                    return Some(format!("Conventional channel {:.5} MHz is in both {other} and {} — a frequency belongs to one conventional system.", c.freq_hz / 1e6, v.short_name));
                }
                owner.push((c.freq_hz, &v.short_name));
            }
        }
        // A row with no frequency is a stream's: on a stream source, under a number of its own.
        let sources: Vec<SourceConfig> = self.sources.iter().zip(&centers).map(|(s, c)| s.engine(c.unwrap_or(0.0))).collect();
        for c in self.enabled_channels().filter(|c| c.freq_hz <= 0.0) {
            let e = ConvChannel { pins: self.pins(&c.receive_on), ..c.engine_channel(0) };
            if e.pins.first(sources.len(), |i| e.heard_on(&sources[i])).is_none() {
                let name = if c.name.is_empty() { String::new() } else { format!(" {}", c.name) };
                return Some(format!("Conventional channel{name} has no frequency, and no stream source it may be received on — give it a frequency, or add its stream (Setup → Add a stream)."));
            }
            if c.talkgroup.is_none() {
                return Some(format!("Conventional channel {}: give it a TG Number — a stream has no frequency to file its calls under.", c.place()));
            }
        }
        let mut outside: Vec<(&Conventional, Vec<f64>)> = Vec::new();
        for ((v, _), g) in self.conventional_groups().zip(cov.groups.iter().skip(self.active_sites().count())).filter(|(_, g)| !g.need_missed.is_empty()) {
            match outside.last_mut().filter(|(last, _)| std::ptr::eq(*last, v)) {
                Some((_, hz)) => hz.extend(&g.need_missed),
                None => outside.push((v, g.need_missed.clone())),
            }
        }
        if let Some((v, hz)) = outside.first() {
            let what: Vec<String> = hz.iter().map(|f| format!("{:.5}", f / 1e6)).collect();
            let others = self.active_systems().count() + self.active_conventional().count() > 1;
            // (Split what no tuning reaches; what one does can wait its turn, or have the radio moved.)
            let fix = if !self.channels_missed(v, &[]).is_empty() {
                "they are too far apart for your radios: move some to another system (Setup → Systems) and record one at a time, or add a source."
            } else if others {
                "move a center frequency, add a source, or turn off Record for another system."
            } else {
                "move a center frequency or disable them."
            };
            return Some(format!("{}: channels outside the bandwidth of every source they may be received on: {} MHz — {fix}{}", v.short_name, what.join(", "), self.advice_fix()));
        }
        if let Some((c, e)) = self.enabled_channels().find_map(|c| c.parsed_access().err().map(|e| (c, e))) {
            return Some(format!("Conventional channel {}: {e}.", c.place()));
        }
        // Which talkgroups each system records: lists that are talkgroups, and some for "Only these".
        if let Some(e) = self.active_systems().find_map(|s| s.record_talkgroups.filter_for(&s.short_name).err()) {
            return Some(format!("{e}."));
        }
        // And each plugin delay is for, the whole recorder's and each system's.
        let systems = self.systems.iter().map(|s| (s.short_name.as_str(), &s.plugin_delays)).chain(self.conventional.iter().map(|c| (c.short_name.as_str(), &c.plugin_delays)));
        let mut delays = std::iter::once(("Plugin delays", &self.plugin_delays)).chain(systems).flat_map(|(at, rules)| rules.iter().map(move |r| (at, r)));
        if let Some((at, e)) = delays.find_map(|(at, r)| r.talkgroups.filter().err().map(|e| (at, e))) {
            return Some(format!("{at}: a delay's talkgroups: {e}."));
        }
        // File name formats: the config's, and each system's own.
        if let Some(e) = crate::filename::problem(&self.recording.filename_format) {
            return Some(format!("File name format: {e}"));
        }
        for s in self.call_systems() {
            if let Some(e) = s.recording.filename_format.as_deref().and_then(crate::filename::problem) {
                return Some(format!("{}'s file name format: {e}", s.short_name));
            }
        }
        check_channels(&self.engine_channels()).err()
    }

    /// Each system's recording rules (its own on the config's), by the
    /// number calls give it ([`Config::call_systems`]): worked out once when
    /// recording starts.
    pub fn recordings(&self) -> Vec<Recording> {
        self.call_systems().iter().map(|s| self.recording.with(s.recording)).collect()
    }

    /// Every system a call can come from, numbered as calls number them
    /// (`Call::system`): the active trunked systems, then the active
    /// conventional ones. The one place that number is worked out for a
    /// config — the engine, plugins, status and the interface all go by it.
    pub fn call_systems(&self) -> Vec<CallSystem<'_>> {
        let trunked = self.active_systems().map(|s| (s.id, &s.short_name, s.kind.into(), &s.recording, &s.plugins, &s.plugin_delays[..]));
        let conventional = self.active_conventional().map(|c| (c.id, &c.short_name, trunk_recorder_plugin::SystemKind::Conventional, &c.recording, &c.plugins, &c.plugin_delays[..]));
        trunked
            .chain(conventional)
            .enumerate()
            .map(|(i, (id, short_name, kind, recording, plugins, plugin_delays))| CallSystem { index: i as u16, id, short_name, kind, recording, plugins, plugin_delays })
            .collect()
    }

    /// The short name of the system a call's `system` names.
    pub fn short_name_of(&self, system: u16) -> Option<&str> {
        self.active_systems().map(|s| s.short_name.as_str()).chain(self.active_conventional().map(|c| c.short_name.as_str())).nth(system as usize)
    }

    /// The engine's config, with each system's talkgroups (kept apart from the config).
    pub fn engine_config(&self, epoch_ms: f64, names: &NameLists) -> EngineConfig {
        let tg = |id: SystemId| names.get(&id).map_or_else(Default::default, |n| talkgroups_of(&n.talkgroups));
        let units = |id: SystemId, u: &UnitNames| UnitTags::new(names.get(&id).map_or(&[][..], |n| &n.unit_names), u.mode.engine());
        let centers = self.resolved_centers();
        // (Keys are read by the app: [`Config::load_keys`].)
        let mut systems: Vec<SystemConfig> = self
            .active_systems()
            .map(|sys| {
                let rules = self.recording.with(&sys.recording);
                let sites = sys
                    .active_sites()
                    .map(|s| SiteConfig { id: s.id, name: sys.site_name(s).to_string(), control_channels: s.control_channels_hz.clone(), bank: s.bank(), expect: Identity::of_site(&s.expect), protocol: s.protocol(sys) })
                    .collect();
                SystemConfig {
                    id: sys.id,
                    calls: rules.call_config(),
                    save: rules.save_rules(),
                    tone_steady_db: rules.tone_steady_db(),
                    sound: rules.sound(),
                    talkgroups: tg(sys.id),
                    // (One that isn't a talkgroup list stops Start: [`Config::problem`].)
                    picked: sys.record_talkgroups.filter().unwrap_or_default(),
                    unit_tags: units(sys.id, &sys.unit_names),
                    signals: engine_signals(&sys.signals),
                    pins: self.pins(&sys.receive_on),
                    preferred_site: sys.preferred_site.clone(),
                    ..SystemConfig::trunked(&sys.short_name, sites)
                }
            })
            .collect();
        // A conventional system's P25 / DMR / NXDN channels name the talkgroups
        // they hear by its own talkgroups (a row's own name comes from the
        // channel list).
        for v in self.active_conventional() {
            let r = self.recording.with(&v.recording);
            systems.push(SystemConfig {
                id: v.id,
                calls: r.call_config(),
                save: r.save_rules(),
                tone_steady_db: r.tone_steady_db(),
                sound: r.sound(),
                talkgroups: tg(v.id),
                unit_tags: units(v.id, &v.unit_names),
                signals: engine_signals(&v.signals),
                ..SystemConfig::conventional(&v.short_name)
            });
        }
        EngineConfig {
            systems,
            sources: self.sources.iter().zip(centers).map(|(s, c)| s.engine(c)).collect(),
            preroll_s: self.recording.preroll_s,
            max_recorders: self.recording.max_recorders,
            epoch_ms_at_zero: epoch_ms,
            bank: BankConfig::default(),
            conventional: self.engine_channels(),
            conv: ConvConfig::default(),
            tapes: self.diagnostics.needs_tapes(),
            drop_duplicates: self.recording.drop_duplicate_calls,
            // (Found while it runs: [`crate::Session::share_codecs`].)
            codecs: Default::default(),
            // (Its own from 1; a session hands it the app's: [`crate::Session::on`].)
            call_ids: Default::default(),
        }
    }
}


/// What to keep when a capture rule fires.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CaptureTarget {
    /// `wideband`, `control` or `voice`.
    pub tier: String,
    /// How long before, and after, it fired (`30s`, `5m`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

/// A rule fires only after this many matches in a window, counted apart for each value of `by`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CaptureRepeat {
    pub count: u32,
    pub within: String,
    pub by: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CaptureLimit {
    pub cooldown: String,
}

/// When to record what the radios receive: an event, a condition on it in
/// CEL, and what to keep (trunk-pro's `iq_rules`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CaptureRule {
    pub id: String,
    pub enabled: bool,
    pub on: String,
    /// Only these systems ([]: any).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub systems: Vec<String>,
    #[serde(rename = "if", skip_serializing_if = "String::is_empty")]
    pub condition: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repeat: Option<CaptureRepeat>,
    /// A `schedule` rule: how often.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub every: Option<String>,
    pub capture: Vec<CaptureTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<CaptureLimit>,
}

/// What capture rules may use.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CaptureBudget {
    pub captures_per_day: u32,
    pub mb_per_day: u32,
    /// Memory for samples held in case a rule wants them.
    pub ram_mb: u32,
}

impl Default for CaptureBudget {
    fn default() -> Self {
        CaptureBudget { captures_per_day: 20, mb_per_day: 5000, ram_mb: 256 }
    }
}

/// Capture rules (research/iq-corpus.md).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Diagnostics {
    /// Where captures of the radios go ("": `iq-captures` in the recordings folder).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub capture_dir: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<CaptureRule>,
    pub budget: CaptureBudget,
}

impl Diagnostics {
    pub fn is_empty(&self) -> bool {
        *self == Diagnostics::default()
    }

    /// A rule on keeps a channel's samples: the engine must hold them.
    pub fn needs_tapes(&self) -> bool {
        self.rules.iter().filter(|r| r.enabled).flat_map(|r| &r.capture).any(|c| c.tier != "wideband")
    }

    /// The most a rule on looks back at the radios' full samples, in seconds.
    pub fn wideband_lookback(&self, seconds: impl Fn(&str) -> f64) -> f64 {
        self.rules.iter().filter(|r| r.enabled).flat_map(|r| &r.capture).filter(|c| c.tier == "wideband").filter_map(|c| c.before.as_deref()).map(seconds).fold(0.0, f64::max)
    }
}

/// A system's names, kept apart from the config (the desktop app's store,
/// the browser's storage), each list in its order: its talkgroups (set with
/// `setTalkgroups`, one edited with `setTalkgroup`) and its own names for
/// its radios (`setUnitNames`, `setUnitName`). Files (Trunk Recorder's
/// talkgroup CSV and unitTagsFile) are how they come in and go out
/// (trunk_core::trunk::read_rows / rows_csv, read_unit_names / unit_names_csv).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SystemNames {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub talkgroups: Vec<trunk_core::trunk::TalkgroupRow>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unit_names: Vec<trunk_core::trunk::UnitNameRow>,
}

impl SystemNames {
    pub fn is_empty(&self) -> bool {
        self.talkgroups.is_empty() && self.unit_names.is_empty()
    }
}

/// Each system's names ([`SystemNames`]), by its id: a rename keeps them.
pub type NameLists = BTreeMap<SystemId, SystemNames>;

/// `lists` with system `system`'s names, as `edit` leaves them: a system with none left has no entry.
pub fn edit_names<T>(lists: &mut NameLists, system: SystemId, edit: impl FnOnce(&mut SystemNames) -> T) -> T {
    let names = lists.entry(system).or_default();
    let out = edit(names);
    if names.is_empty() {
        lists.remove(&system);
    }
    out
}

/// Talkgroups only, as [`NameLists`] (tests and examples).
pub fn talkgroup_lists(lists: impl IntoIterator<Item = (SystemId, Vec<trunk_core::trunk::TalkgroupRow>)>) -> NameLists {
    lists.into_iter().map(|(id, talkgroups)| (id, SystemNames { talkgroups, ..Default::default() })).collect()
}

/// A system's talkgroups as the engine looks them up, by number.
pub fn talkgroups_of(rows: &[trunk_core::trunk::TalkgroupRow]) -> trunk_core::trunk::Talkgroups {
    rows.iter().map(|r| (r.tg.number, r.tg.clone())).collect()
}

/// Where the desktop app keeps system `short_name`'s talkgroup file: beside
/// the config (in `dir`).
pub fn talkgroups_path(dir: &Path, short_name: &str) -> PathBuf {
    dir.join(format!("{short_name}.talkgroups.csv"))
}

/// The interface's table of tone pattern kinds (`web/src/patternKinds.gen.ts`), from
/// [`trunk_core::dsp::inband::pattern::info`] (its labels reach the web in the wasm's words).
#[cfg(test)]
fn pattern_kinds_ts() -> String {
    use trunk_core::dsp::inband::pattern::info;
    let mut ts = String::from("// Written from the recorder's table (trunk-core dsp/inband/pattern.rs, pattern::info): don't edit.\n// `TRP_WRITE=1 cargo test -p trunk-app the_webs_pattern_kinds_are_these` writes it again.\n\n/** Each kind of tone pattern: the lengths ▶ plays where a signal gives none, s (each tone in turn, the last for any after). */\nexport const PATTERN_KINDS = {\n");
    // (And `other`: what a pattern the recorder doesn't know is, which the web is sent too.)
    for k in PatternKind::ALL.into_iter().chain([PatternKind::Other]) {
        let i = info(k);
        ts += &format!("  {}: {{ usualS: [{}] }},\n", k.name(), i.usual_s.iter().map(|s| s.to_string()).collect::<Vec<_>>().join(", "));
    }
    ts += "} as const;\n";
    ts
}

/// The interface's table of system kinds (`web/src/systemKinds.gen.ts`), from [`SystemKind::info`].
#[cfg(test)]
fn system_kinds_ts() -> String {
    let mut ts = String::from("// Written from the recorder's tables (trunk-app config.rs, SystemKind::info, Codec::ALL): don't edit.\n// `TRP_WRITE=1 cargo test -p trunk-app the_webs_system_kinds_are_these` writes it again.\n\n/** What each kind of system is, beside its name. */\nexport const SYSTEM_KINDS = {\n");
    // A field as the page writes and labels it ("SysID", "Site").
    let field = |f: IdField| {
        let l = f.label();
        format!("{{ key: \"{}\", label: \"{}{}\", hex: {} }}", f.key(), l[..1].to_uppercase(), &l[1..], f.hex())
    };
    let codecs = |of: &[Codec]| of.iter().map(|c| format!("\"{}\"", c.key())).collect::<Vec<_>>().join(", ");
    for k in SystemKind::ALL {
        let i = k.info();
        let fields: Vec<String> = i.site_fields.iter().copied().map(field).collect();
        let lock: Vec<String> = i.site_lock().map(field).collect();
        ts += &format!(
            "  {}: {{ label: \"{}\", choice: \"{}\", watched: {}, codecs: [{}], shareable: {}, listenS: {}, siteFields: [{}], siteLock: [{}] }},\n",
            k.name(), i.label, i.choice, i.watched, codecs(i.codecs), i.shareable, i.listen_s, fields.join(", "), lock.join(", ")
        );
    }
    ts += "} as const;\n\nexport type SystemKind = keyof typeof SYSTEM_KINDS;\n";
    // (And the vocoders a system's frames are counted by: `voice/<codec>/…` series.)
    ts += &format!("\n/** The vocoders a site's or channel's frames are counted by (`voice/<codec>/…`), the recorder's `Codec::ALL`. */\nexport const CODECS = [{}] as const;\n", codecs(&Codec::ALL));
    ts
}

/// The interface's table of source kinds (`web/src/sourceKinds.gen.ts`), from [`SourceKind::info`].
#[cfg(test)]
fn source_kinds_ts() -> String {
    let mut ts = String::from("// Written from the recorder's table (trunk-app config.rs, SourceKind::info): don't edit.\n// `TRP_WRITE=1 cargo test -p trunk-app the_webs_source_kinds_are_these` writes it again.\n\n/** What each kind of source is, beside its settings. */\nexport const SOURCE_INFO = {\n");
    for i in SourceInfo::ALL {
        let rates: Vec<String> = i.rates.iter().map(u32::to_string).collect();
        let device = i.device.map_or("undefined".to_string(), |d| format!("\"{}\"", d.key()));
        let soapy = i.soapy_driver.map_or("undefined".to_string(), |d| format!("\"{d}\""));
        let gain = i.gain_db.map_or("undefined".to_string(), |(lo, hi)| format!("[{lo}, {hi}]"));
        let (steady, port) = (i.steady_max.map_or("undefined".to_string(), |m| m.to_string()), i.port.map_or("undefined".to_string(), |p| p.to_string()));
        ts += &format!(
            "  {}: {{ label: \"{}\", device: {device}, hexId: {}, idPrefix: {}, rates: [{}], freeRate: {}, steadyMax: {steady}, radio: {}, port: {port}, network: {}, native: {}, library: {}, soapyDriver: {soapy}, liveAgc: {}, biasT: {}, gainDb: {gain}, wholePpm: {}, byPlace: {}, audio: {} }},\n",
            i.key, i.label, i.hex_id, i.id_prefix, rates.join(", "), i.free_rate, i.radio, i.network, i.native, i.library, i.live_agc, i.bias_t, i.whole_ppm, i.by_place, i.audio
        );
    }
    ts += "} as const;\n\nexport type SourceType = keyof typeof SOURCE_INFO;\n";
    ts
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whose a frequency is has one walk: what's listed has an owner, whichever way its system lists it, and what
    /// has an owner is listed.
    #[test]
    fn every_listed_frequency_has_its_owner() {
        let mut c: Config = serde_json::from_value(serde_json::json!({
            "systems": [
                { "shortName": "p25", "type": "p25", "sites": [{ "controlChannelsHz": [851012500], "voiceChannelsHz": [852012500, 460100000] }] },
                { "shortName": "dmr", "type": "dmr", "enabled": false, "sites": [{ "controlChannelsHz": [452000000], "dmrChannelsHz": [452100000], "lcnTableHz": { "1": 452200000 }, "colorCode": 3 }] },
                { "shortName": "nxdn", "type": "nxdn", "sites": [{ "controlChannelsHz": [155002500], "nxdnChannelsHz": [155102500], "lcnTableHz": { "7": 155202500 }, "expect": { "ran": 5 } }] },
                { "shortName": "edacs", "type": "edacs", "sites": [{ "lcnTableHz": { "1": 866012500, "2": 866037500 } }] },
                { "shortName": "ltr", "type": "ltr", "sites": [{ "lcnTableHz": { "1": 461000000 } }] },
            ],
            "conventional": [{ "shortName": "rows", "channels": [{ "freqHz": 460105000, "mode": "fm" }, { "freqHz": 118008333, "mode": "am" }, { "freqHz": 851012500, "mode": "p25" }] }],
        }))
        .unwrap();
        c.assign_system_ids();
        let own = |hz: f64| c.owner_of(hz).map(|o| (o.short_name, o.control));
        for (hz, x) in [(851_012_500.0, ("p25", true)), (852_012_500.0, ("p25", false)), (452e6, ("dmr", true)), (452_100_000.0, ("dmr", true)), (452_200_000.0, ("dmr", false)), (155_102_500.0, ("nxdn", true)), (155_202_500.0, ("nxdn", false)), (866_037_500.0, ("edacs", true)), (461e6, ("ltr", true)), (118_008_333.0, ("rows", false))] {
            assert_eq!(own(hz), Some(x), "{hz}");
        }
        for hz in c.listed_hz() {
            assert!(own(hz).is_some() && own(hz + 5_999.0).is_some(), "{hz}");
        }
        assert_eq!((own(118_014_333.0), own(300e6)), (None, None));
        assert_eq!([460_100_000.0, 460_105_000.0].map(|hz| own(hz).unwrap().0), ["p25", "rows"], "two within reach: the nearest's");
        // A voice channel with a system's code, near its frequencies: as its site is set, or as it was heard.
        let read = |hz: f64, kind: &str, more: serde_json::Value| -> Reading {
            let mut v = serde_json::json!({ "freqHz": hz, "snrDb": 20.0, "widthHz": 12500.0, "kind": kind, "frames": 9, "good": 0, "bad": 0, "modulation": "", "identity": {} });
            v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            serde_json::from_value(v).unwrap()
        };
        let maybe = |r: &Reading, heard: &BTreeMap<_, _>| c.maybe_of(r, heard).map(|s| s.short_name.clone());
        let none = BTreeMap::new();
        let dmr = |hz, cc: u8| read(hz, "dmr", serde_json::json!({ "dmr": { "variant": null, "colorCode": cc } }));
        assert_eq!([dmr(453e6, 3), dmr(453e6, 4), dmr(158e6, 3)].map(|r| maybe(&r, &none)), [Some("dmr".into()), None, None]);
        assert_eq!(maybe(&read(154e6, "nxdn", serde_json::json!({ "nxdn": { "rate": "nxdn96", "ran": 5, "system": null, "site": null } })), &none).as_deref(), Some("nxdn"));
        let p25 = |kind| read(853e6, kind, serde_json::json!({ "identity": { "nac": 0x293 } }));
        assert_eq!(maybe(&p25("p25"), &none), None);
        let heard = BTreeMap::from([(c.systems[0].id, vec![SiteIdentity { nac: Some(0x293), ..Default::default() }])]);
        assert_eq!([p25("p25"), p25("control"), p25("fm")].map(|r| maybe(&r, &heard)), [Some("p25".into()), None, None]);
    }

    /// A stream source and its row: one config, run as any other. Its address is shown without
    /// its login or query; it places nothing and stays where it is; the engine is told it's audio,
    /// at the audio rate, no AutoTune; its row needs a TG Number and the stream to be heard on.
    #[test]
    fn a_stream_and_its_row() {
        let cfg = |row: serde_json::Value, more: serde_json::Value| {
            let mut sources = vec![serde_json::json!({ "type": "stream", "url": "https://user:pw@feeds.example.com/live/123?key=s3cret", "autoTune": true })];
            sources.extend(more.as_array().cloned().unwrap_or_default());
            Config::from_value(serde_json::json!({ "sources": sources, "recording": { "captureDir": "/data/recordings" }, "conventional": [{ "shortName": "feed", "channels": [row] }] })).unwrap()
        };
        let ok = cfg(serde_json::json!({ "talkgroup": 7, "name": "Fire", "receiveOn": [1] }), serde_json::json!([]));
        assert_eq!(ok.sources[0].label(), "stream feeds.example.com/live/123");
        assert_eq!(ok.problem(), None);
        assert_eq!(ok.placement()[0].listed, 1, "its row is its");
        let e = ok.engine_config(0.0, &Default::default());
        assert_eq!((e.sources[0].audio, e.sources[0].rate_hz, e.sources[0].auto_tune), (true, 8000.0, false));
        assert_eq!((e.conventional[0].freq_hz, e.conventional[0].talkgroup), (0.0, Some(7)));
        assert!(cfg(serde_json::json!({ "name": "Fire" }), serde_json::json!([])).problem().unwrap().contains("TG Number"));
        let rtl = serde_json::json!([{ "type": "rtlsdr", "serial": "", "centerHz": 851000000, "rateHz": 2400000, "gainDb": 30, "agc": false }]);
        let on_the_radio = cfg(serde_json::json!({ "talkgroup": 7, "receiveOn": [2] }), rtl);
        assert!(on_the_radio.problem().unwrap().contains("no stream source"), "{:?}", on_the_radio.problem());
        let mut bad = cfg(serde_json::json!({ "talkgroup": 7 }), serde_json::json!([]));
        bad.sources[0].kind = SourceKind::Stream { url: "rtsp://feeds.example.com/1".into() };
        assert!(bad.problem().unwrap().contains("http:// or https://"));
        assert_eq!(stream_address("http://feeds.example.com/"), "feeds.example.com");
    }

    /// A value outside its range (crate::limits) is held to it in the config itself, and each one held
    /// is said; held again, nothing changes and nothing is said.
    #[test]
    fn values_outside_their_ranges_are_clamped_and_said() {
        let mut c = Config::default();
        c.recording.max_recorders = 300;
        c.recording.call_timeout_s = 60.0;
        c.recording.digital_level_db = -30.0;
        c.systems.push(System { short_name: "dcfd".into(), recording: RecordingOverride { tone_steady_db: Some(2.0), ..Default::default() }, ..Default::default() });
        let mut row = Channel::new(154_430_000.0, ConvMode::Fm);
        row.bandwidth_khz = Some(30.0);
        let demod = Demod { squelch_hang_ms: Some(5000.0), ..Default::default() };
        c.conventional.push(Conventional { short_name: "fire".into(), squelch_db: 1.0, demod, channels: vec![row], recording: RecordingOverride { max_call_s: Some(7200.0), ..Default::default() }, ..Default::default() });
        assert_eq!(
            c.hold_to_limits(),
            [
                "recording.callTimeoutS 60 is outside 1–30: 30 is used",
                "recording.digitalLevelDb -30 is outside -20–20: -20 is used",
                "recording.maxRecorders 300 is outside 1–256: 256 is used",
                "dcfd: recording.toneSteadyDb 2 is outside 6–20: 6 is used",
                "fire: recording.maxCallS 7200 is outside 0–3600: 3600 is used",
                "fire: squelchDb 1 is outside 3–40: 3 is used",
                "fire: demod.squelchHangMs 5000 is outside 0–1000: 1000 is used",
                "fire: channel 154.43000 MHz bandwidthKhz 30 is outside 4–20: 20 is used",
            ]
        );
        assert_eq!((c.recording.call_timeout_s, c.recording.digital_level_db, c.recording.max_recorders), (30.0, -20.0, 256));
        assert_eq!(c.systems[0].recording.tone_steady_db, Some(6.0));
        let fire = &c.conventional[0];
        assert_eq!((fire.recording.max_call_s, fire.squelch_db, fire.demod.squelch_hang_ms, fire.channels[0].bandwidth_khz), (Some(3600.0), 3.0, Some(1000.0), Some(20.0)));
        assert_eq!(fire.recording.call_timeout_s, None, "a rule it doesn't give stays not given");
        assert!(c.problem().is_none_or(|p| !p.contains("bandwidth") && !p.contains("hang")), "held, not refused");
        assert!(c.hold_to_limits().is_empty(), "held once");
        assert!(Config::default().hold_to_limits().is_empty(), "the defaults are in range");
    }

    /// A channel's `denoiseDb` (0: off on it) goes to the engine with it; one without is as its system, and
    /// written without.
    #[test]
    fn a_channel_has_its_own_denoise_if_it_says_so() {
        let c = Config::from_json(r#"{ "conventional": [{ "shortName": "fire", "channels": [{ "freqHz": 154430000, "denoiseDb": 9 }, { "freqHz": 155100000, "mode": "am" }, { "freqHz": 155200000, "denoiseDb": 0 }] }] }"#).unwrap();
        assert_eq!(c.engine_channels().iter().map(|e| e.denoise_db).collect::<Vec<_>>(), [Some(9.0), None, Some(0.0)]);
        let rows = serde_json::to_value(&c.conventional[0].channels).unwrap();
        assert_eq!((&rows[0]["denoiseDb"], rows[1].get("denoiseDb")), (&serde_json::json!(9), None));
        let half = r#"{ "conventional": [{ "shortName": "fire", "channels": [{ "freqHz": 154430000, "denoiseDb": 9.5 }] }] }"#;
        assert!(Config::from_json(half).is_err(), "whole dB, as other whole numbers are read");
    }

    /// A system's `denoiseDb` is its calls' (trunked ones' too), a conventional system's own over the
    /// Recording tab's; whether an .m4a is made of them is the finisher's to say, not the config's.
    #[test]
    fn a_systems_calls_are_denoised_as_its_recording_says() {
        let c = Config::from_json(r#"{ "recording": { "denoiseDb": 9, "m4a": { "encoder": "none" } }, "conventional": [{ "shortName": "fire", "recording": { "denoiseDb": 0 }, "channels": [{ "freqHz": 154430000 }] }] }"#).unwrap();
        assert_eq!(c.recording.save_rules().analog_denoise_db, 9.0);
        assert_eq!(c.recording.with(&c.conventional[0].recording).save_rules().analog_denoise_db, 0.0);
        assert_eq!(Recording::default().denoise_db, 0, "off unless asked");
        let mut far = Config::from_json(r#"{ "recording": { "denoiseDb": 40 } }"#).unwrap();
        assert!(!far.hold_to_limits().is_empty() && far.recording.denoise_db == 30);
    }

    /// What is levelled by itself: the whole call, as it always was, unless asked for; each system's own wins, and
    /// whether calls are levelled at all is as it was.
    #[test]
    fn calls_are_levelled_whole_unless_asked() {
        let rules = |recording: &str| {
            let json = format!(r#"{{ {recording} "systems": [{{ "shortName": "a", "sites": [{{ "controlChannelsHz": [851012500] }}] }}, {{ "shortName": "b", "sites": [{{ "controlChannelsHz": [851512500] }}], "recording": {{ "normalizeBy": "transmission" }} }}],
                "conventional": [{{ "shortName": "c", "recording": {{ "normalizeBy": "call" }}, "channels": [{{ "freqHz": 155000000 }}] }}] }}"#);
            let c = Config::from_json(&json).unwrap();
            c.engine_config(0.0, &Default::default()).systems.iter().map(|s| s.save.normalize).collect::<Vec<_>>()
        };
        use Normalize::*;
        // Configs from before there was a choice.
        assert_eq!(rules(""), [Call, Transmission, Call]);
        assert_eq!(rules(r#""recording": { "normalizeAudio": true },"#), [Call, Transmission, Call]);
        assert_eq!(rules(r#""recording": { "normalizeAudio": false },"#), [Off; 3]);
        assert_eq!(rules(r#""recording": { "normalizeBy": "Transmission" },"#), [Transmission, Transmission, Call]);
        assert!(Config::from_json(r#"{ "recording": { "normalizeBy": "talker" } }"#).is_err());
        // Saved and read again, a system's own is its own.
        let c = Config::from_json(r#"{ "systems": [{ "shortName": "a", "recording": { "normalizeBy": "transmission" }, "sites": [{ "controlChannelsHz": [851012500] }] }] }"#).unwrap();
        let saved = serde_json::to_value(&c).unwrap();
        assert_eq!((&saved["recording"]["normalizeBy"], &saved["systems"][0]["recording"]["normalizeBy"]), (&"call".into(), &"transmission".into()));
    }

    /// How decoded voice sounds is each system's, trunked or conventional: the Recording tab's where it says nothing.
    #[test]
    fn each_system_has_its_own_sound() {
        use trunk_core::mbe::{Profile, Sound};
        let c = Config::from_json(r#"{ "recording": { "vocoder": "mbelib", "quietDb": 6 },
            "systems": [{ "shortName": "a", "sites": [{ "controlChannelsHz": [851012500] }] }, { "shortName": "b", "sites": [{ "controlChannelsHz": [851512500] }], "recording": { "vocoder": "radio", "quietDb": 0 } }],
            "conventional": [{ "shortName": "c", "recording": { "ambeVocoder": "standard" }, "channels": [{ "freqHz": 155000000, "mode": "dmr" }] }] }"#).unwrap();
        let got: Vec<_> = c.engine_config(0.0, &Default::default()).systems.iter().map(|s| (s.short_name.clone(), s.sound)).collect();
        let want = |s: &str, imbe, ambe, quiet_db| (s.to_string(), Sound { imbe, ambe, quiet_db });
        // (A `vocoder` alone, as every config had it, is Phase 1's and ProVoice's: the rest are played as they were.)
        assert_eq!(got, [want("a", Profile::Mbelib, Profile::Enhanced, 6.0), want("b", Profile::Radio, Profile::Enhanced, 0.0), want("c", Profile::Mbelib, Profile::Standard, 6.0)]);
        assert_eq!(Recording::default().sound(), Sound::default(), "the decoder's own, unless asked");
    }

    /// Every range is some setting's: [`Config::hold_to_limits`] holds each one in [`limits::ALL`].
    #[test]
    fn every_range_is_held() {
        let mut c = Config::default();
        let r = &mut c.recording;
        (r.call_timeout_s, r.min_call_s, r.max_call_s, r.min_transmission_s, r.digital_level_db, r.analog_level_db, r.tone_steady_db, r.quiet_db) = (-1.0, -1.0, -1.0, -1.0, -99.0, -99.0, -1.0, -1.0);
        (r.preroll_s, r.max_recorders, r.m4a.bitrate_kbps, r.ram_spool.size_mb, r.denoise_db, c.storage.commit_seconds) = (-1.0, 0, 0, 0, 31, 0);
        let mut row = Channel::new(154_430_000.0, ConvMode::Fm);
        (row.squelch_db, row.bandwidth_khz, row.denoise_db) = (Some(0.0), Some(0.0), Some(31));
        let demod = Demod { am_low_cut_hz: Some(-1.0), squelch_open_ms: Some(-1.0), squelch_hang_ms: Some(-1.0), ..Default::default() };
        c.conventional.push(Conventional { short_name: "fire".into(), squelch_db: 0.0, demod, channels: vec![row], ..Default::default() });
        let said = c.hold_to_limits();
        for l in limits::ALL {
            assert!(said.iter().any(|s| s.contains(&format!("{} ", l.key()))), "{} is held: {said:?}", l.at);
        }
        assert_eq!(said.len(), limits::ALL.len());
    }

    /// The folders the recorder writes to are full paths (#211): a relative one would be read
    /// from another folder by a plugin. `~` is the recorder's home, expanded when it reads a config.
    #[test]
    fn folders_are_full_paths() {
        for p in ["/data/recordings", "C:\\Recordings", "d:/calls", "\\\\nas\\calls", "~", "~/TrunkRecorderPro", " /x "] {
            assert_eq!(folder_problem(p), None, "{p}");
        }
        for p in ["recordings", "./recordings", "../calls", "~bob/calls", "C:calls"] {
            assert!(folder_problem(p).unwrap().contains("isn't a full path"), "{p}");
        }
        assert_eq!(folder_problem("  ").as_deref(), Some("Choose a folder."));
        let cfg = |dir: &str, iq: &str| Config::from_value(serde_json::json!({ "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 851000000, "rateHz": 2400000, "gainDb": 30, "agc": false, "ppm": 0 }], "recording": { "captureDir": dir }, "diagnostics": { "captureDir": iq } })).unwrap();
        let home = cfg("~/calls", "~");
        assert_eq!((home.recording.capture_dir.as_str(), home.diagnostics.capture_dir.as_str()), (super::home().join("calls").display().to_string().as_str(), super::home().display().to_string().as_str()));
        assert!(cfg("recordings", "").problem().unwrap().starts_with("Recordings folder: \"recordings\" isn't a full path"));
        assert!(cfg("/data/recordings", "iq").problem().unwrap().starts_with("IQ capture folder:"));
        assert!(!cfg("/data/recordings", "").problem().unwrap_or_default().contains("folder"), "an empty IQ capture folder is the recordings folder's");
    }

    /// The interface's table of system kinds is this one's (`TRP_WRITE=1` writes it).
    /// The config's trunked kinds are the SDK's, by name, and the SDK's one more: conventional.
    #[test]
    fn the_config_kinds_are_the_sdks() {
        use trunk_recorder_plugin::SystemKind as Sdk;
        assert_eq!(SystemKind::ALL.iter().map(|k| Sdk::from(*k).name()).collect::<Vec<_>>(), SystemKind::ALL.iter().map(|k| k.name()).collect::<Vec<_>>());
        assert_eq!(Sdk::ALL.len(), SystemKind::ALL.len() + 1);
    }

    #[test]
    fn the_webs_source_kinds_are_these() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/src/sourceKinds.gen.ts");
        let ts = source_kinds_ts();
        if std::env::var_os("TRP_WRITE").is_some() {
            std::fs::write(&path, &ts).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), ts, "web/src/sourceKinds.gen.ts is out of date: TRP_WRITE=1 cargo test -p trunk-app the_webs_source_kinds_are_these");
    }

    /// The keys the interface writes a system's own settings for a plugin under are those read here.
    #[test]
    fn the_webs_plugin_keys_are_these() {
        let ts = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/src/protocol.ts")).unwrap();
        for (name, key) in [("OVERRIDE", OVERRIDE), ("PER_SITE", PER_SITE)] {
            assert!(ts.contains(&format!("export const {name} = \"{key}\";")), "protocol.ts's {name} isn't {key:?}");
        }
    }

    #[test]
    fn the_webs_pattern_kinds_are_these() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/src/patternKinds.gen.ts");
        let ts = pattern_kinds_ts();
        if std::env::var_os("TRP_WRITE").is_some() {
            std::fs::write(&path, &ts).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), ts, "web/src/patternKinds.gen.ts is out of date: TRP_WRITE=1 cargo test -p trunk-app the_webs_pattern_kinds_are_these");
    }

    #[test]
    fn the_webs_system_kinds_are_these() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/src/systemKinds.gen.ts");
        let ts = system_kinds_ts();
        if std::env::var_os("TRP_WRITE").is_some() {
            std::fs::write(&path, &ts).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), ts, "web/src/systemKinds.gen.ts is out of date: TRP_WRITE=1 cargo test -p trunk-app the_webs_system_kinds_are_these");
    }

    /// Every system gets an id the first time a config is read or set, a
    /// second with the same id one of its own, and an id is never given
    /// twice, not even after its system is removed.
    #[test]
    fn systems_get_ids_never_given_twice() {
        let mut c = Config::from_json(r#"{"systems":[{"shortName":"a"},{"shortName":"b","id":7}],"conventional":[{"shortName":"c"}]}"#).unwrap();
        assert_eq!(c.system_ids().collect::<Vec<_>>(), [(SystemId(8), "a"), (SystemId(7), "b"), (SystemId(9), "c")]);
        assert_eq!(c.next_system_id, 10);
        c.systems.remove(1);
        c.systems.push(System { short_name: "d".into(), ..Default::default() });
        c.conventional[0].id = SystemId(8);
        c.assign_system_ids();
        assert_eq!(c.system_ids().collect::<Vec<_>>(), [(SystemId(8), "a"), (SystemId(10), "d"), (SystemId(11), "c")], "a new one past the removed 7; a copied id made its own");
        let saved = serde_json::to_value(&c).unwrap();
        assert_eq!((saved["systems"][0]["id"].as_u64(), saved["nextSystemId"].as_u64()), (Some(8), Some(12)));
    }

    /// A config says its shape: one newer than this recorder reads is refused, saying so, rather
    /// than read wrong; one without (older) is upgraded; either way it's saved as this one's.
    #[test]
    fn a_config_newer_than_the_recorder_is_refused() {
        let newer = format!(r#"{{ "configVersion": {}, "systems": [] }}"#, CONFIG_VERSION + 1);
        let err = Config::from_json(&newer).unwrap_err().to_string();
        assert!(err.contains("saved by a newer Trunk Recorder Pro") && err.contains("Update Trunk Recorder Pro"), "{err}");
        let old = Config::from_json(r#"{ "plugins": { "x": { "enabled": true } } }"#).unwrap();
        assert_eq!(old.config_version, CONFIG_VERSION);
        assert!(!old.notes.is_empty(), "upgraded, and said: it's saved");
        assert_eq!(serde_json::to_value(&old).unwrap()["configVersion"], CONFIG_VERSION);
        let now = Config::from_json(&format!(r#"{{ "configVersion": {CONFIG_VERSION} }}"#)).unwrap();
        assert!(now.notes.is_empty(), "nothing to upgrade");
    }

    /// A plugin with several copies names each, its own; each copy its own number, below `nextCopyId`.
    #[test]
    fn a_plugins_copies_are_numbered_and_named() {
        let read = |p: serde_json::Value| Config::from_value(serde_json::json!({ "configVersion": 1, "plugins": { "o": p } })).unwrap().name_problem();
        assert_eq!(read(serde_json::json!({ "nextCopyId": 2, "copies": [{ "id": 1 }] })), None, "one copy needn't be named");
        assert_eq!(read(serde_json::json!({ "nextCopyId": 3, "copies": [{ "id": 1, "name": "a" }, { "id": 2 }] })).as_deref(), Some("Plugin o: copy 2 needs a name (a plugin with several copies names each)."));
        assert_eq!(read(serde_json::json!({ "nextCopyId": 3, "copies": [{ "id": 1, "name": "A" }, { "id": 2, "name": "a " }] })).as_deref(), Some("Plugin o: two copies are named \"a\"."));
        assert_eq!(read(serde_json::json!({ "nextCopyId": 3, "copies": [{ "id": 2, "name": "a" }, { "id": 2, "name": "b" }] })).as_deref(), Some("Plugin o: two copies are numbered 2."));
        assert_eq!(read(serde_json::json!({ "nextCopyId": 2, "copies": [{ "id": 2 }] })).as_deref(), Some("Plugin o: copy 2 is numbered at or above nextCopyId (2)."));
        let mut p = PluginSetup::default();
        let (b, c) = (p.add_copy("b"), p.add_copy("c"));
        p.copies.retain(|x| x.id != c);
        assert_eq!((b, p.add_copy("d")), (CopyId(2), CopyId(4)), "a removed copy's number isn't given again");
        let (e, f) = (p.add_copy(" B "), p.add_copy("b"));
        assert_eq!([e, f].map(|n| p.copy(n).unwrap().name.clone()), ["B 2", "b 3"], "a name that's taken is numbered");
    }

    /// A copy's label and back; one that isn't a copy's is a plugin's id.
    #[test]
    fn a_copys_label_reads_back() {
        for (n, label) in [(CopyId::FIRST, "o"), (CopyId(2), "o#2"), (CopyId(31), "o#31")] {
            assert_eq!((n.label("o"), CopyId::parse(label)), (label.to_string(), ("o", n)));
        }
        for id in ["o#1", "o#0", "o#x", "o#"] {
            assert_eq!(CopyId::parse(id), (id, CopyId::FIRST));
        }
    }

    /// What names a copy that goes, goes: a copy removed (its plugin's others stay), and a plugin
    /// uninstalled (all of its), in every system, trunked or conventional, and at the top.
    #[test]
    fn what_names_a_gone_copy_goes() {
        let cfg = Config::from_value(serde_json::json!({
            "configVersion": 1,
            "plugins": { "o": { "nextCopyId": 3, "copies": [{ "id": 1, "name": "a" }] }, "r": { "nextCopyId": 2, "copies": [{ "id": 1 }] } },
            "pluginDelays": [{ "delayS": 1 }, { "plugins": ["o#2"], "delayS": 2 }, { "plugins": ["o", "o#2"], "delayS": 3 }],
            "systems": [{ "shortName": "t", "plugins": { "o": { "1": { "k": 1 }, "2": { "k": 2 } }, "gone": { "1": { "k": 3 } } }, "pluginDelays": [{ "plugins": ["o#2", "r"], "delayS": 4 }] }],
            "conventional": [{ "shortName": "c", "channels": [], "plugins": { "o": { "2": { "k": 2 } } }, "pluginDelays": [{ "plugins": ["o"], "delayS": 5 }] }]
        }))
        .unwrap();
        let left = |c: &Config| {
            let rules = |d: &[DelayRule]| d.iter().map(|r| r.plugins.join("+")).collect::<Vec<_>>().join(" ");
            let settings = |p: &SystemPlugins| p.iter().flat_map(|(id, x)| x.keys().map(|n| n.label(id))).collect::<Vec<_>>().join(" ");
            [rules(&c.plugin_delays), settings(&c.systems[0].plugins), rules(&c.systems[0].plugin_delays), settings(&c.conventional[0].plugins), rules(&c.conventional[0].plugin_delays)]
        };
        let mut c = cfg.clone();
        c.drop_gone_copies();
        assert_eq!(left(&c), [" o", "gone o", "r", "", "o"], "copy 2's go, the first's stay, and those of a plugin with no entry");
        let mut c = cfg;
        c.forget_plugin("o");
        assert_eq!(left(&c), ["", "gone", "r", "", ""], "the rule for every plugin stays");
        assert!(!c.plugins.contains_key("o") && c.plugin_delays.len() == 1);
    }

    /// A config restored from before a system was removed: the systems it numbered as it was read are numbered again
    /// above every id the call store keeps, and new ones from then on; the ids it already had stay (a system renamed
    /// keeps its calls).
    #[test]
    fn a_restored_config_numbers_new_systems_above_the_stores() {
        // Saved with systems 1 and 2 (its next id 3); since, 3 was added and removed, so the store keeps 1 to 3.
        let mut c = Config::from_json(r#"{"nextSystemId":3,"systems":[{"shortName":"a","id":1},{"shortName":"renamed","id":2},{"shortName":"new"}],"conventional":[{"shortName":"conv"}]}"#).unwrap();
        assert_eq!((c.id_of("new"), c.id_of("conv")), (Some(SystemId(3)), Some(SystemId(4))), "as read, from its own count: the removed one's 3 among them");
        assert!(c.keep_ids_from(4));
        assert_eq!(c.system_ids().collect::<Vec<_>>(), [(SystemId(1), "a"), (SystemId(2), "renamed"), (SystemId(5), "new"), (SystemId(4), "conv")], "only the one under the store's");
        assert_eq!(c.next_system_id, 6);
        assert!(!c.keep_ids_from(4), "once: its ids are its own from then on");
        c.systems.push(System { short_name: "later".into(), ..Default::default() });
        c.assign_system_ids();
        assert_eq!(c.id_of("later"), Some(SystemId(6)));
        // Read above the store's already: as it was.
        let mut c = Config::from_json(r#"{"nextSystemId":9,"systems":[{"shortName":"x"}]}"#).unwrap();
        assert!(!c.keep_ids_from(4));
        assert_eq!((c.id_of("x"), c.next_system_id), (Some(SystemId(9)), 10));
    }

    #[test]
    fn storage_defaults_to_300_second_commits_and_120_days() {
        let c = Config::from_value(serde_json::json!({})).unwrap();
        assert_eq!((c.storage.commit_seconds, c.storage.retention_days, c.storage.registry_radios, c.storage.registry_days), (300, 120, 20_000, 365));
        let c = Config::from_value(serde_json::json!({ "storage": { "commitSeconds": 60, "retentionDays": 0 } })).unwrap();
        assert_eq!((c.storage.commit_seconds, c.storage.retention_days, c.storage.backend), (60, 0, StorageBackend::Sqlite));
        let c = Config::from_value(serde_json::json!({ "storage": { "backend": "postgres", "url": "postgres://trp@db/trunk" } })).unwrap();
        assert_eq!((c.storage.backend, c.storage.url.as_str(), c.storage.commit_seconds), (StorageBackend::Postgres, "postgres://trp@db/trunk", 300));
    }

    /// A call sign heard on a frequency goes into its system's licenses there (trunked or
    /// conventional, on the raster): over a lookup's (keeping its name only for the same
    /// call sign) and another heard, never over the user's.
    #[test]
    fn a_call_sign_heard_goes_in_by_frequency() {
        let mut c: Config = serde_json::from_value(serde_json::json!({
            "systems": [{ "shortName": "dcfd", "sites": [{ "controlChannelsHz": [857987500] }],
                          "fcc": { "859087500": { "callSign": "KNJA391", "name": "DISTRICT OF COLUMBIA", "from": "lookup" },
                                   "860000000": { "callSign": "WMINE1" } } }],
            "conventional": [{ "shortName": "county", "channels": [] }]
        }))
        .unwrap();
        assert!(!c.learn_call_sign("dcfd", 859_987_500.0, "knje616"), "not a call sign as sent");
        assert!(!c.learn_call_sign("dcfd", 0.0, "KNJE616"));
        assert!(c.learn_call_sign("dcfd", 859_987_600.0, "KNJE616"));
        let f = &c.systems[0].fcc;
        assert_eq!(f["859987500"], FccLicense { call_sign: "KNJE616".into(), name: String::new(), from: FccFrom::Air });
        // The same again: nothing. The lookup's, confirmed: its name kept.
        assert!(!c.learn_call_sign("dcfd", 859_987_500.0, "KNJE616"));
        assert!(c.learn_call_sign("dcfd", 859_087_500.0, "KNJA391"));
        assert_eq!(c.systems[0].fcc["859087500"], FccLicense { call_sign: "KNJA391".into(), name: "DISTRICT OF COLUMBIA".into(), from: FccFrom::Air });
        // The user's stays; a conventional system's go in too.
        assert!(!c.learn_call_sign("dcfd", 860_000_000.0, "KNJA391"));
        assert!(c.learn_call_sign("county", 155_475_000.0, "KQX123"));
        assert_eq!(c.conventional[0].fcc["155475000"].call_sign, "KQX123");
        assert!(!c.learn_call_sign("nope", 155_475_000.0, "KQX123"));
    }

    /// The license that names a system: its control channel's, else the call sign on the most frequencies.
    #[test]
    fn the_license_that_names_a_system() {
        let lic = |c: &str| FccLicense { call_sign: c.into(), ..Default::default() };
        let fcc: FccLicenses = [("859087500", lic("KNJA391")), ("859987500", lic("KNJE616")), ("860012500", lic("KNJE616"))].into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        assert_eq!(fcc_primary(&fcc, &[857_987_500.0]).map(|l| l.call_sign.as_str()), Some("KNJE616"));
        assert_eq!(fcc_primary(&fcc, &[857_987_500.0, 859_087_500.0]).map(|l| l.call_sign.as_str()), Some("KNJA391"));
        assert_eq!(fcc_primary(&FccLicenses::new(), &[857_987_500.0]), None);
        // Optional: none written when there are none; `from` the user's when left out.
        assert!(serde_json::to_value(System::default()).unwrap().get("fcc").is_none());
        let sys: System = serde_json::from_value(serde_json::json!({ "shortName": "x", "fcc": { "857987500": { "callSign": "WPXT459" } } })).unwrap();
        assert_eq!(sys.fcc["857987500"].from, FccFrom::User);
        assert_eq!(serde_json::to_value(&sys).unwrap()["fcc"], serde_json::json!({ "857987500": { "callSign": "WPXT459" } }));
    }

    /// A system's signals are saved as written, a newer version's keys kept; none, no field.
    #[test]
    fn signals_round_trip() {
        assert!(serde_json::to_value(System::default()).unwrap().get("signals").is_none());
        let page = serde_json::json!({ "id": "NORWALK_EMS", "name": "Norwalk EMS page", "pattern": "two_tone", "tonesHz": [781.25, 875.0], "lengthsS": [0.98, 2.98], "talkgroups": ["20341"], "color": "red" });
        let sys: System = serde_json::from_value(serde_json::json!({ "shortName": "x", "signals": [page.clone(), { "id": "SIREN_SIGNAL_1", "pattern": "digits", "digits": "091363" }, { "id": "NEWER", "pattern": "chirp" }] })).unwrap();
        assert_eq!((sys.signals[0].tones_hz.clone(), sys.signals[1].digits.as_str()), (vec![781.25, 875.0], "091363"));
        let back = serde_json::to_value(&sys).unwrap();
        assert_eq!(back["signals"][0], page);
        assert_eq!(back["signals"][1], serde_json::json!({ "id": "SIREN_SIGNAL_1", "pattern": "digits", "digits": "091363" }), "defaults left out");
        // A pattern this version doesn't know reads as Other, a problem, which Start says; the engine leaves it out.
        assert_eq!(*sys.signals[2].pattern, PatternKind::Other);
        assert_eq!(back["signals"][2], serde_json::json!({ "id": "NEWER", "pattern": "chirp" }), "saved back as written");
        assert_eq!(engine_signals(&sys.signals).iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["NORWALK_EMS", "SIREN_SIGNAL_1"]);
        assert_eq!(signals_problem("x", &sys.signals).unwrap(), "x: Signal NEWER: its pattern chirp isn't one this version knows.");
    }

    #[test]
    fn signals_say_whats_wrong() {
        assert_eq!(SignalDef::id_from(" Norwalk EMS 1 page! "), "NORWALK_EMS_1_PAGE");
        let def = |v: serde_json::Value| -> SignalDef { serde_json::from_value(v).unwrap() };
        assert_eq!(def(serde_json::json!({ "id": "A", "pattern": "two_tone", "tonesHz": [400.0, 500.0] })).problem(), None);
        assert!(def(serde_json::json!({ "pattern": "two_tone", "tonesHz": [400.0, 500.0] })).problem().unwrap().contains("needs an id"));
        assert!(def(serde_json::json!({ "id": "A B", "pattern": "long", "tonesHz": [400.0] })).problem().unwrap().contains("letters, digits"));
        assert!(def(serde_json::json!({ "id": "A", "pattern": "two_tone", "tonesHz": [400.0] })).problem().unwrap().contains("two tones"));
        assert!(def(serde_json::json!({ "id": "A", "pattern": "digits" })).problem().unwrap().contains("which digits"));
        // Tones a source can hear: in the audio (300–3500 Hz), or only in a Phase 2 tone frame
        // (taken, and its note says so); one neither can carry is refused.
        for hz in [296.5, 3824.0, 200.0] {
            let d = def(serde_json::json!({ "id": "A", "pattern": "long", "tonesHz": [hz] }));
            assert_eq!(d.problem(), None, "{hz} Hz");
            let note = trunk_core::dsp::inband::signal::tolerance_note(PatternKind::Long, &[hz as f32], false, 0.0);
            assert_eq!(note.contains("only a P25 Phase 2 tone frame can carry it"), hz != 296.5, "{hz} Hz: {note}");
        }
        for hz in [100.0, 3900.0, 0.0] {
            let p = def(serde_json::json!({ "id": "A", "pattern": "long", "tonesHz": [hz] })).problem().unwrap_or_default();
            assert!(p.contains("is never heard") && p.contains("300 to 3500 Hz in the audio"), "{hz} Hz: {p}");
        }
        let two = [def(serde_json::json!({ "id": "A", "pattern": "morse", "digits": "W1AW" })), def(serde_json::json!({ "id": "A", "pattern": "long", "tonesHz": [1000.0] }))];
        assert!(signals_problem("x", &two).unwrap().contains("two signals are called A"));
    }

    /// A system's `keys` that named a file (before key sources) becomes a source named after the file;
    /// systems that named the same file share it, and one already a source's name is left as it is.
    #[test]
    fn a_keys_file_named_by_a_system_becomes_a_key_source() {
        let dir = std::env::temp_dir().join(format!("trunk-config-keys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = dir.join("config.json");
        std::fs::write(
            &cfg,
            serde_json::json!({
                "keys": { "keys": { "file": "other.json" } },
                "systems": [{ "shortName": "a", "keys": "keys.json" }, { "shortName": "b", "keys": "keys.json" }, { "shortName": "c", "keys": "keys" }],
                "conventional": [{ "shortName": "v", "keys": "/etc/radio/county.ekc" }]
            })
            .to_string(),
        )
        .unwrap();
        let c = Config::load(&cfg).unwrap();
        let named: Vec<&str> = c.systems.iter().map(|s| s.keys.as_str()).collect();
        assert_eq!(named, ["keys-2", "keys-2", "keys"]);
        assert_eq!(c.keys["keys-2"].file, "keys.json");
        assert_eq!(c.conventional[0].keys, "county");
        assert_eq!(c.keys["county"].file, "/etc/radio/county.ekc");
        assert_eq!(c.keys.len(), 3);
    }

    /// A source is read once however many systems name it; one no system names isn't read at all.
    #[test]
    fn a_key_source_is_read_once_for_the_systems_that_name_it() {
        let dir = std::env::temp_dir().join(format!("trunk-config-keysrc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("k.json"), r#"{ "keys": [{ "algId": "0xAA", "keyId": 1, "key": "1234567890" }] }"#).unwrap();
        let cc = vec![851_012_500.0];
        let sys = |n: &str, k: &str| System { keys: k.into(), ..System::one_site(n, Site { control_channels_hz: cc.clone(), ..Default::default() }) };
        let mut c = Config { systems: vec![sys("a", "county"), sys("b", "county"), sys("c", "")], ..Default::default() };
        c.keys.insert("county".into(), KeySource { file: "k.json".into(), ..Default::default() });
        c.keys.insert("unused".into(), KeySource { file: "missing.json".into(), ..Default::default() });
        let l = c.load_keys(&dir.join("config.json"), &|_| None).unwrap();
        assert_eq!(l.len(), 1);
        assert_eq!((l[0].name.as_str(), l[0].systems.clone(), l[0].ring.as_ref().unwrap().keys().len()), ("county", vec!["a".to_string(), "b".to_string()], 1));
        assert!(c.lockable(&dir.join("config.json")).is_empty(), "a JSON file has no password");
        c.systems[2].keys = "nope".into();
        assert!(c.load_keys(&dir.join("config.json"), &|_| None).err().unwrap().contains("no key source \"nope\""));
    }

    #[test]
    fn usrp_label_names_the_device() {
        let label = |args: &str| serde_json::from_str::<Source>(&format!(r#"{{"type":"usrp","args":"{args}","centerHz":0,"rateHz":8e6}}"#)).unwrap().label();
        assert_eq!(label(""), "USRP (first)");
        assert_eq!(label("num_recv_frames=256"), "USRP (first)");
        assert_eq!(label("serial=31A, num_recv_frames=256"), "USRP serial=31A");
    }

    #[test]
    fn am_channels_and_demod_settings() {
        let c: Config = serde_json::from_str(
            r#"{
                "conventional": [{ "demod": { "fmDeemphasis": false, "amLevel": "slow", "amLowCutHz": 0, "squelchHangMs": 150 }, "channels": [
                    { "freqHz": 119100000, "mode": "am", "name": "Tower" },
                    { "freqHz": 128100000, "mode": "am", "bandwidthKhz": 6 },
                    { "freqHz": 243000000, "mode": "am", "name": "Guard" },
                    { "freqHz": 154430000, "mode": "fm", "bandwidthKhz": 16 } ] }],
                "sources": [{ "type": "file", "path": "x.cu8", "centerHz": 150000000, "rateHz": 240000000, "realtime": false }]
            }"#,
        )
        .unwrap();
        let e = c.engine_config(0.0, &Default::default());
        let t: Vec<_> = e.conventional.iter().map(|x| (x.mode, x.analog.half_bw_hz)).collect();
        assert_eq!(t, [(ConvMode::Am, 5500.0), (ConvMode::Am, 3000.0), (ConvMode::Am, 8000.0), (ConvMode::Fm, 8000.0)]);
        let a = &e.conventional[0].analog;
        assert_eq!((a.deemph_tau_s, a.level_tau_s, a.low_cut_hz, a.squelch.hang_s), (0.0, trunk_core::dsp::am::LEVEL_SLOW_S, 0.0, 0.15));
        assert_eq!(e.conventional[0].info.as_ref().unwrap().mode, "A");
        // Defaults aren't written back.
        let d = Conventional::default();
        assert!(!serde_json::to_string(&d).unwrap().contains("demod"));
        // Out of range: held as the config comes in, not refused.
        let mut wide = c.clone();
        wide.conventional[0].demod.squelch_hang_ms = Some(5000.0);
        wide.conventional[0].channels[1].bandwidth_khz = Some(40.0);
        assert_eq!(wide.hold_to_limits().len(), 2);
        assert_eq!(wide.problem(), None);
        assert_eq!((wide.conventional[0].demod.squelch_hang_ms, wide.conventional[0].channels[1].bandwidth_khz), (Some(1000.0), Some(20.0)));
        let mut bad = c;
        bad.conventional[0].channels[0].code = "100.0".into();
        assert!(bad.problem().unwrap().contains("AM channels carry no tone"), "{:?}", bad.problem());
    }

    #[test]
    fn conventional_only_config() {
        let mut c: Config = serde_json::from_str(
            r#"{
                "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 0, "rateHz": 2400000, "agc": true, "ppm": 0 }],
                "conventional": [{ "channels": [
                    { "freqHz": 154430000, "mode": "fm", "name": "County Fire Dispatch", "talkgroup": 1001 },
                    { "freqHz": 154100000, "mode": "p25", "squelchDb": 12 },
                    { "freqHz": 453000000, "enabled": false }
                ] }]
            }"#,
        )
        .unwrap();
        assert_eq!(c.conventional[0].squelch_db, 8.0);
        assert_eq!(c.conventional[0].channels[2].mode, ConvMode::Fm);
        // No control channels: the centre is placed over the enabled channels.
        assert_eq!(c.problem(), None);
        let center = c.resolved_centers()[0];
        assert!((center - 154_265_000.0).abs() < 100_000.0, "center {center}");
        let e = c.engine_config(0.0, &Default::default());
        assert!(e.systems.iter().all(SystemConfig::is_conventional));
        assert_eq!(e.conventional.len(), 2);
        assert_eq!(e.conventional[0].talkgroup, Some(1001));
        assert_eq!(e.conventional[0].info.as_ref().unwrap().alpha_tag, "County Fire Dispatch");
        assert_eq!((e.conventional[1].talkgroup, e.conventional[1].default_talkgroup), (None, 154100));
        assert_eq!(e.conventional[1].squelch_db, Some(12.0));
        assert!(e.conventional[1].info.is_none());
        // Enabling the far channel no longer fits one dongle.
        c.conventional[0].channels[2].enabled = true;
        assert!(c.problem().unwrap().contains("too far apart for your radios"));
        c.conventional[0].channels.clear();
        assert!(c.problem().unwrap().contains("conventional channel"));
    }

    /// A choice the config doesn't list is an error when it's read (as a
    /// wrong type is); an empty one is the default, as it always meant.
    #[test]
    fn a_choice_not_listed_is_refused() {
        let sys = |kind: &str, modulation: &str| Config::from_json(&format!(r#"{{ "systems": [{{ "shortName": "a", "type": "{kind}", "sites": [{{ "modulation": "{modulation}" }}] }}] }}"#));
        let c = sys("smartnet", "qpsk").unwrap();
        assert_eq!((c.systems[0].kind, c.systems[0].sites[0].modulation), (SystemKind::Smartnet, Modulation::Qpsk));
        let e = sys("P25x", "auto").err().unwrap().to_string();
        assert!(e.contains("P25x") && e.contains("smartnet"), "{e}");
        assert!(sys("p25", "both").is_err());
        let c = sys("", "").unwrap();
        assert_eq!((c.systems[0].kind, c.systems[0].sites[0].modulation), (SystemKind::P25, Modulation::Auto));
        let c = Config::from_json(r#"{ "log": { "color": "" }, "recording": { "vocoder": "", "m4a": { "encoder": "none" } } }"#).unwrap();
        assert_eq!((c.log.color, c.recording.vocoder, c.recording.m4a.encoder), (LogColor::Auto, Vocoder::Radio, M4aEncoder::None));
        let back = serde_json::to_value(&c).unwrap();
        assert_eq!((back["log"]["color"].as_str(), back["recording"]["vocoder"].as_str()), (Some(""), Some("radio")), "saved as the interface writes them");
    }

    /// A conventional system names what its digital channels hear by its own
    /// talkgroup file, not by a trunked system's.
    #[test]
    fn a_conventional_system_has_its_own_talkgroup_file() {
        let c: Config = serde_json::from_str(
            r#"{
                "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000, "agc": true, "ppm": 0 }],
                "systems": [{ "shortName": "county", "sites": [{ "controlChannelsHz": [155500000] }] }],
                "conventional": [{ "shortName": "fire", "channels": [{ "freqHz": 154430000, "mode": "p25" }] }]
            }"#,
        )
        .unwrap();
        let mut c = c;
        c.assign_system_ids();
        let files = talkgroup_lists([(c.id_of("county").unwrap(), trunk_core::trunk::parse_rows("1,County TG\n")), (c.id_of("fire").unwrap(), trunk_core::trunk::parse_rows("7,Fire Ops\n"))]);
        let e = c.engine_config(0.0, &files);
        let fire = e.systems.iter().find(|s| s.short_name == "fire").unwrap();
        assert!(fire.talkgroups.contains_key(&7) && !fire.talkgroups.contains_key(&1), "its own, not county's");
    }

    /// The dashboard names a conventional system's talkgroups as its calls
    /// are named: by a row, for the numbers known ahead, before the file.
    #[test]
    fn rows_name_the_numbers_they_file_under() {
        let c: Config = serde_json::from_str(
            r#"{
                "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000, "agc": true, "ppm": 0 }],
                "conventional": [{ "shortName": "town", "channels": [
                    { "freqHz": 154430000, "mode": "fm", "name": "Fire Dispatch" },
                    { "freqHz": 460125000, "mode": "p25", "talkgroup": 46012, "name": "Townville PD", "tag": "Law Dispatch" },
                    { "freqHz": 453500000, "mode": "p25", "name": "Townville (other)" },
                    { "freqHz": 155100000, "mode": "fm" }
                ] }]
            }"#,
        )
        .unwrap();
        let mut c = c;
        c.assign_system_ids();
        let town_id = c.id_of("town").unwrap();
        let rows = c.row_talkgroups();
        let town = &rows[&town_id];
        let mut named: Vec<(u32, &str)> = town.values().map(|t| (t.number, t.alpha_tag.as_str())).collect();
        named.sort();
        // The analog row's default and the P25 row's TG Number; not the catch-all (its numbers come from the air), nor a row without names.
        assert_eq!(named, [(46012, "Townville PD"), (154430, "Fire Dispatch")]);
        assert_eq!(town[&46012].tag, "Law Dispatch");
        // Ahead of the talkgroup file, whose Ignore flag stays.
        let mut book = crate::stats::NameBook::default();
        let files = talkgroup_lists([(town_id, trunk_core::trunk::parse_rows("46012,File name\n9,Nine,,,,,,,true\n"))]);
        book.set_config(&c, &files);
        assert_eq!(book.tg(town_id, 46012).map(|t| t.alpha_tag), Some("Townville PD".into()));
        assert_eq!(book.tg(town_id, 154430).map(|t| t.alpha_tag), Some("Fire Dispatch".into()));
        assert!(book.tg(town_id, 7).is_none());
    }

    /// `autoSquelch` (on unless a system turns it off) reaches its channels; `keepNoiseCalls` keeps
    /// steady analog calls, and a Data only system never drops them (a data burst is steady too).
    #[test]
    fn auto_squelch_and_noise_calls() {
        let c: Config = serde_json::from_str(
            r#"{
                "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 0, "rateHz": 2400000, "agc": true, "ppm": 0 }],
                "recording": { "keepNoiseCalls": true },
                "conventional": [
                    { "shortName": "air", "channels": [{ "freqHz": 154430000, "mode": "am" }] },
                    { "shortName": "fixed", "autoSquelch": false, "recording": { "keepNoiseCalls": false }, "channels": [{ "freqHz": 154100000, "mode": "fm" }] },
                    { "shortName": "acars", "recording": { "keepNoiseCalls": false, "dataOnly": true }, "channels": [{ "freqHz": 154200000, "mode": "am" }] }
                ]
            }"#,
        )
        .unwrap();
        let e = c.engine_config(0.0, &Default::default());
        assert_eq!(e.conventional.iter().map(|x| x.auto_squelch).collect::<Vec<_>>(), [true, false, true]);
        assert_eq!(e.systems.iter().map(|x| (x.short_name.as_str(), x.save.drop_noise)).collect::<Vec<_>>(), [("air", false), ("fixed", true), ("acars", false)]);
        let saved = serde_json::to_value(&c).unwrap();
        assert_eq!((saved["conventional"][0]["autoSquelch"].as_bool(), saved["conventional"][1]["autoSquelch"].as_bool()), (Some(true), Some(false)));
    }

    #[test]
    fn several_conventional_systems() {
        let mut c: Config = serde_json::from_str(
            r#"{
                "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 0, "rateHz": 2400000, "agc": true, "ppm": 0 }],
                "conventional": [
                    { "shortName": "fire", "squelchDb": 10, "channels": [{ "freqHz": 154430000, "mode": "fm" }] },
                    { "shortName": "police", "recording": { "minCallS": 2 }, "channels": [{ "freqHz": 154100000, "mode": "fm", "squelchDb": 14 }] },
                    { "shortName": "off", "enabled": false, "channels": [{ "freqHz": 154200000 }] }
                ]
            }"#,
        )
        .unwrap();
        assert_eq!(c.problem(), None);
        let e = c.engine_config(0.0, &Default::default());
        assert_eq!(e.conventional.iter().map(|x| (x.system, x.squelch_db)).collect::<Vec<_>>(), [(0, Some(10.0)), (1, Some(14.0))]);
        assert_eq!(e.systems.iter().map(|x| (x.short_name.as_str(), x.save.min_call_s)).collect::<Vec<_>>(), [("fire", 0.0), ("police", 2.0)], "the one switched off isn't numbered");
        // Each channel learns its squelch unless its system says not; steady analog calls aren't kept.
        assert_eq!(e.conventional.iter().map(|x| x.auto_squelch).collect::<Vec<_>>(), [true, true]);
        assert!(e.systems.iter().all(|x| x.save.drop_noise));
        assert_eq!(c.short_name_of(1), Some("police"));
        assert_eq!(c.recordings()[1].min_call_s, 2.0);
        assert_eq!(c.call_systems().iter().map(|s| (s.index, s.short_name)).collect::<Vec<_>>(), [(0, "fire"), (1, "police")]);
        // A file name format with a token no one knows: refused, the config's or a system's own.
        c.recording.filename_format = "{short_name}/{nope}".into();
        assert!(c.problem().unwrap().contains("File name format: Unknown token {nope}"), "{:?}", c.problem());
        c.recording.filename_format.clear();
        c.conventional[1].recording.filename_format = Some("{tg".into());
        assert!(c.problem().unwrap().starts_with("police's file name format"), "{:?}", c.problem());
        c.conventional[1].recording.filename_format = None;
        assert_eq!(c.problem(), None);
        // One frequency, two systems: an error naming both.
        c.conventional[1].channels[0].freq_hz = 154_430_000.0;
        assert!(c.problem().unwrap().contains("both fire and police"), "{:?}", c.problem());
        c.conventional[1].channels[0].freq_hz = 154_100_000.0;
        c.conventional[1].short_name = "fire".into();
        assert!(c.problem().unwrap().contains("Two systems are named \"fire\""));
        // A short name is a system's own: not a trunked system's either, nor a switched-off one's.
        c.conventional[1].short_name = "off".into();
        assert!(c.problem().unwrap().contains("Two systems are named \"off\""));
        c.conventional[1].short_name = "police".into();
        c.systems.push(System { short_name: "police".into(), ..Default::default() });
        assert!(c.problem().unwrap().contains("Two systems are named \"police\""));
        c.systems[0].short_name = "county".into();
        assert_eq!(c.problem(), None);
    }

    #[test]
    fn dmr_system_takes_a_channel_table() {
        let s: System = serde_json::from_str(
            r#"{ "shortName": "capmax", "type": "dmr", "sites": [{ "controlChannelsHz": [452175000],
                 "lcnTableHz": { "101": 452275000, "102": 452300000 }, "dmrChannelsHz": [452275000], "colorCode": 0 }] }"#,
        )
        .unwrap();
        assert!(s.is_dmr());
        let d = s.sites[0].dmr();
        assert_eq!(d.lcn_table.into_iter().collect::<Vec<_>>(), [(101, 452_275_000), (102, 452_300_000)]);
        assert_eq!((d.channels, d.color_code), (vec![452_275_000.0], Some(0)));
        let back: System = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn an_edacs_site() {
        let mut c = Config::from_json(
            r#"{ "sources": [{ "type": "airspy", "serial": "", "centerHz": 857500000, "rateHz": 10000000 }],
                 "systems": [{ "shortName": "nycomco", "type": "edacs", "sites": [{ "name": "beacon", "controlChannelsHz": [856187500],
                     "lcnTableHz": { "1": 856187500, "3": 857712500, "4": 854137500, "30": 851000000 } }] }] }"#,
        )
        .unwrap();
        let s = &c.systems[0];
        assert!(s.is_edacs());
        let e = s.sites[0].edacs();
        assert_eq!(e.lcns.into_iter().collect::<Vec<_>>(), [(1, 856_187_500), (3, 857_712_500), (4, 854_137_500)], "LCN 30 isn't a channel");
        assert!(!e.esk && !e.extended);
        assert!(s.sites[0].watched_channels(s).contains(&857_712_500.0));
        let back: System = serde_json::from_str(&serde_json::to_string(s).unwrap()).unwrap();
        assert_eq!(&back, s);
        assert_eq!(c.problem(), None);
        let ec = c.engine_config(0.0, &Default::default());
        assert!(matches!(ec.systems[0].sites[0].protocol, trunk_core::trunk::Protocol::Edacs(_)));
        c.systems[0].sites[0].extended_addressing = true;
        assert!(c.systems[0].sites[0].edacs().extended);
        assert_eq!(serde_json::to_value(&c.systems[0]).unwrap()["sites"][0]["extendedAddressing"], true);
        // No channel list: nothing to follow calls with.
        c.systems[0].sites[0].lcn_table_hz.clear();
        assert!(c.problem().unwrap().contains("channel list"), "{:?}", c.problem());
    }

    /// An LTR site: its repeaters to watch (and the LCN table's), recorded as a watched site;
    /// one outside the radio's band is named.
    #[test]
    fn an_ltr_site() {
        let mut c = Config::from_json(
            r#"{ "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 851500000, "rateHz": 2400000 }],
                 "systems": [{ "shortName": "ltr1", "type": "ltr", "sites": [{ "controlChannelsHz": [851012500, 851512500],
                     "lcnTableHz": { "1": 851012500, "2": 851512500, "3": 851937500, "x": 1 } }] }] }"#,
        )
        .unwrap();
        let s = &c.systems[0];
        assert!(s.is_ltr() && s.kind.info().watched);
        let l = s.sites[0].ltr();
        assert_eq!(l.lcn_table.into_iter().collect::<Vec<_>>(), [(1, 851_012_500), (2, 851_512_500), (3, 851_937_500)]);
        assert!(s.sites[0].watched_channels(s).contains(&851_937_500.0));
        assert_eq!(c.problem(), None);
        let ec = c.engine_config(0.0, &Default::default());
        assert!(matches!(ec.systems[0].sites[0].protocol, trunk_core::trunk::Protocol::Ltr(_)));
        c.systems[0].sites[0].lcn_table_hz.insert("4".into(), 856_000_000.0);
        assert!(c.problem().unwrap().contains("LTR frequencies outside"), "{:?}", c.problem());
    }

    /// A site's engine protocol is its system's kind, each its own: a SmartNet site whose band
    /// plan doesn't work (which `problem` says) is still a SmartNet site, never a P25 one.
    #[test]
    fn a_sites_protocol_is_its_kinds() {
        use trunk_core::trunk::Protocol;
        let c = Config::from_json(
            r#"{ "systems": [{ "shortName": "a", "type": "p25", "sites": [{ "controlChannelsHz": [851012500] }] },
                             { "shortName": "b", "type": "smartnet", "sites": [{ "controlChannelsHz": [851512500], "bandplan": "nonsense" }] }] }"#,
        )
        .unwrap();
        assert!(c.problem().is_some_and(|p| p.contains("band plan")), "{:?}", c.problem());
        let ec = c.engine_config(0.0, &Default::default());
        assert!(matches!(ec.systems[0].sites[0].protocol, Protocol::P25));
        assert!(matches!(ec.systems[1].sites[0].protocol, Protocol::SmartNet(_)));
    }

    /// Advice for a config: a centre typed in that misses the site's voice
    /// channels moves (and can go back to auto); a capture file never does;
    /// an Airspy is advised only rates it runs at.
    #[test]
    fn advice_for_the_sources_a_config_has() {
        let mut c: Config = serde_json::from_value(serde_json::json!({
            "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 849500000, "rateHz": 2400000, "ppm": 0 }],
            "systems": [{ "shortName": "dcfd", "sites": [{ "controlChannelsHz": [851012500], "voiceChannelsHz": [851512500, 852012500] }] }]
        }))
        .unwrap();
        let a = c.advice(&[], &Heard::new()).expect("advice");
        let s = &a.sources[0];
        assert!(s.changed && s.auto && a.after.reached > a.before.reached, "{a:?}");
        // As a capture file: nothing.
        c.sources[0] = serde_json::from_value(serde_json::json!({ "type": "file", "path": "x.cu8", "realtime": true, "centerHz": 849500000, "rateHz": 2400000, "ppm": 0 })).unwrap();
        assert_eq!(c.advice(&[], &Heard::new()), None);
        // An Airspy that said it runs at 10 / 2.5 MSPS: 2.5 covers it all.
        c.sources[0] = serde_json::from_value(serde_json::json!({ "type": "airspy", "serial": "", "centerHz": 0, "rateHz": 10000000, "ppm": 0 })).unwrap();
        let a = c.advice(&[Some(crate::rates::Rates::List(vec![10_000_000, 2_500_000]))], &Heard::new()).expect("advice");
        assert_eq!(a.sources[0].rate_hz, 2_500_000.0, "{a:?}");
        // Heard granting a busy voice channel the config doesn't list, 3 MHz up: 10 MSPS reaches it, 2.5 doesn't.
        let heard: Heard = [("dcfd".to_string(), vec![Weighted { hz: 855_012_500.0, weight: 300.0 }])].into();
        let a = c.advice(&[Some(crate::rates::Rates::List(vec![10_000_000, 2_500_000]))], &heard);
        assert_eq!(a, None, "10 MSPS already reaches it, and 2.5 wouldn't: {a:?}");
        // Start says what the advice would set, after what it found missed.
        c.sources[0] = serde_json::from_value(serde_json::json!({ "type": "rtlsdr", "serial": "", "centerHz": 849500000, "rateHz": 2400000, "ppm": 0 })).unwrap();
        let p = c.problem().expect("the control channel isn't reached");
        assert!(p.starts_with("No control channel of dcfd falls inside any source's bandwidth") && p.contains("Suggested settings reach it: Source 1 on auto") && p.ends_with("(Setup → Radios)."), "{p}");
        // An RTL-SDR set over the listed channels; a busy one heard just past its band: moved over it too.
        c.sources[0] = serde_json::from_value(serde_json::json!({ "type": "rtlsdr", "serial": "", "centerHz": 851500000, "rateHz": 2400000, "ppm": 0 })).unwrap();
        let a = c.advice(&[], &Heard::new()).expect("advice");
        assert_eq!((a.sources[0].rate_hz, a.sources[0].center_hz), (1_920_000.0, Some(851_500_000.0)), "it reaches what the config lists, and at 1.92 MSPS still would: {a:?}");
        let heard: Heard = [("dcfd".to_string(), vec![Weighted { hz: 852_900_000.0, weight: 300.0 }])].into();
        let a = c.advice(&[], &heard).expect("advice");
        let s = &a.sources[0];
        assert!(a.after.reached >= a.before.reached + 300.0 && c.sources[0].reaches(s.center_hz.unwrap(), 852_900_000.0), "{a:?}");
        assert!([851_012_500.0, 851_512_500.0, 852_012_500.0].iter().all(|&f| c.sources[0].reaches(s.center_hz.unwrap(), f)), "and still the listed ones: {a:?}");
    }

    #[test]
    fn ppm_is_set_as_the_radio_takes_it() {
        let rtl: Source = serde_json::from_value(serde_json::json!({ "type": "rtlsdr", "serial": "", "centerHz": 0, "rateHz": 2400000, "ppm": 0 })).unwrap();
        let airspy: Source = serde_json::from_value(serde_json::json!({ "type": "airspy", "serial": "", "centerHz": 0, "rateHz": 10000000, "ppm": 0 })).unwrap();
        assert_eq!((rtl.settable_ppm(2.0 - 3.6), airspy.settable_ppm(2.0 - 3.614)), (-2.0, -1.61));
    }

    /// A HydraSDR source reads with an Airspy's gain defaults and the ANT input; it's never the
    /// radio an Airspy source opens (each is found by its own serial string and firmware).
    #[test]
    fn a_hydrasdr_source() {
        let src = |v: serde_json::Value| -> Source { serde_json::from_value(v).unwrap() };
        let h = src(serde_json::json!({ "type": "hydrasdr", "serial": "1A2B3C4D5E6F7081", "centerHz": 0, "rateHz": 5000000 }));
        assert_eq!(
            h.kind,
            SourceKind::Hydrasdr {
                serial: "1A2B3C4D5E6F7081".into(),
                gains: AirspyGains::default(),
                bias_tee: false,
                packing: true,
                rf_port: 0,
            }
        );
        assert_eq!(h.label(), "HydraSDR SN 1A2B3C4D5E6F7081");
        // Its gain is an Airspy's, kept flat beside its other keys.
        let manual = src(serde_json::json!({ "type": "hydrasdr", "gainMode": "manual", "lnaStep": 3, "agc": true, "rfPort": 2, "centerHz": 0, "rateHz": 5000000 }));
        let SourceKind::Hydrasdr { gains, rf_port: 2, .. } = manual.kind else { panic!("{:?}", manual.kind) };
        assert_eq!((gains.gain_mode, gains.lna_step, gains.mixer_step, gains.agc), (AirspyGain::Manual, 3, 10, true));
        let j = serde_json::to_value(&manual).unwrap();
        assert_eq!((&j["lnaStep"], &j["gainMode"], j.get("gains")), (&serde_json::json!(3), &serde_json::json!("manual"), None));
        // The bias-T is on ANT alone: Start (and Setup) say so before the radio opens.
        let problem = |rf_port: u8, bias_tee: bool| {
            let mut c: Config = serde_json::from_str(r#"{ "sources": [], "conventional": [{ "channels": [{ "freqHz": 154430000, "mode": "fm" }] }] }"#).unwrap();
            c.sources.push(src(serde_json::json!({ "type": "hydrasdr", "rfPort": rf_port, "biasTee": bias_tee, "centerHz": 154e6, "rateHz": 5000000 })));
            c.problem()
        };
        assert_eq!((problem(0, true), problem(2, false)), (None, None));
        assert!(problem(1, true).unwrap().contains("bias-T is on ANT only, not CABLE1"), "{:?}", problem(1, true));
        assert!(problem(3, false).unwrap().contains("input is ANT, CABLE1, CABLE2"), "{:?}", problem(3, false));
        let airspy = |serial: &str| src(serde_json::json!({ "type": "airspy", "serial": serial, "centerHz": 0, "rateHz": 10000000 }));
        assert!(!h.may_be(&airspy("")) && !h.may_be(&airspy("1a2b3c4d5e6f7081")));
        let other = src(serde_json::json!({ "type": "hydrasdr", "serial": "", "centerHz": 0, "rateHz": 5000000 }));
        assert!(h.may_be(&other) && h.may_be(&h.clone()));
    }

    /// A bladeRF's oversampling and wire format are set apart; a config without them reads and
    /// saves as before; the ones it can't run with are refused before the radio opens.
    #[test]
    fn a_bladerf_s_oversampling_and_wire_format() {
        let src = |v: serde_json::Value| -> Source { serde_json::from_value(v).unwrap() };
        let plain = src(serde_json::json!({ "type": "bladerf", "centerHz": 154e6, "rateHz": 10e6 }));
        assert!(matches!(&plain.kind, SourceKind::Bladerf { oversample: false, wire_format: WireFormat::Auto, .. }));
        let j = serde_json::to_value(&plain).unwrap();
        assert_eq!((j.get("oversample"), j.get("wireFormat")), (None, None), "unset, not written");
        let problem = |extra: serde_json::Value| {
            let mut c: Config = serde_json::from_str(r#"{ "sources": [], "conventional": [{ "channels": [{ "freqHz": 154430000, "mode": "fm" }] }] }"#).unwrap();
            let mut s = serde_json::json!({ "type": "bladerf", "centerHz": 154e6, "rateHz": 10e6 });
            s.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            c.sources.push(src(s));
            c.problem()
        };
        for ok in [
            serde_json::json!({}),
            serde_json::json!({ "wireFormat": "sc12" }),
            serde_json::json!({ "wireFormat": "sc8" }),
            serde_json::json!({ "wireFormat": "sc16" }),
            serde_json::json!({ "oversample": true }),
            serde_json::json!({ "oversample": true, "wireFormat": "sc12" }),
            serde_json::json!({ "oversample": true, "wireFormat": "sc8", "rateHz": 122.88e6 }),
        ] {
            assert_eq!(problem(ok.clone()), None, "{ok}");
        }
        let j = serde_json::to_value(src(serde_json::json!({ "type": "bladerf", "centerHz": 154e6, "rateHz": 10e6, "wireFormat": "sc12" }))).unwrap();
        assert_eq!(j["wireFormat"], "sc12");
        assert!(serde_json::from_value::<Source>(serde_json::json!({ "type": "bladerf", "centerHz": 154e6, "rateHz": 10e6, "wireFormat": "sc4" })).is_err());
        assert!(problem(serde_json::json!({ "oversample": true, "wireFormat": "sc16" })).unwrap().contains(OVERSAMPLE_NOT_SC16));
        assert!(problem(serde_json::json!({ "oversample": true, "bandwidthHz": 20e6 })).unwrap().contains("bandwidth can't be set while it oversamples"));
    }

    /// Found radios as a source picks them, every kind alike: one with no serial, or another's,
    /// can't be (with more than one of its family plugged in), except an RTL-SDR, which is picked
    /// by its index instead; one another source names (by serial or index) can't be; one may be
    /// the radio of a source on "the first found"; RTL-SDRs get a free serial.
    #[test]
    fn radio_picks_say_which_can_be_told_apart() {
        let f = |kind: &str, id: &str| FoundRadio { kind: kind.into(), id: id.into(), ..Default::default() };
        let src = |v: serde_json::Value| -> Source { serde_json::from_value(v).unwrap() };
        let mut c: Config = serde_json::from_str(r#"{ "sources": [] }"#).unwrap();
        c.sources.push(src(serde_json::json!({ "type": "rtlsdr", "serial": "00000001", "centerHz": 851e6, "rateHz": 2.4e6 })));
        c.sources.push(src(serde_json::json!({ "type": "rtlsdr", "serial": "", "centerHz": 851e6, "rateHz": 2.4e6 })));
        c.sources.push(src(serde_json::json!({ "type": "airspy", "serial": "735863DC2F650AE3", "centerHz": 0, "rateHz": 10e6 })));
        let why = |p: &RadioPicks| p.radios.iter().map(|r| r.unpickable.clone()).collect::<Vec<_>>();
        let at = |p: &RadioPicks| p.radios.iter().map(|r| r.at).collect::<Vec<_>>();
        let s0 = || Some(Unpickable::Source(SourceRef { index: 0, title: "Source 1".into() }));

        // Source 2 picks: dongle 1 is Source 1's, dongle 2 has no serial (picked by its index, 1); an Airspy Source 3 names in another case is Source 3's.
        let found = [f("rtlsdr", "00000001"), f("rtlsdr", ""), f("airspy", "735863dc2f650ae3"), f("hackrf", "0000a1")];
        let p = c.radio_picks(Some(1), &found);
        assert_eq!(why(&p), [s0(), None, Some(Unpickable::Source(SourceRef { index: 2, title: "Source 3".into() })), None]);
        assert_eq!(at(&p), [None, Some(1), None, None]);
        assert_eq!(p.free_serial.as_deref(), Some("00000002"));
        assert!(p.radios.iter().all(|r| r.first.is_none()), "Source 2 itself is the one on the first found");
        // Source 1 picks: Source 2, on First available, takes the dongle Source 1 doesn't name (Takes).
        let p = c.radio_picks(Some(0), &found);
        assert_eq!(p.radios[1].first, Some(SourceRef { index: 1, title: "Source 2".into() }));
        assert_eq!((p.radios[0].unpickable.clone(), p.radios[0].first.clone(), p.radios[2].first.clone()), (None, None, None));
        // A radio on the network in the same list is no driver's to pick: nothing said of it, and it
        // isn't counted among the dongles' indexes.
        let net = FoundRadio { kind: "rtlsdr".into(), by: Device::Address, id: "pi.local".into(), ..Default::default() };
        let p = c.radio_picks(Some(1), &[net, f("rtlsdr", "00000001"), f("rtlsdr", "")]);
        assert_eq!((why(&p), at(&p)), (vec![None, s0(), None], vec![None, None, Some(1)]));

        // Two of one serial, any kind (clones): neither, but RTL-SDRs by their index (counted among
        // RTL-SDRs alone); the dongle Source 1 names by that serial may be either; a lone radio with
        // no serial is the first found, and fine.
        let same = c.radio_picks(None, &[f("hackrf", "0000a1"), f("rtlsdr", "00000001"), f("rtlsdr", "00000001"), f("hackrf", "0000A1"), f("bladerf", "")]);
        let first = |t: Option<usize>| Some(Unpickable::SameSerial { twin: t });
        assert_eq!(why(&same), [first(None), s0(), s0(), first(Some(0)), None], "each with the first of its twins");
        assert_eq!(at(&same), [None, Some(0), Some(1), None, None]);
        assert_eq!(same.free_serial.as_deref(), Some("00000002"));
        // An Airspy and an RFOne are each their own family: the lone RFOne with no serial is the first found of its.
        assert_eq!(why(&c.radio_picks(None, &[f("airspy", "1a2b"), f("hydrasdr", "")]))[1], None);
        let none = c.radio_picks(None, &[f("rtlsdr", ""), f("rtlsdr", "")]);
        assert_eq!((why(&none), at(&none)), (vec![None, None], vec![Some(0), Some(1)]));
        let fine = c.radio_picks(Some(1), &[f("rtlsdr", "00000002"), f("rtlsdr", "00000003")]);
        assert_eq!((why(&fine), at(&fine), fine.free_serial), (vec![None, None], vec![None, None], None));
        // A lone dongle with no serial: by its index too, as "" would be the first found, not it.
        let lone = c.radio_picks(Some(1), &[f("rtlsdr", "")]);
        assert_eq!((why(&lone), at(&lone), lone.free_serial.as_deref()), (vec![None], vec![Some(0)], Some("00000002")));

        // A source naming a dongle by its index has it, whatever its serial.
        c.sources.push(src(serde_json::json!({ "type": "rtlsdr", "serial": "", "deviceIndex": 1, "centerHz": 851e6, "rateHz": 2.4e6 })));
        let s3 = || Some(Unpickable::Source(SourceRef { index: 3, title: "Source 4".into() }));
        assert_eq!(why(&c.radio_picks(Some(1), &[f("rtlsdr", ""), f("rtlsdr", "")])), [None, s3()]);
        assert_eq!(why(&c.radio_picks(Some(1), &[f("rtlsdr", "00000005"), f("rtlsdr", "00000006")])), [None, s3()]);
        let own = c.radio_picks(Some(3), &[f("rtlsdr", "00000005"), f("rtlsdr", "00000006")]);
        assert_eq!((why(&own), at(&own), own.own), (vec![None, None], vec![None, Some(1)], Some(1)), "its own, by its index though it has a serial of its own");
    }

    /// Sources on First available each take a dongle of their own: the first no other source names,
    /// past those the ones before them take, then the rest (one another program holds is passed
    /// over); none left, none. A source by serial or index takes the one it names; a spare takes
    /// none a source names or would take. Every kind named by serial alike; a kind its driver picks
    /// (by device arguments) has none said.
    /// The radios a source's serial names, as people write it, and which of those found it takes (the
    /// first it tries; None: none of them). Each kind's own tool's way of printing a serial is here
    /// (`airspy_info`'s `0x735863DC2F650AE3`, `hackrf_info`'s 32 digits, `bladeRF-cli -p`'s, `rtl_test`'s),
    /// and the way its driver lists it, which Setup saves: a source named either way takes that radio
    /// (#419: v0.7.0 compared hex serials as text, so `0x…` or one without its leading zeros named
    /// none). The web's Setup matches a source to a radio by the same cases (`radioNaming.gen.ts`, run
    /// by `config.test.ts`), so the two can't drift apart. Add a case when a kind or a way of writing
    /// one comes along.
    const RADIO_NAMING: &[(&str, &[&str], &str, Option<usize>, &str)] = &[
        ("airspy", &["0000000000000001", "735863DC2F650AE3"], "735863DC2F650AE3", Some(1), "as its driver lists it"),
        ("airspy", &["0000000000000001", "735863DC2F650AE3"], "0x735863DC2F650AE3", Some(1), "as airspy_info prints it"),
        ("airspy", &["0000000000000001", "735863DC2F650AE3"], "0X735863dc2f650ae3", Some(1), "in any case"),
        ("airspy", &["0000000000000001", "735863DC2F650AE3"], " 735863DC2F650AE3 ", Some(1), "with spaces round it"),
        ("airspy", &["0000000000000001", "735863DC2F650AE3"], "0x1", Some(0), "without its leading zeros"),
        ("airspy", &["0000000000000001", "735863DC2F650AE3"], "0x2", None, "a serial none has"),
        ("airspy", &["0000000000000001", "735863DC2F650AE3"], "", Some(0), "the first found"),
        ("hydrasdr", &["1A2B3C4D5E6F7081"], "0x1A2B3C4D5E6F7081", Some(0), "as hydrasdr_info prints it"),
        ("hydrasdr", &["1A2B3C4D5E6F7081"], "1a2b3c4d5e6f7081", Some(0), "in any case"),
        ("hackrf", &["000000000000000088869dc2386a1b2f", "0000000000000000457863c82b6e4a5f"], "0000000000000000457863c82b6e4a5f", Some(1), "as its driver lists it and hackrf_info prints it"),
        ("hackrf", &["000000000000000088869dc2386a1b2f", "0000000000000000457863c82b6e4a5f"], "457863C82B6E4A5F", Some(1), "without its leading zeros"),
        ("hackrf", &["000000000000000088869dc2386a1b2f", "0000000000000000457863c82b6e4a5f"], "0x0000000000000000457863c82b6e4a5f", Some(1), "with 0x"),
        ("bladerf", &["9f00ab12cd34ef56789a0b1c2d3e4f50", "00a1b2c3d4e5f60718293a4b5c6d7e8f"], "00a1b2c3d4e5f60718293a4b5c6d7e8f", Some(1), "as libbladeRF lists it"),
        ("bladerf", &["9f00ab12cd34ef56789a0b1c2d3e4f50", "00a1b2c3d4e5f60718293a4b5c6d7e8f"], "00a1b2c3", Some(1), "by the start of its serial, as bladeRF-cli -p's label shows it"),
        ("bladerf", &["9f00ab12cd34ef56789a0b1c2d3e4f50", "00a1b2c3d4e5f60718293a4b5c6d7e8f"], "0xA1B2", Some(1), "its start, with 0x, in any case, without leading zeros"),
        ("bladerf", &["9f00ab12cd34ef56789a0b1c2d3e4f50", "00a1b2c3d4e5f60718293a4b5c6d7e8f"], "f12ce103", None, "a start none has"),
        ("rtlsdr", &["00000001", "00000102"], "00000102", Some(1), "as rtl_test prints it"),
        ("rtlsdr", &["00000001", "00000102"], "102", None, "an RTL-SDR's serial is text: its zeros count"),
        ("rtlsdr", &["12", "0x12"], "0x12", Some(1), "and 0x is part of it"),
    ];

    #[test]
    fn radios_are_named_as_people_write_their_serials() {
        for &(kind, found, named, takes, why) in RADIO_NAMING {
            let info = SourceInfo::of(kind).unwrap();
            assert_eq!(Takes::named(info, named, None).order(found).first().copied(), takes, "{kind} {named:?} ({why})");
        }
        assert_eq!(SourceInfo::AIRSPY.id_form("0x0000"), "0", "all zeros is still a serial");
        assert_eq!(SourceInfo::AIRSPY.id_form(""), "");
    }

    /// The web's copy of [`RADIO_NAMING`] (`TRP_WRITE=1` writes it).
    #[test]
    fn the_webs_radio_naming_cases_are_these() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/src/radioNaming.gen.ts");
        let mut ts = String::from("// Written from the recorder's cases (trunk-app config.rs, RADIO_NAMING): don't edit.\n// `TRP_WRITE=1 cargo test -p trunk-app the_webs_radio_naming_cases_are_these` writes it again.\n\n/** A source of `kind` named `named` among those `found` takes the one at `takes` (null: none), as the recorder's `Takes` picks it. */\nexport const RADIO_NAMING: { kind: string; found: string[]; named: string; takes: number | null; why: string }[] = [\n");
        for &(kind, found, named, takes, why) in RADIO_NAMING {
            let found: Vec<String> = found.iter().map(|f| format!("{f:?}")).collect();
            ts += &format!("  {{ kind: {kind:?}, found: [{}], named: {named:?}, takes: {}, why: {why:?} }},\n", found.join(", "), takes.map_or("null".to_string(), |t| t.to_string()));
        }
        ts += "];\n";
        if std::env::var_os("TRP_WRITE").is_some() {
            std::fs::write(&path, &ts).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), ts, "web/src/radioNaming.gen.ts is out of date: TRP_WRITE=1 cargo test -p trunk-app the_webs_radio_naming_cases_are_these");
    }

    #[test]
    fn each_source_takes_its_own_dongle() {
        let f = |id: &str| FoundRadio { kind: "rtlsdr".into(), id: id.into(), ..Default::default() };
        let src = |v: serde_json::Value| -> Source {
            let mut o = serde_json::json!({ "type": "rtlsdr", "serial": "", "centerHz": 851e6, "rateHz": 2.4e6 });
            o.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
            serde_json::from_value(o).unwrap()
        };
        let first = || src(serde_json::json!({}));
        let mut c: Config = serde_json::from_str(r#"{ "sources": [] }"#).unwrap();
        c.sources = vec![first(), src(serde_json::json!({ "serial": "00000002" })), first(), src(serde_json::json!({ "deviceIndex": 1 })), first()];
        let order = |c: &Config, i: Option<usize>, s: &Source, ids: &[&str]| c.takes(i, s).order(ids);
        let opens = |c: &Config, ids: &[&str]| (0..c.sources.len()).map(|i| order(c, Some(i), &c.sources[i], ids).first().copied()).collect::<Vec<_>>();
        // Dongle 0 is Source 2's by its serial, dongle 1 Source 4's by its index: the three on First available take 2, 3, and none.
        let ids = ["00000002", "", "", "00000007"];
        assert_eq!(opens(&c, &ids), [Some(2), Some(0), Some(3), Some(1), None]);
        assert_eq!((order(&c, Some(0), &c.sources[0], &ids), order(&c, Some(4), &c.sources[4], &ids)), (vec![2, 3], vec![]), "then the rest, for one held elsewhere");
        let ids = ["", "", "00000002", "", "", ""];
        assert_eq!(opens(&c, &ids), [Some(0), Some(2), Some(3), Some(1), Some(4)], "the serial wherever it's plugged in");
        assert_eq!(order(&c, None, &first(), &ids), [5], "a spare on First available: past the three sources'");
        // Setup says which: Source 3 takes dongle 3 (not "maybe any"), and Source 1 its own.
        let found = ["00000002", "", "", "00000007"].map(f);
        let p = c.radio_picks(Some(0), &found);
        assert_eq!((p.radios.iter().map(|r| r.first.as_ref().map(|s| s.index)).collect::<Vec<_>>(), p.own), (vec![None, None, None, Some(2)], Some(2)));
        // Any kind named by serial takes as a dongle does: two Airspys on First available, one each,
        // past the one a third names.
        let airspy = |serial: &str| -> Source { serde_json::from_value(serde_json::json!({ "type": "airspy", "serial": serial, "centerHz": 0, "rateHz": 10e6 })).unwrap() };
        c.sources = vec![airspy(""), airspy("1A"), airspy("")];
        let found = ["1a", "2b", "3c"].map(|id| FoundRadio { kind: "airspy".into(), id: id.into(), ..Default::default() });
        let firsts = |p: &RadioPicks| p.radios.iter().map(|r| r.first.as_ref().map(|s| s.index)).collect::<Vec<_>>();
        assert_eq!((firsts(&c.radio_picks(Some(1), &found)), c.radio_picks(Some(0), &found).own, c.radio_picks(Some(2), &found).own), (vec![None, Some(0), Some(2)], Some(1), Some(2)));
        assert_eq!(opens(&c, &["1A", "2B", "3C"]), [Some(1), Some(0), Some(2)], "a serial in any case");
        // A kind its driver picks (by device arguments): which isn't said, and any may be its.
        let usrp = serde_json::from_value(serde_json::json!({ "type": "usrp", "args": "", "centerHz": 0, "rateHz": 10e6 })).unwrap();
        c.sources = vec![usrp, c.sources[0].clone()];
        let usrps = [FoundRadio { kind: "usrp".into(), by: Device::Args, id: "serial=1a".into(), ..Default::default() }, FoundRadio { kind: "usrp".into(), by: Device::Args, id: "serial=2b".into(), ..Default::default() }];
        assert_eq!((firsts(&c.radio_picks(Some(1), &usrps)), c.radio_picks(Some(0), &usrps).own), (vec![Some(0), Some(0)], None));
    }

    /// An RTL-SDR named by its index: not with a serial too; another by that index is the same
    /// dongle, another index isn't, and one by serial or the first found may be.
    #[test]
    fn an_rtl_sdr_by_its_index() {
        let rtl = |v: serde_json::Value| -> Source {
            let mut o = serde_json::json!({ "type": "rtlsdr", "serial": "", "centerHz": 851e6, "rateHz": 2.4e6 });
            o.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
            serde_json::from_value(o).unwrap()
        };
        let (one, two) = (rtl(serde_json::json!({ "deviceIndex": 1 })), rtl(serde_json::json!({ "deviceIndex": 2 })));
        assert!(one.may_be(&one.clone()) && !one.may_be(&two));
        assert!(one.may_be(&rtl(serde_json::json!({ "serial": "00000001" }))) && one.may_be(&rtl(serde_json::json!({}))));
        assert!(!one.may_be(&rtl(serde_json::json!({ "address": "pi.local" }))), "a dongle on the network isn't one on USB");
        assert_eq!((one.label(), rtl(serde_json::json!({})).label()), ("RTL-SDR index 1".to_string(), "RTL-SDR (first)".to_string()));
        assert_eq!(serde_json::to_value(&rtl(serde_json::json!({})).kind).unwrap().get("deviceIndex"), None, "left out when unset");
        let cfg = |s: Source| Config { sources: vec![s], ..Config::from_value(serde_json::json!({ "sources": [], "conventional": [{ "channels": [{ "freqHz": 851100000, "mode": "fm" }] }] })).unwrap() };
        assert_eq!(cfg(one.clone()).problem(), None);
        assert!(cfg(rtl(serde_json::json!({ "deviceIndex": 1, "serial": "00000001" }))).problem().unwrap().contains("by its serial or by its index, not both"));
    }

    /// A source's series and events go by its radio: one on USB by the serial it opened (known once it
    /// opens), one on the network by its address without a login (known from the start); by its number
    /// when it has none or shares one ([`metrics::source_keys`]).
    #[test]
    fn a_source_goes_by_its_radio() {
        let src = |v: serde_json::Value| -> Source { serde_json::from_value(v).unwrap() };
        let usb = src(serde_json::json!({ "type": "rtlsdr", "serial": "", "centerHz": 0, "rateHz": 2400000 }));
        let tcp = src(serde_json::json!({ "type": "rtlsdr", "address": "luke@Pi.local", "centerHz": 0, "rateHz": 2400000 }));
        let spy = src(serde_json::json!({ "type": "spyserver", "address": "pi.local:6000", "centerHz": 0, "rateHz": 2500000 }));
        let remote = src(serde_json::json!({ "type": "soapy", "args": "driver=remote,remote=tcp://me@server:55132,remote:driver=airspy", "centerHz": 0, "rateHz": 2500000 }));
        let stream = src(serde_json::json!({ "type": "stream", "url": "https://user:pw@feeds.example.com/123?key=abc" }));
        let file = src(serde_json::json!({ "type": "file", "path": "/tmp/a.cu8", "realtime": false, "centerHz": 0, "rateHz": 2400000 }));
        // Over the network, by where, without a login: a radio's server, SoapyRemote's, a stream's host and path.
        let local_soapy = src(serde_json::json!({ "type": "soapy", "args": "driver=airspy", "centerHz": 0, "rateHz": 2500000 }));
        assert_eq!(
            [&usb, &tcp, &spy, &remote, &stream, &file, &local_soapy].map(|s| s.network_address()),
            [None, Some("Pi.local:1234".into()), Some("pi.local:6000".into()), Some("server:55132".into()), Some("feeds.example.com/123".into()), None, None]
        );
        // On the network all the same: a SoapyRemote server it finds itself (no address to go by), and the rest
        // with one; not a radio or a file on this computer.
        let found = src(serde_json::json!({ "type": "soapy", "args": "driver=remote,remote:driver=airspy", "centerHz": 0, "rateHz": 2500000 }));
        assert_eq!((found.network_address(), found.on_network()), (None, true));
        assert_eq!([&usb, &tcp, &spy, &remote, &stream, &file, &local_soapy].map(|s| s.on_network()), [false, true, true, true, true, false, false]);
        let json = |d: Option<Option<metrics::Device>>| serde_json::to_value(d.flatten()).unwrap();
        assert_eq!(usb.device(None), None, "not opened: not known yet");
        assert_eq!(usb.device(Some(" ")), Some(None), "opened, no serial");
        assert_eq!(json(usb.device(Some("00000200"))), serde_json::json!({ "kind": "rtlsdr", "serial": "00000200" }));
        assert_eq!(json(tcp.device(None)), serde_json::json!({ "kind": "rtlsdr", "address": "Pi.local:1234" }), "its login left out");
        assert_eq!(json(spy.device(Some("1A2B"))), serde_json::json!({ "kind": "spyserver", "address": "pi.local:6000" }), "by its address, not the serial it says");
        assert_eq!(json(remote.device(None)), serde_json::json!({ "kind": "soapy", "address": "server:55132" }));
        assert_eq!(json(stream.device(None)), serde_json::json!({ "kind": "stream", "address": "feeds.example.com/123" }));
        assert_eq!(file.device(None), Some(None));
        // Two dongles that say one serial: each by its number; the rest by their radios.
        let rows = [(SourceId(1), usb.device(Some("00000001"))), (SourceId(2), usb.device(Some("00000001"))), (SourceId(3), stream.device(None)), (SourceId(4), file.device(None)), (SourceId(5), usb.device(None))];
        let keys = metrics::source_keys(&rows.iter().map(|(id, d)| (*id, d.as_ref().map(Option::as_ref))).collect::<Vec<_>>());
        assert_eq!(keys, [Some("src/1".to_string()), Some("src/2".into()), Some("src/stream-feeds.example.com_123".into()), Some("src/4".into()), None]);
    }

    /// What a capture's metadata and the diagnostics keep of a source: how its radio is set, every
    /// kind's settings (a bladeRF's bandwidth, an RFOne's input, a SpyServer's format and gain), and
    /// nothing that names it or where it is, nor its name.
    #[test]
    fn a_radios_settings_without_what_names_it() {
        let src = |v: serde_json::Value| -> Source {
            let mut o = serde_json::json!({ "centerHz": 851e6, "rateHz": 2.4e6, "name": "SECRET-NAME" });
            o.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
            serde_json::from_value(o).unwrap()
        };
        let all = [
            src(serde_json::json!({ "type": "rtlsdr", "serial": "SECRET", "deviceIndex": 1, "address": "SECRET.local", "bufLen": 65536 })),
            src(serde_json::json!({ "type": "usrp", "args": "serial=SECRET", "antenna": "RX2" })),
            src(serde_json::json!({ "type": "airspy", "serial": "SECRET", "gainMode": "manual" })),
            src(serde_json::json!({ "type": "hydrasdr", "serial": "SECRET", "rfPort": 1 })),
            src(serde_json::json!({ "type": "bladerf", "serial": "SECRET", "bandwidthHz": 5e6 })),
            src(serde_json::json!({ "type": "hackrf", "serial": "SECRET", "amp": true })),
            src(serde_json::json!({ "type": "spyserver", "address": "SECRET:5555", "iqFormat": "cs16", "gain": 9 })),
            src(serde_json::json!({ "type": "soapy", "args": "driver=lime,serial=SECRET", "settings": "SECRET=1", "antenna": "LNAW" })),
            src(serde_json::json!({ "type": "file", "path": "/SECRET.cu8", "realtime": true })),
            src(serde_json::json!({ "type": "stream", "url": "https://SECRET@feeds.example.com/1" })),
        ];
        let kept: Vec<serde_json::Value> = all.iter().map(Source::radio_settings).collect();
        assert!(!serde_json::to_string(&kept).unwrap().contains("SECRET"), "{kept:?}");
        let got = |k: usize, key: &str| kept[k][key].clone();
        assert_eq!(vec![got(0, "bufLen"), got(1, "antenna"), got(2, "gainMode"), got(3, "rfPort"), got(4, "bandwidthHz"), got(5, "amp"), got(6, "iqFormat"), got(6, "gain"), got(7, "antenna"), got(8, "realtime")], serde_json::json!([65536, "RX2", "manual", 1, 5e6, true, "cs16", 9, "LNAW", true]).as_array().unwrap().clone());
        assert!(kept.iter().zip(&all).all(|(k, s)| k["type"] == s.kind.info().key && k["rateHz"] == s.rate_hz));
    }

    /// A radio on the network is named by its address (the port left off is its server's usual one), is
    /// read in any case of its type, keeps what only it has flat beside the rest, and can't start without
    /// an address or at a rate its radio doesn't run at. An RTL-SDR on the network is an RTL-SDR, given
    /// an address: its kind, ppm and rates are a dongle's on USB.
    #[test]
    fn network_sources() {
        let c = Config::from_json(
            r#"{ "sources": [
                { "type": "RTLSDR", "address": " Pi.local ", "centerHz": 0, "rateHz": 2400000, "ppm": 2.4, "biasTee": true },
                { "type": "SpyServer", "address": "[::1]", "centerHz": 0, "rateHz": 2500000, "iqFormat": "cs16" }
            ] }"#,
        )
        .unwrap();
        assert_eq!(c.sources[0].kind, SourceKind::Rtlsdr { device_index: None, serial: String::new(), address: " Pi.local ".into(), gain_db: RTL_DEFAULT_GAIN_DB, agc: false, bias_tee: true, buf_len: 0, buffers: 0 });
        assert_eq!(c.sources[1].kind, SourceKind::Spyserver { address: "[::1]".into(), iq_format: SampleFormat::Cs16, gain: 14, digital_gain_db: None });
        assert_eq!((c.sources[0].label(), c.sources[1].label()), ("rtl_tcp Pi.local:1234".to_string(), "SpyServer [::1]:5555".to_string()));
        assert_eq!((c.sources[0].kind.info().key, c.sources[1].kind.info().key), ("rtlsdr", "spyserver"));
        assert_eq!(c.sources[0].settable_ppm(2.4), 2.0, "whole ppm, as an RTL-SDR's");
        let j = serde_json::to_value(&c.sources[1]).unwrap();
        assert_eq!((&j["type"], &j["iqFormat"], j.get("digitalGainDb")), (&serde_json::json!("spyserver"), &serde_json::json!("cs16"), None));
        let usb = serde_json::to_value(Source { id: Default::default(), kind: SourceKind::Rtlsdr { device_index: None, serial: "200".into(), address: String::new(), gain_db: 30.0, agc: false, bias_tee: false, buf_len: 0, buffers: 0 }, ..c.sources[0].clone() }).unwrap();
        assert_eq!(usb.get("address"), None, "a dongle on USB says nothing of an address");
        assert_eq!((endpoint("host", 1234), endpoint("host:99", 1234), endpoint("[fe80::1]", 5555), endpoint("[fe80::1]:6", 5555)), ("host:1234".into(), "host:99".into(), "[fe80::1]:5555".into(), "[fe80::1]:6".into()));
        assert_eq!(soapy_remote("driver=remote,remote=tcp://RadioPi.local:55132/,remote:driver=airspy").as_deref(), Some("radiopi.local:55132"));
        assert_eq!(soapy_remote("driver=remote, remote = 192.168.1.20").as_deref(), Some("192.168.1.20:55132"));
        assert_eq!(soapy_remote("driver=airspy"), None);
        // One server, however `remote=` spells it: one address, so one radio's series and events.
        let soapy = |args: &str| -> Source { serde_json::from_value(serde_json::json!({ "type": "soapy", "args": args, "centerHz": 0, "rateHz": 2500000 })).unwrap() };
        let spellings = ["driver=remote,remote=tcp://RadioPi.local/", "driver=remote,remote=radiopi.local:55132", "driver=remote,remote=tcp://me@RADIOPI.local:55132"];
        assert_eq!(spellings.map(|a| soapy(a).network_address()), spellings.map(|_| Some("radiopi.local:55132".to_string())));
        assert_eq!(spellings.map(soapy_remote), spellings.map(|_| Some("radiopi.local:55132".to_string())));
        // One address, one radio: with or without its usual port, in any case; another kind's isn't it.
        let rtl = |address: &str| -> Source { serde_json::from_value(serde_json::json!({ "type": "rtlsdr", "address": address, "centerHz": 0, "rateHz": 2400000 })).unwrap() };
        let spy = |address: &str| -> Source { serde_json::from_value(serde_json::json!({ "type": "spyserver", "address": address, "centerHz": 0, "rateHz": 2500000 })).unwrap() };
        assert!(rtl("Pi.local").may_be(&rtl("pi.local:1234")) && !rtl("pi.local").may_be(&rtl("pi.local:1235")) && !rtl("pi.local").may_be(&spy("pi.local:1234")));
        assert!(!rtl("pi.local").may_be(&rtl("")), "a dongle on the network isn't the first on USB");
        assert!(spy("a").may_be(&spy("A:5555")));
        let problem = |source: Source| {
            let mut c: Config = serde_json::from_str(r#"{ "sources": [], "conventional": [{ "channels": [{ "freqHz": 154430000, "mode": "fm" }] }] }"#).unwrap();
            c.sources.push(source);
            c.problem()
        };
        // (Set where the one channel, 154.43 MHz, is well inside it and clear of its middle.)
        let at = |mut s: Source, hz: f64| {
            s.center_hz = if hz < 1e6 { 154_370_000.0 } else { 154e6 };
            s.rate_hz = hz;
            s
        };
        assert_eq!((problem(at(rtl("pi.local"), 2.4e6)), problem(at(spy("pi.local"), 2.5e6))), (None, None));
        assert_eq!(problem(at(rtl(""), 2.4e6)), None, "no address: a dongle on USB");
        assert!(problem(at(spy("  "), 2.5e6)).unwrap().contains("enter the SpyServer server's address"));
        assert!(problem(at(rtl("http://pi.local"), 2.4e6)).unwrap().contains("host name or IP address"));
        assert!(problem(at(rtl("pi.local"), 5e6)).unwrap().contains("0.9–3.2 MSPS"), "a rate the RTL2832U can't make would be taken silently");
        assert!(problem(at(rtl(""), 5e6)).unwrap().contains("0.9–3.2 MSPS"), "on USB the same");
        assert_eq!(problem(at(rtl("pi.local"), 0.25e6)), None, "its lower range");
        let mut deep = spy("pi.local");
        if let SourceKind::Spyserver { digital_gain_db, .. } = &mut deep.kind {
            *digital_gain_db = Some(61);
        }
        assert!(problem(at(deep, 2.5e6)).unwrap().contains("digital gain is 0–60 dB"));
    }

    /// #216: a source is told from another by its id, so editing what it opens (SoapySDR's args, a
    /// serial, an address) changes nothing that received on it; ids are never given twice.
    #[test]
    fn receive_on_names_a_source_by_its_id() {
        let cfg = |args: &str| -> Config {
            Config::from_value(serde_json::json!({
                "sources": [{ "type": "soapy", "args": args, "centerHz": 851e6, "rateHz": 2.4e6 }, { "type": "rtlsdr", "serial": "1", "centerHz": 853e6, "rateHz": 2.4e6 }],
                "systems": [{ "shortName": "pge", "type": "dmr", "receiveOn": [1, 2], "sites": [{ "controlChannelsHz": [851012500] }] }],
                "conventional": [{ "shortName": "conv", "channels": [{ "freqHz": 853100000, "mode": "fm", "receiveOn": [1] }] }]
            }))
            .unwrap()
        };
        let mut c = cfg("driver=remote,remote=tcp://a:55132");
        assert_eq!((c.sources[0].id, c.sources[1].id, c.next_source_id), (SourceId(1), SourceId(2), 3), "numbered as read");
        let (a, b) = (c.sources[0].label(), c.pins(&[SourceId(1)]));
        let SourceKind::Soapy { args, .. } = &mut c.sources[0].kind else { panic!() };
        *args = "driver=remote,remote=tcp://b:55132".into();
        assert!(c.sources[0].label() != a, "relabelled");
        assert_eq!(c.pins(&[SourceId(1)]), b, "still the one it was");
        assert!(c.unreceivable().is_empty());
        // Moved, it is still found; removed, it's gone, and its number isn't given to the next.
        c.sources.reverse();
        assert_eq!((c.source_at(SourceId(1)), c.source_at(SourceId(2)), c.source_at(SourceId(0))), (Some(1), Some(0), None));
        c.sources.remove(1);
        let mut next = c.sources[0].clone();
        next.id = SourceId(0);
        c.sources.push(next);
        assert!(c.assign_system_ids());
        assert_eq!(c.sources.iter().map(|s| s.id).collect::<Vec<_>>(), [SourceId(2), SourceId(3)], "a new one past the removed 1");
        assert_eq!(c.free_source_id(), SourceId(4));
        // A copy of another's id is given one of its own.
        c.sources[1].id = SourceId(2);
        c.assign_system_ids();
        assert_eq!(c.sources.iter().map(|s| s.id).collect::<Vec<_>>(), [SourceId(2), SourceId(4)]);
    }

    /// A config that named sources by label (before they had ids) is read as one that names them by id.
    #[test]
    fn receive_on_by_label_becomes_by_id() {
        let c = Config::from_value(serde_json::json!({
            "sources": [{ "type": "rtlsdr", "serial": "1", "centerHz": 851e6, "rateHz": 2.4e6 }, { "type": "rtlsdr", "serial": "2", "centerHz": 853e6, "rateHz": 2.4e6 }],
            "systems": [{ "shortName": "pge", "type": "dmr", "receiveOn": ["RTL-SDR SN 2", "RTL-SDR SN 1"], "sites": [{ "controlChannelsHz": [851012500] }] }],
            "conventional": [{ "shortName": "conv", "channels": [{ "freqHz": 853100000, "mode": "fm", "receiveOn": ["RTL-SDR SN 9"] }] }]
        }))
        .unwrap();
        assert_eq!(c.systems[0].receive_on, [SourceId(2), SourceId(1)]);
        assert_eq!(c.conventional[0].channels[0].receive_on, [SourceId(0)], "a label no source has names none");
        assert!(c.notes.iter().any(|n| n.contains("receiveOn")), "{:?}", c.notes);
        assert!(Config::from_value(serde_json::to_value(&c).unwrap()).unwrap().notes.is_empty(), "read again: nothing to change");
    }

    /// What a run reads only when it starts needs a restart; what applies
    /// while recording doesn't: plugins, sharing and its link, FCC call signs
    /// the recorder learns, a source's name.
    #[test]
    fn an_edit_needs_a_restart_only_for_what_a_run_reads_at_start() {
        let mut run: Config = serde_json::from_value(serde_json::json!({
            "sources": [{ "type": "rtlsdr", "serial": "200", "centerHz": 851000000, "rateHz": 2400000, "gainDb": 30 }],
            "systems": [{ "shortName": "dcfd", "sites": [{ "controlChannelsHz": [851012500] }] }],
            "conventional": [{ "shortName": "town", "channels": [{ "freqHz": 851500000, "mode": "fm" }] }]
        }))
        .unwrap();
        run.assign_system_ids();
        let edit = |f: &dyn Fn(&mut Config)| {
            let mut c = run.clone();
            f(&mut c);
            c.needs_restart(&run)
        };
        assert!(!edit(&|_| {}));
        assert!(!edit(&|c| {
            c.systems[0].share = true;
            c.systems[0].directory = Some(Default::default());
            c.systems[0].share_site_names = false;
            c.systems[0].site_names.push(SiteName { name: "North Tower".into(), ..Default::default() });
            c.systems[0].sites[0].directory_id = "site_n".into();
            c.systems[0].plugins.insert("x".into(), [(CopyId::FIRST, serde_json::json!({}))].into());
        }), "sharing and plugins apply live");
        assert!(!edit(&|c| assert!(c.learn_call_sign("dcfd", 851_012_500.0, "KNJE616"))), "a call sign heard");
        assert!(!edit(&|c| assert!(c.learn_call_sign("town", 851_500_000.0, "KQX123"))));
        assert!(!edit(&|c| c.sources[0].name = "Whip".into()), "a name");
        assert!(edit(&|c| c.sources[0].center_hz = 852e6), "a retune");
        assert!(edit(&|c| c.systems[0].sites[0].control_channels_hz.push(851_212_500.0)));
        assert!(edit(&|c| c.recording.min_call_s = 9.0));
        assert!(edit(&|c| c.storage.site_activity = false), "the session counts sites as it started");
        // A gain waits for the next Start, unless the run took it live (it then has it too).
        assert!(edit(&|c| if let SourceKind::Rtlsdr { gain_db, .. } = &mut c.sources[0].kind { *gain_db = 20.0 }));
        assert!(!edit(&|c| c.storage.low_write = true), "the store's settings wait for the app, not the recording");
    }

    /// The store's settings wait for the app's next start, each by its key; the registry's
    /// limits and Activity by site don't, nor a PostgreSQL URL while the store is SQLite.
    #[test]
    fn store_settings_wait_for_the_next_start_of_the_app() {
        let opened = StorageSettings::default();
        let waits = |f: &dyn Fn(&mut StorageSettings)| {
            let mut s = opened.clone();
            f(&mut s);
            s.waits_for_app_start(&opened)
        };
        assert!(waits(&|_| {}).is_empty());
        assert_eq!(waits(&|s| s.low_write = true), [StoreSetting::LowWrite]);
        assert_eq!(waits(&|s| (s.radio_index, s.retention_days, s.stats_days, s.commit_seconds) = (false, 30, 30, 600)), [StoreSetting::RadioIndex, StoreSetting::CommitSeconds, StoreSetting::RetentionDays, StoreSetting::StatsDays]);
        assert!(waits(&|s| (s.registry_radios, s.registry_days, s.site_activity) = (0, 0, false)).is_empty(), "the registry takes its limits live; sites wait for Start");
        assert!(waits(&|s| s.url = "postgres://db/trp".into()).is_empty(), "no URL is read for SQLite");
        assert_eq!(waits(&|s| (s.backend, s.url) = (StorageBackend::Postgres, "postgres://db/trp".into())), [StoreSetting::Backend, StoreSetting::Url]);
        assert_eq!(serde_json::to_value(StoreSetting::LowWrite).unwrap(), "lowWrite", "named by its config key");
    }

    /// Undo puts back what waits for the next Start, as the run has it, and keeps every
    /// edit that applies while recording, made before or after it.
    #[test]
    fn undo_puts_back_only_what_waits_for_a_restart() {
        let mut run: Config = serde_json::from_value(serde_json::json!({
            "sources": [{ "type": "rtlsdr", "serial": "200", "centerHz": 851000000, "rateHz": 2400000, "gainDb": 30 }],
            "systems": [{ "shortName": "dcfd", "sites": [{ "name": "north", "controlChannelsHz": [851012500] }] }],
            "conventional": [{ "shortName": "town", "channels": [{ "freqHz": 851500000, "mode": "fm" }] }]
        }))
        .unwrap();
        run.assign_system_ids();
        let mut now = run.clone();
        // Waits for the next Start: a retune, a control channel, a system added, a recording setting.
        now.sources[0].center_hz = 852e6;
        now.systems[0].sites[0].control_channels_hz.push(851_212_500.0);
        now.systems.push(serde_json::from_value(serde_json::json!({ "shortName": "added", "sites": [] })).unwrap());
        now.conventional[0].channels[0].freq_hz = 851_600_000.0;
        now.recording.min_call_s = 9.0;
        // Applies while recording.
        now.sources[0].name = "Whip".into();
        now.systems[0].share = true;
        now.systems[0].sites[0].directory_id = "site_n".into();
        now.systems[0].plugins.insert("openmhz".into(), [(CopyId::FIRST, serde_json::json!({ "key": "k" }))].into());
        now.conventional[0].plugins.insert("rdio".into(), [(CopyId::FIRST, serde_json::json!({}))].into());
        now.server.port = 9090;
        assert!(now.needs_restart(&run));
        let undone = now.live_parts(&run);
        assert!(!undone.needs_restart(&run), "no restart needed");
        assert_eq!(undone.sources[0].center_hz, 851e6);
        assert_eq!(undone.systems.len(), 1, "the system added since is taken out");
        assert_eq!(undone.systems[0].sites[0].control_channels_hz, [851_012_500.0]);
        assert_eq!(undone.conventional[0].channels[0].freq_hz, 851_500_000.0);
        assert_eq!(undone.recording.min_call_s, run.recording.min_call_s);
        assert_eq!(undone.sources[0].name, "Whip");
        assert!(undone.systems[0].share);
        assert_eq!(undone.systems[0].sites[0].directory_id, "site_n");
        assert_eq!(undone.systems[0].plugins, now.systems[0].plugins);
        assert_eq!(undone.conventional[0].plugins, now.conventional[0].plugins);
        assert_eq!(undone.server.port, 9090, "the rest of the config as edited");
        // A system taken out since comes back, with its own settings.
        let mut gone = run.clone();
        gone.systems.clear();
        assert_eq!(gone.live_parts(&run).systems, run.systems);
    }

    /// Keys are read for the systems that record: not for a conventional
    /// system with no channel on, whatever key source it names.
    #[test]
    fn keys_are_for_the_systems_that_record() {
        let mut c: Config = serde_json::from_value(serde_json::json!({ "conventional": [{ "shortName": "town", "keys": "gone", "channels": [{ "freqHz": 851500000, "mode": "p25", "enabled": false }] }] })).unwrap();
        assert!(!c.has_keys());
        c.conventional[0].channels[0].enabled = true;
        assert!(c.has_keys());
    }

    #[test]
    fn two_first_found_are_two_sources() {
        let rtl = |id: u32| -> Source { serde_json::from_value(serde_json::json!({ "id": id, "type": "rtlsdr", "serial": "", "centerHz": 0, "rateHz": 2400000 })).unwrap() };
        let c = Config { sources: vec![rtl(3), rtl(7)], ..Default::default() };
        assert_eq!(c.sources[0].label(), c.sources[1].label(), "one label");
        assert_eq!((c.source_at(SourceId(7)), c.source_at(SourceId(3))), (Some(1), Some(0)), "two sources");
        assert_eq!(c.pins(&[SourceId(7)]), Pins::only(vec![1]));
    }

    #[test]
    fn rtl_usb_transfers_checked() {
        let rtl = |rate_hz: f64, buf_len: u32| Source { id: Default::default(), kind: SourceKind::Rtlsdr { device_index: None, address: String::new(), bias_tee: false, serial: String::new(), gain_db: 30.0, agc: false, buf_len, buffers: 0 }, center_hz: 851e6, rate_hz, ppm: 0.0, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, name: String::new() };
        let mut c = Config { sources: vec![rtl(2.4e6, 65_536)], systems: vec![system("s", &[851_012_500.0])], ..Default::default() };
        assert_eq!(c.problem(), None);
        c.sources[0] = rtl(2.4e6, 65_000);
        assert!(c.problem().unwrap().contains("multiple of 512"));
        let hackrf = |lna_db, vga_db| Source { id: Default::default(), kind: SourceKind::Hackrf { serial: String::new(), lna_db, vga_db, amp: false, bias_tee: false }, center_hz: 851e6, rate_hz: 8e6, ppm: 0.0, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, name: String::new() };
        c.sources[0] = hackrf(16, 20);
        assert_eq!(c.problem(), None);
        c.sources[0] = hackrf(20, 20);
        assert!(c.problem().unwrap().contains("8 dB steps"));
        let back: Config = serde_json::from_str(r#"{"sources":[{"type":"rtlsdr","serial":"","centerHz":0,"rateHz":2400000,"ppm":0}]}"#).unwrap();
        assert!(matches!(back.sources[0].kind, SourceKind::Rtlsdr { buf_len: 0, buffers: 0, .. }));
        let json = serde_json::to_value(&rtl(2.4e6, 65_536)).unwrap();
        assert_eq!((json["bufLen"].as_u64(), json["buffers"].as_u64()), (Some(65_536), Some(0)));
    }

    fn system(name: &str, ccs: &[f64]) -> System {
        System::one_site(name, Site { control_channels_hz: ccs.to_vec(), ..Default::default() })
    }

    /// Four auto RTLs for one 800 MHz P25 site wider than one of them: Start
    /// places all four, over every voice channel; knowing only the control
    /// channel, the spares go alongside rather than stopping Start.
    #[test]
    fn every_auto_source_is_placed_over_a_wide_site() {
        let rtl = || Source { id: Default::default(), kind: SourceKind::Rtlsdr { device_index: None, address: String::new(), bias_tee: false, serial: String::new(), gain_db: 30.0, agc: false, buf_len: 0, buffers: 0 }, center_hz: 0.0, rate_hz: 2_400_000.0, ppm: 0.0, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, name: String::new() };
        let mut sys = system("p25", &[856_237_500.0]);
        sys.sites[0].voice_channels_hz = (0..=30).map(|k| 851_012_500.0 + k as f64 * 262_500.0).collect();
        let mut c = Config { sources: vec![rtl(), rtl(), rtl(), rtl()], systems: vec![sys], ..Default::default() };
        assert_eq!(c.problem(), None);
        let centers = c.resolved_centers();
        for f in c.systems[0].sites[0].voice_channels_hz.iter().chain(&c.systems[0].sites[0].control_channels_hz) {
            assert!(c.sources.iter().zip(&centers).any(|(s, &x)| s.reaches(x, *f)), "{f} not reached by {centers:?}");
        }
        assert!(c.placement().iter().all(|p| p.listed > 0), "each is needed");
        c.systems[0].sites[0].voice_channels_hz.clear();
        assert_eq!(c.problem(), None, "{:?}", c.resolved_centers());
        // Only the control channel known: the spares are placed, but nothing listed needs them.
        assert_eq!(c.placement().iter().map(|p| p.listed).collect::<Vec<_>>(), [1, 0, 0, 0]);
    }

    /// A Tier III site learning its channels from the air, an auto radio for
    /// its control channel and one for its voice: the voice one goes over the
    /// channel table's frequencies (or the voice channels), which are
    /// recorded when granted; knowing only the control channel, it's put
    /// beside the others, where the advice heard the calls tells it to go.
    #[test]
    fn a_dmr_sites_granted_channels_place_a_radio() {
        let rtl = |rate_hz: f64, center_hz: f64| Source { id: Default::default(), kind: SourceKind::Rtlsdr { device_index: None, address: String::new(), bias_tee: false, serial: String::new(), gain_db: 30.0, agc: false, buf_len: 0, buffers: 0 }, center_hz, rate_hz, ppm: 0.0, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, name: String::new() };
        let mut dmr = system("tier3", &[451_012_500.0]);
        dmr.kind = SystemKind::Dmr;
        let voice = [452_512_500.0, 453_387_500.0];
        let c = |dmr: &System| Config { sources: vec![rtl(2_400_000.0, 852_731_250.0), rtl(1_024_000.0, 0.0), rtl(1_920_000.0, 0.0)], systems: vec![system("p25", &[853_750_000.0]), dmr.clone()], ..Default::default() };
        let over_voice = |c: &Config| voice.iter().all(|&f| c.sources[2].reaches(c.resolved_centers()[2], f));

        dmr.sites[0].lcn_table_hz = [("1".to_string(), voice[0]), ("2".to_string(), voice[1])].into();
        let with_table = c(&dmr);
        assert_eq!(with_table.problem(), None);
        assert!(over_voice(&with_table), "{:?}", with_table.resolved_centers());
        assert!(with_table.placement()[2].listed > 0);
        // Not watched: the engine's DMR site still listens to the control channel alone.
        assert!(with_table.systems[1].sites[0].watched_channels(&with_table.systems[1]).is_empty());

        dmr.sites[0].lcn_table_hz.clear();
        dmr.sites[0].voice_channels_hz = voice.to_vec();
        assert!(over_voice(&c(&dmr)), "voice channels place it as the table does");

        dmr.sites[0].voice_channels_hz.clear();
        let bare = c(&dmr);
        assert!(!over_voice(&bare) && bare.placement()[2].listed == 0, "{:?}", bare.resolved_centers());
        // Heard there: the advice gives it a centre over them, as auto wouldn't put it there.
        let heard: Heard = [("tier3".to_string(), voice.iter().map(|&hz| Weighted { hz, weight: 1700.0 }).collect())].into();
        let a = bare.advice(&[], &heard).expect("advice");
        let s = &a.sources[2];
        assert!(s.changed && !s.auto && !s.released && a.after.reached > a.before.reached, "{a:?}");
        assert!(voice.iter().all(|&f| bare.sources[2].reaches(s.center_hz.unwrap(), f)), "{a:?}");
    }

    #[test]
    fn several_systems_centers_and_engine_config() {
        let rtl = || Source { id: Default::default(), kind: SourceKind::Rtlsdr { device_index: None, address: String::new(), bias_tee: false, serial: String::new(), gain_db: 30.0, agc: false, buf_len: 0, buffers: 0 }, center_hz: 0.0, rate_hz: 2_400_000.0, ppm: 0.0, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, name: String::new() };
        let mut c = Config { sources: vec![rtl(), rtl()], ..Default::default() };
        let mut a = system("east", &[851_012_500.0]);
        a.sites[0].voice_channels_hz = vec![851_500_000.0, 852_000_000.0];
        a.sites[0].expect = SiteIdentity { nac: Some(0x443), site: Some(3), ..Default::default() };
        let mut b = system("west", &[771_106_250.0]);
        b.recording.record_unknown = Some(false);
        b.recording.min_call_s = Some(2.0);
        c.systems = vec![a, b, System { enabled: false, ..system("off", &[460_000_000.0]) }];
        assert_eq!(c.problem(), None);
        // Each auto source takes a system the ones before it don't cover.
        let centers = c.resolved_centers();
        let hw = usable_half_width(2_400_000.0, DEFAULT_GUARD_HZ);
        for f in [851_012_500.0, 851_500_000.0, 852_000_000.0] {
            assert!((f - centers[0]).abs() <= hw, "{f} not in source 1 at {}", centers[0]);
        }
        assert!((771_106_250.0 - centers[1]).abs() <= hw, "west's CC not in source 2 at {}", centers[1]);
        let e = c.engine_config(0.0, &Default::default());
        assert_eq!(e.systems.iter().map(|s| s.short_name.as_str()).collect::<Vec<_>>(), ["east", "west"]);
        assert_eq!(e.systems[0].sites[0].expect.nac(), Some(0x443));
        assert_eq!(e.systems[0].sites[0].expect.site(), Some(3));
        assert!(e.systems[0].calls.record_unknown && !e.systems[1].calls.record_unknown);
        assert_eq!((e.systems[0].save.min_call_s, e.systems[1].save.min_call_s), (0.0, 2.0));
        let saved = serde_json::to_string(&c.systems[1]).unwrap();
        assert!(saved.contains(r#""recording":{"recordUnknown":false,"minCallS":2.0}"#), "{saved}");
        assert!(!serde_json::to_string(&c.systems[0]).unwrap().contains("recording"));
        assert!(e.drop_duplicates);
        assert!(e.systems.iter().all(|s| s.picked.is_empty()), "every talkgroup, unless a system picks");
        // #350: west records all but its dynamic talkgroups; the setting is the SDK's, saved as it reads.
        c.systems[1].record_talkgroups = serde_json::from_value(serde_json::json!({ "talkgroupMode": "allBut", "talkgroupDeny": ["2????"] })).unwrap();
        assert_eq!(c.problem(), None);
        let e = c.engine_config(0.0, &Default::default());
        assert!(e.systems[0].picked.is_empty() && !e.systems[1].picked.passes(20002) && e.systems[1].picked.passes(101));
        assert!(serde_json::to_string(&c.systems[1]).unwrap().contains(r#""recordTalkgroups":{"talkgroupMode":"allBut","talkgroupDeny":["2????"]}"#));
        c.systems[1].record_talkgroups.talkgroup_deny = vec!["2xxxx".into()];
        assert!(c.problem().unwrap().starts_with("west's talkgroups: \"2xxxx\" isn't a talkgroup"), "{:?}", c.problem());
        c.systems[1].record_talkgroups.talkgroup_mode = trunk_recorder_plugin::filter::TalkgroupMode::Only;
        c.systems[1].record_talkgroups.talkgroup_deny.clear();
        assert!(c.problem().unwrap().contains("\"Only these\""), "{:?}", c.problem());
        c.systems[1].record_talkgroups = Default::default();
        // A plugin delay's talkgroups are the same type, checked the same way, saved as it reads.
        c.systems[1].plugin_delays = serde_json::from_value(serde_json::json!([{ "talkgroups": { "talkgroupMode": "only", "talkgroupAllow": ["1001 x"] }, "delayS": 60 }])).unwrap();
        assert!(c.problem().unwrap().starts_with("west: a delay's talkgroups: \"x\" isn't a talkgroup"), "{:?}", c.problem());
        c.systems[1].plugin_delays[0].talkgroups.talkgroup_allow = vec!["1001".into()];
        assert_eq!(c.problem(), None);
        assert!(serde_json::to_string(&c.systems[1]).unwrap().contains(r#""pluginDelays":[{"talkgroups":{"talkgroupMode":"only","talkgroupAllow":["1001"]},"delayS":60.0}]"#));
        c.systems[1].plugin_delays.clear();
        // A second site of east: its own control channel, east's rules; site names its own.
        c.systems[0].sites.push(Site { name: "east-2".into(), control_channels_hz: vec![851_212_500.0], ..Default::default() });
        let e = c.engine_config(0.0, &Default::default());
        let sites: Vec<_> = trunk_core::trunk::sites(&e.systems).map(|(n, s)| (e.systems[n as usize].short_name.as_str(), s.name.as_str(), e.systems[n as usize].calls.record_unknown)).collect();
        assert_eq!(sites, [("east", "east", true), ("east", "east-2", true), ("west", "west", false)]);
        c.systems[0].sites[1].name = "east".into();
        assert!(c.problem().unwrap().contains("Two sites of east are named \"east\""), "{:?}", c.problem());
        // Nor may a site take another system's short name.
        c.systems[0].sites[1].name = "west".into();
        assert!(c.problem().unwrap().contains("A site of east is named \"west\""), "{:?}", c.problem());
        c.systems[0].sites.pop();
        // One source can't hold both.
        c.sources.pop();
        assert!(c.problem().unwrap().contains("west"), "{:?}", c.problem());
        // Short names are folders: unique.
        c.sources.push(rtl());
        c.systems[1].short_name = "east".into();
        assert!(c.problem().unwrap().contains("east"));
    }

    #[test]
    fn rows_sharing_a_frequency() {
        let row = |tone: &str, tg: Option<u32>| Channel {
            freq_hz: 154_325_000.0,
            mode: ConvMode::Fm,
            name: String::new(),
            talkgroup: tg,
            description: String::new(),
            tag: String::new(),
            group: String::new(),
            squelch_db: None,
            bandwidth_khz: None,
            code: tone.into(),
            slot: None,
            match_talkgroup: None,
            enabled: true, auto_tune: false, receive_on: Vec::new(), stereo: Default::default(), denoise_db: None,
        };
        let mut c = Config { conventional: vec![Conventional::default()], ..Default::default() };
        c.conventional[0].channels = vec![row("", None), row("D023N", None), row("151.4", Some(500)), row("94.8", None)];
        assert_eq!(c.problem(), None);
        let e = c.engine_channels();
        assert_eq!(e.iter().map(|x| x.talkgroup.unwrap_or(x.default_talkgroup)).collect::<Vec<_>>(), vec![154325, 1543251, 500, 1543253]);
        assert_eq!(e[1].access, Some(Access::Tone(trunk_core::dsp::inband::subaudible::Tone::Dcs(23, false))));
        c.conventional[0].channels.push(row("D047I", None));
        assert_eq!(c.problem().as_deref(), Some("Conventional channel 154.32500 MHz has two rows for D023N and D047I (the same signal)."));
        c.conventional[0].channels.pop();
        c.conventional[0].channels.push(row("", None));
        assert!(c.problem().unwrap().contains("listed twice without a tone"));
        c.conventional[0].channels.pop();
        c.conventional[0].channels.push(row("151.5", None));
        assert_eq!(c.problem().as_deref(), Some("Conventional channel 154.32500 MHz: 151.5 Hz isn't a standard CTCSS tone — 151.4?."));
        c.conventional[0].channels.pop();
        // FM names no talkgroup, and has no slots.
        c.conventional[0].channels[3].match_talkgroup = Some(1);
        assert_eq!(c.problem().as_deref(), Some("Conventional channel 154.32500 MHz: Match TG 1: FM names no talkgroup — leave it empty."));
        c.conventional[0].channels[3].match_talkgroup = None;
        c.conventional[0].channels[3].slot = Some(1);
        assert!(c.problem().unwrap().contains("only DMR has slots"), "{:?}", c.problem());
        // P25 rows split by talkgroup, a typed number filed under, the others the air's.
        let p25 = |code: &str, tg: Option<u32>, m: Option<u32>| Channel { freq_hz: 154_325_000.0, mode: ConvMode::P25, code: code.into(), match_talkgroup: m, ..row("", tg) };
        c.conventional[0].channels = vec![p25("293", Some(45351), Some(1)), p25("293", None, Some(2)), p25("293", None, None)];
        assert_eq!(c.problem(), None);
        let e = c.engine_channels();
        assert_eq!(e.iter().map(|x| (x.talkgroup, x.default_talkgroup)).collect::<Vec<_>>(), [(Some(45351), 154325), (None, 1543251), (None, 1543252)]);
        assert_eq!(e[0].access, Some(Access::P25 { nac: Some(0x293), tg: Some(1) }));
        c.conventional[0].channels.push(p25("NAC 293 TG 2", None, None));
        assert_eq!(c.problem().as_deref(), Some("Conventional channel 154.32500 MHz has two rows for NAC 293 TG 2."));
    }

    /// Each system's tone steadiness is its recording rules', trunked and conventional alike (the
    /// engine takes it from its system, as a conventional channel takes its keys): the default,
    /// the detector's 12 dB, unless the system sets its own (held to its range as the config comes in).
    #[test]
    fn each_systems_tone_steadiness_is_its_recording_rules() {
        let mut c: Config = serde_json::from_value(serde_json::json!({
            "systems": [{ "shortName": "a", "sites": [{ "controlChannelsHz": [851012500] }] }, { "shortName": "b", "sites": [{ "controlChannelsHz": [851512500] }], "recording": { "toneSteadyDb": 6 } }],
            "conventional": [{ "shortName": "c", "channels": [{ "freqHz": 155000000, "mode": "fm" }] }, { "shortName": "d", "channels": [{ "freqHz": 156000000, "mode": "fm" }], "recording": { "toneSteadyDb": 40 } }]
        }))
        .unwrap();
        c.hold_to_limits();
        let e = c.engine_config(0.0, &Default::default());
        assert_eq!(e.systems.iter().map(|s| (s.short_name.as_str(), s.tone_steady_db)).collect::<Vec<_>>(), [("a", 12.0), ("b", 6.0), ("c", 12.0), ("d", 20.0)]);
    }

    #[test]
    fn channel_file_link_edit_save_load_unlink() {
        let dir = std::env::temp_dir().join(format!("trunk-pro-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg_path = dir.join("config.json");
        let mut c = Config { conventional: vec![Conventional::default()], ..Default::default() };
        c.conventional[0].channels = vec![Channel {
            freq_hz: 154_430_000.0,
            mode: ConvMode::Fm,
            name: "Fire".into(),
            talkgroup: None,
            description: String::new(),
            tag: String::new(),
            group: String::new(),
            squelch_db: None,
            bandwidth_khz: None,
            code: String::new(),
            slot: None,
            match_talkgroup: None,
            enabled: true, auto_tune: false, receive_on: Vec::new(), stereo: Default::default(), denoise_db: None,
        }];
        // Linking a new path writes the current list there.
        c.link_channel_file(0, &cfg_path, "channels.csv").unwrap();
        let file = dir.join("channels.csv");
        assert!(std::fs::read_to_string(&file).unwrap().contains("154.4300,,,,fm,Fire"));
        // Edited in a spreadsheet: re-read.
        std::fs::write(&file, "Frequency,Mode,Alpha Tag
154.4300,fm,Fire
460.125,p25,PD
").unwrap();
        c.load_channel_file(0, &cfg_path).unwrap();
        assert_eq!(c.conventional[0].channels.len(), 2);
        assert_eq!(c.conventional[0].channel_file_status, "2 channels read.");
        // Saved without the list; loading reads the file again.
        c.save(&cfg_path).unwrap();
        let saved = std::fs::read_to_string(&cfg_path).unwrap();
        assert!(saved.contains("\"channelFile\": \"channels.csv\"") && saved.contains("\"channels\": []"), "{saved}");
        assert_eq!(Config::load(&cfg_path).unwrap().conventional[0].channels.len(), 2);
        // A broken file keeps the last good list and says why.
        std::fs::write(&file, "Name\nx\n").unwrap();
        assert!(c.load_channel_file(0, &cfg_path).unwrap_err().contains("No Frequency column"));
        assert_eq!(c.conventional[0].channels.len(), 2);
        // Unlinking keeps the channels in the config.
        c.link_channel_file(0, &cfg_path, "").unwrap();
        c.save(&cfg_path).unwrap();
        assert_eq!(Config::load(&cfg_path).unwrap().conventional[0].channels.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Keys this version doesn't know are saved back as they were (the
    /// interface saves the whole config on every change).
    #[test]
    fn unknown_keys_survive_a_save() {
        let text = r#"{ "systems": [{ "shortName": "a", "controlChannelsHz": [851012500], "futureKey": [1, 2] }],
                        "conventional": [{ "shortName": "c", "note": "mine" }],
                        "recording": { "newRule": true }, "server": { "tls": { "cert": "x" } }, "log": { "rotate": 7 },
                        "multisite": { "window": 3 } }"#;
        let c: Config = serde_json::from_str(text).unwrap();
        let back = serde_json::to_value(&c).unwrap();
        assert_eq!(back["systems"][0]["futureKey"], serde_json::json!([1, 2]));
        assert_eq!(back["conventional"][0]["note"], "mine");
        assert_eq!(back["recording"]["newRule"], true);
        assert_eq!(back["server"]["tls"]["cert"], "x");
        assert_eq!(back["log"]["rotate"], 7);
        assert_eq!(back["multisite"]["window"], 3);
        assert_eq!(serde_json::from_value::<Config>(back.clone()).unwrap(), c);
        assert!(back["conventional"][0].get("channelFileStatus").is_none(), "an empty status isn't written");
    }

    /// Every config field whose value is one of a set of names (an enum in
    /// docs/api/protocol.schema.json), written with a name this version doesn't
    /// know (a newer version's), is refused saying it, or saved back as written
    /// ([`Kept`]): never read as something else and saved over. Each is tried in a
    /// config of its own, once with its first name (which must load) and once
    /// with the unknown one.
    #[test]
    fn every_unknown_name_is_refused_or_saved_as_written() {
        use serde_json::Value;
        #[derive(Clone)]
        enum Seg {
            /// A key, with what its object needs beside it.
            Key(String, serde_json::Map<String, Value>),
            Index,
        }
        type Place = (String, Vec<Seg>, String);
        let schema: Value = serde_json::from_str(&std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/api/protocol.schema.json")).unwrap()).unwrap();
        let defs = &schema["definitions"];
        // A set's first name, when `p` is one.
        let first = |p: &Value| -> Option<String> {
            let p = match p.get("$ref").and_then(Value::as_str) {
                Some(r) => &defs[r.rsplit('/').next().unwrap()],
                None => p,
            };
            p["enum"].as_array()?.iter().find_map(|n| n.as_str().map(str::to_string))
        };
        // The least a field can be written as: its constant, first name, nothing, or an object of what it needs.
        fn least(defs: &Value, p: &Value) -> Value {
            if let Some(c) = p.get("const") {
                return c.clone();
            }
            if let Some(r) = p.get("$ref").and_then(Value::as_str) {
                return least(defs, &defs[r.rsplit('/').next().unwrap()]);
            }
            if let Some(n) = p.get("enum").and_then(|e| e.get(0)) {
                return n.clone();
            }
            if let Some(b) = p.get("anyOf").or(p.get("oneOf")).and_then(|a| a.get(0)) {
                return least(defs, b);
            }
            match p["type"].as_str() {
                Some("string") => "".into(),
                Some("number" | "integer") => 0.into(),
                Some("boolean") => false.into(),
                Some("array") => serde_json::json!([]),
                _ => Value::Object(needs(defs, p, "")),
            }
        }
        // What an object needs beside `key`: its other required fields, at their least.
        fn needs(defs: &Value, obj: &Value, key: &str) -> serde_json::Map<String, Value> {
            let required = obj["required"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|k| *k != key);
            required.map(|k| (k.to_string(), least(defs, &obj["properties"][k]))).collect()
        }
        // An object's fields (`name`: its type, or where it is when it has none of its own).
        fn walk(defs: &Value, obj: &Value, name: &str, at: &mut Vec<Seg>, open: &mut Vec<String>, out: &mut Vec<Place>, first: &dyn Fn(&Value) -> Option<String>) {
            if open.iter().any(|n| n == name) {
                return;
            }
            open.push(name.to_string());
            for (k, p) in obj["properties"].as_object().into_iter().flatten() {
                at.push(Seg::Key(k.clone(), needs(defs, obj, k)));
                visit(defs, p, &format!("{name}.{k}"), at, open, out, first);
                at.pop();
            }
            open.pop();
        }
        fn visit(defs: &Value, p: &Value, key: &str, at: &mut Vec<Seg>, open: &mut Vec<String>, out: &mut Vec<Place>, first: &dyn Fn(&Value) -> Option<String>) {
            if let Some(f) = first(p) {
                return out.push((key.to_string(), at.clone(), f));
            }
            if let Some(r) = p.get("$ref").and_then(Value::as_str) {
                let name = r.rsplit('/').next().unwrap();
                return if defs[name].get("properties").is_some() { walk(defs, &defs[name], name, at, open, out, first) } else { visit(defs, &defs[name], key, at, open, out, first) };
            }
            if p.get("properties").is_some() {
                return walk(defs, p, key, at, open, out, first);
            }
            for b in p.get("anyOf").or(p.get("oneOf")).and_then(Value::as_array).into_iter().flatten() {
                visit(defs, b, key, at, open, out, first);
            }
            if let Some(items) = p.get("items") {
                at.push(Seg::Index);
                visit(defs, items, key, at, open, out, first);
                at.pop();
            }
            if let Some(more) = p.get("additionalProperties").filter(|m| m.is_object()) {
                at.push(Seg::Key("x".into(), Default::default()));
                visit(defs, more, key, at, open, out, first);
                at.pop();
            }
        }
        let mut places = vec![];
        walk(defs, &defs["Config"], "Config", &mut vec![], &mut vec![], &mut places, &first);
        let build = |path: &[Seg], leaf: &str| path.iter().rev().fold(Value::from(leaf), |v, s| match s {
            Seg::Key(k, beside) => {
                let mut o = beside.clone();
                o.insert(k.clone(), v);
                Value::Object(o)
            }
            Seg::Index => serde_json::json!([v]),
        });
        let pointer = |path: &[Seg]| path.iter().map(|s| match s { Seg::Key(k, _) => format!("/{k}"), Seg::Index => "/0".into() }).collect::<String>();
        const NEW: &str = "zz_newer_name";
        let (mut tried, mut wrong) = (std::collections::BTreeSet::new(), vec![]);
        for (key, path, name) in &places {
            if let Err(e) = Config::from_value(build(path, name)) {
                wrong.push(format!("{key}: with {name:?}, doesn't load ({e}): the test needs to build more beside it"));
                continue;
            }
            tried.insert(key.clone());
            match Config::from_value(build(path, NEW)) {
                Err(e) if e.to_string().contains(NEW) => {}
                Err(e) => wrong.push(format!("{key}: refused without saying which ({e})")),
                Ok(c) => {
                    let back = serde_json::to_value(&c).unwrap();
                    if back.pointer(&pointer(path)) != Some(&Value::from(NEW)) {
                        wrong.push(format!("{key}: read, and saved as {:?}", back.pointer(&pointer(path))));
                    }
                }
            }
        }
        assert!(tried.contains("SignalDef.pattern") && tried.contains("Config.sources.gainMode") && tried.len() >= 27, "tried {}: {tried:?}", tried.len());
        assert!(wrong.is_empty(), "names this version doesn't know, lost or refused without a word:\n{}", wrong.join("\n"));
    }

    /// A source is stored flat — its kind's keys beside the ones every
    /// source has — and reads back the same, for every kind.
    #[test]
    fn sources_keep_their_flat_form() {
        let kinds = [
            serde_json::json!({ "type": "rtlsdr", "serial": "50", "centerHz": 496.4e6, "rateHz": 2.4e6, "gainDb": 16.6, "agc": false, "ppm": -2, "bufLen": 0, "buffers": 0 }),
            serde_json::json!({ "type": "usrp", "args": "serial=31A", "centerHz": 858e6, "rateHz": 8e6, "gainDb": 32, "antenna": "TX/RX", "ppm": -1.98, "wireFormat": "sc12" }),
            serde_json::json!({ "type": "airspy", "centerHz": 852e6, "rateHz": 6e6, "gainMode": "manual", "lnaStep": 12 }),
            serde_json::json!({ "type": "bladerf", "centerHz": 857e6, "rateHz": 8e6 }),
            serde_json::json!({ "type": "bladerf", "centerHz": 857e6, "rateHz": 122.88e6, "oversample": true, "wireFormat": "sc12" }),
            serde_json::json!({ "type": "hackrf", "centerHz": 852e6, "rateHz": 8e6, "lnaDb": 24, "amp": true }),
            serde_json::json!({ "type": "soapy", "args": "driver=sdrplay", "centerHz": 852e6, "rateHz": 8e6 }),
            serde_json::json!({ "type": "file", "path": "a.cu8", "centerHz": 852e6, "rateHz": 2.4e6, "realtime": true }),
        ];
        for k in kinds {
            let s: Source = serde_json::from_value(k.clone()).unwrap();
            let back = serde_json::to_value(&s).unwrap();
            for (key, v) in k.as_object().unwrap() {
                assert_eq!(back[key].as_f64().or(back[key].as_str().map(|_| 0.0)), v.as_f64().or(v.as_str().map(|_| 0.0)), "{key} of {k}");
                assert!(back.get(key).is_some(), "{key} of {k}");
            }
            assert!(back.get("kind").is_none(), "flat: {back}");
            assert_eq!(serde_json::from_value::<Source>(back).unwrap(), s);
        }
        let c = Config::from_json(r#"{"sources":[{"type":"HackRF","centerHz":0,"rateHz":8e6},{"type":"RTLSDR","centerHz":0,"rateHz":2.4e6,"serial":"","ppm":-2}]}"#).unwrap();
        assert!(matches!(c.sources[0].kind, SourceKind::Hackrf { lna_db: 16, vga_db: 20, amp: false, .. }), "type in any case");
        assert_eq!((c.sources[1].ppm, c.sources[1].guard_hz), (-2.0, DEFAULT_GUARD_HZ));
    }

    /// Every kind of source is in [`SourceInfo::ALL`] (or its `type` wouldn't read in any case), and
    /// each kind's table entry is the one its settings are told by.
    #[test]
    fn every_source_type_is_known() {
        let keys: Vec<&str> = SourceInfo::ALL.iter().map(|i| i.key).collect();
        for t in &keys {
            let e = serde_json::from_value::<SourceKind>(serde_json::json!({ "type": t })).err().map(|e| e.to_string()).unwrap_or_default();
            assert!(!e.contains("unknown variant"), "{t}: {e}");
            let kind: SourceKind = serde_json::from_value(serde_json::json!({ "type": t, "path": "x.cu8", "realtime": true, "url": "https://x/y" })).unwrap();
            assert_eq!(kind.info().key, *t, "the table's entry for {t}");
            assert_eq!(SourceInfo::of(&t.to_uppercase()).map(|i| i.key), Some(*t), "in any case");
        }
        let e = serde_json::from_value::<SourceKind>(serde_json::json!({ "type": "nope" })).unwrap_err().to_string();
        for t in &keys {
            assert!(e.contains(t), "the source kinds are {keys:?}, serde lists: {e}");
        }
        assert_eq!(keys.len(), keys.iter().collect::<std::collections::HashSet<_>>().len(), "each once");
    }

    /// What the kinds say of themselves is consistent: a radio has a gain and a crystal, a capture file
    /// and a stream aren't one; a server has a port; only an RTL-SDR takes whole ppm and has a steady rate.
    #[test]
    fn a_kind_says_what_it_is() {
        for i in SourceInfo::ALL {
            assert!(!i.rates.is_empty() && i.rates.iter().all(|&r| r > 0), "{}: its rates", i.key);
            assert_eq!(i.radio, i.device.is_some(), "{}: a radio is named by something", i.key);
            assert!(i.native as u8 + i.library as u8 + i.network as u8 <= 1, "{}: one way of being opened", i.key);
            assert_eq!(i.port.is_some(), matches!(i.device, Some(Device::Address)) || i.key == "rtlsdr", "{}: a port where it can be a server", i.key);
            if let Some(max) = i.steady_max {
                assert!(i.rates.contains(&max), "{}: its steady rate is one it offers", i.key);
            }
            if let Some(min) = i.advise_min {
                assert!(i.rates.contains(&min) && i.steady_max.is_none_or(|max| min <= max), "{}: its lowest advised rate is one it offers", i.key);
            }
        }
        assert_eq!(SourceInfo::ALL.iter().filter(|i| i.whole_ppm || i.steady_max.is_some()).map(|i| i.key).collect::<Vec<_>>(), ["rtlsdr"]);
        assert_eq!((SourceInfo::RTLSDR.port, SourceInfo::SPYSERVER.port), (Some(RTL_TCP_PORT), Some(SPYSERVER_PORT)));
        assert_eq!(SourceInfo::ALL.iter().filter(|i| !i.radio).map(|i| i.key).collect::<Vec<_>>(), ["file", "stream"]);
    }

    #[test]
    fn a_closed_choice_reads_in_any_case_and_is_saved_in_its_own() {
        let c = Config::from_json(r#"{ "systems": [{ "shortName": "a", "type": "P25", "sites": [{ "controlChannelsHz": [1], "modulation": "QPSK" }], "unitNames": { "mode": " OTA " } }],
            "conventional": [{ "shortName": "c", "channels": [{ "freqHz": 1, "mode": "NXDN48" }] }], "recording": { "vocoder": "Standard", "m4a": { "encoder": "FFmpeg" } } }"#).unwrap();
        assert_eq!((c.systems[0].kind, c.systems[0].sites[0].modulation, c.systems[0].unit_names.mode), (SystemKind::P25, Modulation::Qpsk, UnitNamesMode::Ota));
        assert_eq!((c.conventional[0].channels[0].mode, c.recording.vocoder, c.recording.m4a.encoder), (ConvMode::Nxdn(trunk_core::nxdn::Rate::N48), Vocoder::Standard, M4aEncoder::Ffmpeg));
        let saved = serde_json::to_string(&c).unwrap();
        assert!(saved.contains(r#""type":"p25""#) && saved.contains(r#""modulation":"qpsk""#) && saved.contains(r#""mode":"ota""#) && saved.contains(r#""vocoder":"standard""#), "{saved}");
        let e = Config::from_json(r#"{ "systems": [{ "shortName": "a", "type": "p26" }] }"#).unwrap_err().to_string();
        assert!(e.contains("p26") && e.contains("smartnet"), "names the value and the choices: {e}");
        let c = Config::from_json(r#"{ "sources": [{ "type": "RTLSDR", "serial": "", "centerHz": 0, "rateHz": 2.4e6, "ppm": 0 }], "log": { "level": "Warn", "frequencyFormat": "MHz", "talkgroupDisplayFormat": "ID_TAG" },
            "server": { "macIcon": "Dock", "interfaces": { "city": { "port": 8090, "access": "Control" } } } }"#).unwrap();
        assert_eq!((c.server.mac_icon, c.server.mac_icon.in_dock(), c.server.mac_icon.in_menu_bar()), (MacIcon::Dock, true, false));
        assert!(matches!(c.sources[0].kind, SourceKind::Rtlsdr { .. }));
        assert_eq!((c.log.level, c.log.frequency_format, c.log.talkgroup_display_format), (crate::log::Level::Warning, crate::log::FrequencyFormat::Mhz, crate::log::TalkgroupFormat::IdTag));
        assert_eq!(c.server.interfaces["city"].access, ApiAccess::Control);
        let saved = serde_json::to_string(&c).unwrap();
        assert!(saved.contains(r#""type":"rtlsdr""#) && saved.contains(r#""level":"warning""#) && saved.contains(r#""talkgroupDisplayFormat":"id_tag""#) && saved.contains(r#""access":"control""#), "{saved}");
    }

    /// Signing in off is saved as a config always was; on, it needs a control
    /// user who can sign in (to turn it off again), and anonymous control is
    /// no such thing.
    #[test]
    fn signing_in_needs_a_way_back_out() {
        let c = Config::default();
        assert!(!serde_json::to_string(&c).unwrap().contains("auth"), "off: no auth key");
        assert_eq!(c.server.auth.problem(), None);
        let user = |access| AuthUser { access, token: Some(AuthToken { hash: "ab".repeat(32), created: 1_794_000_000 }), passkeys: vec![] };
        let mut a = Auth { enabled: true, ..Default::default() };
        assert!(a.problem().unwrap().contains("control"), "nobody at all");
        a.users.insert("wall".into(), user(ApiAccess::Listen));
        assert!(a.problem().is_some(), "a listen user can't turn it off");
        a.users.insert("luke".into(), AuthUser { access: ApiAccess::Control, token: None, passkeys: vec![] });
        assert!(a.problem().is_some(), "a control user with nothing to sign in with can't either");
        let passkey = AuthPasskey { name: "iPhone".into(), created: 1_794_000_000, id: "AQID".into(), key: serde_json::json!({ "cred": {} }) };
        a.users.get_mut("luke").unwrap().passkeys.push(passkey.clone());
        assert!(a.users["luke"].can_sign_in() && a.problem().is_none(), "a passkey alone will do");
        a.users.insert("luke".into(), user(ApiAccess::Control));
        assert_eq!(a.problem(), None);
        a.anonymous = Some(ApiAccess::Listen);
        assert_eq!(a.problem(), None);
        a.anonymous = Some(ApiAccess::Control);
        assert!(a.problem().unwrap().contains("nonymous"));
        assert_eq!(Auth { enabled: false, ..a.clone() }.problem(), None, "off, anything goes");
        let c = Config::from_json(r#"{ "server": { "auth": { "enabled": true, "anonymous": "listen", "users": { "luke": { "access": "control", "token": { "hash": "00", "created": 1794000000 } }, "wall": { "access": "listen" } } } } }"#).unwrap();
        assert_eq!((c.server.auth.anonymous, c.server.auth.users["luke"].access, c.server.auth.users["wall"].token.is_none()), (Some(ApiAccess::Listen), ApiAccess::Control, true));
        assert!(serde_json::to_string(&c).unwrap().contains(r#""auth":{"enabled":true,"anonymous":"listen","users":{"luke":{"access":"control","token":{"hash":"00","created":1794000000}},"wall":{"access":"listen"}}}"#), "no passkeys: no passkeys key");
        // Passkeys, saved as they were read (the key as webauthn-rs wrote it).
        let mut c = c;
        c.server.auth.users.get_mut("wall").unwrap().passkeys.push(passkey);
        let saved = serde_json::to_string(&c).unwrap();
        assert!(saved.contains(r#""wall":{"access":"listen","passkeys":[{"name":"iPhone","created":1794000000,"id":"AQID","key":{"cred":{}}}]}"#), "{saved}");
        assert_eq!(Config::from_json(&saved).unwrap().server.auth, c.server.auth);
    }

    /// A proxy that signs people in: believed from its addresses alone (IPs
    /// and CIDR blocks, v4 and v6; one that's neither, or every address,
    /// refused, signing in on or off); its names are users' (or mapped to them), else `other`'s; a
    /// control user it can name is a way back in, needing no token.
    #[test]
    fn a_proxy_names_users_from_its_addresses() {
        use std::net::IpAddr;
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let p = AuthProxy { from: vec!["127.0.0.1".into(), " 10.1.0.0/16".into(), "fd7a:115c:a1e0::/48".into(), "0.0.0.0/1".into()], ..Default::default() };
        assert_eq!(p.header, "Remote-User", "Authelia's and Authentik's, by default");
        let only = |n: &str| AuthProxy { from: vec![n.into()], ..Default::default() };
        assert!(only("127.0.0.1").trusts(ip("127.0.0.1")) && !only("127.0.0.1").trusts(ip("127.0.0.2")));
        assert!(only("127.0.0.1").trusts(ip("::ffff:127.0.0.1")), "an IPv4 address as IPv6 (bound to ::)");
        assert!(only("10.1.0.0/16").trusts(ip("10.1.255.3")) && !only("10.1.0.0/16").trusts(ip("10.2.0.1")));
        assert!(only("fd7a:115c:a1e0::/48").trusts(ip("fd7a:115c:a1e0:ab12::1")) && !only("fd7a:115c:a1e0::/48").trusts(ip("fd7a:115c:a1e1::1")));
        assert!(only("::1").trusts(ip("::1")) && !only("::1").trusts(ip("127.0.0.1")), "v6 isn't v4");
        assert!(only("0.0.0.0/0").trusts(ip("8.8.8.8")) && !only("0.0.0.0/0").trusts(ip("::2")), "/0: every v4 address");
        assert!(only("10.1.2.3/32").trusts(ip("10.1.2.3")) && !only("10.1.2.3/31").trusts(ip("10.1.2.4")));
        assert_eq!(p.problem(), None);
        for (bad, says) in [("10.0.0.0/33", "0 to 32"), ("::/129", "0 to 128"),("radiobox.local", "isn't an IP"), ("10.0.0.0/", "bits"), ("10.0.0/8", "isn't an IP"), ("1.2.3.4/x", "bits")] {
            let why = AuthProxy { from: vec!["127.0.0.1".into(), bad.into()], ..Default::default() }.problem().unwrap_or_default();
            assert!(why.contains(bad.trim()) && why.contains(says), "{bad}: {why}");
            assert!(!only(bad).trusts(ip("10.0.0.1")), "{bad}: nobody");
        }
        assert!(AuthProxy::default().problem().unwrap().contains("addresses"), "no addresses");
        for every in ["0.0.0.0/0", " ::/0", "10.0.0.0/0"] {
            let why = AuthProxy { from: vec!["127.0.0.1".into(), every.into()], ..Default::default() }.problem().unwrap_or_default();
            assert!(why.contains(every.trim()) && why.contains("every address") && why.contains("turned off"), "{every}: the same as signing in off: {why}");
        }
        assert!(AuthProxy { header: "Remote User".into(), ..only("::1") }.problem().unwrap().contains("header"));
        assert!(AuthProxy { header: String::new(), ..only("::1") }.problem().unwrap().contains("header"));
        assert!(AuthProxy { other: Some(ApiAccess::Control), ..only("::1") }.problem().unwrap().contains("others listen"));
        // Off, a bad one is refused all the same.
        let mut a = Auth { proxy: Some(only("nope")), ..Default::default() };
        assert!(a.problem().unwrap().contains("\"nope\""));
        // A control user with no token: a way in only through the proxy.
        a.proxy = Some(only("127.0.0.1"));
        a.enabled = true;
        a.users.insert("luke".into(), AuthUser { access: ApiAccess::Control, token: None, passkeys: vec![] });
        a.users.insert("wall".into(), AuthUser { access: ApiAccess::Listen, token: None, passkeys: vec![] });
        assert_eq!(a.problem(), None, "the proxy can name luke");
        assert!(Auth { proxy: None, ..a.clone() }.problem().unwrap().contains("control"), "no proxy: nobody can");
        a.users.remove("luke");
        assert!(a.problem().unwrap().contains("control"), "a proxy with nobody with control to name");
        a.users.insert("luke".into(), AuthUser { access: ApiAccess::Control, token: None, passkeys: vec![] });
        // Its names: a user's, or mapped to one; else other's, by its own name.
        a.proxy.as_mut().unwrap().users.insert("luke@example.com".into(), "luke".into());
        a.proxy.as_mut().unwrap().users.insert("ghost@example.com".into(), "nobody".into());
        assert_eq!(a.proxied("luke@example.com"), Some(("luke".into(), ApiAccess::Control)));
        assert_eq!(a.proxied("wall"), Some(("wall".into(), ApiAccess::Listen)), "the same name");
        assert_eq!((a.proxied("stranger"), a.proxied("ghost@example.com")), (None, None), "other none: nobody");
        a.proxy.as_mut().unwrap().other = Some(ApiAccess::Listen);
        assert_eq!(a.proxied("stranger"), Some(("stranger".into(), ApiAccess::Listen)));
        assert_eq!(a.proxied("ghost@example.com"), Some(("ghost@example.com".into(), ApiAccess::Listen)), "mapped to no user: other's");
        assert_eq!(Auth { proxy: None, ..a.clone() }.proxied("luke"), None, "no proxy: nobody");
        // Saved: no proxy key unset; set, what isn't the default alone, read back the same.
        assert!(!serde_json::to_string(&Auth { enabled: true, ..Default::default() }).unwrap().contains("proxy"));
        let c = Config::from_json(r#"{ "server": { "auth": { "proxy": { "from": ["127.0.0.1"] } } } }"#).unwrap();
        assert_eq!(c.server.auth.proxy, Some(only("127.0.0.1")));
        assert!(serde_json::to_string(&c).unwrap().contains(r#""auth":{"enabled":false,"proxy":{"from":["127.0.0.1"],"header":"Remote-User"}}"#));
        let c = Config::from_json(r#"{ "server": { "auth": { "proxy": { "from": ["::1"], "header": "Tailscale-User-Login", "users": { "luke@github": "luke" }, "other": "listen" } } } }"#).unwrap();
        let saved = serde_json::to_string(&c).unwrap();
        assert!(saved.contains(r#""proxy":{"from":["::1"],"header":"Tailscale-User-Login","users":{"luke@github":"luke"},"other":"listen"}"#), "{saved}");
        assert_eq!(Config::from_json(&saved).unwrap().server.auth, c.server.auth);
    }

    /// Cloudflare Access: its team a team name or its URL (the tokens'
    /// issuer, either way), an Audience tag needed; no addresses needed (its
    /// signature is the proof); control for others refused as ever.
    #[test]
    fn cloudflare_is_a_team_and_an_audience() {
        let cf = |team: &str, aud: &str| AuthCloudflare { team: team.into(), aud: aud.into() };
        for team in ["radio", " Radio ", "https://radio.cloudflareaccess.com", "https://RADIO.cloudflareaccess.com/", "my-team-2"] {
            assert!(cf(team, "a1b2").issuer().is_some_and(|i| i.starts_with("https://") && i.ends_with(".cloudflareaccess.com")), "{team}");
        }
        assert_eq!(cf("https://radio.cloudflareaccess.com/", "x").issuer().as_deref(), Some("https://radio.cloudflareaccess.com"));
        assert_eq!(cf("Radio", "x").issuer().as_deref(), Some("https://radio.cloudflareaccess.com"));
        for team in ["", "radio.example.com", "https://radio.example.com", "http://radio.cloudflareaccess.com", "-radio", "radio team", "https://.cloudflareaccess.com", &"x".repeat(64)] {
            assert_eq!(cf(team, "a1b2").issuer(), None, "{team:?}");
        }
        let p = |c: AuthCloudflare| AuthProxy { cloudflare: Some(c), ..Default::default() };
        assert_eq!(p(cf("radio", "a1b2")).problem(), None, "no addresses needed");
        assert!(p(cf("radio.example.com", "a1b2")).problem().unwrap().contains("team"));
        assert!(p(cf("radio", " ")).problem().unwrap().contains("Audience"));
        assert!(AuthProxy { other: Some(ApiAccess::Control), ..p(cf("radio", "a1b2")) }.problem().unwrap().contains("others listen"));
        let c = Config::from_json(r#"{ "server": { "auth": { "proxy": { "cloudflare": { "team": "radio", "aud": "a1b2" }, "users": { "luke@example.com": "luke" } } } } }"#).unwrap();
        let saved = serde_json::to_string(&c).unwrap();
        assert!(saved.contains(r#""proxy":{"from":[],"header":"Remote-User","cloudflare":{"team":"radio","aud":"a1b2"},"users":{"luke@example.com":"luke"}}"#), "{saved}");
        assert!(!serde_json::to_string(&Config::from_json(r#"{ "server": { "auth": { "proxy": { "from": ["::1"] } } } }"#).unwrap()).unwrap().contains("cloudflare"), "unset: no key");
    }

    /// HTTPS off is saved as a config always was; on, its two paths, from
    /// the config's folder unless absolute or `~/…`.
    #[test]
    fn https_is_two_files_and_off_unless_set() {
        let c = Config::from_json(r#"{ "server": { "bind": "0.0.0.0", "port": 8443 } }"#).unwrap();
        assert_eq!((c.server.tls.as_ref(), c.server.scheme()), (None, "http"));
        let saved = serde_json::to_string(&c).unwrap();
        assert!(!saved.contains(r#""tls""#), "off: no tls key");
        assert_eq!(serde_json::to_string(&Config::from_json(&saved).unwrap()).unwrap(), saved);
        let c = Config::from_json(r#"{ "server": { "tls": { "cert": "certs/radiobox.crt", "key": "/etc/ssl/radiobox.key" } } }"#).unwrap();
        assert_eq!(c.server.scheme(), "https");
        assert!(serde_json::to_string(&c).unwrap().contains(r#""tls":{"cert":"certs/radiobox.crt","key":"/etc/ssl/radiobox.key"}"#));
        let t = c.server.tls.unwrap();
        assert_eq!(t.paths(Path::new("/home/luke/trunk-pro/config.json")), (PathBuf::from("/home/luke/trunk-pro/certs/radiobox.crt"), PathBuf::from("/etc/ssl/radiobox.key")));
        assert_eq!(Tls { cert: "~/c.pem".into(), key: "k.pem".into(), ..Default::default() }.paths(Path::new("config.json")).0, home().join("c.pem"));
        // HSTS: off unless set, and no key then.
        assert!(!t.hsts);
        let c = Config::from_json(r#"{ "server": { "tls": { "cert": "c.pem", "key": "k.pem", "hsts": true } } }"#).unwrap();
        assert!(c.server.tls.as_ref().unwrap().hsts && serde_json::to_string(&c).unwrap().contains(r#""tls":{"cert":"c.pem","key":"k.pem","hsts":true}"#));
        // The URLs' host: the host name when set, else localhost for any or the loopback address.
        let mut s = Server::default();
        assert_eq!((s.url_host("127.0.0.1"), s.url_host("0.0.0.0"), s.url_host("::1"), s.url_host("192.168.1.5"), s.url_host("fd00::5")), ("localhost".into(), "localhost".into(), "localhost".into(), "192.168.1.5".into(), "[fd00::5]".into()));
        assert_eq!((s.url_host("[::]"), s.url_host(" :: "), s.url_host("[fd00::5]")), ("localhost".into(), "localhost".into(), "[fd00::5]".into()));
        assert!(!serde_json::to_string(&s).unwrap().contains("hostname"), "none: no hostname key");
        s.hostname = " Radio.tail1234.ts.net. ".into();
        assert_eq!(s.url_host("0.0.0.0"), "radio.tail1234.ts.net");
        assert_eq!((s.host().as_deref(), s.host_port()), (Some("radio.tail1234.ts.net"), None));
        // With a port: where the dashboard is reached (a proxy in front); the name alone is the host.
        s.hostname = "Radio.example.com.:8443".into();
        assert_eq!((s.host().as_deref(), s.host_port(), s.url_host("0.0.0.0")), (Some("radio.example.com"), Some(8443), "radio.example.com".into()));
        s.hostname = "radio.example.com:0".into();
        assert_eq!((s.host().as_deref(), s.host_port()), (Some("radio.example.com"), None), "no port 0");
    }

    #[test]
    fn loading_an_older_config_writes_its_talkgroup_files_beside_it() {
        let dir = std::env::temp_dir().join(format!("trunk-load-tg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{ "systems": [{ "shortName": "a", "sites": [{ "controlChannelsHz": [1] }], "talkgroupsCsv": "1,a" }] }"#).unwrap();
        let c = Config::load(&path).unwrap();
        assert_eq!(std::fs::read_to_string(talkgroups_path(&dir, "a")).unwrap(), "1,a", "the file is there before the config is saved back without it");
        assert!(!serde_json::to_string(&c).unwrap().contains("talkgroupsCsv"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_source_can_be_named() {
        let named: Source = serde_json::from_str(r#"{"type":"rtlsdr","serial":"","centerHz":851000000,"rateHz":2400000,"name":" Whip "}"#).unwrap();
        assert_eq!(named.title(1), "Source 2 (Whip)");
        assert_eq!(named.label(), "RTL-SDR (first)", "a name isn't its identity");
        assert_eq!(named.radio(), Source { name: String::new(), ..named.clone() });
        assert!(serde_json::to_string(&named).unwrap().contains("\"name\":\" Whip \""));
        let plain: Source = serde_json::from_str(r#"{"type":"rtlsdr","serial":"","centerHz":851000000,"rateHz":2400000}"#).unwrap();
        assert_eq!(plain.title(1), "Source 2");
        assert!(!serde_json::to_string(&plain).unwrap().contains("name"), "an unnamed source is saved as it was");
        let mut c = Config::default();
        c.sources = vec![Source { name: "Whip".into(), kind: SourceKind::Hackrf { serial: String::new(), lna_db: 4, vga_db: 20, amp: false, bias_tee: false }, ..plain }];
        assert!(c.problem().unwrap().starts_with("Source 1 (Whip): "), "{:?}", c.problem());
    }

    #[test]
    fn a_channel_can_be_auto() {
        let c: Config = serde_json::from_str(
            r#"{
                "conventional": [{ "shortName": "frs", "channels": [
                    { "freqHz": 462562500, "mode": "auto", "name": "FRS 1" },
                    { "freqHz": 462587500, "mode": "auto", "name": "FRS 2", "bandwidthKhz": 16 }] }],
                "sources": [{ "type": "file", "path": "a.cu8", "centerHz": 462500000, "rateHz": 2400000, "realtime": false }]
            }"#,
        )
        .unwrap();
        assert_eq!(c.problem(), None);
        let e = c.engine_config(0.0, &Default::default());
        assert!(e.conventional.iter().all(|x| x.mode == trunk_core::trunk::ConvMode::Auto));
        assert_eq!(e.conventional[1].analog.half_bw_hz, 8000.0, "its analog receiver's width, as an FM channel's");
        // Written back as it was read, every mode by its name; one not listed is refused, naming them.
        assert!(serde_json::to_string(&c).unwrap().contains(r#""mode":"auto""#));
        for m in trunk_core::trunk::ConvMode::ALL {
            assert_eq!(serde_json::from_value::<trunk_core::trunk::ConvMode>(serde_json::to_value(m).unwrap()).unwrap(), m);
        }
        assert_eq!(serde_json::from_str::<trunk_core::trunk::ConvMode>(r#""""#).unwrap(), trunk_core::trunk::ConvMode::Fm);
        let bad = serde_json::from_str::<trunk_core::trunk::ConvMode>(r#""tdma""#).unwrap_err().to_string();
        assert!(bad.contains("fm, am, p25, dmr, nxdn48, nxdn96 or auto"), "{bad}");
        // It has no code to hold: a tone on it stops Start, naming the frequency.
        let mut bad = c.clone();
        bad.conventional[0].channels[0].code = "100.0".into();
        assert!(bad.problem().unwrap().contains("auto channels carry no tone or code"), "{:?}", bad.problem());
        // Nor can a frequency be listed twice.
        let mut twice = c.clone();
        let first = twice.conventional[0].channels[0].clone();
        twice.conventional[0].channels.push(first);
        assert!(twice.problem().unwrap().contains("is auto"), "{:?}", twice.problem());
    }

    #[test]
    fn a_system_or_channel_can_be_pinned_to_sources() {
        let mut c: Config = serde_json::from_str(
            r#"{
                "systems": [{ "shortName": "trunked", "receiveOn": [2], "sites": [{ "controlChannelsHz": [154200000] }] }],
                "conventional": [{ "shortName": "conv", "channels": [
                    { "freqHz": 154430000, "mode": "fm", "name": "A", "receiveOn": [2] },
                    { "freqHz": 154325000, "mode": "fm", "name": "B" }] }],
                "sources": [
                    { "id": 1, "type": "file", "path": "a.cu8", "centerHz": 154000000, "rateHz": 2400000, "realtime": false },
                    { "id": 2, "type": "file", "path": "b.cu8", "centerHz": 154000000, "rateHz": 2400000, "realtime": false }]
            }"#,
        )
        .unwrap();
        let e = c.engine_config(0.0, &Default::default());
        assert_eq!(e.systems[0].pins, Pins::only(vec![1]), "a trunked system is pinned as a whole");
        assert_eq!(e.conventional.iter().map(|x| x.pins.clone()).collect::<Vec<_>>(), [Pins::only(vec![1]), Pins::any()], "a conventional channel by itself");
        assert_eq!(c.problem(), None);
        // Each frequency on the source it's received on; the pinned ones on b, the rest on the first.
        let on: Vec<(f64, Option<usize>)> = c.receivers().iter().map(|r| (r.hz, r.source)).collect();
        assert_eq!(on, [(154_200_000.0, Some(1)), (154_430_000.0, Some(1)), (154_325_000.0, Some(0))]);
        // A pin names the radio, not its place: moved, it moves with it.
        c.sources.swap(0, 1);
        assert_eq!(c.engine_config(0.0, &Default::default()).systems[0].pins, Pins::only(vec![0]));
        // A radio no longer there: what's pinned to it is left out, not received anywhere, and the rest
        // still starts (#216), with why, naming the sources there are.
        c.sources.remove(0);
        assert_eq!(c.pins(&[SourceId(2)]), Pins::only(vec![]), "none, not any");
        let why = c.unreceivable();
        assert_eq!(why.items, [("trunked".to_string(), SourceId(2)), ("conv 154.43000 MHz".to_string(), SourceId(2))]);
        // The sources said once, however many are left out.
        assert_eq!(why.to_string(), "trunked (on source 2), conv 154.43000 MHz (on source 2) are set to receive on sources that aren't there — choose their sources again. The sources: \"Source 1\".");
        let one = Unreceivable { items: why.items[..1].to_vec(), ..why.clone() };
        assert_eq!(one.to_string(), "trunked is set to receive on source 2, which isn't a source — choose its sources again. The sources: \"Source 1\".");
        // All of it left out: why, and not "Add a system…", which it has.
        let mut none = c.clone();
        none.conventional[0].channels[1].receive_on = vec![SourceId(2)];
        assert_eq!(none.problem(), Some(none.unreceivable().to_string()));
        let mut run = c.clone();
        assert_eq!(run.set_aside_unreceivable(), why);
        assert!(!run.systems[0].enabled && !run.conventional[0].channels[0].enabled, "left out of the run");
        assert!(run.conventional[0].channels[1].enabled, "the channel on any source still records");
        assert!(run.unreceivable().is_empty() && run.problem().is_none(), "what's left starts: {:?}", run.problem());
        // Unpinned is how a config was always written.
        c.systems[0].receive_on.clear();
        assert!(!serde_json::to_string(&c.systems[0]).unwrap().contains("receiveOn"));
        assert!(!serde_json::to_string(&c.conventional[0].channels[1]).unwrap().contains("receiveOn"));
    }

    /// Auto sources follow pins: a system kept on a radio is placed for by
    /// it, and a radio other systems can't use doesn't count as needed for
    /// what a pinned one is received on.
    #[test]
    fn auto_placement_and_the_start_check_follow_pins() {
        let rtl = |serial: &str| Source { id: SourceId(serial.parse().unwrap()), kind: SourceKind::Rtlsdr { device_index: None, address: String::new(), bias_tee: false, serial: serial.into(), gain_db: 30.0, agc: false, buf_len: 0, buffers: 0 }, center_hz: 0.0, rate_hz: 2_400_000.0, ppm: 0.0, auto_tune: false, guard_hz: DEFAULT_GUARD_HZ, name: String::new() };
        let mut far = system("far", &[771_106_250.0]);
        far.receive_on = vec![SourceId(2)];
        let mut c = Config { sources: vec![rtl("1"), rtl("2")], systems: vec![far, system("near", &[851_012_500.0])], ..Default::default() };
        assert_eq!(c.problem(), None);
        let centers = c.resolved_centers();
        assert!(c.sources[0].reaches(centers[0], 851_012_500.0), "SN 1 may not take far, so it takes near: {centers:?}");
        assert!(c.sources[1].reaches(centers[1], 771_106_250.0), "{centers:?}");
        assert!(c.placement().iter().all(|p| p.listed > 0));
        // Kept on SN 2, tuned where it can't hear far: Start says so, about the sources it's kept on.
        c.sources[1].center_hz = 851_000_000.0;
        let p = c.problem().unwrap();
        assert!(p.contains("No control channel of far falls inside the bandwidth of the sources it receives on"), "{p}");
    }

    /// Each system's series keys, by its id and its sites' ids: the system's own, a site named as
    /// its system under it, a site with a name of its own under `site/`, a conventional system's
    /// channels it records, each once.
    #[test]
    fn series_keys_are_the_recorders_by_id() {
        let c = Config::from_value(serde_json::json!({
            "systems": [{ "id": 1, "shortName": "dc/fd", "sites": [{ "id": 4, "controlChannelsHz": [851e6] }, { "id": 5, "name": "south", "controlChannelsHz": [852e6] }] }],
            "conventional": [{ "id": 2, "shortName": "fire", "channels": [{ "freqHz": 154.1e6, "enabled": true }, { "freqHz": 154.1e6, "enabled": true, "talkgroup": 2 }, { "freqHz": 155e6, "enabled": false }] }],
        }))
        .unwrap();
        let k = serde_json::to_value(c.series_keys()).unwrap();
        assert_eq!(k, serde_json::json!([
            { "id": 1, "key": "sys/dc_fd", "sites": [[4, "sys/dc_fd"], [5, "sys/dc_fd/site/south"]], "channels": [] },
            { "id": 2, "key": "sys/fire", "sites": [], "channels": ["sys/fire/ch/154100000"] },
        ]));
    }
}
