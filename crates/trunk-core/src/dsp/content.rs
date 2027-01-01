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

use super::inband::audio::AudioTones;
use super::inband::{Chunk, Detector, Found};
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

/// A frame is loud within this of the loudest (95th percentile), dB, and voiced where it repeats itself this
/// well at a voice's pitch (60–400 Hz, in samples).
const LOUD_DB: f32 = 12.0;
const VOICED: f32 = 0.6;
const PITCH: std::ops::RangeInclusive<usize> = 20..=133;
/// Speech: this share of its loud frames voiced; and tones no more than this share of them.
const SPEECH_VOICED: f32 = 0.3;
const SPEECH_TONES: f32 = 0.27;

/// Whether `audio` (8 kHz), of a channel nothing is known of, is somebody speaking: more than not being
/// steady ([`Content::steady`]), which data sent in bursts isn't either, nor a station's Morse ID. Speech has a
/// voice's pitch, and isn't tones.
///
/// On the air near DC (2.4 MHz captures of 490, 496, 451, 858 MHz): 4 s of speech is voiced in 42–100 % of its
/// loud frames, data heard as FM in 0–5 %, Morse in 65–74 %; tones are 0–24 % of speech, 30–45 % of Morse.
pub fn speech(audio: &[f32]) -> bool {
    if !Content::of(audio).is_some_and(|c| !c.steady()) {
        return false;
    }
    let (loud, voiced) = loud_and_voiced(audio);
    if (voiced as f32) < SPEECH_VOICED * loud as f32 {
        return false;
    }
    let (mut tones, mut found) = (AudioTones::default(), Vec::new());
    tones.push(&Chunk { audio, at: 0, named: &[] }, &mut found);
    tones.finish(&mut found);
    let held: usize = found.iter().map(|f| if let Found::Tone(t) = f { t.len } else { 0 }).sum();
    (held as f32) < SPEECH_TONES * (loud * FRAME) as f32
}

/// Whether `audio` (8 kHz) of a channel people talk on, its tones left out, has somebody talking in it: it isn't
/// steady, or too short to tell that by ([`Content::of`]) it has a voice's pitch: "ten-four", not a squelch's tail.
pub fn somebody_talking(audio: &[f32]) -> bool {
    match Content::of(audio) {
        Some(c) => !c.steady(),
        None => matches!(loud_and_voiced(audio), (loud, voiced) if loud > 0 && voiced as f32 >= SPEECH_VOICED * loud as f32),
    }
}

/// How many of its frames are loud, and how many of those voiced.
fn loud_and_voiced(audio: &[f32]) -> (usize, usize) {
    let frames = audio.as_chunks::<FRAME>().0;
    if frames.is_empty() {
        return (0, 0);
    }
    let power = |f: &[f32]| f.iter().map(|x| x * x).sum::<f32>();
    let mut levels: Vec<f32> = frames.iter().map(|f| power(f)).collect();
    let top = (levels.len() - 1) * 95 / 100;
    let bar = *levels.select_nth_unstable_by(top, f32::total_cmp).1 * 10f32.powf(-LOUD_DB / 10.0);
    let voiced = |f: &[f32; FRAME]| {
        PITCH.into_iter().any(|k| {
            let (a, b) = (&f[..FRAME - k], &f[k..]);
            a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>() > VOICED * (power(a) * power(b)).sqrt()
        })
    };
    let loud: Vec<&[f32; FRAME]> = frames.iter().filter(|f| power(*f) >= bar).collect();
    (loud.len(), loud.iter().filter(|f| voiced(f)).count())
}

#[cfg(test)]
pub(crate) mod tests {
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

    pub(crate) fn tone(hz: f32, n: usize, amp: f32) -> Vec<f32> {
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

    /// Something like speech: a buzz at a gliding pitch, in syllables, `secs` of it.
    pub(crate) fn talking(secs: f64) -> Vec<f32> {
        let mut ph = 0.0f32;
        (0..(secs * S as f64) as usize)
            .map(|i| {
                let t = i as f32 / S as f32;
                ph += std::f32::consts::TAU * (130.0 + 25.0 * (3.1 * t).sin()) / S as f32;
                let syllable = (std::f32::consts::TAU * 1.7 * t).sin().max(0.0);
                syllable * (3..20).map(|k| (k as f32 * ph).sin() / k as f32).sum::<f32>() * 0.6
            })
            .collect()
    }

    /// [`talking`], `amp` loud.
    pub(crate) fn talk(amp: f32, secs: f64) -> Vec<f32> {
        talking(secs).into_iter().map(|v| v * amp).collect()
    }

    /// Speech is; data in bursts, a Morse ID, hiss and silence aren't, though the first two aren't steady.
    #[test]
    fn speech_has_a_voices_pitch() {
        let with_hiss = |a: Vec<f32>, by: f32| a.iter().zip(noise(a.len(), 5)).map(|(x, n)| x + by * n).collect::<Vec<f32>>();
        assert!(speech(&talking(3.0)));
        assert!(speech(&with_hiss(talking(3.0), 0.1)));
        let bursts: Vec<f32> = noise(4 * S, 3).iter().enumerate().map(|(i, n)| if (i / 1000) % 2 == 0 { *n } else { 0.01 * n }).collect();
        assert!(!Content::of(&bursts).unwrap().steady() && !speech(&bursts));
        let dot = |i: usize| b"1011101000111010111000101110100011100010111010"[(i / 720) % 46] == b'1';
        let morse: Vec<f32> = tone(990.0, 4 * S, 0.4).iter().enumerate().map(|(i, x)| if dot(i) { *x } else { 0.0 }).collect();
        assert!(!Content::of(&with_hiss(morse.clone(), 0.01)).unwrap().steady() && !speech(&with_hiss(morse, 0.01)));
        assert!(!speech(&noise(3 * S, 7)) && !speech(&vec![0.0; 3 * S]) && !speech(&[]));
    }

    #[test]
    fn too_short_to_tell() {
        assert_eq!(Content::of(&noise(S / 4, 3)), None);
    }

    /// Of a channel people talk on: a short reply is somebody talking, and weak speech; a burst of hiss isn't.
    #[test]
    fn a_short_reply_isnt_a_squelchs_tail() {
        assert!(somebody_talking(&talk(0.1, 3.0)) && somebody_talking(&talk(0.1, 0.3)));
        assert!(!somebody_talking(&noise(S * 3 / 10, 3)) && !somebody_talking(&noise(3 * S, 3)) && !somebody_talking(&[]));
    }
}
