//! A fire's fuel bed: the logs the flames burn from (`combustion::campfire_logs`, the same logs
//! the simulation's fuel rises from), charred where the fire has reached them and glowing in
//! their cracks.
//!
//! Wood burning in a fire chars from the outside in. The char layer shrinks as it forms and
//! cracks into the "alligator" blocks charred logs show, a few centimetres across and longer
//! along the grain than across it; air reaches the glowing char through the cracks, so they are
//! the hottest and brightest of it (V. Babrauskas, "Charring Rate of Wood as a Tool for Fire
//! Investigations", Fire Safety Journal 40, 2005; the char's surface at 900 to 1,300 K under
//! flames, charcoal in a bed's heart up to 1,500 K). How hot the char is follows how much of
//! the fire's heat reaches it: most low in the middle of the bed and on the logs' undersides
//! and the faces turned towards the middle, which see the embers and the flames' base; the wood
//! beyond the flames' reach is unburnt bark. Grey ash lies on the hot char's upper faces,
//! dulling its glow. Glowing char is a blackbody of emissivity about 0.9, bright on the sun's
//! scale like the flames (`terrain::eruption::luminance`, `radiance_per_nit`), so a fire's
//! embers and flames agree in any exposure.

use crate::color::Color;
use crate::intersection::Intersection;
use crate::material::model::{MaterialModel, ScatteredRay};
use crate::na::Vector3;
use crate::noise::PerlinNoise;
use crate::procedural::combustion::Log;
use crate::ray::Ray;
use crate::scene::Scene;

/// Char's emissivity.
const EMISSIVITY: f64 = 0.9;
/// Below this the char's glow is too faint to matter, K.
const DARK: f64 = 750.;

/// The fuel bed's surface: which log a point is on, and how it is burnt there.
pub struct FuelBed {
    /// The fire's base and radius (the logs are in its frame).
    base: Vector3<f64>,
    radius: f64,
    logs: Vec<Log>,
    noise: PerlinNoise,
    /// The scene's radiance per cd/m² (`terrain::eruption::radiance_per_nit`).
    per_nit: f64,
    seed: u32,
}

/// What the bed is at a point.
#[derive(Debug, Clone, Copy)]
pub struct Burnt {
    pub albedo: Color,
    /// The surface's temperature, K.
    pub kelvin: f64,
    /// How much of it glows (ash covers the rest).
    pub glowing: f64,
    /// The shading normal: the char's blocks domed, its cracks grooves between them.
    pub normal: Vector3<f64>,
}

fn smoothstep(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

impl FuelBed {
    pub fn new(base: Vector3<f64>, radius: f64, logs: Vec<Log>, seed: u64, sun_intensity: f64) -> FuelBed {
        FuelBed {
            base, radius, logs,
            noise: PerlinNoise::shuffled(seed.wrapping_add(4021)),
            per_nit: crate::terrain::eruption::radiance_per_nit(sun_intensity),
            seed: seed as u32,
        }
    }

    /// The logs as objects in the scene, each a cylinder of this bed's material.
    pub fn objects(self) -> Vec<crate::sceneobject::SceneObject> {
        let bed = std::sync::Arc::new(self);
        bed.logs.iter().map(|l| crate::sceneobject::SceneObject {
            geometry: Box::new(crate::shapes::cone::Cone::cylinder(bed.base + l.a, bed.base + l.b, l.radius, false)),
            medium: Box::new(crate::material::texture::Solid { m: Box::new(Shared(bed.clone())) }),
        }).collect()
    }

    /// The log nearest `p` (in the fire's frame), and where on it `p` is: its frame's
    /// coordinates (along the axis, and across it in two directions).
    fn on_log(&self, q: &Vector3<f64>) -> Option<(&Log, Vector3<f64>)> {
        let log = self.logs.iter().min_by(|a, b| {
            let d = |l: &Log| l.axis_offset(q).0 - l.radius;
            d(a).total_cmp(&d(b))
        })?;
        Some((log, Self::local(log, q)))
    }

    /// `q` in `log`'s frame: along its axis, and across it two ways.
    fn local(log: &Log, q: &Vector3<f64>) -> Vector3<f64> {
        let axis = (log.b - log.a).normalize();
        let u = if axis.y.abs() < 0.9 { axis.cross(&Vector3::y()).normalize() } else { axis.cross(&Vector3::x()).normalize() };
        let v = axis.cross(&u);
        let r = q - log.a;
        Vector3::new(r.dot(&axis), r.dot(&u), r.dot(&v))
    }

    /// The size of `log`'s char blocks, m: a few centimetres on a log, smaller on thin embers.
    fn block(log: &Log) -> f64 {
        (0.3 * log.radius).clamp(0.005, 0.02)
    }

    /// The cracks about a point in a log's frame (`cracks`), the blocks longer along the grain.
    fn cracks_at(&self, log: &Log, local: &Vector3<f64>) -> (f64, f64) {
        let size = Self::block(log);
        cracks(&Vector3::new(local.x / (1.6 * size), local.y / size, local.z / size), self.seed)
    }

    /// The char's surface over the log's at `q` (fire frame), m: a groove a twentieth of a
    /// block deep at each crack, its sides rounding over onto the block's flat face.
    fn relief(&self, log: &Log, q: &Vector3<f64>) -> f64 {
        let (edge, _) = self.cracks_at(log, &Self::local(log, q));
        0.05 * Self::block(log) * smoothstep(0., 0.06, edge)
    }

    /// How much of the fire's heat reaches a point of the bed (in the fire's frame) facing
    /// `normal`: about 1 low in the middle, 0 beyond the flames.
    pub fn heat(&self, q: &Vector3<f64>, normal: &Vector3<f64>) -> f64 {
        let r = self.radius;
        let across = (q.x * q.x + q.z * q.z).sqrt() / r;
        let middle = (-(across / 0.85).powi(2)).exp();
        let low = 1. - 0.4 * smoothstep(0.2, 0.9, q.y / r);
        // Faces turned down, or in towards the middle, see the embers and the flames' base.
        let inward = if across > 1e-6 { -(normal.x * q.x + normal.z * q.z) / (across * r) } else { 0. };
        let facing = 0.85 - 0.15 * normal.y + 0.15 * inward;
        let n = self.noise.fbm(q.x / (0.4 * r) + 3.1, q.y / (0.4 * r), q.z / (0.4 * r), 3, 0.5, 2.);
        (middle * low * facing * (0.85 + 0.8 * (n - 0.5)) * 1.5).clamp(0., 1.)
    }

    /// The bed at `p` (a scene point) facing `normal`.
    pub fn burnt(&self, p: &Vector3<f64>, normal: &Vector3<f64>) -> Burnt {
        let q = p - self.base;
        let heat = self.heat(&q, normal);
        let Some((log, local)) = self.on_log(&q) else {
            return Burnt { albedo: Color::new(0.2, 0.14, 0.09), kelvin: 0., glowing: 0., normal: *normal };
        };
        let fbm = |s: f64, o: f64| self.noise.fbm(local.x / s + o, local.y / s - o, local.z / s, 3, 0.5, 2.);
        // Charred where the fire reaches, the edge wandering.
        let char = smoothstep(0.1, 0.3, heat + 0.25 * (fbm(0.06, 7.3) - 0.5));
        // Alligator cracks.
        let (edge, cell) = self.cracks_at(log, &local);
        let crack = char * (1. - smoothstep(0.008, 0.03, edge));
        // Ash on the hot char's upper faces, in drifts.
        let ash = char * (1. - crack) * smoothstep(0.25, 0.6, heat) * smoothstep(-0.2, 0.6, normal.y)
            * smoothstep(0.45, 0.65, fbm(0.03, 1.9) + 0.15 * cell);
        // Bark, browner or greyer by patches; char nearly black, with a sheen of grey between
        // its blocks' faces; ash pale grey.
        let bark = Color::new(0.20, 0.14, 0.09) * (0.7 + 0.6 * fbm(0.05, 4.4));
        let black = Color::new(0.035, 0.032, 0.03) * (0.8 + 0.5 * cell);
        let grey = Color::new(0.5, 0.48, 0.45) * (0.8 + 0.3 * fbm(0.01, 2.2));
        let albedo = bark * (1. - char) + black * (char * (1. - ash)) + grey * ash;
        // The char's temperature: the cracks hottest, each block's face cooler by patches.
        let face = 650. + 720. * heat * heat * (0.75 + 0.5 * cell);
        let crack_kelvin = 950. + 520. * heat;
        let kelvin = face + (crack_kelvin - face).max(0.) * crack;
        // Relief where it's charred: the surface's slope from differences across it.
        let shading = if char > 0.01 {
            let t1 = normal.cross(&if normal.y.abs() < 0.9 { Vector3::y() } else { Vector3::x() }).normalize();
            let t2 = normal.cross(&t1);
            let e = 0.03 * Self::block(log);
            let slope = |t: &Vector3<f64>| (self.relief(log, &(q + t * e)) - self.relief(log, &(q - t * e))) / (2. * e);
            (normal - (t1 * slope(&t1) + t2 * slope(&t2)) * char).normalize()
        } else {
            *normal
        };
        Burnt { albedo, kelvin: if char > 0. { kelvin } else { 0. }, glowing: char * (1. - 0.85 * ash), normal: shading }
    }

    /// The radiance the bed glows with at `p`.
    pub fn glow(&self, b: &Burnt) -> Color {
        if b.kelvin < DARK || b.glowing <= 0. {
            return Color::black();
        }
        let nits = crate::terrain::eruption::luminance(b.kelvin) * EMISSIVITY * b.glowing;
        crate::spectrum::Emission::blackbody(b.kelvin).radiance() * (nits * self.per_nit)
    }
}

/// Worley's cells at `p` (in cell units): how far `p` is from the nearest boundary between
/// cells (F2 - F1, halved), and a number in [0, 1) for its cell.
pub fn cracks(p: &Vector3<f64>, seed: u32) -> (f64, f64) {
    let base = p.map(f64::floor);
    let (mut f1, mut f2, mut id) = (f64::INFINITY, f64::INFINITY, 0.);
    for dz in -1..=1 {
        for dy in -1..=1 {
            for dx in -1..=1 {
                let c = base + Vector3::new(dx as f64, dy as f64, dz as f64);
                let (i, j, k) = (c.x as i64 as u32, c.y as i64 as u32, c.z as i64 as u32);
                let h = |s: u32| crate::noise::worley_hash(i, j, k, seed.wrapping_mul(7).wrapping_add(s));
                let at = c + Vector3::new(h(1), h(2), h(3)) * 0.9 + Vector3::repeat(0.05);
                let d = (at - p).norm();
                if d < f1 {
                    (f2, f1, id) = (f1, d, h(4));
                } else if d < f2 {
                    f2 = d;
                }
            }
        }
    }
    (0.5 * (f2 - f1), id)
}

/// A bed shared by its logs.
struct Shared(std::sync::Arc<FuelBed>);

impl MaterialModel for Shared {
    fn scatter(&self, r: &Ray, i: &Intersection, s: &Scene) -> ScatteredRay {
        let i = &i.facing(r);
        let b = self.0.burnt(&i.point, &i.normal);
        // (Shaded by the relief's normal, kept in the hemisphere of the surface's.)
        let n = if b.normal.dot(&i.normal) > 0.05 { b.normal } else { i.normal };
        let bsdf = crate::material::bsdf::OrenNayarBSDF { albedo: b.albedo.as_reflectance(), normal: n, sigma: 0.5 };
        let mut sr = crate::material::functions::scatter_bsdf(&bsdf, r, &i.point, s);
        sr.emit = sr.emit + self.0.glow(&b);
        sr
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bed() -> FuelBed {
        FuelBed::new(Vector3::zeros(), 0.25, crate::procedural::combustion::campfire_logs(0.25), 1, 1.)
    }

    /// Under the middle of the fire the logs glow, hottest in their cracks; out at their ends
    /// they are bark, unburnt.
    #[test]
    fn test_logs_glow_in_the_middle_and_not_at_their_ends() {
        let b = bed();
        let log = &b.logs[0];
        let mid = (log.a + log.b) * 0.5;
        let (mut hot, mut glowing) = (0f64, 0);
        for k in 0..400 {
            let a = k as f64 * 0.37;
            let along = ((k * 7) % 40) as f64 / 40. - 0.5;
            let n = Vector3::new(0., -a.cos().abs(), a.sin());
            let p = mid + (log.b - log.a).normalize() * along * 0.1 + n * log.radius;
            let x = b.burnt(&p, &n);
            hot = hot.max(x.kelvin);
            if luminance(&b.glow(&x)) > 0. {
                glowing += 1;
            }
        }
        assert!(hot > 1100., "{}", hot);
        assert!(glowing > 100, "{}", glowing);
        let end = log.a + Vector3::new(0., -log.radius, 0.);
        let x = b.burnt(&end, &-Vector3::y());
        assert!(x.kelvin < DARK, "{}", x.kelvin);
        assert!(x.albedo.rgb.x > 0.1, "{:?}", x.albedo);
    }

    /// The char is in relief: across a charred log the shading normal tilts in the cracks'
    /// grooves, a few tens of degrees at most, and lies flat on the blocks' faces.
    #[test]
    fn test_the_char_is_in_relief() {
        let b = bed();
        let log = &b.logs[3];
        let mid = (log.a + log.b) * 0.5;
        let n = -Vector3::y();
        let (mut flat, mut tilted, mut most) = (0, 0, 0f64);
        for k in 0..2000 {
            let along = (log.b - log.a).normalize() * ((k as f64 / 2000. - 0.5) * 0.08);
            let p = mid + along + Vector3::new(0.001 * (k % 7) as f64, -log.radius, 0.);
            let x = b.burnt(&p, &n);
            let angle = x.normal.dot(&n).clamp(-1., 1.).acos().to_degrees();
            assert!((x.normal.norm() - 1.).abs() < 1e-9);
            most = most.max(angle);
            if angle < 1. { flat += 1 } else if angle > 5. { tilted += 1 }
        }
        assert!(flat > 500 && tilted > 100 && most < 70., "{} flat, {} tilted, most {}", flat, tilted, most);
    }

    fn luminance(c: &Color) -> f64 { crate::color::luminance(c) }

    /// The cracks are a network: about a tenth of the char is within 0.015 cells of one.
    #[test]
    fn test_cracks_are_a_network() {
        let n = 20_000;
        let near = (0..n).filter(|k| {
            let p = Vector3::new(*k as f64 * 0.0137, (*k as f64 * 0.311).sin() * 7., (*k as f64 * 0.173).cos() * 5.);
            cracks(&p, 3).0 < 0.015
        }).count() as f64 / n as f64;
        assert!(near > 0.05 && near < 0.2, "{}", near);
    }
}
