//! The wire protocol: JSON lines.
//!
//! The recorder starts a plugin's executable with no arguments and writes one
//! [`HostMessage`] per line to its stdin; the plugin writes one
//! [`PluginMessage`] per line to its stdout. stderr is the plugin's log.
//! Either side ignores message types and fields it doesn't know, so both can
//! grow within an [`API_VERSION`].
//!
//! `plugin --describe` prints the plugin's [`Manifest`] (one JSON object) and exits.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::topic::Topic;
use crate::unit::UnitEvent;

/// The protocol version. A plugin states the version it was built for in its
/// manifest; the recorder runs plugins whose `api` it supports, and a plugin
/// refuses a recorder older than its own (`hello.api`).
///
/// - 2 (SDK 0.24.0): a plugin is set up as copies, each its own process with its
///   own settings ([`Hello::copy`]); a system no longer overrides a copy's server.
///   A plugin built for it would find no server settings in an older recorder's.
/// - 1: the first.
pub const API_VERSION: u32 = 2;

/// Exit status of a plugin that can't run with its configuration: the recorder
/// shows the error and doesn't restart it until recording next starts.
/// (Any other exit is a crash, and the plugin is restarted with backoff.)
pub const EXIT_CONFIG: i32 = 78;

/// Audio formats a plugin can ask for ([`Manifest::audio_formats`]). A plugin
/// that asks for none gets the WAV.
pub mod format {
    /// AAC in an MP4 container (OpenMHz, Broadcastify Calls).
    pub const M4A: &str = "m4a";
    /// The WAV file as well as the M4A: with an .m4a made, the WAV is
    /// otherwise written only when it's kept.
    pub const WAV: &str = "wav";
    /// Not audio: the vocoder frames a digital call's WAV was made from, as a
    /// file of their own ([`CallFiles::frames`](super::CallFiles::frames)).
    pub const FRAMES: &str = "frames";
}

/// Who a plugin is and what it wants — printed by `plugin --describe`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Manifest {
    /// Unique, lowercase, `a-z0-9-` (the registry key and the install folder).
    pub id: String,
    /// Shown in the interface.
    pub name: String,
    /// Semver of the plugin.
    pub version: String,
    pub description: String,
    /// The protocol version the plugin speaks ([`API_VERSION`]).
    pub api: u32,
    /// Topics ([`Topic`]) to receive. Nothing else is sent — or even built. In JSON their names (`call.concluded`, `tap.voice.air`, …).
    pub subscribe: Vec<Topic>,
    /// Extra audio formats ([`format`](mod@format)) for `call.concluded`, its vocoder
    /// frames among them. The recorder makes each once a call for every plugin that asks,
    /// when it can.
    pub audio_formats: Vec<String>,
    /// JSON Schema of the plugin's settings (an object), for the settings form.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<Value>,
    /// JSON Schema of the settings the plugin takes for each system (an
    /// object); the form repeats it under each system.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_config: Option<Value>,
    /// Those of its settings ([`Manifest::config`], top-level keys) a system
    /// may set again for itself (another server for it, say), which it reads
    /// from [`SystemInfo::settings`]. None (the default): every system has the
    /// plugin's settings, and a system's card in Setup offers none of them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub system_overrides: Vec<String>,
    /// Those of its settings for each system ([`Manifest::system_config`],
    /// top-level keys) a site of a system may set again for itself (an
    /// uploader's account for that site, say): in [`SiteInfo::config`]. None
    /// (the default): a system's sites have its settings.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub site_overrides: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub homepage: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub repository: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub license: String,
    /// A page of its own in the interface, in the navigation, for settings
    /// too many for its card (rules, destinations, …). None: its card in
    /// Setup is enough.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
    /// Buttons it adds elsewhere in the interface, each adding an item to
    /// its settings from what it's on ([`Contribution`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub contribute: Vec<Contribution>,
    /// It takes new settings while it runs ([`HostMessage::Settings`]):
    /// changing its own settings doesn't restart it, or anything else.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub live_settings: bool,
}

/// A plugin's own page ([`Manifest::page`]).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Page {
    /// Its name in the navigation ("Notifications"); empty: the plugin's name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
}

/// A button a plugin adds where the interface shows something it can act on
/// ([`Manifest::contribute`]). Pressed, it adds `item` to the plugin's
/// settings array `append`, with `{placeholders}` in its strings filled in
/// from what it was pressed on, and opens the plugin's page (or card) there.
///
/// On `signal` (each of a system's signals, in Setup): `{system}`
/// (its short name), `{signal}` (`system:ID`), `{id}` and `{name}` (its
/// name, else its id). A string that is just one placeholder inside an array
/// (`["{signal}"]`) becomes that value.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Contribution {
    /// Where the button goes: `signal`.
    pub on: String,
    /// What it says ("Notify").
    pub label: String,
    /// A tooltip.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hint: String,
    /// The settings array (a top-level key of the plugin's settings) it adds to.
    pub append: String,
    /// The item it adds.
    pub item: Value,
}

impl Manifest {
    pub fn subscribes(&self, topic: &Topic) -> bool {
        self.subscribe.contains(topic)
    }
    pub fn wants_format(&self, format: &str) -> bool {
        self.audio_formats.iter().any(|f| f == format)
    }
}

// ─── Recorder → plugin ────────────────────────────────────────────────────

// What is told can grow: a newer recorder may name a kind, a reason or a mode this build has no
// name for, and a plugin built before it must still be told the rest. So a name not known here
// reads as its type's `Other` (`#[serde(other)]`: `SystemKind`, `UnitWhat`, `FrameKind`,
// `TapData`, `PageFormat`; `Topic::Other`, `ProductData::Other` and `HostMessage::Unknown` are
// the same rule), an optional one as none ([`known`]), a level as `info` ([`Level::told`]); and a
// message that still can't be read is passed over ([`crate::serve`]).

/// Reads an optional name, one this build doesn't know (a newer recorder's, or an older
/// spelling in a stored record) as none, so the rest of what carries it is still read. For
/// `#[serde(deserialize_with)]`, with `default`.
pub fn known<'de, D: Deserializer<'de>, T: serde::de::DeserializeOwned>(d: D) -> Result<Option<T>, D::Error> {
    use serde::de::IntoDeserializer;
    let name = Option::<String>::deserialize(d)?;
    Ok(name.and_then(|n| T::deserialize(IntoDeserializer::<serde::de::value::Error>::into_deserializer(n)).ok()))
}

// (Messages are read, handled and dropped one at a time: their size doesn't matter.)
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum HostMessage {
    /// Always first, once.
    #[serde(rename = "hello")]
    Hello(Hello),
    #[serde(rename = "call.start")]
    CallStart(CallInfo),
    #[serde(rename = "call.update")]
    CallUpdate(CallInfo),
    #[serde(rename = "call.end")]
    CallEnd(CallInfo),
    #[serde(rename = "call.concluded")]
    CallConcluded(ConcludedCall),
    #[serde(rename = "unit")]
    Unit(UnitEvent),
    #[serde(rename = "audio")]
    Audio(AudioChunk),
    #[serde(rename = "voice")]
    Voice(VoiceChunk),
    /// A piece of a signal tap's stream (topic `tap.<id>`: its `tap` says which).
    #[serde(rename = "tap")]
    Tap(crate::TapChunk),
    /// What a plugin made of a call, now kept (topic `product.<kind>`, or `product`).
    #[serde(rename = "product")]
    Product(crate::Product),
    #[serde(rename = "status")]
    Status(Status),
    #[serde(rename = "totals")]
    Totals(Totals),
    #[serde(rename = "tone_pattern")]
    TonePattern(TonePatternEvent),
    #[serde(rename = "log")]
    Log(LogLine),
    /// Someone pressed one of the plugin's buttons (`x-actions` in its
    /// settings schema): answer with [`PluginMessage::ActionResult`]. Only
    /// a plugin that has actions is sent one.
    #[serde(rename = "action")]
    Action(Action),
    /// Its settings changed: the hello it would start with now. Only a
    /// plugin with [`Manifest::live_settings`] is sent one; others restart.
    #[serde(rename = "settings")]
    Settings(Hello),
    /// The answer to a [`PluginMessage::SettingsSave`] (the same `request`): saved, or why not.
    #[serde(rename = "settings.saved")]
    SettingsSaved {
        request: u64,
        ok: bool,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        message: String,
    },
    /// The answer to a [`PluginMessage::CallsQuery`] (the same `request`).
    #[serde(rename = "calls")]
    Calls {
        request: u64,
        #[serde(flatten)]
        page: CallsPage,
    },
    /// The recorder is stopping: finish what's queued, then exit. stdin closes
    /// after this, and the process is killed if it hasn't exited within
    /// [`Shutdown::grace_s`].
    #[serde(rename = "shutdown")]
    Shutdown(Shutdown),
    /// A message type from a newer recorder.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Hello {
    /// The recorder's protocol version.
    pub api: u32,
    pub host: HostInfo,
    /// The plugin's settings, as the user entered them (see [`Manifest::config`]);
    /// each system's, with its overrides, are in [`SystemInfo::settings`].
    pub config: Value,
    /// Every system calls can come from, including conventional channels;
    /// not those the plugin is turned off for (nothing about them is sent).
    pub systems: Vec<SystemInfo>,
    /// Where calls are stored: always a full path, as are the paths of each call's files.
    pub capture_dir: PathBuf,
    /// A folder of the plugin's own that survives restarts and upgrades (queues, state).
    pub data_dir: PathBuf,
    /// The audio formats `call.concluded` will carry this run: always "wav",
    /// plus those the plugin asked for that the recorder can encode.
    pub audio_formats: Vec<String>,
    /// The radios it receives with (Setup's Sources), in Setup's order, as recording started
    /// (no `key` yet: a radio's is known once it opens).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<SourceScope>,
    /// Which copy of the plugin this is ([`CopyInfo`]).
    pub copy: CopyInfo,
}

/// Which copy of a plugin a process is. A plugin can be set up more than once (to upload to two
/// servers, say): each copy is a process of its own, with settings of its own and systems of its
/// own, told which it is here. Most plugins needn't care; one whose copies meet outside the
/// recorder (an MQTT client id, a file they'd share) tells them apart by `label`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct CopyInfo {
    /// Its number: 1 for the first. It's the copy's for good: never another copy's, even once
    /// that copy is removed.
    pub number: u32,
    /// Its name, as the user gave it (empty: one copy, not named).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// What the recorder calls it in its log, its plugin list and its delay rules: the plugin's id
    /// for copy 1, `id#N` for copy N (empty: a recorder older than copies, so the first).
    pub label: String,
}

impl Default for CopyInfo {
    fn default() -> Self {
        CopyInfo { number: 1, name: String::new(), label: String::new() }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HostInfo {
    pub name: String,
    pub version: String,
    /// What this recorder is called: the name its user gave it (Setup's **Recorder name**), else
    /// its computer's. For telling a service which recorder this is ("Shack"). Empty from a
    /// recorder older than 0.8.5, and from `trunk-pro plugin run`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub recorder: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SystemInfo {
    /// The number events carry for it (`system`) while the recorder runs:
    /// from 0, the trunked systems then the conventional ones (each a
    /// system of its own here). It changes between runs, as systems are
    /// added, removed or turned off: for this run only.
    pub index: u16,
    /// Its id: the same across runs and renames, never another system's.
    /// Know a system by it (events carry it as `system_id`).
    pub id: u32,
    /// The system's short name: unique among the recorder's systems, its
    /// folder, and what users know it by (it changes when it's renamed).
    /// Every event carries it.
    pub short_name: String,
    /// Which kind of system it is (`p25`, `smartnet`, `dmr`, `nxdn`, `edacs`, `ltr`, `tetra` or `conventional`).
    pub kind: SystemKind,
    /// What people call it ("County Public Safety"); empty when the user gave no name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Its FCC licenses by frequency (Hz, as a string): who is licensed on
    /// each of its channels, from the user, the air (Motorola's base station
    /// ID) or a license lookup. Optional, so often empty.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub fcc: std::collections::BTreeMap<String, FccLicense>,
    /// The call sign that names it, of those: its control channel's, else
    /// the one on the most frequencies ("WPXT459"); empty when none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub fcc_call_sign: String,
    /// Who holds that license, as the FCC has it ("DISTRICT OF COLUMBIA"); empty when not known.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub fcc_name: String,
    /// Its sites (trunked systems; none for conventional), by the name calls
    /// and unit events carry as `site`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sites: Vec<SiteInfo>,
    /// The plugin's settings for this system (see [`Manifest::system_config`]);
    /// null when the user left them empty.
    pub config: Value,
    /// The plugin's own settings ([`Hello::config`]) as they are for this
    /// system: a system can set again those [`Manifest::system_overrides`]
    /// names (another server, say).
    /// Null: as in `Hello::config`.
    #[serde(skip_serializing_if = "Value::is_null")]
    pub settings: Value,
}

/// A kind of system: its protocol, or `conventional` (channels with no control channel). In JSON
/// its lowercase name; one a newer recorder has and this build doesn't is `Other`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SystemKind {
    #[default]
    P25,
    Smartnet,
    Dmr,
    Nxdn,
    Edacs,
    Ltr,
    Tetra,
    Conventional,
    /// A kind a newer recorder has.
    #[serde(other)]
    Other,
}

impl SystemKind {
    /// Every kind this build knows.
    pub const ALL: [SystemKind; 8] = [SystemKind::P25, SystemKind::Smartnet, SystemKind::Dmr, SystemKind::Nxdn, SystemKind::Edacs, SystemKind::Ltr, SystemKind::Tetra, SystemKind::Conventional];

    /// Its JSON spelling (`p25`, `smartnet`, `dmr`, `nxdn`, `edacs`, `ltr`, `tetra`, `conventional`; `other`).
    pub fn name(self) -> &'static str {
        match self {
            SystemKind::P25 => "p25",
            SystemKind::Smartnet => "smartnet",
            SystemKind::Dmr => "dmr",
            SystemKind::Nxdn => "nxdn",
            SystemKind::Edacs => "edacs",
            SystemKind::Ltr => "ltr",
            SystemKind::Tetra => "tetra",
            SystemKind::Conventional => "conventional",
            SystemKind::Other => "other",
        }
    }
}

/// One copy of a call ([`CallRecord::copies`]): a site's recording of it (a conventional
/// channel's, its only one), how well it came in, and what became of it. A call heard on several
/// sites of a system has a copy from each; the best is kept, and any other with audio none kept
/// had.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CallCopy {
    /// Its site's id ([`SiteInfo::id`]); 0: a conventional channel's.
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub site_id: u32,
    /// Its site's name; empty: a conventional channel's.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub site: String,
    /// The radio it was recorded on, by its id ([`SourceScope::id`]: the same across runs and
    /// moves in Setup's list); 0: not known (a source with no id, a call saved before SDK 0.23.0).
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub source_id: u32,
    /// What became of it, and for the best copy why it was the best (none: a fate this version
    /// doesn't name).
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "known")]
    pub fate: Option<crate::CopyFate>,
    /// Kept, then not saved, and why (shorter than the minimum, say): its call is told by another copy.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "known")]
    pub not_saved: Option<crate::NotSaved>,
    /// Its site is the one preferred for the call (the talkgroup's Preferred Site, else the system's).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub preferred: bool,
    /// Milliseconds of audio, as saved (transmissions too short left out).
    pub audio_ms: i64,
    /// Of those, decoded cleanly: copies are ranked by it.
    pub clean_ms: i64,
    /// Voice frames, those too damaged to play, and bit errors corrected (0: analog).
    pub frames: u64,
    pub bad_frames: u64,
    pub error_count: u64,
    /// Frames that were sent and never arrived (a fade), so are in neither the audio nor `frames`
    /// ([`VoiceFrame::lost`]). None: not known (analog; a recorder that didn't tell).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lost_frames: Option<u64>,
    /// Levels while it was heard, dB (null: not measured).
    #[serde(serialize_with = "tenth_or_null")]
    pub signal: Option<f64>,
    #[serde(serialize_with = "tenth_or_null")]
    pub snr: Option<f64>,
}

pub(crate) fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

/// One site of a [`SystemInfo`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SiteInfo {
    /// Its id: the same across runs and renames, never another site's (any
    /// system's). Events carry it as `site_id`.
    pub id: u32,
    /// What calls and unit events carry as `site` (it changes when it's renamed).
    pub name: String,
    /// The plugin's settings for this site ([`SystemInfo::config`] with
    /// those the site sets again: [`Manifest::site_overrides`]). Null: as
    /// the system's.
    #[serde(skip_serializing_if = "Value::is_null")]
    pub config: Value,
}

/// Who is licensed on one of a system's frequencies ([`SystemInfo::fcc`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FccLicense {
    pub call_sign: String,
    /// As the FCC has it; empty when not looked up.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
}

/// A call as it starts or ends.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CallInfo {
    /// Unique while the recorder runs (Trunk Recorder's call_num).
    pub id: u32,
    /// [`SystemInfo::index`]: for this run only.
    pub system: u16,
    /// [`SystemInfo::id`]: the system's identity.
    pub system_id: u32,
    pub short_name: String,
    /// The site it is on (its name; a system of one site's is its short
    /// name; empty for a conventional system's call). A call heard on
    /// several sites is told once, by the site that had it first.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub site: String,
    /// That site's [`SiteInfo::id`] (0: none).
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub site_id: u32,
    pub talkgroup: u32,
    /// Conventional P25 / DMR / NXDN: the talkgroup the air named (this
    /// recorder's addition, like `site`). `talkgroup` is what the call is
    /// filed under, which a channel row may set to another number; none
    /// for analog, trunked calls, or a call whose air named none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub talkgroup_ota: Option<u32>,
    /// As [`CallRecord::unit_to_unit`].
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unit_to_unit: bool,
    /// The talkgroup's alpha tag, when known.
    pub talkgroup_tag: String,
    pub freq_hz: u64,
    /// The TDMA slot (0 / 1) of a call on a two-slot channel: P25 Phase 2 or DMR.
    pub tdma_slot: Option<u8>,
    pub analog: bool,
    pub encrypted: bool,
    /// P25: the cipher an encrypted call's voice named, once heard: the
    /// algorithm ID (0x84 AES-256, 0xAA ADP, …) and key ID.
    pub algid: Option<u8>,
    pub key_id: Option<u16>,
    /// Some of its encrypted voice was decrypted (the system had the key).
    pub decrypted: bool,
    pub emergency: bool,
    /// Full duplex, packet mode and priority (P25's service options: 1
    /// lowest, 4 the default, 7 highest; 0 not given), as the grant said.
    pub duplex: bool,
    pub packet: bool,
    pub priority: u8,
    /// Recorded (false: only followed, or not recorded — see `reason`).
    pub recording: bool,
    /// Why it isn't recorded.
    #[serde(deserialize_with = "known")]
    pub reason: Option<crate::NotRecorded>,
    /// Unix seconds.
    pub start_time: f64,
    /// Radios heard on the call so far.
    pub units: Vec<u32>,
    /// The same radios, in order, with what each one's transmission said of
    /// itself.
    pub sources: Vec<CallSource>,
    /// Talkgroups patched with this one so far, its own included, ascending;
    /// empty when it isn't patched.
    pub patched_talkgroups: Vec<u32>,
    /// The talkgroups patched with this one (`patched_talkgroups` without its
    /// own, which `talkgroup_tag` names), each with its name. (Since SDK 0.15.1.)
    pub patched: Vec<TalkgroupName>,
}

/// A talkgroup and its name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TalkgroupName {
    pub talkgroup: u32,
    /// Its alpha tag, from the system's talkgroups. Empty: none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub alpha_tag: String,
}

/// A radio heard on a call, and what its transmission said of itself: P25's
/// service options (from the grant, link control and Phase 2's voice
/// channel user messages), or the flags other protocols have.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CallSource {
    pub unit: u32,
    /// Its name, as the call JSON's `srcList` `tag` will have it (the
    /// system's units file, or its talker alias). Empty: none known yet.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tag: String,
    /// Unix seconds it was first heard on the call.
    pub time: f64,
    pub emergency: bool,
    pub encrypted: bool,
    /// Full duplex (half otherwise).
    pub duplex: bool,
    /// Packet mode (circuit otherwise).
    pub packet: bool,
    /// 1 lowest, 4 the default, 7 highest; 0 not given.
    pub priority: u8,
}

/// A recorded call whose files are on disk.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ConcludedCall {
    /// The call's key: its files' path relative to the capture folder, without
    /// an extension (`<shortName>/<Y>/<M>/<D>/<tg>-<start>_<freq>`).
    pub path: String,
    /// [`SystemInfo::index`]: for this run only; the system's identity is `call.system_id`.
    pub system: u16,
    /// Its call JSON, in Trunk Recorder's format (the `.json` file's contents).
    pub call: CallRecord,
    pub files: CallFiles,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CallFiles {
    pub json: PathBuf,
    /// 16-bit mono WAV, 8 kHz. There whenever `m4a` isn't; with an .m4a it
    /// may not be (the recorder writes the WAV only when it's kept, or a
    /// plugin asks for [`format::WAV`]).
    pub wav: PathBuf,
    /// When the plugin asked for M4A and the recorder could encode it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub m4a: Option<PathBuf>,
    /// The vocoder frames the WAV was made from, a [`CallFrame`] a line, when a plugin asked
    /// for them ([`format::FRAMES`]) and the call has them (an analog one has none).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frames: Option<PathBuf>,
}

/// A call's JSON, in Trunk Recorder's format: the `.json` file beside its
/// audio. The recorder makes one of these for every call and writes it as
/// it serialises (field order, flags as 0/1, levels to a tenth of a dB);
/// read back, it accepts Trunk Recorder's own files too (flags as 0/1 or
/// booleans). Fields neither writes are kept in `extra`. Its default is the
/// recorder's for what wasn't heard (`-1`, `"off"`, `"digital"`).
///
/// Serialise it as JSON with serde_json ([`CallRecord::to_json`]): its
/// numbers are written through serde_json's raw values, which other serde
/// formats don't take.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CallRecord {
    pub call_num: u64,
    /// The same on every copy of one transmission (a system's sites, each
    /// recording it): `<system>-<talkgroup>-<radio>-<start ms>`, the radio
    /// the first heard talking on the best copy, with half a second of its
    /// audio (not one that only keyed up; 0: none known), the start the
    /// first copy's. With conversation mode on, a call's first transmission
    /// names it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub transmission_id: String,
    /// Why it ended: `terminator` (its voice channel's, conversation mode
    /// off: P25, DMR, NXDN), `squelch` (analog, conversation mode off: its
    /// squelch shut for the transmission gap), `nextTransmission` (the next
    /// one's audio on its channel), `timeout` (nothing heard of it for the
    /// call timeout), `tooLong` (it carries on in the next call),
    /// `reassigned` (its channel given to another talkgroup, or a
    /// conventional channel's to another row), `moved` (the site moved it
    /// to a channel it couldn't follow), `released` (the control channel
    /// said it's over: TETRA), `stopped`, `decoderFailed` (its decoding
    /// panicked and was made afresh). None: not said.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "known")]
    pub end_reason: Option<crate::CallEnd>,
    /// Hz.
    pub freq: u64,
    /// How far off its channel the voice carrier came in, Hz (the mean over the call).
    pub freq_error: i64,
    /// Levels while it was heard, dB (null: not measured).
    #[serde(serialize_with = "tenth_or_null")]
    pub signal: Option<f64>,
    #[serde(serialize_with = "tenth_or_null")]
    pub noise: Option<f64>,
    #[serde(serialize_with = "tenth_or_null")]
    pub snr: Option<f64>,
    /// Voice frames decoded without errors, % (null: no digital voice).
    #[serde(serialize_with = "tenth_or_null")]
    pub clean_voice_pct: Option<f64>,
    pub source_num: i64,
    pub recorder_num: i64,
    pub tdma_slot: i64,
    #[serde(deserialize_with = "flag", serialize_with = "flag_out")]
    pub phase2_tdma: bool,
    /// Unix seconds.
    pub start_time: i64,
    pub stop_time: i64,
    /// Unix ms.
    pub start_time_ms: i64,
    pub stop_time_ms: i64,
    #[serde(deserialize_with = "flag", serialize_with = "flag_out")]
    pub emergency: bool,
    pub priority: i64,
    /// Packet mode.
    #[serde(deserialize_with = "flag", serialize_with = "flag_out")]
    pub mode: bool,
    #[serde(deserialize_with = "flag", serialize_with = "flag_out")]
    pub duplex: bool,
    #[serde(deserialize_with = "flag", serialize_with = "flag_out")]
    pub encrypted: bool,
    /// The cipher its encryption sync named (-1: none heard).
    pub algid: i64,
    pub key_id: i64,
    /// Its encrypted voice was decrypted, at least in part (this recorder's addition).
    #[serde(deserialize_with = "flag", serialize_with = "flag_out")]
    pub decrypted: bool,
    /// Its times may be off: when it ended, the recorder's clock was measured
    /// a quarter second or more off, or the operating system said it wasn't
    /// synchronized (this recorder's addition; absent when the clock was fine).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub clock_off: bool,
    /// Seconds of audio, to the nearest second as Trunk Recorder writes it
    /// (a 0.4 s call says 0): [`CallRecord::audio_ms`] is exact.
    #[serde(serialize_with = "plain")]
    pub call_length: f64,
    /// Milliseconds of audio (0 in a record from before it).
    pub call_length_ms: i64,
    pub talkgroup: u32,
    /// Conventional P25 / DMR / NXDN: the talkgroup the air named (this
    /// recorder's addition, like `site`). `talkgroup` is what the call is
    /// filed under, which a channel row may set to another number; none
    /// for analog, trunked calls, or a call whose air named none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub talkgroup_ota: Option<u32>,
    /// `talkgroup` is a radio, not a group: a private call to it, or its telephone call (this
    /// recorder's addition; absent when false). False for a conventional one that its channel row
    /// files under a talkgroup.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unit_to_unit: bool,
    pub talkgroup_tag: String,
    pub talkgroup_description: String,
    pub talkgroup_group_tag: String,
    pub talkgroup_group: String,
    /// P25: the NAC its voice carried on a conventional channel, its site's
    /// on a trunked system, in hex as radios and channel files write it
    /// (`"293"`; empty: none; this recorder's addition).
    pub nac: String,
    /// DMR: its colour code (-1: none).
    pub color_code: i64,
    /// NXDN: its RAN (-1: none).
    pub ran: i64,
    /// An analog call's tone (Trunk Recorder's): "ctcss", "dcs", "search" (identified, not matched) or "off".
    pub tone_mode: String,
    pub tone_detected: String,
    #[serde(serialize_with = "thousandth")]
    pub tone_confidence: f64,
    /// "digital" | "digital tdma" | "analog"
    pub audio_type: String,
    /// The kind of system it came on, as [`SystemInfo::kind`] has it: "p25" |
    /// "smartnet" | "dmr" | "nxdn" | "edacs" | "ltr" | "tetra" | "conventional" (this recorder's addition).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub system_type: String,
    /// What its voice was: "p25" | "p25_phase2" | "dmr" | "nxdn48" | "nxdn96"
    /// | "provoice" | "tetra" | "fm" | "am" — a conventional channel's `mode`, or a trunked grant's
    /// (this recorder's addition).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub voice_mode: String,
    /// What made its audio of its vocoder frames, as its system is set: `standard`, `radio`, `enhanced` or
    /// `mbelib` (this recorder's addition). Up to recorder 0.8.6: `fixed` for `standard`, and AMBE+2 always
    /// `enhanced`. Empty for TETRA and analog.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub vocoder: String,
    pub short_name: String,
    /// Its system's id ([`SystemInfo::id`]; this recorder's addition): the
    /// same across renames and runs, unlike `short_name` and `system`. 0: not known.
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub system_id: u32,
    /// The site its copy was kept from (this recorder's addition; a system
    /// of one site: its short name; none for a conventional system's).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub site: String,
    /// That site's id ([`SiteInfo::id`]; this recorder's addition). 0: none.
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub site_id: u32,
    /// Every copy of it, the best first (this recorder's addition): each site of its system
    /// that recorded it (a conventional channel's call: its one), how well each came in, and what
    /// became of it. Each copy kept says them all.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub copies: Vec<CallCopy>,
    /// Every talkgroup patched with this one during the call, its own
    /// included; absent (empty) when it wasn't patched with another.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub patched_talkgroups: Vec<u32>,
    #[serde(rename = "freqList")]
    pub freq_list: Vec<FreqEntry>,
    /// Voice frame errors over the call, in stretches of its audio.
    #[serde(rename = "errorList")]
    pub error_list: Vec<ErrorInterval>,
    /// Voice frames that were sent and never arrived (a fade), so are in neither its audio nor its
    /// `errorList`'s `frames`: the sum of its intervals' (this recorder's). None: not known (analog;
    /// a recorder that didn't tell).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lost_frames: Option<u64>,
    #[serde(rename = "srcList")]
    pub src_list: Vec<SrcEntry>,
    /// In-band tones sent in its voice (DTMF, KNOX, call progress, single
    /// tones), in order. This recorder's: Trunk Recorder has none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tones: Vec<ToneEntry>,
    /// What its tones make up: pages, alerts, digit strings, in order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tone_patterns: Vec<TonePattern>,
    /// The system's signals it carried (their ids), in the order first heard.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub signals: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for CallRecord {
    fn default() -> Self {
        CallRecord {
            call_num: 0,
            transmission_id: String::new(),
            end_reason: None,
            freq: 0,
            freq_error: 0,
            signal: None,
            noise: None,
            snr: None,
            clean_voice_pct: None,
            source_num: 0,
            recorder_num: 0,
            tdma_slot: 0,
            phase2_tdma: false,
            start_time: 0,
            stop_time: 0,
            start_time_ms: 0,
            stop_time_ms: 0,
            emergency: false,
            priority: 0,
            mode: false,
            duplex: false,
            encrypted: false,
            algid: -1,
            key_id: -1,
            decrypted: false,
            clock_off: false,
            call_length: 0.0,
            call_length_ms: 0,
            talkgroup: 0,
            talkgroup_ota: None,
            unit_to_unit: false,
            talkgroup_tag: String::new(),
            talkgroup_description: String::new(),
            talkgroup_group_tag: String::new(),
            talkgroup_group: String::new(),
            nac: String::new(),
            color_code: -1,
            ran: -1,
            tone_mode: "off".into(),
            tone_detected: String::new(),
            tone_confidence: 0.0,
            audio_type: "digital".into(),
            system_type: String::new(),
            voice_mode: String::new(),
            vocoder: String::new(),
            short_name: String::new(),
            site: String::new(),
            system_id: 0,
            site_id: 0,
            copies: Vec::new(),
            patched_talkgroups: Vec::new(),
            freq_list: Vec::new(),
            error_list: Vec::new(),
            lost_frames: None,
            src_list: Vec::new(),
            tones: Vec::new(),
            tone_patterns: Vec::new(),
            signals: Vec::new(),
            extra: Map::new(),
        }
    }
}

impl CallRecord {
    /// Its audio, ms: `call_length_ms`, else (a record without it) `call_length`.
    pub fn audio_ms(&self) -> i64 {
        Some(self.call_length_ms).filter(|&l| l > 0).unwrap_or((self.call_length * 1000.0).round() as i64)
    }
    /// It has audio: not a call kept with none (the recorder's "Keep calls with
    /// no audio", or an encrypted one), which has nothing to play or upload.
    pub fn has_audio(&self) -> bool {
        self.audio_ms() > 0
    }
    /// Voice frames with bit errors, over the call.
    pub fn error_count(&self) -> u64 {
        self.freq_list.iter().map(|f| f.error_count).sum()
    }
    pub fn spike_count(&self) -> u64 {
        self.freq_list.iter().map(|f| f.spike_count).sum()
    }
    /// As the `.json` file has it.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FreqEntry {
    pub freq: u64,
    /// Unix seconds.
    pub time: i64,
    /// Seconds into the audio.
    #[serde(serialize_with = "plain")]
    pub pos: f64,
    /// Seconds.
    #[serde(serialize_with = "plain")]
    pub len: f64,
    pub error_count: u64,
    pub spike_count: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A stretch of the call's audio, and its voice frames' errors.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ErrorInterval {
    /// Seconds into the audio.
    #[serde(serialize_with = "plain")]
    pub pos: f64,
    /// Seconds.
    #[serde(serialize_with = "plain")]
    pub len: f64,
    pub frames: u64,
    /// Bit errors corrected.
    pub error_count: u64,
    /// Frames too damaged to use.
    pub bad_frames: u64,
    pub max_frame_errors: u64,
    /// Frames that never arrived, just before one of its own. None: not known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lost_frames: Option<u64>,
}

/// A radio heard on the call.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SrcEntry {
    /// Radio ID.
    pub src: i64,
    /// Unix seconds.
    pub time: i64,
    /// Seconds into the audio.
    #[serde(serialize_with = "plain")]
    pub pos: f64,
    /// What its transmission said of itself (this recorder's: Trunk
    /// Recorder writes only `emergency` here).
    #[serde(deserialize_with = "flag", serialize_with = "flag_out")]
    pub emergency: bool,
    #[serde(deserialize_with = "flag", serialize_with = "flag_out")]
    pub encrypted: bool,
    #[serde(deserialize_with = "flag", serialize_with = "flag_out")]
    pub duplex: bool,
    /// Packet mode.
    #[serde(deserialize_with = "flag", serialize_with = "flag_out")]
    pub mode: bool,
    /// 1 lowest, 4 the default, 7 highest; 0 not given.
    pub priority: i64,
    pub signal_system: String,
    /// The radio's name from the unit tags file.
    pub tag: String,
    /// Its talker alias, heard over the air.
    pub tag_ota: String,
    /// Where it said it was (GPS, decimal degrees), when it did.
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "millionth")]
    pub lat: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "millionth")]
    pub lon: Option<f64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// An in-band tone sent in the call's voice.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToneEntry {
    /// `dtmf`, `knox`, `call_progress` or `tone` (a single tone).
    #[serde(rename = "type")]
    pub kind: String,
    /// The digit (`0`–`9`, `A`–`D`, `*`, `#`); call progress, its two
    /// frequencies (`350+440`); a single tone, its frequency in Hz.
    pub value: String,
    /// Seconds into the audio.
    #[serde(serialize_with = "plain")]
    pub pos: f64,
    /// Seconds.
    #[serde(serialize_with = "plain")]
    pub len: f64,
    /// The radio talking when it was sent (0: not known).
    pub src: i64,
    /// `frame`: named by the vocoder's tone frames (half-rate digital
    /// voice: P25 Phase 2, DMR, NXDN); `audio`: found in the audio (P25
    /// Phase 1, analog, half-rate voice sent without tone frames).
    pub origin: String,
    /// Tone frames: the level they named, dBm0.
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "tenth_or_null")]
    pub level: Option<f64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// What a call's tones make up ([`TonePattern::pattern`], a system's signal's `pattern`). In JSON
/// its snake_case name; one a newer recorder has and this build doesn't is `Other`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatternKind {
    /// A page: tone A, then B.
    TwoTone,
    /// One tone, a second or more.
    Long,
    /// A warble: two tones in turn.
    HiLow,
    /// One tone, on and off.
    Pulsed,
    /// DTMF or KNOX keys.
    Digits,
    /// A CW ID.
    Morse,
    /// A run of short tones: selective calling, a chirp.
    Sequence,
    /// One short tone.
    Beep,
    /// A kind a newer recorder has.
    #[default]
    #[serde(other)]
    Other,
}

impl PatternKind {
    /// Every kind this build knows.
    pub const ALL: [PatternKind; 8] = [PatternKind::TwoTone, PatternKind::Long, PatternKind::HiLow, PatternKind::Pulsed, PatternKind::Digits, PatternKind::Morse, PatternKind::Sequence, PatternKind::Beep];

    /// Its JSON spelling (`two_tone`, `long`, `hi_low`, `pulsed`, `digits`, `morse`, `sequence`, `beep`; `other`).
    pub fn name(self) -> &'static str {
        match self {
            PatternKind::TwoTone => "two_tone",
            PatternKind::Long => "long",
            PatternKind::HiLow => "hi_low",
            PatternKind::Pulsed => "pulsed",
            PatternKind::Digits => "digits",
            PatternKind::Morse => "morse",
            PatternKind::Sequence => "sequence",
            PatternKind::Beep => "beep",
            PatternKind::Other => "other",
        }
    }
}

/// A signal the call's tones make up.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TonePattern {
    pub pattern: PatternKind,
    /// Its tones, Hz: two-tone A then B; hi-low its two, lower first; a
    /// sequence each in turn; otherwise its one.
    pub tones: Vec<f64>,
    /// Seconds: two-tone A and B; hi-low each tone's; pulsed on then off;
    /// Morse its dot; a sequence each in turn; otherwise its one.
    pub lengths: Vec<f64>,
    /// Digits: the string, and `knox` when they're KNOX tones (DTMF
    /// otherwise); Morse: the text.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub digits: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub knox: bool,
    /// Hi-low: its tones; pulsed: its pulses.
    #[serde(skip_serializing_if = "is_zero")]
    pub cycles: u32,
    /// A two-tone page's format, by its timing (`Quick Call II`, …).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub format: String,
    /// Seconds into the audio.
    #[serde(serialize_with = "plain")]
    pub pos: f64,
    /// Seconds.
    #[serde(serialize_with = "plain")]
    pub len: f64,
    /// The radio talking when it began (0: not known).
    pub src: i64,
    /// `frame` or `audio`, as its tones' ([`ToneEntry::origin`]).
    pub origin: String,
    /// For a person: "two-tone 849.63 → 1292.85 Hz, 1 + 3.04 s (Quick Call II)".
    pub text: String,
    /// The system's signals it is (their ids).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub signals: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

// How the call JSON writes its numbers (as Trunk Recorder's files have
// them): a flag as 0/1, a level to a tenth, a confidence to a thousandth, a
// position to a millionth, seconds as Rust prints them ("4", not "4.0").

fn number<S: serde::Serializer>(text: String, s: S) -> Result<S::Ok, S::Error> {
    use serde::ser::Error;
    serde_json::value::RawValue::from_string(text).map_err(S::Error::custom)?.serialize(s)
}

fn finite<S: serde::Serializer>(v: f64, text: impl FnOnce(f64) -> String, s: S) -> Result<S::Ok, S::Error> {
    if v.is_finite() { number(text(v), s) } else { s.serialize_none() }
}

fn flag_out<S: serde::Serializer>(v: &bool, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_u8(*v as u8)
}

fn plain<S: serde::Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
    finite(*v, |v| format!("{v}"), s)
}

fn thousandth<S: serde::Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
    finite(*v, |v| format!("{v:.3}"), s)
}

fn tenth_or_null<S: serde::Serializer>(v: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
    match v {
        Some(v) => finite(*v, |v| format!("{v:.1}"), s),
        None => s.serialize_none(),
    }
}

fn millionth<S: serde::Serializer>(v: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
    match v {
        Some(v) => finite(*v, |v| format!("{v:.6}"), s),
        None => s.serialize_none(),
    }
}

/// Trunk Recorder writes flags as 0/1 and as booleans; take either.
fn flag<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Bool(b) => b,
        Value::Number(n) => n.as_f64().is_some_and(|v| v != 0.0),
        Value::String(s) => s == "true" || s == "1",
        _ => false,
    })
}

/// A call's tones made a pattern — a page, an alert tone, a warble, a DTMF
/// or KNOX string, a Morse ID — told as soon as nothing can add to it (a
/// second after its last tone), whether or not it's one of the system's
/// signals. The call's JSON (`tone_patterns`) has the same pattern once it's
/// saved (its `pos` there in the saved audio, here in the call's so far).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TonePatternEvent {
    pub short_name: String,
    /// [`SystemInfo::id`].
    pub system_id: u32,
    /// The site that heard it (its name), and its [`SiteInfo::id`].
    #[serde(skip_serializing_if = "String::is_empty")]
    pub site: String,
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub site_id: u32,
    /// The call it's on (its `call_num`).
    pub call_num: u64,
    pub talkgroup: u32,
    pub alpha_tag: String,
    /// The radio talking (`src`)'s name, as a call's would be. Empty: none known.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub src_tag: String,
    /// Heard in voice decrypted with the system's keys: only plugins allowed
    /// decrypted calls get it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub decrypted: bool,
    /// Unix seconds.
    pub time: f64,
    #[serde(flatten)]
    pub pattern: TonePattern,
}

/// A slice of a recording call's audio: 16-bit mono PCM, little-endian, base64.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioChunk {
    pub call_id: u32,
    /// [`SystemInfo::index`]: for this run only.
    pub system: u16,
    /// [`SystemInfo::id`]: the system's identity.
    pub system_id: u32,
    pub short_name: String,
    pub talkgroup: u32,
    /// Of a call decrypted with our keys (only plugins with `shareDecrypted` are given it).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub decrypted: bool,
    pub sample_rate: u32,
    pub pcm: String,
}

impl AudioChunk {
    pub fn new(call_id: u32, system: u16, talkgroup: u32, sample_rate: u32, samples: &[i16]) -> Self {
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        AudioChunk { call_id, system, talkgroup, sample_rate, pcm: base64::encode(&bytes), ..Default::default() }
    }
    /// The samples.
    pub fn samples(&self) -> Vec<i16> {
        let b = base64::decode(&self.pcm);
        b.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect()
    }
}

/// A recording digital call's live voice ([`Topic::Voice`]): the vocoder
/// frames one `audio` chunk's PCM was made from, FEC-corrected, in order,
/// with who was talking.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VoiceChunk {
    pub call_id: u32,
    /// [`SystemInfo::index`]: for this run only.
    pub system: u16,
    /// [`SystemInfo::id`]: the system's identity.
    pub system_id: u32,
    pub short_name: String,
    pub talkgroup: u32,
    /// Who is talking (0: not known yet), and their name, as a call's `sources` give it.
    pub unit: u32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub unit_name: String,
    /// Of a call decrypted with our keys (only plugins with `shareDecrypted` are given it).
    pub decrypted: bool,
    pub frames: Vec<VoiceFrame>,
}

/// A vocoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    /// IMBE full rate (P25 Phase 1, EDACS ProVoice).
    Imbe,
    /// AMBE+2 half rate (P25 Phase 2, DMR, NXDN).
    Ambe,
    /// ACELP full rate (TETRA).
    Acelp,
}

impl Codec {
    pub const ALL: [Codec; 3] = [Codec::Imbe, Codec::Ambe, Codec::Acelp];

    /// As its serde name, series keys and node health reports have it: `imbe`, `ambe`, `acelp`.
    pub fn key(self) -> &'static str {
        match self {
            Codec::Imbe => "imbe",
            Codec::Ambe => "ambe",
            Codec::Acelp => "acelp",
        }
    }

    /// Information bits in one of its frames.
    pub fn bits(self) -> usize {
        match self {
            Codec::Imbe => 88,
            Codec::Ambe => 49,
            Codec::Acelp => 137,
        }
    }

    /// Samples of 8 kHz audio one of its frames is: 20 ms, ACELP 30 ms.
    pub fn samples(self) -> usize {
        match self {
            Codec::Imbe | Codec::Ambe => 160,
            Codec::Acelp => 240,
        }
    }
}

/// What the vocoder made of a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FrameKind {
    Voice,
    Repeat,
    Muted,
    /// An AMBE erasure frame, a reserved tone ID, or a tone frame on the
    /// `mbelib` profile: silence.
    Erasure,
    /// An AMBE+2 tone frame, played as its tone (ID 255: silence).
    Tone,
    /// Something a newer recorder's vocoder makes of one: not voice.
    #[serde(other)]
    Other,
}

/// One vocoder frame (20 ms; ACELP 30 ms) as the recorder decoded it: the `voice` topic's,
/// and a line of the `voice.frames` signal tap's sidecar. In JSON its `bits` are hex, MSB
/// first, the last byte zero-padded ([`bits_hex`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "FrameJson")]
pub struct VoiceFrame {
    pub codec: Codec,
    /// Information bits (0 / 1), after FEC: [`Codec::bits`] of them.
    #[serde(serialize_with = "serialize_bits")]
    pub bits: Vec<u8>,
    /// IMBE: bit errors corrected in u0 (the Golay word carrying pitch). AMBE: 0.
    pub e0: u32,
    /// Bit errors the FEC corrected in the whole frame.
    pub errs: u32,
    /// Known lost (a cut LDU); `errs` is then meaningless.
    pub erased: bool,
    pub kind: FrameKind,
    /// AMBE+2: the tone the vocoder played for it, (ID, level): a tone
    /// frame's, or the one a damaged frame repeated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tone: Option<(u8, u8)>,
    /// Frames sent just before this one, in its transmission, that never arrived and aren't in the
    /// audio (0: none are known to be missing). None: not known (a recorder that didn't tell).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lost: Option<u32>,
    /// The frame as it came off the air. In a call's frames file; the `voice` topic leaves it out.
    /// None: not kept (TETRA's, and one whose voice never came).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub air: Option<AirBits>,
}

/// A vocoder frame's bits as they were received: before error correction, and still encrypted if they were
/// sent so. Its codewords one after another, deinterleaved, each its highest bit first, with the
/// vocoder's whitening still on:
///
/// - P25 Phase 1: four of 23 (Golay), three of 15 (Hamming), 7 uncoded: 144.
/// - AMBE+2: 24 and 23 (Golay), 11 and 14 uncoded: 72.
/// - ProVoice: 19, 24, 23, 23 (Golay), 15, 15 (Hamming), 23 uncoded: 142.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "AirJson", into = "AirJson")]
pub struct AirBits {
    /// 0 / 1.
    pub bits: Vec<u8>,
    /// How sure the receiver was of each bit, 0–15: 8 is the frame's mean ([`Self::level`]), 0 nothing heard,
    /// 15 nearly twice the mean or more.
    pub conf: Vec<u8>,
    /// The mean of its bits' reliabilities, in the receiver's own units: only frames of one call compare.
    pub level: f32,
    /// Bit errors corrected in each coded word, in order (4: more than its code corrects). They add up to
    /// the frame's `errs`.
    pub errs: Vec<u8>,
}

impl AirBits {
    /// `bits` (0 / 1), with each one's reliability (≥ 0) and the errors corrected in each word.
    pub fn new(bits: Vec<u8>, rel: &[f32], errs: Vec<u8>) -> AirBits {
        let level = rel.iter().sum::<f32>() / rel.len().max(1) as f32;
        let scale = if level > 0.0 { 8.0 / level } else { 0.0 };
        AirBits { bits, conf: rel.iter().map(|r| (r * scale).round().clamp(0.0, 15.0) as u8).collect(), level, errs }
    }
}

/// [`AirBits`] as JSON has it: its bits as hex ([`bits_hex`]), a hex digit of confidence for each.
#[derive(Serialize, Deserialize)]
struct AirJson {
    bits: String,
    #[serde(default)]
    conf: String,
    #[serde(default)]
    level: f32,
    #[serde(default)]
    errs: Vec<u8>,
}

impl From<AirBits> for AirJson {
    fn from(a: AirBits) -> AirJson {
        let conf = a.conf.iter().map(|&c| char::from_digit(c.min(15) as u32, 16).unwrap()).collect();
        // (Four figures are plenty, and an f32's own would be nine.)
        AirJson { bits: bits_hex(&a.bits), conf, level: (a.level * 1e4).round() / 1e4, errs: a.errs }
    }
}

impl From<AirJson> for AirBits {
    fn from(a: AirJson) -> AirBits {
        let conf: Vec<u8> = a.conf.chars().filter_map(|c| c.to_digit(16)).map(|d| d as u8).collect();
        // (The confidences say how many bits there are: the hex is padded to a whole byte.)
        let mut bits = hex_bits(&a.bits, a.bits.len() * 4).unwrap_or_default();
        bits.truncate(if conf.is_empty() { bits.len() } else { conf.len() });
        AirBits { bits, conf, level: a.level, errs: a.errs }
    }
}

impl VoiceFrame {
    /// Repeated, muted or otherwise not synthesized as sent (a tone frame,
    /// played as its tone, is as sent).
    pub fn bad(&self) -> bool {
        self.erased || !matches!(self.kind, FrameKind::Voice | FrameKind::Tone)
    }

    /// Frames as JSON lines: one a line, in order (frame k
    /// covers the call's audio from k × 20 ms; ACELP k × 30 ms).
    pub fn to_jsonl(frames: &[VoiceFrame]) -> String {
        to_jsonl(frames)
    }

    /// [`Self::to_jsonl`] back; Err names the line (from 1) that isn't a frame.
    pub fn from_jsonl(text: &str) -> Result<Vec<VoiceFrame>, String> {
        from_jsonl(text)
    }
}

/// A line of a call's frames file ([`CallFiles::frames`]): a [`VoiceFrame`], where it is in the
/// call's audio and who was talking. The file has one for every frame of the saved audio, in
/// order and with no gaps: what was left out of the WAV is left out of it too.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CallFrame {
    /// Where its audio starts in the call's WAV, ms. It lasts [`Codec::samples`] at 8 kHz.
    pub pos_ms: u64,
    /// Who was talking, as the call's `srcList` places its radios in the audio (0: not known).
    pub unit: u32,
    #[serde(flatten)]
    pub frame: VoiceFrame,
}

impl CallFrame {
    /// A frames file's contents.
    pub fn to_jsonl(frames: &[CallFrame]) -> String {
        to_jsonl(frames)
    }

    /// [`Self::to_jsonl`] back; Err names the line (from 1) that isn't a frame.
    pub fn from_jsonl(text: &str) -> Result<Vec<CallFrame>, String> {
        from_jsonl(text)
    }
}

fn to_jsonl<T: Serialize>(frames: &[T]) -> String {
    frames.iter().map(|f| serde_json::to_string(f).unwrap_or_default() + "\n").collect()
}

fn from_jsonl<T: serde::de::DeserializeOwned>(text: &str) -> Result<Vec<T>, String> {
    text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()).map(|(n, l)| serde_json::from_str(l).map_err(|e| format!("line {}: not a frame ({e})", n + 1))).collect()
}

fn serialize_bits<S: serde::Serializer>(bits: &[u8], s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&bits_hex(bits))
}

/// A [`VoiceFrame`] as JSON has it: its bits as hex, which its codec says how many of to keep.
#[derive(Deserialize)]
struct FrameJson {
    codec: Codec,
    bits: String,
    #[serde(default)]
    e0: u32,
    #[serde(default)]
    errs: u32,
    #[serde(default)]
    erased: bool,
    kind: FrameKind,
    #[serde(default)]
    tone: Option<(u8, u8)>,
    #[serde(default)]
    lost: Option<u32>,
    #[serde(default)]
    air: Option<AirBits>,
}

impl TryFrom<FrameJson> for VoiceFrame {
    type Error = String;
    fn try_from(f: FrameJson) -> Result<Self, String> {
        let bits = hex_bits(&f.bits, f.codec.bits()).ok_or_else(|| format!("bits {:?} aren't {} bits of hex", f.bits, f.codec.bits()))?;
        Ok(VoiceFrame { codec: f.codec, bits, e0: f.e0, errs: f.errs, erased: f.erased, kind: f.kind, tone: f.tone, lost: f.lost, air: f.air })
    }
}

/// Bits (0 / 1), MSB first, as hex (the last byte zero-padded).
pub fn bits_hex(bits: &[u8]) -> String {
    use std::fmt::Write;
    bits.chunks(8).fold(String::with_capacity(bits.len().div_ceil(4)), |mut s, c| {
        let _ = write!(s, "{:02x}", c.iter().enumerate().fold(0u8, |a, (i, &v)| a | ((v & 1) << (7 - i))));
        s
    })
}

/// [`bits_hex`] back to `n` bits; None when it isn't that many bits of hex.
pub fn hex_bits(hex: &str, n: usize) -> Option<Vec<u8>> {
    if hex.len() != n.div_ceil(8) * 2 {
        return None;
    }
    let mut bits = Vec::with_capacity(n);
    for k in 0..hex.len() / 2 {
        let b = u8::from_str_radix(hex.get(2 * k..2 * k + 2)?, 16).ok()?;
        bits.extend((0..8).map(|i| (b >> (7 - i)) & 1));
    }
    bits.truncate(n);
    Some(bits)
}

/// A line TRP logged ([`Topic::Log`]), at the level its log is set to.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct LogLine {
    /// Unix seconds.
    pub time: f64,
    /// `trace`, `debug`, `info`, `warning`, `error` or `fatal`.
    #[serde(deserialize_with = "Level::told")]
    pub level: Level,
    /// The system it's about, as the log names it (its short name, "dcfd", or with a site of its
    /// own, "dcfd/south"), when it's one's: to show. Know it by `system_id` and `site_id`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub system: String,
    /// That system's [`SystemInfo::id`], and the site's [`SiteInfo::id`] (0: none).
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub system_id: u32,
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub site_id: u32,
    /// The talkgroup of the call it's about.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub talkgroup: Option<u32>,
    /// What it says, as the console has it after the time and level (`[clmrn-I]\t12C\tTG: …`).
    pub text: String,
    /// The whole line, as the console prints it (without colour):
    /// `[2026-11-04 14:02:11.123456] (info)   …`.
    pub line: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    /// Unix seconds.
    pub time: f64,
    pub systems: Vec<SystemStatus>,
    /// What's wrong now, as the recorder judges it: the list its dashboard shows and `GET
    /// /api/v1/problems` answers (its sources', sites' and systems' while it records, the
    /// computer's, the call store's and the plugins'), less those of systems and sites the plugin
    /// is off for. Empty: nothing.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<crate::Problem>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SystemStatus {
    /// Which site (one entry per site).
    #[serde(flatten)]
    pub scope: SiteScope,
    /// Control channel messages decoded a second it was on the air (over the last 10 s or more,
    /// once on the air 5 s of them: a quiet Capacity Plus or LTR site isn't read as decoding
    /// nothing), as the recorder last judged it; 0 until it has.
    pub decode_rate: f64,
    pub active_calls: u32,
    pub recording: u32,
}

/// What a site says it is, as far as its control channel has stated it (a field not stated
/// left out): P25 its NAC, WACN, System ID, RFSS and site; SmartNet its System ID and site
/// (when OBT sends it); DMR its colour code, Tier III also its network and site (its System
/// Identity Code's, as sent); NXDN its RAN, Type-C also its system (`sys_id`) and site; TETRA
/// its network (`mcc` and its MNC as `network`), colour code and location area (`site`). The
/// recorder's config writes a site lock the same way (`expect`), and a neighbour's address.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SiteIdentity {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nac: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wacn: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sys_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rfss: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_code: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcc: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ran: Option<u8>,
}

/// One trunked site: which it is, and what its control channel says it is ([`SystemStatus`],
/// [`Totals::sites`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SiteScope {
    /// Its system's [`SystemInfo::index`], `id` and `short_name`.
    pub index: u16,
    pub system_id: u32,
    pub short_name: String,
    /// This site's name (a system of one site: its short name), and its [`SiteInfo::id`].
    pub site_name: String,
    pub site_id: u32,
    /// Its series' key (`sys/<short name>`, or `sys/<short name>/site/<site>`): [`Totals::series`]
    /// has its control channel under `<key>/cc/…`, its copies of calls under `<key>/calls/…`
    /// and `<key>/voice/…`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// Its system's [`SystemInfo::kind`] (a trunked one: not `conventional`).
    pub protocol: SystemKind,
    /// The control channel being decoded (none: searching).
    pub control_channel_hz: Option<u64>,
    /// The radio it's heard on ([`SourceScope::index`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<usize>,
    /// The radios its calls' voice has been heard on since recording started ([`SourceScope::index`],
    /// in order; a saved call's [`CallCopy::source_id`] names one by its id): a site whose voice
    /// channels are beyond its control channel's radio is heard on these too. Empty from a
    /// recorder older than SDK 0.22.0, or before its first call.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub voice_sources: Vec<usize>,
    /// Its control channel's symbol rate, baud, when it counts the air its blocks account for (`cc/airSym`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol_rate: Option<u32>,
    /// What its control channel has said it is (none of it until it has).
    pub identity: SiteIdentity,
}

/// Every series the recorder measures, as running totals since recording started
/// ([`Topic::Totals`]), and what their keys are of. A plugin takes the difference between two to
/// have a window of its own choosing ([`Totals::since`]); [`crate::health`] makes node health
/// reports of them. The series are the dashboard's (`docs/developer/plugins/events.md#series`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Totals {
    /// Unix seconds.
    pub time: f64,
    /// When recording started (Unix s): the totals count from here. A later `since` than the
    /// last message's means recording restarted, and the totals with it.
    pub since: f64,
    /// By key (`sys/dcfd/cc/good`, `src/800/dropped`…).
    pub series: BTreeMap<String, Total>,
    /// Each trunked site.
    pub sites: Vec<SiteScope>,
    /// Each conventional frequency.
    pub channels: Vec<ChannelScope>,
    /// Each radio.
    pub sources: Vec<SourceScope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clock: Option<ClockState>,
}

impl Totals {
    /// Series `key`'s total (none: never reported).
    pub fn get(&self, key: &str) -> Option<&Total> {
        self.series.get(key)
    }

    /// What `self` counted since `base` (none, or from before a restart of recording: since
    /// recording started): every series' difference, as [`Total::since`].
    pub fn since(&self, base: Option<&Totals>) -> Totals {
        let base = base.filter(|b| b.since == self.since && b.time <= self.time);
        let series = self.series.iter().map(|(k, t)| (k.clone(), t.since(base.and_then(|b| b.series.get(k))))).collect();
        Totals { series, ..self.clone() }
    }
}

/// One series' running total ([`Totals`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Total {
    /// A counter: what it counted. A gauge: its value times the seconds it held it, summed.
    pub sum: f64,
    /// Seconds: a gauge's, measured; a counter's, in which it counted any.
    pub s: f64,
    /// Its value in the latest tick: a gauge's as it is, a counter's a second (none: not reported then).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub now: Option<f64>,
}

impl Total {
    /// What it added since `base` (none: everything).
    pub fn since(&self, base: Option<&Total>) -> Total {
        let b = base.copied().unwrap_or_default();
        Total { sum: self.sum - b.sum, s: self.s - b.s, now: self.now }
    }

    /// A gauge's mean over its seconds (none: under a second of them).
    pub fn mean(&self) -> Option<f64> {
        (self.s >= 1.0).then(|| self.sum / self.s)
    }

    /// A counter's count.
    pub fn count(&self) -> u64 {
        self.sum.max(0.0).round() as u64
    }
}

/// One conventional frequency ([`Totals::channels`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChannelScope {
    /// Its series' key (`sys/<short name>/ch/<Hz>`): `<key>/{open,signal,closed,noise,snr}`, its
    /// transmissions under `<key>/calls/…`, their frames under `<key>/voice/…`.
    pub key: String,
    /// [`SystemInfo::index`], `id` and `short_name`.
    pub index: u16,
    pub system_id: u32,
    pub short_name: String,
    pub freq_hz: u64,
    /// `fm`, `am`, `p25`, `dmr`, `nxdn48`, `nxdn96`.
    pub mode: String,
    /// Its rows' names, each once.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<String>,
    /// The code its rows record by, when they share one (`CTCSS 151.4`, `DCS 023N`, `NAC 293`, `CC 1`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access: Option<String>,
    /// The radio it's heard on ([`SourceScope::index`]).
    pub source: usize,
}

/// One radio: one of Setup's Sources ([`Hello::sources`], [`Totals::sources`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SourceScope {
    /// Its series' key (`src/…`, as `status.sources[].key`): `<key>/{samples,dropped,clipPct,ppm,tune,lateMs}` (`lateMs`: over the network).
    /// Empty in `hello`: a radio's key is known once it opens.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// Its id: the same across edits (a serial, an address, a move in the list) and runs, never
    /// another source's. What names a source by id (a problem about it, `{"of": "source", "id": 3}`)
    /// goes by it.
    pub id: u32,
    /// Its place in Setup's list, from 0, this run: what `status`'s and `totals`' `source` go by.
    pub index: usize,
    /// As Setup and the recorder's messages name it: "Source 2", or "Source 2 (roof)" with a name.
    pub title: String,
    /// Which radio it is, as Setup shows it: "RTL-SDR SN 00000001", "file x.cu8".
    pub name: String,
    /// `airspy`, `hackrf`, `rtlsdr`, …
    pub driver: String,
    /// AutoTune corrects it (`<key>/tune`: the correction on top of the configured ppm).
    pub auto_tune: bool,
}

/// How right the recorder's clock is ([`Totals::clock`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClockState {
    /// How it's kept: `ntp`, `gps`, `ptp`, `none` (not synchronized), `unknown` (synchronized,
    /// by a time service the recorder can't name); none: the operating system doesn't say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync: Option<String>,
    /// The recorder's clock less the time a P25 system broadcasts (SYNC_BCST, when the system
    /// marks it valid), ms: the latest heard on any site.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_offset_ms: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Shutdown {
    /// Seconds the plugin has to exit.
    pub grace_s: f64,
}

/// A button of the plugin's was pressed ([`HostMessage::Action`]).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Action {
    /// Echo it in the [`PluginMessage::ActionResult`].
    pub request: u64,
    /// The action's `id`, as its `x-actions` entry names it.
    pub action: String,
    /// The settings object the button is on, as edited (saved or not): an
    /// item of an array (a destination, to test it), or the whole settings.
    pub value: Value,
}

/// Recorded calls a plugin asks the recorder for ([`PluginMessage::CallsQuery`]),
/// newest first: each field given narrows them. Answered with
/// [`HostMessage::Calls`] for the same `request`. The recorder answers from
/// its call store (the calls it indexes, `storage.retentionDays` of them),
/// the latest calls included; without one, from the recent calls alone.
/// Plugins ask this way rather than open the store's file: its tables are
/// the recorder's own, free to change.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CallsQuery {
    /// A system's short name (its sites' old names count as it). Talkgroup
    /// and radio numbers are a system's own: without one, each system's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub talkgroup: Option<u32>,
    /// Calls this radio talked on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<i64>,
    /// Calls that started at or after this, Unix ms.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<i64>,
    /// Calls that started before this, Unix ms.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<i64>,
    /// The page after the one this came from: its [`CallsPage::next`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// Calls on a page, 1 to 500 (100).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// The call filed at this path alone ([`StoredCall::path`], [`ConcludedCall::path`], an
    /// [`Alert::path`]): how one call is fetched by what the store keys it by.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// A page of recorded calls, newest first: the answer to a [`CallsQuery`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CallsPage {
    /// Newest first: by start, then path.
    pub entries: Vec<StoredCall>,
    /// More remain: ask again with this as the query's `cursor`. Opaque:
    /// where the last call on this page sits in the order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    /// Why the answer is only the recent calls (the call store is off).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A recorded call: where its files are, its record, and which files are kept.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredCall {
    /// Its files' path under the capture folder, without an extension.
    pub path: String,
    pub record: CallRecord,
    /// Its audio file is kept.
    pub audio: bool,
    /// Its `.json` file is kept.
    pub json: bool,
    /// What plugins made of it (a transcript, decoded pages), as they came.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub products: Vec<crate::Product>,
}

// ─── Plugin → recorder ────────────────────────────────────────────────────

/// Something a plugin tells the people watching the recorder, as it happens: an emergency, a
/// talkgroup heard for the first time, a page a rule matched. The recorder puts it on its event
/// feed (the dashboard's Lately and Events, every connection's `monitorEvent` of kind `alert`,
/// View's too) and keeps it with the recent events for a client that connects later. Not for
/// the plugin's own health ([`PluginMessage::Status`], [`PluginMessage::Notice`]) nor for every
/// call. What it's about, when it's about a call: its system (by id), talkgroup, radio, and the
/// call by its `transmissionId` (concluded) or `callId` (still running), and `path` where it's
/// filed. Its fields are camelCase on the wire, as the feed's events are (it is one of them,
/// with the plugin's id and the system's short name beside it).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Alert {
    /// The headline: "Emergency", a rule's own title.
    pub title: String,
    /// For a person to read: "TG 1541 Prisons PICC".
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// What in the plugin raised it (a rule's name).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub rule: String,
    /// The system it's about, by its id ([`SystemInfo::id`], every host message's `system_id`);
    /// 0: none. One the recorder doesn't have is read as none (the alert is still shown).
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub system_id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub talkgroup: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<u32>,
    /// The concluded call it's about ([`CallRecord::transmission_id`]).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub transmission_id: String,
    /// The running call it's about ([`CallInfo`]'s `id`, a [`crate::TapChunk::call_id`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call_id: Option<u32>,
    /// Where the call is filed ([`ConcludedCall::path`]): what a client plays.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum PluginMessage {
    /// The plugin read its hello and is running.
    #[serde(rename = "ready")]
    Ready,
    #[serde(rename = "log")]
    Log {
        #[serde(deserialize_with = "Level::told")]
        level: Level,
        message: String,
    },
    /// The plugin's health, shown next to it in the interface.
    #[serde(rename = "status")]
    Status {
        state: State,
        #[serde(default)]
        message: String,
    },
    /// Something that stays true until the plugin says otherwise (a setting to fix, say), shown
    /// beside its status: a later `status` doesn't replace it. One per `key`: a notice with the
    /// same key replaces it, and one with no `state` takes it away. The plugin's health is the
    /// worst of its status and its notices. They go when the plugin stops or restarts.
    #[serde(rename = "notice")]
    Notice {
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<State>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        message: String,
    },
    /// Something for the people watching the recorder to know now ([`Alert`]).
    #[serde(rename = "alert")]
    Alert(Alert),
    /// What became of a concluded call (`path`: [`ConcludedCall::path`]).
    #[serde(rename = "call.result")]
    CallResult {
        path: String,
        outcome: Outcome,
        /// Why it was skipped, declined or failed, in a few words, the same each time it's so ("talkgroup
        /// filter", not "talkgroup 101 filtered out"): the plugin's card counts calls by it. The
        /// call's own details (its talkgroup, a file, a server's error text) go in a log line.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        message: String,
        /// Where the call can be found now (a link to it on the service).
        #[serde(default, skip_serializing_if = "String::is_empty")]
        url: String,
        /// How long the work on it took, ms (an upload: its last try, so
        /// retries count as waiting). The recorder's delivery timing splits
        /// a call's age into waiting and uploading by it; without it, it
        /// shows the age alone. [`crate::CallQueue`] says it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        took_ms: Option<u64>,
    },
    /// Something the plugin made of a call (a transcript, a decoded page): the recorder keeps
    /// it with the call and sends it on ([`crate::Product`]). Of a concluded call, by its
    /// `transmission_id`; of one still running, by its `call_id`.
    #[serde(rename = "call.product")]
    CallProduct(crate::Product),
    /// How the plugin's work is going, for the dashboard: queue, results,
    /// timing and the services it talks to. Send it when it changes, at most
    /// every few seconds ([`crate::CallQueue`] does it for you).
    #[serde(rename = "metrics")]
    Metrics(Metrics),
    /// Recorded calls, asked of the recorder: answered with [`HostMessage::Calls`].
    #[serde(rename = "calls.query")]
    CallsQuery {
        /// Set by [`crate::Host::calls`]: the answer carries it back.
        request: u64,
        #[serde(flatten)]
        query: CallsQuery,
    },
    /// Save some of its own settings, as if typed in on its settings form: each key of
    /// `settings` replaces that setting (null removes it), the rest stay. TRP writes
    /// them to the config, shows them on the form at once, and sends them back as `settings`;
    /// then answers with [`HostMessage::SettingsSaved`]. Refused when it would restart the
    /// plugin: it has to take settings as it runs ([`Manifest::live_settings`]), with no system
    /// that has settings of its own for it, and keep every setting it needs set. With several
    /// copies, they are the settings of the copy that saves them. For what the plugin learns that the user would otherwise type (names
    /// for IDs, say: mark those fields `readOnly`) or changes made through it elsewhere. Not
    /// for state: that goes in its data folder.
    #[serde(rename = "settings.save")]
    SettingsSave { request: u64, settings: Map<String, Value> },
    /// How an [`Action`] went: shown by the button that was pressed.
    #[serde(rename = "action.result")]
    ActionResult {
        request: u64,
        ok: bool,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        message: String,
    },
    #[serde(other)]
    Unknown,
}

/// A plugin's figures ([`PluginMessage::Metrics`]). Every field is optional:
/// send what you know. Totals are since the plugin started.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Metrics {
    /// Calls waiting to be worked on (ready, or waiting to retry).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued: Option<u64>,
    /// Of those, waiting to retry after a failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retrying: Option<u64>,
    /// Being worked on now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_flight: Option<u64>,
    /// Tries that failed and will be retried, in total.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retries: Option<u64>,
    /// Bytes sent, in total.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes_sent: Option<u64>,
    /// How long one piece of work takes (an upload), ms, smoothed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<f64>,
    /// Unix seconds of the last success and the last failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_ok: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<f64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub last_error_text: String,
    /// The services it talks to.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub endpoints: Vec<Endpoint>,
    /// Anything else worth showing, by name (shown as it is).
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub extra: std::collections::BTreeMap<String, serde_json::Value>,
}

/// A service a plugin talks to, and how it's answering.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Endpoint {
    /// What it is ("Broadcastify Calls", a host name).
    pub name: String,
    pub state: EndpointState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_ok: Option<f64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub last_error: String,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum EndpointState {
    #[default]
    Unknown,
    /// Answering.
    Up,
    /// Answering, with failures (retries).
    Degraded,
    /// Not answering.
    Down,
}

/// How serious a line of a log is: the recorder's own log levels, a plugin's `log` messages' and
/// a `log` topic line's. Least serious first. In JSON `trace`, `debug`, `info`, `warning`, `error`
/// or `fatal` (a plugin may say `warn`).
#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Trace,
    Debug,
    #[default]
    Info,
    Warning,
    Error,
    Fatal,
}

impl Level {
    /// Every level, least serious first.
    pub const ALL: [Level; 6] = [Level::Trace, Level::Debug, Level::Info, Level::Warning, Level::Error, Level::Fatal];

    /// Its JSON spelling.
    pub fn name(self) -> &'static str {
        match self {
            Level::Trace => "trace",
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warning => "warning",
            Level::Error => "error",
            Level::Fatal => "fatal",
        }
    }

    /// The level `s` names (any case; `warn` is `warning`).
    pub fn parse(s: &str) -> Option<Level> {
        let s = s.trim().to_ascii_lowercase();
        Level::ALL.into_iter().find(|l| l.name() == s).or((s == "warn").then_some(Level::Warning))
    }
}

impl Level {
    /// Reads a level told in a message: one this build has no name for is `info`, so the line
    /// is still read. (A setting is read strictly, by [`Level`]'s own `Deserialize`.)
    pub fn told<'de, D: Deserializer<'de>>(d: D) -> Result<Level, D::Error> {
        Ok(Level::parse(&String::deserialize(d)?).unwrap_or_default())
    }
}

/// (Read as a person writes it: any case, `warn`, and nothing is the default, as the config's
/// log level has always been.)
impl<'de> Deserialize<'de> for Level {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Level, D::Error> {
        let text = String::deserialize(d)?;
        if text.trim().is_empty() {
            return Ok(Level::default());
        }
        Level::parse(&text).ok_or_else(|| serde::de::Error::unknown_variant(&text, &["trace", "debug", "info", "warning", "error", "fatal"]))
    }
}

/// How a plugin is doing, worst last. A plugin says `Ok`, `Warning` or `Error`; the recorder says
/// `Off` and `Starting` of one that isn't up.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Not running: disabled, or the recorder isn't recording.
    Off,
    /// Started, not yet answering.
    Starting,
    /// Working.
    Ok,
    /// Working, but something needs attention (a service down, calls queued).
    Warning,
    /// Not working (bad settings, nothing it can do).
    Error,
}

impl State {
    /// Every state, worst last.
    pub const ALL: [State; 5] = [State::Off, State::Starting, State::Ok, State::Warning, State::Error];

    /// Its JSON spelling (`off`, `starting`, `ok`, `warning`, `error`).
    pub fn key(self) -> &'static str {
        match self {
            State::Off => "off",
            State::Starting => "starting",
            State::Ok => "ok",
            State::Warning => "warning",
            State::Error => "error",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// Done (uploaded, sent, stored).
    Ok,
    /// Deliberately not handled: not for this plugin (a system it isn't set up for, a filtered
    /// talkgroup).
    Skipped,
    /// The service answered and turned it away, as it means to (it has the call already, from
    /// another recorder hearing the system, or doesn't take that kind). Not a failure, and the
    /// service is up.
    Declined,
    /// Gave up on it.
    Failed,
}

/// Standard base64 (for [`AudioChunk::pcm`]).
pub mod base64 {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub fn encode(b: &[u8]) -> String {
        let mut o = String::with_capacity(b.len().div_ceil(3) * 4);
        for c in b.chunks(3) {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            for i in 0..4 {
                if i <= c.len() {
                    o.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
                } else {
                    o.push('=');
                }
            }
        }
        o
    }

    /// Invalid characters are skipped.
    pub fn decode(s: &str) -> Vec<u8> {
        let mut o = Vec::with_capacity(s.len() / 4 * 3);
        let (mut acc, mut bits) = (0u32, 0);
        for ch in s.bytes() {
            let v = match ch {
                b'A'..=b'Z' => ch - b'A',
                b'a'..=b'z' => ch - b'a' + 26,
                b'0'..=b'9' => ch - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => continue,
            };
            acc = acc << 6 | v as u32;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                o.push((acc >> bits) as u8);
            }
        }
        o
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recorders_name_is_sent_when_there_is_one() {
        let host = HostInfo { name: "trunk-pro".into(), version: "0.8.5".into(), recorder: "Shack".into() };
        assert_eq!(serde_json::to_value(&host).unwrap(), serde_json::json!({ "name": "trunk-pro", "version": "0.8.5", "recorder": "Shack" }));
        let old: HostInfo = serde_json::from_str(r#"{"name":"trunk-pro","version":"0.8.4"}"#).unwrap();
        assert_eq!(old.recorder, "", "an older recorder says none");
        assert!(!serde_json::to_string(&old).unwrap().contains("recorder"));
    }

    /// A tone pattern's kind is one named set, spelled as the call JSON always had it; a kind a newer
    /// recorder has reads as `Other`, and the event with it still reads.
    #[test]
    fn a_tone_patterns_kind_is_a_named_set() {
        for k in PatternKind::ALL {
            assert_eq!((serde_json::to_value(k).unwrap(), serde_json::from_value::<PatternKind>(serde_json::json!(k.name())).unwrap()), (k.name().into(), k));
        }
        let t: TonePatternEvent = serde_json::from_value(serde_json::json!({ "short_name": "x", "pattern": "chirp", "tones": [1000.0] })).unwrap();
        assert_eq!((t.pattern.pattern, t.pattern.tones), (PatternKind::Other, vec![1000.0]));
    }

    /// A system's kind and a log line's level are one type each, spelled as they always were; a
    /// level is read as a person writes it, and a settings file's must be one there is.
    #[test]
    fn kinds_and_levels_are_named_sets() {
        for k in SystemKind::ALL {
            assert_eq!((serde_json::to_value(k).unwrap(), serde_json::from_value::<SystemKind>(serde_json::json!(k.name())).unwrap()), (k.name().into(), k));
        }
        assert!(!SystemKind::ALL.contains(&SystemKind::Other), "the ones there are");
        let line: LogLine = serde_json::from_value(serde_json::json!({ "level": "warning", "text": "x" })).unwrap();
        assert_eq!(line.level, Level::Warning);
        assert_eq!(serde_json::to_value(&line).unwrap()["level"], "warning");
        for (text, level) in [("WARN", Level::Warning), (" Error ", Level::Error), ("", Level::Info), ("trace", Level::Trace)] {
            assert_eq!(serde_json::from_value::<Level>(serde_json::json!(text)).unwrap(), level, "{text:?}");
        }
        assert!(serde_json::from_value::<Level>(serde_json::json!("loud")).is_err());
        assert!(Level::Trace < Level::Info && Level::Warning < Level::Error && Level::Error < Level::Fatal, "least serious first");
        // A plugin's old spelling is still read.
        assert!(matches!(serde_json::from_str::<PluginMessage>(r#"{"type":"log","level":"warn","message":"m"}"#), Ok(PluginMessage::Log { level: Level::Warning, .. })));
    }

    /// A plugin is told which copy of it a process is; a hello from a recorder older than copies
    /// says nothing of it, and reads as the first copy.
    #[test]
    fn a_hello_says_which_copy() {
        use serde_json::json;
        let HostMessage::Hello(h) = serde_json::from_value(json!({ "type": "hello", "copy": { "number": 3, "name": "County", "label": "rdioscanner#3" } })).unwrap() else { panic!("hello") };
        assert_eq!(h.copy, CopyInfo { number: 3, name: "County".into(), label: "rdioscanner#3".into() });
        let HostMessage::Hello(old) = serde_json::from_value(json!({ "type": "hello" })).unwrap() else { panic!("hello") };
        assert_eq!(old.copy, CopyInfo { number: 1, name: String::new(), label: String::new() });
    }

    /// A newer recorder names a kind, a reason, a mode or a level this build has no name for:
    /// each message is still read, the name as `Other`, none, or `info`.
    #[test]
    fn a_name_from_a_newer_recorder_doesnt_lose_the_message() {
        use serde_json::{json, to_value};
        let read = |v: serde_json::Value| serde_json::from_value::<HostMessage>(v).unwrap_or_else(|e| panic!("{e}"));
        let typed = |kind: &str, mut v: serde_json::Value| {
            v["type"] = kind.into();
            v
        };

        let mut hello = to_value(HostMessage::Hello(Hello { systems: vec![SystemInfo { short_name: "sys1".into(), ..Default::default() }], ..Default::default() })).unwrap();
        hello["systems"][0]["kind"] = "fromTheFuture".into();
        let HostMessage::Hello(h) = read(hello) else { panic!("hello") };
        assert_eq!((h.systems[0].kind, h.systems[0].short_name.as_str()), (SystemKind::Other, "sys1"));
        assert_eq!(SystemKind::Other.name(), "other");

        let HostMessage::Log(line) = read(json!({ "type": "log", "level": "loud", "text": "x" })) else { panic!("log") };
        assert_eq!((line.level, line.text.as_str()), (Level::Info, "x"));

        let mut end = to_value(HostMessage::CallEnd(CallInfo { talkgroup: 101, ..Default::default() })).unwrap();
        end["reason"] = "fromTheFuture".into();
        let HostMessage::CallEnd(c) = read(end) else { panic!("call.end") };
        assert_eq!((c.reason, c.talkgroup), (None, 101));

        let frame = VoiceFrame { codec: Codec::Imbe, bits: vec![0; 88], e0: 0, errs: 0, erased: false, kind: FrameKind::Voice, tone: None, lost: None, air: None };
        let mut voice = to_value(HostMessage::Voice(VoiceChunk { call_id: 4, system: 0, system_id: 3, short_name: "sys1".into(), talkgroup: 101, unit: 7, unit_name: String::new(), decrypted: false, frames: vec![frame] })).unwrap();
        voice["frames"][0]["kind"] = "comfort".into();
        let HostMessage::Voice(v) = read(voice) else { panic!("voice") };
        assert_eq!(v.frames[0].kind, FrameKind::Other);
        assert!(v.frames[0].bad(), "not voice");

        let chunk = crate::TapChunk { tap: crate::Tap::VoiceAir, stream: 7, seq: 0, first: true, last: false, offset: 0, system: 0, system_id: 3, short_name: "sys1".into(), freq_hz: 851e6, slot: 0, call_id: None, talkgroup: Some(101), unit: None, voice_mode: None, decrypted: false, time: 1.0, data: crate::TapData::None, notes: Vec::new() };
        let mut tap = typed("tap", to_value(&chunk).unwrap());
        tap["voice_mode"] = "fromTheFuture".into();
        tap["data"] = json!({ "kind": "symbols", "levels": 4, "symbols": "0123" });
        let HostMessage::Tap(t) = read(tap) else { panic!("tap") };
        assert_eq!((t.voice_mode, &t.data, t.data.len(), t.talkgroup), (None, &crate::TapData::Other, 0, Some(101)));

        let mut page = to_value(crate::Page { protocol: "pocsag".into(), text: "x".into(), ..Default::default() }).unwrap();
        page["format"] = "emoji".into();
        let page: crate::Page = serde_json::from_value(page).unwrap();
        assert_eq!((page.format, page.text.as_str()), (crate::PageFormat::Other, "x"));

        assert_eq!(serde_json::from_value::<crate::UnitEvent>(json!({ "kind": "from_the_future", "unit": 7 })).unwrap().unit, 7);
    }

    /// A plugin can be off for a system unless it takes every system's
    /// figures; it offers no system its settings unless it names them.
    #[test]
    fn what_a_plugin_lets_systems_do() {
        let m: Manifest = serde_json::from_str(r#"{"id":"x","system_overrides":["server"]}"#).unwrap();
        assert_eq!(m.system_overrides, ["server"]);
        assert!(!serde_json::to_string(&Manifest::default()).unwrap().contains("system_overrides"), "none: left out");
    }

    /// A Trunk Recorder file (flags as booleans, a field this crate doesn't
    /// name) reads; written back, flags are 0/1 as the recorder's own files
    /// have them, levels to a tenth, seconds as written, and the unknown field kept.
    #[test]
    fn a_call_record_round_trips_as_the_recorders_files_are() {
        let tr = r#"{"freq":851012500,"signal":-31.24,"snr":null,"emergency":true,"encrypted":false,"call_length":4,"talkgroup":101,"short_name":"dcfd",
            "srcList":[{"src":7,"pos":1.5,"emergency":false,"lat":30.0529}],"freqList":[{"freq":851012500,"len":4.0}],"rec_state_type":"STOPPED"}"#;
        let r: CallRecord = serde_json::from_str(tr).unwrap();
        assert!(r.emergency && !r.encrypted && r.signal == Some(-31.24) && r.snr.is_none());
        let back = r.to_json();
        assert!(back.contains("\"signal\":-31.2,\"noise\":null,\"snr\":null,"), "{back}");
        assert!(back.contains("\"emergency\":1,") && back.contains("\"encrypted\":0,"), "{back}");
        assert!(back.contains("\"call_length\":4,") && back.contains("\"len\":4,"), "{back}");
        assert!(back.contains("\"pos\":1.5,\"emergency\":0,") && back.contains("\"lat\":30.052900"), "{back}");
        assert!(back.ends_with("\"rec_state_type\":\"STOPPED\"}"), "{back}");
        // Read and written again, it's the same.
        assert_eq!(serde_json::from_str::<CallRecord>(&back).unwrap().to_json(), back);
    }

    /// A copy names its radio by the source's id; one saved before it did (the run's place in the
    /// list, `source`) reads as not known, not as another radio.
    #[test]
    fn a_copy_names_its_radio_by_id() {
        let copy = CallCopy { site_id: 1, source_id: 3, fate: Some(crate::CopyFate::Only), ..Default::default() };
        let v = serde_json::to_value(&copy).unwrap();
        assert_eq!((&v["source_id"], v.get("source")), (&serde_json::json!(3), None));
        let old: CallCopy = serde_json::from_value(serde_json::json!({ "site_id": 1, "source": 2, "fate": "only", "audio_ms": 1000 })).unwrap();
        assert_eq!((old.source_id, old.audio_ms), (0, 1000));
        assert!(serde_json::to_value(&old).unwrap().get("source_id").is_none(), "not known: left out");
    }

    /// A call's audio: exact from `call_length_ms`; a record without it, whole seconds.
    #[test]
    fn audio_ms() {
        let r = |len: f64, ms: i64| CallRecord { call_length: len, call_length_ms: ms, ..Default::default() };
        assert_eq!((r(0.0, 400).audio_ms(), r(0.0, 400).has_audio()), (400, true), "a 0.4 s call says 0 s");
        assert_eq!(r(4.0, 0).audio_ms(), 4000);
        assert!(!r(0.0, 0).has_audio());
    }

    #[test]
    fn base64_roundtrip() {
        for n in 0..10 {
            let b: Vec<u8> = (0..n).map(|i| (i * 37 + 5) as u8).collect();
            assert_eq!(base64::decode(&base64::encode(&b)), b);
        }
        assert_eq!(base64::encode(b"hello"), "aGVsbG8=");
    }

    /// A frames file's line is a voice frame with its place and talker; the file is told of only when
    /// there is one, and what an older recorder sends still reads.
    #[test]
    fn a_calls_frames_file() {
        let voice = VoiceFrame { codec: Codec::Imbe, bits: (0..88).map(|i| (i % 5 == 1) as u8).collect(), e0: 1, errs: 3, erased: false, kind: FrameKind::Voice, tone: None, lost: None, air: None };
        let tone = VoiceFrame { codec: Codec::Ambe, bits: vec![1; 49], e0: 0, errs: 0, erased: false, kind: FrameKind::Tone, tone: Some((5, 20)), lost: Some(9), air: None };
        let frames = [CallFrame { pos_ms: 0, unit: 0, frame: voice.clone() }, CallFrame { pos_ms: 20, unit: 1116707, frame: tone.clone() }];
        let text = CallFrame::to_jsonl(&frames);
        assert_eq!(text.lines().next(), Some(r#"{"pos_ms":0,"unit":0,"codec":"imbe","bits":"4210842108421084210842","e0":1,"errs":3,"erased":false,"kind":"voice"}"#));
        assert!(text.lines().nth(1).unwrap().ends_with(r#","tone":[5,20],"lost":9}"#));
        assert_eq!(CallFrame::from_jsonl(&text), Ok(frames.to_vec()));
        assert_eq!(VoiceFrame::from_jsonl(&text), Ok(vec![voice, tone]), "read as bare frames too");
        assert!(CallFrame::from_jsonl("{}\n").unwrap_err().starts_with("line 1"));
        // As it came off the air: its bits, how sure each was, and each word's errors.
        let air = AirBits::new((0..142).map(|i| (i % 3 == 0) as u8).collect(), &(0..142).map(|i| if i < 2 { 0.0 } else { 0.5 * (i % 4) as f32 }).collect::<Vec<_>>(), vec![0, 3, 0, 0, 1, 0]);
        assert_eq!((air.conf[..8].to_vec(), air.conf.len()), (vec![0, 0, 11, 15, 0, 5, 11, 15], 142));
        let f = VoiceFrame { air: Some(air.clone()), ..frames[0].frame.clone() };
        let v = serde_json::to_value(&f).unwrap();
        assert_eq!((v["air"]["bits"].as_str().unwrap().len(), v["air"]["conf"].as_str().unwrap().len(), &v["air"]["errs"]), (36, 142, &serde_json::json!([0, 3, 0, 0, 1, 0])));
        let back: VoiceFrame = serde_json::from_value(v).unwrap();
        let back = back.air.unwrap();
        assert_eq!((back.bits, back.conf, back.errs), (air.bits, air.conf, air.errs));
        assert!((back.level - air.level).abs() < 1e-4);
        let none = AirBits::new(vec![1; 72], &[0.0; 72], vec![0, 0]);
        assert_eq!((none.level, none.conf), (0.0, vec![0; 72]), "nothing heard");
        let old = r#"{"json":"/c/a.json","wav":"/c/a.wav"}"#;
        let files: CallFiles = serde_json::from_str(old).unwrap();
        assert_eq!((files.frames.as_ref(), serde_json::to_string(&files).unwrap().as_str()), (None, old));
        let files = CallFiles { frames: Some("/c/a.frames.jsonl".into()), ..files };
        assert!(serde_json::to_string(&files).unwrap().ends_with(r#","frames":"/c/a.frames.jsonl"}"#));
    }

    #[test]
    fn unknown_types_and_fields_are_ignored() {
        let m: HostMessage = serde_json::from_str(r#"{"type":"from.the.future","x":1}"#).unwrap();
        assert!(matches!(m, HostMessage::Unknown));
        let m: HostMessage = serde_json::from_str(r#"{"type":"shutdown","grace_s":5,"new_field":true}"#).unwrap();
        assert!(matches!(m, HostMessage::Shutdown(Shutdown { grace_s }) if grace_s == 5.0));
    }

    #[test]
    fn call_record_reads_trunk_recorder_json() {
        let j = r#"{"call_num":7,"freq":851012500,"start_time":1700000000,"stop_time":1700000005,"emergency":0,"encrypted":1,
            "call_length":5,"talkgroup":101,"talkgroup_tag":"Fire Disp","audio_type":"digital","short_name":"dcfd","phase2_tdma":0,
            "freqList":[{"freq":851012500,"time":1700000000,"pos":0,"len":5,"error_count":3,"spike_count":1}],
            "srcList":[{"src":1234,"time":1700000000,"pos":0.5,"emergency":0,"signal_system":"","tag":"","tag_ota":"E1"}],
            "color_code":-1,"patched_talkgroups":[101,65001]}"#;
        let c: CallRecord = serde_json::from_str(j).unwrap();
        assert!(c.encrypted && !c.emergency);
        assert_eq!(c.patched_talkgroups, [101, 65001]);
        assert_eq!((c.error_count(), c.spike_count()), (3, 1));
        assert_eq!(c.src_list[0].tag_ota, "E1");
        assert_eq!(c.color_code, -1);
        // And back.
        let v = serde_json::to_value(&c).unwrap();
        assert_eq!(v["color_code"], -1);
        assert_eq!(v["srcList"][0]["src"], 1234);
        assert_eq!(v["patched_talkgroups"], serde_json::json!([101, 65001]));
        let unpatched = serde_json::to_value(CallRecord::default()).unwrap();
        assert!(unpatched.get("patched_talkgroups").is_none());
        // A private call says so, a group's doesn't.
        assert!(!c.unit_to_unit && unpatched.get("unit_to_unit").is_none());
        let private: CallRecord = serde_json::from_str(r#"{"talkgroup":5004,"unit_to_unit":true}"#).unwrap();
        assert!(private.unit_to_unit && private.to_json().contains("\"unit_to_unit\":true"));
    }

    #[test]
    fn voice_frames_go_as_json_and_come_back() {
        let ambe = VoiceFrame { codec: Codec::Ambe, bits: (0..49).map(|i| (i % 3 == 0) as u8).collect(), e0: 0, errs: 2, erased: false, kind: FrameKind::Repeat, tone: None, lost: None, air: None };
        let imbe = VoiceFrame { codec: Codec::Imbe, bits: (0..88).map(|i| (i % 5 == 1) as u8).collect(), e0: 1, errs: 3, erased: false, kind: FrameKind::Voice, tone: None, lost: None, air: None };
        let chunk = VoiceChunk { call_id: 7, talkgroup: 101, unit: 1234, frames: vec![ambe.clone(), imbe.clone()], ..Default::default() };
        let line = serde_json::to_string(&HostMessage::Voice(chunk.clone())).unwrap();
        assert!(line.contains(r#""type":"voice""#) && line.contains(r#""codec":"ambe","bits":"#) && line.contains(r#""kind":"repeat""#) && !line.contains("tone"), "{line}");
        let HostMessage::Voice(back) = serde_json::from_str(&line).unwrap() else { panic!("{line}") };
        assert_eq!(back, chunk);
        assert!(back.frames[0].bad() && !back.frames[1].bad());
        // Bits as hex are their codec's count: too few or too many isn't a frame.
        assert!(serde_json::from_str::<VoiceFrame>(r#"{"codec":"ambe","bits":"00","kind":"voice"}"#).is_err());
        assert_eq!(hex_bits(&bits_hex(&imbe.bits), 88), Some(imbe.bits.clone()));
        // A call's frame capture, a line each.
        assert_eq!(VoiceFrame::from_jsonl(&VoiceFrame::to_jsonl(&[ambe.clone(), imbe.clone()])), Ok(vec![ambe, imbe]));
        assert!(VoiceFrame::from_jsonl("{}\n").unwrap_err().starts_with("line 1"));
    }

    /// TETRA: its kind and its vocoder, spelled `tetra` and `acelp`; an ACELP frame is 137 bits and 30 ms.
    #[test]
    fn tetra_and_its_acelp_frames() {
        assert_eq!(serde_json::from_value::<SystemKind>(serde_json::json!("tetra")).unwrap(), SystemKind::Tetra);
        assert_eq!(serde_json::to_value(SystemKind::Tetra).unwrap(), "tetra");
        for c in Codec::ALL {
            assert_eq!((serde_json::to_value(c).unwrap(), serde_json::from_value::<Codec>(serde_json::json!(c.key())).unwrap()), (c.key().into(), c));
        }
        assert_eq!(Codec::ALL.map(|c| (c.bits(), c.samples())), [(88, 160), (49, 160), (137, 240)]);
        let acelp = VoiceFrame { codec: Codec::Acelp, bits: (0..137).map(|i| (i % 7 == 2) as u8).collect(), e0: 0, errs: 4, erased: false, kind: FrameKind::Voice, tone: None, lost: None, air: None };
        let line = serde_json::to_string(&HostMessage::Voice(VoiceChunk { call_id: 9, frames: vec![acelp.clone()], ..Default::default() })).unwrap();
        assert!(line.contains(r#""codec":"acelp","bits":"#), "{line}");
        let HostMessage::Voice(back) = serde_json::from_str(&line).unwrap() else { panic!("{line}") };
        assert_eq!(back.frames, [acelp]);
        // A vocoder this build doesn't have is still not a frame (and its message is passed over, `crate::serve`).
        assert!(serde_json::from_str::<VoiceFrame>(r#"{"codec":"codec3","bits":"00","kind":"voice"}"#).is_err());
    }

    #[test]
    fn system_identity_is_there_once_stated() {
        // From a recorder that doesn't send it: none of it.
        let s: SystemStatus = serde_json::from_str(r#"{"index":0,"short_name":"county","decode_rate":39.8}"#).unwrap();
        assert_eq!(s.scope.identity, SiteIdentity::default());
        // Nothing stated yet: nothing written.
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["identity"], serde_json::json!({}), "{v}");
        let identity = SiteIdentity { nac: Some(0x3A0), wacn: Some(0xBEE00), sys_id: Some(0x3AB), rfss: Some(1), site: Some(5), ..Default::default() };
        let s = SystemStatus { scope: SiteScope { identity, ..s.scope }, ..s };
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!((v["identity"]["nac"].as_u64(), v["identity"]["sysId"].as_u64(), v["identity"]["site"].as_u64()), (Some(0x3A0), Some(0x3AB), Some(5)));
        // A DMR site's: its colour code (Tier III: its network and site too).
        let dmr = serde_json::to_value(SiteIdentity { color_code: Some(1), network: Some(12), site: Some(3), ..Default::default() }).unwrap();
        assert_eq!(dmr, serde_json::json!({ "colorCode": 1, "network": 12, "site": 3 }));
    }
}
