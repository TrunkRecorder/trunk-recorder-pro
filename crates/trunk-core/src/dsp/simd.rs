//! x86-64: a few hot loops also have a copy compiled for AVX2 and FMA, used
//! when the CPU has both, as rustfft already does for its FFTs. The copy is
//! the same code with those instructions allowed, so the compiler can use
//! wider vectors. It's meant to compute the same results, bit for bit, since
//! Rust never fuses a multiply and an add on its own; the `same_on_both_paths`
//! tests check that for the code they cover. Other targets, and x86 CPUs
//! without AVX2, run the portable code; `TRUNK_PRO_SIMD=portable` chooses it
//! on any CPU. Which loops: where
//! `perf/gate.py` showed a `-C target-cpu=x86-64-v3` build saving the most
//! instructions.
//!
//! A copy is a function with `#[target_feature(enable = "avx2,fma")]` that
//! calls the portable body, marked `#[inline(always)]` so it's compiled again
//! inside it; calling the copy is `unsafe` only because the CPU must have
//! those instructions:
//!
//! ```text
//! pub fn work(&mut self, x: &[f32]) {
//!     #[cfg(target_arch = "x86_64")]
//!     if simd::avx2() {
//!         // SAFETY: the CPU has AVX2 and FMA.
//!         return unsafe { self.work_avx2(x) };
//!     }
//!     self.work_portable(x)
//! }
//!
//! #[cfg(target_arch = "x86_64")]
//! #[target_feature(enable = "avx2,fma")]
//! fn work_avx2(&mut self, x: &[f32]) {
//!     self.work_portable(x)
//! }
//!
//! #[inline(always)]
//! fn work_portable(&mut self, x: &[f32]) { … }
//! ```
//!
//! The multi-symbol detector (`msd.rs`) is the exception: one macro makes its
//! two copies, since forcing its helpers inline made its portable code slower.

#[cfg(target_arch = "x86_64")]
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

/// 0: not looked yet, 1: portable, 2: AVX2 + FMA. Set once, by the first look.
#[cfg(target_arch = "x86_64")]
static PATH: AtomicU8 = AtomicU8::new(0);

// A test's choice of path for its own thread only (see `both`).
#[cfg(test)]
thread_local! {
    static TEST_PATH: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether to take the AVX2 + FMA copies: the CPU has both and
/// `TRUNK_PRO_SIMD=portable` isn't set. Looked up once, at the first call;
/// after that one load and compare, inlined at every call.
#[inline(always)]
pub fn avx2() -> bool {
    #[cfg(test)]
    if let Some(p) = TEST_PATH.with(|c| c.get()) {
        return p;
    }
    #[cfg(target_arch = "x86_64")]
    return match PATH.load(Relaxed) {
        1 => false,
        2 => true,
        _ => detect(),
    };
    #[cfg(not(target_arch = "x86_64"))]
    return false;
}

/// The path [`avx2`] takes and why, for the log at startup: "AVX2 + FMA", or
/// "portable (…)" with the reason. (Makes the first look if none was made yet.)
pub fn describe() -> &'static str {
    #[cfg(target_arch = "x86_64")]
    return if avx2() {
        "AVX2 + FMA"
    } else if std::env::var_os("TRUNK_PRO_SIMD").is_some_and(|v| v == "portable") {
        "portable (TRUNK_PRO_SIMD=portable)"
    } else {
        "portable (this CPU has no AVX2 or no FMA)"
    };
    #[cfg(not(target_arch = "x86_64"))]
    return "portable (not x86-64)";
}

/// The first look: the CPU's features and the environment.
#[cfg(target_arch = "x86_64")]
#[cold]
#[inline(never)]
fn detect() -> bool {
    let forced = std::env::var_os("TRUNK_PRO_SIMD").is_some_and(|v| v == "portable");
    let yes = !forced && std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma");
    PATH.store(if yes { 2 } else { 1 }, Relaxed);
    yes
}

/// Both paths' results for `f`, portable first, chosen for this thread only
/// (other tests keep running on the process's path). `None` when the AVX2 path
/// isn't available here (no AVX2, not x86, or `TRUNK_PRO_SIMD=portable`) —
/// unless `TRUNK_PRO_SIMD_REQUIRE=avx2` is set, when that's a failure, so a run
/// meant to compare both paths can't pass by skipping.
#[cfg(test)]
pub(crate) fn both<T>(mut f: impl FnMut() -> T) -> Option<(T, T)> {
    let set = |v: Option<bool>| TEST_PATH.with(|c| c.set(v));
    set(None);
    let accelerated = avx2();
    set(Some(false));
    let p = f();
    let r = if accelerated {
        set(Some(true));
        Some((p, f()))
    } else {
        None
    };
    set(None);
    if r.is_none() && std::env::var_os("TRUNK_PRO_SIMD_REQUIRE").is_some_and(|v| v == "avx2") {
        panic!("TRUNK_PRO_SIMD_REQUIRE=avx2, but the AVX2 path isn't available here");
    }
    r
}
