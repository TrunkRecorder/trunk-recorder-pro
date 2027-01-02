//! What something sent to the plugins is about ([`Subject`]): what decides whether a plugin may
//! have it at all, and what its delays go by (the config's `pluginDelays`, and each system's:
//! [`trunk_app::delay`] has the rules; the [`super::hold`] keeps things until then).
//!
//! Another way for a delay rule to pick (a talkgroup's tag, emergencies, the hour) is a field here,
//! and what [`trunk_app::delay`] says of adding one.

use serde::{Deserialize, Serialize};
use trunk_recorder_plugin::{CallRecord, HostMessage};

use trunk_core::trunk::{SiteId, SystemId};

/// What something sent to the plugins is about: what the rules pick by, and what decides whether
/// a plugin may have it at all ([`Subject::of`] makes it, for every message).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Subject {
    /// Its system (none: no one system's, as the recorder's status: never
    /// delayed). By id: a rename keeps its delays.
    pub system: SystemId,
    pub talkgroup: Option<u32>,
    /// Some of it was decrypted with our keys (only plugins with
    /// `shareDecrypted` may have it, then or later).
    pub decrypted: bool,
    /// The site it's of, by id (none: no one site's: a call, or the system's own).
    #[serde(skip_serializing_if = "is_no_site")]
    pub site: SiteId,
}

fn is_no_site(s: &SiteId) -> bool {
    s.0 == 0
}

impl Subject {
    /// What message `m` to a plugin is about: the one place the plugin gate's input is read off
    /// a message, by the ids it carries, never a name. (Status and totals are of every system:
    /// each plugin is sent the part it's on for.)
    pub fn of(m: &HostMessage) -> Subject {
        let on = |system: u32, talkgroup: Option<u32>| Subject { system: SystemId(system), talkgroup, ..Default::default() };
        match m {
            // (Decided 2026-11-29: a plugin is on or off for calls by their system alone, and for
            // what they send, their audio, voice and taps too: `sitesOff` is for what is of one
            // site, a unit's event or a line of the log. So no call is of a site here.)
            HostMessage::CallStart(c) | HostMessage::CallUpdate(c) | HostMessage::CallEnd(c) => on(c.system_id, Some(c.talkgroup)),
            HostMessage::CallConcluded(c) => Subject::record(&c.call),
            HostMessage::Audio(a) => Subject { decrypted: a.decrypted, ..on(a.system_id, Some(a.talkgroup)) },
            HostMessage::Voice(v) => Subject { decrypted: v.decrypted, ..on(v.system_id, Some(v.talkgroup)) },
            HostMessage::Tap(t) => Subject { decrypted: t.decrypted, ..on(t.system_id, t.talkgroup) },
            // (Its tones may have been heard in decrypted voice.)
            HostMessage::TonePattern(t) => Subject { decrypted: t.decrypted, ..on(t.system_id, Some(t.talkgroup)) },
            HostMessage::Unit(u) => Subject { site: SiteId(u.site_id), ..on(u.system_id, u.talkgroup) },
            HostMessage::Log(l) => Subject { site: SiteId(l.site_id), ..on(l.system_id, l.talkgroup) },
            // (A product is of its call, as `record` has it.)
            _ => Subject::default(),
        }
    }

    /// What a problem about `about` is about, as the gate reads it: a system by its id; a site by
    /// its id and the system of `systems` (the run's) that has it (none when none does: the gate
    /// then sends it to no plugin, as a message of a system the run doesn't have); the rest (a
    /// radio, the computer, the store, a plugin) no one system's, every plugin's.
    pub fn problem(about: &trunk_recorder_plugin::About, systems: &[super::RunSystem]) -> Subject {
        use trunk_recorder_plugin::About as Of;
        match *about {
            Of::System(id) => Subject { system: SystemId(id), ..Default::default() },
            Of::Site(id) => {
                let system = systems.iter().find(|s| s.info.sites.iter().any(|y| y.id == id)).map(|s| s.id).unwrap_or_default();
                Subject { system, site: SiteId(id), ..Default::default() }
            }
            _ => Subject::default(),
        }
    }

    /// What finished call `r` (a concluded one, or one in the store) is about.
    pub fn record(r: &CallRecord) -> Subject {
        Subject { system: SystemId(r.system_id), talkgroup: Some(r.talkgroup), decrypted: r.decrypted, site: SiteId(0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a message is about is read off it by its ids, the same way for every kind: a call is
    /// of its system alone (never a site: decided 2026-11-29), what a site said is of that site,
    /// and what decrypted voice made says so.
    #[test]
    fn a_message_is_about_what_its_ids_say() {
        use trunk_recorder_plugin::{AudioChunk, CallInfo, CallRecord, ConcludedCall, LogLine, TonePatternEvent, UnitEvent, VoiceChunk};
        let system = SystemId(7);
        let site = SiteId(9);
        let call = Subject { system, talkgroup: Some(5), ..Default::default() };
        let c = CallInfo { system: 3, system_id: 7, site_id: 9, talkgroup: 5, ..Default::default() };
        for m in [HostMessage::CallStart(c.clone()), HostMessage::CallUpdate(c.clone()), HostMessage::CallEnd(c)] {
            assert_eq!(Subject::of(&m), call, "a call is of its system alone");
        }
        let record = CallRecord { system_id: 7, site_id: 9, talkgroup: 5, decrypted: true, ..Default::default() };
        assert_eq!(Subject::of(&HostMessage::CallConcluded(ConcludedCall { call: record.clone(), ..Default::default() })), Subject { decrypted: true, ..call.clone() });
        assert_eq!(Subject::record(&record), Subject { decrypted: true, ..call.clone() }, "a call in the store, as one concluded");
        let a = AudioChunk { system_id: 7, talkgroup: 5, decrypted: true, ..Default::default() };
        assert_eq!(Subject::of(&HostMessage::Audio(a)), Subject { decrypted: true, ..call.clone() });
        let v = VoiceChunk { system_id: 7, talkgroup: 5, ..Default::default() };
        assert_eq!(Subject::of(&HostMessage::Voice(v)), call);
        let t = TonePatternEvent { system_id: 7, site_id: 9, talkgroup: 5, decrypted: true, ..Default::default() };
        assert_eq!(Subject::of(&HostMessage::TonePattern(t)), Subject { decrypted: true, ..call.clone() });
        let u = UnitEvent { system_id: 7, site_id: 9, talkgroup: Some(5), ..Default::default() };
        assert_eq!(Subject::of(&HostMessage::Unit(u)), Subject { site, ..call.clone() }, "a unit's event is of the site that heard it");
        let l = LogLine { system_id: 7, site_id: 9, talkgroup: Some(5), ..Default::default() };
        assert_eq!(Subject::of(&HostMessage::Log(l)), Subject { site, ..call.clone() });
        assert_eq!(Subject::of(&HostMessage::Log(LogLine::default())), Subject::default(), "a line about no system");
        assert_eq!(Subject::of(&HostMessage::Status(Default::default())), Subject::default(), "status and totals are of every system");
    }

    /// Which topics may carry decrypted calls, and which the hold delays, is told to the interface
    /// by topic ([`trunk_app::plugins::Takes`]); it's what each topic's messages say of themselves.
    #[test]
    fn a_topics_messages_are_as_the_interface_is_told() {
        use trunk_recorder_plugin::{AudioChunk, CallInfo, CallRecord, ConcludedCall, LogLine, TonePatternEvent, Topic, UnitEvent, VoiceChunk};
        for t in Topic::FIXED {
            let m = match t {
                Topic::CallStart => HostMessage::CallStart(CallInfo { system_id: 7, ..Default::default() }),
                Topic::CallUpdate => HostMessage::CallUpdate(CallInfo { system_id: 7, ..Default::default() }),
                Topic::CallEnd => HostMessage::CallEnd(CallInfo { system_id: 7, ..Default::default() }),
                Topic::CallConcluded => HostMessage::CallConcluded(ConcludedCall { call: CallRecord { system_id: 7, decrypted: true, ..Default::default() }, ..Default::default() }),
                Topic::Unit => HostMessage::Unit(UnitEvent { system_id: 7, ..Default::default() }),
                Topic::Audio => HostMessage::Audio(AudioChunk { system_id: 7, decrypted: true, ..Default::default() }),
                Topic::Voice => HostMessage::Voice(VoiceChunk { system_id: 7, decrypted: true, ..Default::default() }),
                Topic::Status => HostMessage::Status(Default::default()),
                Topic::Totals => HostMessage::Totals(Default::default()),
                Topic::TonePattern => HostMessage::TonePattern(TonePatternEvent { system_id: 7, decrypted: true, ..Default::default() }),
                Topic::Log => HostMessage::Log(LogLine { system_id: 7, ..Default::default() }),
                _ => unreachable!("not fixed"),
            };
            let (about, told) = (Subject::of(&m), trunk_app::plugins::Takes::of([&t]));
            assert_eq!((about.decrypted, about.system.0 != 0), (told.decrypted, told.delayed), "{t}");
        }
    }
}
