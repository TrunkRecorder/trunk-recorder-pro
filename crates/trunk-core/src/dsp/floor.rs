//! The noise floor of a source: the power there is where nobody transmits, which every squelch,
//! carrier meter and signal-to-noise figure is measured against. Measured when it's asked for
//! ([`NoiseFloor::now`]), or, for a source something has to watch the whole time (conventional
//! channels, for calls beginning), kept up as its samples come ([`NoiseFloor::hear`]).
//!
//! A radio's band has a floor of its own in each of up to 64 slices ([`slices`]): it follows the
//! SDR's passband shape, and a signal that fills under half a slice doesn't lift it
//! ([`Channelizer::noise_profile`]). A stream's is its quiet audio's ([`super::audio_in`]).

use super::audio_in::Stereo;
use super::{Channelizer, Front};

/// Narrowest slice, Hz: a 12.5 kHz channel fills under half of one, so a slice's median stays on
/// the noise.
pub(super) const MIN_SLICE_HZ: f64 = 30_000.0;
/// How often it is measured, s of the source's samples, and its smoothing per measurement.
const EVERY_S: f64 = 0.1;
const ALPHA: f64 = 0.3;

/// How many slices to measure the floor of a band `fs` wide in: 64, or fewer (a power of two)
/// where 64 would make them narrower than [`MIN_SLICE_HZ`]. A slice filled by a signal reads the
/// signal as the floor (64 slices at 480 kS/s are 7.5 kHz: no conventional channel ever opened).
fn slices(fs: f64) -> usize {
    let mut n = 64;
    while n > 1 && fs / (n as f64) < MIN_SLICE_HZ {
        n /= 2;
    }
    n
}

#[derive(Clone)]
pub struct NoiseFloor {
    /// Samples per second of the source, Hz: how wide its band is, from −fs/2.
    fs: f64,
    /// A stream's: `floor` is by [`Stereo`], not by slice.
    audio: bool,
    /// Mean noise |X|² per bin in each slice; a stream's audio's mean square.
    floor: Vec<f64>,
    latest: Vec<f64>,
    next_s: f64,
    primed: bool,
}

impl NoiseFloor {
    /// To keep up: of a radio's band `fs` wide, or a stream's (`audio`). All 0 until something is heard.
    pub fn new(audio: bool, fs: f64) -> Self {
        let n = if audio { Stereo::ALL.len() } else { slices(fs) };
        NoiseFloor { fs, audio, floor: vec![0.0; n], latest: vec![0.0; n], next_s: 0.0, primed: false }
    }

    /// As `front`'s latest block alone has it.
    pub fn now(front: &Front) -> Self {
        let mut f = Self::new(front.air().is_none(), front.fs());
        front.noise_profile(&mut f.floor);
        f
    }

    /// `front` ran a block: measured when it is due. (Not for a block of gap: nothing was heard in it.)
    pub fn hear(&mut self, front: &Front) {
        let now_s = front.sample_position() as f64 / front.fs();
        if now_s < self.next_s {
            return;
        }
        front.noise_profile(&mut self.latest);
        if self.primed {
            for (f, v) in self.floor.iter_mut().zip(&self.latest) {
                *f += ALPHA * (v - *f);
            }
        } else {
            self.floor.copy_from_slice(&self.latest);
            self.primed = true;
        }
        self.next_s = now_s + EVERY_S;
    }

    /// As `chz`'s latest block alone has it: for a radio whose gain is being stepped, where what came
    /// before says nothing.
    pub fn take(&mut self, chz: &Channelizer) {
        chz.noise_profile(&mut self.floor);
    }

    /// Slice by slice across the band, the first at −fs/2.
    pub fn profile(&self) -> &[f64] {
        &self.floor
    }

    /// The whole source's: the middle of its band's slices; a stream's, its mixed audio's.
    pub fn typical(&self) -> f64 {
        if self.audio {
            return self.floor[Stereo::Mix as usize];
        }
        let mut v = self.floor.clone();
        let mid = v.len() / 2;
        *v.select_nth_unstable_by(mid, f64::total_cmp).1
    }

    /// Under a channel: a radio's `offset_hz` from the centre (`wide`: half its width, when that may
    /// fill a slice, [`super::ChannelWidth::wide`]); a stream's audio `pick`.
    pub fn under(&self, offset_hz: f64, wide: Option<f64>, pick: Option<Stereo>) -> f64 {
        if self.audio {
            return self.floor[pick.unwrap_or_default() as usize];
        }
        let n = self.floor.len();
        let slice = |off: f64| ((off + self.fs / 2.0) / self.fs * n as f64).floor();
        // The slice it is in; one wide enough to fill that (which then reads the signal as the
        // floor): the lower of the nearest slices clear of it.
        let own = self.floor[slice(offset_hz).clamp(0.0, n as f64 - 1.0) as usize];
        let Some(half) = wide else { return own };
        let beside = [slice(offset_hz - half) - 1.0, slice(offset_hz + half) + 1.0];
        beside.iter().filter(|&&i| i >= 0.0).filter_map(|&i| self.floor.get(i as usize)).copied().min_by(f64::total_cmp).unwrap_or(own)
    }

    /// How strong what is within ±`half_hz` of `offset_hz` is in `chz`'s latest block, over the noise under it
    /// (`wide` as [`NoiseFloor::under`] has it): its power with that noise taken off, as a ratio (nothing there:
    /// 0.001). None: no floor to measure it by. Every signal-to-noise figure of a scan, and what says a carrier is
    /// up, is this.
    pub fn snr(&self, chz: &Channelizer, offset_hz: f64, half_hz: f64, wide: Option<f64>) -> Option<f64> {
        let noise = self.under(offset_hz, wide, None);
        (noise > 0.0).then(|| ((chz.band_power(offset_hz, half_hz) - noise) / noise).max(1e-3))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use num_complex::Complex32;

    #[test]
    fn slices_stay_wide_enough() {
        for (fs, n) in [(3_200_000.0, 64), (2_400_000.0, 64), (2_048_000.0, 64), (1_024_000.0, 32), (960_000.0, 32), (480_000.0, 16), (240_000.0, 8), (20_000.0, 1)] {
            assert_eq!(slices(fs), n, "{fs}");
        }
    }

    /// A band 960 kHz wide in 32 slices of 30 kHz, each `f` of its number.
    fn band(f: impl Fn(usize) -> f64) -> NoiseFloor {
        let mut b = NoiseFloor::new(false, 960_000.0);
        b.floor.iter_mut().enumerate().for_each(|(i, v)| *v = f(i));
        b
    }

    #[test]
    fn the_floor_under_a_channel_is_its_slices() {
        let b = band(|i| i as f64);
        assert_eq!(b.under(0.0, None, None), 16.0);
        assert_eq!(b.under(-1.0, None, None), 15.0);
        // (Past the band's edges: its outermost.)
        assert_eq!((b.under(-9e6, None, None), b.under(9e6, None, None)), (0.0, 31.0));
        assert_eq!(b.typical(), 16.0);
    }

    /// A 25 kHz channel fills its slice, which then reads as the floor: the slices beside it say.
    #[test]
    fn a_wide_channel_isnt_its_own_floor() {
        let b = band(|i| if i == 16 { 100.0 } else { 1.0 + i as f64 / 100.0 });
        assert_eq!(b.under(15_000.0, None, None), 100.0);
        assert_eq!(b.under(15_000.0, Some(12_500.0), None), 1.15);
        // At the band's edge there is one side only.
        assert_eq!(b.under(-470_000.0, Some(12_500.0), None), 1.01);
    }

    /// A carrier so many dB over the noise in the meter's width measures that, whatever the width, the noise's own
    /// level and the gain: 10 dB is 10, not the 10.4 it would be with the noise left in.
    #[test]
    fn a_signals_ratio_is_without_the_noise() {
        let fs = 960_000.0;
        for (half_hz, db, sigma) in [(3_000.0, 10.0, 0.1f32), (5_000.0, 3.0, 0.1), (5_000.0, 20.0, 0.001)] {
            let mut iq = vec![Complex32::default(); fs as usize];
            crate::nxdn::synth::add_noise(&mut iq, sigma, &mut 7);
            // (Its noise's mean square, measured: the carrier's is that in the meter's width, `db` up.)
            let noise = iq.iter().map(|x| x.norm_sqr() as f64).sum::<f64>() / iq.len() as f64;
            let amp = (noise * 2.0 * half_hz / fs * 10f64.powf(db / 10.0)).sqrt();
            for (i, x) in iq.iter_mut().enumerate() {
                *x += Complex32::from_polar(amp as f32, (std::f64::consts::TAU * 150_000.0 / fs * i as f64 % std::f64::consts::TAU) as f32);
            }
            let (mut chz, mut floor) = (Channelizer::new(fs, 24_000.0, 0.01), NoiseFloor::new(false, fs));
            assert_eq!(floor.snr(&chz, 0.0, half_hz, None), None, "nothing heard yet");
            let (mut at, mut on, mut off, mut n) = (0, 0.0, 0.0, 0.0);
            while at < iq.len() {
                let (used, ran) = chz.feed(&iq[at..]);
                at += used;
                if ran {
                    floor.take(&chz);
                    on += floor.snr(&chz, 150_000.0, half_hz, None).unwrap();
                    off += floor.snr(&chz, -150_000.0, half_hz, None).unwrap();
                    n += 1.0;
                }
            }
            assert!((10.0 * (on / n).log10() - db).abs() < 0.7, "{db} dB read as {:.1}", 10.0 * (on / n).log10());
            assert!(10.0 * (off / n).log10() < -6.0, "noise alone read as {:.1} dB", 10.0 * (off / n).log10());
        }
    }

    #[test]
    fn it_follows_a_change_smoothly() {
        let fs = 240_000.0;
        let mut front = Front::Air(Channelizer::new(fs, 24_000.0, 0.01));
        let mut b = NoiseFloor::new(false, fs);
        let mut seed = 7;
        let mut run = |b: &mut NoiseFloor, sigma: f32, secs: f64| {
            let mut iq = vec![Complex32::default(); (fs * secs) as usize];
            crate::nxdn::synth::add_noise(&mut iq, sigma, &mut seed);
            let mut at = 0;
            while at < iq.len() {
                let (used, ran) = front.air_mut().unwrap().feed(&iq[at..]);
                at += used;
                if ran {
                    b.hear(&front);
                }
            }
            10.0 * b.typical().log10()
        };
        let quiet = run(&mut b, 0.1, 2.0);
        // 20 dB up: not all at once, but within a few seconds.
        let soon = run(&mut b, 1.0, 0.15) - quiet;
        let later = run(&mut b, 1.0, 3.0) - quiet;
        assert!((5.0..19.5).contains(&soon), "{soon:.1} dB");
        assert!((later - 20.0).abs() < 1.0, "{later:.1} dB");
    }
}
