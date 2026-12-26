//! Vector kernels. The release build targets plain x86-64, so AVX2 is picked at run time:
//! the `#[target_feature]` functions are only called after `has_avx2()` said yes. NEON belongs to every
//! aarch64 CPU and needs no check.

use super::{Accumulator, HIDDEN, QA};

pub fn has_avx2() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        // AQUEVAL_NO_AVX2 forces the scalar kernels, so tests can cover CPUs without AVX2.
        std::is_x86_feature_detected!("avx2") && std::env::var_os("AQUEVAL_NO_AVX2").is_none()
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

/// Hints the CPU to load the cache line at `p`. A prefetch never faults, so any pointer is fine.
#[inline(always)]
pub fn prefetch<T>(p: *const T) {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: SSE is part of x86-64, and the hint does not access the memory architecturally.
    unsafe {
        use std::arch::x86_64::{_mm_prefetch, _MM_HINT_T0};
        _mm_prefetch::<_MM_HINT_T0>(p as *const i8);
    }
    #[cfg(target_arch = "aarch64")]
    // SAFETY: as above.
    unsafe {
        std::arch::asm!("prfm pldl1keep, [{}]", in(reg) p, options(nostack, preserves_flags, readonly));
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    let _ = p;
}

/// Σ clamp(acc, 0, QA)² · w, the SCReLU output layer for one perspective.
#[inline]
pub fn screlu_dot_scalar(acc: &Accumulator, w: &Accumulator) -> i64 {
    let mut sum = 0i64;
    for (&a, &w) in acc.vals.iter().zip(w.vals.iter()) {
        let c = (a as i32).clamp(0, QA);
        // c² · w fits in i32: 255² · 32767 < 2³¹.
        sum += (c * c * w as i32) as i64;
    }
    sum
}

/// AVX2 version of `screlu_dot_scalar`. Requires every |w| ≤ 128 so that c · w fits in i16.
///
/// # Safety
/// The CPU must support AVX2.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
pub unsafe fn screlu_dot_avx2(acc: &Accumulator, w: &Accumulator) -> i64 {
    use std::arch::x86_64::*;
    let zero = _mm256_setzero_si256();
    let qa = _mm256_set1_epi16(QA as i16);
    let mut sum = _mm256_setzero_si256();
    for i in (0..HIDDEN).step_by(16) {
        // Accumulator is 64-byte aligned and HIDDEN is a multiple of 16: aligned loads.
        let a = _mm256_load_si256(acc.vals.as_ptr().add(i) as *const __m256i);
        let wv = _mm256_load_si256(w.vals.as_ptr().add(i) as *const __m256i);
        let c = _mm256_min_epi16(_mm256_max_epi16(a, zero), qa);
        // (c · w) · c: the first product stays in i16, madd widens the second to i32 pairs.
        let cw = _mm256_mullo_epi16(c, wv);
        sum = _mm256_add_epi32(sum, _mm256_madd_epi16(cw, c));
    }
    let lo = _mm256_cvtepi32_epi64(_mm256_castsi256_si128(sum));
    let hi = _mm256_cvtepi32_epi64(_mm256_extracti128_si256::<1>(sum));
    let s = _mm256_add_epi64(lo, hi);
    let mut lanes = [0i64; 4];
    _mm256_storeu_si256(lanes.as_mut_ptr() as *mut __m256i, s);
    lanes.iter().sum()
}

/// NEON version of `screlu_dot_scalar`, with the same limit |w| ≤ 128 as the AVX2 one. (The compiler does not
/// find the i16 product on its own: it widens every step of the scalar loop to i32 and the sum to i64.)
#[cfg(target_arch = "aarch64")]
pub fn screlu_dot_neon(acc: &Accumulator, w: &Accumulator) -> i64 {
    use std::arch::aarch64::*;
    // SAFETY: every aarch64 CPU has NEON; HIDDEN is a multiple of 16, so all loads stay inside the arrays.
    unsafe {
        let (zero, qa) = (vdupq_n_s16(0), vdupq_n_s16(QA as i16));
        // Each i32 lane adds up HIDDEN / 16 products of at most 255² · 128.
        let mut sum = [vdupq_n_s32(0); 4];
        for i in (0..HIDDEN).step_by(16) {
            for k in 0..2 {
                let c = vminq_s16(vmaxq_s16(vld1q_s16(acc.vals.as_ptr().add(i + 8 * k)), zero), qa);
                let cw = vmulq_s16(c, vld1q_s16(w.vals.as_ptr().add(i + 8 * k)));
                sum[2 * k] = vmlal_s16(sum[2 * k], vget_low_s16(cw), vget_low_s16(c));
                sum[2 * k + 1] = vmlal_high_s16(sum[2 * k + 1], cw, c);
            }
        }
        sum.iter().map(|&s| vaddlvq_s32(s)).sum()
    }
}

/// dst = src + Σ adds − Σ subs, element-wise with i16 wraparound.
#[inline(always)]
fn update_body<const A: usize, const S: usize>(
    dst: &mut Accumulator,
    src: &Accumulator,
    adds: [&Accumulator; A],
    subs: [&Accumulator; S],
) {
    for i in 0..HIDDEN {
        let mut v = src.vals[i];
        for a in adds {
            v = v.wrapping_add(a.vals[i]);
        }
        for s in subs {
            v = v.wrapping_sub(s.vals[i]);
        }
        dst.vals[i] = v;
    }
}

/// The same loop compiled with AVX2 enabled, so LLVM vectorises it 16 lanes wide.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn update_avx2<const A: usize, const S: usize>(
    dst: &mut Accumulator,
    src: &Accumulator,
    adds: [&Accumulator; A],
    subs: [&Accumulator; S],
) {
    update_body(dst, src, adds, subs)
}

#[inline(always)]
pub fn update<const A: usize, const S: usize>(
    avx2: bool,
    dst: &mut Accumulator,
    src: &Accumulator,
    adds: [&Accumulator; A],
    subs: [&Accumulator; S],
) {
    #[cfg(target_arch = "x86_64")]
    if avx2 {
        // SAFETY: `avx2` is only true when `has_avx2()` returned true.
        return unsafe { update_avx2(dst, src, adds, subs) };
    }
    let _ = avx2;
    update_body(dst, src, adds, subs)
}

#[cfg(all(test, any(target_arch = "x86_64", target_arch = "aarch64")))]
mod tests {
    use super::*;
    use crate::board::zobrist::SplitMix64;

    fn random_acc(rng: &mut SplitMix64, range: i64) -> Accumulator {
        let mut acc = Accumulator::ZERO;
        for v in acc.vals.iter_mut() {
            *v = ((rng.next_u64() % (2 * range as u64 + 1)) as i64 - range) as i16;
        }
        acc
    }

    #[cfg(target_arch = "aarch64")]
    #[test]
    fn neon_kernel_matches_scalar() {
        let mut rng = SplitMix64::new(11);
        for _ in 0..50 {
            let (acc, w) = (random_acc(&mut rng, 600), random_acc(&mut rng, 128));
            assert_eq!(screlu_dot_scalar(&acc, &w), screlu_dot_neon(&acc, &w));
        }
        // The largest sums possible, both signs.
        for w in [128, -128] {
            let (acc, w) = (Accumulator { vals: [i16::MAX; HIDDEN] }, Accumulator { vals: [w; HIDDEN] });
            assert_eq!(screlu_dot_scalar(&acc, &w), screlu_dot_neon(&acc, &w));
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn avx2_kernels_match_scalar() {
        if !has_avx2() {
            return;
        }
        let mut rng = SplitMix64::new(11);
        for _ in 0..50 {
            let acc = random_acc(&mut rng, 600);
            let w = random_acc(&mut rng, 128);
            assert_eq!(screlu_dot_scalar(&acc, &w), unsafe { screlu_dot_avx2(&acc, &w) });

            let (a1, a2, s1, s2) = (random_acc(&mut rng, 300), random_acc(&mut rng, 300), random_acc(&mut rng, 300), random_acc(&mut rng, 300));
            let (mut x, mut y) = (Accumulator::ZERO, Accumulator::ZERO);
            update(false, &mut x, &acc, [&a1, &a2], [&s1, &s2]);
            update(true, &mut y, &acc, [&a1, &a2], [&s1, &s2]);
            assert_eq!(x, y);
        }
    }
}
