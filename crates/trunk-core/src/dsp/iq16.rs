//! 16-bit I/Q, interleaved, and how to read it ([`I16Scale`]): a bladeRF's 12-bit values, a USRP's,
//! a SoapySDR device's, a SpyServer's and a cs16 capture's, made float only as the channelizer (or
//! the survey, or the profiler) takes them.

use num_complex::Complex32;

#[cfg(any(target_arch = "x86_64", test))]
use super::simd;

/// How 16-bit I/Q values are read: the bits they hold (2–16: their rails, ±2^(bits−1)), and a gain
/// applied before them to divide out (a SpyServer's digital gain; 1 for the rest). Full scale, read
/// as 1.0, is 2^(bits−1) × gain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct I16Scale {
    bits: u8,
    gain: f32,
}

impl I16Scale {
    /// A bladeRF's (Q11, sc12 unpacked to it too).
    pub const BITS12: I16Scale = I16Scale { bits: 12, gain: 1.0 };
    /// A USRP's, a cs16 capture's.
    pub const BITS16: I16Scale = I16Scale { bits: 16, gain: 1.0 };

    /// Values of `bits` bits (2–16); none past that.
    pub fn bits(bits: u32) -> Option<I16Scale> {
        (2..=16).contains(&bits).then_some(I16Scale { bits: bits as u8, gain: 1.0 })
    }

    /// The same values, `gain` (linear, over 0) applied before them: divided out as they're read.
    pub fn with_gain(self, gain: f32) -> I16Scale {
        I16Scale { gain: if gain > 0.0 { gain } else { 1.0 }, ..self }
    }

    /// The bits its values hold.
    pub fn held(self) -> u32 {
        u32::from(self.bits)
    }

    /// The value read as 1.0.
    pub fn full(self) -> f32 {
        (1u32 << (self.bits - 1)) as f32 * self.gain
    }

    /// The largest value its values reach (and less one, the smallest's magnitude): clipped there.
    pub fn rail(self) -> i32 {
        (1i32 << (self.bits - 1)) - 1
    }

    /// Whether value `x` is clipped: at either rail of the bits held (`rail`, `-rail - 1`), whatever
    /// gain was applied before them (a SpyServer's digital gain clips at the same rails), as an
    /// 8-bit value is at 0 and 255. The one rule the radio meter and the survey count clipping by.
    pub fn clips(self, x: i16) -> bool {
        let (x, rail) = (i32::from(x), self.rail());
        x >= rail || x < -rail
    }

    /// A value as a cs16 file holds it: full scale 32768.
    pub fn to_cs16(self, x: i16) -> i16 {
        if self.gain == 1.0 {
            x << (16 - self.bits)
        } else {
            (f32::from(x) * 32768.0 / self.full()).round().clamp(-32768.0, 32767.0) as i16
        }
    }
}

/// 16-bit I/Q read as `scale` says → complex samples in about [−1, 1].
pub fn to_iq(v: &[i16], scale: I16Scale, x: &mut [Complex32]) {
    #[cfg(target_arch = "x86_64")]
    if simd::avx2() {
        // SAFETY: the CPU has AVX2 and FMA.
        return unsafe { to_iq_avx2(v, scale, x) };
    }
    to_iq_portable(v, scale, x)
}

/// [`to_iq`] compiled for AVX2 and FMA ([`simd`]).
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
fn to_iq_avx2(v: &[i16], scale: I16Scale, x: &mut [Complex32]) {
    to_iq_portable(v, scale, x)
}

#[inline(always)]
fn to_iq_portable(v: &[i16], scale: I16Scale, x: &mut [Complex32]) {
    let k = 1.0 / scale.full();
    for (o, pair) in x.iter_mut().zip(v.chunks_exact(2)) {
        *o = Complex32::new(pair[0] as f32 * k, pair[1] as f32 * k);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As for bytes: the same samples on both paths, at 12 and 16 bits and with a gain, the full scale 1.
    #[test]
    fn same_on_both_paths() {
        let v: Vec<i16> = (0..70_002u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 16) as i16).collect();
        for scale in [I16Scale::BITS12, I16Scale::BITS16, I16Scale::BITS16.with_gain(3.98)] {
            let run = || {
                let mut x = vec![Complex32::default(); v.len() / 2];
                to_iq(&v, scale, &mut x);
                x
            };
            let Some((p, a)) = simd::both(run) else { continue };
            assert!(p.iter().zip(&a).all(|(p, a)| p.re.to_bits() == a.re.to_bits() && p.im.to_bits() == a.im.to_bits()));
        }
        let mut x = [Complex32::default(); 3];
        to_iq(&[-2048, 2047], I16Scale::BITS12, &mut x[..1]);
        to_iq(&[i16::MIN, 16384], I16Scale::BITS16, &mut x[1..2]);
        to_iq(&[16384, -16384], I16Scale::BITS16.with_gain(2.0), &mut x[2..]);
        assert_eq!(x, [Complex32::new(-1.0, 2047.0 / 2048.0), Complex32::new(-1.0, 0.5), Complex32::new(0.25, -0.25)]);
    }

    /// Only 2–16 bits; full scale, rails and a cs16 file's values follow from them and the gain.
    #[test]
    fn scales() {
        assert_eq!(I16Scale::bits(12), Some(I16Scale::BITS12));
        assert_eq!([I16Scale::bits(0), I16Scale::bits(1), I16Scale::bits(17)], [None; 3]);
        assert_eq!((I16Scale::BITS12.full(), I16Scale::BITS12.rail()), (2048.0, 2047));
        assert_eq!((I16Scale::BITS16.full(), I16Scale::BITS16.rail()), (32768.0, 32767));
        assert_eq!(I16Scale::BITS16.with_gain(2.0).full(), 65536.0);
        assert_eq!(I16Scale::BITS16.with_gain(0.0), I16Scale::BITS16, "no gain: none divided out");
        assert_eq!([-2048, 2047, 1].map(|x| I16Scale::BITS12.to_cs16(x)), [-32768, 32752, 16]);
        assert_eq!([100, -100].map(|x| I16Scale::BITS16.to_cs16(x)), [100, -100]);
        assert_eq!([20000, -32768].map(|x| I16Scale::BITS16.with_gain(2.0).to_cs16(x)), [10000, -16384]);
        // Clipped at the rails of the bits held, a gain applied before them or not.
        assert_eq!([-2048, -2047, 2047, 2046, 0].map(|x| I16Scale::BITS12.clips(x)), [true, false, true, false, false]);
        for scale in [I16Scale::BITS16, I16Scale::BITS16.with_gain(3.98)] {
            assert_eq!([i16::MIN, i16::MAX, 32766, -32767].map(|x| scale.clips(x)), [true, true, false, false], "{scale:?}");
        }
    }
}
