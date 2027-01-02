//! Config keys a version stopped reading, or reads in another shape. The config
//! keeps every key it doesn't know and saves it back ([`crate::config`]'s `other`
//! maps), so without this a key that's gone would load without a word while
//! what it said was lost (a delay for all but 1001 delaying 1001 too). A
//! config with one is refused, saying what to do ([`RETIRED`]), unless an
//! upgrade of the layout reads it into its new place ([`MOVED`]; by
//! [`crate::migrate`], for a while only).
//!
//! Every key the config has read is in `config_keys.txt` beside this file, with
//! its shape: a key gone from docs/api/protocol.schema.json, or there in a
//! shape that doesn't take the old, needs an entry here
//! (`every_config_key_ever_read_is_read_or_refused`), and each entry's examples
//! are configs refused saying so (`a_retired_key_is_refused_saying_what_to_do`).

use serde::de::{DeserializeOwned, Error};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

/// A key that's gone, or reads in another shape.
pub struct Retired {
    /// The type and key, as docs/api/protocol.schema.json names them ("DelayRule.exceptTalkgroups").
    pub key: &'static str,
    /// Written in this shape, it's refused ([`shape`]'s words; "any": written at all).
    pub was: &'static str,
    /// What the config says, refused.
    pub say: &'static str,
    /// Configs with it, each refused saying `say`.
    pub examples: &'static [&'static str],
}

/// Every key retired, so far.
pub const RETIRED: &[Retired] = &[
    Retired {
        key: "DelayRule.exceptTalkgroups",
        was: "any",
        say: "A plugin delay's exceptTalkgroups is gone (v0.7.0): its talkgroups are picked as a system's recorded ones are, \"talkgroups\": { \"talkgroupMode\": \"allBut\", \"talkgroupDeny\": [...] }. Enter the delay again (Setup → Plugins).",
        examples: &[
            r#"{ "pluginDelays": [{ "exceptTalkgroups": ["1001"], "delayS": 60 }] }"#,
            r#"{ "systems": [{ "shortName": "a", "pluginDelays": [{ "talkgroups": { "talkgroupMode": "only", "talkgroupAllow": ["1-9"] }, "exceptTalkgroups": ["5"], "delayS": 60 }] }] }"#,
        ],
    },
    Retired {
        key: "DelayRule.talkgroups",
        was: "array",
        say: "A plugin delay's talkgroups are no longer a list (v0.7.0): they're picked as a system's recorded ones are, \"talkgroups\": { \"talkgroupMode\": \"only\", \"talkgroupAllow\": [...] }. Enter the delay again (Setup → Plugins).",
        examples: &[
            r#"{ "pluginDelays": [{ "talkgroups": ["1001"], "delayS": 60 }] }"#,
            r#"{ "conventional": [{ "shortName": "c", "pluginDelays": [{ "talkgroups": [], "delayS": 60 }] }] }"#,
        ],
    },
];

/// A key an older config's upgrade ([`crate::migrate`]) moves to another type's: read there, so
/// neither lost nor refused.
pub struct Moved {
    /// The type and key it was, as the schema named them ("PluginSetup.enabled").
    pub key: &'static str,
    /// Where it's read now ("PluginCopy.enabled").
    pub to: &'static str,
    /// A config with it, which loads with it in its new place.
    pub example: &'static str,
}

/// Every key moved by an upgrade, so far.
pub const MOVED: &[Moved] = &[
    Moved { key: "PluginSetup.enabled", to: "PluginCopy.enabled", example: r#"{ "plugins": { "x": { "enabled": true } } }"# },
    Moved { key: "PluginSetup.settings", to: "PluginCopy.settings", example: r#"{ "plugins": { "x": { "settings": { "k": 1 } } } }"# },
    Moved { key: "PluginSetup.shareDecrypted", to: "PluginCopy.shareDecrypted", example: r#"{ "plugins": { "x": { "shareDecrypted": true } } }"# },
    Moved { key: "PluginSetup.systemsOff", to: "PluginCopy.systemsOff", example: r#"{ "systems": [{ "id": 3, "shortName": "a" }], "plugins": { "x": { "systemsOff": [3] } } }"# },
    Moved { key: "PluginSetup.sitesOff", to: "PluginCopy.sitesOff", example: r#"{ "plugins": { "x": { "sitesOff": [7] } } }"# },
];

/// A value's shape, in the schema's words: "array", "object", "string", "number", "boolean" or "null".
pub fn shape(v: &Value) -> &'static str {
    match v {
        Value::Array(_) => "array",
        Value::Object(_) => "object",
        Value::String(_) => "string",
        Value::Number(_) => "number",
        Value::Bool(_) => "boolean",
        Value::Null => "null",
    }
}

/// What's wrong with `v`, written as a `ty` (the schema's name): a key it had that's retired.
pub fn problem(ty: &str, v: &Value) -> Option<&'static str> {
    let keys = v.as_object()?;
    RETIRED.iter().find_map(|r| {
        let (t, key) = r.key.split_once('.')?;
        keys.get(key).filter(|w| t == ty && (r.was == "any" || r.was == shape(w)))?;
        Some(r.say)
    })
}

/// A config type with a name in the schema, whose retired keys are refused as it's read.
pub trait Named {
    const NAME: &'static str;
}

/// Reads a list of `T`, refusing one written with a retired key (`deserialize_with`).
pub fn list<'de, D: Deserializer<'de>, T: Named + DeserializeOwned>(d: D) -> Result<Vec<T>, D::Error> {
    Vec::<Value>::deserialize(d)?
        .into_iter()
        .map(|v| match problem(T::NAME, &v) {
            Some(say) => Err(D::Error::custom(say)),
            None => serde_json::from_value(v).map_err(D::Error::custom),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    /// The schema's `Type.key` → shapes ("array|string"), every type the config reaches.
    fn config_keys(schema: &Value) -> BTreeMap<String, String> {
        let defs = &schema["definitions"];
        fn shapes(defs: &Value, p: &Value) -> BTreeSet<String> {
            if let Some(r) = p.get("$ref").and_then(Value::as_str) {
                let d = &defs[r.rsplit('/').next().unwrap()];
                return if d.get("properties").is_some() { ["object".to_string()].into() } else { shapes(defs, d) };
            }
            if let Some(any) = p.get("anyOf").or(p.get("oneOf")).and_then(Value::as_array) {
                return any.iter().flat_map(|x| shapes(defs, x)).collect();
            }
            match &p["type"] {
                Value::String(t) if t == "integer" => ["number".to_string()].into(),
                Value::String(t) => [t.clone()].into(),
                Value::Array(ts) => ts.iter().filter_map(Value::as_str).map(|t| if t == "integer" { "number" } else { t }.to_string()).collect(),
                _ => ["any".to_string()].into(),
            }
        }
        fn refs(v: &Value, out: &mut Vec<String>) {
            match v {
                Value::Object(m) => {
                    if let Some(r) = m.get("$ref").and_then(Value::as_str) {
                        out.push(r.rsplit('/').next().unwrap().to_string());
                    }
                    m.values().for_each(|x| refs(x, out));
                }
                Value::Array(a) => a.iter().for_each(|x| refs(x, out)),
                _ => {}
            }
        }
        let (mut out, mut seen, mut todo) = (BTreeMap::new(), BTreeSet::new(), vec!["Config".to_string()]);
        while let Some(name) = todo.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            let d = &defs[&name];
            for (k, p) in d["properties"].as_object().into_iter().flatten() {
                out.insert(format!("{name}.{k}"), shapes(defs, p).into_iter().collect::<Vec<_>>().join("|"));
            }
            refs(d, &mut todo);
        }
        out
    }

    /// Every key the config has read (config_keys.txt) is read now in a shape that takes what was
    /// written, or retired: a key dropped or changed with no word fails here. `TRP_WRITE=1` adds
    /// the keys read now to the file (it only grows).
    #[test]
    fn every_config_key_ever_read_is_read_or_refused() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let schema: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("../../docs/api/protocol.schema.json")).unwrap()).unwrap();
        let now = config_keys(&schema);
        assert!(now.len() > 200 && now.contains_key("DelayRule.delayS") && now.contains_key("Config.systems"), "the schema's config: {}", now.len());
        let file = dir.join("src/config_keys.txt");
        let text = std::fs::read_to_string(&file).unwrap();
        let mut ever: BTreeMap<String, String> = text.lines().filter_map(|l| l.split_once(' ')).map(|(k, s)| (k.to_string(), s.to_string())).collect();
        let mut wrong = vec![];
        for (key, was) in &ever {
            for old in was.split('|') {
                let reads = now.get(key).is_some_and(|s| s.split('|').any(|t| t == old || t == "any"));
                let reads = reads || MOVED.iter().any(|m| m.key == key && now.get(m.to).is_some_and(|s| s.split('|').any(|t| t == old || t == "any")));
                let retired = RETIRED.iter().any(|r| r.key == key && (r.was == "any" || r.was == old));
                if !reads && !retired {
                    wrong.push(format!("{key} ({old}): read as {}", now.get(key).map_or("nothing", String::as_str)));
                }
                if reads && retired {
                    wrong.push(format!("{key} ({old}) is read, and retired"));
                }
            }
        }
        assert!(wrong.is_empty(), "keys an older config may have, now neither read nor refused (add each to retired::RETIRED, saying what to do):\n{}", wrong.join("\n"));
        if std::env::var_os("TRP_WRITE").is_some() {
            for (k, s) in &now {
                let e = ever.entry(k.clone()).or_default();
                let all: BTreeSet<&str> = e.split('|').chain(s.split('|')).filter(|t| !t.is_empty()).collect();
                *e = all.into_iter().collect::<Vec<_>>().join("|");
            }
            let out: String = ever.iter().map(|(k, s)| format!("{k} {s}\n")).collect();
            std::fs::write(&file, out).unwrap();
        } else {
            let missing: Vec<_> = now.keys().filter(|k| !ever.contains_key(*k)).collect();
            assert!(missing.is_empty(), "keys the config reads now, not in config_keys.txt (TRP_WRITE=1 cargo test -p trunk-app every_config_key_ever_read): {missing:?}");
        }
    }

    /// Each moved key's example loads, with it in its new place (its value, under its new type's key).
    #[test]
    fn a_moved_key_is_read_in_its_new_place() {
        for m in MOVED {
            let v: Value = serde_json::from_str(m.example).unwrap();
            let key = m.key.split_once('.').unwrap().1;
            let was = v["plugins"]["x"][key].clone();
            let c = crate::config::Config::from_json(m.example).unwrap_or_else(|e| panic!("{}: {e}", m.key));
            let now = serde_json::to_value(&c.plugins["x"].copies[0]).unwrap();
            assert_eq!(now[m.to.split_once('.').unwrap().1], was, "{}", m.key);
        }
    }

    /// Each retired key's examples are refused, saying what to do, by the config as it's loaded;
    /// and without the key, the same config loads.
    #[test]
    fn a_retired_key_is_refused_saying_what_to_do() {
        for r in RETIRED {
            assert!(!r.examples.is_empty(), "{}: no example", r.key);
            for e in r.examples {
                let err = crate::config::Config::from_json(e).err().unwrap_or_else(|| panic!("{} loads: {e}", r.key)).to_string();
                assert!(err.contains(r.say), "{}: {err}", r.key);
                let key = r.key.split_once('.').unwrap().1;
                let mut v: Value = serde_json::from_str(e).unwrap();
                fn drop_key(v: &mut Value, key: &str) {
                    match v {
                        Value::Object(m) => {
                            m.remove(key);
                            m.values_mut().for_each(|x| drop_key(x, key));
                        }
                        Value::Array(a) => a.iter_mut().for_each(|x| drop_key(x, key)),
                        _ => {}
                    }
                }
                drop_key(&mut v, key);
                assert!(crate::config::Config::from_value(v).is_ok(), "{}: without it, {e} still doesn't load", r.key);
            }
        }
    }
}
