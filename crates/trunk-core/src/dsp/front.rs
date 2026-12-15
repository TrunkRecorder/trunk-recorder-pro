//! What a source's samples go into: a [`Channelizer`] (a radio's IQ, which
//! every kind of channel is cut from) or an [`AudioIn`] (a stream's audio,
//! demodulated already, which only conventional channels with no frequency
//! hear). The engine's sources and the conventional channels both hold this
//! one type; what is the same of the two (time, blocks, the noise floor) is
//! asked here.

use num_complex::Complex32;

use super::audio_in::{AudioIn, Stereo};
use super::channelizer::{floor_slices, Channelizer, HeadId};

/// How many slices the noise floor of a source is taken in: a radio's band's
/// at `fs` ([`floor_slices`]); a stream's (`audio`) mix, left and right.
pub fn slices(audio: bool, fs: f64) -> usize {
    if audio { Stereo::ALL.len() } else { floor_slices(fs) }
}

pub enum Front {
    Air(Channelizer),
    Audio(AudioIn),
}

/// A channel's samples for a block: a radio's IQ (its head's), or a stream's audio; or, for a
/// whole block of gap ([`Channelizer::skipped`]), none: how many went by.
pub enum Samples {
    Iq(Vec<Complex32>),
    Audio(Vec<f32>),
    Gap(usize),
}

impl Samples {
    pub fn len(&self) -> usize {
        match self {
            Samples::Iq(v) => v.len(),
            Samples::Audio(v) => v.len(),
            Samples::Gap(n) => *n,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Front {
    /// Samples in per second, Hz.
    pub fn fs(&self) -> f64 {
        match self {
            Front::Air(c) => c.fs(),
            Front::Audio(a) => a.fs(),
        }
    }

    /// Samples taken so far: the next block's start.
    pub fn sample_position(&self) -> u64 {
        match self {
            Front::Air(c) => c.sample_position(),
            Front::Audio(a) => a.sample_position(),
        }
    }

    /// Seconds one block is.
    pub fn block_seconds(&self) -> f64 {
        match self {
            Front::Air(c) => c.block_seconds(),
            Front::Audio(a) => a.block_seconds(),
        }
    }

    /// A channel's sample rate, Hz.
    pub fn output_rate(&self) -> f64 {
        match self {
            Front::Air(c) => c.output_rate(),
            Front::Audio(a) => a.fs(),
        }
    }

    /// How many slices its noise floor is taken in ([`slices`]).
    pub fn floor_slices(&self) -> usize {
        slices(matches!(self, Front::Audio(_)), self.fs())
    }

    /// The power a channel's head (or a stream's audio) carries of noise of
    /// `floor` per slice, over `bandwidth_hz` ([`Channelizer::noise_in_band`]):
    /// a stream's floor is its audio's power already.
    pub fn noise_in_band(&self, floor: f64, bandwidth_hz: f64) -> f64 {
        match self {
            Front::Air(c) => c.noise_in_band(floor, bandwidth_hz),
            Front::Audio(_) => floor,
        }
    }

    /// The power `db` above it: what a squelch or carrier meter compares against ([`Channelizer::threshold`]).
    pub fn threshold(&self, floor: f64, bandwidth_hz: f64, db: f64) -> f32 {
        (self.noise_in_band(floor, bandwidth_hz) * 10f64.powf(db / 10.0)) as f32
    }

    /// Its noise floor, slice by slice ([`Channelizer::noise_profile`], [`AudioIn::noise_profile`]).
    pub fn noise_profile(&self, out: &mut [f64]) {
        match self {
            Front::Air(c) => c.noise_profile(out),
            Front::Audio(a) => a.noise_profile(out),
        }
    }

    /// A channel's power this block: a radio's over ±`half_width_hz` at `offset_hz`
    /// ([`Channelizer::band_power`]), a stream's audio `pick` ([`AudioIn::power`]). None: a
    /// stream's channel that picks none.
    pub fn power(&self, offset_hz: f64, half_width_hz: f64, pick: Option<Stereo>) -> Option<f64> {
        match (self, pick) {
            (Front::Audio(a), Some(pick)) => Some(a.power(pick)),
            (Front::Air(c), _) => Some(c.band_power(offset_hz, half_width_hz)),
            (Front::Audio(_), None) => None,
        }
    }

    /// A channel's samples this block: its `head`'s (a radio's), its audio `pick` (a stream's).
    /// None: it has neither here.
    pub fn output(&self, head: Option<HeadId>, pick: Option<Stereo>) -> Option<Samples> {
        match (self, head, pick) {
            (Front::Air(c), Some(head), _) if c.skipped() => c.head_block(head).map(Samples::Gap),
            (Front::Air(c), Some(head), _) => c.output(head).map(|iq| Samples::Iq(iq.to_vec())),
            (Front::Audio(a), _, Some(pick)) => Some(Samples::Audio(a.output(pick).to_vec())),
            _ => None,
        }
    }

    /// The block that just ran was a whole block of gap ([`Channelizer::skipped`]): a channel's
    /// head had nothing, and these many samples of it went by. None: it ran (a stream's always do).
    pub fn skipped(&self, head: HeadId) -> Option<usize> {
        match self {
            Front::Air(c) if c.skipped() => c.head_block(head),
            _ => None,
        }
    }

    /// Open a channel, `preroll_s` of what came before replayed: a head at `offset_hz`,
    /// `cutoff_hz` wide, in a radio's channelizer; a stream's audio `pick`. Its head (a
    /// radio's), what's replayed, and the sample that starts at. None: a stream's channel
    /// that picks none.
    pub fn open(&mut self, offset_hz: f64, cutoff_hz: f64, pick: Option<Stereo>, preroll_s: f64) -> Option<(Option<HeadId>, Samples, u64)> {
        match (self, pick) {
            (Front::Audio(a), Some(pick)) => {
                let (pre, start) = a.preroll(pick, preroll_s);
                Some((None, Samples::Audio(pre), start))
            }
            (Front::Air(c), _) => {
                let (head, pre, start) = c.add_head(offset_hz, cutoff_hz, preroll_s);
                Some((Some(head), Samples::Iq(pre), start))
            }
            (Front::Audio(_), None) => None,
        }
    }

    /// A radio's channelizer (None: a stream).
    pub fn air(&self) -> Option<&Channelizer> {
        match self {
            Front::Air(c) => Some(c),
            Front::Audio(_) => None,
        }
    }

    pub fn air_mut(&mut self) -> Option<&mut Channelizer> {
        match self {
            Front::Air(c) => Some(c),
            Front::Audio(_) => None,
        }
    }
}
