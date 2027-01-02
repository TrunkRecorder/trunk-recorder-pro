//! FCC license lookups: who is licensed on some frequencies near a location,
//! from the trunkrecorder.pro API (`POST /api/v1/fcc/identify`). For the
//! survey's signals, or a system already set up. Only when the user asks,
//! with the location they gave; the platform makes the request.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use trunk_core::identify::Kind;

use crate::config::fcc_hz;
use crate::found::Reading;

/// At most this many frequencies in one lookup (the API's limit).
pub const MAX_SIGNALS: usize = 64;
/// The farthest a lookup reaches (the API's limit), m.
pub const MAX_RADIUS_M: f64 = 150_000.0;

/// A frequency to look up, and how wide the signal on it is (Hz).
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Signal {
    pub freq_hz: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_hz: Option<f64>,
}

/// An unidentified signal weaker than this, dB, isn't asked about.
const ASKED_DB: f64 = 10.0;

/// As it is asked about: its width within what the API takes.
fn width(hz: f64) -> f64 {
    hz.clamp(6_250.0, 25_000.0)
}

/// The first of each license key's ([`fcc_hz`]), at most [`MAX_SIGNALS`].
fn each_once(signals: impl IntoIterator<Item = Signal>) -> Vec<Signal> {
    let mut out: Vec<Signal> = Vec::new();
    for s in signals {
        if s.freq_hz > 0.0 && out.len() < MAX_SIGNALS && !out.iter().any(|x| fcc_hz(x.freq_hz) == fcc_hz(s.freq_hz)) {
            out.push(s);
        }
    }
    out
}

/// What to look up for signals `found`: the monitored system's control channels first (`controls`: the ones that
/// name it), then the signals, identified ones first, the strongest first (not the weak unknown ones).
pub fn of_signals(controls: &[f64], found: impl IntoIterator<Item = Reading>) -> Vec<Signal> {
    let mut found: Vec<Reading> = found.into_iter().filter(|r| r.kind != Kind::Other || r.snr_db >= ASKED_DB).collect();
    found.sort_by(|a, b| (a.kind == Kind::Other).cmp(&(b.kind == Kind::Other)).then(b.snr_db.total_cmp(&a.snr_db)));
    let controls = controls.iter().map(|&freq_hz| Signal { freq_hz, width_hz: None });
    each_once(controls.chain(found.iter().map(|r| Signal { freq_hz: r.freq_hz, width_hz: Some(width(r.width_hz)) })))
}

/// The API's request body: the frequencies on the 6.25 kHz raster, each
/// once, at most [`MAX_SIGNALS`]; an error (for the user) when there is
/// nothing to ask or the location isn't one.
pub fn request(lat: f64, lon: f64, radius_m: f64, signals: &[Signal]) -> Result<Value, String> {
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return Err("That location isn't a latitude and longitude.".into());
    }
    let signals: Vec<Value> = each_once(signals.iter().copied()).iter().map(|s| json!({ "freqHz": fcc_hz(s.freq_hz), "widthHz": width(s.width_hz.unwrap_or(12_500.0)) })).collect();
    if signals.is_empty() {
        return Err("No frequencies to look up.".into());
    }
    Ok(json!({ "lat": lat, "lon": lon, "radiusM": radius_m.clamp(1_000.0, MAX_RADIUS_M), "signals": signals }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_on_the_raster_each_once_and_bounded() {
        let s = |f: f64| Signal { freq_hz: f, width_hz: None };
        let r = request(38.9, -77.03, 500_000.0, &[s(857_987_000.0), s(857_987_600.0), s(489_087_500.0)]).unwrap();
        assert_eq!(r["radiusM"], 150_000.0);
        assert_eq!(r["signals"], json!([{ "freqHz": 857_987_500.0, "widthHz": 12_500.0 }, { "freqHz": 489_087_500.0, "widthHz": 12_500.0 }]));
        let many: Vec<Signal> = (0..100).map(|i| s(851e6 + i as f64 * 12_500.0)).collect();
        assert_eq!(request(38.9, -77.03, 50_000.0, &many).unwrap()["signals"].as_array().unwrap().len(), MAX_SIGNALS);
        assert!(request(95.0, 0.0, 50_000.0, &[s(851e6)]).is_err());
        assert!(request(38.9, -77.03, 50_000.0, &[]).unwrap_err().contains("No frequencies"));
    }
}
