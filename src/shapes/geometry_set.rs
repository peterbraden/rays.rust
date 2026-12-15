use crate::shapes::geometry::Geometry;
use crate::shapes::bbox::BBox;
use crate::ray::Ray;
use crate::intersection::RawIntersection;
use crate::bvh::Bvh;
use crate::na::Vector3;
use crate::na::geometry::Affine3;
use std::sync::Arc;

/// Many geometries traced as one, behind a bounding volume hierarchy (`crate::bvh::Bvh`): the
/// triangles of a tree's bark or leaves, or the instancing transforms placing the trees of a
/// forest.
///
/// Its items overlap, as neighbouring trees' crowns and long thin bark triangles do, which a
/// BVH handles well: each item is in one leaf, so is tested at most once per ray. On the
/// forest demo, against the octree this replaced, the trees tested per ray fell from 101 to 18
/// and the triangles from 2600 to 75. It passes the range searched on to its items, so a tree
/// stops at the nearest hit found so far elsewhere, and a shadow ray stops at the first leaf.
///
/// The items are kept by value, in the order of the BVH's leaves, rather than as the `Arc`s
/// they are given in: a leaf's triangles then lie together in memory, where as separate
/// allocations each test of one was a cache miss (the Christmas tree's shadow rays spent a
/// fifth of the render in them).
pub struct GeometrySet<T: Geometry + Send> {
    bvh: Bvh,
    items: Vec<T>,
    primitives: u64,
}

impl<T: Geometry + Send + Clone> GeometrySet<T> {
    pub fn new(items: &[Arc<T>]) -> GeometrySet<T> {
        let primitives = items.iter().map(|t| t.primitives()).sum();
        let (bvh, items) = Bvh::build(items.iter().map(|t| (**t).clone()).collect(), |t| t.bounds());
        GeometrySet { bvh, items, primitives }
    }
}

impl<T: Geometry + Send> GeometrySet<T> {

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// Which of a set's items is at `p`, a point on its surface hit as `face`: the one met
/// there by short rays through it along the axes, `nearest` searching the set for a ray's
/// nearest hit within a distance (the item's index and the hit). For what a hit doesn't carry
/// (`Geometry::uv`), asked of a set by only the point and the face. Faces are compared below
/// `forest::PART_SHIFT`: a forest's material asks with the part taken off.
const PART_MASK: u32 = (1 << crate::procedural::forest::PART_SHIFT) - 1;

pub fn item_at(p: &Vector3<f64>, face: u32, mut nearest: impl FnMut(&Ray, f64) -> Option<(usize, RawIntersection)>) -> Option<usize> {
    let reach = 1e-7 * (1. + p.amax());
    let mut best: Option<(usize, f64)> = None;
    for axis in [Vector3::x(), Vector3::y(), Vector3::z()] {
        let r = Ray { ro: p - axis * reach, rd: axis };
        if let Some((i, h)) = nearest(&r, 2. * reach).filter(|(_, h)| (h.face ^ face) & PART_MASK == 0) {
            let off = (h.point - p).norm();
            if best.is_none_or(|(_, b)| off < b) {
                best = Some((i, off));
            }
        }
    }
    best.map(|(i, _)| i)
}

impl<T: Geometry + Sync + Send> Geometry for GeometrySet<T> {
    fn intersects(&self, r: &Ray) -> Option<RawIntersection> {
        self.intersects_range(r, 0., f64::INFINITY)
    }

    fn intersects_beyond(&self, r: &Ray, min: f64) -> Option<RawIntersection> {
        self.intersects_range(r, min, f64::INFINITY)
    }

    fn intersects_range(&self, r: &Ray, min: f64, max: f64) -> Option<RawIntersection> {
        if self.items.is_empty() {
            return None;
        }
        self.bvh.nearest(r, min, max, |i, best| self.items[i].intersects_range(r, min, best)).map(|(_, x)| x)
    }

    fn occludes(&self, r: &Ray, min: f64, max: f64) -> bool {
        !self.items.is_empty() && self.bvh.any_hit(r, min, max, |i| self.items[i].occludes(r, min, max))
    }

    // Its item's at `p` (`item_at`): a leaf's place on its leaf, among a tree's leaves.
    fn uv(&self, p: &Vector3<f64>, face: u32) -> Option<crate::na::Vector2<f64>> {
        if self.items.is_empty() {
            return None;
        }
        let i = item_at(p, face, |r, max| self.bvh.nearest(r, 0., max, |i, best| self.items[i].intersects_range(r, 0., best)))?;
        self.items[i].uv(p, face)
    }

    fn bounds(&self) -> BBox {
        if self.items.is_empty() { BBox::empty() } else { self.bvh.bounds() }
    }

    fn transformed_bounds(&self, t: &Affine3<f64>) -> BBox {
        // A few items, such as a tree's parts, are asked themselves, so their own inner boxes
        // count; many, by the BVH's boxes over them.
        if self.items.len() <= 8 {
            self.items.iter().fold(BBox::empty(), |b, i| b.union(&i.transformed_bounds(t)))
        } else {
            self.bvh.transformed_bounds(t)
        }
    }

    /// Its items' primitives together, if every item has them: a set of triangles is as flat
    /// as a mesh.
    fn flatten(&self) -> Option<Vec<crate::wavefront::flat::Prim>> {
        let mut all = Vec::new();
        for item in &self.items {
            all.extend(item.flatten()?);
        }
        Some(all)
    }

    /// Each item's primitives with the faces they report, as the set's hits report its items'
    /// (a tree's leaves, `Tagged` with the leaf each triangle is of).
    fn flatten_faces(&self) -> Option<Vec<(crate::wavefront::flat::Prim, u32)>> {
        let mut all = Vec::new();
        for item in &self.items {
            all.extend(item.flatten_faces()?);
        }
        Some(all)
    }

    fn instances(&self) -> Option<Vec<crate::shapes::geometry::Instanced>> {
        self.items.iter().map(|i| i.instance()).collect()
    }

    fn flatten_cards(&self) -> Option<crate::wavefront::flat::FlatCards> {
        let mut all = crate::wavefront::flat::FlatCards::default();
        for item in &self.items {
            all.append(item.flatten_cards()?);
        }
        Some(all)
    }

    fn flatten_tagged(&self) -> Option<Vec<(crate::wavefront::flat::Prim, u32, u32)>> {
        let mut all = Vec::new();
        for item in &self.items {
            all.extend(item.flatten_tagged()?);
        }
        Some(all)
    }

    /// The primitives of every item: an instanced tree counts all its triangles each time.
    fn primitives(&self) -> u64 {
        self.primitives
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes::sphere::Sphere;
    use crate::geometry::Pcg32;

    /// Flattened, a set of tagged triangles (a tree's leaves) is its triangles, each with the
    /// face its hits report.
    #[test]
    fn test_flattened_faces_are_the_hits_faces() {
        use crate::shapes::geometry::Tagged;
        use crate::shapes::triangle::Triangle;
        let mut rng = Pcg32::new(3, 0);
        let mut u = || rng.next_f64();
        let leaves: Vec<Arc<Tagged<Arc<Triangle>>>> = (0 .. 200).map(|k| {
            let c = Vector3::new(u() * 4. - 2., u() * 4. - 2., u() * 4. - 2.);
            let d = |u: f64| Vector3::new(u - 0.5, u * 0.7 - 0.2, 0.3 - u);
            Arc::new(Tagged { item: Arc::new(Triangle::new(c, c + d(u()), c + d(u()).yzx())), face: k / 3 })
        }).collect();
        let set = GeometrySet::new(&leaves);
        let prims = set.flatten_faces().unwrap();
        let mut hits = 0;
        for _ in 0 .. 3000 {
            let r = Ray { ro: Vector3::new(u() * 8. - 4., u() * 8. - 4., -6.), rd: Vector3::new(u() * 0.4 - 0.2, u() * 0.4 - 0.2, 1.).normalize() };
            let flat = prims.iter().filter_map(|(p, f)| p.intersect(&r, 1e-9, f64::INFINITY).map(|h| (h.0, *f))).min_by(|a, b| a.0.total_cmp(&b.0));
            match (set.intersects(&r), flat) {
                (None, None) => (),
                (Some(x), Some((dist, face))) => {
                    hits += 1;
                    assert!((x.dist - dist).abs() < 1e-9 * (1. + dist));
                    assert_eq!(x.face, face);
                },
                (x, f) => panic!("{:?} vs {:?}", x.map(|x| x.dist), f),
            }
        }
        assert!(hits > 100, "{}", hits);
    }

    /// Random overlapping spheres, and the nearest hit by testing every one.
    #[test]
    fn test_finds_the_nearest_hit_as_testing_everything_does() {
        let mut rng = Pcg32::new(1, 0);
        let mut u = || rng.next_f64();
        let spheres: Vec<Arc<Sphere>> = (0 .. 500).map(|_| {
            Arc::new(Sphere::new(Vector3::new(u() * 20. - 10., u() * 20. - 10., u() * 20. - 10.), 0.2 + u()))
        }).collect();
        let set = GeometrySet::new(&spheres);
        assert_eq!(set.len(), 500);
        for _ in 0 .. 2000 {
            let r = Ray {
                ro: Vector3::new(u() * 40. - 20., u() * 40. - 20., u() * 40. - 20.),
                rd: Vector3::new(u() - 0.5, u() - 0.5, u() - 0.5) * (0.5 + 3. * u()),
            };
            let expected = spheres.iter().filter_map(|s| s.intersects(&r)).map(|h| h.dist).fold(f64::INFINITY, f64::min);
            let got = set.intersects(&r).map_or(f64::INFINITY, |h| h.dist);
            assert!(got == expected, "{} vs {}", got, expected);
        }
        // Its bounds hold every item's.
        let b = set.bounds();
        assert!(spheres.iter().all(|s| b.contains(&s.bounds())));
    }

    #[test]
    fn test_empty_and_coincident_items() {
        let none: GeometrySet<Sphere> = GeometrySet::new(&[]);
        let r = Ray { ro: Vector3::new(0., 0., -5.), rd: Vector3::new(0., 0., 1.) };
        assert!(none.intersects(&r).is_none());
        // Items whose centres coincide can't be split; they still all get tested.
        let same: Vec<Arc<Sphere>> = (1 .. 10).map(|k| Arc::new(Sphere::new(Vector3::zeros(), k as f64 * 0.1))).collect();
        assert!((GeometrySet::new(&same).intersects(&r).unwrap().dist - 4.1).abs() < 1e-9);
    }
}
