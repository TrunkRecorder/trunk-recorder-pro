//! What an analog call carried: speech, or only a steady sound. A squelch
//! opened on noise (a carrier too weak to hear, a rise of the band) puts out
//! hiss; two carriers on one frequency (two aircraft, a distant station) a
//! whistle, their difference. Both hold one level from start to end. Speech
//! comes and goes (syllables, pauses): its level spreads 10 dB and more over
//! a call, and still 5 dB under hiss.
//!
//! Measured over 50 ms frames of the demodulated audio, before its level is
//! set ([`crate::loudness`]): its loud frames (95th percentile) over its
//! quiet ones (10th). Tones the in-band detector names (a page's, MDC) are
//! steady too, and are kept by their caller, which knows of them.
//!
//! On the air near DCA (AM, Potomac Departure, 98 calls): hiss and whistles
//! spread 0.9–4.7 dB, speech 11–25 dB, weak speech under hiss 5.1–9 dB.

use crate::mbe::SAMPLE_RATE;

/// A frame: 50 ms of 8 kHz audio.
const FRAME: usize = SAMPLE_RATE as usize / 20;
/// Less than this many frames (0.5 s) says nothing either way.
const MIN_FRAMES: usize = 10;
/// Steady: its loud frames less than this over its quiet ones, dB.
pub const STEADY_DB: f32 = 5.0;

/// How a call's level moved ([`Content::of`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Content {
    /// Its loud frames (95th percentile) over its quiet ones (10th), dB.
    pub spread_db: f32,
}

impl Content {
    /// `audio` (8 kHz) measured; None: under half a second, too short to tell.
    pub fn of(audio: &[f32]) -> Option<Content> {
        let mut levels: Vec<f32> = audio.as_chunks::<FRAME>().0.iter().map(|f| 10.0 * (f.iter().map(|x| x * x).sum::<f32>() / FRAME as f32 + 1e-12).log10()).collect();
        if levels.len() < MIN_FRAMES {
            return None;
        }
        levels.sort_by(f32::total_cmp);
        let at = |q: f32| levels[((levels.len() - 1) as f32 * q).round() as usize];
        Some(Content { spread_db: at(0.95) - at(0.10) })
    }

    /// One level throughout: hiss, or a whistle.
    pub fn steady(&self) -> bool {
        self.spread_db < STEADY_DB
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: usize = SAMPLE_RATE as usize;

    /// xorshift noise, -1..1.
    fn noise(n: usize, mut s: u32) -> Vec<f32> {
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                s as f32 / u32::MAX as f32 * 2.0 - 1.0
            })
            .collect()
    }

    fn tone(hz: f32, n: usize, amp: f32) -> Vec<f32> {
        (0..n).map(|i| amp * (2.0 * std::f32::consts::PI * hz * i as f32 / S as f32).sin()).collect()
    }

    #[test]
    fn hiss_and_a_whistle_are_steady() {
        assert!(Content::of(&noise(3 * S, 7)).unwrap().steady());
        let whistle: Vec<f32> = tone(947.0, 2 * S, 0.4).iter().zip(noise(2 * S, 5)).map(|(t, n)| t + 0.05 * n).collect();
        assert!(Content::of(&whistle).unwrap().steady());
    }

    /// Speech-like: syllables over a little hiss, with pauses between.
    #[test]
    fn syllables_over_hiss_are_not() {
        let audio: Vec<f32> = noise(3 * S, 9).iter().zip(tone(450.0, 3 * S, 0.6)).enumerate().map(|(i, (h, t))| 0.05 * h + if (i / 1600) % 2 == 0 { t } else { 0.0 }).collect();
        let c = Content::of(&audio).unwrap();
        assert!(!c.steady() && c.spread_db > 10.0, "{c:?}");
    }

    /// Weak speech under hiss still moves the level a little: not steady.
    #[test]
    fn weak_syllables_under_hiss_are_not() {
        let audio: Vec<f32> = noise(4 * S, 13).iter().zip(tone(600.0, 4 * S, 0.12)).enumerate().map(|(i, (h, t))| 0.1 * h + if (i / 2400) % 2 == 0 { t } else { 0.0 }).collect();
        let c = Content::of(&audio).unwrap();
        assert!(!c.steady(), "{c:?}");
    }

    #[test]
    fn too_short_to_tell() {
        assert_eq!(Content::of(&noise(S / 4, 3)), None);
    }
}
