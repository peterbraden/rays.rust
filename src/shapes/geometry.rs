use crate::ray::Ray;
use crate::intersection::RawIntersection;
use crate::shapes::bbox::BBox;
use crate::na::{Vector2, Vector3};
use crate::na::geometry::Affine3;


/// Most crossings `crossings` gathers, in case of numerical trouble.
pub const MAX_CROSSINGS: usize = 64;

/// How far past each hit, relative to its distance, the default `crossings` looks for the next.
pub const CROSSING_STEP: f64 = 1e-9;

/// Where a point on a displaced surface was moved from (`Geometry::undisplaced`).
#[derive(Clone, Copy, Debug)]
pub struct Undisplaced {
    pub point: Vector3<f64>,
    pub normal: Vector3<f64>,
    /// The spacing the displacement was filtered to there (`graph::Context::filter`).
    pub filter: f64,
}

// 
// - Roughly equivalent to the Shape class in PBRT
// - We don't include transforms in geometry, preferring to compose as:
//      Translate(X) is easier than adding x.translate to all geometries.
// - The simpler we can keep this interface, the easier it is to add new shapes.
// - CSG (see csg.rs) combines shapes using `crossings` and `inside`.
//
// - All shapes must allow intersection (PBRT has a weird canIntersect thing)
pub trait Geometry: Sync{
    fn intersects(&self, r: &Ray) -> Option<RawIntersection>;

    // Nearest intersection at least `min` along the ray. A composite (eg. a mesh) reports only
    // its nearest hit, so if that is nearer than `min` - typically the surface a shadow ray
    // leaves from - search again from `min` rather than discarding the whole object.
    fn intersects_beyond(&self, r: &Ray, min: f64) -> Option<RawIntersection> {
        match self.intersects(r) {
            Some(x) if x.dist < min => {
                let advanced = Ray { ro: r.ro + r.rd.normalize() * min, rd: r.rd };
                self.intersects(&advanced).map(|mut x| { x.dist += min; x })
            },
            x => x,
        }
    }

    /// The nearest hit in `[min, max)` along the ray. A composite can use the range to skip
    /// whatever lies outside it, eg. a mesh's BVH stops at nodes beyond `max`, the nearest hit
    /// found elsewhere in the scene so far.
    fn intersects_range(&self, r: &Ray, min: f64, max: f64) -> Option<RawIntersection> {
        self.intersects_beyond(r, min).filter(|x| x.dist >= min && x.dist < max)
    }

    /// Whether anything is hit in `[min, max)` along the ray: for shadow rays, which don't
    /// need the nearest hit, so a composite can stop at the first. PBR calls this
    /// `IntersectP`.
    fn occludes(&self, r: &Ray, min: f64, max: f64) -> bool {
        self.intersects_range(r, min, max).is_some()
    }

    // World space bounding box
    fn bounds(&self) -> BBox;

    /// The bounds of this geometry after transforming it by `t`, as when it is instanced. The
    /// default transforms the corners of `bounds()`, which under rotation can be much larger
    /// than the geometry itself (up to sqrt(3) times as wide); composites can do better.
    fn transformed_bounds(&self, t: &Affine3<f64>) -> BBox {
        self.bounds().transform(&na::convert(*t))
    }


    // === Optional methods ===
    // - We provide defaults to keep implementation burden low.
    
    // Equivalent of intersectsP in PBRT. If there is a fast way
    // to calculate intersection, override, otherwise fall back to intersects() call.
    // - NB. Callers should be aware that calling fast_intersects(), then intersects() is slower
    // than just calling intersects. This is only really for cases where you want to avoid
    // allocation of a RawIntersection object.
    fn fast_intersects(&self, r: &Ray) -> bool {
        self.intersects(r).is_some()
    }

    // Number of primitives inside geometry (ie triangles in mesh, circles etc.)
    // Used for statistics on composite geometries.
    fn primitives(&self) -> u64 { 1 }

    /// Every point where the ray crosses the surface ahead of its origin, nearest first, with
    /// outward normals: what CSG needs to combine shapes. By default found by asking for the
    /// next hit beyond each one in turn; shapes that find all their hits at once should override
    /// this, which is faster and doesn't depend on stepping past each hit.
    fn crossings(&self, r: &Ray) -> Vec<RawIntersection> {
        let mut out: Vec<RawIntersection> = Vec::new();
        let mut from = 0.;
        while out.len() < MAX_CROSSINGS {
            match self.intersects_beyond(r, from) {
                Some(x) if out.last().is_none_or(|l| x.dist > l.dist) => {
                    from = x.dist + CROSSING_STEP * (1. + x.dist);
                    out.push(x);
                },
                _ => break,
            }
        }
        out
    }

    // Is the point inside the object? False for objects with no 'inside'
    // NB. We ignore 'ON' for points that are on the surface, as floating comparison
    // is problematic. 
    fn inside(&self, _: &Vector3<f64>) -> bool { false }

    // A triangle's corners, in the order its intersection test takes them; None for other
    // shapes. Containers of triangles use them to test several at once (see `triangle::may_hit`).
    fn vertices(&self) -> Option<[Vector3<f64>; 3]> { None }

    // Whether intersections are random, as for a participating medium, which samples where
    // light collides in it. Such an object must be tested at most once per ray - the nearest
    // of several samples would be biased towards nearer collisions - so the scene graph keeps
    // it out of its octree, which can list an object in several cells.
    fn is_stochastic(&self) -> bool { false }

    // Whether light can pass through this solid object (in part, by `transmittance_color`), as
    // through transparent water; the scene graph then asks it, rather than taking any hit as a
    // shadow.
    fn transmits(&self) -> bool { false }

    // The fraction of light that passes through this object between `min` and `max` along the
    // ray (world distances, like `intersects`' `dist`): 0 or 1 for solid objects - by default,
    // whether it is hit there - and in between for participating media. A medium may return a
    // random estimate, as long as its expectation is the true transmittance.
    fn transmittance(&self, r: &Ray, min: f64, max: f64) -> f64 {
        if self.intersects_beyond(r, min).is_some_and(|x| x.dist >= min && x.dist < max) { 0. } else { 1. }
    }

    // The shape as flat primitives (triangles, spheres, planes), for the wavefront integrator
    // (`wavefront::flat`); None if it can't be.
    fn flatten(&self) -> Option<Vec<crate::wavefront::flat::Prim>> { None }

    // `flatten`'s primitives, each with the `face` a hit on it reports to the shape's materials
    // (`uv`, `undisplaced`): by default its index if the shape's faces are its primitives
    // (`faces_are_primitives`), else 0. A shape whose faces are something else (a displaced
    // terrain's cells) says so here.
    // Where this is a copy of a shared shape (a transform of one): that shape, the map from its
    // space, and how its hits' faces become this one's (`Instanced`). Implemented by
    // `Transform` and the wrappers about one that only retag faces.
    fn instance(&self) -> Option<Instanced> { None }

    // Where this is a set of such copies (`GeometrySet`): each, for the wavefront's kernels to
    // keep each shape once (`wavefront::flat::Prototype`) and the copies as instances of it.
    fn instances(&self) -> Option<Vec<Instanced>> { None }

    // As `flatten_faces`, with the part of a combined shape each primitive is of, as its hits
    // report it (`csg::Tagged`), which a medium of several parts shades by: 0 for the whole.
    fn flatten_tagged(&self) -> Option<Vec<(crate::wavefront::flat::Prim, u32, u32)>> {
        Some(self.flatten_faces()?.into_iter().map(|(p, face)| (p, face, 0)).collect())
    }

    // As `flatten_faces`, with the cards among them (`shapes::lod::CardSet`): which cluster
    // each primitive stands for, if any, and the clusters, whose constituents a hit is shaded
    // as (`wavefront::flat::FlatCards`). Implemented by the card sets and what holds them.
    fn flatten_cards(&self) -> Option<crate::wavefront::flat::FlatCards> {
        Some(crate::wavefront::flat::FlatCards::plain(self.flatten_faces()?))
    }

    fn flatten_faces(&self) -> Option<Vec<(crate::wavefront::flat::Prim, u32)>> {
        let by_face = self.faces_are_primitives();
        Some(self.flatten()?.into_iter().enumerate().map(|(i, p)| (p, if by_face { i as u32 } else { 0 })).collect())
    }

    // For a shape of parts of which some are primitives and some aren't (`group::Group`: a
    // landscape's mesh and its displaced patches), when it can't `flatten` whole: the parts
    // that can, as primitives, each with the `face` the shape's own hit there would report. The
    // others are left to the shape's own code, `intersects_rest` and `occludes_rest`, which
    // test only them: for a shape without such parts, all of it.
    fn flatten_parts(&self) -> Option<Vec<(crate::wavefront::flat::Prim, u32)>> { None }

    // The bump map of face `face`, for its flattened primitives that are bumped
    // (`wavefront::flat::Prim::Bumped`, a displaced terrain's cells diced coarser than their
    // pixels): implemented by `displaced::DisplacedTerrain`, and passed on by what holds one.
    fn bump_map(&self, _face: u32) -> Option<BumpMap> { None }
    fn intersects_rest(&self, r: &Ray, min: f64, max: f64) -> Option<RawIntersection> { self.intersects_range(r, min, max) }

    // As `flatten_faces`, or failing that triangles within a small fraction of the surface
    // (`TESSELLATION`): for a light the wavefront's kernels must sample by area, a sphere
    // stretched by a transform or a cylinder, where flattening needs the exact shape. Its
    // triangles face outwards and their area is the shape's.
    // (Primitives a light can be sampled by: not a shape the kernels intersect by its own
    // formula, `Prim::is_analytic`.)
    fn tessellate(&self) -> Option<Vec<(crate::wavefront::flat::Prim, u32)>> {
        self.flatten_faces().filter(|p| !p.iter().any(|(q, _)| q.is_analytic()))
    }
    fn occludes_rest(&self, r: &Ray, min: f64, max: f64) -> bool { self.occludes(r, min, max) }

    // Whether a hit's `face` is which of `flatten`'s primitives was hit, as a mesh's is (its
    // triangle, for `uv`); otherwise the flat scene's hits report face 0, as the shape's do.
    fn faces_are_primitives(&self) -> bool { false }

    // The sea, if that is what this is: the GPU has a kernel for its shape (`ocean::Ocean::export`).
    fn ocean(&self) -> Option<&crate::ocean::Ocean> { None }

    // The medium, if that is what this is: the GPU's kernels track light through some
    // (`volume::Volume::flat`).
    fn medium(&self) -> Option<&crate::volume::Volume> { None }

    // The level of detail (`shapes::lod`; 0 the full detail) of what the ray meets nearest
    // between `min` and `max`, for a shape seen at levels of detail (a forest's
    // `procedural::forest::Stand`), for the raycaster to show (`raycaster::Shading::Lod`).
    fn level_of_detail(&self, _r: &Ray, _min: f64, _max: f64) -> Option<usize> { None }

    // What kind of shape this is, for telling someone which of a scene's objects is in the way
    // of something (the wavefront integrator and the GPU, which need `flatten`): the type's
    // name, or for a wrapper its contents'.
    fn kind(&self) -> &'static str {
        // (Without its path, or what a generic one is of: `Octree<Triangle>` is an `Octree`.)
        let name = std::any::type_name::<Self>();
        let name = name.split('<').next().unwrap_or(name);
        name.rsplit("::").next().unwrap_or(name)
    }

    // The transmittance per colour channel (or wavelength, in spectral mode): the same in all
    // but for chromatic media (`volume::chromatic`).
    fn transmittance_color(&self, r: &Ray, min: f64, max: f64) -> crate::color::Color {
        crate::color::Color::white() * self.transmittance(r, min, max)
    }

    // Surface area, for shapes that can be sampled as area lights; 0 for those that can't.
    fn surface_area(&self) -> f64 { 0. }

    // A point uniformly distributed over the surface by area, and the surface normal there,
    // from three uniform random numbers in [0, 1). None for shapes that can't be sampled.
    fn sample_surface(&self, _u: [f64; 3]) -> Option<(Vector3<f64>, Vector3<f64>)> { None }

    /// Texture coordinates (u, v) of the point `p` on the surface, hit as part `face` (see
    /// `RawIntersection::face`): the surface's own parameterisation, as pbrt's shapes give
    /// theirs (Pharr, Jakob and Humphreys, "Physically Based Rendering", 4th ed., chapter 6),
    /// for textures (ch. 10). Computed on demand, when a material asks, rather than for every
    /// hit. None for shapes without one.
    fn uv(&self, _p: &Vector3<f64>, _face: u32) -> Option<Vector2<f64>> { None }

    /// For a surface displaced at render time, where the point `p` (hit as part `face`) was
    /// moved from: so textures and masks evaluated there line up with the relief. None for
    /// other shapes.
    fn undisplaced(&self, _p: &Vector3<f64>, _face: u32) -> Option<Undisplaced> { None }

    /// The map from the scene's space to the shape's own at `p` (hit as part `face`), where it
    /// was placed by a transform, less any scaling: solid textures are read there, so they move
    /// and turn with their object, as POV-Ray's do (a plank turned turns its grain), but keep
    /// their size in scene units (a library material's grain is as fine on a large table as on
    /// a small box; its `scale` sizes it). None where the shape's space is the scene's.
    fn pattern_frame(&self, _p: &Vector3<f64>, _face: u32) -> Option<Affine3<f64>> { None }

    /// The accuracy of this shape's hits, in its own units, beyond floating-point rounding: the
    /// tolerance of an iterative solver (an isosurface's `accuracy`), or 0 for shapes solved in
    /// closed form. See `Intersection::spawn_offset`.
    fn tolerance(&self) -> f64 { 0. }

    /// The direction the surface runs at `p` (hit as part `face`), for materials that depend on
    /// it: a curve's direction, for hair. None for shapes without one.
    fn tangent(&self, _p: &Vector3<f64>, _face: u32) -> Option<Vector3<f64>> { None }

    /// A point on the surface for light sampling from `from`, its normal, and the density with
    /// which it was chosen per unit solid angle at `from` (PBR section 6.1.4, `Shape::Sample`
    /// with a reference point). By default a point uniform by area (`sample_surface`), whose
    /// density converts to solid angle by d² / (|cos θ| A); shapes that can do better sample
    /// only what `from` can see (a sphere, the cone it subtends).
    fn sample_from(&self, from: &Vector3<f64>, u: [f64; 3]) -> Option<(Vector3<f64>, Vector3<f64>, f64)> {
        let (y, n) = self.sample_surface(u)?;
        let pdf = area_pdf(from, &y, &n, self.surface_area());
        (pdf > 0. && pdf.is_finite()).then_some((y, n, pdf))
    }

    /// The density per unit solid angle with which `sample_from(from, ..)` chooses the point `y`
    /// with normal `n`.
    fn pdf_from(&self, from: &Vector3<f64>, y: &Vector3<f64>, n: &Vector3<f64>) -> f64 {
        area_pdf(from, y, n, self.surface_area())
    }
}

/// The density per solid angle at `from` of choosing `y` (normal `n`) uniformly by area on a
/// surface of area `area`: d² / (|cos θ_y| A).
pub fn area_pdf(from: &Vector3<f64>, y: &Vector3<f64>, n: &Vector3<f64>, area: f64) -> f64 {
    let w = y - from;
    let d2 = w.norm_squared();
    let cos = n.dot(&w).abs() / d2.sqrt();
    if cos <= 0. || area <= 0. { 0. } else { d2 / (cos * area) }
}


/// A shared geometry is a geometry: an object can hold a geometry that other objects, or
/// instancing `Transform`s, also use, without copying it.
impl<G: Geometry + Send + ?Sized> Geometry for std::sync::Arc<G> {
    fn intersects(&self, r: &Ray) -> Option<RawIntersection> { (**self).intersects(r) }
    fn intersects_beyond(&self, r: &Ray, min: f64) -> Option<RawIntersection> { (**self).intersects_beyond(r, min) }
    fn intersects_range(&self, r: &Ray, min: f64, max: f64) -> Option<RawIntersection> { (**self).intersects_range(r, min, max) }
    fn occludes(&self, r: &Ray, min: f64, max: f64) -> bool { (**self).occludes(r, min, max) }
    fn bounds(&self) -> BBox { (**self).bounds() }
    fn transformed_bounds(&self, t: &Affine3<f64>) -> BBox { (**self).transformed_bounds(t) }
    fn fast_intersects(&self, r: &Ray) -> bool { (**self).fast_intersects(r) }
    fn primitives(&self) -> u64 { (**self).primitives() }
    fn inside(&self, p: &Vector3<f64>) -> bool { (**self).inside(p) }
    fn surface_area(&self) -> f64 { (**self).surface_area() }
    fn sample_surface(&self, u: [f64; 3]) -> Option<(Vector3<f64>, Vector3<f64>)> { (**self).sample_surface(u) }
    fn uv(&self, p: &Vector3<f64>, face: u32) -> Option<Vector2<f64>> { (**self).uv(p, face) }
    fn undisplaced(&self, p: &Vector3<f64>, face: u32) -> Option<crate::shapes::geometry::Undisplaced> { (**self).undisplaced(p, face) }
    fn pattern_frame(&self, p: &Vector3<f64>, face: u32) -> Option<Affine3<f64>> { (**self).pattern_frame(p, face) }
    fn tolerance(&self) -> f64 { (**self).tolerance() }
    fn tangent(&self, p: &Vector3<f64>, face: u32) -> Option<Vector3<f64>> { (**self).tangent(p, face) }
    fn sample_from(&self, from: &Vector3<f64>, u: [f64; 3]) -> Option<(Vector3<f64>, Vector3<f64>, f64)> { (**self).sample_from(from, u) }
    fn pdf_from(&self, from: &Vector3<f64>, y: &Vector3<f64>, n: &Vector3<f64>) -> f64 { (**self).pdf_from(from, y, n) }
    fn is_stochastic(&self) -> bool { (**self).is_stochastic() }
    fn transmits(&self) -> bool { (**self).transmits() }
    fn transmittance(&self, r: &Ray, min: f64, max: f64) -> f64 { (**self).transmittance(r, min, max) }
    fn transmittance_color(&self, r: &Ray, min: f64, max: f64) -> crate::color::Color { (**self).transmittance_color(r, min, max) }
    fn flatten(&self) -> Option<Vec<crate::wavefront::flat::Prim>> { (**self).flatten() }
    fn flatten_faces(&self) -> Option<Vec<(crate::wavefront::flat::Prim, u32)>> { (**self).flatten_faces() }
    fn flatten_tagged(&self) -> Option<Vec<(crate::wavefront::flat::Prim, u32, u32)>> { (**self).flatten_tagged() }
    fn instance(&self) -> Option<Instanced> { (**self).instance() }
    fn instances(&self) -> Option<Vec<Instanced>> { (**self).instances() }
    fn flatten_cards(&self) -> Option<crate::wavefront::flat::FlatCards> { (**self).flatten_cards() }
    fn flatten_parts(&self) -> Option<Vec<(crate::wavefront::flat::Prim, u32)>> { (**self).flatten_parts() }
    fn bump_map(&self, face: u32) -> Option<BumpMap> { (**self).bump_map(face) }
    fn intersects_rest(&self, r: &Ray, min: f64, max: f64) -> Option<RawIntersection> { (**self).intersects_rest(r, min, max) }
    fn tessellate(&self) -> Option<Vec<(crate::wavefront::flat::Prim, u32)>> { (**self).tessellate() }
    fn occludes_rest(&self, r: &Ray, min: f64, max: f64) -> bool { (**self).occludes_rest(r, min, max) }
    fn level_of_detail(&self, r: &Ray, min: f64, max: f64) -> Option<usize> { (**self).level_of_detail(r, min, max) }
    fn kind(&self) -> &'static str { (**self).kind() }
    fn ocean(&self) -> Option<&crate::ocean::Ocean> { (**self).ocean() }
    fn medium(&self) -> Option<&crate::volume::Volume> { (**self).medium() }
    fn faces_are_primitives(&self) -> bool { (**self).faces_are_primitives() }
}

/// A face's bump map (`Geometry::bump_map`): its normals on an n by n grid of quads over the
/// face, (n + 1)^2 of them row by row (16-bit octahedral, `lod::encode_normal`), in the shape's
/// own space, and the matrix that turns them into the scene's (a transform's normal matrix).
#[derive(Clone, Debug)]
pub struct BumpMap {
    pub n: usize,
    pub texels: std::sync::Arc<Vec<[i16; 2]>>,
    pub to_world: crate::na::Matrix3<f64>,
}

impl BumpMap {
    /// Its normal at (u, v) across the face (0 to 1 each way), interpolated bilinearly between
    /// its texels, in the scene.
    pub fn normal(&self, u: f64, v: f64) -> Option<Vector3<f64>> {
        (self.to_world * BumpMap::lookup(&self.texels, self.n, u, v)?).try_normalize(1e-12)
    }

    /// The normal at (u, v) of the map of `texels`, `m` quads a side, in its own space.
    pub fn lookup(texels: &[[i16; 2]], m: usize, u: f64, v: f64) -> Option<Vector3<f64>> {
        if m == 0 { return None }
        let (x, y) = ((u * m as f64).clamp(0., m as f64), (v * m as f64).clamp(0., m as f64));
        let (i, j) = ((x.floor() as usize).min(m - 1), (y.floor() as usize).min(m - 1));
        let (fx, fy) = (x - i as f64, y - j as f64);
        let at = |a: usize, b: usize| crate::shapes::lod::decode_normal(texels[b * (m + 1) + a]);
        let n = at(i, j) * ((1. - fx) * (1. - fy)) + at(i + 1, j) * (fx * (1. - fy))
            + at(i, j + 1) * ((1. - fx) * fy) + at(i + 1, j + 1) * (fx * fy);
        n.try_normalize(1e-12)
    }
}

/// A copy of a shared shape (`Geometry::instance`): the shape, the map from its space to
/// the world, and how the faces its hits report become the copy's: (face & `keep`) | `add`.
pub struct Instanced {
    pub shape: std::sync::Arc<dyn Geometry + Sync + Send>,
    pub transform: Affine3<f64>,
    pub keep: u32,
    pub add: u32,
}

/// A geometry whose hits report `face`, so a composite object made of many of them (eg. the
/// triangles of a tree's leaves) can say which part was hit; see `RawIntersection::face`.
#[derive(Clone)]
pub struct Tagged<T: Geometry> {
    pub item: T,
    pub face: u32,
}

impl<T: Geometry> Geometry for Tagged<T> {
    fn intersects(&self, r: &Ray) -> Option<RawIntersection> {
        self.item.intersects(r).map(|i| RawIntersection { face: self.face, ..i })
    }

    fn intersects_beyond(&self, r: &Ray, min: f64) -> Option<RawIntersection> {
        self.item.intersects_beyond(r, min).map(|i| RawIntersection { face: self.face, ..i })
    }

    fn intersects_range(&self, r: &Ray, min: f64, max: f64) -> Option<RawIntersection> {
        self.item.intersects_range(r, min, max).map(|i| RawIntersection { face: self.face, ..i })
    }

    fn occludes(&self, r: &Ray, min: f64, max: f64) -> bool {
        self.item.occludes(r, min, max)
    }

    fn transformed_bounds(&self, t: &Affine3<f64>) -> BBox {
        self.item.transformed_bounds(t)
    }

    // Its item's primitives, each reporting this one's face, as its hits do.
    fn flatten_faces(&self) -> Option<Vec<(crate::wavefront::flat::Prim, u32)>> {
        Some(self.item.flatten()?.into_iter().map(|p| (p, self.face)).collect())
    }

    fn bounds(&self) -> BBox {
        self.item.bounds()
    }

    fn surface_area(&self) -> f64 {
        self.item.surface_area()
    }

    fn sample_surface(&self, u: [f64; 3]) -> Option<(Vector3<f64>, Vector3<f64>)> {
        self.item.sample_surface(u)
    }

    fn uv(&self, p: &Vector3<f64>, _face: u32) -> Option<Vector2<f64>> {
        self.item.uv(p, 0)
    }

    fn tolerance(&self) -> f64 {
        self.item.tolerance()
    }

    fn tangent(&self, p: &Vector3<f64>, _face: u32) -> Option<Vector3<f64>> {
        self.item.tangent(p, 0)
    }

    fn sample_from(&self, from: &Vector3<f64>, u: [f64; 3]) -> Option<(Vector3<f64>, Vector3<f64>, f64)> {
        self.item.sample_from(from, u)
    }

    fn pdf_from(&self, from: &Vector3<f64>, y: &Vector3<f64>, n: &Vector3<f64>) -> f64 {
        self.item.pdf_from(from, y, n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes::triangle::Triangle;
    use crate::shapes::geometry_set::GeometrySet;
    use std::sync::Arc;

    #[test]
    fn test_tagged_hits_report_their_face() {
        // Two parallel triangles, the nearer tagged 7 and the farther 3, in a set.
        let at = |z: f64, face: u32| Arc::new(Tagged {
            item: Triangle::new(Vector3::new(-1., -1., z), Vector3::new(1., -1., z), Vector3::new(0., 1., z)),
            face,
        });
        let items = vec![at(2., 3), at(1., 7)];
        let tree = GeometrySet::new(&items);
        let r = Ray { ro: Vector3::new(0., 0., -5.), rd: Vector3::new(0., 0., 1.) };
        assert_eq!(tree.intersects(&r).unwrap().face, 7);
        let back = Ray { ro: Vector3::new(0., 0., 5.), rd: Vector3::new(0., 0., -1.) };
        assert_eq!(tree.intersects(&back).unwrap().face, 3);
    }
}
