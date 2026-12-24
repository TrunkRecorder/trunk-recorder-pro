//! What a plugin is started with, and kept going with: [`Launch`], worked out from its settings
//! (a [`Spec`]), its manifest and the run's systems, the same way when it starts and when its
//! settings are renewed ([`super::PluginHost::renew`]). It's also the one answer, for each copy, to
//! "does it need setting up" (the required settings left empty, [`Launch::unset`]: its own, which
//! it isn't started over, and a system's, which that system goes without) and to "does it take a
//! change as it runs" ([`takes_live`]); the interface shows both ([`super::manage::CopyRuntime`]).

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;
use trunk_core::trunk::{SiteId, SystemId};
use trunk_recorder_plugin::{Level, Manifest, SiteInfo, SystemInfo};

use super::host::{Note, Notes, Scope, Spec};
use super::RunSystem;
use crate::config::{OVERRIDE, PER_SITE};

/// A setting a copy of a plugin requires and has left empty.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Unset {
    /// Its key in the plugin's settings, and its title in the form.
    pub key: String,
    pub title: String,
    /// It's one of the settings for each system (`system_config`): the copy runs, and does without
    /// the systems it's empty for. Else one of the copy's own, which it isn't started without.
    pub per_system: bool,
    /// The systems it's empty for (none: for no system, the copy's own settings decide).
    pub systems: Vec<SystemId>,
}

/// What a plugin is told of the run, and what it's to be given: its settings, the systems it's on
/// for with their settings, and which systems and sites it's on for.
pub struct Launch {
    /// Its settings for the whole recorder.
    pub config: Value,
    /// The systems it's on for, each with its settings for it (its own, and the plugin's as they
    /// are for that system) and each site's it's on for ([`Hello::systems`](trunk_recorder_plugin::Hello)).
    pub told: Vec<SystemInfo>,
    /// What of the run it's given.
    pub scope: Scope,
    /// Required settings left empty: with one of its own ([`Launch::stops`]) it isn't started.
    pub unset: Vec<Unset>,
    /// Settings it can't take, which its notes say (system name, key, "system" or "site").
    ignored: Vec<(String, String, &'static str)>,
    /// Which copy it is.
    pub copy: trunk_recorder_plugin::CopyInfo,
}

impl Launch {
    /// What plugin `s` (its manifest `m`) is started with in a run of `systems`. Nothing is said: [`Launch::ready`].
    pub fn of(s: &Spec, m: &Manifest, systems: &[RunSystem]) -> Launch {
        let mut settings = BTreeMap::new();
        let mut unset: Vec<Unset> = Vec::new();
        let mut note_unset = |(key, title): (String, String), per_system: bool, system: Option<SystemId>| match unset.iter_mut().find(|u| u.key == key && u.per_system == per_system) {
            Some(u) => u.systems.extend(system),
            None => unset.push(Unset { key, title, per_system, systems: system.into_iter().collect() }),
        };
        let scope = Scope::of(s);
        let mut ignored_all = Vec::new();
        let mut own_settings = BTreeMap::new();
        let mut site_settings: BTreeMap<SiteId, Value> = BTreeMap::new();
        for (id, entry) in s.systems.clone().into_iter().filter(|(id, _)| !scope.off(*id, SiteId(0))) {
            let name = systems.iter().find(|y| y.id == id).map_or_else(|| format!("system {id}"), |y| y.info.short_name.clone());
            let (mut own, merged, ignored) = resolve(m.config.as_ref(), &m.system_overrides, &s.config, entry);
            ignored_all.extend(ignored.into_iter().map(|k| (name.clone(), k, "system")));
            let (sites, ignored) = resolve_sites(m.system_config.as_ref(), &m.site_overrides, &mut own);
            ignored_all.extend(ignored.into_iter().map(|k| (name.clone(), k, "site")));
            site_settings.extend(sites);
            for f in unset_required(m.config.as_ref(), merged.as_ref().unwrap_or(&s.config)) {
                note_unset(f, false, Some(id));
            }
            if let Some(v) = merged {
                settings.insert(id, v);
            }
            own_settings.insert(id, own);
        }
        // (Used by no system: its own settings decide.)
        if own_settings.is_empty() {
            unset_required(m.config.as_ref(), &s.config).into_iter().for_each(|f| note_unset(f, false, None));
        }
        // Each system it's on for, with settings for it or none yet: what it needs of each, unless
        // the copy sets the same for all of them.
        let own_unset: Vec<String> = unset_required(m.system_config.as_ref(), &s.config).into_iter().map(|(k, _)| k).collect();
        for y in systems.iter().filter(|y| !scope.off(y.id, SiteId(0))) {
            let own = own_settings.get(&y.id).unwrap_or(&Value::Null);
            for f in unset_required(m.system_config.as_ref(), own).into_iter().filter(|(k, _)| own_unset.contains(k)) {
                note_unset(f, true, Some(y.id));
            }
        }
        let told = systems
            .iter()
            .filter(|y| !scope.off(y.id, SiteId(0)))
            .map(|y| SystemInfo {
                id: y.id.0,
                config: own_settings.get(&y.id).cloned().unwrap_or(Value::Null),
                settings: settings.get(&y.id).cloned().unwrap_or(Value::Null),
                // (Not those it's off for.)
                sites: y
                    .info
                    .sites
                    .iter()
                    .filter(|t| !scope.off(y.id, SiteId(t.id)))
                    .map(|t| SiteInfo { config: site_settings.get(&SiteId(t.id)).cloned().unwrap_or(Value::Null), ..t.clone() })
                    .collect(),
                ..y.info.clone()
            })
            .collect();
        let copy = trunk_recorder_plugin::CopyInfo { number: s.copy.0, name: s.name.clone(), label: s.label() };
        Launch { config: s.config.clone(), told, scope, unset, ignored: ignored_all, copy }
    }

    /// Ready to go: what it can't take is said in its notes (`plugin`: its label). Err: why it
    /// isn't to be started, when it leaves required settings empty.
    pub fn ready(self, plugin: &str, notes: &Notes) -> Result<Launch, String> {
        for (system, key, what) in &self.ignored {
            notes(Note::Log { plugin: plugin.to_string(), level: Level::Warning, text: format!("{system}: \"{key}\" can't be set for one {what} (the plugin doesn't offer it); ignored") });
        }
        let name = |id: &SystemId| self.told.iter().find(|t| t.id == id.0).map_or_else(|| format!("system {id}"), |t| t.short_name.clone());
        let what: Vec<String> = self.stops().map(|u| if u.systems.is_empty() { u.title.clone() } else { format!("{} (for {})", u.title, u.systems.iter().map(name).collect::<Vec<_>>().join(", ")) }).collect();
        match what.len() {
            0 => Ok(self),
            n => Err(format!("not started: {} {} set", what.join(", "), if n == 1 { "isn't" } else { "aren't" })),
        }
    }

    /// The settings left empty that it isn't started without: its own.
    pub fn stops(&self) -> impl Iterator<Item = &Unset> {
        self.unset.iter().filter(|u| !u.per_system)
    }
}

/// Whether a copy of plugin `m`, told of `systems`, takes new settings of its own as it runs,
/// rather than restart for them: the plugin does (`live_settings`), and no system has settings of
/// its own for it (they're told only as it starts). The one rule for what's sent live
/// ([`super::PluginHost::settle`]), a plugin's own `settings.save`, and what Setup says a change does.
pub fn takes_live(m: &Manifest, systems: &[SystemInfo]) -> bool {
    m.live_settings && systems.iter().all(|s| s.settings.is_null() && s.config.is_null())
}

/// Each site's settings for a plugin, from a system's own (`own`, which
/// loses [`PER_SITE`]): by site id, the system's with what the site sets
/// again of those the plugin lets it (`overridable`, [`Manifest::site_overrides`],
/// each a setting of its `schema`, `system_config`). A site that sets none
/// isn't there. And the keys sites set that they may not (left out).
fn resolve_sites(schema: Option<&Value>, overridable: &[String], own: &mut Value) -> (BTreeMap<SiteId, Value>, Vec<String>) {
    let per_site = match own.as_object_mut().and_then(|o| o.remove(PER_SITE)) {
        Some(Value::Object(o)) => o,
        _ => return (BTreeMap::new(), Vec::new()),
    };
    let props = schema.and_then(|s| s.get("properties")).and_then(Value::as_object);
    let mut sites = BTreeMap::new();
    let mut ignored = Vec::new();
    for (id, set) in per_site {
        let Ok(id) = id.parse::<u32>() else { continue };
        let mut merged = own.as_object().cloned().unwrap_or_default();
        let mut any = false;
        for (k, v) in set.as_object().into_iter().flatten().filter(|(_, v)| !v.is_null()) {
            if overridable.contains(k) && props.is_some_and(|p| p.contains_key(k)) {
                merged.insert(k.clone(), v.clone());
                any = true;
            } else if !ignored.contains(k) {
                ignored.push(k.clone());
            }
        }
        if any {
            sites.insert(SiteId(id), Value::Object(merged));
        }
    }
    (sites, ignored)
}

/// A system's settings for a plugin (`entry`): its own (without
/// [`OVERRIDE`]); the plugin's (`config`) with what it sets again of those
/// the plugin lets it (`overridable`, [`Manifest::system_overrides`], each a
/// setting in its `schema`; None: it sets none again); and the keys it sets
/// that it may not (left out).
fn resolve(schema: Option<&Value>, overridable: &[String], config: &Value, mut entry: Value) -> (Value, Option<Value>, Vec<String>) {
    let over = match entry.as_object_mut().and_then(|o| o.remove(OVERRIDE)) {
        Some(Value::Object(o)) if !o.is_empty() => o,
        _ => return (entry, None, Vec::new()),
    };
    let props = schema.and_then(|s| s.get("properties")).and_then(Value::as_object);
    let mut merged = config.as_object().cloned().unwrap_or_default();
    let mut any = false;
    let mut ignored = Vec::new();
    for (k, v) in over.into_iter().filter(|(_, v)| !v.is_null()) {
        if overridable.contains(&k) && props.is_some_and(|p| p.contains_key(&k)) {
            merged.insert(k, v);
            any = true;
        } else {
            ignored.push(k);
        }
    }
    (entry, any.then_some(Value::Object(merged)), ignored)
}

/// The fields `schema` (a plugin's settings) requires — its `required` list, or `"x-required":
/// true` — that `values` leaves empty, as (key, title).
pub fn unset_required(schema: Option<&Value>, values: &Value) -> Vec<(String, String)> {
    let Some(schema) = schema else { return Vec::new() };
    let props = schema.get("properties").and_then(Value::as_object);
    let mut keys: Vec<&str> = schema.get("required").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    for (k, f) in props.into_iter().flatten() {
        if f.get("x-required") == Some(&Value::Bool(true)) && !keys.contains(&k.as_str()) {
            keys.push(k);
        }
    }
    let empty = |v: Option<&Value>| match v {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.is_empty(),
        Some(Value::Array(a)) => a.is_empty(),
        _ => false,
    };
    keys.into_iter()
        .filter(|k| empty(values.get(*k)))
        .map(|k| (k.to_string(), props.and_then(|p| p.get(k)?.get("title")?.as_str()).unwrap_or(k).to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_required_setting_left_empty_is_named() {
        let schema = serde_json::json!({ "required": ["apiKey"],
            "properties": { "apiKey": { "type": "string", "title": "API key" }, "url": { "type": "string", "x-required": true }, "n": { "type": "integer" } } });
        let named = |v: &Value| unset_required(Some(&schema), v).into_iter().map(|(k, t)| format!("{k}={t}")).collect::<Vec<_>>();
        assert_eq!(named(&serde_json::json!({ "apiKey": "", "n": 3 })), ["apiKey=API key", "url=url"]);
        assert!(unset_required(Some(&schema), &serde_json::json!({ "apiKey": "k", "url": "http://x" })).is_empty());
        assert!(unset_required(None, &Value::Null).is_empty());
    }

    /// What a system sets again of a plugin's settings, kept apart from its
    /// own: only those the plugin offers (`system_overrides`); none by default.
    #[test]
    fn a_system_overrides_the_plugins_settings() {
        use serde_json::json;
        let schema = json!({ "properties": { "server": { "type": "string" }, "retries": { "type": "integer" } } });
        let config = json!({ "server": "https://a", "retries": 3 });
        let offered = ["server".to_string(), "colour".to_string()];
        let (own, merged, mut ignored) = resolve(Some(&schema), &offered, &config, json!({ "apiKey": "k", "override": { "server": "https://b", "retries": 9, "colour": "red" } }));
        ignored.sort();
        assert_eq!(own, json!({ "apiKey": "k" }));
        assert_eq!(merged, Some(json!({ "server": "https://b", "retries": 3 })));
        assert_eq!(ignored, ["colour", "retries"], "not offered, or offered but no setting");
        assert_eq!(resolve(Some(&schema), &offered, &config, json!({ "apiKey": "k" })), (json!({ "apiKey": "k" }), None, vec![]));
        assert_eq!(resolve(Some(&schema), &offered, &config, json!({ "apiKey": "k", "override": {} })).1, None);
        // Nothing for the whole recorder: the override is all there is.
        assert_eq!(resolve(Some(&schema), &offered, &Value::Null, json!({ "override": { "server": "https://b" } })).1, Some(json!({ "server": "https://b" })));
        // A plugin that offers none: every system has its settings.
        let (own, merged, ignored) = resolve(Some(&schema), &[], &config, json!({ "apiKey": "k", "override": { "server": "https://b" } }));
        assert_eq!((own, merged, ignored), (json!({ "apiKey": "k" }), None, vec!["server".to_string()]));
    }

    fn run(id: u32, name: &str) -> RunSystem {
        RunSystem { id: SystemId(id), info: SystemInfo { index: id as u16 - 1, id, short_name: name.into(), ..Default::default() } }
    }

    fn manifest() -> Manifest {
        serde_json::from_value(serde_json::json!({ "id": "x", "system_overrides": ["server"],
            "config": { "type": "object", "properties": { "server": { "type": "string", "title": "Server", "x-required": true } } },
            "system_config": { "type": "object", "properties": { "k": { "type": "integer" } } } }))
        .unwrap()
    }

    fn spec(config: Value, systems: &[(u32, Value)]) -> Spec {
        Spec { id: "x".into(), copy: crate::config::CopyId::FIRST, name: String::new(), exe: Default::default(), config, systems: systems.iter().map(|(id, v)| (SystemId(*id), v.clone())).collect(), data_dir: None, share_decrypted: false, off: Default::default(), sites_off: Default::default() }
    }

    /// The one answer to "needs setting up": the required settings a plugin leaves empty, which
    /// systems, how it is said when it isn't started, and nothing for one set up.
    #[test]
    fn what_needs_setting_up_is_one_answer() {
        use serde_json::json;
        let systems = [run(1, "a"), run(2, "b")];
        // No server for the recorder, one for system a only: b needs it.
        let l = Launch::of(&spec(Value::Null, &[(1, json!({ "override": { "server": "https://a" } })), (2, json!({ "k": 2 }))]), &manifest(), &systems);
        assert_eq!(l.unset, [Unset { key: "server".into(), title: "Server".into(), per_system: false, systems: vec![SystemId(2)] }]);
        let said: Notes = Arc::new(|_| {});
        assert_eq!(l.ready("x", &said).err().as_deref(), Some("not started: Server (for b) isn't set"));
        // Used by no system: its own settings decide.
        assert_eq!(Launch::of(&spec(Value::Null, &[]), &manifest(), &systems).unset.len(), 1);
        let l = Launch::of(&spec(json!({ "server": "s" }), &[(1, json!({}))]), &manifest(), &systems);
        assert!(l.unset.is_empty());
        // A system it's off for isn't asked for, or told of.
        let mut off = spec(Value::Null, &[(1, json!({ "override": { "server": "https://a" } })), (2, json!({ "k": 2 }))]);
        off.off.insert(SystemId(2));
        let l = Launch::of(&off, &manifest(), &systems);
        assert!(l.unset.is_empty() && l.told.iter().map(|s| s.id).collect::<Vec<_>>() == [1]);
    }

    /// What a system needs of its own is said for each system the copy is on for, with settings
    /// for it or none yet, and doesn't keep the copy from starting; one the copy itself sets is
    /// every system's.
    #[test]
    fn a_systems_own_needs_dont_stop_the_copy() {
        use serde_json::json;
        let mut m = manifest();
        m.system_config = Some(json!({ "type": "object", "required": ["systemId"], "properties": { "systemId": { "type": "integer", "title": "System ID" } } }));
        let systems = [run(1, "a"), run(2, "b"), run(3, "c")];
        let mut s = spec(json!({ "server": "s" }), &[(1, json!({ "systemId": 7 }))]);
        s.off.insert(SystemId(3));
        let l = Launch::of(&s, &m, &systems);
        assert_eq!(l.unset, [Unset { key: "systemId".into(), title: "System ID".into(), per_system: true, systems: vec![SystemId(2)] }], "b, which has nothing for it yet; not c, off");
        assert_eq!(l.stops().count(), 0);
        assert!(l.ready("x", &(Arc::new(|_| {}) as Notes)).is_ok());
        s.config = json!({ "server": "s", "systemId": 9 });
        assert!(Launch::of(&s, &m, &systems).unset.is_empty(), "the copy's own, for every system");
    }

    /// Settings go live only for a plugin that takes them so, and not once a system has its own.
    #[test]
    fn what_goes_live() {
        use serde_json::json;
        let systems = [run(1, "a")];
        let mut m = manifest();
        let live = |m: &Manifest, entries: &[(u32, Value)]| takes_live(m, &Launch::of(&spec(json!({ "server": "s" }), entries), m, &systems).told);
        assert!(!live(&m, &[]), "it doesn't take them (live_settings)");
        m.live_settings = true;
        assert!(live(&m, &[]));
        assert!(!live(&m, &[(1, json!({ "k": 1 }))]), "a system's own");
        assert!(!live(&m, &[(1, json!({ "override": { "server": "t" } }))]), "a system that sets one again");
    }
}
