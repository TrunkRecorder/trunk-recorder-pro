//! Plugins' copies, set up at the top (config version 1, #434). Before, a plugin's entry held one
//! set of settings and switches for every copy of it, and a copy was the Nth of a list in each
//! system's settings for the plugin: a second server could only be set system by system, as an
//! override, and every copy was on for the same systems. Now each copy is an entry of its own in
//! the plugin's `copies`, with a number for good (`id`), its own settings and its own systems, and
//! a system's settings name the copy by that number.
//!
//! Each copy keeps the number its place gave it (so its data folder, `id#2`, and the delay rules
//! that name it stay right). What every system on a copy overrode alike becomes the copy's own.
//! And what a plugin now takes only as a copy's (its server; Rdio Scanner's API key, the server's)
//! but systems set apart becomes copies of their own, one for each server and key.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Map, Value};

use crate::config::CONFIG_VERSION;

/// The key in a system's settings for a plugin that holds the plugin settings it changes.
const OVERRIDE: &str = "override";
/// The key in a system's settings for a plugin that holds each site's own, by site id.
const PER_SITE: &str = "perSite";

/// Where a system set a setting a plugin now takes only as a copy's.
#[derive(Clone, Copy)]
enum Was {
    /// An override of the plugin's own settings (`override.<key>`).
    Override,
    /// The system's own settings, and its sites' (`<key>`, `perSite.<site>.<key>`), under any of
    /// these names (the first is the copy's).
    Own(&'static [&'static str]),
}

/// For each plugin, the settings it takes only as a copy's now ("each server is a copy of its own"), and
/// where systems set them before. Plugin ids are the official plugins'.
const COPY_ONLY: &[(&str, &[(&str, Was)])] = &[
    ("rdioscanner", &[("server", Was::Override), ("apiKey", Was::Own(&["apiKey", "rdioscannerApiKey"]))]),
    ("openmhz", &[("server", Was::Override)]),
    ("broadcastify", &[("server", Was::Override)]),
    ("transcribe", &[("provider", Was::Override), ("server", Was::Override), ("apiKey", Was::Override)]),
];

/// A system calls come from, as the config has it: where it is, its id, short name and sites' ids.
struct Sys {
    list: &'static str,
    at: usize,
    id: u64,
    short_name: String,
    sites: Vec<u64>,
}

/// A copy being made: its settings and switches, as the config will have them.
struct Copy {
    id: u64,
    name: String,
    enabled: bool,
    settings: Value,
    share_decrypted: bool,
    systems_off: BTreeSet<u64>,
    sites_off: BTreeSet<u64>,
}

impl Copy {
    fn to_value(&self) -> Value {
        let mut o = Map::new();
        o.insert("id".into(), self.id.into());
        if !self.name.is_empty() {
            o.insert("name".into(), self.name.clone().into());
        }
        o.insert("enabled".into(), self.enabled.into());
        if !self.settings.is_null() {
            o.insert("settings".into(), self.settings.clone());
        }
        if self.share_decrypted {
            o.insert("shareDecrypted".into(), true.into());
        }
        if self.systems_off.iter().any(|&id| id != 0) {
            o.insert("systemsOff".into(), self.systems_off.iter().copied().filter(|&id| id != 0).collect::<Vec<_>>().into());
        }
        if !self.sites_off.is_empty() {
            o.insert("sitesOff".into(), self.sites_off.iter().copied().collect::<Vec<_>>().into());
        }
        Value::Object(o)
    }

    /// Settings `key`, as text ("": none).
    fn setting(&self, key: &str) -> String {
        text(self.settings.get(key))
    }

    fn set(&mut self, key: &str, value: Value) {
        if !self.settings.is_object() {
            self.settings = json!({});
        }
        self.settings[key] = value;
    }
}

/// A setting's value as text, to compare and name by ("": none).
fn text(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(v) => v.to_string(),
    }
}

/// Whether a system's settings for a plugin are already by copy number (`{ "1": {…} }`).
fn by_copy(v: &Value) -> bool {
    v.as_object().is_some_and(|o| !o.is_empty() && o.iter().all(|(k, x)| k.parse::<u32>().is_ok_and(|n| n > 0) && (x.is_object() || x.is_null())))
}

/// The systems calls can come from, in the order they're numbered (trunked, then conventional).
/// One without an id yet (a config from before ids) is 0 here: a copy can't be turned off for it,
/// so it stays on ([`Copy::to_value`]).
fn systems(v: &Value) -> Vec<Sys> {
    let mut out = Vec::new();
    for list in ["systems", "conventional"] {
        for (at, s) in v.get(list).and_then(Value::as_array).into_iter().flatten().enumerate() {
            let id = s.get("id").and_then(Value::as_u64).unwrap_or(0);
            let sites = s.get("sites").and_then(Value::as_array).into_iter().flatten().filter_map(|x| x.get("id").and_then(Value::as_u64)).collect();
            let short_name = s.get("shortName").and_then(Value::as_str).unwrap_or("").to_string();
            out.push(Sys { list, at, id, short_name, sites });
        }
    }
    out
}

fn sys_plugins<'a>(v: &'a mut Value, s: &Sys) -> Option<&'a mut Map<String, Value>> {
    v.get_mut(s.list)?.get_mut(s.at)?.get_mut("plugins")?.as_object_mut()
}

fn ids(v: Option<&Value>) -> BTreeSet<u64> {
    v.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64).collect()
}

/// A config of a shape before copies (version 0), its plugins' copies set up at the top, in `v`.
/// Returns what changed, to tell.
pub fn plugin_copies(v: &mut Value) -> Vec<String> {
    if v.get("configVersion").and_then(Value::as_u64).unwrap_or(0) >= 1 {
        return vec![];
    }
    let systems = systems(v);
    // The plugins any system has settings for, and those the config has an entry for.
    let mut ids_seen: BTreeSet<String> = v.get("plugins").and_then(Value::as_object).map(|o| o.keys().cloned().collect()).unwrap_or_default();
    for s in &systems {
        if let Some(p) = sys_plugins(v, s) {
            ids_seen.extend(p.keys().cloned());
        }
    }
    let mut notes = Vec::new();
    for id in ids_seen {
        let entry = v.get("plugins").and_then(|p| p.get(&id)).cloned().unwrap_or_else(|| json!({}));
        if entry.get("copies").is_some() {
            continue;
        }
        // Each system's slots, by copy number: its object, or its list's.
        let mut slots: Vec<BTreeMap<u64, Value>> = Vec::new();
        for s in &systems {
            let old = sys_plugins(v, s).and_then(|p| p.get(&id)).cloned().unwrap_or(Value::Null);
            let mine = match old {
                Value::Null => BTreeMap::new(),
                Value::Array(a) => a.into_iter().enumerate().filter(|(_, x)| x.is_object()).map(|(i, x)| (i as u64 + 1, x)).collect(),
                o if by_copy(&o) => o.as_object().unwrap().iter().filter(|(_, x)| x.is_object()).map(|(k, x)| (k.parse().unwrap(), x.clone())).collect(),
                o => BTreeMap::from([(1, o)]),
            };
            slots.push(mine);
        }
        let n = slots.iter().flat_map(|m| m.keys()).copied().max().unwrap_or(1).max(1);
        let enabled = entry.get("enabled").and_then(Value::as_bool).unwrap_or(false);
        let settings = entry.get("settings").cloned().unwrap_or(Value::Null);
        let share_decrypted = entry.get("shareDecrypted").and_then(Value::as_bool).unwrap_or(false);
        let systems_off = ids(entry.get("systemsOff"));
        let sites_off = ids(entry.get("sitesOff"));
        let mut copies: Vec<Copy> = (1..=n)
            .map(|k| Copy {
                id: k,
                name: String::new(),
                enabled,
                settings: settings.clone(),
                share_decrypted,
                // A copy after the first was for the systems that had it.
                systems_off: if k == 1 { systems_off.clone() } else { systems_off.iter().copied().chain(systems.iter().zip(&slots).filter(|(_, m)| !m.contains_key(&k)).map(|(s, _)| s.id)).collect() },
                sites_off: sites_off.clone(),
            })
            .collect();
        if n > 1 {
            notes.push(format!("Plugin {id}: its {n} copies are set up at the top now, each with its own settings and systems (Setup → Plugins)."));
        }
        let on = |c: &Copy, s: &Sys| !c.systems_off.contains(&s.id);

        // What every system on a copy overrode alike is the copy's own.
        for c in copies.iter_mut() {
            let theirs: Vec<usize> = (0..systems.len()).filter(|&i| on(c, &systems[i])).collect();
            let overrides: Vec<Option<Map<String, Value>>> = theirs.iter().map(|&i| slots[i].get(&c.id).and_then(|x| x.get(OVERRIDE)).and_then(Value::as_object).cloned()).collect();
            let keys: BTreeSet<String> = overrides.iter().flatten().flat_map(|o| o.keys().cloned()).collect();
            for key in keys {
                let first = overrides.first().and_then(Option::as_ref).and_then(|o| o.get(&key));
                if first.is_some() && overrides.iter().all(|o| o.as_ref().and_then(|o| o.get(&key)) == first) {
                    let value = first.unwrap().clone();
                    c.set(&key, value);
                    for &i in &theirs {
                        if let Some(o) = slots[i].get_mut(&c.id).and_then(|x| x.get_mut(OVERRIDE)).and_then(Value::as_object_mut) {
                            o.remove(&key);
                        }
                    }
                    notes.push(format!("Plugin {id}: every system set {key} alike, so it's set once (copy {}).", c.id));
                }
            }
        }

        // Settings the plugin takes only as a copy's: a copy for each server (and key).
        if let Some((_, keys)) = COPY_ONLY.iter().find(|(p, _)| *p == id) {
            split(&id, keys, &systems, &mut slots, &mut copies, &mut notes);
        }

        // MQTT's own system switch is the copy's (by id, not short name).
        if id == "mqtt" {
            for c in copies.iter_mut() {
                let Some(names) = c.settings.as_object_mut().and_then(|o| o.remove("disableSystems")) else { continue };
                let names: Vec<String> = names.as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
                let mut unknown = vec![];
                for name in names.iter().filter(|n| !n.trim().is_empty()) {
                    match systems.iter().find(|s| s.short_name == *name) {
                        Some(s) => _ = c.systems_off.insert(s.id),
                        None => unknown.push(name.clone()),
                    }
                }
                if !names.is_empty() {
                    notes.push(format!("Plugin mqtt: \"Disable system reports\" is the copy's systems now{}.", if unknown.is_empty() { String::new() } else { format!(" ({} named no system, so left out)", unknown.join(", ")) }));
                }
            }
        }

        // Several copies: each named, after its server when it has one.
        if copies.len() > 1 {
            let mut taken = BTreeSet::new();
            for c in copies.iter_mut() {
                let server = ["server", "url", "broker"].iter().map(|k| c.setting(k)).find(|s| !s.is_empty()).map(|s| host_of(&s));
                let base = server.filter(|h| !h.is_empty()).unwrap_or_else(|| "Copy".into());
                let name = if base != "Copy" && taken.insert(base.to_lowercase()) { base } else { format!("{base} {}", c.id) };
                taken.insert(name.to_lowercase());
                c.name = name;
            }
        }

        // Written back: the entry, and each system's settings by copy number.
        let next = copies.iter().map(|c| c.id).max().unwrap_or(1) + 1;
        let mut out = Map::new();
        if let Some(path) = entry.get("path").filter(|p| p.as_str().is_some_and(|p| !p.is_empty())) {
            out.insert("path".into(), path.clone());
        }
        out.insert("nextCopyId".into(), next.into());
        out.insert("copies".into(), copies.iter().map(Copy::to_value).collect::<Vec<_>>().into());
        if !v.get("plugins").is_some_and(Value::is_object) {
            v["plugins"] = json!({});
        }
        v["plugins"][&id] = Value::Object(out);
        for (s, mine) in systems.iter().zip(slots) {
            let Some(p) = sys_plugins(v, s) else {
                if !mine.is_empty() {
                    v[s.list][s.at]["plugins"] = json!({});
                    sys_plugins(v, s).unwrap().insert(id.clone(), by_number(mine));
                }
                continue;
            };
            if mine.is_empty() {
                p.remove(&id);
            } else {
                p.insert(id.clone(), by_number(mine));
            }
        }
    }
    if v.get("plugins").and_then(Value::as_object).is_some_and(|p| !p.is_empty()) && notes.is_empty() {
        notes.push("Plugins: each one's settings are its first copy's now (Setup → Plugins).".into());
    }
    v["configVersion"] = CONFIG_VERSION.into();
    notes
}

/// A system's settings for a plugin by copy number, each tidied (an empty `override` or
/// `perSite` left out).
fn by_number(mine: BTreeMap<u64, Value>) -> Value {
    let mut o = Map::new();
    for (k, mut x) in mine {
        if let Some(m) = x.as_object_mut() {
            for key in [OVERRIDE, PER_SITE] {
                if m.get(key).and_then(Value::as_object).is_some_and(|o| o.values().all(|v| v.as_object().is_some_and(|o| o.is_empty()) || v.is_null()) || o.is_empty()) {
                    m.remove(key);
                }
            }
        }
        o.insert(k.to_string(), x);
    }
    Value::Object(o)
}

/// A web address's host (`rdio.example.com:3000`), to name a copy by.
fn host_of(server: &str) -> String {
    server.split_once("://").map_or(server, |(_, r)| r).split('/').next().unwrap_or("").to_string()
}

/// The copies of a plugin whose `keys` it takes only as a copy's: each copy's systems (and sites)
/// that set them apart become a copy of their own, one for each set of values. The copy keeps the
/// values most of its systems had; a system with no value for a key it set itself (no API key) is
/// turned off for the copy, as it uploaded nothing before.
fn split(id: &str, keys: &[(&str, Was)], systems: &[Sys], slots: &mut [BTreeMap<u64, Value>], copies: &mut Vec<Copy>, notes: &mut Vec<String>) {
    let originals: Vec<u64> = copies.iter().map(|c| c.id).collect();
    for k in originals {
        let ci = copies.iter().position(|c| c.id == k).unwrap();
        // A system's values (an override's, else the copy's; its own), for those on the copy with settings for it.
        let values_of = |c: &Copy, slot: &Value| -> Vec<String> {
            keys.iter()
                .map(|(key, was)| match was {
                    Was::Override => Some(text(slot.get(OVERRIDE).and_then(|o| o.get(*key)))).filter(|s| !s.is_empty()).unwrap_or_else(|| c.setting(key)),
                    Was::Own(names) => names.iter().map(|n| text(slot.get(*n))).find(|s| !s.is_empty()).unwrap_or_default(),
                })
                .collect()
        };
        let mut groups: Vec<(Vec<String>, Vec<usize>)> = Vec::new();
        let mut silent = Vec::new();
        for (i, s) in systems.iter().enumerate() {
            let c = &copies[ci];
            if c.systems_off.contains(&s.id) {
                continue;
            }
            let Some(slot) = slots[i].get(&k) else { continue };
            let vals = values_of(c, slot);
            // Its own key left empty: it uploaded nothing (and still doesn't).
            if keys.iter().zip(&vals).any(|((_, was), v)| matches!(was, Was::Own(_)) && v.is_empty()) && !has_site_values(keys, slot) {
                silent.push(i);
                continue;
            }
            match groups.iter_mut().find(|(g, _)| *g == vals) {
                Some((_, members)) => members.push(i),
                None => groups.push((vals, vec![i])),
            }
        }
        for &i in &silent {
            copies[ci].systems_off.insert(systems[i].id);
        }
        // The copy keeps what most of its systems had (the first of those as many).
        let keep = (0..groups.len()).max_by_key(|&g| (groups[g].1.len(), std::cmp::Reverse(g)));
        let mut copy_of: Vec<(Vec<String>, u64)> = Vec::new();
        if let Some(g) = keep {
            let vals = groups[g].0.clone();
            for ((key, _), val) in keys.iter().zip(&vals) {
                if !val.is_empty() {
                    copies[ci].set(key, val.clone().into());
                }
            }
            copy_of.push((vals, k));
        }
        for (g, (vals, members)) in groups.iter().enumerate() {
            if Some(g) == keep {
                continue;
            }
            let base = &copies[ci];
            let mut new = Copy { id: next_id(copies), name: String::new(), enabled: base.enabled, settings: base.settings.clone(), share_decrypted: base.share_decrypted, systems_off: BTreeSet::new(), sites_off: base.sites_off.clone() };
            for ((key, _), val) in keys.iter().zip(vals) {
                new.set(key, if val.is_empty() { Value::Null } else { val.clone().into() });
            }
            new.systems_off = systems.iter().enumerate().filter(|(i, _)| !members.contains(i)).map(|(_, s)| s.id).collect();
            for &i in members {
                copies[ci].systems_off.insert(systems[i].id);
                let slot = slots[i].remove(&k).unwrap();
                slots[i].insert(new.id, slot);
            }
            let names: Vec<&str> = members.iter().map(|&i| systems[i].short_name.as_str()).collect();
            notes.push(format!("Plugin {id}: {} set {} of {} own, so {} on a copy of {} (copy {}).", names.join(", "), keys.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(" and "), if names.len() == 1 { "its" } else { "their" }, if names.len() == 1 { "it's" } else { "they're" }, if names.len() == 1 { "its own" } else { "their own" }, new.id));
            copy_of.push((vals.clone(), new.id));
            copies.push(new);
        }
        // Each system's values are its copy's now: they leave its settings.
        for (vals, c) in copy_of.clone() {
            for (i, _) in systems.iter().enumerate() {
                let Some(slot) = slots[i].get_mut(&c) else { continue };
                if !groups.iter().any(|(g, m)| *g == vals && m.contains(&i)) {
                    continue;
                }
                strip(keys, slot);
                // A site of its own with another key: a copy for that key, on for that site alone.
                split_sites(id, keys, systems, i, c, slots, copies, &mut copy_of, notes);
            }
        }
    }
}

/// Whether a system's settings set a per-site value for one of `keys` (a site that's a system of its own).
fn has_site_values(keys: &[(&str, Was)], slot: &Value) -> bool {
    let per_site = slot.get(PER_SITE).and_then(Value::as_object);
    keys.iter().any(|(_, was)| matches!(was, Was::Own(names) if per_site.into_iter().flat_map(|m| m.values()).any(|site| names.iter().any(|n| !text(site.get(*n)).is_empty()))))
}

/// `keys` taken out of a system's settings (its override's and its own, not its sites').
fn strip(keys: &[(&str, Was)], slot: &mut Value) {
    for (key, was) in keys {
        match was {
            Was::Override => {
                if let Some(o) = slot.get_mut(OVERRIDE).and_then(Value::as_object_mut) {
                    o.remove(*key);
                }
            }
            Was::Own(names) => {
                if let Some(o) = slot.as_object_mut() {
                    for n in *names {
                        o.remove(*n);
                    }
                }
            }
        }
    }
}

/// A system's sites (on copy `c`) that set a value of `keys` of their own: one that's the copy's is
/// left out; another goes to a copy with it (one already made for it, or a new one), on for that site.
#[allow(clippy::too_many_arguments)]
fn split_sites(id: &str, keys: &[(&str, Was)], systems: &[Sys], i: usize, c: u64, slots: &mut [BTreeMap<u64, Value>], copies: &mut Vec<Copy>, copy_of: &mut Vec<(Vec<String>, u64)>, notes: &mut Vec<String>) {
    let s = &systems[i];
    let ci = copies.iter().position(|x| x.id == c).unwrap();
    let Some(sites) = slots[i].get(&c).and_then(|x| x.get(PER_SITE)).and_then(Value::as_object).cloned() else { return };
    for (site, own) in sites {
        let Ok(site_id) = site.parse::<u64>() else { continue };
        // The site's values: its own, else the copy's.
        let vals: Vec<String> = keys
            .iter()
            .map(|(key, was)| match was {
                Was::Own(names) => names.iter().map(|n| text(own.get(*n))).find(|v| !v.is_empty()).unwrap_or_else(|| copies[ci].setting(key)),
                Was::Override => copies[ci].setting(key),
            })
            .collect();
        let mine: Vec<String> = keys.iter().map(|(key, _)| copies[ci].setting(key)).collect();
        let mut rest = own.clone();
        if let Some(o) = rest.as_object_mut() {
            for (_, was) in keys {
                if let Was::Own(names) = was {
                    names.iter().for_each(|n| _ = o.remove(*n));
                }
            }
        }
        let slot = slots[i].get_mut(&c).unwrap();
        if vals == mine {
            slot[PER_SITE][&site] = rest;
            continue;
        }
        // Off for the copy it was on; on, alone of its system's sites, for its own key's.
        slot[PER_SITE].as_object_mut().unwrap().remove(&site);
        copies[ci].sites_off.insert(site_id);
        let to = match copy_of.iter().find(|(v, _)| *v == vals) {
            Some((_, to)) => *to,
            None => {
                let base = &copies[ci];
                let mut new = Copy { id: next_id(copies), name: String::new(), enabled: base.enabled, settings: base.settings.clone(), share_decrypted: base.share_decrypted, systems_off: BTreeSet::new(), sites_off: base.sites_off.clone() };
                for ((key, _), val) in keys.iter().zip(&vals) {
                    new.set(key, val.clone().into());
                }
                new.systems_off = systems.iter().filter(|x| x.id != s.id).map(|x| x.id).collect();
                let id_new = new.id;
                copies.push(new);
                copy_of.push((vals.clone(), id_new));
                id_new
            }
        };
        let ti = copies.iter().position(|x| x.id == to).unwrap();
        notes.push(format!("Plugin {id}: a site of {} set {} of its own, so it's on a copy of its own (copy {to}).", s.short_name, keys.iter().filter(|(_, w)| matches!(w, Was::Own(_))).map(|(k, _)| *k).collect::<Vec<_>>().join(" and ")));
        let target = slots[i].entry(to).or_insert_with(|| json!({}));
        if !target.get(PER_SITE).is_some_and(Value::is_object) {
            target[PER_SITE] = json!({});
        }
        target[PER_SITE][&site] = rest;
        // On for this system, and of its sites only those moved to it.
        copies[ti].systems_off.remove(&s.id);
        let moved: BTreeSet<u64> = slots[i][&to][PER_SITE].as_object().unwrap().keys().filter_map(|k| k.parse().ok()).collect();
        for other in s.sites.iter().filter(|x| !moved.contains(x)) {
            copies[ti].sites_off.insert(*other);
        }
        for m in &moved {
            copies[ti].sites_off.remove(m);
        }
    }
}

fn next_id(copies: &[Copy]) -> u64 {
    copies.iter().map(|c| c.id).max().unwrap_or(0) + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(mut v: Value) -> (Value, Vec<String>) {
        let notes = plugin_copies(&mut v);
        (v, notes)
    }

    /// One copy, as most were: the plugin's entry is its first copy, each system's settings that copy's.
    #[test]
    fn a_plugin_is_its_first_copy() {
        let (v, notes) = run(json!({
            "plugins": { "openmhz": { "enabled": true, "settings": { "server": "https://api.openmhz.com" }, "systemsOff": [3], "path": "/b/openmhz" },
                         "mqtt": { "enabled": false, "settings": { "broker": "tcp://h:1883" } } },
            "systems": [{ "id": 1, "shortName": "a", "plugins": { "openmhz": { "apiKey": "k", "systemName": "a" } } },
                        { "id": 3, "shortName": "b" }],
        }));
        assert_eq!(v["configVersion"], 1);
        assert_eq!(v["plugins"]["openmhz"], json!({ "path": "/b/openmhz", "nextCopyId": 2, "copies": [{ "id": 1, "enabled": true, "settings": { "server": "https://api.openmhz.com" }, "systemsOff": [3] }] }));
        assert_eq!(v["plugins"]["mqtt"]["copies"], json!([{ "id": 1, "enabled": false, "settings": { "broker": "tcp://h:1883" } }]));
        assert_eq!(v["systems"][0]["plugins"]["openmhz"], json!({ "1": { "apiKey": "k", "systemName": "a" } }));
        assert_eq!(notes.len(), 1, "{notes:?}");
        let c = crate::config::Config::from_value(v).unwrap();
        assert_eq!(c.plugins["openmhz"].copies[0].systems_off, [crate::config::SystemId(3)]);
        assert_eq!(c.systems[0].plugins["openmhz"][&crate::config::CopyId(1)]["apiKey"], "k");
    }

    /// Copies as lists: copy N keeps its number, on for the systems that had it; a null slot is none.
    #[test]
    fn lists_become_numbered_copies() {
        let (v, notes) = run(json!({
            "plugins": { "openmhz": { "enabled": true, "settings": { "server": "https://s" } } },
            "systems": [{ "id": 1, "shortName": "a", "plugins": { "openmhz": [{ "apiKey": "a1" }, null, { "apiKey": "a3" }] } },
                        { "id": 2, "shortName": "b", "plugins": { "openmhz": [{ "apiKey": "b1" }, { "apiKey": "b2" }] } },
                        { "id": 4, "shortName": "c" }],
            "conventional": [{ "id": 5, "shortName": "v", "plugins": { "openmhz": { "apiKey": "v1" } } }],
        }));
        let copies = v["plugins"]["openmhz"]["copies"].as_array().unwrap();
        assert_eq!(copies.iter().map(|c| c["id"].as_u64().unwrap()).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(v["plugins"]["openmhz"]["nextCopyId"], 4);
        assert_eq!(copies[0].get("systemsOff"), None, "the first copy stays on for every system");
        assert_eq!(copies[1]["systemsOff"], json!([1, 4, 5]));
        assert_eq!(copies[2]["systemsOff"], json!([2, 4, 5]));
        assert_eq!(v["systems"][0]["plugins"]["openmhz"], json!({ "1": { "apiKey": "a1" }, "3": { "apiKey": "a3" } }));
        assert_eq!(v["conventional"][0]["plugins"]["openmhz"], json!({ "1": { "apiKey": "v1" } }));
        assert_eq!(copies.iter().map(|c| c["name"].as_str().unwrap()).collect::<Vec<_>>(), ["s", "s 2", "s 3"], "named after their server");
        assert!(notes.iter().any(|n| n.contains("3 copies")), "{notes:?}");
    }

    /// An override every system on a copy has alike is the copy's own; one some differ on splits it.
    #[test]
    fn a_server_set_by_every_system_is_the_copys_and_another_is_a_copy() {
        let (v, notes) = run(json!({
            "plugins": { "openmhz": { "enabled": true, "settings": { "server": "https://api.openmhz.com", "minUploadS": 2 } } },
            "systems": [{ "id": 1, "shortName": "a", "plugins": { "openmhz": [{ "apiKey": "a" }, { "apiKey": "a2", "override": { "server": "https://mine.example:8443/x", "minUploadS": 5 } }] } },
                        { "id": 2, "shortName": "b", "plugins": { "openmhz": [{ "apiKey": "b" }, { "apiKey": "b2", "override": { "server": "https://mine.example:8443/x" } }] } },
                        { "id": 3, "shortName": "c", "plugins": { "openmhz": { "apiKey": "c", "override": { "server": "https://other" } } } }],
        }));
        let copies = v["plugins"]["openmhz"]["copies"].as_array().unwrap();
        assert_eq!(copies.len(), 3, "{copies:?}");
        assert_eq!(copies[0]["settings"]["server"], "https://api.openmhz.com", "a and b, the most");
        assert_eq!(copies[0]["systemsOff"], json!([3]));
        assert_eq!(copies[1]["settings"], json!({ "server": "https://mine.example:8443/x", "minUploadS": 2 }), "every system's alike: the copy's");
        assert_eq!(copies[1]["name"], "mine.example:8443");
        assert_eq!(copies[2]["settings"]["server"], "https://other");
        assert_eq!(copies[2]["systemsOff"], json!([1, 2]));
        assert_eq!(v["systems"][0]["plugins"]["openmhz"]["2"], json!({ "apiKey": "a2", "override": { "minUploadS": 5 } }), "what differs stays the system's");
        assert_eq!(v["systems"][1]["plugins"]["openmhz"]["2"], json!({ "apiKey": "b2" }));
        assert_eq!(v["systems"][2]["plugins"]["openmhz"], json!({ "3": { "apiKey": "c" } }), "moved to its copy, the server gone");
        assert!(notes.iter().any(|n| n.contains("c set server")), "{notes:?}");
    }

    /// Rdio Scanner's API key is the server's: the key most systems had is the copy's, another's a
    /// copy of its own, and a system that had none stays uploading nothing.
    #[test]
    fn rdio_scanners_key_is_the_copys() {
        let (v, notes) = run(json!({
            "plugins": { "rdioscanner": { "enabled": true, "settings": { "server": "http://rdio.lan:3000" } } },
            "systems": [{ "id": 1, "shortName": "a", "plugins": { "rdioscanner": { "apiKey": "K", "systemId": 1 } } },
                        { "id": 2, "shortName": "b", "plugins": { "rdioscanner": { "rdioscannerApiKey": "K", "systemId": 2 } } },
                        { "id": 3, "shortName": "c", "plugins": { "rdioscanner": { "apiKey": "J", "systemId": 3 } } },
                        { "id": 4, "shortName": "d", "plugins": { "rdioscanner": { "apiKey": "", "systemId": 4 } } },
                        { "id": 5, "shortName": "e" }],
        }));
        let copies = v["plugins"]["rdioscanner"]["copies"].as_array().unwrap();
        assert_eq!(copies.len(), 2);
        assert_eq!(copies[0]["settings"], json!({ "server": "http://rdio.lan:3000", "apiKey": "K" }));
        assert_eq!(copies[0]["systemsOff"], json!([3, 4]), "c is copy 2's; d had no key");
        assert_eq!(copies[1]["settings"], json!({ "server": "http://rdio.lan:3000", "apiKey": "J" }));
        assert_eq!(copies[1]["systemsOff"], json!([1, 2, 4, 5]));
        assert_eq!((copies[0]["name"].as_str(), copies[1]["name"].as_str()), (Some("rdio.lan:3000"), Some("rdio.lan:3000 2")));
        assert_eq!(v["systems"][0]["plugins"]["rdioscanner"], json!({ "1": { "systemId": 1 } }));
        assert_eq!(v["systems"][1]["plugins"]["rdioscanner"], json!({ "1": { "systemId": 2 } }), "the old name too");
        assert_eq!(v["systems"][2]["plugins"]["rdioscanner"], json!({ "2": { "systemId": 3 } }));
        assert!(notes.iter().any(|n| n.contains("c set server and apiKey")), "{notes:?}");
    }

    /// A site that was an Rdio Scanner system of its own with a key of its own: a copy for that key, on for that site alone.
    #[test]
    fn a_site_with_its_own_rdio_key_is_on_a_copy_of_its_own() {
        let (v, _) = run(json!({
            "plugins": { "rdioscanner": { "enabled": true, "settings": { "server": "http://r" } } },
            "systems": [{ "id": 1, "shortName": "a", "sites": [{ "id": 7 }, { "id": 8 }, { "id": 9 }],
                          "plugins": { "rdioscanner": { "apiKey": "K", "systemId": 1, "perSite": { "8": { "apiKey": "S", "systemId": 80 }, "9": { "apiKey": "K", "systemId": 90 } } } } }],
        }));
        let copies = v["plugins"]["rdioscanner"]["copies"].as_array().unwrap();
        assert_eq!(copies.len(), 2, "{copies:?}");
        assert_eq!(copies[0]["settings"]["apiKey"], "K");
        assert_eq!(copies[0]["sitesOff"], json!([8]));
        assert_eq!(copies[1]["settings"]["apiKey"], "S");
        assert_eq!(copies[1].get("systemsOff"), None);
        assert_eq!(copies[1]["sitesOff"], json!([7, 9]));
        assert_eq!(v["systems"][0]["plugins"]["rdioscanner"], json!({ "1": { "systemId": 1, "perSite": { "9": { "systemId": 90 } } }, "2": { "perSite": { "8": { "systemId": 80 } } } }));
    }

    /// MQTT's own list of systems to leave out (by short name) is its copy's switches (by id).
    #[test]
    fn mqtts_disabled_systems_are_its_copys_switches() {
        let (v, notes) = run(json!({
            "plugins": { "mqtt": { "enabled": true, "settings": { "broker": "tcp://h", "disableSystems": ["b", "gone"] } } },
            "systems": [{ "id": 1, "shortName": "a" }, { "id": 2, "shortName": "b" }],
        }));
        assert_eq!(v["plugins"]["mqtt"]["copies"][0], json!({ "id": 1, "enabled": true, "settings": { "broker": "tcp://h" }, "systemsOff": [2] }));
        assert!(notes.iter().any(|n| n.contains("gone named no system")), "{notes:?}");
    }

    /// A config of this shape already (`configVersion` 1) is left as it is, and so is a plugin
    /// written with `copies` in a config without a version.
    #[test]
    fn a_config_with_copies_is_left_alone() {
        let now = json!({ "configVersion": 1, "plugins": { "x": { "enabled": true } }, "systems": [{ "id": 1, "plugins": { "x": { "k": 1 } } }] });
        assert_eq!(run(now.clone()), (now, vec![]));
        let (v, _) = run(json!({ "plugins": { "x": { "nextCopyId": 2, "copies": [{ "id": 1 }] } }, "systems": [{ "id": 1, "plugins": { "x": { "1": { "k": 1 } } } }] }));
        assert_eq!(v["plugins"]["x"], json!({ "nextCopyId": 2, "copies": [{ "id": 1 }] }));
        assert_eq!(v["systems"][0]["plugins"]["x"], json!({ "1": { "k": 1 } }));
    }

    /// A system without an id yet (a config from before ids) can't be named in a copy's
    /// switches: it stays on, as it was for the plugin.
    #[test]
    fn a_system_without_an_id_stays_on() {
        let (v, _) = run(json!({ "plugins": { "o": { "enabled": true } }, "systems": [{ "id": 4, "shortName": "a" }, { "shortName": "b", "plugins": { "o": [{ "k": 1 }, { "k": 2 }] } }] }));
        assert_eq!(v["systems"][1].get("id"), None, "numbered as the config is read, after");
        assert_eq!(v["plugins"]["o"]["copies"][1]["systemsOff"], json!([4]));
    }
}
