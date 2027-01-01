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
//! ([`Levelled`]: a tone that may be a whistle is brought up no more than the speech is,
//! and a lone beep goes with it.) No tone counts in the speech's level. What has no speech
//! to judge (too little, hiss, one steady sound: an open microphone) has the gain the
//! call's speech as a whole asks for.

use std::borrow::Cow;
use std::cell::LazyCell;
use std::ops::Range;

use crate::dsp::content::somebody_talking;
use crate::dsp::inband::pattern::Levelled;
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
    /// The patterns with a gain of their own, in order, apart from each other, [`beside_tone`]'s margin with each.
    tones: Vec<Tones>,
}

#[derive(Clone, Debug, PartialEq)]
struct Talk {
    range: Range<usize>,
    /// What is said in it, besides every tone: none where nobody is talking, which isn't brought up.
    said: Vec<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq)]
struct Tones {
    range: Range<usize>,
    /// Brought up no more than the speech around it ([`Levelled::NoMoreThanSpeech`]).
    capped: bool,
}

impl Each {
    /// Of a call's audio as it was received, its transmissions starting at `starts`, with `patterns` of tones in it
    /// (both in order). Who is talking is settled here, so that a copy with its noise reduced is levelled as the
    /// call itself is.
    pub fn of(x: &[f32], starts: &[usize], patterns: impl IntoIterator<Item = (Range<usize>, Levelled)>) -> Each {
        let (mut heard, mut tones): (Vec<Range<usize>>, Vec<Tones>) = Default::default();
        for (t, levelled) in patterns {
            let range = beside_tone(&t, x.len());
            if range.is_empty() {
                continue;
            }
            heard.push(range.clone());
            let capped = match levelled {
                // (Too short to have a level: with the speech.)
                _ if t.len() < MIN_FRAMES * FRAME => continue,
                Levelled::AsSpeech => continue,
                Levelled::NoMoreThanSpeech => true,
                Levelled::Alone => false,
            };
            match tones.last_mut() {
                Some(l) if range.start <= l.range.end => *l = Tones { range: l.range.start..l.range.end.max(range.end), capped: l.capped && capped },
                _ => tones.push(Tones { range, capped }),
            }
        }
        let mut cuts = vec![0];
        cuts.extend(starts.iter().copied().filter(|&s| s < x.len()));
        cuts.push(x.len());
        cuts.dedup();
        let talk = |range: Range<usize>| {
            let mut said = outside(&range, heard.iter());
            if !somebody_talking(&together(x, &said)) {
                said.clear();
            }
            Talk { range, said }
        };
        Each { talks: cuts.windows(2).map(|w| talk(w[0]..w[1])).collect(), tones }
    }

    /// `x` in pieces, each with the gain that brings it to the target, and `extra_db`: a tone pattern, or
    /// a transmission's audio before, between or after them (by one gain for all of it).
    fn pieces(&self, x: &[f32], extra_db: f64) -> Vec<Piece> {
        let call = LazyCell::new(|| {
            let said: Vec<Range<usize>> = self.talks.iter().flat_map(|t| t.said.iter().cloned()).collect();
            speech_level_db(&together(x, &said)).or_else(|| speech_level_db(x)).map_or(0.0, to_target)
        });
        let speech: Vec<f64> = self.talks.iter().map(|t| speech_level_db(&together(x, &t.said)).map_or_else(|| *call, to_target)).collect();
        let mut out: Vec<Piece> = Vec::new();
        for (t, db) in self.talks.iter().zip(&speech) {
            out.extend(outside(&t.range, self.tones.iter().map(|t| &t.range)).into_iter().map(|range| Piece { range, db: db + extra_db, tone: false }));
        }
        for t in &self.tones {
            let middle = t.range.start.midpoint(t.range.end);
            let around = speech[self.talks.partition_point(|t| t.range.end <= middle)];
            let own = speech_level_db(&x[t.range.clone()]).map_or(around, to_target);
            out.push(Piece { range: t.range.clone(), db: if t.capped { own.min(around) } else { own } + extra_db, tone: true });
        }
        out.sort_by_key(|p| p.range.start);
        out
    }
}

/// The parts of `r` outside `tones` (in order), in order.
fn outside<'a>(r: &Range<usize>, tones: impl Iterator<Item = &'a Range<usize>>) -> Vec<Range<usize>> {
    let (mut out, mut at) = (Vec::new(), r.start);
    for t in tones.filter(|t| t.end > r.start && t.start < r.end) {
        if at < t.start {
            out.push(at..t.start);
        }
        at = at.max(t.end);
    }
    if at < r.end {
        out.push(at..r.end);
    }
    out
}

/// `parts` of `x`, one after another.
fn together<'a>(x: &'a [f32], parts: &[Range<usize>]) -> Cow<'a, [f32]> {
    match parts {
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
/// Between two that aren't, it moves in the one with more of it: in the other, loud enough to need less, it would
/// have the limiter hold down what follows.
fn gains(x: &mut [f32], rate: u32, pieces: &[Piece]) {
    if pieces.iter().all(|p| p.db == 0.0) {
        return;
    }
    let linear = |p: &Piece| 10f64.powf(p.db / 20.0) as f32;
    for (i, p) in pieces.iter().enumerate() {
        let g = linear(p);
        let x = &mut x[p.range.clone()];
        let beside = |n: Option<&Piece>| n.filter(|n| !p.tone && (n.tone || n.db < p.db)).map_or(g, linear);
        let (from, to) = (beside(i.checked_sub(1).map(|i| &pieces[i])), beside(pieces.get(i + 1)));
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

    fn by_transmission(x: &[f32], starts: &[usize], tones: &[(Range<usize>, Levelled)]) -> Vec<f32> {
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
        let y = by_transmission(&x, &[0], &[(page.clone(), Levelled::Alone)]);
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
        let y = by_transmission(&x, &[0], &[(0..at[1], Levelled::Alone)]);
        assert!(one_gain(&x[at[1] + 400..], &y[at[1] + 400..]) < 1.0);
    }

    /// Nor is a burst of it, too short to tell whether it's steady. A quiet reply as short is.
    #[test]
    fn a_squelchs_tail_isnt_brought_up_and_a_short_reply_is() {
        let gain_of = |short: Vec<f32>| {
            let (x, at) = call(&[talk(0.3, 3.0), short]);
            let y = by_transmission(&x, &at, &[]);
            20.0 * (most(&x[at[1] + 400..], &y[at[1] + 400..]) / most(&x[4000..8000], &y[4000..8000])).log10()
        };
        let (tail, reply) = (gain_of(hiss(0.02, 0.3)), gain_of(talk(0.03, 0.3)));
        assert!(tail.abs() < 0.1, "the speech's gain: {tail} dB over it");
        // (20 dB under the speech, less what the limiter takes off its peaks.)
        assert!(reply > 9.0, "{reply}");
    }

    /// A long tone alone may be a whistle: a faint one isn't brought up more than the speech around it, or than the
    /// call's where there's none. A loud one comes down. A page, somebody sent: it comes up.
    #[test]
    fn a_whistle_isnt_brought_up_and_a_page_is() {
        let around = 0.3;
        let tone_db = |amp: f32, levelled, starts: fn(&[usize]) -> Vec<usize>| {
            let (x, at) = call(&[talk(around, 3.0), tone(amp, 1.5), talk(around, 3.0)]);
            let y = by_transmission(&x, &starts(&at), &[(at[1]..at[2], levelled)]);
            // (From 0.5 s in: the limiter lets go of the voice before it over that.)
            20.0 * (one_gain(&x[at[1] + 4000..at[2]], &y[at[1] + 4000..at[2]]) / most(&x[4000..8000], &y[4000..8000])).log10()
        };
        for starts in [|_: &[usize]| vec![0], |at: &[usize]| at.to_vec()] {
            let faint = tone_db(0.02, Levelled::NoMoreThanSpeech, starts);
            assert!(faint.abs() < 0.3, "the speech's gain: {faint} dB over it");
            assert!(tone_db(0.9, Levelled::NoMoreThanSpeech, starts) < -3.0);
            assert!(tone_db(0.02, Levelled::Alone, starts) > 8.0);
        }
    }

    /// A loud beep in a quiet talker's transmission has the talker's gain, and no say in it.
    #[test]
    fn a_loud_beep_doesnt_hold_the_voice_down() {
        let (x, at) = call(&[tone(0.7, 0.9), talk(0.07, 3.0)]);
        let y = by_transmission(&x, &[0], &[(0..at[1], Levelled::AsSpeech)]);
        let g = 20.0 * most(&x[at[1] + 4000..], &y[at[1] + 4000..]).log10() as f64;
        let own = to_target(speech_level_db(&x[at[1] + 160..]).unwrap());
        assert!((g - own).abs() < 0.2, "{g}, its own {own}");
    }

    /// A loud talker straight after a quiet one isn't held down by the quiet one's gain.
    #[test]
    fn a_loud_talker_after_a_quiet_one_starts_as_loud() {
        // (Loud from its first sample: a late entry, or a carrier held.)
        let (x, at) = call(&[talk(0.02, 3.0), talk(0.3, 3.0)[1600..].to_vec()]);
        let loud = &x[at[1]..];
        let y = by_transmission(&x, &at, &[]);
        let alone = by_transmission(loud, &[0], &[]);
        assert!(loud[..80].iter().any(|v| v.abs() > 0.05), "loud at once");
        for (k, (a, b)) in y[at[1]..].chunks(80).zip(alone.chunks(80)).take(8).enumerate() {
            let off = 10.0 * (a.iter().map(|v| v * v).sum::<f32>() / b.iter().map(|v| v * v).sum::<f32>()).log10();
            assert!(off.abs() < 0.5, "{} ms in: {off} dB", k * 10);
        }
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
