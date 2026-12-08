/// Where the trees of a forest stand.
///
/// A forest is a few generated trees per species, placed many times as instances (see
/// `crate::shapes::transform::Transform`), so it costs memory for its distinct trees, not for
/// every tree. To keep the repetition from showing, every placed tree is turned to a random
/// heading, scaled a little, and half of them mirrored, which doubles the distinct shapes.
///
/// Placement follows what makes real stands look natural, after Oliver Deussen, Pat Hanrahan,
/// Bernd Lintermann, Radomír Měch, Matt Pharr and Przemyslaw Prusinkiewicz, "Realistic Modeling
/// and Rendering of Plant Ecosystems", SIGGRAPH '98, 275-286, doi:10.1145/280814.280898, who
/// distribute plants by competition for space and by ecological patterns, then instance them:
/// - Trees compete for space, so neighbours keep a minimum distance, in proportion to their
///   size. That's Poisson-disk sampling, done by dart throwing as Robert L. Cook describes in
///   "Stochastic Sampling in Computer Graphics", ACM Transactions on Graphics 5(1), 51-72, 1986,
///   doi:10.1145/7529.8927: random candidates, each kept only if it's far enough from those
///   already kept, until candidates run out. It looks irregular without clumping or gaps, as
///   a stand thinned by competition does.
/// - Species grow in patches (stands) rather than evenly mixed: each species' chance at a spot
///   is weighted by its own smooth noise field, as strongly as `patchiness` says.
/// - Clearings: a further noise field leaves `clearings` of the area open.
/// - Trees stand only on the surface, dropped onto it from above, and not where it is steeper
///   than `max_slope`.
use crate::na::{Vector2, Vector3};
use crate::geometry::Pcg32;
use crate::noise::PerlinNoise;
use crate::ray::Ray;
use crate::shapes::geometry::Geometry;
use crate::shapes::bbox::BBox;
use crate::intersection::{Intersection, RawIntersection};
use crate::material::model::{MaterialModel, ScatteredRay};
use crate::material::texture::Medium;
use crate::scene::Scene;

/// Bits of a hit's `face` left for the part's own use, eg. the leaf's number; the bits above
/// them say which part of a multi-part object was hit.
pub const PART_SHIFT: u32 = 22;

/// One of the parts of an object made of many, each with its own material: its hits' faces
/// say which part, in the bits from `PART_SHIFT` up, keeping the item's own face below.
///
/// A whole forest is one object of such parts, the bark and leaves of every placed tree, so a
/// ray searches one acceleration structure and stops at the first tree it meets. As separate
/// objects, one per tree part, each spanning the whole forest, every ray searched them all.
#[derive(Clone)]
pub struct PartOf<T: Geometry> {
    pub item: T,
    pub part: u32,
}

impl<T: Geometry> PartOf<T> {
    fn own(&self, i: RawIntersection) -> RawIntersection {
        RawIntersection { face: (self.part << PART_SHIFT) | (i.face & ((1 << PART_SHIFT) - 1)), ..i }
    }
}

impl<T: Geometry> Geometry for PartOf<T> {
    fn intersects(&self, r: &Ray) -> Option<RawIntersection> {
        self.item.intersects(r).map(|i| self.own(i))
    }

    fn intersects_beyond(&self, r: &Ray, min: f64) -> Option<RawIntersection> {
        self.item.intersects_beyond(r, min).map(|i| self.own(i))
    }

    fn intersects_range(&self, r: &Ray, min: f64, max: f64) -> Option<RawIntersection> {
        self.item.intersects_range(r, min, max).map(|i| self.own(i))
    }

    fn occludes(&self, r: &Ray, min: f64, max: f64) -> bool {
        self.item.occludes(r, min, max)
    }

    // Its item's primitives, their faces this part's as its hits' are (`own`).
    fn flatten_faces(&self) -> Option<Vec<(crate::wavefront::flat::Prim, u32)>> {
        Some(self.item.flatten_faces()?.into_iter().map(|(p, face)| (p, (self.part << PART_SHIFT) | (face & ((1 << PART_SHIFT) - 1)))).collect())
    }

    fn flatten_tagged(&self) -> Option<Vec<(crate::wavefront::flat::Prim, u32, u32)>> {
        Some(self.flatten_faces()?.into_iter().map(|(p, face)| (p, face, 0)).collect())
    }

    // Its item's primitives and cards, the faces of both this part's.
    fn flatten_cards(&self) -> Option<crate::wavefront::flat::FlatCards> {
        Some(self.item.flatten_cards()?.map_faces(|face| (self.part << PART_SHIFT) | (face & ((1 << PART_SHIFT) - 1))))
    }

    // Its item's copy, its faces this part's (as `own`).
    fn instance(&self) -> Option<crate::shapes::geometry::Instanced> {
        let mask = (1 << PART_SHIFT) - 1;
        self.item.instance().map(|i| crate::shapes::geometry::Instanced { keep: i.keep & mask, add: (i.add & mask) | (self.part << PART_SHIFT), ..i })
    }

    fn bounds(&self) -> BBox {
        self.item.bounds()
    }

    fn transformed_bounds(&self, t: &crate::na::Affine3<f64>) -> BBox {
        self.item.transformed_bounds(t)
    }

    fn primitives(&self) -> u64 {
        self.item.primitives()
    }
}

/// The material of an object of `PartOf` parts: each hit is scattered by its part's medium,
/// with the part's own face.
pub struct PartsMaterial {
    pub parts: Vec<Box<dyn Medium + Sync + Send>>,
}

impl MaterialModel for PartsMaterial {
    fn face_parts(&self) -> Option<Vec<Option<crate::wavefront::flat::FlatMaterial>>> {
        Some(self.parts.iter().map(|p| p.flat_material()).collect())
    }

    fn scatter(&self, r: &Ray, intersection: &Intersection, s: &Scene) -> ScatteredRay {
        let part = (intersection.face >> PART_SHIFT) as usize;
        let own = Intersection { face: intersection.face & ((1 << PART_SHIFT) - 1), ..*intersection };
        self.parts[part].material_at(intersection.point).scatter(r, &own, s)
    }
}

/// A geometry shared by every placement of a tree at one level of detail: all its parts, each
/// numbered (`PartOf`).
pub type Model = std::sync::Arc<dyn Geometry + Sync + Send>;

/// A tree placed in a forest: its model (by number, in its `Stand`), turned `yaw` about the
/// vertical (as cosine and sine), scaled by `scale`, mirrored in x if `mirror`, and moved to
/// `at`. A forest places hundreds of thousands of trees, so this keeps to what a forest's
/// placement needs, in 28 bytes of single precision (a tenth of a millimetre a few kilometres
/// out; arithmetic is in double), where a general instancing `Transform` keeps a pair of 4x4
/// matrices.
#[derive(Clone, Copy, Debug)]
pub struct Placed {
    at: [f32; 3],
    cos: f32,
    sin: f32,
    scale: f32,
    /// The model's number, with `MIRROR` set if mirrored.
    model: u32,
}

/// Marks a mirrored placement in `Placed::model`.
const MIRROR: u32 = 1 << 31;

impl Placed {
    pub fn new(model: u32, at: Vector3<f64>, yaw_degrees: f64, scale: f64, mirror: bool) -> Placed {
        assert!(model < MIRROR, "too many tree models in a forest");
        let yaw = yaw_degrees.to_radians();
        Placed {
            at: [at.x as f32, at.y as f32, at.z as f32],
            cos: yaw.cos() as f32,
            sin: yaw.sin() as f32,
            scale: scale as f32,
            model: model | if mirror { MIRROR } else { 0 },
        }
    }

    /// Its bits, to tell placements apart.
    fn key(&self) -> [u32; 7] {
        [self.at[0].to_bits(), self.at[1].to_bits(), self.at[2].to_bits(), self.cos.to_bits(), self.sin.to_bits(), self.scale.to_bits(), self.model]
    }

    fn from_key(k: &[u32; 7]) -> Placed {
        let f = f32::from_bits;
        Placed { at: [f(k[0]), f(k[1]), f(k[2])], cos: f(k[3]), sin: f(k[4]), scale: f(k[5]), model: k[6] }
    }

    /// Which of its stand's models this places.
    pub fn model(&self) -> usize {
        (self.model & !MIRROR) as usize
    }

    pub fn at(&self) -> Vector3<f64> {
        Vector3::new(self.at[0] as f64, self.at[1] as f64, self.at[2] as f64)
    }

    pub fn scale(&self) -> f64 {
        self.scale as f64
    }

    /// The turn about the vertical, as its cosine and sine.
    pub fn turn(&self) -> (f64, f64) {
        (self.cos as f64, self.sin as f64)
    }

    pub fn mirrored(&self) -> bool {
        self.model & MIRROR != 0
    }

    fn sx(&self) -> f64 {
        if self.mirrored() { -1. } else { 1. }
    }

    /// A world vector in the model's frame: unturned, unscaled, unmirrored.
    fn local_vector(&self, v: &Vector3<f64>) -> Vector3<f64> {
        let (c, s) = self.turn();
        let (x, z) = (c * v.x - s * v.z, s * v.x + c * v.z);
        Vector3::new(self.sx() * x, v.y, z) / self.scale()
    }

    /// A point of the model's in the world.
    fn world_point(&self, p: &Vector3<f64>) -> Vector3<f64> {
        let (c, s) = self.turn();
        let k = self.scale();
        let (x, y, z) = (self.sx() * p.x * k, p.y * k, p.z * k);
        self.at() + Vector3::new(c * x + s * z, y, -s * x + c * z)
    }

    /// A normal of the model's in the world: the scale is uniform, so only turned and mirrored.
    fn normal_to_world(&self, n: &Vector3<f64>) -> Vector3<f64> {
        let (c, s) = self.turn();
        let x = self.sx() * n.x;
        Vector3::new(c * x + s * n.z, n.y, -s * x + c * n.z).normalize()
    }

    fn local_ray(&self, r: &Ray) -> Ray {
        Ray { ro: self.local_vector(&(r.ro - self.at())), rd: self.local_vector(&r.rd) }
    }

    /// The vertex the rays now traced leave (`shapes::leaving`), in the model's frame.
    fn local_vertex(&self) -> Option<crate::shapes::leaving::Leaving> {
        let k = self.scale();
        crate::shapes::leaving::current().map(|v| crate::shapes::leaving::Leaving {
            point: self.local_vector(&(v.point - self.at())),
            tolerance: v.tolerance / k,
            reach: v.reach / k,
        })
    }

    fn hit_range(&self, model: &Model, r: &Ray, min: f64, max: f64) -> Option<RawIntersection> {
        // Distances along the ray shrink with the model, its scale being uniform.
        let k = self.scale();
        let local = self.local_ray(r);
        crate::shapes::leaving::with(self.local_vertex(), || model.intersects_range(&local, min / k, max / k)).map(|h| RawIntersection {
            dist: h.dist * k,
            point: self.world_point(&h.point),
            normal: self.normal_to_world(&h.normal),
            ..h
        })
    }

    /// Its bounds, where `model` is its model: the model's own transformed bounds, which a
    /// model of parts in BVHs makes from their inner boxes (`Geometry::transformed_bounds`),
    /// rather than its box turned, which for a tree turned 45° is half as wide again as its
    /// crown. The trees' BVH is the forest's largest cost, and looser boxes are entered by
    /// more rays.
    pub fn bounds(&self, model: &Model) -> BBox {
        model.transformed_bounds(&self.transform())
    }

    /// Its map from the model's frame to the world: as `world_point`, mirror, scale, turn
    /// about the vertical, then move.
    pub fn transform(&self) -> crate::na::Affine3<f64> {
        let (c, s) = self.turn();
        let (k, sx) = (self.scale(), self.sx());
        let at = self.at();
        crate::na::Affine3::from_matrix_unchecked(crate::na::Matrix4::new(
            c * sx * k, 0., s * k, at.x,
            0., k, 0., at.y,
            -s * sx * k, 0., c * k, at.z,
            0., 0., 0., 1.))
    }
}

/// The trees of a forest, stored in one array behind a BVH (`crate::bvh::Bvh`), and the models
/// they place.
///
/// A forest seen along a camera path (an animation's frames, `Lod::eyes`) has a view for each
/// frame: its trees each at the level of detail that frame's eye calls for, the levels every
/// view needs built once and shared. Which view rays meet is `show_view`'s, for every stand;
/// a forest built for one camera has one.
pub struct Stand {
    views: Vec<View>,
    models: Vec<Model>,
    /// Each model's level of detail (`shapes::lod`), 0 its full detail.
    levels: Vec<usize>,
    /// Every view's bounds together, so the scene's structure holds the forest in any of them.
    bounds: BBox,
}

/// One view of a stand: its trees and the BVH over them.
struct View {
    bvh: crate::bvh::Bvh,
    trees: Vec<Placed>,
    primitives: u64,
}

/// The view of every forest that rays meet: frame `k` of the camera path they were built for
/// (`Lod::eyes`), or the last where there are fewer. Only between frames: rays rendering
/// meanwhile would see trees change under them.
pub fn show_view(k: usize) {
    VIEW.store(k, std::sync::atomic::Ordering::Relaxed);
}

static VIEW: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl Stand {
    pub fn new(models: Vec<Model>, trees: Vec<Placed>) -> Stand {
        let levels = vec![0; models.len()];
        Stand::with_views(models, levels, vec![trees])
    }

    /// A stand of `models`, of the levels of detail `levels`, seen as each of `views`, each the
    /// trees placed for one frame of a camera path.
    pub fn with_views(models: Vec<Model>, levels: Vec<usize>, views: Vec<Vec<Placed>>) -> Stand {
        use rayon::prelude::*;
        assert_eq!(models.len(), levels.len());
        // A tree's bounds, which its model's parts make from their inner boxes, are most of
        // the cost of a view's BVH; along a camera path most trees keep their model from one
        // view to the next, so each placement's are found once.
        let bounds: std::collections::HashMap<[u32; 7], BBox> = if views.len() > 1 {
            let distinct: std::collections::HashSet<[u32; 7]> = views.iter().flatten().map(Placed::key).collect();
            let distinct: Vec<[u32; 7]> = distinct.into_iter().collect();
            distinct.par_iter().map(|k| { let t = Placed::from_key(k); (*k, t.bounds(&models[t.model()])) }).collect()
        } else {
            Default::default()
        };
        let bounds_of = |t: &Placed| bounds.get(&t.key()).copied().unwrap_or_else(|| t.bounds(&models[t.model()]));
        let views: Vec<View> = views.into_par_iter().map(|trees| {
            let primitives = trees.iter().map(|t| models[t.model()].primitives()).sum();
            let (bvh, trees) = crate::bvh::Bvh::build(trees, bounds_of);
            View { bvh, trees, primitives }
        }).collect();
        let bounds = views.iter().filter(|v| !v.trees.is_empty())
            .fold(BBox::empty(), |b, v| b.union(&v.bvh.bounds()));
        Stand { views, models, levels, bounds }
    }

    fn view(&self) -> &View {
        &self.views[VIEW.load(std::sync::atomic::Ordering::Relaxed).min(self.views.len() - 1)]
    }

    /// How many views it has (`show_view`).
    pub fn views(&self) -> usize {
        self.views.len()
    }

    fn nearest(&self, r: &Ray, min: f64, max: f64) -> Option<(usize, RawIntersection)> {
        let view = self.view();
        if view.trees.is_empty() {
            return None;
        }
        view.bvh.nearest(r, min, max, |i, best| {
            let t = &view.trees[i];
            t.hit_range(&self.models[t.model()], r, min, best)
        })
    }
}

impl Geometry for Stand {
    fn intersects(&self, r: &Ray) -> Option<RawIntersection> {
        self.intersects_range(r, 0., f64::INFINITY)
    }

    fn intersects_beyond(&self, r: &Ray, min: f64) -> Option<RawIntersection> {
        self.intersects_range(r, min, f64::INFINITY)
    }

    fn intersects_range(&self, r: &Ray, min: f64, max: f64) -> Option<RawIntersection> {
        self.nearest(r, min, max).map(|(_, x)| x)
    }

    fn occludes(&self, r: &Ray, min: f64, max: f64) -> bool {
        let view = self.view();
        !view.trees.is_empty() && view.bvh.any_hit(r, min, max, |i| {
            let t = &view.trees[i];
            let local = t.local_ray(r);
            crate::shapes::leaving::with(t.local_vertex(), || self.models[t.model()].occludes(&local, min / t.scale(), max / t.scale()))
        })
    }

    fn bounds(&self) -> BBox {
        self.bounds
    }

    fn primitives(&self) -> u64 {
        self.view().primitives
    }

    fn level_of_detail(&self, r: &Ray, min: f64, max: f64) -> Option<usize> {
        self.nearest(r, min, max).map(|(i, _)| self.levels[self.view().trees[i].model()])
    }

    // Each tree, a copy of its model (`Placed::transform`): instances for the wavefront's
    // kernels where every model flattens (`flat::prototypes_of`).
    fn instances(&self) -> Option<Vec<crate::shapes::geometry::Instanced>> {
        Some(self.view().trees.iter().map(|t| crate::shapes::geometry::Instanced {
            shape: self.models[t.model()].clone(), transform: t.transform(), keep: u32::MAX, add: 0,
        }).collect())
    }
}

/// How to choose each placed tree's level of detail (`crate::shapes::lod`): by the size of a
/// pixel where it stands, seen from each of `eyes`: the camera's, or the frames' of a camera
/// path, one view of the forest each (`Stand::with_views`).
#[derive(Clone, Debug)]
pub struct Lod {
    pub eyes: Vec<Vector3<f64>>,
    /// The angle between neighbouring pixels, in radians.
    pub pixel_angle: f64,
    /// The largest detail dropped, in pixels.
    pub pixels: f64,
    pub max_level: usize,
}

impl Lod {
    /// The level of detail for a tree whose own `bounds` (about its base) are placed at `at`,
    /// scaled by `scale`, whose pieces are `base` across, seen from each of the eyes: by the
    /// size of a pixel at its nearest point to the eye, in the tree's own units. A tree is
    /// placed turned and maybe mirrored, so its nearest point is taken from a sphere about its
    /// bounds.
    pub fn levels(&self, bounds: &BBox, at: Vector3<f64>, scale: f64, base: f64) -> Vec<usize> {
        self.eyes.iter().map(|eye| self.level(bounds, at, scale, base, eye)).collect()
    }

    fn level(&self, bounds: &BBox, at: Vector3<f64>, scale: f64, base: f64, eye: &Vector3<f64>) -> usize {
        let mid = (bounds.min.coords + bounds.max.coords) * 0.5;
        let centre = at + Vector3::new(0., mid.y * scale, 0.);
        let radius = (0.5 * (bounds.max - bounds.min).norm() + mid.xz().norm()) * scale;
        let distance = ((centre - eye).norm() - radius).max(0.);
        // Beyond the coarsest level worth making, a card as large as the whole tree.
        let most = crate::shapes::lod::level_for(base, (bounds.max - bounds.min).max(), 1., self.max_level) + 1;
        crate::shapes::lod::level_for(base, distance * self.pixel_angle / scale, self.pixels, most.min(self.max_level))
    }
}

/// A species' share of a forest.
#[derive(Clone, Debug)]
pub struct ForestSpecies {
    /// How common it is, relative to the others.
    pub weight: f64,
    /// Distance to its neighbours, relative to the forest's `spacing`: smaller for shrubs.
    pub spacing: f64,
    /// Variation of each tree's size, as a fraction of it.
    pub scale_v: f64,
}

/// The layout of a forest.
#[derive(Clone, Debug)]
pub struct ForestLayout {
    /// The area covered, in x and z.
    pub min: Vector2<f64>,
    pub max: Vector2<f64>,
    /// Typical distance between neighbouring trees.
    pub spacing: f64,
    /// Fraction of the area left as clearings.
    pub clearings: f64,
    /// Size of the clearings and of single-species stands.
    pub patch_size: f64,
    /// 0 for species evenly mixed, up to about 1 for stands of mostly one species.
    pub patchiness: f64,
    /// Steepest ground a tree will grow on, in degrees.
    pub max_slope: f64,
    /// Distinct trees grown per species, shared among its placements.
    pub variants: usize,
    /// 0 for copies spread evenly (each kept its spacing from the rest, the area filled), up
    /// to 1 for copies in clumps with open ground between: a dart lands beside a copy already
    /// placed with this chance, starting a clump elsewhere only rarely, and each clump grows
    /// to a size of its own (as rockfall leaves its blocks, and seedlings gather round their
    /// parents: a Neyman-Scott cluster process, thinned by the spacing).
    pub clustering: f64,
    /// Placed on a jittered grid rather than by dart throwing: one candidate in each cell of
    /// the closest spacing, kept by the favour and by how much room its species needs, with no
    /// test against its neighbours. Thirty times fewer candidates, for trees far off, where no
    /// one sees two of them stand a metre too close (`place_on_grid`).
    pub grid: bool,
}

/// One tree of the forest.
#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    pub species: usize,
    /// Which of its species' distinct trees.
    pub variant: usize,
    /// Where it meets the surface.
    pub position: Vector3<f64>,
    /// Turn about the vertical, in degrees.
    pub yaw: f64,
    pub scale: f64,
    pub mirror: bool,
    /// Slope of the surface there, in degrees.
    pub slope: f64,
}

/// A dart thrown at the area: where, its clustering draws (beside a copy or not, which copy,
/// the angle and how far out), and the draws for the tree.
struct Dart { x: f64, z: f64, clump: Option<(f64, f64, f64, f64)>, pick: f64, spread: f64, yaw: f64, mirror: bool, which: f64 }

/// Smooth noise in [0, 1], about 0.5, varying over `size`.
fn field(noise: &PerlinNoise, offset: Vector2<f64>, size: f64, x: f64, z: f64) -> f64 {
    noise.fbm(offset.x + x / size, 0.5, offset.y + z / size, 3, 0.5, 2.)
}

/// Where the trees stand on `surfaces`, chosen by `seed`.
pub fn place(layout: &ForestLayout, species: &[ForestSpecies], seed: u64, surfaces: &[&dyn Geometry]) -> Vec<Placement> {
    place_favouring(layout, species, seed, surfaces, &|_, _| 1.)
}

/// As `place`, keeping a tree at (x, z) only with the chance `favour(x, z)` gives (0 to 1),
/// as plants of a dry country crowd where water gathers.
pub fn place_favouring(layout: &ForestLayout, species: &[ForestSpecies], seed: u64, surfaces: &[&dyn Geometry],
                       favour: &dyn Fn(f64, f64) -> f64) -> Vec<Placement> {
    assert!(!species.is_empty(), "a forest needs at least one species");
    assert!(layout.spacing > 0. && layout.patch_size > 0., "a forest's spacing and patch size must be positive");
    let mut rng = Pcg32::new(seed, 0xf0e5);
    let noise = PerlinNoise::new();
    let mut offset = || Vector2::new(rng.next_f64() * 200., rng.next_f64() * 200.);
    let clearing_at = offset();
    let stands: Vec<Vector2<f64>> = species.iter().map(|_| offset()).collect();
    let size = layout.max - layout.min;

    // The clearing threshold: the `clearings` quantile of the clearing field over the area.
    let threshold = if layout.clearings <= 0. { f64::NEG_INFINITY } else {
        let n = 64;
        let mut samples: Vec<f64> = (0 .. n * n).map(|k| {
            let (x, z) = (layout.min.x + size.x * ((k % n) as f64 + 0.5) / n as f64, layout.min.y + size.y * ((k / n) as f64 + 0.5) / n as f64);
            field(&noise, clearing_at, layout.patch_size, x, z)
        }).collect();
        samples.sort_by(f64::total_cmp);
        samples[((layout.clearings.min(1.) * (n * n) as f64) as usize).min(n * n - 1)]
    };

    // Neighbours are kept apart by the sum of their radii, half their spacing; a grid of cells
    // as wide as the largest such sum means only adjacent cells need checking.
    let radius = |s: &ForestSpecies, scale: f64| 0.5 * layout.spacing * s.spacing * scale;
    // Unfavoured places need up to twice the room (see `place_favouring`).
    let reach = species.iter().map(|s| 4. * radius(s, 1. + s.scale_v.abs())).fold(0., f64::max).max(1e-9);
    // The cells, over the area and one more each side, in an array: tens of millions of darts
    // look up the cells about them (`near`). Cells a quarter of `reach` across keep the cells
    // looked at close to the circle that matters; any width works, so a huge area with tiny
    // spacing is kept to a few million.
    let (lo, hi) = (layout.min.inf(&layout.max), layout.min.sup(&layout.max));
    let side = (0.25 * reach).max(((hi.x - lo.x) * (hi.y - lo.y) / 4e6).sqrt());
    let (nx, nz) = (((hi.x - lo.x) / side).floor() as i64 + 3, ((hi.y - lo.y) / side).floor() as i64 + 3);
    let cell = |x: f64, z: f64| (((x - lo.x) / side).floor() as i64 + 1, ((z - lo.y) / side).floor() as i64 + 1);
    // Each cell holds its trees' x, z and radius together: the check below reads nothing else,
    // tens of millions of times.
    let mut grid: Vec<Vec<[f64; 3]>> = vec![vec![]; (nx * nz) as usize];
    let at = |(i, j): (i64, i64)| (0 .. nx).contains(&i).then_some(()).and((0 .. nz).contains(&j).then_some((j * nx + i) as usize));
    // The smallest radius any tree can have.
    let smallest = species.iter().map(|s| radius(s, (1. - s.scale_v.abs()).max(0.))).fold(f64::INFINITY, f64::min);
    let mut placed: Vec<Placement> = vec![];

    // Enough darts to fill the area at the closest spacing many times over.
    let closest = species.iter().map(|s| layout.spacing * s.spacing).fold(f64::INFINITY, f64::min).max(1e-9);
    let darts = (30. * size.x.abs() * size.y.abs() / (closest * closest)).ceil() as usize;
    // Clumps: each copy's clump, and each clump's size and the size it may grow to.
    let clustering = layout.clustering.clamp(0., 1.);
    let mut clump_of: Vec<usize> = vec![];
    let mut clumps: Vec<(usize, usize)> = vec![];
    // Each copy's x, z and radius, for darts landing beside it.
    let mut spots: Vec<[f64; 3]> = vec![];

    let top = |s: &&dyn Geometry| {
        let y = s.bounds().max.y;
        if y.is_finite() && y < 1e5 { y + 1. } else { 1e5 }
    };
    let start = surfaces.iter().map(top).fold(f64::NEG_INFINITY, f64::max);

    // Whether a tree of radius `r` at (x, z) would stand too near one already in `grid`: only
    // the cells within `r` and the largest radius a tree can have of it, rather than all nine
    // about its own, which for a small tree is several times the area.
    let largest = 0.5 * reach;
    // Whether a tree is within `reach` of a dart `(dx, dz)` from it: compared squared, and only
    // by `hypot`, as placement always was, where the two could disagree, so the same trees are
    // placed.
    let too_close = |dx: f64, dz: f64, reach: f64| {
        let (d2, r2) = (dx * dx + dz * dz, reach * reach);
        if d2 < r2 * (1. - 1e-9) { true } else if d2 > r2 * (1. + 1e-9) { false } else { dx.hypot(dz) < reach }
    };
    let near = |grid: &[Vec<[f64; 3]>], x: f64, z: f64, r: f64| {
        let far = r + largest;
        let ((i0, j0), (i1, j1)) = (cell(x - far, z - far), cell(x + far, z + far));
        (i0 ..= i1).any(|i| (j0 ..= j1).any(|j| {
            at((i, j)).is_some_and(|k| grid[k].iter().any(|&[qx, qz, qr]| too_close(qx - x, qz - z, r + qr)))
        }))
    };
    // The noise fields a dart needs, the clearings' and each species' stand: the costly part of
    // a dart that isn't rejected outright. A dart in a clearing needs only the first. Clearings
    // are never filled, so darts keep landing in them, a share of all of them as large as the
    // clearings' (a fifth, say) to the end, and each species' field is as costly as the
    // clearings'.
    let fields = |x: f64, z: f64| -> (f64, Vec<f64>) {
        let clearing = field(&noise, clearing_at, layout.patch_size, x, z);
        if clearing < threshold {
            return (clearing, vec![]);
        }
        let weights = species.iter().zip(&stands).map(|(s, at)| {
            let stand = (field(&noise, *at, layout.patch_size, x, z) - 0.5) / 0.15;
            s.weight.max(0.) * (3. * layout.patchiness * stand).exp()
        }).collect();
        (clearing, weights)
    };

    if layout.grid {
        // One candidate in each cell of the closest spacing, jittered within it, its draws
        // hashed from the cell (so the same trees however the area is cut). Dart throwing fills
        // the ground until its trees' discs, spacing apart, cover about 55% of it (random
        // sequential adsorption's jamming limit): 0.7 trees per square of a tree's spacing. So
        // each candidate is kept with that over the cells per such square, and by the favour.
        let (gx, gz) = ((size.x.abs() / closest).ceil() as i64, (size.y.abs() / closest).ceil() as i64);
        let draw = |i: i64, j: i64, k: u64| -> f64 {
            let mut h = seed ^ (i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (j as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f) ^ k.wrapping_mul(0x1656_67b1_9e37_79f9);
            h ^= h >> 31;
            h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
            h ^= h >> 29;
            h = h.wrapping_mul(0x94d0_49bb_1331_11eb);
            h ^= h >> 32;
            (h >> 11) as f64 / (1u64 << 53) as f64
        };
        for j in 0 .. gz {
            for i in 0 .. gx {
                let (x, z) = (lo.x + (i as f64 + draw(i, j, 0)) * closest, lo.y + (j as f64 + draw(i, j, 1)) * closest);
                let (clearing, weights) = fields(x, z);
                if clearing < threshold { continue; }
                let total: f64 = weights.iter().sum();
                if total <= 0. { continue; }
                let (mut k, mut acc, pick) = (0, weights[0] / total, draw(i, j, 2));
                while acc < pick && k + 1 < weights.len() {
                    k += 1;
                    acc += weights[k] / total;
                }
                let s = &species[k];
                let scale = 1. + (draw(i, j, 3) * 2. - 1.) * s.scale_v;
                let keep = 0.7 * (closest / (layout.spacing * s.spacing * scale)).powi(2);
                let u = draw(i, j, 4);
                if u >= keep || u >= keep * favour(x, z).clamp(0., 1.) { continue; }
                let down = Ray { ro: Vector3::new(x, start, z), rd: Vector3::new(0., -1., 0.) };
                let Some(hit) = surfaces.iter().filter_map(|s| s.intersects(&down)).min_by(|a, b| a.dist.total_cmp(&b.dist)) else { continue };
                let up = if hit.normal.y < 0. { -hit.normal } else { hit.normal };
                let slope = up.normalize().y.clamp(-1., 1.).acos().to_degrees();
                if slope > layout.max_slope { continue; }
                let which = draw(i, j, 5);
                placed.push(Placement {
                    species: k,
                    variant: ((which * layout.variants.max(1) as f64) as usize).min(layout.variants.max(1) - 1),
                    position: Vector3::new(x, hit.point.y, z),
                    yaw: draw(i, j, 6) * 360., scale, mirror: draw(i, j, 7) < 0.5, slope,
                });
            }
        }
        return placed;
    }

    // Darts are thrown in turn, each against the trees before it, so the forest is the same
    // however it's computed. But the noise fields of a chunk of darts are found in parallel
    // first, for every dart not already too near a tree placed before the chunk: those include
    // every dart that will get as far as needing them, since trees are only ever added.
    const CHUNK: usize = 1 << 15;
    let mut thrown = 0;
    while thrown < darts {
        let n = CHUNK.min(darts - thrown);
        thrown += n;
        let chunk: Vec<Dart> = (0 .. n).map(|_| {
            let (x, z) = (layout.min.x + rng.next_f64() * size.x, layout.min.y + rng.next_f64() * size.y);
            // With clustering, most darts land beside a copy whose clump has room, and the
            // rest start a clump only rarely. (Without, nothing more is drawn, so the copies
            // are as before.)
            let clump = (clustering > 0.).then(|| (rng.next_f64(), rng.next_f64(), rng.next_f64() * std::f64::consts::TAU, rng.next_f64()));
            Dart { x, z, clump, pick: rng.next_f64(), spread: rng.next_f64() * 2. - 1., yaw: rng.next_f64() * 360., mirror: rng.next_f64() < 0.5, which: rng.next_f64() }
        }).collect();
        // Darts that land beside a copy are moved there as they are thrown: their fields are
        // found then.
        let beside = |d: &Dart| d.clump.is_some_and(|(b, ..)| b < clustering);
        let found: Vec<Option<(f64, Vec<f64>)>> = {
            use rayon::prelude::*;
            let grid = &grid;
            chunk.par_iter().map(|d| (!beside(d) && !near(grid, d.x, d.z, smallest)).then(|| fields(d.x, d.z))).collect()
        };
        for (d, found) in chunk.iter().zip(found) {
            let &Dart { mut x, mut z, pick, spread, yaw, mirror, which, .. } = d;
            let mut parent: Option<usize> = None;
            let found = match d.clump {
                Some((b, w, angle, how_far)) if b < clustering && !placed.is_empty() => {
                    let n = ((w * placed.len() as f64) as usize).min(placed.len() - 1);
                    let (size, limit) = clumps[clump_of[n]];
                    if size >= limit { continue; }
                    // Two to four radii out, more often near.
                    let [px, pz, pr] = spots[n];
                    let r = pr * (2. + 2. * how_far * how_far);
                    (x, z) = (px + r * angle.cos(), pz + r * angle.sin());
                    if x < lo.x || x > hi.x || z < lo.y || z > hi.y { continue; }
                    parent = Some(clump_of[n]);
                    (!near(&grid, x, z, smallest)).then(|| fields(x, z))
                }
                Some((b, _, _, how_far)) => {
                    if how_far > (1. - clustering).powi(6) + 0.003 { continue; }
                    if b < clustering { (!near(&grid, x, z, smallest)).then(|| fields(x, z)) } else { found }
                }
                None => found,
            };
            // Most darts land too near a tree already placed: reject those first, before the
            // noise fields of the clearings and species, if they're too near even at the
            // smallest radius any tree can have. A rejected dart changes nothing, so the same
            // trees are kept as by testing at the species' own radius alone.
            let Some((clearing, weights)) = found else { continue };
            if near(&grid, x, z, smallest) {
                continue;
            }
            if clearing < threshold {
                continue;
            }
            // A uniform number from one already drawn, so forests without a favour are
            // unchanged. The favour sets how much room a tree needs there, as well as its
            // chance: dart throwing fills every gap in the end, so thinning alone wouldn't show.
            let favoured = favour(x, z).clamp(0., 1.);
            if favoured < (which * 7919.).fract() {
                continue;
            }

            // The species, by weight, favouring those whose stand this is.
            let total: f64 = weights.iter().sum();
            if total <= 0. {
                continue;
            }
            let mut k = 0;
            let mut acc = weights[0] / total;
            while acc < pick && k + 1 < weights.len() {
                k += 1;
                acc += weights[k] / total;
            }
            let s = &species[k];
            let scale = 1. + spread * s.scale_v;
            let r = radius(s, scale) / favoured.max(0.25).sqrt();

            if near(&grid, x, z, r) {
                continue;
            }

            // Drop it onto the highest surface below.
            let down = Ray { ro: Vector3::new(x, start, z), rd: Vector3::new(0., -1., 0.) };
            let hit = surfaces.iter().filter_map(|s| s.intersects(&down)).min_by(|a, b| a.dist.total_cmp(&b.dist));
            let hit = match hit { Some(h) => h, None => continue };
            let up = if hit.normal.y < 0. { -hit.normal } else { hit.normal };
            let slope = up.normalize().y.clamp(-1., 1.).acos().to_degrees();
            if slope > layout.max_slope {
                continue;
            }

            grid[at(cell(x, z)).expect("a tree within the area")].push([x, z, r]);
            // Room alone thins the trees down to a favour of a quarter (twice the radius:
            // more would widen every search). Below that, a tree takes its room but stands
            // only with the favour's share of a quarter, so that the gaps it leaves aren't
            // filled by later darts, and they stand as thinly as the favour says (as on a grid).
            if favoured < 0.25 && favoured < 0.25 * (yaw * 97.).fract() {
                continue;
            }
            if clustering > 0. {
                let c = parent.unwrap_or_else(|| {
                    // A new clump, growing to between 1 and about 25 copies, mostly few.
                    let limit = 1 + (-(1. - (which * 104729.).fract()).ln() * 8.) as usize;
                    clumps.push((0, limit));
                    clumps.len() - 1
                });
                clumps[c].0 += 1;
                clump_of.push(c);
                spots.push([x, z, r]);
            }
            placed.push(Placement {
                species: k,
                variant: ((which * layout.variants.max(1) as f64) as usize).min(layout.variants.max(1) - 1),
                position: Vector3::new(x, hit.point.y, z),
                yaw, scale, mirror, slope,
            });
        }
    }
    placed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes::plane::Plane;
    use crate::shapes::sphere::Sphere;

    fn layout() -> ForestLayout {
        ForestLayout {
            min: Vector2::new(-50., -50.), max: Vector2::new(50., 50.),
            spacing: 5., clearings: 0., patch_size: 30., patchiness: 0., max_slope: 30., variants: 3, clustering: 0., grid: false,
        }
    }

    /// The variance of the counts in a 10 x 10 grid of squares over their mean: below 1 for
    /// copies spread more evenly than chance, above 1 for copies in clumps.
    fn dispersion(placed: &[Placement], l: &ForestLayout) -> f64 {
        let mut counts = [0f64; 100];
        for p in placed {
            let i = (((p.position.x - l.min.x) / (l.max.x - l.min.x) * 10.) as usize).min(9);
            let j = (((p.position.z - l.min.y) / (l.max.y - l.min.y) * 10.) as usize).min(9);
            counts[j * 10 + i] += 1.;
        }
        let mean = counts.iter().sum::<f64>() / 100.;
        counts.iter().map(|c| (c - mean).powi(2)).sum::<f64>() / 100. / mean
    }

    #[test]
    #[ignore]
    fn measure_clustering() {
        let ground = Plane { y: 0. };
        let even = ForestLayout { spacing: 2., ..layout() };
        for c in [0., 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9] {
            let l = ForestLayout { clustering: c, ..even.clone() };
            let p = place(&l, &[one(1., 0.3)], 3, &[&ground]);
            println!("clustering {}: {} copies, dispersion {:.2}", c, p.len(), dispersion(&p, &l));
        }
    }

    /// A grid places about as many trees as dart throwing, of each species as many, and as
    /// many fewer where the favour is less.
    #[test]
    fn test_a_grid_places_as_thickly_as_darts() {
        let ground = Plane { y: 0. };
        let darts = ForestLayout { spacing: 2., ..layout() };
        let grid = ForestLayout { grid: true, ..darts.clone() };
        let count = |l: &ForestLayout, sp: &[ForestSpecies], favour: &dyn Fn(f64, f64) -> f64, k: usize| {
            place_favouring(l, sp, 3, &[&ground], favour).iter().filter(|p| p.species == k).count() as f64
        };
        let all = |_: f64, _: f64| 1.;
        for sp in [vec![one(1., 0.2)], vec![one(1., 0.1), one(2., 0.1)]] {
            for k in 0..sp.len() {
                // (In a mix, darts favour the smaller species, whose discs fit the gaps the
                // larger leave: the larger come out a fifth or so more on a grid.)
                let (a, b) = (count(&darts, &sp, &all, k), count(&grid, &sp, &all, k));
                assert!((b / a - 1.).abs() < 0.3, "species {} of {}: darts {}, grid {}", k, sp.len(), a, b);
            }
        }
        // And as thinly where they are little favoured: darts fill every gap, so it isn't
        // room alone that thins them.
        for f in [0.5, 0.1, 0.03] {
            let thin = move |_: f64, _: f64| f;
            let (a, b) = (count(&darts, &[one(1., 0.2)], &thin, 0), count(&grid, &[one(1., 0.2)], &thin, 0));
            assert!((b / a - 1.).abs() < 0.3, "favour {}: darts {}, grid {}", f, a, b);
        }
        let half = |x: f64, _: f64| if x < 0. { 1. } else { 0.5 };
        let (west, east) = (|p: &&Placement| p.position.x < 0., |p: &&Placement| p.position.x >= 0.);
        let on = place_favouring(&grid, &[one(1., 0.)], 3, &[&ground], &half);
        let (w, e) = (on.iter().filter(west).count() as f64, on.iter().filter(east).count() as f64);
        assert!((e / w - 0.5).abs() < 0.1, "{} west, {} east", w, e);
    }

    #[test]
    fn test_clustering_gathers_copies_into_clumps() {
        let ground = Plane { y: 0. };
        let even = ForestLayout { spacing: 2., ..layout() };
        let clumped = ForestLayout { clustering: 0.8, ..even.clone() };
        let (a, b) = (place(&even, &[one(1., 0.3)], 3, &[&ground]), place(&clumped, &[one(1., 0.3)], 3, &[&ground]));
        let (da, db) = (dispersion(&a, &even), dispersion(&b, &clumped));
        assert!(da < 0.5, "even {}", da);
        assert!(db > 2., "clumped {} ({} copies, {} even)", db, b.len(), a.len());
        // With open ground between: fewer copies than fill the area.
        assert!(b.len() < a.len() * 3 / 4, "{} vs {}", b.len(), a.len());
        // Still none closer than their spacing.
        for (k, p) in b.iter().enumerate() {
            for q in &b[k + 1..] {
                assert!((p.position - q.position).norm() > 0.5 * 2. * 0.7 * 2. * 0.99);
            }
        }
    }

    fn one(spacing: f64, scale_v: f64) -> ForestSpecies {
        ForestSpecies { weight: 1., spacing, scale_v }
    }

    #[test]
    fn test_trees_crowd_where_favoured() {
        let ground = Plane { y: 0. };
        let trees = place_favouring(&layout(), &[one(1., 0.)], 8, &[&ground], &|x, _| if x > 0. { 1. } else { 0.1 });
        let east = trees.iter().filter(|t| t.position.x > 0.).count();
        assert!(east > 3 * (trees.len() - east), "{} of {}", east, trees.len());
    }

    /// A stand of several views shows the one `show_view` names, each tree at its own level.
    #[test]
    fn test_a_stand_shows_the_view_asked_for() {
        // Two models, a large and a small sphere, as two levels of one tree.
        let fine: Model = std::sync::Arc::new(Sphere::new(Vector3::new(0., 1., 0.), 1.));
        let coarse: Model = std::sync::Arc::new(Sphere::new(Vector3::new(0., 1., 0.), 0.5));
        let at = Vector3::new(0., 0., 10.);
        let stand = Stand::with_views(vec![fine, coarse], vec![0, 3],
            vec![vec![Placed::new(0, at, 0., 1., false)], vec![Placed::new(1, at, 0., 1., false)]]);
        assert_eq!(stand.views(), 2);
        let r = Ray { ro: Vector3::new(0., 1., 0.), rd: Vector3::new(0., 0., 1.) };
        let seen = |k: usize| {
            show_view(k);
            let hit = stand.intersects(&r).map(|h| h.dist);
            (hit, stand.level_of_detail(&r, 0., f64::INFINITY))
        };
        let (near, fine_level) = seen(0);
        let (far, coarse_level) = seen(1);
        // Beyond the views, the last.
        let (beyond, _) = seen(5);
        show_view(0);
        assert!((near.unwrap() - 9.).abs() < 1e-6 && (far.unwrap() - 9.5).abs() < 1e-6, "{:?} {:?}", near, far);
        assert_eq!((fine_level, coarse_level), (Some(0), Some(3)));
        assert_eq!(beyond, far);
        // Its bounds hold both.
        assert!(stand.bounds().min.z <= 9. && stand.bounds().max.z >= 11.);
    }

    /// One level an eye, each by its own distance.
    #[test]
    fn test_levels_are_chosen_for_each_eye() {
        let bounds = BBox::new(Vector3::new(-2., 0., -2.), Vector3::new(2., 10., 2.));
        let lod = Lod { eyes: vec![Vector3::new(0., 5., 20.), Vector3::new(0., 5., 2000.)], pixel_angle: 1e-3, pixels: 1., max_level: 12 };
        let levels = lod.levels(&bounds, Vector3::zeros(), 1., 0.01);
        assert_eq!(levels.len(), 2);
        assert!(levels[0] < levels[1], "{:?}", levels);
    }

    #[test]
    fn test_a_placement_is_small() {
        assert_eq!(std::mem::size_of::<Placed>(), 28);
    }

    #[test]
    fn test_placed_trees_match_their_transforms() {
        use crate::shapes::transform::Transform;
        use crate::na::Rotation3;
        let model: Model = std::sync::Arc::new(Sphere::new(Vector3::new(1., 2., 0.5), 0.8));
        let mut rng = Pcg32::new(1, 1);
        for _ in 0 .. 50 {
            let (at, yaw, scale, mirror) = (Vector3::new(rng.next_f64() * 20., rng.next_f64(), rng.next_f64() * 20.),
                rng.next_f64() * 360., 0.5 + rng.next_f64(), rng.next_f64() < 0.5);
            let placed = Placed::new(0, at, yaw, scale, mirror);
            // Against the transform of what the placement keeps, in single precision.
            let (c, s) = placed.turn();
            let scale = placed.scale();
            let transform = Transform::from_parts(model.clone(), placed.at(), Rotation3::from_axis_angle(&Vector3::y_axis(), s.atan2(c)),
                Vector3::new(if mirror { -scale } else { scale }, scale, scale));
            let stand = Stand::new(vec![model.clone()], vec![placed]);
            let (a, b) = (placed.bounds(&model), transform.bounds());
            assert!((a.min - b.min).norm() < 1e-5 && (a.max - b.max).norm() < 1e-5, "{:?} {:?}", a, b);
            for _ in 0 .. 20 {
                let target = (a.min.coords + a.max.coords) * 0.5 + Vector3::new(rng.next_f64() - 0.5, rng.next_f64() - 0.5, rng.next_f64() - 0.5) * 2.;
                let ro = target + Vector3::new(rng.next_f64() - 0.5, rng.next_f64(), rng.next_f64() - 0.5).normalize() * 30.;
                let r = Ray { ro, rd: (target - ro) * 0.7 };
                match (stand.intersects(&r), transform.intersects(&r)) {
                    (Some(x), Some(y)) => {
                        assert!((x.dist - y.dist).abs() < 1e-5 && (x.point - y.point).norm() < 1e-5, "{:?} {:?}", x, y);
                        assert!((x.normal - y.normal.normalize()).norm() < 1e-5, "{:?} {:?}", x.normal, y.normal);
                        assert!(stand.occludes(&r, 0., x.dist + 1e-6) && !stand.occludes(&r, 0., x.dist - 1e-6));
                    },
                    (None, None) => assert!(!stand.occludes(&r, 0., f64::INFINITY)),
                    (x, y) => panic!("{:?} {:?}", x, y),
                }
            }
        }
    }

    #[test]
    fn test_seed_chooses_the_forest() {
        let ground = Plane { y: 0. };
        let place_with = |seed| place(&layout(), &[one(1., 0.2)], seed, &[&ground]);
        assert_eq!(place_with(1), place_with(1));
        assert_ne!(place_with(1), place_with(2));
    }

    /// A fingerprint of the trees placed on several layouts: what changing how placement is
    /// computed must leave the same (`place_favouring`'s neighbour test).
    #[test]
    #[ignore]
    fn print_placement_fingerprints() {
        let ground = Plane { y: 0. };
        let mut layouts = vec![layout()];
        layouts.push(ForestLayout { min: Vector2::new(-300., -200.), max: Vector2::new(300., 400.), spacing: 3., clearings: 0.1, patchiness: 0.7, ..layout() });
        for (n, l) in layouts.iter().enumerate() {
            for species in [vec![one(1., 0.2), one(0.4, 0.)], vec![one(0.7, 0.3), one(1.3, 0.1), one(0.5, 0.25)]] {
                let favour = |x: f64, z: f64| 0.5 + 0.5 * (x * 0.03).sin() * (z * 0.02).cos();
                let trees = place_favouring(l, &species, 7, &[&ground], &favour);
                let mut h: u64 = 0xcbf2_9ce4_8422_2325;
                for p in &trees {
                    for v in [p.position.x, p.position.z, p.scale, p.yaw] {
                        h = (h ^ v.to_bits()).wrapping_mul(0x100_0000_01b3);
                    }
                    h = (h ^ (p.species as u64 * 31 + p.variant as u64)).wrapping_mul(0x100_0000_01b3);
                }
                println!("FINGERPRINT layout {} species {}: {} trees, {:016x}", n, species.len(), trees.len(), h);
            }
        }
    }

    #[test]
    fn test_neighbours_keep_their_distance_and_fill_the_area() {
        let ground = Plane { y: 0. };
        let species = [one(1., 0.2), one(0.4, 0.)];
        let trees = place(&layout(), &species, 3, &[&ground]);
        let radius = |p: &Placement| 0.5 * 5. * species[p.species].spacing * p.scale;
        for (i, a) in trees.iter().enumerate() {
            for b in &trees[i + 1 ..] {
                let d = (a.position - b.position).norm();
                assert!(d >= radius(a) + radius(b), "{} apart: {:?} {:?}", d, a, b);
            }
            assert!(a.position.x.abs() <= 50. && a.position.z.abs() <= 50.);
            assert!((0.8 ..= 1.2).contains(&a.scale) && a.variant < 3);
        }
        // Dart throwing packs discs of radius r to about 55% of the area: here, most of it.
        let big = trees.iter().filter(|p| p.species == 0).count();
        assert!(big > 100, "{} trees", big);
    }

    #[test]
    fn test_species_by_weight_and_in_stands() {
        let ground = Plane { y: 0. };
        let mixed = [ForestSpecies { weight: 3., ..one(1., 0.) }, one(1., 0.)];
        let trees = place(&layout(), &mixed, 4, &[&ground]);
        let share = trees.iter().filter(|p| p.species == 0).count() as f64 / trees.len() as f64;
        assert!((share - 0.75).abs() < 0.08, "{}", share);

        // In stands, a tree's nearest neighbour is mostly of its own species.
        let same_neighbour = |l: &ForestLayout| {
            let trees = place(l, &[one(1., 0.), one(1., 0.)], 5, &[&ground]);
            trees.iter().filter(|a| {
                let nearest = trees.iter().filter(|b| *b != *a)
                    .min_by(|b, c| (b.position - a.position).norm().total_cmp(&(c.position - a.position).norm())).unwrap();
                nearest.species == a.species
            }).count() as f64 / trees.len() as f64
        };
        let even = same_neighbour(&layout());
        let stands = same_neighbour(&ForestLayout { patchiness: 1., ..layout() });
        assert!(stands > even + 0.15, "{} vs {}", stands, even);
    }

    #[test]
    fn test_clearings_leave_ground_open() {
        let ground = Plane { y: 0. };
        let count = |clearings| place(&ForestLayout { clearings, ..layout() }, &[one(1., 0.)], 6, &[&ground]).len() as f64;
        let ratio = count(0.4) / count(0.);
        assert!((ratio - 0.6).abs() < 0.1, "{}", ratio);
    }

    #[test]
    fn test_trees_stand_on_the_surface_but_not_on_steep_slopes() {
        // A hill: a sphere of radius 60 centred 40 below the ground, rising 20 above it.
        let ground = Plane { y: 0. };
        let hill = Sphere::new(Vector3::new(0., -40., 0.), 60.);
        let trees = place(&layout(), &[one(1., 0.)], 7, &[&ground, &hill]);
        for p in &trees {
            let on_hill = (p.position - Vector3::new(0., -40., 0.)).norm();
            if p.position.y > 1e-9 {
                assert!((on_hill - 60.).abs() < 1e-6, "{:?}", p);
                // The slope of the sphere where the tree stands.
                let slope = ((p.position.x.hypot(p.position.z)) / 60.).asin().to_degrees();
                assert!((slope - p.slope).abs() < 1e-6 && slope <= 30., "{:?}", p);
            } else {
                assert!(p.position.y.abs() < 1e-9 && p.slope < 1e-9);
            }
        }
        // Some on the hill, some on the plain, none on the hill's steep flanks.
        assert!(trees.iter().any(|p| p.position.y > 5.));
        assert!(trees.iter().any(|p| p.position.y.abs() < 1e-9));
        assert!(!trees.iter().any(|p| p.position.y > 1e-9 && p.position.y < 0.1));
    }
}
