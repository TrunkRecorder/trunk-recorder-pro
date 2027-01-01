//! Loudness normalisation: every call's speech brought to one level, by one gain for
//! the whole call, or ([`Each`]) by one for each transmission and each tone pattern.
//! The vocoder's own level follows the talker: 13 dB between a quiet and a
//! loud one is common. Trunk Recorder's uploads come out at about −18.6 LUFS
//! (ffmpeg's two-pass loudnorm, measured on its WMATA M4As), which listeners
//! find quiet, and its analog audio is ×8 and clips; this aims at −14 LUFS,
//! where streaming services put speech.
//!
//! ```text
//! 20 ms frames → speech level: mean power of the frames above −50 dBFS and
//! within 10 dB of their mean (BS.1770's gates) → gain to TARGET_DB (−18 dB
//! up to +24 dB), plus the system's digital / analog level → look-ahead peak
//! limiter at −2.5 dBFS (headroom for the overshoot between samples once
//! resampled for AAC)
//! ```
//!
//! A call with under 0.2 s of speech-level frames — a keyed radio sending
//! IMBE silence, a squelch tail — is left alone: loudnorm brings dead air up
//! 50 dB into a steady hum.
//!
//! By transmission, a quiet talker comes up beside a loud one, and a page no longer
//! holds down the voice after it. A pattern of tones has one gain from end to end, so
//! its tones keep their levels against each other, and the gain moves only outside it.
//! What has no speech to judge (too little, or one steady sound: an open microphone,
//! hiss) has the gain the call's speech as a whole asks for.

use std::borrow::Cow;
use std::cell::LazyCell;
use std::ops::Range;

use crate::dsp::content::Content;
use crate::dsp::inband::{beside_tone, TONE_FADE};

const FRAME: usize = 160;
/// Speech level the gain aims for, dBFS (≈ −14 LUFS).
pub const TARGET_DB: f64 = -12.0;
const MAX_GAIN_DB: f64 = 24.0;
const MIN_GAIN_DB: f64 = -18.0;
const ABS_GATE_DB: f64 = -50.0;
const REL_GATE_DB: f64 = 10.0;
const MIN_FRAMES: usize = 10;
/// Limiter: ceiling, look-ahead (samples either side of a peak) and release.
const CEILING: f32 = 0.75;
const LOOKAHEAD: usize = 16;
const RELEASE_S: f32 = 0.05;

/// The call's speech level, dBFS (None: too little speech to judge).
pub fn speech_level_db(x: &[f32]) -> Option<f64> {
    let p: Vec<f64> = x.chunks_exact(FRAME).map(|f| f.iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>() / FRAME as f64).collect();
    let db = |p: f64| 10.0 * p.max(1e-20).log10();
    let loud: Vec<f64> = p.into_iter().filter(|&p| db(p) > ABS_GATE_DB).collect();
    if loud.len() < MIN_FRAMES {
        return None;
    }
    let gate = db(loud.iter().sum::<f64>() / loud.len() as f64) - REL_GATE_DB;
    let kept: Vec<f64> = loud.into_iter().filter(|&p| db(p) > gate).collect();
    (kept.len() >= MIN_FRAMES).then(|| db(kept.iter().sum::<f64>() / kept.len() as f64))
}

/// Normalise `x` (8 kHz, [−1, 1]) in place, then add `extra_db`; returns
/// the gain applied, dB. Too little speech to judge: only `extra_db`.
pub fn normalize(x: &mut [f32], rate: u32, extra_db: f64) -> f64 {
    let gain_db = speech_level_db(x).map_or(0.0, to_target);
    gain(x, rate, gain_db + extra_db);
    gain_db + extra_db
}

/// The gain that brings speech (or tones) of `level` dBFS to [`TARGET_DB`].
fn to_target(level: f64) -> f64 {
    (TARGET_DB - level).clamp(MIN_GAIN_DB, MAX_GAIN_DB)
}

/// How a call is brought to its level: normalised or not, then raised or lowered by `gain_db`.
#[derive(Clone, Debug, PartialEq)]
pub struct Level {
    pub normalize: Normalize,
    pub gain_db: f64,
}

/// What is brought to [`TARGET_DB`] by a gain of its own.
#[derive(Clone, Debug, PartialEq)]
pub enum Normalize {
    Off,
    /// The whole call ([`normalize`]).
    Call,
    /// Each transmission in it, and each tone pattern.
    Each(Each),
}

/// What of a call is normalised by itself: its transmissions, and the tone patterns in them.
#[derive(Clone, Debug, PartialEq)]
pub struct Each {
    /// One after another, the whole call.
    talks: Vec<Talk>,
    /// In order, apart from each other, [`beside_tone`]'s margin with each.
    tones: Vec<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq)]
struct Talk {
    range: Range<usize>,
    /// Besides its tones, one steady sound: not speech to be brought up.
    steady: bool,
}

impl Each {
    /// Of a call's audio as it was received, its transmissions starting at `starts`, with `tones` in it
    /// (both in order). What is steady is settled here, so that a copy with its noise reduced is
    /// levelled as the call itself is.
    pub fn of(x: &[f32], starts: &[usize], tones: impl IntoIterator<Item = Range<usize>>) -> Each {
        let mut apart: Vec<Range<usize>> = Vec::new();
        for t in tones.into_iter().filter(|t| t.len() >= MIN_FRAMES * FRAME).map(|t| beside_tone(&t, x.len())).filter(|t| !t.is_empty()) {
            match apart.last_mut() {
                Some(l) if t.start <= l.end => l.end = l.end.max(t.end),
                _ => apart.push(t),
            }
        }
        let mut cuts = vec![0];
        cuts.extend(starts.iter().copied().filter(|&s| s < x.len()));
        cuts.push(x.len());
        cuts.dedup();
        let talk = |range: Range<usize>| Talk { steady: Content::of(&besides(x, &range, &apart)).is_some_and(|c| c.steady()), range };
        Each { talks: cuts.windows(2).map(|w| talk(w[0]..w[1])).collect(), tones: apart }
    }

    /// `x` in pieces, each with the gain that brings it to the target, and `extra_db`: a tone pattern, or
    /// a transmission's audio before, between or after them (by one gain for all of it).
    fn pieces(&self, x: &[f32], extra_db: f64) -> Vec<Piece> {
        // (A steady one says nothing.)
        let said: Vec<Cow<[f32]>> = self.talks.iter().map(|t| if t.steady { Cow::default() } else { besides(x, &t.range, &self.tones) }).collect();
        let call = LazyCell::new(|| speech_level_db(&said.concat()).or_else(|| speech_level_db(x)).map_or(0.0, to_target));
        let db = |x: &[f32]| speech_level_db(x).map_or_else(|| *call, to_target) + extra_db;
        let mut out: Vec<Piece> = self.tones.iter().map(|t| Piece { range: t.clone(), db: db(&x[t.clone()]), tone: true }).collect();
        for (t, said) in self.talks.iter().zip(&said) {
            let db = db(said);
            out.extend(outside(&t.range, &self.tones).into_iter().map(|range| Piece { range, db, tone: false }));
        }
        out.sort_by_key(|p| p.range.start);
        out
    }
}

/// The parts of `r` outside `tones`, in order.
fn outside(r: &Range<usize>, tones: &[Range<usize>]) -> Vec<Range<usize>> {
    let (mut out, mut at) = (Vec::new(), r.start);
    for t in tones.iter().filter(|t| t.end > r.start && t.start < r.end) {
        if at < t.start {
            out.push(at..t.start);
        }
        at = t.end;
    }
    if at < r.end {
        out.push(at..r.end);
    }
    out
}

/// What `x` has in `r` besides `tones`.
fn besides<'a>(x: &'a [f32], r: &Range<usize>, tones: &[Range<usize>]) -> Cow<'a, [f32]> {
    match &outside(r, tones)[..] {
        [one] => Cow::Borrowed(&x[one.clone()]),
        parts => Cow::Owned(parts.iter().map(|r| &x[r.clone()]).collect::<Vec<_>>().concat()),
    }
}

/// A stretch of a call given one gain.
struct Piece {
    range: Range<usize>,
    db: f64,
    tone: bool,
}

impl Level {
    /// `x` (8 kHz) brought to it, in place.
    pub fn apply(&self, x: &mut [f32]) {
        let rate = crate::mbe::SAMPLE_RATE;
        match &self.normalize {
            Normalize::Off => gain(x, rate, self.gain_db),
            Normalize::Call => _ = normalize(x, rate, self.gain_db),
            Normalize::Each(each) => gains(x, rate, &each.pieces(x, self.gain_db)),
        }
    }
}

/// Raise (or lower) `x` by `db`, the limiter keeping it under the ceiling.
pub fn gain(x: &mut [f32], rate: u32, db: f64) {
    gains(x, rate, &[Piece { range: 0..x.len(), db, tone: false }]);
}

/// Raise (or lower) each piece of `x` by its own gain, then the limiter over them all. The gain
/// moves from one to the next over [`TONE_FADE`] of what isn't a tone: a tone is at its own throughout.
fn gains(x: &mut [f32], rate: u32, pieces: &[Piece]) {
    if pieces.iter().all(|p| p.db == 0.0) {
        return;
    }
    let linear = |p: &Piece| 10f64.powf(p.db / 20.0) as f32;
    for (i, p) in pieces.iter().enumerate() {
        let g = linear(p);
        let x = &mut x[p.range.clone()];
        let (from, to) = if p.tone { (g, g) } else { (i.checked_sub(1).map_or(g, |i| linear(&pieces[i])), pieces.get(i + 1).filter(|n| n.tone).map_or(g, linear)) };
        let fade = TONE_FADE.min(x.len() / 2);
        let (head, rest) = x.split_at_mut(fade);
        let (held, tail) = rest.split_at_mut(rest.len() - fade);
        for (k, v) in head.iter_mut().enumerate() {
            *v *= from + (g - from) * (k as f32 / fade as f32);
        }
        for v in held {
            *v *= g;
        }
        for (k, v) in tail.iter_mut().enumerate() {
            *v *= g + (to - g) * ((k + 1) as f32 / fade as f32);
        }
    }
    limit(x, rate);
}

/// Peak limiter: the gain each sample needs to stay under the ceiling, its
/// minimum over ±LOOKAHEAD (so the gain is down before a peak arrives), then
/// a release back up; a backward pass ramps the attack in over LOOKAHEAD.
fn limit(x: &mut [f32], rate: u32) {
    let n = x.len();
    if n == 0 || x.iter().all(|v| v.abs() <= CEILING) {
        return;
    }
    let need: Vec<f32> = x.iter().map(|v| if v.abs() > CEILING { CEILING / v.abs() } else { 1.0 }).collect();
    let mut g: Vec<f32> = (0..n).map(|i| need[i.saturating_sub(LOOKAHEAD)..(i + LOOKAHEAD + 1).min(n)].iter().copied().fold(1.0, f32::min)).collect();
    let rel = 1.0 - (-1.0 / (RELEASE_S * rate as f32)).exp();
    for i in 1..n {
        g[i] = g[i].min(g[i - 1] + (1.0 - g[i - 1]) * rel);
    }
    let att = 1.0 / LOOKAHEAD as f32;
    for i in (0..n - 1).rev() {
        g[i] = g[i].min(g[i + 1] + att);
    }
    for (v, g) in x.iter_mut().zip(g) {
        *v = (*v * g).clamp(-1.0, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::content::tests::talk;

    fn tone(amp: f32, secs: f64) -> Vec<f32> {
        (0..(8000.0 * secs) as usize).map(|i| amp * (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / 8000.0).sin()).collect()
    }

    #[test]
    fn brings_quiet_and_loud_calls_to_the_target() {
        for amp in [0.03, 0.1, 0.5] {
            let mut x = tone(amp, 2.0);
            normalize(&mut x, 8000, 0.0);
            let l = speech_level_db(&x).unwrap();
            assert!((l - TARGET_DB).abs() < 0.5, "amp {amp}: {l}");
        }
    }

    #[test]
    fn leaves_dead_air_alone() {
        let mut x = tone(0.0005, 3.0);
        let before = x.clone();
        assert_eq!(normalize(&mut x, 8000, 0.0), 0.0);
        assert_eq!(x, before);
    }

    #[test]
    fn limits_peaks_without_hard_clipping() {
        // A quiet call with one loud burst: the burst is limited to the ceiling.
        let mut x = tone(0.02, 2.0);
        x.extend(tone(0.4, 0.1));
        x.extend(tone(0.02, 1.0));
        normalize(&mut x, 8000, 0.0);
        let peak = x.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak <= CEILING + 1e-3, "{peak}");
    }

    #[test]
    fn gain_is_capped() {
        let mut x = tone(0.006, 2.0);
        assert_eq!(normalize(&mut x, 8000, 0.0), MAX_GAIN_DB);
    }

    #[test]
    fn level_gain_goes_through_the_limiter() {
        // A system level of +12 dB on top of the target: louder, never clipped.
        let mut x = tone(0.1, 2.0);
        normalize(&mut x, 8000, 12.0);
        let peak = x.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak <= CEILING + 1e-3, "{peak}");
        assert!(speech_level_db(&x).unwrap() > TARGET_DB + 6.0);
    }

    fn hiss(amp: f32, secs: f64) -> Vec<f32> {
        crate::dsp::inband::units::tests::noise((8000.0 * secs) as usize, 3).into_iter().map(|v| v * amp).collect()
    }

    /// A call of these transmissions, and where each starts.
    fn call(parts: &[Vec<f32>]) -> (Vec<f32>, Vec<usize>) {
        let starts = parts.iter().scan(0, |at, p| Some(std::mem::replace(at, *at + p.len()))).collect();
        (parts.concat(), starts)
    }

    fn by_transmission(x: &[f32], starts: &[usize], tones: &[Range<usize>]) -> Vec<f32> {
        let mut y = x.to_vec();
        Level { normalize: Normalize::Each(Each::of(x, starts, tones.iter().cloned())), gain_db: 0.0 }.apply(&mut y);
        assert!(y.iter().all(|v| v.abs() <= CEILING + 1e-3));
        y
    }

    /// The gain `x` was given at each sample loud enough to tell it by.
    fn given(x: &[f32], y: &[f32]) -> Vec<f32> {
        x.iter().zip(y).filter(|(x, _)| x.abs() > 1e-4).map(|(x, y)| y / x).collect()
    }

    fn most(x: &[f32], y: &[f32]) -> f32 {
        given(x, y).into_iter().fold(0.0, f32::max)
    }

    fn one_gain(x: &[f32], y: &[f32]) -> f32 {
        let g = given(x, y);
        assert!(g.iter().all(|v| (v / g[0] - 1.0).abs() < 1e-3), "{} to {}", g.iter().copied().fold(f32::MAX, f32::min), g.iter().copied().fold(0.0, f32::max));
        g[0]
    }

    /// By the call, as it was before transmissions could each have a gain: these are that version's samples.
    /// (Noise in bursts, so that no platform's sine makes them: three transmissions, 15 dB apart.)
    #[test]
    fn a_call_by_one_gain_is_as_it_always_was() {
        let was = [-0.13266557, 0.0045244754, 0.26576304, -0.00868259, -0.09899283, 0.00011840755, -0.12756585, 0.004127814, 0.038450427, -0.0004944601, 0.1007335, 0.0055127633, 0.2329864, 0.0034512735, 0.12779248];
        let mut x: Vec<f32> = crate::dsp::inband::units::tests::noise(72_000, 9).into_iter().enumerate().map(|(i, v)| v * [0.3, 0.05, 0.15][i / 24_000] * [1.0, 0.03][i / 1600 % 2]).collect();
        Level { normalize: Normalize::Call, gain_db: 3.0 }.apply(&mut x);
        let got: Vec<f32> = x.into_iter().step_by(4801).collect();
        assert_eq!(got.len(), was.len());
        assert!(got.iter().zip(&was).all(|(a, b): (&f32, &f32)| (a - b).abs() < 1e-6), "{got:?}");
    }

    #[test]
    fn a_quiet_talker_comes_up_beside_a_loud_one() {
        let (x, starts) = call(&[talk(0.6, 3.0), talk(0.134, 3.0), talk(0.3, 0.4)]);
        let whole = {
            let mut y = x.clone();
            normalize(&mut y, 8000, 0.0);
            speech_level_db(&y[starts[1]..starts[2]]).unwrap()
        };
        assert!(whole < TARGET_DB - 8.0, "by the call it stays quiet: {whole}");
        let y = by_transmission(&x, &starts, &[]);
        for r in [0..starts[1], starts[1]..starts[2], starts[2]..x.len()] {
            // (As loud as in a call of its own: the limiter takes the same off its peaks.)
            let mut alone = x[r.clone()].to_vec();
            normalize(&mut alone, 8000, 0.0);
            let (l, alone) = (speech_level_db(&y[r.clone()]).unwrap(), speech_level_db(&alone).unwrap());
            assert!((l - alone).abs() < 0.2, "{r:?}: {l}, alone {alone}");
        }
    }

    /// A single transmission with no tones is what it is by the call, to the bit; so is one of nothing but hiss.
    #[test]
    fn one_transmission_is_as_by_the_call() {
        for x in [talk(0.05, 3.0), hiss(0.01, 3.0), tone(0.0005, 2.0), talk(0.1, 0.1), Vec::new()] {
            let mut y = x.clone();
            Level { normalize: Normalize::Call, gain_db: 0.0 }.apply(&mut y);
            assert_eq!(by_transmission(&x, &[0], &[]), y);
            assert_eq!(by_transmission(&x, &[], &[]), y, "none known of");
        }
    }

    /// A loud page, then a quiet voice in the same transmission: each at the target, the page's tones as far apart
    /// as they were and by one gain from end to end.
    #[test]
    fn a_page_is_levelled_whole_and_apart_from_the_voice() {
        let (a, b) = (tone(0.7, 1.0), tone(0.35, 3.0));
        let (x, at) = call(&[talk(0.15, 1.5), a, b, talk(0.15, 3.0)]);
        let page = at[1]..at[3];
        let y = by_transmission(&x, &[0], std::slice::from_ref(&page));
        // (From 0.25 s in: the limiter lets go of the voice before it over that.)
        let g = one_gain(&x[page.start + 2000..page.end], &y[page.start + 2000..page.end]);
        assert!(g < 1.0, "a loud page comes down: {g}");
        let l = speech_level_db(&y[page.clone()]).unwrap();
        assert!((l - TARGET_DB).abs() < 0.1, "{l}");
        // Before it and after it, one transmission's voice has one gain, its own.
        let (before, after) = (most(&x[..at[1] - 400], &y[..at[1] - 400]), most(&x[at[3] + 400..], &y[at[3] + 400..]));
        let own = 10f64.powf(to_target(speech_level_db(&[&x[..at[1]], &x[at[3]..]].concat()).unwrap()) / 20.0) as f32;
        assert!((before / own - 1.0).abs() < 0.02 && (after / own - 1.0).abs() < 0.02, "{before}, {after}: {own}");
    }

    /// Hiss with nothing said isn't brought up to speech's level, beside speech or after a page.
    #[test]
    fn a_steady_transmission_isnt_brought_up() {
        let (x, at) = call(&[talk(0.3, 3.0), hiss(0.02, 3.0), talk(0.3, 3.0)]);
        let y = by_transmission(&x, &at, &[]);
        let (loud, quiet) = (most(&x[4000..8000], &y[4000..8000]), one_gain(&x[at[1] + 400..at[2] - 400], &y[at[1] + 400..at[2] - 400]));
        assert!((quiet / loud - 1.0).abs() < 1e-3, "the speech's gain: {quiet} and {loud}");
        let (x, at) = call(&[tone(0.5, 3.0), hiss(0.02, 3.0)]);
        let y = by_transmission(&x, &[0], &[0..at[1]]);
        assert!(one_gain(&x[at[1] + 400..], &y[at[1] + 400..]) < 1.0);
    }

    /// From one gain to another there's no step, and a tone has none of the change in it.
    #[test]
    fn gains_change_without_a_click() {
        // (A level held throughout, so any step is the gain's.)
        let n = 24_000;
        let pieces = [(0..8000, 0.0, false), (8000..12_000, -12.0, false), (12_000..20_000, 6.0, true), (20_000..20_100, -12.0, false), (20_100..n, 0.0, false)];
        let mut y = vec![0.1; n];
        gains(&mut y, 8000, &pieces.map(|(range, db, tone)| Piece { range, db, tone }));
        let most = y.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(most < 0.1 * 2.0 / 40.0, "{most}");
        assert!(y[12_000..20_000].iter().all(|v| *v == y[12_000]));
        assert!((y[10_000] / 0.1 - 0.2512).abs() < 1e-3 && y[n - 1] == 0.1);
    }
}
