//! An emitting medium sampled as a light: a fire lighting what is around it.
//!
//! A medium's emission is counted where a path collides in it (`emission`), and a flame is
//! optically thin: few rays that pass through one collide there, so what it lights would be lit
//! only by the rare path that wanders into it, and be speckled. Production renderers treat an
//! emitting volume as a light their light sampler chooses among the others (Disney's Hyperion,
//! W.-F. W. Huang, P. Kutz, Y. K. Li and M. J.-Y. Chiang, "Unbiased Emission and Scattering
//! Importance Sampling For Heterogeneous Volumes", SIGGRAPH 2021 talks; and its cache points,
//! SIGGRAPH 2024; RenderMan's emissive volumes), as this does.
//!
//! The volume's box is divided into cells, and each cell's emitted radiance per unit length,
//! σ_a L_e, integrated over it at build on a lattice of points: what it emits, and how often it
//! is chosen. A sample from a point x chooses a cell by that, and a point y uniformly in it;
//! defensively, a share `UNIFORM` of samples are uniform over the whole box, so that a cell
//! whose lattice missed its emission is still sampled and the estimate stays unbiased. The
//! light arriving at x is
//!
//! ```text
//! L = ∫ T(x, y) σ_a(y) L_e(y) f(x, y) / |y - x|² dV,
//! ```
//!
//! so with y drawn with density p(y) per unit volume, the estimate is T σ_a L_e f / (p d²).
//! That is the form of an area light's (`functions::sample_area_light_from`: L_e f T / p_ω),
//! with σ_a L_e at y as the light's emission and p d² as its density per steradian: so the
//! volume is a shape that samples itself (`Geometry::sample_from`), which every integrator
//! already samples as a light, lightning's way (`HostShapes::sample_light`).
//!
//! A path that reaches the medium by its own direction counts its emission at a collision, as
//! before. Where the vertex it left sampled the lights with multiple importance sampling, that
//! emission is weighted by the power heuristic of the vertex's own density for its direction
//! against the light's p d² (`set_weight`), the counterpart of the weight the light's sample
//! took: the two add to one at every point, so together they count the emission once. (Not
//! the optimal pair, which would compare densities in volume, but an unbiased one, and the
//! light's sample is the better of the two almost everywhere.) After a vertex that sampled the
//! lights alone, the collision counts none; after a specular one, all.

use crate::color::Color;
use crate::intersection::{Intersection, RawIntersection};
use crate::material::model::{MaterialModel, ScatteredRay};
use crate::na::Vector3;
use crate::ray::Ray;
use crate::scene::Scene;
use crate::sceneobject::SceneObject;
use crate::shapes::bbox::BBox;
use crate::shapes::geometry::Geometry;
use std::cell::Cell;
use std::sync::Arc;

/// The share of samples drawn uniformly over the box (defensive sampling).
pub const UNIFORM: f64 = 0.02;

/// Lattice points per cell along each axis, for its integral.
const LATTICE: usize = 3;

/// A cell is sampled by direction from a point within this many of its diameters of its
/// centre (`Near`).
const NEAR: f64 = 1.5;

/// The share of points along a ray (`VolumeLight::along`) chosen uniformly, so that what the
/// cells' table missed is still counted.
const ALONG_UNIFORM: f64 = 0.1;

/// Points along each ray through a glowing medium (`along_in_scene`).
pub const ALONG_POINTS: usize = 4;

/// Where a ray from `o` along unit `d` is inside `b`: the distances it enters and leaves.
fn clip(b: &BBox, o: &Vector3<f64>, d: &Vector3<f64>) -> Option<(f64, f64)> {
    let (mut lo, mut hi) = (f64::NEG_INFINITY, f64::INFINITY);
    for a in 0..3 {
        if d[a].abs() < 1e-300 {
            if o[a] < b.min[a] || o[a] > b.max[a] {
                return None;
            }
            continue;
        }
        let (t0, t1) = ((b.min[a] - o[a]) / d[a], (b.max[a] - o[a]) / d[a]);
        lo = lo.max(t0.min(t1));
        hi = hi.min(t0.max(t1));
    }
    (hi > lo).then_some((lo, hi))
}

/// No place among the tree's lights.
const NONE: u32 = u32::MAX;

/// A number in [0, 1) from three, by hashing their bits.
fn hash01(u: [f64; 3]) -> f64 {
    let mut h = 0x9e37_79b9_7f4a_7c15u64;
    for x in u {
        h ^= x.to_bits();
        // SplitMix64's finaliser.
        h = (h ^ (h >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        h = (h ^ (h >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        h ^= h >> 31;
    }
    (h >> 11) as f64 / (1u64 << 53) as f64
}

/// The share of its brightest neighbour's weight a cell is chosen by, at least.
const NEIGHBOURS: f64 = 0.25;

/// About how many cells a light divides its box into.
const CELLS: usize = 32_768;

thread_local! {
    /// The weight of the emission at the collision about to be shaded (`set_weight`).
    static WEIGHT: Cell<f64> = const { Cell::new(1.) };
}

/// Sets the weight of the emission a collision about to be shaded counts, against its
/// medium's light's samples (the module's documentation), until `take_weight` reads it.
pub fn set_weight(w: f64) { WEIGHT.with(|c| c.set(w)); }

/// The weight `set_weight` gave, resetting it to one.
pub fn take_weight() -> f64 { WEIGHT.with(|c| c.replace(1.)) }

/// The weight of an emitting medium's emission at a collision `y` that a path reached from
/// `from`: 1 after a specular vertex (`specular`), 0 after one that sampled the lights alone
/// (`exclusive`), and otherwise the power heuristic of `prev_pdf` (per steradian) against the
/// light's density there (`light_pdf`, per steradian, with the chance of choosing it).
pub fn collision_weight(specular: bool, exclusive: bool, prev_pdf: f64, light_pdf: impl FnOnce() -> f64) -> f64 {
    if specular {
        1.
    } else if exclusive {
        0.
    } else {
        crate::material::bsdf::power_heuristic(prev_pdf, light_pdf())
    }
}

/// The emission per unit length at a point of an emitting medium: σ_a L_e.
fn glow(volume: &SceneObject, p: &Vector3<f64>) -> Color {
    let Some(v) = volume.geometry.medium() else { return Color::black() };
    if !v.bounds.contains_point(p) {
        return Color::black();
    }
    let Some(m) = volume.medium.material_at(*p).medium() else { return Color::black() };
    let Some(e) = &m.emission else { return Color::black() };
    let density = v.density.density(p);
    if density <= 0. {
        return Color::black();
    }
    let le = e.radiance(p);
    if le == Color::black() {
        return le;
    }
    m.absorption(density) * le
}

/// An emitting medium's light: its cells' emission and how to choose among them.
pub struct VolumeLight {
    /// The medium (a `volume::Volume` filling its box, with a material that emits).
    volume: Arc<SceneObject>,
    /// Which medium it is, as its emission names it (`VolumeEmission::id`).
    pub id: usize,
    bounds: BBox,
    cells: [usize; 3],
    size: Vector3<f64>,
    /// The cells that emit, as lights in a light BVH, so a point chooses among them by how much
    /// each could give it (power over distance squared: pbrt's importance).
    tree: crate::light_bvh::LightBvh,
    /// The cell each of the tree's lights is.
    leaves: Vec<usize>,
    /// Each cell's place among the tree's lights, or `NONE`.
    leaf_of: Vec<u32>,
    /// Each cell's weight per unit volume: about its brightest σ_a L_e (luminance), for
    /// choosing points along a ray (`along`).
    brightness: Vec<f32>,
    /// Whether its emission is counted along rays (`along`, `integrated`), not at collisions.
    pub integrated: bool,
    /// What it emits, σ_a L_e integrated over the box (RGB), times four: a diffuse surface's
    /// radiance times area, as the lights' powers are compared (`SceneFile::light_powers`).
    power: Color,
}

impl VolumeLight {
    /// The light of `volume`, a medium filling a box with emission; None if it emits nothing,
    /// or fills a shape (whose inside isn't sampled).
    pub fn new(volume: Arc<SceneObject>) -> Option<VolumeLight> {
        let v = volume.geometry.medium()?;
        if v.shape.is_some() {
            return None;
        }
        let id = volume.medium.material_at(v.bounds.min.coords).medium()?.emission.as_ref()?.id;
        let bounds = v.bounds;
        let extent = bounds.max - bounds.min;
        if extent.min() <= 0. || !extent.max().is_finite() {
            return None;
        }
        // Cells about cubic, about `CELLS` of them.
        let edge = (extent.x * extent.y * extent.z / CELLS as f64).cbrt();
        let cells = [0, 1, 2].map(|k| ((extent[k] / edge).round() as usize).clamp(1, 256));
        let size = Vector3::new(extent.x / cells[0] as f64, extent.y / cells[1] as f64, extent.z / cells[2] as f64);
        let cell_volume = size.x * size.y * size.z;
        // Each cell's integral and its brightest lattice point.
        let lattice: Vec<(Color, f64)> = {
            use rayon::prelude::*;
            (0..cells[0] * cells[1] * cells[2]).into_par_iter().map(|i| {
                let (x, y, z) = (i % cells[0], (i / cells[0]) % cells[1], i / (cells[0] * cells[1]));
                let corner = bounds.min.coords + Vector3::new(x as f64 * size.x, y as f64 * size.y, z as f64 * size.z);
                let (mut sum, mut most) = (Color::black(), 0f64);
                for a in 0..LATTICE {
                    for b in 0..LATTICE {
                        for c in 0..LATTICE {
                            let f = |k: usize| (k as f64 + 0.5) / LATTICE as f64;
                            let p = corner + Vector3::new(f(a) * size.x, f(b) * size.y, f(c) * size.z);
                            let g = glow(&volume, &p);
                            sum = sum + g;
                            most = most.max(crate::color::luminance(&g));
                        }
                    }
                }
                (sum * (cell_volume / (LATTICE * LATTICE * LATTICE) as f64), most * cell_volume)
            }).collect()
        };
        let total = lattice.iter().fold(Color::black(), |s, (c, _)| s + *c);
        if crate::color::luminance(&total) <= 0. {
            return None;
        }
        // Chosen by their brightest point, so a cell whose emission is a corner of it is chosen
        // as often as that corner needs; and by a share of their neighbours', so emission the
        // lattice missed at a cell's edge is still sampled near where it was seen.
        let index = |x: usize, y: usize, z: usize| x + cells[0] * (y + cells[1] * z);
        let weights: Vec<f64> = (0..lattice.len()).map(|i| {
            let (x, y, z) = (i % cells[0], (i / cells[0]) % cells[1], i / (cells[0] * cells[1]));
            let mut nearby = 0f64;
            for dz in -1i64..=1 {
                for dy in -1i64..=1 {
                    for dx in -1i64..=1 {
                        let (a, b, c) = (x as i64 + dx, y as i64 + dy, z as i64 + dz);
                        if a < 0 || b < 0 || c < 0 || a >= cells[0] as i64 || b >= cells[1] as i64 || c >= cells[2] as i64 {
                            continue;
                        }
                        nearby = nearby.max(lattice[index(a as usize, b as usize, c as usize)].1);
                    }
                }
            }
            lattice[i].1.max(NEIGHBOURS * nearby)
        }).collect();
        let leaves: Vec<usize> = (0..weights.len()).filter(|&i| weights[i] > 0.).collect();
        let mut leaf_of = vec![NONE; weights.len()];
        let lights: Vec<crate::light_bvh::LightBounds> = leaves.iter().enumerate().map(|(k, &i)| {
            leaf_of[i] = k as u32;
            let (x, y, z) = (i % cells[0], (i / cells[0]) % cells[1], i / (cells[0] * cells[1]));
            let lo = bounds.min.coords + Vector3::new(x as f64 * size.x, y as f64 * size.y, z as f64 * size.z);
            crate::light_bvh::LightBounds { bounds: BBox::new(lo, lo + size), ..crate::light_bvh::LightBounds::point(lo, weights[i]) }
        }).collect();
        let tree = crate::light_bvh::LightBvh::new(&lights);
        let brightness = weights.iter().map(|w| (w / cell_volume) as f32).collect();
        Some(VolumeLight { volume, id, bounds, cells, size, tree, leaves, leaf_of, brightness, integrated: false, power: total * 4. })
    }

    /// This light, its medium's emission counted along every ray that crosses it (`along`,
    /// which the integrators call for it: `emission_along`) and no longer at collisions.
    pub fn integrated(mut self) -> VolumeLight {
        if let Some(e) = self.volume.medium.material_at(self.bounds.min.coords).medium().and_then(|m| m.emission.as_ref()) {
            e.integrate();
            self.integrated = true;
        }
        self
    }

    /// The light emitted along `r` from its origin as far as `reach` (scene units along its
    /// direction, which needn't be a unit vector) and reaching its origin through what lies
    /// between (the scene's transmittance): ∫ T σ_a L_e w dt, each point weighted by `weight`
    /// (its share against the light's samples, `collision_weight`). Estimated from `n` points
    /// stratified along the ray by the cells' brightness, a tenth of the choice uniform, so the
    /// emission is counted along the whole of every ray that crosses it rather than at the
    /// rare collision (D. Simon, J. Hanika, T. Zirr and C. Dachsbacher, "Line Integration for
    /// Rendering Heterogeneous Emissive Volumes", EGSR 2017, in its simplest form).
    pub fn along(&self, s: &crate::scene::Scene, r: &Ray, reach: f64, n: usize, weight: &dyn Fn(&Vector3<f64>) -> f64) -> Color {
        let d = r.rd.normalize();
        let scale = r.rd.norm();
        let Some((t0, t1)) = clip(&self.bounds, &r.ro, &d) else { return Color::black() };
        let (t0, t1) = (t0.max(0.), t1.min(reach * scale));
        if t1 <= t0 {
            return Color::black();
        }
        let length = t1 - t0;
        // The ray's stretch through the box in steps of half a cell, each the brightness of
        // the cell at its middle.
        let bins = ((length / (0.5 * self.size.min())).ceil() as usize).clamp(1, 4096);
        let h = length / bins as f64;
        let q: Vec<f64> = (0..bins).map(|k| {
            let y = r.ro + d * (t0 + (k as f64 + 0.5) * h);
            self.cell_of(&y).map_or(0., |i| self.brightness[i] as f64)
        }).collect();
        let total: f64 = q.iter().sum::<f64>() * h;
        let uniform = if total > 0. { ALONG_UNIFORM } else { 1. };
        let density = |k: usize| uniform / length + if total > 0. { (1. - uniform) * q[k] / total } else { 0. };
        // The cumulative share at each bin's start.
        let mut cdf = Vec::with_capacity(bins + 1);
        cdf.push(0.);
        for k in 0..bins {
            cdf.push(cdf[k] + density(k) * h);
        }
        let mut sum = Color::black();
        for j in 0..n {
            let u = (j as f64 + crate::geometry::rand()) / n as f64 * cdf[bins];
            let k = cdf.partition_point(|c| *c <= u).clamp(1, bins) - 1;
            let pdf = density(k);
            if pdf <= 0. {
                continue;
            }
            let t = t0 + (k as f64 + ((u - cdf[k]) / (pdf * h)).clamp(0., 1.)) * h;
            let y = r.ro + d * t;
            let g = glow(&self.volume, &y);
            if crate::color::luminance(&g) <= 0. {
                continue;
            }
            let w = weight(&y);
            if w <= 0. {
                continue;
            }
            let through = s.objects.transmittance(&Ray { ro: r.ro, rd: d }, t, f64::MIN_POSITIVE);
            sum = sum + g * through * (w / (pdf * n as f64));
        }
        sum
    }

    /// The cell `y` is in, if it is in the box.
    fn cell_of(&self, y: &Vector3<f64>) -> Option<usize> {
        if !self.bounds.contains_point(y) {
            return None;
        }
        let rel = y - self.bounds.min.coords;
        let k = |a: usize| ((rel[a] / self.size[a]).max(0.) as usize).min(self.cells[a] - 1);
        Some(k(0) + self.cells[0] * (k(1) + self.cells[1] * k(2)))
    }

    /// Cell `i`'s corners.
    fn cell_box(&self, i: usize) -> (Vector3<f64>, Vector3<f64>) {
        let (x, y, z) = (i % self.cells[0], (i / self.cells[0]) % self.cells[1], i / (self.cells[0] * self.cells[1]));
        let lo = self.bounds.min.coords + Vector3::new(x as f64 * self.size.x, y as f64 * self.size.y, z as f64 * self.size.z);
        (lo, lo + self.size)
    }

    /// How cell `i` is sampled from `from`: None if by volume, uniformly; or, for a cell near
    /// it, by direction then distance (`Near`).
    fn near(&self, from: &Vector3<f64>, i: usize) -> Option<Near> {
        let (lo, hi) = self.cell_box(i);
        let centre = (lo + hi) / 2.;
        let radius = self.size.norm() / 2.;
        let to = centre - from;
        let d = to.norm();
        if d > NEAR * 2. * radius {
            return None;
        }
        let inside = (0..3).all(|a| from[a] >= lo[a] && from[a] <= hi[a]);
        Some(if inside || d <= radius * 1.000001 {
            Near { lo, hi, axis: Vector3::y(), cos_max: -1. }
        } else {
            Near { lo, hi, axis: to / d, cos_max: (1. - (radius / d).powi(2)).max(0.).sqrt() }
        })
    }

    /// The density per unit volume of a sample at `y` drawn from `from`.
    fn density(&self, from: &Vector3<f64>, y: &Vector3<f64>) -> f64 {
        let Some(i) = self.cell_of(y) else { return 0. };
        let extent = self.bounds.max - self.bounds.min;
        let uniform = UNIFORM / (extent.x * extent.y * extent.z);
        let within = match self.near(from, i) {
            None => 1. / (self.size.x * self.size.y * self.size.z),
            Some(near) => near.density(from, y),
        };
        let chosen = match self.leaf_of[i] {
            NONE => 0.,
            k => self.tree.pmf(from, k as usize),
        };
        uniform + (1. - UNIFORM) * chosen * within
    }
    /// The medium it is the light of.
    pub fn volume(&self) -> &Arc<SceneObject> { &self.volume }

    /// The scene object for it: this geometry, emitting as its medium does.
    pub fn object(self) -> SceneObject {
        let glow = Glow { volume: self.volume.clone(), power: self.power };
        SceneObject {
            geometry: Box::new(self),
            medium: Box::new(crate::material::texture::Solid { m: Box::new(glow) }),
        }
    }
}

impl Geometry for VolumeLight {
    /// Never hit: its light reaches a path through the medium's collisions.
    fn intersects(&self, _r: &Ray) -> Option<RawIntersection> { None }

    fn occludes(&self, _r: &Ray, _min: f64, _max: f64) -> bool { false }

    fn bounds(&self) -> BBox { self.bounds }

    fn kind(&self) -> &'static str { "a medium's light" }

    /// One, its material's emission being its power (`Glow::emitted`).
    fn surface_area(&self) -> f64 { 1. }

    /// The box's centre, with a normal in any direction, so it is seen as emitting every way.
    fn sample_surface(&self, u: [f64; 3]) -> Option<(Vector3<f64>, Vector3<f64>)> {
        Some((self.bounds.mid(), crate::geometry::point_on_unit_sphere(u[0], u[1])))
    }

    fn sample_from(&self, from: &Vector3<f64>, u: [f64; 3]) -> Option<(Vector3<f64>, Vector3<f64>, f64)> {
        let extent = self.bounds.max - self.bounds.min;
        // Three numbers: the first chooses the strategy and the cell, rescaled for the point's
        // first coordinate; the others its second and third.
        let y = if u[0] < UNIFORM {
            let a = u[0] / UNIFORM;
            self.bounds.min.coords + Vector3::new(a * extent.x, u[1] * extent.y, u[2] * extent.z)
        } else {
            let v = (u[0] - UNIFORM) / (1. - UNIFORM);
            let (k, _) = self.tree.sample(from, v)?;
            let i = self.leaves[k];
            // The point's third number, from all three (the tree used up the first).
            let a = hash01(u);
            match self.near(from, i) {
                None => {
                    let (lo, _) = self.cell_box(i);
                    lo + Vector3::new(a * self.size.x, u[1] * self.size.y, u[2] * self.size.z)
                },
                Some(near) => near.sample(from, [a, u[1], u[2]])?,
            }
        };
        let d2 = (y - from).norm_squared();
        if d2 <= 0. {
            return None;
        }
        let pdf = self.density(from, &y) * d2;
        // Facing the receiver: a volume has no side.
        let n = (from - y) / d2.sqrt();
        (pdf > 0.).then_some((y, n, pdf))
    }

    fn pdf_from(&self, from: &Vector3<f64>, y: &Vector3<f64>, _n: &Vector3<f64>) -> f64 {
        self.density(from, y) * (y - from).norm_squared()
    }

    fn volume_light(&self) -> Option<&VolumeLight> { Some(self) }
}

/// A cell sampled from a point near it, or in it: a direction uniformly over the sphere (from
/// within its bounding sphere) or the cone of its bounding sphere, then a distance uniformly
/// along the direction's chord through the cell. Its density per unit volume at a distance t is
/// p_ω / (t² L), L the chord's length, so the 1/t² of the light's estimate cancels: sampled by
/// volume alone, a point in a glowing medium would sample points ever closer to it, ever more
/// strongly weighted, an estimate of infinite variance.
struct Near {
    lo: Vector3<f64>,
    hi: Vector3<f64>,
    axis: Vector3<f64>,
    /// The cone's half-angle's cosine; -1 for the whole sphere.
    cos_max: f64,
}

impl Near {
    /// The ray from `o` along unit `d` through the box: where it enters (or 0) and leaves.
    fn chord(&self, o: &Vector3<f64>, d: &Vector3<f64>) -> Option<(f64, f64)> {
        let (mut t0, mut t1) = (0f64, f64::INFINITY);
        for a in 0..3 {
            if d[a].abs() < 1e-300 {
                if o[a] < self.lo[a] || o[a] > self.hi[a] {
                    return None;
                }
                continue;
            }
            let (p, q) = ((self.lo[a] - o[a]) / d[a], (self.hi[a] - o[a]) / d[a]);
            t0 = t0.max(p.min(q));
            t1 = t1.min(p.max(q));
        }
        (t1 > t0).then_some((t0, t1))
    }

    fn direction_density(&self) -> f64 {
        1. / (2. * std::f64::consts::PI * (1. - self.cos_max))
    }

    fn sample(&self, o: &Vector3<f64>, u: [f64; 3]) -> Option<Vector3<f64>> {
        let d = if self.cos_max <= -1. {
            crate::geometry::point_on_unit_sphere(u[0], u[1])
        } else {
            let cos = 1. - u[0] * (1. - self.cos_max);
            let sin = (1. - cos * cos).max(0.).sqrt();
            let phi = 2. * std::f64::consts::PI * u[1];
            let t = if self.axis.x.abs() < 0.9 { Vector3::x() } else { Vector3::y() };
            let b1 = self.axis.cross(&t).normalize();
            let b2 = self.axis.cross(&b1);
            (b1 * (sin * phi.cos()) + b2 * (sin * phi.sin()) + self.axis * cos).normalize()
        };
        let (t0, t1) = self.chord(o, &d)?;
        Some(o + d * (t0 + u[2] * (t1 - t0)))
    }

    /// The density per unit volume of `y` in the cell, sampled from `o`.
    fn density(&self, o: &Vector3<f64>, y: &Vector3<f64>) -> f64 {
        let to = y - o;
        let t = to.norm();
        if t <= 0. {
            return 0.;
        }
        let d = to / t;
        if self.cos_max > -1. && d.dot(&self.axis) < self.cos_max {
            return 0.;
        }
        match self.chord(o, &d) {
            Some((t0, t1)) if t >= t0 * (1. - 1e-9) && t <= t1 * (1. + 1e-9) => self.direction_density() / (t * t * (t1 - t0)),
            _ => 0.,
        }
    }
}

/// What a medium's light emits: σ_a L_e at a point (per unit length), its power as its mean.
struct Glow {
    volume: Arc<SceneObject>,
    power: Color,
}

impl MaterialModel for Glow {
    fn scatter(&self, _r: &Ray, _i: &Intersection, _s: &Scene) -> ScatteredRay {
        ScatteredRay { ray: None, attenuate: Color::black(), emit: Color::black(), light_sampling: crate::material::model::LightSampling::None }
    }

    fn is_emitter(&self) -> bool { true }

    fn emitted(&self, _normal: &Vector3<f64>, _towards: &Vector3<f64>) -> Color { self.power }

    fn emitted_in(&self, c: &crate::graph::Context, _towards: &Vector3<f64>, _uv: Option<crate::na::Vector2<f64>>) -> Color {
        glow(&self.volume, &c.p)
    }
}

/// The emitting medium's id, if `object` is a medium that emits.
pub fn emitting(object: &SceneObject, p: &Vector3<f64>) -> Option<usize> {
    object.geometry.medium()?;
    Some(object.medium.material_at(*p).medium()?.emission.as_ref()?.id)
}

/// The weight of the emission at a collision `y` in `object`, reached along `r` from a vertex
/// that sampled the lights as `prior` says, against the medium's light among the scene's
/// sampled lights (the path tracer's: `trace::trace_sample`); None if it isn't an emitting
/// medium with a light.
pub fn weight_in_scene(object: &SceneObject, r: &Ray, y: &Vector3<f64>, prior: crate::material::model::LightSampling, s: &Scene) -> Option<f64> {
    use crate::material::model::LightSampling;
    let id = emitting(object, y)?;
    let light = s.area_lights.iter().find(|l| l.geometry.volume_light().map(|l| l.id) == Some(id) && s.is_sampled_light(l))?;
    Some(match prior {
        LightSampling::None | LightSampling::Directional => 1.,
        LightSampling::Exclusive | LightSampling::Probed { .. } => 0.,
        LightSampling::MIS { bsdf_pdf } => crate::material::bsdf::power_heuristic(bsdf_pdf,
            crate::material::functions::area_light_pdf(&r.ro, y, &Vector3::y(), light, s)),
    })
}

/// Whether any of the scene's glowing media has its emission integrated along rays.
pub fn any_integrated(s: &crate::scene::Scene) -> bool {
    s.area_lights.iter().any(|l| l.geometry.volume_light().is_some_and(|v| v.integrated))
}

/// The light of the scene's glowing media whose emission is integrated along rays
/// (`VolumeLight::integrated`), emitted along `r` up to `reach` and reaching its origin: each
/// point weighted against the light's samples by `weight` (the light, the point), as a
/// collision there would be (`collision_weight`). Black where there are none.
pub fn emission_along(s: &crate::scene::Scene, r: &Ray, reach: f64, weight: &dyn Fn(&SceneObject, &VolumeLight, &Vector3<f64>) -> f64) -> Color {
    let mut sum = Color::black();
    for l in &s.area_lights {
        if let Some(v) = l.geometry.volume_light()
            && v.integrated && s.is_sampled_light(l) {
            sum = sum + v.along(s, r, reach, ALONG_POINTS, &|y| weight(l, v, y));
        }
    }
    sum
}

/// `emission_along` weighted by how the vertex `r` leaves sampled the lights (`prior`), by the
/// scene's own sampling: the path tracer's, and the host's where it shades every vertex.
pub fn emission_along_in_scene(s: &crate::scene::Scene, r: &Ray, reach: f64, prior: crate::material::model::LightSampling) -> Color {
    use crate::material::model::LightSampling;
    match prior {
        LightSampling::Exclusive | LightSampling::Probed { .. } => Color::black(),
        LightSampling::None | LightSampling::Directional => emission_along(s, r, reach, &|_, _, _| 1.),
        LightSampling::MIS { bsdf_pdf } => emission_along(s, r, reach, &|l, _, y| crate::material::bsdf::power_heuristic(bsdf_pdf,
            crate::material::functions::area_light_pdf(&r.ro, y, &Vector3::y(), l, s))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenefile::SceneFile;

    fn light() -> VolumeLight {
        let o = SceneFile::parse_volume(&serde_json::json!({
            "type": "volume", "min": [-0.5, 0., -0.3], "max": [0.5, 1., 0.3], "density": 2, "albedo": [0.3, 0.3, 0.3],
            "noise": {"scale": 3, "threshold": 0.4, "octaves": 2}, "emission": [1, 0.5, 0.2]
        }), &crate::scenefile::GeometryLibrary::empty());
        VolumeLight::new(Arc::new(o)).unwrap()
    }

    /// The samples' density is what `pdf_from` says, and covers the box: the mean of the
    /// volume over the density, over many samples (none where a sample fails), is the box's
    /// volume, from inside the medium, beside it and far off.
    #[test]
    fn test_samples_have_the_density_given() {
        let l = light();
        crate::geometry::seed_rand(5, 1);
        for from in [Vector3::new(0.1, 0.5, 0.), Vector3::new(0.6, 0.2, 0.), Vector3::new(3., 4., -5.)] {
            let n = 400_000;
            let mut sum = 0.;
            for _ in 0..n {
                let u = [crate::geometry::rand(), crate::geometry::rand(), crate::geometry::rand()];
                if let Some((y, normal, pdf)) = l.sample_from(&from, u) {
                    let again = l.pdf_from(&from, &y, &normal);
                    assert!((again - pdf).abs() <= 1e-9 * pdf, "{} vs {}", again, pdf);
                    sum += (y - from).norm_squared() / pdf;
                }
            }
            let mean = sum / n as f64;
            assert!((mean - 0.6).abs() < 0.02, "from {:?}: {} against 0.6", from, mean);
        }
    }

    /// From a point in the medium, the estimate is bounded: its largest weight, 1 / (p d²), stays
    /// within a modest multiple of its mean, where sampling by volume alone has no bound.
    #[test]
    fn test_points_in_the_medium_sample_it_without_spikes() {
        let l = light();
        crate::geometry::seed_rand(6, 1);
        let from = Vector3::new(0.05, 0.45, 0.02);
        let (mut sum, mut most) = (0., 0f64);
        let n = 200_000;
        for _ in 0..n {
            let u = [crate::geometry::rand(), crate::geometry::rand(), crate::geometry::rand()];
            if let Some((y, _, pdf)) = l.sample_from(&from, u) {
                let w = crate::color::luminance(&glow(&l.volume, &y)) / pdf;
                sum += w;
                most = most.max(w);
            }
        }
        let mean = sum / n as f64;
        assert!(most < 500. * mean, "{} against a mean of {}", most, mean);
    }
}

#[cfg(test)]
mod inside {
    use super::*;
    use crate::scenefile::SceneFile;

    /// The emission integrated along a ray through a uniform glowing box, through it from
    /// outside and from inside to a surface, is (σ_a / σ_t) L_e (1 - exp(-σ_t ℓ)) over the
    /// stretch ℓ: the line integral, transmittance and all, as collisions would count it.
    #[test]
    fn test_emission_along_a_ray_is_its_integral() {
        let mut bad: Vec<String> = vec![];
        for (albedo, density) in [(0.0f64, 2f64), (0.5, 0.3), (0.9, 8.)] {
            let s = SceneFile::from_string(format!(r#"{{
                "width": 4, "height": 4, "background": [0, 0, 0],
                "camera": {{ "location": [0, 0, -5], "lookat": [0, 0, 0], "up": [0, 1, 0], "angle": 0.5 }},
                "objects": [ {{ "type": "volume", "min": [-1, -0.5, -0.8], "max": [1, 0.6, 0.8], "density": {}, "albedo": [{a}, {a}, {a}],
                    "emission": [1, 1, 1] }} ]
            }}"#, density, a = albedo));
            assert!(any_integrated(&s), "a lit glowing medium is integrated along rays");
            crate::geometry::seed_rand(7, 1);
            // From outside, through the box along x; and from inside, to a wall 0.3 in.
            for (ro, rd, reach, length) in [
                (Vector3::new(-3., 0.1, 0.2), Vector3::new(2., 0., 0.), f64::INFINITY, 2.),
                (Vector3::new(0.2, 0.1, -0.1), Vector3::new(0., 0., 1.), 0.3, 0.3),
            ] {
                let r = Ray { ro, rd };
                let n = 20_000;
                let mut sum = 0.;
                for _ in 0..n {
                    crate::path::begin();
                    sum += emission_along(&s, &r, reach, &|_, _, _| 1.).rgb.x;
                }
                let estimate = sum / n as f64;
                let reference = (1. - albedo) * (1. - (-density * length).exp());
                if (estimate - reference).abs() > 0.01 * reference {
                    bad.push(format!("albedo {} density {} from {:?}: {} against {}", albedo, density, ro, estimate, reference));
                }
            }
        }
        assert!(bad.is_empty(), "{:?}", bad);
    }

    /// From a point inside a uniform glowing box, the light sampled (the scene's transmittance,
    /// an isotropic response) is the light arriving from every direction: per direction,
    /// (σ_a / σ_t) L_e (1 - exp(-σ_t t)), t the distance out of the box.
    #[test]
    fn test_light_from_inside_a_uniform_medium() {
        let mut bad: Vec<String> = vec![];
        for (albedo, density) in [(0.9, 2.), (0.0, 2.), (0.5, 0.3), (0.9, 8.)] {
            let s = SceneFile::from_string(format!(r#"{{
                "width": 4, "height": 4, "background": [0, 0, 0],
                "camera": {{ "location": [0, 0, -5], "lookat": [0, 0, 0], "up": [0, 1, 0], "angle": 0.5 }},
                "objects": [ {{ "type": "volume", "min": [-1, -0.5, -0.8], "max": [1, 0.6, 0.8], "density": {}, "albedo": [{a}, {a}, {a}],
                    "emission": [1, 1, 1] }} ]
            }}"#, density, a = albedo));
            let x = Vector3::new(0.2, 0.1, -0.1);
            crate::geometry::seed_rand(4, 1);
            let n = 400_000;
            let mut sum = 0.;
            for _ in 0..n {
                crate::path::begin();
                let c = crate::material::functions::sample_lights_with(&x, &s, |_, _| Color::white() / (4. * std::f64::consts::PI));
                sum += c.rgb.x;
            }
            let estimate = sum / n as f64;
            let mut reference = 0.;
            let m = 200_000;
            for _ in 0..m {
                let d = crate::geometry::point_on_unit_sphere(crate::geometry::rand(), crate::geometry::rand());
                let lo = Vector3::new(-1., -0.5, -0.8);
                let hi = Vector3::new(1., 0.6, 0.8);
                let t = (0..3).map(|a| if d[a] > 0. { (hi[a] - x[a]) / d[a] } else { (lo[a] - x[a]) / d[a] }).fold(f64::INFINITY, f64::min);
                reference += (1. - albedo) * (1. - (-density * t).exp());
            }
            let reference = reference / m as f64;
            if (estimate - reference).abs() > 0.02 * reference {
                bad.push(format!("albedo {} density {}: sampled {} against {}", albedo, density, estimate, reference));
            }
        }
        assert!(bad.is_empty(), "{:?}", bad);
    }
}
