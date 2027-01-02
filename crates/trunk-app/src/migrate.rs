//! Upgrading what an older version left — for a while only: a system's
//! keys file named in `keys` (before key sources, v0.1.10), interfaces as a
//! list and `server.home` (before interfaces had ports, v0.1.14), the audio
//! kept as `audioArchive` and `compressWav` (before v0.2.4), a
//! conventional channel's `tone` (before v0.2.6), each
//! site a system of its own (before v0.1.15; see
//! research/multi-site-systems.md), talkgroups kept as files beside
//! the config and the `files` store (before the store, v0.2.12:
//! [`files_into_store`], [`storage`]), and unit names kept in the config
//! (`unitNames.csv`, before v0.3.1: [`unit_names`]), and `receiveOn` naming
//! sources by label (before they had ids: [`source_ids`]), and plugins' copies
//! as lists in each system's settings (before config version 1:
//! [`plugin_copies`]), and the Fixed-point voice decoder (up to v0.8.6:
//! [`fixed_vocoder`]). Everything that reads an older config,
//! or the files kept under a former system's name, goes through here; the
//! web's side is web/src/migrate.ts. To drop the upgrade, delete both (and
//! their tests) and the few lines the compiler then points at.

mod plugin_copies;

use std::path::{Path, PathBuf};

use trunk_core::trunk::SiteConfig;

use crate::config::{Config, System};

/// A site's keys in a system's config (before sites, a system had them itself).
const SITE_KEYS: &[&str] = &[
    "controlChannelsHz", "modulation", "expect", "voiceChannelsHz", "bandplan", "bandplanBaseHz", "bandplanSpacingHz", "bandplanOffset", "bandplanHighHz",
    "lcnTableHz", "dmrChannelsHz", "colorCode", "nxdnRate", "nxdnChannelsHz", "ran",
];

/// Before systems had sites, each site was a system of its own (its control
/// channels and the rest at the system's top level), joined to others by a
/// `siteGroup`, or by site locks naming one system. Such systems become
/// systems with sites, in `v` (a config's JSON): each old system a site named
/// as it was — so its band plan file, the talkgroup file's Preferred Site and
/// its recordings still match — and those joined one system, the first's
/// short name and settings its own. Returns what changed, to tell.
pub fn config(v: &mut serde_json::Value) -> Vec<String> {
    keys(v);
    server(v);
    archive(v);
    let mut notes = channels(v);
    notes.extend(storage(v));
    notes.extend(sites(v));
    notes.extend(talkgroups(v));
    notes.extend(unit_names(v));
    notes.extend(source_ids(v));
    notes.extend(plugin_copies::plugin_copies(v));
    notes.extend(fixed_vocoder(v));
    notes
}

/// Every system in `v`, the trunked ones, then the conventional.
fn systems_mut(v: &mut serde_json::Value) -> Vec<&mut serde_json::Value> {
    let mut lists = [None, None];
    for (k, list) in v.as_object_mut().into_iter().flatten() {
        if let Some(at) = ["systems", "conventional"].iter().position(|n| n == k) {
            lists[at] = list.as_array_mut();
        }
    }
    lists.into_iter().flatten().flatten().collect()
}

/// The Fixed-point voice decoder is gone, and every config saved while it was the default names it, chosen or
/// not: so it's no choice of a decoder, and today's default plays instead. A system's own (written by hand:
/// it did nothing then) goes too, and the system follows the recording settings. Returns what changed, to tell.
fn fixed_vocoder(v: &mut serde_json::Value) -> Vec<String> {
    use serde_json::Value;
    /// Take it out of `of`'s recording settings; whether it was there.
    fn take(of: &mut Value) -> bool {
        let Some(recording) = of.get_mut("recording").and_then(Value::as_object_mut) else { return false };
        let named = recording.get("vocoder").and_then(Value::as_str).map(|n| n.trim().to_ascii_lowercase());
        let fixed = matches!(named.as_deref(), Some("fixed" | "fixed-point"));
        if fixed {
            recording.remove("vocoder");
        }
        fixed
    }
    let mut notes = vec![];
    if take(v) {
        notes.push("The Fixed-point voice decoder is gone: P25 Phase 1 and ProVoice calls are played by Radio-like now. Standard is the nearest to it (Setup → Recording → Advanced → Digital voice).".into());
    }
    for sys in systems_mut(v) {
        if take(sys) {
            let name = sys.get("shortName").and_then(Value::as_str).unwrap_or("");
            notes.push(format!("{name}: its own voice decoder was Fixed-point, which is gone: it follows Setup → Recording's now."));
        }
    }
    notes
}

/// `receiveOn` named sources by label ("RTL-SDR SN 200"); a source has an id now, and it names those
/// (see [`crate::config::Source::id`]). The sources are numbered here, as reading the config would,
/// and each label becomes the id of the first source it labels (0, no source, when none: such a
/// system or row isn't received on anything, as before). Returns what changed, to tell.
fn source_ids(v: &mut serde_json::Value) -> Vec<String> {
    use serde_json::Value;
    /// Each `receiveOn` there is, of a system and of a conventional system's channels.
    fn each(v: &mut Value, f: &mut dyn FnMut(&mut Vec<Value>)) {
        for sys in systems_mut(v) {
            let channels = sys.get_mut("channels").and_then(Value::as_array_mut).into_iter().flatten();
            for row in channels {
                row.get_mut("receiveOn").and_then(Value::as_array_mut).into_iter().for_each(&mut *f);
            }
            sys.get_mut("receiveOn").and_then(Value::as_array_mut).into_iter().for_each(&mut *f);
        }
    }
    let mut labelled = false;
    each(v, &mut |on| labelled |= on.iter().any(Value::is_string));
    if !labelled {
        return vec![];
    }
    let mut sources: Vec<crate::config::Source> = v.get("sources").and_then(Value::as_array).map_or_else(Vec::new, |a| a.iter().filter_map(|s| serde_json::from_value(s.clone()).ok()).collect());
    let mut next = v.get("nextSourceId").and_then(Value::as_u64).unwrap_or(0) as u32;
    crate::config::assign_source_ids(&mut sources, &mut next);
    if let Some(a) = v.get_mut("sources").and_then(Value::as_array_mut).filter(|a| a.len() == sources.len()) {
        for (s, n) in a.iter_mut().zip(&sources) {
            s["id"] = n.id.0.into();
        }
        v["nextSourceId"] = next.into();
    }
    each(v, &mut |on| {
        for l in on.iter_mut() {
            if let Value::String(label) = l {
                *l = sources.iter().find(|s| s.label() == *label).map_or(0, |s| s.id.0).into();
            }
        }
    });
    vec!["A system's or channel's `receiveOn` names its sources by their ids now (it named them by label).".into()]
}

/// The systems (trunked, upgraded as [`sites`] says, and conventional) of an
/// older config (`v`) that held a file's text where `text` finds it, by
/// short name (an empty one left out).
fn texts_of(v: &serde_json::Value, text: fn(&serde_json::Value) -> Option<&str>) -> std::collections::BTreeMap<String, String> {
    let mut v = v.clone();
    sites(&mut v);
    let systems = ["systems", "conventional"].into_iter().flat_map(|l| v.get(l).and_then(serde_json::Value::as_array).cloned().unwrap_or_default());
    systems
        .filter_map(|s| Some((s.get("shortName")?.as_str()?.to_string(), text(&s)?.to_string())).filter(|(_, t)| !t.trim().is_empty()))
        .collect()
}

/// Unit names were kept in the config (`unitNames.csv` and the file's
/// `name`, before v0.3.1); they are the store's rows now
/// ([`crate::config::SystemNames`]). Their copies leave the config here
/// ([`move_files_out`] wrote them beside it first; [`files_into_store`]
/// takes them in). Returns which moved, to tell.
fn unit_names(v: &mut serde_json::Value) -> Vec<String> {
    let moved: Vec<String> = unit_names_of(v).into_keys().collect();
    for sys in systems_mut(v) {
        if let Some(u) = sys.get_mut("unitNames").and_then(serde_json::Value::as_object_mut) {
            u.remove("csv");
            u.remove("name");
        }
    }
    if moved.is_empty() {
        return vec![];
    }
    vec![format!("Unit names are kept in the store now: moved {}'s out of the config.", moved.join("'s, "))]
}

/// The unit names files an older config (`v`) holds, by short name.
pub fn unit_names_of(v: &serde_json::Value) -> std::collections::BTreeMap<String, String> {
    texts_of(v, |s| s.get("unitNames")?.get("csv")?.as_str())
}

/// Where [`move_files_out`] writes system `short_name`'s unit names from an
/// older config, beside it (`dir`), for [`files_into_store`].
pub fn unit_names_path(dir: &Path, short_name: &str) -> PathBuf {
    dir.join(format!("{short_name}.unit-names.csv"))
}

/// Talkgroup files were kept in the config (`talkgroupsCsv`, before
/// v0.1.16); they are the store's rows now ([`crate::config::SystemNames`]).
/// Their copies leave the config here; [`talkgroups_of`] gives them to the
/// platform to keep (the desktop app: [`move_files_out`]). Returns which
/// moved, to tell.
fn talkgroups(v: &mut serde_json::Value) -> Vec<String> {
    let moved: Vec<String> = talkgroups_of(v).into_keys().collect();
    for sys in v.get_mut("systems").and_then(serde_json::Value::as_array_mut).into_iter().flatten() {
        if let Some(o) = sys.as_object_mut() {
            o.remove("talkgroupsCsv");
            o.remove("talkgroupsName");
        }
    }
    if moved.is_empty() {
        return vec![];
    }
    vec![format!("Talkgroups are kept in the store now: moved {}'s out of the config.", moved.join("'s, "))]
}

/// The talkgroup files an older config (`v`, its JSON) holds, by its
/// systems' short names once it is upgraded (systems it joins into one keep
/// the first's file, as [`sites`] says).
pub fn talkgroups_of(v: &serde_json::Value) -> std::collections::BTreeMap<String, String> {
    texts_of(v, |s| s.get("talkgroupsCsv")?.as_str())
}

/// Before a config (at `path`) is read ([`Config::load`]): the files an
/// older config holds written beside it — its talkgroup files
/// ([`crate::config::talkgroups_path`]) and unit names ([`unit_names_path`]),
/// those not there already. Reading the config then leaves them out of it.
pub fn move_files_out(path: &Path) -> Result<(), crate::files::Problem> {
    let Ok(text) = std::fs::read_to_string(path) else { return Ok(()) };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return Ok(()) };
    let dir = path.parent().unwrap_or(Path::new("."));
    let files = talkgroups_of(&v).into_iter().map(|(s, csv)| (crate::config::talkgroups_path(dir, &s), csv)).chain(unit_names_of(&v).into_iter().map(|(s, csv)| (unit_names_path(dir, &s), csv)));
    for (to, csv) in files {
        if !to.exists() {
            crate::files::write_atomic(&to, csv)?;
        }
    }
    Ok(())
}

/// A list of a system's names an older version kept as a file beside the
/// config: what it is called, where it is, and how it is read.
pub struct OldFiles<R> {
    pub what: &'static str,
    pub path: fn(&Path, &str) -> PathBuf,
    pub read: fn(&str) -> Vec<R>,
}

/// Talkgroup files beside the config (before the store, v0.2.12).
pub const TALKGROUP_FILES: OldFiles<trunk_core::trunk::TalkgroupRow> = OldFiles { what: "talkgroups", path: crate::config::talkgroups_path, read: trunk_core::trunk::parse_rows };

/// Unit names an older config held, written beside it ([`move_files_out`]; before v0.3.1).
pub const UNIT_NAME_FILES: OldFiles<trunk_core::trunk::UnitNameRow> = OldFiles { what: "unit names", path: unit_names_path, read: |t| trunk_core::trunk::read_unit_names(t).unit_names };

/// Before the store (v0.2.12), `storage.backend` could be `files`: the
/// store is a database always now, so that's the default (SQLite), and the
/// other old setting that went with it, `batchSeconds`, goes too.
fn storage(v: &mut serde_json::Value) -> Vec<String> {
    let Some(st) = v.get_mut("storage").and_then(serde_json::Value::as_object_mut) else { return vec![] };
    st.remove("batchSeconds");
    if st.get("backend").and_then(serde_json::Value::as_str) != Some("files") {
        return vec![];
    }
    st.remove("backend");
    vec!["storage.backend \"files\" is gone: what the recorder keeps is in its store (SQLite, beside the config) now.".into()]
}

/// Before the store, a system's talkgroups were a file beside the config,
/// `<short name>.talkgroups.csv`; before v0.3.1 its unit names were in the
/// config ([`move_files_out`] writes those, and an older config's talkgroup
/// files, out beside it first, so that saving the config without them loses
/// nothing). Each such file (`files` says which kind) of `cfg`'s systems is
/// read into the store, here: handed to `keep` (Ok: the store has them now;
/// the origin is the file's), then renamed `….csv.imported`. A system the
/// store already has some for (`stored`) keeps them: its file is renamed
/// `….unused`. A file that can't be kept is left, to try at the next start.
/// Returns what was done, to tell.
///
/// Temporary, as the rest of this module: to drop it, delete this, the
/// call in trunk-pro's `main.rs` (marked) and the tests.
pub fn files_into_store<R: trunk_core::trunk::NameRow>(path: &Path, cfg: &Config, files: &OldFiles<R>, stored: &dyn Fn(&str) -> bool, keep: &mut dyn FnMut(&str, Vec<R>) -> Result<(), String>) -> Vec<String> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let names = cfg.systems.iter().map(|s| &s.short_name).chain(cfg.conventional.iter().map(|c| &c.short_name));
    let what = files.what;
    let mut notes = Vec::new();
    for name in names {
        let file = (files.path)(dir, name);
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        let set_aside = |to: &str| crate::files::rename(&file, &file.with_extension(format!("csv.{to}")));
        if stored(name) {
            let _ = set_aside("unused");
            notes.push(format!("{}: {name} already has {what} in the store; the file is kept as {}.unused", file.display(), file.display()));
            continue;
        }
        let at = std::fs::metadata(&file).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
        let origin = trunk_core::trunk::Origin { kind: trunk_core::trunk::OriginKind::File, name: file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), at };
        let rows = trunk_core::trunk::replace_rows(&[], (files.read)(&text), Some(&origin));
        let n = rows.len();
        match keep(name, rows) {
            Ok(()) => {
                let _ = set_aside("imported");
                notes.push(format!("{}: {n} {what} of {name} moved into the store (the file is kept as {}.imported)", file.display(), file.display()));
            }
            Err(e) => notes.push(format!("{}: {name}'s {what} couldn't be moved into the store ({e}); tried again at the next start", file.display())),
        }
    }
    notes
}

/// Before key sources (v0.1.10), a system's `keys` named its keys file: such
/// a file becomes a source (named after it), which the system names instead.
fn keys(v: &mut serde_json::Value) {
    use serde_json::{json, Map, Value};
    let mut sources: Map<String, Value> = v.get("keys").and_then(Value::as_object).cloned().unwrap_or_default();
    let mut changed = false;
    for sys in systems_mut(v) {
        let Some(file) = sys.get("keys").and_then(Value::as_str).map(|k| k.trim().to_string()) else { continue };
        if file.is_empty() || sources.contains_key(&file) {
            continue;
        }
        let name = match sources.iter().find(|(_, s)| s["file"] == file.as_str()) {
            Some((n, _)) => n.clone(),
            None => {
                let stem = Path::new(&file).file_stem().and_then(|s| s.to_str()).unwrap_or("keys").to_string();
                let name = (1..).map(|i| if i == 1 { stem.clone() } else { format!("{stem}-{i}") }).find(|n| !sources.contains_key(n)).unwrap();
                sources.insert(name.clone(), json!({ "file": file }));
                name
            }
        };
        sys["keys"] = Value::String(name);
        changed = true;
    }
    if changed {
        v["keys"] = Value::Object(sources);
    }
}

/// Before v0.2.6 a conventional channel's `tone` held its whole code
/// (`CC 1 TS 2 TG 201`, `NAC 293`); now `code`, `slot` and
/// `matchTalkgroup` do. And P25 rows sharing a frequency keep the number
/// they filed under ([`crate::config::keep_p25_numbers`]). A row that doesn't
/// read is left for the config's own error. Returns what changed, to tell.
fn channels(v: &mut serde_json::Value) -> Vec<String> {
    use crate::config::{keep_p25_numbers, Channel};
    use serde_json::Value;
    let mut kept = 0;
    for sys in v.get_mut("conventional").and_then(Value::as_array_mut).into_iter().flatten() {
        let Some(rows) = sys.get_mut("channels").and_then(Value::as_array_mut) else { continue };
        if !rows.iter().any(|r| r.get("tone").is_some()) {
            continue;
        }
        let Ok(mut chans) = rows.iter().map(|r| serde_json::from_value::<Channel>(r.clone())).collect::<Result<Vec<_>, _>>() else { continue };
        for (c, r) in chans.iter_mut().zip(rows.iter()) {
            let tone = r.get("tone").and_then(Value::as_str).unwrap_or("");
            if c.set_access(tone).is_err() {
                // As it was: Start says what's wrong with it.
                c.code = tone.to_string();
            }
        }
        kept += keep_p25_numbers(&mut chans);
        *rows = chans.iter().filter_map(|c| serde_json::to_value(c).ok()).collect();
    }
    if kept == 0 {
        return vec![];
    }
    vec![format!("{kept} P25 channel row(s) sharing a frequency now have the talkgroup number their calls were filed under written in: a row without one files calls under the talkgroup the air names.")]
}

/// Before v0.2.4 one setting kept a call's audio (`audioArchive`), and
/// `compressWav` an .m4a of it too; now each kind of file has its own
/// (`archiveWav`, `archiveM4a`). The recording settings, and each system's
/// own, keep what they kept: the WAV with the audio, the M4A with both. (A
/// Trunk Recorder config says the same, so it's read the same.)
fn archive(v: &mut serde_json::Value) {
    use serde_json::Value;
    let old = |r: &Value, k: &str| r.get(k).and_then(Value::as_bool);
    // The recording settings' (each default as it was: audio kept, no M4A).
    let base = v.get("recording").map_or((true, false), |r| (old(r, "audioArchive").unwrap_or(true), old(r, "compressWav").unwrap_or(false)));
    let upgrade = |r: &mut Value, (audio, m4a): (bool, bool)| {
        let Some(o) = r.as_object_mut() else { return };
        let (a, c) = (o.remove("audioArchive").and_then(|x| x.as_bool()), o.remove("compressWav").and_then(|x| x.as_bool()));
        if a.is_none() && c.is_none() {
            return;
        }
        let (audio, m4a) = (a.unwrap_or(audio), c.unwrap_or(m4a));
        o.entry("archiveWav").or_insert(Value::Bool(audio));
        o.entry("archiveM4a").or_insert(Value::Bool(audio && m4a));
    };
    if let Some(r) = v.get_mut("recording") {
        upgrade(r, (true, false));
    }
    for sys in systems_mut(v) {
        if let Some(r) = sys.get_mut("recording") {
            upgrade(r, base);
        }
    }
}

/// Before interfaces had ports of their own (v0.1.14), `server.interfaces`
/// was a list (`{name, path}` each, served at /ui/<name>/) and `server.home`
/// said what / showed: the list becomes a map by id (ports are given on
/// load), and `home` goes (/ is the built-in interface).
fn server(v: &mut serde_json::Value) {
    use serde_json::{json, Map, Value};
    let Some(server) = v.get_mut("server").and_then(Value::as_object_mut) else { return };
    server.remove("home");
    if let Some(Value::Array(list)) = server.get("interfaces") {
        let map: Map<String, Value> = list
            .iter()
            .filter_map(|o| Some((o.get("name")?.as_str()?.to_ascii_lowercase().replace('_', "-"), json!({ "path": o.get("path")?.as_str()? }))))
            .collect();
        server.insert("interfaces".into(), Value::Object(map));
    }
}

/// Systems become systems with sites (see [`config`]).
fn sites(v: &mut serde_json::Value) -> Vec<String> {
    use serde_json::{Map, Value};
    let Some(systems) = v.get_mut("systems").and_then(Value::as_array_mut) else { return vec![] };
    if systems.iter().all(|s| s.get("sites").is_some()) {
        return vec![];
    }
    let str_of = |o: &Map<String, Value>, k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
    // Each old system made one of a site, with the system it joins (by its group or site lock).
    let mut made: Vec<(Option<String>, Map<String, Value>)> = Vec::new();
    for sys in systems.drain(..) {
        let Value::Object(mut o) = sys else { continue };
        if o.contains_key("sites") {
            made.push((None, o));
            continue;
        }
        let mut site = Map::new();
        site.insert("name".into(), Value::String(str_of(&o, "shortName")));
        if let Some(e) = o.get("enabled") {
            site.insert("enabled".into(), e.clone());
        }
        for k in SITE_KEYS {
            if let Some(x) = o.remove(*k) {
                site.insert((*k).into(), x);
            }
        }
        let kind = match str_of(&o, "type").to_ascii_lowercase().as_str() {
            "" => "p25".to_string(),
            k => k.to_string(),
        };
        let expect = site.get("expect").and_then(Value::as_object);
        let id = |k: &str| expect.and_then(|e| e.get(k)).and_then(Value::as_u64);
        let locked = match kind.as_str() {
            "p25" => id("wacn").zip(id("sysId")).map(|(w, s)| format!("p25:{w:x}.{s:x}")),
            "smartnet" => id("sysId").map(|s| format!("smartnet:{s:x}")),
            "nxdn" if !str_of(&o, "nxdnType").eq_ignore_ascii_case("typeD") => id("sysId").map(|s| format!("nxdn:{s:x}")),
            _ => None,
        };
        let group = match str_of(&o, "siteGroup") {
            g if !g.is_empty() => Some(format!("group:{g}")),
            _ => locked,
        };
        o.remove("siteGroup");
        o.insert("sites".into(), Value::Array(vec![Value::Object(site)]));
        made.push((group, o));
    }
    // What a site's old system had for the system: kept only from the first.
    const SYSTEM_KEYS: &[(&str, &str)] = &[
        ("talkgroupsCsv", "talkgroup file"), ("unitNames", "unit names"), ("recording", "recording rules"), ("plugins", "plugin settings"),
        ("pluginDelays", "plugin delays"), ("keys", "keys"), ("defaultMode", "default mode"), ("nxdnType", "NXDN type"),
    ];
    let mut notes = vec!["Systems have sites now: each system's control channels are its first site's (Setup, Systems).".to_string()];
    // Each system made: its group, its JSON, the old systems that joined it.
    type Made = (Option<String>, Map<String, Value>, Vec<String>);
    let mut out: Vec<Made> = Vec::new();
    for (group, o) in made {
        let joins = group.as_ref().and_then(|g| out.iter().position(|(h, ..)| h.as_ref() == Some(g)));
        let Some(i) = joins else {
            out.push((group, o, vec![]));
            continue;
        };
        let (_, first, joined) = &mut out[i];
        let name = str_of(&o, "shortName");
        let set = |x: &&Value| !(x.is_null() || x.as_str() == Some("") || x.as_object().is_some_and(Map::is_empty) || x.as_array().is_some_and(Vec::is_empty));
        let dropped: Vec<&str> = SYSTEM_KEYS.iter().filter(|(k, _)| o.get(*k).filter(set).is_some_and(|x| first.get(*k) != Some(x))).map(|(_, what)| *what).collect();
        if !dropped.is_empty() {
            notes.push(format!("{name}'s {} weren't kept: {} has its system's now.", dropped.join(", "), str_of(first, "shortName")));
        }
        if o.get("enabled").and_then(Value::as_bool).unwrap_or(true) {
            first.insert("enabled".into(), Value::Bool(true));
        }
        let more = o.get("sites").and_then(Value::as_array).cloned().unwrap_or_default();
        if let Some(Value::Array(to)) = first.get_mut("sites") {
            to.extend(more);
        }
        joined.push(name);
    }
    for (_, o, joined) in &out {
        if !joined.is_empty() {
            notes.push(format!("{} and {} are one system now, {}, with a site each (Setup, Systems).", str_of(o, "shortName"), joined.join(", "), str_of(o, "shortName")));
        }
    }
    // A site named as its system leaves its name out.
    for (_, o, _) in out.iter_mut() {
        let short = str_of(o, "shortName");
        for site in o.get_mut("sites").and_then(Value::as_array_mut).into_iter().flatten() {
            if site.get("name").and_then(Value::as_str).is_some_and(|n| n.trim() == short) {
                site.as_object_mut().map(|s| s.remove("name"));
            }
        }
    }
    *systems = out.into_iter().map(|(_, o, _)| Value::Object(o)).collect();
    notes
}

/// After [`config`] changed a config: the one read kept beside it
/// (`config.json.before-<version>`, this recorder's version, once), and the
/// upgraded one saved over it. Returns where the old one is.
pub fn save(cfg: &Config, path: &Path) -> Result<PathBuf, crate::files::Problem> {
    let old = path.with_extension(format!("json.before-{}", env!("CARGO_PKG_VERSION")));
    if !old.exists() {
        crate::files::copy(path, &old)?;
    }
    cfg.save(path)?;
    Ok(old)
}

/// The names `sys`'s sites had as systems of their own (but its short
/// name): their talker aliases and recordings are still kept under them.
pub fn old_names(sys: &System) -> Vec<String> {
    sys.sites.iter().map(|x| sys.site_name(x).to_string()).filter(|n| *n != sys.short_name).collect()
}

/// The name a site's band plan was kept under when it was a system of its
/// own (read once; it is saved under its key from then on).
pub fn old_bandplan(s: &SiteConfig) -> &str {
    &s.name
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    /// Talkgroup files beside a config go into the store and are renamed;
    /// a system the store already has talkgroups for keeps its own; one
    /// that can't be kept is left for next time.
    #[test]
    fn talkgroup_files_move_into_the_store() {
        let dir = std::env::temp_dir().join(format!("trp-tg-into-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let cfg = Config::from_json(r#"{ "systems": [{ "shortName": "a" }, { "shortName": "b" }, { "shortName": "c" }, { "shortName": "d" }] }"#).unwrap();
        for (n, csv) in [("a", "Decimal,Alpha Tag\n101,Fire\n102,EMS\n"), ("b", "1,x\n"), ("c", "7,Tac\n")] {
            std::fs::write(crate::config::talkgroups_path(&dir, n), csv).unwrap();
        }
        let mut kept: BTreeMap<String, usize> = BTreeMap::new();
        let notes = files_into_store(&path, &cfg, &TALKGROUP_FILES, &|n| n == "b", &mut |n, rows| {
            if n == "c" {
                return Err("refused".into());
            }
            kept.insert(n.to_string(), rows.len());
            Ok(())
        });
        assert_eq!(kept, BTreeMap::from([("a".to_string(), 2)]));
        assert_eq!(notes.len(), 3, "{notes:?}");
        let exists = |f: &str| dir.join(f).exists();
        assert!(exists("a.talkgroups.csv.imported") && !exists("a.talkgroups.csv"));
        assert!(exists("b.talkgroups.csv.unused"), "the store's own kept");
        assert!(exists("c.talkgroups.csv"), "left, to try again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An older config's unit names (trunked and conventional) move beside
    /// it and leave the config; then into the store, each from its file.
    #[test]
    fn unit_names_move_out_of_the_config_into_the_store() {
        let dir = std::env::temp_dir().join(format!("trp-unit-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{ "systems": [{ "shortName": "a", "sites": [{ "controlChannelsHz": [1] }], "unitNames": { "csv": "1234,Engine 12\n", "name": "a.csv", "mode": "ota" } }],
            "conventional": [{ "shortName": "c", "unitNames": { "csv": "/^7(\\d{3})$/,Medic $1\n" } }] }"#).unwrap();
        move_files_out(&path).unwrap();
        let c = Config::load(&path).unwrap();
        assert_eq!(c.systems[0].unit_names.mode, crate::config::UnitNamesMode::Ota, "the mode stays");
        assert!(!serde_json::to_string(&c).unwrap().contains("Engine 12") && c.notes.iter().any(|n| n.contains("Unit names are kept in the store")), "{:?}", c.notes);
        let mut kept: BTreeMap<String, Vec<trunk_core::trunk::UnitNameRow>> = BTreeMap::new();
        let notes = files_into_store(&path, &c, &UNIT_NAME_FILES, &|_| false, &mut |n, rows| {
            kept.insert(n.to_string(), rows);
            Ok(())
        });
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert_eq!(kept["a"][0].name, "Engine 12");
        assert_eq!(kept["c"][0].unit, "/^7(\\d{3})$/");
        assert_eq!(kept["a"][0].origin.as_ref().map(|o| (o.kind, o.name.as_str())), Some((trunk_core::trunk::OriginKind::File, "a.unit-names.csv")));
        assert!(dir.join("a.unit-names.csv.imported").exists() && !dir.join("a.unit-names.csv").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Fixed-point decoder is gone, and a config that names it only says what was the default: it gets
    /// today's, told once. Any other is a choice, and stays.
    #[test]
    fn the_fixed_point_decoder_becomes_the_default() {
        use crate::config::Vocoder;
        let read = |name: &str| Config::from_json(&format!(r#"{{ "recording": {{ "vocoder": "{name}", "minCallS": 2 }} }}"#)).unwrap();
        let told = |c: &Config| c.notes.iter().filter(|n| n.contains("Fixed-point")).count();
        for old in ["fixed", "Fixed-Point"] {
            let c = read(old);
            assert_eq!((c.recording.vocoder, c.recording.min_call_s, told(&c)), (Config::default().recording.vocoder, 2.0, 1), "{old}");
            let again = Config::from_json(&serde_json::to_string(&c).unwrap()).unwrap();
            assert_eq!((again.recording.vocoder, told(&again)), (c.recording.vocoder, 0), "{old}, once saved");
        }
        for (name, chosen) in [("standard", Vocoder::Standard), ("enhanced", Vocoder::Enhanced), ("mbelib", Vocoder::Mbelib)] {
            let c = read(name);
            assert_eq!((c.recording.vocoder, told(&c)), (chosen, 0), "{name}");
        }
        assert_eq!(told(&Config::from_json("{}").unwrap()), 0);
    }

    /// A system's own Fixed-point goes as well (#530: it stopped the config from being read), and the system
    /// follows the recording settings; its other rules, and any other decoder of its own, stay.
    #[test]
    fn a_systems_own_fixed_point_decoder_follows_the_recording_settings() {
        use crate::config::Vocoder;
        let c = Config::from_json(r#"{ "recording": { "vocoder": "enhanced" },
            "systems": [{ "shortName": "a", "sites": [{ "controlChannelsHz": [851012500] }], "recording": { "vocoder": "fixed", "minCallS": 2 } },
                { "shortName": "b", "sites": [{ "controlChannelsHz": [851512500] }], "recording": { "vocoder": "mbelib" } }],
            "conventional": [{ "shortName": "c", "channels": [{ "freqHz": 154100000 }], "recording": { "vocoder": "Fixed-Point" } }] }"#).unwrap();
        let own = [&c.systems[0].recording, &c.systems[1].recording, &c.conventional[0].recording];
        assert_eq!(own.map(|r| c.recording.with(r).vocoder), [Vocoder::Enhanced, Vocoder::Mbelib, Vocoder::Enhanced]);
        assert_eq!((own[0].vocoder, own[0].min_call_s, own[2].vocoder), (None, Some(2.0), None));
        let told: Vec<&str> = c.notes.iter().filter(|n| n.contains("Fixed-point")).map(|n| n.split(':').next().unwrap()).collect();
        assert_eq!(told, ["a", "c"]);
    }

    /// Recording settings as earlier versions wrote them. One retired, renamed or given other values goes
    /// here, as it was.
    const OLD_RECORDING: &[&str] = &[
        r#"{ "vocoder": "fixed" }"#,
        r#"{ "vocoder": "Fixed-Point", "minCallS": 2 }"#,
        r#"{ "audioArchive": false }"#,
        r#"{ "audioArchive": true, "compressWav": true }"#,
    ];

    /// Whatever a system can set of the recording settings is upgraded there as at the top (#530): on a
    /// trunked system, one from before sites, and a conventional one, the config reads, and the system
    /// records as a recorder with those settings at the top does.
    #[test]
    fn a_systems_own_recording_settings_are_upgraded_as_the_top_ones() {
        for old in OLD_RECORDING {
            let top = Config::from_json(&format!(r#"{{ "recording": {old} }}"#)).unwrap_or_else(|e| panic!("{old}, at the top: {e}")).recording;
            let c = Config::from_json(&format!(
                r#"{{ "systems": [{{ "shortName": "a", "sites": [{{ "controlChannelsHz": [851012500] }}], "recording": {old} }}, {{ "shortName": "b", "controlChannelsHz": [852012500], "recording": {old} }}],
                "conventional": [{{ "shortName": "c", "channels": [{{ "freqHz": 154100000 }}], "recording": {old} }}] }}"#
            ))
            .unwrap_or_else(|e| panic!("{old}, a system's own: {e}"));
            for own in c.systems.iter().map(|s| &s.recording).chain(c.conventional.iter().map(|v| &v.recording)) {
                assert_eq!(c.recording.with(own), top, "{old}");
            }
        }
    }

    /// The `files` store is gone: a config that had it reads as the default.
    #[test]
    fn the_files_store_becomes_the_default() {
        let c = Config::from_json(r#"{ "storage": { "backend": "files", "batchSeconds": 60, "retentionDays": 30 } }"#).unwrap();
        assert_eq!((c.storage.backend, c.storage.retention_days), (crate::config::StorageBackend::Sqlite, 30));
        assert!(c.notes.iter().any(|n| n.contains("\"files\" is gone")), "{:?}", c.notes);
    }

    use super::*;

    /// An older config: each system a site of its own, those its site group
    /// or site locks joined made one system.
    /// An older config's talkgroup files move beside it, one per system once
    /// upgraded (systems joined into one keep the first's); a file already
    /// there stays as it is.
    #[test]
    fn talkgroup_files_move_out_of_the_config() {
        let dir = std::env::temp_dir().join(format!("trunk-migrate-tg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{ "systems": [
            { "shortName": "a", "controlChannelsHz": [1], "siteGroup": "g", "talkgroupsCsv": "1,a" },
            { "shortName": "b", "controlChannelsHz": [2], "siteGroup": "g", "talkgroupsCsv": "2,b" },
            { "shortName": "c", "sites": [{ "controlChannelsHz": [3] }], "talkgroupsCsv": "3,c" },
            { "shortName": "d", "sites": [{ "controlChannelsHz": [4] }], "talkgroupsCsv": "" } ] }"#).unwrap();
        std::fs::write(crate::config::talkgroups_path(&dir, "c"), "kept").unwrap();
        move_files_out(&path).unwrap();
        let read = |n: &str| std::fs::read_to_string(crate::config::talkgroups_path(&dir, n)).ok();
        assert_eq!((read("a"), read("b"), read("c"), read("d")), (Some("1,a".into()), None, Some("kept".into()), None));
        let c = Config::from_json(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(!serde_json::to_string(&c).unwrap().contains("talkgroupsCsv"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A channel's `tone` becomes its code, slot and talkgroup; P25 rows
    /// sharing a frequency keep the number they filed under, a P25 row of
    /// its own doesn't get one (it files under the air's, as before).
    #[test]
    fn a_channels_tone_becomes_code_slot_and_talkgroup() {
        let c = Config::from_json(
            r#"{ "conventional": [{ "shortName": "conv", "channels": [
                { "freqHz": 154325000, "tone": "151.4" },
                { "freqHz": 451500000, "mode": "dmr", "tone": "CC 1 TS 2 TG 201", "name": "Dispatch" },
                { "freqHz": 453500000, "mode": "p25", "tone": "NAC 293" },
                { "freqHz": 453500000, "mode": "p25", "tone": "NAC 4F1", "talkgroup": 77 },
                { "freqHz": 453500000, "mode": "p25" },
                { "freqHz": 460125000, "mode": "p25", "tone": "NAC 293" },
                { "freqHz": 451800000, "mode": "nxdn48", "tone": "RAN 5" },
                { "freqHz": 154430000, "tone": "151.5" } ] }] }"#,
        )
        .unwrap();
        let rows: Vec<_> = c.conventional[0].channels.iter().map(|c| (c.code.as_str(), c.slot, c.match_talkgroup, c.talkgroup)).collect();
        assert_eq!(
            rows,
            [
                ("151.4", None, None, None),
                ("1", Some(2), Some(201), None),
                ("293", None, None, Some(453500)),
                ("4F1", None, None, Some(77)),
                ("", None, None, Some(4535002)),
                ("293", None, None, None),
                ("5", None, None, None),
                ("151.5", None, None, None),
            ]
        );
        assert!(c.notes.iter().any(|n| n.contains("2 P25 channel row(s)")), "{:?}", c.notes);
        assert!(!serde_json::to_string(&c).unwrap().contains("\"tone\""));
        // What doesn't read is kept, for Start to point out.
        assert!(c.conventional[0].channels[7].parsed_access().unwrap_err().contains("151.5"));
    }

    /// `audioArchive` and `compressWav` become a setting for each kind of
    /// file, keeping what was kept: everywhere, and in a system's own
    /// settings by what it set and the rest from the recording settings.
    #[test]
    fn the_audio_kept_becomes_a_wav_and_an_m4a() {
        let c = Config::from_json(
            r#"{ "recording": { "audioArchive": true, "compressWav": true }, "systems": [
                { "shortName": "a", "sites": [{ "controlChannelsHz": [1] }], "recording": { "audioArchive": false, "callLog": false } },
                { "shortName": "b", "sites": [{ "controlChannelsHz": [2] }], "recording": { "compressWav": false } },
                { "shortName": "c", "sites": [{ "controlChannelsHz": [3] }], "recording": { "minCallS": 2 } } ] }"#,
        )
        .unwrap();
        assert_eq!((c.recording.archive_wav, c.recording.archive_m4a), (true, true));
        let own = |i: usize| (c.systems[i].recording.archive_wav, c.systems[i].recording.archive_m4a);
        assert_eq!(own(0), (Some(false), Some(false)), "no audio: neither");
        assert_eq!(c.systems[0].recording.call_log, Some(false));
        assert_eq!(own(1), (Some(true), Some(false)), "the audio, without an M4A");
        assert_eq!(own(2), (None, None), "set nothing: still follows");
        let saved = serde_json::to_string(&c).unwrap();
        assert!(!saved.contains("audioArchive") && !saved.contains("compressWav"));
        // Never set: the defaults, as before (the WAV, no M4A).
        let c = Config::from_json(r#"{ "systems": [] }"#).unwrap();
        assert_eq!((c.recording.archive_wav, c.recording.archive_m4a), (true, false));
        let c = Config::from_json(r#"{ "recording": { "audioArchive": false, "compressWav": true } }"#).unwrap();
        assert_eq!((c.recording.archive_wav, c.recording.archive_m4a), (false, false));
    }

    #[test]
    fn older_systems_become_systems_with_sites() {
        let c = Config::from_json(r#"{ "systems": [{ "shortName": "a", "controlChannelsHz": [851012500], "modulation": "qpsk", "talkgroupsCsv": "x" }] }"#).unwrap();
        assert!(c.recording.drop_duplicate_calls);
        assert_eq!(c.systems.len(), 1);
        let site = &c.systems[0].sites[0];
        assert_eq!((site.name.as_str(), site.control_channels_hz.as_slice(), site.modulation), ("", &[851_012_500.0][..], crate::config::Modulation::Qpsk));
        assert_eq!(c.notes.len(), 2, "{:?}", c.notes);
        assert!(c.notes[1].contains("moved a's out of the config"), "its talkgroup file moves out, and the note says so: {:?}", c.notes);
        assert!(!serde_json::to_string(&c).unwrap().contains("talkgroupsCsv"));
        let saved = serde_json::to_value(&c).unwrap();
        assert!(saved["systems"][0].get("controlChannelsHz").is_none() && saved["systems"][0]["sites"][0]["controlChannelsHz"][0] == 851012500.0);
        assert!(Config::from_value(saved).unwrap().notes.is_empty(), "read again: nothing to change");

        let c = Config::from_json(
            r#"{ "recording": { "dropDuplicateCalls": false }, "systems": [
                { "shortName": "cm1", "type": "dmr", "controlChannelsHz": [452175000], "siteGroup": " capmax ", "talkgroupsCsv": "tg" },
                { "shortName": "p1", "controlChannelsHz": [851012500], "expect": { "wacn": 781824, "sysId": 418, "site": 1 } },
                { "shortName": "cm2", "type": "dmr", "controlChannelsHz": [452375000], "siteGroup": "capmax", "talkgroupsCsv": "other", "enabled": false },
                { "shortName": "p2", "controlChannelsHz": [851512500], "expect": { "wacn": 781824, "sysId": 418, "site": 2 } },
                { "shortName": "p3", "controlChannelsHz": [852012500], "expect": { "wacn": 781824, "sysId": 419 } } ] }"#,
        )
        .unwrap();
        let names = |s: &System| s.sites.iter().map(|x| s.site_name(x).to_string()).collect::<Vec<_>>();
        assert_eq!(c.systems.iter().map(|s| (s.short_name.as_str(), names(s))).collect::<Vec<_>>(), [
            ("cm1", vec!["cm1".to_string(), "cm2".into()]),
            ("p1", vec!["p1".into(), "p2".into()]),
            ("p3", vec!["p3".into()]),
        ]);
        assert!(c.systems[0].sites[0].enabled && !c.systems[0].sites[1].enabled, "each site keeps its own switch");
        assert!(c.notes.iter().any(|n| n.starts_with("p1 and p2 are one system now")), "{:?}", c.notes);
        assert!(c.notes.iter().any(|n| n.contains("cm2's talkgroup file weren't kept: cm1")), "{:?}", c.notes);
        let e = c.engine_config(0.0, &Default::default());
        assert!(!e.drop_duplicates);
        let sites: Vec<_> = trunk_core::trunk::sites(&e.systems).map(|(n, s)| (n, e.systems[n as usize].short_name.as_str(), s.name.as_str())).collect();
        assert_eq!(sites, [(0, "cm1", "cm1"), (1, "p1", "p1"), (1, "p1", "p2"), (2, "p3", "p3")]);
        assert_eq!((c.site_of(2).map(|(s, x)| s.site_name(x)), c.short_name_of(1)), (Some("p2"), Some("p1")));
    }
}
