//! # The world as data: a river network refined tile by tile, the same wherever it is seen from
//!
//! Step 1 of plan.md section 30. A landscape's patches are nested about the camera, each with
//! rivers of its own, which the renderer then fits to its ground: so a river changes, or ends,
//! where a finer patch begins, and the country is another one when the camera moves. Here the
//! land is refined from one coarse simulation of the whole on a grid of its own, and any part of
//! it at any level can be asked for alone (`World::node`), in any order, to the same bits.
//!
//! ## Refinement
//!
//! The land is cells, `FINER` times as many a side at each level, each with a point in it (a
//! jittered grid), the height of the water there, the area draining through it, and the cell it
//! drains to. A cell's *region* at the next level is the finer cells whose points are nearest
//! its own (a Voronoi cell of the jittered grid, whose border is refined in turn at the next
//! level, so no coarse edge stays straight). What is settled at a level is never changed below
//! it, only filled in, region by region:
//!
//! - Where a cell drains to another, one pair of finer cells on their common border is the
//!   *gate* (`World::gate`), a function of the two cells alone, so both regions find the same.
//! - Inside a region, the ways from its gates in to its gate out are cheapest paths over costs
//!   drawn from the seed: the *trunk* (`World::trunk`). Its water falls evenly from each gate in,
//!   at the height of the cell upstream, to the gate out, at the cell's own: always downhill.
//! - The rest of the region rises from the trunks about it, its own and its neighbours', as the
//!   lowest of the slopes up from them (`World::region`), so two valleys' sides meet at the same
//!   height on the divide between them. Pits are cut through towards the region's own trunk, by
//!   the lowest way (Priority-Flood, Barnes, Lehman and Mulla 2014), and each cell drains to its steepest
//!   neighbour: new, smaller valleys, which the next level refines as it did the first.
//! - The area a cell gathers itself, what drains through it less what comes in, is shared among
//!   its finer cells, so the gate out passes exactly what the coarse cell did.
//!
//! So a region needs its cell and the few cells about it and nothing else, and a river is one
//! river at every level. Refining a coarse drainage tree within its own cells, rather than
//! eroding each finer grid afresh, follows the hierarchical networks of Génevaux et al.,
//! "Terrain Generation Using Procedural Models Based on Hydrology" (2013), which grow a network
//! first and raise the land from it; the decomposition into regions that share only gates, for
//! exactness, is ours.
//!
//! ## Slopes
//!
//! Valley sides at a level rise as the small valleys on them will: a channel draining area A is
//! in steady erosion as steep as S = k A^-θ, θ about 0.45 (Flint's law; Whipple and Tucker
//! 1999), its steepness k the coarse simulation's (`Root`), down to the `HEADWATER` area below
//! which slopes are hillslopes, and no steeper than they stand (`STEEPEST`).
//!
//! The grid would show in rivers that run along its rows and turn at right angles: regions'
//! borders wander (`Grid::warped`), and the whole plane is bent (`Grid::point`).
//!
//! ## Floors, hillsides and lakes
//!
//! A river's floor is as level as its water out to a width that grows with what it drains and
//! shrinks with its fall (`FLOOR`, a judgement, not a fit), where the country beside it is as low
//! (`World::region`'s `floor`); what is laid down there isn't cut into valleys again (`LAID`).
//! Cells too small to hold a channel are hillsides, the plane through the water about them
//! (`plane`). And where a region keeps its water above a lower one's that it doesn't drain to, the
//! lower climbs to it (`STAND`), or the whole difference would stand as a cliff on their border,
//! steeper at each level.
//!
//! Lakes are part of the network. Those of the simulation are the coarse land's, spilling at one
//! place or, in closed basins, keeping what reaches them (`World::of`); smaller ones are dammed on
//! regions' rivers at each level by chance, more where ice has been (`World::flood`). A lake's
//! cells are one level, lie in it at every finer level, and drain through it to its one way out.
//! Their shores are regions' borders, so refined as coasts are.
//!
//! Slopes measured against the simulation's at its own patches' spacings, over the same country:
//! medians 0.05 at 4.7 km (the simulation's 0.06 at 3.75), 0.17 at 1.2 km (0.21 at 750 m), 0.27 at
//! 290 m and 0.36 at 73 m (0.26 at 150 m).
//!
//! What this leaves out so far: the rock and sediment of the simulation, meanders and rivers'
//! widths. And the coarse land is a flat square grid, not yet the planet's.

use crate::sobol::hash;
use std::collections::{BinaryHeap, BTreeMap};
use std::hash::{BuildHasherDefault, Hasher};
use std::cmp::Reverse;
use std::cell::RefCell;
use std::rc::Rc;

/// Cells' numbers mixed cheaply: lookups by cell are most of the work.
#[derive(Default)]
pub(crate) struct Mix(u64);
impl Hasher for Mix {
    fn finish(&self) -> u64 { self.0 ^ (self.0 >> 29) }
    fn write(&mut self, bytes: &[u8]) { for &b in bytes { self.write_u64(b as u64); } }
    fn write_u64(&mut self, v: u64) { self.0 = (self.0.rotate_left(23) ^ v).wrapping_mul(0x9e37_79b9_7f4a_7c15); }
    fn write_i64(&mut self, v: i64) { self.write_u64(v as u64); }
    fn write_u32(&mut self, v: u32) { self.write_u64(v as u64); }
}
pub(crate) type HashMap<K, V> = std::collections::HashMap<K, V, BuildHasherDefault<Mix>>;

/// How many finer cells a side of a cell.
pub const FINER: i64 = 4;
/// How far a cell's point lies from its middle, at most, in cells each way.
const JITTER: f64 = 0.25;
/// How far regions' borders wander, at most, in coarse cells.
const WARP: f64 = 0.45;
/// How far the plane is bent, of the scale of each of its `BENDS` (each `FINER` times finer than
/// the last), and the first's scale, in the coarsest cells. (Small enough that it doesn't fold.)
const BEND: (f64, f64) = (0.085, 5.);
const BENDS: u64 = 5;
/// Flint's law's concavity.
const CONCAVITY: f64 = 0.45;
/// The area a channel needs, m²; less is hillslope.
const HEADWATER: f64 = 1e5;
const STEEPEST: f64 = 0.33;
/// How far out of its way a river goes to keep to low ground: metres for each metre higher, where
/// it leaves a cell, and the cost of ground that stands as high above the river as a cell is wide.
const LOW: (f64, f64) = (2., 20.);
/// How steeply land climbs, at most, to a higher valley beside it.
const STAND: f64 = 0.45;
/// How much more steeply than Flint's law valley sides are drawn, so that the slopes they leave
/// between them are the simulation's.
const SIDES: f64 = 1.6;
/// Half the width of a river's floor, metres, where it drains a square kilometre and falls one in
/// a hundred; as the root of the area, and wider as it falls more gently.
const FLOOR: f64 = 30.;
/// How steeply a floor rises from its river.
const FLOOR_RISE: f64 = 0.002;
/// How much of a floor's channels' steepness is left: it is laid down, not cut.
const LAID: f64 = 0.15;
/// The chance of a lake on a region's river, where ice has never been and where it has.
const LAKES: (f64, f64) = (0.025, 0.3);
/// How far a lake's banks stand above it, metres.
const BANK: f64 = 0.5;
/// How deep a lake is, of the distance from its shore.
const SHELVING: f64 = 0.06;
/// How deep water must stand on the coarse land to be a lake, metres; and what is left on the
/// floor of a basin that has dried.
const SHALLOW: (f64, f64) = (0.5, 0.1);
/// How much more steeply than the mean slope between them a valley's side rises to a higher
/// neighbour's.
const OVER: f64 = 2.2;
/// The least and most a channel's steepness is taken to be, m^0.9.
const STEEPNESS: (f64, f64) = (1.5, 150.);
/// What water falls at least, a metre.
const LEAST_FALL: f64 = 1e-5;

/// A cell: column and row, numbered over the whole world at its level.
pub type Cell = (i64, i64);

/// A cell's land.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Node {
    /// Its point, metres.
    pub p: [f64; 2],
    /// The height of the water (or valley floor) there, or the sea's bed, metres.
    pub z: f64,
    /// The cell it drains to: none for the sea, and where the world ends.
    pub to: Option<Cell>,
    /// The area draining through it, m².
    pub area: f64,
    pub sea: bool,
    /// In a lake, whose surface is `z`.
    pub lake: bool,
    /// How deep the lake is there, metres.
    pub depth: f64,
    /// Channels' steepness about it (k of Flint's law).
    pub steepness: f64,
    /// How far ice has shaped it, 0 to 1.
    pub glaciated: f64,
}

/// The coarse land to refine, a square grid, rows of columns.
#[derive(Default)]
pub struct Land<'a> {
    /// Metres; the sea's bed below 0.
    pub heights: &'a [f64],
    pub sea: &'a [bool],
    /// How far ice has shaped each, 0 to 1 (none, if not given): where lakes are common.
    pub glaciated: Option<&'a [f64]>,
    /// How deep a lake stands on each, metres (none, if not given).
    pub water: Option<&'a [f64]>,
    /// Cells of basins whose lakes never spill, evaporating all that reaches them.
    pub closed: Option<&'a [bool]>,
}

/// A cell of a trunk: its index in the region, the water's height and where it goes.
#[derive(Clone, Copy)]
struct Water {
    k: usize,
    z: f64,
    to: Option<Cell>,
    lake: bool,
    /// Half its floor's width.
    floor: f64,
}

/// The coarse land the world is refined from: a square grid of n × n cells.
pub struct Root {
    pub n: i64,
    pub spacing: f64,
    nodes: Vec<Node>,
}

/// A region's trunk: its cells, and of those the water from its gates runs through, how high it
/// stands and where it goes on to.
struct Trunk {
    cells: Vec<Cell>,
    points: Vec<[f64; 2]>,
    /// Each cell's neighbours in the region.
    links: Vec<Vec<usize>>,
    /// The trunk's, and a lake's (the gate out's receiver is in the next region).
    water: Vec<Water>,
    /// What comes in by each gate: index and area.
    inflow: Vec<(usize, f64)>,
    sea: bool,
}

/// How much has been computed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Work { pub trunks: usize, pub regions: usize, pub mended: usize }

/// The world, at every level, worked out where it is asked for and kept.
pub struct World {
    grid: Rc<Grid>,
    root: Root,
    trunks: HashMap<(u32, Cell), Rc<Trunk>>,
    regions: HashMap<(u32, Cell), Rc<BTreeMap<Cell, Node>>>,
    parents: HashMap<(u32, Cell), Cell>,
    /// By the cell upstream.
    gates: HashMap<(u32, Cell), (Cell, Cell)>,
    pub work: Work,
}

pub(crate) fn dist(a: [f64; 2], b: [f64; 2]) -> f64 { (a[0] - b[0]).hypot(a[1] - b[1]) }

/// The height at the origin of the plane that fits weighted heights about it best, its slope held
/// back a little so that few or aligned ones don't tip it.
fn plane(points: impl Iterator<Item = ([f64; 2], f64, f64)>) -> f64 {
    let (mut m, mut v) = ([0.; 6], [0.; 3]);
    for ([x, y], h, w) in points {
        for (a, b) in m.iter_mut().zip([1., x, y, x * x, x * y, y * y]) { *a += w * b; }
        for (a, b) in v.iter_mut().zip([1., x, y]) { *a += w * b * h; }
    }
    if m[0] <= 0. { return 0. }
    // The slope about the points' middle, then the height there carried to the origin.
    let (cx, cy, mean) = (m[1] / m[0], m[2] / m[0], v[0] / m[0]);
    let hold = 0.02 * m[0];
    let (xx, xy, yy) = (m[3] - m[0] * cx * cx + hold, m[4] - m[0] * cx * cy, m[5] - m[0] * cy * cy + hold);
    let (xh, yh) = (v[1] - m[0] * cx * mean, v[2] - m[0] * cy * mean);
    let det = xx * yy - xy * xy;
    mean - (cx * (xh * yy - yh * xy) + cy * (yh * xx - xh * xy)) / det
}

pub(crate) fn unit(h: u64) -> f64 { (h >> 11) as f64 / (1u64 << 53) as f64 }

/// The eight cells about one.
pub(crate) fn about(c: Cell) -> impl Iterator<Item = Cell> {
    (-1..=1).flat_map(move |j| (-1..=1).map(move |i| (c.0 + i, c.1 + j))).filter(move |&d| d != c)
}

/// How far a row is moved along: every other one by half a cell, as bricks are laid, so that a
/// cell has six neighbours about as far off as each other. (On a square grid regions touch all
/// but only across their sides, and rivers run in four directions.)
fn shift(row: i64) -> f64 { 0.5 * row.rem_euclid(2) as f64 }

/// The six cells it touches.
pub(crate) fn sides((i, j): Cell) -> [Cell; 6] {
    let k = i + j.rem_euclid(2);
    [(i + 1, j), (i - 1, j), (k, j + 1), (k - 1, j + 1), (k, j - 1), (k - 1, j - 1)]
}

/// Heights ordered for a heap, the lowest first.
#[derive(PartialEq)]
pub(crate) struct Entry(pub(crate) f64, pub(crate) usize);
impl Eq for Entry {}
impl PartialOrd for Entry { fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> { Some(self.cmp(o)) } }
impl Ord for Entry { fn cmp(&self, o: &Self) -> std::cmp::Ordering { self.0.total_cmp(&o.0).then(self.1.cmp(&o.1)) } }

/// What is kept by level and cell.
type Kept<V> = RefCell<HashMap<(u32, Cell), Rc<V>>>;

/// A region's largest piece, and the pieces cut off from it with the cells they join.
type Pieces = (Vec<Cell>, Vec<(Vec<Cell>, Cell)>);

/// Points of the jittered grid at each level, and the regions that follow from them alone; kept.
struct Grid {
    seed: u64,
    spacing: f64,
    /// Of each square of the finer cells `FINER` a side, numbered as the cells above are.
    nearest: Kept<[Cell; (FINER * FINER) as usize]>,
    whole: Kept<Vec<Vec<Cell>>>,
    pieces: Kept<Pieces>,
    members: Kept<Vec<Cell>>,
}

/// What is kept under a key, or made and kept.
fn kept<V>(map: &Kept<V>, key: (u32, Cell), make: impl FnOnce() -> V) -> Rc<V> {
    if let Some(v) = map.borrow().get(&key) { return v.clone(); }
    let v = Rc::new(make());
    map.borrow_mut().insert(key, v.clone());
    v
}

impl Grid {
    fn new(seed: u64, spacing: f64) -> Grid { Grid { seed, spacing, nearest: RefCell::default(), whole: RefCell::default(), pieces: RefCell::default(), members: RefCell::default() } }

    fn spacing(&self, level: u32) -> f64 { self.spacing / (FINER as f64).powi(level as i32) }

    fn draw(&self, salt: u64, level: u32, c: Cell) -> u64 {
        hash(hash(hash(hash(self.seed, salt), level as u64), c.0 as u64), c.1 as u64)
    }

    /// Where a cell's point lies in the world: its `spot` on the jittered grid, carried by a
    /// bending of the whole plane, the same at every level, so that what follows the grid's rows
    /// doesn't run straight.
    fn point(&self, level: u32, c: Cell) -> [f64; 2] {
        self.bent(self.spot(level, c))
    }

    fn bent(&self, p: [f64; 2]) -> [f64; 2] {
        let (mut q, mut scale) = (p, BEND.1 * self.spacing);
        for k in 0..BENDS {
            for (axis, v) in q.iter_mut().enumerate() { *v += BEND.0 * scale * (2. * self.noise(1000 + 2 * k + axis as u64, p, scale) - 1.); }
            scale /= FINER as f64;
        }
        q
    }

    /// Where a point of the world is on the plane before it was bent (`bent`'s inverse, by fixed
    /// point iteration, which the bend's gentleness makes converge).
    fn unbent(&self, p: [f64; 2]) -> [f64; 2] {
        let mut q = p;
        for _ in 0..40 {
            let b = self.bent(q);
            q = [q[0] + p[0] - b[0], q[1] + p[1] - b[1]];
            if dist(b, p) < 1e-6 { break; }
        }
        q
    }

    /// A cell's point on the jittered grid, where regions are drawn.
    fn spot(&self, level: u32, c: Cell) -> [f64; 2] {
        let (s, h) = (self.spacing(level), self.draw(1, level, c));
        let off = |v: u64| 0.5 + JITTER * (2. * unit(v) - 1.);
        [(c.0 as f64 + shift(c.1) + off(h)) * s, (c.1 as f64 + off(hash(h, 1))) * s]
    }

    /// The cell a point is in.
    fn under(&self, level: u32, p: [f64; 2]) -> Cell {
        let s = self.spacing(level);
        let row = (p[1] / s).floor() as i64;
        ((p[0] / s - shift(row)).floor() as i64, row)
    }

    /// Where a cell's point counts as, for which region it is in: moved by smooth noise of the
    /// coarse cells' size and half that, so that regions' borders wander across the grid rather
    /// than run along it.
    fn warped(&self, level: u32, c: Cell) -> [f64; 2] {
        let (p, s) = (self.spot(level, c), self.spacing(level - 1));
        let off = |k: u64| WARP * s * (1.4 * self.noise(20 + 64 * level as u64 + k, p, 0.9 * s) + 0.6 * self.noise(22 + 64 * level as u64 + k, p, 0.45 * s) - 1.);
        [p[0] + off(0), p[1] + off(1)]
    }

    /// The cell of the level above whose point is nearest to `c`'s, warped.
    fn nearest(&self, level: u32, c: Cell) -> Cell {
        self.square(level, (c.0.div_euclid(FINER), c.1.div_euclid(FINER)))[(c.1.rem_euclid(FINER) * FINER + c.0.rem_euclid(FINER)) as usize]
    }

    /// `nearest` of a square of cells.
    fn square(&self, level: u32, at: Cell) -> Rc<[Cell; (FINER * FINER) as usize]> {
        kept(&self.nearest, (level, at), || {
            // The points about the square, which its cells are all compared with.
            let spots: [[f64; 2]; 35] = std::array::from_fn(|k| self.spot(level - 1, (at.0 + k as i64 % 7 - 3, at.1 + k as i64 / 7 - 2)));
            std::array::from_fn(|k| {
                let p = self.warped(level, (at.0 * FINER + k as i64 % FINER, at.1 * FINER + k as i64 / FINER));
                let near = self.under(level - 1, p);
                let far = |q: Cell| {
                    let (i, j) = (q.0 - at.0 + 3, q.1 - at.1 + 2);
                    let o = if (0..7).contains(&i) && (0..5).contains(&j) { spots[(j * 7 + i) as usize] } else { self.spot(level - 1, q) };
                    (o[0] - p[0]).powi(2) + (o[1] - p[1]).powi(2)
                };
                about(near).chain([near]).map(|q| (far(q), q)).min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))).unwrap().1
            })
        })
    }

    /// The cells of the level below nearest to a cell.
    fn around(&self, level: u32, c: Cell) -> Vec<Cell> {
        let mut out = vec![];
        for j in -1..=1 { for i in -1..=2 {
            let at = (c.0 + i, c.1 + j);
            for (k, q) in self.square(level + 1, at).iter().enumerate() { if *q == c { out.push((at.0 * FINER + k as i64 % FINER, at.1 * FINER + k as i64 / FINER)); } }
        } }
        out
    }

    /// `around` in pieces that hold together by cells' sides, the largest first.
    fn whole(&self, level: u32, c: Cell) -> Rc<Vec<Vec<Cell>>> {
        kept(&self.whole, (level, c), || {
            let mut pieces: Vec<Vec<Cell>> = vec![];
            let mut left = self.around(level, c);
            while let Some(f) = left.pop() {
                let (mut piece, mut k) = (vec![f], 0);
                while k < piece.len() {
                    for d in sides(piece[k]) { if let Some(at) = left.iter().position(|&e| e == d) { piece.push(left.swap_remove(at)); } }
                    k += 1;
                }
                piece.sort_by_key(|e| (e.1, e.0));
                pieces.push(piece);
            }
            pieces.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
            pieces
        })
    }

    /// The largest of a cell's pieces, and those cut off from it, each with the cell whose
    /// largest piece it touches and joins.
    fn pieces(&self, level: u32, c: Cell) -> Rc<Pieces> {
        kept(&self.pieces, (level, c), || {
            let whole = self.whole(level, c);
            let cut = whole.iter().skip(1).map(|piece| {
                let joins = piece.iter().flat_map(|&f| sides(f)).filter(|d| !piece.contains(d)).filter_map(|d| {
                    let q = self.nearest(level + 1, d);
                    // (Of those `members` looks among.)
                    if (q.0 - c.0).abs().max((q.1 - c.1).abs()) > 1 { return None; }
                    self.whole(level, q).first().is_some_and(|m| m.contains(&d)).then(|| (self.draw(5, level + 1, d), q))
                }).min().map_or(c, |t| t.1);
                (piece.clone(), joins)
            }).collect();
            (whole.first().cloned().unwrap_or_default(), cut)
        })
    }

    /// The cell of the level above whose region `c` is in.
    fn parent(&self, level: u32, c: Cell) -> Cell {
        let q = self.nearest(level, c);
        self.pieces(level - 1, q).1.iter().find(|(piece, _)| piece.contains(&c)).map_or(q, |t| t.1)
    }

    /// The cells of a cell's region, at the level below it, by row.
    fn members(&self, level: u32, c: Cell) -> Rc<Vec<Cell>> {
        kept(&self.members, (level, c), || {
            let mut out = self.pieces(level, c).0.clone();
            for d in about(c).chain([c]) { out.extend(self.pieces(level, d).1.iter().filter(|t| t.1 == c).flat_map(|t| &t.0)); }
            out.sort_by_key(|e| (e.1, e.0));
            out
        })
    }

    /// Whether two neighbouring cells' regions share a border: water may run from one to the
    /// other at every level below.
    fn adjoin(&self, a: &[Cell], b: &[Cell]) -> bool {
        a.iter().any(|&f| sides(f).iter().any(|d| b.binary_search_by(|e| (e.1, e.0).cmp(&(d.1, d.0))).is_ok()))
    }

    /// Smooth noise, 0 to 1, varying over `scale` metres.
    fn noise(&self, salt: u64, p: [f64; 2], scale: f64) -> f64 {
        let (x, y) = (p[0] / scale, p[1] / scale);
        let (i, j) = (x.floor(), y.floor());
        let s = |t: f64| t * t * (3. - 2. * t);
        let (u, v) = (s(x - i), s(y - j));
        let at = |a: i64, b: i64| unit(self.draw(salt, 0, (i as i64 + a, j as i64 + b)));
        (at(0, 0) * (1. - u) + at(1, 0) * u) * (1. - v) + (at(0, 1) * (1. - u) + at(1, 1) * u) * v
    }
}

impl World {
    /// A world refined from a coarse land of n × n cells, `spacing` metres apart.
    pub fn new(seed: u64, n: usize, spacing: f64, land: &Land) -> World {
        let (heights, sea) = (land.heights, land.sea);
        assert!(heights.len() == n * n && sea.len() == n * n);
        let grid = Rc::new(Grid::new(seed, spacing));
        let n = n as i64;
        let cell = |k: usize| (k as i64 % n, k as i64 / n);
        let index = |c: Cell| (c.0 >= 0 && c.1 >= 0 && c.0 < n && c.1 < n).then(|| (c.1 * n + c.0) as usize);
        let p: Vec<[f64; 2]> = (0..heights.len()).map(|k| grid.point(0, cell(k))).collect();
        let members: Vec<Rc<Vec<Cell>>> = (0..heights.len()).map(|k| grid.members(0, cell(k))).collect();
        let links: Vec<Vec<usize>> = (0..heights.len()).map(|k| about(cell(k)).filter_map(index).filter(|&l| grid.adjoin(&members[k], &members[l])).collect()).collect();
        let edge = |k: usize| { let c = cell(k); c.0 == 0 || c.1 == 0 || c.0 == n - 1 || c.1 == n - 1 };
        // The land given, where each cell's point is: among the four of its cells about that.
        let among = |q: [f64; 2]| {
            let (x, y) = ((q[0] / spacing - 0.5).clamp(0., n as f64 - 1.), (q[1] / spacing - 0.5).clamp(0., n as f64 - 1.));
            let (i, j) = ((x as i64).min(n - 2), (y as i64).min(n - 2));
            let (u, v) = (x - i as f64, y - j as f64);
            [((i, j), (1. - u) * (1. - v)), ((i + 1, j), u * (1. - v)), ((i, j + 1), (1. - u) * v), ((i + 1, j + 1), u * v)].map(|(c, w)| (index(c).unwrap(), w))
        };
        let share = |q: [f64; 2], of: &dyn Fn(usize) -> bool| among(q).iter().filter(|t| of(t.0)).map(|t| t.1).sum::<f64>();
        let mean = |q: [f64; 2], of: &dyn Fn(usize) -> bool, v: &dyn Fn(usize) -> f64| among(q).iter().filter(|t| of(t.0)).map(|t| t.1 * v(t.0)).sum::<f64>() / share(q, of);
        let iced: Vec<f64> = p.iter().map(|&q| land.glaciated.map_or(0., |g| mean(q, &|_| true, &|k| g[k]))).collect();
        let wet: Vec<bool> = p.iter().map(|&q| share(q, &|k| sea[k]) > 0.5).collect();
        let shut: Vec<bool> = p.iter().map(|&q| land.closed.is_some_and(|c| share(q, &|k| c[k]) > 0.5)).collect();
        let mut depth = vec![0.; p.len()];
        let mut z: Vec<f64> = (0..p.len()).map(|k| {
            let standing = |l: usize| land.water.map_or(0., |w| w[l]);
            let full = |l: usize| !sea[l] && standing(l) > SHALLOW.0;
            if wet[k] { return mean(p[k], &|l| sea[l], &|l| heights[l]).min(-1.); }
            if share(p[k], &full) > 0.5 * share(p[k], &|l| !sea[l]) {
                depth[k] = mean(p[k], &full, &standing);
                return mean(p[k], &full, &|l| heights[l] + standing(l)).max(0.1);
            }
            mean(p[k], &|l| !sea[l], &|l| heights[l]).max(0.1)
        }).collect();
        let sea = wet;
        // Each lake's cells level with the lowest of them, and a dried basin's lowest cell.
        let together = |of: &dyn Fn(usize) -> bool| {
            let (mut seen, mut all) = (vec![false; p.len()], vec![]);
            for first in 0..p.len() {
                if seen[first] || !of(first) { continue; }
                seen[first] = true;
                let (mut group, mut i) = (vec![first], 0);
                while i < group.len() {
                    for &l in &links[group[i]] { if !seen[l] && of(l) { seen[l] = true; group.push(l); } }
                    i += 1;
                }
                all.push(group);
            }
            all
        };
        for basin in together(&|k| shut[k] && !sea[k]) {
            if basin.iter().all(|&k| depth[k] == 0.) { depth[basin.into_iter().min_by(|&a, &b| z[a].total_cmp(&z[b]).then(a.cmp(&b))).unwrap()] = SHALLOW.1; }
        }
        let lake: Vec<bool> = depth.iter().zip(&sea).map(|(&d, &s)| d > 0. && !s).collect();
        for group in together(&|k| lake[k]) {
            let level = group.iter().map(|&k| z[k]).fold(f64::INFINITY, f64::min);
            for k in group { z[k] = level; }
        }
        // All of it joined to the sea, the world's edge or a lake that doesn't spill, by the
        // lowest ways, cut through what stands in them (`join`).
        let end = |k: usize| sea[k] || edge(k) || (lake[k] && shut[k]);
        let mut closed: Vec<bool> = (0..z.len()).map(end).collect();
        let (mut by, mut rank) = (vec![usize::MAX; z.len()], vec![0; z.len()]);
        let mut heap: BinaryHeap<Reverse<Entry>> = (0..z.len()).filter(|&k| closed[k]).map(|k| Reverse(Entry(z[k], k))).collect();
        while let Some(Reverse(Entry(spill, k))) = heap.pop() {
            for &l in &links[k] {
                if closed[l] { continue; }
                (closed[l], by[l]) = (true, k);
                let high = z[l].max(spill);
                join(l, &mut z, &by, &p, &|a| lake[a] || end(a), LEAST_FALL);
                heap.push(Reverse(Entry(high, l)));
                if !lake[l] { continue; }
                // All the lake by the one way out.
                let (mut all, mut i) = (vec![l], 0);
                while i < all.len() {
                    let a = all[i];
                    for &b in &links[a] {
                        if lake[b] && !closed[b] { (closed[b], by[b], z[b], rank[b]) = (true, a, z[l], rank[a] + 1); heap.push(Reverse(Entry(high, b))); all.push(b); }
                    }
                    i += 1;
                }
            }
        }
        let to: Vec<Option<usize>> = (0..z.len()).map(|k| if end(k) { None } else if lake[k] { Some(by[k]) } else { steepest(k, &z, &p, &links[k]) }).collect();
        let mut area: Vec<f64> = sea.iter().map(|&s| if s { 0. } else { spacing * spacing }).collect();
        let mut down: Vec<usize> = (0..z.len()).filter(|&k| !sea[k]).collect();
        down.sort_by(|&a, &b| z[b].total_cmp(&z[a]).then(rank[b].cmp(&rank[a])).then(a.cmp(&b)));
        for k in down { if let Some(l) = to[k] && !sea[l] { area[l] += area[k]; } }
        let nodes = (0..z.len()).map(|k| {
            let fall = to[k].map_or(0., |l| (z[k] - z[l].max(0.)) / dist(p[k], p[l]));
            let steep = (fall * area[k].powf(CONCAVITY)).clamp(STEEPNESS.0, STEEPNESS.1);
            Node { p: p[k], z: z[k], to: to[k].map(cell), area: area[k], sea: sea[k], lake: lake[k], depth: if lake[k] { depth[k] } else { 0. }, steepness: steep, glaciated: iced[k] }
        }).collect();
        World { grid, root: Root { n, spacing, nodes }, trunks: HashMap::default(), regions: HashMap::default(), parents: HashMap::default(), gates: HashMap::default(), work: Work::default() }
    }

    /// A world refined from a simulated landscape (a patch): its ground, its lakes, those that
    /// spill and those that dry first, and where its ice has been.
    pub fn of(seed: u64, terrain: &crate::terrain::simulation::Terrain) -> World {
        let crate::terrain::domain::Layout::Patch { n, spacing, .. } = terrain.domain.layout else { panic!("a patch: the whole planet isn't refined yet") };
        let (flow, basins) = (terrain.route(), terrain.basins());
        let water: Vec<f64> = (0..n * n).map(|k| if basins.closed[k] { basins.water[k] } else { flow.filled[k] - terrain.bed[k] - terrain.ice[k] }).collect();
        // Ice now, or enough till to have been left by it.
        let glaciated: Vec<f64> = (0..n * n).map(|k| ((terrain.ice[k] + terrain.till[k]) / 10.).clamp(0., 1.)).collect();
        World::new(seed, n, spacing, &Land { heights: &terrain.bed, sea: &terrain.sea, glaciated: Some(&glaciated), water: Some(&water), closed: Some(&basins.closed) })
    }

    pub fn spacing(&self, level: u32) -> f64 { self.grid.spacing(level) }

    /// The cell of a level about a point of the world.
    pub fn cell_at(&self, level: u32, p: [f64; 2]) -> Cell { self.grid.under(level, self.grid.unbent(p)) }

    /// The height of the land (or the sea's bed) at a point, smoothly between a level's cells;
    /// None beyond the world's edge.
    pub fn height(&mut self, level: u32, p: [f64; 2]) -> Option<f64> { self.look(level, p).map(|t| t.1) }

    /// The cell about a point, and the height there as `height` has it: finding where a point is
    /// on the grid is most of the work of either.
    pub fn look(&mut self, level: u32, p: [f64; 2]) -> Option<(Cell, f64)> {
        let (q, s) = (self.grid.unbent(p), self.spacing(level));
        let y = q[1] / s - 0.5;
        let j = y.floor() as i64;
        let mut row = |j: i64| {
            let x = q[0] / s - 0.5 - shift(j);
            let (i, u) = (x.floor() as i64, x - x.floor());
            Some(self.node(level, (i, j))?.z * (1. - u) + self.node(level, (i + 1, j))?.z * u)
        };
        let v = y - j as f64;
        let z = row(j)? * (1. - v) + row(j + 1)? * v;
        Some((self.grid.under(level, q), z))
    }

    /// Smooth noise over the world, 0 to 1, varying over `scale` metres; salts from 5000 are free.
    pub fn noise(&self, salt: u64, p: [f64; 2], scale: f64) -> f64 { self.grid.noise(salt, p, scale) }

    /// The seed the world is refined by.
    pub fn seed(&self) -> u64 { self.grid.seed }

    /// The cells that refine a cell, at the level below it, with their land.
    pub fn finer(&mut self, level: u32, c: Cell) -> Rc<BTreeMap<Cell, Node>> {
        if self.node(level, c).is_none() { return Rc::default(); }
        self.region(level, c)
    }

    /// The level whose cells are the first to be no wider than this, metres.
    pub fn level_for(&self, spacing: f64) -> u32 { (0..).find(|&l| self.spacing(l) <= spacing).unwrap() }

    /// The cell of the level above that a cell refines.
    pub fn parent(&mut self, level: u32, c: Cell) -> Cell {
        if let Some(&p) = self.parents.get(&(level, c)) { return p; }
        let up = self.grid.parent(level, c);
        self.parents.insert((level, c), up);
        up
    }

    /// A cell's land; None beyond the world's edge.
    pub fn node(&mut self, level: u32, c: Cell) -> Option<Node> {
        if level == 0 {
            let n = self.root.n;
            return (c.0 >= 0 && c.1 >= 0 && c.0 < n && c.1 < n).then(|| self.root.nodes[(c.1 * n + c.0) as usize]);
        }
        let up = self.parent(level, c);
        self.node(level - 1, up)?;
        self.region(level - 1, up).get(&c).copied()
    }

    fn adjoin(&self, level: u32, a: Cell, b: Cell) -> bool {
        self.grid.adjoin(&self.grid.members(level, a), &self.grid.members(level, b))
    }

    /// How high the country stands at points about a cell: the heights of the cells about it,
    /// smoothly.
    fn country(&mut self, level: u32, c: Cell, points: &[[f64; 2]]) -> Vec<f64> {
        let s = self.grid.spacing(level);
        let near: Vec<([f64; 2], f64)> = (-2..=2).flat_map(|j| (-2..=2).map(move |i| (c.0 + i, c.1 + j))).filter_map(|d| self.node(level, d)).map(|o| (o.p, o.z.max(0.))).collect();
        points.iter().map(|&p| {
            let (mut sum, mut total) = (0., 1e-12);
            for &(q, z) in &near { let w = (1. - (dist(p, q) / (1.6 * s)).powi(2)).max(0.).powi(2); sum += w * z; total += w; }
            sum / total
        }).collect()
    }

    /// Where the water of cell `a` runs into `b`, which it drains to: the last of `a`'s region
    /// and the first of `b`'s.
    fn gate(&mut self, level: u32, a: Cell, b: Cell) -> (Cell, Cell) {
        if let Some(&g) = self.gates.get(&(level, a)) { return g; }
        let g = self.find_gate(level, a, b);
        self.gates.insert((level, a), g);
        g
    }

    fn find_gate(&mut self, level: u32, a: Cell, b: Cell) -> (Cell, Cell) {
        let g = self.grid.clone();
        let (p, q) = (g.point(level, a), g.point(level, b));
        let mid = [(p[0] + q[0]) / 2., (p[1] + q[1]) / 2.];
        let fine = g.spacing(level + 1);
        let members = g.members(level, a);
        let points: Vec<[f64; 2]> = members.iter().map(|&f| g.point(level + 1, f)).collect();
        // Through low ground rather than high.
        let high = self.country(level, a, &points);
        let mut best: Option<(f64, Cell, Cell)> = None;
        for (&c, high) in members.iter().zip(high) {
            for d in about(c) {
                if self.parent(level + 1, d) != b || !self.adjoin(level + 1, c, d) { continue; }
                let (u, v) = (g.point(level + 1, c), g.point(level + 1, d));
                let off = dist([(u[0] + v[0]) / 2., (u[1] + v[1]) / 2.], mid) + 1.5 * fine * unit(hash(g.draw(2, level, c), g.draw(2, level, d))) + LOW.0 * high;
                if best.is_none_or(|t| (off, c, d) < t) { best = Some((off, c, d)); }
            }
        }
        if let Some((_, c, d)) = best { return (c, d); }
        // Regions that don't touch (a piece cut off and joined again, `trunk`; about one in a
        // thousand): over the cell between, where they are nearest.
        let (m, n) = (g.members(level, a), g.members(level, b));
        let far = |t: &(Cell, Cell)| dist(g.point(level + 1, t.0), g.point(level + 1, t.1));
        m.iter().flat_map(|&c| n.iter().map(move |&d| (c, d))).min_by(|s, t| far(s).total_cmp(&far(t)).then(s.cmp(t))).unwrap()
    }

    fn trunk(&mut self, level: u32, c: Cell) -> Rc<Trunk> {
        if let Some(t) = self.trunks.get(&(level, c)) { return t.clone(); }
        self.work.trunks += 1;
        let g = self.grid.clone();
        let node = self.node(level, c).expect("a trunk of a cell in the world");
        let cells = g.members(level, c).to_vec();
        let points: Vec<[f64; 2]> = cells.iter().map(|&f| g.point(level + 1, f)).collect();
        let at: HashMap<Cell, usize> = cells.iter().enumerate().map(|(k, &f)| (f, k)).collect();
        let (mut links, mut water, mut inflow) = (vec![vec![]; cells.len()], vec![], vec![]);
        if !node.sea {
            for (k, &f) in cells.iter().enumerate() {
                for d in about(f) {
                    if let Some(&l) = at.get(&d) && self.adjoin(level + 1, f, d) { links[k].push(l); }
                }
            }
            let (out, next) = match node.to {
                Some(to) => { let (a, b) = self.gate(level, c, to); (at[&a], Some(b)) }
                None => ((0..cells.len()).min_by(|&a, &b| dist(points[a], node.p).total_cmp(&dist(points[b], node.p))).unwrap(), None),
            };
            // From the gate out, the cheapest way to every cell; parts of the region cut off
            // from it (a few cells in many thousands) joined where they are nearest.
            // Not along the region's border, where a lower valley may be close by.
            let border: Vec<f64> = cells.iter().map(|&f| if sides(f).iter().any(|d| !at.contains_key(d)) { 2. } else { 1. }).collect();
            let high: Vec<f64> = self.country(level, c, &points).into_iter().map(|h| LOW.1 * (h - node.z).max(0.) / g.spacing(level)).collect();
            let cost = |a: usize, b: usize| {
                let (x, y) = (g.draw(3, level + 1, cells[a]), g.draw(3, level + 1, cells[b]));
                dist(points[a], points[b]) * (0.4 + 1.6 * unit(hash(x.min(y), x.max(y)))) * (border[a] + border[b] + high[a] + high[b])
            };
            let (far, down) = loop {
                let (mut far, mut down) = (vec![f64::INFINITY; cells.len()], vec![usize::MAX; cells.len()]);
                let mut heap = BinaryHeap::from([Reverse(Entry(0., out))]);
                far[out] = 0.;
                while let Some(Reverse(Entry(d, k))) = heap.pop() {
                    if d > far[k] { continue; }
                    for &l in &links[k] {
                        let e = d + cost(k, l);
                        if e < far[l] { far[l] = e; down[l] = k; heap.push(Reverse(Entry(e, l))); }
                    }
                }
                let cut = (0..cells.len()).filter(|&a| far[a].is_infinite()).flat_map(|a| (0..cells.len()).map(move |b| (a, b)))
                    .filter(|&(_, b)| far[b].is_finite()).min_by(|s, t| dist(points[s.0], points[s.1]).total_cmp(&dist(points[t.0], points[t.1])).then(s.cmp(t)));
                let Some((a, b)) = cut else { break (far, down) };
                self.work.mended += 1;
                links[a].push(b);
                links[b].push(a);
            };
            debug_assert!(far.iter().all(|f| f.is_finite()));
            // How far each cell is from the gate out along its way, and how steeply the water
            // falls there: as gently as the gentlest way through it wants.
            let length = |mut k: usize| { let mut s = 0.; while k != out { s += dist(points[k], points[down[k]]); k = down[k]; } s };
            let mut fall: BTreeMap<usize, f64> = BTreeMap::from([(out, f64::INFINITY)]);
            for d in about(c) {
                let Some(up) = self.node(level, d) else { continue };
                if up.to != Some(c) { continue; }
                let (a, b) = self.gate(level, d, c);
                let mut k = at[&b];
                inflow.push((k, up.area));
                let rate = (up.z - node.z) / (length(k) + dist(g.point(level + 1, a), points[k]));
                loop {
                    let f = fall.entry(k).or_insert(f64::INFINITY);
                    *f = f.min(rate);
                    if k == out { break; }
                    k = down[k];
                }
            }
            // What runs through each of the trunk's cells, and how steeply it goes on.
            let mut through: BTreeMap<usize, f64> = fall.keys().map(|&k| (k, 0.)).collect();
            for &(b, a) in &inflow { let mut k = b; loop { *through.get_mut(&k).unwrap() += a; if k == out { break; } k = down[k]; } }
            let on = node.to.and_then(|d| self.node(level, d)).map_or(0.01, |n| (node.z - n.z.max(0.)) / dist(node.p, n.p));
            let to = |k: usize| if k == out { next } else { Some(cells[down[k]]) };
            if node.lake {
                water = (0..cells.len()).map(|k| Water { k, z: node.z, to: to(k), lake: true, floor: 0. }).collect();
            } else {
                water = fall.iter().map(|(&k, &f)| {
                    let (z, f) = if k == out { (node.z, on) } else { (node.z + f * length(k), f) };
                    let wide = FLOOR * (through[&k] / 1e6).sqrt() * (0.01 / f.max(1e-6)).sqrt().clamp(0.3, 4.);
                    Water { k, z, to: to(k), lake: false, floor: wide.min(0.5 * g.spacing(level)) }
                }).collect();
                self.flood(level, c, &node, &cells, &points, &links, &mut water);
            }
        }
        let t = Rc::new(Trunk { cells, points, links, water, inflow, sea: node.sea });
        self.trunks.insert((level, c), t.clone());
        t
    }

    /// Perhaps a lake on a region's trunk, held at the height of the river where it leaves: the
    /// cells about there, and its outlet the only way out.
    #[allow(clippy::too_many_arguments)]
    fn flood(&mut self, level: u32, c: Cell, node: &Node, cells: &[Cell], points: &[[f64; 2]], links: &[Vec<usize>], water: &mut Vec<Water>) {
        let h = self.grid.draw(6, level, c);
        if unit(h) >= LAKES.0 + (LAKES.1 - LAKES.0) * node.glaciated { return; }
        let outlet = water[(unit(hash(h, 1)) * water.len() as f64) as usize];
        let index = |f: Cell| cells.iter().position(|&e| e == f);
        // What of the trunk runs into the outlet, and which way each of it goes.
        let next: BTreeMap<usize, usize> = water.iter().filter_map(|w| Some((w.k, index(w.to?)?))).collect();
        let way = |mut k: usize| { let mut v = vec![k]; while k != outlet.k { k = *next.get(&k)?; v.push(k); } Some(v) };
        let reach = self.grid.spacing(level) * (0.3 + 0.4 * unit(hash(h, 2)));
        let near = |k: usize| dist(points[k], points[outlet.k]) < reach;
        let trunk: BTreeMap<usize, bool> = water.iter().map(|w| (w.k, near(w.k) && way(w.k).is_some())).collect();
        let mut flooded: Vec<(usize, Option<Cell>)> = vec![(outlet.k, outlet.to)];
        for k in trunk.iter().filter(|t| *t.1).flat_map(|t| way(*t.0).unwrap()) {
            if flooded.iter().all(|f| f.0 != k) { flooded.push((k, Some(cells[next[&k]]))); }
        }
        // Not beside a region that comes lower than it.
        let low: Vec<Cell> = about(c).filter(|&d| self.node(level, d).is_some_and(|n| n.z < outlet.z)).collect();
        // Nor beside the river lower down.
        let on: Vec<bool> = (0..cells.len()).map(|k| links[k].iter().all(|l| *l == outlet.k || water.iter().all(|w| w.k != *l || w.z >= outlet.z))).collect();
        let sound: Vec<bool> = cells.iter().zip(on).map(|(&f, on)| on && sides(f).iter().all(|&d| index(d).is_some() || !low.contains(&self.parent(level + 1, d)))).collect();
        let mut i = 0;
        while i < flooded.len() {
            let k = flooded[i].0;
            for &l in &links[k] {
                if near(l) && sound[l] && !trunk.contains_key(&l) && flooded.iter().all(|f| f.0 != l) { flooded.push((l, Some(cells[k]))); }
            }
            i += 1;
        }
        if flooded.len() < 2 { return; }
        water.retain(|w| flooded.iter().all(|f| f.0 != w.k));
        water.extend(flooded.into_iter().map(|(k, to)| Water { k, z: outlet.z, to, lake: true, floor: 0. }));
    }

    /// How steeply a cell's valley sides rise at the next level, as the channels there do by
    /// Flint's law.
    fn rise(&self, level: u32, node: &Node) -> f64 {
        (SIDES * node.steepness * self.spacing(level + 1).powi(2).max(HEADWATER).powf(-CONCAVITY)).min(STEEPEST)
    }

    /// The land of a cell's region at the next level.
    fn region(&mut self, level: u32, c: Cell) -> Rc<BTreeMap<Cell, Node>> {
        if let Some(r) = self.regions.get(&(level, c)) { return r.clone(); }
        self.work.regions += 1;
        let g = self.grid.clone();
        let node = self.node(level, c).expect("a region of a cell in the world");
        let t = self.trunk(level, c);
        let s = g.spacing(level);
        // The cells two about it: what its land is made of.
        let near: Vec<(Cell, Node)> = (-2..=2).flat_map(|j| (-2..=2).map(move |i| (c.0 + i, c.1 + j))).filter_map(|d| Some((d, self.node(level, d)?))).collect();
        let blend = |p: [f64; 2], of: &dyn Fn(usize) -> Option<f64>| {
            let (mut sum, mut total) = (0., 0.);
            for (k, (_, o)) in near.iter().enumerate() {
                let w = (1. - (dist(p, o.p) / (1.6 * s)).powi(2)).max(0.).powi(2);
                if w > 0. && let Some(v) = of(k) { sum += w * v; total += w; }
            }
            sum / total.max(1e-12)
        };
        let n = t.cells.len();
        let out: BTreeMap<Cell, Node> = if node.sea {
            (0..n).map(|k| (t.cells[k], Node { p: t.points[k], z: blend(t.points[k], &|q| near[q].1.sea.then_some(near[q].1.z)).min(-0.5), to: None, area: 0., sea: true, lake: false, depth: 0., steepness: node.steepness, glaciated: node.glaciated })).collect()
        } else {
            let rises: Vec<f64> = near.iter().map(|(_, o)| self.rise(level, o)).collect();
            // And between a high valley and a low one beside it, steeply enough to come up to
            // the high one's floor: about the middle of the two, as both of them see it.
            let mut walls: Vec<([f64; 2], f64)> = vec![];
            for (k, (d, o)) in near.iter().enumerate() {
                for (e, q) in &near[k + 1..] {
                    if (d.0 - e.0).abs().max((d.1 - e.1).abs()) > 1 { continue; }
                    let apart = dist(o.p, q.p);
                    walls.push(([(o.p[0] + q.p[0]) / 2., (o.p[1] + q.p[1]) / 2.], OVER * (o.z.max(0.) - q.z.max(0.)).abs() / apart));
                }
            }
            let mut springs: Vec<([f64; 2], f64, f64)> = vec![];
            for &(d, _) in &near {
                let u = self.trunk(level, d);
                if u.sea { springs.extend(u.points.iter().map(|&p| (p, 0., 0.))); } else { springs.extend(u.water.iter().map(|w| (u.points[w.k], w.z, w.floor))); }
            }
            // A river's floor reaches less far where the country beside it stands higher.
            let country: Vec<f64> = t.points.iter().map(|&p| blend(p, &|q| Some(near[q].1.z.max(0.)))).collect();
            let floor = |k: usize, h: f64, floor: f64| floor * (1. - (country[k] - h) / (0.1 * s)).clamp(0., 1.);
            let steepness: Vec<f64> = t.points.iter().enumerate().map(|(k, &p)| {
                let laid = springs.iter().map(|&(q, h, f)| { let f = floor(k, h, f); if f > 0. { (1.5 - dist(p, q) / f).clamp(0., 1.) } else { 0. } }).fold(0., f64::max);
                blend(p, &|q| Some(near[q].1.steepness)) * (1. - laid * (1. - LAID))
            }).collect();
            // Where the cells are too small for channels of their own, hillsides: evenly between
            // the water about them rather than up from it.
            let hill = (1.5 - (s * s / HEADWATER).log10()).clamp(0., 1.);
            let mut z: Vec<f64> = t.points.iter().enumerate().map(|(k, &p)| {
                let rise = blend(p, &|q| (!near[q].1.sea).then_some(rises[q])) * (0.6 + 0.8 * g.noise(4, p, 0.7 * s));
                let rise = walls.iter().map(|&(m, w)| w * (1. - (dist(p, m) / s).powi(2)).max(0.)).fold(rise, f64::max);
                let up = springs.iter().map(|&(q, h, f)| { let (d, floor) = (dist(p, q), floor(k, h, f)); h + FLOOR_RISE * d.min(floor) + rise * (d - floor).max(0.) }).fold(f64::INFINITY, f64::min);
                if hill == 0. { return up; }
                let near = springs.iter().map(|&(q, h, _)| {
                    let (x, y) = ((q[0] - p[0]) / s, (q[1] - p[1]) / s);
                    let d = x * x + y * y;
                    ([x, y], h - country[k], (1. - d / 2.56).max(0.).powi(2) / (d + 0.02))
                });
                up + hill * (country[k] + plane(near) - up)
            }).collect();
            // A region beside this keeps its water above its own way out, however low this is: so
            // the land climbs towards what stands there, rather than end below a cliff.
            // And a lake, in this region or beside it, has banks.
            let fine = g.spacing(level + 1);
            let shores: Vec<([f64; 2], f64)> = about(c).chain([c]).filter(|&d| self.node(level, d).is_some()).collect::<Vec<_>>().into_iter()
                .flat_map(|d| { let u = self.trunk(level, d); u.water.iter().filter(|w| w.lake).map(|w| (u.points[w.k], w.z)).collect::<Vec<_>>() }).collect();
            let beside: Vec<(f64, Rc<Trunk>)> = about(c).filter_map(|d| {
                let o = self.node(level, d).filter(|o| !o.sea && o.z > node.z)?;
                Some((o.z, self.trunk(level, d)))
            }).collect();
            for (v, &p) in z.iter_mut().zip(&t.points) {
                for (h, u) in &beside {
                    let d = u.points.iter().map(|&q| dist(q, p)).fold(f64::INFINITY, f64::min);
                    *v = v.max(h - STAND * d);
                }
                for &(q, h) in &shores { *v = v.max(h + BANK - STAND * (dist(q, p) - 1.7 * fine).max(0.)); }
            }
            let mut to: Vec<Option<Cell>> = vec![None; n];
            // Every cell joined to the trunk by the lowest way (Priority-Flood); and where that
            // climbs, cut through rather than filled, which would leave flats and steps, as
            // Lindsay (2016) breaches them. Only what lies below the trunk itself is raised.
            let (mut closed, mut down) = (vec![false; n], vec![usize::MAX; n]);
            let least = 0.3 * self.rise(level, &node);
            let mut heap = BinaryHeap::new();
            for w in &t.water {
                let (k, h) = (w.k, w.z);
                (z[k], to[k], closed[k]) = (h, w.to, true);
                heap.push(Reverse(Entry(h, k)));
            }
            while let Some(Reverse(Entry(spill, k))) = heap.pop() {
                for &l in &t.links[k] {
                    if closed[l] { continue; }
                    (closed[l], down[l]) = (true, k);
                    heap.push(Reverse(Entry(z[l].max(spill), l)));
                    join(l, &mut z, &down, &t.points, &|a| down[a] == usize::MAX, least);
                }
            }
            let (mut trunk, mut lake) = (vec![false; n], vec![false; n]);
            for w in &t.water { trunk[w.k] = true; lake[w.k] = w.lake; }
            for k in 0..n { if !trunk[k] { to[k] = steepest(k, &z, &t.points, &t.links[k]).map(|l| t.cells[l]); } }
            let own = (node.area - t.inflow.iter().map(|i| i.1).sum::<f64>()) / n as f64;
            let mut area = vec![own; n];
            for &(k, a) in &t.inflow { area[k] += a; }
            let on: Vec<Option<usize>> = to.iter().map(|d| t.cells.iter().position(|&e| Some(e) == *d)).collect();
            // Upstream first: on a lake, by how many cells there are to go.
            let left: Vec<usize> = (0..n).map(|k| { let (mut a, mut steps) = (k, 0); while let Some(b) = on[a] { a = b; steps += 1; } steps }).collect();
            let mut order: Vec<usize> = (0..n).collect();
            order.sort_by(|&a, &b| left[b].cmp(&left[a]).then(a.cmp(&b)));
            for k in order { if let Some(l) = on[k] { area[l] += area[k]; } }
            // A lake deepens from its shore; within one, as the cells about it are deep.
            let depth = |k: usize| {
                if !lake[k] { return 0.; }
                let shelf = (0..n).filter(|&l| !lake[l]).map(|l| dist(t.points[k], t.points[l])).fold(0.5 * s, f64::min) * SHELVING;
                if node.lake { blend(t.points[k], &|q| Some(near[q].1.depth)).max(0.5) } else { shelf }
            };
            (0..n).map(|k| (t.cells[k], Node { p: t.points[k], z: z[k], to: to[k], area: area[k], sea: false, lake: lake[k], depth: depth(k), steepness: steepness[k], glaciated: node.glaciated })).collect()
        };
        let r = Rc::new(out);
        self.regions.insert((level, c), r.clone());
        r
    }
}

/// Let a cell drain the way given (each cell's next): cut down what stands higher on it, as far
/// as a cell lower than it, or one that is `fixed`; if that isn't lower, raise the cell to fall to
/// it, `least` steeply.
fn join(l: usize, z: &mut [f64], way: &[usize], p: &[[f64; 2]], fixed: &dyn Fn(usize) -> bool, least: f64) {
    let (mut passed, mut a) = (vec![(l, 0.)], l);
    loop {
        let far = passed.last().unwrap().1 + dist(p[a], p[way[a]]);
        a = way[a];
        passed.push((a, far));
        if fixed(a) || z[a] + LEAST_FALL * far < z[l] { break; }
    }
    let far = passed.last().unwrap().1;
    if z[a] + LEAST_FALL * far >= z[l] { z[l] = z[a] + least.max(2. * LEAST_FALL) * far; }
    let (low, high) = (z[a], z[l]);
    for &(b, d) in &passed[1..passed.len() - 1] { z[b] = z[b].min(high + (low - high) * d / far); }
}

/// Of a cell's neighbours, the one the land falls to most steeply.
fn steepest(k: usize, z: &[f64], p: &[[f64; 2]], links: &[usize]) -> Option<usize> {
    links.iter().filter(|&&l| z[l] < z[k]).max_by(|&&a, &&b| {
        let fall = |l: usize| (z[k] - z[l]) / dist(p[k], p[l]);
        fall(a).total_cmp(&fall(b)).then(b.cmp(&a))
    }).copied()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A coarse land: an island of hills, `n` cells of 16 km a side, in the sea.
    pub(crate) fn island(seed: u64, n: usize) -> World {
        let g = Grid::new(77, 1.);
        let (mut h, mut sea) = (vec![], vec![]);
        for k in 0..n * n {
            let (x, y) = ((k % n) as f64, (k / n) as f64);
            let out = ((x / n as f64 - 0.5).hypot(y / n as f64 - 0.5)) * 2.;
            let v = 900. * (1. - out * 1.15) + 1500. * (g.noise(9, [x, y], 5.) - 0.45) * (1. - out) + 300. * (g.noise(8, [x, y], 2.) - 0.5);
            h.push(v);
            sea.push(v < 0.);
        }
        World::new(seed, n, 16000., &Land { heights: &h, sea: &sea, ..Land::default() })
    }

    fn window(w: &mut World, level: u32, a: Cell, size: i64) -> Vec<Option<Node>> {
        (0..size * size).map(|k| w.node(level, (a.0 + k % size, a.1 + k / size))).collect()
    }

    /// The finer cell that carries a coarse cell's water out.
    fn way_out(w: &mut World, level: u32, c: Cell) -> (Cell, Node) {
        let region = w.region(level, c);
        *region.iter().filter(|(_, n)| n.to.is_none_or(|t| !region.contains_key(&t))).map(|(c, n)| (*c, *n)).collect::<Vec<_>>().first().expect("a way out")
    }

    #[test]
    fn test_the_world_is_the_same_whatever_is_asked_first_and_from_wherever() {
        let (level, at, size) = (4, (2000, 2050), 24);
        let mut a = island(1, 16);
        let first = window(&mut a, level, at, size);
        let alone = a.work;
        let mut b = island(1, 16);
        for (l, c) in [(4, (1900, 2000)), (2, (100, 120)), (4, (2030, 2040)), (3, (505, 515))] { window(&mut b, l, c, 30); }
        assert!(window(&mut b, level, at, size) == first, "another way there, another world");
        // Cell by cell, backwards.
        let mut c = island(1, 16);
        for k in (0..size * size).rev() { assert_eq!(c.node(level, (at.0 + k % size, at.1 + k / size)), first[k as usize]); }
        assert!(window(&mut island(2, 16), level, at, size) != first, "the seed changes nothing");
        println!("{} cells, 62 m apart, from {:?}", size * size, alone);
        assert!(alone.regions < 600, "not so lazy: {:?}", alone);
    }

    #[test]
    fn test_water_runs_down_to_the_sea_at_every_level() {
        let mut w = island(3, 16);
        let mut longest = 0;
        for (level, at, size) in [(0, (0, 0), 16), (1, (0, 0), 64), (2, (80, 80), 60), (3, (480, 500), 60), (4, (2000, 2050), 40)] {
            for k in 0..size * size {
                let mut c = (at.0 + k % size, at.1 + k / size);
                let Some(mut n) = w.node(level, c) else { continue };
                if k % 7 != 0 && level > 1 { if let Some(d) = n.to { let m = w.node(level, d).unwrap(); assert!(m.z < n.z || (n.lake && m.lake && m.z == n.z)); } continue; }
                let mut steps = 0;
                while let Some(to) = n.to {
                    let m = w.node(level, to).expect("drains within the world");
                    assert!(m.z < n.z || (n.lake && m.lake && m.z == n.z), "level {}: {:?} at {} runs up to {:?} at {}", level, c, n.z, to, m.z);
                    assert!(m.sea || m.area > n.area, "level {}: {:?} loses water to {:?}: {} {}", level, c, to, n.area, m.area);
                    (c, n) = (to, m);
                    steps += 1;
                    assert!(steps < 100_000, "round and round");
                }
                longest = longest.max(steps);
                let up = (0..level).rev().fold(c, |q, l| w.parent(l + 1, q));
                assert!(n.sea || up.0 == 0 || up.1 == 0 || up.0 == 15 || up.1 == 15, "level {}: {:?} ends inland", level, c);
            }
        }
        println!("the longest way down {} cells; {:?}", longest, w.work);
    }

    #[test]
    fn test_a_river_is_one_river_at_every_level() {
        let mut w = island(5, 16);
        let mut checked = 0;
        for (level, at, size) in [(0, (0, 0), 16), (1, (10, 10), 40), (2, (110, 110), 24), (3, (500, 510), 20)] {
            for k in 0..size * size {
                let c = (at.0 + k % size, at.1 + k / size);
                let Some(n) = w.node(level, c).filter(|n| !n.sea) else { continue };
                let (_, out) = way_out(&mut w, level, c);
                // The same water at the same height, and on to the same neighbour.
                assert!((out.area / n.area - 1.).abs() < 1e-9 && out.z == n.z, "{:?}: {:?} {:?}", c, n, out);
                assert_eq!(out.to.map(|d| w.parent(level + 1, d)), n.to);
                checked += 1;
            }
        }
        println!("{} cells, {:?}", checked, w.work);
        assert!(w.work.mended * 50 < w.work.trunks, "{:?}", w.work);
    }

    #[test]
    fn test_no_coarse_cell_shows_in_the_finer_land() {
        // No cliffs along coarse cells' borders. (Not as against the slopes within them: land
        // rough throughout passes that.)
        let mut w = island(4, 16);
        let (mut within, mut across) = (vec![], vec![]);
        let (at, size, level) = ((2000, 1960), 110, 4);
        for k in 0..size * size {
            let c = (at.0 + k % size, at.1 + k / size);
            let Some(n) = w.node(level, c).filter(|n| !n.sea) else { continue };
            for d in [(c.0 + 1, c.1), (c.0, c.1 + 1)] {
                let Some(m) = w.node(level, d).filter(|m| !m.sea) else { continue };
                let slope = (n.z - m.z).abs() / dist(n.p, m.p);
                let (p, q) = ((w.parent(level, c)), w.parent(level, d));
                if w.parent(level - 1, p) == w.parent(level - 1, q) { within.push(slope) } else { across.push(slope) }
            }
        }
        let at = |v: &mut Vec<f64>, q: f64| { v.sort_by(f64::total_cmp); v[(q * (v.len() - 1) as f64) as usize] };
        let (w5, a5, w9, a9) = (at(&mut within, 0.5), at(&mut across, 0.5), at(&mut within, 0.98), at(&mut across, 0.98));
        println!("slopes: median {:.3} within, {:.3} across; 98th percentile {:.3}, {:.3}", w5, a5, w9, a9);
        assert!(a5 < 0.4 && a9 < 1.5 && w5 < 0.3);
    }

    #[test]
    fn test_lakes_are_level_keep_their_shores_and_have_one_way_out() {
        let (mut lakes, mut wet, mut land, mut beside, mut below) = (0, 0, 0, 0, 0);
        for seed in 1..4 {
            let mut w = island(seed, 16);
            let (at, size, level) = ((420, 420), 160, 3);
            let mut seen = std::collections::BTreeSet::new();
            for k in 0..size * size {
                let c = (at.0 + k % size, at.1 + k / size);
                let Some(n) = w.node(level, c).filter(|n| !n.sea) else { continue };
                land += 1;
                if !n.lake { continue; }
                wet += 1;
                assert!(n.depth > 0.);
                // Still a lake, and as high, a level down.
                if k % 11 == 0 { assert!(w.region(level, c).values().all(|m| m.lake && m.z == n.z)); }
                if !seen.insert(c) { continue; }
                let (mut all, mut i, mut out) = (vec![c], 0, 0);
                while i < all.len() {
                    let a = all[i];
                    let na = w.node(level, a).unwrap();
                    if na.to.is_none_or(|d| { let m = w.node(level, d).unwrap(); !m.lake || m.z != na.z }) { out += 1; }
                    for d in about(a) {
                        if !w.adjoin(level, a, d) { continue; }
                        let Some(m) = w.node(level, d) else { continue };
                        if m.lake && m.z == n.z { if seen.insert(d) { all.push(d); } } else { beside += 1; if Some(d) != na.to && m.z < n.z { below += 1; } }
                    }
                    i += 1;
                }
                assert_eq!(out, 1, "a lake of {} cells with {} ways out, {:?}", all.len(), out, n);
                lakes += 1;
            }
        }
        let (share, leaks) = (wet as f64 / land as f64, below as f64 / beside as f64);
        println!("{} lakes, {:.4} of the land; {:.4} of their shores lower than they are", lakes, share, leaks);
        assert!(lakes > 20 && share > 0.002 && share < 0.05);
        assert!(leaks < 0.05, "{}", leaks);
    }

    #[test]
    fn test_rivers_dont_follow_the_grid() {
        // Directions of rivers over 24 steps, a coarse cell or two, as angles doubled and
        // doubled: their mean is no length where no direction is favoured, 1 where all run along
        // the grid's rows and columns. And by sixes, as the rows' offsets might favour.
        let (mut sums, mut all) = ([[0.; 2]; 2], 0.);
        for seed in 1..13 {
            let mut w = island(seed, 16);
            let (at, size, level) = ((400, 400), 180, 3);
            for k in 0..size * size {
                let Some(n) = w.node(level, (at.0 + k % size, at.1 + k / size)).filter(|n| !n.sea) else { continue };
                if n.area < 100. * w.spacing(level).powi(2) { continue; }
                let mut m = n;
                for _ in 0..24 { if let Some(d) = m.to { m = w.node(level, d).unwrap(); } }
                let a = (m.p[1] - n.p[1]).atan2(m.p[0] - n.p[0]);
                for (s, t) in sums.iter_mut().zip([4., 6.]) { s[0] += (t * a).cos(); s[1] += (t * a).sin(); }
                all += 1.;
            }
        }
        let [four, six] = sums.map(|s| s[0].hypot(s[1]) / all);
        println!("{} along: by fours {:.3}, by sixes {:.3}", all, four, six);
        assert!(four < 0.1 && six < 0.1, "{} {}", four, six);
    }

    #[test]
    fn test_the_plane_isnt_folded() {
        let g = Grid::new(6, 16000.);
        let mut least = f64::INFINITY;
        for k in 0..200_000u64 {
            let (x, y) = (unit(hash(1, k)) * 256000., unit(hash(2, k)) * 256000.);
            let (o, a, b) = (g.bent([x, y]), g.bent([x + 1., y]), g.bent([x, y + 1.]));
            if k % 100 == 0 { assert!(dist(g.unbent(o), [x, y]) < 0.01, "{} {}", x, y); }
            least = least.min((a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]));
        }
        println!("areas shrink to {:.3} at the least", least);
        assert!(least > 0.);
    }

    #[test]
    fn test_the_simulations_lakes_spill_or_dry_as_they_do_there() {
        // The bowl of `simulation`'s own test, in ground sloping away: cold, its lake spills;
        // hot, it is a closed basin whose floor keeps what reaches it.
        let n = 24;
        let params = crate::terrain::simulation::TerrainParams::default();
        let mut t = crate::terrain::simulation::Terrain::new(crate::terrain::domain::Domain::patch(0., 0., n, 1000., 6371e3), params);
        for k in 0..n * n {
            let r = ((k % n) as f64 - 11.5).hypot((k / n) as f64 - 11.5);
            t.bed[k] = if r <= 4. { 300. + 30. * r } else { 420. - 10. * (r - 4.) };
        }
        t.ice = vec![0.; n * n];
        t.sea = vec![false; n * n];
        t.precipitation = vec![600.; n * n];
        let mut lakes = |heat: f64| {
            t.temperature = Some(vec![heat; n * n]);
            let w = World::of(1, &t);
            let inside = |v: &&Node| (v.p[0] - 12000.).hypot(v.p[1] - 12000.) < 6000.;
            w.root.nodes.iter().filter(inside).filter(|v| v.lake).copied().collect::<Vec<_>>()
        };
        let (cold, hot) = (lakes(-10.), lakes(30.));
        assert!(cold.len() > 20 && cold.iter().all(|v| v.to.is_some() && v.z == cold[0].z && v.depth > 0.), "{:?}", cold.len());
        assert!((cold[0].z - 415.).abs() < 20., "{}", cold[0].z);
        assert!(!hot.is_empty() && hot.len() < cold.len() / 3 && hot.iter().all(|v| v.to.is_none() && v.z < 340.), "{:?}", hot);
    }

    /// A map being drawn: the land seen from above, north up, lit from the north-west.
    pub(crate) struct Map { pub img: image::RgbImage, pub corner: [f64; 2], pub px: f64 }

    impl Map {
        /// The land at a level, `wide` pixels of `px` metres a side from its south-west corner.
        pub(crate) fn new(w: &mut World, level: u32, corner: [f64; 2], wide: i64, px: f64) -> (Map, [f64; 2]) {
            let s = w.spacing(level);
            let mut land = vec![];
            for j in 0..wide { for i in 0..wide {
                let found = w.look(level, [corner[0] + (i as f64 + 0.5) * px, corner[1] + (j as f64 + 0.5) * px]);
                land.push(found.map(|(c, z)| { let n = w.node(level, c).unwrap(); (n.sea || n.lake, if n.sea { 0. } else { z.max(0.) }) }));
            } }
            let low = land.iter().flatten().map(|n| n.1).fold(f64::INFINITY, f64::min);
            let high = land.iter().flatten().map(|n| n.1).fold(1., f64::max);
            let z = |i: i64, j: i64| land[(j.clamp(0, wide - 1) * wide + i.clamp(0, wide - 1)) as usize].map_or(0., |n| n.1);
            let mut img = image::RgbImage::new(wide as u32, wide as u32);
            for j in 0..wide { for i in 0..wide {
                let (dx, dy) = ((z(i + 1, j) - z(i - 1, j)) / (2. * px), (z(i, j + 1) - z(i, j - 1)) / (2. * px));
                let gain = (s / 100.).clamp(1., 20.);
                let light = ((1. + gain * (0.7 * dx - 0.7 * dy)) / (1. + gain * gain * (dx * dx + dy * dy)).sqrt()).clamp(0.25, 1.5) * 0.8;
                let t = ((z(i, j) - low) / (high - low)).clamp(0., 1.);
                let c = match land[(j * wide + i) as usize] { None => [20., 20., 20.], Some((true, _)) => [70., 110., 160.], _ => [(120. + 110. * t) * light, (150. + 70. * t) * light, (95. + 110. * t) * light] };
                img.put_pixel(i as u32, (wide - 1 - j) as u32, image::Rgb(c.map(|v: f64| v.clamp(0., 255.) as u8)));
            } }
            (Map { img, corner, px }, [low, high])
        }

        /// A line between two points, `half` its width in pixels.
        pub(crate) fn line(&mut self, a: [f64; 2], b: [f64; 2], half: f64, colour: [u8; 3]) {
            let wide = self.img.width() as i64;
            let on = |p: [f64; 2]| ((p[0] - self.corner[0]) / self.px, wide as f64 - (p[1] - self.corner[1]) / self.px);
            let ((x0, y0), (x1, y1)) = (on(a), on(b));
            let steps = (2. * (x1 - x0).hypot(y1 - y0)).ceil() as usize + 1;
            for k in 0..=steps {
                let t = k as f64 / steps as f64;
                let (x, y) = (x0 + t * (x1 - x0), y0 + t * (y1 - y0));
                for v in (y - half) as i64..=(y + half) as i64 { for u in (x - half) as i64..=(x + half) as i64 {
                    if (u as f64 + 0.5 - x).hypot(v as f64 + 0.5 - y) <= half && u >= 0 && v >= 0 && u < wide && v < wide { self.img.put_pixel(u as u32, v as u32, image::Rgb(colour)); }
                } }
            }
        }

        /// The rivers of a level that drain `least` m² or more, each from its cell's point to
        /// the next's.
        pub(crate) fn rivers(&mut self, w: &mut World, level: u32, least: f64) {
            let (wide, step) = (self.img.width() as f64 * self.px, w.spacing(level) / 2.);
            let size = (wide / step).ceil() as i64;
            let mut seen: Vec<Cell> = (0..size * size).map(|k| w.cell_at(level, [self.corner[0] + ((k % size) as f64 + 0.5) * step, self.corner[1] + ((k / size) as f64 + 0.5) * step])).collect();
            seen.sort();
            seen.dedup();
            for c in seen {
                let Some(n) = w.node(level, c).filter(|n| !n.sea && n.area >= least) else { continue };
                let Some(m) = n.to.and_then(|d| w.node(level, d)) else { continue };
                let half = (0.25 * (n.area / least).log2()).clamp(0.5, 3.) * if w.spacing(level) > 1.5 * self.px { 1.5 } else { 1. };
                self.line(n.p, m.p, half, [40, 90, 190]);
            }
        }
    }

    /// The world to draw maps of: refined from a simulated patch's state (`RAYS_TILES_ROOT`, a
    /// world's `patch-*.json`; `RAYS_TILES_SPACING`, metres), or the island.
    pub(crate) fn to_draw() -> World {
        let Ok(path) = std::env::var("RAYS_TILES_ROOT") else { return island(1, 16) };
        let d: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let s = &d["state"];
        let bed: Vec<f64> = s["bed"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
        let sea: Vec<bool> = s["sea"].as_array().unwrap().iter().map(|v| v.as_bool().unwrap()).collect();
        let n = (bed.len() as f64).sqrt() as usize;
        World::new(1, n, std::env::var("RAYS_TILES_SPACING").unwrap().parse().unwrap(), &Land { heights: &bed, sea: &sea, ..Land::default() })
    }

    /// Where to draw (`RAYS_TILES_AT`, x,y in metres), or the middle; and how wide the world is.
    pub(crate) fn where_to_draw(w: &World) -> ([f64; 2], f64) {
        let whole = w.root.n as f64 * w.root.spacing;
        let at = std::env::var("RAYS_TILES_AT").ok().map(|v| v.split(',').map(|x| x.parse().unwrap()).collect::<Vec<f64>>());
        (at.map_or([0.5 * whole; 2], |v| [v[0], v[1]]), whole)
    }

    /// Maps of the refined world (to `RAYS_TILES_OUT`, a directory), each level about one place,
    /// `RAYS_TILES_SIZE` cells a side.
    #[test]
    #[ignore]
    fn write_tile_maps() {
        let out = std::env::var("RAYS_TILES_OUT").expect("RAYS_TILES_OUT");
        let mut w = to_draw();
        let (at, whole) = where_to_draw(&w);
        let size: i64 = std::env::var("RAYS_TILES_SIZE").map_or(640, |v| v.parse().unwrap());
        for level in 0..=6u32 {
            let s = w.spacing(level);
            if s < 8. { break; }
            let start = std::time::Instant::now();
            let size = size.min(w.root.n * FINER.pow(level));
            let zoom = (900 / size).max(1);
            let corner = at.map(|v| (v - 0.5 * size as f64 * s).clamp(0., (whole - size as f64 * s).max(0.)));
            let (mut map, [low, high]) = Map::new(&mut w, level, corner, size * zoom, s / zoom as f64);
            map.rivers(&mut w, level, (s * s * 40.).max(1e6));
            map.img.save(format!("{}/level{}.png", out, level)).unwrap();
            println!("level {}: {} cells {:.0} m apart, {:.0} to {:.0} m, in {:.1} s; {:?}", level, size * size, s, low, high, start.elapsed().as_secs_f64(), w.work);
        }
    }
}
