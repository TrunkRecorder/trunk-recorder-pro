//! The host's own watch, recording or not: every [`EVERY`] the computer
//! ([`crate::platform`]) and the plugins report into one aggregator; each
//! minute's rollup goes to the history, and each tick a `host` message to
//! the browsers: `{type:"host", t, values, platform, problems}`, the problems
//! the computer, its disks, folders and clock and the plugins have
//! ([`trunk_app::problems::host`], [`trunk_app::problems::plugin`]), whose
//! edges are events.
//!
//! The RAM spool is watched here too (a disk row, `plat/disk/spool/*`), and
//! what's left in it too long moved out; and on macOS, whether Spotlight
//! indexes the recordings folder (`platform.spotlight`).

use trunk_app::protocol::{body, ToClient};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use trunk_app::problems::{self, DiskFacts, Edge, HostFacts, Level, Problem, SpoolFacts, What};
use trunk_app::stats::ring::Ring;
use trunk_app::stats::{Aggregator, MonitorEvent};
use trunk_core::metrics::Sink;
use trunk_core::trunk::SystemId;

use crate::platform::{Platform, Probes, Watched};
use crate::runtime::{publish, Ctx};

/// Every connection hears from the recorder this often, recording or not: the
/// `host` message is the connections' heartbeat, so it goes to all of them,
/// never behind a topic or access. A browser that heard nothing for far longer
/// wasn't running (transport.ts's `FROZEN_MS`); one whose `host` statuses lag
/// the `t` stamped on them more and more is taking in a backlog (`BEHIND_MS`).
pub const EVERY: Duration = Duration::from_secs(2);
/// How often the spool is swept of files nothing settled.
const SWEEP_EVERY: Duration = Duration::from_secs(600);
/// How often Spotlight is asked again (and when the recordings folder changes).
const SPOTLIGHT_EVERY: Duration = Duration::from_secs(24 * 3600);
/// Where the app's releases are, and how often it asks for the latest (`monitor.checkUpdates`).
const APP_REPO: &str = "TrunkRecorder/trunk-recorder-pro";
const UPDATE_EVERY: Duration = Duration::from_secs(24 * 3600);
/// How often whether M4A can be made where it's wanted is asked again (finding an encoder looks through PATH).
const ENCODER_EVERY: Duration = Duration::from_secs(60);
/// How often TETRA's codec tables are looked for again, with a TETRA system set up.
const CODEC_EVERY: Duration = Duration::from_secs(30);
/// How often the store's tables and indexes are measured (SQLite reads
/// each page's header to, so not every tick).
const SIZES_EVERY: Duration = Duration::from_secs(15 * 60);

/// The `host` message: the series' values this tick, the platform's own figures, and the problems.
pub fn message(t: f64, agg: &Aggregator, platform: serde_json::Value, problems: &[Problem]) -> ToClient {
    ToClient::Host(body(json!({ "t": (t * 10.0).round() / 10.0, "values": agg.values_json(), "platform": platform, "problems": problems })))
}

pub fn start(ctx: Arc<Ctx>) {
    let _ = std::thread::Builder::new().name("monitor".into()).spawn(move || run(ctx));
}

fn run(ctx: Arc<Ctx>) {
    let capture = ctx.config.lock().unwrap().recording.capture_dir.clone();
    // Both read the settings as they are now: an edit applies at once.
    let c = ctx.clone();
    ctx.clock.start(move || c.config.lock().unwrap().monitor.time_server());
    let (c, c2) = (ctx.clone(), ctx.clone());
    let probes = Probes::start(move || c.config.lock().unwrap().monitor.checks(), move |(target, up, down_s)| {
        c2.event(if up { MonitorEvent::LinkUp { target, down_s: down_s.round() } } else { MonitorEvent::LinkDown { target } });
    });
    let watched = vec![Watched { name: "recordings", path: capture.into() }, Watched { name: "data", path: crate::paths::data_dir() }];
    let clock = ctx.clock.clone();
    run_with(ctx, Platform::new(watched, probes, clock));
}

fn run_with(ctx: Arc<Ctx>, mut platform: Platform) {
    let mut agg = Aggregator::default();
    let mut problems = problems::List::default();
    let mut encoder: Option<(Instant, Option<bool>)> = None;
    // The CPU's share and the heat, their last [`problems::STEADY_S`].
    let steady = || Ring::new((problems::STEADY_S / EVERY.as_secs_f64()) as usize);
    let (mut cpu, mut temp) = (steady(), steady());
    let mut spool = SpoolWatch::default();
    let spotlight: Arc<Mutex<Option<Value>>> = Default::default();
    let mut spotlight_for: Option<(String, Instant)> = None;
    let update: Arc<Mutex<Option<Value>>> = Default::default();
    let mut update_checked: Option<Instant> = None;
    let mut codec: (Option<Instant>, Value) = (None, Value::Null);
    let sizes: Arc<Mutex<Option<crate::db::store::StoreSizes>>> = Default::default();
    // (PostgreSQL's server's write-ahead log, read with the sizes.)
    let server_wal: Arc<Mutex<Option<i64>>> = Default::default();
    let mut sized: Option<Instant> = None;
    // What Tailscale and cloudflared said leads here, asked on a thread of its own.
    let found: Arc<Mutex<crate::reach::Found>> = Default::default();
    let looking = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut looked: Option<Instant> = None;
    loop {
        let t = crate::clock::unix_s();
        // The clock judged once a tick: the dashboard, the events and the calls go by it.
        let warn_ms = ctx.config.lock().unwrap().monitor.clock_warn_ms;
        for e in ctx.clock.look(warn_ms) {
            ctx.event(e);
        }
        if let Some(r) = agg.begin(t) {
            ctx.store.add(r);
        }
        let detail = ctx.topics.lock().unwrap().contains_key("platform");
        let mut p = platform.sample(&mut agg, detail);
        ctx.plugins.report(&mut agg);
        let capture = ctx.config.lock().unwrap().recording.capture_dir.clone();
        // (Where the config has the folder now: checked when that's new, and its disk watched.)
        ctx.folders.tick(Path::new(&capture));
        platform.watch("recordings", Path::new(&capture));
        p["folders"] = ctx.folders.report();
        if let Some(s) = ctx.spool.lock().unwrap().clone() {
            spool.watch(&ctx, &s, &mut agg, &mut p);
        }
        if spotlight_for.as_ref().is_none_or(|(d, at)| *d != capture || at.elapsed() >= SPOTLIGHT_EVERY) {
            spotlight_for = Some((capture.clone(), Instant::now()));
            let out = spotlight.clone();
            let _ = std::thread::Builder::new().name("spotlight".into()).spawn(move || *out.lock().unwrap() = crate::spotlight::check(Path::new(&capture)));
        }
        if ctx.config.lock().unwrap().monitor.check_updates {
            if update_checked.is_none_or(|at| at.elapsed() >= UPDATE_EVERY) {
                update_checked = Some(Instant::now());
                let out = update.clone();
                let _ = std::thread::Builder::new().name("update-check".into()).spawn(move || {
                    // Not answered (offline, rate-limited): what was known stays, asked again tomorrow.
                    if let Ok(latest) = crate::store::latest_release(APP_REPO) {
                        *out.lock().unwrap() = newer_app(latest, env!("CARGO_PKG_VERSION"));
                    }
                });
            }
        } else {
            // Turned off: nothing claimed, and asked at once when it's turned on again.
            update_checked = None;
            *update.lock().unwrap() = None;
        }
        p["update"] = update.lock().unwrap().clone().unwrap_or(Value::Null);
        // TETRA's speech codec: whether its tables are where the recorder looks (each active TETRA
        // system's problem while they aren't; Setup says where). (Looking again is what puts tables
        // that appear in the recording's hands.)
        let tetra: Vec<SystemId> = ctx.config.lock().unwrap().active_systems().filter(|s| s.is_tetra()).map(|s| s.id).collect();
        if tetra.is_empty() {
            codec = (None, Value::Null);
        } else if codec.0.is_none_or(|at| at.elapsed() >= CODEC_EVERY) {
            codec = (Some(Instant::now()), json!(ctx.tetra_codec.look()));
        }
        p["tetraCodec"] = codec.1.clone();
        p["spotlight"] = spotlight.lock().unwrap().clone().unwrap_or(Value::Null);
        // Where the built-in interface can be reached (Setup → Access).
        let addrs = platform.addresses();
        let port = ctx.interfaces.builtin_port();
        if looked.is_none_or(|at| at.elapsed() >= crate::reach::LOOK_EVERY) && !looking.swap(true, std::sync::atomic::Ordering::Relaxed) {
            looked = Some(Instant::now());
            let on_tailnet = addrs.iter().any(|(_, ip)| crate::reach::tailnet(*ip));
            let (out, busy, ctx) = (found.clone(), looking.clone(), ctx.clone());
            let _ = std::thread::Builder::new().name("reach".into()).spawn(move || {
                let f = crate::reach::look(port, on_tailnet);
                *ctx.reach_names.lock().unwrap() = f.names();
                *out.lock().unwrap() = f;
                busy.store(false, std::sync::atomic::Ordering::Relaxed);
            });
        }
        let mut reach = crate::reach::reach(&ctx.config.lock().unwrap().server, ctx.bind, port, ctx.bind_flag, &addrs, &found.lock().unwrap(), p["container"].is_string());
        reach.advertised = ctx.advertiser.name();
        // (Addresses: told to control access alone, as a message of its own.)
        let reach = ToClient::Reach(body(serde_json::to_value(reach).unwrap_or(Value::Null)));
        // The store's tables and indexes, measured on a thread of their own:
        // in the platform message (Platform → Storage) and its history (`store/<name>`).
        if !ctx.db.is_disabled() && sized.is_none_or(|at| at.elapsed() >= SIZES_EVERY) {
            sized = Some(Instant::now());
            let (db, out, wal) = (ctx.db.clone(), sizes.clone(), server_wal.clone());
            let _ = std::thread::Builder::new().name("store-sizes".into()).spawn(move || {
                match db.sizes() {
                    Ok(s) => *out.lock().unwrap() = Some(s),
                    Err(e) => log::warn!("Store: sizes not measured ({e})"),
                }
                *wal.lock().unwrap() = db.server_wal_bytes();
            });
        }
        // What the store writes to disk (a counter: the history has its rate).
        let (written, how) = match (ctx.db.written(), *server_wal.lock().unwrap()) {
            (Some(b), _) => (Some(b), "store"),
            (None, Some(b)) => (Some(b.max(0) as u64), "server"),
            (None, None) => (None, if ctx.db.backend() == "sqlite" { "this system doesn't count a thread's writes" } else { "the server doesn't say (pg_stat_wal: PostgreSQL 14 on)" }),
        };
        if let Some(b) = written {
            agg.counter("store/written", b);
        }
        if let Some(s) = sizes.lock().unwrap().as_ref() {
            for o in &s.objects {
                agg.gauge(&format!("store/{}", o.name), o.bytes as f64);
            }
            agg.gauge("store/total", (s.file_bytes + s.wal_bytes) as f64);
            let written = match written {
                Some(b) => json!({ "bytes": b, "of": how }),
                None => json!({ "why": how }),
            };
            p["store"] = json!({ "backend": ctx.db.backend(), "radioIndex": ctx.db.indexes_radios(), "talkgroupIndex": ctx.db.indexes_talkgroups(), "registry": ctx.shared.names.lock().unwrap().lookups(|names| ctx.shared.radio.lock().unwrap().fill(names)), "sizes": s, "written": written });
        }
        // What's wrong: the computer's, the store's and the plugins'; the events its edges are.
        if encoder.is_none_or(|(at, _)| at.elapsed() >= ENCODER_EVERY) {
            let cfg = ctx.config.lock().unwrap().clone();
            let wanted = cfg.recordings().iter().any(|r| r.archive_m4a) || ctx.plugins.wants_m4a(&cfg);
            let none = wanted && crate::plugins::Encoder::find(cfg.recording.m4a.encoder).is_none();
            encoder = Some((Instant::now(), none.then_some(cfg.recording.m4a.encoder == crate::config::M4aEncoder::None)));
        }
        let mut facts = host_facts(&p, &agg, spool.removed_at.map(|at| at.elapsed().as_secs_f64()), ctx.clock.verdict());
        (facts.no_encoder, facts.store) = (encoder.and_then(|(_, e)| e), ctx.db.facts());
        (facts.needs_codec, facts.codec_found) = (tetra, codec.1["found"] == true);
        (facts.cpu_pct, facts.temp_c) = (averaged(&mut cpu, facts.cpu_pct), averaged(&mut temp, facts.temp_c));
        let mut list = problems::host(&facts);
        list.extend(ctx.plugins.problems(&ctx.config.lock().unwrap()));
        let spool_free = facts.spool.as_ref().map(|s| 100.0 * s.disk.free / s.disk.total.max(1.0));
        for e in problems.set(list, t) {
            if let Some(e) = event(&e, spool_free) {
                ctx.event(e);
            }
        }
        ctx.problems.lock().unwrap().host = problems.problems().to_vec();
        let msg = message(t, &agg, p, problems.problems());
        *ctx.host_last.lock().unwrap() = Some(msg.clone());
        publish(&ctx.hub, msg);
        *ctx.reach_last.lock().unwrap() = Some(reach.clone());
        publish(&ctx.hub, reach);
        std::thread::sleep(EVERY);
    }
}

/// The spool, from one tick to the next.
#[derive(Default)]
struct SpoolWatch {
    overflowed: u64,
    removed: u64,
    /// When it was last found deleted.
    removed_at: Option<Instant>,
    swept: Option<Instant>,
}

impl SpoolWatch {
    /// Its disk row (into the platform's `disks`) and figures; events as it goes and overflows.
    fn watch(&mut self, ctx: &Ctx, s: &crate::spool::Spool, sink: &mut dyn Sink, p: &mut Value) {
        if self.swept.is_none_or(|t| t.elapsed() >= SWEEP_EVERY) {
            self.swept = Some(Instant::now());
            // (A call held back from a plugin waits that much longer.)
            let to = &ctx.folders.recordings;
            let n = s.sweep(to, crate::spool::STALE + ctx.plugins.longest_delay());
            if n > 0 {
                log::warn!("{n} file(s) left in the RAM spool by calls no plugin finished: moved to {}", to.path().display());
            }
        }
        // Gone (deleted, unmounted): made again, and said, with how to stop it.
        let here = s.revive();
        let removed = s.removed();
        if removed > self.removed {
            ctx.event(MonitorEvent::SpoolRemoved { spool: s.kind.to_string(), remade: here });
            (self.removed, self.removed_at) = (removed, Some(Instant::now()));
        }
        let n = s.overflowed();
        if n > self.overflowed {
            ctx.event(MonitorEvent::SpoolFull { calls: n - self.overflowed });
            self.overflowed = n;
        }
        // Its row stays while it's missing, so the dashboard says so.
        let usage = s.usage().filter(|u| here && u.0 > 0);
        let (total, free) = usage.unwrap_or_default();
        let row = json!({ "name": "spool", "path": s.dir.display().to_string(), "mount": s.dir.display().to_string(), "kind": s.kind, "totalBytes": total, "freeBytes": free, "overflowed": n, "removed": removed, "missing": usage.is_none() });
        if let Some(d) = p["disks"].as_array_mut() {
            d.push(row);
        }
        if usage.is_none() {
            return;
        }
        sink.gauge("plat/disk/spool/free", free as f64);
        sink.gauge("plat/disk/spool/freePct", 100.0 * free as f64 / total as f64);
    }
}

/// A figure's average over a ring of its last ticks, this tick's `v` added (none: not measured).
fn averaged(ring: &mut Ring<f64>, v: Option<f64>) -> Option<f64> {
    ring.push(v?);
    Some(ring.iter().sum::<f64>() / ring.len() as f64)
}

/// What's known of the computer this tick, for its problems: the platform message `p` (its disks,
/// the spool's among them, and folders), the series in `agg`, when the spool was last deleted (s
/// ago) and the clock's verdict (the encoder's and the store's are the caller's).
fn host_facts(p: &Value, agg: &Aggregator, spool_removed_ago: Option<f64>, clock: Option<crate::clock::Problem>) -> HostFacts {
    let rows = |k: &str| p[k].as_array().cloned().unwrap_or_default();
    let disk = |d: &Value| DiskFacts { name: d["name"].as_str().unwrap_or_default().to_string(), total: d["totalBytes"].as_f64().unwrap_or(0.0), free: d["freeBytes"].as_f64().unwrap_or(0.0) };
    let (spool, disks): (Vec<Value>, Vec<Value>) = rows("disks").into_iter().filter(|d| d["totalBytes"].as_f64().is_some()).partition(|d| d["name"] == "spool");
    let get = |k: &str| agg.get(k).map(f64::from);
    HostFacts {
        disks: disks.iter().map(disk).collect(),
        spool: spool.first().map(|d| SpoolFacts { missing: d["missing"] == true, disk: disk(d), removed: d["removed"].as_u64().unwrap_or(0), removed_ago: spool_removed_ago }),
        unwritable: rows("folders").iter().filter(|f| f["ok"] == false).map(|f| (f["name"].as_str().unwrap_or_default().to_string(), f["why"].as_str().unwrap_or_default().to_string(), f["lost"].as_u64().unwrap_or(0))).collect(),
        mem_pct: get("plat/mem"),
        mem_level: get("plat/memLevel"),
        mem_psi: get("plat/memPsi"),
        cpu_pct: get("plat/cpu"),
        temp_c: get("plat/temp"),
        throttled: get("plat/piThrottled").is_some_and(|v| v > 0.0),
        hosts_up: get("net/up"),
        hosts_down: rows("probes").iter().filter(|r| r["ok"] == false).filter_map(|r| r["target"].as_str().map(str::to_string)).collect(),
        clock: clock.map(|c| (c.bad, c.why)),
        ..Default::default()
    }
}

/// The event an edge of the computer's problems is, where it isn't told where it's found (a
/// folder's, the spool's going or overflowing, the clock's, a host's, a plugin's): a disk filling,
/// the spool filling and recovering (`spool_free`: its share free now, %), and for memory, CPU,
/// heat, a Pi throttled, M4A that can't be made and the call store, the problem itself.
fn event(e: &Edge, spool_free: Option<f64>) -> Option<MonitorEvent> {
    let free = |used: f64| ((100.0 - used) * 10.0).round() / 10.0;
    match e {
        Edge::Raised(p) => match (&p.what, &p.about) {
            (What::DiskFull { used_pct }, problems::About::Disk(name)) => Some(MonitorEvent::DiskLow { path: name.clone(), free_pct: free(*used_pct) }),
            (What::SpoolFilling { used_pct }, _) => Some(MonitorEvent::SpoolLow { free_pct: free(*used_pct), critical: p.level == Level::Error }),
            (What::MemoryShort { .. } | What::CpuBusy { .. } | What::Hot { .. } | What::Throttled | What::NoEncoder { .. }, _) => Some(MonitorEvent::Problem { problem: p.clone() }),
            (_, problems::About::Store) => Some(MonitorEvent::Problem { problem: p.clone() }),
            _ => None,
        },
        Edge::Gone(p) => match &p.what {
            What::SpoolFilling { .. } => spool_free.map(|f| MonitorEvent::SpoolRecovered { free_pct: (f * 10.0).round() / 10.0 }),
            What::MemoryShort { .. } | What::CpuBusy { .. } | What::Hot { .. } | What::Throttled | What::NoEncoder { .. } => Some(MonitorEvent::ProblemGone { problem: p.clone() }),
            _ if p.about == problems::About::Store => Some(MonitorEvent::ProblemGone { problem: p.clone() }),
            _ => None,
        },
    }
}

/// The app's latest release (tag, page) as the dashboard shows it, `{version, url}`: only when
/// it's newer than `running` (so the dashboard needs no "up to date" of its own).
fn newer_app((tag, url): (String, String), running: &str) -> Option<Value> {
    crate::store::newer(&tag, running).then(|| json!({ "version": tag.trim_start_matches('v'), "url": url }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_release_is_shown_and_no_other() {
        let rel = |t: &str| (t.to_string(), format!("https://github.com/{APP_REPO}/releases/tag/{t}"));
        assert_eq!(newer_app(rel("v0.4.0"), "0.3.8"), Some(json!({ "version": "0.4.0", "url": format!("https://github.com/{APP_REPO}/releases/tag/v0.4.0") })));
        assert_eq!(newer_app(rel("v0.3.8"), "0.3.8"), None, "the one running");
        assert_eq!(newer_app(rel("v0.3.7"), "0.3.8"), None, "older");
        assert!(newer_app(rel("v0.4.0"), "0.4.0-rc1").is_some(), "a release after its prerelease");
        assert_eq!(newer_app(rel("nightly"), "0.3.8"), None, "not a version");
    }

    /// Asks the real GitHub API (needs the network): `cargo test -p trunk-pro -- --ignored live`.
    #[test]
    #[ignore]
    fn live_latest_release() {
        let (tag, url) = crate::store::latest_release(APP_REPO).unwrap();
        println!("latest: {tag} {url}");
        assert!(newer_app((tag.clone(), url.clone()), "0.0.1").is_some() && url.starts_with("https://github.com/"));
        assert!(newer_app((tag.clone(), url), tag.trim_start_matches('v')).is_none(), "already on it: nothing newer");
    }
}
