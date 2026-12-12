//! A capture's `diagnostics.json`: the machine and the recorder's state, for
//! whoever helps with a problem (research/iq-corpus.md). It's published with
//! the capture, so it's built field by field: what isn't named here stays
//! out, and no free text (a log line can hold a path or an address).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sysinfo::{Disks, System};
use trunk_app::config::{Config, NameLists};

use crate::iq_capture::{keep, Activity, Live, QUEUE, RADIO_KEYS, RECORDING_KEYS};

/// Of the recent events, the ones and fields that say how the radios, the clock and the computer
/// did: the problems of the sources, sites, clock, disks, folders and computer (a source by its
/// number, as its name can hold a serial number; the problem's kind and figures, not its words,
/// which can hold a path, nor a frequency), the clock stepping and the spool overflowing.
const EVENT_KINDS: &[&str] = &["problem", "problemGone", "clockStep", "spoolFull"];
const EVENT_KEYS: &[&str] = &["kind", "t", "level", "byMs", "calls"];
const PROBLEMS_OF: &[&str] = &["source", "site", "clock", "disk", "folder", "computer"];
const PROBLEM_KEYS: &[&str] = &["kind", "perS", "pct", "peakDb", "ppm", "measuredHz", "rateHz", "lostPct", "rate", "usual", "usedPct", "upPct", "times", "lost", "celsius"];

/// `e`, a `monitorEvent` ([`trunk_app::stats::MonitorEvent::to_json`]); `sources`: the config's, which a source's problem names its radio among by id.
fn event(e: &Value, sources: &[trunk_app::config::Source]) -> Option<Value> {
    let kind = e["kind"].as_str()?;
    if !EVENT_KINDS.contains(&kind) {
        return None;
    }
    let mut v = keep(e, EVENT_KEYS);
    if let Some(p) = e.get("problem") {
        let of = p["about"]["of"].as_str()?;
        if !PROBLEMS_OF.contains(&of) {
            return None;
        }
        v["about"] = json!(of);
        v["what"] = keep(&p["what"], PROBLEM_KEYS);
    }
    if let Some(i) = trunk_app::stats::source_place(e, sources) {
        v["source"] = json!(i);
    }
    Some(v)
}

/// What the config is, by counts and kinds: no names, frequencies or paths.
fn config_shape(cfg: &Config, names: &NameLists) -> Value {
    let cfg_json = serde_json::to_value(cfg).unwrap_or_default();
    let systems: Vec<Value> = cfg
        .systems
        .iter()
        .map(|s| {
            json!({
                "type": serde_json::to_value(s.kind).unwrap_or_default(),
                "enabled": s.enabled,
                "sites": s.sites.len(),
                "controlChannels": s.sites.iter().map(|x| x.control_channels_hz.len()).sum::<usize>(),
                "modulation": s.sites.first().map(|x| serde_json::to_value(x.modulation).unwrap_or_default()),
                "talkgroups": names.get(&s.id).map_or(0, |n| n.talkgroups.len()),
                "plugins": s.plugins.len(),
            })
        })
        .collect();
    let conventional: Vec<Value> = cfg.conventional.iter().map(|c| json!({ "enabled": c.enabled, "channels": c.channels.len() })).collect();
    json!({
        "systems": systems,
        "conventional": conventional,
        "plugins": cfg.plugins.len(),
        "storage": cfg_json["storage"]["backend"],
        "recording": keep(&cfg_json["recording"], RECORDING_KEYS),
    })
}

fn host() -> Value {
    let sys = System::new_with_specifics(sysinfo::RefreshKind::nothing().with_cpu(sysinfo::CpuRefreshKind::nothing()).with_memory(sysinfo::MemoryRefreshKind::nothing().with_ram()));
    json!({
        "os": System::long_os_version().or_else(System::name).unwrap_or_else(|| std::env::consts::OS.to_string()),
        "arch": System::cpu_arch(),
        "cpu": sys.cpus().first().map(|c| c.brand().to_string()),
        "cores": sys.cpus().len(),
        "physicalCores": System::physical_core_count(),
        "memoryBytes": sys.total_memory(),
        "loadAverage": System::load_average().one,
        "uptimeS": System::uptime(),
        "container": crate::platform::container(),
    })
}

/// The disk `path` is on, among those known.
fn disk_of<'a>(disks: &'a Disks, path: &Path) -> Option<&'a sysinfo::Disk> {
    let p = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    disks.list().iter().filter(|d| p.starts_with(d.mount_point())).max_by_key(|d| d.mount_point().as_os_str().len())
}

/// How long a device has been busy, ms, from Linux's `/proc/diskstats`.
fn busy_ms(diskstats: &str, device: &str) -> Option<u64> {
    diskstats.lines().map(|l| l.split_whitespace().collect::<Vec<_>>()).find(|f| f.get(2) == Some(&device))?.get(12)?.parse().ok()
}

fn device_busy_ms(device: &str) -> Option<u64> {
    busy_ms(&std::fs::read_to_string("/proc/diskstats").ok()?, device)
}

fn round(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// Watch a capture until `stop`: second by second, each radio's lost samples beside how
/// full its queue got and its slowest write, and what the disk it's going to was doing.
pub fn watch(activity: &[Arc<Activity>], capture_dir: &Path, recordings: &Path, stop: &Arc<AtomicBool>) -> Value {
    let mut disks = Disks::new_with_refreshed_list();
    let (device, disk) = match disk_of(&disks, capture_dir) {
        // (Which kind of disk it is, and whether it's the recordings': no names or paths.)
        Some(d) => (Some(d.name().to_string_lossy().trim_start_matches("/dev/").to_string()), json!({ "kind": d.kind().to_string(), "filesystem": d.file_system().to_string_lossy(), "same_as_recordings": disk_of(&disks, recordings).is_some_and(|r| r.mount_point() == d.mount_point()) })),
        None => (None, Value::Null),
    };
    let started = Instant::now();
    let mut busy_at = device.as_deref().and_then(device_busy_ms);
    let mut timeline = Vec::new();
    let (mut total_lost, mut peak, mut slowest) = (vec![0u64; activity.len()], vec![0usize; activity.len()], vec![0f64; activity.len()]);
    loop {
        let tick = Instant::now();
        while tick.elapsed() < Duration::from_secs(1) && !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let took = tick.elapsed().as_secs_f64();
        let now: Vec<_> = activity.iter().map(|a| a.take()).collect();
        for (i, n) in now.iter().enumerate() {
            total_lost[i] += n.0;
            peak[i] = peak[i].max(n.1);
            slowest[i] = slowest[i].max(n.2);
        }
        disks.refresh(true);
        let busy = device.as_deref().and_then(device_busy_ms);
        let busy_pct = busy.zip(busy_at).map(|(b, a)| round(b.saturating_sub(a) as f64 / (took * 10.0)));
        busy_at = busy;
        timeline.push(json!({
            "t": round(started.elapsed().as_secs_f64()),
            "lost_samples": now.iter().map(|n| n.0).collect::<Vec<_>>(),
            "queue_peak": now.iter().map(|n| n.1).collect::<Vec<_>>(),
            "slowest_write_ms": now.iter().map(|n| round(n.2)).collect::<Vec<_>>(),
            "written_mb": round(now.iter().map(|n| n.3).sum::<u64>() as f64 / 1e6),
            "disk_written_mb": disk_of(&disks, capture_dir).map(|d| round(d.usage().written_bytes as f64 / 1e6)),
            "disk_busy_pct": busy_pct,
        }));
        if stop.load(Ordering::Relaxed) {
            break;
        }
    }
    json!({
        "lost_samples": total_lost,
        "queue_peak": peak,
        "queue_capacity": QUEUE,
        "slowest_write_ms": slowest.iter().map(|v| round(*v)).collect::<Vec<_>>(),
        "disk": disk,
        "timeline": timeline,
    })
}

/// The radios: how each is set, and how it has done this run. `labels` are the config's names for them.
fn radios(cfg: &Config, live: &Live) -> Vec<Value> {
    cfg.sources
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut v = keep(&serde_json::to_value(s).unwrap_or_default(), RADIO_KEYS);
            v["index"] = json!(i);
            if let Some(c) = live.sources.get(i) {
                v["samples"] = json!(c.samples);
                v["dropped"] = json!(c.dropped);
                v["errors"] = json!(c.errors);
                v["measuredRateHz"] = json!(c.rate_measured);
                v["gainSet"] = json!(c.gain_set);
                v["opened"] = json!(c.opened);
            }
            if let Some(r) = live.status.sources.get(i) {
                v["frequencyErrorPpm"] = json!(r.error_ppm);
                v["appliedPpm"] = json!(r.applied_ppm);
                v["voiceChannels"] = json!(r.voice_channels);
            }
            v
        })
        .collect()
}

/// `diagnostics.json`, from what's known now.
pub fn build(cfg: &Config, names: &NameLists, live: &Live, recent: &[Value]) -> Value {
    json!({
        "version": 1,
        "app": { "name": "Trunk Recorder Pro", "version": env!("CARGO_PKG_VERSION"), "target": format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH) },
        "host": host(),
        "radios": radios(cfg, live),
        "config": config_shape(cfg, names),
        "events": recent.iter().filter_map(|e| event(e, &cfg.sources)).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use trunk_app::config::SystemNames;

    #[test]
    fn nothing_private_reaches_the_diagnostics() {
        let cfg = Config::from_value(json!({
            "sources": [{ "type": "usrp", "args": "addr=SECRET-ADDRESS,serial=SECRET-SERIAL", "gainDb": 30, "centerHz": 858000000, "rateHz": 8000000, "name": "SECRET-RADIO-NAME" }],
            "recording": { "captureDir": "/SECRET-PATH" },
            "keys": { "a": { "file": "/SECRET-KEY-FILE" } },
            "systems": [{
                "shortName": "SECRET-SHORT", "name": "SECRET-TITLE", "type": "p25", "keys": "a",
                "plugins": { "openmhz": { "settings": { "apiKey": "SECRET-API-KEY" } } },
                "sites": [{ "name": "SECRET-SITE", "controlChannelsHz": [857987500.0] }]
            }],
            "conventional": [{ "shortName": "SECRET-CONV", "channelFile": "/SECRET-CHANNELS.csv", "channels": [{ "freqHz": 155000000.0, "name": "SECRET-CHANNEL" }] }],
            "plugins": { "secret-plugin": { "settings": { "apiKey": "SECRET-GLOBAL-KEY" } } },
            "storage": { "backend": "postgres", "url": "postgres://SECRET-DB" }
        }))
        .unwrap();
        let mut names = NameLists::new();
        names.insert(cfg.id_of("SECRET-SHORT").unwrap(), SystemNames { talkgroups: vec![trunk_core::trunk::TalkgroupRow { tg: trunk_core::trunk::Talkgroup { number: 7, alpha_tag: "SECRET-TG".into(), ..Default::default() }, ..Default::default() }], ..Default::default() });
        use trunk_app::problems::{About, Edge, Level, Problem, What};
        use trunk_app::stats::{MonitorEvent as E, Named};
        // (As the monitor has them: by the source's id.)
        let source = About::Source(cfg.sources[0].id.0);
        let raised = |about, level, what, t: f64| {
            let named = Named { title: Some(cfg.sources[0].title(0)), device: Some(trunk_core::metrics::Device { kind: "usrp".into(), id: trunk_core::metrics::DeviceId::Serial("SECRET-SN".into()) }), system: Some("SECRET-SHORT".into()), site: Some("SECRET-SITE".into()) };
            E::edge(Edge::Raised(Problem { about, level, what, since: 0.0 }), named).to_json(t)
        };
        let recent = [
            raised(source.clone(), Level::Error, What::Dropping { per_s: 12.5 }, 1.0),
            raised(About::Disk("SECRET-DISK".into()), Level::Error, What::DiskFull { used_pct: 97.0 }, 2.0),
            raised(About::Computer, Level::Warning, What::HostsDown { up_pct: 50.0, down: vec!["SECRET.example.com:443".into()] }, 3.0),
            raised(About::Clock, Level::Error, What::ClockOff { why: "SECRET-WHY".into() }, 4.0),
            E::TgFirstSeen { system: "SECRET-SHORT".into(), talkgroup: 7, alpha_tag: "SECRET-FIRST".into() }.to_json(5.0),
            raised(source, Level::Info, What::GainLow { peak_db: -32.0 }, 6.0),
            raised(About::Site(1), Level::Error, What::ControlLost { hz: Some(857_987_500.0) }, 7.0),
            raised(About::Plugin("SECRET-PLUGIN".into()), Level::Error, What::PluginState { message: "SECRET".into() }, 8.0),
        ];
        let live = Live { status: Default::default(), bandplans: vec![], sources: vec![Default::default()] };
        let v = build(&cfg, &names, &live, &recent);
        let text = v.to_string();
        assert!(!text.contains("SECRET"), "{text}");
        assert_eq!(v["radios"][0]["type"], "usrp");
        assert_eq!(v["radios"][0]["gainDb"], 30.0, "how the radio was set is kept");
        assert_eq!(v["config"]["systems"][0]["talkgroups"], 1, "how many, not which");
        assert_eq!(v["config"]["storage"], "postgres", "which backend is no secret");
        assert!(!text.contains("857987500") && !text.contains("8579875"), "no frequency: {text}");
        let events = v["events"].as_array().unwrap();
        assert_eq!(events.len(), 6, "the talkgroup event and the plugin's problem aren't kept");
        assert_eq!((&events[0]["kind"], &events[0]["source"], &events[0]["what"]), (&json!("problem"), &json!(0), &json!({ "kind": "dropping", "perS": 12.5 })), "a radio by its number");
        assert_eq!((&events[4]["about"], &events[4]["source"], &events[4]["what"]["peakDb"]), (&json!("source"), &json!(0), &json!(-32.0)));
        assert_eq!((&events[5]["about"], &events[5]["what"]), (&json!("site"), &json!({ "kind": "controlLost" })));
    }

    #[test]
    fn a_device_busy_time_comes_from_diskstats() {
        let stats = "   8       0 sda 100 0 800 50 200 0 1600 90 0 12345 140\n   8       1 sda1 10 0 80 5 20 0 160 9 0 777 14\n";
        assert_eq!((busy_ms(stats, "sda"), busy_ms(stats, "sda1"), busy_ms(stats, "sdb")), (Some(12345), Some(777), None));
    }

    #[test]
    fn watching_a_capture_says_what_happened_and_no_paths() {
        let dir = std::env::temp_dir();
        let a: Arc<Activity> = Arc::default();
        let stop = Arc::new(AtomicBool::new(true));
        let v = watch(&[a], &dir, &dir, &stop);
        assert_eq!(v["queue_capacity"], QUEUE);
        assert_eq!(v["lost_samples"], json!([0]));
        assert_eq!(v["timeline"].as_array().unwrap().len(), 1);
        assert!(!v.to_string().contains(dir.to_str().unwrap().trim_end_matches('/')), "{v}");
    }

    #[test]
    fn it_says_what_machine_this_is() {
        let v = host();
        assert!(v["cores"].as_u64().unwrap() > 0 && v["memoryBytes"].as_u64().unwrap() > 0);
        assert!(v.get("host").is_none() && v.get("hostname").is_none());
    }
}
