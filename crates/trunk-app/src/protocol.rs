//! The interface protocol: every message the recorder sends an interface
//! ([`ToClient`]) and every command it takes from one ([`Command`]).
//!
//! `web/src/protocol.ts` (`FromRecorder`, `ToRecorder`) is the source of
//! truth for their shapes and documents them; the desktop app's tests check
//! these enums' variants against it, both ways, and every message sent
//! against its schema. A message's `type` is its variant's name, in
//! camelCase. Bodies that are still put together as JSON ride as a
//! [`Body`] (an object, without its `type`).
//!
//! What a connection may hear and send by its access (listen or control) is
//! decided here too: [`ToClient::audience`], [`Command::needs`].

use trunk_core::trunk::{CallLoss, Origin, SystemId};
use serde::{Deserialize, Serialize};
pub use crate::calls::{CallsPage, CallsQuery, StoredCall};
use serde_json::{Map, Value};

use crate::config::ApiAccess;
use crate::Config;

/// A message's body, put together as JSON: an object, without its `type`.
pub type Body = Map<String, Value>;

/// `v` (an object) as a [`Body`]: its fields, any `type` left out (the
/// message's variant says it).
pub fn body(v: Value) -> Body {
    match v {
        Value::Object(mut m) => {
            m.remove("type");
            m
        }
        _ => Body::new(),
    }
}

/// A call lost: recorded and then not kept, or followed and never recorded
/// for want of a radio (`callDropped`, and the greeting's `history.dropped`).
/// Calls passed over on purpose (an encrypted grant, a talkgroup not on the
/// list) aren't lost.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DroppedCall {
    /// Its call's number: a saved call's `call_num`, `status.calls[].id`.
    pub call_num: u64,
    /// Its system's short name.
    pub system: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    pub talkgroup: u32,
    /// Its talkgroup's name ("": none).
    pub alpha_tag: String,
    pub freq_hz: u64,
    /// The source it was recorded on (its id); none when it wasn't.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<trunk_core::trunk::SourceId>,
    /// Unix seconds.
    pub start_time: f64,
    /// Seconds from its grant until it was lost.
    pub length_s: f64,
    /// Where it was lost and why: `stage` `notSaved` with a [`trunk_core::trunk::NotSaved`] key as `why`,
    /// or `notRecorded` with a [`trunk_core::trunk::NotRecorded`] one (`noSource`, `noRecorder`).
    #[serde(flatten)]
    pub lost: CallLoss,
    /// The recorder's own words (a write's error).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// dBFS while recorded, and its voice frames and how many were bad
    /// (`notSaved` only; a call whose files failed has no frame counts).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signal: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub noise: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice_frames: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bad_frames: Option<u64>,
}

/// A source's samples lost, by where ([`LossKind`]): the status's `lost` (its `dropped` is the
/// total), and its counters in the stats (`<source>/dropped/<kind>`, by the source's series key).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Lost {
    pub driver: u64,
    pub queue: u64,
    pub unreported: u64,
}

impl Lost {
    pub fn total(self) -> u64 {
        self.driver + self.queue + self.unreported
    }

    pub fn get(self, k: LossKind) -> u64 {
        match k {
            LossKind::Driver => self.driver,
            LossKind::Queue => self.queue,
            LossKind::Unreported => self.unreported,
        }
    }

    pub fn add(&mut self, k: LossKind, n: u64) {
        *match k {
            LossKind::Driver => &mut self.driver,
            LossKind::Queue => &mut self.queue,
            LossKind::Unreported => &mut self.unreported,
        } += n;
    }

    /// What `o` counts, counted too.
    pub fn count(&mut self, o: Lost) {
        for k in LossKind::ALL {
            self.add(k, o.get(k));
        }
    }

    /// What was lost since `then` (a count taken earlier).
    pub fn since(self, then: Lost) -> Lost {
        Lost { driver: self.driver.saturating_sub(then.driver), queue: self.queue.saturating_sub(then.queue), unreported: self.unreported.saturating_sub(then.unreported) }
    }
}

/// Where a source's samples were lost ([`Lost`]): what each is called, and what it most likely
/// points at. The one wording, for the log's summary and the dashboard (`lossKinds`, through the
/// page's rules).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LossKind {
    /// Reported by the radio's driver.
    Driver,
    /// The queue to its decoder had no room for them.
    Queue,
    /// Nobody reported them: found as its sample clock fell behind the computer's.
    Unreported,
}

impl LossKind {
    pub const ALL: [LossKind; 3] = [LossKind::Driver, LossKind::Queue, LossKind::Unreported];

    /// Its key: in the status's `lost`, and its stats counter's name (`dropped/<key>`).
    pub fn key(self) -> &'static str {
        match self {
            LossKind::Driver => "driver",
            LossKind::Queue => "queue",
            LossKind::Unreported => "unreported",
        }
    }

    /// Its name on the dashboard.
    pub fn label(self) -> &'static str {
        match self {
            LossKind::Driver => "Driver",
            LossKind::Queue => "Queue full",
            LossKind::Unreported => "Unreported",
        }
    }

    /// How the log says them ("15 ms …").
    pub fn counted(self) -> &'static str {
        match self {
            LossKind::Driver => "reported by its driver",
            LossKind::Queue => "for want of room in the queue to its decoder",
            LossKind::Unreported => "not reported, found against the clock",
        }
    }

    /// What it most likely points at: a likely cause, not a finding.
    pub fn cause(self) -> &'static str {
        match self {
            LossKind::Driver => "its driver reported them: its buffers overflowed (the thread reading the radio ran late) or USB transfers failed",
            LossKind::Queue => "decoding fell behind: a lower sample rate, fewer channels on this radio or a faster computer",
            LossKind::Unreported => "nobody reported them; found as its sample clock fell behind the computer's: often the USB bus (a hub, the cable, the port, other devices on it) or the computer too busy to collect them in time; for a radio over the network, its server or the link dropping them; a driver that undercounts its losses looks the same",
        }
    }
}

impl DroppedCall {
    /// A call lost (`lost`), from its record: what it was when it was recorded, or (never
    /// recorded) the stub the session makes of it. `source`: the source it was recorded on (the session
    /// says: the record has only its place in the run). `detail`: the recorder's own words.
    pub fn of(r: &trunk_recorder_plugin::CallRecord, source: Option<trunk_core::trunk::SourceId>, lost: CallLoss, detail: Option<String>) -> DroppedCall {
        DroppedCall {
            call_num: r.call_num,
            system: r.short_name.clone(),
            site: Some(r.site.clone()).filter(|s| !s.is_empty()),
            talkgroup: r.talkgroup,
            alpha_tag: r.talkgroup_tag.clone(),
            freq_hz: r.freq,
            source,
            start_time: r.start_time_ms as f64 / 1000.0,
            length_s: (r.stop_time_ms - r.start_time_ms).max(0) as f64 / 1000.0,
            lost,
            detail,
            signal: r.signal,
            noise: r.noise,
            voice_frames: None,
            bad_frames: None,
        }
    }

    /// When it was lost (Unix s).
    pub fn lost_at(&self) -> f64 {
        self.start_time + self.length_s
    }
}

/// Where a recording run is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    #[default]
    Idle,
    Starting,
    Running,
    /// Its sources are closed; the calls in flight are being saved.
    Stopping,
}

/// A line of the log ([`ToClient::Log`], protocol.ts's `LogLine`): a system's
/// control channel log, or the recorder's own (`time`, `level`, no `system`).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogLine {
    /// Seconds into the recording (the decoder's lines; 0 for the recorder's own).
    pub time_s: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<trunk_recorder_plugin::Level>,
    pub kind: String,
    pub text: String,
    /// The system's short name, and the site's name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub site: String,
}

/// The topic of system `short_name`'s log lines alone ([`ToClient::Log`]); `log` has every system's.
pub fn log_topic(short_name: &str) -> String {
    format!("log:{short_name}")
}

/// A radio found (protocol.ts's `FoundRadio`): by its driver (an RTL-SDR on USB, an Airspy, a
/// SoapySDR device…), or on the network where a source names it (an `rtl_tcp` server, a
/// SpyServer). One record for every kind, in the `radios` message; which radio it is (`kind`,
/// `by`, `id`) is what [`Config::radio_picks`](crate::config::Config::radio_picks) reads.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FoundRadio {
    /// Its kind: a source's `type` ("rtlsdr", "airspy", "soapy").
    pub kind: String,
    /// What names it ([`Device`](crate::config::Device)): its serial, device arguments, or a server's address.
    pub by: crate::config::Device,
    /// That name, as a source gives it ("" when it has none: a source opens it as the first found).
    pub id: String,
    /// What it's called in a list ("Airspy R2 · SN 735863DC2F650AE3").
    pub label: String,
    /// The USB bus (host controller) it's plugged into: radios on one share its bandwidth (RTL-SDR).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bus: Option<String>,
    /// The SoapySDR driver that found it ("airspy"): a SoapySDR device's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub driver: Option<String>,
    /// What it said it is when it was last opened in this run, or asked; none: not yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caps: Option<Caps>,
    /// Why asking it failed (a radio on the network that didn't answer).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The last time this recorder tried to open it, something else had it ([`Taken`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub taken: Option<Taken>,
    /// The source of this recorder's that has it open now (recording, a survey, a roll-off
    /// measurement): always so while it does, unlike `taken`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_by: Option<trunk_core::trunk::SourceId>,
}

impl FoundRadio {
    /// An RTL-SDR on USB as its driver lists it (on the desktop, or granted to the browser): by its
    /// serial ("" none), labelled with its product ("Blog V4 · SN 00000201").
    pub fn rtl(serial: Option<String>, product: Option<String>) -> FoundRadio {
        let (serial, product) = (serial.unwrap_or_default(), product.unwrap_or_else(|| "RTL-SDR".into()));
        let label = if serial.is_empty() { product } else { format!("{product} · SN {serial}") };
        FoundRadio { kind: "rtlsdr".into(), id: serial, label, ..Default::default() }
    }
}

/// A radio this recorder tried to open that something else had (another program, another
/// recorder): a past observation, not a live state, so it says when. Forgotten when the radio is
/// tried again (an open that succeeds, or fails another way) and when it's no longer found.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Taken {
    /// When, Unix s.
    pub at: u64,
    /// What its driver said.
    pub why: String,
}

/// What a radio said it is when it was opened (or asked): its model ("R2", "bladeRF 2.0"), the
/// rates it runs at, and its gains where they aren't its kind's own (an RTL-SDR's tuner behind
/// `rtl_tcp`, a SpyServer's steps, a SoapySDR radio's gain elements). Sent (protocol.ts's
/// `RadioCaps`) as `model`, `rates` or `rateRange` (Hz), `oversampleRange` and `gains` (the steps;
/// a SoapySDR radio's elements stay here, for the gain tuner).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "CapsWire", into = "CapsWire")]
pub struct Caps {
    pub model: String,
    /// What it runs at (none: it didn't say).
    pub rates: Option<crate::rates::Rates>,
    /// What it runs at oversampling, when it can (a bladeRF 2.0's).
    pub oversample_rates: Option<crate::rates::Rates>,
    /// The gains it can be set to ([`crate::gain::GainPlan::of_with`]); empty: its kind's.
    pub gains: crate::gain::Reported,
}

/// [`Caps`] as it's sent.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CapsWire {
    #[serde(skip_serializing_if = "String::is_empty")]
    model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    rates: Option<Vec<u32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rate_range: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    oversample_range: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    gains: Vec<f64>,
}

impl From<Caps> for CapsWire {
    fn from(c: Caps) -> CapsWire {
        use crate::rates::Rates;
        let range = |r: &Option<Rates>| match r {
            Some(Rates::Range { min, max }) => Some([*min, *max]),
            _ => None,
        };
        let rates = match &c.rates {
            Some(Rates::List(v)) => Some(v.clone()),
            _ => None,
        };
        CapsWire { rates, rate_range: range(&c.rates), oversample_range: range(&c.oversample_rates), model: c.model, gains: c.gains.steps }
    }
}

impl From<CapsWire> for Caps {
    fn from(w: CapsWire) -> Caps {
        use crate::rates::Rates;
        let range = |r: Option<[f64; 2]>| r.map(|[min, max]| Rates::Range { min, max });
        let rates = w.rates.filter(|v| !v.is_empty()).map(Rates::List).or(range(w.rate_range));
        Caps { model: w.model, rates, oversample_rates: range(w.oversample_range), gains: crate::gain::Reported { steps: w.gains, ..Default::default() } }
    }
}

/// A driver's state (protocol.ts's `DriverState`): whether it's there (a library loaded at run
/// time, or built in), its library and version or why it isn't, and whether its radios were
/// searched for (a USRP's or a SoapySDR device's search takes seconds, so it waits to be asked).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct DriverState {
    pub available: bool,
    pub detail: String,
    pub searched: bool,
}

/// A SoapySDR module (one per device family; protocol.ts's `SoapyModule`): the drivers it
/// registered, or why it didn't load.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SoapyModule {
    /// "rtlsdr" from ".../librtlsdrSupport.so".
    pub name: String,
    pub path: String,
    pub version: String,
    /// Drivers it registered ("driver=…" in device arguments).
    pub drivers: Vec<String>,
    /// Why it didn't load (missing vendor library, built for another ABI …).
    pub error: String,
}

/// A SoapyRemote server found on the local network (it announces `_soapy._tcp`; protocol.ts's `SoapyServer`).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SoapyServer {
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
}

/// SoapySDR's state (protocol.ts's `SoapyState`): its own, its modules (none: this SoapySDR, 0.7,
/// can't list them, or it isn't loaded), where it looks for them, and the SoapyRemote servers found.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SoapyState {
    #[serde(flatten)]
    pub driver: DriverState,
    pub modules: Option<Vec<SoapyModule>>,
    pub search_paths: Vec<String>,
    pub servers: Vec<SoapyServer>,
}

/// Each driver's state, by the kind of source it opens (protocol.ts's `Drivers`): not radios,
/// which are [`FoundRadio`]s.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Drivers {
    pub usrp: DriverState,
    pub hackrf: DriverState,
    pub airspy: DriverState,
    pub hydrasdr: DriverState,
    pub bladerf: DriverState,
    pub soapy: SoapyState,
}

/// The interface API's version, as `hello` and `/api/version` say it: a promise about client.js
/// (the calls it has, what they do) and the names in `hello.capabilities` (docs/interfaces).
/// Raised when one of those is removed or changes meaning; a feature added is a capability, not a
/// new version. It doesn't cover the messages themselves, nor `rec.on(<a message's type>)`, which
/// passes them on: they change between releases (docs/developer/updating.md says how), as `quit`'s
/// did when close codes took its place, client.js's `exited` staying as it was.
pub const INTERFACE_API: u32 = 1;

/// A message to an interface (protocol.ts's `FromRecorder`).
#[derive(Clone, Debug, Serialize, strum::IntoStaticStr, strum::VariantNames)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[strum(serialize_all = "camelCase")]
pub enum ToClient {
    /// The last message of a connection's greeting: every message before it
    /// said how the recorder is now (its config, talkgroups, phase, recent
    /// calls and so on, as ordinary messages), so the interface is caught up.
    /// The browser build's worker sends the same greeting.
    Hello {
        version: String,
        platform: String,
        /// This computer's name: what the recorder is called (tab title, rail) when `server.name` is empty.
        #[serde(skip_serializing_if = "String::is_empty")]
        computer: String,
        /// When this recorder (this version of it, as a process) started, Unix s: Stop and Start don't change it, an update's
        /// restart does (the browser build: none).
        #[serde(skip_serializing_if = "Option::is_none")]
        started_at: Option<u64>,
        /// The interface API version ([`INTERFACE_API`]).
        api: u32,
        /// The config file (control access only).
        #[serde(skip_serializing_if = "Option::is_none")]
        config_path: Option<String>,
        survey_bands: Value,
        /// What this recorder can do beyond recording: an interface shows only what works.
        capabilities: Vec<Capability>,
        /// What this connection may do (its port's access, and its user's when signing in is on).
        access: ApiAccess,
        /// The user it signed in as, by name.
        #[serde(skip_serializing_if = "Option::is_none")]
        user: Option<String>,
    },
    /// The latest calls, newest first: on connecting (then `concluded` for each new one).
    History {
        entries: Vec<StoredCall>,
        /// Where older calls go on from (a `callsQuery` `cursor`), if there are any.
        #[serde(skip_serializing_if = "Option::is_none")]
        next: Option<String>,
        /// This run's calls lost lately, newest first (then `callDropped` for each new one).
        dropped: Vec<DroppedCall>,
    },
    /// A system's talker aliases as saved (Trunk Recorder's unitTagsOTA CSV):
    /// one for each system with some, on connecting (then `unitAlias` for each new one).
    Units { system: String, csv: String },
    /// A system's radios whose IDs came in MDC1200 (the radio registry's):
    /// one for each system with some, on connecting (then each call's
    /// `srcList` says it). Their IDs are shown in hex.
    MdcUnits { system: String, units: Vec<u32> },
    /// Which key containers are unlocked.
    Keys { sources: Value },
    /// RadioReference as the recorder has it: whose login is kept (never the login), and
    /// each linked system's last update. On connecting, and as it changes.
    RadioReference(crate::radioreference::Status),
    /// Answers `radioReferenceFind`, to its sender: the systems with that System ID, or why there are none.
    RadioReferenceFound { id: u64, systems: Vec<crate::radioreference::Found>, error: Option<String> },
    /// Answers `radioReferenceSignIn`, `radioReferenceSignOut`, `radioReferenceUpdate` and
    /// `radioReferenceChannels`, to their sender: done, or why not.
    RadioReferenceDone { id: u64, error: Option<String> },
    /// A RadioReference system (`radioReferenceSystem`'s answer), to add: none, and why not.
    RadioReferenceSystem { id: u64, system: Option<Box<crate::radioreference::RrSystem>>, error: Option<String> },
    /// What an update would do (`radioReferencePreview`'s answer): none, and why not.
    RadioReferencePreview { id: u64, preview: Option<Box<crate::radioreference::Preview>>, error: Option<String> },
    /// Every radio found, of every kind (the drivers', and those on the network the sources name),
    /// and each driver's state (control access: other machines' addresses, device arguments and
    /// where drivers are looked for). Answers `listRadios` and `findRadios`; sent again when the
    /// radios on the network change.
    Radios { radios: Vec<FoundRadio>, drivers: Drivers },
    /// The recording's phase; `restart_needed`: the config was edited, since
    /// Start, in what a run reads only when it starts ([`crate::config::Config::needs_restart`]);
    /// `app_restart`: the storage settings saved since the app started that it reads only then
    /// ([`crate::config::StorageSettings::waits_for_app_start`]; left out when none).
    State {
        phase: Phase,
        error: Option<String>,
        ended: bool,
        restart_needed: bool,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        app_restart: Vec<crate::config::StoreSetting>,
    },
    /// The config, and its version: the number an edit of it is sent with.
    Config { config: Box<Config>, version: u64 },
    /// Answers setConfig: the config's version now; `error` when the edit
    /// wasn't taken (it was of an older version, or the config was bad) or
    /// wasn't saved.
    ConfigSaved { version: u64, #[serde(skip_serializing_if = "Option::is_none")] error: Option<String> },
    /// A system's talkgroups, in their order (none: it has none): one for
    /// each on connecting, and again whenever a system's are set.
    Talkgroups { system: String, talkgroups: Vec<trunk_core::trunk::TalkgroupRow> },
    /// One talkgroup of system `system` edited ([`Command::SetTalkgroup`]):
    /// each interface makes the same edit to its copy (`talkgroupsEdit`),
    /// with the origin it was given.
    TalkgroupEdited { system: String, talkgroup: u32, edit: TalkgroupEdit, origin: Origin },
    /// A system's own names for its radios, in their order (none: it has
    /// none): one for each on connecting, and again whenever a system's are set.
    UnitNames { system: String, unit_names: Vec<trunk_core::trunk::UnitNameRow> },
    /// Radio `unit` of system `system` named `name` ([`Command::SetUnitName`]):
    /// each interface makes the same edit to its copy (`unitNamesEdit`).
    UnitNameEdited { system: String, unit: u32, name: String, origin: Origin },
    Status { status: Value, sources: Vec<Value>, load: f64, calls: Vec<Value> },
    /// Live voice as vocoder frames ([`crate::session::voice_chunk`]), beside
    /// its live audio: only to connections listening with `voice`. `chunk` is
    /// the `voice` plugin topic's, as it is.
    Voice { chunk: trunk_recorder_plugin::VoiceChunk },
    /// Something a radio did on the control channel (registration,
    /// affiliation, location…): only to connections subscribed to `unit`.
    /// `event` is the `unit` plugin topic's, as it is.
    UnitEvent { event: trunk_recorder_plugin::UnitEvent },
    Spectrum { source: usize, center_hz: f64, rate_hz: f64, bins: Vec<f32> },
    /// Topic `log` (every line) or `log:<shortName>` (that system's).
    Log { lines: Vec<LogLine> },
    /// A call stored: its history entry.
    Concluded { entry: Value },
    /// A call lost, as it was ([`DroppedCall`]).
    CallDropped(DroppedCall),
    /// What a plugin made of a stored call (a transcript, a decoded page), as it's filed: its
    /// `transmission_id` is the entry's, its `call` says which in brief.
    Product(trunk_recorder_plugin::Product),
    /// A call's upload plugins are done and it kept other files than its entry said.
    CallFiles { path: String, audio: bool, json: bool },
    UnitAlias { system: String, unit: u32, alias: String },
    Heard { heard: Value },
    /// The signals found ([`crate::found`]), all of them: on connecting, and when they change.
    Found { signals: Value },
    Survey(Body),
    SurveySpectrum { source: usize, center_hz: f64, rate_hz: f64, bins: Vec<f32> },
    /// A radio's gain being tuned ([`Command::TuneGain`]), each time it moves; on connecting, the last.
    Tune(crate::tune::TuneReport),
    /// Answers `licenseQuery`, to its sender: the API's `results`, or why there are none.
    LicenseResult { id: u64, results: Vec<Value>, error: Option<String> },
    /// Answers `callSignQuery`, to its sender: each active call sign's holder, or why there are none.
    CallSignResult { id: u64, results: Vec<Value>, error: Option<String> },
    SourceProfile(Body),
    Dir(Body),
    TrConfig(Body),
    /// `save`: something the browser changed couldn't be saved (the config, a talkgroup edit): its save failed.
    Error { message: String, #[serde(default, skip_serializing_if = "std::ops::Not::not")] save: bool },
    Notice { message: String },
    Plugins(Body),
    PluginRuntime { id: String, runtime: Value },
    /// How a plugin's button went: the answer to `pluginAction` `id`, to the connection that asked.
    PluginActionResult { id: u64, ok: bool, #[serde(skip_serializing_if = "String::is_empty")] message: String },
    Interfaces(Body),
    /// A store's list (plugins' or interfaces'): `{ source, fetched, problem, listings, … }`.
    Store { kind: StoreKind, #[serde(flatten)] list: Body },
    /// An install from a store (or a GitHub release) as it goes, to everyone.
    InstallProgress { kind: StoreKind, key: String, id: String, stage: &'static str, message: Option<String> },
    /// The recorder's update of itself ([`Command::InstallUpdate`]), each stage as it comes, to control connections; on
    /// connecting, the one it's at, or how the last try failed.
    Update(UpdateState),
    /// Every second while recording: each series' value now, and the session's problems ([`crate::problems`]).
    Stats { t: f64, values: Body, problems: Vec<crate::problems::Problem> },
    /// The computer's and the plugins' series, and the computer's own figures (desktop app).
    Host(Body),
    /// Where the built-in interface can be reached (desktop app; every 2 s, as `host`): addresses
    /// of the computer and its tunnels, so to control access only.
    Reach(Body),
    RfDetail { source: usize, profile: Vec<f64>, channels: Vec<Value> },
    /// A system's decoding (the `decode:<short name>` topic): its channels,
    /// each running site's neighbours and DMR / NXDN detail, its patches.
    DecodeDetail { system: String, channels: Vec<Value>, sites: Vec<Value>, patches: Vec<Value> },
    MonitorEvent(Body),
    Subscribed { topics: Vec<String> },
    StatsResult(Body),
    RadioResult(Body),
    /// Answers `callsQuery`: a page of calls ([`CallsPage`]: its `error` when
    /// the call store couldn't answer, the page then the recent calls alone).
    CallsResult {
        id: Value,
        #[serde(flatten)]
        page: CallsPage,
    },
    /// Answers `dataSummary`: what the store keeps of each system it has,
    /// the config's and those gone from it (or why it can't say).
    DataSummary { id: u64, systems: Vec<DataSystem>, #[serde(skip_serializing_if = "Option::is_none")] error: Option<String> },
    /// Answers `iqCaptures`, `iqCaptureStart` and `iqCaptureDelete`: the
    /// captures on disk, newest first, in `root`; the one being made;
    /// whether the radios are running; why the last request or capture failed.
    IqCaptures {
        id: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        active: Option<IqCaptureActive>,
        /// Captures asked for that wait on the air.
        waiting: Vec<IqCaptureWaiting>,
        captures: Vec<IqCapture>,
        root: String,
        recording: bool,
        /// The rules shipped, each off until the config has it.
        presets: Vec<crate::config::CaptureRule>,
        /// There's a corpus service to send captures to.
        can_send: bool,
        /// What a capture takes on disk, a second.
        per_second: IqPerSecond,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Answers `iqCaptureReview`: what capture `name` would publish.
    IqCaptureReview {
        id: u64,
        name: String,
        metadata: Value,
        diagnostics: Value,
        waterfalls: Vec<IqWaterfall>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Answers `iqRuleCheck`: why the rule can't run, if so.
    IqRuleChecked {
        id: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Answers `deleteData`: how much went (or why not all of it did).
    DataDeleted { id: u64, deleted: DataCounts, #[serde(skip_serializing_if = "Option::is_none")] error: Option<String> },
    /// Answers `compactData`: the store's size, bytes, before and after (or why it couldn't).
    DataCompacted { id: u64, before_bytes: i64, after_bytes: i64, #[serde(skip_serializing_if = "Option::is_none")] error: Option<String> },
    /// Answers `createToken`, to that connection alone: the new user's access
    /// token's secret, shown this once (the config keeps only its hash), or why not.
    TokenCreated {
        id: u64,
        name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        secret: Option<Secret>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

/// An access token's secret, on its way to whoever made it: written out as
/// it is, but never by `Debug` (so not in a log line or a panic).
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn new(s: String) -> Secret {
        Secret(s)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(…)")
    }
}

/// A table of the store's, as Setup → Data exports it (a CSV file each:
/// `GET /api/v1/export/{table}`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, strum::VariantArray, strum::IntoStaticStr, strum::EnumString)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum DataTable {
    /// The call index: a row a call.
    Calls,
    /// Each radio's transmissions in each call.
    Transmissions,
    /// The talkgroups each system was given (its talkgroup file).
    Talkgroups,
    /// The names each system was given for its radios (its unit names file).
    UnitNames,
    /// Talker aliases heard over the air.
    TalkerAliases,
    /// The radio registry's radios: every radio heard.
    Radios,
    /// The radio registry's talkgroups: every talkgroup heard.
    HeardTalkgroups,
    /// The dashboard's history, by the hour.
    DashboardHistory,
}

impl DataTable {
    pub const ALL: &'static [DataTable] = <Self as strum::VariantArray>::VARIANTS;

    /// Its name, as the route and the file name have it.
    pub fn name(self) -> &'static str {
        self.into()
    }
}

/// A kind of the store's data, as Setup → Data deletes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, strum::VariantArray)]
#[serde(rename_all = "camelCase")]
pub enum DataKind {
    /// The call index and each call's transmissions (the recordings stay).
    Calls,
    Talkgroups,
    /// Each system's own names for its radios.
    UnitNames,
    TalkerAliases,
    /// The radio registry: the radios, talkgroups, pairs and frequencies heard.
    Registry,
    DashboardHistory,
}

impl DataKind {
    pub const ALL: &'static [DataKind] = <Self as strum::VariantArray>::VARIANTS;
}

/// How many of each the store has (`dataSummary`) or deleted (`dataDeleted`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataCounts {
    pub calls: i64,
    pub talkgroups: i64,
    pub unit_names: i64,
    pub talker_aliases: i64,
    /// The radio registry's radios and talkgroups.
    pub radios: i64,
    pub heard_talkgroups: i64,
    /// The dashboard's series.
    pub history_series: i64,
}

/// A recording of what the radios received (`iqCaptures`).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IqCapture {
    /// Its folder's name.
    pub name: String,
    pub path: String,
    /// `wideband`, `control` or `voice`.
    pub tier: String,
    /// `bug` (made by hand, showing a problem), `healthy` (made by hand, working well) or `rule`.
    pub purpose: String,
    /// The rule that made it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub rule: String,
    pub seconds: u32,
    pub radios: u32,
    pub bytes: u64,
    pub note: String,
    /// Samples the radios lost during it.
    pub lost_samples: u64,
    /// Control channel messages decoded and failed, and calls ended, while it was made.
    pub messages_good: u64,
    pub messages_bad: u64,
    pub calls: u64,
    /// How sending it to the corpus stands, if it has been.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send: Option<IqCaptureSend>,
}

/// How the sending of a capture to the corpus stands (`iqCaptures`).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IqCaptureSend {
    /// `sending`, `sent` or `failed`.
    pub state: String,
    pub receipt: String,
    pub id: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A radio's power by frequency over time, as levels 0–255, in hex (`iqCaptureReview`).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IqWaterfall {
    pub width: u32,
    pub height: u32,
    pub levels: String,
}

/// What a capture asked for by hand records (`iqCaptureStart`).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CaptureWhat {
    /// Everything every radio receives; `source`: that radio alone (its `id` in the status).
    Radios { #[serde(default)] source: Option<trunk_core::trunk::SourceId> },
    /// One site's control channel (its `index` in the status), from now on.
    Control { site: u16 },
    /// The voice channel of the next call on system `system` (a short name), or on its talkgroup `talkgroup`.
    Call { system: String, #[serde(default)] talkgroup: Option<u32> },
}

impl Default for CaptureWhat {
    fn default() -> Self {
        CaptureWhat::Radios { source: None }
    }
}

/// A capture asked for by hand that's waiting on the air (`iqCaptures`): a
/// control channel recording for `seconds`, or the next call.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IqCaptureWaiting {
    pub key: u64,
    /// What it's of, in words.
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u32>,
    pub elapsed_s: f64,
}

/// What a capture takes on disk, bytes a second (`iqCaptures`): one channel's
/// (a control channel, a call; about), and each radio's whole band (`source`:
/// its `id` in the status; a stream's audio isn't captured).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IqPerSecond {
    pub channel: u64,
    pub radios: Vec<IqRadioPerSecond>,
}

/// A radio's capture, bytes a second ([`IqPerSecond`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IqRadioPerSecond {
    pub source: trunk_core::trunk::SourceId,
    pub bytes: u64,
}

/// A capture being made (`iqCaptures`).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IqCaptureActive {
    pub name: String,
    /// What it's of, in words ("Every radio", "Source 2 (north)").
    pub text: String,
    pub seconds: u32,
    pub elapsed_s: f64,
}

/// A system the store keeps data of (`dataSummary`).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataSystem {
    /// Its id (the config's `id`).
    pub id: u32,
    pub short_name: String,
    /// It's in the config (else it was removed and its data stayed).
    pub in_config: bool,
    #[serde(flatten)]
    pub counts: DataCounts,
}

/// Something a recorder can do beyond recording (`hello.capabilities`). The
/// desktop app can do all of them (`calls` while its call store is open, `macIcon` as the Mac app,
/// `update` where this copy can be replaced); the browser build, none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, strum::VariantArray)]
#[serde(rename_all = "camelCase")]
pub enum Capability {
    /// A program of its own on a computer: quit, start recording when it
    /// starts, log files, M4A encoding, files by path (capture files, channel
    /// files, browsing folders, a Trunk Recorder config, the recordings
    /// folder, the RAM spool, keeping audio and JSON once plugins are done).
    Service,
    /// Radio drivers beyond RTL-SDR (USRP, Airspy, SoapySDR), finding
    /// radios, an RTL-SDR's USB transfer sizes.
    Drivers,
    /// Plugins: listing, adding, the store, their settings.
    Plugins,
    /// Other interfaces, served on ports of their own.
    Interfaces,
    /// The computer's and plugins' figures (`host`).
    Host,
    /// Key containers opened with a password.
    Keys,
    /// The call store: `callsQuery`.
    Calls,
    /// The dashboard's history further back than a week (`statsQuery`'s
    /// `30d`, `90d`, `1y`), as far as `storage.statsDays` keeps: the store.
    History,
    /// Tuning a radio's gain while recording: `tuneGain`.
    TuneGain,
    /// Releasing a radio while recording, and resuming it: `releaseRadio`, `resumeRadio`.
    ReleaseRadio,
    /// Live audio as Opus (binary frame type 3) on request: `listen`'s `codec: "opus"`.
    AudioOpus,
    /// Long text messages compressed (binary frame type 4) for a connection
    /// that asked in its address, `/api/ws?deflate=1`: [`Frame::DeflatedText`].
    DeflateText,
    /// The Mac app, with an icon in the menu bar or Dock: `server.macIcon`.
    MacIcon,
    /// Installing a newer release of itself, and starting again on it: `installUpdate`.
    Update,
}

impl Capability {
    /// All of them (the desktop app).
    pub const ALL: &'static [Capability] = <Self as strum::VariantArray>::VARIANTS;
}

/// What a binary message on `/api/ws` is: its first byte. (client.js has
/// them as `FRAME`: `protocol_tests` compares the two.)
#[derive(Clone, Copy, Debug, PartialEq, Eq, strum::VariantArray)]
#[repr(u8)]
pub enum Frame {
    /// Live audio as PCM: `[2][u16 system][u32 call][u32 talkgroup][i16…]` ([`crate::session::audio_frame`]).
    Pcm = 2,
    /// Live audio as Opus, for a `listen` with `codec: "opus"` (trunk-pro's `opus_live`).
    Opus = 3,
    /// A text message, compressed for a connection that asked (`?deflate=1`): `[4]`, then its
    /// JSON as raw deflate (RFC 1951), each message by itself.
    DeflatedText = 4,
}

impl Frame {
    pub const ALL: &'static [Frame] = <Self as strum::VariantArray>::VARIANTS;

    /// A live-audio message begun, its `body` (bytes) still to come: `[type][u16 system][u32 call]
    /// [u32 talkgroup]`, little-endian, which every kind of audio starts with, so a client keeps its
    /// per-call state whichever it is sent.
    pub fn audio(self, system: u16, call_id: u32, talkgroup: u32, body: usize) -> Vec<u8> {
        let mut frame = Vec::with_capacity(11 + body);
        frame.push(self as u8);
        frame.extend_from_slice(&system.to_le_bytes());
        frame.extend_from_slice(&call_id.to_le_bytes());
        frame.extend_from_slice(&talkgroup.to_le_bytes());
        frame
    }

    /// Text this short goes as it is: compressing it would save next to nothing.
    pub const DEFLATE_OVER: usize = 1024;

    /// `text` as a [`Frame::DeflatedText`] message; none when it's short enough to go as text.
    pub fn deflated(text: &str) -> Option<Vec<u8>> {
        use std::io::Write;
        if text.len() <= Self::DEFLATE_OVER {
            return None;
        }
        let mut z = flate2::write::DeflateEncoder::new(Vec::with_capacity(1 + text.len() / 4), flate2::Compression::default());
        z.get_mut().push(Frame::DeflatedText as u8);
        z.write_all(text.as_bytes()).expect("writing to memory");
        Some(z.finish().expect("writing to memory"))
    }
}

/// Why the recorder closed a connection on `/api/ws`: the close frame's code (private-use
/// 4000s) and reason, so a client knows without the messages before it. (client.js has them
/// as `CLOSING`: `protocol_tests` compares the two, and the README's table.) A close with any other code, or none, is the connection lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq, strum::VariantArray)]
#[repr(u16)]
pub enum Closing {
    /// The recorder is exiting (Quit, Ctrl-C, a service stop or restart); it may be back.
    Quit = 4000,
    /// It fell behind (missed messages, or a send timed out): reconnect, greeted afresh.
    Behind = 4001,
    /// Its access changed (the config's users or interfaces, signed out everywhere) or what it
    /// signed in with expired: reconnect, greeted with what it has now.
    Access = 4002,
    /// It may not connect: sign in (`GET /api/session` says how).
    Refused = 4003,
    /// The interface it came through isn't served on its port any more.
    Unserved = 4004,
    /// The recorder is starting again on another version of itself (`installUpdate`): back in seconds.
    Update = 4005,
}

impl Closing {
    pub const ALL: &'static [Closing] = <Self as strum::VariantArray>::VARIANTS;

    pub fn code(self) -> u16 {
        self as u16
    }

    /// The close frame's reason: client.js's name for it.
    pub fn reason(self) -> &'static str {
        match self {
            Closing::Quit => "quit",
            Closing::Behind => "behind",
            Closing::Access => "access",
            Closing::Refused => "refused",
            Closing::Unserved => "unserved",
            Closing::Update => "update",
        }
    }
}

/// Who may hear a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Audience {
    Everyone,
    /// Control access only: plugin and interface management, key containers.
    Control,
}

impl ToClient {
    /// Every message's `type`.
    pub const TYPES: &'static [&'static str] = <Self as strum::VariantNames>::VARIANTS;

    /// Its `type`.
    pub fn kind(&self) -> &'static str {
        self.into()
    }

    pub fn audience(&self) -> Audience {
        use ToClient::*;
        match self {
            Plugins(_) | PluginRuntime { .. } | Interfaces(_) | Store { .. } | InstallProgress { .. } | Update(_) | Keys { .. } | RadioReference(_) | Tune(_) | Reach(_) | Radios { .. } => Audience::Control,
            _ => Audience::Everyone,
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        ToClient::Error { message: message.into(), save: false }
    }

    /// [`Self::error`] of a save that failed.
    pub fn save_error(message: impl Into<String>) -> Self {
        ToClient::Error { message: message.into(), save: true }
    }

    pub fn notice(message: impl Into<String>) -> Self {
        ToClient::Notice { message: message.into() }
    }

    /// As JSON text, for the wire.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// As a JSON value (tests, and bodies built from it).
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or_default()
    }
}

/// What an edit of one talkgroup sets (what's left out stays as it is).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TalkgroupEdit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alpha_tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// Never record it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignore: Option<bool>,
}

impl TalkgroupEdit {
    /// The cells it sets, by the talkgroup file's column names ([`trunk_core::trunk::edit_rows`]).
    pub fn cells(&self) -> Vec<(&'static str, &str)> {
        let text = [("Alpha Tag", &self.alpha_tag), ("Description", &self.description), ("Tag", &self.tag), ("Category", &self.category)];
        let mut cells: Vec<(&'static str, &str)> = text.into_iter().filter_map(|(c, v)| v.as_deref().map(|v| (c, v.trim()))).collect();
        cells.extend(self.ignore.map(|i| ("Ignore", if i { "x" } else { "" })));
        cells
    }
}

/// The recorder's update of itself ([`Command::InstallUpdate`]) as it goes (`update`): each stage as it
/// comes, to control connections; on connecting, the one it's at, or how the last try failed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateState {
    pub stage: UpdateStage,
    /// The version it's to (none: still being found).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// At [`UpdateStage::Failed`]: why. The version before is running, and recording if it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// What the new version's trial found that's to be known before going on, in words, one each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<String>,
}

/// How far an update is. Recording goes on until [`UpdateStage::Stopping`], and nothing installed has
/// changed until [`UpdateStage::Installing`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, strum::VariantArray)]
#[serde(rename_all = "camelCase")]
pub enum UpdateStage {
    /// Asking GitHub for the latest release.
    #[default]
    Finding,
    Downloading,
    /// Its checksum, and that it's a program for this computer.
    Checking,
    /// The new version run once beside this one, writing nothing: whether it starts here, reads this
    /// config, and what it would do with the call store and the plugins.
    Trying,
    /// Waiting for a second `installUpdate`: [`UpdateState::findings`] has something to be known first.
    Ready,
    /// Recording stops, the calls in progress saved.
    Stopping,
    /// The call store is copied, to go back to: the new version changes its format.
    Copying,
    Installing,
    /// The connection closes next ([`Closing::Update`]).
    Restarting,
    /// It didn't work, and the version before is the one running.
    Failed,
}

/// Which store: the plugins' or the interfaces'.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StoreKind {
    Plugin,
    Interface,
}

/// Which plugin or interface to install: one listed in the store, or a
/// GitHub release (its latest, or `tag`).
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum Install {
    Listed { id: String },
    Release { repository: String, #[serde(default)] tag: Option<String> },
}

impl Install {
    /// What it is known by while it installs: the id, or the repository.
    pub fn key(&self) -> &str {
        match self {
            Install::Listed { id } => id.trim(),
            Install::Release { repository, .. } => repository.trim(),
        }
    }
}

/// A command from an interface (protocol.ts's `ToRecorder`). (No `Debug`:
/// `UnlockKeys` carries a password.)
#[derive(Deserialize, strum::IntoStaticStr, strum::VariantNames)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[strum(serialize_all = "camelCase")]
pub enum Command {
    /// The whole config (read as [`Config::from_value`] reads a file), edited
    /// from version `version`: refused when the config has changed since.
    SetConfig { config: Value, version: u64 },
    /// System `system`'s talkgroups, in their order (none: it has none). A
    /// talkgroup file is read into them, and written from them, by the
    /// recorder's own code (the page's `talkgroupsFromCsv` / `talkgroupsToCsv`).
    /// `from`: where they came from, the origin of the rows that change
    /// (`at` is the recorder's); none: the rows keep their own (moved).
    SetTalkgroups { system: String, talkgroups: Vec<trunk_core::trunk::TalkgroupRow>, #[serde(default)] from: Option<Origin> },
    /// System `system`'s own names for its radios, as [`Command::SetTalkgroups`].
    SetUnitNames { system: String, unit_names: Vec<trunk_core::trunk::UnitNameRow>, #[serde(default)] from: Option<Origin> },
    /// Radio `unit` of system `system` named `name` (blank: its own name
    /// taken out). Answered to every interface with `unitNameEdited`.
    SetUnitName { system: String, unit: u32, name: String },
    /// One talkgroup of system `system`: only the cells `edit` sets change
    /// (a row added when there's none). Answered to every interface with
    /// `talkgroupEdited`.
    SetTalkgroup { system: String, talkgroup: u32, edit: TalkgroupEdit },
    /// While recording: put back what waits for the next Start as the recording
    /// started with it, keeping the rest ([`crate::config::Config::live_parts`]).
    /// Answered with the config, as any edit's.
    UndoRestart,
    Start,
    Stop,
    /// List the radios found: answered with `radios` (no USRP or SoapySDR search, no radio on the
    /// network asked).
    ListRadios,
    /// Search for radios, USRPs and SoapySDR devices too, and ask the radios on the network the
    /// sources name: answered with `radios` (a search can take seconds).
    FindRadios,
    ListDir { #[serde(default)] path: String },
    ReadTrConfig { path: String },
    /// Live audio of the calls `filters` wants ([`ListenFilter::wanted`]; none: every call).
    /// `voice`: also digital calls' vocoder frames ([`ToClient::Voice`]); `audio: false`:
    /// those alone, without the audio.
    Listen {
        on: bool,
        #[serde(default)]
        filters: Vec<ListenFilter>,
        #[serde(default)]
        voice: bool,
        #[serde(default = "crate::config::yes")]
        audio: bool,
        /// `"opus"`: the audio as Opus ([`Frame::Opus`]) when the recorder
        /// advertises [`Capability::AudioOpus`]. Anything else, or none: PCM ([`Frame::Pcm`]).
        /// A text, not a list of what's known, so a codec a recorder has not heard of
        /// is PCM and not an error.
        #[serde(default)]
        codec: Option<String>,
    },
    UnlockKeys { source: String, password: String },
    LockKeys { source: String },
    ChannelFile { index: usize, path: String },
    SurveyStart(Body),
    SurveyListen { freq_hz: f64 },
    SurveyRescan,
    SurveyStop,
    /// Dismiss the found signal at `freq_hz`, or (`ignore` false) take that back.
    FoundIgnore { freq_hz: f64, ignore: bool },
    /// Tune a radio's gain by what its systems decode, while recording
    /// ([`crate::tune`]): each candidate is set on the radio as a trial, not
    /// saved; at the end it goes back, or, with `apply`, the best is saved.
    TuneGain(crate::tune::TuneRequest),
    /// Stop tuning: the radio goes back as it was.
    TuneStop,
    /// System `system` (a trunked or conventional system's id) switched on or off
    /// (`enabled`), as Setup's **Record** switch: saved, and while recording it acts at once, the
    /// others recording on. Off: its calls end and are saved and its channels close; its radios
    /// stay open. On: it starts again when it's part of this recording (else at the next Start:
    /// the restart banner says so).
    SetSystemEnabled { system: trunk_core::trunk::SystemId, enabled: bool },
    /// System `system`'s share with the directory failed (`status.systems[].share.state` `error`): try it
    /// again now, not when its wait is over. One that isn't failing isn't sent sooner.
    ShareNow { system: trunk_core::trunk::SystemId },
    /// Release the run's source numbered `source` while recording: its radio is closed (to swap or look at
    /// it) and the other sources record on. Not saved: Stop or the next Start takes it back.
    ReleaseRadio { source: trunk_core::trunk::SourceId },
    /// Open a released radio again, at the centre and gain it had.
    ResumeRadio { source: trunk_core::trunk::SourceId },
    /// Who is licensed on `signals` within `radius_m` of the location the
    /// user gave (sent to trunkrecorder.pro): answered with `licenseResult`.
    LicenseQuery { id: u64, lat: f64, lon: f64, radius_m: f64, signals: Vec<crate::licenses::Signal> },
    /// Who holds these call signs (heard on the air; sent to
    /// trunkrecorder.pro, no location): answered with `callSignResult`.
    CallSignQuery { id: u64, call_signs: Vec<String> },
    /// Sign in to RadioReference with the user's own premium login (and an app key, for a
    /// build without one): checked with RadioReference, then kept (never sent back).
    RadioReferenceSignIn {
        id: u64,
        username: String,
        password: String,
        #[serde(default)]
        app_key: String,
    },
    /// Forget the RadioReference login.
    RadioReferenceSignOut { id: u64 },
    /// The RadioReference systems with System ID `sys_id` (P25's, SmartNet's; sent to
    /// RadioReference): answered with `radioReferenceFound`.
    RadioReferenceFind { id: u64, sys_id: u16 },
    /// Link system `system` to RadioReference system `sid`, and take its
    /// talkgroups (merged: what's typed in or loaded stays) and its sites' names (those
    /// without one given) now.
    RadioReferenceUpdate { id: u64, system: trunk_core::trunk::SystemId, sid: u32 },
    /// What [`Command::RadioReferenceUpdate`] would do, nothing linked or kept: answered with
    /// `radioReferencePreview`. An update within a few minutes takes what this one showed.
    RadioReferencePreview { id: u64, system: trunk_core::trunk::SystemId, sid: u32 },
    /// Link conventional system `system` to RadioReference subcategories
    /// `subcats` (a county's or agency's), and add their channels now (those it has already
    /// stay as they are).
    RadioReferenceChannels { id: u64, system: trunk_core::trunk::SystemId, subcats: Vec<u32> },
    /// RadioReference system `sid` as it has it (its kind, System IDs, sites, talkgroups), to
    /// add it: answered with `radioReferenceSystem`.
    RadioReferenceSystem { id: u64, sid: u32 },
    ProfileSource(Body),
    Plugins,
    AddPlugin { path: String },
    RemovePlugin { id: String },
    Interfaces,
    /// A store's list; `refresh` fetches it again now.
    Store { kind: StoreKind, #[serde(default)] refresh: bool },
    /// Install (or update) from a store, or from a GitHub release.
    Install { kind: StoreKind, #[serde(flatten)] what: Install },
    AddInterface { path: String },
    RemoveInterface { id: String },
    Subscribe { topics: Vec<String> },
    StatsQuery(StatsQuery),
    RadioQuery(Body),
    /// Recorded calls ([`CallsQuery`]), answered with `callsResult` `id`.
    CallsQuery {
        #[serde(default)]
        id: Value,
        #[serde(flatten)]
        query: CallsQuery,
    },
    /// Press plugin `plugin`'s button `action` on `value` (the settings
    /// object it's on, as edited): answered with `pluginActionResult` `id`
    /// once the plugin says how it went.
    PluginAction { id: u64, plugin: String, action: String, #[serde(default)] value: Value },
    /// The radios' captures on disk: answered with `iqCaptures` `id`.
    IqCaptures { id: u64 },
    /// Record `what` (every radio, by default) to files, nothing sent
    /// anywhere: for `seconds` (the next call: as long as it is), showing a
    /// problem (`problem`) or a recording working well. Answered with `iqCaptures` `id`.
    IqCaptureStart { id: u64, seconds: u32, #[serde(default)] note: String, #[serde(default)] what: CaptureWhat, #[serde(default)] problem: bool },
    /// Give up a capture asked for that's still waiting or running (`key`, as `iqCaptures` lists it): answered with `iqCaptures` `id`.
    IqCaptureCancel { id: u64, key: u64 },
    /// What capture `name` would publish: answered with `iqCaptureReview` `id`.
    IqCaptureReview { id: u64, name: String },
    /// Send capture `name`, reviewed, to the public corpus: answered with `iqCaptures` `id`.
    IqCaptureSend { id: u64, name: String },
    /// Withdraw capture `name` from the corpus: answered with `iqCaptures` `id`.
    IqCaptureWithdraw { id: u64, name: String },
    /// Whether capture rule `rule` could run: answered with `iqRuleChecked` `id`.
    IqRuleCheck { id: u64, rule: Value },
    /// Delete capture `name`: answered with `iqCaptures` `id`.
    IqCaptureDelete { id: u64, name: String },
    /// What the store keeps of each system: answered with `dataSummary` `id`.
    DataSummary { id: u64 },
    /// Delete `kinds` of system `system`'s data (its id; none: every
    /// system's) from the store, and from what the recorder holds of it:
    /// answered with `dataDeleted` `id`.
    DeleteData { id: u64, kinds: Vec<DataKind>, #[serde(default)] system: Option<u32> },
    /// Give the space deleted data left in the store back to the disk:
    /// answered with `dataCompacted` `id`.
    CompactData { id: u64 },
    /// A new user `name` with `access` and an access token, put in the
    /// config (the token's secret's hash): answered with `tokenCreated` `id`,
    /// the secret in it.
    CreateToken { id: u64, name: String, access: ApiAccess },
    /// Install the latest release of the recorder itself and start again on it, saving the calls
    /// in progress first: told as it goes with `update`. It names no version and no address: the
    /// recorder installs the latest of the repository its own build came from, or nothing. Sent
    /// again at [`UpdateStage::Ready`]: go on, knowing what that said.
    InstallUpdate,
    Quit,
}

impl Command {
    /// Every command's `type`.
    pub const TYPES: &'static [&'static str] = <Self as strum::VariantNames>::VARIANTS;

    /// Its `type`.
    pub fn kind(&self) -> &'static str {
        self.into()
    }

    /// Read a command (JSON text). `Err`: what to say back.
    pub fn parse(text: &str) -> Result<Command, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("Not JSON: {e}"))?;
        let ty = v["type"].as_str().unwrap_or("").to_string();
        serde_json::from_value(v).map_err(|e| format!("Bad \"{ty}\" command: {e}"))
    }

    /// The access it takes to send it (a connection may when its access is
    /// at least this): listen for looking, control for everything else, so a
    /// new command needs control until it's listed here. (A role per system
    /// would widen this: `SetTalkgroup(s)` and `SetUnitName(s)` carry theirs.)
    pub fn needs(&self) -> ApiAccess {
        match self {
            Command::Subscribe { .. } | Command::StatsQuery(_) | Command::RadioQuery(_) | Command::CallsQuery { .. } | Command::Listen { .. } => ApiAccess::Listen,
            _ => ApiAccess::Control,
        }
    }
}

/// One of what a `listen` wants: a system's calls (by its id; whichever of its sites a call
/// plays from) and / or one of its talkgroups'. Neither: every call.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct ListenFilter {
    #[serde(default)]
    pub system: Option<SystemId>,
    #[serde(default)]
    pub talkgroup: Option<u32>,
}

impl ListenFilter {
    /// Whether a call of talkgroup `tg` of the system `system` is what this wants.
    pub fn matches(&self, system: SystemId, tg: u32) -> bool {
        self.system.is_none_or(|s| s == system) && self.talkgroup.is_none_or(|t| t == tg)
    }

    /// Whether a `listen` of `filters` wants a call of talkgroup `tg` of the system `system`:
    /// any of them matches it, or there are none (every call).
    pub fn wanted(filters: &[ListenFilter], system: SystemId, tg: u32) -> bool {
        filters.is_empty() || filters.iter().any(|f| f.matches(system, tg))
    }
}

/// The spans a `statsQuery`'s `range` names: its key, what a page calls it, and how far back it
/// reaches, s. The one table: the page's (`web/src/spans.gen.ts`) is written from it.
pub const SPANS: [(&str, &str, i64); 8] = [
    ("10m", "10 min", 600),
    ("1h", "1 h", 3600),
    ("6h", "6 h", 6 * 3600),
    ("24h", "24 h", 86400),
    ("7d", "7 days", 7 * 86400),
    ("30d", "30 days", 30 * 86400),
    ("90d", "90 days", 90 * 86400),
    ("1y", "1 year", 365 * 86400),
];

/// The page's table of spans (`web/src/spans.gen.ts`), from [`SPANS`].
#[cfg(test)]
fn spans_ts() -> String {
    let rows: String = SPANS.iter().map(|(k, label, s)| format!("  \"{k}\": {{ label: \"{label}\", s: {s} }},\n")).collect();
    format!("// Written from the recorder's table (trunk-app protocol.rs, SPANS): don't edit.\n// `TRP_WRITE=1 cargo test -p trunk-app the_webs_spans_are_these` writes it again.\n\nimport type {{ StatsRange }} from \"./protocol.ts\";\n\n/** Each span a chart may show (`statsQuery`'s `range`): what it is called, and how far back it reaches, s. */\nexport const SPANS: Record<StatsRange, {{ label: string; s: number }}> = {{\n{rows}}};\n")
}

/// `statsQuery`: the history of `series` (names, or prefixes ending in `*`)
/// over `range` back from now, or `from`–`to` (Unix s), in about `points` points.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct StatsQuery {
    pub id: Value,
    pub series: Vec<String>,
    pub range: Option<String>,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub points: usize,
}

impl StatsQuery {
    /// Its span, (from, to) Unix s, at `now`.
    pub fn span(&self, now: i64) -> (i64, i64) {
        // (A span not in the table: an hour.)
        let back = SPANS.iter().find(|x| Some(x.0) == self.range.as_deref()).map_or(3600, |x| x.2);
        let to = self.to.unwrap_or(now);
        (self.from.unwrap_or(to - back), to)
    }

    /// The series patterns it asks for (at most 200).
    pub fn patterns(&self) -> Vec<String> {
        self.series.iter().take(200).cloned().collect()
    }

    /// Its answer from `history` (`loading`: its files are still being read).
    pub fn answer(&self, history: &crate::stats::History, now: i64, loading: bool, since: Option<i64>) -> ToClient {
        let (from, to) = self.span(now);
        self.result(from, to, loading, since, history.query(&self.patterns(), from, to, self.points))
    }

    /// Its answer: `series` ([`crate::stats::Span::answer`]) from `from` to `to`; `since`: how far back
    /// the history goes (Unix s, any series; none: nothing yet), which spans are worth offering.
    pub fn result(&self, from: i64, to: i64, loading: bool, since: Option<i64>, series: serde_json::Map<String, Value>) -> ToClient {
        ToClient::StatsResult(body(serde_json::json!({ "id": self.id, "from": from, "to": to, "loading": loading, "since": since, "series": series })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_its_type_and_its_fields() {
        let m = ToClient::UnitAlias { system: "dcfd".into(), unit: 7, alias: "E1".into() };
        assert_eq!(m.to_json(), r#"{"type":"unitAlias","system":"dcfd","unit":7,"alias":"E1"}"#);
        let m = ToClient::MdcUnits { system: "conv".into(), units: vec![1795, 7187] };
        assert_eq!(m.to_json(), r#"{"type":"mdcUnits","system":"conv","units":[1795,7187]}"#);
        let s = ToClient::Spectrum { source: 1, center_hz: 2.0, rate_hz: 3.0, bins: vec![] };
        assert_eq!(s.to_json(), r#"{"type":"spectrum","source":1,"centerHz":2.0,"rateHz":3.0,"bins":[]}"#);
        // A body's own "type" never doubles the message's.
        let d = ToClient::Dir(body(serde_json::json!({ "type": "dir", "path": "/" })));
        assert_eq!(d.to_json(), r#"{"type":"dir","path":"/"}"#);
        assert_eq!((d.kind(), d.audience()), ("dir", Audience::Everyone));
        assert_eq!(ToClient::Keys { sources: Value::Null }.audience(), Audience::Control);
    }

    /// A new token's secret is in its answer, and nowhere `Debug` reaches.
    #[test]
    fn a_secret_is_sent_but_never_shown() {
        let m = ToClient::TokenCreated { id: 1, name: "wall".into(), secret: Some(Secret::new("trp_0123abcd".into())), error: None };
        assert_eq!(m.to_json(), r#"{"type":"tokenCreated","id":1,"name":"wall","secret":"trp_0123abcd"}"#);
        assert!(!format!("{m:?}").contains("0123abcd"), "{m:?}");
    }

    #[test]
    fn commands_are_read_strictly_and_listen_may_only_look() {
        let c = Command::parse(r#"{"type":"listen","on":true}"#).unwrap();
        assert!(matches!(&c, Command::Listen { on: true, filters, voice: false, audio: true, codec: None } if filters.is_empty()) && c.needs() == ApiAccess::Listen);
        let c = Command::parse(r#"{"type":"listen","on":true,"voice":true,"audio":false}"#).unwrap();
        assert!(matches!(&c, Command::Listen { on: true, voice: true, audio: false, .. }) && c.needs() == ApiAccess::Listen);
        // Several at once, as Opus; a codec nobody here knows is read, and is PCM when it's acted on.
        let c = Command::parse(r#"{"type":"listen","on":true,"filters":[{"system":3,"talkgroup":101},{"system":5}],"codec":"opus"}"#).unwrap();
        let Command::Listen { filters, codec, .. } = c else { panic!() };
        assert_eq!(codec.as_deref(), Some("opus"));
        assert_eq!(filters, vec![ListenFilter { system: Some(SystemId(3)), talkgroup: Some(101) }, ListenFilter { system: Some(SystemId(5)), talkgroup: None }]);
        let w = |s, tg| ListenFilter::wanted(&filters, SystemId(s), tg);
        assert!(w(3, 101) && !w(3, 102) && w(5, 7) && !w(8, 101));
        assert!(ListenFilter::wanted(&[], SystemId(8), 7), "none: every call");
        assert!(Command::parse(r#"{"type":"listen","on":true,"filters":[{"system":"dcfd"}]}"#).is_err(), "a system is named by its id");
        let Command::Listen { codec, .. } = Command::parse(r#"{"type":"listen","on":true,"codec":"flac2"}"#).unwrap() else { panic!() };
        assert_eq!(codec.as_deref(), Some("flac2"));
        assert!(matches!(Command::parse(r#"{"type":"install","kind":"plugin","repository":"a/b"}"#), Ok(Command::Install { kind: StoreKind::Plugin, what: Install::Release { tag: None, .. } })));
        assert!(matches!(Command::parse(r#"{"type":"install","kind":"interface","id":"trunkamp"}"#), Ok(Command::Install { kind: StoreKind::Interface, what: Install::Listed { .. } })));
        let e = Command::parse(r#"{"type":"channelFile","index":0}"#).err().unwrap();
        assert!(e.contains("channelFile") && e.contains("path"), "{e}");
        assert!(Command::parse(r#"{"type":"nope"}"#).is_err());
        let c = Command::parse(r#"{"type":"setConfig","config":{},"version":1}"#).unwrap();
        assert!(c.needs() == ApiAccess::Control && c.kind() == "setConfig");
        let c = Command::parse(r#"{"type":"createToken","id":1,"name":"wall","access":"listen"}"#).unwrap();
        assert!(matches!(&c, Command::CreateToken { access: ApiAccess::Listen, .. }) && c.needs() == ApiAccess::Control, "making a listen user still takes control");
        let q = match Command::parse(r#"{"type":"statsQuery","id":3,"series":["a"],"range":"10m"}"#).unwrap() {
            Command::StatsQuery(q) => q,
            _ => panic!(),
        };
        assert_eq!(q.span(1000), (400, 1000));
    }

    /// The page's spans are the recorder's (`TRP_WRITE=1` writes them), and a span it doesn't name is an hour.
    #[test]
    fn the_webs_spans_are_these() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/src/spans.gen.ts");
        let ts = spans_ts();
        if std::env::var_os("TRP_WRITE").is_some() {
            std::fs::write(&path, &ts).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), ts, "web/src/spans.gen.ts is out of date: TRP_WRITE=1 cargo test -p trunk-app the_webs_spans_are_these");
        let q = |range: Option<&str>| StatsQuery { range: range.map(String::from), ..Default::default() };
        assert_eq!(q(Some("7d")).span(1_000_000), (1_000_000 - 7 * 86400, 1_000_000));
        assert_eq!((q(None).span(10_000), q(Some("2w")).span(10_000)), ((6400, 10_000), (6400, 10_000)));
    }

    #[test]
    fn a_capture_says_what_it_is_of() {
        let what = |j: &str| match Command::parse(j).unwrap() {
            Command::IqCaptureStart { what, problem, .. } => (what, problem),
            _ => panic!(),
        };
        assert_eq!(what(r#"{"type":"iqCaptureStart","id":1,"seconds":60}"#), (CaptureWhat::Radios { source: None }, false), "every radio, as it always was");
        assert_eq!(what(r#"{"type":"iqCaptureStart","id":1,"seconds":60,"what":{"kind":"radios","source":1}}"#).0, CaptureWhat::Radios { source: Some(trunk_core::trunk::SourceId(1)) }, "one radio, by its id");
        assert_eq!(what(r#"{"type":"iqCaptureStart","id":1,"seconds":30,"problem":true,"what":{"kind":"control","site":2}}"#), (CaptureWhat::Control { site: 2 }, true));
        assert_eq!(what(r#"{"type":"iqCaptureStart","id":1,"seconds":0,"what":{"kind":"call","system":"dcfd","talkgroup":101}}"#).0, CaptureWhat::Call { system: "dcfd".into(), talkgroup: Some(101) });
        assert_eq!(Command::parse(r#"{"type":"iqCaptureCancel","id":1,"key":3}"#).unwrap().needs(), ApiAccess::Control);
    }

    /// An error says whether it's of a save that failed (and says nothing when it isn't).
    #[test]
    fn an_error_says_whether_a_save_failed() {
        assert_eq!(ToClient::error("x").to_value(), serde_json::json!({ "type": "error", "message": "x" }));
        assert_eq!(ToClient::save_error("x").to_value(), serde_json::json!({ "type": "error", "message": "x", "save": true }));
    }

    /// Who hears each message, decided for every one: control access alone
    /// for plugin and interface management and key containers; everyone else
    /// (a View user too) the rest, each reviewed for what it carries (the
    /// config goes out as only what a View user's pages show: `trunk-pro`'s
    /// `listen_config`;
    /// answers to commands go to whoever sent them, and those that need
    /// control are refused to the rest). A message that's new fails this test
    /// until it's decided here.
    #[test]
    fn every_message_has_a_decided_audience() {
        let control = [
            ToClient::Plugins(Body::new()),
            ToClient::PluginRuntime { id: "x".into(), runtime: Value::Null },
            ToClient::Interfaces(Body::new()),
            ToClient::Store { kind: StoreKind::Plugin, list: Body::new() },
            ToClient::InstallProgress { kind: StoreKind::Plugin, key: "x".into(), id: "x".into(), stage: "done", message: None },
            ToClient::Update(Default::default()),
            ToClient::Keys { sources: Value::Null },
            ToClient::RadioReference(Default::default()),
            ToClient::Tune(Default::default()),
            ToClient::Reach(Body::new()),
            ToClient::Radios { radios: Vec::new(), drivers: Drivers::default() },
        ];
        for m in &control {
            assert_eq!(m.audience(), Audience::Control, "{}", m.kind());
        }
        let everyone = [
            "hello", "history", "units", "state", "config", "configSaved", "talkgroups", "talkgroupEdited", "unitNames", "unitNameEdited", "status", "voice", "unitEvent", "spectrum", "log", "concluded", "callDropped", "callFiles", "product",
            "unitAlias", "mdcUnits", "heard", "found", "survey", "surveySpectrum", "licenseResult", "callSignResult", "radioReferenceFound", "radioReferenceDone", "radioReferenceSystem", "radioReferencePreview", "sourceProfile", "dir", "trConfig", "error", "notice", "pluginActionResult", "stats", "host", "rfDetail",
            "decodeDetail", "monitorEvent", "subscribed", "statsResult", "radioResult", "callsResult", "dataSummary", "iqCaptures", "iqCaptureReview", "iqRuleChecked", "dataDeleted", "dataCompacted", "tokenCreated",
        ];
        let mut decided: Vec<&str> = control.iter().map(ToClient::kind).chain(everyone).collect();
        decided.sort();
        let mut all = ToClient::TYPES.to_vec();
        all.sort();
        assert_eq!(decided, all, "every message, once: a new one needs deciding here");
        assert_eq!(ToClient::notice("x").audience(), Audience::Everyone);
    }
}
