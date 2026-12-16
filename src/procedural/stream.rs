//! A steep rocky stream close up: its bed, from the flow that shapes it.
//!
//! A mountain stream's bed is what its floods leave. Its grains are as coarse as a bankfull
//! flood can just move, so the size follows from the flood's depth and the slope; its
//! largest stones, which floods move least, lock together across the channel as steps; the
//! water pouring over each step scours a pool below it; and between the steps the rest of the
//! grains lie part buried, overlapping and tilted by the flow that left them. Montgomery and
//! Buffington (1997) named the forms this takes by slope: plane beds below about 3%, then
//! step-pools, and above about 6.5% cascades, where the steps no longer span the channel and the
//! water tumbles over and around jammed boulders.
//!
//! ## Grains
//!
//! A grain moves once the flow's shear stress exceeds its weight's resistance, as a Shields
//! number τ* = τ / ((ρ_s - ρ) g D) passes a critical value. On steep beds that value rises with
//! slope, the grains standing in shallow flow among others as big (Lamb, Dietrich and Venditti
//! 2008: τ*_c = 0.15 S^0.25), and a channel's bankfull flood carries its median grain at a
//! little above it (Parker et al. 2007's 0.0489 against a critical value of about 0.035 on
//! gentle gravel beds: `BANKFULL_EXCESS`). So D50 = h S / (Δ 1.4 τ*_c(S)), h the bankfull depth.
//! The depth is found by Ferguson's flow resistance (2007), which holds from deep flow over
//! gravel to flow shallower than its boulders:
//!
//! ```text
//! V / u* = a1 a2 (h / D84) / √(a1² + a2² (h / D84)^(5/3)),  a1 = 6.5, a2 = 2.5,  u* = √(g h S)
//! ```
//!
//! and the width by Parker et al.'s relation for gravel rivers (`hydraulics::parker_width`), each
//! depending on the others, so iterated. Mountain streams' beds are poorly sorted: the surface
//! is taken as lognormal by area (as a pebble count samples it), its deviation 1.4 φ units
//! (`SORTING`, in natural logarithms), so D84 is 2.6 times D50.
//!
//! ## Steps and pools
//!
//! Steps are lines of the largest stones (keystones, from the coarsest sixth of the bed) across
//! the channel, and their heights H and spacings L adjust until the flow's resistance is
//! greatest, which Abrahams, Li and Atkinson (1995) found at 1 ≤ (H / L) / S ≤ 2 in flumes and
//! field steps alike: here L = H / (c S), c from 1.2 to 1.8, so the steps fall half again as
//! far as the channel does between them and the treads below them are near level. Each step's
//! crest bows downstream, and in cascades (steeper than 6.5%) spans less of the channel, down to
//! two fifths at 15%: ribs of boulders rather than steps.
//!
//! Below each step the water plunges and scours a pool to the depth a plunging jet reaches in
//! a bed of the stream's grains, by Mason and Arumugam's formula for scour below falls (1985),
//! for the bankfull flow over the step's height:
//!
//! ```text
//! D_s + h = K q^x H^y h^0.15 / (g^0.3 D^0.1),  K = 6.42 - 3.10 H^0.1,  x = 0.6 - H / 300,
//!                                              y = 0.15 + H / 200
//! ```
//!
//! (D_s the scour below the bed, h the tailwater's depth; metres). That is the scour of long
//! floods in uniform grains; armoured beds of boulders hold their pools shallower, so it is
//! kept to one and a half steps' height (a model choice, near field pools' depths).
//!
//! ## Stones
//!
//! The visible grains are placed largest first, each where it fits without overlapping those
//! already down (dart throwing), until they cover `COVER` of the bed; sizes drawn from the
//! surface's distribution by number, which is by area over size squared. Each is a flattened
//! ellipsoid of a stream's cobbles and boulders (axes in the ratios 1 : 0.75 : 0.55, its middle
//! axis the size a sieve or count measures), its long axis mostly across the flow, tilted to dip
//! upstream (imbrication, 10 to 30 degrees, as floods leave them stacked like shingles), and
//! buried by a third to a half. Keystones are blockier and stand proud of the tread below.
//!
//! ## References
//!
//! - D. R. Montgomery, J. M. Buffington, "Channel-reach morphology in mountain drainage
//!   basins", GSA Bulletin 109(5), 1997.
//! - M. P. Lamb, W. E. Dietrich, J. G. Venditti, "Is the critical Shields stress for incipient
//!   sediment motion dependent on channel-bed slope?", JGR Earth Surface 113, F02008, 2008.
//! - R. I. Ferguson, "Flow resistance equations for gravel- and boulder-bed streams", Water
//!   Resources Research 43, W05427, 2007.
//! - G. Parker, P. R. Wilcock, C. Paola, W. E. Dietrich, J. Pitlick, "Physical basis for
//!   quasi-universal relations describing bankfull hydraulic geometry of single-thread gravel
//!   bed rivers", JGR Earth Surface 112, F04005, 2007.
//! - A. D. Abrahams, G. Li, J. F. Atkinson, "Step-pool streams: adjustment to maximum flow
//!   resistance", Water Resources Research 31(10), 1995.
//! - P. J. Mason, K. Arumugam, "Free jet scour below dams and flip buckets", J. Hydraulic
//!   Engineering 111(2), 1985.
//!
//! (Coefficients from memory and secondary sources; to verify against the papers.)

use crate::geometry::Pcg32;
use crate::na::Vector3;
use crate::noise::SeededNoise;
use crate::terrain::hydraulics::{parker_width, G};
use crate::math::smoothstep;

/// Submerged specific gravity of the bed's stones.
const DELTA: f64 = 1.65;
/// How far a gravel bed's bankfull Shields number exceeds its critical one (Parker et al.'s
/// 0.0489 over about 0.035).
const BANKFULL_EXCESS: f64 = 1.4;
/// The surface grains' deviation, in the natural logarithm of their size: 1.4 φ units, as
/// steep streams' poorly sorted beds are.
pub const SORTING: f64 = 1.4 * std::f64::consts::LN_2;
/// Ferguson's coefficients.
const A1: f64 = 6.5;
const A2: f64 = 2.5;
/// How much of the bed the stones drawn cover, the rest finer gravel between them.
pub const COVER: f64 = 0.65;
/// The smallest stone drawn, as a share of the median (finer grains are the ground's texture).
const SMALLEST: f64 = 0.3;
/// The share of the bed by area in stones coarser than the coarsest drawn: they are left out.
const COARSEST: f64 = 0.985;
/// A stone's axes: long, middle (its size) and short, over the middle.
const LONG: f64 = 1. / 0.75;
const SHORT: f64 = 0.55 / 0.75;

/// The critical Shields number on a bed of slope `slope` (Lamb et al. 2008).
pub fn critical_shields(slope: f64) -> f64 { 0.15 * slope.max(1e-4).powf(0.25) }

/// Ferguson's mean speed (m/s) of flow `depth` deep down `slope` over a bed whose 84th
/// percentile grain is `d84`.
pub fn ferguson_speed(depth: f64, slope: f64, d84: f64) -> f64 {
    if depth <= 0. { return 0.; }
    let r = depth / d84;
    let ratio = A1 * A2 * r / (A1 * A1 + A2 * A2 * r.powf(5. / 3.)).sqrt();
    ratio * (G * depth * slope).sqrt()
}

/// The depth (m) at which `q` m²/s flows, per unit width, by Ferguson's resistance.
pub fn ferguson_depth(q: f64, slope: f64, d84: f64) -> f64 {
    if q <= 0. { return 0.; }
    let (mut lo, mut hi) = (1e-6f64.ln(), 1e3f64.ln());
    for _ in 0..80 {
        let mid = 0.5 * (lo + hi);
        let h = mid.exp();
        if h * ferguson_speed(h, slope, d84) < q { lo = mid } else { hi = mid }
    }
    (0.5 * (lo + hi)).exp()
}

/// The standard normal's cumulative distribution.
fn normal_cdf(x: f64) -> f64 { 0.5 * (1. + shared::sea::erf(x / std::f64::consts::SQRT_2)) }

/// The standard normal's quantile, by bisection (only for a few values).
fn normal_quantile(p: f64) -> f64 {
    let (mut lo, mut hi) = (-8., 8.);
    for _ in 0..80 {
        let mid = 0.5 * (lo + hi);
        if normal_cdf(mid) < p { lo = mid } else { hi = mid }
    }
    0.5 * (lo + hi)
}

/// A stream reach's flood and the bed it leaves.
#[derive(Clone, Debug)]
pub struct Reach {
    /// The bed's slope.
    pub slope: f64,
    /// Bankfull discharge, m³/s.
    pub bankfull: f64,
    /// Bankfull width and depth, m.
    pub width: f64,
    pub depth: f64,
    /// The surface's median grain, m.
    pub d50: f64,
}

impl Reach {
    /// The reach whose bankfull flood is `bankfull` m³/s down `slope`.
    pub fn new(bankfull: f64, slope: f64) -> Reach {
        let slope = slope.clamp(1e-3, 0.5);
        let mut d50 = 0.05;
        let (mut width, mut depth) = (1., 0.1);
        for _ in 0..12 {
            width = parker_width(bankfull, d50);
            depth = ferguson_depth(bankfull / width, slope, d50 * SORTING.exp());
            d50 = depth * slope / (DELTA * BANKFULL_EXCESS * critical_shields(slope));
        }
        Reach { slope, bankfull, width, depth, d50 }
    }

    /// The grain of which a share `p` of the bed (by area) is finer.
    pub fn grain(&self, p: f64) -> f64 { self.d50 * (SORTING * normal_quantile(p)).exp() }

    pub fn d84(&self) -> f64 { self.grain(0.84) }

    /// The coarsest stone drawn: the bed's 98.5th percentile, at most a third of the width.
    pub fn coarsest(&self) -> f64 { self.grain(COARSEST).min(self.width / 3.) }

    /// How much of the channel a step spans: all of it in a step-pool reach, less in cascades.
    fn span(&self) -> f64 { 1. - 0.6 * smoothstep(0.065, 0.15, self.slope) }

    /// Whether the reach has steps at all: not on plane beds.
    pub fn stepped(&self) -> bool { self.slope > 0.03 }
}

/// A step across the channel.
#[derive(Clone, Debug)]
pub struct Step {
    /// Where its crest crosses the channel's centre, m downstream.
    pub x: f64,
    /// How far its crest bows downstream at the centre, m.
    pub bow: f64,
    /// Its crest's elevation and its height over the tread below, m.
    pub crest: f64,
    pub height: f64,
    /// The pool's scour below the tread, and where its deepest point is downstream of the crest.
    pub scour: f64,
    pub landing: f64,
    /// The stretch across the channel it spans, m from the centre.
    pub from: f64,
    pub to: f64,
}

/// A stone on the bed, in the reach's frame (x downstream, y up, z across).
#[derive(Clone, Debug)]
pub struct Stone {
    pub centre: Vector3<f64>,
    /// Semi-axes: along its long axis, up, and across it.
    pub axes: Vector3<f64>,
    /// Its long axis's heading from the flow, and its dip upstream, radians.
    pub yaw: f64,
    pub dip: f64,
    pub key: bool,
}

impl Stone {
    /// Its size: its middle axis.
    pub fn size(&self) -> f64 { 2. * self.axes.z.min(self.axes.x) }

    /// Its radius in plan, for keeping stones apart.
    fn footprint(&self) -> f64 { (self.axes.x * self.axes.z).sqrt() }

    /// The height of its top over (x, z), if it is over that point: its ellipsoid's, untilted.
    fn top(&self, x: f64, z: f64) -> Option<f64> {
        let (dx, dz) = (x - self.centre.x, z - self.centre.z);
        let (c, s) = (self.yaw.cos(), self.yaw.sin());
        let (u, v) = ((dx * c + dz * s) / self.axes.x, (-dx * s + dz * c) / self.axes.z);
        let r = u * u + v * v;
        (r < 1.).then(|| self.centre.y + self.axes.y * (1. - r).sqrt())
    }
}

/// A reach's bed: its ground, its steps and its stones, on a grid in its own frame.
pub struct Bed {
    pub reach: Reach,
    pub length: f64,
    pub steps: Vec<Step>,
    pub stones: Vec<Stone>,
    /// The grid: its corner (x, z), its cell, and its size in cells.
    pub min: (f64, f64),
    pub cell: f64,
    pub nx: usize,
    pub nz: usize,
    /// The ground under the stones, and the bed with them, at each grid point, row by row
    /// along x.
    pub ground: Vec<f64>,
    pub surface: Vec<f64>,
}

/// How far each bank reaches out from the channel's edge, in widths.
const BANKS: f64 = 0.6;

impl Bed {
    /// The bed of `reach` over `length` m, seeded by `seed`.
    pub fn new(reach: Reach, length: f64, seed: u64) -> Bed {
        let mut rng = Pcg32::new(seed, 0x57e9);
        let steps = if reach.stepped() { Bed::lay_steps(&reach, length, &mut rng) } else { vec![] };
        let half = reach.width / 2. * (1. + 2. * BANKS);
        let cell = (reach.d50 / 4.).clamp(0.02, 0.1);
        let (nx, nz) = ((length / cell).ceil() as usize, (2. * half / cell).ceil() as usize);
        let min = (0., -half);
        let mut bed = Bed { reach, length, steps, stones: vec![], min, cell, nx, nz, ground: vec![], surface: vec![] };
        let noise = SeededNoise::new(seed ^ 0xbed);
        bed.ground = (0..(nz + 1) * (nx + 1)).map(|k| {
            let (x, z) = bed.point(k);
            bed.ground_at(x, z, &noise)
        }).collect();
        bed.strew(&mut rng);
        bed.surface = bed.ground.clone();
        for s in &bed.stones {
            let r = s.axes.x.max(s.axes.z);
            let (i0, i1) = (((s.centre.x - r - min.0) / cell).floor().max(0.) as usize, (((s.centre.x + r - min.0) / cell).ceil() as usize).min(nx));
            let (j0, j1) = (((s.centre.z - r - min.1) / cell).floor().max(0.) as usize, (((s.centre.z + r - min.1) / cell).ceil() as usize).min(nz));
            for j in j0..=j1 {
                for i in i0..=i1 {
                    let k = j * (nx + 1) + i;
                    let (x, z) = bed.point(k);
                    if let Some(t) = s.top(x, z) && t > bed.surface[k] { bed.surface[k] = t; }
                }
            }
        }
        bed
    }

    /// Grid point `k`'s (x, z).
    pub fn point(&self, k: usize) -> (f64, f64) {
        let (i, j) = (k % (self.nx + 1), k / (self.nx + 1));
        (self.min.0 + i as f64 * self.cell, self.min.1 + j as f64 * self.cell)
    }

    /// The steps down `length` m: each a line of keystones, its height their protrusion, its
    /// spacing by Abrahams et al.'s steepness, its pool scoured by the flood over it.
    fn lay_steps(reach: &Reach, length: f64, rng: &mut Pcg32) -> Vec<Step> {
        let mut steps = vec![];
        let span = reach.span() * reach.width;
        // From a step's length upstream of the reach to one beyond it, so the reach's ends lie
        // within a step's run.
        let mut x = -rng.next_f64() * 4. * reach.d84() / (1.5 * reach.slope);
        let mut crest = -reach.slope * x;
        while x < length + 2. * reach.width {
            let key = reach.grain(0.84 + 0.14 * rng.next_f64()).min(reach.coarsest());
            let height = 0.8 * key;
            let c = 1.2 + 0.6 * rng.next_f64();
            let spacing = height / (c * reach.slope);
            // Mason and Arumugam's scour for the bankfull flow over the step, below the tread.
            let q = reach.bankfull / reach.width;
            let tail = reach.depth;
            let k = 6.42 - 3.10 * height.powf(0.1);
            let below = k * q.powf(0.6 - height / 300.) * height.powf(0.15 + height / 200.) * tail.powf(0.15)
                / (G.powf(0.3) * reach.d50.powf(0.1));
            let scour = (below - tail).clamp(0., 1.5 * height);
            let middle = (rng.next_f64() - 0.5) * (reach.width - span);
            steps.push(Step {
                x, bow: rng.next_f64() * 0.25 * reach.width, crest, height, scour,
                landing: 0.5 * height + (2. * height * reach.depth).sqrt(),
                from: middle - span / 2., to: middle + span / 2.,
            });
            x += spacing;
            crest -= reach.slope * spacing;
        }
        steps
    }

    /// Where step `s`'s crest crosses (_, z).
    fn crest_x(&self, s: &Step, z: f64) -> f64 {
        let u = (2. * z / self.reach.width).clamp(-1., 1.);
        s.x + s.bow * (1. - u * u)
    }

    /// How much of step `s` there is at z: 1 within its span, falling to none just beyond.
    fn spanned(&self, s: &Step, z: f64) -> f64 {
        let m = 0.3 * self.reach.d84();
        smoothstep(s.from - m, s.from + m, z) * (1. - smoothstep(s.to - m, s.to + m, z))
    }

    /// The long profile at z across, x down: the steps' treads, pools and the sediment banked
    /// behind each, where a step spans; the mean slope elsewhere.
    fn profile(&self, x: f64, z: f64) -> f64 {
        let mean_height = self.steps.iter().map(|s| s.height).sum::<f64>() / self.steps.len().max(1) as f64;
        let mean = -self.reach.slope * x - 0.6 * mean_height;
        let k = self.steps.iter().rposition(|s| self.crest_x(s, z) <= x);
        let Some(k) = k else { return mean };
        let Some(next) = self.steps.get(k + 1) else { return mean };
        let s = &self.steps[k];
        let (x0, x1) = (self.crest_x(s, z), self.crest_x(next, z));
        let t = (x - x0) / (x1 - x0).max(1e-9);
        let tread = s.crest - s.height;
        let behind = next.crest - 0.3 * next.height;
        let pool = s.scour * (-((x - x0 - s.height - s.landing) / (0.6 * s.landing + 0.3 * self.reach.width)).powi(2)).exp();
        let rise = smoothstep(0.35, 1., t);
        // The riser: from the sediment banked behind the crest down to the tread, under the
        // keystones, which stand on it.
        let banked = s.crest - 0.3 * s.height;
        let riser = smoothstep(x0, x0 + s.height, x);
        let stepped = banked + (tread + (behind - tread) * rise - banked) * riser - pool;
        // Where a step doesn't span, the ground keeps the mean line, joined over the margin:
        // the step below near its crest, the next one near its own.
        let w = self.spanned(s, z) * (1. - rise) + self.spanned(next, z) * rise;
        mean + (stepped - mean) * w
    }

    /// The ground at (x, z): the profile, the channel's section and its banks, and a little
    /// roughness of finer grains.
    fn ground_at(&self, x: f64, z: f64, noise: &SeededNoise) -> f64 {
        let r = &self.reach;
        let edge = z.abs() - r.width / 2.;
        let relief = self.steps.iter().map(|s| s.height).fold(0., f64::max);
        let bank = (r.depth + 0.5 * relief) * smoothstep(-0.3 * r.width / 2., 0.2 * r.width / 2., edge)
            + 0.5 * (edge - 0.2 * r.width / 2.).max(0.);
        let rough = 0.3 * r.d50 * noise.fbm(Vector3::new(x, 0., z) / (2. * r.d50), 3)
            + 0.3 * r.depth * noise.fbm(Vector3::new(x, 5., z) / r.width, 3) * smoothstep(0., r.width / 2., edge);
        self.profile(x, z) + bank + rough
    }

    /// The ground's height at (x, z), between grid points.
    pub fn ground_height(&self, x: f64, z: f64) -> f64 { self.sample(&self.ground, x, z) }

    /// The bed's height, its stones included, at (x, z).
    pub fn surface_height(&self, x: f64, z: f64) -> f64 { self.sample(&self.surface, x, z) }

    fn sample(&self, h: &[f64], x: f64, z: f64) -> f64 {
        let fx = ((x - self.min.0) / self.cell).clamp(0., self.nx as f64 - 1e-9);
        let fz = ((z - self.min.1) / self.cell).clamp(0., self.nz as f64 - 1e-9);
        let (i, j) = (fx.floor() as usize, fz.floor() as usize);
        let (u, v) = (fx - i as f64, fz - j as f64);
        let at = |i: usize, j: usize| h[j * (self.nx + 1) + i];
        (at(i, j) * (1. - u) + at(i + 1, j) * u) * (1. - v) + (at(i, j + 1) * (1. - u) + at(i + 1, j + 1) * u) * v
    }

    /// The stones: each step's keystones, then the bed's grains largest first, until they cover
    /// `COVER` of it.
    fn strew(&mut self, rng: &mut Pcg32) {
        let r = self.reach.clone();
        let mut stones: Vec<Stone> = vec![];
        let mut hash = Hash::new(r.coarsest().max(0.2));
        // Keystones, edge to edge along each crest within its span, with chutes between.
        for s in self.steps.clone() {
            let mut z = s.from;
            while z < s.to {
                let size = r.grain(0.84 + 0.14 * rng.next_f64()).min(r.coarsest());
                let (b, a) = (size / 2., size / 2. * (1. + 0.2 * rng.next_f64()));
                let c = size / 2. * (0.7 + 0.2 * rng.next_f64());
                let mid = (z + a).min(s.to);
                let top = s.crest + (rng.next_f64() - 0.5) * 0.3 * size;
                let x = self.crest_x(&s, mid) + 0.4 * b;
                if x > -a && x < self.length + a {
                    let stone = Stone { centre: Vector3::new(x, top - c, mid), axes: Vector3::new(b, c, a),
                        yaw: (rng.next_f64() - 0.5) * 0.4, dip: 0., key: true };
                    hash.add(stones.len(), &stone);
                    stones.push(stone);
                }
                z += 2. * a + rng.next_f64() * 0.25 * size;
            }
        }
        // The rest by number: drawn from the surface's distribution by area, kept with chance
        // (smallest / size)², so by area over size squared; sorted largest first.
        let smallest = SMALLEST * r.d50;
        let (lo, hi) = (((smallest / r.d50).ln() / SORTING), ((r.coarsest() / r.d50).ln() / SORTING));
        let share = normal_cdf(hi) - normal_cdf(lo);
        let width = r.width * (1. + 2. * BANKS);
        let area = self.length * width;
        let mut sizes = vec![];
        let (mut covered, want) = (0., COVER * share * area);
        while covered < want {
            // Box and Muller.
            let (u1, u2) = (rng.next_f64().max(1e-12), rng.next_f64());
            let n = (-2. * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos();
            if n < lo || n > hi { continue; }
            let size = r.d50 * (SORTING * n).exp();
            if rng.next_f64() > (smallest / size).powi(2) { continue; }
            covered += std::f64::consts::PI * (size / 2.).powi(2) * LONG;
            sizes.push(size);
        }
        sizes.sort_by(|a, b| b.total_cmp(a));
        for size in sizes {
            for _ in 0..24 {
                let x = rng.next_f64() * self.length;
                let z = (rng.next_f64() - 0.5) * width;
                let b = size / 2. * (0.9 + 0.2 * rng.next_f64());
                let a = b * LONG * (0.85 + 0.3 * rng.next_f64());
                let c = b * SHORT * (0.8 + 0.4 * rng.next_f64());
                // Long axes mostly across the flow, within forty degrees of it.
                let yaw = std::f64::consts::FRAC_PI_2 + (rng.next_f64() - 0.5) * 1.4;
                let probe = Stone { centre: Vector3::new(x, 0., z), axes: Vector3::new(a, c, b), yaw, dip: 0., key: false };
                if hash.clear(&stones, &probe) {
                    let ground = self.ground_height(x, z);
                    let buried = 0.33 + 0.17 * rng.next_f64();
                    let stone = Stone { centre: Vector3::new(x, ground + c * (1. - 2. * buried), z),
                        dip: (10. + 20. * rng.next_f64()).to_radians(), ..probe };
                    hash.add(stones.len(), &stone);
                    stones.push(stone);
                    break;
                }
            }
        }
        self.stones = stones;
    }
}

/// A reach's flow at a given discharge, settled over its bed (`shallow_water`), on a grid
/// of its own over the channel.
pub struct Flow {
    pub water: crate::procedural::shallow_water::ShallowWater,
    /// The grid's corner (x, z) in the reach's frame.
    pub min: (f64, f64),
    pub discharge: f64,
    /// The air entrained in each cell's water, as the depth it would stand to alone (m), and
    /// what each cell entrains (m³/s) (`aerate`).
    pub air: Vec<f64>,
    pub entrained: Vec<f64>,
    /// The turbulence the flow arrives at a step's crest with, u' / V (`approach_turbulence`).
    pub turbulence: f64,
    /// The air in the falling sheets over the steps, as a depth (m), and how far each cell's
    /// water has fallen free, m along its path (`falls`).
    pub sheet: Vec<f64>,
    pub fallen: Vec<f64>,
    /// The jet each cell's water is in, where it is falling free or flying over the pool
    /// below (`jets`).
    pub jets: Vec<Option<Nappe>>,
    /// The turbulence's kinetic energy in each cell's water, m²/s² (`agitate`).
    pub energy: Vec<f64>,
}

/// A sheet of water leaving a crest: where it left it (x, z in the reach's frame) and at what
/// level, its speed and heading then (a unit vector in x, z).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Nappe {
    pub origin: (f64, f64),
    pub crest: f64,
    pub speed: f64,
    pub heading: (f64, f64),
}

impl Nappe {
    /// The height of its upper surface over (x, z): falling from the crest as a projectile
    /// launched level at its speed, `crest - g s² / 2V²`, s how far out along its heading.
    pub fn height(&self, x: f64, z: f64) -> f64 {
        let s = ((x - self.origin.0) * self.heading.0 + (z - self.origin.1) * self.heading.1).max(0.);
        self.crest - G * s * s / (2. * self.speed.max(0.05).powi(2))
    }
}

/// The finer grains' share of the median that sets the friction the solver's grid doesn't
/// resolve: the gravel between the stones (`SMALLEST`).
const FRICTION_GRAIN: f64 = SMALLEST;

impl Bed {
    /// The flow of `discharge` m³/s over the bed, run until it is steady: entering across the
    /// channel at the reach's head, over its stones, which stand on the solver's grid as part
    /// of its bed (their drag the pressure on them), the finer grains' friction by Manning's
    /// law with Strickler's n for their size.
    pub fn flow(&self, discharge: f64) -> Flow { self.flow_cached(discharge, None) }

    /// The flow of `discharge` m³/s (`flow`), its settled water kept in directory `cache`
    /// under a key of the bed's description (`flow_file`) and read from there when it is.
    pub fn flow_cached(&self, discharge: f64, cache: Option<(&str, u64)>) -> Flow {
        use crate::procedural::shallow_water::ShallowWater;
        let r = &self.reach;
        let cell = (r.d50 / 2.).clamp(0.05, 0.15);
        let half = 0.65 * r.width;
        let (nx, nz) = ((self.length / cell).floor() as usize, (2. * half / cell).ceil() as usize);
        let min = (0., -half);
        let corners: Vec<f64> = (0..(nz + 1) * (nx + 1)).map(|k| {
            let (i, j) = (k % (nx + 1), k / (nx + 1));
            self.surface_height(min.0 + i as f64 * cell, min.1 + j as f64 * cell)
        }).collect();
        let manning = (FRICTION_GRAIN * r.d50).powf(1. / 6.) / 21.1;
        let mut water = ShallowWater::new(corners, nx, nz, cell, manning);
        water.inflow_slope = Some(r.slope);
        // The water enters over the middle four fifths of the channel's width.
        let rows: Vec<usize> = (0..nz).filter(|&j| (min.1 + (j as f64 + 0.5) * cell).abs() < 0.4 * r.width).collect();
        for &j in &rows { water.inflow[j] = discharge / (rows.len() as f64 * cell); }
        // From near steady (its pools full, the flow over them), for long enough for the
        // water to cross the reach twice at its mean speed.
        let q = discharge / (rows.len() as f64 * cell);
        water.start_near_steady(q, r.slope, |_, j| rows.contains(&j));
        let speed = ferguson_speed(ferguson_depth(discharge / r.width, r.slope, r.d84()), r.slope, r.d84()).max(0.3);
        let until = 2. * self.length / speed + 10.;
        let path = cache.map(|(dir, seed)| self.flow_file(dir, seed, discharge));
        let kept = path.as_ref().and_then(|p| crate::assets::read(p).ok())
            .filter(|b| b.len() == water.state.len() * 24);
        if let Some(bytes) = kept {
            for (k, s) in water.state.iter_mut().enumerate() {
                for (c, v) in s.iter_mut().enumerate() {
                    let at = 24 * k + 8 * c;
                    *v = f64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
                }
            }
            water.time = until;
            println!("Stream: {:.2} m³/s settled, read from {}", discharge, path.as_deref().unwrap_or(""));
        } else {
            let started = web_time::Instant::now();
            water.run(until);
            println!("Stream: {:.2} m³/s settled over {:.0} s in {} by {} cells of {:.0} mm in {:.1} s; {:.2} m³/s leaving",
                discharge, until, nx, nz, cell * 1e3, started.elapsed().as_secs_f64(), water.discharge(nx - 1));
            if let Some(path) = &path { keep(path, &water.state.iter().flatten().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>()); }
        }
        let tu = crate::terrain::hydraulics::approach_turbulence(r.depth, r.slope, ferguson_speed(r.depth, r.slope, r.d84()));
        let mut flow = Flow { water, min, discharge, air: vec![], entrained: vec![], turbulence: tu, sheet: vec![], fallen: vec![], jets: vec![], energy: vec![] };
        flow.aerate();
        flow.agitate();
        let falling = flow.sheet.iter().filter(|a| **a > 0.).count();
        let wet = (0..nx * nz).filter(|&k| flow.water.depth(k % nx, k / nx) > 1e-3).count();
        println!("Stream: {:.1}% of the water falling free (turbulence {:.2}), {:.0}% of it aerated, longest fall {:.2} m",
            100. * falling as f64 / wet.max(1) as f64, flow.turbulence,
            100. * flow.sheet.iter().filter(|a| **a > 1e-4).count() as f64 / falling.max(1) as f64,
            flow.fallen.iter().cloned().fold(0., f64::max));
        let heave: Vec<f64> = (0..nx * nz).filter(|&k| flow.water.depth(k % nx, k / nx) > 1e-3)
            .map(|k| flow.energy[k] / G).collect();
        let mut sorted = heave.clone();
        sorted.sort_by(f64::total_cmp);
        println!("Stream: turbulence lifting the surface by k / g {:.0} mm on the median, {:.0} mm at the 95th percentile",
            1e3 * sorted.get(sorted.len() / 2).copied().unwrap_or(0.), 1e3 * sorted.get(sorted.len() * 95 / 100).copied().unwrap_or(0.));
        flow
    }
}

/// Raised when a change alters the settled flow a stream's cache keeps (the bed, the solver).
const FLOW_FORMAT: &str = "1";

impl Bed {
    /// Where the settled flow of `discharge` m³/s over the bed seeded by `seed` is kept in
    /// directory `dir`.
    pub fn flow_file(&self, dir: &str, seed: u64, discharge: f64) -> String {
        let r = &self.reach;
        let parameters = format!("{:?}", (r.bankfull, r.slope, self.length, seed, discharge));
        let key = crate::world::key(&["stream flow", FLOW_FORMAT, &parameters]);
        std::path::Path::new(dir).join(format!("stream-{}.bin", key)).to_string_lossy().into_owned()
    }
}

/// Keep `bytes` in `path`, written under another name first so the file is never there in part;
/// where nothing can be written (a browser), nothing is.
fn keep(path: &str, bytes: &[u8]) {
    let path = std::path::Path::new(path);
    if let Some(dir) = path.parent() && std::fs::create_dir_all(dir).is_err() { return; }
    let partial = path.with_extension("bin.part");
    if std::fs::write(&partial, bytes).is_ok() && std::fs::rename(&partial, path).is_err() {
        let _ = std::fs::remove_file(&partial);
    }
}

/// Rajaratnam's air entrainment by a hydraulic jump: the ratio of the air it takes in to the
/// water through it, for an inflow of Froude number `froude` (0.018 (Fr₁ - 1)^1.245; Chanson
/// 1997 quotes it; to verify against Rajaratnam 1962).
pub fn jump_entrainment(froude: f64) -> f64 { 0.018 * (froude - 1.).max(0.).powf(1.245) }

/// The speed bubbles rise out of the water at, m/s (millimetre bubbles).
const BUBBLE_RISE: f64 = crate::terrain::hydraulics::BUBBLE_RISE;
/// The bubbles' radius in whitewater for its optics, m: their Sauter mean (the ratio of their
/// volume to their area, which sets the cross section a volume of air presents), larger than
/// the median of the bubble chords Chanson measured in jumps and plunging jets (most of a
/// millimetre to four), as the few large bubbles hold much of the air: about 5 mm across.
pub const BUBBLE: f64 = 2.5e-3;
/// Bubbles' asymmetry parameter: they scatter forwards, refracting light about them.
const BUBBLE_G: f64 = 0.85;

/// How steeply a supercritical flow's surface must fall along it for the water to be taken as
/// having left the bed, falling free over a step or off a stone (a model choice: a jet leaving
/// a sharp crest at 1.5 m/s falls at this slope a few centimetres out; water hugging a
/// rounded stone, slower to steepen, stays on it).
const SEPARATION: f64 = 0.5;

impl Flow {
    /// The sheets of water falling free over the steps and stones, and the air they take in
    /// as they fall. Where rapid water's surface falls along the flow steeper than `SEPARATION`,
    /// it has left the bed: a nappe, a jet like a waterfall's (`hydraulics::Jet`), its surfaces
    /// disturbed by the turbulence it brought from upstream, 0.38 u'/V of the path it has
    /// fallen, taking in air once the disturbance passes `AERATION_ONSET`, until it is aerated
    /// through (`Jet::aerated`), half air (`hydraulics::AIR`). The path is carried down with the
    /// flow (upwind, steady), each falling cell adding its own, and ends where the water slows
    /// below critical in the pool: there the sheet's air joins the pool's (`aerate`). Fills
    /// `fallen` (m) and `sheet`, the air in each falling cell's water as a depth (m).
    pub fn falls(&mut self) {
        use crate::terrain::hydraulics::{AERATION_ONSET, AIR};
        let w = &self.water;
        let (nx, nz, cell) = (w.nx, w.nz, w.cell);
        let n = nx * nz;
        let depth: Vec<f64> = (0..n).map(|k| w.depth(k % nx, k / nx)).collect();
        let vel: Vec<(f64, f64)> = (0..n).map(|k| w.velocity(k % nx, k / nx)).collect();
        let level = |k: usize| w.state[k][0];
        let wet = |k: usize| depth[k] > 1e-3;
        // The surface's slope down the flow, by differences across the cell between wet
        // neighbours (one-sided at the edges of the water).
        let slope_along = |i: usize, j: usize| {
            let k = j * nx + i;
            let (u, v) = vel[k];
            let speed = u.hypot(v);
            if speed < 1e-6 { return 0.; }
            let grad = |a: Option<usize>, b: Option<usize>, d: f64| {
                let a = a.filter(|&a| wet(a));
                let b = b.filter(|&b| wet(b));
                match (a, b) {
                    (Some(a), Some(b)) => (level(b) - level(a)) / (2. * d),
                    (Some(a), None) => (level(k) - level(a)) / d,
                    (None, Some(b)) => (level(b) - level(k)) / d,
                    _ => 0.,
                }
            };
            let gx = grad((i > 0).then(|| k - 1), (i + 1 < nx).then(|| k + 1), cell);
            let gz = grad((j > 0).then(|| k - nx), (j + 1 < nz).then(|| k + nx), cell);
            (gx * u + gz * v) / speed
        };
        let rapid: Vec<bool> = (0..n).map(|k| wet(k) && vel[k].0.hypot(vel[k].1) > (G * depth[k]).sqrt()).collect();
        let fall: Vec<f64> = (0..n).map(|k| {
            if !rapid[k] { return 0.; }
            let s = -slope_along(k % nx, k / nx);
            if s > SEPARATION { cell * (1. + s * s).sqrt() } else { 0. }
        }).collect();
        // The path fallen, carried down: each cell's the mean of what flows into it, weighted
        // by the flux through each face, plus its own; none where the water is tranquil.
        let mut fallen = vec![0.; n];
        for _ in 0..4 * nx.max(nz) {
            let mut changed = 0f64;
            let next: Vec<f64> = (0..n).map(|k| {
                if !rapid[k] { return 0.; }
                let (i, j) = (k % nx, k / nx);
                let (mut sum, mut weight) = (0., 0.);
                let mut from = |m: usize, inward: f64| if inward > 0. && wet(m) { sum += inward * fallen[m]; weight += inward; };
                if i > 0 { from(k - 1, vel[k - 1].0); }
                if i + 1 < nx { from(k + 1, -vel[k + 1].0); }
                if j > 0 { from(k - nx, vel[k - nx].1); }
                if j + 1 < nz { from(k + nx, -vel[k + nx].1); }
                (if weight > 0. { sum / weight } else { 0. }) + fall[k]
            }).collect();
            for k in 0..n { changed = changed.max((next[k] - fallen[k]).abs()); }
            fallen = next;
            if changed < 1e-4 * cell { break; }
        }
        let tu = self.turbulence;
        self.sheet = (0..n).map(|k| {
            if fall[k] <= 0. { return 0.; }
            let disturbed = (0.38 * tu * fallen[k] - AERATION_ONSET).max(0.);
            let aerated = (disturbed / (0.5 * depth[k]).max(1e-4)).min(1.);
            aerated * AIR * depth[k]
        }).collect();
        self.fallen = fallen;
        self.jets = self.nappes(&fall);
    }

    /// The jets leaving the crests: the shallow water equations, which hold the flow's
    /// pressure hydrostatic, lay a sheet falling over a step down the step's face, where a real
    /// one leaves the crest and flies clear of it, with air behind. Each cell where the water
    /// falls (`fall` positive) takes the jet of the cell its water comes from most (by the flux
    /// through the face between), or, where that one isn't in a jet, launches one from it: from
    /// its centre, at its level and speed, along its flow. Cells of the pool below take the jet
    /// on while it is still above their water: it flies over before it plunges in.
    fn nappes(&self, fall: &[f64]) -> Vec<Option<Nappe>> {
        let w = &self.water;
        let (nx, nz, cell) = (w.nx, w.nz, w.cell);
        let n = nx * nz;
        let depth: Vec<f64> = (0..n).map(|k| w.depth(k % nx, k / nx)).collect();
        let vel: Vec<(f64, f64)> = (0..n).map(|k| w.velocity(k % nx, k / nx)).collect();
        let centre = |k: usize| (self.min.0 + ((k % nx) as f64 + 0.5) * cell, self.min.1 + ((k / nx) as f64 + 0.5) * cell);
        // The neighbour each cell's water comes from most, if any comes in.
        let source: Vec<Option<usize>> = (0..n).map(|k| {
            let (i, j) = (k % nx, k / nx);
            let mut best: Option<(usize, f64)> = None;
            let mut consider = |m: usize, inward: f64| {
                let flux = inward * depth[m];
                if flux > 0. && depth[m] > 1e-3 && best.is_none_or(|b| flux > b.1) { best = Some((m, flux)); }
            };
            if i > 0 { consider(k - 1, vel[k - 1].0); }
            if i + 1 < nx { consider(k + 1, -vel[k + 1].0); }
            if j > 0 { consider(k - nx, vel[k - nx].1); }
            if j + 1 < nz { consider(k + nx, -vel[k + nx].1); }
            best.map(|b| b.0)
        }).collect();
        let mut jets: Vec<Option<Nappe>> = vec![None; n];
        for _ in 0..4 * nx.max(nz) {
            let next: Vec<Option<Nappe>> = (0..n).map(|k| {
                let m = source[k]?;
                if fall[k] > 0. {
                    return Some(jets[m].unwrap_or_else(|| {
                        let (u, v) = vel[m];
                        let speed = u.hypot(v);
                        Nappe { origin: centre(m), crest: w.state[m][0], speed, heading: if speed > 1e-6 { (u / speed, v / speed) } else { (1., 0.) } }
                    }));
                }
                let jet = jets[m]?;
                let (x, z) = centre(k);
                (depth[k] > 1e-3 && jet.height(x, z) > w.state[k][0]).then_some(jet)
            }).collect();
            if next == jets { break; }
            jets = next;
        }
        jets
    }

    /// The jet over (x, z) in the reach's frame, if water is flying there: its cell's.
    pub fn nappe_at(&self, x: f64, z: f64) -> Option<Nappe> {
        let w = &self.water;
        if self.jets.is_empty() { return None; }
        let i = ((x - self.min.0) / w.cell).floor();
        let j = ((z - self.min.1) / w.cell).floor();
        if i < 0. || j < 0. || i >= w.nx as f64 || j >= w.nz as f64 { return None; }
        self.jets[j as usize * w.nx + i as usize]
    }

    /// The air the flow takes in and carries. Where rapid flow slows back below critical (the
    /// plunge below a step, a jump in a pool: the shallow water equations make each a shock,
    /// smeared over a few cells), the jump entrains Rajaratnam's share of the water through it
    /// (`jump_entrainment`), each cell taking what the drop in the inflow's Froude number across
    /// it accounts for, so a smeared jump takes in the whole. The air rides the flow down,
    /// steady (`∇·(A u) = S - A w_r / h`, upwind), rising out of the water at the bubbles' rise
    /// speed through its depth.
    pub fn aerate(&mut self) {
        self.falls();
        let w = &self.water;
        let (nx, nz, cell) = (w.nx, w.nz, w.cell);
        let fr = |i: usize, j: usize| {
            let h = w.depth(i, j);
            if h < 5e-3 { return 0.; }
            let (u, v) = w.velocity(i, j);
            (u * u + v * v).sqrt() / (G * h).sqrt()
        };
        let froude: Vec<f64> = (0..nx * nz).map(|k| fr(k % nx, k / nx)).collect();
        let mut entrained = vec![0.; nx * nz];
        for j in 0..nz {
            for i in 0..nx {
                let k = j * nx + i;
                if froude[k] <= 1. { continue; }
                // The neighbour the flow goes to.
                let (u, v) = w.velocity(i, j);
                let (a, b) = if u.abs() >= v.abs() { ((i as i64 + u.signum() as i64), j as i64) } else { (i as i64, (j as i64 + v.signum() as i64)) };
                if a < 0 || b < 0 || a >= nx as i64 || b >= nz as i64 { continue; }
                let next = froude[b as usize * nx + a as usize];
                let drop = jump_entrainment(froude[k]) - jump_entrainment(next);
                if drop <= 0. { continue; }
                let q = w.depth(i, j) * (u * u + v * v).sqrt() * cell;
                entrained[k] = drop * q;
            }
        }
        let source: Vec<f64> = entrained.iter().map(|e| e / (cell * cell)).collect();
        let depth: Vec<f64> = (0..nx * nz).map(|k| w.depth(k % nx, k / nx)).collect();
        // Rising out at the bubbles' speed through the depth; a falling sheet carries the air
        // it took in as it fell.
        let air = self.carry(&source, |k, _| BUBBLE_RISE / depth[k].max(0.01), &self.sheet);
        self.air = air;
        self.entrained = entrained;
    }

    /// The turbulence in the water. All the energy the flow loses, to its bed's friction, over
    /// stones and in jumps and plunges, goes first into turbulence: each cell takes g F ΔH
    /// for each flux F (m²/s) of water arriving from a neighbour whose total head (level and
    /// velocity head) is ΔH higher. The water carries it down (`carry`, its depth-integrated
    /// energy h k), and it decays as eddies as large as the depth turn it over in their own
    /// time, ε = k^(3/2) / h (Kolmogorov's scaling with the depth as the integral scale, the
    /// constant taken as one).
    pub fn agitate(&mut self) {
        let w = &self.water;
        let (nx, nz, cell) = (w.nx, w.nz, w.cell);
        let n = nx * nz;
        let depth: Vec<f64> = (0..n).map(|k| w.depth(k % nx, k / nx)).collect();
        let vel: Vec<(f64, f64)> = (0..n).map(|k| w.velocity(k % nx, k / nx)).collect();
        let head: Vec<f64> = (0..n).map(|k| w.state[k][0] + (vel[k].0.powi(2) + vel[k].1.powi(2)) / (2. * G)).collect();
        let source: Vec<f64> = (0..n).map(|k| {
            let (i, j) = (k % nx, k / nx);
            if depth[k] < 1e-3 { return 0.; }
            let mut power = 0.;
            let mut from = |m: usize, inward: f64| {
                if depth[m] > 1e-3 && inward > 0. { power += G * inward * depth[m] * (head[m] - head[k]).max(0.); }
            };
            if i > 0 { from(k - 1, vel[k - 1].0); }
            if i + 1 < nx { from(k + 1, -vel[k + 1].0); }
            if j > 0 { from(k - nx, vel[k - nx].1); }
            if j + 1 < nz { from(k + nx, -vel[k + nx].1); }
            power / cell
        }).collect();
        let carried = self.carry(&source, |k, a| {
            let h = depth[k].max(0.01);
            (a.max(0.) / h).sqrt() / h
        }, &[]);
        self.energy = (0..n).map(|k| if depth[k] > 1e-3 { carried[k] / depth[k] } else { 0. }).collect();
    }

    /// The water surface's turbulent heave at (x, z) by eddies `size` m across, its standard
    /// deviation (m): the turbulence's energy lifting the surface against gravity, k / g
    /// (Brocchini and Peregrine 2001's measure of a surface's disturbance). Past about the
    /// eddies' own size (their k / gL past one) the surface breaks, its slopes near two, into
    /// spray and air (the whiteness draws it): a height field draws the surface only while it
    /// holds together, its slopes no more than about one, so its peaks (three deviations) within
    /// a third of the eddies' size, and within half the depth.
    pub fn heave(&self, x: f64, z: f64, size: f64) -> f64 {
        if self.energy.is_empty() { return 0.; }
        let (k, h) = (self.field_at(&self.energy, x, z), self.at(x, z).0);
        (k / G).min(0.5 * h).min(size / 9.)
    }

    /// A field of the cells at (x, z), bilinear between their centres.
    pub fn field_at(&self, f: &[f64], x: f64, z: f64) -> f64 {
        let w = &self.water;
        let fx = ((x - self.min.0) / w.cell - 0.5).clamp(0., (w.nx - 1) as f64 - 1e-9);
        let fz = ((z - self.min.1) / w.cell - 0.5).clamp(0., (w.nz - 1) as f64 - 1e-9);
        let (i, j) = (fx.floor() as usize, fz.floor() as usize);
        let (a, b) = (fx - i as f64, fz - j as f64);
        let (i1, j1) = ((i + 1).min(w.nx - 1), (j + 1).min(w.nz - 1));
        let c = |i: usize, j: usize| f[j * w.nx + i];
        (c(i, j) * (1. - a) + c(i1, j) * a) * (1. - b) + (c(i, j1) * (1. - a) + c(i1, j1) * a) * b
    }

    /// A quantity carried by the flow, steady: per unit area, its `source` (per second) and
    /// `rate(cell, value)` (per second) of it lost, carried by the water between cells (`∇·(A
    /// u) = S - r A`, upwind), and no less than `floor` anywhere. Solved by sweeps in
    /// pseudo-time, each step as long as the fastest water takes to cross half a cell, the
    /// loss taken implicitly, for as long as the water takes to cross the reach three times.
    fn carry(&self, source: &[f64], rate: impl Fn(usize, f64) -> f64 + Sync, floor: &[f64]) -> Vec<f64> {
        let w = &self.water;
        let (nx, nz, cell) = (w.nx, w.nz, w.cell);
        let vel: Vec<(f64, f64)> = (0..nx * nz).map(|k| w.velocity(k % nx, k / nx)).collect();
        let depth: Vec<f64> = (0..nx * nz).map(|k| w.depth(k % nx, k / nx)).collect();
        let fastest = vel.iter().map(|(u, v)| u.abs().max(v.abs())).fold(0.3, f64::max);
        let dt = 0.45 * cell / fastest;
        let mean = vel.iter().map(|(u, v)| u.hypot(*v)).filter(|s| *s > 0.05).sum::<f64>() / (nx * nz) as f64;
        let steps = ((3. * nx as f64 * cell / mean.max(0.2)) / dt).min(20_000.) as usize;
        // Face velocities, the mean of the cells either side; none into dry cells.
        let face = |a: usize, b: usize, x: bool| {
            if depth[a] < 1e-3 || depth[b] < 1e-3 { return 0.; }
            if x { 0.5 * (vel[a].0 + vel[b].0) } else { 0.5 * (vel[a].1 + vel[b].1) }
        };
        let mut a = vec![0.; nx * nz];
        for _ in 0..steps {
            let next: Vec<f64> = (0..nx * nz).map(|k| {
                let (i, j) = (k % nx, k / nx);
                if depth[k] < 1e-3 { return 0.; }
                let mut net = source[k];
                let mut flux = |n: usize, speed: f64, outward: bool| {
                    // speed along the axis, positive towards higher index.
                    let out = if outward { speed } else { -speed };
                    if out > 0. { net -= out * a[k] / cell; } else { net -= out * a[n] / cell; }
                };
                if i + 1 < nx { flux(k + 1, face(k, k + 1, true), true); } else { flux(k, vel[k].0.max(0.), true); }
                if i > 0 { flux(k - 1, face(k - 1, k, true), false); }
                if j + 1 < nz { flux(k + nx, face(k, k + nx, false), true); }
                if j > 0 { flux(k - nx, face(k - nx, k, false), false); }
                ((a[k] + dt * net) / (1. + dt * rate(k, a[k]))).max(floor.get(k).copied().unwrap_or(0.))
            }).collect();
            a = next;
        }
        a
    }

    /// The air (as a depth, m) and the water's depth (m) at (x, z) in the reach's frame,
    /// bilinear between the cells' centres.
    pub fn air_at(&self, x: f64, z: f64) -> (f64, f64) {
        let w = &self.water;
        if self.air.is_empty() { return (0., 0.); }
        let fx = ((x - self.min.0) / w.cell - 0.5).clamp(0., (w.nx - 1) as f64 - 1e-9);
        let fz = ((z - self.min.1) / w.cell - 0.5).clamp(0., (w.nz - 1) as f64 - 1e-9);
        let (i, j) = (fx.floor() as usize, fz.floor() as usize);
        let (a, b) = (fx - i as f64, fz - j as f64);
        let i1 = (i + 1).min(w.nx - 1);
        let j1 = (j + 1).min(w.nz - 1);
        let mix = |f: &dyn Fn(usize, usize) -> f64| (f(i, j) * (1. - a) + f(i1, j) * a) * (1. - b) + (f(i, j1) * (1. - a) + f(i1, j1) * a) * b;
        (mix(&|i, j| self.air[j * w.nx + i]), mix(&|i, j| w.depth(i, j)))
    }

    /// The share of light that aerated water at (x, z) diffuses back, white: the bubbles'
    /// optical depth through it, 1.5 A / r for air A (as a depth) in bubbles of radius r, and
    /// of the reduced depth (1 - g) τ a two-stream slab over a dark bed reflects τ' 3/4 / (1 +
    /// τ' 3/4).
    pub fn whiteness(&self, x: f64, z: f64) -> f64 {
        let (air, _) = self.air_at(x, z);
        let reduced = (1. - BUBBLE_G) * 1.5 * air / BUBBLE;
        0.75 * reduced / (1. + 0.75 * reduced)
    }

    /// The water's surface as a mesh in the reach's frame mapped by `frame`, over the cells
    /// with water, each cut into quads about `FINE` m across: its level between the grid's
    /// corners, each at the mean level of the wet cells about it (dipping just under the bed
    /// where all are dry, so the water meets the stones it laps against), raised where a jet
    /// flies over it to the jet's surface (`Nappe::height`), and heaved by its turbulence
    /// (`heave`) in the shape `relief` gives (of unit deviation), its eddies `size` m across, and
    /// with the standing `waves`.
    pub fn surface(&self, frame: &crate::na::Affine3<f64>, relief: &(dyn Fn(f64, f64) -> f64 + Sync), size: f64, waves: &(dyn Fn(f64, f64) -> f64 + Sync)) -> crate::shapes::mesh::IndexedMesh {
        let w = &self.water;
        let (nx, nz, cell) = (w.nx, w.nz, w.cell);
        let wet = |i: usize, j: usize| w.depth(i, j) > 1e-3;
        let corners: Vec<f64> = (0..(nz + 1) * (nx + 1)).map(|k| {
            let (i, j) = (k % (nx + 1), k / (nx + 1));
            let (mut sum, mut n) = (0., 0);
            for (a, b) in [(i.wrapping_sub(1), j.wrapping_sub(1)), (i, j.wrapping_sub(1)), (i.wrapping_sub(1), j), (i, j)] {
                if a < nx && b < nz && wet(a, b) { sum += w.state[b * nx + a][0]; n += 1; }
            }
            if n > 0 { sum / n as f64 } else { w.corner(i, j) - 0.02 }
        }).collect();
        let m = (cell / FINE).ceil().max(1.) as usize;
        let (fx, fz) = (nx * m + 1, nz * m + 1);
        let fine = cell / m as f64;
        let positions = (0..fx * fz).map(|k| {
            let (a, b) = (k % fx, k / fx);
            let (i, j) = ((a / m).min(nx - 1), (b / m).min(nz - 1));
            let (s, t) = ((a - i * m) as f64 / m as f64, (b - j * m) as f64 / m as f64);
            let c = |di: usize, dj: usize| corners[(j + dj) * (nx + 1) + i + di];
            let mut y = (c(0, 0) * (1. - s) + c(1, 0) * s) * (1. - t) + (c(0, 1) * (1. - s) + c(1, 1) * s) * t;
            let (x, z) = (self.min.0 + a as f64 * fine, self.min.1 + b as f64 * fine);
            if let Some(jet) = self.jets.get(j * nx + i).copied().flatten() { y = y.max(jet.height(x, z)); }
            y += self.heave(x, z, size) * relief(x, z) + waves(x, z);
            frame.transform_point(&crate::na::Point3::new(x, y, z)).coords
        }).collect();
        let mut triangles = vec![];
        for j in 0..nz {
            for i in 0..nx {
                if !wet(i, j) { continue; }
                for b in j * m..(j + 1) * m {
                    for a in i * m..(i + 1) * m {
                        let k = b * fx + a;
                        triangles.push([k, k + 1, k + fx + 1]);
                        triangles.push([k, k + fx + 1, k + fx]);
                    }
                }
            }
        }
        crate::shapes::mesh::IndexedMesh { positions, normals: vec![], triangles, texcoords: vec![] }
    }

    /// The depth (m) and velocity (along x and z, m/s) at (x, z) in the reach's frame,
    /// bilinear between the cells' centres (the cell's own made the eddies' axes jump at its
    /// edges, in squares).
    pub fn at(&self, x: f64, z: f64) -> (f64, f64, f64) {
        let w = &self.water;
        let fx = ((x - self.min.0) / w.cell - 0.5).clamp(0., (w.nx - 1) as f64 - 1e-9);
        let fz = ((z - self.min.1) / w.cell - 0.5).clamp(0., (w.nz - 1) as f64 - 1e-9);
        let (i, j) = (fx.floor() as usize, fz.floor() as usize);
        let (a, b) = (fx - i as f64, fz - j as f64);
        let (i1, j1) = ((i + 1).min(w.nx - 1), (j + 1).min(w.nz - 1));
        let mut out = (0., 0., 0.);
        for (ii, jj, wt) in [(i, j, (1. - a) * (1. - b)), (i1, j, a * (1. - b)), (i, j1, (1. - a) * b), (i1, j1, a * b)] {
            let (u, v) = w.velocity(ii, jj);
            out.0 += wt * w.depth(ii, jj);
            out.1 += wt * u;
            out.2 += wt * v;
        }
        out
    }
}

/// The lee waves standing behind stones in tranquil water. The shallow water equations hold
/// the pressure hydrostatic, so their waves don't disperse: in rapid flow they draw the V of
/// shocks off each stone themselves (the Mach angle, sin β = 1 / Fr), but in tranquil flow the
/// waves that stand behind an obstacle are those whose speed against the current matches it,
/// at the stationary wavelength (`river_water::stationary_wavelength`), which only dispersion
/// gives. Each stone whose top is near the surface in tranquil water is a source of them:
///
/// - their height at the stone, linear theory's response of the surface over a bump of the
///   stone's height a in flow of Froude number F, a F² / (1 - F²), no more than a, nor than a
///   third of the depth;
/// - spreading behind it in a wake whose half angle is Kelvin's 19.47° in deep water, widening
///   towards 90° as the flow nears critical (Havelock), the crests across the flow, their
///   height falling as the square root of the distance as the wake widens;
/// - and damped by the turbulence (`Flow::energy`) as an eddy viscosity, ν = 0.09 √k h (the
///   k-ε model's, with ε = k^(3/2) / h), which takes a wave's energy at 2 ν κ² (Lamb), while
///   the current carries it away from the stone at U - c_g: over (U - c_g) / (2 ν κ²) metres.
///   In churned pools that is millimetres; on glassy tongues of fast water, metres.
pub struct LeeWaves {
    sources: Vec<WaveSource>,
    /// Sources by cell of `cell` m.
    cells: std::collections::HashMap<(i64, i64), Vec<usize>>,
    cell: f64,
}

/// One stone's train of lee waves.
#[derive(Clone, Debug)]
struct WaveSource {
    /// Where its waves begin (the stone's downstream side), the current's heading there, and
    /// the stone's radius.
    at: (f64, f64),
    heading: (f64, f64),
    radius: f64,
    height: f64,
    wavenumber: f64,
    /// How far its waves carry, and the tangent of its wake's half angle.
    reach: f64,
    spread: f64,
}

/// The train of lee waves behind a stone `a` m high in water `depth` m deep flowing at
/// `speed` m/s, its turbulence's energy `energy` (m²/s²) (`LeeWaves`): its height at the stone
/// (m), its wavenumber (per m), how far it is drawn (m) and the tangent of its wake's half
/// angle; none in rapid flow, or where the turbulence damps it within a quarter wavelength.
pub fn lee_train(a: f64, depth: f64, speed: f64, energy: f64) -> Option<(f64, f64, f64, f64)> {
    let h = depth.max(1e-3);
    let froude = speed / (G * h).sqrt();
    if froude >= 0.95 { return None; }
    let height = (a * froude * froude / (1. - froude * froude)).min(a).min(h / 3.);
    if height < 1e-3 { return None; }
    let wavenumber = std::f64::consts::TAU / crate::terrain::river_water::stationary_wavelength(speed, h);
    let kd = wavenumber * h;
    let group = 0.5 * speed * (1. + if kd < 20. { 2. * kd / (2. * kd).sinh() } else { 0. });
    let viscosity = (0.09 * energy.max(0.).sqrt() * h).max(1e-6);
    let damping = (speed - group).max(0.) / (2. * viscosity * wavenumber * wavenumber);
    let reach = (WAVE_REACH * damping).min(30. / wavenumber);
    if reach < 0.25 * std::f64::consts::TAU / wavenumber { return None; }
    let angle = 19.47f64.to_radians() + (90f64.to_radians() - 19.47f64.to_radians()) * smoothstep(0.6, 1., froude);
    Some((height, wavenumber, reach, angle.tan().min(20.)))
}

/// The longest a train of lee waves is drawn, in e-folding lengths of its damping.
const WAVE_REACH: f64 = 3.;

impl LeeWaves {
    pub fn new(bed: &Bed, flow: &Flow) -> LeeWaves {
        let mut sources = vec![];
        for stone in &bed.stones {
            let (x, z) = (stone.centre.x, stone.centre.z);
            // The water just upstream of the stone, which meets it.
            let (h0, u0, v0) = flow.at(x, z);
            let speed = u0.hypot(v0);
            if h0 < 1e-3 || speed < 0.05 { continue; }
            let heading = (u0 / speed, v0 / speed);
            let r = stone.footprint();
            let (h, u, v) = flow.at(x - heading.0 * 1.5 * r, z - heading.1 * 1.5 * r);
            let speed = u.hypot(v);
            if h < 0.02 || speed < 0.1 { continue; }
            let froude = speed / (G * h).sqrt();
            if froude >= 0.95 { continue; }
            // The stone's height over the ground about it, no more than the depth it stands in
            // (emergent, it blocks the whole of it). Stones whose tops lie deeper under the
            // water than their own height (the depth over them, h0) stir little of the surface.
            let a = (stone.centre.y + stone.axes.y - bed.ground_height(x, z)).clamp(0., h);
            if h0 > a { continue; }
            let Some(train) = lee_train(a, h, speed, flow.field_at(&flow.energy, x, z)) else { continue };
            let (height, wavenumber, reach, spread) = train;
            sources.push(WaveSource {
                at: (x + heading.0 * r, z + heading.1 * r), heading, radius: r, height, wavenumber,
                reach, spread,
            });
        }
        let cell = sources.iter().map(|s| s.reach).fold(0.25, f64::max).min(2.);
        let mut cells: std::collections::HashMap<(i64, i64), Vec<usize>> = Default::default();
        for (n, s) in sources.iter().enumerate() {
            // Every cell its wake's box touches.
            let (x0, x1) = (s.at.0 - s.reach, s.at.0 + s.reach);
            let (z0, z1) = (s.at.1 - s.reach, s.at.1 + s.reach);
            for i in (x0 / cell).floor() as i64..=(x1 / cell).floor() as i64 {
                for j in (z0 / cell).floor() as i64..=(z1 / cell).floor() as i64 {
                    cells.entry((i, j)).or_default().push(n);
                }
            }
        }
        LeeWaves { sources, cells, cell }
    }

    /// How many stones raise waves.
    pub fn len(&self) -> usize { self.sources.len() }
    pub fn is_empty(&self) -> bool { self.sources.is_empty() }

    /// The waves' height at (x, z) in the reach's frame, m.
    pub fn height(&self, x: f64, z: f64) -> f64 {
        let key = ((x / self.cell).floor() as i64, (z / self.cell).floor() as i64);
        let Some(near) = self.cells.get(&key) else { return 0. };
        near.iter().map(|&n| {
            let w = &self.sources[n];
            let (dx, dz) = (x - w.at.0, z - w.at.1);
            let along = dx * w.heading.0 + dz * w.heading.1;
            if along <= 0. || along > w.reach { return 0.; }
            let across = (-dx * w.heading.1 + dz * w.heading.0).abs();
            let width = w.radius + along * w.spread;
            if across > width { return 0.; }
            let taper = 1. - smoothstep(0.6, 1., across / width);
            let damping = (-WAVE_REACH * along / w.reach).exp() * (1. - smoothstep(0.8, 1., along / w.reach));
            let spreading = (w.radius / (w.radius + along * w.spread)).sqrt();
            w.height * spreading * damping * taper * (w.wavenumber * along).cos()
        }).sum()
    }
}

/// A stream's water: as clear or as coloured as its sediment and dissolved organic matter make
/// it (`river_water::optics`), its surface rougher the faster it flows over the depth beneath
/// it (`river_water`'s roughness from the Froude number).
pub struct StreamWater {
    pub flow: std::sync::Arc<Flow>,
    /// From the world to the reach's frame.
    pub to_reach: crate::na::Affine3<f64>,
    pub body: crate::color::Color,
    pub attenuation: crate::color::Color,
    /// The eddies the air gathers in (`eddies`), and the mean of their factor's exponential,
    /// to keep it one.
    pub noise: SeededNoise,
    pub norm: f64,
    /// The noise's standard deviation, for the surface's relief.
    pub deviation: f64,
    /// The waves standing behind the stones.
    pub waves: LeeWaves,
    /// The largest eddies' size, m: half the water's mean depth.
    pub eddy: f64,
}

/// How strongly the eddies gather the air, in the logarithm of the factor per unit of the
/// noise (a model choice), and how many times as long down the reach as across they are drawn.
const EDDY_CONTRAST: f64 = 3.;
const EDDY_STRETCH: f64 = 2.;
/// The octaves of eddies that heave the surface, from the largest: smaller ones' heave is less
/// than the mesh's spacing.
const RELIEF_OCTAVES: u32 = 3;

impl StreamWater {
    pub fn new(flow: std::sync::Arc<Flow>, waves: LeeWaves, to_reach: crate::na::Affine3<f64>, body: crate::color::Color, attenuation: crate::color::Color, seed: u64) -> StreamWater {
        let noise = SeededNoise::new(seed ^ 0xa1e);
        // The factor's mean over the noise, sampled.
        let mut rng = Pcg32::new(seed, 0xedd1);
        let n = 4096;
        let samples: Vec<f64> = (0..n).map(|_| noise.fbm(Vector3::new(rng.next_f64(), rng.next_f64(), rng.next_f64()) * 100., 5)).collect();
        let norm = samples.iter().map(|f| (EDDY_CONTRAST * f).exp()).sum::<f64>() / n as f64;
        // The relief's deviation, sampled likewise.
        let relief: Vec<f64> = (0..n).map(|_| noise.fbm(Vector3::new(rng.next_f64(), rng.next_f64(), rng.next_f64()) * 100., RELIEF_OCTAVES)).collect();
        let mean = relief.iter().sum::<f64>() / n as f64;
        let deviation = (relief.iter().map(|f| (f - mean).powi(2)).sum::<f64>() / n as f64).sqrt();
        let w = &flow.water;
        let wet: Vec<f64> = (0..w.nx * w.nz).map(|k| w.depth(k % w.nx, k / w.nx)).filter(|h| *h > 0.01).collect();
        let eddy = (0.5 * wet.iter().sum::<f64>() / wet.len().max(1) as f64).clamp(0.03, 0.3);
        StreamWater { flow, to_reach, body, attenuation, noise, norm, deviation, waves, eddy }
    }

    /// How much more air than the flow's mean the eddies at (x, z) gather, its mean one: the
    /// turbulence's eddies, from half as large as the water is deep on the whole down to
    /// centimetres,
    /// drawn out down the reach, the air gathered in them log-normally (fractal noise). (The
    /// solver's air was smooth at its cells, a white haze; with eddies as large as the depth,
    /// smooth and turned with the flow at each point, it was swirled like marbled paper.)
    fn eddies(&self, x: f64, z: f64) -> f64 {
        // (One size for the reach: varying with the depth, the noise's contours of depth
        // drew rings.)
        let size = self.eddy;
        let p = Vector3::new(x / (EDDY_STRETCH * size), z / size, 0.);
        (EDDY_CONTRAST * self.noise.fbm(p, 5)).exp() / self.norm
    }

    /// The eddies' shape at (x, z), of unit deviation: the same eddies the air gathers in
    /// (`eddies`), so the boils that heave the surface are its whitest.
    fn relief(&self, x: f64, z: f64) -> f64 {
        let size = self.eddy;
        self.noise.fbm(Vector3::new(x / (EDDY_STRETCH * size), z / size, 0.), RELIEF_OCTAVES) / self.deviation.max(1e-6)
    }

    /// The water's surface (`Flow::surface`), heaved by its eddies, with the waves standing
    /// behind its stones.
    pub fn surface(&self, frame: &crate::na::Affine3<f64>) -> crate::shapes::mesh::IndexedMesh {
        self.flow.surface(frame, &|x, z| self.relief(x, z), self.eddy, &|x, z| self.waves.height(x, z))
    }

    /// The aerated water at (x, z) as a slab of bubbles: the air there (`Flow::air_at`),
    /// gathered by the eddies, of optical depth τ = 1.5 A / r for air A (as a depth) in bubbles
    /// of radius r, scattering forwards (g), so of reduced depth τ' = (1 - g) τ. By the
    /// two-stream approximation such a slab reflects R = ¾τ' / (1 + ¾τ'), diffuses through
    /// 1 / (1 + ¾τ') of which e^-τ passes straight through, unscattered. Returns (R, the share
    /// diffused through, the share straight through).
    pub fn slab(&self, x: f64, z: f64) -> (f64, f64, f64) {
        let (air, _) = self.flow.air_at(x, z);
        if air <= 0. { return (0., 0., 1.); }
        let tau = 1.5 * air * self.eddies(x, z) / BUBBLE;
        let reduced = 0.75 * (1. - BUBBLE_G) * tau;
        let direct = (-tau).exp();
        (reduced / (1. + reduced), (1. / (1. + reduced) - direct).max(0.), direct)
    }

    /// The share of light passing the surface at `p` (the world's) straight through its
    /// bubbles (`slab`).
    pub fn clear(&self, p: &Vector3<f64>) -> f64 {
        let q = self.to_reach.transform_point(&crate::na::Point3::from(*p));
        self.slab(q.x, q.z).2
    }

    fn water(&self, p: &Vector3<f64>) -> crate::ocean::PhysicalOcean {
        let q = self.to_reach.transform_point(&crate::na::Point3::from(*p));
        let energy = self.flow.field_at(&self.flow.energy, q.x, q.z);
        // The eddies smaller than the relief's (`RELIEF_OCTAVES` of them from `eddy`) tilt the
        // surface below the mesh: their slopes as the microfacets'.
        let smallest = self.eddy / 2f64.powi(RELIEF_OCTAVES as i32);
        crate::ocean::PhysicalOcean {
            water: self.body, roughness: STILL_SLOPE + unresolved_slope(energy, self.eddy, smallest), center: None,
            absorption: Some(self.attenuation), foam: None, surf: None,
        }
    }
}

/// The mean square slope of still water's surface: the faintest ripples of the air over it.
const STILL_SLOPE: f64 = 5e-4;
/// Water's surface tension over its density, m³/s².
const TENSION: f64 = 7.3e-5;

/// The mean square slope (`PhysicalOcean::roughness`) that eddies smaller than `from` metres
/// give a surface over turbulence of energy `energy` (m²/s²) whose largest eddies are `size`
/// metres across. An eddy of size ℓ moves at u² = k (ℓ / L)^(2/3) (Kolmogorov's inertial
/// range), heaving the surface by u² over what restores it, gravity and surface tension,
/// g + (σ / ρ) κ² (κ = 2π / ℓ), so that it slopes by κ η, up to one, past which the surface
/// breaks; the octaves of eddies down to a millimetre add their squares. (Tension flattens the
/// smallest: below a centimetre or so they add little.)
pub fn unresolved_slope(energy: f64, size: f64, from: f64) -> f64 {
    let mut sum = 0.;
    let mut l = from;
    while l > 1e-3 {
        let kappa = std::f64::consts::TAU / l;
        let u2 = energy.max(0.) * (l / size.max(l)).powf(2. / 3.);
        let slope = (kappa * u2 / (G + TENSION * kappa * kappa)).min(1.);
        sum += slope * slope;
        l /= 2.;
    }
    sum
}

impl crate::material::model::MaterialModel for StreamWater {
    fn scatter(&self, r: &crate::ray::Ray, intersection: &crate::intersection::Intersection, s: &crate::scene::Scene) -> crate::material::model::ScatteredRay {
        use crate::material::model::MaterialModel;
        // Aerated water is a slab of bubbles (`slab`): of the light meeting it, it diffuses
        // its share back white, about the surface as it lies (a falling sheet's steep face
        // too), on the side it is met from; its share through diffused out of the other side
        // (so a sheet lit from behind glows, and light reaches the water under a white pool);
        // and the rest passes it as clear water.
        let q = self.to_reach.transform_point(&crate::na::Point3::from(intersection.point));
        let (back, through, _) = self.slab(q.x, q.z);
        let n = intersection.normal;
        let normal = if n.dot(&r.rd) < 0. { n } else { -n };
        let u = crate::geometry::rand();
        if u < back + through {
            let albedo = crate::color::Color::new(0.95, 0.97, 0.97).as_reflectance();
            let normal = if u < back { normal } else { -normal };
            return crate::material::functions::scatter_bsdf(
                &crate::material::bsdf::LambertianBSDF { albedo, normal }, r, &intersection.point, s);
        }
        self.water(&intersection.point).scatter(r, intersection, s)
    }

    fn sun_glint(&self, r: &crate::ray::Ray, intersection: &crate::intersection::Intersection, s: &crate::scene::Scene) -> Option<crate::color::Color> {
        use crate::material::model::MaterialModel;
        self.water(&intersection.point).sun_glint(r, intersection, s)
    }
}

/// How far apart the water surface's vertices are, m: fine enough to draw a jet's curve and
/// the stones' wakes.
const FINE: f64 = 0.025;

/// The stream's water shared between its surface's material and its geometry, which passes
/// shadow rays through its bubbles as `StreamWater::clear` says.
impl crate::material::model::MaterialModel for std::sync::Arc<StreamWater> {
    fn scatter(&self, r: &crate::ray::Ray, intersection: &crate::intersection::Intersection, s: &crate::scene::Scene) -> crate::material::model::ScatteredRay {
        crate::material::model::MaterialModel::scatter(&**self, r, intersection, s)
    }

    fn sun_glint(&self, r: &crate::ray::Ray, intersection: &crate::intersection::Intersection, s: &crate::scene::Scene) -> Option<crate::color::Color> {
        crate::material::model::MaterialModel::sun_glint(&**self, r, intersection, s)
    }
}

/// How many distinct stone shapes a bed's stones are copies of.
const SHAPES: usize = 12;

impl Bed {
    /// The map from the reach's frame to the world's: x down `direction` (made level) from
    /// `start`, y up.
    pub fn frame(start: Vector3<f64>, direction: Vector3<f64>) -> crate::na::Affine3<f64> {
        let d = Vector3::new(direction.x, 0., direction.z).try_normalize(1e-9).unwrap_or(Vector3::z());
        let across = d.cross(&Vector3::y());
        let m = crate::na::Matrix4::new(
            d.x, 0., across.x, start.x,
            d.y, 1., across.y, start.y,
            d.z, 0., across.z, start.z,
            0., 0., 0., 1.);
        crate::na::Affine3::from_matrix_unchecked(m)
    }

    /// The bed as objects: its ground (`ground`), and its stones, copies of a dozen seeded
    /// shapes, as `stones` (keystones and the rest alike), placed by `frame`.
    pub fn objects(&self, frame: crate::na::Affine3<f64>, ground: Box<dyn crate::material::texture::Medium + Sync + Send>,
                   stones: Box<dyn crate::material::texture::Medium + Sync + Send>, seed: u64) -> Vec<crate::sceneobject::SceneObject> {
        use crate::procedural::forest::{PartOf, PartsMaterial};
        use crate::shapes::geometry::Geometry;
        use crate::shapes::transform::Transform;
        use crate::na::{Matrix4, Rotation3};
        let grid = crate::procedural::heightmap::HeightGrid::from_heights(self.min, self.cell, self.nx, self.nz, self.ground.clone());
        let terrain = crate::procedural::heightmap::Terrain { grid: std::sync::Arc::new(grid) };
        let mut out = vec![crate::sceneobject::SceneObject {
            geometry: Box::new(Transform::new(std::sync::Arc::new(terrain) as std::sync::Arc<dyn Geometry + Sync + Send>, frame)),
            medium: ground,
        }];
        // Shapes of unit semi-axes, rounded by the water: a few broken faces worn smooth.
        let shapes: Vec<std::sync::Arc<dyn Geometry + Sync + Send>> = (0..SHAPES).map(|k| {
            let mut shape = crate::procedural::rock::RockShape::boulder(1., 0.25, seed.wrapping_mul(77).wrapping_add(k as u64));
            shape.axes = Vector3::new(1., 1., 1.);
            shape.roughness = 0.05;
            shape.detail = 4;
            std::sync::Arc::new(crate::shapes::mesh::SmoothMesh::from_indexed(&[shape.mesh()])) as std::sync::Arc<dyn Geometry + Sync + Send>
        }).collect();
        let copies: Vec<std::sync::Arc<PartOf<Transform>>> = self.stones.iter().enumerate().map(|(k, s)| {
            // Its long axis turned from the flow by its yaw; turned across the flow, its middle
            // axis points upstream, and tipping it down about the long axis dips it upstream.
            let turn = Rotation3::from_axis_angle(&Vector3::y_axis(), -s.yaw);
            let dip = Rotation3::from_axis_angle(&Vector3::x_axis(), s.dip);
            let m = frame.matrix() * crate::na::Translation3::from(s.centre).to_homogeneous()
                * (turn * dip).to_homogeneous() * Matrix4::new_nonuniform_scaling(&s.axes);
            let item = Transform::new(shapes[k % SHAPES].clone(), crate::na::Affine3::from_matrix_unchecked(m));
            std::sync::Arc::new(PartOf { item, part: 0 })
        }).collect();
        if !copies.is_empty() {
            out.push(crate::sceneobject::SceneObject {
                geometry: Box::new(crate::shapes::geometry_set::GeometrySet::new(&copies)),
                medium: Box::new(crate::material::texture::Solid { m: Box::new(PartsMaterial { parts: vec![stones] }) }),
            });
        }
        out
    }
}

/// Stones by where they are, to keep new ones from overlapping them.
struct Hash {
    cell: f64,
    cells: std::collections::HashMap<(i64, i64), Vec<usize>>,
    largest: f64,
}

impl Hash {
    fn new(cell: f64) -> Hash { Hash { cell, cells: Default::default(), largest: 0. } }

    fn key(&self, x: f64, z: f64) -> (i64, i64) { ((x / self.cell).floor() as i64, (z / self.cell).floor() as i64) }

    fn add(&mut self, i: usize, s: &Stone) {
        let k = self.key(s.centre.x, s.centre.z);
        self.cells.entry(k).or_default().push(i);
        self.largest = self.largest.max(s.axes.x.max(s.axes.z));
    }

    /// Whether `s` lies clear of every stone, allowing them to nestle a fifth into each other.
    fn clear(&self, stones: &[Stone], s: &Stone) -> bool {
        let reach = s.axes.x.max(s.axes.z) + self.largest;
        let (i0, j0) = self.key(s.centre.x - reach, s.centre.z - reach);
        let (i1, j1) = self.key(s.centre.x + reach, s.centre.z + reach);
        for i in i0..=i1 {
            for j in j0..=j1 {
                for &k in self.cells.get(&(i, j)).map_or(&[][..], |v| &v[..]) {
                    let o = &stones[k];
                    let d = ((o.centre.x - s.centre.x).powi(2) + (o.centre.z - s.centre.z).powi(2)).sqrt();
                    if d < 0.8 * (o.footprint() + s.footprint()) { return false; }
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore]
    fn print_reaches() {
        for s in [0.02, 0.04, 0.06, 0.1, 0.15] {
            let r = Reach::new(3., s);
            let bed = Bed::new(r.clone(), 30., 1);
            println!("S {} W {:.2} h {:.2} D50 {:.3} D84 {:.3} max {:.2} steps {} heights {:?} scour {:?} stones {}", s, r.width, r.depth, r.d50, r.d84(), r.coarsest(),
                bed.steps.len(), bed.steps.iter().map(|s| (s.height * 100.).round() / 100.).collect::<Vec<_>>(),
                bed.steps.iter().map(|s| (s.scour * 100.).round() / 100.).collect::<Vec<_>>(), bed.stones.len());
        }
    }

    #[test]
    fn test_a_jump_entrains_rajaratnams_air() {
        // The solver's jump below a chute (as its own test), its air summed over the cells it
        // is smeared across.
        use crate::procedural::shallow_water::ShallowWater;
        let (nx, nz, dx) = (300, 2, 0.05);
        let bed = |x: f64| if x < 4. { 0.075 * (4. - x) } else if x > 13. { 0.08 } else { 0. };
        let corners = (0..(nx + 1) * (nz + 1)).map(|k| bed((k % (nx + 1)) as f64 * dx)).collect();
        let mut water = ShallowWater::new(corners, nx, nz, dx, 0.02);
        water.inflow = vec![0.3; nz];
        water.run(40.);
        // The inflow's Froude number just before the jump.
        let froude: Vec<f64> = (0..nx).map(|i| { let h = water.depth(i, 0); water.velocity(i, 0).0 / (G * h).sqrt() }).collect();
        let jump = (80..260).find(|&i| froude[i] > 1. && froude[i + 1] <= 1.).unwrap();
        let fr1 = froude[jump - 8];
        let mut flow = Flow { water, min: (0., 0.), discharge: 0.3 * nz as f64 * dx, air: vec![], entrained: vec![], turbulence: 0.05, sheet: vec![], fallen: vec![], jets: vec![], energy: vec![] };
        flow.aerate();
        let taken: f64 = (80..260).map(|i| flow.entrained[i]).sum::<f64>() / (0.3 * dx);
        assert!((taken / jump_entrainment(fr1) - 1.).abs() < 0.2, "{} {} {}", taken, jump_entrainment(fr1), fr1);
        // Carried down from the jump and rising out: most just below it.
        let air: Vec<f64> = (0..nx).map(|i| flow.air[i]).collect();
        let peak = (0..nx).max_by(|&a, &b| air[a].total_cmp(&air[b])).unwrap();
        assert!(peak >= jump - 4 && peak < jump + 30, "{} {}", peak, jump);
        assert!(air[peak + 60] < 0.3 * air[peak]);
    }

    #[test]
    fn test_lee_waves_stand_on_glassy_water_and_drown_in_churned() {
        // A 10 cm stone in 30 cm of water at 1 m/s.
        let (a, h, u) = (0.1, 0.3, 1.);
        let froude = u / (G * h).sqrt();
        // Nearly still turbulence (a smooth tongue): the train runs for metres, its crests at
        // the stationary wavelength, in Kelvin's wedge (the flow far from critical).
        let (height, k, reach, spread) = lee_train(a, h, u, 1e-4).unwrap();
        assert!((height - a * froude * froude / (1. - froude * froude)).abs() < 1e-12);
        let lambda = std::f64::consts::TAU / k;
        assert!((lambda - crate::terrain::river_water::stationary_wavelength(u, h)).abs() < 1e-12);
        assert!(lambda > 0.4 && lambda < 0.7, "{}", lambda);
        assert!(reach > 1., "{}", reach);
        assert!((spread - 19.47f64.to_radians().tan()).abs() < 1e-9);
        // A churned pool's turbulence (k / g of a centimetre): damped within half a
        // wavelength; a plunge's (k / g of ten), within a sixth of one.
        let (_, _, churned, _) = lee_train(a, h, u, 0.1).unwrap();
        assert!(churned / WAVE_REACH < 0.5 * lambda, "{} {}", churned, lambda);
        let plunge = lee_train(a, h, u, 1.).map_or(0., |t| t.2);
        assert!(plunge / WAVE_REACH < lambda / 6., "{} {}", plunge, lambda);
        // Rapid water draws its own (shocks, in the solver).
        assert!(lee_train(a, 0.05, 1., 1e-4).is_none());
        // Nearer critical, the wake widens.
        assert!(lee_train(a, h, 1.5, 1e-4).unwrap().3 > spread);
    }

    #[test]
    fn test_turbulence_roughens_the_surface_below_the_mesh() {
        // Still water: no slope from turbulence.
        assert_eq!(unresolved_slope(0., 0.15, 0.02), 0.);
        // A glassy tongue (k / g of a tenth of a millimetre) is nearly a mirror; a churned pool
        // (k / g of a centimetre) rougher than a gale's sea (Cox and Munk's 0.05), near
        // breaking; the most turbulent, broken, no rougher than slopes of one at every octave.
        let glassy = unresolved_slope(1e-3, 0.15, 0.02);
        let churned = unresolved_slope(0.1, 0.15, 0.02);
        assert!(glassy < 2e-3, "{}", glassy);
        assert!(churned > 0.05 && churned < 0.5, "{}", churned);
        assert!(unresolved_slope(100., 0.15, 0.02) <= 5.);
        // Surface tension holds the smallest eddies: the millimetre octaves add little.
        assert!(unresolved_slope(0.1, 0.15, 0.004) < 0.2 * churned);
    }

    #[test]
    fn test_ferguson_keeps_continuity_and_its_limits() {
        let (s, d84) = (0.05, 0.3);
        for q in [0.05, 0.3, 2.] {
            let h = ferguson_depth(q, s, d84);
            assert!((h * ferguson_speed(h, s, d84) / q - 1.).abs() < 1e-6);
        }
        // Deep flow: V / u* → a1 (h / D84)^(1/6); shallow: a2 h / D84.
        let u = |h: f64| (G * h * s).sqrt();
        let deep = 100. * d84;
        assert!((ferguson_speed(deep, s, d84) / u(deep) / (A1 * 100f64.powf(1. / 6.)) - 1.).abs() < 0.02);
        let shallow = 0.01 * d84;
        assert!((ferguson_speed(shallow, s, d84) / u(shallow) / (A2 * 0.01) - 1.).abs() < 0.01);
    }

    #[test]
    fn test_steep_streams_are_coarse_by_lambs_threshold() {
        assert!((critical_shields(0.01) - 0.15 * 0.01f64.powf(0.25)).abs() < 1e-12);
        let r = Reach::new(3., 0.05);
        // A small mountain stream: a few metres wide, half a metre deep in flood, cobbles.
        assert!(r.width > 3. && r.width < 10., "{:?}", r);
        assert!(r.depth > 0.2 && r.depth < 0.8, "{:?}", r);
        assert!(r.d50 > 0.05 && r.d50 < 0.3, "{:?}", r);
        // The flood just moves its median grain.
        let shields = r.depth * r.slope / (DELTA * r.d50);
        assert!((shields / (BANKFULL_EXCESS * critical_shields(r.slope)) - 1.).abs() < 0.01);
        // Steeper, coarser.
        assert!(Reach::new(3., 0.12).d50 > r.d50);
    }

    #[test]
    fn test_steps_keep_to_maximum_resistance() {
        let r = Reach::new(3., 0.05);
        let bed = Bed::new(r.clone(), 60., 1);
        assert!(bed.steps.len() > 4);
        for w in bed.steps.windows(2) {
            let (a, b) = (&w[0], &w[1]);
            let spacing = b.x - a.x;
            let c = a.height / spacing / r.slope;
            assert!((1.2..=1.8).contains(&c), "{}", c);
            // The crests fall at the channel's slope.
            assert!(((a.crest - b.crest) / spacing - r.slope).abs() < 1e-9);
            // Spacing about a channel width, as steps are found (Grant et al.: one to four).
            assert!(spacing > 0.3 * r.width && spacing < 4. * r.width, "{} {}", spacing, r.width);
        }
        // Each pool below its tread, no deeper than the step's height and a half.
        assert!(bed.steps.iter().all(|s| s.scour > 0. && s.scour <= 1.5 * s.height));
        // Plane beds have none.
        assert!(Bed::new(Reach::new(3., 0.02), 20., 1).steps.is_empty());
    }

    #[test]
    fn test_the_stones_cover_the_bed_with_its_grains() {
        let r = Reach::new(3., 0.05);
        let bed = Bed::new(r.clone(), 20., 2);
        let area = bed.length * r.width * (1. + 2. * BANKS);
        let covered: f64 = bed.stones.iter().filter(|s| !s.key)
            .map(|s| std::f64::consts::PI * s.axes.x * s.axes.z).sum();
        let (lo, hi) = (((SMALLEST).ln() / SORTING), ((r.coarsest() / r.d50).ln() / SORTING));
        let want = COVER * (normal_cdf(hi) - normal_cdf(lo)) * area;
        assert!(covered > 0.7 * want && covered < 1.1 * want, "{} {}", covered, want);
        // By area, their median near the bed's (those drawn are its coarser part).
        let mut by_area: Vec<(f64, f64)> = bed.stones.iter().filter(|s| !s.key)
            .map(|s| (s.size(), s.axes.x * s.axes.z)).collect();
        by_area.sort_by(|a, b| a.0.total_cmp(&b.0));
        let total: f64 = by_area.iter().map(|s| s.1).sum();
        let mut sum = 0.;
        let median = by_area.iter().find(|s| { sum += s.1; sum > total / 2. }).unwrap().0;
        assert!(median > 0.8 * r.d50 && median < 2.5 * r.d50, "{} {}", median, r.d50);
        // The keystones stand proud of the bed.
        assert!(bed.stones.iter().any(|s| s.key));
    }
}

#[cfg(test)]
mod measure {
    use super::*;

    /// The air along the channel's middle, from a flow kept in `RAYS_STREAM_CACHE` (run with
    /// --ignored --nocapture).
    #[test]
    #[ignore]
    fn measure_air() {
        let bed = Bed::new(Reach::new(3., 0.08), 30., 1);
        let dir = std::env::var("RAYS_STREAM_CACHE").unwrap_or("target/stream".into());
        let flow = bed.flow_cached(0.3 * 3., Some((&dir, 1)));
        let w = &flow.water;
        // A map about the step near x = 17: depth class, falling, whiteness.
        let (i0, i1) = (((15.5 - flow.min.0) / w.cell) as usize, ((19. - flow.min.0) / w.cell) as usize);
        for j in 0..w.nz {
            let row: String = (i0..i1).map(|i| {
                let k = j * w.nx + i;
                let h = w.depth(i, j);
                if h < 1e-3 { return ' '; }
                let (u, v) = w.velocity(i, j);
                let fr = u.hypot(v) / (G * h).sqrt();
                if flow.sheet[k] > 0. { return 'F'; }
                let white = flow.whiteness(flow.min.0 + (i as f64 + 0.5) * w.cell, flow.min.1 + (j as f64 + 0.5) * w.cell);
                if fr > 1. { return if white > 0.3 { 'R' } else { 'r' }; }
                b"0123456789"[(white * 9.99) as usize] as char
            }).collect();
            println!("{:3} |{}|", j, row);
        }
        let j = w.nz / 2;
        for i in (0..w.nx).step_by(2) {
            let k = j * w.nx + i;
            let h = w.depth(i, j);
            let (u, v) = w.velocity(i, j);
            let fr = if h > 1e-3 { u.hypot(v) / (G * h).sqrt() } else { 0. };
            println!("x {:5.2} bed {:6.2} h {:.3} V {:.2} Fr {:.2} fallen {:.2} sheet {:.4} air {:.4} white {:.2} entrained {:.5}",
                flow.min.0 + (i as f64 + 0.5) * w.cell, w.bed(i, j), h, u.hypot(v), fr, flow.fallen[k], flow.sheet[k], flow.air[k],
                flow.whiteness(flow.min.0 + (i as f64 + 0.5) * w.cell, 0.), flow.entrained[k]);
        }
    }

    /// How fast the flow settles: its steps and the time each takes (run with --ignored).
    #[test]
    #[ignore]
    fn measure_flow() {
        let bed = Bed::new(Reach::new(3., 0.08), 30., 1);
        let r = &bed.reach;
        let cell = (r.d50 / 2.).clamp(0.05, 0.15);
        let half = 0.65 * r.width;
        let (nx, nz) = ((bed.length / cell).floor() as usize, (2. * half / cell).ceil() as usize);
        let corners: Vec<f64> = (0..(nz + 1) * (nx + 1)).map(|k| {
            let (i, j) = (k % (nx + 1), k / (nx + 1));
            bed.surface_height(i as f64 * cell, -half + j as f64 * cell)
        }).collect();
        let mut w = crate::procedural::shallow_water::ShallowWater::new(corners, nx, nz, cell, 0.03);
        w.inflow_slope = Some(r.slope);
        let rows: Vec<usize> = (0..nz).filter(|&j| (-half + (j as f64 + 0.5) * cell).abs() < 0.4 * r.width).collect();
        for &j in &rows { w.inflow[j] = 0.9 / (rows.len() as f64 * cell); }
        w.start_near_steady(0.9 / (rows.len() as f64 * cell), r.slope, |_, j| rows.contains(&j));
        let bad = w.state.iter().position(|s| s.iter().any(|v| !v.is_finite()));
        println!("start: first non-finite {:?}", bad);
        println!("{} by {} cells", nx, nz);
        let t = web_time::Instant::now();
        for second in [10., 30., 60., 90.] {
            w.run(second);
            println!("t {} ({:.0} s): discharge along {:?}, volume {:.2}", second, t.elapsed().as_secs_f64(),
                (0..nx).step_by(30).map(|i| (w.discharge(i) * 100.).round() / 100.).collect::<Vec<_>>(), w.volume());
        }
    }
}
