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
//! * **Tongues.** A fire is several tongues on its fuel bed (a disc of `radius`), each a spine
//!   from a seeded point on it, of its own height, the central ones taller.
//! * **Flicker.** Buoyant diffusion flames puff: the flame's neck pinches and its top breaks off
//!   and rises, at a frequency that depends only on the fire's size, f ≈ 1.5 D^-½ Hz for a fuel
//!   bed D metres across (B. M. Cetegen and T. A. Ahmed, "Experiments on the Periodic
//!   Instability of Buoyant Plumes and Pool Fires", Combustion and Flame 93, 1993). Each
//!   tongue's height pulses at f with its own phase, and a wave of bulges and necks travels up
//!   it at the gas's speed, so blobs rise off its tip.
//! * **Rising turbulence.** The spine wanders sideways and the flame's edge is broken by noise
//!   (fractal, its finest eddies a fraction of the tongue) whose coordinates rise with the gas,
//!   at about √(g H), so the wrinkles climb the flame as they do in a real one (the advected
//!   noise of K. Perlin and F. Neyret, "Flow Noise", SIGGRAPH 2001 sketches, in its simplest
//!   form: a uniform upward flow, so it never stretches).
//! * **Wind** carries the gas sideways as it rises: the spine leans by the wind's speed times
//!   the time to rise to each height.
//! * **Soot and temperature.** The flame's luminosity is its soot's, glowing as a blackbody
//!   (D. Q. Nguyen, R. Fedkiw and H. W. Jensen, "Physically Based Modeling and Animation of
//!   Fire", SIGGRAPH 2002). Soot forms a little above the fuel (the base is soot-free), fills the
//!   flame, and is hottest in its core low down, cooler at its edges and its tip, which
//!   reddens. Its absorption follows Rayleigh's small-particle limit, σ_a = 36π n κ /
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
    /// The soot's peak volume fraction.
    pub soot: f64,
    /// How turbulent, 0 for a still candle's flame, about 1 for a wood fire's.
    pub turbulence: f64,
    /// Voxels up the box.
    pub resolution: usize,
}

impl Fire {
    /// A campfire: a fuel bed half a metre across, flames about 0.6 m high.
    pub fn campfire() -> Fire {
        Fire {
            base: Vector3::zeros(), radius: 0.25, height: 0.6, tongues: 7, time: 0., seed: 1,
            wind: Vector3::zeros(), temperature: 1450., soot: 4e-7, turbulence: 1., resolution: 96,
        }
    }

    /// A candle's flame: a teardrop 3.5 cm high, hardly flickering.
    pub fn candle() -> Fire {
        Fire {
            radius: 0.005, height: 0.035, tongues: 1, temperature: 1900., soot: 3e-6, turbulence: 0.06,
            resolution: 48, ..Fire::campfire()
        }
    }

    /// The puffing frequency, Hz (Cetegen and Ahmed).
    pub fn frequency(&self) -> f64 { 1.5 / (2. * self.radius).max(1e-3).sqrt() }

    /// The speed the gas rises at, m/s, about √(g H).
    pub fn rise(&self) -> f64 { (G * self.height).sqrt() }

    fn tongues(&self) -> Vec<Tongue> {
        let mut rng = StdRng::seed_from_u64(self.seed);
        (0..self.tongues.max(1)).map(|k| {
            let (r, a) = if k == 0 { (0., 0.) } else { (0.7 * self.radius * rng.random_range(0.0..1.0f64).sqrt(), rng.random_range(0.0..2. * PI)) };
            let off = r / self.radius.max(1e-9);
            let width = if self.tongues <= 1 { self.radius } else { self.radius * rng.random_range(0.35..0.6) };
            Tongue {
                at: Vector3::new(r * a.cos(), 0., r * a.sin()),
                width,
                height: self.height * rng.random_range(0.75..1.15) * (1. - 0.35 * off),
                phase: rng.random_range(0.0..1.0),
                noise: k as f64 * 17.31,
            }
        }).collect()
    }

    /// The box the flames fill, about the base.
    pub fn bounds(&self) -> BBox {
        let top = 1.7 * self.height;
        let lean = self.wind.xz().norm() * top / self.rise() * 0.8;
        let reach = self.radius * 1.3 + 0.25 * self.height * self.turbulence + lean;
        BBox::new(
            self.base + Vector3::new(-reach, 0., -reach),
            self.base + Vector3::new(reach, top, reach),
        )
    }

    /// The flames' presence (0 to 1) and how far up the fire (as a share of its height) at `p`,
    /// relative to the base.
    fn flame(&self, p: &Vector3<f64>, tongues: &[Tongue], noise: &PerlinNoise) -> f64 {
        if p.y < 0. {
            return 0.;
        }
        let (t, f, v) = (self.time, self.frequency(), self.rise());
        let wind = Vector3::new(self.wind.x, 0., self.wind.z);
        let mut absent = 1.;
        for k in tongues {
            // The tongue's height now: pulsing at the puffing frequency, and wandering.
            let h = k.height * (1. + 0.18 * self.turbulence.min(1.) * (2. * PI * (f * t + k.phase)).sin()
                + 0.12 * self.turbulence.min(1.) * noise.noise(t * f * 0.6, k.noise, 0.5));
            let s = p.y / h;
            if s > 1.6 {
                continue;
            }
            // The gas here left the base (y / v) seconds ago: the noise it carries is the
            // noise there then.
            let rising = p.y - v * t;
            let eddy = k.width.max(0.15 * h);
            // The spine: leaning with the wind, wandering more higher up.
            let sway = self.turbulence * 0.3 * h * s.powf(1.5);
            let wander = Vector3::new(
                noise.noise(k.noise + 3.1, rising / (2. * eddy), t * f * 0.3),
                0.,
                noise.noise(k.noise + 7.7, rising / (2. * eddy), t * f * 0.3 + 4.2),
            ) * sway;
            let centre = k.at + wind * (p.y / v * 0.8) + wander;
            // The profile: a teardrop, widest a third of the way up, the tip drawn out and
            // broken into blobs (by the noise below) past its height.
            let radius = k.width * if s < 1. {
                (0.55 + 1.4 * s).min(1.) * (1. - s).powf(0.45).max(0.25)
            } else {
                0.25 * (1. - (s - 1.) / 0.6).max(0.)
            };
            if radius <= 0. {
                continue;
            }
            let d = Vector3::new(p.x - centre.x, 0., p.z - centre.z).norm();
            let rho = d / radius;
            if rho > 2.5 {
                continue;
            }
            // Necks and bulges rising at the gas's speed, a wavelength v / f apart.
            let neck = 1. + 0.25 * self.turbulence.min(1.) * s.min(1.) * (2. * PI * (f * t + k.phase - p.y * f / v)).cos();
            // The edge broken by rising eddies, more higher up.
            let q = Vector3::new(p.x - k.at.x, rising, p.z - k.at.z) / (0.6 * eddy);
            let ragged = (0.25 + 0.75 * s.min(1.2)) * self.turbulence * 0.55 * noise.fbm(q.x, q.y, q.z + k.noise, 3, 0.5, 2.0);
            let x = rho / neck + ragged;
            let present = 1. - smoothstep(0.55, 1.0, x);
            absent *= 1. - present;
        }
        1. - absent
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
            let f = self.flame(&p, &tongues, &noise);
            if f <= 0. {
                return (0., 0.);
            }
            let up = p.y / self.height;
            // No soot at the very base, where the fuel's vapour meets the air and burns blue.
            let soot = f * smoothstep(0.0, 0.12, up);
            // Hottest in the core low down, cooler at the edges and the tip.
            let heat = f.powf(0.4) * (1. - 0.22 * up.min(1.6));
            let kelvin = 600. + (self.temperature - 600.) * heat;
            (soot as f32, kelvin as f32)
        }).collect();
        let (soot, kelvin) = samples.into_iter().unzip();
        (bounds, n, soot, kelvin)
    }
}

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
pub fn parse_fire(o: &serde_json::Value) -> crate::sceneobject::SceneObject {
    use crate::scenefile::SceneFile;
    let d = match o["style"].as_str() {
        None | Some("campfire") => Fire::campfire(),
        Some("candle") => Fire::candle(),
        Some(s) => panic!("A fire's style is \"campfire\" or \"candle\", not \"{}\"", s),
    };
    let num = |k: &str, v: f64| SceneFile::parse_number(&o[k], v);
    let fire = Fire {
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
    };
    fire.object(num("sun_intensity", 1.))
}

impl Fire {
    /// The fire as a glowing medium, bright on the scale of a sun of `sun_intensity`.
    pub fn object(&self, sun_intensity: f64) -> crate::sceneobject::SceneObject {
        let (bounds, n, soot, kelvin) = self.bake();
        let soot = Arc::new(Grid::new(n[0], n[1], n[2], soot));
        let kelvin = Arc::new(Grid::new(n[0], n[1], n[2], kelvin));
        let density: Arc<dyn DensityField> = Arc::new(GridDensity::new(bounds, soot, soot_absorption(self.soot)));
        let temperature: Arc<dyn DensityField> = Arc::new(GridDensity::new(bounds, kelvin, 1.));
        let volume = crate::volume::Volume::new(bounds, density);
        let mut scattering = crate::scenefile::SceneFile::parse_scattering(&serde_json::json!({}), 0.);
        // Soot absorbs: its scattering is negligible beside it.
        scattering.albedo = crate::color::Color::black();
        scattering.sun_probes = false;
        scattering.emission = Some(crate::volume::emission::VolumeEmission::absolute_soot(temperature, CUTOFF, sun_intensity));
        crate::volume::create_medium(volume, scattering)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
