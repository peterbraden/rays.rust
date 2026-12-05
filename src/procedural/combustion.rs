//! A small combustion simulation for fire: fuel vapour from burning wood reacting with air in
//! a thin flame sheet, soot forming on the fuel's side and burning out where air reaches it,
//! carried by an incompressible flow that the heat lifts and expands.
//!
//! After D. Q. Nguyen, R. Fedkiw and H. W. Jensen, "Physically Based Modeling and Animation of
//! Fire" (SIGGRAPH 2002), whose flames are a thin reaction surface the gas expands across, and
//! the production solvers that followed (a fuel field burning into heat, vorticity confinement,
//! buoyancy; M. B. Nielsen, M. Bojsen-Hansen, K. Stamatelos and R. Bridson, "Physics-Based
//! Combustion Simulation", ACM Transactions on Graphics 41(5), 2022, for soot formed in hot fuel
//! and oxidised where air mixes in, which gives flames their ragged tips). Here:
//!
//! * **Fuel.** Wood above about 600 K gives off volatiles. Cells on the logs' surfaces inject
//!   hot fuel vapour, in patches that wander over the wood with time (`source`), as real logs
//!   flame from spots and cracks rather than evenly.
//! * **Burning.** Fuel and oxygen react, one unit of fuel with `stoichiometry` of oxygen, at
//!   `burn_rate` times the reactants where the gas is above `ignition`: a fast reaction, so it
//!   happens where fuel meets air, a sheet about the fuel (a diffusion flame, as Burke and
//!   Schumann's). The heat it releases raises the temperature.
//! * **Expansion.** Heated gas expands: the flow's divergence is (1/T) DT/Dt from the reaction
//!   and the radiative cooling, imposed by the projection, so gas pushes out from the flame
//!   sheet as in Nguyen et al.'s jump conditions.
//! * **Soot** forms where fuel is hot, and burns where oxygen is hot; what cools before it burns
//!   leaves as smoke.
//! * **Heat** lifts the gas (buoyancy, g (T - T_a) / T_a) and radiates away (soot's T⁴ loss, a
//!   share of the heat).
//! * **Flow.** Semi-Lagrangian advection by MacCormack's method (sharp, so the sheet stays
//!   thin), vorticity confinement for the eddies a coarse grid loses (R. Fedkiw, J. Stam and
//!   H. W. Jensen, "Visual Simulation of Smoke", SIGGRAPH 2001), and a projection periodic across
//!   the ground and open at the top, by Fourier modes and a tridiagonal solve up each column
//!   (as `harris_cumulus`); a sponge round the sides and top returns the air to ambient, so the
//!   periodic domain draws fresh air in.
//!
//! The simulation is deterministic, and its state at a time can be cached (`cached`), so the
//! frames of an animation each continue from the one before.

use crate::na::Vector3;
use crate::noise::PerlinNoise;
use crate::procedural::harris_cumulus::Field;
use rayon::prelude::*;
use rustfft::num_complex::Complex;

/// Standard gravity, m/s².
const G: f64 = 9.81;
/// The ambient temperature, K.
pub const AMBIENT: f64 = 290.;

/// Air's heat capacity per volume at `AMBIENT`, J/(m³ K): ρ c_p, 1.2 kg/m³ times 1005 J/(kg K).
const AIR_HEAT_CAPACITY: f64 = 1206.;

/// Soot (relative) and temperature (K) on a grid, x fastest then y then z, with the box it
/// fills in the fire's frame (its low and high corners) and its cells each way.
pub type Grids = (Vector3<f64>, Vector3<f64>, [usize; 3], Vec<f32>, Vec<f32>);

/// Smagorinsky's constant, C_s.
const SMAGORINSKY: f64 = 0.17;

/// A log of fuel: a cylinder from `a` to `b`, in the fire's frame (the bed's centre at the
/// origin, y up).
#[derive(Clone, Debug)]
pub struct Log {
    pub a: Vector3<f64>,
    pub b: Vector3<f64>,
    pub radius: f64,
}

impl Log {
    /// The distance from `p` to the log's axis, and the direction out from it.
    pub(crate) fn axis_offset(&self, p: &Vector3<f64>) -> (f64, Vector3<f64>) {
        let d = self.b - self.a;
        let t = ((p - self.a).dot(&d) / d.norm_squared()).clamp(0., 1.);
        let r = p - (self.a + d * t);
        let n = r.norm();
        (n, if n > 0. { r / n } else { Vector3::y() })
    }
}

#[derive(Clone, Debug)]
pub struct CombustionParams {
    /// Cells in x, y and z (x and z powers of two).
    pub size: (usize, usize, usize),
    /// A cell's size, m.
    pub cell: f64,
    pub logs: Vec<Log>,
    /// How fast the burning surfaces give off fuel: the volume fraction a surface cell gains
    /// each second.
    pub fuel_rate: f64,
    /// The temperature fuel leaves the wood at, K.
    pub source_temperature: f64,
    /// The share of the wood's surface flaming at any time (0 to 1), and the size of its
    /// patches, m.
    pub coverage: f64,
    pub patch: f64,
    /// Below this the gas doesn't burn, K.
    pub ignition: f64,
    /// The reaction's rate per second, per unit of fuel and oxygen.
    pub burn_rate: f64,
    /// Oxygen per unit of fuel.
    pub stoichiometry: f64,
    /// The temperature rise per unit of fuel burned, K.
    pub heat: f64,
    /// How fast hot gas radiates its heat away: per second at 1,800 K, as T³.
    pub cooling: f64,
    /// A share of buoyancy (the rest lost to drag the grid doesn't resolve): 0.7 makes the
    /// campfire's gas rise as McCaffrey measured fire plumes' centrelines to (about 2.6, 3.7
    /// and 3.8 m/s at 0.15, 0.3 and 0.5 m for its ~30 kW; `flame_height` prints the rise).
    pub buoyancy: f64,
    /// Vorticity confinement's strength.
    pub vorticity: f64,
    /// Drag on the flow per second: the momentum the grid's unresolved turbulence carries off
    /// into the still air about the plume. None for the campfire: drag everywhere also damps
    /// the eddies, and slowed its gas to half the measured rise near the logs.
    pub drag: f64,
    /// How fast air too fine for the grid mixes in, per second: oxygen restored and heat
    /// diluted (entrainment into the plume).
    pub entrainment: f64,
    /// Soot formed per second in hot fuel, and burned per second in hot oxygen.
    pub soot_formation: f64,
    pub soot_oxidation: f64,
    /// The wind, m/s, horizontal.
    pub wind: Vector3<f64>,
    pub seed: u64,
    /// The longest step, s.
    pub max_step: f64,
    /// The fastest the gas may move, m/s: a guard against the flow running away, which would
    /// shrink the steps without end.
    pub max_speed: f64,
    /// How often (s) each set of texture coordinates carried with the gas is renewed
    /// (`Combustion::texture`), the two sets half a period apart: about the time the gas takes
    /// to rise through the flames, before the rising stretches them beyond recognition.
    pub texture_period: f64,
}

impl CombustionParams {
    /// A campfire: two crossed logs over a bed of embers about half a metre across.
    pub fn campfire() -> CombustionParams {
        CombustionParams {
            size: (128, 128, 128),
            cell: 0.01,
            logs: campfire_logs(0.25),
            fuel_rate: 10.,
            source_temperature: 1000.,
            coverage: 0.3,
            patch: 0.2,
            ignition: 650.,
            burn_rate: 60.,
            stoichiometry: 4.,
            heat: 7000.,
            cooling: 2.5,
            buoyancy: 0.7,
            vorticity: 2.5,
            drag: 0.,
            entrainment: 6.,
            soot_formation: 33.,
            soot_oxidation: 30.,
            wind: Vector3::zeros(),
            seed: 1,
            max_step: 1. / 120.,
            max_speed: 12.,
            texture_period: 0.12,
        }
    }

    /// The domain's size, m.
    pub fn extent(&self) -> Vector3<f64> {
        Vector3::new(self.size.0 as f64, self.size.1 as f64, self.size.2 as f64) * self.cell
    }
}

/// How far cell `i` of `n` is into the sponge at the domain's sides (0 to 1).
fn side(i: usize, n: usize) -> f64 {
    let x = (i as f64 + 0.5) / n as f64;
    smoothstep(0.38, 0.5, (x - 0.5).abs())
}

/// Logs for a campfire of `radius`: a crossed pair and a third across them, with a bed of
/// embers (thin logs lying flat) between.
pub fn campfire_logs(radius: f64) -> Vec<Log> {
    let r = 0.24 * radius;
    let log = |a: [f64; 3], b: [f64; 3], k: f64| Log { a: Vector3::from(a) * radius, b: Vector3::from(b) * radius, radius: r * k };
    vec![
        log([-1.3, 0.24, -0.5], [1.3, 0.24, 0.6], 1.),
        log([-1.1, 0.24, 0.8], [1.2, 0.24, -0.7], 1.),
        log([-0.5, 0.62, -1.1], [0.4, 0.55, 1.1], 0.9),
        log([-0.6, 0.1, 0.1], [0.5, 0.1, -0.15], 0.45),
        log([0.1, 0.1, -0.6], [-0.2, 0.1, 0.5], 0.45),
    ]
}

pub struct Combustion {
    pub params: CombustionParams,
    pub time: f64,
    /// Velocities on the faces of the cells (x, y, z).
    pub u: Field,
    pub v: Field,
    pub w: Field,
    /// Fuel and oxygen (volume fractions), the temperature above ambient (K), and soot
    /// (relative), at the cells' centres.
    pub fuel: Field,
    pub oxygen: Field,
    pub heat: Field,
    pub soot: Field,
    /// Two sets of texture coordinates carried with the gas, as displacements D from where each
    /// cell is (x, y, z of the first set, then the second's): DD/Dt = -u, each renewed (D = 0)
    /// every `texture_period`, half a period after the other. Sub-grid detail is noise looked up
    /// at them (`detailed_grids`), so it rises and curls with the flames rather than sliding
    /// through them (Kim, Thürey, James and Gross, "Wavelet Turbulence for Fluid Simulation",
    /// SIGGRAPH 2008).
    pub texture: Vec<Field>,
    /// Seconds spent so far in each part of a step: advecting the velocity, the species, the
    /// texture coordinates; injecting and reacting; forces; projecting.
    pub timing: [f64; 6],
    /// The burning surfaces' cells: each cell's index and the direction out of the wood.
    sources: Vec<(usize, Vector3<f64>)>,
    noise: PerlinNoise,
}

impl Combustion {
    pub fn new(params: CombustionParams) -> Combustion {
        let (nx, ny, nz) = params.size;
        assert!(nx.is_power_of_two() && nz.is_power_of_two(), "combustion: the grid's x and z sizes must be powers of two");
        let h = params.cell;
        let half = Vector3::new(0.5, 0.5, 0.5);
        let centre = Field::new(nx, ny, nz, h, half);
        let mut oxygen = centre.clone();
        oxygen.data.iter_mut().for_each(|o| *o = 1.);
        let mut sim = Combustion {
            u: Field::new(nx, ny, nz, h, Vector3::new(0., 0.5, 0.5)),
            v: Field::new(nx, ny + 1, nz, h, Vector3::new(0.5, 0., 0.5)),
            w: Field::new(nx, ny, nz, h, Vector3::new(0.5, 0.5, 0.)),
            fuel: centre.clone(),
            oxygen,
            heat: centre.clone(),
            texture: (0..6).map(|_| centre.clone()).collect(),
            timing: [0.; 6],
            soot: centre,
            sources: vec![],
            noise: PerlinNoise::with_seed(params.seed),
            time: 0.,
            params,
        };
        // The burning surfaces: cells just outside each log, not underneath it.
        let corner = sim.corner();
        sim.sources = (0..sim.fuel.data.len()).filter_map(|n| {
            let p = sim.fuel.position(n) + corner;
            sim.params.logs.iter().find_map(|l| {
                let (d, out) = l.axis_offset(&p);
                (d >= l.radius - 0.5 * h && d < l.radius + h && out.y > -0.3).then_some((n, out))
            })
        }).collect();
        sim
    }

    /// The domain's corner in the fire's frame: the grid's origin.
    pub fn corner(&self) -> Vector3<f64> {
        let e = self.params.extent();
        Vector3::new(-0.5 * e.x, 0., -0.5 * e.z)
    }

    #[inline]
    fn velocity(&self, p: &Vector3<f64>) -> Vector3<f64> {
        Vector3::new(self.u.sample(p) + self.params.wind.x, self.v.sample(p), self.w.sample(p) + self.params.wind.z)
    }

    #[inline]
    fn trace(&self, p: &Vector3<f64>, dt: f64) -> Vector3<f64> {
        let mid = p - self.velocity(p) * (0.5 * dt);
        p - self.velocity(&mid) * dt
    }

    /// `f` carried along the flow for `dt` by MacCormack's method, clamped to the values the
    /// forward step interpolated between; `ground` keeps the first level at zero (the vertical
    /// velocity at the ground).
    fn advect(&self, f: &Field, dt: f64, ground: bool) -> Field {
        let fixed = |n: usize| ground && f.ijk(n).1 == 0;
        let mut forward = f.clone();
        let mut bounds = vec![(0., 0.); f.data.len()];
        forward.data.par_iter_mut().zip(bounds.par_iter_mut()).enumerate().for_each(|(n, (out, b))| {
            if fixed(n) {
                *out = 0.;
                return;
            }
            let (value, lo, hi) = f.sample_bounded(&self.trace(&f.position(n), dt));
            *out = value;
            *b = (lo, hi);
        });
        let mut result = forward.clone();
        result.data.par_iter_mut().enumerate().for_each(|(n, out)| {
            if fixed(n) {
                return;
            }
            let back = forward.sample(&self.trace(&f.position(n), -dt));
            let (lo, hi) = bounds[n];
            *out = (forward.data[n] + 0.5 * (f.data[n] - back)).clamp(lo, hi);
        });
        result
    }

    /// Where each cell's centre came from over `dt`, and where it goes.
    fn traces(&self, f0: &Field, dt: f64) -> Vec<(Vector3<f64>, Vector3<f64>)> {
        (0..f0.data.len()).into_par_iter().map(|n| {
            let p = f0.position(n);
            (self.trace(&p, dt), self.trace(&p, -dt))
        }).collect()
    }

    /// A field at the cells' centres carried along `traced` (`traces`) by MacCormack's method.
    fn advect_traced(&self, f: &Field, traced: &[(Vector3<f64>, Vector3<f64>)]) -> Field {
        let mut forward = f.clone();
        let mut bounds = vec![(0., 0.); f.data.len()];
        forward.data.par_iter_mut().zip(bounds.par_iter_mut()).zip(traced).for_each(|((out, b), (from, _))| {
            let (value, lo, hi) = f.sample_bounded(from);
            *out = value;
            *b = (lo, hi);
        });
        let mut result = forward.clone();
        result.data.par_iter_mut().enumerate().for_each(|(n, out)| {
            let back = forward.sample(&traced[n].1);
            let (lo, hi) = bounds[n];
            *out = (forward.data[n] + 0.5 * (f.data[n] - back)).clamp(lo, hi);
        });
        result
    }

    /// The texture coordinates carried with the gas for `dt` (DD/Dt = -u: looked up where each
    /// cell's gas came from, `traced`, less the velocity), each set zeroed when its period comes
    /// round. Semi-Lagrangian: they only place noise, so their own smoothing doesn't matter.
    fn advect_texture(&self, traced: &[(Vector3<f64>, Vector3<f64>)], dt: f64) -> Vec<Field> {
        let period = self.params.texture_period;
        let renewed = |set: usize| {
            let cycle = |t: f64| (t / period + 0.5 * set as f64).floor();
            cycle(self.time + dt) > cycle(self.time)
        };
        let mut out: Vec<Field> = self.texture.iter().map(|f| Field::new(f.sx, f.sy, f.sz, f.h, f.offset)).collect();
        let live: Vec<usize> = (0..2).filter(|&set| !renewed(set)).collect();
        let values: Vec<[f64; 6]> = (0..self.fuel.data.len()).into_par_iter().map(|m| {
            let mut d = [0.; 6];
            if live.is_empty() {
                return d;
            }
            let from = &traced[m].0;
            let u = self.velocity(&self.fuel.position(m)) * dt;
            for &set in &live {
                for a in 0..3 {
                    d[3 * set + a] = self.texture[3 * set + a].sample(from) - u[a];
                }
            }
            d
        }).collect();
        for (n, f) in out.iter_mut().enumerate() {
            f.data.par_iter_mut().zip(&values).for_each(|(x, v)| *x = v[n]);
        }
        out
    }

    /// The two texture sets' weights now: each rising from 0 when renewed to 1 half a period
    /// later and back; their squares' sum is renormalised where they are used.
    pub fn texture_weights(&self) -> (f64, f64) {
        let w = |phase: f64| {
            let x = self.time / self.params.texture_period + phase;
            1. - (2. * (x - x.floor()) - 1.).abs()
        };
        (w(0.), w(0.5))
    }

    /// A step short enough that nothing crosses more than a cell and a half.
    pub fn stable_step(&self) -> f64 {
        let fastest = |f: &Field| f.data.par_iter().map(|v| v.abs()).reduce(|| 0., f64::max);
        let speed = (fastest(&self.u) + self.params.wind.x.abs()).max(fastest(&self.v)).max(fastest(&self.w) + self.params.wind.z.abs());
        self.params.max_step.min(1.5 * self.params.cell / speed.min(self.params.max_speed).max(1e-9))
    }

    pub fn step(&mut self, dt: f64) {
        let mut clock = web_time::Instant::now();
        let mut lap = |k: usize, timing: &mut [f64; 6]| {
            let now = web_time::Instant::now();
            timing[k] += (now - clock).as_secs_f64();
            clock = now;
        };
        let mut timing = self.timing;
        let (u, v, w) = (self.advect(&self.u, dt, false), self.advect(&self.v, dt, true), self.advect(&self.w, dt, false));
        lap(0, &mut timing);
        let traced = self.traces(&self.fuel, dt);
        let [fuel, oxygen, heat, soot] = [&self.fuel, &self.oxygen, &self.heat, &self.soot].map(|f| self.advect_traced(f, &traced));
        lap(1, &mut timing);
        let texture = self.advect_texture(&traced, dt);
        lap(2, &mut timing);
        (self.u, self.v, self.w, self.fuel, self.oxygen, self.heat, self.soot) = (u, v, w, fuel, oxygen, heat, soot);
        self.texture = texture;
        self.inject(dt);
        let expansion = self.react(dt);
        lap(3, &mut timing);
        self.forces(dt);
        self.sponge(dt);
        let mut expansion = expansion;
        self.far_field(&mut expansion);
        lap(4, &mut timing);
        self.project(&expansion);
        let most = self.params.max_speed;
        for f in [&mut self.u, &mut self.v, &mut self.w] {
            f.data.par_iter_mut().for_each(|x| *x = x.clamp(-most, most));
        }
        lap(5, &mut timing);
        self.timing = timing;
        self.time += dt;
    }

    /// The surfaces give off fuel, hot, where they are flaming now.
    fn inject(&mut self, dt: f64) {
        let p = &self.params;
        let corner = self.corner();
        let gain = 1. - (-p.fuel_rate * dt).exp();
        let source_heat = p.source_temperature - AMBIENT;
        let t = self.time;
        let flaming: Vec<f64> = self.sources.par_iter().map(|(n, _)| {
            let x = (self.fuel.position(*n) + corner) / p.patch;
            // Patches wandering over the wood, and flaring.
            let f = 0.5 + 0.5 * self.noise.fbm(x.x, x.y + 0.3 * t, x.z + 0.5 * t, 2, 0.5, 2.0) * 1.6;
            smoothstep(1. - p.coverage - 0.1, 1. - p.coverage + 0.1, f)
        }).collect();
        let jet = 0.3;
        for ((n, out), f) in self.sources.iter().zip(flaming) {
            if f <= 0. {
                continue;
            }
            let n = *n;
            let add = (1. - self.fuel.data[n]) * gain * f;
            self.fuel.data[n] += add;
            self.oxygen.data[n] = self.oxygen.data[n].min(1. - self.fuel.data[n]);
            self.heat.data[n] = self.heat.data[n].max(source_heat * f);
            // Volatiles leave the wood at a few decimetres a second.
            let (i, j, k) = self.fuel.ijk(n);
            let (nx, nz) = (self.params.size.0, self.params.size.2);
            let push = out * (jet * f);
            let (a, b, c) = (self.v.idx(i, j + 1, k), self.u.idx((i + 1) % nx, j, k), self.w.idx(i, j, (k + 1) % nz));
            self.v.data[a] += push.y * gain;
            self.u.data[b] += push.x * gain;
            self.w.data[c] += push.z * gain;
        }
    }

    /// Burns fuel in oxygen, forms and burns soot, and radiates heat; returns the flow's
    /// divergence at each cell, (1/T) DT/Dt from these.
    fn react(&mut self, dt: f64) -> Vec<f64> {
        let p = self.params.clone();
        let burn = 1. - (-p.burn_rate * dt).exp();
        let (fuel, oxygen, heat, soot) = (&mut self.fuel.data, &mut self.oxygen.data, &mut self.heat.data, &mut self.soot.data);
        fuel.par_iter_mut().zip(oxygen.par_iter_mut()).zip(heat.par_iter_mut()).zip(soot.par_iter_mut())
            .map(|(((f, o), e), s)| {
                let t = AMBIENT + *e;
                let mut raised = 0.;
                if t > p.ignition && *f > 0. && *o > 0. {
                    let r = burn * f.min(*o / p.stoichiometry);
                    *f -= r;
                    *o -= r * p.stoichiometry;
                    raised = r * p.heat;
                    *e += raised;
                }
                let t = AMBIENT + *e;
                // Soot forms in hot fuel and burns in hot oxygen.
                *s += p.soot_formation * *f * smoothstep(1100., 1600., t) * dt;
                *s *= (-p.soot_oxidation * *o * smoothstep(1200., 1700., t) * dt).exp();
                // Air finer than the grid mixes in.
                // A share of ambient air: fuel and soot diluted, oxygen restored.
                let mixed = 1. - (-p.entrainment * dt).exp();
                *f *= 1. - mixed;
                *s *= 1. - mixed;
                *o += (1. - *o) * mixed;
                // Radiated away, as T³ times the excess (a linearised T⁴ loss): the gas
                // contracts as it cools.
                let lost = *e * (1. - (-p.cooling * (t / 1800.).powi(3) * dt).exp());
                *e -= lost;
                // Diluted by the air mixing in (which mixing at constant pressure leaves the
                // volume as it was).
                *e *= 1. - mixed;
                (raised - lost) / dt / t
            }).collect()
    }

    /// Buoyancy and vorticity confinement.
    fn forces(&mut self, dt: f64) {
        let (nx, ny, nz) = self.params.size;
        let slab = nx * nz;
        let h = self.params.cell;
        let lift = G * self.params.buoyancy / AMBIENT;
        let calm = (-self.params.drag * dt).exp();
        for f in [&mut self.u, &mut self.v, &mut self.w] {
            f.data.par_iter_mut().for_each(|x| *x *= calm);
        }
        let eps = self.params.vorticity;
        let c = Field::new(nx, ny, nz, h, Vector3::zeros());
        let centre = |i: i64, j: usize, k: i64| {
            let (i0, k0) = (i.rem_euclid(nx as i64) as usize, k.rem_euclid(nz as i64) as usize);
            let (i1, k1) = ((i0 + 1) % nx, (k0 + 1) % nz);
            Vector3::new(
                0.5 * (self.u.at(i0, j, k0) + self.u.at(i1, j, k0)),
                0.5 * (self.v.at(i0, j, k0) + self.v.at(i0, j + 1, k0)),
                0.5 * (self.w.at(i0, j, k0) + self.w.at(i0, j, k1)),
            )
        };
        let up = |j: usize| (j + 1).min(ny - 1);
        let down = |j: usize| j.saturating_sub(1);
        let omega: Vec<Vector3<f64>> = (0..nx * ny * nz).into_par_iter().map(|n| {
            let (i, j, k) = c.ijk(n);
            let (i, k) = (i as i64, k as i64);
            let dy = (up(j) - down(j)) as f64 * h;
            let ddx = (centre(i + 1, j, k) - centre(i - 1, j, k)) / (2. * h);
            let ddy = (centre(i, up(j), k) - centre(i, down(j), k)) / dy;
            let ddz = (centre(i, j, k + 1) - centre(i, j, k - 1)) / (2. * h);
            Vector3::new(ddy.z - ddz.y, ddz.x - ddx.z, ddx.y - ddy.x)
        }).collect();
        let mag = |i: i64, j: usize, k: i64| omega[c.idx(i.rem_euclid(nx as i64) as usize, j, k.rem_euclid(nz as i64) as usize)].norm();
        let confinement: Vec<Vector3<f64>> = (0..nx * ny * nz).into_par_iter().map(|n| {
            let (i, j, k) = c.ijk(n);
            let (i, k) = (i as i64, k as i64);
            let dy = (up(j) - down(j)) as f64 * h;
            let grad = Vector3::new(
                (mag(i + 1, j, k) - mag(i - 1, j, k)) / (2. * h),
                (mag(i, up(j), k) - mag(i, down(j), k)) / dy,
                (mag(i, j, k + 1) - mag(i, j, k - 1)) / (2. * h),
            );
            let norm = grad.norm();
            if norm < 1e-12 {
                return Vector3::zeros();
            }
            (grad / norm).cross(&omega[n]) * (eps * h)
        }).collect();
        let at = |i: usize, j: usize, k: usize| i + nx * (k + nz * j);
        self.u.data.par_iter_mut().enumerate().for_each(|(n, u)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            *u += dt * 0.5 * (confinement[at((i + nx - 1) % nx, j, k)].x + confinement[at(i, j, k)].x);
        });
        self.w.data.par_iter_mut().enumerate().for_each(|(n, w)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            *w += dt * 0.5 * (confinement[at(i, j, (k + nz - 1) % nz)].z + confinement[at(i, j, k)].z);
        });
        let heat = &self.heat.data;
        self.v.data.par_iter_mut().enumerate().for_each(|(n, v)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            if j == 0 {
                return;
            }
            let b = at(i, j.min(ny - 1), k);
            let a = at(i, j - 1, k);
            *v += dt * (lift * 0.5 * (heat[a] + heat[b]) + 0.5 * (confinement[a].y + confinement[b].y));
        });
    }

    /// Round the sides and over the top, the air returns to ambient: so the periodic domain
    /// draws fresh air in at the sides, and what leaves at the top is gone.
    fn sponge(&mut self, dt: f64) {
        let (nx, ny, nz) = self.params.size;
        let slab = nx * nz;
        let edge = side;
        let top = (ny as f64 * 0.8) as usize;
        let rate = 30.;
        let keep: Vec<f64> = (0..nx * ny * nz).into_par_iter().map(|n| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            let up = if j >= top { (j - top + 1) as f64 / (ny - top) as f64 } else { 0. };
            let s = edge(i, nx).max(edge(k, nz)).max(up);
            (-rate * s * dt).exp()
        }).collect();
        for (f, ambient) in [(&mut self.fuel, 0.), (&mut self.oxygen, 1.), (&mut self.heat, 0.), (&mut self.soot, 0.)] {
            f.data.par_iter_mut().zip(&keep).for_each(|(x, k)| *x = ambient + (*x - ambient) * k);
        }
        // Sideways flow calmed at the sides (the top must let the plume out).
        for f in [&mut self.u, &mut self.w] {
            f.data.par_iter_mut().enumerate().for_each(|(n, x)| {
                let (i, k) = (n % nx, (n / nx) % nz);
                *x *= (-rate * edge(i, nx).max(edge(k, nz)) * dt).exp();
            });
        }
    }

    /// Air drawn in from beyond the domain. The domain is periodic across the ground and closed
    /// below, so without this all the gas the plume lifts must come down again inside it, and
    /// does, down the plume's axis (a downdraft of 2 m/s that spread the flames over the
    /// ground). A real fire draws its air from far off, sideways: here each layer's sides (the
    /// sponge) give off as much air as the plume's upward flux (through its hot cells) gains
    /// across the layer, less what the layer's expansion already gives, so the plume's flux is
    /// supplied from the sides and leaves at the top.
    fn far_field(&self, target: &mut [f64]) {
        let (nx, ny, nz) = self.params.size;
        let slab = nx * nz;
        let h = self.params.cell;
        let top = (ny as f64 * 0.8) as usize;
        let heat = &self.heat.data;
        let up: Vec<f64> = (0..top).into_par_iter().map(|j| (0..slab).map(|m| {
            let n = j * slab + m;
            let hot = if j > 0 { 0.5 * (heat[n] + heat[n - slab]) } else { heat[n] };
            if hot > 50. { self.v.data[n].max(0.) } else { 0. }
        }).sum::<f64>() * h * h).collect();
        let weight: Vec<f64> = (0..slab).map(|m| side(m % nx, nx).max(side(m / nx, nz))).collect();
        let total: f64 = weight.iter().sum();
        let mut flux = 0.;
        for j in 0..top - 1 {
            let layer = &mut target[j * slab..(j + 1) * slab];
            let natural = flux + layer.iter().sum::<f64>() * h * h * h;
            let wanted = natural.max(up[j + 1]);
            let source = (wanted - natural) / (total * h * h * h);
            for (t, w) in layer.iter_mut().zip(&weight) {
                *t += source * w;
            }
            flux = wanted;
        }
    }

    /// Makes the flow's divergence `target`: subtracts the gradient of φ, where
    /// ∇²φ = ∇·u - target. Periodic in x and z (by Fourier modes), no flow through the ground,
    /// and φ zero above the top, which lets the gas out.
    fn project(&mut self, target: &[f64]) {
        let (nx, ny, nz) = self.params.size;
        let slab = nx * nz;
        let h = self.params.cell;
        let mut spectrum: Vec<Complex<f64>> = (0..nx * ny * nz).into_par_iter().map(|n| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            let du = self.u.at((i + 1) % nx, j, k) - self.u.at(i, j, k);
            let dv = self.v.at(i, j + 1, k) - self.v.at(i, j, k);
            let dw = self.w.at(i, j, (k + 1) % nz) - self.w.at(i, j, k);
            Complex::new((du + dv + dw) / h - target[n], 0.)
        }).collect();
        spectrum.par_chunks_mut(slab).for_each(|s| crate::glare::fft2d(s, nx, nz, false));
        let columns: Vec<Vec<Complex<f64>>> = (0..slab).into_par_iter().map(|m| {
            let (a, b) = (m % nx, m / nx);
            let lambda = (2. * (std::f64::consts::TAU * a as f64 / nx as f64).cos() - 2.
                + 2. * (std::f64::consts::TAU * b as f64 / nz as f64).cos() - 2.) / (h * h);
            let rhs: Vec<Complex<f64>> = (0..ny).map(|j| spectrum[j * slab + m]).collect();
            solve_open_column(&rhs, lambda, h)
        }).collect();
        let norm = 1. / slab as f64;
        spectrum.par_chunks_mut(slab).enumerate().for_each(|(j, s)| {
            for (m, c) in s.iter_mut().enumerate() {
                *c = columns[m][j];
            }
            crate::glare::fft2d(s, nx, nz, true);
            for c in s.iter_mut() {
                *c *= norm;
            }
        });
        let phi = |i: usize, j: usize, k: usize| spectrum[i + nx * (k + nz * j)].re;
        self.u.data.par_iter_mut().enumerate().for_each(|(n, u)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            *u -= (phi(i, j, k) - phi((i + nx - 1) % nx, j, k)) / h;
        });
        self.w.data.par_iter_mut().enumerate().for_each(|(n, w)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            *w -= (phi(i, j, k) - phi(i, j, (k + nz - 1) % nz)) / h;
        });
        self.v.data.par_iter_mut().enumerate().for_each(|(n, v)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            if j == 0 {
                return;
            }
            // Above the top, φ is minus the top cell's (zero on the top face).
            let above = if j < ny { phi(i, j, k) } else { -phi(i, ny - 1, k) };
            *v -= (above - phi(i, j - 1, k)) / h;
        });
    }

    /// The divergence at each cell's centre (for tests).
    pub fn divergence(&self) -> Vec<f64> {
        let (nx, ny, nz) = self.params.size;
        let h = self.params.cell;
        (0..nx * ny * nz).map(|n| {
            let (i, j, k) = (n % nx, n / (nx * nz), (n / nx) % nz);
            (self.u.at((i + 1) % nx, j, k) - self.u.at(i, j, k) + self.v.at(i, j + 1, k) - self.v.at(i, j, k)
                + self.w.at(i, j, (k + 1) % nz) - self.w.at(i, j, k)) / h
        }).collect()
    }

    /// Runs to `time`.
    pub fn advance_to(&mut self, time: f64) {
        while self.time < time - 1e-9 {
            let dt = self.stable_step().min(time - self.time);
            self.step(dt);
        }
    }

    /// The soot (relative) and temperature (K) at the cells' centres, for rendering, with the
    /// box they fill in the fire's frame.
    pub fn grids(&self) -> Grids {
        let (nx, ny, nz) = self.params.size;
        let slab = nx * nz;
        // The fields are stored level by level (x, then z); the grids are x, then y, then z.
        let mut soot = vec![0f32; nx * ny * nz];
        let mut kelvin = vec![0f32; nx * ny * nz];
        for j in 0..ny {
            for k in 0..nz {
                for i in 0..nx {
                    let n = i + nx * k + slab * j;
                    let g = i + nx * (j + ny * k);
                    soot[g] = self.soot.data[n].max(0.) as f32;
                    kelvin[g] = (AMBIENT + self.heat.data[n].max(0.)) as f32;
                }
            }
        }
        let lo = self.corner();
        (lo, lo + self.params.extent(), [nx, ny, nz], soot, kelvin)
    }

    /// The heat each cell's burning releases, W/m³, on the grid of `grids` (x fastest, then
    /// y, then z): fuel and oxygen reacting where the gas is above ignition, at the rate of a
    /// full step (`react`), times the gas's heat capacity per volume there (air's, ρ c_p, its
    /// density falling as 1/T at constant pressure).
    pub fn heat_release(&self) -> Vec<f32> {
        let p = &self.params;
        let (nx, ny, nz) = p.size;
        let slab = nx * nz;
        let rate = (1. - (-p.burn_rate * p.max_step).exp()) / p.max_step;
        let mut out = vec![0f32; nx * ny * nz];
        for j in 0..ny {
            for k in 0..nz {
                for i in 0..nx {
                    let n = i + nx * k + slab * j;
                    let (f, o) = (self.fuel.data[n], self.oxygen.data[n]);
                    let t = AMBIENT + self.heat.data[n].max(0.);
                    if t <= p.ignition || f <= 0. || o <= 0. {
                        continue;
                    }
                    let warming = rate * f.min(o / p.stoichiometry) * p.heat;
                    out[i + nx * (j + ny * k)] = (AIR_HEAT_CAPACITY * AMBIENT / t * warming) as f32;
                }
            }
        }
        out
    }

    /// As `grids`, `factor` times finer each way, with the turbulence too fine for the
    /// simulation's cells synthesised (after Kim, Thürey, James and Gross, "Wavelet Turbulence
    /// for Fluid Simulation", SIGGRAPH 2008). Each fine cell reads the simulation's soot and
    /// temperature from a point displaced by noise in `octaves` from the cell's size down, each
    /// half the last: by Kolmogorov's scaling an eddy of size ℓ moves its gas about ℓ in its own
    /// turnover time, so each octave displaces by its size, times `strength`, times how strongly
    /// the gas is churning there below the grid's scale (Smagorinsky's eddy viscosity from the
    /// resolved strain: the flame's sheared edges and breaking tips, not its still core). The
    /// noise is read at the texture coordinates carried with the gas (`texture`), the two sets
    /// blended as each is renewed in turn, so the detail rises and curls with the flames.
    pub fn detailed_grids(&self, factor: usize, strength: f64, octaves: usize) -> Grids {
        if factor <= 1 || strength <= 0. || octaves == 0 {
            return self.grids();
        }
        let (nx, ny, nz) = self.params.size;
        let h = self.params.cell;
        // How hard the gas churns below the grid's scale, 0 to 1, per cell: the sub-grid
        // velocity ν / (C_k Δ) from Smagorinsky's ν = (C_s Δ)² |S|, against 0.3 m/s.
        let mut eddies = self.fuel.clone();
        eddies.data.par_iter_mut().enumerate().for_each(|(m, out)| {
            let p = self.fuel.position(m);
            let g: [Vector3<f64>; 3] = [0, 1, 2].map(|a| {
                let e = Vector3::ith(a, h);
                (self.velocity(&(p + e)) - self.velocity(&(p - e))) / (2. * h)
            });
            // The strain rate, the velocity gradient's symmetric part.
            let grad = crate::na::Matrix3::from_columns(&g);
            let s2 = ((grad + grad.transpose()) * 0.5).norm_squared();
            let nu = (SMAGORINSKY * h).powi(2) * (2. * s2).sqrt();
            let speed = nu / (0.1 * h);
            *out = speed / (speed + 0.3);
        });
        // Cells within reach of soot or flame: the rest are read without detail.
        let reach = (strength * 2. * 3f64.sqrt()).ceil() as i64 + 1;
        let slab = nx * nz;
        let lit = |n: usize| self.soot.data[n] > 1e-4 || self.heat.data[n] > 300.;
        let mut active = vec![false; nx * ny * nz];
        for n in (0..nx * ny * nz).filter(|&n| lit(n)) {
            let (i, j, k) = ((n % slab) % nx, n / slab, (n % slab) / nx);
            for dj in -reach..=reach {
                let jj = j as i64 + dj;
                if jj < 0 || jj >= ny as i64 {
                    continue;
                }
                for dk in -reach..=reach {
                    for di in -reach..=reach {
                        let ii = (i as i64 + di).rem_euclid(nx as i64) as usize;
                        let kk = (k as i64 + dk).rem_euclid(nz as i64) as usize;
                        active[ii + nx * kk + slab * jj as usize] = true;
                    }
                }
            }
        }
        let (wa, wb) = self.texture_weights();
        let norm = 1. / (wa * wa + wb * wb).sqrt().max(1e-6);
        let [fx, fy, fz] = [nx * factor, ny * factor, nz * factor];
        let fine = h / factor as f64;
        let cells: Vec<(f32, f32)> = (0..fx * fy * fz).into_par_iter().map(|g| {
            let (i, j, k) = (g % fx, (g / fx) % fy, g / (fx * fy));
            let p = Vector3::new(i as f64 + 0.5, j as f64 + 0.5, k as f64 + 0.5) * fine;
            let coarse = (i / factor) + nx * (k / factor) + slab * (j / factor);
            let q = if active[coarse] {
                let churn = eddies.sample(&p);
                let mut offset = Vector3::zeros();
                if churn > 1e-3 {
                    for (set, w) in [(0, wa), (1, wb)] {
                        if w <= 0. {
                            continue;
                        }
                        let t = p + Vector3::new(self.texture[3 * set].sample(&p), self.texture[3 * set + 1].sample(&p), self.texture[3 * set + 2].sample(&p));
                        let mut size = h;
                        for octave in 0..octaves {
                            let x = t / size + Vector3::repeat(17.31 * (octave + 7 * set) as f64);
                            let n = |o: f64| self.noise.noise(x.x + o, x.y - o, x.z + 0.5 * o);
                            offset += Vector3::new(n(0.), n(31.7), n(73.1)) * (size * w);
                            size *= 0.5;
                        }
                    }
                }
                p + offset * (strength * churn * norm)
            } else {
                p
            };
            (self.soot.sample(&q).max(0.) as f32, (AMBIENT + self.heat.sample(&q).max(0.)) as f32)
        }).collect();
        let (soot, kelvin) = cells.into_iter().unzip();
        let lo = self.corner();
        (lo, lo + self.params.extent(), [fx, fy, fz], soot, kelvin)
    }

    fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        let mut bytes = self.time.to_le_bytes().to_vec();
        for f in [&self.u, &self.v, &self.w, &self.fuel, &self.oxygen, &self.heat, &self.soot].into_iter().chain(self.texture.iter()) {
            for x in &f.data {
                bytes.extend_from_slice(&(*x as f32).to_le_bytes());
            }
        }
        let tmp = path.with_extension("partial");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(tmp, path)
    }

    fn load(params: CombustionParams, path: &std::path::Path) -> std::io::Result<Combustion> {
        let mut sim = Combustion::new(params);
        let bytes = std::fs::read(path)?;
        let cells: usize = [&sim.u, &sim.v, &sim.w, &sim.fuel, &sim.oxygen, &sim.heat, &sim.soot].into_iter().chain(sim.texture.iter()).map(|f| f.data.len()).sum();
        if bytes.len() != 8 + 4 * cells {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "wrong size"));
        }
        sim.time = f64::from_le_bytes(bytes[..8].try_into().unwrap());
        let mut words = bytes[8..].chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap()) as f64);
        for f in [&mut sim.u, &mut sim.v, &mut sim.w, &mut sim.fuel, &mut sim.oxygen, &mut sim.heat, &mut sim.soot].into_iter().chain(sim.texture.iter_mut()) {
            for x in f.data.iter_mut() {
                *x = words.next().unwrap();
            }
        }
        Ok(sim)
    }

    /// The simulation at `time`, continuing from the latest state saved in `cache` (if given)
    /// for the same parameters at or before it, and saving the result there: so an animation's
    /// frames, rendered in order, each simulate only from the one before. Keeps the two latest.
    pub fn cached(params: CombustionParams, time: f64, cache: Option<&std::path::Path>) -> Combustion {
        let Some(dir) = cache else {
            let mut sim = Combustion::new(params);
            sim.advance_to(time);
            return sim;
        };
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        format!("{:?}", params).hash(&mut hasher);
        let prefix = format!("fire-{:016x}-", hasher.finish());
        let _ = std::fs::create_dir_all(dir);
        let mut saved: Vec<(u64, std::path::PathBuf)> = std::fs::read_dir(dir).into_iter().flatten().flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let ms = name.strip_prefix(&prefix)?.strip_suffix(".state")?.parse::<u64>().ok()?;
                Some((ms, e.path()))
            }).collect();
        saved.sort();
        let wanted = (time * 1e4).round() as u64;
        let mut sim = saved.iter().rev().filter(|(t, _)| *t <= wanted)
            .find_map(|(_, path)| Combustion::load(params.clone(), path).ok())
            .unwrap_or_else(|| Combustion::new(params.clone()));
        if sim.time < time - 1e-9 {
            sim.advance_to(time);
            let path = dir.join(format!("{}{:012}.state", prefix, wanted));
            if let Err(e) = sim.save(&path) {
                eprintln!("  fire: couldn't cache the simulation in {}: {}", path.display(), e);
            }
            let newest = saved.iter().map(|(t, _)| *t).filter(|t| *t != wanted).max();
            for (t, p) in saved.iter() {
                if *t != wanted && Some(*t) != newest {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        sim
    }
}

fn smoothstep(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Solves (φ[j-1] - 2φ[j] + φ[j+1]) / h² + λ φ[j] = d[j] up a column, with no flux through
/// the ground (φ[-1] = φ[0]) and φ zero on the top face (φ[n] = -φ[n-1]), by Thomas' algorithm.
fn solve_open_column(d: &[Complex<f64>], lambda: f64, h: f64) -> Vec<Complex<f64>> {
    let n = d.len();
    let off = 1. / (h * h);
    let diag = |j: usize| {
        let ends = if j == 0 { -1. } else if j == n - 1 { -3. } else { -2. };
        ends * off + lambda
    };
    let mut c = vec![0.; n];
    let mut r = vec![Complex::new(0., 0.); n];
    c[0] = off / diag(0);
    r[0] = d[0] / diag(0);
    for j in 1..n {
        let m = diag(j) - off * c[j - 1];
        c[j] = if j < n - 1 { off / m } else { 0. };
        r[j] = (d[j] - r[j - 1] * off) / m;
    }
    let mut x = vec![Complex::new(0., 0.); n];
    x[n - 1] = r[n - 1];
    for j in (0..n - 1).rev() {
        x[j] = r[j] - x[j + 1] * c[j];
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small() -> CombustionParams {
        CombustionParams { size: (32, 40, 32), cell: 0.04, ..CombustionParams::campfire() }
    }

    #[test]
    fn test_projection_gives_the_divergence_asked() {
        let mut sim = Combustion::new(small());
        let noise = PerlinNoise::with_seed(3);
        for (n, v) in sim.v.data.iter_mut().enumerate() {
            *v = noise.noise(n as f64 * 0.37, 0.1, 0.2);
        }
        for (n, u) in sim.u.data.iter_mut().enumerate() {
            *u = noise.noise(0.3, n as f64 * 0.21, 0.7);
        }
        let target: Vec<f64> = (0..sim.fuel.data.len()).map(|n| noise.noise(1.1, 2.2, n as f64 * 0.13)).collect();
        sim.project(&target);
        let worst = sim.divergence().iter().zip(&target).map(|(d, t)| (d - t).abs()).fold(0., f64::max);
        assert!(worst < 1e-8, "{}", worst);
    }

    #[test]
    fn test_a_fire_burns_in_a_sheet_and_rises() {
        let mut sim = Combustion::new(small());
        sim.advance_to(1.0);
        let hottest = sim.heat.data.iter().cloned().fold(0., f64::max) + AMBIENT;
        assert!(hottest > 1300. && hottest < 2600., "{}", hottest);
        // Soot formed, and is carried up above the logs.
        let (nx, ny, nz) = sim.params.size;
        let level = |j: usize| (0..nx * nz).map(|m| sim.soot.data[j * nx * nz + m]).sum::<f64>();
        assert!(level(ny / 3) > 0., "no soot a third of the way up");
        // Flames burn where fuel meets air: fuel and oxygen are hardly ever both plentiful.
        let both = sim.fuel.data.iter().zip(&sim.oxygen.data).filter(|(f, o)| **f > 0.2 && **o > 0.5).count();
        let fuel = sim.fuel.data.iter().filter(|f| **f > 0.2).count();
        assert!(both * 10 < fuel.max(1), "{} of {}", both, fuel);
    }

    #[test]
    fn test_the_simulation_is_deterministic() {
        let mut a = Combustion::new(small());
        let mut b = Combustion::new(small());
        a.advance_to(0.2);
        b.advance_to(0.2);
        assert_eq!(a.soot.data, b.soot.data);
    }

    /// The texture coordinates ride the gas: in still air with a wind, a set's displacement is
    /// the wind's travel since it was renewed (less, for the steps' clamping, never more).
    #[test]
    fn test_texture_coordinates_ride_with_the_gas() {
        let p = CombustionParams { logs: vec![], wind: Vector3::new(1.5, 0., 0.), texture_period: 1., ..small() };
        let mut sim = Combustion::new(p);
        sim.advance_to(0.3);
        // The first set was renewed at 0, the second at -0.5 (so at 0.5 next).
        let m = sim.texture[0].data.len() / 2;
        assert!((sim.texture[0].data[m] + 1.5 * 0.3).abs() < 1e-6, "{}", sim.texture[0].data[m]);
        assert!(sim.texture[1].data[m].abs() < 1e-9 && sim.texture[2].data[m].abs() < 1e-9);
        sim.advance_to(0.6);
        assert!((sim.texture[3].data[m] + 1.5 * 0.1).abs() < 0.02, "{}", sim.texture[3].data[m]);
        let (wa, wb) = sim.texture_weights();
        assert!((wa - 0.8).abs() < 1e-9 && (wb - 0.2).abs() < 1e-9, "{} {}", wa, wb);
    }

    /// Detail finer than the grid keeps the flames' soot and heat about where they were, and
    /// adds structure plain interpolation hasn't.
    #[test]
    fn test_detail_keeps_the_flames_and_adds_to_them() {
        let mut sim = Combustion::new(small());
        sim.advance_to(0.6);
        let (_, _, n, soot, kelvin) = sim.grids();
        let (_, _, m, fine, hot) = sim.detailed_grids(2, 1., 2);
        assert_eq!(m, [2 * n[0], 2 * n[1], 2 * n[2]]);
        let mean = |v: &[f32]| v.iter().map(|x| *x as f64).sum::<f64>() / v.len() as f64;
        assert!((mean(&fine) / mean(&soot) - 1.).abs() < 0.1, "{} {}", mean(&fine), mean(&soot));
        assert!((mean(&hot) / mean(&kelvin) - 1.).abs() < 0.02);
        let (_, _, _, plain, _) = sim.detailed_grids(2, 1e-9, 2);
        let moved = fine.iter().zip(&plain).map(|(a, b)| (a - b).abs() as f64).sum::<f64>() / plain.iter().map(|x| *x as f64).sum::<f64>();
        assert!(moved > 0.05, "{}", moved);
    }

    /// The simulated campfire from the front at several times, its soot's glow summed along
    /// the view: `RAYS_FIRE_LOOK=out.png cargo test --release look_at_the_simulation -- --ignored`
    /// (`RAYS_FIRE_PARAMS` a JSON object of overrides, as `"burn_rate": 80`).
    #[test]
    #[ignore]
    fn look_at_the_simulation() {
        let out = std::env::var("RAYS_FIRE_LOOK").unwrap();
        let p = overridden();
        let start = web_time::Instant::now();
        let mut sim = Combustion::new(p);
        let mut panels = vec![];
        for t in [1.0, 1.5, 2.0, 2.1, 2.2, 2.3] {
            sim.advance_to(t);
            let (_, _, n, soot, kelvin) = sim.grids();
            let hottest = kelvin.iter().cloned().fold(0., f32::max);
            let most = soot.iter().cloned().fold(0., f32::max);
            println!("t {:.1}: {:.0} s, hottest {:.0} K, most soot {:.2}", t, start.elapsed().as_secs_f64(), hottest, most);
            panels.push((n, soot, kelvin));
        }
        crate::procedural::fire::look::draw(&panels, &out);
    }

    /// How tall the flames are: the height below which 90% of their light lies (soot times a
    /// blackbody's luminance at its temperature), every 0.1 s from 2 to 3 s, and its mean:
    /// `RAYS_FIRE_PARAMS='{"cell": 0.02, "n": 64}' cargo test --release flame_height -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn flame_height() {
        let p = overridden();
        let h = p.cell;
        // With `RAYS_FIRE_CACHE`, the states are kept there as a fire's are (`cached`).
        let cache = std::env::var("RAYS_FIRE_CACHE").ok().map(std::path::PathBuf::from);
        let mut sim = Combustion::new(p.clone());
        let (nx, ny, nz) = sim.params.size;
        let mut heights = vec![];
        let mut lights = vec![];
        // The rise in the hot gas at 0.15, 0.3 and 0.5 m: its mean and 90th percentile (near
        // the axis), against McCaffrey's centreline 2.6, 3.7 and 3.8 m/s for a fire of ~30 kW.
        let mut rises = [(0., 0.); 3];
        for k in 0..=10 {
            match &cache {
                Some(dir) => sim = Combustion::cached(p.clone(), 2. + 0.1 * k as f64, Some(dir)),
                None => sim.advance_to(2. + 0.1 * k as f64),
            }
            let level: Vec<f64> = (0..ny).map(|j| (0..nx * nz).map(|m| {
                let n = j * nx * nz + m;
                sim.soot.data[n].max(0.) * crate::terrain::eruption::luminance(AMBIENT + sim.heat.data[n].max(0.))
            }).sum()).collect();
            let total: f64 = level.iter().sum();
            let mut sum = 0.;
            let j = level.iter().position(|l| { sum += l; sum >= 0.9 * total }).unwrap_or(ny);
            heights.push((j as f64 + 0.5) * h);
            lights.push(total * h * h * h);
            for (r, z) in rises.iter_mut().zip([0.15, 0.3, 0.5]) {
                let j = (z / h) as usize;
                let mut v: Vec<f64> = (0..nx * nz).filter(|m| sim.heat.data[j * nx * nz + m] > 300.).map(|m| sim.v.data[j * nx * nz + m]).collect();
                if v.is_empty() {
                    continue;
                }
                v.sort_by(|a, b| a.partial_cmp(b).unwrap());
                r.0 += v.iter().sum::<f64>() / v.len() as f64 / 11.;
                r.1 += v[v.len() * 9 / 10] / 11.;
            }
            println!("t {:.2}: 90% of the light below {:.3} m, light {:.3e}", sim.time, (j as f64 + 0.5) * h, total * h * h * h);
        }
        println!("mean {:.3} m, light {:.3e}", heights.iter().sum::<f64>() / heights.len() as f64, lights.iter().sum::<f64>() / lights.len() as f64);
        for (r, z) in rises.iter().zip([0.15, 0.3, 0.5]) {
            println!("rise at {:.2} m: mean {:.2} m/s, 90th percentile {:.2}", z, r.0, r.1);
        }
    }

    /// The flow's structure in a saved state (`RAYS_FIRE_STATE`): by height, the mean inflow
    /// towards the axis and rise in rings about it, and where the fuel and soot are.
    #[test]
    #[ignore]
    fn flow_structure() {
        let path = std::env::var("RAYS_FIRE_STATE").unwrap();
        let p = overridden();
        let sim = Combustion::load(p, std::path::Path::new(&path)).unwrap();
        let (nx, ny, nz) = sim.params.size;
        let h = sim.params.cell;
        let rings = [0.1, 0.2, 0.3, 0.4, 0.5, 0.64];
        for z in [0.02, 0.05, 0.1, 0.2, 0.3, 0.5, 0.8, 1.1] {
            let j = ((z / h) as usize).min(ny - 2);
            let mut sums = vec![(0., 0., 0., 0., 0.); rings.len()];
            for i in 0..nx {
                for k in 0..nz {
                    let x = (i as f64 + 0.5) * h - 0.5 * nx as f64 * h;
                    let y = (k as f64 + 0.5) * h - 0.5 * nz as f64 * h;
                    let r = (x * x + y * y).sqrt();
                    let Some(b) = rings.iter().position(|&e| r < e) else { continue };
                    let u = 0.5 * (sim.u.at(i, j, k) + sim.u.at((i + 1) % nx, j, k));
                    let w = 0.5 * (sim.w.at(i, j, k) + sim.w.at(i, j, (k + 1) % nz));
                    let v = 0.5 * (sim.v.at(i, j, k) + sim.v.at(i, j + 1, k));
                    let s = &mut sums[b];
                    s.0 += 1.;
                    s.1 += -(u * x + w * y) / r.max(1e-6);
                    s.2 += v;
                    s.3 += sim.fuel.at(i, j, k);
                    s.4 += sim.soot.at(i, j, k);
                }
            }
            let line: Vec<String> = sums.iter().zip(rings).map(|(s, e)| format!("<{:.2}: in {:+.2} up {:+.2} fuel {:.3} soot {:.3}", e, s.1 / s.0, s.2 / s.0, s.3 / s.0, s.4 / s.0)).collect();
            println!("z {:.2}: {}", z, line.join(" | "));
        }
        let fastest = sim.v.data.iter().cloned().fold(0., f64::max);
        println!("fastest rise {:.2} m/s", fastest);
        let q: f64 = sim.heat_release().iter().map(|q| *q as f64).sum::<f64>() * h * h * h;
        println!("heat released {:.1} kW", q / 1e3);
    }

    /// How turbulent the flow is: from a saved state (`RAYS_FIRE_STATE`, a 1 cm campfire's),
    /// by height in the flames, the mean rise, the rms of the velocity about its local mean
    /// (eddies under 9 cells) and about the band's mean, and spectra of the rise across the
    /// plume; then, run on for a second, the rise at a probe on the axis over time.
    #[test]
    #[ignore]
    fn turbulence_statistics() {
        let path = std::env::var("RAYS_FIRE_STATE").unwrap();
        let p = CombustionParams::campfire();
        let mut sim = Combustion::load(p, std::path::Path::new(&path)).unwrap();
        let (nx, ny, nz) = sim.params.size;
        let h = sim.params.cell;
        let stats = |sim: &Combustion| {
            let centre = |i: usize, j: usize, k: usize| Vector3::new(
                0.5 * (sim.u.at(i, j, k) + sim.u.at((i + 1) % nx, j, k)),
                0.5 * (sim.v.at(i, j, k) + sim.v.at(i, (j + 1).min(ny - 1), k)),
                0.5 * (sim.w.at(i, j, k) + sim.w.at(i, j, (k + 1) % nz)),
            );
            for j in (5..ny).step_by(5) {
                let hot: Vec<(usize, usize)> = (0..nx).flat_map(|i| (0..nz).map(move |k| (i, k)))
                    .filter(|&(i, k)| sim.heat.at(i, j, k) > 300.).collect();
                if hot.len() < 10 {
                    continue;
                }
                let vel: Vec<Vector3<f64>> = hot.iter().map(|&(i, k)| centre(i, j, k)).collect();
                let mean = vel.iter().sum::<Vector3<f64>>() / vel.len() as f64;
                let spread = (vel.iter().map(|v| (v - mean).norm_squared()).sum::<f64>() / vel.len() as f64 / 3.).sqrt();
                let small = (hot.iter().zip(&vel).map(|(&(i, k), v)| {
                    let mut local = Vector3::zeros();
                    for di in 0..9 {
                        for dk in 0..9 {
                            for dj in 0..9usize {
                                let jj = (j + dj).saturating_sub(4).min(ny - 1);
                                local += centre((i + nx + di - 4) % nx, jj, (k + nz + dk - 4) % nz);
                            }
                        }
                    }
                    (v - local / 729.).norm_squared()
                }).sum::<f64>() / vel.len() as f64 / 3.).sqrt();
                println!("z {:.2} m: {:4} hot cells, rise {:.2} m/s, horizontal {:.2}, rms about the band {:.2}, about 9 cells {:.2}",
                    (j as f64 + 0.5) * h, hot.len(), mean.y, (mean.x * mean.x + mean.z * mean.z).sqrt(), spread, small);
            }
        };
        stats(&sim);
        // The rise's spectrum along x, over rows through the flames, at three heights.
        let mut planner = rustfft::FftPlanner::new();
        let fft = planner.plan_fft_forward(nx);
        for z in [0.15, 0.3, 0.5] {
            let j = (z / h) as usize;
            let mut power = vec![0.; nx / 2];
            for k in 0..nz {
                if (0..nx).all(|i| sim.heat.at(i, j, k) < 300.) {
                    continue;
                }
                let mut row: Vec<rustfft::num_complex::Complex<f64>> = (0..nx).map(|i| rustfft::num_complex::Complex::new(sim.v.at(i, j, k), 0.)).collect();
                fft.process(&mut row);
                for (m, p) in power.iter_mut().enumerate().skip(1) {
                    *p += row[m].norm_sqr();
                }
            }
            let line: Vec<String> = [2, 4, 8, 16, 32, 63].iter().map(|&m| format!("{:.0} cm: {:.2e}", 100. * nx as f64 * h / m as f64, power[m])).collect();
            let slope = (power[24].ln() - power[6].ln()) / (24f64 / 6.).ln();
            println!("rise at {:.2} m by wavelength: {} (slope 6 to 24 cycles {:.2}; Kolmogorov -5/3)", z, line.join(", "), slope);
        }
        // A probe on the axis, 0.3 m up, for a second.
        let (i, j, k) = (nx / 2, (0.3 / h) as usize, nz / 2);
        let start = sim.time;
        let mut series = vec![];
        while sim.time < start + 1. {
            sim.advance_to(sim.time + 0.005);
            series.push((sim.v.at(i, j, k), sim.heat.at(i, j, k)));
        }
        let n = series.len() as f64;
        let mean = series.iter().map(|s| s.0).sum::<f64>() / n;
        let rms = (series.iter().map(|s| (s.0 - mean).powi(2)).sum::<f64>() / n).sqrt();
        let hot = series.iter().filter(|s| s.1 > 300.).count() as f64 / n;
        println!("probe on the axis 0.3 m up: rise {:.2} m/s, rms {:.2} (intensity {:.2}), hot {:.0}% of the time", mean, rms, rms / mean, 100. * hot);
        let crossings = series.windows(2).filter(|w| (w[0].0 - mean) * (w[1].0 - mean) < 0.).count();
        println!("{} crossings of the mean in 1 s", crossings);
        stats(&sim);
    }

    /// The campfire's parameters with overrides from `RAYS_FIRE_PARAMS`, a JSON object.
    pub(super) fn overridden() -> CombustionParams {
        let mut p = CombustionParams::campfire();
        if let Ok(j) = std::env::var("RAYS_FIRE_PARAMS") {
            let o: serde_json::Value = serde_json::from_str(&j).unwrap();
            let num = |k: &str, d: f64| o[k].as_f64().unwrap_or(d);
            p.burn_rate = num("burn_rate", p.burn_rate);
            p.heat = num("heat", p.heat);
            p.cooling = num("cooling", p.cooling);
            p.buoyancy = num("buoyancy", p.buoyancy);
            p.vorticity = num("vorticity", p.vorticity);
            p.soot_formation = num("soot_formation", p.soot_formation);
            p.soot_oxidation = num("soot_oxidation", p.soot_oxidation);
            p.fuel_rate = num("fuel_rate", p.fuel_rate);
            p.coverage = num("coverage", p.coverage);
            p.cell = num("cell", p.cell);
            p.drag = num("drag", p.drag);
            p.entrainment = num("entrainment", p.entrainment);
            p.patch = num("patch", p.patch);
            p.max_speed = num("max_speed", p.max_speed);
            p.ignition = num("ignition", p.ignition);
            if let Some(n) = o["n"].as_u64() {
                let n = n as usize;
                p.size = (n, o["ny"].as_u64().map_or(n * 3 / 2, |y| y as usize), n);
            }
        }
        p
    }
}

#[cfg(test)]
mod timing {
    use super::*;

    #[test]
    #[ignore]
    fn time_steps() {
        let mut sim = Combustion::new(super::tests::overridden());
        let start = web_time::Instant::now();
        let mut steps = 0;
        let limit: f64 = std::env::var("T").map_or(0.3, |v| v.parse().unwrap());
        while sim.time < limit {
            let dt = sim.stable_step();
            let t0 = web_time::Instant::now();
            sim.step(dt);
            steps += 1;
            if steps % 10 == 0 {
                let fast = sim.v.data.iter().map(|v| v.abs()).fold(0., f64::max);
                let side = sim.u.data.iter().map(|v| v.abs()).fold(0., f64::max);
                let hot = sim.heat.data.iter().cloned().fold(0., f64::max) + AMBIENT;
                let soot = sim.soot.data.iter().cloned().fold(0., f64::max);
                println!("step {} t {:.3} dt {:.4} took {:.2} s; v {:.1} u {:.1} hottest {:.0} soot {:.2}", steps, sim.time, dt, t0.elapsed().as_secs_f64(), fast, side, hot, soot);
            }
        }
        println!("{} steps in {:.1} s", steps, start.elapsed().as_secs_f64());
        for (name, t) in ["velocity", "species", "texture", "react", "forces", "project"].iter().zip(sim.timing) {
            println!("  {}: {:.1} s", name, t);
        }
    }
}
