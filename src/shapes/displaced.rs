//! # Displaced terrain
//!
//! A terrain whose surface is moved by a function graph (`graph.rs`) at render time, finely
//! enough near the camera that rock, scree and ledges have real silhouettes and cast real
//! shadows, below the heightmap's resolution. As in Terragen and in Reyes renderers, the surface
//! is diced into micropolygons about a pixel across where the camera sees it (Robert Cook, Loren
//! Carpenter and Edwin Catmull, "The Reyes image rendering architecture", SIGGRAPH 1987,
//! doi:10.1145/37402.37414); here, for a ray tracer, lazily and per cell of the heightmap, as
//! in Pharr and Hanrahan's geometry caching ("Geometry caching for ray-tracing displacement
//! maps", Eurographics Workshop on Rendering 1996).
//!
//! In a scene file, a `terrain` with a `displacement` (a graph) is displaced:
//!
//! ```json
//! { "type": "terrain", "heightmap": {...},
//!   "displacement": {"node": "fractal", "style": "ridged", "scale": 4, "smallest": 0.02, "amplitude": 0.5},
//!   "displacement_detail": {"pixels": 1, "max_level": 8, "offscreen": 4} }
//! ```
//!
//! - The base surface is the heightmap made smooth (`HeightGrid::smooth`: Catmull-Rom splines
//!   through its vertices), so it shows no facets of the grid however close the camera is.
//! - The graph is evaluated at points of the base surface, knowing its normal (for `slope`
//!   masks) and the spacing of the vertices there (to filter out finer detail), and moves them
//!   along the base's normal, so cliffs gain relief as well as level ground; or straight up,
//!   with `"displacement_direction": "vertical"`.
//! - `"vertical_displacement"`, a second graph, moves them straight up as well: for things
//!   that stand up from the ground whatever its slope, like the fallen blocks of a `talus`
//!   (`talus.rs`), whose tops then lie above where they stand, so a material's mask finds them.
//! - Each cell is diced into 2^k x 2^k quads, `k` its level, chosen once from the camera so
//!   that a quad is about `pixels` pixels across where the cell is nearest it, up to
//!   `max_level` (default 8), and no finer than half the graph's finest detail (or
//!   `min_spacing`, metres). Without a camera, every cell is diced at `level` (default 4).
//!   Since the level depends on the cell alone, every ray (from the camera, a light or a bounce)
//!   sees the same surface, and shadows match what is seen.
//! - Cells are diced when a ray first comes near them, and kept. Each keeps a quadtree of
//!   bounding boxes over its quads, which rays descend nearest first. Before dicing, a cell's
//!   bounds allow sideways displacement only as far as its base's slopes can tilt the normal,
//!   so rays grazing gentle ground dice few cells besides those they hit.
//! - Cells wholly outside a still perspective camera's view are diced `offscreen` times
//!   coarser (default 4): they're seen only through their shadows and the light they reflect.
//! - With `"bump": true`, the relief a cell's dicing leaves out (diced coarser than the
//!   camera's pixels by `max_level`, `offscreen` or `parallax`) tilts the normal as a bump: the
//!   graph filtered to the pixel less the graph filtered to the vertices (Becker and Max 1993,
//!   `residual_normal`). With `"parallax": pixels`, each cell is diced only as finely as its
//!   relief needs for its outline and its shadows to be right to within that many pixels
//!   (`parallax_level`), the rest bumped: coarse where ground faces the camera, fine where it
//!   is seen edge-on or the sun is low.
//! - Neighbouring cells at different levels meet without cracks: a cell's edge shared with a
//!   coarser one follows the coarser cell's edge, and the points on edges and corners are
//!   evaluated as filtered for the coarsest cell they belong to, so both sides compute exactly
//!   the same points.
//!
//! The grass, rocks or trees placed on a heightmap stand on its grid, not on the displaced
//! surface: keep displacement small where they are, or mask it off.
use crate::bvh::Bvh;
use crate::graph::{Context, Graph};
use crate::intersection::RawIntersection;
use crate::na::{Affine3, Matrix3, Vector3};
use crate::procedural::heightmap::{intersect_triangle, HeightGrid};
use crate::ray::Ray;
use crate::shapes::bbox::BBox;
use crate::shapes::geometry::Geometry;
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, OnceLock};

/// Threads for dicing large cells asked for from outside a thread pool, shared by every
/// displaced terrain (one pool each would start a thread per core for each).
static DICING: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();

/// The key of `base_under`'s last answer on a thread: the terrain (`DisplacedTerrain::id`), the
/// cell and the point's bits.
/// Where a hit was displaced from: the base's x and z and the cell's spacing.
type BaseAt = (f64, f64, f64);
type BaseKey = (u64, usize, [u64; 3]);

/// Each displaced terrain's own number, for `LAST_BASE` (an address can be another's later).
static TERRAINS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

thread_local! {
    static ROUGHLY: Cell<bool> = const { Cell::new(false) };
    /// `base_under`'s last answer on this thread: a hit's shading asks where it came from many
    /// times over (the bump, then every graph its material reads, `Geometry::undisplaced`), and
    /// each search descends the cell's quadtree.
    static LAST_BASE: Cell<Option<(BaseKey, Option<BaseAt>)>> = const { Cell::new(None) };
}

/// Run `f` with displaced terrains seen roughly, as their heightmaps' flat cells, without
/// dicing any: for guesses that needn't be exact, such as which of the sky the camera sees
/// (`environment`). A ray grazing the ground from the camera passes close to many cells, and
/// dicing them all for that guess cost more than the render.
pub fn roughly<T>(f: impl FnOnce() -> T) -> T {
    // Restored when dropped, so a panic in `f` (caught further up) can't leave this thread
    // seeing terrain roughly for the rest of the render.
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) { ROUGHLY.with(|r| r.set(self.0)); }
    }
    let _restore = Restore(ROUGHLY.with(|r| r.replace(true)));
    f()
}

/// While nonzero, displaced terrains are diced no finer than this level less one, on the fly,
/// keeping no tiles (`coarsely`).
static COARSELY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The tiles diced coarsely while `coarsely` runs, by terrain and cell; dropped after.
static COARSE_TILES: LazyLock<std::sync::Mutex<HashMap<(usize, usize), Arc<Tile>>>> = LazyLock::new(Default::default);

/// Run `f` with displaced terrains diced no finer than `level` (cells split 2^level ways),
/// each ray's cells diced afresh and not kept: for placing things on the ground while a scene
/// is built (a landscape's own boulders), where the camera's detail isn't needed, and keeping
/// the tile under every one of thousands of candidates, diced as finely as the camera wants
/// the cells near it, took gigabytes. For every thread, so only while nothing renders.
pub fn coarsely<T>(level: u32, f: impl FnOnce() -> T) -> T {
    use std::sync::atomic::Ordering;
    struct Restore(u32);
    impl Drop for Restore {
        fn drop(&mut self) {
            COARSELY.store(self.0, Ordering::Relaxed);
            if self.0 == 0 { COARSE_TILES.lock().unwrap().clear(); }
        }
    }
    let _restore = Restore(COARSELY.swap(level + 1, Ordering::Relaxed));
    f()
}

/// How finely to dice: from the camera, or everywhere alike.
#[derive(Clone, Debug)]
pub struct Detail {
    /// The camera's position, and the angle between neighbouring pixels (radians).
    pub eye: Option<(Vector3<f64>, f64)>,
    /// Quads about this many pixels across.
    pub pixels: f64,
    pub max_level: u32,
    /// The smallest spacing of vertices, metres (by default half the graph's finest detail).
    pub min_spacing: Option<f64>,
    /// The level of every cell, without a camera.
    pub level: u32,
    /// What the camera sees, if known: cells wholly outside it are diced `offscreen` times
    /// coarser.
    pub view: Option<View>,
    pub offscreen: f64,
    /// Where copies of the terrain are put in the scene (transforms around it, or instances of
    /// a named geometry), when the camera above is the scene's: each cell is diced as finely as
    /// the nearest copy of it needs, and is out of view only if every copy is. Empty for a
    /// terrain where it stands.
    pub instances: Vec<Affine3<f64>>,
    /// Shade the relief that dicing leaves out as bumps (`residual_normal`): where a cell is
    /// diced coarser than the camera's pixels there (by `max_level`, `offscreen` or
    /// `parallax`), the graph's finer octaves still tilt the normal.
    pub bump: bool,
    /// Dice each cell only as finely as its relief needs for parallax, silhouettes and
    /// shadows to be right to within this many pixels (`parallax_level`); the relief finer
    /// than that is shaded as bumps (`bump`, which this implies). None dices every cell to the
    /// camera's pixels.
    pub parallax: Option<f64>,
    /// The direction towards the scene's sun, if it has one, for the shadows that relief
    /// casts (`parallax`).
    pub light: Option<Vector3<f64>>,
    /// Along a camera path (an animation's frames, the camera's `"views"`): each frame's eye
    /// and what it sees, the first usually the camera's. Each cell is diced for each frame as
    /// for the camera, one view of the terrain a frame (`lod::show_view`). Empty for one camera.
    pub views: Vec<(Vector3<f64>, Option<View>)>,
}

impl Default for Detail {
    fn default() -> Detail {
        Detail { eye: None, pixels: 1., max_level: 8, min_spacing: None, level: 4, view: None, offscreen: 1., instances: vec![],
            bump: false, parallax: None, light: None, views: vec![] }
    }
}

/// A perspective camera's field of view: its axes (unit vectors), the tangents of half its
/// angles across and up, and how far rays may start from its position (the lens's radius).
#[derive(Clone, Debug)]
pub struct View {
    pub eye: Vector3<f64>,
    pub right: Vector3<f64>,
    pub up: Vector3<f64>,
    pub forward: Vector3<f64>,
    pub tan_x: f64,
    pub tan_y: f64,
    pub margin: f64,
}

impl View {
    /// This view seen from a frame `to_frame` maps the scene into: None unless that is a
    /// rotation, translation and uniform scale, which keep the view a frustum.
    pub fn through(&self, to_frame: &Affine3<f64>) -> Option<View> {
        let linear: Matrix3<f64> = to_frame.matrix().fixed_view::<3, 3>(0, 0).into();
        let gram = linear.transpose() * linear;
        let s2 = gram[(0, 0)];
        if !s2.is_finite() || s2 <= 0. || (gram - Matrix3::identity() * s2).abs().max() > 1e-9 * s2 {
            return None;
        }
        let s = s2.sqrt();
        Some(View {
            eye: to_frame.transform_point(&crate::na::Point3::from(self.eye)).coords,
            right: linear * self.right / s, up: linear * self.up / s, forward: linear * self.forward / s,
            tan_x: self.tan_x, tan_y: self.tan_y, margin: self.margin * s,
        })
    }

    /// Whether the box lies wholly outside the view: all its corners beyond one of the planes
    /// bounding it (the four sides, and the plane of the lens behind).
    pub fn excludes(&self, b: &BBox) -> bool {
        let planes = [
            (self.right - self.forward * self.tan_x).normalize(),
            (-self.right - self.forward * self.tan_x).normalize(),
            (self.up - self.forward * self.tan_y).normalize(),
            (-self.up - self.forward * self.tan_y).normalize(),
            -self.forward,
        ];
        planes.iter().any(|n| (0 .. 8).all(|c| {
            let p = Vector3::new(
                if c & 1 == 0 { b.min.x } else { b.max.x },
                if c & 2 == 0 { b.min.y } else { b.max.y },
                if c & 4 == 0 { b.min.z } else { b.max.z });
            (p - self.eye).dot(n) > self.margin
        }))
    }
}

/// A diced cell: its (2^k + 1)^2 vertices and their normals, row by row along x, and the
/// bounds of each block of 2^j x 2^j quads for j from 1 to k. Kept small, as every cell a ray
/// has met is kept for the render (a finely diced terrain's tiles once filled 13 GB): positions
/// in single precision in the terrain's own frame, as every tile and every nested terrain
/// (`Nest`) rounds them, so that a vertex neighbours share rounds alike in each and no crack opens
/// between them (to within 0.25 mm 4 km from the frame's origin, where a landscape's patches,
/// placed about its camera, stay), and its blocks' bounds from them exactly; normals as two
/// 16-bit octahedral coordinates (`lod::encode_normal`, to within 0.01 degrees): 16 bytes a
/// vertex rather than 36.
struct Tile {
    n: usize,
    origin: Vector3<f64>,
    pos: Vec<[f32; 3]>,
    nrm: Vec<[i16; 2]>,
    boxes: Vec<Vec<[f32; 6]>>,
    /// Where the cell is diced coarser than its pixels: the normals of the surface diced as
    /// finely as they would have it, `map_n` quads a side (`DisplacedTerrain::bump_map`), for
    /// its hits' bumps; else empty.
    map_n: usize,
    map: Arc<Vec<[i16; 2]>>,
}

impl Tile {
    fn pos(&self, i: usize) -> Vector3<f64> {
        let p = self.pos[i];
        self.origin + Vector3::new(p[0] as f64, p[1] as f64, p[2] as f64)
    }

    fn normal(&self, i: usize) -> Vector3<f64> {
        crate::shapes::lod::decode_normal(self.nrm[i])
    }

    /// The bump map's normal at (u, v) across the cell (0 to 1 each way), interpolated
    /// bilinearly between its texels; None without one.
    fn bumped(&self, u: f64, v: f64) -> Option<Vector3<f64>> {
        crate::shapes::geometry::BumpMap::lookup(&self.map, self.map_n, u, v)
    }

    /// The memory it takes, bytes.
    fn bytes(&self) -> usize {
        std::mem::size_of::<Tile>() + self.pos.len() * 12 + self.nrm.len() * 4 + self.map.len() * 4
            + self.boxes.iter().map(|b| b.len() * 24 + std::mem::size_of::<Vec<[f32; 6]>>()).sum::<usize>()
    }

    /// Block `b` of depth `depth`'s bounds.
    fn block(&self, depth: usize, b: usize) -> BBox {
        let x = &self.boxes[depth][b];
        BBox::new(self.origin + Vector3::new(x[0] as f64, x[1] as f64, x[2] as f64), self.origin + Vector3::new(x[3] as f64, x[4] as f64, x[5] as f64))
    }
}

/// `b` grown by what rounding a point in it to single precision may move it (`Tile`): four of
/// f32's steps at its largest coordinate, so a cell's bounds still hold its diced triangles.
fn rounding_margin(b: &BBox) -> BBox {
    let m = 4. * f32::EPSILON as f64 * b.min.coords.abs().max().max(b.max.coords.abs().max());
    BBox::new(b.min.coords - Vector3::repeat(m), b.max.coords + Vector3::repeat(m))
}

/// The normals at the vertices of an n-quad cell from its vertices with a ring outside
/// (`DisplacedTerrain::ring`): central differences, crossed.
fn ring_normals(ring: &[Vector3<f64>], n: usize) -> Vec<[i16; 2]> {
    let w = n + 3;
    let mut nrm = Vec::with_capacity((n + 1) * (n + 1));
    for j in 0 ..= n {
        for i in 0 ..= n {
            let tu = ring[(j + 1) * w + i + 2] - ring[(j + 1) * w + i];
            let tv = ring[(j + 2) * w + i + 1] - ring[j * w + i + 1];
            let m = tv.cross(&tu);
            let m = if m.norm() > 0. { m.normalize() } else { Vector3::y() };
            nrm.push(crate::shapes::lod::encode_normal(&m));
        }
    }
    nrm
}

/// A ray's hit on a cell's diced surface (`DisplacedTerrain::intersect_cell`): its distance
/// (in multiples of the ray's direction), interpolated normal, and, on a kept tile, where on
/// the cell it is (0 to 1 each way) and the tile's quads a side.
struct CellHit {
    t: f64,
    normal: Vector3<f64>,
    at: Option<OnCell>,
}

/// Where on a cell a hit is, 0 to 1 each way, and its tile's quads a side.
type OnCell = (f64, f64, usize);

/// The most levels of quads a tile's quadtree has (`intersect_cell`'s stack): a cell diced to
/// 2^16 a side would be 4 billion vertices.
const MAX_TILE_LEVEL: usize = 16;

/// What every displaced terrain's cells came to as rays met them (`DisplacedTerrain::tile`):
/// cells, vertices, bytes and the bump maps' bytes among them, and the time spent dicing them
/// (nanoseconds, summed over threads).
static DICED: [std::sync::atomic::AtomicU64; 5] = [const { std::sync::atomic::AtomicU64::new(0) }; 5];

/// What displaced terrains' cells have come to so far as rays met them, if any were diced: so
/// a render can say what its dicing cost in memory (tiles are made as rays meet them, and kept).
pub fn diced_summary() -> Option<String> {
    use std::sync::atomic::Ordering::Relaxed;
    let [cells, vertices, bytes, maps, nanos] = DICED.each_ref().map(|a| a.load(Relaxed));
    (cells > 0).then(|| format!("{} cells of displaced terrain diced as rays met them: {:.2} million vertices, {:.1} MB ({:.1} MB of it bump maps), in {:.1} s summed over threads",
        cells, vertices as f64 / 1e6, bytes as f64 / 1e6, maps as f64 / 1e6, nanos as f64 / 1e9))
}

/// The finest level a cell's bump map is made at (`Tile::map`): 513 texels a side, a megabyte.
const MAX_BUMP_LEVEL: u8 = 9;

/// How many of its cells either way a terrain's base is taken over for its broad normal
/// (`DisplacedTerrain::broad_normal`).
const BROAD_CELLS: f64 = 4.;

/// A cell's edge: its first vertex (i, j), the step along it, and the offset to the cell across it.
type Edge = ((usize, usize), (usize, usize), (isize, isize));

pub struct DisplacedTerrain {
    grid: Arc<HeightGrid>,
    graph: Graph,
    vertical: bool,
    /// A second displacement, straight up, added to the first: things that stand up from the
    /// ground, like fallen blocks (`talus`), on slopes as on level ground.
    lift: Option<Graph>,
    /// Displacement in directions of its own, added last.
    sideways: Sideways,
    /// Metres over which the displacement fades to nothing at the grid's edges, so it meets
    /// an undisplaced grid around it (a coarser terrain with a `hole`) without a seam.
    falloff: f64,
    /// The displacement's range.
    range: (f64, f64),
    /// Each cell's level, and conservative bounds.
    levels: Vec<u8>,
    cell_bounds: Vec<BBox>,
    tiles: Vec<OnceLock<Tile>>,
    /// Over the cells, by index into `cells`.
    bvh: Bvh,
    cells: Vec<u32>,
    bounds: BBox,
    /// Where the terrain is put in the scene, when it is placed by a transform around it: its
    /// origin and axes there, so its graphs are evaluated at the scene's points, as they are
    /// when shading (`graph::Context::at_hit`), and nearby placements displace alike.
    place: Option<(Vector3<f64>, Matrix3<f64>)>,
    /// What its graphs' `field` nodes read (a landscape's simulation).
    fields: Option<Arc<dyn crate::graph::Fields>>,
    /// Cells left out for a finer terrain nested inside (`Nest`): [x0, x1) x [z0, z1).
    hole: Option<(usize, usize, usize, usize)>,
    /// The coarser terrain this one is nested in, whose edge it meets.
    outer: Option<Nest>,
    /// Whether to shade the relief dicing left out as bumps (`Detail::bump`), and what that
    /// needs: the camera in the terrain's frame as each copy sees it, the size of a pixel
    /// (radians, times `Detail::pixels`), whether each cell is out of view (and so diced
    /// `offscreen` times coarser), and the finest spacing worth evaluating.
    residual: Option<Residual>,
    /// What choosing its cells' levels for the camera needs, kept so that they can be chosen
    /// again by parallax once the graphs read what they will (`with_parallax`).
    choice: Option<Choice>,
    /// Its own number (`TERRAINS`).
    id: u64,
    /// Along a camera path (`Detail::views`), each frame's levels and bumps, and what they were
    /// chosen from; empty for one camera, whose are `levels` and `residual`.
    by_view: Vec<(Vec<u8>, Option<Residual>)>,
    choices: Vec<Choice>,
    /// Along a camera path, each cell's tiles, by the levels they were diced for
    /// (`tile_key`): the cell's and its neighbours', which its edges follow, and its bump map's.
    /// Frames that dice a cell alike share its tile.
    shared: Vec<std::sync::Mutex<SharedTiles>>,
}

/// A cell's tiles diced along a camera path, by what they depend on.
type SharedTiles = Vec<(TileKey, Arc<Tile>)>;

/// An eye the terrain is diced for, and what it sees.
type Eye = (Vector3<f64>, Option<View>);

/// What a cell's tile depends on in a view: its level and its eight neighbours' (255 for none),
/// then its bump map's level (255 for none).
type TileKey = [u8; 10];

/// A cell's tile: kept in the terrain's own cells, or shared among the views of a camera path.
enum TileRef<'a> {
    Kept(&'a Tile),
    Shared(Arc<Tile>),
}

impl std::ops::Deref for TileRef<'_> {
    type Target = Tile;
    fn deref(&self) -> &Tile {
        match self {
            TileRef::Kept(t) => t,
            TileRef::Shared(t) => t,
        }
    }
}

/// What a terrain's cells' levels are chosen from (`DisplacedTerrain::choose`): each cell's
/// level as the camera's pixels would have it and whether it is out of view, the levels no
/// cell may be diced below to meet its neighbours, the camera as each copy sees it, and the
/// detail asked for.
struct Choice {
    wanted: Vec<(u8, bool)>,
    floor: Vec<u8>,
    eyes: Vec<(Vector3<f64>, Option<View>)>,
    pixel_angle: f64,
    pixels: f64,
    offscreen: f64,
    max_level: u8,
    min_spacing: f64,
    light: Option<Vector3<f64>>,
    bump: bool,
}

/// What `DisplacedTerrain::residual_normal` needs (see `Detail::bump`).
struct Residual {
    eyes: Vec<Vector3<f64>>,
    pixel: f64,
    offscreen: f64,
    unseen: Vec<bool>,
    /// Whether each cell is diced coarser than its pixels would have it: only those are bumped.
    short: Vec<bool>,
    /// The level each such cell's bump map is made at (`Tile::map`): its pixels', up to
    /// `MAX_BUMP_LEVEL`.
    bump_levels: Vec<u8>,
    min_spacing: f64,
    /// Whether any cell is diced coarser than its pixels would have it, so that some hits
    /// are bumped: such a terrain can't be flattened into triangles for the kernels, which
    /// would lose the bumps.
    coarsened: bool,
}

/// How a displacement's relief varies with the scale it's diced to, sampled block by block of
/// a terrain's cells (`DisplacedTerrain::relief_by_level`): for each block and level, the most
/// that the relief finer than that level's spacing moves the surface (metres), and the
/// steepest the surface diced to it is tilted from its base (radians), over the block and its
/// neighbours. By region, so that smooth ground coarsens while talus and cliffs beside it
/// stay finely diced.
struct ReliefByLevel {
    /// Cells to a block's side, and blocks across.
    block: usize,
    across: usize,
    levels: usize,
    /// A block's levels' residuals then tilts, block after block.
    table: Vec<f64>,
}

impl ReliefByLevel {
    /// Cell k's block's residual and tilt at each level.
    fn at(&self, k: usize, nx: usize) -> (&[f64], &[f64]) {
        let b = (k / nx / self.block) * self.across + (k % nx) / self.block;
        let row = &self.table[b * 2 * self.levels .. (b + 1) * 2 * self.levels];
        row.split_at(self.levels)
    }
}

/// The finest level a cell is diced to.
const MAX_CELL_LEVEL: u32 = 15;

/// A displacement as a scene asks for it (`SceneFile::parse_displacement`).
pub struct Displacement {
    pub graph: Graph,
    pub vertical: bool,
    pub lift: Option<Graph>,
    pub sideways: Sideways,
    pub falloff: f64,
    pub detail: Detail,
}

/// Displacement in directions of its own (`"vector_displacement"`), added after the rest:
/// along the terrain's own x, y and z, and `outward`, horizontally away from the slope (along
/// the base's normal, flattened), which on a cliff cuts beds back under the ones above or
/// pushes them out over those below: overhangs.
#[derive(Default)]
pub struct Sideways {
    pub x: Option<Graph>,
    pub y: Option<Graph>,
    pub z: Option<Graph>,
    pub outward: Option<Graph>,
}

impl Sideways {
    fn graphs(&self) -> impl Iterator<Item = &Graph> {
        [&self.x, &self.y, &self.z, &self.outward].into_iter().flatten()
    }

    /// How far it moves points along x, y and z (each range toward 0 if `toward_zero`).
    fn ranges(&self, toward_zero: &dyn Fn((f64, f64)) -> (f64, f64)) -> [(f64, f64); 3] {
        let r = |g: &Option<Graph>| toward_zero(g.as_ref().map_or((0., 0.), |g| g.range()));
        let o = r(&self.outward);
        let out = o.0.abs().max(o.1.abs());
        let (x, y, z) = (r(&self.x), r(&self.y), r(&self.z));
        [(x.0 - out, x.1 + out), y, (z.0 - out, z.1 + out)]
    }

    /// The move at a point whose base has `normal`, seen as `c`, kept by `fade`.
    fn at(&self, c: &Context, normal: &Vector3<f64>, fade: f64) -> Vector3<f64> {
        let e = |g: &Option<Graph>| g.as_ref().map_or(0., |g| g.eval(c));
        let mut v = Vector3::new(e(&self.x), e(&self.y), e(&self.z));
        if let Some(g) = &self.outward {
            let flat = Vector3::new(normal.x, 0., normal.z);
            let n = flat.norm();
            if n > 1e-9 {
                v += flat / n * g.eval(c);
            }
        }
        v * fade
    }
}

/// Where a terrain sits in the coarser one around it (`DisplacedTerrain::nested`): the outer
/// terrain, of exactly twice its cell, and its own first cell's position in the outer's grid in
/// its own cells (even, so its edges lie on the outer's grid lines). Along its edges it takes
/// its points from the outer terrain, at the level the outer's cells there are diced to, so the
/// two meet without a crack.
pub struct Nest {
    pub outer: Arc<DisplacedTerrain>,
    pub offset: (i64, i64),
}

/// A nested grid's smooth base (`HeightGrid::smooth`) at (x, z), reading the outer grid's
/// surface at its vertices beyond its edges rather than its own clamped there.
fn nested_base(g: &HeightGrid, outer: &HeightGrid, x: f64, z: f64) -> (f64, f64, f64) {
    g.smooth_by(x, z, |i, j| {
        if i >= 0 && j >= 0 && i <= g.nx as isize && j <= g.nz as isize { g.corner_clamped(i, j) }
        else { outer.smooth(g.min.0 + i as f64 * g.cell, g.min.1 + j as f64 * g.cell).0 }
    })
}

/// Where the ray enters and leaves the box, in multiples of its direction, within [t0, t1].
#[inline]
fn slab(b: &BBox, ro: &Vector3<f64>, inv: &Vector3<f64>, t0: f64, t1: f64) -> Option<f64> {
    let (mut near, mut far) = (t0, t1);
    for a in 0 .. 3 {
        let u = (b.min[a] - ro[a]) * inv[a];
        let v = (b.max[a] - ro[a]) * inv[a];
        if u.is_nan() || v.is_nan() { continue }
        let (lo, hi) = if u < v { (u, v) } else { (v, u) };
        if lo > near { near = lo }
        if hi < far { far = hi }
        if near > far { return None }
    }
    Some(near)
}

/// Conservative bounds of cell (`ix`, `iz`) of `grid` displaced by `range` (along the base's
/// normal, or straight up if `vertical`), lifted by `up` and moved by `aside` along x, y, z.
fn cell_bound(grid: &HeightGrid, ix: usize, iz: usize, range: (f64, f64), up: (f64, f64), aside: &[(f64, f64); 3], vertical: bool) -> BBox {
    let cell = grid.cell;
    let reach = range.0.abs().max(range.1.abs());
    let (lo, hi) = grid.smooth_range(ix, iz);
    let (x0, z0) = (grid.min.0 + ix as f64 * cell, grid.min.1 + iz as f64 * cell);
    let (min, max) = if vertical {
        (Vector3::new(x0, lo + range.0, z0), Vector3::new(x0 + cell, hi + range.1, z0 + cell))
    } else {
        // Moved along the base's normal, (-hx, 1, -hz) normalised: sideways by at most reach
        // times |hx| / sqrt(1 + hx^2) (and so in z), and up or down by the displacement times
        // a y component between 1 and 1 / sqrt(1 + hx^2 + hz^2). On gentle ground that keeps
        // the bounds to a little more than the cell, so rays dice only cells they come near.
        let (sx, sz) = grid.smooth_slope_bounds(ix, iz);
        let side = |s: f64| reach * (s / (1. + s * s).sqrt()).min(1.);
        let (rx, rz) = (side(sx), side(sz));
        let ny = 1. / (1. + sx * sx + sz * sz).sqrt();
        let down = if range.0 < 0. { range.0 } else { range.0 * ny };
        let rise = if range.1 > 0. { range.1 } else { range.1 * ny };
        (Vector3::new(x0 - rx, lo + down, z0 - rz), Vector3::new(x0 + cell + rx, hi + rise, z0 + cell + rz))
    };
    let (min, max) = (min + Vector3::y() * up.0.min(0.), max + Vector3::y() * up.1.max(0.));
    let (min, max) = (min + Vector3::new(aside[0].0.min(0.), aside[1].0.min(0.), aside[2].0.min(0.)),
        max + Vector3::new(aside[0].1.max(0.), aside[1].1.max(0.), aside[2].1.max(0.)));
    // Room for rounding.
    let pad = Vector3::repeat(1e-9 * (1. + min.abs().max().max(max.abs().max())));
    BBox::new(min - pad, max + pad)
}

impl DisplacedTerrain {
    pub fn new(grid: Arc<HeightGrid>, graph: Graph, vertical: bool, detail: &Detail) -> Result<DisplacedTerrain, String> {
        DisplacedTerrain::with_lift(grid, graph, vertical, None, 0., detail)
    }

    /// With `lift`, a displacement straight up added to the first; with `falloff` (metres),
    /// both fade to nothing at the grid's edges.
    pub fn with_lift(grid: Arc<HeightGrid>, graph: Graph, vertical: bool, lift: Option<Graph>, falloff: f64, detail: &Detail) -> Result<DisplacedTerrain, String> {
        DisplacedTerrain::nested(grid, graph, vertical, lift, falloff, detail, None, None)
    }

    /// The terrain a scene's displacement `d` asks for, leaving out `hole`, nested in `outer`.
    pub fn of(grid: Arc<HeightGrid>, d: Displacement, hole: Option<(usize, usize, usize, usize)>, outer: Option<Nest>) -> Result<DisplacedTerrain, String> {
        DisplacedTerrain::build(grid, d.graph, d.vertical, d.lift, d.sideways, d.falloff, &d.detail, hole, outer)
    }

    /// As `with_lift`, leaving out the cells in `hole` ([x0, x1) x [z0, z1)) for a finer
    /// terrain to fill, and nested in `outer`.
    #[allow(clippy::too_many_arguments)]
    pub fn nested(grid: Arc<HeightGrid>, graph: Graph, vertical: bool, lift: Option<Graph>, falloff: f64, detail: &Detail,
        hole: Option<(usize, usize, usize, usize)>, outer: Option<Nest>) -> Result<DisplacedTerrain, String>
    {
        DisplacedTerrain::build(grid, graph, vertical, lift, Sideways::default(), falloff, detail, hole, outer)
    }

    #[allow(clippy::too_many_arguments)]
    fn build(grid: Arc<HeightGrid>, graph: Graph, vertical: bool, lift: Option<Graph>, sideways: Sideways, falloff: f64, detail: &Detail,
        hole: Option<(usize, usize, usize, usize)>, outer: Option<Nest>) -> Result<DisplacedTerrain, String>
    {
        use rayon::prelude::*;
        if let Some(n) = &outer {
            let o = &n.outer.grid;
            let aligned = (o.cell - 2. * grid.cell).abs() <= 1e-9 * o.cell && n.offset.0 % 2 == 0 && n.offset.1 % 2 == 0
                && grid.nx.is_multiple_of(2) && grid.nz.is_multiple_of(2)
                && (o.min.0 + n.offset.0 as f64 * grid.cell - grid.min.0).abs() <= 1e-6 * grid.cell
                && (o.min.1 + n.offset.1 as f64 * grid.cell - grid.min.1).abs() <= 1e-6 * grid.cell;
            if !aligned {
                return Err("a nested terrain must have half the outer's cell, an even number of them, and lie on its grid".into());
            }
        }
        let in_hole = |ix: usize, iz: usize| hole.is_some_and(|(x0, x1, z0, z1)| ix >= x0 && ix < x1 && iz >= z0 && iz < z1);
        // Faded towards the edges, the displacement takes values between its range and 0.
        let toward_zero = |r: (f64, f64)| if falloff > 0. { (r.0.min(0.), r.1.max(0.)) } else { r };
        let range = toward_zero(graph.range());
        let up = toward_zero(lift.as_ref().map_or((0., 0.), |g| g.range()));
        let aside = sideways.ranges(&toward_zero);
        if !(range.0.is_finite() && range.1.is_finite() && up.0.is_finite() && up.1.is_finite()
            && aside.iter().all(|r| r.0.is_finite() && r.1.is_finite())) {
            return Err("a terrain's displacement must be bounded: give an expression a \"range\"".into());
        }
        let reach = range.0.abs().max(range.1.abs());
        let (nx, nz, cell) = (grid.nx, grid.nz, grid.cell);
        let cell_bounds: Vec<BBox> = (0 .. nx * nz).into_par_iter()
            .map(|k| cell_bound(&grid, k % nx, k / nx, range, up, &aside, vertical)).collect();
        // Dice no finer than half the finest detail, or an eighth of a cell, so the smooth base
        // itself looks smooth.
        // A steep cell's surface is longer than the cell is wide: on a cliff, a 1.5 m cell may
        // span 20 m of rock. Its level is chosen for the longer of the two, so quads up a cliff
        // are no taller than a pixel rather than smearing the relief into vertical streaks.
        let finest = graph.finest().min(lift.as_ref().map_or(f64::INFINITY, |g| g.finest()))
            .min(sideways.graphs().map(|g| g.finest()).fold(f64::INFINITY, f64::min));
        let min_spacing = detail.min_spacing.unwrap_or_else(|| (0.5 * finest).min(cell / 8.)).max(1e-6);
        // The camera as each copy of the terrain sees it, in the terrain's own frame (the
        // angle between pixels is the same there, under a uniform scale).
        let pixel_angle = detail.eye.map_or(0., |(_, a)| a);
        let eyes_from = |eye: Option<Vector3<f64>>, view: &Option<View>| -> Vec<(Vector3<f64>, Option<View>)> { match eye {
            None => vec![],
            Some(eye) if detail.instances.is_empty() => vec![(eye, view.clone())],
            Some(eye) => detail.instances.iter().filter_map(|t| {
                let to_frame = t.try_inverse()?;
                Some((to_frame.transform_point(&crate::na::Point3::from(eye)).coords,
                    view.as_ref().and_then(|v| v.through(&to_frame))))
            }).collect(),
        } };
        let eyes = eyes_from(detail.eye.map(|(e, _)| e), &detail.view);
        // Each cell's level as the camera's pixels would have it (no finer than the finest
        // spacing), and whether every copy of it is out of view.
        let wanted_from = |eyes: &[(Vector3<f64>, Option<View>)]| -> Vec<(u8, bool)> { cell_bounds.par_iter().enumerate().map(|(k, b)| {
            let (lo, hi) = grid.smooth_range(k % nx, k / nx);
            let extent = cell.max(hi - lo);
            let finest = (extent / min_spacing).log2().floor().max(0.) as u32;
            if eyes.is_empty() {
                return (detail.level.min(finest.min(detail.max_level)).min(MAX_CELL_LEVEL) as u8, false);
            }
            // As finely as the copy that needs it most.
            let (level, unseen) = eyes.iter().map(|(eye, view)| {
                let nearest = Vector3::new(eye.x.clamp(b.min.x, b.max.x), eye.y.clamp(b.min.y, b.max.y), eye.z.clamp(b.min.z, b.max.z));
                // Cells out of view are seen only by the light they shade or reflect.
                let unseen = view.as_ref().is_some_and(|v| v.excludes(b));
                let footprint = (nearest - eye).norm().max(1e-6) * pixel_angle * detail.pixels
                    * if unseen { detail.offscreen.max(1.) } else { 1. };
                ((extent / footprint).log2().ceil().max(0.) as u32, unseen)
            }).fold((0, true), |(l, u), (l2, u2)| (l.max(l2), u && u2));
            (level.min(finest).min(MAX_CELL_LEVEL) as u8, unseen)
        }).collect() };
        let wanted = wanted_from(&eyes);
        // Along a camera path, each frame's eyes and wanted levels.
        let path: Vec<(Vec<Eye>, Vec<(u8, bool)>)> = if detail.views.len() > 1 && detail.eye.is_some() {
            detail.views.iter().map(|(eye, view)| { let e = eyes_from(Some(*eye), view); let w = wanted_from(&e); (e, w) }).collect()
        } else {
            vec![]
        };
        // Levels no cell may be diced below, so that it meets what is beside it.
        let mut floor = vec![0u8; nx * nz];
        let mut cell_bounds = cell_bounds;
        // Beside a hole, at least level 1: a nested terrain's cells are half as wide, and their
        // corners halfway along this cell's edge must be vertices of it.
        if let Some((x0, x1, z0, z1)) = hole {
            for iz in z0.saturating_sub(1) .. (z1 + 1).min(nz) {
                for ix in x0.saturating_sub(1) .. (x1 + 1).min(nx) {
                    if !in_hole(ix, iz) { floor[iz * nx + ix] = floor[iz * nx + ix].max(1); }
                }
            }
        }
        // Along a nested terrain's edge, at least as fine as the outer's cells across it (so
        // its edges follow theirs), and bounds allowing for the outer's points there.
        if let Some(n) = &outer {
            let o = &n.outer;
            let across = |ix: i64, iz: i64| o.level_in(0, (ix + n.offset.0).div_euclid(2) as isize, (iz + n.offset.1).div_euclid(2) as isize)
                .map_or(0, |l| l.saturating_sub(1)) as u8;
            // How far the two bases part along the edge, and the edge cells' base (`nested_base`)
            // from their own grid's, sampled at quarter cells.
            let mut parted: f64 = 0.;
            let (x1, z1) = (grid.min.0 + nx as f64 * cell, grid.min.1 + nz as f64 * cell);
            for k in 0 ..= 4 * nx.max(nz) {
                let t = k as f64 * cell / 4.;
                for (x, z) in [(grid.min.0 + t, grid.min.1), (grid.min.0 + t, z1), (grid.min.0, grid.min.1 + t), (x1, grid.min.1 + t)] {
                    if x <= x1 + 1e-9 && z <= z1 + 1e-9 {
                        parted = parted.max((o.grid.smooth(x, z).0 - grid.smooth(x, z).0).abs());
                    }
                }
                for d in 1 ..= 8 {
                    let a = d as f64 * cell / 4.;
                    for (x, z) in [(grid.min.0 + t, grid.min.1 + a), (grid.min.0 + t, z1 - a), (grid.min.0 + a, grid.min.1 + t), (x1 - a, grid.min.1 + t)] {
                        if x <= x1 + 1e-9 && z <= z1 + 1e-9 {
                            parted = parted.max((nested_base(&grid, &o.grid, x, z).0 - grid.smooth(x, z).0).abs());
                        }
                    }
                }
            }
            let pad = Vector3::repeat(parted + 0.1 * reach + 1e-3 * cell);
            for iz in 0 .. nz as i64 {
                for ix in 0 .. nx as i64 {
                    if ix > 0 && iz > 0 && ix < nx as i64 - 1 && iz < nz as i64 - 1 { continue; }
                    let k = (iz as usize) * nx + ix as usize;
                    let outside = [(ix - 1, iz), (ix + 1, iz), (ix, iz - 1), (ix, iz + 1), (ix - 1, iz - 1), (ix + 1, iz - 1), (ix - 1, iz + 1), (ix + 1, iz + 1)];
                    for (i, j) in outside {
                        if i < 0 || j < 0 || i >= nx as i64 || j >= nz as i64 {
                            floor[k] = floor[k].max(across(i, j));
                        }
                    }
                    cell_bounds[k] = BBox::new(cell_bounds[k].min.coords - pad, cell_bounds[k].max.coords + pad);
                }
            }
        }
        // Along a camera path, each frame's floor: the hole's, and the outer's levels in that
        // frame along the edge.
        let floors: Vec<Vec<u8>> = (0 .. path.len()).map(|v| {
            let mut f: Vec<u8> = floor.clone();
            if let Some(n) = &outer {
                let o = &n.outer;
                let across = |ix: i64, iz: i64| o.level_in(v, (ix + n.offset.0).div_euclid(2) as isize, (iz + n.offset.1).div_euclid(2) as isize)
                    .map_or(0, |l| l.saturating_sub(1)) as u8;
                for iz in 0 .. nz as i64 {
                    for ix in 0 .. nx as i64 {
                        if ix > 0 && iz > 0 && ix < nx as i64 - 1 && iz < nz as i64 - 1 { continue; }
                        let k = (iz as usize) * nx + ix as usize;
                        for di in -1 ..= 1 {
                            for dj in -1 ..= 1 {
                                let (i, j) = (ix + di, iz + dj);
                                if i < 0 || j < 0 || i >= nx as i64 || j >= nz as i64 {
                                    f[k] = f[k].max(across(i, j));
                                }
                            }
                        }
                    }
                }
            }
            f
        }).collect();
        let cell_bounds: Vec<BBox> = cell_bounds.iter().map(rounding_margin).collect();
        let (bvh, cells) = Bvh::build((0 .. (nx * nz) as u32).filter(|&k| !in_hole(k as usize % nx, k as usize / nx)).collect(),
            |&k| cell_bounds[k as usize]);
        let bounds = bvh.bounds();
        let max_level = detail.max_level.min(MAX_CELL_LEVEL) as u8;
        let levels: Vec<u8> = wanted.iter().zip(&floor).map(|(&(w, _), &f)| w.min(max_level).max(f)).collect();
        let tiles = (0 .. nx * nz).map(|_| OnceLock::new()).collect();
        let choose_from = |wanted, floor, eyes| Choice { wanted, floor, eyes, pixel_angle, pixels: detail.pixels,
            offscreen: detail.offscreen.max(1.), max_level, min_spacing, light: detail.light, bump: detail.bump };
        let choice = (!eyes.is_empty()).then(|| choose_from(wanted, floor, eyes));
        let choices: Vec<Choice> = path.into_iter().zip(floors).map(|((e, w), f)| choose_from(w, f, e)).collect();
        let shared = if choices.is_empty() { vec![] } else { (0 .. nx * nz).map(|_| Default::default()).collect() };
        let mut terrain = DisplacedTerrain { grid, graph, vertical, lift, sideways, falloff: falloff.max(0.), range, levels, cell_bounds, tiles,
            bvh, cells, bounds, place: None, fields: None, hole, outer, residual: None, choice,
            id: TERRAINS.fetch_add(1, std::sync::atomic::Ordering::Relaxed), by_view: vec![], choices, shared };
        terrain.choose(detail.parallax);
        terrain.choose_views(detail.parallax);
        terrain.report();
        Ok(terrain)
    }

    /// Choose each view's levels and bumps (`choose`) along a camera path (`Detail::views`).
    fn choose_views(&mut self, parallax: Option<f64>) {
        if self.choices.is_empty() { return; }
        // `choose` works on `choice`, `levels` and `residual`: each view's in turn, then the camera's back.
        let (own_choice, own_levels, own_residual) = (self.choice.take(), std::mem::take(&mut self.levels), self.residual.take());
        self.by_view.clear();
        let choices = std::mem::take(&mut self.choices);
        let mut by_view = vec![];
        for c in choices {
            self.choice = Some(c);
            self.choose(parallax);
            by_view.push((std::mem::take(&mut self.levels), self.residual.take()));
            self.choices.push(self.choice.take().unwrap());
        }
        (self.choice, self.levels, self.residual) = (own_choice, own_levels, own_residual);
        self.by_view = by_view;
    }

    /// Its cells' levels in the view rays meet (`lod::show_view`).
    fn levels(&self) -> &[u8] {
        self.view_levels(crate::shapes::lod::current_view())
    }

    fn view_levels(&self, v: usize) -> &[u8] {
        if self.by_view.is_empty() { &self.levels } else { &self.by_view[v.min(self.by_view.len() - 1)].0 }
    }

    /// What its bumps need in the view rays meet.
    fn residual(&self) -> Option<&Residual> {
        if self.by_view.is_empty() { self.residual.as_ref() } else { self.by_view[crate::shapes::lod::current_view().min(self.by_view.len() - 1)].1.as_ref() }
    }

    /// How many views it has along a camera path (`Detail::views`); 1 for one camera.
    pub fn views(&self) -> usize {
        self.by_view.len().max(1)
    }

    /// Choose each cell's level from `choice`: as the camera's pixels would have it, or with
    /// `parallax`, only as finely as outlines, parallax and shadows need (`parallax_level`); and
    /// what the bumps need where that is coarser (`Residual`). Within `max_level` and above the
    /// floor that keeps cells meeting their neighbours.
    fn choose(&mut self, parallax: Option<f64>) {
        use rayon::prelude::*;
        let Some(c) = self.choice.take() else { return };
        let cell = self.grid.cell;
        self.levels = c.wanted.iter().zip(&c.floor).map(|(&(w, _), &f)| w.min(c.max_level).max(f)).collect();
        // Diced only as finely as parallax, silhouettes and shadows need, the rest as bumps.
        if let Some(tolerance) = parallax {
            let most = c.wanted.iter().map(|&(w, _)| w as usize).max().unwrap_or(0).min(c.max_level as usize);
            let relief = self.relief_by_level(c.min_spacing, most + 1);
            let t = &*self;
            let levels = (0 .. c.wanted.len()).into_par_iter().map(|k| {
                let (w, unseen) = c.wanted[k];
                let footprint = c.pixel_angle * if unseen { c.offscreen } else { 1. };
                (t.parallax_level(k, &c.eyes, footprint, tolerance, c.light.as_ref(), &relief, w as u32) as u8)
                    .min(c.max_level).max(c.floor[k])
            }).collect();
            self.levels = levels;
        }
        self.residual = (c.bump || parallax.is_some()).then(|| Residual {
            eyes: c.eyes.iter().map(|(e, _)| *e).collect(),
            pixel: c.pixel_angle * c.pixels,
            offscreen: c.offscreen,
            unseen: c.wanted.iter().map(|&(_, u)| u).collect(),
            short: self.levels.iter().zip(&c.wanted).map(|(&l, &(w, _))| l < w).collect(),
            // By parallax, no finer than full dicing would be (`max_level`): what it leaves out
            // is shaded as full dicing would shade it, not more finely at more cost. Bumped
            // alone, `max_level` is how finely to dice, and the maps go as fine as the pixels.
            bump_levels: c.wanted.iter().map(|&(w, _)| w.min(if parallax.is_some() { c.max_level } else { MAX_BUMP_LEVEL })).collect(),
            // As finely as a level cell is ever diced (from `min_spacing`, a power of two
            // down from the cell): no finer, or cells diced to their finest would be bumped too.
            min_spacing: cell * 0.5f64.powi(((cell / c.min_spacing).log2().floor().max(0.) as u32).min(MAX_CELL_LEVEL) as i32),
            coarsened: self.cells.iter().any(|&k| self.levels[k as usize] < c.wanted[k as usize].0),
        });
        self.choice = Some(c);
    }

    /// Choose its cells' levels again by parallax (`Detail::parallax`, pixels), now that its
    /// graphs are evaluated where it is placed (`placed`) and read what they will
    /// (`with_fields`): a landscape's patches are built before they are given its fields, so
    /// the relief they would sample when built is the fieldless graph's. Its sun is `light`,
    /// in its own frame. Nothing without a camera.
    pub fn with_parallax(mut self, tolerance: f64, light: Option<Vector3<f64>>) -> DisplacedTerrain {
        if let Some(c) = self.choice.as_mut() {
            c.light = light.or(c.light);
            self.choose(Some(tolerance));
            for c in &mut self.choices { c.light = light.or(c.light); }
            self.choose_views(Some(tolerance));
            self.report();
        }
        self
    }

    fn report(&self) {
        // Its own cells: not those of a hole a finer terrain fills.
        let levels: Vec<u8> = self.cells.iter().map(|&k| self.levels[k as usize]).collect();
        let vertices: f64 = levels.iter().map(|&l| ((1u64 << l) as f64 + 1.).powi(2)).sum();
        println!("Displaced terrain: {} x {} cells diced to levels {} to {}, up to {:.1} million vertices if all are seen{}",
            self.grid.nx, self.grid.nz, levels.iter().min().unwrap_or(&0), levels.iter().max().unwrap_or(&0), vertices / 1e6,
            match &self.residual {
                Some(r) if r.coarsened => ", the relief finer than that shaded as bumps",
                _ => "",
            });
    }

    /// How the relief varies with the level it is diced to (`ReliefByLevel`), sampled at
    /// points scattered over each block of cells (about a thousand blocks, four points each,
    /// up to level `levels`): at each, the displacement filtered to the finest spacing against
    /// what each level's vertices draw there (theirs, filtered to their spacing, interpolated
    /// between them: so relief whose graph doesn't fade with its filter, cells and stones,
    /// counts too), and the tilt of the surface diced to that level by central
    /// differences a vertex apart. Each block takes the most of either over its own points and
    /// its neighbours', so a rough patch sampled in one block is seen in the next: a sample,
    /// not a bound, but the decision it serves is of quality, not of correctness.
    fn relief_by_level(&self, min_spacing: f64, levels: usize) -> ReliefByLevel {
        use rayon::prelude::*;
        let g = &self.grid;
        const BLOCKS: f64 = 1024.;
        const SAMPLES: u64 = 4;
        let block = ((g.nx * g.nz) as f64 / BLOCKS).sqrt().ceil().max(1.) as usize;
        let (across, down) = (g.nx.div_ceil(block), g.nz.div_ceil(block));
        let open = |ix: usize, iz: usize| self.hole.is_none_or(|(x0, x1, z0, z1)| !(ix >= x0 && ix < x1 && iz >= z0 && iz < z1));
        // A fixed scatter (splitmix64), so the same terrain is diced alike in every render.
        let hash = |i: u64| {
            let mut z = i.wrapping_add(0x9e37_79b9_7f4a_7c15).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 30)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        };
        let unit = |i: u64| (hash(i) >> 11) as f64 / (1u64 << 53) as f64;
        let own: Vec<f64> = (0 .. across * down).into_par_iter().flat_map_iter(|b| {
            let (bx, bz) = (b % across, b / across);
            let (x0, z0) = (bx * block, bz * block);
            let (w, h) = (block.min(g.nx - x0), block.min(g.nz - z0));
            let mut most = vec![0.; 2 * levels];
            for i in 0 .. SAMPLES {
                let n = 4 * (b as u64 * SAMPLES + i);
                let (ix, iz) = (x0 + (hash(n) % w as u64) as usize, z0 + (hash(n + 1) % h as u64) as usize);
                if !open(ix, iz) { continue; }
                let (x, z) = (g.min.0 + (ix as f64 + unit(n + 2)) * g.cell, g.min.1 + (iz as f64 + unit(n + 3)) * g.cell);
                let fine = self.offset(x, z, min_spacing);
                let (cx, cz) = (g.min.0 + ix as f64 * g.cell, g.min.1 + iz as f64 * g.cell);
                for l in 0 .. levels {
                    let s = (g.cell * 0.5f64.powi(l as i32)).max(min_spacing);
                    // What the level's vertices draw there: theirs, between them.
                    let (u, v) = ((x - cx) / s, (z - cz) / s);
                    let (i, j) = (u.floor(), v.floor());
                    let (fu, fv) = (u - i, v - j);
                    let (x0, z0) = (cx + i * s, cz + j * s);
                    let drawn = self.offset(x0, z0, s) * ((1. - fu) * (1. - fv)) + self.offset(x0 + s, z0, s) * (fu * (1. - fv))
                        + self.offset(x0, z0 + s, s) * ((1. - fu) * fv) + self.offset(x0 + s, z0 + s, s) * (fu * fv);
                    let residual = (fine - drawn).norm();
                    let dx = (self.offset(x + s, z, s) - self.offset(x - s, z, s)).norm() / (2. * s);
                    let dz = (self.offset(x, z + s, s) - self.offset(x, z - s, s)).norm() / (2. * s);
                    most[l] = f64::max(most[l], residual);
                    most[levels + l] = f64::max(most[levels + l], dx.hypot(dz).atan());
                }
            }
            most
        }).collect();
        let mut table = vec![0.; own.len()];
        for bz in 0 .. down {
            for bx in 0 .. across {
                let to = (bz * across + bx) * 2 * levels;
                for nz in bz.saturating_sub(1) ..= (bz + 1).min(down - 1) {
                    for nx in bx.saturating_sub(1) ..= (bx + 1).min(across - 1) {
                        let from = (nz * across + nx) * 2 * levels;
                        for j in 0 .. 2 * levels {
                            table[to + j] = f64::max(table[to + j], own[from + j]);
                        }
                    }
                }
            }
        }
        ReliefByLevel { block, across, levels, table }
    }

    /// The coarsest level, up to `wanted` (as the camera's pixels would have it), at which the
    /// relief left out moves the surface by no more than `tolerance` pixels as any copy's
    /// camera sees it, in outline or in the shadows it casts towards `light`.
    ///
    /// Bump mapping fails at silhouettes and in the shadows relief casts, not where the surface
    /// faces the camera (Becker and Max 1993, who switch to displacement where the relief's
    /// parallax becomes visible; Pedro V. Sander et al., "Silhouette clipping", SIGGRAPH 2000,
    /// who keep coarse geometry with normal maps and fix only the outline; Hugues Hoppe,
    /// "View-dependent refinement of progressive meshes", SIGGRAPH 1997, refining near
    /// silhouettes). Relief of height h, on a surface whose normal is θ from the view,
    /// shifts by h sin θ across the view, so a cell is diced finely where it is seen edge-on
    /// and coarsely where it is seen face-on; and it casts shadows h tan θs long with the sun θs
    /// from its normal. θ is the most it can be over the cell: from its centre, plus the
    /// angle the cell's bounds subtend, how far its base's normals turn, and how far the relief
    /// diced to the level tilts the surface in the cell's region (`ReliefByLevel`), since rough
    /// ground is seen edge-on somewhere however it lies.
    #[allow(clippy::too_many_arguments)]
    fn parallax_level(&self, k: usize, eyes: &[(Vector3<f64>, Option<View>)], pixel: f64, tolerance: f64,
        light: Option<&Vector3<f64>>, relief: &ReliefByLevel, wanted: u32) -> u32
    {
        use std::f64::consts::FRAC_PI_2;
        let g = &self.grid;
        let (ix, iz) = (k % g.nx, k / g.nx);
        let b = &self.cell_bounds[k];
        let centre = (b.min.coords + b.max.coords) * 0.5;
        let radius = (b.max - b.min).norm() * 0.5;
        let (x, z) = (g.min.0 + (ix as f64 + 0.5) * g.cell, g.min.1 + (iz as f64 + 0.5) * g.cell);
        let (_, hx, hz) = self.base_at(x, z);
        let normal = Vector3::new(-hx, 1., -hz).normalize();
        // How far any normal of the base in the cell can be from its centre's.
        let (sx, sz) = g.smooth_slope_bounds(ix, iz);
        let turn = sx.hypot(sz).atan() + hx.hypot(hz).atan();
        // Each camera's angle from the normal and pixel at the cell.
        let seen: Vec<(f64, f64)> = eyes.iter().map(|(eye, _)| {
            let to = centre - eye;
            let dist = to.norm();
            let nearest = Vector3::new(eye.x.clamp(b.min.x, b.max.x), eye.y.clamp(b.min.y, b.max.y), eye.z.clamp(b.min.z, b.max.z));
            let footprint = (nearest - eye).norm().max(1e-6) * pixel;
            let theta = if dist <= radius { FRAC_PI_2 } else {
                (to.dot(&normal).abs() / dist).clamp(0., 1.).acos() + (radius / dist).asin()
            };
            (theta + turn, footprint)
        }).collect();
        let sun = light.map(|l| l.normalize().dot(&normal).clamp(-1., 1.).acos() + turn);
        let (residual, tilts) = relief.at(k, g.nx);
        for level in 0 .. wanted.min(relief.levels as u32) {
            let (h, tilt) = (residual[level as usize], tilts[level as usize]);
            let shadow = sun.map_or(0., |s| (s + tilt).min(89.9f64.to_radians()).tan());
            if seen.iter().all(|&(theta, footprint)| h * (theta + tilt).min(FRAC_PI_2).sin().max(shadow) <= tolerance * footprint) {
                return level;
            }
        }
        wanted
    }

    /// Evaluate the graphs where the terrain will be in the scene: at `origin + axes * p` for
    /// its own point p (the transform it will be put through, which must be a rotation and a
    /// translation).
    pub fn placed(mut self, origin: Vector3<f64>, axes: Matrix3<f64>) -> DisplacedTerrain {
        self.place = Some((origin, axes));
        self
    }

    /// Let its graphs read `fields` (as `field` nodes, and the planet's up for `slope` and
    /// `altitude`).
    pub fn with_fields(mut self, fields: Arc<dyn crate::graph::Fields>) -> DisplacedTerrain {
        self.fields = Some(fields);
        self
    }

    /// Bound each cell by what its displacement can be there (`Graph::range_near`, at the
    /// cell's centre with the fields and placement it has now, for its steepest base), rather
    /// than by the displacement's whole range, and rebuild the hierarchy over them. Only where
    /// the displacement is a graph that knows its local bounds (the landscape's own detail):
    /// sand varies by centimetres where granite does by metres, and a ray grazing the ground
    /// dices only the cells it comes near. Cells along a nested terrain's edge keep their
    /// bounds, which allow for the outer's points.
    pub fn tighten(mut self) -> DisplacedTerrain {
        use rayon::prelude::*;
        if self.lift.is_some() || self.sideways.graphs().next().is_some() { return self; }
        let g = self.grid.clone();
        let (nx, nz) = (g.nx, g.nz);
        // Every bound includes zero: where the terrain fades out at its edges, and where what
        // its graph reads changes after it is built, scaling its detail towards zero (forest
        // floor under trees planted afterwards, `terrain::detail`).
        let toward_zero = |r: (f64, f64)| (r.0.min(0.), r.1.max(0.));
        let aside = [(0., 0.); 3];
        let tightened: Vec<BBox> = (0 .. nx * nz).into_par_iter().map(|k| {
            let (ix, iz) = (k % nx, k / nx);
            if self.outer.is_some() && (ix == 0 || iz == 0 || ix == nx - 1 || iz == nz - 1) { return self.cell_bounds[k]; }
            let (x, z) = (g.min.0 + (ix as f64 + 0.5) * g.cell, g.min.1 + (iz as f64 + 0.5) * g.cell);
            let (y, hx, hz) = g.smooth(x, z);
            let base = Vector3::new(x, y, z);
            let normal = Vector3::new(-hx, 1., -hz).normalize();
            let c = match &self.place {
                Some((origin, axes)) => Context::new(origin + axes * base, axes * normal, g.cell),
                None => Context::new(base, normal, g.cell),
            }.with_fields(self.fields.as_deref()).with_broad(Some(self.broad_normal(x, z)));
            // As steep as the base anywhere in the cell, and its broad slope (the graph may read
            // either) anywhere there (`broad_slope_bound`).
            let (sx, sz) = g.smooth_slope_bounds(ix, iz);
            let steepest = sx.hypot(sz).atan().to_degrees().max(self.broad_slope_bound(ix, iz, x, z)) + 5.;
            let (lo, hi) = g.smooth_range(ix, iz);
            let r = self.graph.range_near(&c, steepest, 0.5 * g.cell, (lo - y, hi - y));
            let r = (r.0.max(self.range.0), r.1.min(self.range.1));
            cell_bound(&g, ix, iz, toward_zero(r), (0., 0.), &aside, self.vertical)
        }).collect();
        let hole = self.hole;
        let tightened: Vec<BBox> = tightened.iter().map(rounding_margin).collect();
        let in_hole = |ix: usize, iz: usize| hole.is_some_and(|(x0, x1, z0, z1)| ix >= x0 && ix < x1 && iz >= z0 && iz < z1);
        let (bvh, cells) = Bvh::build((0 .. (nx * nz) as u32).filter(|&k| !in_hole(k as usize % nx, k as usize / nx)).collect(),
            |&k| tightened[k as usize]);
        self.bounds = bvh.bounds();
        self.bvh = bvh;
        self.cells = cells;
        self.cell_bounds = tightened;
        self
    }

    /// The displacement's range.
    pub fn displacement_range(&self) -> (f64, f64) {
        self.range
    }

    /// Cell (ix, iz)'s level; for one across a nested terrain's edge, the level in its own cells
    /// that the outer's cell there is diced to; None for none (off the grid, or in its hole).
    fn level(&self, ix: isize, iz: isize) -> Option<u32> {
        self.level_in(crate::shapes::lod::current_view(), ix, iz)
    }

    /// `level` in view `v` of a camera path.
    fn level_in(&self, v: usize, ix: isize, iz: isize) -> Option<u32> {
        let (nx, nz) = (self.grid.nx as isize, self.grid.nz as isize);
        if ix >= 0 && iz >= 0 && ix < nx && iz < nz {
            let in_hole = self.hole.is_some_and(|(x0, x1, z0, z1)|
                ix as usize >= x0 && (ix as usize) < x1 && iz as usize >= z0 && (iz as usize) < z1);
            return (!in_hole).then(|| self.view_levels(v)[(iz * nx + ix) as usize] as u32);
        }
        let n = self.outer.as_ref()?;
        let l = n.outer.level_in(v, (ix as i64 + n.offset.0).div_euclid(2) as isize, (iz as i64 + n.offset.1).div_euclid(2) as isize)?;
        Some(l.saturating_sub(1))
    }

    /// The displaced surface at grid vertex (gx, gz) of level `level` (2^level vertices to a
    /// cell), filtered for that level: computed from the integers alone, so every cell that
    /// shares the point computes it identically.
    fn point(&self, gx: i64, gz: i64, level: u32) -> Vector3<f64> {
        self.point_filtered(gx, gz, level, self.residual().is_some())
    }

    /// `point`, filtered to the vertices' spacing along the surface (`along`) or across the
    /// grid: a bump map's points are filtered as full dicing's are, across the grid.
    fn point_filtered(&self, gx: i64, gz: i64, level: u32, along: bool) -> Vector3<f64> {
        let g = &self.grid;
        // On a nested terrain's edge, the outer's point, as the outer computes it: half as many
        // of its cells, so the same spacing at one level finer; and beyond it too (the ring a
        // cell's normals are taken from), where its own grid's heights are clamped to the edge's.
        let (ex, ez) = ((g.nx as i64) << level, (g.nz as i64) << level);
        if let Some(n) = &self.outer
            && (gx <= 0 || gz <= 0 || gx >= ex || gz >= ez) {
            return n.outer.point_filtered(gx + (n.offset.0 << level), gz + (n.offset.1 << level), level + 1, along);
        }
        let scale = 0.5f64.powi(level as i32);
        let (x, z) = (g.min.0 + (gx as f64 * g.cell) * scale, g.min.1 + (gz as f64 * g.cell) * scale);
        // In a nested terrain's edge cells, its spline reads the outer's surface beyond the
        // edge, not its own grid's heights clamped there, which halved the slope across it.
        let (y, hx, hz) = match &self.outer {
            Some(n) if gx.min(gz).min(ex - gx).min(ez - gz) < 2 << level => nested_base(g, &n.outer.grid, x, z),
            _ => g.smooth(x, z),
        };
        let base = Vector3::new(x, y, z);
        // Where the relief left out is bumped, the graph is filtered to the vertices' spacing
        // along the surface, which up a slope is wider than across the grid: so the diced
        // surface is exactly the graph filtered so, without octaves too fine for its vertices
        // aliasing into it, and the bumps (`residual_normal`) add the rest. (Without bumps it
        // keeps the grid's spacing, so detail across a cliff isn't blurred away.)
        let spacing = g.cell * scale;
        let filter = if along { spacing * (1. + hx * hx + hz * hz).sqrt() } else { spacing };
        match self.moves(x, z, (y, hx, hz), filter) {
            Some([a, b, c]) => base + a + b + c,
            None => base,
        }
    }

    /// How the displacement moves the base's point at (x, z), whose height and slopes there
    /// are `(y, hx, hz)`, with the graphs filtered to `filter` metres: along the graph's
    /// direction, straight up (the lift), and sideways; None where it is faded out.
    fn moves(&self, x: f64, z: f64, (y, hx, hz): (f64, f64, f64), filter: f64) -> Option<[Vector3<f64>; 3]> {
        let base = Vector3::new(x, y, z);
        let normal = Vector3::new(-hx, 1., -hz).normalize();
        let c = match &self.place {
            Some((origin, axes)) => Context::new(origin + axes * base, axes * normal, filter),
            None => Context::new(base, normal, filter),
        }.with_fields(self.fields.as_deref()).with_broad(Some(self.broad_normal(x, z)));
        let fade = self.fade(x, z);
        if fade <= 0. {
            return None;
        }
        let d = fade * self.graph.eval(&c);
        let up = fade * self.lift.as_ref().map_or(0., |l| l.eval(&c));
        let aside = self.sideways.at(&c, &normal, fade);
        Some([if self.vertical { Vector3::y() } else { normal } * d, Vector3::y() * up, aside])
    }

    /// The base surface's height and slopes at any (x, z), as `point` takes them: a nested
    /// terrain's within two cells of its edge read the outer's surface (`nested_base`).
    fn base_at(&self, x: f64, z: f64) -> (f64, f64, f64) {
        let g = &self.grid;
        match &self.outer {
            Some(n) => {
                let (x1, z1) = (g.min.0 + g.nx as f64 * g.cell, g.min.1 + g.nz as f64 * g.cell);
                if (x - g.min.0).min(x1 - x).min(z - g.min.1).min(z1 - z) < 2. * g.cell {
                    nested_base(g, &n.outer.grid, x, z)
                } else {
                    g.smooth(x, z)
                }
            },
            None => g.smooth(x, z),
        }
    }

    /// The displacement at (x, z) filtered to `filter`, as one vector.
    fn offset(&self, x: f64, z: f64, filter: f64) -> Vector3<f64> {
        self.moves(x, z, self.base_at(x, z), filter).map_or(Vector3::zeros(), |[a, b, c]| a + b + c)
    }

    /// How finely the camera would have the relief at `p` on cell k (in the terrain's frame):
    /// a pixel's footprint there (`Detail::pixels` of them, `offscreen` times that where the
    /// cell is out of view), as the levels are chosen, but at the point rather than the
    /// cell's nearest; no finer than the finest spacing. None without a camera or `bump`.
    fn fine_filter(&self, p: &Vector3<f64>, k: usize) -> Option<f64> {
        let r = self.residual()?;
        let near = r.eyes.iter().map(|e| (p - e).norm()).fold(f64::INFINITY, f64::min);
        let unseen = r.unseen.get(k).copied().unwrap_or(false);
        near.is_finite().then(|| (near * r.pixel * if unseen { r.offscreen } else { 1. }).max(r.min_spacing))
    }

    /// The normal at a hit `p` on cell k where its dicing left relief out: the normal of the
    /// surface diced as finely as the pixel there (`fine_filter`), at the point of the base the
    /// hit was displaced from. None where the cell is diced as finely as its pixels (nothing is
    /// left out) or the normal would face away from the diced surface's `n`.
    ///
    /// This is Becker and Max's transition from displacement to bump mapping (Barry G. Becker
    /// and Nelson L. Max, "Smooth transitions between bump rendering algorithms", SIGGRAPH
    /// 1993, doi:10.1145/166117.166146): the same height field shaded as geometry above some
    /// scale and as bumps below it. Production renderers do the same when their dicing stops
    /// short (Arnold's "autobump"). Becker and Max take the bump as the filtered height less
    /// the geometry's, which holds only where the graph's every node fades with its filter;
    /// cells and stones don't, and their relief would be lost from both. The fine surface's own
    /// normal is the same where the graph filters and right where it doesn't: the diced
    /// surface places the hit, casts its shadows and draws its outline, and the normal is the
    /// relief's at the pixel. Its tangents are Blinn's (James F. Blinn, "Simulation of wrinkled
    /// surfaces", SIGGRAPH 1978): differences of the displaced surface half a footprint apart,
    /// crossed.
    fn residual_normal(&self, p: &Vector3<f64>, k: usize, n: &Vector3<f64>) -> Option<Vector3<f64>> {
        // Only cells diced short of their pixels: the rest show all the camera can see, and
        // most hits are on them, so they shouldn't pay for finding where they came from.
        if !self.residual()?.short.get(k).copied().unwrap_or(false) {
            return None;
        }
        let fine = self.fine_filter(p, k)?;
        let (x, z, spacing) = self.base_under(p, k)?;
        // The vertices are `spacing` apart across the grid, but further along a slope: up a
        // cliff, a metre's cell may hold twenty of rock. What the diced surface shows is the
        // relief down to that distance along it.
        let (_, hx, hz) = self.base_at(x, z);
        let along = spacing * (1. + hx * hx + hz * hz).sqrt();
        if fine >= along {
            return None;
        }
        // Half a footprint apart along the surface, so fewer across the grid where it is steep;
        // forward differences, three points rather than four.
        let (ex, ez) = (0.5 * fine / (1. + hx * hx).sqrt(), 0.5 * fine / (1. + hz * hz).sqrt());
        let surface = |x: f64, z: f64| {
            let (y, hx, hz) = self.base_at(x, z);
            Vector3::new(x, y, z) + self.moves(x, z, (y, hx, hz), fine).map_or(Vector3::zeros(), |[a, b, c]| a + b + c)
        };
        let here = surface(x, z);
        let (tx, tz) = ((surface(x + ex, z) - here) / ex, (surface(x, z + ez) - here) / ez);
        let m = tz.cross(&tx).try_normalize(1e-12)?;
        (m.dot(n) > 0.).then_some(m)
    }

    /// The base's normal at (x, z) over `BROAD_CELLS` of its cells either way (central
    /// differences of its height that far apart), in the scene: what the graphs read for the lie
    /// of the ground (`graph::Context::broad_slope`). A nested terrain's base beyond its edge is
    /// the outer's, as its spline's is there.
    fn broad_normal(&self, x: f64, z: f64) -> Vector3<f64> {
        let g = &self.grid;
        let reach = BROAD_CELLS * g.cell;
        let at = |x: f64, z: f64| match &self.outer {
            Some(n) => nested_base(g, &n.outer.grid, x, z).0,
            None => g.smooth(x, z).0,
        };
        let hx = (at(x + reach, z) - at(x - reach, z)) / (2. * reach);
        let hz = (at(x, z + reach) - at(x, z - reach)) / (2. * reach);
        let n = Vector3::new(-hx, 1., -hz).normalize();
        match &self.place {
            Some((_, axes)) => axes * n,
            None => n,
        }
    }

    /// The steepest the broad slope (`broad_normal`) can be anywhere in cell (`ix`, `iz`),
    /// centred at (x, z), degrees: its slope at the centre, plus how far that can change
    /// within half a cell. Each of its differences moves by at most the base's own slope
    /// along and across where its ends are (`smooth_slope_bounds` of the cells there) times
    /// the half cell, over the differences' span.
    fn broad_slope_bound(&self, ix: usize, iz: usize, x: f64, z: f64) -> f64 {
        let g = &self.grid;
        let n = self.broad_normal(x, z);
        let n = match &self.place { Some((_, axes)) => axes.transpose() * n, None => n };
        let (hx, hz) = (-n.x / n.y, -n.z / n.y);
        let k = BROAD_CELLS as isize;
        let near = |a: isize, b: isize| {
            let (i, j) = ((ix as isize + a).clamp(0, g.nx as isize - 1) as usize, (iz as isize + b).clamp(0, g.nz as isize - 1) as usize);
            let (sx, sz) = g.smooth_slope_bounds(i, j);
            sx + sz
        };
        let most = [(k, 0), (-k, 0), (0, k), (0, -k)].iter().map(|&(a, b)| near(a, b)).fold(0., f64::max);
        // (Beyond a nested terrain's edge the outer's base, which is no steeper than its
        // grid's bounds there; its own clamped heights are level, so allow the outer's too.)
        let edge = ix.min(iz).min(g.nx - 1 - ix).min(g.nz - 1 - iz) as isize;
        let most = match &self.outer {
            Some(o) if edge <= k + 2 => {
                let og = &o.outer.grid;
                let (ox, oz) = (((x - og.min.0) / og.cell).floor().clamp(0., og.nx as f64 - 1.) as usize, ((z - og.min.1) / og.cell).floor().clamp(0., og.nz as f64 - 1.) as usize);
                let kk = (BROAD_CELLS * g.cell / og.cell).ceil() as isize + 1;
                let mut m = most;
                for a in -kk..=kk {
                    for b in -kk..=kk {
                        let (i, j) = ((ox as isize + a).clamp(0, og.nx as isize - 1) as usize, (oz as isize + b).clamp(0, og.nz as isize - 1) as usize);
                        let (sx, sz) = og.smooth_slope_bounds(i, j);
                        m = m.max(sx + sz);
                    }
                }
                m
            }
            _ => most,
        };
        let change = most * 0.5 * g.cell / BROAD_CELLS / g.cell;
        (hx.abs() + change).hypot(hz.abs() + change).atan().to_degrees()
    }

    /// How much of the displacement is kept at (x, z): 1, falling smoothly to 0 within
    /// `falloff` of the grid's edges.
    fn fade(&self, x: f64, z: f64) -> f64 {
        if self.falloff <= 0. {
            return 1.;
        }
        let g = &self.grid;
        let (x1, z1) = (g.min.0 + g.nx as f64 * g.cell, g.min.1 + g.nz as f64 * g.cell);
        let inside = (x - g.min.0).min(x1 - x).min(z - g.min.1).min(z1 - z);
        let t = (inside / self.falloff).clamp(0., 1.);
        t * t * (3. - 2. * t)
    }

    /// The level whose filter the grid corner (cx, cz) is evaluated at: the coarsest of the
    /// cells that share it.
    fn corner_level(&self, cx: i64, cz: i64) -> u32 {
        [(cx - 1, cz - 1), (cx, cz - 1), (cx - 1, cz), (cx, cz)].iter()
            .filter_map(|&(i, j)| self.level(i as isize, j as isize)).min().unwrap_or(0)
    }

    fn dice(&self, k: usize, parallel: bool) -> Tile {
        let mut tile = self.dice_at(k, self.levels()[k] as u32, parallel);
        if let Some(level) = self.bump_level(k) {
            tile.map = Arc::new(self.bump_map(k, level, parallel));
            tile.map_n = 1 << level;
        }
        tile
    }

    /// Cell k diced to `level`.
    fn dice_at(&self, k: usize, level: u32, parallel: bool) -> Tile {
        let (ix, iz) = ((k % self.grid.nx) as i64, (k / self.grid.nx) as i64);
        let n = 1usize << level;
        let ni = n as i64;
        let ring = self.ring(k, level, parallel, self.residual().is_some());
        let w = n + 3;
        let at = |i: usize, j: usize| ring[(j + 1) * w + i + 1];
        let mut pos = Vec::with_capacity((n + 1) * (n + 1));
        for j in 0 ..= n {
            for i in 0 ..= n {
                pos.push(at(i, j));
            }
        }
        let nrm = ring_normals(&ring, n);
        // Edges: where the neighbour across is coarser, follow its edge; and evaluate the
        // points on the edge filtered for the coarser of the two.
        // (edge's first vertex as (i, j), step along it, the neighbour's offset)
        let edges: [Edge; 4] =
            [((0, 0), (1, 0), (0, -1)), ((0, n), (1, 0), (0, 1)), ((0, 0), (0, 1), (-1, 0)), ((n, 0), (0, 1), (1, 0))];
        for &((i0, j0), (di, dj), (ox, oz)) in &edges {
            let theirs = self.level(ix as isize + ox, iz as isize + oz).unwrap_or(level);
            let shared = theirs.min(level);
            let m = 1usize << (level - shared);
            let coarse = |c: usize| -> Vector3<f64> {
                // The c-th vertex along this edge at the shared level; at its ends, the corner.
                let (vi, vj) = (i0 + di * c * m, j0 + dj * c * m);
                let (gx, gz) = (ix * ni + vi as i64, iz * ni + vj as i64);
                if (vi == 0 || vi == n) && (vj == 0 || vj == n) {
                    let (cx, cz) = (gx / ni, gz / ni);
                    let lc = self.corner_level(cx, cz);
                    self.point(cx << lc, cz << lc, lc)
                } else {
                    self.point(gx >> (level - shared), gz >> (level - shared), shared)
                }
            };
            let span = n / m;
            let mut prev = coarse(0);
            for c in 0 .. span {
                let next = coarse(c + 1);
                for s in 0 .. m {
                    let along = c * m + s;
                    let p = if s == 0 { prev } else { prev + (next - prev) * (s as f64 / m as f64) };
                    pos[(j0 + dj * along) * (n + 1) + i0 + di * along] = p;
                }
                prev = next;
            }
            pos[(j0 + dj * n) * (n + 1) + i0 + di * n] = prev;
        }
        // The positions as the triangles will be intersected: in the terrain's frame, in f32.
        let origin = Vector3::zeros();
        let pos: Vec<[f32; 3]> = pos.iter().map(|p: &Vector3<f64>| { let d = p - origin; [d.x as f32, d.y as f32, d.z as f32] }).collect();
        // Bounds of blocks of quads, from 2 x 2 up to the whole cell, of those (so exactly).
        let mut boxes: Vec<Vec<[f32; 6]>> = vec![];
        let mut size = 2;
        while size <= n {
            let blocks = n / size;
            let level_boxes = (0 .. blocks * blocks).map(|b| {
                let (bi, bj) = ((b % blocks) * size, (b / blocks) * size);
                let mut b = [f32::INFINITY, f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
                for j in bj ..= bj + size {
                    for i in bi ..= bi + size {
                        let p = pos[j * (n + 1) + i];
                        for a in 0..3 {
                            b[a] = b[a].min(p[a]);
                            b[a + 3] = b[a + 3].max(p[a]);
                        }
                    }
                }
                b
            }).collect();
            boxes.push(level_boxes);
            size *= 2;
        }
        Tile { n, origin, pos, nrm, boxes, map_n: 0, map: Arc::new(vec![]) }
    }

    /// Cell k's vertices at `level`, with a ring of them outside it (for normals): (2^level +
    /// 3) a side, row by row.
    fn ring(&self, k: usize, level: u32, parallel: bool, along: bool) -> Vec<Vector3<f64>> {
        let (ix, iz) = ((k % self.grid.nx) as i64, (k / self.grid.nx) as i64);
        let ni = 1i64 << level;
        let w = (1usize << level) + 3;
        let ring_point = |q: usize| {
            let (i, j) = ((q % w) as i64 - 1, (q / w) as i64 - 1);
            self.point_filtered(ix * ni + i, iz * ni + j, level, along)
        };
        if parallel {
            use rayon::prelude::*;
            (0 .. w * w).into_par_iter().with_min_len(256).map(ring_point).collect()
        } else {
            (0 .. w * w).map(ring_point).collect()
        }
    }

    /// The level of cell k's bump map, if it has one: where it is diced coarser than its
    /// pixels (`Residual::short`) and bumped.
    fn bump_level(&self, k: usize) -> Option<u32> {
        let r = self.residual()?;
        let l = *r.bump_levels.get(k)? as u32;
        (r.short.get(k).copied().unwrap_or(false) && l > self.levels()[k] as u32).then_some(l)
    }

    /// The bump map of cell k at `level`: the normals of its surface diced to that level, at
    /// its vertices, as its tile's own would be (so what full dicing would shade there), 4 bytes
    /// each against a tile's 16 a vertex and its blocks' bounds. Made with the tile, once:
    /// the graph is evaluated where the texels are rather than three times for every hit
    /// (`residual_normal`), and a hit finds its texels from where on its quad it is.
    fn bump_map(&self, k: usize, level: u32, parallel: bool) -> Vec<[i16; 2]> {
        ring_normals(&self.ring(k, level, parallel, false), 1 << level)
    }

    /// What cell k's tile depends on in the view rays meet (`TileKey`).
    fn tile_key(&self, k: usize) -> TileKey {
        let (ix, iz) = ((k % self.grid.nx) as isize, (k / self.grid.nx) as isize);
        let mut key = [255u8; 10];
        for (i, (dx, dz)) in (-1 ..= 1).flat_map(|dz| (-1 ..= 1).map(move |dx| (dx, dz))).enumerate() {
            key[i] = self.level(ix + dx, iz + dz).map_or(255, |l| l as u8);
        }
        key[9] = self.bump_level(k).map_or(255, |l| l as u8);
        key
    }

    fn tile(&self, k: usize) -> TileRef<'_> {
        if self.by_view.is_empty() {
            return TileRef::Kept(self.kept_tile(k));
        }
        // Along a camera path: the tile this view's levels make, shared with every view that
        // makes the same. (The cell's lock is held while it is diced, so it is diced once.)
        let key = self.tile_key(k);
        let mut tiles = self.shared[k].lock().unwrap();
        if let Some((_, t)) = tiles.iter().find(|(key2, _)| *key2 == key) {
            return TileRef::Shared(t.clone());
        }
        let t = Arc::new(self.diced(k));
        tiles.push((key, t.clone()));
        TileRef::Shared(t)
    }

    fn kept_tile(&self, k: usize) -> &Tile {
        self.tiles[k].get_or_init(|| self.diced(k))
    }

    /// Cell k diced for the view rays meet, counted in `DICED`.
    fn diced(&self, k: usize) -> Tile {
        {
            // Asked from outside a thread pool (placing a forest, say), a large cell is diced
            // on a pool shared by every displaced terrain. Not from a render's threads: one
            // waiting there takes up other pixels meanwhile, which may want this same cell (see
            // `geometry::build_apart`), and the render keeps every core busy anyway.
            let start = web_time::Instant::now();
            let tile = if self.levels()[k].max(self.bump_level(k).unwrap_or(0) as u8) >= 5 && rayon::current_thread_index().is_none()
                && let Some(pool) = DICING.get_or_init(|| rayon::ThreadPoolBuilder::new().build().ok()) {
                pool.install(|| self.dice(k, true))
            } else {
                self.dice(k, false)
            };
            use std::sync::atomic::Ordering::Relaxed;
            let [cells, vertices, bytes, maps, nanos] = &DICED;
            nanos.fetch_add(start.elapsed().as_nanos() as u64, Relaxed);
            cells.fetch_add(1, Relaxed);
            vertices.fetch_add(tile.pos.len() as u64, Relaxed);
            bytes.fetch_add(tile.bytes() as u64, Relaxed);
            maps.fetch_add(tile.map.len() as u64 * 4, Relaxed);
            tile
        }
    }

    /// The nearest hit with cell k, between t0 and t1 (multiples of the ray's direction): t, and
    /// the interpolated normal.
    fn intersect_cell(&self, r: &Ray, k: usize, t0: f64, t1: f64, any: bool) -> Option<CellHit> {
        if ROUGHLY.with(Cell::get) {
            return self.intersect_base(r, k, t0, t1).map(|(t, n)| CellHit { t, normal: n, at: None });
        }
        let coarse = COARSELY.load(std::sync::atomic::Ordering::Relaxed);
        let tile = if coarse > 0 && (self.levels()[k] as u32) >= coarse && self.tiles[k].get().is_none() {
            let key = (self as *const DisplacedTerrain as usize, k);
            let kept = COARSE_TILES.lock().unwrap().get(&key).cloned();
            let fresh = kept.unwrap_or_else(|| {
                let t = Arc::new(self.dice_at(k, coarse - 1, false));
                COARSE_TILES.lock().unwrap().insert(key, t.clone());
                t
            });
            TileRef::Shared(fresh)
        } else {
            self.tile(k)
        };
        let n = tile.n;
        let inv = Vector3::new(1. / r.rd.x, 1. / r.rd.y, 1. / r.rd.z);
        let mut best: Option<CellHit> = None;
        let mut far = t1;
        // Only a kept tile's hits say where they are on it: `COARSELY`'s are passing.
        let kept = std::ptr::eq(&*tile as *const Tile, self.tiles[k].get().map_or(std::ptr::null(), |t| t as *const Tile));
        let quad = |i: usize, j: usize, far: f64| -> Option<CellHit> {
            let v = |a: usize, b: usize| b * (n + 1) + a;
            let (a, b, c, d) = (v(i, j), v(i + 1, j), v(i, j + 1), v(i + 1, j + 1));
            let mut hit: Option<CellHit> = None;
            for (lower, [p, q, s]) in [(true, [a, b, c]), (false, [d, c, b])] {
                if let Some((t, u, w)) = intersect_triangle(r, tile.pos(p), tile.pos(q), tile.pos(s))
                    && t >= t0 && t <= far && hit.as_ref().is_none_or(|h| t < h.t) {
                    let m = tile.normal(p) * (1. - u - w) + tile.normal(q) * u + tile.normal(s) * w;
                    // Where on the cell (0 to 1 each way) the hit is: its quad's grid corners
                    // interpolated as the triangle's are.
                    let (fi, fj) = if lower { (i as f64 + u, j as f64 + w) } else { ((i + 1) as f64 - u, (j + 1) as f64 - w) };
                    hit = Some(CellHit { t, normal: if m.norm() > 0. { m.normalize() } else { Vector3::y() },
                        at: kept.then(|| (fi / n as f64, fj / n as f64, n)) });
                }
            }
            hit
        };
        if tile.boxes.is_empty() {
            return quad(0, 0, far);
        }
        // Descend the quadtree, nearest block first: (depth in `boxes`, block x, block z).
        let top = tile.boxes.len() - 1;
        // On the stack, not the heap: allocated afresh for every cell a ray met, the stack was a
        // third of a finely diced terrain's render in the allocator. Each level down pushes at
        // most four, and a tile is at most `MAX_TILE_LEVEL` levels deep.
        assert!(top < MAX_TILE_LEVEL, "a tile {} levels deep", top + 1);
        // (Uninitialised, as `bvh::Bvh`'s: only entries below `size`, all written, are read.)
        let mut stack = [std::mem::MaybeUninit::<(usize, usize, usize, f64)>::uninit(); 4 * MAX_TILE_LEVEL + 1];
        // Each block's box is tested as it is pushed; popped, it need only still start before
        // the nearest hit so far (its exit is past its entry, which is past t0).
        let Some(entry) = slab(&tile.block(top, 0), &r.ro, &inv, t0, far) else { return None };
        stack[0].write((top, 0, 0, entry));
        let mut size = 1;
        while size > 0 {
            size -= 1;
            // SAFETY: stack[size] was written when size last rose past it.
            let (depth, bi, bj, entry) = unsafe { stack[size].assume_init() };
            if entry > far { continue }
            if depth == 0 {
                for (i, j) in [(2 * bi, 2 * bj), (2 * bi + 1, 2 * bj), (2 * bi, 2 * bj + 1), (2 * bi + 1, 2 * bj + 1)] {
                    if let Some(h) = quad(i, j, far) {
                        far = h.t;
                        best = Some(h);
                        if any { return best }
                    }
                }
                continue;
            }
            let child_blocks = n >> depth;
            let mut children: [(usize, usize, f64); 4] = [(0, 0, 0.); 4];
            let mut count = 0;
            for (ci, cj) in [(2 * bi, 2 * bj), (2 * bi + 1, 2 * bj), (2 * bi, 2 * bj + 1), (2 * bi + 1, 2 * bj + 1)] {
                if let Some(e) = slab(&tile.block(depth - 1, cj * child_blocks + ci), &r.ro, &inv, t0, far) {
                    children[count] = (ci, cj, e);
                    count += 1;
                }
            }
            let children = &mut children[.. count];
            // Farthest pushed first, so the nearest is visited next.
            children.sort_by(|a, b| b.2.total_cmp(&a.2));
            for &(ci, cj, e) in children.iter() {
                stack[size].write((depth - 1, ci, cj, e));
                size += 1;
            }
        }
        best
    }

    /// Where a ray hit cell k's diced surface and the base it was displaced from there (see
    /// `CellHit`): the bump map's normal if the cell has one, and the base point given to
    /// `base_under`, which shading asks for, rather than searched for.
    fn shade_hit(&self, k: usize, x: &mut RawIntersection, at: Option<OnCell>) {
        let Some((u, v, n)) = at else {
            if self.residual().is_some() && let Some(m) = self.residual_normal(&x.point, k, &x.normal) {
                x.normal = m;
            }
            return;
        };
        let g = &self.grid;
        let (ix, iz) = ((k % g.nx) as f64, (k / g.nx) as f64);
        let found = Some((g.min.0 + (ix + u) * g.cell, g.min.1 + (iz + v) * g.cell, g.cell / n as f64));
        let p = x.point;
        LAST_BASE.with(|c| c.set(Some(((self.id, k, [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()]), found))));
        if self.residual().is_none() {
            return;
        }
        match self.tiles[k].get().and_then(|t| t.bumped(u, v)) {
            Some(m) => if m.dot(&x.normal) > 0. { x.normal = m },
            // (A cell bumped without a map: none is made beyond `MAX_BUMP_LEVEL`.)
            None => if let Some(m) = self.residual_normal(&p, k, &x.normal) { x.normal = m },
        }
    }

    /// The nearest hit with cell k's two flat triangles through its heightmap's corners.
    fn intersect_base(&self, r: &Ray, k: usize, t0: f64, t1: f64) -> Option<(f64, Vector3<f64>)> {
        let g = &self.grid;
        let (ix, iz) = ((k % g.nx) as isize, (k / g.nx) as isize);
        let corner = |a: isize, b: isize| Vector3::new(
            g.min.0 + (ix + a) as f64 * g.cell, g.corner_clamped(ix + a, iz + b), g.min.1 + (iz + b) as f64 * g.cell);
        let (a, b, c, d) = (corner(0, 0), corner(1, 0), corner(0, 1), corner(1, 1));
        let mut best: Option<(f64, Vector3<f64>)> = None;
        for [p, q, s] in [[a, b, c], [d, c, b]] {
            if let Some((t, _, _)) = intersect_triangle(r, p, q, s)
                && t >= t0 && t <= t1 && best.is_none_or(|(bt, _)| t < bt) {
                let n = (s - p).cross(&(q - p));
                best = Some((t, if n.y < 0. { -n } else { n }.normalize()));
            }
        }
        best
    }

    /// Where on the base the point `p`, on cell k's diced surface, was displaced from: found on
    /// the quad of the cell's tile nearest it, as the grid position its corners were displaced
    /// from, interpolated there; with the spacing of the tile's vertices.
    fn base_under(&self, p: &Vector3<f64>, k: usize) -> Option<(f64, f64, f64)> {
        let key = (self.id, k, [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()]);
        if let Some((last, found)) = LAST_BASE.with(Cell::get) && last == key {
            return found;
        }
        let found = self.search_base(p, k);
        // (Only once the cell's tile is kept: until then there is none to have searched.)
        if self.tiles.get(k).is_some_and(|t| t.get().is_some()) {
            LAST_BASE.with(|c| c.set(Some((key, found))));
        }
        found
    }

    /// `base_under`, searched.
    fn search_base(&self, p: &Vector3<f64>, k: usize) -> Option<(f64, f64, f64)> {
        let g = &self.grid;
        let tile = self.tiles.get(k)?.get()?;
        let n = tile.n;
        let (ix, iz) = ((k % g.nx) as f64, (k / g.nx) as f64);
        let tol = 1e-6 * (1. + p.abs().max());
        let contains = |b: &BBox| (0 .. 3).all(|a| p[a] >= b.min[a] - tol && p[a] <= b.max[a] + tol);
        // Quads whose blocks hold p, down the quadtree.
        let mut quads: Vec<(usize, usize)> = vec![];
        if tile.boxes.is_empty() {
            quads.push((0, 0));
        } else {
            let mut stack = vec![(tile.boxes.len() - 1, 0usize, 0usize)];
            while let Some((depth, bi, bj)) = stack.pop() {
                let blocks = n >> (depth + 1);
                if !contains(&tile.block(depth, bj * blocks + bi)) { continue }
                for (ci, cj) in [(2 * bi, 2 * bj), (2 * bi + 1, 2 * bj), (2 * bi, 2 * bj + 1), (2 * bi + 1, 2 * bj + 1)] {
                    if depth == 0 { quads.push((ci, cj)) } else { stack.push((depth - 1, ci, cj)) }
                }
            }
        }
        // The nearest point on their triangles to p, and its grid coordinates in the cell.
        let mut best: Option<(f64, (f64, f64))> = None;
        for (i, j) in quads {
            for tri in [[(i, j), (i + 1, j), (i, j + 1)], [(i + 1, j + 1), (i, j + 1), (i + 1, j)]] {
                let at = |(a, b): (usize, usize)| tile.pos(b * (n + 1) + a);
                let (a, e1, e2) = (at(tri[0]), at(tri[1]) - at(tri[0]), at(tri[2]) - at(tri[0]));
                let (d11, d12, d22) = (e1.dot(&e1), e1.dot(&e2), e2.dot(&e2));
                let det = d11 * d22 - d12 * d12;
                if det <= 0. { continue }
                let v = p - a;
                let (v1, v2) = (v.dot(&e1), v.dot(&e2));
                let u = ((d22 * v1 - d12 * v2) / det).clamp(0., 1.);
                let w = ((d11 * v2 - d12 * v1) / det).clamp(0., 1. - u);
                let dist = (a + e1 * u + e2 * w - p).norm();
                if best.is_none_or(|b| dist < b.0) {
                    let grid_at = |(a, b): (usize, usize)| (a as f64, b as f64);
                    let (a, b, c) = (grid_at(tri[0]), grid_at(tri[1]), grid_at(tri[2]));
                    best = Some((dist, (a.0 + (b.0 - a.0) * u + (c.0 - a.0) * w, a.1 + (b.1 - a.1) * u + (c.1 - a.1) * w)));
                }
            }
        }
        let (dist, (fi, fj)) = best?;
        // Not on this cell (a `face` some wrapper set): no answer rather than a wrong one.
        if dist > 1e-3 * g.cell / n as f64 + tol {
            return None;
        }
        Some((g.min.0 + (ix + fi / n as f64) * g.cell, g.min.1 + (iz + fj / n as f64) * g.cell, g.cell / n as f64))
    }

    /// Where the point `p`, on cell k's diced surface, was displaced from (see
    /// `Geometry::undisplaced`): found on the quad of the cell's tile nearest it, as the grid
    /// position its corners were displaced from, interpolated there.
    fn undisplaced_in(&self, p: &Vector3<f64>, k: usize) -> Option<crate::shapes::geometry::Undisplaced> {
        let g = &self.grid;
        let (x, z, spacing) = self.base_under(p, k)?;
        let (y, hx, hz) = g.smooth(x, z);
        // Where the relief diced away is bumped back, shading reads the graph as finely as the
        // bumps show it, so masks and colours follow them.
        let filter = self.fine_filter(p, k).map_or(spacing, |f| f.min(spacing));
        Some(crate::shapes::geometry::Undisplaced {
            point: Vector3::new(x, y, z),
            normal: Vector3::new(-hx, 1., -hz).normalize(),
            filter,
        })
    }

    /// The nearest hit in [min, max) (world distances).
    fn nearest(&self, r: &Ray, min: f64, max: f64) -> Option<RawIntersection> {
        let len = r.rd.norm();
        let last: Cell<Option<(usize, f64, Option<OnCell>)>> = Cell::new(None);
        self.bvh.nearest(r, min, max, |i, best| {
            let k = self.cells[i] as usize;
            let inv = Vector3::new(1. / r.rd.x, 1. / r.rd.y, 1. / r.rd.z);
            let (t0, t1) = (min / len, best / len);
            slab(&self.cell_bounds[k], &r.ro, &inv, t0, t1)?;
            self.intersect_cell(r, k, t0, t1, false).map(|h| {
                let dist = h.t * len;
                last.set(Some((k, dist, h.at)));
                RawIntersection { dist, point: r.ro + r.rd * h.t, normal: h.normal, face: k as u32, part: 0 }
            })
        }).map(|(_, mut x)| {
            // Only the nearest hit is bumped: the cells' candidates before it needn't be. (Where
            // on its cell it is was kept with the last candidate, which it nearly always is.)
            if !ROUGHLY.with(Cell::get) {
                let at = last.get().filter(|&(k, d, _)| k == x.face as usize && d == x.dist).and_then(|(_, _, at)| at);
                self.shade_hit(x.face as usize, &mut x, at);
            }
            x
        })
    }
}

impl Geometry for DisplacedTerrain {
    fn intersects(&self, r: &Ray) -> Option<RawIntersection> {
        self.nearest(r, 0., f64::INFINITY)
    }

    fn intersects_beyond(&self, r: &Ray, min: f64) -> Option<RawIntersection> {
        self.nearest(r, min, f64::INFINITY)
    }

    fn intersects_range(&self, r: &Ray, min: f64, max: f64) -> Option<RawIntersection> {
        self.nearest(r, min, max)
    }

    /// How much coarser than its finest (`min_spacing`) the cell hit is diced for the view
    /// shown (`lod::show_view`), in halvings of its vertex spacing: comparable between nested
    /// patches, whose cells differ in size.
    fn level_of_detail(&self, r: &Ray, min: f64, max: f64) -> Option<usize> {
        let k = self.nearest(r, min, max)?.face as usize;
        let finest = self.choice.as_ref().map_or(0., |c| c.min_spacing);
        let spacing = self.grid.cell * 0.5f64.powi(self.levels()[k] as i32);
        Some(if finest > 0. { (spacing / finest).log2().round().max(0.) as usize } else { 0 })
    }

    fn occludes(&self, r: &Ray, min: f64, max: f64) -> bool {
        let len = r.rd.norm();
        let inv = Vector3::new(1. / r.rd.x, 1. / r.rd.y, 1. / r.rd.z);
        let (t0, t1) = (min / len, max / len);
        self.bvh.any_hit(r, min, max, |i| {
            let k = self.cells[i] as usize;
            slab(&self.cell_bounds[k], &r.ro, &inv, t0, t1).is_some()
                && self.intersect_cell(r, k, t0, t1, true).is_some_and(|h| h.t < t1)
        })
    }

    fn bounds(&self) -> BBox {
        self.bounds
    }

    fn undisplaced(&self, p: &Vector3<f64>, face: u32) -> Option<crate::shapes::geometry::Undisplaced> {
        self.undisplaced_in(p, face as usize)
    }

    /// Cell `face`'s bump map (`Tile::map`), if it is bumped: its tile's, diced for it.
    fn bump_map(&self, face: u32) -> Option<crate::shapes::geometry::BumpMap> {
        let k = face as usize;
        self.bump_level(k)?;
        let tile = self.tile(k);
        (tile.map_n > 0).then(|| crate::shapes::geometry::BumpMap { n: tile.map_n, texels: tile.map.clone(), to_world: Matrix3::identity() })
    }

    fn primitives(&self) -> u64 {
        (self.cells.len() * 2) as u64
    }

    fn flatten(&self) -> Option<Vec<crate::wavefront::flat::Prim>> {
        Some(self.flatten_faces()?.into_iter().map(|(p, _)| p).collect())
    }

    /// Every cell diced, as it would be once a ray met it (to its level for the camera, coarser
    /// out of its view), as triangles with the dicing's normals: for the kernels, which can't
    /// dice as they go. Each triangle's face is its cell, as a hit's is, so `undisplaced` finds
    /// its tile, which stays diced. Only within `FLATTEN_TRIANGLES`: a terrain the camera sees
    /// up close, diced finely where it looks, can come to hundreds of millions of triangles
    /// over all its cells (`displaced-terrain.json`: 200 million), of which rays meet a few.
    fn flatten_faces(&self) -> Option<Vec<(crate::wavefront::flat::Prim, u32)>> {
        self.flatten_within(FLATTEN_TRIANGLES)
    }
}

/// The most triangles a displaced terrain flattens to (`flatten_faces`); beyond them it stays
/// its own code's to intersect, diced as rays meet it. A landscape's patches about a camera
/// near the ground come to some 3 million (`terrain-alpine`: 5.3 million primitives in all, at
/// a peak of 6.9 GB on the GPU).
pub const FLATTEN_TRIANGLES: u64 = 6_000_000;

impl DisplacedTerrain {
    /// The triangles it would dice to, over every cell.
    pub fn diced_triangles(&self) -> u64 {
        self.cells.iter().map(|&k| 2u64 << (2 * self.levels()[k as usize] as u64)).sum()
    }

    /// `flatten_faces`, if within `budget` triangles.
    fn flatten_within(&self, budget: u64) -> Option<Vec<(crate::wavefront::flat::Prim, u32)>> {
        use rayon::prelude::*;
        // Its bump maps count too, a texel at 4 bytes against a triangle's 128 in the kernels.
        // (`RAYS_DISPLACED_LAZY=1`: never, so a terrain is diced as rays meet it whatever its
        // size, for comparisons.)
        let texels: u64 = self.cells.iter().filter_map(|&k| self.bump_level(k as usize)).map(|l| ((1u64 << l) + 1).pow(2)).sum();
        if self.diced_triangles() + texels / 32 > budget || std::env::var_os("RAYS_DISPLACED_LAZY").is_some_and(|v| v != "0") {
            return None;
        }
        let triangles = |k: usize| -> Vec<(crate::wavefront::flat::Prim, u32)> {
            let tile = self.tile(k);
            let n = tile.n;
            let at = |i: usize, j: usize| j * (n + 1) + i;
            let normal = |x: usize| tile.normal(x);
            let mut out = Vec::with_capacity(2 * n * n);
            for j in 0 .. n {
                for i in 0 .. n {
                    let (a, b, c, d) = (at(i, j), at(i + 1, j), at(i, j + 1), at(i + 1, j + 1));
                    // Wound so the geometric normal points up the base's normal, as the
                    // dicing's do: (c - a) x (b - a) with x and z increasing along b and c.
                    let uv = |x: usize| [(x % (n + 1)) as f32 / n as f32, (x / (n + 1)) as f32 / n as f32];
                    for [p, q, s] in [[a, c, b], [d, b, c]] {
                        let (v, nrm) = ([tile.pos(p), tile.pos(q), tile.pos(s)], [normal(p), normal(q), normal(s)]);
                        // Bumped where diced coarser than its pixels, by the cell's map
                        // (`bump_map`, found by the flattening from the face).
                        out.push((if tile.map_n > 0 {
                            crate::wavefront::flat::Prim::Bumped { v, n: nrm.map(|n| [n.x as f32, n.y as f32, n.z as f32]), uv: [uv(p), uv(q), uv(s)], map: crate::wavefront::flat::NO_BUMP_MAP }
                        } else {
                            crate::wavefront::flat::Prim::Triangle { v, n: Some(nrm) }
                        }, k as u32));
                    }
                }
            }
            out
        };
        Some(self.cells.par_iter().map(|&k| triangles(k as usize)).flatten().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn grid(n: usize, size: f64) -> Arc<HeightGrid> {
        let heights = (0 .. (n + 1) * (n + 1)).map(|k| {
            let (i, j) = ((k % (n + 1)) as f64, (k / (n + 1)) as f64);
            0.3 * (i * 0.7).sin() + 0.2 * (j * 0.5).cos()
        }).collect();
        Arc::new(HeightGrid::from_heights((-size / 2., -size / 2.), size / n as f64, n, n, heights))
    }

    fn terrain(g: Value, detail: Detail) -> DisplacedTerrain {
        DisplacedTerrain::new(grid(8, 8.), Graph::parse(&g).unwrap(), false, &detail).unwrap()
    }

    /// With a falloff, the edges lie on the undisplaced base (to meet a grid around them), and
    /// the displaced surface stays within its cells' bounds, whose range now reaches 0.
    #[test]
    fn test_placed_graphs_read_the_scene_and_fields() {
        struct East;
        impl crate::graph::Fields for East {
            fn field(&self, _: crate::graph::Field, p: &Vector3<f64>) -> Option<f64> { Some(p.x) }
        }
        let rise = |g: &DisplacedTerrain, x: f64, z: f64| g.intersects(&Ray { ro: Vector3::new(x, 50., z), rd: -Vector3::y() }).unwrap().point.y;
        let flat = || Arc::new(HeightGrid::from_heights((-4., -4.), 1., 8, 8, vec![0.; 81]));
        let detail = Detail { level: 2, ..Detail::default() };
        // Displaced by the scene's x, a hundred metres east of where the terrain thinks it is.
        let graph = || Graph::parse(&serde_json::json!({"node": "expr", "expr": "0.01 * x", "range": [-10, 10]})).unwrap();
        let here = DisplacedTerrain::new(flat(), graph(), true, &detail).unwrap();
        let there = DisplacedTerrain::new(flat(), graph(), true, &detail).unwrap()
            .placed(Vector3::new(100., 0., 0.), Matrix3::identity());
        // (To within the diced positions' single precision, `Tile`.)
        assert!((rise(&here, 1.5, 0.5) - 0.015).abs() < 1e-6);
        assert!((rise(&there, 1.5, 0.5) - 1.015).abs() < 1e-6);
        // A field, read at the scene's points too.
        let sediment = || Graph::parse(&serde_json::json!({"node": "field", "field": "sediment", "from": 0, "to": 200})).unwrap();
        let unread = DisplacedTerrain::new(flat(), sediment(), true, &detail).unwrap();
        assert!(rise(&unread, 1.5, 0.5).abs() < 1e-6);
        let read = DisplacedTerrain::new(flat(), sediment(), true, &detail).unwrap()
            .placed(Vector3::new(100., 0., 0.), Matrix3::identity())
            .with_fields(Arc::new(East));
        assert!((rise(&read, 1.5, 0.5) - crate::procedural::nubis_clouds::smoothstep(0., 200., 101.5)).abs() < 1e-6);
    }

    /// A terrain whose relief comes from its fields (a landscape's) has its levels chosen by
    /// parallax again once it has them: built, it sees none and dices coarsely.
    #[test]
    fn test_parallax_is_chosen_again_with_the_fields() {
        struct Rough;
        impl crate::graph::Fields for Rough {
            fn field(&self, _: crate::graph::Field, _: &Vector3<f64>) -> Option<f64> { Some(2.) }
        }
        let flat = || Arc::new(HeightGrid::from_heights((-4., -4.), 1., 8, 8, vec![0.; 81]));
        let graph = || Graph::parse(&json!({"node": "multiply", "inputs": [
            {"node": "fractal", "scale": 0.5, "smallest": 0.01, "amplitude": 0.05},
            {"node": "field", "field": "sediment", "from": 0, "to": 1}]})).unwrap();
        // Seen along the ground, where relief shows most.
        let eye = Vector3::new(-5.5, 0.05, 0.5);
        let detail = |parallax| Detail { eye: Some((eye, 0.002)), max_level: 10, parallax, ..Default::default() };
        let centre = 4 * 8 + 4;
        // The same relief without the field, its levels chosen when built.
        let plain = Graph::parse(&json!({"node": "fractal", "scale": 0.5, "smallest": 0.01, "amplitude": 0.05})).unwrap();
        let known = DisplacedTerrain::new(flat(), plain, false, &detail(Some(0.5))).unwrap();
        let built = DisplacedTerrain::new(flat(), graph(), false, &detail(Some(0.5))).unwrap().with_fields(Arc::new(Rough));
        assert_eq!(built.levels[centre], 0);
        assert!(known.levels[centre] > 0);
        let chosen = built.with_parallax(0.5, None);
        assert_eq!(chosen.levels, known.levels);
    }

    #[test]
    fn test_roughly_is_undone_by_a_panic() {
        let seen = std::panic::catch_unwind(|| roughly(|| -> () { panic!("in a guess") }));
        assert!(seen.is_err());
        assert!(!ROUGHLY.with(|r| r.get()));
        assert!(roughly(|| ROUGHLY.with(|r| r.get())));
    }

    #[test]
    fn test_falloff_meets_the_base_at_the_edges() {
        // Displaced only upwards, so the bounds must widen to reach 0.
        let g = json!({"node": "fractal", "style": "ridged", "scale": 2, "smallest": 0.1, "amplitude": 0.4});
        let t = DisplacedTerrain::with_lift(grid(8, 8.), Graph::parse(&g).unwrap(), false, None, 1.5,
            &Detail { level: 3, ..Default::default() }).unwrap();
        assert!(t.range.0 <= 0.);
        let level = 3;
        let n = 8 << level;
        for q in 0 ..= n {
            for (gx, gz) in [(q, 0), (q, n), (0, q), (n, q)] {
                let p = t.point(gx, gz, level as u32);
                let (y, _, _) = t.grid.smooth(p.x, p.z);
                assert!((p.y - y).abs() < 1e-12, "edge vertex ({}, {}) displaced", gx, gz);
            }
        }
        // Inside, more than the falloff from the edges, it is displaced as without one.
        let plain = terrain(g, Detail { level: 3, ..Default::default() });
        assert_eq!(t.point(n / 2, n / 2, 3), plain.point(n / 2, n / 2, 3));
        for k in 0 .. 64 {
            let b = t.cell_bounds[k];
            let tile = t.dice(k, false);
            for p in (0 .. tile.pos.len()).map(|i| tile.pos(i)) {
                assert!((0 .. 3).all(|a| p[a] >= b.min[a] && p[a] <= b.max[a]), "cell {}: {:?} outside {:?}", k, p, b);
            }
        }
    }

    /// A hit's undisplaced point is where the surface there was displaced from: straight
    /// below it for vertical displacement; along the base's normal otherwise, displacing it
    /// again lands on the hit (to within the quads' flatness).
    #[test]
    fn test_undisplaced_finds_where_hits_came_from() {
        let g = json!({"node": "fractal", "scale": 3, "smallest": 0.5, "amplitude": 0.3});
        for vertical in [true, false] {
            let t = DisplacedTerrain::new(grid(8, 8.), Graph::parse(&g).unwrap(), vertical, &Detail { level: 6, min_spacing: Some(0.01), ..Default::default() }).unwrap();
            let mut rng = crate::geometry::Pcg32::new(3, 9);
            let mut found = 0;
            for _ in 0 .. 500 {
                let ro = Vector3::new(rng.next_f64() * 7. - 3.5, 5., rng.next_f64() * 7. - 3.5);
                let rd = Vector3::new(rng.next_f64() - 0.5, -2., rng.next_f64() - 0.5);
                let Some(hit) = t.intersects(&Ray { ro, rd }) else { continue };
                let u = t.undisplaced(&hit.point, hit.face).expect("a hit's cell knows where it came from");
                let d = t.graph.eval(&Context::new(u.point, u.normal, 0.));
                let back = u.point + if vertical { Vector3::y() } else { u.normal } * d;
                assert!((back - hit.point).norm() < 2e-3, "{:?} back at {:?}, hit {:?}", vertical, back, hit.point);
                if vertical {
                    assert!((u.point.x - hit.point.x).abs() < 1e-9 && (u.point.z - hit.point.z).abs() < 1e-9);
                }
                found += 1;
            }
            assert!(found > 400);
            // A point on no cell's surface has no answer.
            assert!(t.undisplaced(&Vector3::new(0., 50., 0.), 0).is_none());
        }
    }

    #[test]
    fn test_flattened_cells_are_the_diced_surface() {
        // The triangles a terrain flattens to (for the kernels) are hit where the terrain is,
        // facing up, each numbered by its cell, whose tile `undisplaced` then reads.
        let g = json!({"node": "fractal", "scale": 3, "smallest": 0.5, "amplitude": 0.3});
        let t = DisplacedTerrain::new(grid(8, 8.), Graph::parse(&g).unwrap(), false, &Detail { level: 4, min_spacing: Some(0.05), ..Default::default() }).unwrap();
        // Counted before dicing, so a terrain too fine to hold whole (`FLATTEN_TRIANGLES`) isn't
        // diced to find out.
        assert!(t.flatten_within(t.diced_triangles() - 1).is_none());
        assert!(t.tiles.iter().all(|tile| tile.get().is_none()));
        let prims = t.flatten_faces().unwrap();
        let diced: usize = t.cells.iter().map(|&k| 2 * t.tile(k as usize).n.pow(2)).sum();
        assert_eq!((prims.len(), prims.len() as u64), (diced, t.diced_triangles()));
        let mut rng = crate::geometry::Pcg32::new(5, 2);
        let mut tested = 0;
        for _ in 0 .. 300 {
            let ro = Vector3::new(rng.next_f64() * 7. - 3.5, 5., rng.next_f64() * 7. - 3.5);
            let r = Ray { ro, rd: Vector3::new(rng.next_f64() - 0.5, -2., rng.next_f64() - 0.5) };
            let Some(hit) = t.intersects(&r) else { continue };
            // The nearest of the triangles, by brute force.
            let nearest = prims.iter().filter_map(|(p, face)| match p {
                crate::wavefront::flat::Prim::Triangle { v, .. } | crate::wavefront::flat::Prim::Bumped { v, .. } => intersect_triangle(&r, v[0], v[1], v[2]).map(|(d, _, _)| (d, *face, (v[1] - v[0]).cross(&(v[2] - v[0])).y)),
                _ => None,
            }).filter(|x| x.0 > 0.).min_by(|a, b| a.0.total_cmp(&b.0)).expect("the triangles are hit where the terrain is");
            assert!((nearest.0 * r.rd.norm() - hit.dist).abs() < 1e-9, "{} against {}", nearest.0 * r.rd.norm(), hit.dist);
            assert_eq!(nearest.1, hit.face);
            assert!(nearest.2 > 0., "wound to face up: the geometric normal, (v1 - v0) x (v2 - v0), along +y");
            assert!(t.undisplaced(&hit.point, nearest.1).is_some());
            tested += 1;
        }
        assert!(tested > 200, "{} rays hit", tested);
    }

    /// With no displacement, rays straight down land on the smooth base surface.
    #[test]
    fn test_zero_displacement_follows_the_base() {
        let t = terrain(json!(0), Detail { level: 5, ..Default::default() });
        let mut rng = crate::geometry::Pcg32::new(3, 1);
        for _ in 0 .. 200 {
            let (x, z) = (rng.next_f64() * 7. - 3.5, rng.next_f64() * 7. - 3.5);
            let hit = t.intersects(&Ray { ro: Vector3::new(x, 10., z), rd: -Vector3::y() }).expect("hit");
            let (h, _, _) = t.grid.smooth(x, z);
            assert!((hit.point.y - h).abs() < 2e-3, "({}, {}): {} vs {}", x, z, hit.point.y, h);
            assert!(hit.normal.y > 0.5);
        }
    }

    /// The surface is watertight where cells of different levels meet: rays aimed at the seams
    /// from all around never slip through.
    #[test]
    fn test_no_cracks_between_levels() {
        let g = json!({"node": "fractal", "scale": 1.5, "smallest": 0.01, "amplitude": 0.3});
        // A camera close to one corner: levels fall away from it.
        let detail = Detail { eye: Some((Vector3::new(-4., 1., -4.), 0.004)), max_level: 7, ..Default::default() };
        let t = terrain(g, detail);
        let (lo, hi) = (*t.levels.iter().min().unwrap(), *t.levels.iter().max().unwrap());
        assert!(hi > lo + 1, "levels {} to {}", lo, hi);
        let mut rng = crate::geometry::Pcg32::new(9, 4);
        let mut misses = 0;
        for _ in 0 .. 20000 {
            // Aim at a point on a cell boundary, from above at a random slant.
            let along = rng.next_f64() * 5. - 2.5;
            let line = -2. + (rng.next_f64() * 5.).floor();
            let (x, z) = if rng.next_f64() < 0.5 { (line, along) } else { (along, line) };
            // Through the seam to a point just below the whole surface, steeply enough to
            // cross the surface within the grid: it must hit.
            let dir = Vector3::new(0.6 * (rng.next_f64() - 0.5), -1., 0.6 * (rng.next_f64() - 0.5)).normalize();
            let r = Ray { ro: Vector3::new(x, -1.2, z) - dir * 20., rd: dir };
            if t.intersects(&r).is_none() { misses += 1 }
        }
        assert_eq!(misses, 0);
    }


    /// Shadow rays agree with the nearest hit.
    #[test]
    fn test_occlusion_agrees_with_intersection() {
        let g = json!({"node": "fractal", "style": "ridged", "scale": 2, "smallest": 0.05, "amplitude": 0.4});
        let t = terrain(g, Detail { level: 4, ..Default::default() });
        let mut rng = crate::geometry::Pcg32::new(1, 7);
        for _ in 0 .. 3000 {
            let ro = Vector3::new(rng.next_f64() * 8. - 4., rng.next_f64() * 2. - 0.5, rng.next_f64() * 8. - 4.);
            let rd = Vector3::new(rng.next_f64() - 0.5, rng.next_f64() - 0.5, rng.next_f64() - 0.5);
            let r = Ray { ro, rd };
            let max = 3.;
            let hit = t.intersects_range(&r, 1e-6, max);
            assert_eq!(hit.is_some(), t.occludes(&r, 1e-6, max), "{:?}", r);
        }
    }

    /// Every diced vertex lies within its cell's bounds, which are found before dicing, also
    /// on steep ground where the normal tilts the displacement sideways.
    #[test]
    fn test_diced_cells_stay_within_their_bounds() {
        let n = 8;
        let heights = (0 .. (n + 1) * (n + 1)).map(|k| {
            let (i, j) = ((k % (n + 1)) as f64, (k / (n + 1)) as f64);
            // A cliff across the middle, and rolling ground.
            6. / (1. + (-(i - 4.) * 3.).exp()) + 0.3 * (j * 0.9).sin()
        }).collect();
        let grid = Arc::new(HeightGrid::from_heights((-4., -4.), 1., n, n, heights));
        let g = json!({"node": "add", "inputs": [
            {"node": "fractal", "style": "ridged", "scale": 2, "smallest": 0.05, "amplitude": 0.8},
            {"node": "fractal", "scale": 1, "smallest": 0.05, "amplitude": -0.5, "seed": 3}]});
        let t = DisplacedTerrain::new(grid, Graph::parse(&g).unwrap(), false, &Detail { level: 5, ..Default::default() }).unwrap();
        let mut sideways = 0f64;
        for k in 0 .. n * n {
            let b = t.cell_bounds[k];
            let x0 = t.grid.min.0 + (k % n) as f64;
            sideways = sideways.max(x0 - b.min.x);
            let tile = t.dice(k, false);
            for p in (0 .. tile.pos.len()).map(|i| tile.pos(i)) {
                assert!((0 .. 3).all(|a| p[a] >= b.min[a] && p[a] <= b.max[a]), "cell {}: {:?} outside {:?}", k, p, b);
            }
        }
        // On the cliff the bounds reach sideways; on the flat they'd be as wide as the
        // displacement's reach without the slopes.
        assert!(sideways > 0.3, "{}", sideways);
        let flat = t.cell_bounds[0];
        assert!(flat.max.x - flat.min.x < 1. + 0.8, "{:?}", flat);
    }

    /// Sand on the west, bare granite on the east, rising into a cliff between.
    struct SandAndGranite;

    impl crate::graph::Fields for SandAndGranite {
        fn field(&self, f: crate::graph::Field, p: &Vector3<f64>) -> Option<f64> {
            use crate::graph::Field;
            use crate::terrain::geology::Rock;
            let sandy = p.x < 0.;
            Some(match f {
                Field::Sediment => if sandy { 10. } else { 0. },
                Field::Sand => if sandy { 10. } else { 0. },
                Field::Rock => if sandy { 0. } else { Rock::Granite.index() as f64 },
                Field::Hardness => if sandy { 0. } else { -Rock::Granite.scores().0 },
                _ => 0.,
            })
        }
    }

    /// The landscape's own detail bounds each cell by the ground there: thinly on sand, more
    /// on rock, and every diced vertex stays within its cell's bounds.
    #[test]
    fn test_tightened_cells_hold_the_ground_detail() {
        let n = 8;
        let heights = (0 .. (n + 1) * (n + 1)).map(|k| {
            let i = (k % (n + 1)) as f64;
            6. / (1. + (-(i - 6.) * 2.).exp())
        }).collect();
        let grid = Arc::new(HeightGrid::from_heights((-4., -4.), 1., n, n, heights));
        let g = Graph::parse(&json!({"node": "ground", "seed": 2})).unwrap();
        let t = DisplacedTerrain::new(grid, g, false, &Detail { level: 5, ..Default::default() }).unwrap()
            .with_fields(Arc::new(SandAndGranite)).tighten();
        let height = |k: usize| t.cell_bounds[k].max.y - t.cell_bounds[k].min.y;
        // A sand cell's bounds are a fraction of the ±4 m reach; a granite cell's aren't. (This
        // sand cell is within the base's broad slope of the cliff, which the ground reads.)
        assert!(height(2 * n + 1) < 2., "sand {}", height(2 * n + 1));
        assert!(height(2 * n + 6) > 3., "granite {}", height(2 * n + 6));
        for k in 0 .. n * n {
            let b = t.cell_bounds[k];
            let tile = t.dice(k, false);
            for p in (0 .. tile.pos.len()).map(|i| tile.pos(i)) {
                assert!((0 .. 3).all(|a| p[a] >= b.min[a] && p[a] <= b.max[a]), "cell {}: {:?} outside {:?}", k, p, b);
            }
        }
    }

    /// Bare shale everywhere, in a desert (so bare however gentle the slope).
    struct BareShale;

    impl crate::graph::Fields for BareShale {
        fn field(&self, f: crate::graph::Field, _p: &Vector3<f64>) -> Option<f64> {
            use crate::graph::Field;
            use crate::terrain::geology::Rock;
            Some(match f {
                Field::Rock => Rock::Shale.index() as f64,
                Field::Hardness => -Rock::Shale.scores().0,
                Field::Precipitation => 100.,
                Field::Temperature => 10.,
                _ => 0.,
            })
        }
    }

    /// The ground's detail on bare rock follows the lie of the ground, not each vertex's tilt:
    /// a slope of 27° crossed by a rib one sample wide and 0.3 m high (as a couloir's crease
    /// sampled finely stands), whose sides' vertices tilt past 50°, takes no ledge's recess
    /// at them alone, a slot one vertex wide (a dark seam from afar).
    #[test]
    fn test_the_ground_detail_has_no_one_vertex_slots_on_a_creased_slope() {
        let (n, cell) = (64, 0.25);
        let heights = (0 .. (n + 1) * (n + 1)).map(|k| {
            let (i, j) = (k % (n + 1), k / (n + 1));
            -0.5 * j as f64 * cell + if i == n / 2 { 0.3 } else { 0. }
        }).collect();
        let grid = Arc::new(HeightGrid::from_heights((0., 0.), cell, n, n, heights));
        let g = Graph::parse(&json!({"node": "ground", "seed": 2})).unwrap();
        let t = DisplacedTerrain::new(grid.clone(), g, true, &Detail { level: 1, ..Default::default() }).unwrap()
            .with_fields(Arc::new(BareShale));
        // Along rows across the rib, at the vertices' spacing (level 1: half a cell).
        let mut worst: f64 = 0.;
        for gz in [40, 64, 80] {
            let d: Vec<f64> = (40 .. 90).map(|gx| {
                let p = t.point(gx, gz, 1);
                p.y - grid.smooth(p.x, p.z).0
            }).collect();
            for k in 1 .. d.len() - 1 {
                worst = worst.max((d[k] - 0.5 * (d[k - 1] + d[k + 1])).abs());
            }
        }
        assert!(worst < 0.06, "a vertex stands {} m from its neighbours' mean", worst);
    }

    /// Cells outside the camera's view are diced coarser than those in it, at the same distance.
    #[test]
    fn test_cells_out_of_view_are_diced_coarser() {
        let g = json!({"node": "fractal", "scale": 1, "smallest": 0.001, "amplitude": 0.1});
        let eye = Vector3::new(0., 1., 0.);
        // Looking along +x, 30 degrees each way.
        let view = View { eye, right: Vector3::new(0., 0., 1.), up: Vector3::y(), forward: Vector3::x(),
            tan_x: 0.58, tan_y: 0.58, margin: 0. };
        assert!(view.excludes(&BBox::new(Vector3::new(-3., -1., -1.), Vector3::new(-2., 1., 1.))));
        assert!(!view.excludes(&BBox::new(Vector3::new(2., -1., -1.), Vector3::new(3., 1., 1.))));
        assert!(view.excludes(&BBox::new(Vector3::new(1., -1., 3.), Vector3::new(2., 1., 4.))));
        let detail = |view: Option<View>| Detail { eye: Some((eye, 0.002)), max_level: 10, view, offscreen: 4., ..Default::default() };
        let seen = terrain(g.clone(), detail(None));
        let culled = terrain(g, detail(Some(view)));
        // Cell (6, 4) lies ahead (+x), cell (1, 4) behind.
        let (ahead, behind) = (4 * 8 + 6, 4 * 8 + 1);
        assert_eq!(seen.levels[ahead], culled.levels[ahead]);
        assert_eq!(seen.levels[behind], culled.levels[behind] + 2);
    }

    /// Along a camera path (`Detail::views`), each view's levels are those a terrain diced for
    /// that eye alone has, and the scene's own camera's are kept for one without views.
    #[test]
    fn test_each_view_is_diced_as_its_own_camera() {
        let g = json!({"node": "fractal", "scale": 0.5, "smallest": 0.02, "amplitude": 0.05});
        let (near, far) = (Vector3::new(-3.5, 0.5, -3.5), Vector3::new(-20., 6., -20.));
        let alone = |eye| terrain(g.clone(), Detail { eye: Some((eye, 0.002)), max_level: 10, ..Default::default() });
        let path = terrain(g.clone(), Detail { eye: Some((near, 0.002)), max_level: 10,
            views: vec![(near, None), (far, None)], ..Default::default() });
        assert_eq!(path.views(), 2);
        assert_eq!(path.view_levels(0), alone(near).levels.as_slice());
        assert_eq!(path.view_levels(1), alone(far).levels.as_slice());
        assert_ne!(path.view_levels(0), path.view_levels(1));
    }

    /// The normal of the surface under (x, z), straight down.
    fn normal_under(t: &DisplacedTerrain, x: f64, z: f64) -> Vector3<f64> {
        t.intersects(&Ray { ro: Vector3::new(x, 10., z), rd: -Vector3::y() }).unwrap().normal
    }

    /// Diced coarser than the camera's pixels, a terrain with `bump` shades the relief it left
    /// out (Becker and Max): its normals come much closer to those of the terrain diced to
    /// its pixels than the coarse surface's alone. Diced to its pixels, it isn't bumped at all.
    #[test]
    fn test_bumps_restore_the_relief_dicing_leaves_out() {
        let g = json!({"node": "fractal", "scale": 0.5, "smallest": 0.02, "amplitude": 0.05});
        let eye = Vector3::new(0., 3., 0.);
        let detail = |max_level: u32, bump: bool| Detail { eye: Some((eye, 0.001)), max_level, bump, ..Default::default() };
        let fine = terrain(g.clone(), detail(10, false));
        let fine_bumped = terrain(g.clone(), detail(10, true));
        let coarse = terrain(g.clone(), detail(2, false));
        let bumped = terrain(g, detail(2, true));
        assert!(fine_bumped.residual.as_ref().is_some_and(|r| !r.coarsened));
        assert!(bumped.residual.as_ref().is_some_and(|r| r.coarsened));
        let (mut plain, mut restored, mut whole) = (0., 0., 0.);
        for i in 0 .. 400 {
            let (x, z) = (-1. + 0.005 * i as f64, -0.5 + 0.0037 * i as f64);
            let truth = normal_under(&fine, x, z);
            let angle = |n: Vector3<f64>| n.dot(&truth).clamp(-1., 1.).acos();
            plain += angle(normal_under(&coarse, x, z));
            restored += angle(normal_under(&bumped, x, z));
            // (Diced in full, a bumped terrain differs only in filtering its graph by the
            // vertices' spacing along its gentle slopes rather than across the grid.)
            whole += angle(normal_under(&fine_bumped, x, z));
        }
        assert!(restored < 0.3 * plain, "bumped {} against coarse {} (radians, summed)", restored, plain);
        assert!(whole < 0.05 * plain, "diced in full and bumped {} against coarse {}", whole, plain);
        // Shading reads the graph as finely as the bumps, and the coarse terrain flattens to
        // triangles carrying its bump maps (`Prim::Bumped`), for the kernels.
        let p = bumped.intersects(&Ray { ro: Vector3::new(0.3, 10., 0.2), rd: -Vector3::y() }).unwrap();
        assert!(bumped.undisplaced(&p.point, p.face).unwrap().filter < 0.25 * bumped.grid.cell / 4.);
        let prims = bumped.flatten().unwrap();
        assert!(prims.iter().any(|p| matches!(p, crate::wavefront::flat::Prim::Bumped { .. })));
        assert!(fine_bumped.flatten_within(u64::MAX).is_some());
    }

    /// Relief whose graph doesn't fade with its filter (stones) is still seen: its parallax
    /// keeps the cells under it finely diced, and where they are diced coarsely all the same,
    /// its bumps restore it.
    #[test]
    fn test_stones_are_diced_and_bumped_though_unfiltered() {
        let g = json!({"node": "cells", "style": "stones", "scale": 0.6, "amplitude": 0.3});
        let eye = Vector3::new(0.5, 6., 0.5);
        let detail = |max_level: u32, bump: bool, parallax: Option<f64>|
            Detail { eye: Some((eye, 0.002)), max_level, bump, parallax, ..Default::default() };
        let full = terrain(g.clone(), detail(10, false, None));
        let by_parallax = terrain(g.clone(), detail(10, false, Some(0.5)));
        let centre = 4 * 8 + 4;
        assert!(by_parallax.levels[centre] + 1 >= full.levels[centre], "{} against {}", by_parallax.levels[centre], full.levels[centre]);
        let (coarse, bumped) = (terrain(g.clone(), detail(2, false, None)), terrain(g, detail(2, true, None)));
        let (mut plain, mut restored) = (0., 0.);
        for i in 0 .. 400 {
            let (x, z) = (-1. + 0.005 * i as f64, -0.5 + 0.0037 * i as f64);
            let truth = normal_under(&full, x, z);
            let angle = |n: Vector3<f64>| n.dot(&truth).clamp(-1., 1.).acos();
            plain += angle(normal_under(&coarse, x, z));
            restored += angle(normal_under(&bumped, x, z));
        }
        // (Less than for smooth relief: the stones' crevices are sharp, and the coarse surface
        // finds hits beside them where the fine one finds them in.)
        assert!(restored < 0.5 * plain, "bumped {} against coarse {} (radians, summed)", restored, plain);
    }

    /// A bumped cell's normals come from its bump map, made as the cell's tile would be at its
    /// pixels' level: at the vertices of that level, the very normals full dicing gives (to
    /// the map's 16-bit rounding); and a hit's base is where it is on its quad, the point
    /// `search_base` would find.
    #[test]
    fn test_a_bump_map_is_full_dicings_normals() {
        let g = json!({"node": "fractal", "scale": 0.5, "smallest": 0.02, "amplitude": 0.1});
        let eye = Vector3::new(0.5, 6., 0.5);
        let detail = |max_level: u32, bump: bool| Detail { eye: Some((eye, 0.002)), max_level, bump, ..Default::default() };
        // Displaced straight up, so a ray straight down meets either surface over the same
        // point of the base.
        let up = |d: Detail| DisplacedTerrain::new(grid(8, 8.), Graph::parse(&g).unwrap(), true, &d).unwrap();
        let (full, bumped) = (up(detail(10, false)), up(detail(2, true)));
        let k = 4 * 8 + 4;
        let n = 1usize << full.levels[k];
        assert!(bumped.levels[k] == 2 && n > 4, "levels {} and {}", bumped.levels[k], full.levels[k]);
        let mut most: f64 = 0.;
        for (i, j) in [(1, 1), (3, n / 2), (n - 2, 5), (n / 3, n - 1)] {
            // A vertex of the full dicing in cell (4, 4), from above.
            let (x, z) = (i as f64 / n as f64 + 1e-9, j as f64 / n as f64 + 1e-9);
            let (a, b) = (normal_under(&full, x, z), normal_under(&bumped, x, z));
            most = most.max(a.dot(&b).clamp(-1., 1.).acos());
        }
        assert!(bumped.tiles[k].get().unwrap().map_n == n, "a map of {}", bumped.tiles[k].get().unwrap().map_n);
        assert!(most < 1e-3, "{} radians from full dicing's", most);
        let x = bumped.intersects(&Ray { ro: Vector3::new(0.83, 10., 0.71), rd: -Vector3::y() }).unwrap();
        let (given, searched) = (bumped.base_under(&x.point, k).unwrap(), bumped.search_base(&x.point, k).unwrap());
        assert!((given.0 - searched.0).abs() < 1e-9 && (given.1 - searched.1).abs() < 1e-9 && given.2 == searched.2,
            "{:?} against {:?}", given, searched);
    }

    /// On a cliff, where each cell spans several times its width of rock, the bumps restore
    /// the relief the dicing left out along the slope, not only across the grid.
    #[test]
    fn test_bumps_restore_the_relief_up_a_cliff() {
        // Rising 6 m a metre along x.
        let cliff = || Arc::new(HeightGrid::from_heights((-4., -4.), 1., 8, 8,
            (0 .. 81).map(|k| 6. * (k % 9) as f64).collect()));
        // (Octaves no finer than 5 cm, which the fully diced face resolves: its vertices are a
        // cell's spacing apart across the grid but six times that up the face, and the graph is
        // filtered by the first.)
        let g = || Graph::parse(&json!({"node": "fractal", "scale": 0.5, "smallest": 0.05, "amplitude": 0.05})).unwrap();
        // Looking at the face from out in front of it, along +x.
        let eye = Vector3::new(-30., 20., 0.);
        let terrain = |max_level: u32, bump: bool| DisplacedTerrain::new(cliff(), g(), false,
            &Detail { eye: Some((eye, 0.0005)), max_level, bump, ..Default::default() }).unwrap();
        let (fine, coarse, bumped) = (terrain(10, false), terrain(3, false), terrain(3, true));
        // Along the face's normal, so each meets the same relief on either surface: seen
        // obliquely, the coarse and fine surfaces are met at different points of it (parallax,
        // which no bump can mend).
        let across = Vector3::new(-6., 1., 0.).normalize();
        let normal_at = |t: &DisplacedTerrain, x: f64, z: f64| {
            let on = Vector3::new(x, 6. * (x + 4.), z);
            t.intersects(&Ray { ro: on + across * 3., rd: -across }).unwrap().normal
        };
        let (mut plain, mut restored) = (0., 0.);
        for i in 0 .. 300 {
            let (x, z) = (0.1 + 0.0027 * i as f64, -1. + 0.0071 * i as f64);
            let truth = normal_at(&fine, x, z);
            let angle = |n: Vector3<f64>| n.dot(&truth).clamp(-1., 1.).acos();
            plain += angle(normal_at(&coarse, x, z));
            restored += angle(normal_at(&bumped, x, z));
        }
        assert!(restored < 0.6 * plain, "bumped {} against coarse {} (radians, summed)", restored, plain);
    }

    /// With `parallax`, a cell is diced finely where its relief would show in outline (seen
    /// edge-on) or in the shadows it casts, and coarsely where it faces the camera.
    #[test]
    fn test_parallax_dices_finely_only_where_relief_shows() {
        let flat = || Arc::new(HeightGrid::from_heights((-4., -4.), 1., 8, 8, vec![0.; 81]));
        // (Relief of a few centimetres: millimetres would be under half a pixel even edge-on, and
        // diced to level 0 from anywhere.)
        let g = || Graph::parse(&json!({"node": "fractal", "scale": 0.5, "smallest": 0.01, "amplitude": 0.05})).unwrap();
        let levels = |eye: Vector3<f64>, parallax: Option<f64>, light: Option<Vector3<f64>>|
            DisplacedTerrain::new(flat(), g(), false, &Detail { eye: Some((eye, 0.002)), max_level: 10, parallax, light, ..Default::default() })
                .unwrap().levels;
        // From above, the cells under the camera face it.
        let above = Vector3::new(0.5, 6., 0.5);
        let centre = 4 * 8 + 4;
        let (full, by_parallax) = (levels(above, None, None), levels(above, Some(0.5), None));
        assert!(by_parallax[centre] + 2 <= full[centre], "{} against {}", by_parallax[centre], full[centre]);
        assert!(by_parallax.iter().zip(&full).all(|(p, f)| p <= f));
        // A sun low over the ground: its relief casts long shadows, so it is diced as before.
        let low = Vector3::new(1., 0.05, 0.).normalize();
        assert_eq!(levels(above, Some(0.5), Some(low))[centre], full[centre]);
        // The sun overhead casts none to speak of.
        assert!(levels(above, Some(0.5), Some(Vector3::y()))[centre] < full[centre]);
        // The same cell seen edge-on from as far, along the ground: finer than from above.
        let grazing = Vector3::new(-5.5, 0.05, 0.5);
        assert_eq!(levels(grazing, None, None)[centre], full[centre]);
        let edge_on = levels(grazing, Some(0.5), None)[centre];
        assert!(edge_on > by_parallax[centre], "edge-on {} from above {} (full {})", edge_on, by_parallax[centre], full[centre]);
    }

    /// Parallax is judged region by region: smooth ground beside rough is diced coarsely, the
    /// rough as finely as the camera's pixels ask.
    #[test]
    fn test_parallax_coarsens_smooth_ground_beside_rough() {
        let flat = Arc::new(HeightGrid::from_heights((-16., -2.), 1., 32, 4, vec![0.; 33 * 5]));
        // Relief of a few centimetres east of x = 2, none west of x = -2.
        let g = || Graph::parse(&json!({"node": "multiply", "inputs": [
            {"node": "fractal", "scale": 0.5, "smallest": 0.01, "amplitude": 0.05},
            {"node": "smoothstep", "from": -2, "to": 2, "input": {"node": "expr", "expr": "x", "range": [-16, 16]}}]})).unwrap();
        let eye = Vector3::new(0., 6., 0.);
        let levels = |parallax: Option<f64>| DisplacedTerrain::new(flat.clone(), g(), false,
            &Detail { eye: Some((eye, 0.002)), max_level: 10, parallax, ..Default::default() }).unwrap().levels;
        let (full, by_parallax) = (levels(None), levels(Some(0.5)));
        // Cells as far west and east of the camera.
        let (west, east) = (32 + 4, 32 + 27);
        assert_eq!(full[west], full[east]);
        assert_eq!(by_parallax[west], 0, "{:?}", by_parallax);
        assert!(by_parallax[east] > 2, "{:?}", by_parallax);
    }

    /// Cells near the camera are diced finer than far ones.
    #[test]
    fn test_levels_fall_with_distance() {
        let g = json!({"node": "fractal", "scale": 1, "smallest": 0.001, "amplitude": 0.1});
        let t = terrain(g, Detail { eye: Some((Vector3::new(-3.5, 0.5, -3.5), 0.002)), max_level: 10, ..Default::default() });
        let near = t.levels[0];
        let far = t.levels[t.levels.len() - 1];
        assert!(near > far, "near {} far {}", near, far);
    }

    /// A terrain put elsewhere in the scene is diced for the camera as its copies see it: as
    /// finely as the nearest copy needs, and out of view only where every copy is.
    #[test]
    fn test_copies_are_diced_for_the_camera_as_they_see_it() {
        let g = json!({"node": "fractal", "scale": 1, "smallest": 0.001, "amplitude": 0.1});
        let shift = |x: f64| Affine3::from_matrix_unchecked(crate::na::Translation3::new(x, 0., 0.).to_homogeneous());
        let local_eye = Vector3::new(-3.5, 0.5, -3.5);
        let here = terrain(g.clone(), Detail { eye: Some((local_eye, 0.002)), max_level: 10, ..Default::default() });
        // The same view of a copy a kilometre east, and of that and another far off.
        let eye = local_eye + Vector3::new(1000., 0., 0.);
        let one = terrain(g.clone(), Detail { eye: Some((eye, 0.002)), max_level: 10, instances: vec![shift(1000.)], ..Default::default() });
        let two = terrain(g.clone(), Detail { eye: Some((eye, 0.002)), max_level: 10, instances: vec![shift(1000.), shift(-5000.)], ..Default::default() });
        assert_eq!(here.levels, one.levels);
        assert_eq!(here.levels, two.levels);
        // Taken where it stands, it would be diced as if a kilometre off.
        let unplaced = terrain(g.clone(), Detail { eye: Some((eye, 0.002)), max_level: 10, ..Default::default() });
        assert!(unplaced.levels.iter().max() < here.levels.iter().max());
        // A view through the copy's placement culls as it would where it stands.
        let view = View { eye: Vector3::new(0., 1., 0.), right: Vector3::new(0., 0., 1.), up: Vector3::y(), forward: Vector3::x(),
            tan_x: 0.58, tan_y: 0.58, margin: 0. };
        let moved = View { eye: view.eye + Vector3::new(1000., 0., 0.), ..view.clone() };
        let detail = |eye: Vector3<f64>, view: View, instances: Vec<Affine3<f64>>|
            Detail { eye: Some((eye, 0.002)), max_level: 10, view: Some(view), offscreen: 4., instances, ..Default::default() };
        let stands = terrain(g.clone(), detail(view.eye, view.clone(), vec![]));
        let copied = terrain(g, detail(moved.eye, moved.clone(), vec![shift(1000.)]));
        assert_eq!(stands.levels, copied.levels);
        // A copy scaled unevenly isn't culled at all (its view is no longer a frustum).
        let squash = Affine3::from_matrix_unchecked(crate::na::Matrix4::new_nonuniform_scaling(&Vector3::new(1., 2., 1.)));
        assert!(view.through(&squash).is_none());
        assert!(view.through(&shift(5.)).is_some());
    }

    /// A smooth surface sampled into grids of any cell.
    struct Hills;
    impl crate::procedural::heightmap::HeightSource for Hills {
        fn height(&self, x: f64, z: f64) -> f64 { 0.6 * (x * 0.37).sin() + 0.4 * (z * 0.23).cos() + 0.1 * (x * z * 0.05).sin() }
    }

    /// A terrain nested in one of twice its cell meets it without cracks, whatever the levels
    /// either side of the join.
    #[test]
    fn test_nested_terrains_meet_without_cracks() {
        let g = || Graph::parse(&json!({"node": "fractal", "scale": 1.5, "smallest": 0.01, "amplitude": 0.3})).unwrap();
        // A camera near one side of the inner terrain: the levels fall across the join.
        let detail = Detail { eye: Some((Vector3::new(-3., 1., 0.5), 0.004)), max_level: 7, ..Default::default() };
        let outer_grid = Arc::new(HeightGrid::sample(&Hills, (-16., -16.), (16., 16.), 2.));
        // The inner covers [-8, 8]^2: the outer's cells 4 to 12 each way.
        let outer = Arc::new(DisplacedTerrain::nested(outer_grid, g(), false, None, 0., &detail, Some((4, 12, 4, 12)), None).unwrap());
        let inner_grid = Arc::new(HeightGrid::sample(&Hills, (-8., -8.), (8., 8.), 1.));
        let inner = DisplacedTerrain::nested(inner_grid, g(), false, None, 0., &detail, None,
            Some(Nest { outer: outer.clone(), offset: (8, 8) })).unwrap();
        let both = crate::shapes::group::Group::new(vec![Box::new(outer.clone()), Box::new(inner)]);
        let mut rng = crate::geometry::Pcg32::new(5, 7);
        let mut misses = 0;
        for _ in 0 .. 20000 {
            // At a point on the join, from above at a slant, to just below the whole surface.
            let along = rng.next_f64() * 16. - 8.;
            let side = if rng.next_f64() < 0.5 { -8. } else { 8. };
            let (x, z) = if rng.next_f64() < 0.5 { (side, along) } else { (along, side) };
            let dir = Vector3::new(0.6 * (rng.next_f64() - 0.5), -1., 0.6 * (rng.next_f64() - 0.5)).normalize();
            let r = Ray { ro: Vector3::new(x, -1.8, z) - dir * 30., rd: dir };
            if both.intersects(&r).is_none() { misses += 1 }
        }
        assert_eq!(misses, 0);
        // The hole is left to the inner: straight down its middle, only the inner is hit.
        assert!(outer.intersects(&Ray { ro: Vector3::new(0.3, 20., 0.2), rd: -Vector3::y() }).is_none());
        assert!(both.intersects(&Ray { ro: Vector3::new(0.3, 20., 0.2), rd: -Vector3::y() }).is_some());
    }

    /// A terrain nested in another is shaded as the surface they share right up to its edges:
    /// its points beyond them, which its normals there are taken from, are the outer's, and its
    /// base in its edge cells reads the outer's heights beyond the edge rather than its own
    /// grid's clamped there (on a slope, its normals there were tilted towards the level, and its edges
    /// drew lines across a landscape's foreground).
    #[test]
    fn test_nested_terrains_are_shaded_alike_across_the_join() {
        struct Slope;
        impl crate::procedural::heightmap::HeightSource for Slope {
            fn height(&self, x: f64, z: f64) -> f64 { 0.5 * x + 0.2 * z }
        }
        let g = || Graph::parse(&json!(0)).unwrap();
        let detail = Detail { eye: Some((Vector3::new(-3., 1., 0.5), 0.004)), max_level: 4, ..Default::default() };
        let outer = Arc::new(DisplacedTerrain::nested(Arc::new(HeightGrid::sample(&Slope, (-16., -16.), (16., 16.), 2.)), g(), false,
            None, 0., &detail, Some((4, 12, 4, 12)), None).unwrap());
        let inner = DisplacedTerrain::nested(Arc::new(HeightGrid::sample(&Slope, (-8., -8.), (8., 8.), 1.)), g(), false, None, 0., &detail, None,
            Some(Nest { outer: outer.clone(), offset: (8, 8) })).unwrap();
        let truth = Vector3::new(-0.5, 1., -0.2).normalize();
        let mut rng = crate::geometry::Pcg32::new(3, 1);
        let mut worst: f64 = 0.;
        for _ in 0 .. 4000 {
            // Within two cells of the inner's edges, inside.
            let along = rng.next_f64() * 16. - 8.;
            let depth = rng.next_f64() * 2.;
            let side = rng.next_f64() < 0.5;
            let at = if side { -8. + depth } else { 8. - depth };
            let (x, z) = if rng.next_f64() < 0.5 { (at, along) } else { (along, at) };
            let r = Ray { ro: Vector3::new(x, 50., z), rd: -Vector3::y() };
            let i = inner.intersects(&r).expect("the inner terrain");
            worst = worst.max(i.normal.angle(&truth).to_degrees());
        }
        assert!(worst < 0.5, "normals up to {:.2} degrees off the slope's", worst);
    }

    #[test]
    fn test_nesting_must_line_up() {
        let g = || Graph::parse(&json!(0)).unwrap();
        let outer = Arc::new(DisplacedTerrain::nested(Arc::new(HeightGrid::sample(&Hills, (-16., -16.), (16., 16.), 2.)), g(), false,
            None, 0., &Detail::default(), Some((4, 12, 4, 12)), None).unwrap());
        let misplaced = Arc::new(HeightGrid::sample(&Hills, (-7., -8.), (9., 8.), 1.));
        assert!(DisplacedTerrain::nested(misplaced, g(), false, None, 0., &Detail::default(), None,
            Some(Nest { outer, offset: (8, 8) })).is_err());
    }

    fn sideways(base: impl Fn(f64) -> f64, sideways: Sideways) -> DisplacedTerrain {
        let n = 32;
        let heights = (0 .. (n + 1) * (n + 1)).map(|k| base(-4. + (k % (n + 1)) as f64 * 0.25)).collect();
        let grid = Arc::new(HeightGrid::from_heights((-4., -4.), 0.25, n, n, heights));
        let d = Displacement { graph: Graph::parse(&json!(0)).unwrap(), vertical: false, lift: None, sideways, falloff: 0.,
            detail: Detail { level: 4, min_spacing: Some(0.01), ..Default::default() } };
        DisplacedTerrain::of(grid, d, None, None).unwrap()
    }

    /// Moved along x by a constant, a slope y = x / 2 is the same slope a metre east.
    #[test]
    fn test_vector_displacement_moves_points_its_own_way() {
        let t = sideways(|x| 0.5 * x, Sideways { x: Some(Graph::parse(&json!(1)).unwrap()), ..Default::default() });
        for x in [-1.5, 0., 1.3] {
            let hit = t.intersects(&Ray { ro: Vector3::new(x, 10., 0.3), rd: -Vector3::y() }).unwrap();
            assert!((hit.point.y - 0.5 * (x - 1.)).abs() < 1e-3, "{} at {}", hit.point.y, x);
        }
    }

    /// A step pushed outward above a metre overhangs the ground in front of it: straight up
    /// from there, a ray meets its underside, which it doesn't without.
    #[test]
    fn test_outward_displacement_makes_overhangs() {
        let step = |x: f64| 3. * ((x / 0.5).clamp(0., 1.));
        let out = || Some(Graph::parse(&json!({"node": "multiply", "inputs": [1.5, {"node": "altitude", "from": 1, "to": 1.5}]})).unwrap());
        let overhang = sideways(step, Sideways { outward: out(), ..Default::default() });
        let plain = sideways(step, Sideways::default());
        let up = Ray { ro: Vector3::new(-0.8, 0.5, 0.2), rd: Vector3::y() };
        let under = overhang.intersects(&up).expect("no overhang");
        assert!(under.point.y > 1. && under.point.y < 3., "{}", under.point.y);
        assert!(under.normal.y < 0., "an underside faces down: {:?}", under.normal);
        assert!(plain.intersects(&up).is_none());
        // And rays from above all still meet the ground.
        for k in 0..200 {
            let x = -3. + 6. * k as f64 / 200.;
            assert!(overhang.intersects(&Ray { ro: Vector3::new(x, 10., 0.1), rd: -Vector3::y() }).is_some(), "hole at {}", x);
        }
    }
}
