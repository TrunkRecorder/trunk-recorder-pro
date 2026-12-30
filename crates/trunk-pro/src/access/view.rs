//! The config as a listen-only page is sent it ([`listen_config`]): what the
//! pages a View user has show (the radios, the systems and their channels,
//! how calls are recorded, what's watched), and nothing that's a secret, a
//! way in, or where things are on the machine.
//!
//! Every field of every struct here is named as shown or withheld
//! ([`shown!`]): one added to the config doesn't compile until it's
//! decided, so a new secret is never sent because nobody thought of it.
//! What's withheld is sent as its default.

use trunk_app::config::{Channel, Config, Conventional, Diagnostics, LogSettings, MonitorSettings, RamSpool, Recording, Server, SignalDef, Site, Source, SourceKind, StorageSettings, System};
use trunk_recorder_plugin::Problem;

/// `$v` (a `$T`) with the fields listed first as they are and those
/// `withheld` as their defaults; a field in neither list is a compile error.
macro_rules! shown {
    ($v:expr, $T:ident { $($keep:ident),* $(,)? }) => {{
        let $T { $($keep,)* } = $v;
        $T { $($keep,)* }
    }};
    ($v:expr, $T:ident { $($keep:ident),* $(,)? } withheld { $($drop:ident),* $(,)? }) => {{
        let $T { $($keep,)* $($drop: _,)* } = $v;
        $T { $($keep,)* ..Default::default() }
    }};
}

/// See the module.
pub fn listen_config(c: &Config) -> Config {
    // Withheld: plugin settings (API keys) and what's sent when, key
    // sources, and what the config has that the recorder doesn't know.
    let mut c = shown!(c.clone(), Config { config_version, sources, systems, conventional, next_system_id, next_site_id, next_source_id, recording, server, log, storage, monitor, find_signals, diagnostics }
        withheld { plugins, plugin_delays, keys, other, notes, numbered, fresh });
    c.sources = c.sources.into_iter().map(|s| shown!(s, Source { id, kind, center_hz, rate_hz, ppm, auto_tune, guard_hz, name })).map(source).collect();
    c.systems = c.systems.into_iter().map(system).collect();
    c.conventional = c.conventional.into_iter().map(conventional).collect();
    c.recording = recording(c.recording);
    // Withheld: how the recorder is reached and by whom (addresses, other
    // interfaces' ports, origins, the users, the certificate's files).
    c.server = shown!(c.server, Server { port, auto_start, trp_api, hostname, name } withheld { bind, allowed_origins, interfaces, auth, tls, advertise, mac_icon, other });
    c.log = shown!(c.log, LogSettings { level, console, file, syslog_friendly, syslog, color, frequency_format, talkgroup_display_format, status_as_string, control_warn_rate_per_s }
        withheld { dir, other });
    // The database's address can hold its password.
    c.storage = shown!(c.storage, StorageSettings { backend, low_write, retention_days, commit_seconds, stats_days, radio_index, registry_radios, registry_days, talkgroup_index, site_activity }
        withheld { url });
    c.monitor = shown!(c.monitor, MonitorSettings { check_hosts, check_every_s, network_checks, time_server, clock_warn_ms, check_updates });
    c.diagnostics = shown!(c.diagnostics, Diagnostics { rules, budget } withheld { capture_dir });
    c
}

/// What a listen-only page isn't told of a disk (where it's mounted) and of a folder calls are
/// written to (where it is, what the system said of it, which names it): the `host` message's rows
/// and the folder events alike.
const DISK_WITHHELD: &[&str] = &["path", "mount"];
const FOLDER_WITHHELD: &[&str] = &["path", "detail", "fix"];

/// `v` (an object) without `keys`.
fn without(v: &mut serde_json::Value, keys: &[&str]) {
    if let Some(o) = v.as_object_mut() {
        keys.iter().for_each(|k| drop(o.remove(*k)));
    }
}

/// The `host` message as a listen-only page is sent it: the computer's figures, without where on it
/// things are kept (the disks' and folders' paths and mount points, what the system said of a
/// folder, which names it, Spotlight's note on the recordings folder, and where TETRA's codec tables
/// go, which Setup alone shows, and how the recorder itself is updated), and its problems without
/// the plugins' (whose messages are control access's).
pub fn listen_host(b: &trunk_app::protocol::Body) -> trunk_app::protocol::Body {
    use serde_json::Value;
    let mut b = b.clone();
    if let Some(p) = b.get_mut("platform") {
        for (rows, keys) in [("disks", DISK_WITHHELD), ("folders", FOLDER_WITHHELD)] {
            p.get_mut(rows).and_then(Value::as_array_mut).into_iter().flatten().for_each(|r| without(r, keys));
        }
        without(p, &["spotlight", "tetraCodec"]);
        // (How this copy gets the newer version: it names the folder it's in.)
        if let Some(u) = p.get_mut("update") {
            without(u, &["install"]);
        }
    }
    if let Some(ps) = b.get_mut("problems").and_then(Value::as_array_mut) {
        listen_problems(ps);
    }
    b
}

/// Whether a listen-only page or caller is told problem `p` (as JSON): not a plugin's (whose
/// messages, like the plugins list, are control access's), nor of an update from a service that keeps
/// failing (what the service said of the owner's account there, as RadioReference's sign-in and
/// updates are control access's). A problem names no place on the
/// computer (a folder's detail and fix are its `host` row's, [`FOLDER_WITHHELD`]).
fn listen_told(p: &serde_json::Value) -> bool {
    p["about"]["of"] != "plugin" && p["what"]["kind"] != "updateFailing"
}

/// A `stats` message's `problems` as a listen-only page is sent them ([`listen_told`]); None: as they are.
pub fn listen_stats(problems: &[Problem]) -> Option<Vec<Problem>> {
    let told: Vec<Problem> = problems.iter().filter(|p| listen_told(&serde_json::json!(p))).cloned().collect();
    (told.len() < problems.len()).then_some(told)
}

/// A `monitorEvent` as a listen-only page is sent it, live and in the greeting's replay: a
/// problem's events as its problems are told ([`listen_told`]); none: not sent to it.
pub fn listen_event(b: &trunk_app::protocol::Body) -> Option<trunk_app::protocol::Body> {
    b.get("problem").is_none_or(listen_told).then(|| b.clone())
}

/// Problems (as JSON) as a listen-only page or caller is told them ([`listen_told`]).
pub fn listen_problems(ps: &mut Vec<serde_json::Value>) {
    ps.retain(listen_told);
}

/// A stream's address can hold its login: withheld (its label, which the pages show, has none).
fn source(mut s: Source) -> Source {
    if let SourceKind::Stream { url } = &mut s.kind {
        url.clear();
    }
    s
}

fn system(s: System) -> System {
    let mut s = shown!(s, System { id, short_name, name, receive_on, fcc, share, share_site_names, share_talkgroups, site_names, directory, radio_reference, kind, enabled, unit_names, recording, record_talkgroups, default_mode, nxdn_type, signals, preferred_site, sites }
        withheld { keys, plugins, plugin_delays, other });
    s.signals = s.signals.into_iter().map(signal).collect();
    s.sites = s.sites.into_iter().map(|x| shown!(x, Site { id, name, directory_id, name_origin, enabled, control_channels_hz, modulation, expect, voice_channels_hz, bandplan, bandplan_base_hz, bandplan_spacing_hz, bandplan_offset, bandplan_high_hz, lcn_table_hz, dmr_channels_hz, color_code, nxdn_rate, nxdn_channels_hz, ran, esk, extended_addressing }
        withheld { other })).collect();
    s
}

fn conventional(v: Conventional) -> Conventional {
    let mut v = shown!(v, Conventional { id, short_name, name, fcc, radio_reference, enabled, squelch_db, auto_squelch, demod, channels, signals, recording, unit_names }
        withheld { channel_file, channel_file_status, plugins, plugin_delays, keys, other });
    v.channels = v.channels.into_iter().map(|x| shown!(x, Channel { freq_hz, mode, name, talkgroup, code, slot, match_talkgroup, description, tag, group, squelch_db, bandwidth_khz, enabled, receive_on, auto_tune, stereo, denoise_db })).collect();
    v.signals = v.signals.into_iter().map(signal).collect();
    v
}

fn signal(d: SignalDef) -> SignalDef {
    shown!(d, SignalDef { id, name, pattern, tones_hz, digits, knox, lengths_s, extra_tolerance_pct, talkgroups } withheld { other })
}

fn recording(r: Recording) -> Recording {
    let mut r = shown!(r, Recording { call_timeout_s, conversation_mode, record_unknown, record_encrypted, record_unit_to_unit, keep_silent_calls, keep_noise_calls, min_call_s, max_call_s, min_transmission_s, normalize_audio, digital_level_db, analog_level_db, denoise_db, tone_steady_db, vocoder, ambe_vocoder, quiet_db, archive_wav, archive_m4a, call_log, archive_files_on_failure, data_only, filename_format, preroll_s, max_recorders, taps, drop_duplicate_calls, m4a, ram_spool }
        withheld { capture_dir, other });
    r.ram_spool = shown!(r.ram_spool, RamSpool { enabled, size_mb } withheld { dir });
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Every field that's a secret, a way in or a place on the machine,
    /// marked: none of them is sent, and what the pages show still is.
    #[test]
    fn listen_is_sent_what_its_pages_show_and_no_more() {
        let full: Config = serde_json::from_value(json!({
            "sources": [{ "type": "rtlsdr", "serial": "201", "centerHz": 855e6, "rateHz": 2.4e6 }, { "type": "stream", "url": "https://user:MARK-streampw@feeds.example.com/1" }],
            "plugins": { "openmhz": { "copies": [{ "id": 1, "enabled": true, "settings": { "apiKey": "MARK-plugin" } }] } },
            "pluginDelays": [{ "plugins": ["MARK-delay"], "delayS": 30 }],
            "keys": { "a": { "file": "MARK-keys.json", "passwordFile": "MARK-pass" } },
            "markUnknown": "MARK-other",
            "systems": [{ "shortName": "x", "type": "p25", "keys": "MARK-syskeys", "plugins": { "openmhz": { "1": { "apiKey": "MARK-sysplugin" } } }, "markSys": "MARK-sysother", "pluginDelays": [{ "plugins": ["MARK-sysdelay"], "delayS": 5 }],
                          "sites": [{ "name": "one", "controlChannelsHz": [855e6], "markSite": "MARK-siteother" }] }],
            "conventional": [{ "shortName": "c", "channelFile": "/MARK-channels.csv", "plugins": { "p": { "1": { "k": "MARK-convplugin" } } }, "keys": "MARK-convkeys",
                               "channels": [{ "freqHz": 155e6, "name": "Fire" }] }],
            "recording": { "captureDir": "/MARK-recordings", "ramSpool": { "enabled": true, "dir": "/MARK-spool" }, "markRec": "MARK-recother" },
            "server": { "port": 8080, "bind": "MARK-bind", "allowedOrigins": ["https://MARK-origin"], "interfaces": { "MARK-interface": { "port": 9000 } }, "hostname": "radio.example",
                        "tls": { "cert": "/MARK-cert.pem", "key": "/MARK-key.pem" },
                        "auth": { "enabled": true, "users": { "MARK-user": { "access": "control", "token": { "hash": "MARK-hash", "created": 1 } } } } },
            "log": { "dir": "/MARK-logs" },
            "storage": { "backend": "postgres", "url": "postgres://trp:MARK-password@db/trunk" },
            "monitor": { "checkHosts": ["example.com"] },
            "diagnostics": { "captureDir": "/MARK-iq" },
        }))
        .unwrap();
        let marks = serde_json::to_string(&full).unwrap().matches("MARK-").count();
        assert_eq!(marks, 27, "the config kept what the test marked: {marks}");
        let sent = serde_json::to_value(listen_config(&full)).unwrap();
        assert!(!sent.to_string().contains("MARK-"), "{sent}");
        for gone in ["plugins", "keys", "pluginDelays"] {
            assert!(sent.get(gone).is_none_or(|v| v == &json!({}) || v == &json!([])), "{gone}");
            assert!(sent["systems"][0].get(gone).is_none_or(|v| v == &json!({}) || v == &json!([]) || v == ""), "a system's {gone}");
        }
        assert!(sent["server"].get("auth").is_none(), "the users");
        assert_eq!((&sent["storage"]["backend"], &sent["server"]["port"], &sent["server"]["hostname"]), (&json!("postgres"), &json!(8080), &json!("radio.example")));
        assert_eq!((&sent["systems"][0]["shortName"], &sent["systems"][0]["sites"][0]["controlChannelsHz"][0]), (&json!("x"), &json!(855e6)));
        assert_eq!((&sent["conventional"][0]["channels"][0]["name"], &sent["sources"][0]["serial"]), (&json!("Fire"), &json!("201")));
        assert_eq!((&sent["recording"]["ramSpool"]["enabled"], &sent["monitor"]["checkHosts"][0]), (&json!(true), &json!("example.com")));
    }

    /// The host's figures go to a listen-only page without where on the computer things are kept,
    /// and with the rest: how full a disk is, whether a folder works and why not.
    #[test]
    fn listen_is_sent_the_hosts_figures_and_no_places() {
        let full = trunk_app::protocol::body(json!({ "t": 1.5, "values": { "plat/cpu": 3 }, "platform": {
            "os": "macOS", "disks": [{ "name": "recordings", "path": "/Users/MARK-me/calls", "mount": "/Users/MARK-me", "totalBytes": 100, "freeBytes": 40 }],
            "folders": [{ "name": "recordings", "path": "/Users/MARK-me/calls", "ok": false, "why": "Not a folder", "detail": "/Users/MARK-me/calls: not a directory", "fix": "Remove /Users/MARK-me/calls", "lost": 2 }],
            "spotlight": { "path": "/Users/MARK-me/calls", "state": "indexed", "why": "10 files" },
            "update": { "version": "9.9.9", "url": "https://example.com", "install": { "kind": "folder", "why": "The recorder can't write to /opt/MARK-me", "command": "sudo /opt/MARK-me/trunk-pro update" } },
            "tetraCodec": { "folder": "/Users/MARK-me/tetra-codec", "found": false, "problem": "/Users/MARK-me/tetra-codec: no CLSP_334.TAB" } },
            "problems": [{ "about": { "of": "plugin", "id": "MARK-plugin" }, "level": "error", "what": { "kind": "serviceDown", "name": "MARK-service", "error": "" }, "since": 1 },
                         { "about": { "of": "system", "id": 1 }, "level": "info", "what": { "kind": "updateFailing", "service": "radioReference", "error": "RadioReference didn't take the login: MARK-user expired" }, "since": 1 },
                         { "about": { "of": "disk", "id": "recordings" }, "level": "warning", "what": { "kind": "diskFull", "usedPct": 92.0 }, "since": 1.0 }] }));
        let sent = serde_json::Value::Object(listen_host(&full));
        assert!(!sent.to_string().contains("MARK-"), "{sent}");
        assert_eq!((&sent["t"], &sent["values"]["plat/cpu"], &sent["platform"]["os"]), (&json!(1.5), &json!(3), &json!("macOS")));
        assert_eq!((&sent["platform"]["disks"][0]["freeBytes"], &sent["platform"]["disks"][0]["name"]), (&json!(40), &json!("recordings")));
        assert_eq!((&sent["platform"]["folders"][0]["why"], &sent["platform"]["folders"][0]["lost"], &sent["platform"]["folders"][0]["ok"]), (&json!("Not a folder"), &json!(2), &json!(false)));
        assert_eq!(sent["platform"]["update"], json!({ "version": "9.9.9", "url": "https://example.com" }));
        assert_eq!(sent["problems"].as_array().map(Vec::len), Some(1), "the disk's, not the plugin's or the update's");
        // The same of the same problems, whichever message has them.
        let all: Vec<Problem> = serde_json::from_value(full["problems"].clone()).unwrap();
        assert_eq!(listen_stats(&all).map(|told| json!(told)), Some(sent["problems"].clone()));
        assert_eq!(listen_stats(&all[2..]), None, "nothing withheld");
        let stats = crate::runtime::Out::of(&trunk_app::protocol::ToClient::Stats { t: 1.0, values: Default::default(), problems: all.clone() });
        let heard = |control| crate::server::text_for(&stats, control).map(|s| serde_json::from_str::<serde_json::Value>(s).unwrap()["problems"].clone());
        assert_eq!((heard(true), heard(false)), (Some(json!(all)), Some(sent["problems"].clone())), "a stats message's");
        assert_eq!(listen_event(&trunk_app::protocol::body(json!({ "kind": "problem", "problem": full["problems"][1] }))), None);
        assert_eq!(listen_host(&trunk_app::protocol::body(json!({ "t": 1 }))), trunk_app::protocol::body(json!({ "t": 1 })), "a host with no platform is as it was");
    }
}
