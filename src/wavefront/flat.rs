//! The scene as plain data, for the wavefront integrator: primitives in an array with a BVH
//! over them, and materials as an enum, in place of the `Box<dyn Geometry>` and
//! `Box<dyn MaterialModel>` the recursive tracer dispatches through (Pharr, Jakob and
//! Humphreys, "Physically Based Rendering", 4th ed., section 15.1: the wavefront renderer's
//! scene is flattened so that every stage can run as one tight loop over many rays, and, on a
//! GPU, without virtual calls).
//!
//! Shapes and materials describe themselves (`Geometry::flatten`, `MaterialModel::flat`), so
//! the scene file is parsed, and transforms and instances applied, exactly as for the
//! recursive tracer. The skysphere stays an object, evaluated for rays that escape. What can't
//! be flattened (procedural shapes, CSG, media, spectral and motion-blurred
//! renders) is reported, and the scene renders the usual way.
//!
//! A shape that isn't primitives (an ocean, a terrain, a combined shape: anything whose
//! `flatten` is None) doesn't stop a scene being flattened either. It is kept whole, as a
//! shape the scene's own code intersects (`FlatScene::shapes`), tested after the primitives
//! as the planes are; its hits carry what its material may ask of them (`Hit::face`, `part`).
//! The CPU's integrator renders such scenes; the GPU takes those of the kinds it has a kernel
//! for and says which it hasn't (`gpu::Buffers::build`). Only what lets light through to
//! shadow rays in part (transparent water, media) is still refused: the stages' shadow rays
//! are blocked or not.
//!
//! A material that isn't data (textured, layered, procedural: anything whose `flat` is None)
//! doesn't stop a scene being flattened if its shape can be. It is kept as `FlatMaterial::Host`,
//! naming its object, and a path that hits it is shaded by the scene's own material, as the
//! recursive tracer would (`integrator::host_bounce`). That is the fallback the plan's
//! scheduler is for (plan.md sections 12 and 13; `scheduler`'s "CPU queue"): the stages cover
//! what has been ported, and the rest is a queue of its own served by the renderer's code.

use crate::bvh::BinaryBvh;
use crate::color::Color;
use crate::environment::Distribution1D;
use crate::intersection::RawIntersection;
use crate::na::Vector3;
use crate::ray::Ray;
use crate::scene::Scene;
use crate::shapes::bbox::BBox;
use std::f64::consts::PI;

/// The bounded primitives read from the kernels' packed buffer (`FlatScene::share_prims`):
/// its triangles, and the others (`Prim::Sphere`'s radius, a bumped triangle's map, the
/// analytic shapes' records are kept elsewhere there) as they were.
pub struct SharedPrims {
    count: usize,
    packed: std::sync::Arc<Vec<pathtrace::glam::Vec4>>,
    origin: Vector3<f64>,
    others: std::collections::HashMap<u32, Prim>,
}

impl SharedPrims {
    /// Primitive `i` (bounded): a triangle from its records (`pathtrace::pack_prim`: its first
    /// vertex in the test's, the others and its normals in its shading's, in the kernels' frame
    /// about `origin`; smooth if its `info.w`, in n0.w, is 1, or 2 for the sea's with normals).
    fn prim(&self, i: u32) -> Prim {
        if let Some(p) = self.others.get(&i) {
            return *p;
        }
        let (test, shading) = (pathtrace::PRIM_TEST as usize, pathtrace::PRIM_SHADING as usize);
        // (Every primitive's test record, then every one's shading record: the planes', the
        // shapes' and the prototypes' too.)
        let all = self.packed.len() / (test + shading);
        let t = &self.packed[i as usize * test..];
        let sh = &self.packed[all * test + i as usize * shading..];
        let at = |v: pathtrace::glam::Vec4| Vector3::new(v.x as f64, v.y as f64, v.z as f64);
        let v = [at(t[0]) + self.origin, at(sh[0]) + self.origin, at(sh[1]) + self.origin];
        let n = [at(sh[2]), at(sh[3]), at(sh[4])];
        let smooth = sh[2].w == 1. || (sh[2].w == 2. && n[0] != Vector3::zeros());
        Prim::Triangle { v, n: if smooth { TriangleCorners::Smooth(n) } else { TriangleCorners::Flat } }
    }
}

/// What a triangle has at its corners besides its vertices: nothing (flat), normals to
/// interpolate (smooth), or a leaf's texture coordinates (flat, a leaf's place on its leaf for
/// its texture, `pathtrace::leaf_uv`, which the kernels keep in its normals' place). One or
/// the other, so a triangle is no larger for either.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TriangleCorners {
    Flat,
    Smooth([Vector3<f64>; 3]),
    /// A leaf's: where on its leaf each corner is, and perhaps the corners' normals,
    /// octahedral in 16 bits a coordinate (`lod::encode_normal`), as the kernels keep them.
    Leaf([[f32; 2]; 3], Option<[[i16; 2]; 3]>),
}

impl TriangleCorners {
    /// The corners' normals, if they're a smooth triangle's.
    pub fn normals(&self) -> Option<[Vector3<f64>; 3]> {
        if let TriangleCorners::Smooth(n) = self { Some(*n) } else { None }
    }

    /// The normals to shade with: a smooth triangle's, or a leaf's.
    pub fn shading_normals(&self) -> Option<[Vector3<f64>; 3]> {
        match self {
            TriangleCorners::Smooth(n) => Some(*n),
            TriangleCorners::Leaf(_, Some(n)) => Some(n.map(crate::shapes::lod::decode_normal)),
            _ => None,
        }
    }

    pub fn uv(&self) -> Option<[[f32; 2]; 3]> {
        if let TriangleCorners::Leaf(t, _) = self { Some(*t) } else { None }
    }

    /// A leaf's corners' normals as kept.
    pub fn leaf_normals(&self) -> Option<[[i16; 2]; 3]> {
        if let TriangleCorners::Leaf(_, n) = self { *n } else { None }
    }

    /// The same, its second and third corners swapped (as a triangle's are when it's mirrored).
    pub fn swapped(&self) -> TriangleCorners {
        match self {
            TriangleCorners::Flat => TriangleCorners::Flat,
            TriangleCorners::Smooth(n) => TriangleCorners::Smooth([n[0], n[2], n[1]]),
            TriangleCorners::Leaf(t, n) => TriangleCorners::Leaf([t[0], t[2], t[1]], n.map(|n| [n[0], n[2], n[1]])),
        }
    }
}

/// A primitive shape.
#[derive(Clone, Copy, Debug)]
pub enum Prim {
    /// A triangle, with a normal per vertex for smooth shading if it has them. Its geometric
    /// normal follows the winding, (v1 - v0) × (v2 - v0). A flat one may have texture
    /// coordinates of its own at its corners (a leaf's place on its leaf, for its texture,
    /// `pathtrace::leaf_uv`), which the kernels keep in its normals' place.
    Triangle { v: [Vector3<f64>; 3], n: TriangleCorners },
    /// A triangle shaded by a bump map (a displaced terrain's cell diced coarser than its
    /// pixels): its vertices, their normals (in single precision, to keep `Prim` no larger:
    /// for baking at vertices, and for a plain triangle if the shape has no map after all),
    /// where each is on its face (0 to 1 each way), and the map, `FlatScene::bump_maps[map]` (`NO_BUMP_MAP` from the
    /// shape, until the flattening asks it for its face's, `Geometry::bump_map`).
    Bumped { v: [Vector3<f64>; 3], n: [[f32; 3]; 3], uv: [[f32; 2]; 3], map: u32 },
    Sphere { center: Vector3<f64>, radius: f64 },
    /// The infinite plane y = `y`, its normal facing each ray (as `Plane`); kept out of the BVH.
    Plane { y: f64 },
    /// A copy of a prototype (`FlatScene::instances`), in the tree by its box: the kernels go
    /// into the prototype's own tree there (`pathtrace::PRIM_INSTANCE`).
    Instance { index: u32, bounds: BBox },
    /// A torus of major radius 1 and minor radius `minor` (less than 1) about its y axis
    /// (`algebraic::Torus`), moved by `to_world`: exactly, by its quartic here, and in the
    /// kernels by marching its distance (`pathtrace::PRIM_TORUS`). Never a light.
    Torus { to_world: crate::na::Affine3<f64>, minor: f64 },
    /// A truncated cone (`cone::Cone`, a cylinder if its radii are equal) of height 1 up its
    /// y axis from the origin, of radius `base` there and `cap` at the top, closed by discs
    /// unless `open`, moved by `to_world`: exactly, by its quadratic, here and in the kernels
    /// (`pathtrace::PRIM_CONE`). Never a light (as a light it is tessellated).
    Cone { to_world: crate::na::Affine3<f64>, base: f64, cap: f64, open: bool },
    /// A segment of a Bézier curve (`curve::Curves`): its control points `cp`, from u `u[0]` to
    /// `u[1]` along the curve, which is `width[0]` wide at its start and `width[1]` at its end,
    /// split as finely as `eps` says, of `kind` (`CURVE_FLAT`, `CURVE_CYLINDER`, `CURVE_RIBBON`
    /// with its `normals` at its start and end): exactly as the curve's own code finds it
    /// (`curve::segment_hit`), here and in the kernels (`pathtrace::PRIM_CURVE`). Never a light.
    Curve { cp: [Vector3<f64>; 4], width: [f64; 2], u: [f32; 2], eps: f32, kind: u8, normals: [[f32; 3]; 2] },
}

/// `Prim::Bumped`'s map before the flattening has found it.
pub const NO_BUMP_MAP: u32 = u32::MAX;

/// A flat curve's `kind` (`Prim::Curve`): facing the ray; a cylinder's; a ribbon's.
pub const CURVE_FLAT: u8 = 0;
pub const CURVE_CYLINDER: u8 = 1;
pub const CURVE_RIBBON: u8 = 2;

/// The shape a set's copies share (a scatter's boulder), flattened once in its own space:
/// its triangles in the order of its own tree, each one's face, and its material.
pub struct Prototype {
    pub prims: Vec<Prim>,
    pub faces: Vec<u32>,
    /// Each triangle's cluster in `FlatScene::clusters`, if it is a card, else `NOT_CARD`.
    pub cluster: Vec<u32>,
    /// Each triangle's material, where they differ (a forest's bark and leaves, by part:
    /// `MaterialModel::face_parts`); empty where all are `material`.
    pub materials: Vec<u32>,
    pub material: u32,
    pub bvh: BinaryBvh,
}

/// A copy of a prototype: where it is (its map from the prototype's space to the world), and
/// how the faces its hits report become the copy's: (face & `keep`) | `add` (a scatter's
/// copies carry their part in a face's high bits, `forest::PartOf`).
pub struct Instance {
    pub prototype: u32,
    pub to_world: crate::na::Affine3<f64>,
    pub keep: u32,
    pub add: u32,
}

/// `FlatCards::cluster` of a primitive that is no card.
pub const NOT_CARD: u32 = u32::MAX;

/// A cluster of pieces a card stands for (`shapes::lod::CardSet`): a hit on one of its cards is
/// shaded as one of its constituents, chosen by the area each shows the ray
/// (`lod::choose_among`); and if it is `own`, a ray leaving one of its cards passes its other
/// cards, unless its leaves stop it first, with the chance 1 - `lit` (`CardSet::stopped`).
#[derive(Clone, Debug)]
pub struct FlatCluster {
    pub lit: f64,
    pub own: bool,
    pub items: Vec<crate::shapes::lod::Constituent>,
}

/// A shape's primitives with their faces (as `Geometry::flatten_faces`), which of them are
/// cards (`cluster`: an index into `clusters` or `NOT_CARD`), and the clusters.
#[derive(Default)]
pub struct FlatCards {
    pub prims: Vec<(Prim, u32)>,
    pub cluster: Vec<u32>,
    pub clusters: Vec<FlatCluster>,
}

impl FlatCards {
    /// Primitives none of which is a card.
    pub fn plain(prims: Vec<(Prim, u32)>) -> FlatCards {
        FlatCards { cluster: vec![NOT_CARD; prims.len()], prims, clusters: Vec::new() }
    }

    /// `other`'s after these, its clusters numbered after these'.
    pub fn append(&mut self, other: FlatCards) {
        let first = self.clusters.len() as u32;
        self.prims.extend(other.prims);
        self.cluster.extend(other.cluster.into_iter().map(|c| if c == NOT_CARD { c } else { c + first }));
        self.clusters.extend(other.clusters);
    }

    /// With every face, the primitives' and the constituents', changed by `f`.
    pub fn map_faces(mut self, f: impl Fn(u32) -> u32) -> FlatCards {
        for (_, face) in &mut self.prims {
            *face = f(*face);
        }
        for c in &mut self.clusters {
            for k in &mut c.items {
                k.face = f(k.face);
            }
        }
        self
    }

    pub fn has_cards(&self) -> bool {
        !self.clusters.is_empty()
    }
}

/// How many segments around a tessellated circle (`Geometry::tessellate`): its chords are
/// within 0.2% of its radius, and the triangles are scaled to the shape's area.
pub const TESSELLATION: usize = 48;

/// The triangles of a sphere tessellated in rings (`Geometry::tessellate`), facing outwards,
/// scaled about its centre so that their area is the sphere's.
pub fn sphere_triangles(center: &Vector3<f64>, radius: f64) -> Vec<(Prim, u32)> {
    let (around, rings) = (TESSELLATION, TESSELLATION / 2);
    let at = |i: usize, j: usize| {
        let (theta, phi) = (std::f64::consts::PI * j as f64 / rings as f64, 2. * std::f64::consts::PI * i as f64 / around as f64);
        Vector3::new(theta.sin() * phi.cos(), theta.cos(), theta.sin() * phi.sin())
    };
    let mut unit = Vec::new();
    for j in 0..rings {
        for i in 0..around {
            let (a, b, c, d) = (at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1));
            if j > 0 {
                unit.push([a, b, d]);
            }
            if j + 1 < rings {
                unit.push([b, c, d]);
            }
        }
    }
    let area: f64 = unit.iter().map(|v| (v[1] - v[0]).cross(&(v[2] - v[0])).norm() / 2.).sum();
    let r = radius * (4. * std::f64::consts::PI / area).sqrt();
    unit.into_iter().map(|v| {
        // (Wound to face away from the centre.)
        let mut v = v.map(|p| center + p * r);
        if (v[1] - v[0]).cross(&(v[2] - v[0])).dot(&(v[0] - center)) < 0. {
            v.swap(1, 2);
        }
        (Prim::Triangle { v, n: TriangleCorners::Flat }, 0)
    }).collect()
}

/// The camera's view as the planes through its eye and each side of the image, facing in, if
/// it has one (a perspective camera, of less than a half turn each way).
struct View {
    eye: Vector3<f64>,
    planes: [Vector3<f64>; 4],
}

/// How far past the image's edges, as a fraction of the distance, `View::holds` reaches.
const VIEW_MARGIN: f64 = 0.1;

fn view(s: &Scene) -> Option<View> {
    let ray = |x: f64, y: f64| s.camera.get_ray(x, y, 0., 0.);
    let centre = ray(0.5, 0.5);
    let corners = [ray(0., 0.), ray(1., 0.), ray(1., 1.), ray(0., 1.)].map(|r| r.rd.normalize());
    let d = centre.rd.normalize();
    let planes: [Vector3<f64>; 4] = std::array::from_fn(|i| {
        let n = corners[i].cross(&corners[(i + 1) % 4]);
        if n.dot(&d) < 0. { -n } else { n }
    });
    // (Not where the sides meet in a line, or don't hold the middle: an orthographic or
    // spherical camera.)
    let sound = planes.iter().all(|n| n.norm() > 1e-6 && n.normalize().dot(&d) > 1e-3);
    sound.then(|| View { eye: centre.ro, planes: planes.map(|n| n.normalize()) })
}

impl View {
    /// Whether a piece about `p` of size `size` may be seen.
    fn holds(&self, p: &Vector3<f64>, size: f64) -> bool {
        let to = p - self.eye;
        let reach = VIEW_MARGIN * to.norm() + size;
        self.planes.iter().all(|n| n.dot(&to) >= -reach)
    }
}

/// A phase of the render's report (`report::phase`), named when it ends if it took long
/// enough to matter.
struct SlowPhase<F: Fn() -> String> {
    began: web_time::Instant,
    name: F,
}

impl<F: Fn() -> String> Drop for SlowPhase<F> {
    fn drop(&mut self) {
        let seconds = self.began.elapsed().as_secs_f64();
        if seconds > 0.25 {
            crate::report::phase((self.name)(), seconds);
        }
    }
}

/// Whether a shape can be sampled as a light (`Geometry::sample_from`), as from a point well
/// outside it: not only that it says it has an area.
fn samples_itself(g: &(dyn crate::shapes::geometry::Geometry + Sync + Send)) -> bool {
    let b = g.bounds();
    let size = (b.max - b.min).norm();
    g.surface_area() > 0. && size.is_finite() && g.sample_from(&(b.max.coords + Vector3::repeat(size + 1.)), [0.3, 0.6, 0.5]).is_some()
}

/// The area of `prims`' triangles.
pub fn triangles_area(prims: &[(Prim, u32)]) -> f64 {
    prims.iter().map(|(p, _)| match p {
        Prim::Triangle { v, .. } | Prim::Bumped { v, .. } => (v[1] - v[0]).cross(&(v[2] - v[0])).norm() / 2.,
        _ => 0.,
    }).sum()
}

/// The nearest a shape its own code intersects is asked for a hit: such shapes find their
/// surfaces by marching or iterating, and a ray leaving one starts within that error of it.
pub(crate) const MIN_SHAPE: f64 = 1e-9;

/// A surface hit: distance, point, geometric normal, and the normal to shade with.
#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub dist: f64,
    pub point: Vector3<f64>,
    pub geometric: Vector3<f64>,
    pub shading: Vector3<f64>,
    pub prim: u32,
    /// Which face and part of its object was hit, for a material that asks (`Geometry::uv`,
    /// `Medium::part`): a primitive's place among its object's, or what a shape the scene's
    /// own code intersects reported.
    pub face: u32,
    pub part: u32,
}

impl Prim {
    pub fn bounds(&self) -> BBox {
        match self {
            Prim::Triangle { v, .. } | Prim::Bumped { v, .. } => BBox::new(v[0].inf(&v[1]).inf(&v[2]), v[0].sup(&v[1]).sup(&v[2])),
            Prim::Sphere { center, radius } => BBox::new(center - Vector3::repeat(*radius), center + Vector3::repeat(*radius)),
            Prim::Plane { .. } => BBox::new(Vector3::repeat(f64::MIN), Vector3::repeat(f64::MAX)),
            Prim::Instance { bounds, .. } => *bounds,
            Prim::Torus { to_world, minor } => transformed_box(&Prim::torus_box(*minor), to_world),
            Prim::Cone { to_world, base, cap, .. } => {
                let r = base.max(*cap);
                transformed_box(&BBox::new(Vector3::new(-r, 0., -r), Vector3::new(r, 1., r)), to_world)
            },
            // Its control points' hull, widened by half its width.
            Prim::Curve { cp, width, u, .. } => {
                let w = |t: f32| width[0] * (1. - t as f64) + width[1] * t as f64;
                let half = Vector3::repeat(w(u[0]).max(w(u[1])) / 2.);
                let lo = cp.iter().fold(Vector3::repeat(f64::MAX), |a, p| a.inf(p));
                let hi = cp.iter().fold(Vector3::repeat(f64::MIN), |a, p| a.sup(p));
                BBox::new(lo - half, hi + half)
            },
        }
    }

    /// A curve's kind (`Prim::Curve`) as the curve's own code has it.
    pub fn curve_kind(kind: u8, normals: &[[f32; 3]; 2]) -> crate::shapes::curve::CurveKind {
        use crate::shapes::curve::CurveKind;
        let v = |n: &[f32; 3]| Vector3::new(n[0] as f64, n[1] as f64, n[2] as f64);
        match kind {
            CURVE_CYLINDER => CurveKind::Cylinder,
            CURVE_RIBBON => CurveKind::Ribbon(v(&normals[0]), v(&normals[1])),
            _ => CurveKind::Flat,
        }
    }

    /// Whether this is a shape the kernels intersect by its own formula (a torus, a cone), which
    /// they don't sample as a light.
    pub fn is_analytic(&self) -> bool {
        matches!(self, Prim::Torus { .. } | Prim::Cone { .. } | Prim::Curve { .. })
    }

    /// A unit torus's box, of minor radius `minor`.
    pub fn torus_box(minor: f64) -> BBox {
        BBox::new(Vector3::new(-1. - minor, -minor, -1. - minor), Vector3::new(1. + minor, minor, 1. + minor))
    }

    pub fn area(&self) -> f64 {
        match self {
            Prim::Triangle { v, .. } | Prim::Bumped { v, .. } => (v[1] - v[0]).cross(&(v[2] - v[0])).norm() / 2.,
            Prim::Sphere { radius, .. } => 4. * PI * radius * radius,
            Prim::Plane { .. } => f64::INFINITY,
            // (Never lights.)
            Prim::Instance { .. } | Prim::Torus { .. } | Prim::Cone { .. } | Prim::Curve { .. } => 0.,
        }
    }

    /// The nearest hit along the ray (unit direction) within (min, max): distance, geometric
    /// and shading normals.
    pub fn intersect(&self, r: &Ray, min: f64, max: f64) -> Option<(f64, Vector3<f64>, Vector3<f64>)> {
        match self {
            // (Its map's normal is the flattening's to give: `FlatScene::refine`.)
            Prim::Bumped { v, .. } => Prim::Triangle { v: *v, n: TriangleCorners::Flat }.intersect(r, min, max),
            Prim::Triangle { v, n, .. } => {
                // Möller and Trumbore.
                let (e1, e2) = (v[1] - v[0], v[2] - v[0]);
                let p = r.rd.cross(&e2);
                let det = e1.dot(&p);
                if det.abs() < 1e-14 {
                    return None;
                }
                let inv = 1. / det;
                let s = r.ro - v[0];
                let b1 = s.dot(&p) * inv;
                if !(0. ..=1.).contains(&b1) {
                    return None;
                }
                let q = s.cross(&e1);
                let b2 = r.rd.dot(&q) * inv;
                if b2 < 0. || b1 + b2 > 1. {
                    return None;
                }
                let t = e2.dot(&q) * inv;
                if t <= min || t >= max {
                    return None;
                }
                let g = e1.cross(&e2).normalize();
                let shading = match n.shading_normals() {
                    Some(n) => (n[0] * (1. - b1 - b2) + n[1] * b1 + n[2] * b2).try_normalize(1e-12).unwrap_or(g),
                    None => g,
                };
                Some((t, g, shading))
            },
            Prim::Sphere { center, radius } => {
                let oc = r.ro - center;
                let b = oc.dot(&r.rd);
                let c = oc.norm_squared() - radius * radius;
                let disc = b * b - c;
                if disc < 0. {
                    return None;
                }
                let sq = disc.sqrt();
                let t = [-b - sq, -b + sq].into_iter().find(|t| *t > min && *t < max)?;
                let n = (r.ro + r.rd * t - center) / *radius;
                Some((t, n, n))
            },
            Prim::Plane { y } => {
                if r.rd.y.abs() < 1e-14 {
                    return None;
                }
                let t = (y - r.ro.y) / r.rd.y;
                if t <= min || t >= max {
                    return None;
                }
                // Facing the ray, as `Plane::intersects`: a plane has no inside, so emitters on
                // it shine both ways, and glass is always entered.
                let n = Vector3::new(0., if r.rd.y > 0. { -1. } else { 1. }, 0.);
                Some((t, n, n))
            },
            // (Its prototype's triangles are found through it: `FlatScene::refine`.)
            Prim::Instance { .. } => None,
            Prim::Torus { to_world, minor } => Prim::in_own_space(to_world, &crate::shapes::algebraic::Torus::new(1., *minor), r, min, max),
            Prim::Cone { to_world, base, cap, open } => {
                let cone = crate::shapes::cone::Cone::new(Vector3::zeros(), *base, Vector3::y(), *cap, *open);
                Prim::in_own_space(to_world, &cone, r, min, max)
            },
            // By the curve's own code, along the unit ray; its tangent from the segment's points.
            Prim::Curve { cp, width, u, eps, kind, normals } => {
                let scale = r.rd.norm();
                let unit = Ray { ro: r.ro, rd: r.rd / scale };
                let kind = Prim::curve_kind(*kind, normals);
                let range = [u[0] as f64, u[1] as f64];
                let (t, along, across) = crate::shapes::curve::segment_hit(cp, *width, range, *eps as f64, kind, &unit, min * scale, max * scale)?;
                let local = if range[1] > range[0] { (along - range[0]) / (range[1] - range[0]) } else { 0. };
                let (_, tangent) = crate::shapes::curve::evaluate(cp, local.clamp(0., 1.));
                let n = crate::shapes::curve::normal_from(tangent, kind, &unit, along, across);
                Some((t / scale, n, n))
            },
        }
    }

    /// The nearest hit within (min, max) on `shape`, moved by `to_world`: found in its own
    /// space by its own code, the ray's direction kept as it is mapped, so that a distance
    /// along it is the same in both; its normal brought out.
    fn in_own_space(to_world: &crate::na::Affine3<f64>, shape: &dyn crate::shapes::geometry::Geometry, r: &Ray, min: f64, max: f64) -> Option<(f64, Vector3<f64>, Vector3<f64>)> {
        let inverse = to_world.try_inverse()?;
        let local = Ray { ro: inverse.transform_point(&crate::na::Point3::from(r.ro)).coords, rd: inverse.transform_vector(&r.rd) };
        let scale = local.rd.norm();
        let hit = shape.crossings(&local).into_iter().map(|h| (h.dist / scale, h.normal)).find(|(t, _)| *t > min && *t < max)?;
        let linear = to_world.matrix().fixed_view::<3, 3>(0, 0).into_owned();
        let n = (linear.try_inverse()?.transpose() * hit.1).normalize();
        Some((hit.0, n, n))
    }

    /// A point uniformly distributed over the surface by area, and its geometric normal.
    pub fn sample(&self, u: [f64; 2]) -> (Vector3<f64>, Vector3<f64>) {
        match self {
            Prim::Triangle { v, .. } | Prim::Bumped { v, .. } => {
                let su = u[0].sqrt();
                let (b1, b2) = (1. - su, u[1] * su);
                let p = v[0] * b1 + v[1] * b2 + v[2] * (1. - b1 - b2);
                (p, (v[1] - v[0]).cross(&(v[2] - v[0])).normalize())
            },
            Prim::Sphere { center, radius } => {
                let n = crate::geometry::point_on_unit_sphere(u[0], u[1]);
                (center + n * *radius, n)
            },
            Prim::Plane { y } => (Vector3::new(0., *y, 0.), Vector3::new(0., 1., 0.)),
            Prim::Instance { .. } | Prim::Torus { .. } | Prim::Cone { .. } | Prim::Curve { .. } => unreachable!("never a light"),
        }
    }

    /// This primitive moved by an affine transformation; None for a sphere scaled unevenly.
    pub fn transformed(&self, t: &crate::na::Affine3<f64>) -> Option<Prim> {
        let point = |p: &Vector3<f64>| t.transform_point(&crate::na::Point3::from(*p)).coords;
        let linear = t.matrix().fixed_view::<3, 3>(0, 0).into_owned();
        let normal_matrix = linear.try_inverse()?.transpose();
        match self {
            Prim::Triangle { v, n } => {
                let v = [point(&v[0]), point(&v[1]), point(&v[2])];
                let n = match n {
                    TriangleCorners::Smooth(n) => TriangleCorners::Smooth(n.map(|n| (normal_matrix * n).normalize())),
                    TriangleCorners::Leaf(t, Some(n)) => TriangleCorners::Leaf(*t, Some(n.map(|n|
                        crate::shapes::lod::encode_normal(&(normal_matrix * crate::shapes::lod::decode_normal(n)).normalize())))),
                    other => *other,
                };
                // A mirroring transformation reverses the winding, and with it the geometric
                // normal, which must still point the way the transformed normal does (as
                // `Transform`'s normal matrix keeps it): swap two corners.
                Some(if linear.determinant() < 0. {
                    Prim::Triangle { v: [v[0], v[2], v[1]], n: n.swapped() }
                } else {
                    Prim::Triangle { v, n }
                })
            },
            Prim::Bumped { v, n, uv, map } => {
                let v = [point(&v[0]), point(&v[1]), point(&v[2])];
                let n = n.map(|n| {
                    let m = (normal_matrix * Vector3::new(n[0] as f64, n[1] as f64, n[2] as f64)).normalize();
                    [m.x as f32, m.y as f32, m.z as f32]
                });
                Some(if linear.determinant() < 0. {
                    Prim::Bumped { v: [v[0], v[2], v[1]], n: [n[0], n[2], n[1]], uv: [uv[0], uv[2], uv[1]], map: *map }
                } else {
                    Prim::Bumped { v, n, uv: *uv, map: *map }
                })
            },
            Prim::Sphere { center, radius } => {
                let gram = linear.transpose() * linear;
                let s2 = gram.trace() / 3.;
                ((gram - crate::na::Matrix3::identity() * s2).norm() <= 1e-9 * s2)
                    .then(|| Prim::Sphere { center: point(center), radius: radius * s2.sqrt() })
            },
            Prim::Torus { to_world, minor } => Some(Prim::Torus { to_world: t * to_world, minor: *minor }),
            Prim::Cone { to_world, base, cap, open } => Some(Prim::Cone { to_world: t * to_world, base: *base, cap: *cap, open: *open }),
            // (A curve's width scales with it, so only evenly; a ribbon's normals turn with it.)
            Prim::Curve { cp, width, u, eps, kind, normals } => {
                let gram = linear.transpose() * linear;
                let s2 = gram.trace() / 3.;
                ((gram - crate::na::Matrix3::identity() * s2).norm() <= 1e-9 * s2).then(|| {
                    let k = s2.sqrt();
                    let turn = |n: &[f32; 3]| {
                        let m = (normal_matrix * Vector3::new(n[0] as f64, n[1] as f64, n[2] as f64)).normalize();
                        [m.x as f32, m.y as f32, m.z as f32]
                    };
                    Prim::Curve { cp: cp.map(|p| point(&p)), width: width.map(|w| w * k), u: *u, eps: (*eps as f64 * k) as f32, kind: *kind, normals: [turn(&normals[0]), turn(&normals[1])] }
                })
            },
            Prim::Plane { .. } | Prim::Instance { .. } => None,
        }
    }
}

/// A material as data.
#[derive(Clone, Debug)]
pub enum FlatMaterial {
    Diffuse { albedo: Color },
    Plastic { albedo: Color, refractive_index: f64, roughness: f64 },
    Dielectric { refractive_index: f64, tint: Color },
    Conductor { optics: crate::material::conductor::Optics, roughness: f64 },
    /// The `metal` material: GGX with Schlick's Fresnel from `albedo`.
    Specular { albedo: Color, roughness: f64 },
    Emitter { radiance: Color, two_sided: bool },
    /// Two materials in a checkerboard across x and z (`CheckeredYPlane`).
    Checker { m1: Box<FlatMaterial>, m2: Box<FlatMaterial>, xsize: f64, zsize: f64 },
    /// A material that isn't data: `FlatScene::hosts[object]`'s own, asked through
    /// `MaterialModel::scatter` as the recursive tracer does.
    Host { object: u32 },
    /// The procedural rock (`material::rock::Rock::export`; `pathtrace::MAT_ROCK`).
    Rock { record: Vec<f32> },
    /// A leaf (`material::leaf::Leaf`; `pathtrace::MAT_LEAF`): diffuse both ways under a glossy
    /// coat; healthy, or each leaf (by its face) as far into autumn or dead as its state says.
    Leaf { reflectance: Color, transmittance: Color, refractive_index: f64, roughness: f64, seasons: Option<LeafSeasons>, texture: Option<crate::material::leaf::LeafTexture> },
}

impl FlatMaterial {
    /// The material at `p`: itself, or for a checkerboard, the square's (as `CheckeredYPlane`).
    pub fn at(&self, p: &Vector3<f64>) -> &FlatMaterial {
        match self {
            FlatMaterial::Checker { m1, m2, xsize, zsize } => {
                let zig = if (p.x.abs() / xsize) as i32 % 2 == 0 { p.x > 0. } else { p.x <= 0. };
                let zag = if (p.z.abs() / zsize) as i32 % 2 == 0 { p.z > 0. } else { p.z <= 0. };
                if zig != zag { m1.at(p) } else { m2.at(p) }
            },
            m => m,
        }
    }

    pub fn emitted(&self, n: &Vector3<f64>, towards: &Vector3<f64>) -> Color {
        match self {
            FlatMaterial::Emitter { radiance, two_sided } if *two_sided || towards.dot(n) > 0. => *radiance,
            _ => Color::black(),
        }
    }
}

/// A leaf's colours through the seasons and each of its leaves' state (`Leaf::color`).
#[derive(Clone, Debug)]
pub struct LeafSeasons {
    pub autumn: crate::material::leaf::LeafColor,
    pub autumn_sun: crate::material::leaf::LeafColor,
    pub dead: crate::material::leaf::LeafColor,
    pub states: std::sync::Arc<Vec<crate::material::leaf::LeafState>>,
}

/// `FlatScene::prim_cover` of a primitive not shaded at its vertices.
pub const NO_COVER: u32 = u32::MAX;

/// A triangle is shaded at its vertices only if its longest edge spans no more than this many
/// pixels from the camera: the displaced patches, diced a pixel apart, are; the clipmap's
/// rings further out, whose vertices are many pixels apart, would blur the cover's edges
/// (snow, rock bands: a mean FLIP of 0.02 on terrain-alpine), and are shaded at their hits.
pub const BAKE_PIXELS: f64 = 2.;

/// A vertex a landscape's ground may be shaded at (`plan_bake`): which of the baking objects
/// it is of (`Baking::objects`), its position and normal, and its first triangle's face.
type Pending = (u32, Vector3<f64>, Vector3<f64>, u32);

/// The vertices the flattening may bake (`plan_bake`), baked once the scene's tree is built
/// and only where camera rays meet them (`bake_seen`).
#[derive(Default)]
struct Baking {
    objects: Vec<std::sync::Arc<crate::sceneobject::SceneObject>>,
    pending: Vec<Pending>,
}

/// Marks a triangle's first corner (`FlatScene::prim_cover`) as of a coarse bake, for paths
/// after a diffuse or glossy bounce only (`pathtrace::COVER_COARSE`): in `plan_bake`, one that
/// may not be baked finely, being too large on the screen (`BAKE_PIXELS`) or out of the
/// camera's view; after `bake_seen`, one that wasn't.
pub const COVER_COARSE: u32 = pathtrace::COVER_COARSE;

/// The vertices of `prims`, an object's (`o`), to be shaded at baking, once a vertex
/// (`baking` gains them): each triangle's corners' indices into `baking.pending`, in order,
/// the first marked `COVER_COARSE` for one too large on the screen (`BAKE_PIXELS`) or out of
/// the camera's view, which may be baked only coarsely.
/// None if its medium doesn't bake (most don't: only a landscape's ground is shaded at its
/// vertices), found at the first vertex. Vertices are shared between triangles by their
/// position, and each is baked with its own normal and its first triangle's face (for where it
/// was displaced from).
fn plan_bake(s: &Scene, o: &std::sync::Arc<crate::sceneobject::SceneObject>, prims: &[(Prim, u32)],
             baking: &mut Baking) -> Option<Vec<[u32; 3]>> {
    // (`RAYS_SHADE_AT_HITS=1` shades every hit by its material, to compare.)
    if std::env::var_os("RAYS_SHADE_AT_HITS").is_some() {
        return None;
    }
    let (v, n) = prims.iter().find_map(|(p, _)| corners(p))?;
    o.medium.bake_at(&baking_at(o, v[0], n[0], prims[0].1), s)?;
    // The camera's position and the angle a pixel subtends, at the image's middle.
    // (`Camera::get_ray` takes the image's coordinates from 0 to 1: in pixels, the two rays
    // were far off the image, the angle between them many pixels', and nearly every triangle
    // of a landscape baked, 1.2 million vertices for 40 s.)
    let w = s.image.width as f64;
    let (a, b) = (s.camera.get_ray(0.5, 0.5, 0., 0.), s.camera.get_ray(0.5 + 1. / w, 0.5, 0., 0.));
    let (eye, pixel) = (a.ro, a.rd.normalize().angle(&b.rd.normalize()).max(1e-12));
    // And in the camera's view: most of a landscape's triangles, all of the planet's patches,
    // are off the image, and paths reach few of them (shaded at their hits when they do).
    let seen = view(s);
    let small = |v: &[Vector3<f64>; 3]| {
        let size = (v[1] - v[0]).norm().max((v[2] - v[1]).norm()).max((v[0] - v[2]).norm());
        let centre = (v[0] + v[1] + v[2]) / 3.;
        let distance = (centre - eye).norm();
        size <= BAKE_PIXELS * pixel * distance && seen.as_ref().is_none_or(|f| f.holds(&centre, size))
    };
    let object = baking.objects.len() as u32;
    baking.objects.push(o.clone());
    // Each distinct vertex, by its position's bits.
    let mut index: std::collections::HashMap<[u64; 3], u32> = std::collections::HashMap::new();
    let mut out = Vec::with_capacity(prims.len());
    // (`RAYS_COARSE_BAKE=0` bakes none coarsely, leaving the rest to be shaded at their hits,
    // to compare.)
    let coarse = std::env::var_os("RAYS_COARSE_BAKE").is_none_or(|v| v != "0");
    for (p, face) in prims {
        let Some((v, n)) = corners(p) else { out.push([NO_COVER; 3]); continue };
        let fine = small(&v);
        if !fine && !coarse {
            out.push([NO_COVER; 3]);
            continue;
        }
        let mut c: [u32; 3] = std::array::from_fn(|k| {
            let key = [v[k].x.to_bits(), v[k].y.to_bits(), v[k].z.to_bits()];
            *index.entry(key).or_insert_with(|| { baking.pending.push((object, v[k], n[k], *face)); baking.pending.len() as u32 - 1 })
        });
        if !fine {
            c[0] |= COVER_COARSE;
        }
        out.push(c);
    }
    Some(out)
}

/// A triangle's corners and their normals.
type Corners = ([Vector3<f64>; 3], [Vector3<f64>; 3]);

/// A triangle's corners and their normals, for baking.
fn corners(p: &Prim) -> Option<Corners> {
    match p {
        Prim::Triangle { v, n, .. } => Some((*v, n.normals().unwrap_or_else(|| { let g = (v[1] - v[0]).cross(&(v[2] - v[0])).normalize(); [g, g, g] }))),
        Prim::Bumped { v, n, .. } => Some((*v, n.map(|n| Vector3::new(n[0] as f64, n[1] as f64, n[2] as f64)))),
        _ => None,
    }
}

/// A vertex of `o`'s as a hit, for its medium to bake.
fn baking_at(o: &std::sync::Arc<crate::sceneobject::SceneObject>, point: Vector3<f64>, normal: Vector3<f64>, face: u32) -> crate::intersection::Intersection<'_> {
    crate::intersection::Intersection { dist: 1., point, normal, face, object: o, part: 0 }
}

/// How wide the cells of a coarse bake (`bake_seen`) are, in their triangles' longest edges:
/// each cell's vertices share one cover, which paths after a diffuse bounce see blurred.
pub const COARSE_CELL: f64 = 4.;

/// Rays a pixel `bake_seen` casts, on a grid this many a side.
pub const BAKE_RAYS: usize = 2;

/// Bakes the vertices `plan_bake` chose of the triangles camera rays meet (`BAKE_RAYS` a
/// side a pixel through the tree over `bounded`, the whole scene's bounded primitives, so
/// what is hidden behind a ridge or under a nearer patch is passed over), into `covers`, and
/// points each such triangle's corners at them. Most of what the camera's view holds is
/// hidden: in a landscape seen from 250 m, a tenth of the 3.3 million vertices it held. Every
/// other triangle is baked coarsely (`Medium::bake_coarse_at`, its corners' fine covers where
/// they have them, else their cells' of a grid `COARSE_CELL` triangles wide; marked
/// `COVER_COARSE`), for paths after a diffuse or glossy bounce, whose
/// footprints are wide: a sharp path that meets one shades it at its hit, as it does a
/// triangle `NO_COVER`. Without these the paths' later vertices on the ground the camera
/// doesn't see were the host's, and made the render half as long again.
/// (`RAYS_BAKE_ALL=1` bakes all it chose finely, as before, to compare.)
fn bake_seen(s: &Scene, bvh: &BinaryBvh, bounded: &mut [(Prim, u32, u32, [u32; 3], u32)], baking: Baking,
             covers: &mut Vec<crate::material::model::Covered>) {
    use rayon::prelude::*;
    if baking.pending.is_empty() {
        return;
    }
    let began = web_time::Instant::now();
    let fine = |c: &[u32; 3]| c[0] != NO_COVER && c[0] & COVER_COARSE == 0;
    let mut needed = vec![false; baking.pending.len()];
    if std::env::var_os("RAYS_BAKE_ALL").is_some_and(|v| v != "0") {
        for b in bounded.iter().filter(|b| fine(&b.3)) {
            for c in b.3 {
                needed[c as usize] = true;
            }
        }
    } else {
        let (w, h) = (s.image.width * BAKE_RAYS, s.image.height * BAKE_RAYS);
        let hit: Vec<u32> = (0 .. w * h).into_par_iter().filter_map(|k| {
            // (Through the lens at a point of the ray's own, so which triangles are baked
            // doesn't depend on the threads' order.)
            crate::geometry::seed_rand(k as u64, 0x6261_6b65);
            let r = s.camera.get_ray((k % w) as f64 / w as f64 + 0.5 / w as f64, (k / w) as f64 / h as f64 + 0.5 / h as f64, 0., 0.);
            let r = Ray { ro: r.ro, rd: r.rd.normalize() };
            let (i, _) = bvh.nearest(&r, 0., f64::INFINITY, |i, best| bounded[i].0.intersect(&r, 0., best)
                .map(|(dist, normal, _)| crate::intersection::RawIntersection { dist, point: r.ro + r.rd * dist, normal, face: 0, part: 0 }))?;
            Some(i as u32)
        }).collect();
        for i in hit {
            if fine(&bounded[i as usize].3) {
                for c in bounded[i as usize].3 {
                    needed[c as usize] = true;
                }
            }
        }
        // And the triangles about them, sharing a corner: a landscape's triangles, a pixel or
        // two along their edges, are often a fraction of one in area seen obliquely, and a
        // fifth of a pixel's other samples fell on triangles none of its rays had met.
        let met = needed.clone();
        for b in bounded.iter().filter(|b| fine(&b.3)) {
            if b.3.iter().any(|&c| met[c as usize]) {
                for c in b.3 {
                    needed[c as usize] = true;
                }
            }
        }
    }
    // Each needed vertex's place in `covers`.
    let first = covers.len() as u32;
    let mut place = vec![NO_COVER; needed.len()];
    let mut chosen = Vec::new();
    for (k, _) in needed.iter().enumerate().filter(|(_, n)| **n) {
        place[k] = first + chosen.len() as u32;
        chosen.push(k);
    }
    let bake = |k: usize, coarse: bool| {
        let (o, point, normal, face) = baking.pending[k];
        let o = &baking.objects[o as usize];
        let at = baking_at(o, point, normal, face);
        if coarse { o.medium.bake_coarse_at(&at, s) } else { o.medium.bake_at(&at, s) }
            .unwrap_or_else(|| crate::material::model::Covered::bare(crate::material::model::Baked::diffuse(crate::color::Color::black())))
    };
    let baked: Vec<crate::material::model::Covered> = chosen.par_iter().map(|&k| bake(k, false)).collect();
    covers.extend(baked);
    let fine_vertices = chosen.len();
    // A triangle is baked finely if it may be and all its corners are; else coarsely, or
    // (`RAYS_COARSE_BAKE=0`) not at all.
    let coarse = std::env::var_os("RAYS_COARSE_BAKE").is_none_or(|v| v != "0");
    for b in bounded.iter_mut().filter(|b| fine(&b.3)) {
        let c = b.3.map(|c| place[c as usize]);
        b.3 = if !c.contains(&NO_COVER) { c } else if coarse { b.3.map(|c| c | COVER_COARSE) } else { [NO_COVER; 3] };
    }
    crate::report::phase(format!("flatten: {} of {} vertices shaded at baking, where camera rays meet them", fine_vertices, needed.len()), began.elapsed().as_secs_f64());
    // The rest coarsely: each vertex of a triangle that isn't baked finely, and not baked
    // finely already, takes the cover of the cell of a grid it is in, `COARSE_CELL` times its
    // triangle's longest edge (to the power of two above), baked once at the first such
    // vertex. (Marked at every corner until here; only the first's mark is kept.)
    let began = web_time::Instant::now();
    let first = covers.len() as u32;
    let mut chosen = Vec::new();
    let mut cells: std::collections::HashMap<(u32, i32, [i64; 3]), u32> = std::collections::HashMap::new();
    for b in bounded.iter().filter(|b| b.3[0] != NO_COVER && b.3[0] & COVER_COARSE != 0) {
        let Some((v, _)) = corners(&b.0) else { continue };
        let edge = (v[1] - v[0]).norm().max((v[2] - v[1]).norm()).max((v[0] - v[2]).norm());
        let level = (edge * COARSE_CELL).max(1e-9).log2().ceil() as i32;
        let size = 2f64.powi(level);
        for c in b.3 {
            let k = (c & !COVER_COARSE) as usize;
            if place[k] == NO_COVER {
                let (object, point, _, _) = baking.pending[k];
                let cell = (object, level, [point.x, point.y, point.z].map(|x| (x / size).floor() as i64));
                place[k] = *cells.entry(cell).or_insert_with(|| { chosen.push(k); first + chosen.len() as u32 - 1 });
            }
        }
    }
    let baked: Vec<crate::material::model::Covered> = chosen.par_iter().map(|&k| bake(k, true)).collect();
    covers.extend(baked);
    for b in bounded.iter_mut().filter(|b| b.3[0] != NO_COVER && b.3[0] & COVER_COARSE != 0) {
        let c = b.3.map(|c| place[(c & !COVER_COARSE) as usize]);
        b.3 = [c[0] | COVER_COARSE, c[1], c[2]];
    }
    if !chosen.is_empty() {
        crate::report::phase(format!("flatten: {} more covers baked coarsely, for diffuse paths", chosen.len()), began.elapsed().as_secs_f64());
    }
}

/// The flattened scene.
pub struct FlatScene {
    /// Bounded primitives, in the BVH's order, with their materials. Empty once they are
    /// shared with the kernels' packed buffer (`share_prims`): read them by `prim`, count
    /// them by `prim_count`.
    pub prims: Vec<Prim>,
    /// The primitives as the kernels hold them, once `prims` is given up for them.
    pub shared: Option<SharedPrims>,
    pub prim_material: Vec<u32>,
    pub bvh: BinaryBvh,
    /// Unbounded primitives (planes), and their materials.
    pub planes: Vec<(Prim, u32)>,
    pub materials: Vec<FlatMaterial>,
    /// Emitting primitives (indices into `prims`), chosen to sample by power.
    pub emitters: Vec<u32>,
    pub emitter_choice: Distribution1D,
    /// Each primitive's index in `emitters`, if it is one (and after the primitives and the
    /// planes, each shape's: a light the host samples).
    pub emitter_index: Vec<Option<u32>>,
    /// The skysphere, evaluated (by its material) for rays that escape.
    pub sky: Option<std::sync::Arc<crate::sceneobject::SceneObject>>,
    /// Objects that aren't primitives, intersected by their own code, and their materials. A
    /// hit's `prim` counts them after the primitives and the planes.
    pub shapes: Vec<(std::sync::Arc<crate::sceneobject::SceneObject>, u32)>,
    /// The sea's displaced part as triangles (`Ocean::flatten_parts`): its place in `shapes`,
    /// and its material, which those triangles have, and which they take their normal from
    /// the waves by (`pathtrace::normals`, `info.w` 2; `refine`).
    pub sea: Option<(usize, u32)>,
    /// The objects whose materials are `FlatMaterial::Host`.
    pub hosts: Vec<std::sync::Arc<crate::sceneobject::SceneObject>>,
    /// Where there are hosts: each primitive's place among its object's (its face, for
    /// `Geometry::uv`: a mesh flattens to its triangles in order). Empty otherwise.
    pub prim_face: Vec<u32>,
    /// Where some primitive is of a part of a combined shape (`Geometry::flatten_tagged`):
    /// each primitive's part, which the host shades by. Empty otherwise.
    pub prim_part: Vec<u32>,
    /// What covers the ground at each vertex of the triangles shaded at their vertices
    /// (`Medium::bake_at`; plan.md section 18), each vertex once.
    pub covers: Vec<crate::material::model::Covered>,
    /// Where there are any: each primitive's vertices' covers, indices into `covers` (in its
    /// corners' order), or `NO_COVER` for a primitive shaded at its hits.
    pub prim_cover: Vec<[u32; 3]>,
    /// Participating media, as data (`volume::Volume::flat`). The GPU's kernels track paths
    /// through them; this crate's own stages don't (`FlatScene::needs_kernels`).
    pub media: Vec<crate::volume::FlatMedium>,
    /// How many objects are lights the host shades (textured lights): primitives among
    /// `emitters`, whose light the host gives (`HostShapes::emitted`), which the GPU can't ask.
    pub host_emitters: usize,
    /// Whether the host shades every vertex and every escape (spectral rendering, media
    /// sampled equi-angularly), the kernels only finding the hits (`Kernels::batch_host`);
    /// every material is then the host's, and the kernels sample no lights.
    pub all_host: bool,
    /// The shapes sets of copies share, and their copies (`Prim::Instance`); the prototypes'
    /// triangles numbered after the primitives, the planes and the shapes, each prototype's
    /// first at `prototype_start`.
    pub prototypes: Vec<Prototype>,
    pub instances: Vec<Instance>,
    pub prototype_start: Vec<u32>,
    /// The clusters the prototypes' cards stand for (`Prototype::cluster`).
    pub clusters: Vec<FlatCluster>,
    /// The bump maps of the bumped triangles (`Prim::Bumped`).
    pub bump_maps: Vec<crate::shapes::geometry::BumpMap>,
}

/// The bump maps a shape's bumped primitives (`Prim::Bumped`) shade by, asked of it by their
/// faces and kept once each (by the texels and the matrix into the scene): each primitive
/// given its map's place in `maps`, or, if the shape has none for its face, made a plain
/// triangle with its normals.
fn resolve_bumps<'a>(g: &(dyn crate::shapes::geometry::Geometry + Sync + Send), prims: impl Iterator<Item = (&'a mut Prim, u32)>,
    maps: &mut Vec<crate::shapes::geometry::BumpMap>, kept: &mut std::collections::HashMap<(usize, [u64; 9]), u32>) {
    for (p, face) in prims {
        let Prim::Bumped { v, n, map, .. } = p else { continue };
        if *map != NO_BUMP_MAP { continue }
        match g.bump_map(face) {
            Some(b) => {
                let key = (std::sync::Arc::as_ptr(&b.texels) as usize, std::array::from_fn(|k| b.to_world[k].to_bits()));
                *map = *kept.entry(key).or_insert_with(|| { maps.push(b); maps.len() as u32 - 1 });
            },
            None => *p = Prim::Triangle { v: *v, n: TriangleCorners::Smooth(n.map(|n| Vector3::new(n[0] as f64, n[1] as f64, n[2] as f64))) },
        }
    }
}

/// A set's copies sorted into prototypes: each distinct shape's triangles with their faces,
/// and which each copy is of. None unless every shape flattens to triangles and some are shared
/// (otherwise the set flattens whole, as before).
struct Shared {
    prototypes: Vec<FlatCards>,
    /// How the faces of each prototype's copies become theirs, (keep, add) as `Instance`'s, in
    /// the bits that say a face's part (`forest::PART_SHIFT`): the same for all its copies.
    parts: Vec<(u32, u32)>,
    of: Vec<u32>,
}

/// A box about box `b` moved by `t`: about its eight corners moved.
fn transformed_box(b: &BBox, t: &crate::na::Affine3<f64>) -> BBox {
    (0..8).fold(BBox::empty(), |out, k| {
        let c = Vector3::new(if k & 1 == 0 { b.min.x } else { b.max.x }, if k & 2 == 0 { b.min.y } else { b.max.y }, if k & 4 == 0 { b.min.z } else { b.max.z });
        out.union_point(&t.transform_point(&crate::na::Point3::from(c)).coords)
    })
}

fn prototypes_of(copies: &[crate::shapes::geometry::Instanced]) -> Option<Shared> {
    // (A shape whose copies are of different parts, a scatter's species, a prototype for each:
    // its triangles' materials are its part's.)
    let part_bits = !((1u32 << crate::procedural::forest::PART_SHIFT) - 1);
    let mut seen: std::collections::HashMap<(*const (), u32, u32), u32> = std::collections::HashMap::new();
    let mut prototypes = Vec::new();
    let mut parts = Vec::new();
    let mut of = Vec::with_capacity(copies.len());
    for c in copies {
        let key = (std::sync::Arc::as_ptr(&c.shape) as *const (), c.keep & part_bits, c.add & part_bits);
        let k = match seen.get(&key) {
            Some(&k) => k,
            None => {
                let prims = c.shape.flatten_cards()?;
                if prims.prims.is_empty() || prims.prims.iter().any(|(p, _)| !matches!(p, Prim::Triangle { .. })) {
                    return None;
                }
                prototypes.push(prims);
                parts.push((key.1, key.2));
                seen.insert(key, prototypes.len() as u32 - 1);
                prototypes.len() as u32 - 1
            },
        };
        of.push(k);
    }
    // (Cards flatten only as prototypes: a set of them is kept so though nothing is shared.)
    (prototypes.len() < copies.len() || prototypes.iter().any(FlatCards::has_cards)).then_some(Shared { prototypes, parts, of })
}

impl FlatScene {
    /// Flatten a parsed scene, or say why it can't be.
    pub fn build(s: &Scene) -> Result<FlatScene, String> {
        // Spectral rendering, and media sampled equi-angularly along every ray, the kernels
        // have no code for: the host shades every vertex and every escape, as the path tracer
        // does (`FlatScene::all_host`; `integrator::Kernels::batch_host`), the kernels finding
        // the hits.
        FlatScene::build_with(s, s.render.spectral || crate::volume::any_equiangular(s))
    }

    /// The scene for the host to shade throughout (`all_host`), the kernels finding the hits:
    /// what a scene the kernels can't shade renders with, as it refuses nothing.
    pub fn build_host(s: &Scene) -> Result<FlatScene, String> {
        FlatScene::build_with(s, true)
    }

    fn build_with(s: &Scene, all_host: bool) -> Result<FlatScene, String> {
        let mut problems = Vec::new();
        // (With motion blur, what moves is the host's: a moving transform doesn't flatten. The
        // host sets each sample's time for what it does for the sample's path.)
        let mut sky = None;
        let mut materials: Vec<FlatMaterial> = Vec::new();
        // (Each with its material, its face, and its vertices' baked covers, if its object's
        // ground is shaded at vertices: indices into `covers`, `NO_COVER` otherwise.)
        // (And its part, of a medium of several: `prim_part`.)
        let mut bounded: Vec<(Prim, u32, u32, [u32; 3], u32)> = Vec::new();
        let mut sea: Option<(usize, u32)> = None;
        let mut covers: Vec<crate::material::model::Covered> = Vec::new();
        let mut baking = Baking::default();
        let mut hosts = Vec::new();
        let mut shapes = Vec::new();
        let mut planes: Vec<(Prim, u32)> = Vec::new();
        let mut bump_maps = Vec::new();
        let mut kept_maps = std::collections::HashMap::new();
        let mut media = Vec::new();
        // Why each medium the host walks isn't the kernels' (`host_media`).
        let mut host_media: Vec<String> = Vec::new();
        let mut host_emitters = 0;
        let mut prototypes: Vec<Prototype> = Vec::new();
        let mut clusters: Vec<FlatCluster> = Vec::new();
        let mut instances: Vec<Instance> = Vec::new();
        // The shapes (their places in `shapes`) that are lights the host samples.
        let mut host_lights: Vec<usize> = Vec::new();
        let objects = s.objects.items().iter().chain(s.objects.infinite_items.iter());
        let (mut shapes_seen, mut unflat_shapes, mut unflat_materials) = (0, 0, 0);
        // Which objects are in the way, for whoever wants the scene on the GPU: each by its
        // place in the scene file's `objects` and its kind of shape.
        let mut blocking: Vec<String> = Vec::new();
        let mut blocked = |o: &crate::sceneobject::SceneObject, why: &str| {
            let name = match s.source_index(o) {
                Some(i) => format!("objects[{}] ({}{})", i, o.geometry.kind(), why),
                None => format!("{}{}", o.geometry.kind(), why),
            };
            if !blocking.contains(&name) {
                blocking.push(name);
            }
        };
        for o in objects {
            // (An object slow to flatten, a landscape's millions of triangles, is a phase of the
            // render's report.)
            let _timed = SlowPhase { began: web_time::Instant::now(), name: || match s.source_index(o) {
                Some(i) => format!("flatten: objects[{}] ({})", i, o.geometry.kind()),
                None => format!("flatten: {}", o.geometry.kind()),
            } };
            shapes_seen += 1;
            if all_host {
                // Every object's material the host's, its shape primitives where it flattens
                // (lights too: the host samples them by their own shapes, as it does all
                // lights), the rest its own code's, media included.
                let prims = if o.geometry.is_stochastic() { None } else { o.geometry.flatten_faces() };
                if prims.is_none() && !o.geometry.is_stochastic() && o.medium.material_at(Vector3::zeros()).is_sky() {
                    sky = Some(o.clone());
                    continue;
                }
                hosts.push(o.clone());
                let index = materials.len() as u32;
                materials.push(FlatMaterial::Host { object: hosts.len() as u32 - 1 });
                match prims {
                    Some(prims) => for (p, face) in prims {
                        match p {
                            Prim::Plane { .. } => planes.push((p, index)),
                            _ => bounded.push((p, index, face, [NO_COVER; 3], 0)),
                        }
                    },
                    None => shapes.push((o.clone(), index)),
                }
                continue;
            }
            if o.geometry.is_stochastic() {
                let material = o.medium.material_at(Vector3::zeros());
                let why = match (o.geometry.medium(), material.medium()) {
                    (Some(volume), Some(scattering)) => match volume.flat(scattering) {
                        Ok(m) => {
                            media.push(m);
                            continue;
                        },
                        Err(why) => why,
                    },
                    _ => "not a medium the kernels know".to_string(),
                };
                // Otherwise walked by its own code, as a shape the host intersects: its
                // collisions are its vertices, which its material shades (`host_media`).
                let hostable = match o.geometry.medium() {
                    Some(volume) => volume.hostable(),
                    None if material.is_emitter() => Err("it emits"),
                    None => Ok(()),
                };
                match hostable {
                    Ok(()) => {
                        hosts.push(o.clone());
                        materials.push(FlatMaterial::Host { object: hosts.len() as u32 - 1 });
                        shapes.push((o.clone(), materials.len() as u32 - 1));
                        host_media.push(why);
                    },
                    Err(unhosted) => {
                        problems.push("participating media the kernels have no code for".to_string());
                        blocked(o, &if why == unhosted { format!(", a medium: {}", why) } else { format!(", a medium: {}, and {}", why, unhosted) });
                    },
                }
                continue;
            }
            // (A shape the kernels intersect by its own formula is never a light they sample: as
            // a light it is tessellated, or samples itself.)
            let emits = o.medium.material_at(Vector3::zeros()).is_emitter();
            let prims = match o.geometry.flatten_faces().filter(|p| !(emits && p.iter().any(|(q, _)| q.is_analytic()))) {
                Some(mut prims) => {
                    resolve_bumps(&*o.geometry, prims.iter_mut().map(|(p, f)| (p, *f)), &mut bump_maps, &mut kept_maps);
                    Some(prims)
                },
                // A light must be primitives, for the stages to sample by area: within a small
                // fraction of its surface if not exactly.
                None if o.medium.material_at(Vector3::zeros()).is_emitter() && o.medium.flat_material().is_some()
                    && let Some(prims) = o.geometry.tessellate() => Some(prims),
                None if o.medium.material_at(Vector3::zeros()).is_sky() => {
                    sky = Some(o.clone());
                    continue;
                },
                // (Light that passes it in part, the host's shadow rays let through as its own
                // code says: `HostShapes::transmittance`.)
                // Kept whole, for its own code to intersect.
                None => None,
            };
            // A light that can't be primitives but samples itself (a lightning channel) is a
            // shape the host intersects and samples (`HostShapes::sample_light`), its light the
            // host's to give (`HostShapes::emitted`).
            if prims.is_none() && o.medium.material_at(Vector3::zeros()).is_emitter() && samples_itself(&*o.geometry) && o.medium.part(1).is_none() {
                hosts.push(o.clone());
                host_emitters += 1;
                materials.push(FlatMaterial::Host { object: hosts.len() as u32 - 1 });
                shapes.push((o.clone(), materials.len() as u32 - 1));
                host_lights.push(shapes.len() - 1);
                continue;
            }
            // A set of copies of shared shapes (a scatter's boulders): each shape once, a
            // prototype, and each copy an instance of it, rather than every copy's triangles.
            if let Some(copies) = o.geometry.instances().filter(|_| o.medium.part(1).is_none())
                && !o.medium.material_at(Vector3::zeros()).is_emitter()
                && let Some(shared) = prototypes_of(&copies) {
                // (A card is shaded as one of its cluster's constituents, which the host
                // chooses: `FlatScene::constituent`.)
                let cards = shared.prototypes.iter().any(FlatCards::has_cards);
                // A material of parts (a forest's bark and leaves): each triangle its part's,
                // the kernels' where that is data; the rest the host's.
                let face_parts = o.medium.face_parts();
                let mut host: Option<u32> = None;
                let mut host_material = |materials: &mut Vec<FlatMaterial>, hosts: &mut Vec<std::sync::Arc<crate::sceneobject::SceneObject>>| *host.get_or_insert_with(|| {
                    hosts.push(o.clone());
                    materials.push(FlatMaterial::Host { object: hosts.len() as u32 - 1 });
                    materials.len() as u32 - 1
                });
                // (Else one material for all: the kernels' if it is data and there are no cards.)
                let whole = face_parts.is_none().then(|| match o.medium.flat_material().filter(|_| !cards) {
                    Some(m) => {
                        materials.push(m);
                        materials.len() as u32 - 1
                    },
                    None => host_material(&mut materials, &mut hosts),
                });
                let mut by_part: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
                let first = prototypes.len() as u32;
                for (flat, (keep, add)) in shared.prototypes.into_iter().zip(shared.parts) {
                    let base = clusters.len() as u32;
                    clusters.extend(flat.clusters);
                    let tagged: Vec<(Prim, u32, u32)> = flat.prims.into_iter().zip(flat.cluster)
                        .map(|((p, face), c)| (p, face, if c == NOT_CARD { c } else { base + c })).collect();
                    let (bvh, ordered) = BinaryBvh::build(tagged, |(p, _, _)| p.bounds());
                    let (mut prims, mut faces, mut cluster) = (Vec::new(), Vec::new(), Vec::new());
                    for (p, face, c) in ordered {
                        prims.push(p);
                        faces.push(face);
                        cluster.push(c);
                    }
                    let mut own = Vec::new();
                    if let Some(parts) = &face_parts {
                        // (A card's too: the kernels choose its leaf, `pathtrace::card_leaf`.)
                        for face in &faces {
                            let part = ((face & keep) | add) >> crate::procedural::forest::PART_SHIFT;
                            let flat = parts.get(part as usize).cloned().flatten();
                            own.push(match flat {
                                Some(m) => *by_part.entry(part).or_insert_with(|| {
                                    materials.push(m);
                                    materials.len() as u32 - 1
                                }),
                                None => host_material(&mut materials, &mut hosts),
                            });
                        }
                    }
                    let material = whole.or(own.first().copied()).expect("a prototype has triangles");
                    prototypes.push(Prototype { prims, faces, cluster, materials: own, material, bvh });
                }
                for (k, copy) in copies.iter().enumerate() {
                    let prototype = first + shared.of[k];
                    let bounds = transformed_box(&prototypes[prototype as usize].bvh.bounds(), &copy.transform);
                    bounded.push((Prim::Instance { index: instances.len() as u32, bounds }, prototypes[prototype as usize].material, 0, [NO_COVER; 3], 0));
                    instances.push(Instance { prototype, to_world: copy.transform, keep: copy.keep, add: copy.add });
                }
                continue;
            }
            // A combined shape whose parts have materials of their own (a present and its
            // ribbon): its primitives each its part's, the kernels' where that is data, else
            // the host's, which shades a hit by its part (`prim_part`).
            if o.medium.part(1).is_some() && !o.medium.material_at(Vector3::zeros()).is_emitter()
                && let Some(mut tagged) = o.geometry.flatten_tagged() {
                resolve_bumps(&*o.geometry, tagged.iter_mut().map(|(p, f, _)| (p, *f)), &mut bump_maps, &mut kept_maps);
                let medium_of = |part: u32| o.medium.part(part).unwrap_or(&*o.medium);
                let lit = tagged.iter().any(|(_, _, part)| medium_of(*part).material_at(Vector3::zeros()).is_emitter());
                if !lit {
                    let mut host: Option<u32> = None;
                    let mut by_part: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
                    for (p, face, part) in tagged {
                        let index = *by_part.entry(part).or_insert_with(|| {
                            let m = medium_of(part).flat_material().unwrap_or_else(|| {
                                let object = *host.get_or_insert_with(|| { hosts.push(o.clone()); hosts.len() as u32 - 1 });
                                FlatMaterial::Host { object }
                            });
                            materials.push(m);
                            materials.len() as u32 - 1
                        });
                        match p {
                            Prim::Plane { .. } => planes.push((p, index)),
                            _ => bounded.push((p, index, face, [NO_COVER; 3], part)),
                        }
                    }
                    continue;
                }
            }
            let m = match o.medium.flat_material() {
                Some(m) => m,
                // An emitter the host shades (a textured light) is primitives the stages sample
                // by area, asking the host for its light (`HostShapes::emitted`).
                None if o.medium.material_at(Vector3::zeros()).is_emitter() && prims.is_some() && o.medium.part(1).is_none() => {
                    hosts.push(o.clone());
                    host_emitters += 1;
                    FlatMaterial::Host { object: hosts.len() as u32 - 1 }
                },
                // An emitter must otherwise be data: the stages' light sampling has to know it.
                // So must a medium of several parts' (a combined shape's), as a primitive doesn't
                // record its part.
                None if o.medium.material_at(Vector3::zeros()).is_emitter() || (prims.is_some() && o.medium.part(1).is_some()) => {
                    unflat_materials += 1;
                    blocked(o, ": its material");
                    continue;
                },
                None => {
                    hosts.push(o.clone());
                    FlatMaterial::Host { object: hosts.len() as u32 - 1 }
                },
            };
            // (An emitter has to be primitives too: the stages sample lights by their areas.)
            if prims.is_none() && matches!(m, FlatMaterial::Emitter { .. }) {
                unflat_shapes += 1;
                blocked(o, ", a light");
                continue;
            }
            let index = materials.len() as u32;
            materials.push(m);
            let Some(prims) = prims else {
                // Some of its parts primitives (a landscape's mesh), the kernels' to intersect,
                // the rest its own code's (`Geometry::flatten_parts`, `intersects_rest`): unless
                // its medium has parts, which a primitive doesn't record.
                if o.medium.part(1).is_none() && let Some(mut parts) = o.geometry.flatten_parts() {
                    resolve_bumps(&*o.geometry, parts.iter_mut().map(|(p, f)| (p, *f)), &mut bump_maps, &mut kept_maps);
                    if o.geometry.ocean().is_some() {
                        sea = Some((shapes.len(), index));
                    }
                    for (p, face) in parts {
                        match p {
                            Prim::Plane { .. } => planes.push((p, index)),
                            _ => bounded.push((p, index, face, [NO_COVER; 3], 0)),
                        }
                    }
                }
                shapes.push((o.clone(), index));
                continue;
            };
            // A medium of several materials by place (the pebbles): each triangle its region's,
            // where that is data.
            let regions: Option<Vec<Option<u32>>> = matches!(materials[index as usize], FlatMaterial::Host { .. }).then(|| o.medium.flat_regions()).flatten()
                .map(|r| r.into_iter().map(|m| m.map(|m| { materials.push(m); materials.len() as u32 - 1 })).collect());
            // A material its own code shades, at vertices if its medium bakes (a landscape's
            // ground); not if every region is data.
            let baked = (matches!(materials[index as usize], FlatMaterial::Host { .. }) && regions.as_ref().is_none_or(|r| r.iter().any(Option::is_none)))
                .then(|| plan_bake(s, o, &prims, &mut baking)).flatten();
            // (Each triangle's region found in parallel: a lookup in the pebbles' grid each.)
            let region_of: Vec<u32> = match &regions {
                Some(r) => {
                    use rayon::prelude::*;
                    prims.par_iter().map(|(p, _)| match p {
                        Prim::Triangle { v, .. } | Prim::Bumped { v, .. } => r.get(o.medium.region_at((v[0] + v[1] + v[2]) / 3.)).copied().flatten().unwrap_or(index),
                        _ => index,
                    }).collect()
                },
                None => Vec::new(),
            };
            for (k, (p, face)) in prims.into_iter().enumerate() {
                let index = region_of.get(k).copied().unwrap_or(index);
                match p {
                    Prim::Plane { .. } => planes.push((p, index)),
                    _ => bounded.push((p, index, face, baked.as_ref().map_or([NO_COVER; 3], |b| b[k]), 0)),
                }
            }
        }
        if unflat_shapes > 0 {
            problems.push(format!("{} of {} objects whose shapes can't be flattened (lights that can't be triangles)", unflat_shapes, shapes_seen));
        }
        if unflat_materials > 0 {
            problems.push(format!("{} of {} objects whose materials can't be flattened (textured lights, and combined shapes with a material a part)", unflat_materials, shapes_seen));
        }
        problems.dedup();
        if !blocking.is_empty() {
            const NAMED: usize = 6;
            let more = blocking.len().saturating_sub(NAMED);
            blocking.truncate(NAMED);
            problems.push(format!("in the way: {}{}", blocking.join(", "), if more > 0 { format!(" and {} more", more) } else { String::new() }));
        }
        if !problems.is_empty() {
            return Err(problems.join("; "));
        }
        // A kernel's vertex in a medium sends sun probes whose share of the next vertex's
        // sunlight that vertex takes (`pathtrace::PATH_SUN_SHARED`); the host's, in a medium
        // walked by its own code, doesn't, so with any of those the kernels send none.
        if !host_media.is_empty() {
            for m in &mut media {
                m.sun_probes = false;
            }
        }
        let began = web_time::Instant::now();
        let (bvh, mut bounded) = BinaryBvh::build(bounded, |(p, _, _, _, _)| p.bounds());
        crate::report::phase(format!("flatten: the tree over {} primitives", bounded.len()), began.elapsed().as_secs_f64());
        bake_seen(s, &bvh, &mut bounded, baking, &mut covers);
        let prim_face = if hosts.is_empty() { Vec::new() } else { bounded.iter().map(|b| b.2).collect() };
        let prim_cover = if covers.is_empty() { Vec::new() } else { bounded.iter().map(|b| b.3).collect() };
        let prim_part = if bounded.iter().any(|b| b.4 != 0) { bounded.iter().map(|b| b.4).collect() } else { Vec::new() };
        // (The primitives taken out of `bounded` in its own allocation, std's collect in place,
        // not beside it: a landscape's are 1.6 GB, which an `unzip` held twice for a moment.)
        let prim_material: Vec<u32> = bounded.iter().map(|b| b.1).collect();
        let mut prims: Vec<Prim> = bounded.into_iter().map(|(p, _, _, _, _)| p).collect();
        // (Its allocation is the tuples' size: give back the rest.)
        prims.shrink_to_fit();
        // Emitters, by power: luminance times area (times two if two-sided).
        let mut emitters = Vec::new();
        let mut powers = Vec::new();
        let mut emitter_index = vec![None; prims.len()];
        // (With the host shading everything, the kernels sample no lights.)
        for (i, p) in prims.iter().enumerate().filter(|_| !all_host) {
            let power = match &materials[prim_material[i] as usize] {
                FlatMaterial::Emitter { radiance, two_sided } => crate::color::luminance(radiance).max(0.) * p.area() * if *two_sided { 2. } else { 1. },
                // A light the host shades: by its mean (`MaterialModel::emitted`) each way.
                FlatMaterial::Host { object } if host_emitters > 0 => {
                    let material = hosts[*object as usize].medium.material_at(Vector3::zeros());
                    match p {
                        Prim::Triangle { v, .. } if material.is_emitter() => {
                            let n = (v[1] - v[0]).cross(&(v[2] - v[0])).normalize();
                            let each = |towards: Vector3<f64>| crate::color::luminance(&material.emitted(&n, &towards)).max(0.);
                            (each(n) + each(-n)) * p.area()
                        },
                        _ => 0.,
                    }
                },
                _ => 0.,
            };
            if power > 0. {
                emitter_index[i] = Some(emitters.len() as u32);
                emitters.push(i as u32);
                powers.push(power);
            }
        }
        // Lights the host samples, after the primitives' (by their places among the kernels':
        // after the primitives and the planes), by their mean light over their area.
        let listed = prims.len() + planes.len();
        emitter_index.resize(listed + shapes.len(), None);
        for &k in &host_lights {
            let o = &shapes[k].0;
            let up = Vector3::y();
            let power = crate::color::luminance(&o.medium.material_at(Vector3::zeros()).emitted(&up, &up)).max(0.) * o.geometry.surface_area();
            if power > 0. {
                emitter_index[listed + k] = Some(emitters.len() as u32);
                emitters.push((listed + k) as u32);
                powers.push(power);
            }
        }
        let emitter_choice = Distribution1D::new(if powers.is_empty() { vec![1.] } else { powers });
        // The prototypes' triangles after everything else, as the kernels number them.
        let mut prototype_start = Vec::with_capacity(prototypes.len());
        let mut at = (prims.len() + planes.len() + shapes.len()) as u32;
        for p in &prototypes {
            prototype_start.push(at);
            at += p.prims.len() as u32;
        }
        Ok(FlatScene { prims, shared: None, prim_material, bvh, planes, materials, emitters, emitter_choice, emitter_index, sky, shapes, sea, hosts, prim_face, prim_part, covers, prim_cover, media, host_emitters, all_host, prototypes, instances, prototype_start, clusters, bump_maps })
    }

    /// What covers the ground at `point` on bounded primitive `prim`, interpolated from its
    /// corners' baked covers, if it is shaded at its vertices: not for a `sharp` path (from the
    /// camera, or through glass or water) if they are a coarse bake (`COVER_COARSE`).
    pub fn covered_at(&self, prim: u32, point: &Vector3<f64>, sharp: bool) -> Option<crate::material::model::Covered> {
        let corners = self.prim_cover.get(prim as usize).filter(|c| c[0] != NO_COVER && !(sharp && c[0] & COVER_COARSE != 0))?;
        let corners = &[corners[0] & !COVER_COARSE, corners[1], corners[2]];
        let Prim::Triangle { v, .. } = self.prim(prim) else { return None };
        // Barycentric weights of the point, projected onto the triangle's plane.
        let (e1, e2, d) = (v[1] - v[0], v[2] - v[0], point - v[0]);
        let (d11, d12, d22, d1, d2) = (e1.dot(&e1), e1.dot(&e2), e2.dot(&e2), d.dot(&e1), d.dot(&e2));
        let det = d11 * d22 - d12 * d12;
        if det <= 0. {
            return Some(self.covers[corners[0] as usize]);
        }
        let b1 = ((d22 * d1 - d12 * d2) / det).clamp(0., 1.);
        let b2 = ((d11 * d2 - d12 * d1) / det).clamp(0., 1. - b1);
        let c = |k: usize| &self.covers[corners[k] as usize];
        Some(crate::material::model::Covered::interpolate([c(0), c(1), c(2)], [1. - b1 - b2, b1, b2]))
    }

    /// The normal of a bumped triangle (`Prim::Bumped`) at `point` on it, from its bump map
    /// where it is on its face; None for any other primitive, or where the map's normal would
    /// face away from the triangle's `geometric` side.
    pub fn bumped(&self, p: &Prim, point: &Vector3<f64>, geometric: &Vector3<f64>) -> Option<Vector3<f64>> {
        let Prim::Bumped { v, uv, map, .. } = p else { return None };
        let b = self.bump_maps.get(*map as usize)?;
        let (e1, e2, d) = (v[1] - v[0], v[2] - v[0], point - v[0]);
        let (d11, d12, d22) = (e1.dot(&e1), e1.dot(&e2), e2.dot(&e2));
        let det = d11 * d22 - d12 * d12;
        if det <= 0. { return None }
        let (d1, d2) = (d.dot(&e1), d.dot(&e2));
        let b1 = ((d22 * d1 - d12 * d2) / det).clamp(0., 1.);
        let b2 = ((d11 * d2 - d12 * d1) / det).clamp(0., 1. - b1);
        let b0 = 1. - b1 - b2;
        let at = |c: usize| uv[0][c] as f64 * b0 + uv[1][c] as f64 * b1 + uv[2][c] as f64 * b2;
        b.normal(at(0), at(1)).filter(|n| n.dot(geometric) > 0.)
    }

    pub fn material(&self, prim: u32) -> &FlatMaterial {
        &self.materials[self.prim_material[prim as usize] as usize]
    }

    /// The material of a hit's primitive (bounded or plane).
    /// The hit of `r` on primitive `prim` again (a hit some other arithmetic found: the GPU's,
    /// in f32), or on the shape that index is of, found at about `near` along it. A shape is
    /// searched only about there first: for grass or a forest, searched whole, the search was
    /// a quarter of the render, repeating what the hit's own search had just done.
    pub fn refine(&self, prim: u32, r: &Ray, near: f64) -> Option<Hit> {
        self.refine_in(prim, u32::MAX, r, near)
    }

    /// `refine`, for a hit that may be in instance `instance` (`pathtrace::hit_instance`; or
    /// `u32::MAX`): a prototype's triangle found again in its space, then brought out.
    pub fn refine_in(&self, prim: u32, instance: u32, r: &Ray, near: f64) -> Option<Hit> {
        if let Some((p, local)) = self.prototype_of(prim) {
            let copy = self.instances.get(instance as usize)?;
            let inverse = copy.to_world.try_inverse()?;
            let into = Ray { ro: inverse.transform_point(&crate::na::Point3::from(r.ro)).coords, rd: inverse.transform_vector(&r.rd) };
            let prototype = &self.prototypes[p];
            let (dist, geometric, shading) = prototype.prims[local].intersect(&into, 0., f64::INFINITY)?;
            let point = r.ro + r.rd * dist;
            // A card: as the constituent its cluster shows the ray (as `CardSet::shade`),
            // chosen by the ray and where on the card it hits.
            if self.card(prim).is_some() {
                let at = into.ro + into.rd * dist;
                let u = crate::shapes::lod::hash01(&into, at.x, at.y + at.z);
                let (normal, face) = self.constituent(prim, instance, &r.rd, u)?;
                return Some(Hit { dist, point, geometric: normal, shading: normal, prim, face, part: 0 });
            }
            let out = |n: Vector3<f64>| inverse.matrix().fixed_view::<3, 3>(0, 0).transpose() * n;
            let face = (prototype.faces[local] & copy.keep) | copy.add;
            return Some(Hit { dist, point: r.ro + r.rd * dist, geometric: out(geometric).normalize(), shading: out(shading).normalize(), prim, face, part: 0 });
        }
        let listed = self.prim_count() + self.planes.len();
        if (prim as usize) < listed {
            let own = self.prim(prim);
            let (dist, geometric, mut shading) = own.intersect(r, 0., f64::INFINITY)?;
            // A bumped triangle: its map's normal where it is hit, as the kernels' `normals`.
            if let Some(n) = self.bumped(&own, &(r.ro + r.rd * dist), &geometric) {
                shading = n;
            }
            // The sea's triangles: the waves' normal there, as its own code gives.
            if let Some((k, m)) = self.sea && self.prim_material.get(prim as usize) == Some(&m)
                && let Some(ocean) = self.shapes[k].0.geometry.ocean() {
                shading = ocean.normal_at(&(r.ro + r.rd * dist));
            }
            let part = self.prim_part.get(prim as usize).copied().unwrap_or(0);
            return Some(Hit { dist, point: r.ro + r.rd * dist, geometric, shading, prim, face: self.face(prim), part });
        }
        let geometry = &self.shapes[prim as usize - listed].0.geometry;
        // A medium's collision is where its walk found it: found again, it would be another.
        // (Its "normal" faces back along the ray, as `Volume::intersects`' does.)
        if geometry.is_stochastic() {
            return Some(Hit { dist: near, point: r.ro + r.rd * near, geometric: -r.rd, shading: -r.rd, prim, face: 0, part: 0 });
        }
        // (Well beyond what f32 rounded the distance by, and where it rounded the ray's start.)
        // Of the parts left to its own code: the rest were found as primitives.
        let slack = 1e-4 * near.abs() + 1e-3;
        let x = geometry.intersects_rest(r, (near - slack).max(MIN_SHAPE), near + slack)
            .or_else(|| geometry.intersects_rest(r, MIN_SHAPE, f64::INFINITY))?;
        Some(Hit { dist: x.dist, point: x.point, geometric: x.normal, shading: x.normal, prim, face: x.face, part: x.part })
    }

    /// The density per solid angle with which the stages' light sampling, from `org`, picks
    /// the point `y` (normal `n`) of emitting primitive `prim`: the chance of choosing it, by
    /// power, times its own (by area for a triangle, by the cone it subtends for a sphere).
    pub fn light_pdf(&self, prim: u32, org: &Vector3<f64>, y: &Vector3<f64>, n: &Vector3<f64>) -> f64 {
        let Some(Some(e)) = self.emitter_index.get(prim as usize) else { return 0. };
        let chosen = self.emitter_choice.probability(*e as usize);
        let listed = self.prim_count() + self.planes.len();
        if prim as usize >= listed {
            // A light the host samples, by its own density (`Geometry::pdf_from`).
            return chosen * self.shapes[prim as usize - listed].0.geometry.pdf_from(org, y, n);
        }
        let own = match &self.prim(prim) {
            Prim::Sphere { center, radius } => {
                let v = |a: &Vector3<f64>| pathtrace::glam::Vec3::new(a.x as f32, a.y as f32, a.z as f32);
                pathtrace::sphere_pdf(v(&(center - org)), *radius as f32, pathtrace::glam::Vec3::ZERO, v(&(y - org)), v(n)) as f64
            },
            p => {
                let w = y - org;
                let d2 = w.norm_squared();
                let cos = n.dot(&w).abs() / d2.sqrt();
                if cos <= 0. { 0. } else { d2 / (cos * p.area()) }
            },
        };
        chosen * own
    }

    /// The shape (its place in `shapes`) a hit's primitive is, if it is one.
    pub fn shape_of(&self, prim: u32) -> Option<usize> {
        (prim as usize).checked_sub(self.prim_count() + self.planes.len()).filter(|&k| k < self.shapes.len())
    }

    /// The prototype a hit's primitive is a triangle of, and its place among them, if it is one.
    pub fn prototype_of(&self, prim: u32) -> Option<(usize, usize)> {
        let p = self.prototype_start.partition_point(|&start| start <= prim).checked_sub(1)?;
        let local = (prim - self.prototype_start[p]) as usize;
        (local < self.prototypes[p].prims.len()).then_some((p, local))
    }

    /// The cluster a hit's primitive is a card of (`Prototype::cluster`), if it is one: its
    /// number in `clusters`, and it.
    pub fn card(&self, prim: u32) -> Option<(u32, &FlatCluster)> {
        let (p, local) = self.prototype_of(prim)?;
        let c = *self.prototypes[p].cluster.get(local)?;
        (c != NOT_CARD).then(|| (c, &self.clusters[c as usize]))
    }

    /// The constituent of card `prim`'s cluster, in copy `instance`, that a ray along `d` (in the
    /// world) sees, chosen by `u` uniform in [0, 1) (`lod::choose_among`, in the prototype's
    /// space, where its normals are): its normal in the world, and its face as the copy's.
    pub fn constituent(&self, prim: u32, instance: u32, d: &Vector3<f64>, u: f64) -> Option<(Vector3<f64>, u32)> {
        let (_, cluster) = self.card(prim)?;
        let copy = self.instances.get(instance as usize)?;
        let inverse = copy.to_world.try_inverse()?;
        let k = crate::shapes::lod::choose_among(&cluster.items, &inverse.transform_vector(d).normalize(), u);
        let normal = (inverse.matrix().fixed_view::<3, 3>(0, 0).transpose() * k.normal()).normalize();
        Some((normal, (k.face & copy.keep) | copy.add))
    }

    /// A primitive by a hit's index: bounded, or after those a plane.
    pub fn prim(&self, prim: u32) -> Prim {
        let n = self.prim_count();
        if (prim as usize) >= n {
            return self.planes[prim as usize - n].0;
        }
        match &self.shared {
            Some(shared) => shared.prim(prim),
            None => self.prims[prim as usize],
        }
    }

    /// How many bounded primitives there are (`prims`, or as many as were shared).
    pub fn prim_count(&self) -> usize {
        self.shared.as_ref().map_or(self.prims.len(), |s| s.count)
    }

    /// Give up `prims` for the kernels' packed buffer of them (`kernels::Buffers::prims`, laid
    /// out about `origin`), which the host then reads its triangles from: in single precision
    /// about the camera, as the kernels found them, rather than a second copy in double (a
    /// landscape's ten million are 1.6 GB). The few other primitives are kept as they were.
    pub fn share_prims(&mut self, packed: std::sync::Arc<Vec<pathtrace::glam::Vec4>>, origin: Vector3<f64>) {
        let count = self.prims.len();
        let others = self.prims.iter().enumerate().filter(|(_, p)| !matches!(p, Prim::Triangle { .. }))
            .map(|(i, p)| (i as u32, *p)).collect();
        self.shared = Some(SharedPrims { count, packed, origin, others });
        self.prims = Vec::new();
    }

    /// A primitive's place among its object's (0 for a plane, or where no material needs it).
    pub fn face(&self, prim: u32) -> u32 {
        self.prim_face.get(prim as usize).copied().unwrap_or(0)
    }

    pub fn hit_material(&self, prim: u32) -> &FlatMaterial {
        if let Some((p, local)) = self.prototype_of(prim) {
            let prototype = &self.prototypes[p];
            return &self.materials[prototype.materials.get(local).copied().unwrap_or(prototype.material) as usize];
        }
        let n = self.prim_count() as u32;
        let planes = self.planes.len() as u32;
        if prim < n {
            self.material(prim)
        } else if prim < n + planes {
            &self.materials[self.planes[(prim - n) as usize].1 as usize]
        } else {
            &self.materials[self.shapes[(prim - n - planes) as usize].1 as usize]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{rand, seed_rand};
    use crate::scenefile::SceneFile;
    use crate::shapes::geometry::Geometry;

    /// Ground shaded at its vertices is baked only where camera rays meet it (`bake_seen`):
    /// every triangle the baking's rays reach is baked, and nearly every one other rays through
    /// the pixels reach (by the triangles about those met), while those a sphere hides, though
    /// in the camera's view and small on its screen, are left to be shaded at their hits.
    #[test]
    fn test_ground_is_baked_only_where_the_camera_sees_it() {
        let s = SceneFile::from_string(r#"{
            "width": 32, "height": 32, "background": [0, 0, 0],
            "camera": { "location": [0, 3, -4], "lookat": [0, 0, 0], "up": [0, 1, 0], "angle": 0.6, "aperture": 0 },
            "materials": { "A": { "type": "lambertian", "albedo": [0.8, 0.8, 0.8] },
                           "B": { "type": "lambertian", "albedo": [0.2, 0.2, 0.2] },
                           "M": { "type": "surface_layers", "layers": [ { "material": "A" }, { "material": "B", "mask": 0.5 } ] } },
            "objects": [
                { "type": "terrain", "material": "M",
                  "heightmap": { "type": "noise", "min": [-2, -2], "max": [2, 2], "cell_size": 0.05, "amplitude": 0.2, "scale": 2, "seed": 3 } },
                { "type": "sphere", "location": [-0.6, 0.9, -1.6], "radius": 0.6, "material": "A" } ]
        }"#.to_string());
        let flat = FlatScene::build(&s).unwrap();
        let eye = s.camera.get_ray(0.5, 0.5, 0., 0.).ro;
        let sphere = |r: &Ray| Prim::Sphere { center: Vector3::new(-0.6, 0.9, -1.6), radius: 0.6 }.intersect(r, 0., f64::INFINITY).map(|h| h.0);
        // Baked finely; every other triangle coarsely (`COVER_COARSE`), for diffuse paths.
        let fine = |k: usize| flat.prim_cover[k][0] & COVER_COARSE == 0;
        let (mut baked, mut hidden, mut hidden_baked) = (0, 0, 0);
        for (k, p) in flat.prims.iter().enumerate() {
            let Prim::Triangle { v, .. } = p else { continue };
            assert_ne!(flat.prim_cover[k][0], NO_COVER, "a triangle of the ground isn't baked even coarsely");
            let covered = fine(k);
            baked += covered as usize;
            let centre = (v[0] + v[1] + v[2]) / 3.;
            let r = Ray { ro: eye, rd: (centre - eye).normalize() };
            if sphere(&r).is_some_and(|t| t < (centre - eye).norm()) {
                hidden += 1;
                hidden_baked += covered as usize;
            }
            // A coarse one serves diffuse paths only (`covered_at`); a sharp path shades it at
            // its hit.
            if !covered {
                assert!(flat.covered_at(k as u32, &centre, true).is_none() && flat.covered_at(k as u32, &centre, false).is_some());
            }
        }
        // The pixels' own rays, at their centres (between the baking's two a side): nearly all
        // meet a baked triangle, or the sphere, or nothing; a triangle no baking ray met is
        // shaded at its hits.
        let (a, b) = (s.camera.get_ray(0.5, 0.5, 0., 0.), s.camera.get_ray(0.5 + 1. / 32., 0.5, 0., 0.));
        let pixel = a.rd.normalize().angle(&b.rd.normalize());
        let (mut small, mut missed) = (0, 0);
        for k in 0 .. 32 * 32 {
            let r = s.camera.get_ray((k % 32) as f64 / 32. + 1. / 64., (k / 32) as f64 / 32. + 1. / 64., 0., 0.);
            let r = Ray { ro: r.ro, rd: r.rd.normalize() };
            let hit = flat.bvh.nearest(&r, 0., f64::INFINITY, |i, best| flat.prims[i].intersect(&r, 0., best)
                .map(|(dist, normal, _)| crate::intersection::RawIntersection { dist, point: r.ro + r.rd * dist, normal, face: 0, part: 0 }));
            // (Of those small enough on the screen to be baked at all, `BAKE_PIXELS`.)
            if let Some((i, _)) = hit && let Prim::Triangle { v, .. } = flat.prims[i] {
                let size = (v[1] - v[0]).norm().max((v[2] - v[1]).norm()).max((v[0] - v[2]).norm());
                if size <= BAKE_PIXELS * pixel * ((v[0] + v[1] + v[2]) / 3. - eye).norm() {
                    small += 1;
                    missed += !fine(i) as usize;
                }
            }
        }
        // The baking's own rays all meet baked triangles.
        let mut own = (0, 0);
        for k in 0 .. 64 * 64 {
            let r = s.camera.get_ray((k % 64) as f64 / 64. + 1. / 128., (k / 64) as f64 / 64. + 1. / 128., 0., 0.);
            let r = Ray { ro: r.ro, rd: r.rd.normalize() };
            let hit = flat.bvh.nearest(&r, 0., f64::INFINITY, |i, best| flat.prims[i].intersect(&r, 0., best)
                .map(|(dist, normal, _)| crate::intersection::RawIntersection { dist, point: r.ro + r.rd * dist, normal, face: 0, part: 0 }));
            if let Some((i, _)) = hit && let Prim::Triangle { .. } = flat.prims[i] {
                own.0 += 1;
                own.1 += !fine(i) as usize;
            }
        }
        assert!(own.0 > 1000 && own.1 == 0, "{} of the baking's {} rays met unbaked triangles", own.1, own.0);
        assert!(baked > 1000 && hidden > 300 && hidden_baked * 10 < hidden && small > 300 && missed * 50 < small,
            "{} triangles baked; {} hidden by the sphere, {} of them baked; of {} pixels on small triangles, {} unbaked", baked, hidden, hidden_baked, small, missed);
        eprintln!("{} triangles baked; {} hidden by the sphere, {} of them baked; of {} pixels on small triangles, {} unbaked", baked, hidden, hidden_baked, small, missed);
    }

    fn random_ray() -> Ray {
        let ro = Vector3::new(rand() * 8. - 4., rand() * 8. - 4., rand() * 8. - 4.);
        let target = Vector3::new(rand() * 2. - 1., rand() * 2. - 1., rand() * 2. - 1.);
        Ray { ro, rd: (target - ro).normalize() }
    }

    /// Flattened shapes are hit where the shapes themselves are, with the same normals' sides.
    fn star(sweep: crate::shapes::polygon::Sweep, low: f64, high: f64) -> crate::shapes::polygon::Prism {
        let points: Vec<crate::na::Vector2<f64>> = (0..10).map(|i| {
            let (a, r) = (std::f64::consts::PI * i as f64 / 5., if i % 2 == 0 { 0.9 } else { 0.35 });
            crate::na::Vector2::new(a.cos() * r, a.sin() * r)
        }).collect();
        crate::shapes::polygon::Prism::new(crate::shapes::polygon::Outline::new(vec![points]), low, high, sweep, false)
    }

    /// Lights that don't flatten exactly (a sphere stretched by a transform, a cylinder, a cone)
    /// are triangles facing out, with the shape's area, within a small fraction of its surface.
    #[test]
    fn test_tessellated_lights_keep_their_area() {
        use crate::shapes::cone::Cone;
        let sphere = crate::shapes::sphere::Sphere::new(Vector3::new(0.3, 1., -2.), 0.7);
        let shapes: Vec<(Box<dyn Geometry + Sync + Send>, f64, Vector3<f64>)> = vec![
            (Box::new(sphere.clone()), 4. * std::f64::consts::PI * 0.49, sphere.center),
            (Box::new(Cone::cylinder(Vector3::new(0., 0., 0.), Vector3::new(0., 2., 0.5), 0.3, false)), 2. * std::f64::consts::PI * 0.3 * (4.25f64.sqrt() + 0.3), Vector3::new(0., 1., 0.25)),
            (Box::new(Cone::new(Vector3::new(1., 0., 0.), 0.5, Vector3::new(1., 1., 0.), 0., true)), std::f64::consts::PI * 0.5 * 1.25f64.sqrt(), Vector3::new(1., 0.3, 0.)),
        ];
        for (shape, area, inside) in &shapes {
            let prims = shape.tessellate().unwrap();
            assert!((triangles_area(&prims) - area).abs() < 1e-6 * area, "{} vs {}", triangles_area(&prims), area);
            for (p, _) in &prims {
                let Prim::Triangle { v, .. } = p else { panic!() };
                let n = (v[1] - v[0]).cross(&(v[2] - v[0]));
                assert!(n.dot(&((v[0] + v[1] + v[2]) / 3. - inside)) > 0., "a triangle faces in");
                // On the surface, to within the chords' sag.
                let mid = (v[0] + v[1] + v[2]) / 3.;
                let r = crate::ray::Ray { ro: inside + (mid - inside) * 0.5, rd: (mid - inside).normalize() };
                let x = shape.intersects(&r).unwrap();
                assert!((x.point - mid).norm() < 0.01, "{:?} vs {:?}", x.point, mid);
            }
        }
        // Stretched, a sphere's triangles are on its ellipsoid.
        let stretched = crate::shapes::transform::Transform::new(
            std::sync::Arc::new(sphere.clone()) as std::sync::Arc<dyn Geometry + Sync + Send>,
            crate::na::Affine3::from_matrix_unchecked(crate::na::Matrix4::new_nonuniform_scaling(&Vector3::new(0.5, 1.6, 0.5))));
        assert!(stretched.flatten().is_none());
        for (p, _) in stretched.tessellate().unwrap() {
            let Prim::Triangle { v, .. } = p else { panic!() };
            let q = v[0].component_div(&Vector3::new(0.5, 1.6, 0.5)) - sphere.center;
            assert!((q.norm() - 0.7).abs() < 0.01, "{}", q.norm());
        }
    }

    #[test]
    fn test_flattened_shapes_match_their_originals() {
        seed_rand(1, 0);
        let shapes: Vec<Box<dyn Geometry + Sync + Send>> = vec![
            Box::new(crate::shapes::sphere::Sphere::new(Vector3::new(0.2, -0.1, 0.3), 0.9)),
            Box::new(BBox::new(Vector3::new(-0.7, -0.5, -0.9), Vector3::new(0.8, 0.6, 0.4))),
            Box::new(crate::shapes::transform::Transform::new(
                std::sync::Arc::new(crate::shapes::sphere::Sphere::new(Vector3::zeros(), 0.5)) as std::sync::Arc<dyn Geometry + Sync + Send>,
                crate::na::Affine3::from_matrix_unchecked(crate::na::Matrix4::new_scaling(1.5) * crate::na::Matrix4::new_translation(&Vector3::new(0.3, 0., 0.))))),
            // Mirrored: the winding reverses, and the normals must still point out.
            Box::new(crate::shapes::transform::Transform::new(
                std::sync::Arc::new(BBox::new(Vector3::new(-0.7, -0.5, -0.9), Vector3::new(0.8, 0.6, 0.4))) as std::sync::Arc<dyn Geometry + Sync + Send>,
                crate::na::Affine3::from_matrix_unchecked(crate::na::Matrix4::new_nonuniform_scaling(&Vector3::new(-1., 1., 1.2))))),
            Box::new(crate::shapes::transform::Transform::new(
                std::sync::Arc::new(crate::shapes::bilinear::BilinearPatch::new(Vector3::new(-1., 0.2, -1.), Vector3::new(1., 0.2, -1.), Vector3::new(-1., 0.2, 1.), Vector3::new(1., 0.2, 1.))) as std::sync::Arc<dyn Geometry + Sync + Send>,
                crate::na::Affine3::from_matrix_unchecked(crate::na::Matrix4::new_nonuniform_scaling(&Vector3::new(1., -1., 1.))))),
            // A five-pointed star, concave, swept straight and to an apex.
            Box::new(star(crate::shapes::polygon::Sweep::Linear, -0.4, 0.5)),
            Box::new(star(crate::shapes::polygon::Sweep::Conic, 0.3, 1.1)),
        ];
        for shape in &shapes {
            let prims = shape.flatten().unwrap();
            for _ in 0..2000 {
                let r = random_ray();
                let original = shape.intersects(&r).filter(|h| h.dist > 1e-9);
                let flat = prims.iter().filter_map(|p| p.intersect(&r, 1e-9, f64::INFINITY)).min_by(|a, b| a.0.total_cmp(&b.0));
                match (original, flat) {
                    (None, None) => (),
                    (Some(o), Some(f)) => {
                        assert!((o.dist - f.0).abs() < 1e-6, "{} vs {}", o.dist, f.0);
                        assert!(o.normal.dot(&f.1) > 0.99, "{:?} vs {:?}", o.normal, f.1);
                    },
                    (o, f) => panic!("{:?} vs {:?}", o.map(|o| o.dist), f.map(|f| f.0)),
                }
            }
        }
    }

    #[test]
    fn test_scenes_that_cant_be_flattened_say_why() {
        let s = SceneFile::from_string(r#"{
            "camera": { "location": [0, 1, -3], "lookat": [0, 0, 0], "up": [0, 1, 0], "angle": 0.5 },
            "materials": { "E": { "type": "diffuse-light", "color": [1, 1, 1] }, "L": { "type": "lambertian", "albedo": [0.5, 0.5, 0.5] } },
            "objects": [ { "type": "torus", "center": [0, 0, 0], "major": 1, "minor": 0.2, "material": "L" },
                         { "type": "sphere", "location": [0, 0, 0], "radius": 1, "material": "L" },
                         { "type": "torus", "center": [0, 2, 0], "major": 0.2, "minor": 0.3, "material": "E" } ]
        }"#.to_string());
        let e = FlatScene::build(&s).err().unwrap();
        // The torus is kept, for its own code to intersect; the light is what is in the way: a
        // self-intersecting torus, which neither flattens nor samples itself.
        assert!(e.contains("objects[2]") && !e.contains("objects[0]"), "{}", e);
        // A medium sampled equi-angularly makes the scene the host's throughout.
        let glow = SceneFile::from_string(r#"{
            "camera": { "location": [0, 1, -3], "lookat": [0, 0, 0], "up": [0, 1, 0], "angle": 0.5 },
            "objects": [ { "type": "volume", "min": [-1, -1, -1], "max": [1, 1, 1], "density": 0.5, "equiangular": true } ]
        }"#.to_string());
        assert!(FlatScene::build(&glow).unwrap().all_host);
        // One of noise, which no kernel has the code for, the host walks by its own.
        let noise = SceneFile::from_string(r#"{
            "camera": { "location": [0, 1, -3], "lookat": [0, 0, 0], "up": [0, 1, 0], "angle": 0.5 },
            "objects": [ { "type": "volume", "min": [-1, -1, -1], "max": [1, 1, 1], "noise": { "scale": 1 } } ]
        }"#.to_string());
        let flat = FlatScene::build(&noise).unwrap();
        assert!(flat.media.is_empty() && flat.shapes.len() == 1 && flat.shapes[0].0.geometry.is_stochastic());
        let ok = SceneFile::from_string(r#"{
            "camera": { "location": [0, 1, -3], "lookat": [0, 0, 0], "up": [0, 1, 0], "angle": 0.5 },
            "materials": { "L": { "type": "lambertian", "albedo": [0.5, 0.5, 0.5] }, "E": { "type": "diffuse-light", "color": [1, 1, 1] } },
            "objects": [ { "type": "box", "min": [-1, -1, -1], "max": [1, 1, 1], "material": "L" },
                         { "type": "plane", "y": -1, "material": "L" },
                         { "type": "sphere", "location": [0, 3, 0], "radius": 0.5, "material": "E" } ]
        }"#.to_string());
        let f = FlatScene::build(&ok).unwrap();
        assert_eq!((f.prims.len(), f.planes.len(), f.emitters.len()), (13, 1, 1));
        assert!(f.media.is_empty());
    }
}
