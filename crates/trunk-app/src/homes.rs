//! Which conventional system a channel belongs in: one the radios can record with the channel in it. The
//! interface adds what's found on the air by it, and moves channels between systems; Start tells by it a system that
//! is to be split from one that only needs a radio moved ([`Config::problem`]). (A trunked site's is
//! [`crate::sites::home_of`].)

use crate::config::{Channel, Config, Conventional};
use crate::place::{coverage, place_sources, Placing, Targets};

impl Config {
    /// What of conventional system `v`, with `more` channels in it, the radios can't receive however they are tuned
    /// (a centre typed in moves within its band; a capture file's stays), nothing else being recorded, Hz. Empty: they
    /// can record it whole, or there's no radio yet to tell by. Channels switched off aren't asked of them.
    pub fn channels_missed(&self, v: &Conventional, more: &[Channel]) -> Vec<f64> {
        let sources: Vec<Placing> = self.sources.iter().map(|s| if s.kind.info().radio { s.placing().released() } else { s.placing() }).collect();
        if self.sources.iter().all(|s| s.audio()) {
            return Vec::new();
        }
        let t = Targets { groups: self.channel_groups(v.channels.iter().chain(more)) };
        coverage(&sources, &place_sources(&sources, &t), &t).groups.into_iter().flat_map(|g| g.need_missed).collect()
    }

    /// Whether `channels` fit in conventional system `k`: they put nothing out of the radios' reach that wasn't
    /// already ([`Config::channels_missed`]; one too wide as it is still takes what's near the most of it).
    pub fn channels_fit(&self, k: usize, channels: &[Channel]) -> bool {
        let had = self.channels_missed(&self.conventional[k], &[]);
        self.channels_missed(&self.conventional[k], channels).iter().all(|hz| had.contains(hz))
    }

    /// The conventional system, by place, that `channels` go in: of those they fit ([`Config::channels_fit`]), the one with a channel nearest them; one with no channels yet, after the others.
    /// None: a new one. Not one read from a channel file (the file is its list), nor `from`, the one they leave.
    pub fn channel_home(&self, channels: &[Channel], from: Option<usize>) -> Option<usize> {
        let away = |v: &Conventional| {
            let hz = |c: &&Channel| c.freq_hz > 0.0;
            channels.iter().filter(hz).flat_map(|a| v.channels.iter().filter(hz).map(|b| (a.freq_hz - b.freq_hz).abs())).fold(f64::INFINITY, f64::min)
        };
        let mut near: Vec<(f64, usize)> = self.conventional.iter().enumerate().filter(|(k, v)| Some(*k) != from && v.channel_file.trim().is_empty()).map(|(k, v)| (away(v), k)).collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        near.into_iter().map(|(_, k)| k).find(|&k| self.channels_fit(k, channels))
    }

    /// Whether conventional system `k` can be recorded beside everything else that's on, the radios as they are set:
    /// switched on, it leaves no more out of their reach than there was. (With no radio yet: yes.)
    pub fn records_beside(&self, k: usize) -> bool {
        let unmet = |on: bool| {
            let mut c = self.clone();
            c.conventional[k].enabled = on;
            c.placed().1.unmet()
        };
        self.sources.iter().all(|s| s.audio()) || unmet(true) <= unmet(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const AIRSPY: f64 = 6e6;

    fn config(centers: &[f64], conventional: Value) -> Config {
        let sources: Vec<Value> = centers.iter().enumerate().map(|(i, c)| json!({ "id": i + 1, "type": "airspy", "serial": format!("{i}"), "rateHz": AIRSPY, "centerHz": c })).collect();
        Config::from_json(&json!({ "sources": sources, "conventional": conventional }).to_string()).unwrap()
    }
    fn rows(mhz: &[f64]) -> Vec<Channel> {
        serde_json::from_value(mhz.iter().map(|m| json!({ "freqHz": m * 1e6 })).collect()).unwrap()
    }
    fn system(name: &str, mhz: &[f64]) -> Value {
        json!({ "shortName": name, "channels": rows(mhz) })
    }

    /// Two bands, one radio (issue #490): each channel goes in its band's system, and in a new one while there is none.
    #[test]
    fn a_channel_goes_where_the_radios_can_record_it() {
        let both = json!([system("low", &[442.1, 443.5]), system("high", &[450.5])]);
        let home = |c: &Config, mhz: f64| c.channel_home(&rows(&[mhz]), None);
        let c = config(&[0.0], both.clone());
        assert_eq!([441.0, 452.5, 155.0].map(|m| home(&c, m)), [Some(0), Some(1), None]);
        assert_eq!(home(&config(&[0.0], json!([system("low", &[442.1])])), 452.5), None, "the only one there is, but too far");
        // A centre typed in can be typed again, in the band its antenna is for.
        let set = config(&[442.5e6], json!([system("low", &[442.1]), system("vhf", &[155.1])]));
        assert_eq!([446.0, 155.2].map(|m| home(&set, m)), [Some(0), None]);
        // Two radios take both bands in one system; no radio yet, nothing to tell by.
        assert_eq!(home(&config(&[0.0, 0.0], json!([system("low", &[442.1])])), 452.5), Some(0));
        assert_eq!(home(&config(&[], json!([system("low", &[442.1])])), 452.5), Some(0));
        // Never the system they leave; an empty one after those with channels near.
        assert_eq!(c.channel_home(&rows(&[442.1]), Some(0)), None);
        assert_eq!(home(&config(&[0.0], json!([system("empty", &[]), system("low", &[442.1])])), 443.0), Some(1));
        assert_eq!(home(&config(&[0.0], json!([system("empty", &[]), system("low", &[442.1])])), 155.0), Some(0));
        // One mixed already still takes what's near the most of it: only what's far starts another.
        let mixed = config(&[0.0], json!([system("conv", &[442.1, 443.5, 444.0, 450.5])]));
        assert_eq!([441.5, 452.5].map(|m| home(&mixed, m)), [Some(0), None]);
        // One read from a file takes none here.
        let mut file = config(&[0.0], both);
        file.conventional[0].channel_file = "x.csv".into();
        assert_eq!(home(&file, 441.0), None);
    }

    /// What doesn't fit of a list already mixed: the lesser part of it. Rows off aren't in the way.
    #[test]
    fn what_a_system_is_too_wide_by() {
        let mut c = config(&[0.0], json!([system("conv", &[442.1, 443.5, 444.0, 450.5, 452.5])]));
        assert_eq!(c.channels_missed(&c.conventional[0], &[]), [450.5e6, 452.5e6]);
        c.conventional[0].channels.iter_mut().filter(|r| r.freq_hz > 450e6).for_each(|r| r.enabled = false);
        assert_eq!(c.channels_missed(&c.conventional[0], &[]), [] as [f64; 0]);
    }

    /// Beside what's on, a second band is one too many for one radio, and fine for two.
    #[test]
    fn a_system_records_beside_the_others_while_the_radios_reach_it() {
        let both = json!([system("low", &[442.1]), system("high", &[450.5])]);
        let mut c = config(&[0.0], both.clone());
        assert!(!c.records_beside(1));
        c.conventional[0].enabled = false;
        assert!(c.records_beside(1));
        assert!(config(&[0.0, 0.0], both.clone()).records_beside(1));
        assert!(config(&[], both).records_beside(1));
    }

    /// Start names the system and says what would help: split it, or switch another off.
    #[test]
    fn start_says_whose_channels_are_out_of_reach_and_what_helps() {
        let wide = config(&[0.0], json!([system("conv", &[442.1, 443.5, 450.5])])).problem().unwrap();
        assert!(wide.starts_with("conv: channels outside") && wide.contains("450.50000 MHz") && wide.contains("move some to another system"), "{wide}");
        let mut c = config(&[0.0], json!([system("low", &[442.1, 443.5]), system("high", &[450.5])]));
        let two = c.problem().unwrap();
        assert!(two.starts_with("high: channels outside") && two.contains("turn off Record for another system"), "{two}");
        c.conventional[0].enabled = false;
        assert_eq!(c.problem(), None);
        c.sources[0].center_hz = 442.5e6;
        let moved = c.problem().unwrap();
        assert!(moved.contains("move a center frequency") && moved.contains("Suggested settings reach it") && !moved.contains("another system"), "{moved}");
    }
}
