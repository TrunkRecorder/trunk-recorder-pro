//! What the config's side of plugins says of them, for the recorder and for Setup alike (over
//! rules.rs): what a plugin takes, by the topics it subscribes to ([`Takes`]).

use serde::Serialize;
use trunk_recorder_plugin::Topic;

/// What a plugin takes, by its topics: whether sharing decrypted calls, or a delay, means
/// anything for it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Takes {
    /// Some of it may be of a call decrypted with our keys, or made from one's voice: it's given
    /// those only with `shareDecrypted`.
    pub decrypted: bool,
    /// Some of it is about a system, so the config's `pluginDelays` hold it back (live media, not
    /// sent at all while a delay applies).
    pub delayed: bool,
}

impl Takes {
    /// What a plugin subscribed to `topics` takes.
    pub fn of<'a>(topics: impl IntoIterator<Item = &'a Topic>) -> Takes {
        topics.into_iter().fold(Takes::default(), |t, topic| {
            let one = Takes::of_topic(topic);
            Takes { decrypted: t.decrypted || one.decrypted, delayed: t.delayed || one.delayed }
        })
    }

    fn of_topic(t: &Topic) -> Takes {
        match t {
            // Calls' files and media, what was heard in their voice, and what plugins made of them.
            Topic::CallConcluded | Topic::Audio | Topic::Voice | Topic::Tap(_) | Topic::TonePattern | Topic::Product(_) => Takes { decrypted: true, delayed: true },
            Topic::CallStart | Topic::CallUpdate | Topic::CallEnd | Topic::Unit | Topic::Log => Takes { decrypted: false, delayed: true },
            // Every system's together, as it is now; or never sent.
            Topic::Status | Topic::Totals | Topic::Other(_) => Takes::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plugin of live voice alone takes decrypted calls as much as one of recorded calls does.
    #[test]
    fn any_topic_of_a_calls_voice_may_be_decrypted() {
        let of = |names: &[&str]| Takes::of(&names.iter().map(|n| Topic::parse(n)).collect::<Vec<_>>());
        for t in ["call.concluded", "audio", "voice", "tap.voice.frames", "tone_pattern", "product.transcript"] {
            assert_eq!(of(&["status", t]), Takes { decrypted: true, delayed: true }, "{t}");
        }
        assert_eq!(of(&["call.start", "unit"]), Takes { decrypted: false, delayed: true });
        assert_eq!(of(&["status", "totals", "from.the.future"]), Takes::default());
        assert_eq!(of(&[]), Takes::default());
    }
}
