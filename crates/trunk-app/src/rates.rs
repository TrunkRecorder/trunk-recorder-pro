//! The sample rates a source may run at: its kind's ([`SourceInfo::rates`]: what Setup offers and
//! advice tries), narrowed to what its radio said when it was opened
//! ([`Rates`]). One account of it for Setup, the radios and advice.

use crate::config::SourceInfo;

/// The sample rates a radio runs at, as it said when opened.
#[derive(Clone, Debug, PartialEq)]
pub enum Rates {
    /// Only these (an Airspy's), widest first.
    List(Vec<u32>),
    /// Any from `min` to `max` (a bladeRF's).
    Range { min: f64, max: f64 },
}

impl Rates {
    pub fn allows(&self, hz: f64) -> bool {
        match self {
            Rates::List(v) => v.iter().any(|&r| (r as f64 - hz).abs() < 1.0),
            Rates::Range { min, max } => hz >= *min - 1.0 && hz <= *max + 1.0,
        }
    }

    /// `hz` if it runs at it, else the nearest it does: its first rate, or the end of its range.
    pub fn nearest(&self, hz: f64) -> f64 {
        match self {
            _ if self.allows(hz) => hz,
            Rates::List(v) => v.first().map_or(hz, |&r| r as f64),
            Rates::Range { min, max } => hz.clamp(*min, *max),
        }
    }

    /// What a found radio's JSON says it runs at (`rates`, or `rateRange`), when it said.
    pub fn from_found(found: &serde_json::Value) -> Option<Rates> {
        let hz = |v: &serde_json::Value| v.as_array().map(|a| a.iter().filter_map(|r| r.as_f64()).collect::<Vec<f64>>()).unwrap_or_default();
        match (hz(&found["rates"]), hz(&found["rateRange"])) {
            (list, _) if !list.is_empty() => Some(Rates::List(list.iter().map(|&r| r as u32).collect())),
            (_, range) if range.len() == 2 => Some(Rates::Range { min: range[0], max: range[1] }),
            _ => None,
        }
    }
}

impl std::fmt::Display for Rates {
    /// "10 / 2.5 / 0.625" or "0.52–61.44" (MSPS: to the kHz, the zeros that mean nothing left off).
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let msps = |hz: f64| (hz / 1e3).round() / 1000.0;
        match self {
            Rates::List(v) => write!(f, "{}", v.iter().map(|&r| format!("{}", msps(r as f64))).collect::<Vec<_>>().join(" / ")),
            Rates::Range { min, max } => write!(f, "{}–{}", msps(*min), msps(*max)),
        }
    }
}

/// The rates a source of kind `kind` may run at: what its radio said
/// (`found`: its list, or its kind's ([`SourceInfo::rates`]) within its range), else its kind's.
pub fn offered(kind: &SourceInfo, found: Option<&Rates>) -> Vec<u32> {
    match found {
        Some(Rates::List(v)) => v.clone(),
        Some(r) => kind.rates.iter().copied().filter(|&hz| r.allows(hz as f64)).collect(),
        None => kind.rates.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn what_a_source_may_run_at() {
        let r2 = Rates::from_found(&json!({ "rates": [10_000_000, 2_500_000] })).unwrap();
        let blade = Rates::from_found(&json!({ "rateRange": [520_834.0, 61_440_000.0] })).unwrap();
        assert_eq!(Rates::from_found(&json!({})), None);
        assert_eq!((r2.nearest(6e6), r2.nearest(2.5e6), blade.nearest(80e6)), (10e6, 2.5e6, 61.44e6));
        assert_eq!(offered(&SourceInfo::AIRSPY, Some(&r2)), [10_000_000, 2_500_000], "the radio's own list");
        assert_eq!(offered(&SourceInfo::BLADERF, Some(&Rates::Range { min: 1e6, max: 5e6 })), [2_400_000, 4_000_000, 5_000_000], "its kind's, within its range");
        assert_eq!(offered(&SourceInfo::RTLSDR, None)[0], 2_400_000, "the usual first");
        assert_eq!((r2.to_string(), blade.to_string()), ("10 / 2.5".to_string(), "0.521–61.44".to_string()));
        // To the kHz, the zeros that mean nothing left off: an RTL-SDR's 2.048, a SpyServer's halvings.
        let fine = Rates::List(vec![2_048_000, 2_500_000, 1_250_000, 625_000, 312_500, 156_250, 768_000]);
        assert_eq!(fine.to_string(), "2.048 / 2.5 / 1.25 / 0.625 / 0.313 / 0.156 / 0.768");
    }
}
