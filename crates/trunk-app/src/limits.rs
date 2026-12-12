//! The config's number ranges, in one table: the same as `web/src/protocol.ts`'s `@minimum` /
//! `@maximum`, which `npm run schema` puts in `docs/api/protocol.schema.json` (served at `/api/schema`)
//! and `web/src/limits.gen.ts` (what Setup holds a typed value to). trunk-pro's protocol tests check
//! that the two agree, so a range is changed in both or the tests fail.
//!
//! A value outside its range (a config edited by hand, a client of the API) is used as the nearest
//! end of it ([`Limit::clamp`]), and [`crate::config::Config::outside_limits`] says so when the config
//! is read or changed. The demod settings and a channel's bandwidth are refused instead, as before
//! ([`crate::config::Config::problem`]).

/// A setting's range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limit {
    /// Where protocol.ts has it: its type and path, as `limits.gen.ts` names it (`Recording.m4a.bitrateKbps`).
    pub at: &'static str,
    pub min: f64,
    pub max: f64,
}

impl Limit {
    const fn new(at: &'static str, min: f64, max: f64) -> Limit {
        Limit { at, min, max }
    }

    pub fn contains(&self, v: f64) -> bool {
        (self.min..=self.max).contains(&v)
    }

    /// `v` held to the range.
    pub fn clamp(&self, v: f64) -> f64 {
        v.clamp(self.min, self.max)
    }

    /// `v` held to the range, for a whole-number setting.
    pub fn clamp_u32(&self, v: u32) -> u32 {
        self.clamp(f64::from(v)) as u32
    }
}

pub const CALL_TIMEOUT_S: Limit = Limit::new("Recording.callTimeoutS", 1.0, 30.0);
pub const MIN_CALL_S: Limit = Limit::new("Recording.minCallS", 0.0, 60.0);
pub const MAX_CALL_S: Limit = Limit::new("Recording.maxCallS", 0.0, 3600.0);
pub const MIN_TRANSMISSION_S: Limit = Limit::new("Recording.minTransmissionS", 0.0, 10.0);
pub const DIGITAL_LEVEL_DB: Limit = Limit::new("Recording.digitalLevelDb", -20.0, 20.0);
pub const ANALOG_LEVEL_DB: Limit = Limit::new("Recording.analogLevelDb", -20.0, 20.0);
pub const TONE_STEADY_DB: Limit = Limit::new("Recording.toneSteadyDb", 6.0, 20.0);
pub const PREROLL_S: Limit = Limit::new("Recording.prerollS", 0.0, 3.0);
pub const MAX_RECORDERS: Limit = Limit::new("Recording.maxRecorders", 1.0, 64.0);
pub const M4A_BITRATE_KBPS: Limit = Limit::new("Recording.m4a.bitrateKbps", 8.0, 320.0);
pub const RAM_SPOOL_MB: Limit = Limit::new("Recording.ramSpool.sizeMb", 16.0, 8192.0);
pub const SQUELCH_DB: Limit = Limit::new("Conventional.squelchDb", 3.0, 40.0);
pub const CHANNEL_SQUELCH_DB: Limit = Limit::new("Channel.squelchDb", 3.0, 40.0);
pub const BANDWIDTH_KHZ: Limit = Limit::new("Channel.bandwidthKhz", 4.0, 20.0);
pub const AM_LOW_CUT_HZ: Limit = Limit::new("Demod.amLowCutHz", 0.0, 600.0);
pub const SQUELCH_OPEN_MS: Limit = Limit::new("Demod.squelchOpenMs", 0.0, 500.0);
pub const SQUELCH_HANG_MS: Limit = Limit::new("Demod.squelchHangMs", 0.0, 1000.0);
pub const COMMIT_SECONDS: Limit = Limit::new("StorageSettings.commitSeconds", 10.0, 3600.0);

/// Every range, for the protocol tests.
pub const ALL: [Limit; 18] = [
    CALL_TIMEOUT_S,
    MIN_CALL_S,
    MAX_CALL_S,
    MIN_TRANSMISSION_S,
    DIGITAL_LEVEL_DB,
    ANALOG_LEVEL_DB,
    TONE_STEADY_DB,
    PREROLL_S,
    MAX_RECORDERS,
    M4A_BITRATE_KBPS,
    RAM_SPOOL_MB,
    SQUELCH_DB,
    CHANNEL_SQUELCH_DB,
    BANDWIDTH_KHZ,
    AM_LOW_CUT_HZ,
    SQUELCH_OPEN_MS,
    SQUELCH_HANG_MS,
    COMMIT_SECONDS,
];
