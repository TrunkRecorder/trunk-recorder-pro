//! Trunk Recorder Pro in the browser. Exposes to the engine worker
//! (web/src/web/engine.worker.ts):
//!
//! * [`WebSession`] — the shared recording session (trunk-app): feed it u8
//!   IQ, poll it for interface messages, live audio and call files.
//! * [`WebRtl`] — an RTL-SDR dongle over WebUSB (rtlsdr-nusb on nusb's WebUSB
//!   backend; works in a worker once the page has been granted the device).
//! * [`WebSurvey`] — the first-run survey (trunk-app): it asks for retunes,
//!   takes u8 IQ, and reports `survey` / `surveySpectrum` messages.
//! * [`WebProfiler`] — a source's roll-off for Setup: takes u8 IQ, answers
//!   with a `sourceProfile` message.
//!
//! And to the page (both builds'): the config's rules ([`rules`]).
//!
//! Build: `cargo build -p trunk-web --target wasm32-unknown-unknown --profile
//! dist` with `-C target-feature=+simd128`, then `wasm-bindgen --target web`
//! (see web/package.json `build:wasm`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use js_sys::{Array, Object, Reflect, Uint8Array};
use rtlsdr_nusb::{Device, GainConfig, RawIq, RxStream};
use trunk_app::survey::{Request, SurveySession};
use trunk_app::stats::{History, Shared, Topics};
use trunk_app::{Config, Output, Session};
use trunk_core::survey::Command;
use wasm_bindgen::prelude::*;

pub mod rules;

thread_local! {
    /// What outlives a recording or a scan here, as the desktop app's: the page's one of each feeds it.
    static SHARED: Arc<Shared> = Shared::new();
}

fn shared() -> Arc<Shared> {
    SHARED.with(Arc::clone)
}

/// The config is now `config`: whether signals are found while recording, and which frequencies are set up ([`Shared::set_finding`]).
#[wasm_bindgen]
pub fn follow_config(config: &str) {
    if let Ok(c) = serde_json::from_str(config) {
        shared().set_finding(&c);
    }
}

/// The heard codes and the signals found kept by earlier visits (what [`unsaved_lists`] gave). Once, before anything runs.
#[wasm_bindgen]
pub fn load_lists(heard: &str, found: &str) {
    shared().load_lists(heard, found);
}

/// Their messages, whole: JSON `[message]`. `changed`: only those with news since last asked.
#[wasm_bindgen]
pub fn lists(changed: bool) -> String {
    let s = shared();
    let all: Vec<serde_json::Value> = if changed { s.changed_lists().map(|m| m.to_value()).collect() } else { s.lists().iter().map(|m| m.to_value()).collect() };
    serde_json::Value::Array(all).to_string()
}

/// Those with news to keep since last asked, as [`WebSession::due`] gives them.
#[wasm_bindgen]
pub fn unsaved_lists() -> String {
    let items = shared().unsaved_lists().into_iter().filter_map(|saved| {
        let kind = saved.kind().as_str();
        match saved {
            trunk_app::saving::Saved::Heard(t) | trunk_app::saving::Saved::Found(t) => Some(serde_json::json!({ "kind": kind, "name": "", "text": t })),
            _ => None,
        }
    });
    serde_json::Value::Array(items.collect()).to_string()
}

/// How often they're kept while a scan goes on, ms ([`trunk_app::saving::SCAN_MS`]).
#[wasm_bindgen]
pub fn scan_saved_every_ms() -> f64 {
    trunk_app::saving::SCAN_MS
}

/// Dismiss the found signal at `freq_hz`, or (`ignore` false) take that back. False: none there.
#[wasm_bindgen]
pub fn found_ignore(freq_hz: f64, ignore: bool) -> bool {
    shared().found.lock().unwrap().ignore(freq_hz, ignore)
}

fn local_offset(t: i64) -> i32 {
    let d = js_sys::Date::new(&JsValue::from_f64(t as f64 * 1000.0));
    -(d.get_timezone_offset() as i32) * 60
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = console, js_name = error)]
    fn console_error(s: &str);
    #[wasm_bindgen(js_name = setTimeout)]
    fn set_timeout(f: &js_sys::Function, ms: i32);
}

/// A panic aborts as "unreachable"; say what it was first.
#[wasm_bindgen(start)]
fn start() {
    std::panic::set_hook(Box::new(|info| console_error(&format!("trunk-web panicked: {info}"))));
}

async fn sleep_ms(ms: i32) {
    let p = js_sys::Promise::new(&mut |resolve, _| set_timeout(&resolve, ms));
    let _ = wasm_bindgen_futures::JsFuture::from(p).await;
}

fn set(o: &Object, k: &str, v: impl Into<JsValue>) {
    let _ = Reflect::set(o, &JsValue::from_str(k), &v.into());
}

/// `history`: where the session's minutes go (the dashboard's charts).
fn to_js(out: &mut Vec<Output>, history: &mut History) -> Array {
    let a = Array::new();
    for o in out.drain(..) {
        let obj = Object::new();
        match o {
            // (No plugins in the browser; none are asked for. Nor signal taps: nowhere to save them.)
            Output::Plugin(_) | Output::Log(_) | Output::Tap { .. } => continue,
            // (Capture rules are the desktop app's.)
            Output::Fact { .. } => {}
            Output::Rollup(r) => {
                history.insert(&r);
                continue;
            }
            // The worker puts it in the config ([`learn_call_sign`]).
            Output::CallSign { short_name, freq_hz, call_sign } => {
                set(&obj, "t", "callSign");
                set(&obj, "shortName", short_name);
                set(&obj, "freqHz", freq_hz);
                set(&obj, "callSign", call_sign);
            }
            // The worker sends it to the directory, then says how it went ([`WebSession::share_done`]).
            Output::Share { short_name, observation, site_names } => {
                set(&obj, "t", "share");
                set(&obj, "shortName", short_name);
                set(&obj, "json", observation.to_string());
                set(&obj, "siteNames", serde_json::to_string(&site_names).unwrap_or_default());
            }
            // (One page, which asked for its topics.)
            Output::Message(m) | Output::Topic { msg: m, .. } => {
                set(&obj, "t", "text");
                set(&obj, "json", m.to_json());
            }
            Output::Audio { system, audio, .. } => {
                set(&obj, "t", "audio");
                set(&obj, "systemId", system.0);
                set(&obj, "tg", audio.talkgroup);
                set(&obj, "frame", Uint8Array::from(trunk_app::session::audio_frame(&audio).as_slice()));
            }
            // (No frame capture in the browser: the setting is desktop-only.)
            Output::File { rel, wav, record, .. } => {
                set(&obj, "t", "file");
                set(&obj, "wav", Uint8Array::from(wav.as_slice()));
                set(&obj, "json", record.to_json());
                set(&obj, "entry", trunk_app::session::call_entry(&rel, &record).to_string());
                set(&obj, "rel", rel);
            }
        }
        a.push(&obj);
    }
    a
}

#[wasm_bindgen]
pub struct WebSession {
    s: Session,
    out: Vec<Output>,
    /// This session's minutes (the browser keeps no files of them).
    history: History,
}

impl WebSession {
    /// The outputs for the page. (A call's file is stored by the page as it's given: saved, as the session counts it.)
    fn hand_over(&mut self) -> Array {
        for o in &self.out {
            if let Output::File { call, wav, rel, record, .. } = o {
                self.s.saved(call, record.call_num, rel, wav.len() as u64);
            }
        }
        to_js(&mut self.out, &mut self.history)
    }
}

#[wasm_bindgen]
impl WebSession {
    /// `config_json`: the interface's Config. `names_json`: each system's names, `{shortName: {talkgroups, unitNames}}`.
    /// `bandplans_json`: `{key: plan}` (a site's key: [`trunk_app::session::bandplan_key`]) saved from a previous run
    /// ([`WebSession::due`]).
    #[wasm_bindgen(constructor)]
    pub fn new(config_json: &str, names_json: &str, epoch_ms: f64, bandplans_json: Option<String>) -> Result<WebSession, JsError> {
        let cfg = Config::from_json(config_json).map_err(|e| JsError::new(&format!("config: {e}")))?;
        // (The page keeps names by short name; the session, by id.)
        let by_name: std::collections::BTreeMap<String, trunk_app::config::SystemNames> = serde_json::from_str(names_json).unwrap_or_default();
        let names: trunk_app::config::NameLists = by_name.into_iter().filter_map(|(n, v)| Some((cfg.id_of(&n)?, v))).collect();
        let plans: serde_json::Map<String, serde_json::Value> = bandplans_json.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
        let plan = |name: &str| plans.get(name).and_then(|v| v.as_str()).map(str::to_string);
        let s = Session::on(shared(), cfg, &names, epoch_ms, &plan, local_offset).map_err(|e| JsError::new(&e))?;
        Ok(WebSession { s, out: Vec::new(), history: History::default() })
    }
    /// What the page watches: JSON `["spectrum:0", "log", …]`.
    pub fn set_topics(&mut self, topics_json: &str) {
        let t: Vec<String> = serde_json::from_str(topics_json).unwrap_or_default();
        self.s.set_topics(Topics::new(t));
    }
    /// A `statsQuery` (JSON) → its `statsResult` (JSON), from this session's minutes.
    pub fn stats_query(&self, query_json: &str) -> String {
        let q: trunk_app::protocol::StatsQuery = serde_json::from_str(query_json).unwrap_or_default();
        q.answer(&self.history, (js_sys::Date::now() / 1000.0) as i64, false, self.history.first()).to_json()
    }
    /// A `radioQuery` (JSON) → its `radioResult` (JSON).
    pub fn radio_query(&self, query_json: &str) -> String {
        let q: serde_json::Value = serde_json::from_str(query_json).unwrap_or_default();
        self.s.shared().radio_query(&q, (js_sys::Date::now() / 1000.0) as i64).to_json()
    }
    /// A system's talkgroups changed (JSON `[Talkgroup]`): calls from now on go by them.
    pub fn set_talkgroups(&mut self, short_name: &str, talkgroups_json: &str) {
        let rows: Vec<trunk_core::trunk::TalkgroupRow> = serde_json::from_str(talkgroups_json).unwrap_or_default();
        if let Some(id) = self.s.config().id_of(short_name) {
            self.s.set_talkgroups(id, &rows);
        }
    }
    /// A system's own names for its radios changed (JSON `[UnitName]`): calls from now on are named by them.
    pub fn set_unit_names(&mut self, short_name: &str, unit_names_json: &str) {
        let rows: Vec<trunk_core::trunk::UnitNameRow> = serde_json::from_str(unit_names_json).unwrap_or_default();
        if let Some(id) = self.s.config().id_of(short_name) {
            self.s.set_unit_names(id, &rows);
        }
    }
    /// This browser's directory recorder ID ([`directory_recorder_id`]): shares go under it.
    pub fn set_recorder(&mut self, id: &str) {
        self.s.set_recorder(id);
    }
    /// A system's sharing switched, or its directory link changed: `system_json`, its `System`.
    pub fn set_share(&mut self, system_json: &str) {
        if let Ok(sys) = serde_json::from_str::<trunk_app::config::System>(system_json) {
            self.s.set_share(&sys);
        }
    }
    /// The user asked for system `system`'s share (its id), which failed, to be tried again now.
    pub fn share_now(&mut self, system: u32) {
        self.s.share_now(trunk_core::trunk::SystemId(system));
    }
    /// How system `short_name`'s share went: `error` when it didn't.
    /// `id` and `rev`: the directory's record and version for it (none: taken, not linked); `error`: why not.
    pub fn share_done(&mut self, short_name: &str, now_ms: f64, id: Option<String>, rev: f64, error: Option<String>) {
        let linked = id.map(|id| trunk_app::share::Linked { id, rev: rev.max(0.0) as u64 });
        self.s.share_done(short_name, now_ms, error.map_or(Ok(linked), Err));
    }
    /// What sharing did before ([`WebSession::due`] gave): each directory record's version and last share.
    pub fn load_sharing(&mut self, json: &str) {
        self.s.load_sharing(json);
    }
    /// Preload the radio registry: JSON `{shortName: registry}` (each as [`WebSession::due`] gave it).
    pub fn load_registry(&mut self, json: &str) {
        let m: serde_json::Map<String, serde_json::Value> = serde_json::from_str(json).unwrap_or_default();
        let shared = self.s.shared();
        let mut r = shared.radio.lock().unwrap();
        for (name, v) in m {
            if let (Some(id), Some(text)) = (self.s.config().id_of(&name), v.as_str()) {
                r.load(id, text);
            }
        }
    }
    /// `at_ms`: when the samples arrived, on `poll`'s clock.
    pub fn push(&mut self, source: usize, bytes: &[u8], dropped: f64, at_ms: f64) {
        self.s.push_iq(source, trunk_core::dsp::iq_slice::IqSlice::U8(bytes), dropped as u64, at_ms);
    }
    pub fn add_busy_ms(&mut self, ms: f64) {
        self.s.add_busy_ms(ms);
    }
    pub fn source_error(&mut self, source: usize, error: &str) {
        self.s.source_error(source, error, None);
    }
    /// True when every source has ended.
    pub fn source_ended(&mut self, source: usize) -> bool {
        self.s.source_ended(source)
    }
    pub fn set_want_audio(&mut self, on: bool) {
        self.s.want_audio = on;
    }
    /// Outputs since the last poll: [{t:"text",json}|{t:"audio",system,tg,frame}|{t:"file",rel,wav,json,entry}].
    pub fn poll(&mut self, now_ms: f64) -> Array {
        self.s.poll(now_ms, &mut self.out);
        self.hand_over()
    }
    pub fn finish(&mut self) -> Array {
        self.s.finish(&mut self.out);
        self.hand_over()
    }
    /// Preload talker aliases: JSON `{shortName: csv}` saved from a previous
    /// run ([`WebSession::due`]).
    pub fn load_units(&mut self, units_json: &str) {
        let units: serde_json::Map<String, serde_json::Value> = serde_json::from_str(units_json).unwrap_or_default();
        let cfg = self.s.config().clone();
        self.s.load_units(&|id| cfg.system_ids().find(|(i, _)| *i == id).and_then(|(_, name)| units.get(name)?.as_str()).map(str::to_string));
    }
    /// Start AutoTune sources from the scores [`WebSession::due`] gave on an earlier run.
    pub fn load_tune(&mut self, json: &str) {
        self.s.load_tune(json);
    }
    /// What's due to be kept between runs ([`trunk_app::saving`] says when),
    /// as JSON `[{kind, name, text}]`: `kind` units (`name`: the system),
    /// sharing, bandplan (`name`: the site's key), heard, found, tune or registry
    /// (`name`: the system). `all`: everything that changed (the recording's end).
    pub fn due(&mut self, now_ms: f64, all: bool) -> String {
        use trunk_app::saving::Saved;
        let saved = self.s.due(now_ms, all);
        let shared = self.s.shared();
        let radio = shared.radio.lock().unwrap();
        let items: Vec<serde_json::Value> = saved
            .into_iter()
            .filter_map(|saved| {
                let kind = saved.kind().as_str();
                // (By short name: the page keeps a system's by that.)
                let name = |id: trunk_core::trunk::SystemId| self.s.short_name(id).to_string();
                let (key, text) = match saved {
                    Saved::Units { csv: t, system } => (name(system), t),
                    Saved::Sharing(t) | Saved::Heard(t) | Saved::Found(t) | Saved::Tune(t) => (String::new(), t),
                    Saved::Bandplan { plan: t, key } => (key, t),
                    // (The browser keeps each system's registry whole: the systems that changed are written.)
                    Saved::Registry { system, .. } => (name(system), serde_json::to_string(&radio.systems.get(&system)?.whole()).ok()?),
                };
                Some(serde_json::json!({ "kind": kind, "name": key, "text": text }))
            })
            .collect();
        serde_json::Value::Array(items).to_string()
    }
    /// Keep the radio registry every `ms` (a tab can be closed without the recording's end).
    pub fn save_registry_every(&mut self, ms: f64) {
        self.s.save_registry_every(ms);
    }
}

/// A call sign heard on the air for `freq_hz` of system `short_name`, into
/// config `config_json`'s FCC licenses ([`Config::learn_call_sign`]): the
/// config (JSON) when it changed, else undefined.
#[wasm_bindgen]
pub fn learn_call_sign(config_json: &str, short_name: &str, freq_hz: f64, call_sign: &str) -> Option<String> {
    let mut cfg = Config::from_json(config_json).ok()?;
    cfg.learn_call_sign(short_name, freq_hz, call_sign).then(|| serde_json::to_string(&cfg).unwrap_or_default())
}

/// config `config_json` with system `short_name` linked to the directory's
/// records, as a share's answer gave them ([`Config::link_shared`]): the
/// config (JSON) when it changed (a first share, a new site), else undefined. `site_names_json`, `site_ids_json`: arrays.
#[wasm_bindgen]
pub fn link_shared(config_json: &str, short_name: &str, id: &str, site_names_json: &str, site_ids_json: &str) -> Option<String> {
    let mut cfg = Config::from_json(config_json).ok()?;
    let names: Vec<String> = serde_json::from_str(site_names_json).ok()?;
    let ids: Vec<String> = serde_json::from_str(site_ids_json).ok()?;
    cfg.link_shared(short_name, id, &names, &ids).then(|| serde_json::to_string(&cfg).unwrap_or_default())
}

/// A new directory recorder ID from 16 random bytes.
#[wasm_bindgen]
pub fn directory_recorder_id(random: &[u8]) -> String {
    let mut b = [0u8; 16];
    for (d, s) in b.iter_mut().zip(random) {
        *d = *s;
    }
    trunk_app::share::recorder_id(&b)
}

/// The bands the survey can scan: JSON [{id, label, loHz, hiHz, defaultOn}].
/// The page of `calls` (JSON: the browser build's call index, as stored
/// calls) that `query` (JSON: `callsQuery`'s fields) asks for, as the desktop
/// app pages its store: the same order, filter and cursor ([`trunk_app::calls`]).
#[wasm_bindgen]
pub fn calls_page(calls: &str, query: &str) -> String {
    use trunk_app::calls::{page_of, CallsQuery, StoredCall};
    let calls: Vec<StoredCall> = serde_json::from_str(calls).unwrap_or_default();
    let q: CallsQuery = serde_json::from_str(query).unwrap_or_default();
    let names: Vec<String> = q.system.iter().cloned().collect();
    serde_json::to_string(&page_of(&calls, &q, &names)).unwrap_or_default()
}

/// The interface API version this recorder's `hello` says ([`trunk_app::protocol::INTERFACE_API`]).
#[wasm_bindgen]
pub fn interface_api() -> u32 {
    trunk_app::protocol::INTERFACE_API
}

#[wasm_bindgen]
pub fn survey_bands() -> String {
    trunk_app::survey::bands_json().to_string()
}

#[wasm_bindgen]
pub struct WebSurvey {
    s: SurveySession,
    out: Vec<Output>,
}

#[wasm_bindgen]
impl WebSurvey {
    /// `request_json`: {source, bands, findGain}.
    #[wasm_bindgen(constructor)]
    pub fn new(config_json: &str, request_json: &str) -> Result<WebSurvey, JsError> {
        let cfg = Config::from_json(config_json).map_err(|e| JsError::new(&format!("config: {e}")))?;
        let req: serde_json::Value = serde_json::from_str(request_json).map_err(|e| JsError::new(&e.to_string()))?;
        let s = SurveySession::on(shared(), &cfg, &Request::from_json(&req)).map_err(|e| JsError::new(&e))?;
        Ok(WebSurvey { s, out: Vec::new() })
    }
    /// What the radio should do next: {tune: Hz} | {gain: dB} | undefined.
    pub fn command(&mut self) -> JsValue {
        match self.s.command() {
            None => JsValue::UNDEFINED,
            Some(c) => {
                let o = Object::new();
                match c {
                    Command::Tune(hz) => set(&o, "tune", hz),
                    Command::Gain(db) => set(&o, "gain", db),
                }
                o.into()
            }
        }
    }
    /// The radio applied the last command and is centred on `center_hz`.
    pub fn tuned(&mut self, center_hz: f64) {
        self.s.survey().tuned(center_hz);
    }
    pub fn push(&mut self, bytes: &[u8]) {
        self.s.survey().push_iq(trunk_core::dsp::iq_slice::IqSlice::U8(bytes));
    }
    pub fn listen(&mut self, freq_hz: f64) {
        self.s.survey().listen(freq_hz);
    }
    pub fn rescan(&mut self) {
        self.s.rescan();
    }
    /// It's over: the last messages, as [`WebSurvey::poll`]'s; what it found is kept ([`unsaved_lists`]).
    pub fn end(&mut self, now_ms: f64) -> Array {
        self.s.end(now_ms, &mut self.out);
        to_js(&mut self.out, &mut History::new(2))
    }
    /// The input ended (a capture file).
    pub fn finish(&mut self) {
        self.s.survey().finish();
    }
    pub fn source_error(&mut self, error: &str) {
        self.s.source_error(error);
    }
    /// Messages since the last poll: [{t:"text", json}]. `now_ms`: Unix ms.
    pub fn poll(&mut self, now_ms: f64) -> Array {
        self.s.poll(now_ms, &mut self.out);
        to_js(&mut self.out, &mut History::new(2))
    }
}

/// How a source's band rolls off at its edges (`profileSource`).
#[wasm_bindgen]
pub struct WebProfiler {
    p: trunk_core::dsp::rolloff::Profiler,
    source: usize,
    center_hz: f64,
}

#[wasm_bindgen]
impl WebProfiler {
    #[wasm_bindgen(constructor)]
    pub fn new(source: usize, center_hz: f64, rate_hz: f64) -> WebProfiler {
        WebProfiler { p: trunk_core::dsp::rolloff::Profiler::new(rate_hz, trunk_app::profile::SECONDS), source, center_hz }
    }
    pub fn push(&mut self, bytes: &[u8]) {
        self.p.push_iq(trunk_core::dsp::iq_slice::IqSlice::U8(bytes));
    }
    pub fn done(&self) -> bool {
        self.p.done()
    }
    /// The `sourceProfile` message (JSON), or its error if nothing was seen.
    pub fn result(&self) -> String {
        match self.p.result() {
            Some(r) => trunk_app::profile::json(self.source, self.center_hz, &r),
            None => trunk_app::profile::error_json(self.source, "The source ended before anything could be seen."),
        }
        .to_string()
    }
}

/// The driver keeps this many USB transfers in flight.
const IN_FLIGHT: usize = 8;

struct Rtl {
    dev: Device<RawIq>,
    rx: RxStream<RawIq>,
    /// Blocks still to drop after a retune: queued before it.
    stale: usize,
}

/// An RTL-SDR over WebUSB. Methods return promises; call them one at a time.
#[wasm_bindgen]
pub struct WebRtl {
    inner: Rc<RefCell<Option<Rtl>>>,
    /// Set by `close`: a pending `next` hands the device back at its next block.
    closing: Rc<Cell<bool>>,
}

fn err(e: impl std::fmt::Display) -> JsValue {
    JsError::new(&e.to_string()).into()
}

#[wasm_bindgen]
impl WebRtl {
    /// Dongles this page has been granted, in the driver's order: JSON, the `radios` message's list
    /// ([`trunk_app::protocol::FoundRadio::rtl`]).
    pub async fn devices() -> Result<String, JsValue> {
        let list = Device::list().await.map_err(err)?;
        serde_json::to_string(&list.into_iter().map(|d| trunk_app::protocol::FoundRadio::rtl(d.serial, d.product)).collect::<Vec<_>>()).map_err(err)
    }

    /// Open the dongle source `source` of `config` takes among those granted
    /// ([`trunk_app::config::Takes`]: the first of them that opens), tune and start streaming.
    pub async fn open(config: String, source: u32, center_hz: f64, rate_hz: u32, gain_db: Option<f32>, ppm: i32) -> Result<WebRtl, JsValue> {
        let cfg = rules::read(&config).map_err(err)?;
        let src = cfg.sources.get(source as usize).ok_or_else(|| err("No such source."))?;
        let takes = cfg.takes(Some(source as usize), src);
        let found = Device::list().await.map_err(err)?;
        let ids: Vec<&str> = found.iter().map(|d| d.serial.as_deref().unwrap_or("")).collect();
        let mut last = err(format!("{}: {}", src.title(source as usize), takes.none_left(found.len())));
        let mut opened = None;
        for place in takes.order(&ids) {
            let b = Device::builder().raw_iq().index(place).frequency_hz(center_hz as u64).sample_rate_hz(rate_hz).correction_ppm(ppm);
            match b.gain(gain_db.map_or(GainConfig::Auto, GainConfig::Manual)).open().await {
                Ok(dev) => {
                    opened = Some(dev);
                    break;
                }
                Err(e) if e.kind() == rtlsdr_nusb::ErrorKind::Busy => last = err(e),
                Err(rtlsdr_nusb::Error::UnsupportedTuner) => return Err(err("this dongle's tuner isn't supported in the browser (only R820T / R828D / E4000; not FC0012, FC0013 or FC2580) — the desktop app can use it as a SoapySDR source with driver=rtlsdr")),
                Err(e) => return Err(err(e)),
            }
        }
        let dev = opened.ok_or(last)?;
        let mut rx = dev.rx_stream().map_err(err)?;
        rx.start().await.map_err(err)?;
        Ok(WebRtl { inner: Rc::new(RefCell::new(Some(Rtl { dev, rx, stale: 0 }))), closing: Rc::new(Cell::new(false)) })
    }

    /// The next block: {bytes: Uint8Array, dropped} (undefined when closed).
    pub fn next(&self) -> js_sys::Promise {
        let inner = self.inner.clone();
        let closing = self.closing.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let mut g = inner.borrow_mut();
            let Some(r) = g.as_mut() else { return Ok(JsValue::UNDEFINED) };
            loop {
                let Some(b) = r.rx.next_block(None).await.map_err(err)? else { return Ok(JsValue::UNDEFINED) };
                if closing.get() {
                    return Ok(JsValue::UNDEFINED);
                }
                if r.stale > 0 {
                    r.stale -= 1;
                    continue;
                }
                let o = Object::new();
                set(&o, "bytes", Uint8Array::from(b.raw_bytes()));
                set(&o, "dropped", b.dropped_samples() as f64);
                return Ok(o.into());
            }
        })
    }

    /// Retune while streaming, dropping the blocks already queued (from the
    /// old frequency); resolves to the centre actually tuned. Not stop/start:
    /// WebUSB can't cancel the queued transfers, and after the device's FIFO
    /// reset they never complete, so the stream would stall.
    pub fn retune(&self, center_hz: f64) -> js_sys::Promise {
        let inner = self.inner.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let mut g = inner.borrow_mut();
            let Some(r) = g.as_mut() else { return Err(err("closed")) };
            r.dev.set_frequency_hz(center_hz.round() as u64).await.map_err(err)?;
            r.stale = IN_FLIGHT;
            Ok(JsValue::from_f64(r.dev.actual_frequency_hz() as f64))
        })
    }

    /// Set a manual gain (dB); resolves to the tuned centre.
    pub fn set_gain(&self, gain_db: f32) -> js_sys::Promise {
        let inner = self.inner.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let mut g = inner.borrow_mut();
            let Some(r) = g.as_mut() else { return Err(err("closed")) };
            r.dev.set_gain(GainConfig::Manual(gain_db)).await.map_err(err)?;
            Ok(JsValue::from_f64(r.dev.actual_frequency_hz() as f64))
        })
    }

    /// Close; a `next` (or retune) still pending holds the device until it
    /// resolves (WebUSB can't cancel it), so wait for that, up to 2 s.
    pub fn close(&self) -> js_sys::Promise {
        let inner = self.inner.clone();
        self.closing.set(true);
        wasm_bindgen_futures::future_to_promise(async move {
            let mut taken = None;
            for _ in 0..200 {
                if let Ok(mut g) = inner.try_borrow_mut() {
                    taken = g.take();
                    break;
                }
                sleep_ms(10).await;
            }
            if let Some(Rtl { mut dev, rx, .. }) = taken {
                let _ = rx.close().await;
                let _ = dev.shutdown().await;
            }
            Ok(JsValue::UNDEFINED)
        })
    }
}
