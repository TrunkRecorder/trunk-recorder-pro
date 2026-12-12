//! What became of a call, in words every part of the recorder shares: why a call wasn't
//! recorded ([`NotRecorded`]), why a recorded one wasn't kept ([`NotSaved`]), how a call
//! ended ([`CallEnd`]), and the first two as a call lost ([`CallLoss`]).
//!
//! Each variant owns its key and its label here, once. The key is its JSON spelling (camelCase)
//! wherever it travels: a call's `reason` and `end_reason`, a lost call's `why`, the series
//! `calls/why/<key>` and `notSaved/why/<key>`, a call store's column. The label is what an
//! interface calls it, in a word or two ([`fates`] lists them for the interfaces).

use serde::{Deserialize, Serialize};

/// A fate's key and label.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct FateInfo {
    pub key: &'static str,
    pub label: &'static str,
}

/// An enum of fates: each variant's key (its serde name) and label from one line, and the
/// lookups that go with them.
macro_rules! fates {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $v:ident = ($key:literal, $label:literal)),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name {
            $($(#[$vmeta])* #[serde(rename = $key)] $v),+
        }

        impl $name {
            /// Every one, in the order interfaces list them.
            pub const ALL: [$name; [$($name::$v),+].len()] = [$($name::$v),+];

            /// Its key and label.
            pub fn info(self) -> FateInfo {
                match self {
                    $($name::$v => FateInfo { key: $key, label: $label }),+
                }
            }

            /// Its JSON spelling: the key in series, messages and the call store.
            pub fn key(self) -> &'static str {
                self.info().key
            }

            /// What an interface calls it.
            pub fn label(self) -> &'static str {
                self.info().label
            }

            /// The one `key` spells.
            pub fn from_key(key: &str) -> Option<$name> {
                Self::ALL.into_iter().find(|f| f.key() == key)
            }
        }
    };
}

fates! {
    /// Why a call wasn't recorded (`reason` on a call that isn't).
    NotRecorded {
        /// Marked Ignore in the talkgroup file.
        Ignored = ("ignored", "Ignored"),
        /// Its talkgroup isn't among those its system records (the system's Talkgroups:
        /// only some, or all but some).
        NotPicked = ("notPicked", "Not picked"),
        /// Its talkgroup isn't in the file, and the system records only those that are.
        UnknownTg = ("unknownTg", "Not in file"),
        /// Granted encrypted, and its system doesn't record encrypted calls.
        Encrypted = ("encrypted", "Encrypted"),
        /// No source covers its frequency.
        NoSource = ("noSource", "Out of band"),
        /// Every recorder was busy.
        NoRecorder = ("noRecorder", "No recorder"),
        /// Its grants named a channel never turned into a frequency (no channel table for its
        /// band): never a call, only counted.
        NoFrequency = ("noFrequency", "No channel table"),
        /// The codec its voice needs isn't set up (TETRA's, without its tables).
        NoDecoder = ("noDecoder", "No decoder"),
        /// Its channel's decoding panicked as it opened, or is left off on that frequency after
        /// its panics till recording starts again.
        DecoderFailed = ("decoderFailed", "Decoder failed"),
    }
}

fates! {
    /// Why a recorded call wasn't kept: the counterpart of [`NotRecorded`] for calls that were
    /// recorded.
    NotSaved {
        /// No audio decoded, and its system doesn't keep silent calls.
        Silent = ("silent", "Silent"),
        /// Shorter than its system's minimum (`minCallS`), once transmissions shorter than
        /// `minTransmissionS` were left out.
        Short = ("short", "Short"),
        /// Its voice turned out encrypted after it was recorded (the grant didn't say), and its
        /// system doesn't record encrypted calls.
        Encrypted = ("encrypted", "Encrypted"),
        /// Its files couldn't be written (the platform's: the engine never says it).
        WriteFailed = ("writeFailed", "Write failed"),
        /// Its system keeps what's decoded from its calls and not their audio (`dataOnly`), and
        /// nothing was decoded from it (the platform's, as [`NotSaved::WriteFailed`] is).
        NoData = ("noData", "No data"),
        /// An analog conventional call that held one steady sound throughout: hiss, or a whistle
        /// (two carriers beating), not speech; its system doesn't keep them (`keepNoiseCalls`).
        Noise = ("noise", "Noise"),
    }
}

impl NotSaved {
    /// Why, as the log words it after "Call not saved - ".
    pub fn says(self) -> &'static str {
        match self {
            NotSaved::Silent => "no audio",
            NotSaved::Short => "shorter than the minimum",
            NotSaved::Encrypted => "encrypted",
            NotSaved::WriteFailed => "its files couldn't be written",
            NotSaved::NoData => "nothing was decoded from it (data only)",
            NotSaved::Noise => "hiss or a whistle, not speech",
        }
    }
}

fates! {
    /// Why a call ended (`end_reason` in its record, and the log).
    CallEnd {
        /// Its voice channel's terminator (conversation mode off: a call is one transmission).
        Terminator = ("terminator", "Terminator"),
        /// Analog, which has no terminator: its squelch shut for the transmission gap
        /// (conversation mode off).
        Squelch = ("squelch", "Squelch"),
        /// The next transmission's audio on its channel (conversation mode off).
        NextTransmission = ("nextTransmission", "Next transmission"),
        /// Nothing heard of it, on the control channel or its voice, for the call timeout.
        Timeout = ("timeout", "Timeout"),
        /// It ran as long as a call may, and carries on in a new one.
        TooLong = ("tooLong", "Too long"),
        /// Its channel was given to another talkgroup.
        Reassigned = ("reassigned", "Reassigned"),
        /// The site moved it to a channel it couldn't follow (no radio receives it, or its decoding
        /// is left off): it ends where it was, and the new channel's grant is a call of its own.
        Moved = ("moved", "Moved away"),
        /// The control channel said it's over (TETRA's D-RELEASE): the whole call, conversation mode or not.
        Released = ("released", "Released"),
        /// The recording stopped.
        Stopped = ("stopped", "Stopped"),
        /// Its channel's decoding (or its site's control channel's) panicked and was made afresh.
        DecoderFailed = ("decoderFailed", "Decoder failed"),
    }
}

fates! {
    /// What became of one copy of a call (a site's recording of it; a call heard on one site or a
    /// conventional channel has one): kept, and why, or left out for another's
    /// ([`CallCopy::fate`](crate::CallCopy::fate)). The best copy's says what made it the best.
    CopyFate {
        /// The only copy.
        Only = ("only", "Only copy"),
        /// Its site is preferred (the talkgroup's Preferred Site, else the system's), and it had
        /// nearly as much clean audio as the best (90%).
        Preferred = ("preferred", "Preferred site"),
        /// The most audio decoded cleanly.
        MostAudio = ("mostAudio", "Most clean audio"),
        /// As much clean audio as another, with fewer bit errors corrected.
        FewestErrors = ("fewestErrors", "Fewest errors"),
        /// As good as another, and heard first.
        Earliest = ("earliest", "Heard first"),
        /// Not the best, and kept too: it heard audio no copy kept had (another transmission, say).
        OwnAudio = ("ownAudio", "Audio of its own"),
        /// Left out: a copy kept had all its audio.
        Duplicate = ("duplicate", "Duplicate"),
    }
}

impl CopyFate {
    /// Whether the copy was kept: every fate but [`CopyFate::Duplicate`].
    pub fn kept(self) -> bool {
        self != CopyFate::Duplicate
    }
}

/// A copy's fate as the interfaces list it: its key and label, and whether it was kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct CopyFateInfo {
    #[serde(flatten)]
    pub info: FateInfo,
    pub kept: bool,
}

/// A call lost, and where: recorded and then not kept, or followed and never recorded for want
/// of a radio. As JSON, `{ "stage": "notSaved", "why": "silent" }`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "stage", content = "why", rename_all = "camelCase")]
pub enum CallLoss {
    /// Recorded, then not kept.
    NotSaved(NotSaved),
    /// Never recorded.
    NotRecorded(NotRecorded),
}

impl CallLoss {
    pub fn info(self) -> FateInfo {
        match self {
            CallLoss::NotSaved(w) => w.info(),
            CallLoss::NotRecorded(w) => w.info(),
        }
    }

    pub fn key(self) -> &'static str {
        self.info().key
    }
}

/// Every fate, as the interfaces list them (`NotSaved`'s and `NotRecorded`'s in the order they
/// are shown, then the ways a call ends, then what becomes of a copy).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Fates {
    pub not_recorded: Vec<FateInfo>,
    pub not_saved: Vec<FateInfo>,
    pub call_end: Vec<FateInfo>,
    pub copy: Vec<CopyFateInfo>,
}

pub fn fates() -> Fates {
    Fates {
        not_recorded: NotRecorded::ALL.iter().map(|f| f.info()).collect(),
        not_saved: NotSaved::ALL.iter().map(|f| f.info()).collect(),
        call_end: CallEnd::ALL.iter().map(|f| f.info()).collect(),
        copy: CopyFate::ALL.iter().map(|&f| CopyFateInfo { info: f.info(), kept: f.kept() }).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The key is the serde name, and finds its variant again.
    fn spelled<T: Copy + PartialEq + std::fmt::Debug + Serialize>(all: &[T], info: impl Fn(T) -> FateInfo, from: impl Fn(&str) -> Option<T>) {
        for &f in all {
            let i = info(f);
            assert_eq!(serde_json::to_value(f).unwrap(), i.key, "{f:?}");
            assert_eq!(from(i.key), Some(f));
            assert!(!i.label.is_empty() && i.key.chars().next().unwrap().is_lowercase() && !i.key.contains('_'), "{}: camelCase", i.key);
        }
    }

    #[test]
    fn keys_are_the_serde_names() {
        spelled(&NotRecorded::ALL, NotRecorded::info, NotRecorded::from_key);
        spelled(&NotSaved::ALL, NotSaved::info, NotSaved::from_key);
        spelled(&CallEnd::ALL, CallEnd::info, CallEnd::from_key);
        spelled(&CopyFate::ALL, CopyFate::info, CopyFate::from_key);
        assert_eq!(NotSaved::from_key("short_"), None);
    }

    #[test]
    fn every_copy_fate_but_duplicate_is_kept() {
        let copy = serde_json::to_value(fates()).unwrap()["copy"].clone();
        assert_eq!(copy[0], serde_json::json!({ "key": "only", "label": "Only copy", "kept": true }));
        let left_out: Vec<&str> = fates().copy.iter().filter(|f| !f.kept).map(|f| f.info.key).collect();
        assert_eq!(left_out, ["duplicate"]);
    }

    #[test]
    fn a_loss_says_its_stage_and_why() {
        assert_eq!(serde_json::to_value(CallLoss::NotSaved(NotSaved::WriteFailed)).unwrap(), serde_json::json!({ "stage": "notSaved", "why": "writeFailed" }));
        assert_eq!(serde_json::to_value(CallLoss::NotRecorded(NotRecorded::NoSource)).unwrap(), serde_json::json!({ "stage": "notRecorded", "why": "noSource" }));
        assert_eq!(CallLoss::NotRecorded(NotRecorded::NoRecorder).key(), "noRecorder");
        assert_eq!((NotRecorded::from_key("noDecoder"), NotRecorded::NoDecoder.label()), (Some(NotRecorded::NoDecoder), "No decoder"));
    }

    /// A call written by an older recorder, or told by a newer one, is still read: a reason
    /// with no name here is none.
    #[test]
    fn a_reason_with_no_name_is_none() {
        let r: crate::CallRecord = serde_json::from_value(serde_json::json!({ "talkgroup": 7, "end_reason": "next_transmission" })).unwrap();
        assert_eq!((r.talkgroup, r.end_reason), (7, None));
        let r: crate::CallRecord = serde_json::from_value(serde_json::json!({ "end_reason": "nextTransmission" })).unwrap();
        assert_eq!(r.end_reason, Some(CallEnd::NextTransmission));
        assert_eq!(serde_json::from_value::<crate::CallRecord>(serde_json::json!({})).unwrap().end_reason, None);
        let c: crate::CallInfo = serde_json::from_value(serde_json::json!({ "talkgroup": 7, "reason": "unknown_tg" })).unwrap();
        assert_eq!((c.talkgroup, c.reason), (7, None));
        let c: crate::CallInfo = serde_json::from_value(serde_json::json!({ "reason": "unknownTg" })).unwrap();
        assert_eq!(c.reason, Some(NotRecorded::UnknownTg));
        assert_eq!(serde_json::from_value::<crate::CallInfo>(serde_json::json!({ "reason": null })).unwrap().reason, None);
    }

}
