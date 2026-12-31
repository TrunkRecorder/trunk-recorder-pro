//! What a radio did, as the recorder tells it everywhere: the `unit` topic's [`UnitEvent`], the
//! interfaces' `unit` topic, the dashboard's radio registry. [`UnitWhat`] is the one list of what
//! a radio can do that is told, each with its key (the `kind` it has in JSON) and a label.

use serde::{Deserialize, Serialize};

use crate::fate::FateInfo;
use crate::protocol::is_zero_u32;

/// An enum of what a radio did: each variant's key (its serde name, in `kind`) and label from one
/// line, and the lookups that go with them. As the fates' ([`crate::fate`]), but a variant may carry
/// what it says (a position's coordinates).
macro_rules! unit_whats {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $v:ident $({ $($(#[$fmeta:meta])* $f:ident : $t:ty),+ $(,)? })? = ($key:literal, $label:literal)),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
        #[serde(tag = "kind")]
        pub enum $name {
            $($(#[$vmeta])* #[serde(rename = $key)] $v $({ $($(#[$fmeta])* $f: $t),+ })?),+
        }

        impl $name {
            /// Every one, in the order interfaces list them: its key and label.
            pub const ALL: [FateInfo; [$($key),+].len()] = [$(FateInfo { key: $key, label: $label }),+];

            /// Its key and label.
            pub fn info(&self) -> FateInfo {
                match self {
                    $($name::$v { .. } => FateInfo { key: $key, label: $label }),+
                }
            }

            /// Its JSON spelling: the `kind` it has in an event.
            pub fn key(&self) -> &'static str {
                self.info().key
            }

            /// What an interface calls it.
            pub fn label(&self) -> &'static str {
                self.info().label
            }
        }
    };
}

unit_whats! {
    /// What a radio did ([`UnitEvent::what`]). In JSON its `kind`, and what it carries beside it.
    UnitWhat {
        /// It registered on the site.
        #[default]
        Registration = ("registration", "Registered"),
        /// It left the site.
        Deregistration = ("deregistration", "Deregistered"),
        /// It joined a talkgroup (`talkgroup`).
        Affiliation = ("affiliation", "Affiliated"),
        /// The site acknowledged it.
        Acknowledge = ("acknowledge", "Acknowledged"),
        /// It reported its location area (`talkgroup`, when it names one).
        Location = ("location", "Location"),
        /// A packet data grant for it (`emergency`: its options said so).
        DataGrant = ("data_grant", "Data grant"),
        /// A radio was asked to answer a call from this one (`talkgroup`: the radio called).
        AnswerRequest = ("answer_request", "Answer request"),
        /// It was granted a private call, or a telephone one (`talkgroup`: the radio called; its own ID on a telephone call).
        PrivateCall = ("private_call", "Private call"),
        /// It was alerted (`talkgroup`: its address).
        CallAlert = ("call_alert", "Call alert"),
        /// It pressed its emergency button (`talkgroup`: the group it was on).
        EmergencyAlarm = ("emergency_alarm", "Emergency"),
        /// It sent its position, as its voice or a data message carried it.
        Position {
            /// Decimal degrees, north positive.
            lat: f64,
            /// Decimal degrees, east positive.
            lon: f64,
        } = ("position", "Position"),
        /// It was heard to be called this (its talker alias, from the air).
        Alias {
            /// The alias.
            text: String,
        } = ("alias", "Alias"),
        /// Something a newer recorder tells that this one doesn't know.
        #[serde(other)]
        Other = ("other", "Other"),
    }
}

/// Something a radio did: told on topic [`crate::Topic::Unit`] (and to interfaces watching it) as
/// it happens, as control channels, voice and data carry it. In JSON, `kind` (and what it
/// carries) is [`UnitWhat`]'s, beside the rest.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UnitEvent {
    /// [`crate::SystemInfo::index`]: for this run only.
    pub system: u16,
    /// [`crate::SystemInfo::id`]: the system's identity.
    pub system_id: u32,
    pub short_name: String,
    /// The site whose control channel told it (its name), and its [`crate::SiteInfo::id`]. None
    /// of a radio's position or alias, which no one site tells.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub site: String,
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub site_id: u32,
    /// Radio ID.
    pub unit: u32,
    /// Its name, as a call's would be (the units file, its talker alias). Empty: none known.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tag: String,
    /// The talkgroup involved (affiliation, location, call alert, emergency alarm, a position or
    /// alias heard on a call), or for an answer request or a private call the radio called.
    pub talkgroup: Option<u32>,
    /// The talkgroup's name, from the system's talkgroup file. Empty: none, or not a talkgroup.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub alpha_tag: String,
    /// The message said it is an emergency (an emergency alarm, a data grant's options).
    pub emergency: bool,
    /// Unix seconds.
    pub time: f64,
    /// What it did.
    #[serde(flatten)]
    pub what: UnitWhat,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn each_kind_is_its_key() {
        let all = [
            UnitWhat::Registration,
            UnitWhat::Deregistration,
            UnitWhat::Affiliation,
            UnitWhat::Acknowledge,
            UnitWhat::Location,
            UnitWhat::DataGrant,
            UnitWhat::AnswerRequest,
            UnitWhat::PrivateCall,
            UnitWhat::CallAlert,
            UnitWhat::EmergencyAlarm,
            UnitWhat::Position { lat: 1.0, lon: 2.0 },
            UnitWhat::Alias { text: "E1".into() },
            UnitWhat::Other,
        ];
        assert_eq!(all.len(), UnitWhat::ALL.len(), "every variant is listed");
        for (what, info) in all.iter().zip(UnitWhat::ALL) {
            assert_eq!(what.info(), info);
            assert_eq!(serde_json::to_value(what).unwrap()["kind"], info.key, "{what:?}");
            assert!(!info.label.is_empty() && info.key.chars().all(|c| c.is_ascii_lowercase() || c == '_'), "{}", info.key);
            assert_eq!(serde_json::from_value::<UnitWhat>(serde_json::to_value(what).unwrap()).unwrap(), *what);
        }
    }

    /// What it did sits beside the rest in JSON, a position's coordinates and an alias's text too;
    /// a kind this version doesn't know is `other`, not a message lost.
    #[test]
    fn an_event_says_what_beside_the_rest() {
        let e = UnitEvent { system_id: 3, short_name: "dcfd".into(), unit: 1234, talkgroup: Some(101), time: 1.75e9, what: UnitWhat::Position { lat: 38.9, lon: -77.0 }, ..Default::default() };
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!((v["kind"].as_str(), v["lat"].as_f64(), v["lon"].as_f64(), v["unit"].as_u64()), (Some("position"), Some(38.9), Some(-77.0), Some(1234)));
        assert!(v.get("site").is_none() && v.get("tag").is_none() && v.get("text").is_none(), "{v}");
        assert_eq!(serde_json::from_value::<UnitEvent>(v).unwrap(), e);
        let old: UnitEvent = serde_json::from_value(json!({ "system": 0, "system_id": 3, "short_name": "dcfd", "kind": "affiliation", "unit": 7, "talkgroup": 101, "emergency": false, "time": 1.0 })).unwrap();
        assert_eq!((old.what, old.talkgroup), (UnitWhat::Affiliation, Some(101)));
        let newer: UnitEvent = serde_json::from_value(json!({ "kind": "from_the_future", "unit": 7, "colour": "red" })).unwrap();
        assert_eq!((newer.what, newer.unit), (UnitWhat::Other, 7));
        let alias = serde_json::to_value(UnitEvent { what: UnitWhat::Alias { text: "ENGINE 1".into() }, ..Default::default() }).unwrap();
        assert_eq!((alias["kind"].as_str(), alias["text"].as_str()), (Some("alias"), Some("ENGINE 1")));
    }
}
