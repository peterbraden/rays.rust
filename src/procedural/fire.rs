//! Fire: flames as a field of time, after A. Lamorlette and N. Foster, "Structural Modeling of
//! Flames for a Production Environment", SIGGRAPH 2002, baked for the frame's time onto grids of
//! soot and temperature and drawn as a glowing medium (`volume::emission`) that lights the scene
//! (`volume::light`).
//!
//! Lamorlette and Foster model each flame as a spine rising from its source, carried by
//! buoyancy and the wind, with a profile swept about it, flickering by stochastic models of
//! buoyant flames and broken up by noise of Kolmogorov's spectrum. Nothing is simulated, so any
//! frame follows from its time alone: an animation renders its frames in any order, on any
//! machine, and they agree where they meet. Here:
//!
//! * **Tongues.** A fire is many tongues rising from its fuel bed (a disc of `radius`), each
//!   from a seeded point on it, of its own height, the central ones taller. Air drawn in at the
//!   base pushes them together as they rise, so a turbulent fire's spines lean in and its
//!   tongues merge into a spire. A turbulent tongue is widest at its roots and drawn to a point;
//!   a still flame (a candle's) is a teardrop, widest a third of the way up.
//! * **Flicker.** Buoyant diffusion flames puff: the flame's neck pinches and its top breaks off
//!   and rises, at a frequency that depends only on the fire's size, f ≈ 1.5 D^-½ Hz for a fuel
//!   bed D metres across (B. M. Cetegen and T. A. Ahmed, "Experiments on the Periodic
//!   Instability of Buoyant Plumes and Pool Fires", Combustion and Flame 93, 1993). Each
//!   tongue's height pulses at f with its own phase, and a wave of necks travels up the upper
//!   flame at the gas's speed, so pieces break off its tips and rise.
//! * **Rising turbulence.** Large eddies, the bed's size and stretched upwards as the rising gas
//!   stretches them, sway the flame and lick it sideways; each tongue's spine wanders on its
//!   own; small eddies break the edge, more higher up, so the upper flame shreds into licks
//!   while the base stays whole. The noise's coordinates rise with the gas, at about √(g H), so
//!   the wrinkles climb the flame as they do in a real one (the advected noise of K. Perlin and
//!   F. Neyret, "Flow Noise", SIGGRAPH 2001 sketches, in its simplest form: a uniform upward
//!   flow). The edge is sharp: the flame sheet is thin beside the flame.
//! * **Wind** carries the gas sideways as it rises: the spine leans by the wind's speed times
//!   the time to rise to each height.
//! * **Soot and temperature.** The flame's luminosity is its soot's, glowing as a blackbody
//!   (D. Q. Nguyen, R. Fedkiw and H. W. Jensen, "Physically Based Modeling and Animation of
//!   Fire", SIGGRAPH 2002). Soot forms a little above the fuel (the base is soot-free), grows
//!   as the gas rises and burns out above the flames; it is hottest deep in the flames low down,
//!   cooler at their edges and up to the tips, which redden: yellow-white low in the core,
//!   orange above. Its absorption follows Rayleigh's small-particle limit, σ_a = 36π n κ /
//!   ((n² - κ² + 2)² + 4 n² κ²) f_v / λ, about 4.9 f_v / λ for soot's index 1.57 - 0.56i (W. H.
//!   Dalzell and A. F. Sarofim, "Optical Constants of Soot", Journal of Heat Transfer 91, 1969),
//!   at 550 nm; by Kirchhoff's law it emits σ_a B(λ, T), as bright as Planck's law makes it on
//!   the sun's scale (`VolumeEmission::absolute_soot`). Peak volume fractions of a few parts per
//!   million (a candle's) or less (a wood fire's) give flames as translucent and as bright
//!   (about 10⁴ cd/m²) as real ones.
//!
//! The field is baked at build onto grids over the fire's box (`resolution` voxels up it), so
//! tracking uses the grid's majorants and the light's table reads the grid: the cost of the
//! noise is paid once a frame.

use crate::na::Vector3;
use crate::noise::PerlinNoise;
use crate::shapes::bbox::BBox;
use crate::volume::grid::{Grid, GridDensity};
use crate::volume::DensityField;
use rand::rngs::StdRng;
use rand::{RngExt, SeedableRng};
use std::f64::consts::PI;
use std::sync::Arc;

/// Soot's absorption coefficient per unit volume fraction, per metre, at 550 nm (Rayleigh's
/// limit for soot's index 1.57 - 0.56i, the module's documentation).
pub fn soot_absorption(volume_fraction: f64) -> f64 {
    let (n, k) = (1.57f64, 0.56f64);
    let e = 36. * PI * n * k / ((n * n - k * k + 2.).powi(2) + 4. * n * n * k * k);
    e * volume_fraction / 550e-9
}

/// The temperature below which soot is taken not to glow, K: by then a thousandth of its
/// brightness at 1,200 K and less.
pub const CUTOFF: f64 = 800.;

/// Standard gravity, m/s².
const G: f64 = 9.81;

/// A fire.
#[derive(Clone, Debug)]
pub struct Fire {
    /// The centre of the fuel bed.
    pub base: Vector3<f64>,
    /// The fuel bed's radius, metres.
    pub radius: f64,
    /// The flames' mean height, metres.
    pub height: f64,
    /// How many tongues of flame.
    pub tongues: usize,
    /// The time, seconds.
    pub time: f64,
    pub seed: u64,
    /// The wind, m/s (only its horizontal part leans the flames).
    pub wind: Vector3<f64>,
    /// The soot's hottest temperature, K.
    pub temperature: f64,
    /// Procedural: the soot's peak volume fraction.
    pub soot: f64,
    /// How turbulent, 0 for a still candle's flame, about 1 for a wood fire's.
    pub turbulence: f64,
    /// Voxels up the box (procedural), or twice the cells across (simulated).
    pub resolution: usize,
    /// How the flames are made.
    pub model: Model,
    /// Where a simulated fire's states are kept, so an animation's frames each continue from
    /// the one before.
    pub cache: Option<std::path::PathBuf>,
    /// Simulated: how many times finer than the simulation's cells the flames are drawn, the
    /// turbulence between synthesised (`Combustion::detailed_grids`); 1 for none.
    pub detail: usize,
    /// Simulated: the light of the reaction itself (CH and C₂ bands and CO₂'s continuum, the
    /// blue at the flames' base where no soot has formed yet) relative to `CHEMILUMINESCENCE`;
    /// 0 for none.
    pub chemiluminescence: f64,
    /// How far, in the simulation's cells (the procedural model's voxels), noise displaces where
    /// the flames' grids are read (`volume::grid::Warp`): detail below the cells, which hides
    /// their lattice when a fire is drawn many pixels to a cell; 0 for none.
    pub warp: f64,
    /// What burns, if not a campfire's logs: any closed shape, in the scene's frame
    /// (`"fuel"`). The fire is then sized and placed to it (`fitted_to`).
    pub fuel: Option<FuelShape>,
}

/// A closed shape a fire burns from, and its definition in the scene file (for the
/// simulation's cache).
#[derive(Clone)]
pub struct FuelShape {
    pub shape: Arc<dyn crate::shapes::geometry::Geometry + Send + Sync>,
    pub key: String,
    /// What its surface is (`"fuel_type"`): wood by default.
    pub burns: crate::procedural::combustion::Burns,
}

impl std::fmt::Debug for FuelShape {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FuelShape({})", self.key)
    }
}

/// How a fire's flames are made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Model {
    /// Shaped by noise about spines (this module's documentation): any frame from its time
    /// alone, but the flames never curl or hollow.
    Procedural,
    /// By a combustion simulation (`procedural::combustion`): flames as sheets where fuel
    /// meets air, curling, breaking and burning out.
    Simulated,
}

/// How fast the detail below a fire's cells rises with the gas, m/s: about the flames' mean
/// speed (docs/fire.md).
const RISE: f64 = 2.5;

/// How long a simulated fire burns before its time 0, s: long enough to settle.
pub const SETTLE: f64 = 2.;

impl Fire {
    /// A campfire: a fuel bed half a metre across, flames about 0.6 m high.
    pub fn campfire() -> Fire {
        Fire {
            base: Vector3::zeros(), radius: 0.25, height: 0.6, tongues: 12, time: 0., seed: 1,
            wind: Vector3::zeros(), temperature: 1600., soot: 4e-7, turbulence: 1., resolution: 256,
            model: Model::Simulated, cache: None, detail: 1, chemiluminescence: 1., warp: 0., fuel: None,
        }
    }

    /// A candle's flame: a teardrop 3.5 cm high, hardly flickering.
    pub fn candle() -> Fire {
        Fire {
            radius: 0.005, height: 0.035, tongues: 1, temperature: 1900., soot: 3e-6, turbulence: 0.06,
            resolution: 48, model: Model::Procedural, ..Fire::campfire()
        }
    }

    /// This fire burning `fuel` instead of logs: centred under it, on its lowest point, and as
    /// wide as a campfire whose logs span it (they reach 1.3 radii from the centre).
    pub fn fitted_to(self, fuel: FuelShape) -> Fire {
        let b = fuel.shape.bounds();
        let (lo, hi) = (b.min.coords, b.max.coords);
        let span = (hi.x - lo.x).max(hi.z - lo.z);
        assert!(span.is_finite() && span > 0., "A fire's fuel must be a bounded shape, got bounds {:?} to {:?}", lo, hi);
        Fire {
            base: Vector3::new(0.5 * (lo.x + hi.x), lo.y, 0.5 * (lo.z + hi.z)),
            radius: 0.5 * span / 1.3,
            fuel: Some(fuel),
            ..self
        }
    }

    /// The puffing frequency, Hz (Cetegen and Ahmed).
    pub fn frequency(&self) -> f64 { 1.5 / (2. * self.radius).max(1e-3).sqrt() }

    /// The speed the gas rises at, m/s, about √(g H).
    pub fn rise(&self) -> f64 { (G * self.height).sqrt() }

    fn tongues(&self) -> Vec<Tongue> {
        let mut rng = StdRng::seed_from_u64(self.seed);
        let many = self.tongues > 1;
        (0..self.tongues.max(1)).map(|k| {
            // The first in the middle, the rest over the bed, the outer ones shorter.
            let (r, a) = if k == 0 { (0., 0.) } else { (0.85 * self.radius * rng.random_range(0.0..1.0f64).sqrt(), rng.random_range(0.0..2. * PI)) };
            let off = r / self.radius.max(1e-9);
            let width = if many { self.radius * rng.random_range(0.2..0.38) } else { self.radius };
            let tall = if k == 0 { 1.1 } else { rng.random_range(0.6..1.05) };
            Tongue {
                at: Vector3::new(r * a.cos(), 0., r * a.sin()),
                width,
                height: self.height * tall * (1. - 0.45 * off * off),
                phase: rng.random_range(0.0..1.0),
                noise: k as f64 * 17.31,
            }
        }).collect()
    }

    /// The box the flames fill, about the base.
    pub fn bounds(&self) -> BBox {
        let top = 1.7 * self.height;
        let lean = self.wind.xz().norm() * top / self.rise() * 0.8;
        let reach = self.radius * 1.4 + 0.3 * self.height * self.turbulence + lean;
        BBox::new(
            self.base + Vector3::new(-reach, 0., -reach),
            self.base + Vector3::new(reach, top, reach),
        )
    }

    /// The flames' presence (0 to 1) at `p`, relative to the base, and how deep in them (1 on a
    /// spine, 0 at the edge).
    fn flame(&self, p: &Vector3<f64>, tongues: &[Tongue], noise: &PerlinNoise) -> (f64, f64) {
        let top = 1.7 * self.height;
        if p.y < 0. || p.y > top {
            return (0., 0.);
        }
        let (t, f, v) = (self.time, self.frequency(), self.rise());
        let turbulence = self.turbulence;
        let wild = turbulence.min(1.);
        let u = p.y / self.height;
        // The gas here left the base (y / v) seconds ago: the noise it carries is the noise
        // there then, so the eddies climb the flame.
        let rising = p.y - v * t;
        // The large eddies, about the bed's size, stretched upwards as the rising gas stretches
        // them, sway the flame and lick it sideways, more higher up.
        let eddy = self.radius.max(0.2 * self.height);
        let sway = turbulence * eddy * (0.1 + 0.8 * u.min(1.5));
        let (ex, ey, ez) = (p.x / eddy, rising / (2.5 * eddy), p.z / eddy);
        let drift = t * f * 0.25;
        let warp = Vector3::new(
            noise.fbm(ex + 31.7, ey, ez + drift, 3, 0.5, 2.0),
            0.,
            noise.fbm(ex - 12.9, ey + 57.3, ez - drift, 3, 0.5, 2.0),
        ) * sway;
        let wind = Vector3::new(self.wind.x, 0., self.wind.z) * (p.y / v * 0.8);
        let q = p - wind - warp;
        // The nearest spine, as a share of its tongue's width there.
        let mut nearest = f64::INFINITY;
        for k in tongues {
            // The tongue's height now: pulsing at the puffing frequency, and wandering.
            let h = k.height * (1. + 0.15 * wild * (2. * PI * (f * t + k.phase)).sin()
                + 0.12 * wild * noise.noise(t * f * 0.6, k.noise, 0.5));
            let s = q.y / h;
            if s >= 1. {
                continue;
            }
            // Air drawn in at the base pushes the flames together as they rise: the spines
            // lean in towards the fire's axis, and a turbulent fire's tongues merge.
            // Each tongue's spine wanders on its own besides, more higher up.
            let lick = 1.1 * turbulence * k.width * s.powf(1.1);
            let wander = Vector3::new(
                noise.noise(k.noise + 3.1, rising / (3. * k.width), drift),
                0.,
                noise.noise(k.noise + 7.7, rising / (3. * k.width), drift + 4.2),
            ) * lick;
            let centre = k.at * (1. - 0.45 * wild * s.powf(0.8)) + wander;
            // The profile: a turbulent tongue widest at its roots and drawn to a point; a still
            // flame (a candle's) a teardrop, widest a third of the way up.
            let pointed = (1. - s).powf(0.55) * (0.65 + 0.35 * smoothstep(0., 0.15, s));
            let teardrop = (0.55 + 1.4 * s).min(1.) * (1. - s).powf(0.45);
            let radius = k.width * (pointed * wild + teardrop * (1. - wild));
            let d = Vector3::new(q.x - centre.x, 0., q.z - centre.z).norm();
            nearest = nearest.min(d / radius.max(1e-9));
        }
        if nearest > 3. {
            return (0., 0.);
        }
        // Necks travelling up at the gas's speed, a wavelength v / f apart, pinching the upper
        // flame so pieces break off and rise.
        let neck = 1. + 0.45 * wild * smoothstep(0.3, 1., u)
            * (2. * PI * (f * t - p.y * f / v)).cos();
        // Small eddies break the edge, stretched upwards and rising, more higher up.
        let small = 0.3 * eddy;
        let ragged = turbulence * (0.2 + 1.1 * u.min(1.2))
            * noise.fbm(q.x / small, rising / (2.5 * small), q.z / small + 7.1, 4, 0.55, 2.1);
        let x = nearest / neck.max(0.2) + ragged;
        // A sharp edge: the flame sheet is thin beside the flame.
        let present = 1. - smoothstep(0.85, 1.0, x);
        (present, (1. - x).clamp(0., 1.))
    }

    /// The soot's volume fraction (relative to its peak) and its temperature (K) on a grid over
    /// `bounds()`: `nx × ny × nz` samples at the centres of cells, x fastest.
    pub fn bake(&self) -> (BBox, [usize; 3], Vec<f32>, Vec<f32>) {
        use rayon::prelude::*;
        let bounds = self.bounds();
        let size = bounds.max - bounds.min;
        let cell = size.y / self.resolution.max(4) as f64;
        let n = [(size.x / cell).ceil().max(2.) as usize, self.resolution.max(4), (size.z / cell).ceil().max(2.) as usize];
        let tongues = self.tongues();
        let noise = PerlinNoise::with_seed(self.seed);
        let samples: Vec<(f32, f32)> = (0..n[0] * n[1] * n[2]).into_par_iter().map(|i| {
            let (x, y, z) = (i % n[0], (i / n[0]) % n[1], i / (n[0] * n[1]));
            let at = |k: usize, m: usize| (k as f64 + 0.5) / m as f64;
            let p = Vector3::new(bounds.min.x + at(x, n[0]) * size.x, at(y, n[1]) * size.y, bounds.min.z + at(z, n[2]) * size.z)
                - Vector3::new(self.base.x, 0., self.base.z);
            let (f, depth) = self.flame(&p, &tongues, &noise);
            if f <= 0. {
                return (0., 0.);
            }
            let up = p.y / self.height;
            // No soot at the very base, where the fuel's vapour meets the air and burns blue;
            // more as it rises and grows, until above the flames it burns out or leaves as smoke.
            let soot = f * smoothstep(0.0, 0.1, up) * (0.55 + 0.45 * smoothstep(0., 0.8, up))
                * (1. - 0.6 * smoothstep(1.0, 1.6, up));
            // Hottest deep in the flames low down; cooler at their edges, and up to the tips,
            // which redden.
            let heat = (0.7 + 0.3 * depth.sqrt()) * (1. - 0.32 * smoothstep(0.1, 1.4, up));
            let kelvin = 600. + (self.temperature - 600.) * heat;
            (soot as f32, kelvin as f32)
        }).collect();
        let (soot, kelvin) = samples.into_iter().unzip();
        (bounds, n, soot, kelvin)
    }
}

impl Fire {
    /// The simulation's parameters for this fire.
    pub fn combustion(&self) -> crate::procedural::combustion::CombustionParams {
        use crate::procedural::combustion::{campfire_logs, Burns, CombustionParams, Fuel};
        let across = (self.resolution / 2).next_power_of_two().max(16);
        let d = CombustionParams::campfire();
        let cell = 5.12 * self.radius / across as f64;
        let (fuel, up, burns, blowing) = match &self.fuel {
            None => (Fuel::Logs(campfire_logs(self.radius)), across, d.burns.clone(), d.blowing),
            Some(f) => {
                // Tall enough for the shape and the flames above it: a campfire's room, or more
                // for a fuel that burns fiercer, by Heskestad's flame height, 0.235 Q^0.4 - 1.02
                // D (kW, m; Drysdale ch. 4), for its upper half burning, a hemisphere as wide
                // as it is, with 20% to spare.
                let b = f.shape.bounds();
                let tall = (b.max.y - self.base.y).max(0.);
                let width = 2.6 * self.radius;
                let q = f.burns.heat_release() * 0.5 * PI * width * width / 1e3;
                let flames = 0.235 * q.powf(0.4) - 1.02 * width;
                let room = across.max((1.2 * flames / cell).ceil() as usize);
                // The vapour given off flaming in full: wood's, scaled by the heat released.
                let blowing = d.blowing * f.burns.heat_release() / Burns::wood().heat_release();
                (Fuel::Shape { shape: f.shape.clone(), origin: self.base, key: f.key.clone() },
                    room + (tall / cell).ceil() as usize, f.burns.clone(), blowing)
            },
        };
        CombustionParams {
            size: (across, up, across),
            cell,
            fuel,
            burns,
            blowing,
            vorticity: d.vorticity * self.turbulence,
            wind: Vector3::new(self.wind.x, 0., self.wind.z),
            seed: self.seed,
            ..d
        }
    }

    /// The soot (relative) and temperature, simulated to this fire's time, on the simulation's
    /// grid (`detail` times finer), the reaction's light (W/(m³ sr), over all its bands) on the
    /// simulation's own grid, the soot's volume fraction for its relative 1, set by the radiant
    /// fraction, and the smoke (g/m³) on the simulation's own grid.
    pub fn simulate(&self) -> Simulated {
        let sim = crate::procedural::combustion::Combustion::cached(self.combustion(), SETTLE + self.time.max(0.), self.cache.as_deref());
        // Octaves of sub-grid turbulence down to the drawn grid's cells.
        let octaves = (self.detail as f64).log2().ceil() as usize + 1;
        let (lo, hi, n, soot, kelvin) = sim.detailed_grids(self.detail, DETAIL_STRENGTH, octaves);
        let per_heat = (CHEMILUMINESCENCE * self.chemiluminescence / (4. * PI)) as f32;
        let glow = sim.heat_release().into_iter().map(|q| q * per_heat).collect();
        let (nx, ny, nz) = sim.params.size;
        (BBox::new(self.base + lo, self.base + hi), n, soot, kelvin, ([nx, ny, nz], glow), sim.params.burns.soot_volume, sim.smoke())
    }
}

/// The share of a flame's heat release given off as light in the reaction's visible bands
/// (`flame_bands`): chemiluminescence, from CH, C₂ and CO₂ formed excited by the reaction
/// (A. G. Gaydon, "The Spectroscopy of Flames", 1974). Measurements give its species'
/// concentrations and its proportionality to heat release (CO₂*'s continuum most closely:
/// Samaniego et al.), not this share in absolute terms; 5e-5 makes a laminar flame sheet, about
/// 0.8 MW/m² of heat release, a blue of a few hundred cd/m², dim beside soot's glow (a candle's
/// is about 10⁴) as a gas flame's blue is.
pub const CHEMILUMINESCENCE: f64 = 5e-5;

/// The absorption of the reaction's light per unit of it, per metre per W/(m³ sr): it is
/// emitted by a gas that hardly absorbs, but a medium's emission is σ_a L_e, so it is given
/// this small absorption and radiance to match (`flame_bands`).
const BAND_ABSORPTION: f64 = 1e-4;

/// The reaction's light as spectral radiance (W/(m² sr m)) per unit of its absorption: its
/// bands' shape, unit area over wavelength in metres, over `BAND_ABSORPTION`. A hydrocarbon
/// flame's chemiluminescence (Gaydon): CO₂*'s continuum peaking in the blue, CH*'s A-X band at
/// 431 nm (and B-X at 389), and C₂*'s Swan bands, strongest at 516.5 nm, with 473.7 and 563.5;
/// shares as in a diffusion flame's base.
pub fn flame_bands(lambda: f64) -> f64 {
    let g = |c: f64, s: f64| (-0.5 * ((lambda - c) / s).powi(2)).exp() / (s * (2. * PI).sqrt());
    let per_nm = 0.45 * g(430., 70.) + 0.25 * g(431.4, 2.5) + 0.03 * g(389., 2.)
        + 0.15 * g(516.5, 2.5) + 0.07 * g(473.7, 2.5) + 0.05 * g(563.5, 2.5);
    per_nm * 1e9 / BAND_ABSORPTION
}

/// A simulated fire's bounds, its drawn grids' size, soot and temperature, the reaction's
/// light on the simulation's own grid, the soot's volume fraction for its relative 1, and the
/// smoke on the simulation's own grid, g/m³ (`Fire::simulate`).
pub type Simulated = (BBox, [usize; 3], Vec<f32>, Vec<f32>, ([usize; 3], Vec<f32>), f64, Vec<f32>);

/// Smoke's forward scattering (its extinction and albedo are its fuel's, `Burns`).
const SMOKE_G: f64 = 0.6;

/// How far the synthesised sub-grid eddies displace the flames, in units of their size
/// (`Combustion::detailed_grids`): twice, so that at `"detail": 4` drawn close up the flames'
/// edges break into wisps finer than the cells; at once, they were hardly more than the
/// simulation's own, smoothed.
const DETAIL_STRENGTH: f64 = 2.;

struct Tongue {
    /// Where it rises from, relative to the base.
    at: Vector3<f64>,
    width: f64,
    height: f64,
    phase: f64,
    noise: f64,
}

fn smoothstep(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// A fire from the scene file: `{"type": "fire", "position": [x, y, z], "style": "campfire" |
/// "candle", "radius", "height", "tongues", "time", "seed", "wind": [x, y, z], "temperature",
/// "soot", "turbulence", "resolution"}`, the style giving the rest's defaults; `sun_intensity`
/// (set from the scene's sun) the scale it is bright on; `"light": false` not to sample it as a
/// light.
///
/// `"fuel"`: a closed shape to burn instead of logs (a geometry, or the name of one in
/// `geometries`), not drawn: the scene draws it as it likes. The fire is centred under it and
/// sized to it, so `"position"` and `"radius"` are its; simulated only.
pub fn parse_fire(o: &serde_json::Value, geometries: &crate::scenefile::GeometryLibrary) -> Vec<crate::sceneobject::SceneObject> {
    fire_in(o, geometries).objects(crate::scenefile::SceneFile::parse_number(&o["sun_intensity"], 1.))
}

/// The fire, burning its `"fuel"` if it has one.
fn fire_in(o: &serde_json::Value, geometries: &crate::scenefile::GeometryLibrary) -> Fire {
    let fire = fire_of(o);
    let f = &o["fuel"];
    if f.is_null() {
        return fire;
    }
    assert!(fire.model == Model::Simulated, "A fire's \"fuel\" is burned by the simulation: it can't be \"procedural\"");
    let shape: Arc<dyn crate::shapes::geometry::Geometry + Send + Sync> = Arc::from(crate::scenefile::SceneFile::parse_geometry(f, geometries)
        .unwrap_or_else(|| panic!("A fire's \"fuel\" must be a shape, got {}", f)));
    // Its definition keys the cache: a named geometry's, as defined.
    let key = match f.as_str() {
        Some(name) => format!("{}={}", name, geometries.definition(name).map_or(String::new(), |d| d.to_string())),
        None => f.to_string(),
    };
    let span = { let b = shape.bounds(); (b.max.x - b.min.x).max(b.max.z - b.min.z) };
    let burns = burns_of(&o["fuel_type"], span);
    fire.fitted_to(FuelShape { shape, key, burns })
}

/// What a fuel shape `span` m across is, from the scene file: `"wood"` (the default),
/// `"paraffin"` (soaked in it, burning as a pool its size does), or `{"burning_rate" (kg/(m² s)),
/// "heat_of_gasification" (J/kg), "heat_of_combustion" (J/kg), "surface_temperature" (K),
/// "smoke_yield", "smoke_extinction" (m²/g), "smoke_albedo" (a colour)}`, wood's where not given.
fn burns_of(o: &serde_json::Value, span: f64) -> crate::procedural::combustion::Burns {
    use crate::procedural::combustion::Burns;
    use crate::scenefile::SceneFile;
    match o {
        serde_json::Value::Null => Burns::wood(),
        serde_json::Value::String(s) if s == "wood" => Burns::wood(),
        serde_json::Value::String(s) if s == "paraffin" => Burns::paraffin(span),
        serde_json::Value::Object(_) => {
            let w = Burns::wood();
            let num = |k: &str, v: f64| SceneFile::parse_number(&o[k], v);
            Burns {
                burning_rate: num("burning_rate", w.burning_rate).max(1e-6),
                heat_of_gasification: num("heat_of_gasification", w.heat_of_gasification).max(1e3),
                heat_of_combustion: num("heat_of_combustion", w.heat_of_combustion).max(1e5),
                surface_temperature: num("surface_temperature", w.surface_temperature).max(300.),
                smoke_yield: num("smoke_yield", w.smoke_yield).clamp(0., 1.),
                smoke_extinction: num("smoke_extinction", w.smoke_extinction).max(0.),
                soot_volume: num("soot_volume", w.soot_volume).max(0.),
                smoke_albedo: match o["smoke_albedo"].as_array() {
                    Some(a) if a.len() == 3 => [0, 1, 2].map(|i| a[i].as_f64().unwrap_or(w.smoke_albedo[i]).clamp(0., 1.)),
                    _ => match o["smoke_albedo"].as_f64() {
                        Some(x) => [x.clamp(0., 1.); 3],
                        None => w.smoke_albedo,
                    },
                },
            }
        },
        _ => panic!("A fire's \"fuel_type\" is \"wood\", \"paraffin\" or an object of its numbers, not {}", o),
    }
}

/// The logs a fire from the scene file burns on (`fuel_bed`), if it has any: a campfire's
/// unless `"logs": false`; a candle, or a fire burning a `"fuel"`, has none.
pub fn parse_fuel_bed(o: &serde_json::Value) -> Vec<crate::sceneobject::SceneObject> {
    let candle = o["style"].as_str() == Some("candle");
    if !o["logs"].as_bool().unwrap_or(!candle && o["fuel"].is_null()) {
        return vec![];
    }
    let fire = fire_of(o);
    crate::procedural::fuel_bed::FuelBed::new(fire.base, fire.radius, crate::procedural::combustion::campfire_logs(fire.radius),
        fire.seed, crate::scenefile::SceneFile::parse_number(&o["sun_intensity"], 1.)).objects()
}

fn fire_of(o: &serde_json::Value) -> Fire {
    use crate::scenefile::SceneFile;
    let d = match o["style"].as_str() {
        None | Some("campfire") => Fire::campfire(),
        Some("candle") => Fire::candle(),
        Some(s) => panic!("A fire's style is \"campfire\" or \"candle\", not \"{}\"", s),
    };
    let num = |k: &str, v: f64| SceneFile::parse_number(&o[k], v);
    Fire {
        base: o.get("position").map_or(d.base, SceneFile::parse_vec3),
        radius: num("radius", d.radius).max(1e-4),
        height: num("height", d.height).max(1e-3),
        tongues: SceneFile::parse_int(&o["tongues"], d.tongues).max(1),
        time: num("time", d.time),
        seed: SceneFile::parse_seed(o).unwrap_or(d.seed),
        wind: o.get("wind").map_or(d.wind, SceneFile::parse_vec3),
        temperature: num("temperature", d.temperature).max(CUTOFF + 1.),
        soot: num("soot", d.soot).max(0.),
        turbulence: num("turbulence", d.turbulence).max(0.),
        resolution: SceneFile::parse_int(&o["resolution"], d.resolution).clamp(8, 512),
        model: match o["model"].as_str() {
            None => d.model,
            Some("simulated") => Model::Simulated,
            Some("procedural") => Model::Procedural,
            Some(m) => panic!("A fire's model is \"simulated\" or \"procedural\", not \"{}\"", m),
        },
        cache: o["cache"].as_str().map(std::path::PathBuf::from),
        detail: SceneFile::parse_int(&o["detail"], d.detail).clamp(1, 8),
        chemiluminescence: num("chemiluminescence", d.chemiluminescence).max(0.),
        warp: num("warp", d.warp).max(0.),
        fuel: None,
    }
}

impl Fire {
    /// Noise displacing where the flames' grids, `cells` of the simulation across `bounds`, are
    /// read (`warp`). Even where it hardly moves a flame's sheet, a sample's light is steep in
    /// its temperature, so a cell a little hotter than its neighbours is drawn as a soft square
    /// a cell across; displaced by noise finer than the cells, it is drawn as a wisp. Drawn out
    /// upwards as flames are, three times as long as wide, and rising at the flames' speed.
    fn warp_for(&self, bounds: &BBox, cells: usize) -> Option<Arc<crate::volume::grid::Warp>> {
        if self.warp <= 0. {
            return None;
        }
        let size = bounds.max - bounds.min;
        let cell = size.x / cells as f64;
        // In the unit cube: a cell's displacement across, more along the flames.
        let unit = Vector3::new(cell / size.x, cell / size.y, cell / size.z);
        let amplitude = unit * (0.5 * self.warp);
        let amplitude = Vector3::new(amplitude.x, 2. * amplitude.y, amplitude.z);
        // Wavelengths of two cells across and six up.
        let frequency = Vector3::new(0.5 / unit.x, 0.5 / (3. * unit.y), 0.5 / unit.z);
        Some(Arc::new(crate::volume::grid::Warp {
            noise: crate::noise::PerlinNoise::with_seed(self.seed.wrapping_add(0x5eed)),
            amplitude,
            frequency,
            offset: Vector3::new(0., RISE * self.time / size.y, 0.),
        }))
    }

    /// The fire as a glowing medium, bright on the scale of a sun of `sun_intensity`, and a
    /// simulated fire's smoke, a medium that scatters.
    pub fn objects(&self, sun_intensity: f64) -> Vec<crate::sceneobject::SceneObject> {
        let (bounds, n, soot, kelvin, glow, fraction, smoke) = match self.model {
            Model::Procedural => {
                let (b, n, s, k) = self.bake();
                (b, n, s, k, None, self.soot, None)
            },
            Model::Simulated => {
                let (b, n, s, k, g, f, m) = self.simulate();
                (b, n, s, k, Some(g), f, Some(m))
            },
        };
        // Smoothly interpolated: trilinear interpolation glints in crosses where a hot cell's
        // light, steep in its temperature, is drawn (`Grid::smooth`).
        let warp = self.warp_for(&bounds, glow.as_ref().map_or(n[0], |(m, _)| m[0]));
        let glow_size = glow.as_ref().map(|(m, _)| (*m, ()));
        let grid = |n: [usize; 3], v: Vec<f32>| {
            let g = Grid::new(n[0], n[1], n[2], v).smooth();
            Arc::new(match &warp {
                Some(w) => g.warped(w.clone()),
                None => g,
            })
        };
        let soot = grid(n, soot);
        let kelvin = grid(n, kelvin);
        let soot: Arc<dyn DensityField> = Arc::new(GridDensity::new(bounds, soot, soot_absorption(fraction)));
        let temperature: Arc<dyn DensityField> = Arc::new(GridDensity::new(bounds, kelvin, 1.));
        use crate::volume::emission::{Band, VolumeEmission};
        let (density, emission): (Arc<dyn DensityField>, VolumeEmission) = match glow {
            Some((m, g)) if g.iter().any(|x| *x > 0.) => {
                let glow: Arc<dyn DensityField> = Arc::new(GridDensity::new(bounds, grid(m, g), BAND_ABSORPTION));
                let sum = crate::volume::Sum { fields: vec![soot.clone(), glow.clone()] };
                (Arc::new(sum), VolumeEmission::flame(temperature, CUTOFF, soot, glow, Band::new(flame_bands), sun_intensity))
            },
            _ => (soot, VolumeEmission::absolute_soot(temperature, CUTOFF, sun_intensity)),
        };
        let volume = crate::volume::Volume::new(bounds, density);
        let mut scattering = crate::scenefile::SceneFile::parse_scattering(&serde_json::json!({}), 0.);
        // Soot absorbs: its scattering is negligible beside it.
        scattering.albedo = crate::color::Color::black();
        scattering.sun_probes = false;
        scattering.emission = Some(emission);
        let mut objects = vec![crate::volume::create_medium(volume, scattering)];
        if let (Some(smoke), Some((m, _))) = (smoke, glow_size) {
            if smoke.iter().any(|x| *x > 0.) {
                let burns = self.combustion().burns;
                let density: Arc<dyn DensityField> = Arc::new(GridDensity::new(bounds, grid(m, smoke), burns.smoke_extinction));
                let [r, g, b] = burns.smoke_albedo;
                let scattering = crate::scenefile::SceneFile::parse_scattering(&serde_json::json!({"albedo": [r, g, b]}), SMOKE_G);
                objects.push(crate::volume::create_medium(crate::volume::Volume::new(bounds, density), scattering));
            }
        }
        objects
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_the_reactions_light_is_a_dim_blue() {
        // A laminar flame sheet, about 0.8 MW/m² of heat release (1.2 kg/m³ × 0.4 m/s × 1000
        // J/(kg K) × 1700 K), seen face on: its radiance per unit of the band's absorption,
        // times the absorption the sheet's light adds along a ray.
        let sheet = CHEMILUMINESCENCE * 0.8e6 / (4. * PI) * BAND_ABSORPTION;
        let xyz = crate::spectrum::spectrum_to_xyz(|l| flame_bands(l) * sheet);
        let nits = xyz.y * 683e-9 * crate::spectrum::y_integral();
        assert!(nits > 100. && nits < 1000., "{} cd/m²", nits);
        let rgb = crate::spectrum::xyz_to_srgb(&xyz);
        assert!(rgb.rgb.z > 2. * rgb.rgb.x && rgb.rgb.z > rgb.rgb.y, "{}", rgb);
    }

    /// A fuel shape's `"fuel_type"`: wood by default, paraffin burning as a pool its size,
    /// or numbers over wood's.
    #[test]
    fn test_fuel_types_parse() {
        use crate::procedural::combustion::Burns;
        assert_eq!(burns_of(&serde_json::Value::Null, 0.4), Burns::wood());
        let p = burns_of(&serde_json::json!("paraffin"), 0.4);
        // A 40 cm pool: 0.039 (1 - e^-1.4), about 0.029 kg/(m² s), ten times wood's heat a metre.
        assert!((p.burning_rate - 0.0294).abs() < 1e-3, "{}", p.burning_rate);
        assert!(p.heat_release() > 9. * Burns::wood().heat_release());
        assert!(p.full_flux() < 1.1 * Burns::wood().full_flux());
        let c = burns_of(&serde_json::json!({"smoke_yield": 0.1}), 0.4);
        assert_eq!(Burns { smoke_yield: 0.1, ..Burns::wood() }, c);
        let c = burns_of(&serde_json::json!({"smoke_albedo": 0.5, "smoke_extinction": 3}), 0.4);
        assert_eq!(Burns { smoke_albedo: [0.5; 3], smoke_extinction: 3., ..Burns::wood() }, c);
    }

    #[test]
    fn test_soot_absorbs_as_measured() {
        // About 4.9 f_v / λ: a part per million absorbs 8.9 per metre at 550 nm.
        let k = soot_absorption(1e-6);
        assert!((k - 8.9).abs() < 0.2, "{}", k);
    }

    #[test]
    fn test_a_fire_flickers_as_big_fires_do() {
        // Cetegen and Ahmed: about 2 Hz for a metre-wide pool fire, 15 Hz for a centimetre.
        let f = Fire { radius: 0.5, ..Fire::campfire() };
        assert!((f.frequency() - 1.5).abs() < 0.01);
    }

    #[test]
    fn test_flames_fill_the_middle_and_move_with_time() {
        let fire = Fire { resolution: 24, ..Fire::campfire() };
        let (_, n, soot, kelvin) = fire.bake();
        let at = |x: usize, y: usize, z: usize| x + n[0] * (y + n[1] * z);
        // A third of the way up the middle: flame, hot.
        let mid = at(n[0] / 2, n[1] / 5, n[2] / 2);
        assert!(soot[mid] > 0.5 && kelvin[mid] > 1200., "{} {}", soot[mid], kelvin[mid]);
        // The corners: nothing.
        assert_eq!(soot[at(0, n[1] / 5, 0)], 0.);
        // Hotter low in the core than at the tip.
        let tip = (0..n[1]).rev().map(|y| at(n[0] / 2, y, n[2] / 2)).find(|&i| soot[i] > 0.05).unwrap();
        assert!(kelvin[tip] < kelvin[mid]);
        // A twentieth of a second later the flames have moved; the same time, they haven't.
        let later = Fire { time: 0.05, ..fire.clone() }.bake().2;
        let again = fire.bake().2;
        assert_eq!(again, soot);
        let moved: f32 = later.iter().zip(&soot).map(|(a, b)| (a - b).abs()).sum::<f32>() / soot.iter().sum::<f32>();
        assert!(moved > 0.05, "{}", moved);
        // And only a little: frames follow on smoothly.
        let near = Fire { time: 0.005, ..fire.clone() }.bake().2;
        let step: f32 = near.iter().zip(&soot).map(|(a, b)| (a - b).abs()).sum::<f32>() / soot.iter().sum::<f32>();
        assert!(step < moved / 3., "{} {}", step, moved);
    }
}

#[cfg(test)]
pub(crate) mod look {
    use super::*;

    /// Grids of soot and temperature (x fastest, then y, then z) drawn from the front, their
    /// emission summed along z, side by side.
    pub(crate) fn draw(panels: &[([usize; 3], Vec<f32>, Vec<f32>)], out: &str) {
        use crate::spectrum::{planck, spectrum_to_xyz, xyz_to_srgb};
        let unit = spectrum_to_xyz(|l| planck(l, 1600.)).y;
        let table: Vec<crate::color::Color> = (0..=200).map(|k| {
            let kelvin = 600. + 10. * k as f64;
            xyz_to_srgb(&(spectrum_to_xyz(|l| planck(l, kelvin) * 550. / l) / unit))
        }).collect();
        let (w, h) = (panels[0].0[0], panels[0].0[1]);
        let mut buf = image::RgbImage::new((w * panels.len()) as u32, h as u32);
        for (p, (n, soot, kelvin)) in panels.iter().enumerate() {
            let mut img = vec![[0f64; 3]; n[0] * n[1]];
            for z in 0..n[2] {
                for y in 0..n[1] {
                    for x in 0..n[0] {
                        let i = x + n[0] * (y + n[1] * z);
                        let (s, k) = (soot[i] as f64, kelvin[i] as f64);
                        if s > 0. && k > CUTOFF {
                            let c = table[(((k - 600.) / 10.).round() as usize).min(200)];
                            let o = &mut img[x + n[0] * (n[1] - 1 - y)];
                            o[0] += s * c.rgb.x; o[1] += s * c.rgb.y; o[2] += s * c.rgb.z;
                        }
                    }
                }
            }
            for y in 0..n[1].min(h) {
                for x in 0..n[0].min(w) {
                    let c = img[x + n[0] * y];
                    let px = c.map(|v| (255. * (1. - (-v * 0.15).exp()).powf(1. / 2.2)) as u8);
                    buf.put_pixel((p * w + x) as u32, y as u32, image::Rgb(px));
                }
            }
        }
        buf.save(out).unwrap();
    }

    /// The baked flames seen from the front at several times: a quick look at their shape
    /// without the renderer's noise, for tuning it.
    /// `RAYS_FIRE_LOOK=out.png cargo test --release look_at_the_flames -- --ignored`.
    #[test]
    #[ignore]
    fn look_at_the_flames() {
        let out = std::env::var("RAYS_FIRE_LOOK").unwrap();
        let panels: Vec<_> = [0., 0.1, 0.2, 0.3, 0.45, 0.6].iter().map(|&t| {
            let (_, n, soot, kelvin) = Fire { time: t, ..Fire::campfire() }.bake();
            (n, soot, kelvin)
        }).collect();
        draw(&panels, &out);
    }

    /// The plume of a fire from a scene file (`RAYS_FIRE_SCENE`, its first fire), from its
    /// state at its `time` (cached as the fire's is) on for `RAYS_FIRE_SECONDS` (1 s): by
    /// height, its width, centreline excess and rise against Heskestad's plume, and how much a
    /// probe on its axis wanders, for whether it puffs. `RAYS_FIRE_SUBGRID` sets the share of
    /// the mixing below the grid (`CombustionParams::subgrid`).
    /// The simulated fire of `RAYS_FIRE_SCENE` at its `time` (cached as the fire's is), level by
    /// level: the heat released, the soot's glow (relative), the hottest gas, the fastest rise and
    /// the fuel, for where the flames are and how they rise.
    #[test]
    #[ignore]
    fn profile_of_a_scene() {
        use crate::procedural::combustion::{soot_emission, Combustion, AMBIENT};
        let path = std::env::var("RAYS_FIRE_SCENE").unwrap();
        let doc: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let geometries = crate::scenefile::GeometryLibrary::new(doc["geometries"].as_object().cloned().unwrap_or_default());
        let o = doc["objects"].as_array().unwrap().iter().find(|o| o["type"] == "fire").unwrap();
        let fire = fire_in(o, &geometries);
        let p = fire.combustion();
        let mut sim = Combustion::cached(p.clone(), SETTLE + fire.time.max(0.), fire.cache.as_deref());
        let (nx, ny, nz) = p.size;
        let h = p.cell;
        // With `RAYS_FIRE_CONTINUE` (s), the state is carried on that long with the settings in
        // `RAYS_FIRE_PARAMS` changed, and the heights below which half and nine tenths of the
        // heat is released and of the soot's glow lies, averaged over the last half, printed.
        if let Ok(more) = std::env::var("RAYS_FIRE_CONTINUE") {
            let more: f64 = more.parse().unwrap();
            if let Ok(j) = std::env::var("RAYS_FIRE_PARAMS") {
                let o: serde_json::Value = serde_json::from_str(&j).unwrap();
                let q = &mut sim.params;
                let num = |k: &str, d: f64| o[k].as_f64().unwrap_or(d);
                (q.burn_rate, q.vorticity, q.subgrid, q.ignition) = (num("burn_rate", q.burn_rate), num("vorticity", q.vorticity), num("subgrid", q.subgrid), num("ignition", q.ignition));
                (q.stoichiometry, q.heat, q.buoyancy) = (num("stoichiometry", q.stoichiometry), num("heat", q.heat), num("buoyancy", q.buoyancy));
                (q.soot_formation, q.soot_oxidation) = (num("soot_formation", q.soot_formation), num("soot_oxidation", q.soot_oxidation));
                q.mixing_limited = o["mixing_limited"].as_bool().unwrap_or(q.mixing_limited);
                q.attached = o["attached"].as_bool().unwrap_or(q.attached);
                q.subgrid_temperature = o["subgrid_temperature"].as_bool().unwrap_or(q.subgrid_temperature);
                println!("changed: {}", j);
            }
            let start = sim.time;
            let (mut heat, mut glow) = (vec![0.; ny], vec![0.; ny]);
            let mut power = 0.;
            while sim.time < start + more - 1e-9 {
                sim.advance_to(sim.time + 0.05);
                if sim.time < start + 0.5 * more {
                    continue;
                }
                let q = sim.heat_release();
                for j in 0..ny {
                    heat[j] += (0..nx * nz).map(|m| q[m % nx + nx * (j + ny * (m / nx))] as f64).sum::<f64>();
                    glow[j] += (j * nx * nz..(j + 1) * nx * nz).map(|n| sim.soot.data[n].max(0.) * soot_emission(AMBIENT + sim.heat.data[n].max(0.))).sum::<f64>();
                }
                power += 1.;
            }
            let below = |v: &[f64], share: f64| {
                let total: f64 = v.iter().sum();
                let mut sum = 0.;
                (v.iter().position(|x| { sum += x; sum >= share * total }).unwrap_or(ny) as f64 + 0.5) * h
            };
            println!("heat {:.1} kW: half below {:.3} m, 0.9 below {:.3} m; glow half below {:.3} m, 0.9 below {:.3} m",
                heat.iter().sum::<f64>() * h * h * h / 1e3 / power, below(&heat, 0.5), below(&heat, 0.9), below(&glow, 0.5), below(&glow, 0.9));
        }
        // What the render's soot is, and the share of the heat it radiates.
        let scale = sim.params.burns.soot_volume;
        println!("the soot radiates {:.2} of the heat", sim.radiated_share());
        let cells = nx * ny * nz;
        let (mut weight, mut weighted_t, mut weighted_fv) = (0., 0., 0.);
        let mut peak: f64 = 0.;
        // At the soot's own temperature, its pockets' (`Combustion::soot_temperatures`), and
        // the cells' mean below.
        let hot = sim.soot_temperatures();
        let (mut held, mut mean_t) = (0., 0.);
        for n in 0..cells {
            let t = hot[n];
            let fv = sim.soot.data[n].max(0.) * scale;
            held += fv * soot_emission(t);
            mean_t += fv * soot_emission(t) * (AMBIENT + sim.heat.data[n].max(0.));
            let w = fv * soot_emission(t);
            weight += w;
            weighted_t += w * t;
            weighted_fv += w * fv;
            peak = peak.max(fv);
        }
        // The soot's optical depth across the flames at their brightest level.
        let thickest = (0..ny).map(|j| (0..nz).map(|k| (0..nx).map(|i| sim.soot.data[i + nx * (k + nz * j)].max(0.) * scale).sum::<f64>() * h * soot_absorption(1.)).fold(0., f64::max)).fold(0., f64::max);
        println!("soot: {:.3e} of volume per unit; peak {:.2} ppm, glow-weighted {:.2} ppm at {:.0} K (glow-weighted); thickest across {:.2}",
            scale, peak * 1e6, weighted_fv / weight.max(1e-300) * 1e6, weighted_t / weight.max(1e-300), thickest);
        println!("the glowing soot's cells average {:.0} K (glow-weighted)", mean_t / held.max(1e-300));
        // How sharp the flames' edges are: the soot's glow along x through its brightest cell,
        // and how many cells it takes to fall from 90% to 10% of its peak on either side.
        let glow_at = |n: usize| sim.soot.data[n].max(0.) * soot_emission(hot[n]);
        let brightest = (0..cells).max_by(|a, b| glow_at(*a).total_cmp(&glow_at(*b))).unwrap();
        let (j, k) = (brightest / (nx * nz), (brightest % (nx * nz)) / nx);
        let line: Vec<f64> = (0..nx).map(|i| glow_at(i + nx * (k + nz * j))).collect();
        let peak_i = brightest % nx;
        let top = line[peak_i];
        let fall = |step: i64| {
            let (mut i, mut at90, mut at10) = (peak_i as i64, None, None);
            while i >= 0 && (i as usize) < nx {
                let v = line[i as usize] / top;
                if at90.is_none() && v < 0.9 { at90 = Some(i); }
                if v < 0.1 { at10 = Some(i); break; }
                i += step;
            }
            match (at90, at10) { (Some(a), Some(b)) => (b - a).abs() as f64, _ => f64::NAN }
        };
        println!("glow across at {:.2} m: falls 90% to 10% over {} and {} cells; {}", (j as f64 + 0.5) * h, fall(-1), fall(1),
            line.iter().map(|v| format!("{:.2}", v / top)).collect::<Vec<_>>().join(" "));
        if std::env::var("RAYS_FIRE_CONTINUE").is_ok() {
            return;
        }
        let q = sim.heat_release();
        println!("{} x {} x {} cells of {:.2} cm, {:.1} kW", nx, ny, nz, 100. * h, q.iter().map(|q| *q as f64).sum::<f64>() * h * h * h / 1e3);
        println!("height m   heat kW   glow   hottest K   rise m/s   fuel");
        let slab = nx * nz;
        let glow_total: f64 = (0..nx * ny * nz).map(|n| sim.soot.data[n].max(0.) * soot_emission(AMBIENT + sim.heat.data[n].max(0.))).sum();
        for j in (0..ny).step_by(2) {
            let cells = j * slab..(j + 1) * slab;
            // The heat release is laid out as the render's grids are: x, then y, then z.
            let heat: f64 = (0..nx * nz).map(|m| q[m % nx + nx * (j + ny * (m / nx))] as f64).sum::<f64>() * h * h * h / 1e3;
            let glow: f64 = cells.clone().map(|n| sim.soot.data[n].max(0.) * soot_emission(AMBIENT + sim.heat.data[n].max(0.))).sum::<f64>() / glow_total;
            let hottest = cells.clone().map(|n| AMBIENT + sim.heat.data[n]).fold(0., f64::max);
            let rise = cells.clone().map(|n| sim.v.data[n]).fold(f64::MIN, f64::max);
            let fuel: f64 = cells.map(|n| sim.fuel.data[n].max(0.)).sum::<f64>() / slab as f64;
            println!("{:8.3} {:9.2} {:6.3} {:11.0} {:10.2} {:8.4}", (j as f64 + 0.5) * h, heat, glow, hottest, rise, fuel);
            if (j as f64) * h > 1.5 {
                break;
            }
        }
    }

    #[test]
    #[ignore]
    fn plume_of_a_scene() {
        use crate::procedural::combustion::Combustion;
        let path = std::env::var("RAYS_FIRE_SCENE").unwrap();
        let seconds: f64 = std::env::var("RAYS_FIRE_SECONDS").map_or(1., |s| s.parse().unwrap());
        let doc: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let geometries = crate::scenefile::GeometryLibrary::new(doc["geometries"].as_object().cloned().unwrap_or_default());
        let o = doc["objects"].as_array().unwrap().iter().find(|o| o["type"] == "fire").unwrap();
        let fire = fire_in(o, &geometries);
        let mut p = fire.combustion();
        if let Ok(s) = std::env::var("RAYS_FIRE_SUBGRID") {
            p.subgrid = s.parse().unwrap();
        }
        let mut sim = Combustion::cached(p.clone(), SETTLE + fire.time.max(0.), fire.cache.as_deref());
        let (nx, ny, nz) = p.size;
        let h = p.cell;
        println!("{} x {} x {} cells of {:.2} cm", nx, ny, nz, 100. * h);
        let heights: Vec<usize> = (1..8).map(|k| k * ny / 8).collect();
        let mut series = vec![vec![]; heights.len()];
        let mut sums = vec![(0., 0., 0., 0.); heights.len()];
        let mut power = vec![];
        let start = sim.time;
        let mut frames = 0.;
        while sim.time < start + seconds {
            sim.advance_to(sim.time + 0.01);
            frames += 1.;
            power.push(sim.heat_release().iter().map(|q| *q as f64).sum::<f64>() * h * h * h / 1e3);
            for (m, &j) in heights.iter().enumerate() {
                // Heat-weighted centre and rms radius, the hottest gas and the fastest rise.
                let (mut w, mut cx, mut cz, mut most, mut rise) = (0., 0., 0., 0f64, 0f64);
                for i in 0..nx {
                    for k in 0..nz {
                        let e = sim.heat.at(i, j, k).max(0.);
                        w += e;
                        cx += e * i as f64;
                        cz += e * k as f64;
                        most = most.max(e);
                        rise = rise.max(sim.v.at(i, j, k));
                    }
                }
                let (cx, cz) = (cx / w.max(1e-9), cz / w.max(1e-9));
                let mut r2 = 0.;
                for i in 0..nx {
                    for k in 0..nz {
                        r2 += sim.heat.at(i, j, k).max(0.) * ((i as f64 - cx).powi(2) + (k as f64 - cz).powi(2));
                    }
                }
                let s = &mut sums[m];
                s.0 += (r2 / w.max(1e-9)).sqrt() * h;
                s.1 += most;
                s.2 += rise;
                s.3 += ((cx - 0.5 * nx as f64).powi(2) + (cz - 0.5 * nz as f64).powi(2)).sqrt() * h;
                series[m].push((sim.v.at(nx / 2, j, nz / 2), sim.heat.at(nx / 2, j, nz / 2)));
            }
        }
        let q = power.iter().sum::<f64>() / frames;
        let qrms = (power.iter().map(|x| (x - q).powi(2)).sum::<f64>() / frames).sqrt();
        println!("heat released {:.1} kW, rms {:.1}", q, qrms);
        let b = sim.budget;
        let ls = |m: f64| m / b.seconds * 1e3;
        println!("fuel, l/s: injected {:.2}, burned {:.2}, sponged {:.2}, advection {:+.2}, entrained {:.2}",
            ls(b.fuel_injected), ls(b.fuel_burned), ls(b.fuel_sponged), ls(b.fuel_advected), ls(b.fuel_entrained));
        for (m, &j) in heights.iter().enumerate() {
            let s = sums[m];
            let z = (j as f64 + 0.5) * h;
            let v: Vec<f64> = series[m].iter().map(|s| s.0).collect();
            let mean = v.iter().sum::<f64>() / v.len() as f64;
            let rms = (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / v.len() as f64).sqrt();
            let e: Vec<f64> = series[m].iter().map(|s| s.1).collect();
            let em = e.iter().sum::<f64>() / e.len() as f64;
            let erms = (e.iter().map(|x| (x - em).powi(2)).sum::<f64>() / e.len() as f64).sqrt();
            let crossings = v.windows(2).filter(|w| (w[0] - mean) * (w[1] - mean) < 0.).count();
            println!("z {:.2} m: rms radius {:.3} m, hottest +{:.0} K, fastest {:.2} m/s, off axis {:.3} m; axis rise {:.2} rms {:.2}, excess {:.0} rms {:.0}, {} crossings",
                z, s.0 / frames, s.1 / frames, s.2 / frames, s.3 / frames, mean, rms, em, erms, crossings);
        }
    }
}
