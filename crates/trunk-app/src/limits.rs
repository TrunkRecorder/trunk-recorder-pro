//! The config's number ranges: the one table of them. `web/src/limits.gen.ts` is written from it
//! (`TRP_WRITE=1 cargo test -p trunk-app the_webs_limits_are_these`): Setup holds what's typed to it,
//! and `npm run schema` puts each range in `docs/api/protocol.schema.json` (served at `/api/schema`) as
//! `minimum` / `maximum`.
//!
//! A config that comes in with a value outside its range (edited by hand, sent by a client of the API)
//! is held to it there, once ([`crate::config::Config::hold_to_limits`]): it runs, is shown and is next
//! saved with the nearest end of the range, and the log says so.

use std::fmt;

/// A setting's range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limit {
    /// The setting, by its type and path in protocol.ts (`Recording.m4a.bitrateKbps`): how
    /// `limits.gen.ts` and the schema name it.
    pub at: &'static str,
    pub min: f64,
    pub max: f64,
}

/// A kind of number a setting is: what a [`Limit`] holds.
pub trait Number: Copy + fmt::Display {
    fn to_f64(self) -> f64;
    fn from_f64(v: f64) -> Self;
}

macro_rules! number {
    ($($t:ty),*) => {
        $(
            impl Number for $t {
                fn to_f64(self) -> f64 {
                    self as f64
                }
                fn from_f64(v: f64) -> Self {
                    v as $t
                }
            }
        )*
    };
}

number!(f64, u32, usize);

impl Limit {
    const fn new(at: &'static str, min: f64, max: f64) -> Limit {
        Limit { at, min, max }
    }

    /// The setting's key in its type (`m4a.bitrateKbps`): [`Limit::at`] but the type.
    pub fn key(&self) -> &'static str {
        self.at.split_once('.').map_or(self.at, |(_, k)| k)
    }

    pub fn contains<T: Number>(&self, v: T) -> bool {
        (self.min..=self.max).contains(&v.to_f64())
    }

    /// `v` as the setting's kind of number, if it's one (whole, for a whole number) and in the range.
    pub fn read<T: Number>(&self, v: f64) -> Option<T> {
        let t = T::from_f64(v);
        (self.contains(v) && t.to_f64() == v).then_some(t)
    }

    /// `v` held to the range.
    pub fn clamp<T: Number>(&self, v: T) -> T {
        T::from_f64(v.to_f64().clamp(self.min, self.max))
    }

    /// Holds `v` (when there is one) to the range, in place. When it was outside, what was done, the
    /// setting named `whose` then its key: "recording.maxRecorders 300 is outside 1–256: 256 is used".
    pub fn hold<'a, T: Number + 'a>(&self, whose: &str, v: impl Into<Option<&'a mut T>>) -> Option<String> {
        let v = v.into()?;
        if self.contains(*v) {
            return None;
        }
        let was = *v;
        *v = self.clamp(was);
        Some(format!("{whose}{} {was} is outside {self}: {} is used", self.key(), *v))
    }
}

/// "1–256".
impl fmt::Display for Limit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}–{}", self.min, self.max)
    }
}

pub const CALL_TIMEOUT_S: Limit = Limit::new("Recording.callTimeoutS", 1.0, 30.0);
pub const MIN_CALL_S: Limit = Limit::new("Recording.minCallS", 0.0, 60.0);
pub const MAX_CALL_S: Limit = Limit::new("Recording.maxCallS", 0.0, 3600.0);
pub const MIN_TRANSMISSION_S: Limit = Limit::new("Recording.minTransmissionS", 0.0, 10.0);
pub const DIGITAL_LEVEL_DB: Limit = Limit::new("Recording.digitalLevelDb", -20.0, 20.0);
pub const ANALOG_LEVEL_DB: Limit = Limit::new("Recording.analogLevelDb", -20.0, 20.0);
pub const TONE_STEADY_DB: Limit = Limit::new("Recording.toneSteadyDb", 6.0, 20.0);
pub const QUIET_DB: Limit = Limit::new("Recording.quietDb", 0.0, 40.0);
pub const PREROLL_S: Limit = Limit::new("Recording.prerollS", 0.0, 3.0);
pub const MAX_RECORDERS: Limit = Limit::new("Recording.maxRecorders", 1.0, 256.0);
pub const M4A_BITRATE_KBPS: Limit = Limit::new("Recording.m4a.bitrateKbps", 8.0, 320.0);
pub const RAM_SPOOL_MB: Limit = Limit::new("Recording.ramSpool.sizeMb", 16.0, 8192.0);
pub const SQUELCH_DB: Limit = Limit::new("Conventional.squelchDb", 3.0, 40.0);
pub const CHANNEL_SQUELCH_DB: Limit = Limit::new("Channel.squelchDb", 3.0, 40.0);
pub const BANDWIDTH_KHZ: Limit = Limit::new("Channel.bandwidthKhz", 4.0, 20.0);
pub const DENOISE_DB: Limit = Limit::new("Recording.denoiseDb", 0.0, 30.0);
pub const CHANNEL_DENOISE_DB: Limit = Limit::new("Channel.denoiseDb", 0.0, 30.0);
pub const AM_LOW_CUT_HZ: Limit = Limit::new("Demod.amLowCutHz", 0.0, 600.0);
pub const SQUELCH_OPEN_MS: Limit = Limit::new("Demod.squelchOpenMs", 0.0, 500.0);
pub const SQUELCH_HANG_MS: Limit = Limit::new("Demod.squelchHangMs", 0.0, 1000.0);
pub const COMMIT_SECONDS: Limit = Limit::new("StorageSettings.commitSeconds", 10.0, 3600.0);

/// Every range: the web's table is written from it.
pub const ALL: [Limit; 21] = [
    CALL_TIMEOUT_S,
    MIN_CALL_S,
    MAX_CALL_S,
    MIN_TRANSMISSION_S,
    DIGITAL_LEVEL_DB,
    ANALOG_LEVEL_DB,
    TONE_STEADY_DB,
    QUIET_DB,
    PREROLL_S,
    MAX_RECORDERS,
    M4A_BITRATE_KBPS,
    RAM_SPOOL_MB,
    SQUELCH_DB,
    CHANNEL_SQUELCH_DB,
    BANDWIDTH_KHZ,
    DENOISE_DB,
    CHANNEL_DENOISE_DB,
    AM_LOW_CUT_HZ,
    SQUELCH_OPEN_MS,
    SQUELCH_HANG_MS,
    COMMIT_SECONDS,
];

/// The web's table of ranges (`web/src/limits.gen.ts`), from [`ALL`].
#[cfg(test)]
fn limits_ts() -> String {
    let mut ts = String::from("// Written from the recorder's table (trunk-app limits.rs, ALL): don't edit.\n// `TRP_WRITE=1 cargo test -p trunk-app the_webs_limits_are_these` writes it again.\n\n/** The config's number ranges, [min, max], by type and path in protocol.ts: Setup holds what's typed to them, and `npm run schema` puts them in the schema. */\nexport const LIMITS = {\n");
    for l in ALL {
        ts += &format!("  \"{}\": [{}, {}],\n", l.at, l.min, l.max);
    }
    ts += "} as const;\n";
    ts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_webs_limits_are_these() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/src/limits.gen.ts");
        let ts = limits_ts();
        if std::env::var_os("TRP_WRITE").is_some() {
            std::fs::write(&path, &ts).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), ts, "web/src/limits.gen.ts is out of date: TRP_WRITE=1 cargo test -p trunk-app the_webs_limits_are_these");
    }

    /// A value is held to its range in place, whatever kind of number it is, and the line says what was done.
    #[test]
    fn a_limit_holds_a_value_and_says_so() {
        let mut n = 300_usize;
        assert_eq!(MAX_RECORDERS.hold("recording.", &mut n).as_deref(), Some("recording.maxRecorders 300 is outside 1–256: 256 is used"));
        assert_eq!(n, 256);
        assert_eq!(MAX_RECORDERS.hold("recording.", &mut n), None, "in range: nothing");
        let mut db = Some(-30.0);
        assert_eq!(DIGITAL_LEVEL_DB.hold("fire: recording.", db.as_mut()).as_deref(), Some("fire: recording.digitalLevelDb -30 is outside -20–20: -20 is used"));
        assert_eq!(db, Some(-20.0));
        let mut none: Option<f64> = None;
        assert_eq!(DIGITAL_LEVEL_DB.hold("", none.as_mut()), None, "none given: nothing");
        assert_eq!((M4A_BITRATE_KBPS.key(), M4A_BITRATE_KBPS.to_string()), ("m4a.bitrateKbps", "8–320".to_string()));
        assert_eq!(COMMIT_SECONDS.clamp(5_u32), 10);
        assert_eq!([4.0, 0.0, 4.5, 31.0].map(|v| DENOISE_DB.read::<u32>(v)), [Some(4), Some(0), None, None]);
        assert_eq!(BANDWIDTH_KHZ.read(12.5), Some(12.5_f64));
    }
}
