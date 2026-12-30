//! Copies of one shape, each its own transform of it (a scene's `"instances"`): a `GeometrySet`
//! of transforms, which the wavefront keeps as one prototype and its instances, whose hits also
//! say which copy was hit, in the bits of their `face` above the item's own. So what a shape
//! knows by face (its pattern coordinates and frame, its texture coordinates) reaches a
//! material through the copy, and a pattern goes with each copy as it does with a transform.

use crate::intersection::RawIntersection;
use crate::na::{Affine3, Vector2, Vector3};
use crate::ray::Ray;
use crate::shapes::bbox::BBox;
use crate::shapes::geometry::{Geometry, Instanced};
use crate::shapes::geometry_set::GeometrySet;
use crate::shapes::transform::Transform;
use std::sync::Arc;

/// One copy: its hits' faces the item's, under the copy's number (`add`, above `keep`).
#[derive(Clone)]
struct Numbered {
    item: Arc<Transform>,
    keep: u32,
    add: u32,
}

impl Numbered {
    fn own(&self, i: RawIntersection) -> RawIntersection {
        RawIntersection { face: (i.face & self.keep) | self.add, ..i }
    }
}

impl Geometry for Numbered {
    fn intersects(&self, r: &Ray) -> Option<RawIntersection> { self.item.intersects(r).map(|i| self.own(i)) }
    fn intersects_beyond(&self, r: &Ray, min: f64) -> Option<RawIntersection> { self.item.intersects_beyond(r, min).map(|i| self.own(i)) }
    fn intersects_range(&self, r: &Ray, min: f64, max: f64) -> Option<RawIntersection> { self.item.intersects_range(r, min, max).map(|i| self.own(i)) }
    fn occludes(&self, r: &Ray, min: f64, max: f64) -> bool { self.item.occludes(r, min, max) }
    fn bounds(&self) -> BBox { self.item.bounds() }
    fn transformed_bounds(&self, t: &Affine3<f64>) -> BBox { self.item.transformed_bounds(t) }
    fn primitives(&self) -> u64 { self.item.primitives() }
    fn instance(&self) -> Option<Instanced> { self.item.instance().map(|i| Instanced { keep: i.keep & self.keep, add: i.add | self.add, ..i }) }
    fn flatten(&self) -> Option<Vec<crate::wavefront::flat::Prim>> { self.item.flatten() }
    fn flatten_faces(&self) -> Option<Vec<(crate::wavefront::flat::Prim, u32)>> {
        Some(self.item.flatten_faces()?.into_iter().map(|(p, f)| (p, (f & self.keep) | self.add)).collect())
    }
}

pub struct Instances {
    set: GeometrySet<Numbered>,
    /// The copies by number.
    copies: Vec<Arc<Transform>>,
    /// Bits of a face that are the item's own; None where hits don't say which copy they are of
    /// (an item whose faces aren't simply its primitives' numbers, or too many of them).
    bits: Option<u32>,
}

impl Instances {
    /// `item` placed by each of `places`.
    pub fn new(item: Arc<dyn Geometry + Sync + Send>, places: &[Affine3<f64>]) -> Instances {
        let bits = u64::BITS - item.primitives().saturating_sub(1).leading_zeros();
        let bits = (item.faces_are_primitives() && bits < 32 && (places.len() as u64) << bits <= 1 << 32).then_some(bits);
        let copies: Vec<Arc<Transform>> = places.iter().map(|m| Arc::new(Transform::new(item.clone(), *m))).collect();
        let numbered: Vec<Arc<Numbered>> = copies.iter().enumerate().map(|(k, item)| Arc::new(match bits {
            Some(b) => Numbered { item: item.clone(), keep: (1 << b) - 1, add: (k as u32) << b },
            None => Numbered { item: item.clone(), keep: u32::MAX, add: 0 },
        })).collect();
        Instances { set: GeometrySet::new(&numbered), copies, bits }
    }

    /// The copy a face is of, and its face there.
    fn copy(&self, face: u32) -> Option<(&Transform, u32)> {
        let b = self.bits?;
        self.copies.get((face >> b) as usize).map(|t| (&**t, face & ((1 << b) - 1)))
    }
}

impl Geometry for Instances {
    fn intersects(&self, r: &Ray) -> Option<RawIntersection> { self.set.intersects(r) }
    fn intersects_beyond(&self, r: &Ray, min: f64) -> Option<RawIntersection> { self.set.intersects_beyond(r, min) }
    fn intersects_range(&self, r: &Ray, min: f64, max: f64) -> Option<RawIntersection> { self.set.intersects_range(r, min, max) }
    fn occludes(&self, r: &Ray, min: f64, max: f64) -> bool { self.set.occludes(r, min, max) }
    fn bounds(&self) -> BBox { self.set.bounds() }
    fn transformed_bounds(&self, t: &Affine3<f64>) -> BBox { self.set.transformed_bounds(t) }
    fn primitives(&self) -> u64 { self.set.primitives() }
    fn instances(&self) -> Option<Vec<Instanced>> { self.set.instances() }
    fn flatten(&self) -> Option<Vec<crate::wavefront::flat::Prim>> { self.set.flatten() }
    fn flatten_faces(&self) -> Option<Vec<(crate::wavefront::flat::Prim, u32)>> { self.set.flatten_faces() }

    fn uv(&self, p: &Vector3<f64>, face: u32) -> Option<Vector2<f64>> {
        self.copy(face).and_then(|(t, f)| t.uv(p, f))
    }

    fn pattern_frame(&self, p: &Vector3<f64>, face: u32) -> Option<Affine3<f64>> {
        self.copy(face).and_then(|(t, f)| t.pattern_frame(p, f))
    }
}
