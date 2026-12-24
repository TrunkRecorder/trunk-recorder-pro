//! An EDACS site, watched whole: every frequency it may use at once (its
//! control channels and its channel list), so the control channel is found
//! wherever it is, and the channel list is checked — and learned — from the
//! air.
//!
//! Each carrier runs the control channel receiver and a carrier detector.
//! The one whose frames keep coming is the control channel; only its
//! messages are followed. When it assigns a call a channel (an LCN), the
//! carrier that comes up just then is that channel: after a few calls agree,
//! the LCN is that frequency, whatever the list said. A system being moved
//! to another (frequencies taken away, channels renumbered) stays followed.
//!
//! ```text
//! carrier IQ ─┬─ 9600 baud 2FSK → framer → (the control channel's) → Parser → Message
//!             └─ power → keyed / not, and when it keyed ─┐
//! Parser: "LCN 4 assigned at t" ─────────────────────────┴─→ votes → LCN 4 = 860.11250 MHz
//! ```

use std::collections::BTreeMap;
use crate::mhz;

use num_complex::Complex32;

use super::framer::Framer;
use super::parser::{EdacsConfig, Parser};
use crate::smartnet::{Bit, Fsk2};
use crate::trunk::message::{table_from_str, table_to_string, Votes};
use crate::trunk::Message;

/// A carrier keyed this long after (or before) an assignment is its channel.
const ONSET_BEFORE_S: f64 = 0.3;
const ONSET_AFTER_S: f64 = 1.0;
/// An assignment is judged this long after it was heard (the carriers have caught up).
const JUDGE_AFTER_S: f64 = 1.5;
/// Votes an LCN needs for a frequency, and how far ahead of any other
/// (a call keying several carriers at once gives each a share).
const LEARN_VOTES: f32 = 3.0;
/// Carrier power above the floor that keys it / unkeys it.
const KEY_RATIO: f32 = 10.0;
const UNKEY_RATIO: f32 = 4.0;
/// Frames in a row a carrier needs to be taken for the control channel.
const CC_RUN: u32 = 5;
/// The control channel heard nothing for this long: another may take over.
const CC_LOST_S: f64 = 1.5;
/// Same frequency, Hz.
const SAME_HZ: u64 = 1000;

/// The first line of an EA site's learned table.
const EXTENDED: &str = "extended";

struct Carrier {
    hz: u64,
    rx: Fsk2,
    /// The rate its receiver was made for.
    rate: f64,
    framer: Framer,
    bits: Vec<Bit>,
    /// Power: the floor (slowly following the quietest), keyed or not, and when it last keyed.
    floor: f32,
    keyed: bool,
    keyed_at: Option<f64>,
    unkeyed_at: f64,
    /// The last time a frame decoded here.
    good_at: f64,
    /// Its air time now.
    t: f64,
}

pub struct Site {
    pub parser: Parser,
    carriers: Vec<Carrier>,
    /// The carrier the control channel is on.
    cc: Option<usize>,
    /// Assignments waiting to be judged: (LCN, when).
    pending: Vec<(u8, f64)>,
    /// (LCN, frequency) → its share of the assignments it keyed for.
    votes: Votes<u8, u64>,
    /// The channel list as configured, and what the air taught.
    configured: BTreeMap<u8, u64>,
    learned: BTreeMap<u8, u64>,
    notes: Vec<(bool, String)>,
}

impl Site {
    /// `carriers`: every frequency the site may use, Hz.
    pub fn new(cfg: EdacsConfig, carriers: &[u64], rate: f64) -> Self {
        let mut hz: Vec<u64> = carriers.to_vec();
        hz.extend(cfg.lcns.values().copied());
        hz.sort_unstable();
        hz.dedup_by(|a, b| a.abs_diff(*b) < SAME_HZ);
        let configured = cfg.lcns.clone();
        Site {
            parser: Parser::new(cfg),
            carriers: hz
                .into_iter()
                .map(|hz| Carrier { hz, rx: super::receiver(rate), rate, framer: Framer::new(), bits: Vec::new(), floor: f32::MAX, keyed: false, keyed_at: None, unkeyed_at: 0.0, good_at: f64::NEG_INFINITY, t: 0.0 })
                .collect(),
            cc: None,
            pending: Vec::new(),
            votes: Votes::new(LEARN_VOTES),
            configured,
            learned: BTreeMap::new(),
            notes: Vec::new(),
        }
    }

    /// The frequencies watched, Hz.
    pub fn carriers(&self) -> Vec<f64> {
        self.carriers.iter().map(|c| c.hz as f64).collect()
    }

    /// The control channel's frequency, while it is heard: found, and
    /// nothing lost for [`CC_LOST_S`] (as DMR's and NXDN's hold theirs).
    pub fn control_hz(&self) -> Option<u64> {
        let now = self.now();
        self.cc.filter(|&i| now - self.carriers[i].good_at <= CC_LOST_S).map(|i| self.carriers[i].hz)
    }

    /// The control channel's frequency once found, heard lately or not
    /// (never a voice channel's).
    fn found_hz(&self) -> Option<u64> {
        self.cc.map(|i| self.carriers[i].hz)
    }

    /// The air time its carriers have reached.
    fn now(&self) -> f64 {
        self.carriers.iter().map(|c| c.t).fold(f64::NEG_INFINITY, f64::max)
    }

    pub fn counts(&self) -> (u64, u64) {
        self.cc.map_or((0, 0), |i| (self.carriers[i].framer.good, self.carriers[i].framer.bad))
    }

    pub fn offset_hz(&self) -> Option<f32> {
        self.cc.map(|i| self.carriers[i].rx.offset_hz())
    }

    pub fn take_notes(&mut self) -> Vec<(bool, String)> {
        let mut n = std::mem::take(&mut self.notes);
        n.extend(self.parser.take_notes());
        n
    }

    /// IQ of carrier `i` at `rate`, whose first sample was at air time `t0`
    /// (the receiver counts samples from it).
    pub fn push(&mut self, i: usize, iq: &[Complex32], t0: f64, rate: f64, out: &mut Vec<Message>) {
        let Some(c) = self.carriers.get_mut(i) else { return };
        if c.rate != rate {
            // On a source of another rate than the site was made for.
            (c.rx, c.rate) = (super::receiver(rate), rate);
        }
        // Carrier power over this block.
        if !iq.is_empty() {
            let p = iq.iter().map(|x| x.norm_sqr()).sum::<f32>() / iq.len() as f32;
            let start = c.t;
            c.floor = if p < c.floor { p } else { c.floor * 1.0005 }.max(1e-20);
            if !c.keyed && p > c.floor * KEY_RATIO {
                c.keyed = true;
                c.keyed_at = Some(start);
            } else if c.keyed && p < c.floor * UNKEY_RATIO {
                c.keyed = false;
                c.unkeyed_at = start;
            }
        }
        c.bits.clear();
        c.rx.push(iq, &mut c.bits);
        let mut frames = Vec::new();
        for b in &c.bits {
            let t = t0 + b.sample / rate;
            if let Some(f) = c.framer.push(b.soft, t) {
                frames.push(f);
            }
        }
        if let Some(f) = frames.iter().rev().find(|f| f.msgs.iter().any(|m| m.is_some())) {
            c.good_at = f.t;
        }
        c.t = t0 + c.rx.samples() as f64 / rate;
        // The control channel: the carrier whose frames keep coming.
        let now = c.t;
        let lost = self.cc.is_none_or(|k| now - self.carriers[k].good_at > CC_LOST_S);
        if lost && self.cc != Some(i) && self.carriers[i].framer.sync.run >= CC_RUN && now - self.carriers[i].good_at < 0.5 {
            let was = self.cc.map(|k| self.carriers[k].hz);
            self.cc = Some(i);
            let hz = self.carriers[i].hz;
            self.parser.cc_hz = Some(hz);
            if let Some(w) = was {
                self.notes.push((false, format!("Control channel moved from {} to {}", mhz(w as f64), mhz(hz as f64))));
            }
        }
        if self.cc == Some(i) {
            for f in frames {
                self.parser.frame(f.msgs[0], f.msgs[1], f.t, out);
            }
            let granted = std::mem::take(&mut self.parser.granted);
            for g in granted {
                // An assignment is sent several times: once is enough.
                if !self.pending.iter().any(|&(l, t)| l == g.0 && (g.1 - t).abs() < 1.0) {
                    self.pending.push(g);
                }
            }
        }
        self.judge();
    }

    /// Assignments old enough to judge: which carriers keyed for each.
    fn judge(&mut self) {
        let now = self.now();
        let (ready, wait): (Vec<_>, Vec<_>) = self.pending.iter().partition(|&&(_, t)| now - t > JUDGE_AFTER_S);
        self.pending = wait;
        let cc = self.found_hz();
        for (lcn, t) in ready {
            // Not the control channel, nor a frequency already learned as another LCN.
            let keyed: Vec<u64> = self
                .carriers
                .iter()
                .filter(|c| c.keyed_at.is_some_and(|at| at >= t - ONSET_BEFORE_S && at <= t + ONSET_AFTER_S))
                .map(|c| c.hz)
                .filter(|&hz| cc.is_none_or(|c| c.abs_diff(hz) >= SAME_HZ) && !self.learned.iter().any(|(&l, &f)| l != lcn && f.abs_diff(hz) < SAME_HZ))
                .collect();
            if keyed.is_empty() {
                continue;
            }
            let share = 1.0 / keyed.len() as f32;
            for hz in keyed {
                self.votes.add(lcn, hz, share);
            }
            self.decide(lcn);
        }
    }

    /// Enough votes for LCN `lcn`: its frequency, as the air says.
    fn decide(&mut self, lcn: u8) {
        let Some(hz) = self.votes.winner(lcn) else { return };
        if self.learned.get(&lcn) == Some(&hz) {
            return;
        }
        let list = self.configured.get(&lcn).copied();
        let text = match list {
            Some(f) if f.abs_diff(hz) < SAME_HZ => format!("LCN {lcn} = {} confirmed from the air", mhz(hz as f64)),
            Some(f) => format!("LCN {lcn} is {} on the air, not {} as the channel list has it: following the air", mhz(hz as f64), mhz(f as f64)),
            None => format!("LCN {lcn} is {} on the air (not in the channel list): following it", mhz(hz as f64)),
        };
        let warn = list.is_none_or(|f| f.abs_diff(hz) >= SAME_HZ);
        self.notes.push((warn, text));
        self.learned.insert(lcn, hz);
        // Another LCN the list had on this frequency isn't.
        self.parser.cfg.lcns.retain(|&l, f| l == lcn || f.abs_diff(hz) >= SAME_HZ || self.learned.contains_key(&l));
        self.parser.cfg.lcns.insert(lcn, hz);
    }

    /// What was learned, to keep between runs: an EA site's under [`EXTENDED`].
    pub fn map_to_string(&self) -> String {
        let head = if self.parser.cfg.extended && !self.learned.is_empty() { format!("{EXTENDED}\n") } else { String::new() };
        head + &table_to_string(&self.learned)
    }

    /// What was learned before, unless the site was read with the other
    /// addressing then: its calls' LCNs weren't the ones it read.
    pub fn map_from_str(&mut self, s: &str) {
        if (s.lines().next() == Some(EXTENDED)) != self.parser.cfg.extended {
            return;
        }
        // Only this site's frequencies are ever learned.
        for (l, f) in table_from_str::<u8>(s).filter(|&(l, f)| (1..=25).contains(&l) && self.carriers.iter().any(|c| c.hz.abs_diff(f) < SAME_HZ)) {
            self.learned.insert(l, f);
            self.parser.cfg.lcns.retain(|&k, g| k == l || g.abs_diff(f) >= SAME_HZ);
            self.parser.cfg.lcns.insert(l, f);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{framer, parser, tests::modulate, tests::noise};
    use super::*;
    use crate::trunk::MessageType;
    use std::f64::consts::PI;

    /// LCNs learned from an EA site's calls read as Standard aren't its LCNs.
    #[test]
    fn what_was_learned_with_the_other_addressing_is_left() {
        let site = |extended| Site::new(EdacsConfig { lcns: [(1, 857_000_000), (2, 857_025_000)].into_iter().collect(), extended, ..Default::default() }, &[], 30_000.0);
        for extended in [false, true] {
            let mut was = site(extended);
            was.learned.insert(16, 857_025_000);
            let kept = was.map_to_string();
            let freq = |mut now: Site| {
                now.map_from_str(&kept);
                (now.parser.cfg.freq(2), now.parser.cfg.freq(16))
            };
            assert_eq!(freq(site(extended)), (None, Some(857_025_000)));
            assert_eq!(freq(site(!extended)), (Some(857_025_000), None));
        }
        assert_eq!(site(true).map_to_string(), "", "nothing learned: nothing to keep");
    }

    /// A site on four frequencies: the control channel on 857.0, voice on
    /// 857.025 (LCN 2), 857.05 (LCN 3) and 857.075 (LCN 4) — and a channel
    /// list that has LCN 3 and 4 swapped. Calls on LCN 3 key 857.05 each time.
    #[test]
    fn learns_the_channels_from_the_air() {
        let (fs, center) = (240_000.0, 857_040_000.0);
        let cfg = EdacsConfig { lcns: [(1, 857_000_000), (2, 857_025_000), (3, 857_075_000), (4, 857_050_000)].into_iter().collect(), ..Default::default() };
        // 10 s of control channel: the site, and a call on LCN 3 every 2 s.
        let mut bits = Vec::new();
        let mut keyed = Vec::new();
        for k in 0..340 {
            let t = k as f64 * 0.03;
            let (m1, m2) = if k % 66 == 20 {
                keyed.push(t);
                parser::group_grant(457, 1234, 3, false, false)
            } else {
                parser::site_id(2, 1)
            };
            bits.extend(framer::encode(m1, m2));
        }
        let cc = modulate(&bits, fs, 2600.0, 857_000_000.0 - center);
        let mut ph = 0.0f64;
        let mut iq: Vec<Complex32> = (0..cc.len())
            .map(|i| {
                let t = i as f64 / fs;
                // The voice channel keys 0.2 s after each assignment, for 1 s.
                let on = keyed.iter().any(|&k| t >= k + 0.2 && t < k + 1.2);
                ph = (ph + 2.0 * PI * (857_050_000.0 - center + 2500.0 * (2.0 * PI * 1000.0 * t).sin()) / fs) % (2.0 * PI);
                cc[i] * 0.3 + if on { Complex32::from_polar(0.3, ph as f32) } else { Complex32::default() }
            })
            .collect();
        noise(&mut iq, 0.02, 5);
        // Each carrier mixed down and decimated to 30 kHz (as the channelizer's heads).
        let mut site = Site::new(cfg, &[857_000_000], 30_000.0);
        let carriers = site.carriers();
        let heads: Vec<Vec<Complex32>> = carriers
            .iter()
            .map(|&hz| {
                let w = 2.0 * PI * (hz - center) / fs;
                let mixed: Vec<Complex32> = iq.iter().enumerate().map(|(n, x)| x * Complex32::from_polar(1.0, (-w * n as f64 % (2.0 * PI)) as f32)).collect();
                // Boxcar over 8 samples (about ±15 kHz), then every 8th.
                mixed.chunks(8).map(|c| c.iter().sum::<Complex32>() / 8.0).collect()
            })
            .collect();
        let mut out = Vec::new();
        for chunk in 0..heads[0].len() / 1500 {
            for (k, h) in heads.iter().enumerate() {
                site.push(k, &h[chunk * 1500..(chunk + 1) * 1500], 0.0, 30_000.0, &mut out);
            }
        }
        let notes = site.take_notes();
        assert_eq!(site.control_hz(), Some(857_000_000), "{notes:?}");
        assert!(notes.iter().any(|n| n.1.contains("LCN 3 is 857.05000 MHz on the air")), "{notes:?}");
        assert_eq!(site.parser.cfg.freq(3), Some(857_050_000));
        assert_eq!(site.parser.cfg.freq(4), None, "LCN 4 was listed on LCN 3's frequency");
        // The later grants follow the air.
        let grants: Vec<u64> = out.iter().filter(|m| m.kind == MessageType::Grant).map(|m| m.freq_hz).collect();
        assert_eq!(grants.first(), Some(&857_075_000), "the first: the list's");
        assert_eq!(grants.last(), Some(&857_050_000), "the last: the air's");
        assert_eq!(site.map_to_string(), "3=857050000\n");
        // Then nothing on the air: past CC_LOST_S the control channel is lost, as DMR's and NXDN's are.
        let quiet = vec![Complex32::default(); 1500];
        for _ in 0..40 {
            for k in 0..heads.len() {
                site.push(k, &quiet, 0.0, 30_000.0, &mut out);
            }
        }
        assert_eq!(site.control_hz(), None, "nothing heard for 2 s");
    }
}
