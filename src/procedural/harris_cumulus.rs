//! Cumulus grown by simulating the air they form in, after M. J. Harris, W. V. Baxter III,
//! T. Scheuermann and A. Lastra, "Simulation of Cloud Dynamics on Graphics Hardware", Graphics
//! Hardware 2003: incompressible flow (J. Stam, "Stable Fluids", SIGGRAPH 1999) carrying heat,
//! water vapour and cloud water, with the thermodynamics of a cloud: buoyancy, condensation and
//! latent heat. (The same core, with fuller microphysics, drives T. Hädrich et al.,
//! "Stormscapes", SIGGRAPH 2020.)
//!
//! On a sunny day the ground heats the air above it unevenly. Warm bubbles (thermals) break
//! away and rise through the mixed boundary layer, cooling as they expand. Those that reach
//! the lifting condensation level saturate and condense: the cloud base, flat because the whole
//! layer shares one condensation level. Condensing releases latent heat, so the cloudy air
//! cools more slowly than its surroundings as it rises, stays buoyant and accelerates: the
//! cloud boils upwards in turrets until it reaches a stable layer (the inversion) or runs out
//! of heat. Its edges mix with the dry air around it and evaporate, which cools them, so they
//! sink; cut off from its thermal, the cloud evaporates away within some ten or twenty minutes.
//!
//! The model:
//!
//! * **Flow.** Boussinesq (incompressible, with density differences only in the buoyancy) on a
//!   staggered (MAC) grid, periodic across the ground and closed at the ground and the top.
//!   Advection is semi-Lagrangian with MacCormack's correction (Selle et al. 2008), so turrets
//!   keep their shape; vorticity confinement (Fedkiw, Stam and Jensen 2001) restores the swirls
//!   that the grid smooths away. The pressure projection is exact: an FFT across the ground
//!   and a tridiagonal solve up each column.
//! * **Thermodynamics.** Potential temperature θ, vapour and cloud water mixing ratios. Each
//!   step, cloud water and vapour are brought to saturation (Tetens' formula), with latent heat
//!   released or taken. Buoyancy is g (θ'/θ₀ + 0.61 q_v' - q_c): warm, moist air rises, the
//!   weight of cloud water drags.
//! * **The day.** The environment starts as a mixed layer of uniform θ and humidity, a
//!   conditionally unstable layer above it, an inversion that caps the cumulus, and stable air
//!   above. The ground adds heat and moisture, in patches that drift slowly over time (fields,
//!   woods, towns), and with a little noise to start convection. The top of the domain absorbs
//!   waves (a sponge layer).

use crate::na::{Vector2, Vector3};
use crate::noise::{worley_hash, PerlinNoise};
use rayon::prelude::*;
use rustfft::num_complex::Complex;

// The air's thermodynamics, shared with the weather's soundings (`weather::thermo`).
pub use crate::weather::thermo::{exner_of, ice_fraction, pressure_at, saturation_mixing_ratio, saturation_mixing_ratio_ice, GRAVITY};
use crate::weather::thermo::{CP, LF, LV, RD};
/// Kessler's autoconversion: cloud water beyond this (kg/kg) turns to rain at this rate (per
/// second), the rain falling straight out. Without it, cloud water piles up in the layer
/// beneath the inversion.
const RAIN_THRESHOLD: f64 = 1e-3;
const RAIN_RATE: f64 = 1e-3;
/// Kessler's accretion: rain collects cloud water at k qc qr^0.875 (per second).
const ACCRETION: f64 = 2.2;
/// Graupel's fall speed, as a fraction of rain's at the same content: rimed ice is light and
/// open, falling 2 to 3 m/s where rain falls 6 to 8.
const GRAUPEL_FALL: f64 = 0.4;
/// Rain's extinction per kg/kg, relative to cloud water's, in rendering: by 3 LWC / (2 ρ_w r)
/// for an effective radius of 0.5 mm against cloud droplets' 10 µm.
pub const RAIN_OPTICS: f64 = 0.02;
/// Smagorinsky's constant, C_s.
const SMAGORINSKY: f64 = 0.18;
/// Height (m) over which the surface layer's turbulent mixing fades.
const MIXING_DEPTH: f64 = 100.;
/// Density of air near the ground, kg/m³, for turning fluxes into rates.
const AIR_DENSITY: f64 = 1.15;

/// A quantity given at points (heights, or times), linear between them and constant beyond.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    pub at: Vec<f64>,
    pub values: Vec<f64>,
}

impl Profile {
    pub fn new(at: &[f64], values: &[f64]) -> Profile {
        assert!(at.len() == values.len() && !at.is_empty(), "a profile needs as many values as points");
        assert!(at.windows(2).all(|w| w[0] < w[1]), "a profile's points must increase");
        Profile { at: at.to_vec(), values: values.to_vec() }
    }

    pub fn constant(v: f64) -> Profile {
        Profile { at: vec![0.], values: vec![v] }
    }

    pub fn value(&self, x: f64) -> f64 {
        let n = self.at.len();
        if x <= self.at[0] {
            return self.values[0];
        }
        if x >= self.at[n - 1] {
            return self.values[n - 1];
        }
        let i = self.at.partition_point(|a| *a <= x) - 1;
        let t = (x - self.at[i]) / (self.at[i + 1] - self.at[i]);
        self.values[i] + (self.values[i + 1] - self.values[i]) * t
    }

    fn scaled(&self, at: f64, values: f64) -> Profile {
        Profile { at: self.at.iter().map(|a| a * at).collect(), values: self.values.iter().map(|v| v * values).collect() }
    }
}

/// The air at dawn: (liquid water) potential temperature and total water by height.
#[derive(Debug, Clone, PartialEq)]
pub struct Sounding {
    /// K, by height (m).
    pub theta: Profile,
    /// kg/kg, by height (m).
    pub water: Profile,
    /// Pa.
    pub surface_pressure: f64,
}

impl Sounding {
    /// The ARM Southern Great Plains case: a summer's day of fair-weather cumulus over land
    /// (Oklahoma, 21 June 1997), as set up for the intercomparison of A. R. Brown et al.,
    /// "Large-eddy simulation of the diurnal cycle of shallow cumulus convection over land",
    /// QJRMS 2002. The profiles are those of MicroHH's and DALES's `arm` cases.
    /// The ARM case's air at 09:30, four hours in, as it is when cumulus first form: the
    /// night's stable layer mixed out into a boundary layer 900 m deep (warmer and moister
    /// from the morning's heating and evaporation), with the dawn sounding above it. With
    /// `SimulationParams::start` at four hours, the day carries on from there.
    pub fn arm_mid_morning() -> Sounding {
        let z = [0., 900., 1000., 1300., 2500., 5500.];
        Sounding {
            theta: Profile::new(&z, &[304.5, 304.5, 305.6, 307.13, 314.0, 343.2]),
            water: Profile::new(&z, &[15.0, 15.0, 14.0, 13.50, 3.00, 3.00]).scaled(1., 1e-3),
            surface_pressure: 97000.,
        }
    }

    /// The analytic sounding of M. L. Weisman and J. B. Klemp, "The dependence of numerically
    /// simulated convective storms on vertical wind shear and buoyancy", Mon. Wea. Rev. 110,
    /// 1982, the standard case for simulating thunderstorms: θ rising as z^(5/4) from 300 K to
    /// 343 K at a 12 km tropopause, isothermal at 213 K above it; relative humidity falling
    /// from 1 to 0.25 there, with a well-mixed surface layer of `surface_water` (kg/kg; 14 g/kg
    /// in the paper, a CAPE of about 2200 J/kg).
    pub fn weisman_klemp(surface_water: f64) -> Sounding {
        let (theta0, theta_tr, z_tr, t_tr) = (300., 343., 12_000., 213.);
        let heights: Vec<f64> = (0..=40).map(|k| k as f64 * 500.).collect();
        let theta: Vec<f64> = heights.iter().map(|&z| if z <= z_tr {
            theta0 + (theta_tr - theta0) * (z / z_tr).powf(1.25)
        } else {
            theta_tr * (GRAVITY / (CP * t_tr) * (z - z_tr)).exp()
        }).collect();
        let surface_pressure = 1e5;
        let water: Vec<f64> = heights.iter().zip(&theta).map(|(&z, &th)| {
            let rh = if z <= z_tr { 1. - 0.75 * (z / z_tr).powf(1.25) } else { 0.25 };
            let p = pressure_at(z, surface_pressure);
            let q = rh * saturation_mixing_ratio(th * exner_of(p), p);
            q.min(surface_water)
        }).collect();
        Sounding { theta: Profile::new(&heights, &theta), water: Profile::new(&heights, &water), surface_pressure }
    }

    pub fn arm() -> Sounding {
        let z = [0., 50., 350., 650., 700., 1300., 2500., 5500.];
        Sounding {
            theta: Profile::new(&z, &[299.0, 301.5, 302.5, 303.53, 303.7, 307.13, 314.0, 343.2]),
            water: Profile::new(&z, &[15.20, 15.17, 14.98, 14.80, 14.70, 13.50, 3.00, 3.00]).scaled(1., 1e-3),
            surface_pressure: 97000.,
        }
    }
}

/// What drives the day: heat and moisture from the ground, and the slow tendencies of the
/// air mass (advection and radiation), by time.
#[derive(Debug, Clone, PartialEq)]
pub struct Forcing {
    /// Sensible and latent heat fluxes from the ground, W/m², by time (s).
    pub heat_flux: Profile,
    pub moisture_flux: Profile,
    /// Large-scale tendencies of θ (K/s) and total water (kg/kg/s), by time, applied in full
    /// up to `tendency_heights.0` and fading to nothing at `tendency_heights.1` (m).
    pub theta_tendency: Profile,
    pub water_tendency: Profile,
    pub tendency_heights: (f64, f64),
}

impl Forcing {
    /// The ARM case's day, from 05:30 local time: the ground's fluxes rise after dawn to a
    /// midday peak of 140 W/m² sensible and 500 W/m² latent (moist, green ground), and fall
    /// again in the evening.
    pub fn arm() -> Forcing {
        let hours = [0., 4., 6.5, 7.5, 10., 12.5, 14.5];
        let ls_hours = [0., 3., 6., 9., 12., 14.5];
        Forcing {
            heat_flux: Profile::new(&hours, &[-30., 90., 140., 140., 100., -10., -10.]).scaled(3600., 1.),
            moisture_flux: Profile::new(&hours, &[5., 250., 450., 500., 420., 180., 0.]).scaled(3600., 1.),
            // Advection plus radiation, K/h; advection of total water, g/kg/h.
            theta_tendency: Profile::new(&ls_hours, &[-0.125, 0., 0., -0.08, -0.16, -0.26]).scaled(3600., 1. / 3600.),
            water_tendency: Profile::new(&ls_hours, &[0.08, 0.02, -0.04, -0.10, -0.16, -0.30]).scaled(3600., 1e-3 / 3600.),
            tendency_heights: (1000., 5500.),
        }
    }

    /// Steady fluxes from the ground, and no large-scale tendencies.
    pub fn steady(heat: f64, moisture: f64) -> Forcing {
        Forcing {
            heat_flux: Profile::constant(heat),
            moisture_flux: Profile::constant(moisture),
            theta_tendency: Profile::constant(0.),
            water_tendency: Profile::constant(0.),
            tendency_heights: (1000., 5500.),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SimulationParams {
    /// Cells across (x), up (y) and along (z); x and z must be powers of two.
    pub size: (usize, usize, usize),
    /// Cell size, m.
    pub cell: f64,
    pub sounding: Sounding,
    pub forcing: Forcing,
    /// How much the ground's fluxes vary from place to place (0 to 1), how big the patches
    /// are (m), and how long (s) they take to change.
    pub patchiness: f64,
    pub patch_size: f64,
    pub patch_period: f64,
    /// Steady wind, m/s along x and z, carrying everything (the grid is periodic).
    pub wind: Vector2<f64>,
    /// Friction velocity (m/s), for the turbulence the wind stirs near the ground.
    pub friction_velocity: f64,
    /// Vorticity confinement strength, ε in f = ε h (N x ω). Small: it feeds the flow energy,
    /// and much above 0.01 drives it faster than the buoyancy does.
    pub vorticity: f64,
    /// The largest time step (s); smaller when the flow is fast.
    pub max_step: f64,
    pub seed: u64,
    /// The time of day (s since the forcing's start) at which the simulation begins.
    pub start: f64,
    /// How often (s) each set of the texture coordinates carried with the flow is renewed
    /// (`CloudSimulation::texture`), the two sets half a period apart.
    pub texture_period: f64,
    /// A patch of ground heating more strongly than the rest (a town, a dry field): its
    /// centre (m, across the grid from its corner), radius (m), and how much more it gives off
    /// at its middle (1 doubles the fluxes there), falling off as a Gaussian. It launches one
    /// thermal stronger than the others, and so one cloud, where it is: a hero cumulus.
    pub hot_spot: Option<(Vector2<f64>, f64, f64)>,
    /// A cloud to start from (`Bubble`), rather than waiting for the ground to raise one.
    pub bubble: Option<Bubble>,
    /// Ice: below freezing, condensate is mixed-phase (`ice_fraction`), saturation is over the
    /// mixture of water and ice, and condensing releases the latent heat of deposition in
    /// proportion. Deep convection needs it: freezing's extra heat drives the upper tower.
    pub ice: bool,
    /// Rain as a field of its own (Kessler's warm-rain scheme as in Klemp and Wilhelmson, "The
    /// simulation of three-dimensional convective storm dynamics", Journal of the Atmospheric
    /// Sciences 35, 1978): cloud water turns to rain (autoconversion) and rain sweeps up cloud
    /// (accretion); rain falls through the air at its terminal speed, weighing it down, and
    /// evaporates where the air is unsaturated, cooling it, which drives the storm's downdraught
    /// and the cold pool spreading from it. Below freezing it is graupel, falling slower and
    /// sublimating. Without it, rain leaves as it forms.
    pub rain: bool,
}

/// # A cloud to start from
///
/// As in studies of single clouds (the "warm bubble" that starts most simulations of moist
/// convection, eg. Weisman and Klemp's), a ball of air warmer than its surroundings by
/// `warmth` K at its middle and saturated with `supersaturation` to spare, falling off to the
/// sounding at `radius` (as cos²): its first step condenses the excess into cloud, whose
/// latent heat keeps it buoyant, and it rises and grows into a cumulus in minutes, where it is
/// put, without the hour of heating that raises clouds from a clear morning (and with it the
/// whole field of them).
#[derive(Debug, Clone, Copy)]
pub struct Bubble {
    /// Its middle: (x, height, z), m, across the grid from its corner.
    pub centre: Vector3<f64>,
    pub radius: f64,
    /// Its vertical semi-axis (m): a tall ellipsoid seeds a cloud's body, cloudy from its base
    /// up, where a ball rises as a lone thermal, a dome on a thin stem.
    pub height: f64,
    pub warmth: f64,
    pub supersaturation: f64,
}

impl Default for SimulationParams {
    /// The ARM case's day from 09:30, as its first cumulus form, at 100 m: 6.4 km square and
    /// 4.4 km deep. (From dawn, `Sounding::arm()` and `start` 0, the hours of morning convection
    /// let the grid's numerical diffusion smear out the dry air that caps the clouds.)
    fn default() -> SimulationParams {
        SimulationParams {
            size: (64, 44, 64),
            cell: 100.,
            sounding: Sounding::arm_mid_morning(),
            forcing: Forcing::arm(),
            patchiness: 0.3,
            patch_size: 1500.,
            patch_period: 1800.,
            wind: Vector2::new(10., 0.),
            friction_velocity: 0.4,
            vorticity: 0.01,
            max_step: 4.,
            seed: 0,
            start: 4. * 3600.,
            texture_period: 600.,
            hot_spot: None,
            bubble: None,
            ice: false,
            rain: false,
        }
    }
}

/// Values on a grid of `sx` x `sy` x `sz` points, `h` apart, the first at `offset` cells from
/// the origin; periodic in x and z, clamped in y. Stored in horizontal slabs (x fastest), so
/// each level is contiguous.
#[derive(Clone)]
pub struct Field {
    pub data: Vec<f64>,
    pub sx: usize,
    pub sy: usize,
    pub sz: usize,
    pub h: f64,
    pub offset: Vector3<f64>,
}

impl Field {
    pub fn new(sx: usize, sy: usize, sz: usize, h: f64, offset: Vector3<f64>) -> Field {
        Field { data: vec![0.; sx * sy * sz], sx, sy, sz, h, offset }
    }

    #[inline]
    pub fn idx(&self, i: usize, j: usize, k: usize) -> usize {
        i + self.sx * (k + self.sz * j)
    }

    #[inline]
    pub fn ijk(&self, n: usize) -> (usize, usize, usize) {
        (n % self.sx, n / (self.sx * self.sz), (n / self.sx) % self.sz)
    }

    #[inline]
    pub fn at(&self, i: usize, j: usize, k: usize) -> f64 {
        self.data[self.idx(i, j, k)]
    }

    pub fn position(&self, n: usize) -> Vector3<f64> {
        let (i, j, k) = self.ijk(n);
        (Vector3::new(i as f64, j as f64, k as f64) + self.offset) * self.h
    }

    /// Trilinear interpolation at `p`, with the smallest and largest of the values used.
    #[inline]
    pub fn sample_bounded(&self, p: &Vector3<f64>) -> (f64, f64, f64) {
        let g = p / self.h - self.offset;
        let (x0, z0) = (g.x.floor(), g.z.floor());
        let (fx, fz) = (g.x - x0, g.z - z0);
        let (x0, z0) = (x0 as i64, z0 as i64);
        let gy = g.y.clamp(0., (self.sy - 1) as f64);
        let y0 = (gy.floor() as usize).min(self.sy - 2);
        let fy = gy - y0 as f64;
        // The corners' columns and rows, wrapped once each.
        let (sx, sz) = (self.sx as i64, self.sz as i64);
        let (xa, xb) = (x0.rem_euclid(sx) as usize, (x0 + 1).rem_euclid(sx) as usize);
        let (za, zb) = (z0.rem_euclid(sz) as usize, (z0 + 1).rem_euclid(sz) as usize);
        let (ra, rb) = (self.sx * (za + self.sz * y0), self.sx * (zb + self.sz * y0));
        let up = self.sx * self.sz;
        let d = &self.data;
        let v = [d[xa + ra], d[xb + ra], d[xa + ra + up], d[xb + ra + up], d[xa + rb], d[xb + rb], d[xa + rb + up], d[xb + rb + up]];
        let lx = |a: f64, b: f64| a + (b - a) * fx;
        let (a, b) = (lx(v[0], v[1]), lx(v[2], v[3]));
        let (c0, d) = (lx(v[4], v[5]), lx(v[6], v[7]));
        let near = a + (b - a) * fy;
        let far = c0 + (d - c0) * fy;
        let lo = v.iter().cloned().fold(f64::MAX, f64::min);
        let hi = v.iter().cloned().fold(f64::MIN, f64::max);
        (near + (far - near) * fz, lo, hi)
    }

    #[inline]
    pub fn sample(&self, p: &Vector3<f64>) -> f64 {
        self.sample_bounded(p).0
    }

    /// Quadratic B-spline interpolation at `p` (as `volume::grid::Grid::smooth`): its
    /// gradient continuous, where trilinear interpolation's creases along every cell's faces
    /// show when the field is resampled finer and drawn close up. Wrapped across x and z,
    /// clamped up y, as `sample` is.
    pub fn sample_smooth(&self, p: &Vector3<f64>) -> f64 {
        let g = p / self.h - self.offset;
        let c = g.map(|v| v.round());
        let weights = |t: f64| [0.5 * (0.5 - t) * (0.5 - t), 0.75 - t * t, 0.5 * (0.5 + t) * (0.5 + t)];
        let (wx, wy, wz) = (weights(g.x - c.x), weights(g.y - c.y), weights(g.z - c.z));
        let (sx, sy, sz) = (self.sx as i64, self.sy as i64, self.sz as i64);
        let (x, y, z) = (c.x as i64 - 1, c.y as i64 - 1, c.z as i64 - 1);
        let mut sum = 0.;
        for (j, wy) in wy.iter().enumerate() {
            let jj = (y + j as i64).clamp(0, sy - 1) as usize;
            for (k, wz) in wz.iter().enumerate() {
                let row = self.sx * ((z + k as i64).rem_euclid(sz) as usize + self.sz * jj);
                let w = wy * wz;
                for (i, wx) in wx.iter().enumerate() {
                    sum += w * wx * self.data[row + (x + i as i64).rem_euclid(sx) as usize];
                }
            }
        }
        sum
    }
}

pub struct CloudSimulation {
    pub params: SimulationParams,
    pub time: f64,
    pub steps: u64,
    /// Velocities on the faces of the cells (x, y, z), perturbations from the steady wind.
    pub u: Field,
    pub v: Field,
    pub w: Field,
    /// Potential temperature (K), vapour and cloud water (kg/kg), at the cells' centres.
    pub theta: Field,
    pub vapour: Field,
    pub cloud: Field,
    /// Rain (or graupel, below freezing), kg/kg, at the cells' centres: zero without
    /// `SimulationParams::rain`.
    pub rain: Field,
    /// Texture coordinates carried with the flow, for detail finer than the grid that moves
    /// with the air (Kim, Thürey, James and Gross, "Wavelet Turbulence for Fluid Simulation",
    /// SIGGRAPH 2008, section 4): two sets, as displacements D = T - x from each cell's centre
    /// (x, y, z for each), so they wrap with the periodic grid. A coordinate stays with its air,
    /// DT/Dt = 0, so DD/Dt = -u. Each set is renewed (D = 0) every `texture_period`, before it
    /// is stretched beyond recognition, half a period after the other; `texture_weights` blends
    /// them, each fading out before it is renewed.
    pub texture: Vec<Field>,
    exner: Vec<f64>,
    pressure: Vec<f64>,
    patches: PerlinNoise,
}

impl CloudSimulation {
    pub fn new(params: SimulationParams) -> CloudSimulation {
        let (nx, ny, nz) = params.size;
        assert!(nx.is_power_of_two() && nz.is_power_of_two(), "harris_cumulus: the grid's x and z sizes must be powers of two");
        assert!(ny >= 4, "harris_cumulus: the grid needs at least 4 levels");
        let h = params.cell;
        let half = Vector3::new(0.5, 0.5, 0.5);
        let height = |j: usize| (j as f64 + 0.5) * h;
        let sounding = params.sounding.clone();
        let pressure: Vec<f64> = (0..ny).map(|j| pressure_at(height(j), sounding.surface_pressure)).collect();
        let seed = params.seed as u32;
        let patches = PerlinNoise::shuffled(params.seed.wrapping_mul(5).wrapping_add(3));
        let mut sim = CloudSimulation {
            params,
            time: 0.,
            steps: 0,
            u: Field::new(nx, ny, nz, h, Vector3::new(0., 0.5, 0.5)),
            v: Field::new(nx, ny + 1, nz, h, Vector3::new(0.5, 0., 0.5)),
            w: Field::new(nx, ny, nz, h, Vector3::new(0.5, 0.5, 0.)),
            theta: Field::new(nx, ny, nz, h, half),
            vapour: Field::new(nx, ny, nz, h, half),
            cloud: Field::new(nx, ny, nz, h, half),
            rain: Field::new(nx, ny, nz, h, half),
            texture: (0..6).map(|_| Field::new(nx, ny, nz, h, half)).collect(),
            exner: pressure.iter().map(|p| exner_of(*p)).collect(),
            pressure,
            patches,
        };
        // The sounding (unsaturated: its water all vapour), with faint random perturbations in
        // the lowest 200 m to start convection (0.1 K and 0.025 g/kg, as in the ARM case).
        for n in 0..sim.theta.data.len() {
            let (i, j, k) = sim.theta.ijk(n);
            let z = height(j);
            let jitter = |s: u32| if z < 200. { (worley_hash(i as u32, j as u32, k as u32, seed.wrapping_add(s)) - 0.5) * 2. } else { 0. };
            sim.theta.data[n] = sounding.theta.value(z) + 0.1 * jitter(0);
            sim.vapour.data[n] = sounding.water.value(z) + 2.5e-5 * jitter(1);
        }
        if let Some(b) = sim.params.bubble {
            for n in 0..sim.theta.data.len() {
                let d = sim.theta.position(n) - b.centre;
                let r = (Vector3::new(d.x / b.radius, d.y / b.height, d.z / b.radius)).norm();
                if r >= 1. {
                    continue;
                }
                let f = (std::f64::consts::FRAC_PI_2 * r).cos().powi(2);
                let j = sim.theta.ijk(n).1;
                sim.theta.data[n] += b.warmth * f;
                // Saturated, and then some, at its own (warmer) temperature.
                let saturated = saturation_mixing_ratio(sim.theta.data[n] * sim.exner[j], sim.pressure[j]) * (1. + b.supersaturation);
                sim.vapour.data[n] += (saturated - sim.vapour.data[n]).max(0.) * f;
            }
        }
        sim
    }

    /// The wind at `p`: the grid's velocities plus the steady wind.
    #[inline]
    fn velocity(&self, p: &Vector3<f64>) -> Vector3<f64> {
        Vector3::new(self.u.sample(p) + self.params.wind.x, self.v.sample(p), self.w.sample(p) + self.params.wind.y)
    }

    /// Where the air at `p` was `dt` ago (second-order Runge-Kutta).
    #[inline]
    fn trace(&self, p: &Vector3<f64>, dt: f64) -> Vector3<f64> {
        let mid = p - self.velocity(p) * (0.5 * dt);
        p - self.velocity(&mid) * dt
    }

    /// `f` carried along the flow for `dt`, by MacCormack's method: a semi-Lagrangian step
    /// forward, one back, and half the round trip's error corrected, clamped to the values
    /// the forward step interpolated between (so no new extremes). `walls` keeps the first and
    /// last levels at zero (the vertical velocity at the ground and the top).
    fn advect(&self, f: &Field, dt: f64, walls: bool) -> Field {
        let fixed = |g: &Field, n: usize| walls && { let j = g.ijk(n).1; j == 0 || j == g.sy - 1 };
        let mut forward = f.clone();
        let mut bounds = vec![(0., 0.); f.data.len()];
        forward.data.par_iter_mut().zip(bounds.par_iter_mut()).enumerate().for_each(|(n, (out, b))| {
            if fixed(f, n) {
                *out = 0.;
                *b = (0., 0.);
                return;
            }
            let (value, lo, hi) = f.sample_bounded(&self.trace(&f.position(n), dt));
            *out = value;
            *b = (lo, hi);
        });
        let mut result = forward.clone();
        result.data.par_iter_mut().enumerate().for_each(|(n, out)| {
            if fixed(f, n) {
                return;
            }
            let back = forward.sample(&self.trace(&f.position(n), -dt));
            let (lo, hi) = bounds[n];
            *out = (forward.data[n] + 0.5 * (f.data[n] - back)).clamp(lo, hi);
        });
        result
    }

    /// Heat and moisture from the ground into the lowest level, in patches.
    fn surface_fluxes(&mut self, dt: f64) {
        let p = &self.params;
        let (nx, _, nz) = p.size;
        let (heat_flux, moisture_flux) = (p.forcing.heat_flux.value(p.start + self.time), p.forcing.moisture_flux.value(p.start + self.time));
        let h = p.cell;
        let t = self.time / p.patch_period;
        let seed = (p.seed as u32).wrapping_add(self.steps as u32 * 7919);
        let heat = dt / (AIR_DENSITY * CP * h);
        let moisture = dt / (AIR_DENSITY * LV * h);
        let patches = &self.patches;
        let pattern = |i: usize, k: usize| {
            let (x, z) = ((i as f64 + 0.5) * h / p.patch_size, (k as f64 + 0.5) * h / p.patch_size);
            let n = crate::procedural::nubis_clouds::stretched(patches.fbm(x, t, z, 3, 0.5, 2.));
            // Mean 1; from 1 - patchiness to 1 + patchiness.
            (1. + p.patchiness * (n - 0.5) * 2.).max(0.)
        };
        let factors: Vec<f64> = (0..nx * nz).into_par_iter().map(|n| {
            let (i, k) = (n % nx, n / nx);
            let spot = p.hot_spot.map_or(1., |(centre, radius, boost)| {
                let x = Vector2::new((i as f64 + 0.5) * h, (k as f64 + 0.5) * h) - centre;
                1. + boost * (-(x.norm_squared() / (radius * radius))).exp()
            });
            spot * pattern(i, k) * (1. + (worley_hash(i as u32, k as u32, 0, seed) - 0.5) * 0.5)
        }).collect();
        for (n, f) in factors.iter().enumerate() {
            self.theta.data[n] += heat_flux * f * heat;
            self.vapour.data[n] = (self.vapour.data[n] + moisture_flux * f * moisture).max(0.);
        }
    }

    /// Turbulence too small for the grid, near the ground: wind over rough ground stirs the
    /// lowest air even when it is stable, as in the morning. Vertical eddy diffusion of heat
    /// and water with K = κ u* z, the surface layer's (κ von Kármán's constant, u* the friction
    /// velocity), fading with height over `MIXING_DEPTH`. Without it, the ground's moisture
    /// would collect in the lowest cell as fog.
    fn surface_mixing(&mut self, dt: f64) {
        let (nx, ny, nz) = self.params.size;
        let h = self.params.cell;
        let slab = nx * nz;
        let u_star = self.params.friction_velocity;
        // K at the face below level j.
        let k: Vec<f64> = (0..=ny).map(|j| {
            let z = j as f64 * h;
            0.4 * u_star * z * (-z / MIXING_DEPTH).exp()
        }).collect();
        let top = k.iter().rposition(|k| *k > 1e-3).unwrap_or(0).min(ny - 1);
        // Sub-steps for stability.
        let kmax = k.iter().cloned().fold(0., f64::max);
        let steps = ((kmax * dt / (h * h)) / 0.25).ceil().max(1.) as usize;
        let tau = dt / steps as f64 / (h * h);
        for f in [&mut self.theta, &mut self.vapour, &mut self.cloud] {
            for _ in 0..steps {
                let old: Vec<f64> = f.data[..(top + 2).min(ny) * slab].to_vec();
                f.data[..(top + 1) * slab].par_chunks_mut(slab).enumerate().for_each(|(j, level)| {
                    for n in 0..slab {
                        let c = old[j * slab + n];
                        let up = if j + 1 < ny { k[j + 1] * (old[(j + 1) * slab + n] - c) } else { 0. };
                        let down = if j > 0 { k[j] * (old[(j - 1) * slab + n] - c) } else { 0. };
                        level[n] = c + tau * (up + down);
                    }
                });
            }
        }
    }

    /// The air mass's slow changes, the same at every point of a level: advection from
    /// elsewhere and radiative cooling.
    fn large_scale(&mut self, dt: f64) {
        let f = &self.params.forcing;
        let t = self.params.start + self.time;
        let (dtheta, dwater) = (f.theta_tendency.value(t) * dt, f.water_tendency.value(t) * dt);
        if dtheta == 0. && dwater == 0. {
            return;
        }
        let (full, none) = f.tendency_heights;
        let (nx, _, nz) = self.params.size;
        let h = self.params.cell;
        let slab = nx * nz;
        self.theta.data.par_chunks_mut(slab).zip(self.vapour.data.par_chunks_mut(slab)).enumerate().for_each(|(j, (theta, vapour))| {
            let z = (j as f64 + 0.5) * h;
            let weight = 1. - ((z - full) / (none - full)).clamp(0., 1.);
            for n in 0..slab {
                theta[n] += dtheta * weight;
                vapour[n] = (vapour[n] + dwater * weight).max(0.);
            }
        });
    }

    /// Velocity gradients at the cells' centres, from the centred velocity: [d/dx, d/dy, d/dz]
    /// of (u, v, w).
    fn velocity_gradients(&self) -> Vec<[Vector3<f64>; 3]> {
        let (nx, ny, nz) = self.params.size;
        let h = self.params.cell;
        let centre = |i: i64, j: usize, k: i64| {
            let (i0, k0) = (i.rem_euclid(nx as i64) as usize, k.rem_euclid(nz as i64) as usize);
            let (i1, k1) = ((i0 + 1) % nx, (k0 + 1) % nz);
            Vector3::new(
                0.5 * (self.u.at(i0, j, k0) + self.u.at(i1, j, k0)),
                0.5 * (self.v.at(i0, j, k0) + self.v.at(i0, j + 1, k0)),
                0.5 * (self.w.at(i0, j, k0) + self.w.at(i0, j, k1)),
            )
        };
        (0..nx * ny * nz).into_par_iter().map(|n| {
            let (i, j, k) = ((n % nx) as i64, n / (nx * nz), ((n / nx) % nz) as i64);
            let (up, down) = ((j + 1).min(ny - 1), j.saturating_sub(1));
            [
                (centre(i + 1, j, k) - centre(i - 1, j, k)) / (2. * h),
                (centre(i, up, k) - centre(i, down, k)) / ((up - down) as f64 * h),
                (centre(i, j, k + 1) - centre(i, j, k - 1)) / (2. * h),
            ]
        }).collect()
    }

    /// Turbulence finer than the grid (Smagorinsky's model): an eddy viscosity
    /// ν = (C_s Δ)² |S|, from the strain rate |S| = √(2 S_ij S_ij), diffuses momentum, and heat
    /// and water (three times as fast: a turbulent Prandtl number of 1/3). It takes away the
    /// energy that would cascade to smaller eddies; without it the flow keeps all the work the
    /// buoyancy does, and over an hour runs several times too fast. In stable air it fades
    /// (Lilly's correction), as real turbulence does: otherwise it would diffuse the boundary
    /// layer's moisture up into the dry air above it.
    fn subgrid(&mut self, dt: f64) {
        let (nx, ny, nz) = self.params.size;
        let h = self.params.cell;
        let slab = nx * nz;
        let grads = self.velocity_gradients();
        // Stable for explicit diffusion: dt K / h² under 1/6 for the scalars' K = 3ν.
        let limit = h * h / (6. * 3. * dt);
        // The buoyancy frequency N², from θ above and below.
        let theta = &self.theta;
        let stability = |n: usize| {
            let j = n / slab;
            let (up, down) = ((j + 1).min(ny - 1), j.saturating_sub(1));
            let (a, b) = (theta.data[n % slab + up * slab], theta.data[n % slab + down * slab]);
            GRAVITY / theta.data[n] * (a - b) / ((up - down).max(1) as f64 * h)
        };
        let nu: Vec<f64> = grads.par_iter().enumerate().map(|(n, g)| {
            // g[a][b] = d u_b / d x_a.
            let mut s2 = 0.;
            for a in 0..3 {
                for b in 0..3 {
                    let sab = 0.5 * (g[a][b] + g[b][a]);
                    s2 += sab * sab;
                }
            }
            // Lilly's correction: stable air damps the turbulence, and above a Richardson
            // number Ri = N² / |S|² of the Prandtl number (1/3) there is none.
            let strain2 = 2. * s2;
            let damping = (1. - 3. * stability(n) / strain2.max(1e-12)).max(0.).sqrt();
            ((SMAGORINSKY * h).powi(2) * strain2.sqrt() * damping).min(limit)
        }).collect();
        let c = |i: usize, j: usize, k: usize| i + nx * (k + nz * j);
        let tau = dt / (h * h);
        // Momentum: ν (at the face) times the Laplacian; free slip at the ground and the top.
        let diffuse_velocity = |f: &Field, nu_face: &(dyn Fn(usize, usize, usize) -> f64 + Sync), vertical: bool| -> Vec<f64> {
            (0..f.data.len()).into_par_iter().map(|n| {
                let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
                let x = f.data[n];
                if vertical && (j == 0 || j == ny) {
                    return x;
                }
                let at = |i: usize, j: usize, k: usize| f.data[i + nx * (k + nz * j)];
                let (ip, im, kp, km) = ((i + 1) % nx, (i + nx - 1) % nx, (k + 1) % nz, (k + nz - 1) % nz);
                let (jp, jm) = ((j + 1).min(f.sy - 1), j.saturating_sub(1));
                let lap = at(ip, j, k) + at(im, j, k) + at(i, j, kp) + at(i, j, km) + at(i, jp, k) + at(i, jm, k) - 6. * x;
                x + tau * nu_face(i, j, k) * lap
            }).collect()
        };
        let nu_u = |i: usize, j: usize, k: usize| 0.5 * (nu[c((i + nx - 1) % nx, j, k)] + nu[c(i, j, k)]);
        let nu_w = |i: usize, j: usize, k: usize| 0.5 * (nu[c(i, j, (k + nz - 1) % nz)] + nu[c(i, j, k)]);
        let nu_v = |i: usize, j: usize, k: usize| 0.5 * (nu[c(i, j - 1, k)] + nu[c(i, j.min(ny - 1), k)]);
        let u = diffuse_velocity(&self.u, &nu_u, false);
        let w = diffuse_velocity(&self.w, &nu_w, false);
        let v = diffuse_velocity(&self.v, &nu_v, true);
        self.u.data = u;
        self.v.data = v;
        self.w.data = w;
        // Heat and water: fluxes between cells with K = 3ν at the face; none through the
        // ground or the top (the ground's own fluxes come in separately).
        for f in [&mut self.theta, &mut self.vapour, &mut self.cloud] {
            let old = f.data.clone();
            f.data.par_iter_mut().enumerate().for_each(|(n, x)| {
                let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
                let here = old[n];
                let mut change = 0.;
                let mut flux = |m: usize| change += 1.5 * (nu[n] + nu[m]) * (old[m] - here);
                flux(c((i + 1) % nx, j, k));
                flux(c((i + nx - 1) % nx, j, k));
                flux(c(i, j, (k + 1) % nz));
                flux(c(i, j, (k + nz - 1) % nz));
                if j + 1 < ny { flux(c(i, j + 1, k)); }
                if j > 0 { flux(c(i, j - 1, k)); }
                *x = here + tau * change;
            });
        }
    }

    /// Each level's mean of `f`.
    fn level_means(&self, f: &Field) -> Vec<f64> {
        let slab = f.sx * f.sz;
        f.data.par_chunks(slab).map(|c| c.iter().sum::<f64>() / slab as f64).collect()
    }

    /// Brings each cell to saturation: vapour beyond it condenses, cloud water in unsaturated
    /// air evaporates, and the latent heat goes into (or comes out of) θ. Then rain: cloud
    /// water beyond `RAIN_THRESHOLD` turns to rain at `RAIN_RATE` (Kessler's autoconversion)
    /// and falls out of the air.
    fn condense(&mut self, dt: f64) {
        let rain = 1. - (-RAIN_RATE * dt).exp();
        let (nx, _, nz) = self.params.size;
        let slab = nx * nz;
        let (exner, pressure) = (&self.exner, &self.pressure);
        let ice = self.params.ice;
        // With rain of its own, `precipitate` converts it.
        let keep = self.params.rain;
        self.theta.data.par_chunks_mut(slab)
            .zip(self.vapour.data.par_chunks_mut(slab))
            .zip(self.cloud.data.par_chunks_mut(slab))
            .enumerate()
            .for_each(|(j, ((theta, vapour), cloud))| {
                for n in 0..slab {
                    let (dv, dc, dth) = adjust_phase(theta[n], vapour[n], cloud[n], exner[j], pressure[j], ice);
                    vapour[n] += dv;
                    cloud[n] += dc;
                    theta[n] += dth;
                    if !keep && cloud[n] > RAIN_THRESHOLD {
                        cloud[n] -= (cloud[n] - RAIN_THRESHOLD) * rain;
                    }
                }
            });
    }

    /// Kessler's warm rain (`SimulationParams::rain`), per cell: autoconversion of cloud water
    /// beyond `RAIN_THRESHOLD` and accretion of it by rain; rain's evaporation in unsaturated air
    /// (Klemp and Wilhelmson 1978, eq. 2.14, ρ in kg/m³ and p in Pa),
    ///
    /// ```text
    /// E = (1 - q_v/q_vs) C (ρ q_r)^0.525 / (ρ (5.4e5 + 2.55e8 / (p q_vs))),   C = 1.6 + 124.9 (ρ q_r)^0.2046,
    /// ```
    ///
    /// its latent heat taken from θ (with that of fusion too, for graupel); then the fall, at
    /// V = 36.34 (ρ q_r)^0.1364 √(ρ₀/ρ) m/s (a fraction of that for graupel), by upwind fluxes
    /// between levels in as many substeps as keep each under a cell; what reaches the ground is
    /// gone.
    fn precipitate(&mut self, dt: f64) {
        let (nx, ny, nz) = self.params.size;
        let slab = nx * nz;
        let h = self.params.cell;
        let ice = self.params.ice;
        let rho = |j: usize, theta: f64| self.pressure[j] / (RD * theta * self.exner[j]);
        let rho0 = rho(0, self.params.sounding.theta.value(0.5 * h));
        let (exner, pressure) = (&self.exner, &self.pressure);
        // Conversions and evaporation.
        self.theta.data.par_chunks_mut(slab)
            .zip(self.vapour.data.par_chunks_mut(slab))
            .zip(self.cloud.data.par_chunks_mut(slab))
            .zip(self.rain.data.par_chunks_mut(slab))
            .enumerate()
            .for_each(|(j, (((theta, vapour), cloud), rain))| {
                for n in 0..slab {
                    let (qc, qr) = (cloud[n].max(0.), rain[n].max(0.));
                    let auto = RAIN_RATE * (qc - RAIN_THRESHOLD).max(0.);
                    let accrete = ACCRETION * qc * qr.powf(0.875);
                    let gained = ((auto + accrete) * dt).min(qc);
                    cloud[n] -= gained;
                    let mut qr = qr + gained;
                    let t = theta[n] * exner[j];
                    let p = pressure[j];
                    let qs = saturation_mixing_ratio(t, p);
                    if qr > 0. && vapour[n] < qs {
                        let r = p / (RD * t);
                        let rq = r * qr;
                        let c = 1.6 + 124.9 * rq.powf(0.2046);
                        let e = (1. - vapour[n] / qs) * c * rq.powf(0.525) / (r * (5.4e5 + 2.55e8 / (p * qs)));
                        let evaporated = (e * dt).min(qr).min(qs - vapour[n]);
                        let f = if ice { ice_fraction(t) } else { 0. };
                        qr -= evaporated;
                        vapour[n] += evaporated;
                        theta[n] -= (LV + f * LF) / (CP * exner[j]) * evaporated;
                    }
                    rain[n] = qr;
                }
            });
        // The fall: speeds per cell, then flux-form upwind steps downwards.
        let densities: Vec<f64> = (0..ny * slab).into_par_iter().map(|n| rho(n / slab, self.theta.data[n])).collect();
        let speeds: Vec<f64> = (0..ny * slab).into_par_iter().map(|n| {
            let r = densities[n];
            let q = self.rain.data[n];
            if q <= 0. { return 0.; }
            let v = 36.34 * (r * q).powf(0.1364) * (rho0 / r).sqrt();
            let f = if ice { ice_fraction(self.theta.data[n] * self.exner[n / slab]) } else { 0. };
            v * (1. - f + f * GRAUPEL_FALL)
        }).collect();
        let fastest = speeds.iter().cloned().fold(0., f64::max);
        let substeps = ((fastest * dt / (0.8 * h)).ceil() as usize).max(1);
        let tau = dt / substeps as f64;
        let rain = &mut self.rain.data;
        for _ in 0..substeps {
            // Mass flux (kg/m²/s) out of the bottom of each cell, into the one below.
            let flux: Vec<f64> = (0..ny * slab).map(|n| densities[n] * rain[n] * speeds[n]).collect();
            for n in 0..ny * slab {
                let j = n / slab;
                let from_above = if j + 1 < ny { flux[n + slab] } else { 0. };
                rain[n] = (rain[n] + tau * (from_above - flux[n]) / (densities[n] * h)).max(0.);
            }
        }
    }

    /// Buoyancy, vorticity confinement, and the sponge at the top.
    fn forces(&mut self, dt: f64) {
        let (nx, ny, nz) = self.params.size;
        let slab = nx * nz;
        let h = self.params.cell;
        // Buoyancy at the cells' centres, against each level's mean (a horizontally uniform
        // part would only be balanced by pressure).
        let (theta_mean, vapour_mean, cloud_mean) = (self.level_means(&self.theta), self.level_means(&self.vapour), self.level_means(&self.cloud));
        // Rain's weight drags the air down with the cloud water's.
        let rain_mean = if self.params.rain { self.level_means(&self.rain) } else { vec![0.; ny] };
        let buoyancy: Vec<f64> = (0..nx * ny * nz).into_par_iter().map(|n| {
            let j = n / slab;
            GRAVITY * ((self.theta.data[n] - theta_mean[j]) / theta_mean[j]
                + 0.608 * (self.vapour.data[n] - vapour_mean[j]) - (self.cloud.data[n] - cloud_mean[j])
                - (self.rain.data[n] - rain_mean[j]))
        }).collect();
        // Vorticity confinement: a force pushing along N x ω, N the direction in which the
        // vorticity's magnitude grows.
        let eps = self.params.vorticity;
        let confinement: Vec<Vector3<f64>> = if eps > 0. {
            // Only for its indexing.
            let c = Field::new(nx, 1, nz, h, Vector3::zeros());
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
            (0..nx * ny * nz).into_par_iter().map(|n| {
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
            }).collect()
        } else {
            vec![Vector3::zeros(); nx * ny * nz]
        };
        // Onto the faces.
        let centre_idx = |i: usize, j: usize, k: usize| i + nx * (k + nz * j);
        self.u.data.par_iter_mut().enumerate().for_each(|(n, u)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            let a = centre_idx((i + nx - 1) % nx, j, k);
            *u += dt * 0.5 * (confinement[a].x + confinement[centre_idx(i, j, k)].x);
        });
        self.w.data.par_iter_mut().enumerate().for_each(|(n, w)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            let a = centre_idx(i, j, (k + nz - 1) % nz);
            *w += dt * 0.5 * (confinement[a].z + confinement[centre_idx(i, j, k)].z);
        });
        self.v.data.par_iter_mut().enumerate().for_each(|(n, v)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            if j == 0 || j == ny {
                return;
            }
            let (a, b) = (centre_idx(i, j - 1, k), centre_idx(i, j, k));
            *v += dt * 0.5 * (buoyancy[a] + buoyancy[b] + confinement[a].y + confinement[b].y);
        });
        // The sponge: the top fifth relaxes towards each level's mean, faster further up.
        let start = (ny as f64 * 0.8) as usize;
        for j in start..ny {
            let s = (j - start + 1) as f64 / (ny - start) as f64;
            let keep = (-dt * s * s / 60.).exp();
            for n in j * slab..(j + 1) * slab {
                self.u.data[n] *= keep;
                self.w.data[n] *= keep;
                self.v.data[n + slab] *= keep;
                self.theta.data[n] = theta_mean[j] + (self.theta.data[n] - theta_mean[j]) * keep;
                self.vapour.data[n] = vapour_mean[j] + (self.vapour.data[n] - vapour_mean[j]) * keep;
                self.cloud.data[n] = cloud_mean[j] + (self.cloud.data[n] - cloud_mean[j]) * keep;
            }
        }
    }

    /// Makes the velocity divergence-free: subtracts the gradient of φ, where ∇²φ = ∇·u.
    /// Periodic in x and z, so in Fourier modes there; each mode's φ up the column then solves
    /// a tridiagonal system, with no flow through the ground or the top.
    pub fn project(&mut self) {
        let (nx, ny, nz) = self.params.size;
        let slab = nx * nz;
        let h = self.params.cell;
        let mut spectrum: Vec<Complex<f64>> = (0..nx * ny * nz).into_par_iter().map(|n| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            let du = self.u.at((i + 1) % nx, j, k) - self.u.at(i, j, k);
            let dv = self.v.at(i, j + 1, k) - self.v.at(i, j, k);
            let dw = self.w.at(i, j, (k + 1) % nz) - self.w.at(i, j, k);
            Complex::new((du + dv + dw) / h, 0.)
        }).collect();
        spectrum.par_chunks_mut(slab).for_each(|s| crate::glare::fft2d(s, nx, nz, false));
        // Up each column, mode by mode.
        let columns: Vec<Vec<Complex<f64>>> = (0..slab).into_par_iter().map(|m| {
            let (a, b) = (m % nx, m / nx);
            let lambda = (2. * (std::f64::consts::TAU * a as f64 / nx as f64).cos() - 2.
                + 2. * (std::f64::consts::TAU * b as f64 / nz as f64).cos() - 2.) / (h * h);
            let rhs: Vec<Complex<f64>> = (0..ny).map(|j| spectrum[j * slab + m]).collect();
            solve_column(&rhs, lambda, h)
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
            if j > 0 && j < ny {
                *v -= (phi(i, j, k) - phi(i, j - 1, k)) / h;
            }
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

    /// A step short enough that nothing crosses more than a cell.
    pub fn stable_step(&self) -> f64 {
        let fastest = |f: &Field| f.data.par_iter().map(|v| v.abs()).reduce(|| 0., f64::max);
        let speed = (fastest(&self.u) + self.params.wind.x.abs())
            .max(fastest(&self.v))
            .max(fastest(&self.w) + self.params.wind.y.abs());
        self.params.max_step.min(self.params.cell / speed.max(1e-9))
    }

    pub fn step(&mut self, dt: f64) {
        let u = self.advect(&self.u, dt, false);
        let v = self.advect(&self.v, dt, true);
        let w = self.advect(&self.w, dt, false);
        let theta = self.advect(&self.theta, dt, false);
        let vapour = self.advect(&self.vapour, dt, false);
        let cloud = self.advect(&self.cloud, dt, false);
        if self.params.rain {
            self.rain = self.advect(&self.rain, dt, false);
            self.rain.data.iter_mut().for_each(|q| *q = q.max(0.));
        }
        let texture = self.advect_texture(dt);
        (self.u, self.v, self.w, self.theta, self.vapour, self.cloud) = (u, v, w, theta, vapour, cloud);
        self.texture = texture;
        self.subgrid(dt);
        self.surface_fluxes(dt);
        self.surface_mixing(dt);
        self.large_scale(dt);
        self.condense(dt);
        if self.params.rain {
            self.precipitate(dt);
        }
        self.forces(dt);
        self.project();
        self.time += dt;
        self.steps += 1;
    }

    /// The texture coordinates' displacements carried along the flow for `dt` (DD/Dt = -u), each
    /// set renewed when its period comes round.
    fn advect_texture(&self, dt: f64) -> Vec<Field> {
        let period = self.params.texture_period;
        (0..6).map(|n| {
            let set = n / 3;
            let phase = 0.5 * set as f64;
            let cycle = |t: f64| (t / period + phase).floor();
            let mut f = self.advect(&self.texture[n], dt, false);
            if cycle(self.time + dt) > cycle(self.time) {
                f.data.iter_mut().for_each(|x| *x = 0.);
                return f;
            }
            let axis = n % 3;
            let positions: Vec<Vector3<f64>> = (0..f.data.len()).map(|m| f.position(m)).collect();
            f.data.par_iter_mut().zip(positions.par_iter()).for_each(|(x, p)| *x -= self.velocity(p)[axis] * dt);
            f
        }).collect()
    }

    /// The weights of the two texture sets now: each rises from 0 when it is renewed to 1 half
    /// a period later and falls back to 0 as it is renewed again; together they sum to 1.
    pub fn texture_weights(&self) -> (f64, f64) {
        let w = |phase: f64| {
            let x = self.time / self.params.texture_period + phase;
            1. - (2. * (x - x.floor()) - 1.).abs()
        };
        (w(0.), w(0.5))
    }

    /// The eddy viscosity of the turbulence too small for the grid, per cell (m²/s): Smagorinsky's,
    /// with Lilly's correction for stable air (as `subgrid` uses, before its limit for stability).
    pub fn eddy_viscosity(&self) -> Vec<f64> {
        let (nx, ny, nz) = self.params.size;
        let h = self.params.cell;
        let slab = nx * nz;
        let grads = self.velocity_gradients();
        let theta = &self.theta;
        let stability = |n: usize| {
            let j = n / slab;
            let (up, down) = ((j + 1).min(ny - 1), j.saturating_sub(1));
            let (a, b) = (theta.data[n % slab + up * slab], theta.data[n % slab + down * slab]);
            GRAVITY / theta.data[n] * (a - b) / ((up - down).max(1) as f64 * h)
        };
        grads.par_iter().enumerate().map(|(n, g)| {
            let mut s2 = 0.;
            for a in 0..3 {
                for b in 0..3 {
                    let sab = 0.5 * (g[a][b] + g[b][a]);
                    s2 += sab * sab;
                }
            }
            let strain2 = 2. * s2;
            let damping = (1. - 3. * stability(n) / strain2.max(1e-12)).max(0.).sqrt();
            (SMAGORINSKY * h).powi(2) * strain2.sqrt() * damping
        }).collect::<Vec<f64>>().into_iter().take(nx * ny * nz).collect()
    }

    /// Runs to `time`, reporting progress every simulated minute.
    pub fn advance_to(&mut self, time: f64, mut progress: impl FnMut(&CloudSimulation)) {
        let mut reported = (self.time / 60.).floor();
        while self.time < time - 1e-9 {
            let dt = self.stable_step().min(time - self.time);
            self.step(dt);
            if (self.time / 60.).floor() > reported {
                reported = (self.time / 60.).floor();
                progress(self);
            }
        }
    }

    /// Height of the lowest level at least 1% cloud (cloud water over 1e-5), if any (for
    /// tests and reports).
    pub fn cloud_base(&self) -> Option<f64> {
        let (nx, ny, nz) = self.params.size;
        let slab = nx * nz;
        (0..ny).find(|j| self.cloud.data[j * slab..(j + 1) * slab].iter().filter(|q| **q > 1e-5).count() * 100 >= slab)
            .map(|j| (j as f64 + 0.5) * self.params.cell)
    }

    /// Writes the state to `path` (raw little-endian floats after a short header).
    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        let mut bytes = Vec::with_capacity(8 * (2 + 6 * self.theta.data.len() + self.v.data.len()));
        bytes.extend_from_slice(&self.time.to_le_bytes());
        bytes.extend_from_slice(&self.steps.to_le_bytes());
        let rain = if self.params.rain { Some(&self.rain) } else { None };
        for f in [&self.u, &self.v, &self.w, &self.theta, &self.vapour, &self.cloud].into_iter().chain(self.texture.iter()).chain(rain) {
            for x in &f.data {
                bytes.extend_from_slice(&x.to_le_bytes());
            }
        }
        let tmp = path.with_extension("partial");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(tmp, path)
    }

    /// A simulation with `params`, its state read from `path`.
    pub fn load(params: SimulationParams, path: &std::path::Path) -> std::io::Result<CloudSimulation> {
        let mut sim = CloudSimulation::new(params);
        let bytes = std::fs::read(path)?;
        let fields = if sim.params.rain { 10 } else { 9 };
        let expected = 8 * (2 + sim.u.data.len() + sim.v.data.len() + sim.w.data.len() + fields * sim.theta.data.len());
        if bytes.len() != expected {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "wrong size"));
        }
        let mut words = bytes.chunks_exact(8).map(|c| <[u8; 8]>::try_from(c).unwrap());
        sim.time = f64::from_le_bytes(words.next().unwrap());
        sim.steps = u64::from_le_bytes(words.next().unwrap());
        let rain = if sim.params.rain { Some(&mut sim.rain) } else { None };
        for f in [&mut sim.u, &mut sim.v, &mut sim.w, &mut sim.theta, &mut sim.vapour, &mut sim.cloud].into_iter().chain(sim.texture.iter_mut()).chain(rain) {
            for x in f.data.iter_mut() {
                *x = f64::from_le_bytes(words.next().unwrap());
            }
        }
        Ok(sim)
    }

    /// The simulation at `time`, continuing from the latest state saved in `cache` (if given)
    /// for the same parameters at or before it, and saving the result there: so the frames
    /// of an animation, rendered in order, each simulate only from the one before. Keeps the
    /// two latest states.
    pub fn cached(params: SimulationParams, time: f64, cache: Option<&std::path::Path>) -> CloudSimulation {
        let report = |s: &CloudSimulation| eprintln!("  harris_cumulus: {:.0} of {:.0} s simulated{}", s.time, time,
            s.cloud_base().map_or(String::new(), |b| format!(", cloud base {:.0} m", b)));
        let Some(dir) = cache else {
            let mut sim = CloudSimulation::new(params);
            sim.advance_to(time, report);
            return sim;
        };
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        format!("{:?}", params).hash(&mut hasher);
        let prefix = format!("harris-{:016x}-", hasher.finish());
        let _ = std::fs::create_dir_all(dir);
        let mut saved: Vec<(u64, std::path::PathBuf)> = std::fs::read_dir(dir).into_iter().flatten().flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let ms = name.strip_prefix(&prefix)?.strip_suffix(".state")?.parse::<u64>().ok()?;
                Some((ms, e.path()))
            }).collect();
        saved.sort();
        let wanted = (time * 1000.).round() as u64;
        let mut sim = saved.iter().rev().filter(|(ms, _)| *ms <= wanted)
            .find_map(|(_, path)| CloudSimulation::load(params.clone(), path).ok())
            .unwrap_or_else(|| CloudSimulation::new(params.clone()));
        if sim.time < time - 1e-9 {
            sim.advance_to(time, report);
            let path = dir.join(format!("{}{:012}.state", prefix, wanted));
            if let Err(e) = sim.save(&path) {
                eprintln!("  harris_cumulus: couldn't cache the simulation in {}: {}", path.display(), e);
            }
            // Keep this one and the latest before it.
            let newest = saved.iter().map(|(ms, _)| *ms).filter(|ms| *ms != wanted).max();
            for (ms, p) in saved.iter() {
                if *ms != wanted && Some(*ms) != newest {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        sim
    }
}

/// The change in (vapour, cloud water, θ) that brings a cell to saturation: Newton's method on
/// the saturation curve, as condensing warms the air and raises it.
fn adjust(theta: f64, vapour: f64, cloud: f64, exner: f64, pressure: f64) -> (f64, f64, f64) {
    adjust_phase(theta, vapour, cloud, exner, pressure, false)
}

/// As `adjust`, with `ice` the mixed phase below freezing (`SimulationParams::ice`): the
/// saturation mixing ratio and latent heat are blended between water's and ice's by the ice
/// fraction at the cell's temperature before adjustment.
fn adjust_phase(theta: f64, vapour: f64, cloud: f64, exner: f64, pressure: f64, ice: bool) -> (f64, f64, f64) {
    let f = if ice { ice_fraction(theta * exner) } else { 0. };
    let latent = LV + f * LF;
    let saturation = |t: f64| if f > 0. {
        (1. - f) * saturation_mixing_ratio(t, pressure) + f * saturation_mixing_ratio_ice(t, pressure)
    } else {
        saturation_mixing_ratio(t, pressure)
    };
    let mut condensed = 0.;
    for _ in 0..3 {
        let t = (theta + latent / (CP * exner) * condensed) * exner;
        let qs = saturation(t);
        // d qs / dT, by a central difference.
        let slope = (saturation(t + 0.01) - saturation(t - 0.01)) / 0.02;
        condensed += (vapour - condensed - qs) / (1. + latent / CP * slope);
        // No more evaporates than there is cloud.
        condensed = condensed.max(-cloud);
    }
    (-condensed, condensed, latent / (CP * exner) * condensed)
}

/// Solves (φ[j-1] - 2φ[j] + φ[j+1]) / h² + λ φ[j] = d[j] up a column, with zero flux through
/// the ends (φ[-1] = φ[0], φ[n] = φ[n-1]); for λ = 0, where φ is only defined up to a
/// constant, with φ[0] = 0.
fn solve_column(d: &[Complex<f64>], lambda: f64, h: f64) -> Vec<Complex<f64>> {
    let n = d.len();
    let h2 = h * h;
    let off = 1. / h2;
    let diag = |j: usize| {
        let ends = if j == 0 || j == n - 1 { -1. } else { -2. };
        ends / h2 + lambda
    };
    let pinned = lambda.abs() < 1e-12 / h2;
    // Thomas' algorithm.
    let mut c = vec![0.; n];
    let mut r = vec![Complex::new(0., 0.); n];
    let (b0, c0, d0) = if pinned { (1., 0., Complex::new(0., 0.)) } else { (diag(0), off, d[0]) };
    c[0] = c0 / b0;
    r[0] = d0 / b0;
    for j in 1..n {
        let a = off;
        let cj = if j < n - 1 { off } else { 0. };
        let m = diag(j) - a * c[j - 1];
        c[j] = cj / m;
        r[j] = (d[j] - r[j - 1] * a) / m;
    }
    let mut x = vec![Complex::new(0., 0.); n];
    x[n - 1] = r[n - 1];
    for j in (0..n - 1).rev() {
        x[j] = r[j] - x[j + 1] * c[j];
    }
    x
}

/// The simulated clouds, for rendering: cloud water turned into extinction, with eroded detail
/// finer than the grid, and (with `repeat`) the periodic domain tiled across the sky.
pub struct HarrisCumulus {
    cloud: Vec<f32>,
    size: (usize, usize, usize),
    h: f64,
    /// Scene position of the grid's lowest corner.
    pub origin: Vector3<f64>,
    /// Extinction (per metre) per kg/kg of cloud water: 3 ρ_air / (2 ρ_water r) for droplets of
    /// effective radius r.
    pub extinction: f64,
    pub droplet_radius: f64,
    /// Detail: Worley noise `detail_size` across eats up to `erosion` x `edge` (kg/kg) of cloud
    /// water, so thin edges break into billows; it drifts by `drift` (the wind's travel).
    pub detail_size: f64,
    pub erosion: f64,
    pub edge: f64,
    pub drift: Vector3<f64>,
    /// Tile the domain across the sky, fading out `extent` from `center` over its outer `fade`.
    pub repeat: bool,
    pub center: Vector2<f64>,
    pub extent: f64,
    pub fade: f64,
    blocks: Vec<f32>,
    block_counts: (usize, usize, usize),
    max: f64,
    detail: std::sync::OnceLock<crate::procedural::nubis_clouds::WorleyTexture>,
    seed: u32,
    /// Turbulence finer than the grid (`turbulent`): its strength (0 for none), the octaves
    /// below the grid's scale, and per cell the two texture sets' displacements and the
    /// strength of the sub-grid turbulence (0 to 1), with the sets' weights now.
    pub turbulence: f64,
    pub octaves: usize,
    texture: Vec<[f32; 6]>,
    eddies: Vec<f32>,
    weights: (f64, f64),
    noise: PerlinNoise,
}

/// Cells along each side of a majorant block.
const BLOCK: usize = 4;

impl HarrisCumulus {
    /// The clouds of `sim`, the grid centred over `center` on the ground.
    pub fn new(sim: &CloudSimulation, droplet_radius: f64, center: Vector2<f64>) -> HarrisCumulus {
        HarrisCumulus::with_turbulence(sim, droplet_radius, center, 0.35, 3)
    }

    /// As `new`, with turbulence of `strength` over `octaves` finer than the grid (`turbulent`).
    pub fn with_turbulence(sim: &CloudSimulation, droplet_radius: f64, center: Vector2<f64>, strength: f64, octaves: usize) -> HarrisCumulus {
        let (nx, ny, nz) = sim.params.size;
        let h = sim.params.cell;
        // Rain, faint beside cloud for its large drops: shafts below the base.
        let cloud: Vec<f32> = sim.cloud.data.iter().zip(&sim.rain.data)
            .map(|(q, r)| (q.max(0.) + RAIN_OPTICS * r.max(0.)) as f32).collect();
        // The sub-grid turbulence's kinetic energy, k = (ν / (C_k Δ))² (Deardorff), from the
        // simulation's own eddy viscosity; as a strength, its velocity over that plus 0.5 m/s.
        let eddies: Vec<f32> = sim.eddy_viscosity().iter().map(|nu| {
            let speed = nu / (0.1 * h);
            (speed / (speed + 0.5)) as f32
        }).collect();
        let texture: Vec<[f32; 6]> = (0..cloud.len()).map(|n| {
            let mut t = [0f32; 6];
            for (a, f) in sim.texture.iter().enumerate() {
                t[a] = f.data[n] as f32;
            }
            t
        }).collect();
        // A point's density comes from up to this far off (`turbulent`): the blocks' bounds
        // reach that many cells beyond them.
        // Per set at most √3 (a noise vector) times the octaves' sizes, 2 - 2^(1 - octaves) cells; the
        // blend's rescaling adds up to √2.
        let reach = strength.max(0.) * (2. - 0.5f64.powi(octaves as i32 - 1)) * 3f64.sqrt() * 2f64.sqrt();
        let margin = 1 + reach.ceil() as i64;
        let counts = (nx.div_ceil(BLOCK), ny.div_ceil(BLOCK), nz.div_ceil(BLOCK));
        // Each block's largest value over the cells a point in it interpolates between: one
        // more on each side.
        let blocks = (0..counts.0 * counts.1 * counts.2).into_par_iter().map(|b| {
            let (bx, by, bz) = (b % counts.0, b / (counts.0 * counts.2), (b / counts.0) % counts.2);
            let mut m = 0f32;
            for j in (by * BLOCK) as i64 - margin..=((by + 1) * BLOCK) as i64 + margin - 1 {
                let j = j.clamp(0, ny as i64 - 1) as usize;
                for k in (bz * BLOCK) as i64 - margin..=((bz + 1) * BLOCK) as i64 + margin - 1 {
                    let k = k.rem_euclid(nz as i64) as usize;
                    for i in (bx * BLOCK) as i64 - margin..=((bx + 1) * BLOCK) as i64 + margin - 1 {
                        let i = i.rem_euclid(nx as i64) as usize;
                        m = m.max(cloud[i + nx * (k + nz * j)]);
                    }
                }
            }
            m
        }).collect();
        let max = cloud.iter().cloned().fold(0f32, f32::max) as f64;
        HarrisCumulus {
            cloud,
            size: (nx, ny, nz),
            h,
            origin: Vector3::new(center.x - nx as f64 * h / 2., 0., center.y - nz as f64 * h / 2.),
            extinction: 1.5 * 1.0 / (1000. * droplet_radius * 1e-6),
            droplet_radius,
            detail_size: 80.,
            erosion: 0.6,
            edge: 4e-4,
            drift: Vector3::new(sim.params.wind.x, 0., sim.params.wind.y) * sim.time,
            repeat: true,
            center,
            extent: 30_000.,
            fade: 0.3,
            blocks,
            block_counts: counts,
            max,
            detail: std::sync::OnceLock::new(),
            seed: sim.params.seed as u32,
            turbulence: strength.max(0.),
            octaves,
            texture,
            eddies,
            weights: sim.texture_weights(),
            noise: PerlinNoise::shuffled(sim.params.seed.wrapping_add(23)),
        }
    }

    /// Per-cell values at grid-local `l`, interpolated between cells' centres (periodic across
    /// the ground): `get(n)` of the cell numbered n.
    fn interpolate<const N: usize>(&self, l: &Vector3<f64>, get: impl Fn(usize) -> [f64; N]) -> [f64; N] {
        let (nx, ny, nz) = self.size;
        let g = l / self.h - Vector3::repeat(0.5);
        let (x0, z0) = (g.x.floor(), g.z.floor());
        let (fx, fz) = (g.x - x0, g.z - z0);
        let gy = g.y.clamp(0., (ny - 1) as f64);
        let y0 = (gy.floor() as usize).min(ny - 2);
        let fy = gy - y0 as f64;
        let (xa, za) = ((x0 as i64).rem_euclid(nx as i64) as usize, (z0 as i64).rem_euclid(nz as i64) as usize);
        let (xb, zb) = ((xa + 1) % nx, (za + 1) % nz);
        let mut out = [0.; N];
        for (i, wx) in [(xa, 1. - fx), (xb, fx)] {
            for (j, wy) in [(y0, 1. - fy), (y0 + 1, fy)] {
                for (k, wz) in [(za, 1. - fz), (zb, fz)] {
                    let v = get(i + nx * (k + nz * j));
                    for a in 0..N {
                        out[a] += v[a] * wx * wy * wz;
                    }
                }
            }
        }
        out
    }

    /// # Turbulence finer than the grid
    ///
    /// After Kim, Thürey, James and Gross, "Wavelet Turbulence for Fluid Simulation", SIGGRAPH
    /// 2008: the simulation resolves eddies down to its cells (100 m), not the billows of a
    /// cloud's edge. Below that, turbulence is synthesised: noise in `octaves` from the cell's
    /// size down, each half the last, displacing where the cloud water is looked up. By
    /// Kolmogorov's scaling an eddy of size ℓ moves its air about ℓ in its own turnover time,
    /// so each octave displaces by its size, times `turbulence`, times the local strength of
    /// the turbulence the grid can't resolve (from the simulation's eddy viscosity, so it acts
    /// where the air is churning: rising turrets, mixing edges, not the calm air or a cloud's
    /// still core). The noise is looked up at texture coordinates the simulation carried with
    /// the flow (`CloudSimulation::texture`), so the detail moves with the cloud and boils as it
    /// does rather than sliding through it; the two sets blended, as each is renewed in turn,
    /// rescaled so the blend keeps the noise's strength.
    fn turbulent(&self, l: &Vector3<f64>) -> Vector3<f64> {
        if self.turbulence <= 0. || self.octaves == 0 {
            return Vector3::zeros();
        }
        let [strength] = self.interpolate(l, |n| [self.eddies[n] as f64]);
        if strength < 1e-3 {
            return Vector3::zeros();
        }
        let d = self.interpolate(l, |n| self.texture[n].map(|x| x as f64));
        let (wa, wb) = self.weights;
        let norm = 1. / (wa * wa + wb * wb).sqrt().max(1e-6);
        let mut offset = Vector3::zeros();
        for (set, w) in [(0, wa), (1, wb)] {
            if w <= 0. {
                continue;
            }
            let t = l + Vector3::new(d[3 * set], d[3 * set + 1], d[3 * set + 2]);
            let mut size = self.h;
            for octave in 0..self.octaves {
                let q = t / size + Vector3::repeat(17.31 * (octave + 7 * set) as f64);
                let n = |o: f64| self.noise.noise(q.x + o, q.y - o, q.z + 0.5 * o);
                offset += Vector3::new(n(0.), n(31.7), n(73.1)) * (size * w);
                size *= 0.5;
            }
        }
        offset * (self.turbulence * strength * norm)
    }

    fn size_m(&self) -> Vector3<f64> {
        Vector3::new(self.size.0 as f64, self.size.1 as f64, self.size.2 as f64) * self.h
    }

    /// Cloud water (kg/kg) at grid-local `l`, interpolated between cells' centres.
    fn water(&self, l: &Vector3<f64>) -> f64 {
        let (nx, ny, nz) = self.size;
        let g = l / self.h - Vector3::repeat(0.5);
        let (x0, z0) = (g.x.floor(), g.z.floor());
        let (fx, fz) = (g.x - x0, g.z - z0);
        let gy = g.y.clamp(0., (ny - 1) as f64);
        let y0 = (gy.floor() as usize).min(ny - 2);
        let fy = gy - y0 as f64;
        let (xa, za) = ((x0 as i64).rem_euclid(nx as i64) as usize, (z0 as i64).rem_euclid(nz as i64) as usize);
        let (xb, zb) = ((xa + 1) % nx, (za + 1) % nz);
        let c = |i: usize, j: usize, k: usize| self.cloud[i + nx * (k + nz * j)] as f64;
        let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
        let level = |j: usize| lerp(lerp(c(xa, j, za), c(xb, j, za), fx), lerp(c(xa, j, zb), c(xb, j, zb), fx), fz);
        lerp(level(y0), level(y0 + 1), fy)
    }

    fn inside(&self, l: &Vector3<f64>) -> bool {
        let s = self.size_m();
        l.y > 0. && l.y < s.y && (self.repeat || (l.x >= 0. && l.x <= s.x && l.z >= 0. && l.z <= s.z))
    }

    fn fade_at(&self, p: &Vector3<f64>) -> f64 {
        if !self.repeat {
            return 1.;
        }
        let from_centre = (Vector2::new(p.x, p.z) - self.center).abs().max() / self.extent;
        crate::procedural::nubis_clouds::smoothstep(0., self.fade.max(1e-9), 1. - from_centre)
    }

    /// Cloud water after erosion, kg/kg.
    pub fn eroded(&self, p: &Vector3<f64>) -> f64 {
        let l = p - self.origin;
        if !self.inside(&l) {
            return 0.;
        }
        let q = self.water(&(l + self.turbulent(&l)));
        if q <= 0. {
            return 0.;
        }
        let d = if self.erosion > 0. {
            let cells = self.detail.get_or_init(|| crate::procedural::nubis_clouds::WorleyTexture::new(self.seed.wrapping_add(11)));
            crate::procedural::nubis_clouds::worley_fbm(cells, &((p - self.drift) / self.detail_size))
        } else {
            1.
        };
        (q - (1. - d) * self.erosion * self.edge).max(0.)
    }
}

impl crate::volume::DensityField for HarrisCumulus {
    fn density(&self, p: &Vector3<f64>) -> f64 {
        let fade = self.fade_at(p);
        if fade <= 0. {
            return 0.;
        }
        self.extinction * self.eroded(p) * fade
    }

    fn majorant(&self) -> f64 {
        self.extinction * self.max
    }

    /// The largest cloud water in the block of cells ahead, to its far side; nothing below
    /// the ground, above the grid or (without `repeat`) beside it, up to where the ray enters.
    fn majorant_from(&self, p: &Vector3<f64>, d: &Vector3<f64>) -> (f64, f64) {
        let s = self.size_m();
        let l = p - self.origin;
        // Classify by a point a centimetre along the ray, so one on a block's face counts as in
        // the block it is entering, even through the rounding of a planet's mapping.
        let ahead = l + d * 0.01;
        // Where the ray enters the slab (or box) of the grid, if it's outside.
        let lo = Vector3::new(if self.repeat { f64::NEG_INFINITY } else { 0. }, 0., if self.repeat { f64::NEG_INFINITY } else { 0. });
        let hi = Vector3::new(if self.repeat { f64::INFINITY } else { s.x }, s.y, if self.repeat { f64::INFINITY } else { s.z });
        if (0..3).any(|a| ahead[a] < lo[a] || ahead[a] > hi[a]) {
            // Clear until the ray (from just ahead) enters the grid, if it ever does.
            let (mut enter, mut leave) = (0f64, f64::INFINITY);
            for a in 0..3 {
                if d[a] == 0. {
                    if ahead[a] < lo[a] || ahead[a] > hi[a] {
                        return (0., f64::INFINITY);
                    }
                    continue;
                }
                let (t0, t1) = ((lo[a] - ahead[a]) / d[a], (hi[a] - ahead[a]) / d[a]);
                enter = enter.max(t0.min(t1));
                leave = leave.min(t0.max(t1));
            }
            return (0., if enter <= leave && leave > 0. { 0.01 + enter.max(0.) } else { f64::INFINITY });
        }
        let side = BLOCK as f64 * self.h;
        let (bx, by, bz) = ((ahead.x / side).floor(), (ahead.y / side).floor(), (ahead.z / side).floor());
        let exit = |a: usize, b: f64| {
            if d[a] > 0. { ((b + 1.) * side - l[a]) / d[a] } else if d[a] < 0. { (b * side - l[a]) / d[a] } else { f64::INFINITY }
        };
        let length = exit(0, bx).min(exit(1, by)).min(exit(2, bz)).max(0.);
        let (cx, cy, cz) = self.block_counts;
        let (i, j, k) = ((bx as i64).rem_euclid(cx as i64) as usize, (by as usize).min(cy - 1), (bz as i64).rem_euclid(cz as i64) as usize);
        (self.extinction * self.blocks[i + cx * (k + cz * j)] as f64, length)
    }

    fn particle_radius(&self, _p: &Vector3<f64>) -> Option<f64> {
        Some(self.droplet_radius)
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn test_a_smooth_sample_is_exact_for_a_plane_and_wraps() {
        let half = Vector3::new(0.5, 0.5, 0.5);
        let mut f = Field::new(8, 8, 8, 0.1, half);
        for n in 0..f.data.len() {
            let p = f.position(n);
            f.data[n] = 1. + 2. * p.y + 0.5 * (p.x * 2. * std::f64::consts::PI / 0.8).sin();
        }
        // Up y a quadratic B-spline reproduces a straight line, as trilinear interpolation does.
        let g = |p: Vector3<f64>| f.sample_smooth(&p);
        for y in [0.3, 0.37, 0.42, 0.5] {
            let p = Vector3::new(0.25, y, 0.33);
            let (a, b) = (g(p), g(p + Vector3::new(0., 0.1, 0.)));
            assert!((b - a - 0.2).abs() < 1e-9, "{} {}", a, b);
        }
        // Periodic across x: a point and its image a grid's width over agree.
        let p = Vector3::new(0.03, 0.4, 0.21);
        assert!((g(p) - g(p + Vector3::new(0.8, 0., 0.8))).abs() < 1e-12);
        // Never beyond the samples.
        let (lo, hi) = f.data.iter().fold((f64::MAX, f64::MIN), |(l, h), v| (l.min(*v), h.max(*v)));
        for i in 0..500 {
            let p = Vector3::new(i as f64 * 0.0137, (i as f64 * 0.0071) % 0.8, i as f64 * 0.0291);
            assert!((lo - 1e-12..=hi + 1e-12).contains(&g(p)));
        }
    }
    use super::*;

    fn small(size: (usize, usize, usize), cell: f64) -> SimulationParams {
        SimulationParams { size, cell, wind: Vector2::zeros(), vorticity: 0., friction_velocity: 0., ..SimulationParams::default() }
    }

    #[test]
    fn test_projection_removes_divergence() {
        let mut sim = CloudSimulation::new(small((16, 12, 8), 50.));
        for (n, x) in sim.u.data.iter_mut().enumerate() { *x = worley_hash(n as u32, 1, 2, 3) - 0.5; }
        for (n, x) in sim.w.data.iter_mut().enumerate() { *x = worley_hash(n as u32, 4, 5, 6) - 0.5; }
        let ny = 12;
        for (n, x) in sim.v.data.iter_mut().enumerate() {
            let j = n / (16 * 8);
            *x = if j == 0 || j == ny { 0. } else { worley_hash(n as u32, 7, 8, 9) - 0.5 };
        }
        assert!(sim.divergence().iter().any(|d| d.abs() > 1e-3));
        sim.project();
        let worst = sim.divergence().iter().fold(0f64, |m, d| m.max(d.abs()));
        assert!(worst < 1e-10, "{}", worst);
        // Projecting again changes nothing.
        let before = sim.u.data.clone();
        sim.project();
        assert!(sim.u.data.iter().zip(&before).all(|(a, b)| (a - b).abs() < 1e-10));
    }

    #[test]
    fn test_steady_wind_carries_a_blob() {
        let mut p = small((32, 4, 16), 10.);
        p.wind = Vector2::new(5., 0.);
        p.forcing = Forcing::steady(0., 0.);
        let mut sim = CloudSimulation::new(p);
        for x in sim.cloud.data.iter_mut() { *x = 0.; }
        let (i0, k0) = (8, 8);
        for j in 0..4 { let n = sim.cloud.idx(i0, j, k0); sim.cloud.data[n] = 1e-3; }
        let centroid = |s: &CloudSimulation| {
            let (mut m, mut x) = (0., 0.);
            for n in 0..s.cloud.data.len() {
                let q = s.cloud.data[n];
                m += q;
                x += q * s.cloud.position(n).x;
            }
            x / m
        };
        let before = centroid(&sim);
        let cloud = sim.advect(&sim.cloud, 4., false);
        sim.cloud = cloud;
        assert!((centroid(&sim) - before - 20.).abs() < 1., "{} -> {}", before, centroid(&sim));
        // Nothing new: no negative cloud, no more than there was.
        assert!(sim.cloud.data.iter().all(|q| *q >= 0. && *q <= 1e-3 + 1e-12));
    }

    #[test]
    fn test_condensation_conserves_water_and_energy() {
        let p = pressure_at(1500., 1e5);
        let exner = exner_of(p);
        for (theta, vapour, cloud) in [(300., 0.02, 0.), (300., 0.005, 1e-3), (295., 0.013, 2e-4)] {
            let (dv, dc, dth) = adjust(theta, vapour, cloud, exner, p);
            // Total water is kept, and so is the liquid-water potential temperature.
            assert!((dv + dc).abs() < 1e-15);
            assert!((dth - LV / (CP * exner) * dc).abs() < 1e-12);
            let (v, c, th) = (vapour + dv, cloud + dc, theta + dth);
            assert!(c >= 0.);
            let qs = saturation_mixing_ratio(th * exner, p);
            if c > 1e-9 {
                // Saturated, to within the Newton step's error.
                assert!((v - qs).abs() < 1e-4 * qs, "{} vs {}", v, qs);
            } else {
                assert!(v <= qs * 1.0001);
            }
        }
    }

    #[test]
    fn test_mixed_phase_adjustment() {
        // At -20 °C, saturation over the mixture lies between water's and ice's, and freezing
        // adds latent heat: a cell made supersaturated by the same amount warms more with ice.
        let z = 7000.;
        let p = pressure_at(z, 1e5);
        let exner = exner_of(p);
        let t = 253.15;
        let theta = t / exner;
        let (qw, qi) = (saturation_mixing_ratio(t, p), saturation_mixing_ratio_ice(t, p));
        assert!(qi < qw && (ice_fraction(t) - 0.5).abs() < 0.03);
        let vapour = 1.2 * qw;
        let (_, dc_w, dth_w) = adjust_phase(theta, vapour, 0., exner, p, false);
        let (dv, dc_i, dth_i) = adjust_phase(theta, vapour, 0., exner, p, true);
        assert!((dv + dc_i).abs() < 1e-15);
        assert!(dc_i > dc_w && dth_i > dth_w);
        // Above freezing nothing changes.
        let p2 = pressure_at(500., 1e5);
        let th2 = 295. / exner_of(p2);
        assert_eq!(adjust_phase(th2, 0.02, 0., exner_of(p2), p2, true), adjust(th2, 0.02, 0., exner_of(p2), p2));
    }

    #[test]
    fn test_weisman_klemp_sounding() {
        let s = Sounding::weisman_klemp(0.014);
        assert!((s.theta.value(0.) - 300.).abs() < 1e-9 && (s.theta.value(12_000.) - 343.).abs() < 1e-9);
        // Moist below, capped at the surface layer's mixing ratio; dry aloft.
        assert!((s.water.value(0.) - 0.014).abs() < 1e-9);
        assert!(s.water.value(8000.) < 1e-3);
    }

    #[test]
    fn test_arm_sounding_and_forcing() {
        let a = Sounding::arm();
        assert_eq!(a.theta.value(1300.), 307.13);
        assert!((a.water.value(1900.) - 8.25e-3).abs() < 1e-12);
        assert_eq!(a.water.value(9000.), 3e-3);
        // Unsaturated everywhere at dawn, nearly so near the ground.
        let rh = |z: f64| {
            let p = pressure_at(z, a.surface_pressure);
            a.water.value(z) / saturation_mixing_ratio(a.theta.value(z) * exner_of(p), p)
        };
        assert!((0.75..0.95).contains(&rh(0.)), "{}", rh(0.));
        for z in (0..50).map(|k| k as f64 * 100.) {
            assert!(rh(z) < 1., "{}: {}", z, rh(z));
        }
        // The day's fluxes peak at midday (seven hours in).
        let f = Forcing::arm();
        assert_eq!(f.moisture_flux.value(7.5 * 3600.), 500.);
        assert!((f.heat_flux.value(2. * 3600.) - 30.).abs() < 1e-9);
    }

    #[test]
    fn test_a_seeded_cloud_forms_and_rises() {
        // A saturated warm bubble in conditionally unstable air: cloud at once, rising.
        let mut p = small((16, 40, 16), 50.);
        p.forcing = Forcing::steady(0., 0.);
        let z = [0., 600., 3000.];
        p.sounding = Sounding { theta: Profile::new(&z, &[300., 300., 307.]), water: Profile::new(&z, &[0.016, 0.015, 0.006]), surface_pressure: 1e5 };
        p.bubble = Some(Bubble { centre: Vector3::new(400., 900., 400.), radius: 300., height: 300., warmth: 1.5, supersaturation: 0.05 });
        let mut sim = CloudSimulation::new(p);
        let top = |s: &CloudSimulation| (0..s.cloud.data.len()).filter(|n| s.cloud.data[*n] > 1e-5)
            .map(|n| s.cloud.position(n).y).fold(0., f64::max);
        sim.advance_to(10., |_| {});
        let early = top(&sim);
        assert!(early > 800., "no cloud from the bubble: top {}", early);
        sim.advance_to(300., |_| {});
        assert!(top(&sim) > early + 200., "the cloud didn't rise: {} -> {}", early, top(&sim));
    }

    /// A still column of horizontally uniform air with rain in it, for the rain alone.
    fn rainy(water: f64) -> CloudSimulation {
        let mut p = small((4, 30, 4), 100.);
        p.forcing = Forcing::steady(0., 0.);
        p.rain = true;
        p.sounding = Sounding { theta: Profile::constant(300.), water: Profile::constant(water), surface_pressure: 1e5 };
        let mut sim = CloudSimulation::new(p);
        for n in 0..sim.rain.data.len() {
            let j = sim.rain.ijk(n).1;
            sim.vapour.data[n] = water;
            sim.theta.data[n] = 300.;
            if (20..24).contains(&j) {
                sim.rain.data[n] = 2e-3;
            }
        }
        sim
    }

    #[test]
    fn test_rain_falls_and_cools_the_air_it_evaporates_in() {
        let mut sim = rainy(2e-3);
        let slab = 16;
        let column = |s: &CloudSimulation| (0..30).map(|j| s.rain.data[j * slab]).collect::<Vec<f64>>();
        let centre = |c: &[f64]| c.iter().enumerate().map(|(j, q)| j as f64 * q).sum::<f64>() / c.iter().sum::<f64>();
        let (start, water0) = (centre(&column(&sim)), sim.rain.data[20 * slab]);
        let energy = |s: &CloudSimulation| (0..30).map(|j| {
            let n = j * slab;
            CP * s.theta.data[n] * s.exner[j] + LV * s.vapour.data[n]
        }).collect::<Vec<f64>>();
        let e0 = energy(&sim);
        for _ in 0..30 {
            sim.precipitate(10.);
        }
        // Fallen several hundred metres in five minutes (at several m/s).
        let c = column(&sim);
        assert!(centre(&c) < start - 5., "{} -> {}", start, centre(&c));
        // Some evaporated into the dry air, cooling it, with the latent heat conserved.
        let below = 12 * slab;
        assert!(sim.vapour.data[below] > 2e-3 + 1e-6, "{}", sim.vapour.data[below]);
        assert!(sim.theta.data[below] < 300. - 0.01, "{}", sim.theta.data[below]);
        for (a, b) in e0.iter().zip(energy(&sim)) {
            assert!((a - b).abs() < 1e-6 * a, "{} vs {}", a, b);
        }
        assert!(water0 > 0.);
        assert!(sim.rain.data.iter().all(|q| *q >= 0.));
    }

    #[test]
    fn test_cloud_water_turns_to_rain() {
        let mut sim = rainy(0.);
        // Saturated air (no evaporation), with cloud beyond the threshold and no rain yet.
        for n in 0..sim.rain.data.len() {
            let j = sim.rain.ijk(n).1;
            sim.rain.data[n] = 0.;
            sim.vapour.data[n] = saturation_mixing_ratio(300. * sim.exner[j], sim.pressure[j]);
            sim.cloud.data[n] = if j == 20 { 3e-3 } else { 0. };
        }
        let n = 20 * 16;
        sim.precipitate(1.);
        let first = sim.rain.data[n] + sim.rain.data[n - 16];
        assert!(first > 1e-7, "{}", first);
        // Once there is rain it sweeps up cloud faster than autoconversion alone.
        let before = sim.cloud.data[n];
        sim.precipitate(10.);
        let swept = before - sim.cloud.data[n];
        assert!(swept > 10. * RAIN_RATE * (before - RAIN_THRESHOLD), "{}", swept);
    }

    #[test]
    fn test_rain_survives_saving() {
        let sim = rainy(2e-3);
        let path = std::env::temp_dir().join(format!("rays-rain-{}.state", std::process::id()));
        sim.save(&path).unwrap();
        let back = CloudSimulation::load(sim.params.clone(), &path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(back.rain.data, sim.rain.data);
    }

    #[test]
    fn test_warm_bubble_rises() {
        // In neutral, dry air.
        let mut p = small((16, 24, 16), 50.);
        p.forcing = Forcing::steady(0., 0.);
        p.sounding = Sounding { theta: Profile::constant(300.), water: Profile::constant(1e-3), surface_pressure: 1e5 };
        let mut sim = CloudSimulation::new(p);
        let start_theta = sim.level_means(&sim.theta);
        let height = |s: &CloudSimulation| {
            let (mut m, mut y) = (0., 0.);
            for n in 0..s.theta.data.len() {
                let j = n / (16 * 16);
                let excess = (s.theta.data[n] - start_theta[j] - 0.1).max(0.);
                m += excess;
                y += excess * s.theta.position(n).y;
            }
            y / m
        };
        for n in 0..sim.theta.data.len() {
            let pos = sim.theta.position(n);
            if (pos - Vector3::new(400., 300., 400.)).norm() < 150. {
                sim.theta.data[n] += 2.;
            }
        }
        let start = height(&sim);
        sim.advance_to(120., |_| {});
        assert!(height(&sim) > start + 150., "{} -> {}", start, height(&sim));
    }

    #[test]
    fn test_field_majorant_bounds_density() {
        use crate::volume::DensityField;
        let mut sim = CloudSimulation::new(small((16, 12, 16), 50.));
        for (n, q) in sim.cloud.data.iter_mut().enumerate() {
            *q = (worley_hash(n as u32, 0, 0, 1) - 0.7).max(0.) * 3e-3;
        }
        for repeat in [true, false] {
            let mut f = HarrisCumulus::new(&sim, 10., Vector2::new(100., -50.));
            f.repeat = repeat;
            let mut rng = crate::geometry::Pcg32::new(4, 0);
            let mut u = || rng.next_f64();
            for _ in 0..2000 {
                let p = Vector3::new(u() * 3000. - 1500., u() * 1000. - 200., u() * 3000. - 1500.);
                let d = Vector3::new(u() - 0.5, u() - 0.5, u() - 0.5).normalize();
                let (m, len) = f.majorant_from(&p, &d);
                assert!(len > 0., "{} {}", p, d);
                for k in 0..20 {
                    let t = len.min(2000.) * (k as f64 + 0.5) / 20.;
                    assert!(f.density(&(p + d * t)) <= m * (1. + 1e-6), "{} along {} at {}", p, d, t);
                }
            }
            // Cloud water becomes extinction: 10 µm droplets, 1 g/kg, 0.15 per metre.
            assert!((f.extinction * 1e-3 - 0.15).abs() < 1e-9);
        }
    }

    #[test]
    fn test_texture_coordinates_ride_the_wind() {
        // In a steady wind and still air, each set's displacement is minus the wind's travel
        // since it was last renewed; the weights sum to one, and each is zero as it renews.
        let mut p = small((16, 6, 16), 50.);
        p.wind = Vector2::new(4., -2.);
        p.forcing = Forcing::steady(0., 0.);
        p.texture_period = 100.;
        let mut sim = CloudSimulation::new(p);
        for _ in 0..30 {
            let t0 = sim.time;
            sim.texture = sim.advect_texture(2.5);
            sim.time += 2.5;
            let (wa, wb) = sim.texture_weights();
            assert!((wa + wb - 1.).abs() < 1e-9);
            for set in 0..2 {
                let phase = 0.5 * set as f64;
                // Time since this set was renewed.
                let since = ((sim.time / 100. + phase).fract() * 100.).min(sim.time);
                let n = sim.cloud.idx(5, 3, 9);
                let (dx, dz) = (sim.texture[3 * set].data[n], sim.texture[3 * set + 2].data[n]);
                assert!((dx + 4. * since).abs() < 1e-6 && (dz - 2. * since).abs() < 1e-6, "set {} at {} (from {}): {} {}", set, sim.time, t0, dx, dz);
            }
        }
    }

    #[test]
    fn test_turbulence_stays_within_the_majorant() {
        // Churning air (random velocities), so the sub-grid turbulence is strong, and a strong
        // setting: the density, looked up displaced, stays under the blocks' bounds.
        use crate::volume::DensityField;
        let mut sim = CloudSimulation::new(small((16, 12, 16), 50.));
        for (n, q) in sim.cloud.data.iter_mut().enumerate() {
            *q = (worley_hash(n as u32, 0, 0, 1) - 0.8).max(0.) * 3e-3;
        }
        for (n, x) in sim.u.data.iter_mut().enumerate() { *x = (worley_hash(n as u32, 9, 2, 3) - 0.5) * 8.; }
        for (n, x) in sim.w.data.iter_mut().enumerate() { *x = (worley_hash(n as u32, 4, 9, 6) - 0.5) * 8.; }
        sim.texture = sim.advect_texture(5.);
        sim.time = 37.;
        let f = HarrisCumulus::with_turbulence(&sim, 10., Vector2::zeros(), 1., 3);
        let moved = (0..500).filter(|k| {
            let l = Vector3::new(*k as f64 * 13.1 % 800., 300., *k as f64 * 7.7 % 800.);
            f.turbulent(&l).norm() > 5.
        }).count();
        assert!(moved > 200, "the turbulence barely acts: {}", moved);
        let mut rng = crate::geometry::Pcg32::new(5, 0);
        let mut u = || rng.next_f64();
        for _ in 0..2000 {
            let p = Vector3::new(u() * 2000. - 1000., u() * 700. - 50., u() * 2000. - 1000.);
            let d = Vector3::new(u() - 0.5, u() - 0.5, u() - 0.5).normalize();
            let (m, len) = f.majorant_from(&p, &d);
            for k in 0..20 {
                let t = len.min(1000.) * (k as f64 + 0.5) / 20.;
                assert!(f.density(&(p + d * t)) <= m * (1. + 1e-6), "{} along {} at {}", p, d, t);
            }
        }
    }

    #[test]
    fn test_curved_tracking_makes_progress() {
        // Stepping by the majorant's lengths through the clouds curved over a planet, as delta
        // tracking does, must get across: block faces and the grid's top, after the round trip
        // through the planet's mapping, mustn't hold a ray to tiny steps.
        use crate::volume::DensityField;
        let mut sim = CloudSimulation::new(small((16, 12, 16), 100.));
        for (n, q) in sim.cloud.data.iter_mut().enumerate() {
            *q = (worley_hash(n as u32, 0, 0, 1) - 0.7).max(0.) * 3e-3;
        }
        let field = crate::planet::PlanetMapping {
            planet: crate::planet::Planet { radius: crate::planet::EARTH_RADIUS },
            field: std::sync::Arc::new(HarrisCumulus::new(&sim, 10., Vector2::zeros())),
        };
        for d in [Vector3::new(0.3, 0.2, 1.), Vector3::new(1., 0.05, 0.2), Vector3::new(-0.2, 0.9, 0.3)] {
            let d = d.normalize();
            let mut p = Vector3::new(0., 2., 0.);
            let mut steps = 0;
            let mut travelled = 0.;
            while travelled < 20_000. && steps < 2_000 {
                let (_, len) = field.majorant_from(&p, &d);
                if !len.is_finite() {
                    break;
                }
                p += d * len;
                travelled += len;
                steps += 1;
            }
            assert!(steps < 2_000, "{}: stuck after {} m", d, travelled);
        }
    }

    #[test]
    fn test_heated_ground_grows_cumulus_at_the_condensation_level() {
        // A coarse day: thermals from the heated ground should reach the top of the mixed
        // layer and condense there. Cloud forms by 20 minutes, its base steady at 1-1.25 km
        // through the hour; half an hour checks it has lasted, in half the time.
        let mut p = SimulationParams { friction_velocity: 0.4, ..small((32, 40, 32), 100.) };
        p.forcing = Forcing::steady(300., 400.);
        let mut sim = CloudSimulation::new(p);
        sim.advance_to(30. * 60., |_| {});
        let base = sim.cloud_base().expect("no cloud formed");
        assert!((400. ..1600.).contains(&base), "cloud base {}", base);
        // And it is a cloud, not a fog: the lowest 300 m are (almost all) clear.
        let cloudy = sim.cloud.data[..32 * 32 * 3].iter().filter(|q| **q > 1e-5).count();
        assert!(cloudy * 100 < 32 * 32 * 3, "{}", cloudy);
    }
}


#[cfg(test)]
mod diagnostics {
    use super::*;

    fn report(sim: &CloudSimulation) {
        let (nx, ny, nz) = sim.params.size;
        let slab = nx * nz;
        let cover = (0..slab).filter(|n| (0..ny).any(|j| sim.cloud.data[j * slab + n] > 1e-5)).count() as f64 / slab as f64;
        let top = (0..ny).rev().find(|j| sim.cloud.data[j * slab..(j + 1) * slab].iter().filter(|q| **q > 1e-5).count() * 100 >= slab)
            .map(|j| (j as f64 + 0.5) * sim.params.cell);
        let wmax = sim.v.data.iter().cloned().fold(f64::MIN, f64::max);
        eprintln!("t {:5.2} h: cover {:.2} base {:?} top {:?} w {:.1} qc {:.2} g/kg", sim.time / 3600., cover, sim.cloud_base(), top, wmax,
            sim.cloud.data.iter().cloned().fold(0., f64::max) * 1e3);
    }

    /// Prints a profile of a cached state (with the default parameters):
    /// `HARRIS_STATE=<file> cargo test --release harris_profile -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn harris_profile() {
        let path = std::env::var("HARRIS_STATE").expect("HARRIS_STATE");
        let sim = CloudSimulation::load(SimulationParams::default(), std::path::Path::new(&path)).unwrap();
        let (nx, ny, nz) = sim.params.size;
        let slab = nx * nz;
        report(&sim);
        for j in 0..ny {
            let r = j * slab..(j + 1) * slab;
            let mean = |f: &Field| f.data[r.clone()].iter().sum::<f64>() / slab as f64;
            let cloudy = sim.cloud.data[r.clone()].iter().filter(|q| **q > 1e-5).count() as f64 / slab as f64;
            let qs = saturation_mixing_ratio(mean(&sim.theta) * sim.exner[j], sim.pressure[j]);
            let wmax = sim.v.data[r.clone()].iter().cloned().fold(f64::MIN, f64::max);
            eprintln!("z {:5.0}  θ {:.2}  qv {:.2} g/kg  RH {:.2}  cloud {:.2}  qc max {:.2} g/kg  w max {:.1}",
                (j as f64 + 0.5) * sim.params.cell, mean(&sim.theta), mean(&sim.vapour) * 1e3,
                mean(&sim.vapour) / qs, cloudy, sim.cloud.data[r.clone()].iter().cloned().fold(0., f64::max) * 1e3, wmax);
        }
    }

    /// The ARM case's day at the default resolution, reported every half hour:
    /// `cargo test --release harris_day -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn harris_day() {
        let mut sim = CloudSimulation::new(SimulationParams::default());
        for quarters in 1..=16 {
            sim.advance_to(quarters as f64 * 900., |_| {});
            report(&sim);
            // Keep the states for rendering, if asked: HARRIS_SAVE=<dir>.
            if let Ok(dir) = std::env::var("HARRIS_SAVE") {
                sim.save(&std::path::Path::new(&dir).join(format!("quarter-{:02}.state", quarters))).unwrap();
            }
            if quarters % 4 == 0 {
                let (nx, ny, nz) = sim.params.size;
                let slab = nx * nz;
                let (theta, vapour) = (sim.level_means(&sim.theta), sim.level_means(&sim.vapour));
                for j in (0..ny.min(30)).step_by(3) {
                    let r = j * slab..(j + 1) * slab;
                    let rh_max = r.clone().map(|n| sim.vapour.data[n] / saturation_mixing_ratio(sim.theta.data[n] * sim.exner[j], sim.pressure[j]))
                        .fold(0., f64::max);
                    eprintln!("    z {:5.0}  θ {:.2}  qv {:.2} g/kg  RH mean {:.2} max {:.2}", (j as f64 + 0.5) * sim.params.cell, theta[j], vapour[j] * 1e3,
                        vapour[j] / saturation_mixing_ratio(theta[j] * sim.exner[j], sim.pressure[j]), rh_max);
                }
            }
        }
    }
}

#[cfg(test)]
mod dry_convection {
    use super::*;

    /// A dry convective boundary layer, against w* scaling:
    /// `cargo test --release harris_dry -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn harris_dry() {
        for (vort, patch) in [(0.01, 0.5), (0., 0.)] {
            let mut p = SimulationParams { size: (64, 30, 64), cell: 100., wind: Vector2::zeros(), vorticity: vort, patchiness: patch, ..SimulationParams::default() };
            p.sounding = Sounding { theta: Profile::new(&[0., 3000.], &[300., 309.]), water: Profile::constant(1e-5), surface_pressure: 1e5 };
            p.forcing = Forcing::steady(150., 0.);
            let mut sim = CloudSimulation::new(p);
            for minutes in [10., 20., 30., 45., 60.] {
                sim.advance_to(minutes * 60., |_| {});
                let means = sim.level_means(&sim.theta);
                // Mixed layer top: where θ first exceeds the surface layer's mean by 0.5 K... use the
                // height of the largest θ gradient above the lowest levels.
                let zi = (2..means.len() - 1).max_by(|a, b| (means[a + 1] - means[*a]).partial_cmp(&(means[b + 1] - means[*b])).unwrap()).unwrap() as f64 * 100.;
                let wmax = sim.v.data.iter().cloned().fold(f64::MIN, f64::max);
                let rms = (sim.v.data.iter().map(|v| v * v).sum::<f64>() / sim.v.data.len() as f64).sqrt();
                let wstar = (GRAVITY / 300. * 150. / (AIR_DENSITY * CP) * zi).cbrt();
                eprintln!("vort {} patch {} t {:2.0} min: zi {:.0} w* {:.2} w max {:.2} rms {:.2} steps {}", vort, patch, minutes, zi, wstar, wmax, rms, sim.steps);
            }
        }
    }
}
