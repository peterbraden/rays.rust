use crate::na::{Vector3, Vector2};
use std::cell::RefCell;
use std::f64;

/// PCG32, the "XSH RR" member of Melissa O'Neill's PCG family: Melissa E. O'Neill, "PCG: A
/// Family of Simple Fast Space-Efficient Statistically Good Algorithms for Random Number
/// Generation", Harvey Mudd College, HMC-CS-2014-0905, 2014
/// (<https://pcg-random.org/pdf/hmc-cs-2014-0905.pdf>).
///
/// The state advances as a 64-bit linear congruential generator, x' = a x + c (mod 2^64), and
/// each output is a permutation of the old state: an xorshift of the high bits, then a rotation
/// chosen by the top five bits. The LCG supplies a long period cheaply; the permutation hides
/// the LCG's well-known weaknesses in its low bits.
///
/// The increment c selects a stream. O'Neill (4.3.2) shows every odd c gives a full-period
/// sequence that shares no pair of successive outputs with any other c, which is what lets each
/// pixel and sample layer have its own independent, reproducible sequence (see
/// `rendercontext::render_pixel`).
#[derive(Clone, Debug)]
pub struct Pcg32 {
    state: u64,
    inc: u64,
}

impl Pcg32 {
    const MULTIPLIER: u64 = 6_364_136_223_846_793_005;

    /// Seed the generator `initstate` on stream `stream`, as `pcg32_srandom_r` in O'Neill's
    /// reference implementation.
    pub fn new(initstate: u64, stream: u64) -> Pcg32 {
        let mut rng = Pcg32 { state: 0, inc: (stream << 1) | 1 };
        rng.next_u32();
        rng.state = rng.state.wrapping_add(initstate);
        rng.next_u32();
        rng
    }

    pub fn next_u32(&mut self) -> u32 {
        let old = self.state;
        self.state = old.wrapping_mul(Pcg32::MULTIPLIER).wrapping_add(self.inc);
        let xorshifted = (((old >> 18) ^ old) >> 27) as u32;
        let rot = (old >> 59) as u32;
        xorshifted.rotate_right(rot)
    }

    /// Uniform in [0, 1), using 53 random bits (two outputs) to fill an f64's mantissa.
    pub fn next_f64(&mut self) -> f64 {
        let bits = ((self.next_u32() as u64) << 32) | self.next_u32() as u64;
        (bits >> 11) as f64 * (1. / (1u64 << 53) as f64)
    }
}

thread_local! {
    /// The generator behind `rand()`. Rendering re-seeds it for every pixel and layer, so the
    /// numbers a sample sees don't depend on which thread renders it or in what order.
    static RNG: RefCell<Pcg32> = RefCell::new(Pcg32::new(0, 0));
}

thread_local! {
    /// While rendering a sample with a sampler (`sampler`), where `rand()` is in its point.
    static SOBOL: RefCell<Option<crate::sampler::SampleState>> = const { RefCell::new(None) };
}

/// Re-seed this thread's generator, and go back to independent sampling.
pub fn seed_rand(seed: u64, stream: u64) {
    RNG.with(|r| *r.borrow_mut() = Pcg32::new(seed, stream));
    end_sample();
}

/// Draw `rand()`'s numbers from sample `index` of the Owen-scrambled Sobol' sequence for
/// `seed`, one dimension after another, until `end_sample`.
pub fn begin_sample(seed: u64, index: u32) {
    begin_sampler(crate::sampler::SampleState::Sobol(crate::sobol::SampleState::new(seed, index)));
}

/// Draw `rand()`'s numbers from `state`, one dimension after another, until `end_sample`.
pub fn begin_sampler(state: crate::sampler::SampleState) {
    SOBOL.with(|s| *s.borrow_mut() = Some(state));
}

/// Back to independent numbers from this thread's generator.
pub fn end_sample() {
    SOBOL.with(|s| *s.borrow_mut() = None);
}

/// As `end_sample`, returning the sampler as far as it has been drawn from, for a path that
/// lent its own (`begin_sampler`) and takes it back.
pub fn take_sampler() -> Option<crate::sampler::SampleState> {
    SOBOL.with(|s| s.borrow_mut().take())
}

/// `rand()`'s state on this thread, the generator and the sampler (`path::save`).
pub(crate) fn rand_state() -> (Pcg32, Option<crate::sampler::SampleState>) {
    (RNG.with(|r| r.borrow().clone()), SOBOL.with(|s| s.borrow().clone()))
}

/// Put back `rand()`'s state as `rand_state` gave it (`path::restore`).
pub(crate) fn restore_rand(rng: Pcg32, sampler: Option<crate::sampler::SampleState>) {
    RNG.with(|r| *r.borrow_mut() = rng);
    SOBOL.with(|s| *s.borrow_mut() = sampler);
}

/// Uniform in [0, 1): the next dimension of the current Sobol' sample, if there is one
/// (`begin_sample`), and otherwise from this thread's generator.
pub fn rand() -> f64 {
    SOBOL.with(|s| s.borrow_mut().as_mut().map(|state| state.next()))
        .unwrap_or_else(|| RNG.with(|r| r.borrow_mut().next_f64()))
}

pub fn random_point_on_unit_sphere() -> Vector3<f64>{
    point_on_unit_sphere(rand(), rand())
}

/// Map (u, v) in [0, 1]^2 uniformly onto the surface of the unit sphere.
pub fn point_on_unit_sphere(u: f64, v: f64) -> Vector3<f64>{
    let theta = u * 2.0 * f64::consts::PI;
    let phi = (2.0 * v - 1.0).acos();
    let sin_phi = phi.sin();
    Vector3::new(sin_phi * theta.cos(), sin_phi * theta.sin(), phi.cos())
}

pub fn random_point_in_unit_ball() -> Vector3<f64>{
    point_in_unit_ball(rand(), rand())
}

/// A point uniformly distributed within the unit ball, in the direction given by (u, v).
pub fn point_in_unit_ball(u: f64, v: f64) -> Vector3<f64>{
    point_on_unit_sphere(u, v) * rand().cbrt()
}

pub fn random_point_on_disc(radius: f64) -> Vector2<f64>{
    let r = radius * rand().sqrt();
    let theta = rand() * 2.0 * f64::consts::PI;
    Vector2::new(r * theta.cos(), r * theta.sin())
}

pub fn uniform_sample_hemisphere(r1: f64, r2: f64) -> Vector3<f64>{
    let sin_theta = (1. - r1 * r1).sqrt(); 
    let  phi = 2. * f64::consts::PI * r2; 
    let x = sin_theta * phi.cos(); 
    let z = sin_theta * phi.sin(); 
    Vector3::new(x, r1, z)
}

// Transform into the world of vec
//pub fn uniform_sample_hemisphere_around(r1: f64, r2:f64, vec: Vector3<f64>) -> Vector3<f64> {
//    let sample = uniform_sample_hemisphere();
//}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pcg32_matches_reference_implementation() {
        // pcg32-demo's first outputs for seed 42, stream 54 (pcg-random.org).
        let mut rng = Pcg32::new(42, 54);
        let out: Vec<u32> = (0..6).map(|_| rng.next_u32()).collect();
        assert_eq!(out, [0xa15c02b7, 0x7b47f409, 0xba1d3330, 0x83d2f293, 0xbfa4784b, 0xcbed606e]);
    }

    #[test]
    fn test_seeded_rand_is_reproducible() {
        seed_rand(7, 3);
        let a: Vec<f64> = (0..10).map(|_| rand()).collect();
        seed_rand(7, 3);
        let b: Vec<f64> = (0..10).map(|_| rand()).collect();
        seed_rand(7, 4);
        let c: Vec<f64> = (0..10).map(|_| rand()).collect();
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(a.iter().all(|x| (0. ..1.).contains(x)));
    }

    #[test]
    fn test_sphere_and_ball_samplers() {
        for _ in 0..1000 {
            assert!((random_point_on_unit_sphere().norm() - 1.).abs() < 1e-9);
            assert!(random_point_in_unit_ball().norm() <= 1.);
        }
    }
}

/// Run `f`, which may use rayon, apart from the render's threads: on a thread of its own, with a
/// thread pool of its own. Tables built lazily during a render (`OnceLock::get_or_init`) must be
/// built so. Built on the render's pool, a thread waiting for the build's parallel work may take
/// up another pixel's meanwhile, which then waits for the same, unfinished table: a deadlock.
/// rayon's `install` on another pool doesn't help, as its caller also takes up work while it
/// waits; a plain thread just waits.
/// Without threads (a browser), there are no other threads to deadlock with: `f` runs here.
pub fn build_apart<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    #[cfg(target_arch = "wasm32")]
    return f();
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::scope(|scope| {
        scope.spawn(|| match rayon::ThreadPoolBuilder::new().build() {
            Ok(pool) => pool.install(f),
            Err(_) => f(),
        }).join().unwrap()
    })
}
