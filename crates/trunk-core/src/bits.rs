//! Bit helpers the protocols share: MSB-first bit fields, CRCs, and a convolutional code's encoder
//! and Viterbi decoder.

/// Bits `a..b` of `buf`, MSB first (bit 0 is the top bit of byte 0).
pub fn field(buf: &[u8], a: usize, b: usize) -> u32 {
    (a..b).fold(0, |v, i| v << 1 | (buf[i / 8] >> (7 - i % 8) & 1) as u32)
}

/// A `width`-bit CRC of `bits` (MSB first, one bit per byte), the register preset to `preset`.
pub fn crc(bits: &[u8], width: u32, poly: u32, preset: u32) -> u32 {
    let mask = (1u32 << width) - 1;
    let top = 1u32 << (width - 1);
    let mut r = preset & mask;
    for &b in bits {
        let fb = (b as u32 & 1) ^ (r & top != 0) as u32;
        r = (r << 1) & mask;
        if fb != 0 {
            r ^= poly;
        }
    }
    r
}

/// CRC-32 (x³²+x²⁶+x²³+x²²+x¹⁶+x¹²+x¹¹+x¹⁰+x⁸+x⁷+x⁵+x⁴+x²+x+1, init 0, not inverted) of
/// `data`, MSB first. A P25 packet's CRC is it inverted ([`crate::p25::mbt::crc32`]); a DMR
/// packet's takes each pair of octets low one first ([`crate::dmr::data`]).
pub fn crc32(data: impl IntoIterator<Item = u8>) -> u32 {
    let mut crc = 0u32;
    for b in data {
        crc ^= (b as u32) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 { crc << 1 ^ 0x04c1_1db7 } else { crc << 1 };
        }
    }
    crc
}

/// Bytes as lowercase hex.
pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// CRC-CCITT (x¹⁶+x¹²+x⁵+1, init 0, inverted: CRC-16/GSM) of `bits`, one bit per byte.
pub fn crc_ccitt(bits: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &b in bits {
        crc = if (crc >> 15) as u8 ^ (b & 1) != 0 { crc << 1 ^ 0x1021 } else { crc << 1 };
    }
    !crc
}

/// [`crc_ccitt`] of `data`'s bits, MSB first.
pub fn crc_ccitt_bytes(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { crc << 1 ^ 0x1021 } else { crc << 1 };
        }
    }
    !crc
}

/// Soft Viterbi over a K=5 (16-state) convolutional code, N bits a step (+ a 1, − a 0, 0 unknown or
/// punctured), from state 0 to state 0 (the zero tail): the input bits, tail included. `code`: its N
/// bits for input `b` from encoder state `st` (bit k: the input k + 1 steps ago). NXDN's R=½ code,
/// TETRA's R=¼ and R=⅓ mother codes.
pub fn viterbi<const N: usize>(soft: &[f32], code: impl Fn(u8, u8) -> [u8; N]) -> Vec<u8> {
    let n = soft.len() / N;
    let mut metric = [f32::NEG_INFINITY; 16];
    metric[0] = 0.0;
    // Survivor: for each step and state, the predecessor's high bit (the
    // state is the last 4 inputs; the input itself is its low bit).
    let mut from = vec![[0u8; 16]; n];
    for (t, s) in soft.as_chunks::<N>().0.iter().enumerate() {
        let mut next = [f32::NEG_INFINITY; 16];
        for st in 0..16u8 {
            let m0 = metric[st as usize];
            if m0 == f32::NEG_INFINITY {
                continue;
            }
            for b in 0..2u8 {
                // (Summed in order onto the metric: the same float sums whatever N is.)
                let m = code(st, b).iter().zip(s).fold(m0, |m, (&c, &v)| m + if c != 0 { v } else { -v });
                let ns = ((st << 1 | b) & 15) as usize;
                if m > next[ns] {
                    next[ns] = m;
                    from[t][ns] = st >> 3;
                }
            }
        }
        metric = next;
    }
    let mut st = 0u8;
    let mut out = vec![0u8; n];
    for t in (0..n).rev() {
        out[t] = st & 1;
        st = st >> 1 | from[t][st as usize] << 3;
    }
    out
}

/// The K=5 convolutional encoder [`viterbi`] decodes, from state 0: `code`'s N bits for each input
/// bit (as [`viterbi`] takes it).
pub fn conv_encode<const N: usize>(bits: &[u8], code: impl Fn(u8, u8) -> [u8; N]) -> Vec<u8> {
    let mut st = 0u8;
    let mut out = Vec::with_capacity(bits.len() * N);
    for &b in bits {
        out.extend(code(st, b & 1));
        st = (st << 1 | (b & 1)) & 15;
    }
    out
}

/// How many of the known bits of `soft` (as [`viterbi`] takes them: 0 unknown or punctured) `coded`
/// disagrees with: with `coded` the decoded bits encoded again ([`conv_encode`]), the bits the
/// decoder corrected.
pub fn corrected(soft: &[f32], coded: &[u8]) -> u32 {
    coded.iter().zip(soft).filter(|&(&b, &s)| s != 0.0 && (b != 0) != (s > 0.0)).count() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unpack(bytes: &[u8]) -> Vec<u8> {
        bytes.iter().flat_map(|&b| (0..8).rev().map(move |i| b >> i & 1)).collect()
    }

    #[test]
    fn crc_ccitt_matches_the_reference() {
        // CRC-16/GSM: "123456789" → 0xCE3C.
        assert_eq!(crc_ccitt_bytes(b"123456789"), 0xce3c);
        assert_eq!(crc_ccitt(&unpack(b"123456789")), 0xce3c);
        let data: Vec<u8> = (0..40u32).map(|i| (i * 37 + 11) as u8).collect();
        for n in 0..data.len() {
            assert_eq!(crc_ccitt(&unpack(&data[..n])), crc_ccitt_bytes(&data[..n]));
        }
    }

    #[test]
    fn fields() {
        let b = [0b1010_0000, 0xff, 0x01];
        assert_eq!(field(&b, 0, 3), 0b101);
        assert_eq!(field(&b, 4, 12), 0x0f);
        assert_eq!(field(&b, 16, 24), 1);
        assert_eq!(field(&b, 5, 5), 0);
    }
}
