//! The first-run survey for the interface, shared by the desktop app and the
//! web build: the core [`Survey`] set up from a configured source, reported
//! as `survey` messages (a whole snapshot, ~2.5/s) and `surveySpectrum`, with
//! a suggested setup once the control channel has told enough — the control
//! channels, the ppm to set, the gain, and a centre that covers the most
//! voice channels seen.
//!
//! Looking for a system ([`LookFor`]: a directory system known by its
//! licenses or its sites, a sites file, a system set up already) it scans
//! just their frequencies, and judges each of its sites by what they showed
//! ([`trunk_core::sitecheck`]): which can be heard here. On a spare radio
//! (one that isn't a source) it runs beside the recording.
//!
//! The platform drives it: [`SurveySession::survey`]'s commands tune the
//! radio; samples and tune confirmations go back in.

use std::sync::Arc;

use serde_json::{json, Value};
use trunk_core::identify::{Kind, Receivers};
use trunk_core::sitecheck::{self, Site};
use trunk_core::survey::{Command, GainState, HzRange, ScanRange, Stage, Survey, SurveyConfig, BANDS, SAME_SIGNAL_HZ};

use crate::config::{Config, SiteIdentity, Source, SourceKind};
use crate::found::Reading;
use crate::place::{busiest_window, Placing, Weighted};
use crate::protocol::ToClient;
#[cfg(test)]
use crate::config::DEFAULT_GUARD_HZ;
use crate::session::Output;
use crate::stats::Shared;

/// The R820T / R828D gains worth trying (19.7 to 49.6 dB), by place in its table ([`crate::gain::R82XX_DB`]).
const RTL_GAINS: [usize; 7] = [11, 15, 18, 21, 23, 26, 28];

/// The bands the survey knows, for the interface.
pub fn bands_json() -> Value {
    BANDS.iter().map(|b| json!({ "id": b.id, "label": b.label, "loHz": b.lo_hz, "hiHz": b.hi_hz, "defaultOn": b.default_on })).collect()
}

/// What `surveyStart` asks for.
#[derive(Clone, Debug)]
pub struct Request {
    pub source: usize,
    /// A radio that isn't one of the sources (a spare: it may scan while the
    /// others record), in place of `source`.
    pub radio: Option<Source>,
    /// Band ids ([`BANDS`]) to scan.
    pub bands: Vec<String>,
    /// Ranges of one's own to scan beside them; [`survey_config`] checks them.
    pub ranges: Vec<HzRange>,
    /// Step the gain while monitoring (RTL-SDR).
    pub find_gain: bool,
    pub look_for: Option<LookFor>,
    /// Go on scanning till it's stopped, for the signals that come and go ([`Survey::repeating`]). Not when looking
    /// for a system: that is judged by one look at each frequency.
    pub repeat: bool,
    /// CPU cores the probes may use (the platform's to say).
    pub threads: usize,
}

/// A system the survey looks for: the frequencies to scan (its licensed
/// ones, its sites'), and its sites, each judged by what its showed.
#[derive(Clone, Debug, Default)]
pub struct LookFor {
    pub freqs_hz: Vec<f64>,
    pub sites: Vec<Site>,
    /// The kind of system; None: not known (every receiver runs).
    pub system_type: Option<crate::config::SystemKind>,
    /// How long each frequency is listened to, s.
    pub listen_s: f64,
}

/// Each frequency's listen when none is asked for and the kind of system isn't known, s ([`crate::config::KindInfo::listen_s`]).
pub const LISTEN_S: f64 = 2.0;

impl LookFor {
    /// `lookFor`: { freqsHz, sites: [{ label, freqsHz, expect, colorCode }], type, listenS }.
    pub fn from_json(v: &Value) -> Option<LookFor> {
        let hz = |v: &Value| -> Vec<f64> { v.as_array().map(|a| a.iter().filter_map(Value::as_f64).filter(|&f| f > 0.0).collect()).unwrap_or_default() };
        let sites: Vec<Site> = v["sites"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|s| Site {
                        label: s["label"].as_str().unwrap_or("").to_string(),
                        freqs_hz: hz(&s["freqsHz"]),
                        expect: trunk_core::trunk::Identity::of_site(&serde_json::from_value::<SiteIdentity>(s["expect"].clone()).unwrap_or_default()),
                        color_code: s["colorCode"].as_u64().map(|c| c as u8),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut freqs_hz = hz(&v["freqsHz"]);
        freqs_hz.extend(sites.iter().flat_map(|s| s.freqs_hz.iter().copied()));
        freqs_hz.sort_by(f64::total_cmp);
        freqs_hz.dedup();
        if freqs_hz.is_empty() {
            return None;
        }
        let system_type = v["type"].as_str().and_then(|t| crate::config::SystemKind::ALL.iter().copied().find(|k| k.name() == t));
        let listen_s = v["listenS"].as_f64().filter(|&s| s > 0.0).unwrap_or_else(|| system_type.map_or(LISTEN_S, |k| k.info().listen_s)).clamp(0.5, 600.0);
        Some(LookFor { freqs_hz, sites, system_type, listen_s })
    }
}

impl Request {
    pub fn from_json(v: &Value) -> Request {
        let mut bands: Vec<String> = v["bands"].as_array().map(|a| a.iter().filter_map(|b| b.as_str().map(str::to_string)).collect()).unwrap_or_default();
        // (One that isn't two numbers: NaN, which survey_config refuses.)
        let range = |r: &Value| serde_json::from_value(r.clone()).unwrap_or(HzRange { lo_hz: f64::NAN, hi_hz: f64::NAN });
        let ranges: Vec<HzRange> = v["ranges"].as_array().map(|a| a.iter().map(range).collect()).unwrap_or_default();
        // Nothing chosen: the bands scanned by default.
        if bands.is_empty() && ranges.is_empty() {
            bands = BANDS.iter().filter(|b| b.default_on).map(|b| b.id.to_string()).collect();
        }
        Request {
            source: v["source"].as_u64().unwrap_or(0) as usize,
            radio: v.get("radio").filter(|r| r.is_object()).and_then(|r| serde_json::from_value(r.clone()).ok()),
            bands,
            ranges,
            find_gain: v["findGain"].as_bool().unwrap_or(true),
            look_for: LookFor::from_json(&v["lookFor"]),
            repeat: v["repeat"].as_bool().unwrap_or(false),
            threads: 1,
        }
    }

    /// The radio it scans with: the spare, else source `source`.
    pub fn radio<'a>(&'a self, cfg: &'a Config) -> Result<&'a Source, String> {
        match &self.radio {
            Some(r) => Ok(r),
            None => cfg.sources.get(self.source).ok_or_else(|| "No such source.".into()),
        }
    }

    /// How it takes that radio among those found ([`Config::takes`]): a spare, none a source names.
    pub fn takes(&self, cfg: &Config) -> Result<crate::config::Takes, String> {
        Ok(cfg.takes(self.radio.is_none().then_some(self.source), self.radio(cfg)?))
    }
}

/// What a scan covers: the bands asked for, in [`BANDS`]' order, then the
/// ranges of one's own as given (each once). An unknown band or a range that
/// isn't one is an error.
pub fn scan_ranges(bands: &[String], ranges: &[HzRange]) -> Result<Vec<ScanRange>, String> {
    if let Some(bad) = bands.iter().find(|id| ScanRange::band(id).is_none()) {
        let ids = BANDS.iter().map(|b| b.id).collect::<Vec<_>>().join(", ");
        return Err(format!("Not a band: \"{bad}\". Use one of {ids}."));
    }
    let mut out: Vec<ScanRange> = BANDS.iter().filter(|b| bands.iter().any(|id| id == b.id)).map(ScanRange::from).collect();
    for &h in ranges {
        let (lo, hi) = (h.lo_hz, h.hi_hz);
        let r = ScanRange::own(h).ok_or_else(|| match lo.is_finite() && hi.is_finite() {
            true => format!("Not a range: {}–{} MHz. Its low end must be above 0, and below its high end.", lo / 1e6, hi / 1e6),
            false => "Not a range: loHz and hiHz must both be numbers, Hz.".to_string(),
        })?;
        if !out.contains(&r) {
            out.push(r);
        }
    }
    if out.is_empty() {
        return Err("Choose a band or a range to scan.".into());
    }
    Ok(out)
}

/// The survey settings for the request's radio.
pub fn survey_config(cfg: &Config, req: &Request) -> Result<SurveyConfig, String> {
    let src = req.radio(cfg)?;
    let mut sc = SurveyConfig { rate_hz: src.rate_hz, threads: req.threads.max(1), ..Default::default() };
    // (Looking for frequencies, the bands don't matter.)
    if req.look_for.is_none() {
        sc.ranges = scan_ranges(&req.bands, &req.ranges)?;
    }
    if let Some(l) = &req.look_for {
        sc.targets = l.freqs_hz.clone();
        sc.probe_s = l.listen_s;
        sc.receivers = l.system_type.map_or(Receivers::ALL, |k| Receivers::of(k.into()));
    }
    sc.ppm = src.ppm;
    match &src.kind {
        // (Behind `rtl_tcp`, what the link has queued from before a retune arrives after it: each step waits longer.)
        SourceKind::Rtlsdr { .. } => {
            sc.tune_range_hz = (24e6, 1766e6);
            sc.settle_s = if src.server().is_none() { 0.03 } else { 0.5 };
            if req.find_gain {
                sc.gains = RTL_GAINS.iter().map(|&i| crate::gain::R82XX_DB[i] as f32).collect();
            }
        }
        SourceKind::Usrp { .. } => {
            sc.tune_range_hz = (10e6, 6e9);
            sc.settle_s = 0.15;
        }
        // (The RFOne's R828D covers what the R2's R820T does.)
        SourceKind::Airspy { .. } | SourceKind::Hydrasdr { .. } => {
            sc.tune_range_hz = (24e6, 1800e6);
            sc.settle_s = 0.2;
        }
        // bladeRF 2.0 (AD9361): 47 MHz – 6 GHz.
        SourceKind::Bladerf { .. } => {
            sc.tune_range_hz = (47e6, 6e9);
            sc.settle_s = 0.15;
        }
        // HackRF One: 1 MHz – 6 GHz; it keeps sampling through a retune.
        SourceKind::Hackrf { .. } => {
            sc.tune_range_hz = (1e6, 6e9);
            sc.settle_s = 0.05;
        }
        // The server's receiver isn't known here (an Airspy R2 / Mini, an HF+, an RTL-SDR): the widest of them; a tune
        // it refuses shows as a source error. The link's queue, as behind `rtl_tcp`.
        SourceKind::Spyserver { .. } => {
            sc.tune_range_hz = (24e6, 1800e6);
            sc.settle_s = 0.5;
        }
        // The device's range isn't known here: the widest any module offers; a
        // tune it refuses shows as a source error.
        SourceKind::Soapy { .. } => {
            sc.tune_range_hz = (1e6, 6e9);
            sc.settle_s = 0.2;
        }
        SourceKind::Stream { .. } => return Err("A stream is audio, not a band of the radio spectrum: there's nothing on it to scan.".into()),
        SourceKind::File { .. } => {
            let c = if req.radio.is_some() { src.center_hz } else { cfg.resolved_centers().get(req.source).copied().unwrap_or(0.0) };
            if c <= 0.0 {
                return Err("Set the capture's center frequency first.".into());
            }
            sc.fixed_center_hz = Some(c);
        }
    }
    if sc.rate_hz < 240_000.0 {
        return Err("The source's sample rate is too low to scan.".into());
    }
    // Finding systems not set up yet: every receiver (C4FM and CQPSK).
    sc.bank.cqpsk = true;
    sc.bank.cqpsk_eq = true;
    sc.bank.c4fm = true;
    Ok(sc)
}

/// An unidentified carrier this strong is shown, dB over the noise.
const SHOWN_DB: f64 = 6.0;

pub struct SurveySession {
    survey: Survey,
    /// Where what it finds goes ([`crate::found`], [`crate::heard`]).
    shared: Arc<Shared>,
    /// The conventional channels set up: what they carry, their own calls count.
    conventional_hz: Vec<f64>,
    source: usize,
    /// The spare radio scanned with, for the interface ("RTL-SDR SN 200"); None: source `source`.
    spare: Option<String>,
    look_for: Option<LookFor>,
    /// The radio scanned with (as set).
    radio: Source,
    /// The source's guard band at each edge, Hz.
    guard_hz: f64,
    error: Option<String>,
    last_ms: f64,
    last_spec_ms: f64,
    changed: bool,
}

impl SurveySession {
    pub fn new(cfg: &Config, req: &Request) -> Result<SurveySession, String> {
        SurveySession::on(Shared::new(), cfg, req)
    }

    /// A scan whose finds go on `shared`'s lists. [`SurveySession::end`] it when it's over.
    pub fn on(shared: Arc<Shared>, cfg: &Config, req: &Request) -> Result<SurveySession, String> {
        let sc = survey_config(cfg, req)?;
        let src = req.radio(cfg)?;
        let survey = if req.repeat && req.look_for.is_none() {
            shared.recall_own(cfg);
            let of = shared.clone();
            Survey::repeating(sc, Arc::new(move |hz| of.want(hz)))
        } else {
            Survey::new(sc)
        };
        Ok(SurveySession {
            survey,
            shared,
            conventional_hz: cfg.conventional.iter().flat_map(|v| v.channels.iter().map(|c| c.freq_hz)).collect(),
            source: req.source,
            spare: req.radio.as_ref().map(Source::label),
            look_for: req.look_for.clone(),
            radio: src.clone(),
            guard_hz: src.guard_hz,
            error: None,
            last_ms: f64::NEG_INFINITY,
            last_spec_ms: f64::NEG_INFINITY,
            changed: true,
        })
    }

    /// The survey itself: feed it, and ask it what the radio should do.
    pub fn survey(&mut self) -> &mut Survey {
        self.changed = true;
        &mut self.survey
    }

    /// Scan again from the start: what's found so far is kept.
    pub fn rescan(&mut self) {
        self.keep_found();
        self.survey().rescan();
    }

    /// It's over: what it found is kept, and told (to `out`).
    pub fn end(&mut self, now_ms: f64, out: &mut Vec<Output>) {
        self.tell_heard(now_ms);
        self.tell_found(now_ms);
        self.keep_found();
        out.extend(self.shared.changed_lists().map(Output::Message));
    }

    /// What a scan kept going has heard since, to the list.
    fn tell_heard(&mut self, now_ms: f64) {
        for h in self.survey.take_heard() {
            self.shared.found_signal(&h, now_ms);
        }
    }

    /// What it has found so far, to the list.
    fn tell_found(&self, now_ms: f64) {
        let s = &self.survey;
        let found = s.candidates().iter().filter(|c| c.signal.kind != Kind::Other || c.snr_db >= SHOWN_DB).map(|c| {
            let r = Reading::new(&c.signal, c.snr_db, c.width_hz);
            Reading { freq_hz: s.corrected(c.signal.freq_hz).unwrap_or(c.signal.freq_hz), ..r }
        });
        self.shared.found.lock().unwrap().scan(found, now_ms);
    }

    /// The scan's finds join the list for good, and the codes of the conventional channels among them.
    fn keep_found(&self) {
        let (found, at_ms) = self.shared.found.lock().unwrap().end_scan();
        for r in found {
            if !self.conventional_hz.iter().any(|f| (f - r.freq_hz).abs() < SAME_SIGNAL_HZ) {
                self.shared.note_code(&r, at_ms);
            }
        }
    }

    /// Take the survey's next radio command.
    pub fn command(&mut self) -> Option<Command> {
        self.survey.command()
    }

    pub fn source_error(&mut self, e: &str) {
        self.error = Some(e.to_string());
        self.changed = true;
    }

    /// What to look licenses up for: the monitored system's control
    /// channels first (the ones that name it), then the signals found, the
    /// strongest first (not the weak unknown ones).
    pub fn heard(&self) -> Vec<crate::licenses::Signal> {
        let s = &self.survey;
        let mut out: Vec<crate::licenses::Signal> = Vec::new();
        if let Some(m) = s.system() {
            out.extend(m.advertised_hz.into_iter().chain(m.secondary.iter().copied()).map(|f| crate::licenses::Signal { freq_hz: f as f64, width_hz: None }));
        }
        let mut cands: Vec<_> = s.candidates().iter().filter(|c| c.signal.kind != Kind::Other || c.snr_db >= 10.0).collect();
        cands.sort_by(|a, b| (a.signal.kind == Kind::Other).cmp(&(b.signal.kind == Kind::Other)).then(b.snr_db.total_cmp(&a.snr_db)));
        out.extend(cands.iter().map(|c| crate::licenses::Signal { freq_hz: s.corrected(c.signal.freq_hz).unwrap_or(c.signal.freq_hz), width_hz: Some(c.width_hz) }));
        out
    }

    /// A snapshot every 400 ms (at once after a stage change), with the found list when it
    /// changed; the spectrum every 150 ms. `now_ms`: Unix ms.
    pub fn poll(&mut self, now_ms: f64, out: &mut Vec<Output>) {
        if now_ms - self.last_spec_ms >= 150.0 {
            self.last_spec_ms = now_ms;
            if let Some((center, bins)) = self.survey.spectrum(512) {
                let bins: Vec<f32> = bins.iter().map(|v| (v * 10.0).round() / 10.0).collect();
                out.push(Output::Message(ToClient::SurveySpectrum { source: self.source, center_hz: center, rate_hz: self.survey.rate_hz(), bins }));
            }
        }
        self.tell_heard(now_ms);
        if self.changed && now_ms - self.last_ms >= 400.0 {
            self.last_ms = now_ms;
            self.changed = false;
            out.push(Output::Message(ToClient::Survey(crate::protocol::body(self.snapshot()))));
            self.tell_found(now_ms);
            out.extend(self.shared.changed_lists().map(Output::Message));
        }
    }

    pub fn snapshot(&self) -> Value {
        let s = &self.survey;
        let id = crate::session::identity_json;
        let candidates: Vec<Value> = s
            .candidates()
            .iter()
            // (A frequency looked for is shown whatever it showed: a site check needs its quiet ones.)
            .filter(|c| c.target.is_some() || c.signal.kind != Kind::Other || c.snr_db >= SHOWN_DB)
            .map(|c| {
                let x = &c.signal;
                let mut v = Reading::new(x, c.snr_db, c.width_hz).json();
                v["correctedHz"] = json!(s.corrected(x.freq_hz).map(f64::round));
                v["band"] = json!(c.band);
                v["targetHz"] = json!(c.target);
                v["up"] = json!(c.up.map(|u| (u * 100.0).round() / 100.0));
                v
            })
            .collect();
        let monitor = s.system().map(|m| {
            json!({
                "freqHz": s.monitoring_hz().map(f64::round), "kind": m.kind().name(), "heardHz": m.heard_hz.round(), "identity": id(&m.identity), "advertisedHz": m.advertised_hz,
                "secondary": m.secondary, "adjacent": m.adjacent,
                "voice": m.voice.iter().map(|v| json!({ "freqHz": v.freq_hz, "grants": v.grants, "tdma": v.tdma })).collect::<Vec<_>>(),
                "idens": m.idens, "good": m.good, "bad": m.bad, "airS": (m.air_s * 100.0).round() / 100.0, "modulation": m.modulation, "snrDb": m.snr_db.map(|v| (v * 10.0).round() / 10.0),
                "offsetHz": m.offset_hz.map(f64::round), "ppm": m.ppm.map(|p| (p * 100.0).round() / 100.0),
                "gain": {
                    "state": match m.gain.state { GainState::Off => "off", GainState::Waiting => "waiting", GainState::Running => "running", GainState::Done => "done" },
                    "steps": m.gain.steps.iter().map(|g| json!({ "gainDb": (g.gain_db as f64 * 10.0).round() / 10.0, "snrDb": (g.snr_db * 10.0).round() / 10.0, "okRatio": g.ok_ratio, "clipped": g.clipped })).collect::<Vec<_>>(),
                    "bestDb": m.gain.best_db.map(|g| (g as f64 * 10.0).round() / 10.0),
                },
                "elapsedS": m.elapsed_s, "ready": m.ready(),
                "smartnet": m.smartnet.as_ref().map(|s| json!({
                    "ccChan": s.cc_chan, "altChans": s.alt_chans, "channels": s.channels,
                    "points": s.points.iter().map(|p| json!({ "chan": p.chan, "hz": p.hz.round(), "riseDb": (p.rise_db * 10.0).round() / 10.0 })).collect::<Vec<_>>(),
                    "spacingHz": s.fit.map(|f| f.spacing_hz), "inliers": s.fit.map(|f| f.inliers),
                    "bandplan": s.plan.as_ref().map(plan_json),
                })),
            })
        });
        let progress = s.progress().map(|(hop, hops, band, center)| json!({ "hop": hop, "hops": hops, "band": band, "centerHz": center, "pass": s.pass() }));
        json!({
            "type": "survey",
            "stage": match s.stage() { Stage::Scanning => "scanning", Stage::Monitoring => "monitoring", Stage::Done => "done" },
            "source": if self.spare.is_some() { Value::Null } else { json!(self.source) },
            "radio": self.spare,
            "lookFor": self.look_for.as_ref().map(|l| json!({ "freqs": l.freqs_hz.len(), "probed": s.probed().len(), "listenS": l.listen_s, "type": l.system_type.map(|k| k.name()) })),
            "sites": self.sites(),
            "message": s.message(),
            "error": self.error,
            "progress": progress,
            "candidates": candidates,
            "monitor": monitor,
            "suggest": self.suggest(),
        })
    }

    /// Each site looked for, judged by what its frequencies showed so far.
    fn sites(&self) -> Vec<Value> {
        let Some(l) = &self.look_for else { return vec![] };
        let s = &self.survey;
        let judged = sitecheck::judge_all(l.system_type.map(Into::into), &l.sites, s.candidates(), s.probed());
        let scanning = s.stage() == Stage::Scanning;
        l.sites
            .iter()
            .zip(judged)
            .map(|(site, j)| {
                // Not listened to: not yet, or out of the radio's range.
                let why = if j.verdict == sitecheck::Verdict::NotChecked && !scanning { "outside what this radio tunes".to_string() } else if j.verdict == sitecheck::Verdict::NotChecked { "not listened to yet".to_string() } else { j.why };
                let c = j.freq_hz.and_then(|f| s.candidates().iter().find(|c| c.target == Some(f)));
                json!({ "label": site.label, "verdict": j.verdict.as_str(), "why": why, "freqHz": j.freq_hz, "quality": j.quality.map(|q| q.as_str()), "snrDb": c.map(|c| (c.snr_db * 10.0).round() / 10.0) })
            })
            .collect()
    }

    /// The setup to apply, once the monitored channel announced itself.
    fn suggest(&self) -> Option<Value> {
        let m = self.survey.system()?;
        let cc = m.advertised_hz? as f64;
        let mut ccs = vec![cc];
        ccs.extend(m.secondary.iter().map(|&f| f as f64).filter(|&f| f != cc));
        let ppm = m.ppm;
        let rate = self.survey.rate_hz();
        let voice: Vec<f64> = m.voice.iter().map(|v| v.freq_hz as f64).collect();
        let (center, covered) = best_center(cc, &ccs, &voice, rate, self.guard_hz);
        let lo = voice.iter().chain(&ccs).copied().fold(f64::INFINITY, f64::min);
        let hi = voice.iter().chain(&ccs).copied().fold(f64::NEG_INFINITY, f64::max);
        let smartnet = m.smartnet.as_ref().and_then(|s| s.plan.as_ref());
        Some(json!({
            "type": if smartnet.is_some() { "smartnet" } else { "p25" },
            "bandplan": smartnet.map(plan_json),
            "controlChannels": ccs,
            "ppm": ppm.map(|p| (p * 100.0).round() / 100.0),
            "ppmApply": ppm.map(|p| self.radio.settable_ppm(p)),
            "gainDb": m.gain.best_db,
            "centerHz": center,
            "voiceCovered": covered,
            "voiceTotal": voice.len(),
            "spanHz": if hi > lo { hi - lo } else { 0.0 },
            "identity": crate::session::identity_json(&m.identity),
            "voiceChannels": voice,
        }))
    }
}

/// A learned SmartNet band plan in the config's terms (Trunk Recorder's names).
fn plan_json(p: &trunk_core::smartnet::plan::PlanConfig) -> Value {
    if p.name == "400_custom" {
        json!({ "bandplan": p.name, "bandplanBaseHz": p.base_hz, "bandplanSpacingHz": p.spacing_hz, "bandplanOffset": p.offset, "bandplanHighHz": p.high_hz })
    } else {
        json!({ "bandplan": p.name })
    }
}

/// A centre (off the DC spike) whose usable band holds the primary control
/// channel and as many of the voice channels (and other control channels) as
/// fit; and how many voice channels that covers.
pub fn best_center(primary: f64, ccs: &[f64], voice: &[f64], rate_hz: f64, guard_hz: f64) -> (f64, usize) {
    let s = Placing { rate_hz, guard_hz, fixed_hz: None, band: None };
    // Voice channels count; the other control channels only break a tie.
    let chans: Vec<Weighted> = voice.iter().map(|&hz| Weighted { hz, weight: 1.0 }).chain(ccs.iter().chain([&primary]).map(|&hz| Weighted { hz, weight: 1e-3 })).collect();
    let center = busiest_window(&chans, &s, Some(&[primary])).unwrap_or(primary + 250_000.0);
    (center, voice.iter().filter(|&&f| s.reaches(center, f)).count())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn center_covers_the_busiest_span() {
        // 2.4 MSPS: ~2.25 MHz usable. Voice spread over 851–856 MHz; the CC at 851.5.
        let voice = [851.0125e6, 851.2625e6, 851.5125e6, 852.0125e6, 852.4625e6, 855.9e6];
        let (c, n) = best_center(851.5e6, &[851.5e6], &voice, 2_400_000.0, DEFAULT_GUARD_HZ);
        assert_eq!(n, 5);
        assert!((c - 851.5e6).abs() > 20_000.0, "on DC");
        for f in &voice[..5] {
            assert!(Placing { rate_hz: 2_400_000.0, guard_hz: DEFAULT_GUARD_HZ, fixed_hz: None, band: None }.reaches(c, *f), "{f} outside {c}");
        }
    }

    /// Every kind of system is one a survey is told it looks for (none forgotten as kinds are added).
    #[test]
    fn a_survey_looks_for_each_kind_of_system() {
        for k in crate::config::SystemKind::ALL {
            let l = LookFor::from_json(&json!({ "freqsHz": [851_012_500.0], "type": k.name() })).unwrap();
            assert_eq!(l.system_type, Some(*k));
        }
        assert_eq!(LookFor::from_json(&json!({ "freqsHz": [851_012_500.0], "type": "conventional" })).unwrap().system_type, None);
    }

    #[test]
    fn request_defaults() {
        let r = Request::from_json(&json!({ "source": 1 }));
        assert_eq!(r.source, 1);
        assert!(r.bands.contains(&"800".to_string()) && !r.bands.contains(&"t-band".to_string()));
        assert!(r.find_gain);
    }

    #[test]
    fn bands_and_ranges_make_one_list() {
        let cfg = Config { sources: vec![serde_json::from_value(json!({ "type": "rtlsdr", "serial": "", "centerHz": 0, "rateHz": 2_400_000 })).unwrap()], ..Default::default() };
        let ranges = |v: Value| survey_config(&cfg, &Request::from_json(&v)).map(|sc| sc.ranges);
        // Bands in their own order, then the ranges as given, each once.
        let r = ranges(json!({ "source": 0, "bands": ["uhf", "800"], "ranges": [{ "loHz": 433e6, "hiHz": 435e6 }, { "loHz": 420e6, "hiHz": 450e6 }, { "loHz": 433e6, "hiHz": 435e6 }] })).unwrap();
        let named: Vec<_> = r.iter().map(|x| x.band).collect();
        assert_eq!(named, [Some("800"), Some("uhf"), None, None]);
        assert_eq!((r[2].lo_hz, r[2].hi_hz, r[3].lo_hz, r[3].hi_hz), (433e6, 435e6, 420e6, 450e6));
        // Ranges alone, no bands.
        assert_eq!(ranges(json!({ "source": 0, "bands": [], "ranges": [{ "loHz": 420e6, "hiHz": 450e6 }] })).unwrap().len(), 1);
        // Neither: the default bands.
        assert!(ranges(json!({ "source": 0, "bands": [] })).unwrap().iter().all(|x| x.band.is_some()));
        // Errors come from here.
        let e = ranges(json!({ "source": 0, "bands": ["uhf", "uhf2"] })).unwrap_err();
        // (Saying which ones there are.)
        assert!(e.contains("Not a band") && e.contains("\"uhf2\"") && e.contains("uhf-420"), "{e}");
        for bad in [json!({ "loHz": 450e6, "hiHz": 420e6 }), json!({ "loHz": 0, "hiHz": 1e6 }), json!({ "loHz": "420", "hiHz": 450e6 })] {
            let e = ranges(json!({ "source": 0, "bands": ["uhf"], "ranges": [bad] })).unwrap_err();
            assert!(e.contains("Not a range"), "{e}");
        }
        // Looking for frequencies, the bands don't matter.
        let look = Request::from_json(&json!({ "source": 0, "bands": ["uhf2"], "lookFor": { "freqsHz": [440.0e6] } }));
        assert!(survey_config(&cfg, &look).is_ok());
    }

    #[test]
    fn a_band_is_shown_by_its_numbers() {
        assert_eq!(json!(ScanRange::band("uhf")), json!({ "id": "uhf", "loHz": 450e6, "hiHz": 470e6 }));
        assert_eq!(json!(ScanRange::own(HzRange { lo_hz: 420e6, hi_hz: 450e6 })), json!({ "id": null, "loHz": 420e6, "hiHz": 450e6 }));
        assert_eq!(json!(None::<ScanRange>), Value::Null);
    }
}
