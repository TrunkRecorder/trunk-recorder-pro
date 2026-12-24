//! Sample formats of captures and drivers → float IQ.

use trunk_core::dsp::iq16::I16Scale;
use trunk_core::dsp::iq_slice::IqSlice;
use trunk_core::Complex32;

use crate::config::SampleFormat;

/// `cs16` bytes (little-endian) → the 16-bit values, I and Q interleaved.
pub fn i16s(bytes: &[u8]) -> impl Iterator<Item = i16> + '_ {
    bytes.as_chunks::<2>().0.iter().map(|&b| i16::from_le_bytes(b))
}

/// Interleaved I/Q bytes in `format` → complex samples in about [−1, 1] (8- and 16-bit ones as
/// the channelizer reads them: [`IqSlice::to_iq`]).
pub fn to_iq(format: SampleFormat, bytes: &[u8]) -> Vec<Complex32> {
    let v: Vec<i16>;
    let s = match format {
        SampleFormat::Cu8 => IqSlice::U8(bytes),
        SampleFormat::Cs16 => {
            v = i16s(bytes).collect();
            IqSlice::I16(&v, I16Scale::BITS16)
        }
        SampleFormat::Cf32 => {
            return bytes.chunks_exact(8).map(|c| Complex32::new(f32::from_le_bytes([c[0], c[1], c[2], c[3]]), f32::from_le_bytes([c[4], c[5], c[6], c[7]]))).collect();
        }
    };
    let mut iq = vec![Complex32::default(); s.len()];
    s.to_iq(&mut iq);
    iq
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        let u8s = to_iq(SampleFormat::Cu8, &[0, 255, 128, 127]);
        assert_eq!(u8s.len(), 2);
        assert!((u8s[0].re + 1.0).abs() < 1e-6 && (u8s[0].im - 1.0).abs() < 1e-6);
        let s16 = to_iq(SampleFormat::Cs16, &[0x00, 0x40, 0x00, 0xc0]);
        assert_eq!(s16, vec![Complex32::new(0.5, -0.5)]);
        let mut b = Vec::new();
        b.extend_from_slice(&0.25f32.to_le_bytes());
        b.extend_from_slice(&(-0.75f32).to_le_bytes());
        b.push(9); // a partial sample is dropped
        assert_eq!(to_iq(SampleFormat::Cf32, &b), vec![Complex32::new(0.25, -0.75)]);
        assert_eq!(SampleFormat::from_path("x.cfile"), SampleFormat::Cf32);
        assert_eq!(SampleFormat::from_path("x.SC16"), SampleFormat::Cs16);
        assert_eq!(SampleFormat::from_path("x.cu8"), SampleFormat::Cu8);
    }

    #[test]
    fn sources_left_at_their_defaults() {
        // A capture's format, left out: by its extension.
        let c: crate::Config = serde_json::from_str(r#"{"sources":[{"type":"file","path":"a.cf32","centerHz":1,"rateHz":2400000,"realtime":true}]}"#).unwrap();
        assert!(matches!(&c.sources[0].kind, crate::config::SourceKind::File { format: None, path, .. } if SampleFormat::of(None, path) == SampleFormat::Cf32));
        let c: crate::Config = serde_json::from_str(r#"{"sources":[{"type":"airspy","centerHz":1,"rateHz":6000000}]}"#).unwrap();
        assert!(matches!(c.sources[0].kind, crate::config::SourceKind::Airspy { gains: crate::config::AirspyGains { gain_step: 14, .. }, .. }));
        let c: crate::Config = serde_json::from_str(r#"{"sources":[{"type":"soapy","centerHz":1,"rateHz":8000000}]}"#).unwrap();
        assert!(matches!(&c.sources[0].kind, crate::config::SourceKind::Soapy { args, gain_db: None, .. } if args.is_empty()));
        let c: crate::Config = serde_json::from_str(r#"{"sources":[{"type":"bladerf","centerHz":1,"rateHz":10000000}]}"#).unwrap();
        assert!(matches!(&c.sources[0].kind, crate::config::SourceKind::Bladerf { serial, bandwidth_hz, gain_db, agc: false, bias_tee: false, .. } if serial.is_empty() && *bandwidth_hz == 0.0 && *gain_db == 30.0));
    }
}
