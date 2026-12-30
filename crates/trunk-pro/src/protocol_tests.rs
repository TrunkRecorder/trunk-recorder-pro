//! The interface protocol is web/src/protocol.ts, documented for anyone
//! writing their own interface in docs/api/. Its JSON Schema
//! (docs/api/protocol.schema.json, from `npm run schema` in web/) is checked
//! here against what the recorder really sends and handles: messages from a
//! recording session (a conventional call), a survey, the server's replies;
//! and protocol.ts's message types against [`ToClient`] and [`Command`].

use std::collections::BTreeSet;
use std::f64::consts::PI;
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use trunk_app::protocol::{body, Command, ToClient};
use trunk_app::survey::{Request, SurveySession};
use trunk_app::{Config, Output, Session};
use trunk_core::dsp::iq_slice::IqSlice;
use trunk_core::Complex32;

const SCHEMA: &str = include_str!("../../../docs/api/protocol.schema.json");
const README: &str = include_str!("../../../docs/api/README.md");

fn schema() -> Value {
    serde_json::from_str(SCHEMA).expect("protocol.schema.json")
}

/// The message types `direction` ("FromRecorder" or "ToRecorder") declares.
fn declared(direction: &str) -> BTreeSet<String> {
    let s = schema();
    s["definitions"][direction]["anyOf"].as_array().unwrap().iter().flat_map(|b| types(&s, b)).collect()
}

/// The message types a branch of the union is (a union of its own, as `MonitorEvent`, each of its members'), by its `$ref`s.
fn types(s: &Value, b: &Value) -> Vec<String> {
    let b = match b["$ref"].as_str() { Some(r) => &s["definitions"][r.trim_start_matches("#/definitions/")], None => b };
    match b["anyOf"].as_array() {
        Some(members) => members.iter().flat_map(|m| types(s, m)).collect(),
        None => b["properties"]["type"]["const"].as_str().map(str::to_string).into_iter().collect(),
    }
}

/// Check `msg` against its type's shape in `direction`: Err says each place it differs.
fn check(direction: &str, msg: &Value) -> Result<(), String> {
    let s = schema();
    let ty = msg["type"].as_str().ok_or_else(|| format!("a message with no type: {msg}"))?;
    let branches: Vec<Value> = s["definitions"][direction]["anyOf"].as_array().unwrap().iter().filter(|b| types(&s, b).iter().any(|t| t == ty)).cloned().collect();
    if branches.is_empty() {
        return Err(format!("\"{ty}\" isn't in protocol.ts's {direction}"));
    }
    // (A `$ref` takes no siblings in draft 7: wrapped, so `definitions` beside it are read.)
    let mut one = if branches.len() == 1 && branches[0]["$ref"].is_null() { branches[0].clone() } else { json!({ "anyOf": branches }) };
    one["definitions"] = s["definitions"].clone();
    let v = jsonschema::draft7::new(&one).map_err(|e| format!("schema: {e}"))?;
    let errors: Vec<String> = v.iter_errors(msg).map(|e| format!("at {}: {e}", e.instance_path())).collect();
    if errors.is_empty() {
        return Ok(());
    }
    let mut text = msg.to_string();
    if text.len() > 600 {
        text = format!("{}…", &text[..text.char_indices().nth(600).map_or(text.len(), |(i, _)| i)]);
    }
    Err(format!("\"{ty}\" doesn't match protocol.ts:\n    {}\n    message: {text}", errors.join("\n    ")))
}

/// Check them all; fail listing every mismatch.
fn check_all(direction: &str, msgs: &[Value]) {
    let mut seen = BTreeSet::new();
    let problems: Vec<String> = msgs
        .iter()
        .filter_map(|m| check(direction, m).err())
        // One report per kind of mismatch is enough.
        .filter(|p| seen.insert(p.lines().take(2).collect::<String>()))
        .collect();
    assert!(problems.is_empty(), "{} message(s) don't match protocol.ts:\n\n{}", problems.len(), problems.join("\n\n"));
}

fn texts(out: &mut Vec<Output>, into: &mut Vec<Value>) {
    for o in out.drain(..) {
        match o {
            Output::Message(m) | Output::Topic { msg: m, .. } => into.push(m.to_value()),
            // Stored, a call is announced as the platform does it (runtime::finish_one).
            Output::File { rel, record, .. } => into.push(json!({ "type": "concluded", "entry": trunk_app::session::call_entry(&rel, &record) })),
            _ => {}
        }
    }
}

/// Noise, and an FM transmission (1 kHz tone, 151.4 Hz CTCSS) at +200 kHz
/// from 0.5 to 2.5 s.
fn air(fs: f64, secs: f64, mut each: impl FnMut(&[Complex32], f64)) {
    let mut rng = 0x2545_f491_4f6c_dd1du64;
    let mut u = move || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        ((rng >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    };
    let sigma2 = 0.01f64;
    let p = sigma2 * 10_000.0 / fs * 10f64.powf(30.0 / 10.0);
    let (total, chunk) = ((fs * secs) as usize, 32768);
    let mut buf = vec![Complex32::default(); chunk];
    let (mut ph, mut i0) = (0.0f64, 0usize);
    while i0 < total {
        let n = chunk.min(total - i0);
        for (k, v) in buf[..n].iter_mut().enumerate() {
            let (a, b) = (u(), u());
            let mut x = Complex32::from_polar(((-a.ln()) * sigma2).sqrt() as f32, (2.0 * PI * b) as f32);
            let t = (i0 + k) as f64 / fs;
            let dev = 2500.0 * (2.0 * PI * 1000.0 * t).sin() + 500.0 * (2.0 * PI * 151.4 * t).sin();
            ph += 2.0 * PI * (200_000.0 + dev) / fs;
            if (0.5..2.5).contains(&t) {
                x += Complex32::from_polar(p.sqrt() as f32, ph as f32);
            }
            *v = x;
        }
        i0 += n;
        each(&buf[..n], i0 as f64 / fs);
    }
}

pub(crate) fn conventional_config() -> Config {
    Config::from_value(json!({
        "sources": [{ "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 }],
        "conventional": [{ "shortName": "conv", "channels": [{ "freqHz": 155200000, "mode": "fm", "name": "Fire", "code": "151.4" }] }],
        "recording": { "callTimeoutS": 1 }
    }))
    .unwrap()
}

/// What a recording session sends: status (with the call while it's on),
/// spectrum, log, heard, concluded, the dashboard's stats and details.
#[test]
fn a_recording_sessions_messages() {
    let mut s = Session::new(conventional_config(), &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
    s.set_topics(trunk_app::stats::Topics::new(["spectrum:0", "log", "rf:0", "decode:conv"].map(String::from)));
    s.source_opened(0, trunk_app::session::OpenedRadio { serial: "00000201".into(), model: "Blog V4".into() });
    let (mut out, mut msgs) = (Vec::new(), Vec::new());
    air(2_400_000.0, 4.5, |iq, t| {
        s.push_iq(0, iq, 0, 1.75e12 + t * 1000.0);
        s.poll(1.75e12 + t * 1000.0, &mut out);
        texts(&mut out, &mut msgs);
    });
    s.source_error(0, "a test error", Some(std::time::Duration::from_secs(4)));
    s.poll(1.75e12 + 5000.0, &mut out);
    s.finish(&mut out);
    texts(&mut out, &mut msgs);
    let types: BTreeSet<&str> = msgs.iter().filter_map(|m| m["type"].as_str()).collect();
    for t in ["status", "spectrum", "log", "concluded", "stats", "rfDetail", "decodeDetail"] {
        assert!(types.contains(t), "no {t} message (got {types:?})");
    }
    assert!(msgs.iter().any(|m| m["type"] == "status" && !m["calls"].as_array().unwrap().is_empty()), "no status with a call in it");
    let stats = msgs.iter().rfind(|m| m["type"] == "stats").unwrap();
    assert!(stats["values"]["src/rtlsdr-00000201/noise"].is_number(), "by the radio it opened: {stats}");
    assert!(stats["values"]["sys/conv/calls"].is_number() || stats["values"]["all/calls"].is_number(), "{stats}");
    check_all("FromRecorder", &msgs);
}

/// A system's log lines come on its own topic (`log:<shortName>`, its Radio system page's) with only its lines, and
/// on `log` with every line (the recorder's own too): each only while something watches it.
#[test]
fn a_systems_log_lines_come_on_its_own_topic() {
    let run = |topics: &[&str]| {
        let mut s = Session::new(conventional_config(), &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
        s.set_topics(trunk_app::stats::Topics::new(topics.iter().map(|t| t.to_string())));
        let (mut out, mut logs) = (Vec::new(), Vec::new());
        let mut take = |out: &mut Vec<Output>| {
            for o in out.drain(..) {
                if let Output::Topic { topic, msg: ToClient::Log { lines } } = o {
                    logs.push((topic, lines));
                }
            }
        };
        air(2_400_000.0, 4.5, |iq, t| {
            s.push_iq(0, iq, 0, 1.75e12 + t * 1000.0);
            s.poll(1.75e12 + t * 1000.0, &mut out);
            take(&mut out);
        });
        s.source_error(0, "a test error", Some(std::time::Duration::from_secs(4)));
        s.poll(1.75e12 + 5000.0, &mut out);
        s.finish(&mut out);
        take(&mut out);
        logs
    };
    let own = run(&["log:conv"]);
    assert!(own.iter().any(|(_, l)| !l.is_empty()), "its lines");
    assert!(own.iter().all(|(t, l)| t == "log:conv" && l.iter().all(|l| l.system.as_deref() == Some("conv"))), "{own:?}");
    let all = run(&["log"]);
    assert!(all.iter().all(|(t, _)| t == "log"));
    assert!(all.iter().flat_map(|(_, l)| l).any(|l| l.system.is_none() && l.text.contains("a test error")), "the recorder's own line too");
    assert!(run(&["log:other"]).is_empty(), "another system's page: none of these");
}

/// An RTL-SDR hands over 131,072 samples at a time (55 ms at 2.4 MS/s), each
/// a few ms late: the rate shown for it holds steady, not a chunk more or less
/// a window; and falls when it goes quiet.
#[test]
fn a_chunky_radio_shows_a_steady_rate() {
    let epoch = 1.75e12;
    let mut s = Session::new(conventional_config(), &Default::default(), epoch, &|_| None, |_| 0).unwrap();
    let (mut out, mut msgs) = (Vec::new(), Vec::new());
    let chunk = vec![127u8; 2 * 131_072];
    let rate = |msgs: &[Value]| msgs.iter().rfind(|m| m["type"] == "status").unwrap()["sources"][0]["rateMeasured"].as_f64().unwrap();
    let mut now = 0.0;
    let mut rates = Vec::new();
    for k in 1..=200 {
        let at = k as f64 * 131_072.0 / 2.4e6 * 1000.0 + [0.0, 4.0, 1.0, 7.0, 2.0][k % 5];
        while now < at {
            s.poll(epoch + now, &mut out);
            now += 20.0;
        }
        s.push_iq(0, IqSlice::U8(&chunk), 0, epoch + at);
        texts(&mut out, &mut msgs);
        if now > 6000.0 {
            rates.push(rate(&msgs));
        }
    }
    assert!(rates.iter().all(|r| (r / 2.4e6 - 1.0).abs() < 0.002), "{rates:?}");
    for _ in 0..350 {
        s.poll(epoch + now, &mut out);
        now += 20.0;
    }
    texts(&mut out, &mut msgs);
    assert!(rate(&msgs) < 0.1 * 2.4e6, "{}", rate(&msgs));
}

/// A radio whose first samples come 3 s after recording starts (a USRP
/// loading its FPGA, say): the session sets its clock from the wall clock,
/// so a transmission 0.5 s into its samples is saved as 3.5 s in, not 0.5 s.
#[test]
fn a_late_radio_keeps_to_the_wall_clock() {
    let epoch = 1.75e12;
    // When the call starts, ms after the recording did.
    let start_of = |cfg: Config| {
        let mut s = Session::new(cfg, &Default::default(), epoch, &|_| None, |_| 0).unwrap();
        let mut out = Vec::new();
        s.poll(epoch, &mut out);
        let mut files = Vec::new();
        air(2_400_000.0, 4.5, |iq, t| {
            s.push_iq(0, iq, 0, epoch + 3000.0 + t * 1000.0);
            s.poll(epoch + 3000.0 + t * 1000.0, &mut out);
            files.extend(out.drain(..).filter_map(|o| if let Output::File { record, .. } = o { Some(record) } else { None }));
        });
        s.finish(&mut out);
        files.extend(out.drain(..).filter_map(|o| if let Output::File { record, .. } = o { Some(record) } else { None }));
        files.first().expect("a call").start_time_ms as f64 - epoch
    };
    let radio = start_of(conventional_config());
    assert!((radio - 3500.0).abs() < 100.0, "the call starts {radio} ms in");
    // A capture played as fast as it can be keeps its own time.
    let mut replay = conventional_config();
    replay.sources = vec![trunk_app::config::Source { id: Default::default(), kind: crate::config::SourceKind::File { path: "x.cu8".into(), realtime: false, format: None }, center_hz: 155_000_000.0, rate_hz: 2_400_000.0, ppm: 0.0, auto_tune: false, guard_hz: trunk_app::config::DEFAULT_GUARD_HZ, name: String::new() }];
    let file = start_of(replay);
    assert!((file - 500.0).abs() < 100.0, "the replayed call starts {file} ms in");
}

/// An engine running 2 s behind its radio (samples queued for it): each
/// buffer is timed by when the driver handed it over, so the call still
/// starts 0.5 s in, not 2.5 s.
#[test]
fn a_busy_engine_does_not_make_the_radio_look_late() {
    let epoch = 1.75e12;
    let mut s = Session::new(conventional_config(), &Default::default(), epoch, &|_| None, |_| 0).unwrap();
    let mut out = Vec::new();
    s.poll(epoch, &mut out);
    let mut files = Vec::new();
    air(2_400_000.0, 4.5, |iq, t| {
        s.push_iq(0, iq, 0, epoch + t * 1000.0);
        s.poll(epoch + 2000.0 + t * 1000.0, &mut out);
        files.extend(out.drain(..).filter_map(|o| if let Output::File { record, .. } = o { Some(record) } else { None }));
    });
    s.finish(&mut out);
    files.extend(out.drain(..).filter_map(|o| if let Output::File { record, .. } = o { Some(record) } else { None }));
    let start = files.first().expect("a call").start_time_ms as f64 - epoch;
    assert!((start - 500.0).abs() < 100.0, "the call starts {start} ms in");
}

/// What one transmission (0.5–2.5 s in) came to, with the host's wall clock
/// reading `correction(t)` ms more than the recording's clock at `t` s.
struct WallRun {
    record: trunk_recorder_plugin::CallRecord,
    /// The live call's start, as plugins were told it (Unix s).
    told_start: f64,
    /// What the log said.
    logs: Vec<String>,
    /// What each `correct_wall_clock` answered.
    moved: Vec<bool>,
}

fn wall_run(cfg: Config, correction: impl Fn(f64) -> f64) -> WallRun {
    let epoch = 1.75e12;
    let mut s = Session::new(cfg, &Default::default(), epoch, &|_| None, |_| 0).unwrap();
    s.plugin_topics.calls = true;
    let (mut out, mut files, mut told, mut logs, mut moved) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut take = |out: &mut Vec<Output>| {
        for o in out.drain(..) {
            match o {
                Output::File { record, .. } => files.push(record),
                Output::Plugin(trunk_recorder_plugin::HostMessage::CallStart(c)) => told.push(c.start_time),
                Output::Log(trunk_app::log::Record { body: trunk_app::log::Body::Text(t), .. }) => logs.push(t),
                _ => {}
            }
        }
    };
    s.poll(epoch, &mut out);
    air(2_400_000.0, 4.5, |iq, t| {
        s.push_iq(0, iq, 0, epoch + t * 1000.0);
        moved.push(s.correct_wall_clock(correction(t)));
        s.poll(epoch + t * 1000.0, &mut out);
        take(&mut out);
    });
    s.finish(&mut out);
    take(&mut out);
    assert_eq!(files.len(), 1, "one call");
    WallRun { record: files.remove(0), told_start: *told.first().expect("its start told"), logs, moved }
}

/// The recording's clock never jumps, and on macOS runs at the crystal's rate
/// rather than the corrected one, so after a day it can be seconds off the
/// wall clock. Call times follow the wall clock all the same — no Stop and
/// Start — however it moves meanwhile: a call's length, and what plugins were
/// told of it while it was up, are as they'd be had it not moved.
#[test]
fn call_times_follow_the_wall_clock_not_the_recordings() {
    let plain = wall_run(conventional_config(), |_| 0.0);
    let length = |r: &trunk_recorder_plugin::CallRecord| r.stop_time_ms - r.start_time_ms;
    let told_less_record = |w: &WallRun| w.told_start * 1000.0 - w.record.start_time_ms as f64;
    // A day of a crystal 50 ppm slow (4.3 s), still drifting — sped up, 20 ms a second, to move during the call.
    let drift = wall_run(conventional_config(), |t| 4320.0 + 20.0 * t);
    let shift = (drift.record.start_time_ms - plain.record.start_time_ms) as f64;
    assert!((shift - (4320.0 + 20.0 * 0.5)).abs() < 25.0, "by the wall clock at the call's start: moved {shift} ms");
    assert_eq!(length(&drift.record), length(&plain.record), "its length as on the air");
    assert!((told_less_record(&drift) - told_less_record(&plain)).abs() < 1.0, "told as recorded");
    assert!(drift.logs.iter().any(|l| l.contains("The wall clock moved +4.320 s")), "the first correction is a step: {:?}", drift.logs);
    assert_eq!(drift.logs.iter().filter(|l| l.contains("The wall clock moved")).count(), 1, "drift isn't logged, ms by ms");
    assert!(drift.moved.iter().filter(|m| **m).count() > 10, "followed while recording");
    // Stepped 10 s ahead (or slept) mid-call, then 3 s back: that call is whole, by the clock it began under.
    let step = wall_run(conventional_config(), |t| if t >= 2.0 { 7000.0 } else if t >= 1.5 { 10_000.0 } else { 0.0 });
    assert_eq!((step.record.start_time_ms, step.record.stop_time_ms), (plain.record.start_time_ms, plain.record.stop_time_ms));
    assert_eq!(step.record.src_list.iter().map(|x| x.time).collect::<Vec<_>>(), plain.record.src_list.iter().map(|x| x.time).collect::<Vec<_>>());
    assert!((told_less_record(&step) - told_less_record(&plain)).abs() < 1.0);
    assert!(step.logs.iter().any(|l| l.contains("+10.000 s")) && step.logs.iter().any(|l| l.contains("-3.000 s")), "{:?}", step.logs);
}

/// A capture played as fast as it can be has no wall clock to keep to: its
/// calls keep the capture's own time, whatever the host's clock does.
#[test]
fn a_fast_replay_ignores_the_wall_clock() {
    let mut replay = conventional_config();
    replay.sources = vec![trunk_app::config::Source { id: Default::default(), kind: crate::config::SourceKind::File { path: "x.cu8".into(), realtime: false, format: None }, center_hz: 155_000_000.0, rate_hz: 2_400_000.0, ppm: 0.0, auto_tune: false, guard_hz: trunk_app::config::DEFAULT_GUARD_HZ, name: String::new() }];
    let plain = wall_run(replay.clone(), |_| 0.0);
    let moved = wall_run(replay, |_| 10_000.0);
    assert_eq!(moved.record.start_time_ms, plain.record.start_time_ms);
    assert!(moved.moved.iter().all(|m| !m));
}

#[test]
fn a_wall_clock_correction_that_isnt_one_is_ignored() {
    let mut s = Session::new(conventional_config(), &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
    for nonsense in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, 0.4, -0.4] {
        assert!(!s.correct_wall_clock(nonsense), "{nonsense}");
    }
    assert!(s.correct_wall_clock(5.0));
    assert!(!s.correct_wall_clock(5.5), "within a ms of the last");
    let mut out = Vec::new();
    s.poll(1.75e12, &mut out);
    assert!(!out.iter().any(|o| matches!(o, Output::Log(trunk_app::log::Record { body: trunk_app::log::Body::Text(t), .. }) if t.contains("wall clock moved"))), "5 ms is drift, not a step");
}

/// AutoTune starts from the last run's score, moved by the ppm set since,
/// and the file isn't rewritten until something is measured.
#[test]
fn autotune_starts_from_the_saved_score() {
    let mut cfg = conventional_config();
    cfg.sources[0] = serde_json::from_value(json!({ "id": 1, "type": "rtlsdr", "serial": "", "centerHz": 155000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 2, "autoTune": true })).unwrap();
    let mut s = Session::new(cfg, &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
    s.load_tune(r#"{"1": {"errorPpm": 3.0, "atPpm": 1}, "2": {"errorPpm": -1.0, "atPpm": 0}}"#);
    assert!(!s.due(1.75e12, true).iter().any(|x| matches!(x, trunk_app::saving::Saved::Tune(_))), "nothing new to save");
    let (mut out, mut msgs) = (Vec::new(), Vec::new());
    s.poll(1.75e12, &mut out);
    texts(&mut out, &mut msgs);
    let status = msgs.iter().find(|m| m["type"] == "status").expect("a status");
    let src = &status["sources"][0];
    assert_eq!((src["tunePpm"].as_f64(), src["tuneSeeded"].as_bool()), (Some(4.0), Some(true)), "{src}");
    // The settings it runs with; no ppm to set until something is measured.
    assert_eq!((src["settings"]["ppm"].as_f64(), src["settings"]["autoTune"].as_bool()), (Some(2.0), Some(true)), "{src}");
    assert!(src["ppmApply"].is_null(), "{src}");
}

/// A source the config's channels don't need, and no call has used, says so.
#[test]
fn a_source_nothing_needs_is_unused() {
    let mut cfg = conventional_config();
    let spare: trunk_app::config::Source = serde_json::from_value(json!({ "type": "rtlsdr", "serial": "2", "centerHz": 460000000, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0 })).unwrap();
    cfg.sources.push(spare);
    let mut s = Session::new(cfg, &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
    let (mut out, mut msgs) = (Vec::new(), Vec::new());
    s.poll(1.75e12, &mut out);
    texts(&mut out, &mut msgs);
    let status = msgs.iter().find(|m| m["type"] == "status").expect("a status");
    let unused: Vec<_> = status["sources"].as_array().unwrap().iter().map(|x| x["unused"].as_bool()).collect();
    assert_eq!(unused, [Some(false), Some(true)], "{status}");
}

/// Without subscriptions, the costly messages aren't made.
#[test]
fn unwatched_topics_are_not_sent() {
    let mut s = Session::new(conventional_config(), &Default::default(), 1.75e12, &|_| None, |_| 0).unwrap();
    let (mut out, mut msgs) = (Vec::new(), Vec::new());
    air(2_400_000.0, 3.0, |iq, t| {
        s.push_iq(0, iq, 0, 1.75e12 + t * 1000.0);
        s.poll(1.75e12 + t * 1000.0, &mut out);
        texts(&mut out, &mut msgs);
    });
    let types: BTreeSet<&str> = msgs.iter().filter_map(|m| m["type"].as_str()).collect();
    for t in ["spectrum", "log", "rfDetail", "decodeDetail"] {
        assert!(!types.contains(t), "{t} sent with nobody watching");
    }
    assert!(types.contains("stats") && types.contains("status"));
}

#[test]
fn a_surveys_messages() {
    let cfg: Config = serde_json::from_value(json!({
        "sources": [{ "type": "file", "path": "x.cu8", "centerHz": 851000000, "rateHz": 2400000, "realtime": false }]
    }))
    .unwrap();
    let mut s = SurveySession::new(&cfg, &Request::from_json(&json!({ "source": 0, "bands": [] }))).unwrap();
    let (mut out, mut msgs) = (Vec::new(), Vec::new());
    air(2_400_000.0, 1.0, |iq, t| {
        while s.command().is_some() {
            s.survey().tuned(851e6);
        }
        s.survey().push_iq(iq);
        s.poll(t * 1000.0, &mut out);
        texts(&mut out, &mut msgs);
    });
    msgs.push(ToClient::Survey(body(s.snapshot())).to_value());
    msgs.push(crate::survey::idle().to_value());
    assert!(msgs.iter().any(|m| m["type"] == "surveySpectrum"));
    // A carrier on throughout (the transmission alone): on the list of signals found.
    let shared = trunk_app::stats::Shared::new();
    let mut s = SurveySession::on(shared.clone(), &cfg, &Request::from_json(&json!({ "source": 0, "bands": [] }))).unwrap();
    air(2_400_000.0, 2.4, |iq, t| {
        while s.command().is_some() {
            s.survey().tuned(851e6);
        }
        if t > 0.55 {
            s.survey().push_iq(iq);
            s.poll(t * 1000.0, &mut out);
        }
    });
    // Over: what it found is told, and kept for the next run and the next scan.
    s.survey().finish();
    s.end(5000.0, &mut out);
    texts(&mut out, &mut msgs);
    let told = msgs.iter().rfind(|m| m["type"] == "found").expect("the signals found").clone();
    assert_eq!(told["signals"][0]["heard"], 1, "{told}");
    let kept: Vec<_> = shared.unsaved_lists().into_iter().filter_map(|x| match x { trunk_app::saving::Saved::Found(t) => Some(t), _ => None }).collect();
    let next = trunk_app::stats::Shared::new();
    next.load_lists("", &kept[0]);
    assert_eq!(next.lists()[1].to_value(), told, "as it was told");
    // Kept going: which pass it is on, and what it hears on the same list.
    let shared = trunk_app::stats::Shared::new();
    let mut s = SurveySession::on(shared.clone(), &cfg, &Request::from_json(&json!({ "source": 0, "bands": [], "repeat": true }))).unwrap();
    air(2_400_000.0, 2.4, |iq, t| {
        if t > 0.55 {
            s.survey().push_iq(iq);
            s.poll(t * 1000.0, &mut out);
        }
    });
    let snap = s.snapshot();
    assert_eq!((&snap["progress"]["pass"], &snap["candidates"]), (&json!(1), &json!([])));
    msgs.push(ToClient::Survey(body(snap)).to_value());
    s.survey().finish();
    s.end(5000.0, &mut out);
    texts(&mut out, &mut msgs);
    assert_eq!(shared.found.lock().unwrap().items().len(), 1);
    // Looking for a system's sites, on a spare radio (a capture here): its sites judged as it goes.
    let req = json!({
        "source": 0, "radio": { "type": "file", "path": "y.cu8", "centerHz": 452000000, "rateHz": 2400000, "realtime": false },
        "lookFor": { "sites": [{ "label": "a", "freqsHz": [452100000], "expect": {} }, { "label": "far", "freqsHz": [470500000], "expect": {} }], "type": "dmr", "listenS": 0.5 },
    });
    let mut s = SurveySession::new(&cfg, &Request::from_json(&req)).unwrap();
    air(2_400_000.0, 1.0, |iq, _| s.survey().push_iq(iq));
    let snap = s.snapshot();
    assert_eq!(snap["source"], Value::Null);
    assert_eq!(snap["radio"], "file y.cu8");
    assert_eq!(snap["lookFor"]["freqs"], 2);
    assert_eq!(snap["sites"][0]["verdict"], "inactive", "{}", snap["sites"]);
    assert_eq!(snap["sites"][1]["verdict"], "notChecked");
    assert_eq!(snap["sites"][1]["why"], "outside what this radio tunes");
    msgs.push(ToClient::Survey(body(snap)).to_value());
    check_all("FromRecorder", &msgs);
}

/// A spare radio scans beside the recording; one a source names is refused (two can't open it).
#[test]
fn a_spare_radio_is_one_no_source_names() {
    let dir = std::env::temp_dir().join(format!("trunk-pro-spare-{}", std::process::id()));
    let cfg: Config = serde_json::from_value(json!({ "sources": [{ "type": "rtlsdr", "serial": "1", "centerHz": 851000000, "rateHz": 2400000, "gainDb": 30, "agc": false, "ppm": 0 }] })).unwrap();
    let ctx = ctx(cfg.clone(), &dir);
    let req = Request::from_json(&json!({ "source": 0, "radio": { "type": "rtlsdr", "serial": "1", "centerHz": 0, "rateHz": 2400000, "gainDb": 30, "agc": false, "ppm": 0 } }));
    let e = ctx.begin_survey(cfg, req).unwrap_err();
    assert!(e.contains("is Source 1 of the recorder"), "{e}");
    let rtl = |serial: &str| -> trunk_app::config::Source { serde_json::from_value(json!({ "type": "rtlsdr", "serial": serial, "centerHz": 0, "rateHz": 2400000, "gainDb": 30, "agc": false, "ppm": 0 })).unwrap() };
    assert!(rtl("1").may_be(&rtl("1")) && rtl("").may_be(&rtl("2")) && !rtl("1").may_be(&rtl("2")));
}

pub(crate) fn ctx(cfg: Config, dir: &Path) -> Arc<crate::runtime::Ctx> {
    let name = format!("ctx-{}", dir.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned()));
    ctx_with(cfg, dir, |_| crate::db::Db::for_test_with_batch(&name, std::time::Duration::from_secs(1)).0)
}

/// As [`ctx`], with the call store `db` makes on the hub.
pub(crate) fn ctx_with(mut cfg: Config, dir: &Path, db: impl FnOnce(crate::runtime::Hub) -> crate::db::Db) -> Arc<crate::runtime::Ctx> {
    let (hub, _) = tokio::sync::broadcast::channel(16);
    let shared = trunk_app::stats::Shared::new();
    let db = db(hub.clone());
    // (As a config read or set has them, its new ids its own from then on: [`crate::server::accept`].)
    cfg.assign_system_ids();
    cfg.keep_ids_from(0);
    db.set_systems(&cfg);
    let series = Arc::new(Mutex::new(trunk_app::stats::History::new(crate::statstore::memory_minutes(&db))));
    let _ = shared.history.set(series.clone());
    let opened_storage = cfg.storage.clone();
    let ctx = Arc::new(crate::runtime::Ctx {
        config_path: dir.join("config.json"),
        config: Mutex::new(cfg),
        config_version: std::sync::atomic::AtomicU64::new(1),
        names: Mutex::new(Default::default()),
        hub: hub.clone(),
        lifecycle: Mutex::new(crate::runtime::Lifecycle::default()),
        phase: Mutex::new(crate::runtime::PhaseInfo::default()),
        run: Mutex::new(None),
        recent: Mutex::new(Default::default()),
        dropped: Mutex::new(Default::default()),
        db,
        opened_storage,
        quit: tokio::sync::Notify::new(),
        leaving: Default::default(),
        updater: Default::default(),
        interfaces_due: tokio::sync::Notify::new(),
        survey_last: Mutex::new(None),
        tune: Default::default(),
        products: Default::default(),
        radioreference: Default::default(),
        plugins: crate::plugins::manage::Plugins::new(hub.clone(), shared.clone()),
        bind: std::net::Ipv4Addr::LOCALHOST.into(),
        bind_flag: false,
        reach_names: Default::default(),
        interfaces: crate::interfaces::Interfaces::new(None, 8080),
        shared,
        series: series.clone(),
        store: crate::statstore::Store::start(series, crate::db::Db::disabled(), 0, false),
        topics: Mutex::new(Default::default()),
        opus: Default::default(),
        engine: Mutex::new(None),
        host_last: Mutex::new(None),
        problems: Default::default(),
        calls_now: Default::default(),
        reach_last: Mutex::new(None),
        spool: Mutex::new(None),
        folders: Default::default(),
        taps: Default::default(),
        clock: Default::default(),
        unlocked: Default::default(),
        iq: Default::default(),
        // (Its state kept beside the config, as the recorder's is.)
        sessions: crate::access::Sessions::fresh_in(dir),
        passkeys: Default::default(),
        cloudflare: Default::default(),
        tls: Default::default(),
        advertiser: Default::default(),
        radios_asked: Default::default(),
        tetra_codec: trunk_app::tetra_codec::TetraCodec::beside(&dir.join("config.json")),
    });
    ctx
}

/// A source's roll-off, from a capture of noise; and why it couldn't be had.
#[test]
fn a_source_profile() {
    let path = std::env::temp_dir().join(format!("trunk-pro-profile-{}.cu8", std::process::id()));
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let noise: Vec<u8> = (0..2_400_000 * 2 * 2)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            // Roughly Gaussian (a sum of four), around the middle.
            (96 + (0..4).map(|k| (seed >> (k * 8)) as u8 as u32 / 4).sum::<u32>() / 2) as u8
        })
        .collect();
    std::fs::write(&path, noise).unwrap();
    let cfg: Config = serde_json::from_value(json!({
        "sources": [{ "type": "file", "path": path.display().to_string(), "centerHz": 851000000, "rateHz": 2400000, "realtime": false }]
    }))
    .unwrap();
    let ok = crate::profile::run(&cfg, &trunk_app::profile::Request { source: 0, center_hz: 0.0 });
    let _ = std::fs::remove_file(&path);
    assert!(ok["error"].is_null(), "{}", ok["error"]);
    assert_eq!(ok["centerHz"], 851_000_000.0);
    // White noise: flat to the edge.
    assert!(ok["suggestedGuardHz"].as_f64().unwrap() <= 15_000.0, "{}", ok["suggestedGuardHz"]);
    let missing = crate::profile::run(&cfg, &trunk_app::profile::Request { source: 3, center_hz: 0.0 });
    assert!(missing["error"].is_string());
    check_all("FromRecorder", &[ok, missing]);
}

/// The server's own messages: hello, config, state, devices, radios,
/// plugins, the plugin store, a folder, a Trunk Recorder config.
#[test]
fn the_servers_messages() {
    let dir = std::env::temp_dir().join(format!("trunk-pro-protocol-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(
        dir.join("config.json"),
        r#"{ "sources": [{ "center": 851000000, "rate": 2400000, "driver": "osmosdr", "device": "rtl=0" }],
             "systems": [{ "shortName": "x", "type": "p25", "control_channels": [851012500], "talkgroupsFile": "tg.csv" }] }"#,
    )
    .unwrap();
    std::fs::write(dir.join("tg.csv"), "Decimal,Hex,Alpha Tag,Mode,Description,Tag,Category\n101,65,Fire,D,Fire,Fire,Fire\n").unwrap();

    // A config with a bit of everything.
    let mut cfg = conventional_config();
    let more: Config = serde_json::from_value(json!({
        "sources": [
            { "type": "rtlsdr", "serial": "", "centerHz": 0, "rateHz": 2400000, "gainDb": 25, "agc": false, "ppm": 0, "autoTune": true },
            { "type": "usrp", "args": "", "centerHz": 0, "rateHz": 8000000, "gainDb": 30, "agc": false, "antenna": "RX2", "ppm": 0 },
            { "type": "airspy", "serial": "", "centerHz": 0, "rateHz": 10000000, "gainMode": "linearity", "gainStep": 12, "lnaStep": 0, "mixerStep": 0, "vgaStep": 0, "agc": false, "biasTee": false, "ppm": 0 },
            { "type": "rtlsdr", "serial": "", "address": "raspberrypi.local", "centerHz": 0, "rateHz": 2400000, "gainDb": 30, "agc": false, "biasTee": false, "ppm": 0 },
            { "type": "spyserver", "address": "192.168.1.20:5555", "centerHz": 0, "rateHz": 2500000, "iqFormat": "cs16", "gain": 14, "digitalGainDb": 12, "ppm": 0 },
            { "type": "soapy", "args": "driver=hackrf", "centerHz": 0, "rateHz": 8000000, "agc": false, "gainDb": null, "gains": { "LNA": 16 }, "antenna": "", "settings": "", "ppm": 0 },
            { "type": "file", "path": "x.cu8", "centerHz": 851000000, "rateHz": 2400000, "realtime": true, "format": "cu8" }
        ],
        "systems": [
            { "shortName": "p25", "recording": { "minCallS": 2 }, "sites": [{ "controlChannelsHz": [851012500] }, { "name": "p25-2", "controlChannelsHz": [851512500] }] },
            { "shortName": "dmr", "type": "dmr", "sites": [{ "controlChannelsHz": [452175000], "lcnTableHz": { "101": 452275000 }, "colorCode": 1 }] },
            { "shortName": "smartnet", "type": "smartnet", "sites": [{ "controlChannelsHz": [856112500], "bandplan": "800_standard" }] }
        ]
    }))
    .unwrap();
    cfg.sources.extend(more.sources);
    cfg.systems = more.systems;
    cfg.assign_system_ids();
    let p25 = cfg.id_of("p25").unwrap();
    cfg.server.allowed_origins = vec!["http://localhost:3000".into()];
    cfg.server.interfaces.insert("wall".into(), trunk_app::config::Interface { port: 8081, path: "ui/wall".into(), ..Default::default() });
    cfg.server.interfaces.insert("trunkamp".into(), trunk_app::config::Interface { port: 8082, access: trunk_app::config::ApiAccess::Control, ..Default::default() });
    let secret = crate::access::add_user(&mut cfg.server.auth, "luke", trunk_app::config::ApiAccess::Control).unwrap();
    cfg.server.auth.anonymous = Some(trunk_app::config::ApiAccess::Listen);

    let ctx = ctx(cfg.clone(), &dir);
    // Something in the registry and the history to ask about.
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    {
        let mut r = ctx.shared.radio.lock().unwrap();
        let c = trunk_core::trunk::Call {
            talkgroup: 101,
            start_s: 0.0,
            last_update_s: 4.0,
            sources: vec![trunk_core::trunk::CallSource { src: 7, ..Default::default() }, trunk_core::trunk::CallSource { src: 8, time_s: 2.0, ..Default::default() }],
            ..Default::default()
        };
        r.call_start(p25, &c, None, now - 10);
        r.call_end(p25, &c, now - 6);
        r.unit(p25, &trunk_recorder_plugin::UnitEvent { unit: 7, talkgroup: Some(101), what: trunk_recorder_plugin::UnitWhat::Affiliation, ..Default::default() }, None, now);
        r.concluded(p25, &serde_json::from_value(json!({ "freq": 851_012_500u64, "snr": 18.5, "errorList": [{ "frames": 50, "error_count": 2, "bad_frames": 0 }] })).unwrap(), Some(trunk_core::trunk::SiteId(1)), now);
    }
    ctx.series.lock().unwrap().insert(&trunk_app::stats::Rollup { t: now / 60 * 60, values: [("sys/p25/cc/good".to_string(), [30.0, 28.0, 33.0])].into() });
    {
        use trunk_app::problems::{About, Edge, Level, Problem, What};
        use trunk_app::stats::{MonitorEvent, Named};
        let raised = |about, level, what, named| ctx.event(MonitorEvent::edge(Edge::Raised(Problem { about, level, what, since: now as f64 }), named));
        raised(About::Site(2), Level::Error, What::ControlLost { hz: Some(851_012_500.0) }, Named { system: Some("p25".into()), site: Some("south".into()), ..Default::default() });
        raised(About::Plugin("openmhz".into()), Level::Warning, What::PluginState { message: "3 uploads waiting".into() }, Named::default());
        raised(About::Folder("recordings".into()), Level::Error, What::Unwritable { why: "Disk full".into(), lost: 2 }, Named::default());
    }
    let folder = dir.join("recordings").display().to_string();
    let mut agg = trunk_app::stats::Aggregator::default();
    let mut platform = crate::platform::Platform::new(vec![crate::platform::Watched { name: "data", path: dir.clone() }], Arc::new(crate::platform::Probes::default()), Default::default());
    agg.begin(now as f64);
    let mut p = platform.sample(&mut agg, true);
    p["update"] = json!({ "version": "99.0.0", "url": "https://github.com/x/y/releases/tag/v99.0.0", "install": ctx.updater.how() });
    ctx.updater.tell(&ctx, trunk_app::protocol::UpdateState { stage: trunk_app::protocol::UpdateStage::Failed, version: Some("99.0.0".into()), message: Some("why".into()), findings: vec![] });
    let problems = {
        use trunk_app::problems::{About, Level, Problem, What};
        let at = |about, level, what| Problem { about, level, what, since: now as f64 };
        [at(About::Disk("data".into()), Level::Warning, What::DiskFull { used_pct: 92.0 }), at(About::Plugin("openmhz".into()), Level::Error, What::ServiceDown { name: "OpenMHz".into(), error: "timed out".into() }), at(About::Computer, Level::Warning, What::MemoryShort { used_pct: None })]
    };
    *ctx.host_last.lock().unwrap() = Some(crate::monitor::message(now as f64, &agg, p, &problems));
    *ctx.reach_last.lock().unwrap() = Some(ToClient::Reach(trunk_app::protocol::body(json!({ "now": { "address": "0.0.0.0", "listen": "every" }, "saved": { "address": "0.0.0.0", "listen": "every" }, "flag": false, "routes": [{ "via": "network", "url": "http://192.168.1.5:8080", "public": false, "direct": true }] }))));
    let unit_names = trunk_core::trunk::read_unit_names("7,Engine 7\n").unit_names;
    *ctx.names.lock().unwrap() = [(p25, trunk_app::config::SystemNames { talkgroups: trunk_core::trunk::parse_rows("101,Fire Dispatch\n"), unit_names })].into();
    // (The name book knows the systems as the server sets it from the config.)
    ctx.shared.names.lock().unwrap().set_config(&cfg, &Default::default());
    // The greeting: hello last, after how things are now; less of it for listen access.
    let heard = |control| {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let access = if control { trunk_app::config::ApiAccess::Control } else { trunk_app::config::ApiAccess::Listen };
        let msgs = rt.block_on(crate::server::greeting(&ctx, access, control.then(|| "luke".to_string())));
        msgs.iter().filter_map(|m| crate::server::text_for(&crate::runtime::Out::of(m), control).map(|t| t.to_string())).map(|t| serde_json::from_str::<Value>(&t).unwrap()).collect::<Vec<Value>>()
    };
    let (greeting, listening) = (heard(true), heard(false));
    let kinds = |g: &[Value]| g.iter().map(|m| m["type"].as_str().unwrap().to_string()).collect::<Vec<String>>();
    let (all, some) = (kinds(&greeting), kinds(&listening));
    assert_eq!(all.last().map(String::as_str), Some("hello"));
    assert_eq!(all.iter().filter(|k| *k == "monitorEvent").count(), 3);
    for k in ["state", "config", "talkgroups", "heard", "found", "history", "radios", "survey", "host", "reach", "keys", "update", "plugins", "interfaces"] {
        assert!(all.iter().any(|a| a == k), "the greeting has no {k}: {all:?}");
    }
    // (`radios`: SoapyRemote servers found on the network, device arguments, driver search paths;
    // no View page reads them.)
    for k in ["radios", "keys", "update", "plugins", "interfaces", "reach"] {
        assert!(!some.iter().any(|a| a == k), "a listen-only greeting has {k}");
    }
    // `host` is every connection's heartbeat (transport.ts's frozen and behind checks): it goes to
    // all of them, listen-only and watching no topics, stamped with the server's clock; a
    // listen-only one gets its figures without where on the computer things are kept.
    let host = ctx.host_last.lock().unwrap().clone().unwrap();
    assert!(matches!(crate::runtime::Out::of(&host), crate::runtime::Out::Split { .. }), "host is sent to every connection, as each may have it");
    assert!(!listening.iter().find(|m| m["type"] == "host").unwrap().to_string().contains(&dir.display().to_string()), "a listen-only connection is told no folder of the computer");
    assert!(listening.iter().find(|m| m["type"] == "host").unwrap()["t"].is_number());
    // How a copy of the recorder is updated: each way there is, as protocol.ts has them; not told to a listen-only one.
    {
        use crate::update::install::{How, Kind};
        let mut host = greeting.iter().find(|m| m["type"] == "host").unwrap().clone();
        assert!(host["platform"]["update"]["install"]["kind"].is_string());
        for kind in [Kind::Here, Kind::Container, Kind::Unofficial, Kind::Folder, Kind::OutsideApp, Kind::Translocated, Kind::Unsupported] {
            host["platform"]["update"]["install"] = json!(How { kind, why: Some("why".into()), command: Some("command".into()) });
            check_all("FromRecorder", std::slice::from_ref(&host));
        }
        let theirs = &listening.iter().find(|m| m["type"] == "host").unwrap()["platform"]["update"];
        assert!(theirs["version"].is_string() && theirs.get("install").is_none(), "{theirs}");
    }
    // The events replayed are told as their problems are: a plugin's to control access alone, and
    // none names a folder of the computer.
    let events = |g: &[Value]| g.iter().filter(|m| m["type"] == "monitorEvent").map(|m| m["problem"]["about"]["of"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>();
    assert_eq!((events(&greeting), events(&listening)), (vec!["site".to_string(), "plugin".into(), "folder".into()], vec!["site".to_string(), "folder".into()]));
    let told = listening.iter().find(|m| m["problem"]["about"]["of"] == "folder").unwrap();
    assert_eq!((&told["problem"]["what"]["why"], &told["problem"]["what"]["lost"]), (&json!("Disk full"), &json!(2)), "{told}");
    assert!(!listening.iter().filter(|m| m["type"] == "monitorEvent").any(|m| m.to_string().contains(&folder)));
    let host_problems = |g: &[Value]| g.iter().find(|m| m["type"] == "host").unwrap()["problems"].as_array().map_or(0, Vec::len);
    assert_eq!((host_problems(&greeting), host_problems(&listening)), (3, 2), "a listen-only connection isn't told the plugins'");
    assert!(!listening.iter().any(|m| m.to_string().contains("192.168.1.5")) && !listening.iter().find(|m| m["type"] == "host").unwrap()["platform"].as_object().unwrap().contains_key("reach"), "a listen-only connection is told no address of the recorder");
    assert!(greeting.last().unwrap()["configPath"].is_string() && listening.last().unwrap().get("configPath").is_none());
    assert_eq!((&greeting.last().unwrap()["access"], &greeting.last().unwrap()["user"], &listening.last().unwrap()["access"]), (&json!("control"), &json!("luke"), &json!("listen")));
    assert!(listening.last().unwrap().get("user").is_none());
    let config = |g: &[Value]| g.iter().find(|m| m["type"] == "config").unwrap()["config"].clone();
    let sent = |c: Value| serde_json::to_value(crate::access::view::listen_config(&serde_json::from_value(c).unwrap())).unwrap();
    assert_eq!(config(&listening), sent(config(&greeting)));
    assert_ne!(config(&listening), config(&greeting), "and not the whole of it");
    let q = serde_json::from_value(json!({ "id": 1, "series": ["sys/p25/*"], "range": "1h" })).unwrap();
    let mut queries = vec![crate::server::stats_query(&ctx, &q).to_value()];
    assert!(queries[0]["series"]["sys/p25/cc/good"]["v"].is_array(), "{}", queries[0]);
    for q in [
        json!({ "id": 2, "what": "summary" }),
        json!({ "id": 3, "what": "talkgroups", "system": "p25", "hours": 24 }),
        json!({ "id": 4, "what": "units", "system": "p25" }),
        json!({ "id": 5, "what": "tg", "system": "p25", "key": 101 }),
        json!({ "id": 6, "what": "unit", "system": "p25", "key": 7 }),
        json!({ "id": 7, "what": "freqs", "system": "p25", "hours": 24 }),
        json!({ "id": 8, "what": "lengths", "system": "p25", "hours": 24 }),
        json!({ "id": 9, "what": "talkgroups", "system": "nowhere" }),
    ] {
        queries.push(crate::server::radio_query(&ctx, &body(q)).to_value());
    }
    // The call store answers `callsQuery`: a call indexed, then asked for by talkgroup.
    let mut record = crate::db::row::tests::record(9179, now * 1000);
    record.short_name = "p25".into();
    crate::runtime::index_call(&ctx, None, "p25/2026/10/26/9179-1", &record, true, true);
    ctx.db.flush().unwrap();
    let Ok(Command::CallsQuery { id, query }) = Command::parse(r#"{"type":"callsQuery","id":3,"talkgroup":9179}"#) else { panic!("callsQuery") };
    let calls = crate::runtime::calls_query(&ctx, id, &query).to_value();
    assert_eq!((calls["id"].as_i64(), calls["entries"].as_array().map(Vec::len), calls.get("next")), (Some(3), Some(1), None), "{calls}");
    queries.push(calls);
    assert_eq!(queries[2]["rows"][0]["alphaTag"], "", "no talkgroup file for p25 here");
    assert_eq!(queries[4]["talkers"].as_array().map(Vec::len), Some(2));
    // Named from the name book the server keeps (talkgroup files and the config; aliases as saved).
    let files = trunk_app::config::talkgroup_lists([(p25, trunk_core::trunk::parse_rows("Decimal,Hex,Alpha Tag,Mode,Description,Tag,Category\n101,65,FD Dispatch,D,Dispatch,Fire Dispatch,Fire\n"))]);
    ctx.shared.names.lock().unwrap().set_config(&cfg, &files);
    ctx.shared.names.lock().unwrap().set_units(p25, "7,Engine 7\n");
    let named = |q: Value| crate::server::radio_query(&ctx, &body(q)).to_value().to_string();
    assert!(named(json!({ "id": 10, "what": "talkgroups", "system": "p25", "hours": 24 })).contains("FD Dispatch"));
    assert!(named(json!({ "id": 11, "what": "units", "system": "p25" })).contains("Engine 7"));
    let msgs = vec![
        ToClient::Config { config: Box::new(cfg.clone()), version: 2 },
        ToClient::Config { config: Box::default(), version: 1 },
        ToClient::ConfigSaved { version: 3, error: None },
        ToClient::ConfigSaved { version: 3, error: Some("changed elsewhere".into()) },
        crate::runtime::PhaseInfo { phase: trunk_app::protocol::Phase::Running, error: Some("x".into()), ended: false, restart_needed: true, ..Default::default() }.message(),
        crate::runtime::PhaseInfo { app_restart: vec![trunk_app::config::StoreSetting::LowWrite, trunk_app::config::StoreSetting::StatsDays], ..Default::default() }.message(),
        // Every kind's found radios, as their drivers make them: one an open found taken (with when), one a source
        // has open; and the radios on the network: one that said what it is when opened, one that can't be asked.
        {
            use trunk_app::protocol::FoundRadio;
            crate::radio::remember("bladerf", "0123456789abcdef0123456789abcdef", crate::radio::Caps { model: "bladeRF 2.0".into(), rates: Some(crate::radio::Rates::Range { min: 520_834.0, max: 61_440_000.0 }), oversample_rates: Some(crate::radio::Rates::Range { min: 6_250_000.0, max: 122_880_000.0 }), ..Default::default() });
            crate::radio::noted("hackrf", "0000000000000000a06063c8234e7a5f", Some("open HackRF (first): claim_interface: could not open interface for exclusive access"));
            let _held = crate::radio::hold("airspy", "735863DC2F650AE3", trunk_app::config::SourceId(2));
            let found = vec![
                FoundRadio { kind: "rtlsdr".into(), id: "00000201".into(), label: "Blog V4 · SN 00000201".into(), bus: Some("2".into()), ..Default::default() },
                FoundRadio { kind: "rtlsdr".into(), label: "RTL2838UHIDIR".into(), bus: Some("2".into()), ..Default::default() },
                FoundRadio { kind: "hackrf".into(), id: "0000000000000000a06063c8234e7a5f".into(), label: "HackRF One (serial 0000000000000000a06063c8234e7a5f)".into(), ..Default::default() },
                crate::radio::airspy::found_radio(crate::radio::airspy::Lib::Airspy, "735863DC2F650AE3".into(), Some(crate::radio::Caps { model: "R2".into(), rates: Some(crate::radio::Rates::List(vec![10_000_000, 2_500_000])), ..Default::default() })),
                crate::radio::airspy::found_radio(crate::radio::airspy::Lib::Hydrasdr, "1A2B3C4D5E6F7081".into(), None),
                crate::radio::bladerf::found_radio("f2da893abbe57870603b8df72b72f75f", ""),
                crate::radio::bladerf::found_radio("0123456789abcdef0123456789abcdef", "bladeRF 2.0"),
                crate::radio::usrp_found("type=b200,name=,serial=3070E68,product=B200"),
                FoundRadio { kind: "soapy".into(), by: trunk_app::config::Device::Args, id: "driver=sdrplay,serial=2305076A3C".into(), label: "SDRplay Dev0 RSPdx 2305076A3C".into(), driver: Some("sdrplay".into()), ..Default::default() },
            ];
            let m = crate::radio::told_of(found, &network_sources());
            let v = m.to_value();
            let of = |id: &str| v["radios"].as_array().unwrap().iter().find(|r| r["id"] == id).cloned().unwrap_or_default();
            assert!(of("0000000000000000a06063c8234e7a5f")["taken"]["at"].as_u64().is_some_and(|t| t > 1_700_000_000), "taken, with when: {v}");
            assert_eq!((of("735863DC2F650AE3")["openBy"].as_u64(), of("735863DC2F650AE3").get("taken")), (Some(2), None), "open, not taken");
            assert_eq!(of("spy.test")["caps"]["rates"], json!([2_500_000, 1_250_000]));
            assert!(of("127.0.0.1:1")["error"].is_string() && of("127.0.0.1:1")["by"] == "address", "{v}");
            m
        },
        ctx.plugins.list(&cfg),
        crate::plugins::manage::store_message(&crate::plugins::store::built_in()),
        ctx.interfaces.list(&cfg, &ctx.config_path),
        crate::interfaces::store::message(&crate::interfaces::store::REGISTRY.built_in()),
        ToClient::InstallProgress { kind: trunk_app::protocol::StoreKind::Interface, key: "trunkamp".into(), id: "trunkamp".into(), stage: "downloading", message: None },
        ToClient::InstallProgress { kind: trunk_app::protocol::StoreKind::Plugin, key: "a/b".into(), id: String::new(), stage: "failed", message: Some("no release".into()) },
        ToClient::Update(Default::default()),
        ToClient::Update(trunk_app::protocol::UpdateState { stage: trunk_app::protocol::UpdateStage::Ready, version: Some("1.0.0".into()), message: None, findings: vec!["A plugin won't work with it.".into()] }),
        ToClient::Update(trunk_app::protocol::UpdateState { stage: trunk_app::protocol::UpdateStage::Failed, version: Some("1.0.0".into()), message: Some("why".into()), findings: vec![] }),
        crate::server::dir(&dir.display().to_string()),
        crate::server::dir(&dir.join("missing").display().to_string()),
        crate::server::tr_config(&dir.display().to_string()),
        crate::server::tr_config(&dir.join("nothing.json").display().to_string()),
        // A call lost: a write that failed (the platform's), and one no radio took (the session's own are made by a run above).
        ToClient::CallDropped(trunk_app::protocol::DroppedCall::of(&trunk_recorder_plugin::CallRecord { call_num: 178_192, short_name: "wmata".into(), talkgroup: 34992, freq: 496_612_500, start_time_ms: 1_795_809_540_000, stop_time_ms: 1_795_809_555_000, call_length: 14.9, signal: Some(-61.2), noise: Some(-84.0), ..Default::default() }, None, trunk_core::trunk::CallLoss::NotSaved(trunk_core::trunk::NotSaved::WriteFailed), Some("Disk full: no space left on device".into()))),
        ToClient::CallDropped(trunk_app::protocol::DroppedCall { call_num: 7, system: "dcfd".into(), site: Some("south".into()), talkgroup: 101, alpha_tag: "FD Disp".into(), freq_hz: 853_000_000, source: None, start_time: 1_795_809_540.0, length_s: 3.0, lost: trunk_core::trunk::CallLoss::NotRecorded(trunk_core::trunk::NotRecorded::NoRecorder), detail: None, signal: None, noise: None, voice_frames: None, bad_frames: None }),
        ToClient::TokenCreated { id: 4, name: "luke".into(), secret: Some(secret), error: None },
        ToClient::TokenCreated { id: 5, name: "luke".into(), secret: None, error: Some("There's a user named \"luke\" already.".into()) },
        ToClient::LicenseResult { id: 1, results: vec![json!({ "freqHz": 857_987_500, "historical": false, "licenses": [{ "callSign": "WPXT459", "licensee": "DISTRICT OF COLUMBIA", "serviceCode": "YE", "serviceDesc": null, "freqHz": 857_987_500, "emission": "8K10F1E", "distanceM": 1374, "bearingDeg": 115, "bearingCardinal": "ESE", "city": "WASHINGTON", "state": "DC", "status": "A", "locationKind": "fixed" }] })], error: None },
        ToClient::CallSignResult { id: 3, results: vec![json!({ "callSign": "KNJA391", "licensee": "DISTRICT OF COLUMBIA", "serviceCode": "YE", "serviceDesc": null, "status": "A", "city": "WASHINGTON", "state": "DC" })], error: None },
        ToClient::LicenseResult { id: 2, results: vec![], error: Some("Couldn't reach https://trunkrecorder.pro".into()) },
        ToClient::Subscribed { topics: vec!["spectrum:0".into(), "log".into()] },
        ToClient::TalkgroupEdited { system: "dcfd".into(), talkgroup: 101, edit: trunk_app::protocol::TalkgroupEdit { ignore: Some(true), alpha_tag: Some("FD Disp".into()), ..Default::default() }, origin: trunk_core::trunk::Origin::edited(1_762_500_000) },
        ToClient::UnitNames { system: "dcfd".into(), unit_names: trunk_core::trunk::replace_rows(&[], trunk_core::trunk::read_unit_names("1234,Engine 12\n/^7(\\d{3})$/,Medic $1\n").unit_names, Some(&trunk_core::trunk::Origin { name: "units.csv".into(), at: 1_762_500_000, ..Default::default() })) },
        ToClient::UnitNameEdited { system: "dcfd".into(), unit: 1234, name: "Bus 14".into(), origin: trunk_core::trunk::Origin::edited(1_762_500_000) },
        // What the recorder itself logs (logging::to_browsers).
        ToClient::Log { lines: vec![trunk_app::protocol::LogLine { time: Some(1_750_000_000.5), level: Some(trunk_recorder_plugin::Level::Warning), kind: "error".into(), text: "No RAM spool".into(), ..Default::default() }] },
    ];
    let msgs: Vec<Value> = greeting.into_iter().chain(msgs.iter().map(ToClient::to_value)).chain(queries).chain(ctx.shared.recent_events()).collect();
    let _ = std::fs::remove_dir_all(&dir);
    check_all("FromRecorder", &msgs);
}

/// protocol.ts declares the messages [`ToClient`] can be and the commands
/// [`Command`] reads: no more, no fewer.
#[test]
fn every_message_type_is_declared() {
    let names = |v: &[&str]| v.iter().map(|n| n.to_string()).collect::<BTreeSet<String>>();
    let (from, sent) = (declared("FromRecorder"), names(ToClient::TYPES));
    assert_eq!(sent.difference(&from).collect::<Vec<_>>(), Vec::<&String>::new(), "sent but not in protocol.ts's FromRecorder");
    assert_eq!(from.difference(&sent).collect::<Vec<_>>(), Vec::<&String>::new(), "in protocol.ts's FromRecorder but never sent");
    let (to, read) = (declared("ToRecorder"), names(Command::TYPES));
    assert_eq!(read.difference(&to).collect::<Vec<_>>(), Vec::<&String>::new(), "read but not in protocol.ts's ToRecorder");
    assert_eq!(to.difference(&read).collect::<Vec<_>>(), Vec::<&String>::new(), "in protocol.ts's ToRecorder but not read");
}

/// The names a type is sent as: each of `all`, then the one it reads a name it doesn't know as (an
/// SDK enum's `Other`, sent as "other"), which protocol.ts must name too: the web gets it.
fn sent<T: serde::de::DeserializeOwned + serde::Serialize>(all: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut names: Vec<String> = all.into_iter().collect();
    if let Ok(t) = serde_json::from_value::<T>("zz_newer_name".into()) {
        names.push(serde_json::to_value(t).unwrap().as_str().unwrap().to_string());
    }
    names
}

/// protocol.ts names a call's fates as the recorder's enums spell them (`why`, `reason`, `end_reason`).
#[test]
fn the_fates_protocol_ts_names_are_the_recorders() {
    use trunk_core::trunk::{CallEnd, NotRecorded, NotSaved};
    let keys = |ty: &str| schema()["definitions"][ty]["enum"].as_array().unwrap().iter().map(|k| k.as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(keys("NotRecordedWhy"), NotRecorded::ALL.map(|f| f.key().to_string()));
    assert_eq!(keys("NotSavedWhy"), NotSaved::ALL.map(|f| f.key().to_string()));
    assert_eq!(keys("CallEndWhy"), CallEnd::ALL.map(|f| f.key().to_string()));
    assert_eq!(keys("CopyFateKey"), trunk_recorder_plugin::CopyFate::ALL.map(|f| f.key().to_string()));
    // (And where a source's samples are lost: `Lost`'s fields, the schema's spelling of `Record<LossKind, number>`.)
    let lost: Vec<String> = schema()["definitions"]["Lost"]["required"].as_array().unwrap().iter().map(|k| k.as_str().unwrap().to_string()).collect();
    assert_eq!(lost, trunk_app::protocol::LossKind::ALL.map(|k| k.key().to_string()));
    // (And the spans of history a chart asks for.)
    assert_eq!(keys("StatsRange"), trunk_app::protocol::SPANS.map(|s| s.0.to_string()));
    assert_eq!(keys("LogLevel"), sent::<trunk_recorder_plugin::Level>(trunk_recorder_plugin::Level::ALL.map(|l| l.name().to_string())));
    // (And what a call's tones make up.)
    assert_eq!(keys("TonePatternKind"), sent::<trunk_recorder_plugin::PatternKind>(trunk_recorder_plugin::PatternKind::ALL.map(|k| k.name().to_string())));
    // (And what a radio did, as a unit event says it.)
    assert_eq!(keys("UnitKind"), sent::<trunk_recorder_plugin::UnitWhat>(trunk_recorder_plugin::UnitWhat::ALL.map(|w| w.key.to_string())));
    // (And a plugin's states, and what became of a call at one.)
    assert_eq!(keys("PluginState"), sent::<trunk_recorder_plugin::State>(trunk_recorder_plugin::State::ALL.map(|s| s.key().to_string())));
    use trunk_recorder_plugin::Outcome;
    assert_eq!(keys("PluginOutcome"), [Outcome::Ok, Outcome::Skipped, Outcome::Declined, Outcome::Failed].map(|o| serde_json::to_value(o).unwrap().as_str().unwrap().to_string()), "the SDK's Outcome");
    // (And the kinds of system, voice modes, vocoders and survey signals the interface names.)
    assert_eq!(keys("SystemKindName"), sent::<trunk_recorder_plugin::SystemKind>(trunk_recorder_plugin::SystemKind::ALL.map(|k| k.name().to_string())));
    assert_eq!(keys("VoiceModeName"), sent::<trunk_recorder_plugin::VoiceMode>(trunk_recorder_plugin::VoiceMode::ALL.map(|m| m.name().to_string())));
    assert_eq!(keys("CodecName"), sent::<trunk_recorder_plugin::Codec>(trunk_recorder_plugin::Codec::ALL.map(|c| c.key().to_string())));
    // (And what names a found radio, and the fields every one has: the rest are left out when they say nothing.)
    use trunk_app::config::Device;
    assert_eq!(keys("RadioBy"), [Device::Serial, Device::Args, Device::Address].map(|d| d.key().to_string()));
    assert_eq!(keys("RadioBy"), [Device::Serial, Device::Args, Device::Address].map(|d| serde_json::to_value(d).unwrap().as_str().unwrap().to_string()), "as it's sent");
    let required = |ty: &str| schema()["definitions"][ty]["required"].as_array().unwrap().iter().map(|k| k.as_str().unwrap().to_string()).collect::<BTreeSet<_>>();
    let bare = serde_json::to_value(trunk_app::protocol::FoundRadio::default()).unwrap();
    assert_eq!(required("FoundRadio"), bare.as_object().unwrap().keys().cloned().collect(), "a found radio with nothing to say sends what protocol.ts requires");
    let taken = serde_json::to_value(trunk_app::protocol::Taken::default()).unwrap();
    assert_eq!(required("Taken"), taken.as_object().unwrap().keys().cloned().collect());
    let mut survey = keys("SurveyKind");
    survey.sort();
    let mut kinds = trunk_core::identify::Kind::ALL.map(|k| k.as_str().to_string());
    kinds.sort();
    assert_eq!(survey, kinds);
}

/// client.js's table `name` (`export const NAME = { key: number, … };`, comments in it or not).
fn client_table(name: &str) -> Vec<(String, u64)> {
    let js = include_str!("../../../docs/api/client.js");
    let (_, rest) = js.split_once(&format!("export const {name} = {{")).unwrap_or_else(|| panic!("client.js has no {name}"));
    let body: String = rest.split_once("};").unwrap().0.lines().map(str::trim).filter(|l| !l.starts_with("/*")).collect();
    body.split(',').filter_map(|e| e.split_once(':')).map(|(k, v)| (k.trim().to_string(), v.trim().parse().unwrap())).collect()
}

/// Why a connection closed and what a binary message is, as client.js and the README have them, are
/// the recorder's: each one's name and number, none missing, none extra.
#[test]
fn close_codes_and_frame_types_are_the_recorders() {
    use trunk_app::protocol::{Closing, Frame};
    let closings: Vec<_> = Closing::ALL.iter().map(|c| (c.reason().to_string(), u64::from(c.code()))).collect();
    assert_eq!(client_table("CLOSING"), closings, "client.js's CLOSING");
    // (What `closedWhy` may say, as TypeScript is told it.)
    let why: Vec<_> = closings.iter().map(|(r, _)| format!("\"{r}\"")).chain(["\"lost\"".into()]).collect();
    assert!(include_str!("../../../docs/api/client.js").contains(&format!("@typedef {{{}}} ClosedWhy", why.join(" | "))), "client.js's ClosedWhy");
    let table: Vec<_> = README.lines().filter_map(|l| {
        let mut cells = l.strip_prefix("| `4")?.split('|');
        let code = format!("4{}", cells.next()?.trim().trim_end_matches('`'));
        Some((cells.next()?.trim().trim_matches('`').to_string(), code.parse::<u64>().ok()?))
    }).collect();
    assert_eq!(table, closings, "the README's table of close codes");
    let camel = |f: &Frame| { let n = format!("{f:?}"); n[..1].to_lowercase() + &n[1..] };
    assert_eq!(client_table("FRAME"), Frame::ALL.iter().map(|f| (camel(f), *f as u64)).collect::<Vec<_>>(), "client.js's FRAME");
}

/// The event feed's kinds and a problem's kinds, as protocol.ts unions them, are the recorder's:
/// each member's `kind` (a const, or an enum of several), none missing, none extra.
#[test]
fn the_event_and_problem_kinds_in_protocol_ts_are_the_recorders() {
    use trunk_app::stats::MonitorEvent;
    use trunk_recorder_plugin::problem::What;
    let s = schema();
    let kinds = |ty: &str| -> BTreeSet<String> {
        s["definitions"][ty]["anyOf"].as_array().unwrap().iter().flat_map(|m| {
            let m = match m["$ref"].as_str() { Some(r) => &s["definitions"][r.trim_start_matches("#/definitions/")], None => m };
            let k = &m["properties"]["kind"];
            match k["const"].as_str() { Some(c) => vec![c.to_string()], None => k["enum"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect() }
        }).collect()
    };
    assert_eq!(kinds("MonitorEvent"), MonitorEvent::KINDS.iter().map(|k| k.to_string()).collect());
    // One of each kind of problem (a new one won't build until it's here), but Other: a newer recorder's, read.
    let every = |w: &What| match w {
        What::Dropping { .. } | What::RadioError { .. } | What::Clipping { .. } | What::FullScale { .. } | What::GainLow { .. } | What::PpmOff { .. } | What::RateOff { .. }
        | What::NoControlChannel | What::OtherSystem { .. } | What::ControlElsewhere { .. } | What::ControlLost { .. } | What::ControlPoor { .. } | What::UnderUsual { .. }
        | What::NoRecorder | What::OutOfBand | What::NoCodec | What::DecoderStopped { .. } | What::Unwritable { .. } | What::DiskFull { .. } | What::SpoolGone
        | What::SpoolRemoved { .. } | What::SpoolFilling { .. } | What::MemoryShort { .. } | What::CpuBusy { .. } | What::Throttled | What::Hot { .. } | What::HostsDown { .. }
        | What::ClockOff { .. } | What::NoEncoder { .. } | What::StoreOff { .. } | What::WriterStopped | What::WriteFailed { .. } | What::BackupFailed { .. }
        | What::RetentionFailed { .. } | What::PluginProblem { .. } | What::ServiceDown { .. } | What::PluginState { .. } | What::CallsFailing { .. } | What::CallsUnreported { .. } | What::UpdateFailing { .. } => true,
        What::Other => false,
    };
    let e = String::new;
    let whats = [
        What::Dropping { per_s: 0.0 }, What::RadioError { error: e() }, What::Clipping { pct: 0.0 }, What::FullScale { peak_db: 0.0 }, What::GainLow { peak_db: 0.0 },
        What::PpmOff { ppm: 0.0, apply: None }, What::RateOff { measured_hz: 0.0, rate_hz: 0.0 }, What::NoControlChannel, What::OtherSystem { why: e() },
        What::ControlElsewhere { hz: 0.0 }, What::ControlLost { hz: None }, What::ControlPoor { lost_pct: 0.0 }, What::UnderUsual { rate: 0.0, usual: 0.0 },
        What::NoRecorder, What::OutOfBand, What::NoCodec, What::DecoderStopped { hz: vec![] }, What::Unwritable { why: e(), lost: 0 }, What::DiskFull { used_pct: 0.0 },
        What::SpoolGone, What::SpoolRemoved { times: 0 }, What::SpoolFilling { used_pct: 0.0 }, What::MemoryShort { used_pct: None }, What::CpuBusy { pct: 0.0 },
        What::Throttled, What::Hot { celsius: 0.0 }, What::HostsDown { up_pct: 0.0, down: vec![] }, What::ClockOff { why: e() }, What::NoEncoder { off: false },
        What::StoreOff { error: e() }, What::WriterStopped, What::WriteFailed { error: e() }, What::BackupFailed { error: e() }, What::RetentionFailed { error: e() },
        What::PluginProblem { why: e() }, What::ServiceDown { name: e(), error: e() }, What::PluginState { message: e() }, What::CallsFailing { failed: 0, tries: 0 }, What::CallsUnreported { calls: 0 },
        What::UpdateFailing { service: trunk_recorder_plugin::Service::RadioReference, error: e() },
    ];
    assert!(whats.iter().all(every));
    let named: BTreeSet<String> = whats.iter().map(What::kind).collect();
    assert_eq!(named.len(), whats.len(), "one of each");
    assert_eq!(kinds("ProblemWhat"), named);
    // (And the README's tables of problems have each.)
    let undocumented: Vec<_> = named.iter().filter(|k| !README.lines().any(|l| l.starts_with("| ") && l.contains(&format!("`{k}`")))).collect();
    assert_eq!(undocumented, Vec::<&String>::new(), "not in docs/api/README.md's tables of problems");
}

/// What the interface sends is what the server reads (the shapes, as the docs give them).
#[test]
fn messages_to_the_recorder() {
    let msgs = vec![
        json!({ "type": "setConfig", "config": serde_json::to_value(conventional_config()).unwrap(), "version": 1 }),
        json!({ "type": "start" }),
        json!({ "type": "stop" }),
        json!({ "type": "listen", "on": true, "filters": [{ "system": 3, "talkgroup": 101 }, { "talkgroup": 7 }], "codec": "opus" }),
        json!({ "type": "listDir", "path": "" }),
        json!({ "type": "surveyStart", "source": 0, "bands": ["800"], "findGain": true }),
        json!({
            "type": "surveyStart", "source": 0, "radio": { "type": "rtlsdr", "serial": "2", "centerHz": 0, "rateHz": 2_400_000, "gainDb": 30, "agc": false, "biasTee": false, "ppm": 0 }, "bands": ["uhf"], "findGain": false,
            "lookFor": { "freqsHz": [], "sites": [{ "label": "1 Walker Tower", "freqsHz": [451_175_000], "expect": { "rfss": 1, "site": 1, "nac": 0x212 } }, { "label": "2", "freqsHz": [452_175_000], "expect": {}, "colorCode": 3 }], "type": "dmr", "listenS": 60 },
        }),
        json!({ "type": "profileSource", "source": 0, "centerHz": 460_000_000 }),
        json!({ "type": "install", "kind": "plugin", "id": "openmhz" }),
        json!({ "type": "install", "kind": "interface", "repository": "someone/ui", "tag": "v1.0.0" }),
        json!({ "type": "store", "kind": "plugin", "refresh": true }),
        json!({ "type": "subscribe", "topics": ["spectrum:0", "rf:0", "decode:dcfd", "log", "platform"] }),
        json!({ "type": "statsQuery", "id": 1, "series": ["sys/dcfd/cc/*"], "range": "24h", "points": 200 }),
        json!({ "type": "statsQuery", "id": 2, "series": ["plat/cpu"], "from": 1_750_000_000, "to": 1_750_086_400 }),
        json!({ "type": "radioQuery", "id": 3, "what": "talkgroups", "system": "dcfd", "hours": 168, "limit": 100 }),
        json!({ "type": "radioQuery", "id": 4, "what": "unit", "system": "dcfd", "key": 1234 }),
        json!({ "type": "channelFile", "index": 0, "path": "" }),
        json!({ "type": "unlockKeys", "source": "county", "password": "p" }),
        json!({ "type": "callsQuery", "id": 5, "system": "dcfd", "talkgroup": 9179, "unit": 1234, "from": 1_750_000_000_000i64, "to": 1_750_086_400_000i64, "cursor": "1750050000000:dcfd/2025/6/15/9179-1750050000_851012500", "limit": 50 }),
        json!({ "type": "surveyListen", "freqHz": 851_012_500 }),
        json!({ "type": "foundIgnore", "freqHz": 851_012_500, "ignore": true }),
        json!({ "type": "callSignQuery", "id": 3, "callSigns": ["KNJA391", "KNJE616"] }),
        json!({ "type": "licenseQuery", "id": 1, "lat": 38.9, "lon": -77.03, "radiusM": 50_000, "signals": [{ "freqHz": 857_987_500 }, { "freqHz": 489_087_500, "widthHz": 12_500 }] }),
        json!({ "type": "store", "kind": "interface" }),
        json!({ "type": "removeInterface", "id": "trunkamp" }),
        json!({ "type": "setTalkgroups", "system": "dcfd", "talkgroups": [{ "number": 101, "mode": "D", "alphaTag": "FD Disp", "description": "", "tag": "", "category": "", "priority": 1, "preferredNac": 0, "preferredSite": "", "ignore": false, "comment": "# dispatch", "extra": [["Zone", "North"]] }], "from": { "kind": "radioReference" } }),
        json!({ "type": "setTalkgroups", "system": "dcfd", "talkgroups": [{ "number": 101, "mode": "D", "alphaTag": "FD Disp", "description": "", "tag": "", "category": "", "priority": 1, "preferredNac": 0, "preferredSite": "", "ignore": false, "origin": { "kind": "file", "name": "dcfd.csv", "at": 1_762_500_000 } }] }),
        json!({ "type": "setUnitNames", "system": "dcfd", "unitNames": [{ "unit": "1234", "name": "Engine 12" }, { "unit": "/^7(\\d{3})$/", "name": "Medic $1" }], "from": { "kind": "file", "name": "units.csv" } }),
        json!({ "type": "setUnitName", "system": "dcfd", "unit": 1234, "name": "Bus 14" }),
        json!({ "type": "setTalkgroup", "system": "dcfd", "talkgroup": 101, "edit": { "ignore": true } }),
        json!({ "type": "setTalkgroup", "system": "dcfd", "talkgroup": 102, "edit": { "alphaTag": "FIRE4A", "description": "", "tag": "Fire Tac", "category": "Fire" } }),
        json!({ "type": "createToken", "id": 6, "name": "kiosk", "access": "listen" }),
        json!({ "type": "installUpdate" }),
        json!({ "type": "setSystemEnabled", "system": 2, "enabled": false }),
        json!({ "type": "shareNow", "system": 2 }),
        json!({ "type": "releaseRadio", "source": 3 }),
        json!({ "type": "listRadios" }),
        json!({ "type": "findRadios" }),
    ];
    check_all("ToRecorder", &msgs);
    // And the recorder reads each as the docs give it.
    for m in &msgs {
        if let Err(e) = Command::parse(&m.to_string()) {
            panic!("{e}: {m}");
        }
    }
}

/// A key container with no passwordFile starts locked; a wrong password changes nothing, the right
/// one unlocks it, Lock forgets it, and so does a config that no longer names its file.
#[test]
fn a_key_container_is_unlocked_and_locked_from_the_interface() {
    let dir = std::env::temp_dir().join(format!("trunk-pro-unlock-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ekc = concat!(env!("CARGO_MANIFEST_DIR"), "/../trunk-app/src/testdata/dummy-test-keys.ekc");
    let mut cfg = Config::default();
    cfg.keys.insert("county".into(), crate::config::KeySource { file: ekc.into(), ..Default::default() });
    cfg.systems.push(crate::config::System { keys: "county".into(), ..crate::config::System::one_site("fire", crate::config::Site { control_channels_hz: vec![851_012_500.0], ..Default::default() }) });
    let c = ctx(cfg.clone(), &dir);
    let unlocked = |c: &crate::runtime::Ctx| crate::unlock::status(c).to_value()["sources"][0]["unlocked"].as_bool();
    assert_eq!(crate::unlock::status(&c).to_value()["sources"][0]["systems"], json!(["fire"]));
    assert_eq!(unlocked(&c), Some(false));
    let e = crate::unlock::unlock(&c, "county", "nope").unwrap_err();
    assert!(e.contains("wrong password") && !e.contains("nope"), "{e}");
    assert_eq!(unlocked(&c), Some(false));
    assert!(crate::unlock::unlock(&c, "elsewhere", "testing1234").is_err());
    crate::unlock::unlock(&c, "county", "testing1234").unwrap();
    assert_eq!(unlocked(&c), Some(true));
    // A start reads the keys it holds.
    let keys = cfg.load_keys(&c.config_path, &|n| crate::unlock::held(&c, &cfg, n)).unwrap();
    assert_eq!(keys[0].ring.as_ref().map(|r| r.keys().len()), Some(3));
    check_all("FromRecorder", &[crate::unlock::status(&c).to_value()]);
    crate::unlock::lock(&c, "county");
    assert_eq!(unlocked(&c), Some(false));
    assert!(cfg.load_keys(&c.config_path, &|n| crate::unlock::held(&c, &cfg, n)).unwrap()[0].ring.is_none(), "locked");
    // Unlocked, then the source names another file: forgotten.
    crate::unlock::unlock(&c, "county", "testing1234").unwrap();
    let mut moved = cfg.clone();
    moved.keys.get_mut("county").unwrap().file = "elsewhere.ekc".into();
    crate::unlock::config_changed(&c, &moved);
    assert!(c.unlocked.lock().unwrap().is_empty());
}

/// An interface listening with `voice` is sent the `voice` plugin topic's
/// chunk as it is, in a message protocol.ts declares: every field a frame can have
/// (a new one is given a value here, not None, or it goes unchecked).
#[test]
fn live_voice_is_the_plugin_topics_chunk() {
    use trunk_recorder_plugin::{AirBits, Codec, FrameKind, HostMessage, VoiceFrame};
    let frame = |codec: Codec, kind| VoiceFrame { codec, bits: (0..codec.bits()).map(|i| (i % 3 == 0) as u8).collect(), e0: 1, errs: 2, erased: false, kind, tone: Some((5, 20)), lost: Some(9), air: Some(AirBits::default()) };
    let audio = trunk_core::trunk::LiveAudio { call_id: 7, system: 0, talkgroup: 101, unit: 1234, samples: vec![0.0; 160], frames: vec![frame(Codec::Imbe, FrameKind::Voice), frame(Codec::Imbe, FrameKind::Repeat)], decrypted: false };
    let chunk = trunk_app::session::voice_chunk(1, "dcfd", "E1", &audio).unwrap();
    let msg = ToClient::Voice { chunk: chunk.clone() }.to_value();
    check("FromRecorder", &msg).unwrap();
    let mut plugin = serde_json::to_value(HostMessage::Voice(chunk)).unwrap();
    plugin.as_object_mut().unwrap().remove("type");
    assert_eq!(msg["chunk"], plugin);
    let sent = &msg["chunk"]["frames"][1];
    assert_eq!((&sent["kind"], &sent["tone"], &sent["lost"]), (&json!("repeat"), &json!([5, 20]), &json!(9)));
    assert!(sent["air"].is_null(), "a call's frames file alone has it");
    let bare = trunk_core::trunk::LiveAudio { frames: vec![VoiceFrame { tone: None, lost: None, ..frame(Codec::Ambe, FrameKind::Voice) }], ..audio.clone() };
    check("FromRecorder", &ToClient::Voice { chunk: trunk_app::session::voice_chunk(1, "dcfd", "", &bare).unwrap() }.to_value()).unwrap();
    assert!(trunk_app::session::voice_chunk(1, "dcfd", "", &trunk_core::trunk::LiveAudio { frames: vec![], ..audio }).is_none(), "analog: none");
}

/// Sources on the network for a list of radios: a SpyServer remembered as opened, an `rtl_tcp` nothing answers at.
fn network_sources() -> Vec<trunk_app::config::Source> {
    crate::radio::remember("spyserver", "spy.test:5555", crate::radio::Caps { model: "Airspy R2 / Mini".into(), rates: Some(crate::radio::Rates::List(vec![2_500_000, 1_250_000])), gains: trunk_app::gain::Reported { steps: (0..=21).map(f64::from).collect(), ..Default::default() }, ..Default::default() });
    let src = |kind: serde_json::Value| -> trunk_app::config::Source { serde_json::from_value(kind).unwrap() };
    vec![
        src(json!({ "type": "spyserver", "address": "spy.test", "centerHz": 0, "rateHz": 2500000 })),
        src(json!({ "type": "rtlsdr", "address": "127.0.0.1:1", "centerHz": 0, "rateHz": 2400000 })),
    ]
}

/// An interface subscribed to `unit` is sent the `unit` plugin topic's event
/// as it is, in a message protocol.ts declares (with and without the fields
/// that are left out when empty).
#[test]
fn a_unit_event_is_the_plugin_topics() {
    use trunk_recorder_plugin::{HostMessage, UnitEvent, UnitWhat};
    let full = UnitEvent { system: 0, system_id: 3, short_name: "dcfd".into(), site: "north".into(), site_id: 7, unit: 1234, tag: "E1".into(), talkgroup: Some(101), alpha_tag: "Fire Dispatch".into(), emergency: false, time: 1.75e9, what: UnitWhat::Affiliation };
    let bare = UnitEvent { site: String::new(), site_id: 0, tag: String::new(), talkgroup: None, alpha_tag: String::new(), what: UnitWhat::Registration, ..full.clone() };
    let position = UnitEvent { what: UnitWhat::Position { lat: 38.9, lon: -77.0 }, site: String::new(), site_id: 0, ..full.clone() };
    let alias = UnitEvent { what: UnitWhat::Alias { text: "ENGINE 1".into() }, ..bare.clone() };
    for e in [full, bare, position, alias] {
        let msg = ToClient::UnitEvent { event: e.clone() }.to_value();
        check("FromRecorder", &msg).unwrap();
        let mut plugin = serde_json::to_value(HostMessage::Unit(e)).unwrap();
        plugin.as_object_mut().unwrap().remove("type");
        assert_eq!(msg["event"], plugin);
    }
}

/// Every series' running totals: a conventional channel's one transmission (0.5–2.5 s in,
/// with its code) as its series count it, and as a plugin's node health report has it.
#[test]
fn totals_make_a_node_health_report() {
    use trunk_recorder_plugin::health::{report, Recorder, Select};
    let epoch = 1.75e12;
    let mut s = Session::new(conventional_config(), &Default::default(), epoch, &|_| None, |_| 0).unwrap();
    s.plugin_topics.totals = true;
    s.source_opened(0, trunk_app::session::OpenedRadio { serial: "00000201".into(), model: "Blog V4".into() });
    let (mut out, mut health) = (Vec::new(), Vec::new());
    let mut take = |out: &mut Vec<Output>| {
        health.extend(out.drain(..).filter_map(|o| if let Output::Plugin(trunk_recorder_plugin::HostMessage::Totals(h)) = o { Some(h) } else { None }));
    };
    air(2_400_000.0, 4.5, |iq, t| {
        s.push_iq(0, iq, 0, epoch + t * 1000.0);
        s.poll(epoch + t * 1000.0, &mut out);
        take(&mut out);
    });
    s.poll(epoch + 15_000.0, &mut out);
    take(&mut out);
    assert_eq!(health.len(), 2, "at once, then 10 s on");
    let h = health.pop().unwrap();
    assert_eq!(h.since * 1000.0, health[0].since * 1000.0);
    assert!(h.sites.is_empty());
    // The channel's own series: one transmission taken, and the time it was open.
    let ch = &h.channels[0];
    assert_eq!((ch.key.as_str(), ch.source), ("sys/conv/ch/155200000", 0));
    let count = |k: &str| h.get(&format!("{}/{k}", ch.key)).map(|t| t.count());
    assert_eq!((count("calls/started"), count("calls/recorded")), (Some(1), Some(1)));
    let r = report(None, &h, &Select::system("conv"), json!({ "systemId": 1 }), Recorder::new("trunk-recorder-pro", "test"), 0).expect("its channel");
    let c = &r.channels[0];
    assert_eq!((c.hz, c.mode.as_str(), c.name.as_str()), (155_200_000, "fm", "Fire"));
    assert_eq!((c.opens, c.calls, c.opened_by_other), (1, 1, Some(0)));
    assert_eq!(c.access.as_deref(), Some("CTCSS 151.4"), "the code it records by");
    assert!((1.0..=3.0).contains(&c.open_s), "open {} s", c.open_s);
    assert!(c.heard_s >= 3.0, "heard {} s", c.heard_s);
    let (signal, noise, snr) = (c.signal_db.unwrap(), c.noise_db.unwrap(), c.snr_db.unwrap());
    assert!(signal > noise + 10.0 && snr > 10.0, "signal {signal} noise {noise} snr {snr}");
    assert_eq!(r.radios.len(), 1);
    assert_eq!((r.radios[0].kind.as_str(), r.radios[0].dropped_s), ("rtlsdr", 0.0));
    assert!(c.voice.is_empty(), "analog: no frames");
}

/// The node health spec's example reports (docs/api/node-health/), each as a recorder of its kind
/// sends it, read into the SDK's report types and written back: unchanged, so the types hold every
/// field the spec has, and leave out what a recorder leaves out.
#[test]
fn node_health_examples_read_and_write_back_unchanged() {
    let examples = [
        ("p25-trunked.json", include_str!("../../../docs/api/node-health/p25-trunked.json")),
        ("tetra-trunked.json", include_str!("../../../docs/api/node-health/tetra-trunked.json")),
        ("dmr-capacity-plus-two-receivers.json", include_str!("../../../docs/api/node-health/dmr-capacity-plus-two-receivers.json")),
        ("conventional-relative-levels.json", include_str!("../../../docs/api/node-health/conventional-relative-levels.json")),
    ];
    let listed = std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/api/node-health")).unwrap().filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "json")).count();
    assert_eq!(listed, examples.len(), "every example is checked here");
    let spec = include_str!("../../../docs/api/node-health.md");
    for (name, text) in examples {
        assert!(spec.contains(&format!("(node-health/{name})")), "{name} is listed in the spec");
        let sent: Value = serde_json::from_str(text).unwrap();
        let report: trunk_recorder_plugin::health::Report = serde_json::from_value(sent.clone()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(serde_json::to_value(&report).unwrap(), sent, "{name} comes back as it was");
    }
}
