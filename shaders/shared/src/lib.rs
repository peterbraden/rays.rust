//! What the renderer and its GPU shader both compute, written once.
//!
//! The shader is Rust, compiled to SPIR-V by rust-gpu, but it can't take the renderer's code as
//! it stands: a GPU has no f64 (WebGPU and Metal have none at all), no heap, no pointers to
//! functions, no standard library. So the kernels were ports, a second copy of each formula in
//! f32, to be kept in step with the first by tests. This crate is the other way: a function
//! here is generic over the float it computes in (`Real`), reads its tables through a trait
//! (`Tables`), and uses nothing a kernel can't. The renderer calls it at f64 with its own
//! tables, the shader at f32 with a buffer, and there is one definition.
//!
//! What that asks of the code here:
//! - Constants are ratios of small integers (`Real::ratio`), not float literals: 7/10 divided
//!   in f64 is the double nearest 0.7, as the literal `0.7` is, so moving a formula here
//!   doesn't change the renderer's results by a bit; and no f64 reaches the GPU's build.
//! - Tables are read by index from whatever holds them, floats and integers alike.
//! - No recursion, no slices of local arrays, no closures over buffers: what rust-gpu and
//!   naga take (the renderer's CLAUDE.md lists what they don't).
//!
//! So far: Perlin's noise, the walks through a medium (`media`), phase functions (`phase`),
//! the Nubis clouds' density (`clouds`), altocumulus's (`altocumulus`), cirrus's (`cirrus`), precipitation's (`rain`), mammatus's (`mammatus`), cumulonimbus's (`cumulonimbus`), the pattern of the
//! sea's foam (`sea`) and the procedural rock (`rock`).
// No standard library and no allocator, on the CPU too: so `Box`, `Vec`, `String` and
// `format!` aren't in scope for code here whichever machine it is first written and tested
// on. (std is linked on the CPU only for the floats' functions that `Real`'s implementations
// below call; the renderer's `shared_rules` tests hold the rest of what a kernel can't take.)
#![no_std]
#[cfg(not(target_arch = "spirv"))]
extern crate std;

pub mod altocumulus;
pub mod cirrus;
pub mod clouds;
pub mod cumulonimbus;
pub mod leaf;
pub mod mammatus;
pub mod media;
pub mod noise;
pub mod phase;
pub mod rain;
pub mod rock;
pub mod sea;

use core::ops::{Add, Div, Mul, Neg, Sub};

/// The float a shared function computes in: f64 for the renderer, f32 for the shader.
pub trait Real: Copy + PartialOrd + Add<Output = Self> + Sub<Output = Self> + Mul<Output = Self> + Div<Output = Self> + Neg<Output = Self> {
    /// An integer, exactly.
    fn of(n: i32) -> Self;
    /// `noise::perlin`'s eight corners' gradients against the point's offsets from them (x,
    /// y and z in the cell, less one along the axes the corner is up), as `noise::grad` gives
    /// each for its hash. On a CPU only: a float may give them at once (f32 with AVX2).
    #[cfg(not(target_arch = "spirv"))]
    #[inline]
    fn corner_grads(hashes: [u32; 8], x: Self, y: Self, z: Self) -> [Self; 8] {
        let one = Self::of(1);
        let (x1, y1, z1) = (x - one, y - one, z - one);
        let g = crate::noise::grad;
        [g(hashes[0], x, y, z), g(hashes[1], x1, y, z), g(hashes[2], x, y1, z), g(hashes[3], x1, y1, z),
         g(hashes[4], x, y, z1), g(hashes[5], x1, y, z1), g(hashes[6], x, y1, z1), g(hashes[7], x1, y1, z1)]
    }
    fn floor(self) -> Self;
    fn sqrt(self) -> Self;
    /// Towards zero, as `as i32`.
    fn to_i32(self) -> i32;
    fn ln(self) -> Self;
    fn exp(self) -> Self;
    /// `self` to the power `y`.
    fn powf(self, y: Self) -> Self;
    fn sin(self) -> Self;
    fn cos(self) -> Self;
    fn atan2(self, x: Self) -> Self;
    /// `self.atan2(x)` for a small positive angle (x positive, self a small fraction of it),
    /// as the angle from a planet's pole of a point near it is. f64 takes it as written; f32
    /// by the series t - t³/3 + t⁵/5 - t⁷/7 for t under a sixteenth, where its next term is
    /// 4e-11 of the answer, far below what the float holds: the library's `atan2f` was a sixth
    /// of a render through a cloud layer curved round the planet, and a GPU's is no cheaper.
    fn small_angle(self, x: Self) -> Self;
    /// How far (x, y, z) is above a sphere of `radius` whose top is at the origin: |p - c| - r
    /// for c = (0, -r, 0). The renderer's f64 takes it as written; f32 can't hold a planet's
    /// radius and a metre above it at once, so there it is (|p - c|² - r²) / (|p - c| + r),
    /// with |p - c|² - r² = p·p + 2 r y, which keeps what is small.
    fn above_sphere(x: Self, y: Self, z: Self, radius: Self) -> Self;
    fn pi() -> Self;
    /// 1 with this number's sign (a negative zero's too, where the float tells them apart).
    fn sign(self) -> Self;
    /// The most tries a rejection sampler takes before it keeps what it has: without limit for
    /// the renderer, as ever; a kernel's loops must end.
    fn tries() -> u32;
    /// Further than anything: infinity where there is one (the GPU's shaders have no constant
    /// for it).
    fn far() -> Self;
    /// The least a walk along a ray advances, relative to how far along it is: so that a
    /// stretch reported as empty at a boundary can't stall it.
    fn hair() -> Self;
    /// The scale at which a point at (x, y, z), `t` along a ray, is resolved, for the least a
    /// walk advances (`hair` of this): f64's is the distance along the ray, as ever; f32's,
    /// whose steps are a fraction of a coordinate's size and not of `t`'s, the largest of
    /// them. (A ray beginning 8 km from the origin on a cell's edge, nearly along it, crept a
    /// micrometre a step by `t` alone: 800,000 steps to cross a centimetre.)
    fn scale_at(t: Self, x: Self, y: Self, z: Self) -> Self;
    /// Twice the least fraction by which two of these floats differ: how close to a boundary
    /// a coordinate is the boundary, for all it can tell.
    fn grain() -> Self;
    /// How far apart two points are taken to find a direction by their difference, in metres
    /// at a planet's scale: far enough for the float to resolve the difference (1 for f64, so
    /// its results are what they were).
    fn stride() -> Self;

    /// A hash's 32 bits as a number in [0, 1].
    fn unit(bits: u32) -> Self;

    /// To the nearest integer, halves away from zero. (By `floor`: a GPU's own rounding may
    /// take halves either way.)
    #[inline]
    fn round(self) -> Self {
        let half = Self::ratio(1, 2);
        if self < Self::of(0) { -((-self + half).floor()) } else { (self + half).floor() }
    }

    #[inline]
    fn abs(self) -> Self {
        if self < Self::of(0) { -self } else { self }
    }

    /// n / d: the nearest value to that ratio, as a decimal literal for it would be.
    #[inline]
    fn ratio(n: i32, d: i32) -> Self {
        Self::of(n) / Self::of(d)
    }

    #[inline]
    fn min(self, other: Self) -> Self {
        if other < self { other } else { self }
    }

    #[inline]
    fn max(self, other: Self) -> Self {
        if other > self { other } else { self }
    }

    #[inline]
    fn clamp(self, lo: Self, hi: Self) -> Self {
        if self < lo { lo } else if self > hi { hi } else { self }
    }
}

impl Real for f32 {
    /// The eight corners in the lanes of AVX2, each lane's arithmetic `noise::grad`'s: the
    /// same sum of the same two coordinates, negated alike, so the same bits; without its
    /// remainder by 12 and four selects on each of eight hashes as good as random.
    #[cfg(all(not(target_arch = "spirv"), target_arch = "x86_64", target_feature = "avx2"))]
    #[inline]
    fn corner_grads(hashes: [u32; 8], x: f32, y: f32, z: f32) -> [f32; 8] {
        use core::arch::x86_64::*;
        let (x1, y1, z1) = (x - 1.0, y - 1.0, z - 1.0);
        let mut out = [0.0f32; 8];
        // SAFETY: AVX2 is enabled for the build (the cfg above); loads and stores are unaligned.
        unsafe {
            let h = _mm256_loadu_si256(hashes.as_ptr() as *const __m256i);
            // h mod 12, by h / 12 = (h 43691) >> 19, exact below 2^16 (hashes are below 512).
            let q = _mm256_srli_epi32::<19>(_mm256_mullo_epi32(h, _mm256_set1_epi32(43691)));
            let m = _mm256_sub_epi32(h, _mm256_mullo_epi32(q, _mm256_set1_epi32(12)));
            let xs = _mm256_setr_ps(x, x1, x, x1, x, x1, x, x1);
            let ys = _mm256_setr_ps(y, y, y1, y1, y, y, y1, y1);
            let zs = _mm256_setr_ps(z, z, z, z, z1, z1, z1, z1);
            let below8 = _mm256_castsi256_ps(_mm256_cmpgt_epi32(_mm256_set1_epi32(8), m));
            let below4 = _mm256_castsi256_ps(_mm256_cmpgt_epi32(_mm256_set1_epi32(4), m));
            let first = _mm256_blendv_ps(ys, xs, below8);
            let second = _mm256_blendv_ps(zs, ys, below4);
            let flip1 = _mm256_castsi256_ps(_mm256_slli_epi32::<31>(_mm256_and_si256(m, _mm256_set1_epi32(1))));
            let flip2 = _mm256_castsi256_ps(_mm256_slli_epi32::<30>(_mm256_and_si256(m, _mm256_set1_epi32(2))));
            let sum = _mm256_add_ps(_mm256_xor_ps(first, flip1), _mm256_xor_ps(second, flip2));
            _mm256_storeu_ps(out.as_mut_ptr(), sum);
        }
        out
    }
    #[inline]
    fn of(n: i32) -> f32 { n as f32 }
    #[inline]
    fn floor(self) -> f32 {
        // (core has no floor or sqrt: on the GPU they are spirv-std's.)
        #[cfg(target_arch = "spirv")]
        return spirv_std::num_traits::Float::floor(self);
        #[cfg(not(target_arch = "spirv"))]
        f32::floor(self)
    }
    #[inline]
    fn sqrt(self) -> f32 {
        #[cfg(target_arch = "spirv")]
        return spirv_std::num_traits::Float::sqrt(self);
        #[cfg(not(target_arch = "spirv"))]
        f32::sqrt(self)
    }
    #[inline]
    fn to_i32(self) -> i32 { self as i32 }
    #[inline]
    fn unit(bits: u32) -> f32 { bits as f32 / u32::MAX as f32 }
    #[inline]
    fn ln(self) -> f32 {
        #[cfg(target_arch = "spirv")]
        return spirv_std::num_traits::Float::ln(self);
        #[cfg(not(target_arch = "spirv"))]
        f32::ln(self)
    }
    #[inline]
    fn exp(self) -> f32 {
        #[cfg(target_arch = "spirv")]
        return spirv_std::num_traits::Float::exp(self);
        #[cfg(not(target_arch = "spirv"))]
        f32::exp(self)
    }
    #[inline]
    fn powf(self, y: f32) -> f32 {
        #[cfg(target_arch = "spirv")]
        return spirv_std::num_traits::Float::powf(self, y);
        #[cfg(not(target_arch = "spirv"))]
        f32::powf(self, y)
    }
    #[inline]
    fn sin(self) -> f32 {
        #[cfg(target_arch = "spirv")]
        return spirv_std::num_traits::Float::sin(self);
        #[cfg(not(target_arch = "spirv"))]
        f32::sin(self)
    }
    #[inline]
    fn cos(self) -> f32 {
        #[cfg(target_arch = "spirv")]
        return spirv_std::num_traits::Float::cos(self);
        #[cfg(not(target_arch = "spirv"))]
        f32::cos(self)
    }
    #[inline]
    fn atan2(self, x: f32) -> f32 {
        #[cfg(target_arch = "spirv")]
        return spirv_std::num_traits::Float::atan2(self, x);
        #[cfg(not(target_arch = "spirv"))]
        f32::atan2(self, x)
    }
    #[inline]
    fn small_angle(self, x: f32) -> f32 {
        let t = self / x;
        if x > 0.0 && t >= 0.0 && t < 0.0625 {
            let t2 = t * t;
            t * (1.0 - t2 * (1.0 / 3.0 - t2 * (0.2 - t2 * (1.0 / 7.0))))
        } else {
            Real::atan2(self, x)
        }
    }
    #[inline]
    fn above_sphere(x: f32, y: f32, z: f32, radius: f32) -> f32 {
        let up = y + radius;
        (x * x + y * y + z * z + 2.0 * radius * y) / (Real::sqrt(x * x + up * up + z * z) + radius)
    }
    #[inline]
    fn pi() -> f32 { core::f32::consts::PI }
    #[inline]
    fn sign(self) -> f32 { if self < 0.0 { -1.0 } else { 1.0 } }
    #[inline]
    fn tries() -> u32 { 64 }
    #[inline]
    fn far() -> f32 { 1e30 }
    #[inline]
    fn hair() -> f32 { 1e-6 }
    #[inline]
    fn stride() -> f32 { 64.0 }
    #[inline]
    fn scale_at(t: f32, x: f32, y: f32, z: f32) -> f32 {
        Real::max(Real::max(Real::abs(t), Real::abs(x)), Real::max(Real::max(Real::abs(y), Real::abs(z)), 1.0))
    }
    #[inline]
    fn grain() -> f32 { 2.4e-7 }
}

// (The GPU has no f64: its build leaves this out.)
#[cfg(not(target_arch = "spirv"))]
impl Real for f64 {
    #[inline]
    fn of(n: i32) -> f64 { n as f64 }
    #[inline]
    fn floor(self) -> f64 {
        // `self.floor()`, exactly, without calling libm's `floor` (which it is without
        // SSE4.1): noise takes three a point.
        if self.abs() < 4.5e15 {
            let t = self as i64 as f64;
            if t > self { t - 1. } else { t }
        } else {
            f64::floor(self)
        }
    }
    #[inline]
    fn sqrt(self) -> f64 { f64::sqrt(self) }
    #[inline]
    fn to_i32(self) -> i32 { self as i32 }
    #[inline]
    fn unit(bits: u32) -> f64 { bits as f64 / u32::MAX as f64 }
    #[inline]
    fn ln(self) -> f64 { f64::ln(self) }
    #[inline]
    fn exp(self) -> f64 { f64::exp(self) }
    #[inline]
    fn powf(self, y: f64) -> f64 { f64::powf(self, y) }
    #[inline]
    fn sin(self) -> f64 { f64::sin(self) }
    #[inline]
    fn cos(self) -> f64 { f64::cos(self) }
    #[inline]
    fn atan2(self, x: f64) -> f64 { f64::atan2(self, x) }
    #[inline]
    fn small_angle(self, x: f64) -> f64 { f64::atan2(self, x) }
    #[inline]
    fn above_sphere(x: f64, y: f64, z: f64, radius: f64) -> f64 {
        let up = y + radius;
        f64::sqrt(x * x + up * up + z * z) - radius
    }
    #[inline]
    fn pi() -> f64 { core::f64::consts::PI }
    #[inline]
    fn sign(self) -> f64 { 1f64.copysign(self) }
    #[inline]
    fn tries() -> u32 { u32::MAX }
    #[inline]
    fn far() -> f64 { f64::INFINITY }
    #[inline]
    fn hair() -> f64 { 1e-12 }
    #[inline]
    fn stride() -> f64 { 1. }
    #[inline]
    fn scale_at(t: f64, _x: f64, _y: f64, _z: f64) -> f64 { f64::max(f64::abs(t), 1.) }
    #[inline]
    fn grain() -> f64 { 4.5e-16 }
}

/// Uniform random numbers in [0, 1), from wherever a caller's come: the renderer's sampler,
/// or a kernel's hash.
pub trait Random<F: Real> {
    fn next(&mut self) -> F;
}

/// Where a shared function's tables are: numbers by index, as floats (a texture's texels) or
/// as integers (a permutation). The renderer's are its own vectors; the shader's, a buffer.
pub trait Tables<F: Real> {
    fn value(&self, i: u32) -> F;
    fn index(&self, i: u32) -> u32;
}

/// a + (b - a) t.
#[inline]
pub fn lerp<F: Real>(a: F, b: F, t: F) -> F {
    a + (b - a) * t
}

/// (v - lo) / (hi - lo), clamped to [0, 1]; a step at `hi` if the range is empty, with `hi`
/// itself below it, so a threshold of 1 on a value in [0, 1] passes nothing.
#[inline]
pub fn remap<F: Real>(v: F, lo: F, hi: F) -> F {
    if hi <= lo {
        return if v > hi { F::of(1) } else { F::of(0) };
    }
    ((v - lo) / (hi - lo)).clamp(F::of(0), F::of(1))
}

#[inline]
pub fn smoothstep<F: Real>(lo: F, hi: F, v: F) -> F {
    let t = remap(v, lo, hi);
    t * t * (F::of(3) - F::of(2) * t)
}
