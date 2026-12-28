//! The ETSI / ITU-T basic operators (saturating 16- and 32-bit fixed-point arithmetic, as the
//! standards' reference C has them in basicop2.c), which TETRA's vocoder is written in
//! ([`crate::tetra::acelp`]). Each gives the C's result bit for bit, so a decoder ported line for line stays
//! sample-identical.

pub const MAX_32: i32 = 0x7fff_ffff;

/// To 16 bits, saturating.
pub fn saturate(x: impl Into<i64>) -> i16 {
    x.into().clamp(i16::MIN as i64, i16::MAX as i64) as i16
}
/// To 32 bits, saturating (the standard's L_sat).
pub fn sat32(x: i64) -> i32 {
    x.clamp(i32::MIN as i64, i32::MAX as i64) as i32
}
pub fn l_mult(a: i16, b: i16) -> i32 {
    let p = a as i32 * b as i32;
    if p != 0x4000_0000 { p * 2 } else { MAX_32 }
}
pub fn l_add(a: i32, b: i32) -> i32 {
    a.saturating_add(b)
}
pub fn l_sub(a: i32, b: i32) -> i32 {
    a.saturating_sub(b)
}
pub fn l_mac(acc: i32, a: i16, b: i16) -> i32 {
    l_add(acc, l_mult(a, b))
}
pub fn l_msu(acc: i32, a: i16, b: i16) -> i32 {
    l_sub(acc, l_mult(a, b))
}
pub fn l_shl(mut a: i32, n: i16) -> i32 {
    if n <= 0 {
        return l_shr(a, -(n.max(-32)));
    }
    let mut o = 0;
    for _ in 0..n {
        if a > 0x3fff_ffff {
            return MAX_32;
        }
        if a < (0xc000_0000u32 as i32) {
            return i32::MIN;
        }
        a *= 2;
        o = a;
    }
    o
}
pub fn l_shr(a: i32, n: i16) -> i32 {
    if n < 0 {
        return l_shl(a, -(n.max(-32)));
    }
    if n >= 31 { if a < 0 { -1 } else { 0 } } else { a >> n }
}
pub fn l_shr_r(a: i32, n: i16) -> i32 {
    if n > 31 {
        return 0;
    }
    let mut o = l_shr(a, n);
    if n > 0 && a & (1i32 << (n - 1)) != 0 {
        o = o.wrapping_add(1);
    }
    o
}
pub fn extract_h(a: i32) -> i16 {
    (a >> 16) as i16
}
pub fn round(a: i32) -> i16 {
    extract_h(l_add(a, 0x8000))
}
pub fn norm_l(a: i32) -> i16 {
    if a == 0 {
        return 0;
    }
    if a == -1 {
        return 31;
    }
    let mut v = if a < 0 { !a } else { a };
    let mut n = 0;
    while v < 0x4000_0000 {
        v <<= 1;
        n += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_operators_saturate_like_etsi() {
        assert_eq!(l_mult(-32768, -32768), MAX_32);
        assert_eq!(norm_l(1), 30);
        assert_eq!([norm_l(1), norm_l(0x4000_0000), norm_l(-1), norm_l(0), norm_l(-5)], [30, 0, 31, 0, 28]);
        assert_eq!((l_shr_r(3, 1), l_shr_r(-3, 1), l_shr_r(1, 40), l_shr_r(1, -3), l_shl(1 << 30, 2)), (2, -1, 0, 8, i32::MAX));
        assert_eq!((saturate(70_000i64), sat32(-(1i64 << 40))), (i16::MAX, i32::MIN));
    }
}
