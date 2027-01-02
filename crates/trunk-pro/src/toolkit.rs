//! What the analysis tools (`tool.rs`, `dmrtool.rs`, `nxdntool.rs`, `snrtool.rs`) share:
//! reading a capture named on the command line, feeding it through a channelizer,
//! bytes as hex (and SHA-256 digests, which the recorder's own code checks and
//! keeps that way too), and the file a tool writes decoded audio or IQ to.

use std::fs::File;
use std::io::{BufWriter, Write};

use sha2::{Digest, Sha256};
use trunk_core::dsp::iq_slice::IqSlice;
use trunk_core::dsp::Channelizer;

use crate::{die, Args};

/// A raw `cu8` capture and what the command line says about it.
pub struct Capture {
    pub iq: Vec<u8>,
    /// Sample rate (`--rate`, or `--fs`).
    pub fs: f64,
    /// Centre frequency (`--center`).
    pub center: f64,
}

impl Capture {
    /// The capture named by the first argument after the tool's name, whole.
    pub fn from_args(a: &Args, what: &str) -> Capture {
        let path = a.positional.get(1).unwrap_or_else(|| die(&format!("tool {what}: no capture")));
        let iq = std::fs::read(path).unwrap_or_else(|e| die(&format!("{path}: {e}")));
        Capture { iq, fs: a.num("fs", a.num("rate", 2_400_000.0)), center: a.num("center", 0.0) }
    }

    /// The same, cut to `--seconds` when that is given.
    pub fn from_args_seconds(a: &Args, what: &str) -> Capture {
        let mut cap = Capture::from_args(a, what);
        if let Some(s) = a.get("seconds").and_then(|v| v.parse::<f64>().ok()) {
            cap.iq.truncate((s * cap.fs) as usize * 2);
        }
        cap
    }

    /// The channel centres a scan tries: every `step` Hz across what the radio passes
    /// (`--guard` Hz kept clear at each edge, the recorder's default otherwise).
    pub fn raster(&self, a: &Args, step: f64) -> impl Iterator<Item = f64> + use<> {
        let span = trunk_core::trunk::usable_half_width(self.fs, a.num("guard", trunk_core::trunk::DEFAULT_GUARD_HZ));
        let (first, last) = (((self.center - span) / step).ceil() as i64, ((self.center + span) / step).floor() as i64);
        (first..=last).map(move |k| k as f64 * step)
    }

    /// Seconds of air in the capture.
    pub fn air(&self) -> f64 {
        self.iq.len() as f64 / 2.0 / self.fs
    }

    /// Run the capture through the channelizer, calling `each` whenever its heads have new output.
    pub fn channelize(&self, chz: &mut Channelizer, mut each: impl FnMut(&Channelizer)) {
        let mut off = 0;
        while off < self.iq.len() {
            let (used, ran) = chz.feed(IqSlice::U8(&self.iq[off..]));
            off += used;
            if ran {
                each(chz);
            }
            if used == 0 {
                break;
            }
        }
    }
}

pub use trunk_core::bits::hex;

/// Hex (either case) as bytes; None if it isn't.
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    // (Hex digits alone: from_str_radix takes "+f" for 0x0f, so one MAC could be written two ways.)
    if s.len() % 2 != 0 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// The SHA-256 of `b`, as lowercase hex.
pub fn sha256_hex(b: &[u8]) -> String {
    hex(&Sha256::digest(b))
}

/// `s` with every byte but letters, digits, `-`, `_` and `~` as `%XX`.
pub fn percent_encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// "%20" → " "; None for bad escapes or bytes that aren't UTF-8.
pub fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        if b[i] == b'%' {
            out.push(u8::from_str_radix(s.get(i + 1..i + 3)?, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A file a tool writes samples to (`--audio out.f32`, `--iq out.cf32`).
pub struct AudioOut(BufWriter<File>);

impl AudioOut {
    /// The file named by `--<key>`, if the option is given.
    pub fn open(a: &Args, key: &str) -> Option<AudioOut> {
        a.get(key).map(|p| AudioOut(BufWriter::new(File::create(p).unwrap_or_else(|e| die(&format!("{p}: {e}"))))))
    }

    /// Audio samples as 32-bit little-endian floats.
    pub fn samples(&mut self, buf: &[f32]) {
        for v in buf {
            let _ = self.0.write_all(&v.to_le_bytes());
        }
    }

    /// IQ as interleaved 32-bit little-endian floats.
    pub fn iq(&mut self, iq: &[num_complex::Complex32]) {
        for c in iq {
            let _ = self.0.write_all(&c.re.to_le_bytes());
            let _ = self.0.write_all(&c.im.to_le_bytes());
        }
    }
}
