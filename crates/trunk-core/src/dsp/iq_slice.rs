//! A block of a radio's samples in the format its driver sent them, borrowed ([`IqSlice`]): what
//! the engine, the channelizer, the survey, the roll-off profiler, the radio meter and the
//! session's feeders each take, through one `push_iq` (the channelizer's `feed`). A sample format
//! is one variant here and one arm where a consumer reads it, not a method in each.

use num_complex::Complex32;

use super::iq16::I16Scale;

/// A block of I/Q samples as they came.
#[derive(Clone, Copy, Debug)]
pub enum IqSlice<'a> {
    /// 8-bit offset I/Q, interleaved (an RTL-SDR's; a HackRF's signed bytes, offset as sent).
    U8(&'a [u8]),
    /// 16-bit I/Q, interleaved, read as the scale says ([`I16Scale`]).
    I16(&'a [i16], I16Scale),
    /// Real samples at twice the I/Q rate (an Airspy's or RFOne's ADC), two to an I/Q sample: the
    /// channelizer's FFT makes them I/Q.
    Real16(&'a [i16]),
    /// Float I/Q.
    Iq(&'a [Complex32]),
}

impl<'a> IqSlice<'a> {
    /// Its I/Q samples (a real block's: half its samples).
    #[inline]
    pub fn len(&self) -> usize {
        match self {
            IqSlice::U8(b) => b.len() / 2,
            IqSlice::I16(v, _) | IqSlice::Real16(v) => v.len() / 2,
            IqSlice::Iq(v) => v.len(),
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Its values: bytes, 16-bit values or complex samples, as [`IqSlice::skip`] counts them.
    #[inline]
    pub fn values(&self) -> usize {
        match self {
            IqSlice::U8(b) => b.len(),
            IqSlice::I16(v, _) | IqSlice::Real16(v) => v.len(),
            IqSlice::Iq(v) => v.len(),
        }
    }

    /// What's left from value `off` on ([`IqSlice::values`]).
    #[inline]
    pub fn skip(self, off: usize) -> IqSlice<'a> {
        match self {
            IqSlice::U8(b) => IqSlice::U8(&b[off..]),
            IqSlice::I16(v, scale) => IqSlice::I16(&v[off..], scale),
            IqSlice::Real16(v) => IqSlice::Real16(&v[off..]),
            IqSlice::Iq(v) => IqSlice::Iq(&v[off..]),
        }
    }

    /// Its I/Q samples as floats in about [−1, 1], into `out` (as long as it is, from the start).
    /// False for real samples, which need the channelizer's FFT to be I/Q: none are written (an
    /// `Inbox` makes them I/Q before anything else takes them).
    #[inline]
    pub fn to_iq(&self, out: &mut [Complex32]) -> bool {
        match *self {
            IqSlice::U8(b) => super::channelizer::u8_to_iq(b, out),
            IqSlice::I16(v, scale) => super::iq16::to_iq(v, scale, out),
            IqSlice::Iq(v) => out[..v.len()].copy_from_slice(v),
            IqSlice::Real16(_) => return false,
        }
        true
    }

    /// The larger of I/Q sample `k`'s two magnitudes, full scale 1 (8-bit: from 127.5; 16-bit: of
    /// [`I16Scale::full`]; a real block's ADC: of 16 bits).
    #[inline]
    pub fn peak(&self, k: usize) -> f32 {
        let of16 = |v: &[i16], scale: I16Scale| f32::from(v[2 * k].unsigned_abs().max(v[2 * k + 1].unsigned_abs())) / scale.full();
        match *self {
            IqSlice::U8(b) => (f32::from(b[2 * k]) - 127.5).abs().max((f32::from(b[2 * k + 1]) - 127.5).abs()) / 127.5,
            IqSlice::I16(v, scale) => of16(v, scale),
            IqSlice::Real16(v) => of16(v, I16Scale::BITS16),
            IqSlice::Iq(v) => v[k].re.abs().max(v[k].im.abs()),
        }
    }

    /// Whether I/Q sample `k` is clipped: at a rail of its values (0 or 255; [`I16Scale::clips`]; a
    /// real block's ADC read as 16 bits), or a float's past ±0.99. The one rule the radio meter and
    /// the survey count clipping by.
    #[inline]
    pub fn clipped(&self, k: usize) -> bool {
        match *self {
            IqSlice::U8(b) => [b[2 * k], b[2 * k + 1]].iter().any(|&x| x == 0 || x == 255),
            IqSlice::I16(v, scale) => scale.clips(v[2 * k]) || scale.clips(v[2 * k + 1]),
            IqSlice::Real16(v) => I16Scale::BITS16.clips(v[2 * k]) || I16Scale::BITS16.clips(v[2 * k + 1]),
            IqSlice::Iq(v) => v[k].re.abs().max(v[k].im.abs()) >= 0.99,
        }
    }
}

impl<'a> From<&'a [Complex32]> for IqSlice<'a> {
    fn from(v: &'a [Complex32]) -> Self {
        IqSlice::Iq(v)
    }
}

impl<'a> From<&'a Vec<Complex32>> for IqSlice<'a> {
    fn from(v: &'a Vec<Complex32>) -> Self {
        IqSlice::Iq(v)
    }
}

impl<'a, const N: usize> From<&'a [Complex32; N]> for IqSlice<'a> {
    fn from(v: &'a [Complex32; N]) -> Self {
        IqSlice::Iq(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every format is counted in I/Q samples, cut by its values, made float as the channelizer
    /// takes it, and clipped at its rails.
    #[test]
    fn one_slice_for_every_format() {
        let u8s = IqSlice::U8(&[0, 255, 128, 127]);
        let i16s = IqSlice::I16(&[2047, 0, 1024, -1024], I16Scale::BITS12);
        let real = IqSlice::Real16(&[1, 2, 3, 4, 5, 6]);
        let iq = [Complex32::new(0.5, -0.5), Complex32::new(1.0, 0.0)];
        let floats = IqSlice::from(&iq);
        assert_eq!([u8s.len(), i16s.len(), real.len(), floats.len()], [2, 2, 3, 2]);
        assert_eq!([u8s.skip(2).len(), real.skip(4).len(), floats.skip(1).len()], [1, 1, 1]);
        let mut out = [Complex32::default(); 2];
        assert!(!real.to_iq(&mut out), "real samples need the channelizer's FFT");
        assert!(u8s.to_iq(&mut out));
        assert!((out[0].re + 1.0).abs() < 1e-6 && (out[0].im - 1.0).abs() < 1e-6);
        i16s.to_iq(&mut out);
        assert_eq!(out[1], Complex32::new(0.5, -0.5));
        floats.to_iq(&mut out);
        assert_eq!(out, iq);
        assert_eq!([u8s.clipped(0), u8s.clipped(1), i16s.clipped(0), i16s.clipped(1), floats.clipped(0), floats.clipped(1)], [true, false, true, false, false, true]);
        assert_eq!([u8s.peak(0), i16s.peak(1), floats.peak(0), real.peak(2)], [1.0, 0.5, 0.5, 6.0 / 32768.0]);
    }
}
