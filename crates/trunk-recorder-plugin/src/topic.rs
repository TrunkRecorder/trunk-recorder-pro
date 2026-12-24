//! What a plugin can subscribe to ([`crate::Manifest::subscribe`]), and what the recorder tells an
//! interface that asks for it (`subscribe`): each topic by its name, which is what travels.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::product::PRODUCT_TOPIC;
use crate::tap::{Tap, TAP_TOPIC};

/// A topic. In JSON its name: `call.start`, `unit`, `tap.voice.air`, `product.page`, ….
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Topic {
    /// A call started ([`crate::CallInfo`]).
    CallStart,
    /// A call changed while it runs ([`crate::CallInfo`], all of it as it is now): whenever any of
    /// it does — another radio talking (`sources` gains it), its flags (an emergency, encrypted),
    /// its patched talkgroups, whether it's recorded, its key or its decryption, a radio's
    /// position; on a conventional channel, its talkgroup from the air or its tone.
    CallUpdate,
    /// A call ended ([`crate::CallInfo`]); its files follow in `call.concluded`.
    CallEnd,
    /// A recorded call's files are on disk ([`crate::ConcludedCall`]).
    CallConcluded,
    /// A radio registered, affiliated, called, sent its position, … ([`crate::UnitEvent`]).
    Unit,
    /// Live audio of recording calls ([`crate::AudioChunk`]).
    Audio,
    /// Live voice of recording digital calls as the vocoder frames it was made from
    /// ([`crate::VoiceChunk`]): the same frames, at the same moments, as the `audio` topic's PCM.
    Voice,
    /// Every system's state, every few seconds ([`crate::Status`]).
    Status,
    /// Every series the recorder measures, as running totals since recording started, every
    /// 10 s ([`crate::Totals`]): node health reports ([`crate::health`]) are made of them. A
    /// plugin off for a system or site isn't sent its sites', channels' or series; the radios' are.
    Totals,
    /// A call's tones made a pattern ([`crate::TonePatternEvent`]): every page, alert tone, DTMF
    /// string and Morse ID heard, named by the system's signals or not.
    TonePattern,
    /// Each line TRP logs, as its console shows it ([`crate::LogLine`]): to send on elsewhere. A
    /// plugin isn't sent its own lines.
    Log,
    /// A signal tap's chunks ([`crate::TapChunk`]), one topic for each tap ([`crate::TAPS`]):
    /// `tap.fm.discriminator`, `tap.voice.air`, …. Subscribing turns the tap on, for the systems
    /// the plugin is on for.
    Tap(Tap),
    /// What plugins made of calls ([`crate::Product`]): every kind (`product`), as each is kept, or
    /// one kind alone (`product.<kind>`: `product.page`, `product.transcript`, …). A plugin isn't
    /// sent its own.
    Product(Option<String>),
    /// A topic a newer recorder has, or none: kept as it was written, and never sent.
    Other(String),
}

impl Topic {
    /// The topics with one name each, in the order they're listed.
    pub const FIXED: [Topic; 11] =
        [Topic::CallStart, Topic::CallUpdate, Topic::CallEnd, Topic::CallConcluded, Topic::Unit, Topic::Audio, Topic::Voice, Topic::Status, Topic::Totals, Topic::TonePattern, Topic::Log];

    /// Its name.
    pub fn name(&self) -> String {
        match self {
            Topic::CallStart => "call.start".into(),
            Topic::CallUpdate => "call.update".into(),
            Topic::CallEnd => "call.end".into(),
            Topic::CallConcluded => "call.concluded".into(),
            Topic::Unit => "unit".into(),
            Topic::Audio => "audio".into(),
            Topic::Voice => "voice".into(),
            Topic::Status => "status".into(),
            Topic::Totals => "totals".into(),
            Topic::TonePattern => "tone_pattern".into(),
            Topic::Log => "log".into(),
            Topic::Tap(t) => format!("{TAP_TOPIC}{}", t.id()),
            Topic::Product(None) => "product".into(),
            Topic::Product(Some(kind)) => format!("{PRODUCT_TOPIC}{kind}"),
            Topic::Other(name) => name.clone(),
        }
    }

    /// The topic `name` names (one that's none of ours is [`Topic::Other`]).
    pub fn parse(name: &str) -> Topic {
        if let Some(t) = Topic::FIXED.iter().find(|t| t.name() == name) {
            return t.clone();
        }
        if name == "product" {
            return Topic::Product(None);
        }
        if let Some(tap) = name.strip_prefix(TAP_TOPIC).and_then(Tap::from_id) {
            return Topic::Tap(tap);
        }
        match name.strip_prefix(PRODUCT_TOPIC).filter(|k| !k.is_empty()) {
            Some(kind) => Topic::Product(Some(kind.to_string())),
            None => Topic::Other(name.to_string()),
        }
    }

    /// A topic the recorder has.
    pub fn known(&self) -> bool {
        !matches!(self, Topic::Other(_))
    }

    /// A call's live media ([`Topic::Audio`], [`Topic::Voice`]) and the taps' streams: late isn't
    /// live, so a plugin delayed for the call, or catching up, isn't given it.
    pub fn is_live(&self) -> bool {
        matches!(self, Topic::Audio | Topic::Voice | Topic::Tap(_))
    }

    /// Whether a subscription to this topic takes products of `kind`: [`Topic::Product`] of none takes all.
    pub fn takes_product(&self, kind: &str) -> bool {
        match self {
            Topic::Product(of) => of.as_deref().is_none_or(|k| k == kind),
            _ => false,
        }
    }
}

impl std::fmt::Display for Topic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name())
    }
}

impl Serialize for Topic {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.name())
    }
}

impl<'de> Deserialize<'de> for Topic {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Topic, D::Error> {
        Ok(Topic::parse(&String::deserialize(d)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A topic is its name in JSON, and every name finds its topic again; one that isn't ours is
    /// kept, not lost (a manifest from a newer SDK still reads).
    #[test]
    fn a_topic_is_its_name() {
        let all = Topic::FIXED.into_iter().chain(crate::TAPS.iter().map(|i| Topic::Tap(i.tap))).chain([Topic::Product(None), Topic::Product(Some("page".into()))]);
        for t in all {
            assert_eq!(Topic::parse(&t.name()), t, "{t}");
            assert_eq!(serde_json::to_value(&t).unwrap(), t.name());
            assert!(t.known());
        }
        assert_eq!(serde_json::from_str::<Vec<Topic>>(r#"["call.concluded","tap.voice.air","product.page","from.the.future","tap.nothing","product."]"#).unwrap(), [
            Topic::CallConcluded,
            Topic::Tap(Tap::VoiceAir),
            Topic::Product(Some("page".into())),
            Topic::Other("from.the.future".into()),
            Topic::Other("tap.nothing".into()),
            Topic::Other("product.".into()),
        ]);
        assert!(!Topic::parse("tap.nothing").known());
    }

    #[test]
    fn what_is_live_and_what_products_take() {
        assert_eq!([Topic::Audio, Topic::Voice, Topic::Tap(Tap::VoiceAir), Topic::Status, Topic::Unit].map(|t| t.is_live()), [true, true, true, false, false]);
        assert!(Topic::Product(None).takes_product("page") && Topic::Product(Some("page".into())).takes_product("page"));
        assert!(!Topic::Product(Some("transcript".into())).takes_product("page") && !Topic::Log.takes_product("page"));
    }
}
