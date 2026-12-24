//! The log, as data: what happened ([`Record`]), and how a line says it in
//! Trunk Recorder's style ([`Format`], [`line`]). Where lines go — the
//! console, a file, the system log — is the platform's logger's business
//! (`trunk-pro`'s `logging`); the session only says what happened.
//!
//! A line: `[2026-10-02 14:03:07.123456] (info)   [dcfd]  12C  TG:       3747  Freq: 857.987500 MHz  Starting recorder…`
//! The time and level are the logger's; the rest is [`line`]'s, with Trunk
//! Recorder's options: `frequencyFormat` (exp / mhz / hz),
//! `talkgroupDisplayFormat` (id / id_tag / tag_id), `statusAsString` and
//! colour (ANSI, as Trunk Recorder's console has it).

use std::time::Duration;

use trunk_core::trunk::{CallEnd, NotRecorded, NotSaved};


/// Trunk Recorder's (boost's) levels: the SDK's, which plugins' log messages and the `log` topic's lines
/// have too.
pub use trunk_recorder_plugin::Level;

/// The syslog severity of `level` (RFC 5424).
pub fn syslog_severity(level: Level) -> u8 {
    match level {
        Level::Trace | Level::Debug => 7,
        Level::Info => 6,
        Level::Warning => 4,
        Level::Error => 3,
        Level::Fatal => 2,
    }
}

/// How long `d` is, as a line says it: `48 s`, `5 min`, `2 h`.
pub fn span(d: Duration) -> String {
    match d.as_secs() {
        s @ ..120 => format!("{s} s"),
        s @ ..7200 => format!("{} min", s / 60),
        s => format!("{} h", s / 3600),
    }
}

/// The call a line is about: Trunk Recorder's line header.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CallTag {
    pub num: u64,
    pub talkgroup: u32,
    /// The talkgroup's alpha tag ("" when unknown).
    pub tag: String,
    pub encrypted: bool,
    pub freq_hz: f64,
    /// Conventional digital: the talkgroup the air named, shown when its row
    /// files the call under another (`TG: 46012 (air 1)`).
    pub ota: Option<u32>,
}

/// What a call's state is, for status lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallState {
    Recording,
    /// Not recorded, and why (none: followed, no reason given).
    Monitoring(Option<NotRecorded>),
}

/// What happened.
#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    Text(String),
    /// A call is being recorded (`kind`: "P25", "P25 Phase 2", "analog", "DMR").
    Recording {
        kind: &'static str,
        slot: Option<u8>,
    },
    /// A call is not recorded, and why.
    NotRecording(NotRecorded),
    /// A call was saved.
    Concluded {
        length_s: f64,
        signal_db: Option<f64>,
        noise_db: Option<f64>,
        snr_db: Option<f64>,
        clean_pct: Option<f64>,
        /// Why it ended (the record's `end_reason`).
        ended: Option<CallEnd>,
    },
    /// A call ended without being saved, and why.
    Dropped(NotSaved),
    /// Tuned a control channel.
    ControlChannel {
        freq_hz: f64,
    },
    /// The control channel's decode rate (logged below `controlWarnRate`, or always at −1).
    DecodeRate {
        freq_hz: Option<f64>,
        per_s: f64,
        count: u64,
    },
    /// A call's state in the status summary.
    State {
        elapsed_s: f64,
        state: CallState,
    },
}

/// The system (and site) a record is about: by id, which is what plugins' scope and delays go by,
/// and as the line names it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LogSystem {
    pub id: trunk_core::trunk::SystemId,
    /// 0: not of one site, or of one that has no name of its own.
    pub site: trunk_core::trunk::SiteId,
    /// "dcfd", or "dcfd/south".
    pub label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub level: Level,
    /// None: about no one system (the recorder's own).
    pub system: Option<LogSystem>,
    pub call: Option<CallTag>,
    pub body: Body,
}

impl Record {
    pub fn text(level: Level, system: Option<LogSystem>, text: impl Into<String>) -> Record {
        Record { level, system, call: None, body: Body::Text(text.into()) }
    }
}

choice! {
    pub enum FrequencyFormat {
        /// 8.579875e+08
        Exp = "exp",
        /// 857.987500 MHz
        #[default]
        Mhz = "mhz",
        /// 857987500 Hz
        Hz = "hz",
    }
}

choice! {
    pub enum TalkgroupFormat {
        /// `      3747`
        #[default]
        Id = "id",
        /// `      3747 (DCFD Disp)`
        IdTag = "id_tag",
        /// `(DCFD Disp) 3747`
        TagId = "tag_id",
    }
}

/// How lines read (Trunk Recorder's console options).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Format {
    pub frequency: FrequencyFormat,
    pub talkgroup: TalkgroupFormat,
    /// States as words ("Monitoring: UNKNOWN TG"), else numbers.
    pub status_as_string: bool,
}

impl Default for Format {
    fn default() -> Self {
        Format { frequency: FrequencyFormat::Mhz, talkgroup: TalkgroupFormat::Id, status_as_string: true }
    }
}

const RST: &str = "\x1b[0m";
const RED: &str = "\x1b[31m";
const GRN: &str = "\x1b[32m";
const YEL: &str = "\x1b[33m";
const BLU: &str = "\x1b[34m";
const MAG: &str = "\x1b[35m";
const CYN: &str = "\x1b[36m";

impl Format {
    pub fn freq(&self, hz: f64) -> String {
        match self.frequency {
            FrequencyFormat::Mhz => format!("{:10.6} MHz", hz / 1e6),
            FrequencyFormat::Hz => format!("{hz:.0} Hz"),
            FrequencyFormat::Exp => {
                // C's %e: 8.579875e+08.
                let s = format!("{hz:.6e}");
                match s.split_once('e') {
                    Some((m, e)) => {
                        let n: i32 = e.parse().unwrap_or(0);
                        format!("{m}e{}{:02}", if n < 0 { '-' } else { '+' }, n.abs())
                    }
                    None => s,
                }
            }
        }
    }

    fn talkgroup(&self, c: &CallTag, color: bool) -> String {
        let (on, off) = if color { (if c.encrypted { RED } else { MAG }, RST) } else { ("", "") };
        let tag = if c.tag.trim().is_empty() { "-" } else { c.tag.trim() };
        let air = c.ota.filter(|&t| t != c.talkgroup).map_or(String::new(), |t| format!(" (air {t})"));
        match self.talkgroup {
            TalkgroupFormat::Id => format!("{on}{:>10}{off}{air}", c.talkgroup),
            TalkgroupFormat::IdTag => format!("{:>10}{air} ({on}{tag:>23}{off})", c.talkgroup),
            TalkgroupFormat::TagId => format!("{on}{tag:>23}{off} ({:>10}{air})", c.talkgroup),
        }
    }

    fn state(&self, s: CallState, color: bool) -> String {
        let c = |code: &'static str| if color { code } else { "" };
        let rst = c(RST);
        if !self.status_as_string {
            // Trunk Recorder's State enum: MONITORING 0, RECORDING 1.
            return match s {
                CallState::Monitoring(_) => "0".into(),
                CallState::Recording => "1".into(),
            };
        }
        match s {
            CallState::Recording => format!("{}Recording{rst}", c(RED)),
            CallState::Monitoring(why) => {
                let (tone, what) = match why {
                    Some(NotRecorded::UnknownTg) => ("", "UNKNOWN TG"),
                    Some(NotRecorded::Ignored) => ("", "IGNORED TG"),
                    Some(NotRecorded::NotPicked) => ("", "TG NOT PICKED"),
                    Some(NotRecorded::NoSource) => (YEL, "NO SOURCE COVERING FREQ"),
                    Some(NotRecorded::NoRecorder) => (YEL, "NO RECORDER AVAILABLE"),
                    Some(NotRecorded::Encrypted) => (RED, "ENCRYPTED"),
                    _ => ("", ""),
                };
                if what.is_empty() {
                    format!("{}Monitoring{rst}", c(CYN))
                } else {
                    format!("{}Monitoring{rst}: {}{what}{}", c(CYN), c(tone), if tone.is_empty() { "" } else { rst })
                }
            }
        }
    }
}

fn db(v: Option<f64>) -> String {
    v.map_or("?".into(), |v| format!("{v:.0}"))
}

/// A record as Trunk Recorder words it, without the time and level.
pub fn line(r: &Record, f: &Format, color: bool) -> String {
    let c = |code: &'static str| if color { code } else { "" };
    let rst = c(RST);
    let mut s = String::new();
    if let Some(sys) = &r.system {
        s.push_str(&format!("[{}]\t", sys.label));
    }
    if let Some(call) = &r.call {
        s.push_str(&format!("{}{}C{rst}\tTG: {}\tFreq: {}\t", c(BLU), call.num, f.talkgroup(call, color), f.freq(call.freq_hz)));
    }
    match &r.body {
        Body::Text(t) => s.push_str(t),
        Body::Recording { kind, slot } => {
            s.push_str(&format!("{}Starting {kind} Recorder{rst}", c(GRN)));
            if let Some(slot) = slot {
                s.push_str(&format!("\tSlot: {slot}"));
            }
        }
        Body::NotRecording(why) => {
            let (tone, what) = match why {
                NotRecorded::UnknownTg => (YEL, "TG not in Talkgroup File"),
                NotRecorded::Ignored => (YEL, "TG marked Ignore"),
                NotRecorded::NotPicked => (YEL, "TG not among the system's Talkgroups"),
                NotRecorded::Encrypted => (RED, "ENCRYPTED"),
                NotRecorded::NoSource => (CYN, "no source covering Freq"),
                NotRecorded::NoRecorder => (YEL, "no recorder available"),
                NotRecorded::NoFrequency => (YEL, "no channel table for its band"),
                NotRecorded::NoDecoder => (YEL, "no decoder for its voice"),
                NotRecorded::DecoderFailed => (RED, "its channel's decoder failed"),
            };
            s.push_str(&format!("{}Not Recording: {what}{rst}", c(tone)));
        }
        Body::Concluded { length_s, signal_db, noise_db, snr_db, clean_pct, ended } => {
            s.push_str(&format!("{}Concluding Recorded Call{rst} - Call Length: {length_s:.1}s", c(YEL)));
            if signal_db.is_some() || noise_db.is_some() {
                s.push_str(&format!("\t Signal: {}dBFS\t Noise: {}dBFS\t SNR: {}dB", db(*signal_db), db(*noise_db), db(*snr_db)));
            }
            if let Some(p) = clean_pct {
                s.push_str(&format!("\t Clean voice: {p:.0}%"));
            }
            if let Some(e) = ended {
                s.push_str(&format!("\t Ended: {}", e.key()));
            }
        }
        Body::Dropped(why) => s.push_str(&format!("{}Call not saved{rst} - {}", c(CYN), why.says())),
        Body::ControlChannel { freq_hz } => s.push_str(&format!("Tuned control channel: {}", f.freq(*freq_hz))),
        Body::DecodeRate { freq_hz, per_s, count } => {
            if let Some(hz) = freq_hz {
                s.push_str(&format!("freq: {}\t", f.freq(*hz)));
            }
            s.push_str(&format!("Control Channel Message Decode Rate: {per_s:.1}/sec, count:  {count}"));
        }
        Body::State { elapsed_s, state } => s.push_str(&format!("Elapsed: {:>4.0} State: {}", elapsed_s, f.state(*state, color))),
    }
    s
}

/// The whole line, given the time as the logger writes it.
pub fn full_line(time: &str, r: &Record, f: &Format, color: bool) -> String {
    format!("[{time}] ({})   {}", r.level.name(), line(r, f, color))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call() -> CallTag {
        CallTag { num: 12, talkgroup: 3747, tag: "DCFD Disp".into(), encrypted: false, freq_hz: 857_987_500.0, ota: None }
    }

    #[test]
    fn a_span_in_its_own_unit() {
        assert_eq!([0, 119, 120, 7199, 7200].map(|s| span(Duration::from_secs(s))), ["0 s", "119 s", "2 min", "119 min", "2 h"]);
    }

    /// A call not saved says why, each reason in its own words.
    #[test]
    fn a_call_not_saved_says_why() {
        let f = Format::default();
        let says: Vec<String> = trunk_core::trunk::NotSaved::ALL
            .iter()
            .map(|&why| line(&Record { level: Level::Info, system: None, call: None, body: Body::Dropped(why) }, &f, false))
            .collect();
        assert_eq!(says[1], "Call not saved - shorter than the minimum");
        assert!(says[2].ends_with("encrypted") && says[5].contains("hiss"), "{says:?}");
        let mut distinct = says.clone();
        distinct.sort();
        distinct.dedup();
        assert_eq!(distinct.len(), says.len(), "{says:?}");
    }

    #[test]
    fn trunk_recorders_lines() {
        let f = Format::default();
        let r = Record { level: Level::Info, system: Some(LogSystem { label: "dcfd".into(), ..Default::default() }), call: Some(call()), body: Body::Recording { kind: "P25", slot: None } };
        assert_eq!(
            full_line("2026-10-02 14:03:07.123456", &r, &f, false),
            "[2026-10-02 14:03:07.123456] (info)   [dcfd]\t12C\tTG:       3747\tFreq: 857.987500 MHz\tStarting P25 Recorder"
        );
        assert!(line(&r, &f, true).contains("\x1b[34m12C\x1b[0m") && line(&r, &f, true).contains("\x1b[35m      3747\x1b[0m"));
        let f = Format { frequency: FrequencyFormat::Exp, talkgroup: TalkgroupFormat::IdTag, status_as_string: true };
        assert_eq!(line(&r, &f, false), "[dcfd]\t12C\tTG:       3747 (              DCFD Disp)\tFreq: 8.579875e+08\tStarting P25 Recorder");
        let f = Format { frequency: FrequencyFormat::Hz, talkgroup: TalkgroupFormat::TagId, status_as_string: false };
        let st = Record { body: Body::State { elapsed_s: 4.0, state: CallState::Monitoring(Some(NotRecorded::UnknownTg)) }, ..r.clone() };
        assert_eq!(line(&st, &f, false), "[dcfd]\t12C\tTG:               DCFD Disp (      3747)\tFreq: 857987500 Hz\tElapsed:    4 State: 0");
        let f = Format::default();
        assert_eq!(line(&st, &f, false).rsplit('\t').next(), Some("Elapsed:    4 State: Monitoring: UNKNOWN TG"));
        let done =
            Record { body: Body::Concluded { length_s: 8.46, signal_db: Some(-22.4), noise_db: Some(-51.9), snr_db: Some(29.5), clean_pct: Some(100.0), ended: Some(CallEnd::Terminator) }, ..r.clone() };
        assert!(
            line(&done, &f, false).ends_with("Concluding Recorded Call - Call Length: 8.5s\t Signal: -22dBFS\t Noise: -52dBFS\t SNR: 30dB\t Clean voice: 100%\t Ended: terminator")
        );
        assert_eq!(Level::parse("WARN"), Some(Level::Warning));
        // A conventional row filing the air's talkgroup under its own: both shown.
        let remapped = Record { call: Some(CallTag { talkgroup: 46012, ota: Some(1), ..call() }), ..r.clone() };
        assert_eq!(line(&remapped, &f, false), "[dcfd]\t12C\tTG:      46012 (air 1)\tFreq: 857.987500 MHz\tStarting P25 Recorder");
        let same = Record { call: Some(CallTag { ota: Some(3747), ..call() }), ..r };
        assert!(line(&same, &f, false).contains("TG:       3747\t"), "the same number isn't repeated");
    }
}
