//! # Towns, villages and hamlets, and the roads between them, on the refined world
//!
//! Step 2 of plan.md section 30. Where people settled, and how they went from one place to
//! another, read from the tiles (`tiles::World`) and, like them, worked out only where it is asked
//! for (`Country::view`): a village over the hill costs nothing until something wants to see it,
//! and is the same village, on the same road, whenever and from wherever one comes to it.
//!
//! ## Places
//!
//! Each coarse cell offers its best site (`Country::offer`), as good as its ground (`Country::good`):
//! level fields about it, water at hand but not underfoot, and what draws people to a river, its
//! meetings with others, its mouths and where its banks are level enough to cross. Of sites nearer
//! each other than places of their kind stand (`Kind::apart`) the better is settled, unless one
//! better still has put that out in its turn (`Country::stands`, which asks after those alone).
//! Towns are judged first and by the country's coarser cells, then villages, then hamlets, for
//! which the roads' junctions and bridges count too: settling follows the roads as roads do places.
//!
//! ## Roads
//!
//! Towns are joined by highways and villages by roads, each to those with no third nearer to both
//! (the relative neighbourhood graph, which always joins all that are near enough to be joined
//! at all); a hamlet by a lane to the nearest road. Each is the cheapest way over the land, after
//! Galin et al., "Procedural Generation of Roads" (2010): length, more for climbing than a road of its kind
//! likes (`Kind::grade`), for ground that leans across it, for turning and for bridges (`bridge`),
//! and less along a road already there. So roads follow contours, wind up what is too steep to
//! climb straight, cross rivers where it is short to and run together where they go the same way.
//!
//! Coarse decides here too, which is also what keeps a long road cheap: first a way over cells a
//! few hundred metres wide, then over the finer ones within those, then the road itself on a
//! lattice fixed to the world (`STEP`), in a strip about that (`Country::route`).
//!
//! What a road depends on ends somewhere: the highways about it, if it is a lesser one; and of
//! those that meet it at its ends, the ones before it in an order drawn from the seed
//! (`Country::before`). The ground a road runs on is a function of the land alone
//! (`Country::bed`), so any two that meet do so at one height.
//!
//! x is east and y north, metres.

use crate::sobol::hash;
use crate::terrain::tiles::{about, dist, sides, unit, Cell, Entry, HashMap, World};
use std::cmp::Reverse;
use std::collections::{BTreeSet, BinaryHeap};
use std::rc::Rc;

/// Metres between the lattice points roads run through.
pub const STEP: f64 = 20.;
/// The cells sites are on, no wider than this, metres (and those four and sixteen times as wide).
const SITE: f64 = 100.;
/// What drains less than this, m², is a ditch to people and roads alike.
const STREAM: f64 = 2e6;
/// The steepest ground that is ploughed, and that is built on.
const FIELD: f64 = 0.12;
const BUILT: f64 = 0.2;
/// The height from which people thin out, metres, and over how many more they are half as keen.
const HIGH: (f64, f64) = (700., 500.);
/// What a metre of a road already there costs, of a new one's.
const WORN: f64 = 0.35;
/// What a turn of a sixteenth costs, in metres of road; twice as sharp, four times as much.
const TURN: f64 = 5.;
/// How far about it a road looks for its way: of the distance, and metres; and a lane, metres.
const ASTRAY: (f64, f64) = (1.25, 1500.);
const LANE: f64 = 400.;
/// How much dearer some ground is than other for no reason the land shows (fields' bounds, wet
/// places, whose it is), so that roads on a plain aren't ruled across it; over how many metres.
const WANDER: (f64, f64) = (0.5, 260.);
/// How far the lattice is bent, at most, and over what distance, metres. (Not so far that it folds.)
const BENDS: [(f64, f64); 2] = [(40., 340.), (9., 90.)];

/// How far from their common end two roads may still be close and be nothing to each other, in
/// cells of the level above.
const TOGETHER: f64 = 3.5;

/// The steps of the lattice, by heading, counterclockwise from the east.
const STEPS: [(i64, i64); 16] = [(1, 0), (2, 1), (1, 1), (1, 2), (0, 1), (-1, 2), (-1, 1), (-2, 1), (-1, 0), (-2, -1), (-1, -1), (-1, -2), (0, -1), (1, -2), (1, -1), (2, -1)];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind { Town, Village, Hamlet }

impl Kind {
    /// Metres between places of a kind, at least; and between one and any greater.
    pub fn apart(self) -> f64 { match self { Kind::Town => 6500., Kind::Village => 1700., Kind::Hamlet => 800. } }
    /// How good a site it takes.
    fn least(self) -> f64 { match self { Kind::Town => 2.6, Kind::Village => 2.0, Kind::Hamlet => 2.4 } }
    /// The longest way, as the crow flies, a place of a kind looks for others to join.
    fn reach(self) -> f64 { match self { Kind::Town => 13000., Kind::Village => 5000., Kind::Hamlet => 1200. } }
    /// The slope a road of a kind climbs without trouble.
    pub fn grade(self) -> f64 { match self { Kind::Town => 0.06, Kind::Village => 0.08, Kind::Hamlet => 0.11 } }
}

/// What made a place worth settling, besides its fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Why { Fields, Water, Meeting, Mouth, Crossing, Road, Junction, Bridge }

/// A place somebody settled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub kind: Kind,
    /// The cell it is the best of, at its kind's level.
    pub cell: Cell,
    pub p: [f64; 2],
    pub good: f64,
    pub why: Why,
}

/// A site somebody might settle: a cell of four times `SITE`, which is what places are weighed
/// and spaced by. Where in it a place is, is found when that is asked for (`Country::place`).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Site {
    kind: Kind,
    cell: Cell,
    /// The cell, and its point.
    of: Cell,
    p: [f64; 2],
    good: f64,
    why: Why,
    /// The seed's, 0 to 1, for what nothing else settles.
    draw: f64,
}

/// A road's name: its kind, and its ends' (each a kind and a cell). A lane's ends are the same.
pub type Name = (Kind, (Kind, Cell), (Kind, Cell));

#[derive(Clone, Debug, PartialEq)]
pub struct Road {
    pub name: Name,
    /// The points it runs through, from end to end: x, y and its height.
    pub points: Vec<[f64; 3]>,
    /// Those of the lattice they are.
    lattice: Vec<(i64, i64)>,
    /// Of each of its steps, whether it was there before this road.
    pub worn: Vec<bool>,
    /// Where it crosses rivers anew, and how wide they are.
    pub bridges: Vec<([f64; 2], f64)>,
}

fn flat(p: [f64; 3]) -> [f64; 2] { [p[0], p[1]] }

impl Road {
    pub fn length(&self) -> f64 { self.points.windows(2).map(|w| dist(flat(w[0]), flat(w[1]))).sum() }

    /// Where it leaves or joins a road that was there before it.
    pub fn junctions(&self) -> impl Iterator<Item = [f64; 2]> + '_ {
        (1..self.worn.len()).filter(|&k| self.worn[k] != self.worn[k - 1]).map(|k| flat(self.points[k]))
    }

    fn near(&self, p: [f64; 2], r: f64) -> bool { self.points.iter().any(|&q| dist(flat(q), p) < r) }
}

/// What a cell is to somebody looking for a place to live.
#[derive(Clone, Copy)]
struct Ground {
    p: [f64; 2],
    z: f64,
    /// The slope of the land about it, and how far that leans to the south, 0 to 1.
    slope: f64,
    sunny: f64,
    /// Sea or lake.
    wet: bool,
    /// What a river there drains, m²: 0 for none.
    river: f64,
    /// The lesser of the two greatest rivers that meet there.
    meeting: f64,
    /// Whether the river ends there, in a lake or the sea.
    mouth: bool,
}

/// The land's height, and the site's cell there if it is dry.
type Footing = (f64, Option<Cell>);
/// A river's, from a point to a point, and the area it drains.
type Stretch = ([f64; 2], [f64; 2], f64);

/// How much has been computed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Work { pub offers: usize, pub routes: usize, pub steps: usize, pub longest: usize }

/// How wide a river is that drains an area, metres: as the root of its discharge, that of half a
/// metre of rain a year (Leopold and Maddock's hydraulic geometry, its coefficient a judgement).
pub fn width(area: f64) -> f64 { 4.5 * (area / 1e6 * 0.016).sqrt() }

/// What a bridge costs, in metres of road.
fn bridge(area: f64) -> f64 { 120. + 12. * width(area) }

/// Whether two stretches cross.
fn cross(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let side = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
    (side(a, b, c) > 0.) != (side(a, b, d) > 0.) && (side(c, d, a) > 0.) != (side(c, d, b) > 0.)
}

fn edge(a: (i64, i64), b: (i64, i64)) -> ((i64, i64), (i64, i64)) { (a.min(b), a.max(b)) }

/// The settled country of a world. What has been found is kept.
pub struct Country {
    pub world: World,
    seed: u64,
    /// The level sites are on; roads' last but one.
    site: u32,
    ground: HashMap<(u32, Cell), Option<Ground>>,
    offers: HashMap<(Kind, Cell), Option<Site>>,
    places: HashMap<(Kind, Cell), Option<Place>>,
    stands: HashMap<(Kind, Cell), bool>,
    links: HashMap<(bool, Kind, Cell), Rc<Vec<Site>>>,
    /// The ways found for a road over the coarser two levels' cells.
    ways: HashMap<(Name, usize), Option<Rc<Vec<Cell>>>>,
    roads: HashMap<Name, Option<Rc<Road>>>,
    highways: HashMap<Cell, Rc<Vec<Name>>>,
    beside: HashMap<Cell, Rc<Vec<Rc<Road>>>>,
    /// Of each lattice point: its height, and the site's cell it is in, if it is dry.
    lattice: HashMap<(i64, i64), Option<Footing>>,
    beds: HashMap<(i64, i64), Option<f64>>,
    bent: HashMap<(i64, i64), [f64; 2]>,
    pub work: Work,
}

impl Country {
    pub fn new(world: World) -> Country {
        let (seed, site) = (hash(world.seed(), 0x5e77), world.level_for(SITE));
        assert!(site >= 2, "a world of cells no wider than hills has no room for a country");
        Country {
            world, seed, site, ground: HashMap::default(), offers: HashMap::default(), places: HashMap::default(), stands: HashMap::default(), links: HashMap::default(), ways: HashMap::default(), roads: HashMap::default(),
            highways: HashMap::default(), beside: HashMap::default(), lattice: HashMap::default(), beds: HashMap::default(), bent: HashMap::default(), work: Work::default(),
        }
    }

    fn draw(&self, salt: u64, c: Cell) -> u64 { hash(hash(hash(self.seed, salt), c.0 as u64), c.1 as u64) }

    // The land.

    fn ground(&mut self, level: u32, c: Cell) -> Option<Ground> {
        if let Some(&g) = self.ground.get(&(level, c)) { return g; }
        let g = self.world.node(level, c).map(|n| {
            let wet = n.sea || n.lake;
            // The plane through the cells it touches, by least squares about it.
            let (mut m, mut v) = ([1e-9, 0., 1e-9], [0.; 2]);
            for d in sides(c) {
                let Some(o) = self.world.node(level, d) else { continue };
                let (x, y, z) = (o.p[0] - n.p[0], o.p[1] - n.p[1], o.z.max(0.) - n.z.max(0.));
                for (a, b) in m.iter_mut().zip([x * x, x * y, y * y]) { *a += b; }
                v[0] += x * z;
                v[1] += y * z;
            }
            let det = m[0] * m[2] - m[1] * m[1];
            let (gx, gy) = ((m[2] * v[0] - m[1] * v[1]) / det, (m[0] * v[1] - m[1] * v[0]) / det);
            let river = if !wet && n.area >= STREAM { n.area } else { 0. };
            let (mut meeting, mut mouth) = (0., false);
            if river > 0. {
                let mut from: Vec<f64> = about(c).filter_map(|d| self.world.node(level, d).filter(|o| o.to == Some(c) && !o.lake).map(|o| o.area)).collect();
                from.sort_by(|a, b| b.total_cmp(a));
                meeting = from.get(1).copied().filter(|&a| a >= STREAM).unwrap_or(0.);
                mouth = n.to.and_then(|d| self.world.node(level, d)).is_some_and(|o| o.sea || o.lake);
            }
            Ground { p: n.p, z: n.z.max(0.), slope: gx.hypot(gy), sunny: (gy / 0.15).clamp(0., 1.), wet, river, meeting, mouth }
        });
        self.ground.insert((level, c), g);
        g
    }

    /// The cells of a level within `r` of a point of one, as far as they are in the world.
    fn grounds(&mut self, level: u32, c: Cell, p: [f64; 2], r: f64) -> Vec<(Cell, Ground, f64)> {
        // Points lie at most three quarters of a cell, and the plane's bend, off their places.
        let k = (1.25 * r / self.world.spacing(level)).ceil() as i64 + 1;
        (-k..=k).flat_map(|j| (-k..=k).map(move |i| (c.0 + i, c.1 + j))).filter_map(|d| {
            let g = self.ground(level, d)?;
            let far = dist(g.p, p);
            (far < r).then_some((d, g, far))
        }).collect()
    }

    // Places.

    /// How good a cell is to settle as a place of a kind, and why; None where nobody could.
    fn good(&mut self, kind: Kind, level: u32, c: Cell) -> Option<(f64, Why)> {
        let g = self.ground(level, c)?;
        if g.wet || g.slope > BUILT { return None; }
        let s = self.world.spacing(level);
        // A town lives off a wider country than a hamlet, and on a greater river.
        let (wide, great) = match kind { Kind::Town => (1300., 400e6), Kind::Village => (500., 40e6), Kind::Hamlet => (300., 8e6) };
        let near = self.grounds(level, c, g.p, f64::max(wide, 700.));
        let (mut fields, mut all, mut wet) = (0., 0., 0.);
        for (_, o, far) in &near { if *far < wide { all += 1.; if o.wet { wet += 1. } else if o.slope < FIELD && o.river < great { fields += 1. - 0.5 * (o.slope / FIELD); } } }
        if wet > 0.5 * all { return None; }
        let size = |area: f64| (area / great).sqrt().min(1.);
        let (mut water, mut meeting, mut mouth, mut crossing, mut flood) = (0f64, 0f64, 0f64, 0f64, 0f64);
        for (d, o, far) in &near {
            let (far, high) = (*far, g.z - o.z);
            // At hand: a walk, not a climb.
            let hand = |from: f64, over: f64| (-(far - from).max(0.) / over).exp() * (-(high - 15.).max(0.) / 20.).exp();
            if o.wet { water = water.max(0.8 * hand(s, 250.)); }
            if o.river == 0. { continue; }
            water = water.max((0.4 + 0.6 * size(o.river)) * hand(s, 250.));
            meeting = meeting.max(size(2. * o.meeting) * hand(1.5 * s, 300.));
            if o.mouth { mouth = mouth.max(size(o.river) * hand(1.5 * s, 300.)); }
            // Where both banks are as level as fields, there is a ford, or the bridge is short.
            if far < 400. {
                let level_ = sides(*d).iter().filter(|&&e| self.ground(level, e).is_some_and(|b| !b.wet && b.slope < FIELD)).count() as f64 / 6.;
                crossing = crossing.max(level_ * size(2. * o.river) * hand(s, 250.));
            }
            // Underfoot, when it rises.
            let rise = 1. + 0.15 * width(o.river).sqrt();
            flood = flood.max((1. - high / rise).clamp(0., 1.) * (1. - far / (2. * width(o.river) + 60.)).clamp(0., 1.));
        }
        if g.river >= great { return None; }
        let parts = [(1.0 * water, Why::Water), (1.1 * meeting, Why::Meeting), (1.0 * mouth, Why::Mouth), (0.6 * crossing, Why::Crossing)];
        let why = parts.iter().filter(|t| t.0 > 0.45).max_by(|a, b| a.0.total_cmp(&b.0)).map_or(Why::Fields, |t| t.1);
        let good = 2. * fields / all + parts.iter().map(|t| t.0).sum::<f64>() + 0.2 * g.sunny - 1.5 * flood - 1.5 * (g.slope - 0.05).max(0.) / FIELD - (g.z - HIGH.0).max(0.) / (2. * HIGH.1);
        Some((good, why))
    }

    /// The level whose cells each offer one site for a place of a kind.
    fn blocks(&self, kind: Kind) -> u32 { if kind == Kind::Hamlet { self.site - 1 } else { self.site - 2 } }

    /// The best site for a place of a kind in a cell.
    fn offer(&mut self, kind: Kind, c: Cell) -> Option<Site> {
        if let Some(&o) = self.offers.get(&(kind, c)) { return o; }
        self.work.offers += 1;
        let (level, draw) = (self.site - 1, unit(self.draw(1 + kind as u64, c)));
        let cells: Vec<Cell> = if kind == Kind::Hamlet { vec![c] } else { self.world.finer(level - 1, c).keys().copied().collect() };
        let mut best: Option<(f64, Why, Cell)> = None;
        for d in cells {
            let Some((g, w)) = self.good(kind, level, d) else { continue };
            if best.is_none_or(|b| g > b.0) { best = Some((g, w, d)); }
        }
        let o = best.map(|(good, why, of)| Site { kind, cell: c, of, p: self.ground(level, of).unwrap().p, good: good + 0.5 * (draw - 0.5), why, draw });
        self.offers.insert((kind, c), o);
        o
    }

    /// Where a settled site's place is: the best of its finer cells, by a village's lights if it
    /// is a town (or a hamlet's); None if nobody could build on any.
    fn place(&mut self, o: &Site) -> Option<Place> {
        if let Some(&p) = self.places.get(&(o.kind, o.cell)) { return p; }
        let mut best: Option<(f64, Cell)> = None;
        let finer: Vec<Cell> = self.world.finer(self.site - 1, o.of).keys().copied().collect();
        for d in finer {
            let Some((g, _)) = self.good(o.kind.max(Kind::Village), self.site, d) else { continue };
            if best.is_none_or(|b| g > b.0) { best = Some((g, d)); }
        }
        let p = best.map(|(_, d)| Place { kind: o.kind, cell: o.cell, p: self.ground(self.site, d).unwrap().p, good: o.good, why: self.worth(o).1 });
        self.places.insert((o.kind, o.cell), p);
        p
    }

    /// The sites for a kind within `r` of a point.
    fn about(&mut self, kind: Kind, p: [f64; 2], r: f64) -> Vec<Site> {
        let level = self.blocks(kind);
        // A cell's sites lie within about its width of its point.
        let (c, wide) = (self.world.cell_at(level, p), self.world.spacing(level));
        let k = (1.25 * r / wide).ceil() as i64 + 2;
        (-k..=k).flat_map(|j| (-k..=k).map(move |i| (c.0 + i, c.1 + j))).filter_map(|d| {
            if dist(self.world.node(level, d)?.p, p) > r + 1.6 * wide { return None; }
            self.offer(kind, d).filter(|o| dist(o.p, p) < r)
        }).collect()
    }

    /// How good a site is, a hamlet's with what the roads by it bring, and why.
    fn worth(&mut self, o: &Site) -> (f64, Why) {
        if o.kind != Kind::Hamlet || o.good < o.kind.least() - 1.3 { return (o.good, o.why); }
        let mut more = (0., o.why);
        for r in self.roads_by(o.p).iter() {
            let gain = |p: [f64; 2], from: f64, over: f64| (-(dist(p, o.p) - from).max(0.) / over).exp();
            let mut add = |v: f64, why: Why| if v > more.0 { more = (v, if v > 0.45 { why } else { o.why }) };
            for &q in &r.points { add(0.5 * gain(flat(q), 50., 100.), Why::Road); }
            for q in r.junctions() { add(1.3 * gain(q, 60., 130.), Why::Junction); }
            for &(q, _) in &r.bridges { add(1.0 * gain(q, 80., 130.), Why::Bridge); }
        }
        (o.good + more.0, more.1)
    }

    /// Whether anybody settled a site: good enough, far enough from any greater place, and from
    /// better sites of its own kind that are settled themselves.
    fn stands(&mut self, o: &Site) -> bool {
        if let Some(&s) = self.stands.get(&(o.kind, o.cell)) { return s; }
        let s = self.would_stand(o);
        self.stands.insert((o.kind, o.cell), s);
        s
    }

    fn would_stand(&mut self, o: &Site) -> bool {
        let (worth, apart) = (self.worth(o).0, o.kind.apart());
        if worth < o.kind.least() { return false; }
        for kind in [Kind::Town, Kind::Village] {
            if kind < o.kind && self.about(kind, o.p, apart).iter().any(|q| self.stands(q)) { return false; }
        }
        let mut over: Vec<(f64, Site)> = self.about(o.kind, o.p, apart).into_iter().filter(|q| q.cell != o.cell).map(|q| (self.worth(&q).0, q)).collect();
        let order = |a: &(f64, Site), b: &(f64, Site)| b.0.total_cmp(&a.0).then(b.1.draw.total_cmp(&a.1.draw)).then(a.1.cell.cmp(&b.1.cell));
        over.retain(|q| order(q, &(worth, *o)).is_lt());
        over.sort_by(order);
        !over.iter().any(|q| self.stands(&q.1))
    }

    /// The settled sites of a kind within `r` of a point.
    fn settled(&mut self, kind: Kind, p: [f64; 2], r: f64) -> Vec<Site> {
        let all = self.about(kind, p, r);
        all.into_iter().filter(|o| self.stands(o)).collect()
    }

    /// The places of a kind within `r` of a point.
    pub fn places(&mut self, kind: Kind, p: [f64; 2], r: f64) -> Vec<Place> {
        let all = self.settled(kind, p, r + 2. * self.world.spacing(self.site - 1));
        all.iter().filter_map(|o| self.place(o)).filter(|o| dist(o.p, p) < r).collect()
    }

    // Roads.

    /// The places a road of a kind (a highway or not) goes to from one: those with no third
    /// nearer to both.
    fn links(&mut self, kind: Kind, o: &Site) -> Rc<Vec<Site>> {
        let key = (kind == Kind::Town, o.kind, o.cell);
        if let Some(l) = self.links.get(&key) { return l.clone(); }
        let mut near = self.settled(Kind::Town, o.p, kind.reach());
        if kind != Kind::Town { near.extend(self.settled(Kind::Village, o.p, kind.reach())); }
        near.retain(|q| (q.kind, q.cell) != (o.kind, o.cell));
        let out: Vec<Site> = near.iter().filter(|q| { let d = dist(q.p, o.p); !near.iter().any(|m| m != *q && dist(m.p, o.p) < d && dist(m.p, q.p) < d) }).copied().collect();
        let out = Rc::new(out);
        self.links.insert(key, out.clone());
        out
    }

    /// The roads of a kind that end at a place.
    fn named(&mut self, kind: Kind, o: &Site) -> Vec<Name> {
        if kind == Kind::Town && o.kind != Kind::Town { return vec![]; }
        let me = (o.kind, o.cell);
        // Between two towns there is a highway already.
        self.links(kind, o).iter().filter(|q| kind == Kind::Town || o.kind != Kind::Town || q.kind != Kind::Town).map(|q| { let you = (q.kind, q.cell); (kind, me.min(you), me.max(you)) }).collect()
    }

    fn ends(&mut self, name: Name) -> [Site; 2] { [name.1, name.2].map(|(k, c)| self.offer(k, c).expect("a road's end")) }

    /// The box about the land a road looks for its way in: its least and greatest corners.
    fn land(&mut self, name: Name) -> [[f64; 2]; 2] {
        let [a, b] = self.ends(name).map(|o| o.p);
        let (d, s) = (dist(a, b), ASTRAY.0 * dist(a, b) + ASTRAY.1);
        // An ellipse's, its foci the ends.
        let axis = |k: usize| { let u = (b[k] - a[k]) / d.max(1.); 0.5 * (s * s - d * d * (1. - u * u)).sqrt() + 2. * STEP };
        [0, 1].map(|end| [0, 1].map(|k| (a[k] + b[k]) / 2. + if end == 0 { -axis(k) } else { axis(k) }))
    }

    /// The highways whose land overlaps a box.
    fn highways(&mut self, [lo, hi]: [[f64; 2]; 2]) -> BTreeSet<Name> {
        const WIDE: f64 = 4000.;
        let tile = |v: f64| (v / WIDE).floor() as i64;
        let overlap = |[l, h]: [[f64; 2]; 2], lo: [f64; 2], hi: [f64; 2]| (0..2).all(|k| l[k] < hi[k] && h[k] > lo[k]);
        let mut out = BTreeSet::new();
        for j in tile(lo[1])..=tile(hi[1]) { for i in tile(lo[0])..=tile(hi[0]) {
            let found = match self.highways.get(&(i, j)) {
                Some(f) => f.clone(),
                None => {
                    let (l, h) = ([i as f64 * WIDE, j as f64 * WIDE], [(i + 1) as f64 * WIDE, (j + 1) as f64 * WIDE]);
                    // A road's land reaches at most half its greatest way beyond its middle, so
                    // an end is within that and half its length.
                    let most = Kind::Town.reach();
                    let r = 0.5 * (ASTRAY.0 * most + ASTRAY.1) + 0.5 * most + WIDE * 0.71 + 2. * STEP;
                    let mut names = BTreeSet::new();
                    for o in self.settled(Kind::Town, [(l[0] + h[0]) / 2., (l[1] + h[1]) / 2.], r) { names.extend(self.named(Kind::Town, &o)); }
                    let f: Rc<Vec<Name>> = Rc::new(names.into_iter().filter(|&n| overlap(self.land(n), l, h)).collect());
                    self.highways.insert((i, j), f.clone());
                    f
                }
            };
            out.extend(found.iter().copied());
        } }
        out.into_iter().filter(|&n| overlap(self.land(n), lo, hi)).collect()
    }

    /// The roads that were there when one was made: of those that meet it at its ends, the ones
    /// drawn before it, and the highways about it, if it isn't one.
    fn before(&mut self, name: Name) -> Vec<Name> {
        let turn = |s: &Country, n: Name| (hash(s.draw(8 + n.1.0 as u64, n.1.1), s.draw(8 + n.2.0 as u64, n.2.1)), n);
        let mine = turn(self, name);
        let mut out = BTreeSet::new();
        for o in self.ends(name) { out.extend(self.named(name.0, &o)); }
        out.retain(|&n| turn(self, n) < mine);
        if name.0 != Kind::Town { let land = self.land(name); out.extend(self.highways(land)); }
        out.into_iter().collect()
    }

    /// The way a road goes over the cells of the coarser (0) or finer (1) of the two levels it is
    /// looked for on; None if there is none.
    fn way(&mut self, name: Name, k: usize) -> Option<Rc<Vec<Cell>>> {
        if let Some(w) = self.ways.get(&(name, k)) { return w.clone(); }
        let way = (|| {
            let inside = if k == 0 { None } else { Some(spread(self.way(name, 0)?.iter().copied(), 1)) };
            let old = self.old(name, k, inside.as_ref());
            let [a, b] = self.ends(name);
            let (a, b) = if k == 0 { (a.p, b.p) } else { (self.place(&a)?.p, self.place(&b)?.p) };
            self.over(k, name.0, &[a], b, &old, inside.as_ref())
        })().map(Rc::new);
        self.ways.insert((name, k), way.clone());
        way
    }

    /// Of the roads there before one, those whose ways at the level above run through the cells
    /// it is looked for in, and not only where they leave the same place: only those need be
    /// known any better. (Or each road would wait for all that meet it at its ends, and each of
    /// those in turn, a country's worth.)
    fn old(&mut self, name: Name, k: usize, inside: Option<&BTreeSet<Cell>>) -> Vec<Name> {
        let before = self.before(name);
        let Some(inside) = inside else { return before };
        let (ends, level) = (self.ends(name).map(|o| o.p), self.site - 2 + k as u32);
        let apart = TOGETHER * self.world.spacing(level);
        let inside: BTreeSet<Cell> = inside.iter().copied().filter(|&c| self.world.node(level, c).is_some_and(|n| ends.iter().all(|&e| dist(n.p, e) > apart))).collect();
        before.into_iter().filter(|&n| self.way(n, k - 1).is_some_and(|w| w.iter().any(|c| inside.contains(c)))).collect()
    }

    /// A road by its name; None if there is no way.
    pub fn road(&mut self, name: Name) -> Option<Rc<Road>> {
        if let Some(r) = self.roads.get(&name) { return r.clone(); }
        let road = (|| {
            let inside = spread(self.way(name, 1)?.iter().copied(), 2);
            let old: Vec<Rc<Road>> = self.old(name, 2, Some(&inside)).into_iter().filter_map(|n| self.road(n)).collect();
            let [a, b] = self.ends(name);
            let (a, b) = (self.place(&a)?.p, self.place(&b)?.p);
            let (a, b) = (self.nearest(a), self.nearest(b));
            self.along(name, &[a], b, &old, &inside)
        })().map(Rc::new);
        self.roads.insert(name, road.clone());
        road
    }

    /// A hamlet's way to the road nearest by.
    fn lane(&mut self, o: &Site) -> Option<Rc<Road>> {
        let me = (o.kind, o.cell);
        let name = (Kind::Hamlet, me, me);
        if let Some(r) = self.roads.get(&name) { return r.clone(); }
        let near = Kind::Hamlet.reach();
        let old: Vec<Rc<Road>> = self.roads_by(o.p).iter().filter(|r| r.near(o.p, near)).cloned().collect();
        let from: BTreeSet<(i64, i64)> = old.iter().flat_map(|r| r.points.iter().zip(&r.lattice)).filter(|t| dist(flat(*t.0), o.p) < near).map(|t| *t.1).collect();
        let from: Vec<(i64, i64)> = from.into_iter().collect();
        let (names, starts): (Vec<Name>, Vec<[f64; 2]>) = (old.iter().map(|r| r.name).collect(), from.iter().map(|&q| self.at(q)).collect());
        let road = (|| {
            if from.is_empty() { return None; }
            let way = self.over(1, name.0, &starts, o.p, &names, None)?;
            let home = self.place(o)?.p;
            let home = self.nearest(home);
            self.along(name, &from, home, &old, &spread(way, 2))
        })().map(Rc::new);
        self.roads.insert(name, road.clone());
        road
    }

    /// The highways and roads that come within a hamlet's reach of a point, and some beyond.
    fn roads_by(&mut self, p: [f64; 2]) -> Rc<Vec<Rc<Road>>> {
        const WIDE: f64 = 1500.;
        let tile = (p[0].div_euclid(WIDE) as i64, p[1].div_euclid(WIDE) as i64);
        if let Some(f) = self.beside.get(&tile) { return f.clone(); }
        let corner = [tile.0 as f64 * WIDE, tile.1 as f64 * WIDE];
        let f = Rc::new(self.through(corner, corner.map(|v| v + WIDE), Kind::Hamlet.reach()));
        self.beside.insert(tile, f.clone());
        f
    }

    /// The highways and roads that come within `r` of a box.
    fn through(&mut self, lo: [f64; 2], hi: [f64; 2], r: f64) -> Vec<Rc<Road>> {
        let (lo, hi) = (lo.map(|v| v - r), hi.map(|v| v + r));
        let mut names = self.highways([lo, hi]);
        let (mid, most) = ([(lo[0] + hi[0]) / 2., (lo[1] + hi[1]) / 2.], Kind::Village.reach());
        let far = dist(lo, hi) / 2. + 0.5 * (ASTRAY.0 * most + ASTRAY.1) + 0.5 * most + 2. * STEP;
        for kind in [Kind::Town, Kind::Village] { for o in self.settled(kind, mid, far) { names.extend(self.named(Kind::Village, &o)); } }
        let mut out = vec![];
        for n in names {
            let [l, h] = self.land(n);
            if (0..2).any(|k| l[k] > hi[k] || h[k] < lo[k]) { continue; }
            // The road is found within a few cells of its coarse way: none is finished that
            // doesn't come near.
            let (level, Some(way)) = (self.site - 1, self.way(n, 0)) else { continue };
            let m = 3.5 * self.world.spacing(level);
            if !way.iter().any(|&c| { let p = self.world.node(level, c).unwrap().p; (0..2).all(|k| p[k] > lo[k] - m && p[k] < hi[k] + m) }) { continue; }
            let Some(road) = self.road(n) else { continue };
            if road.points.iter().any(|&q| { (0..2).all(|k| q[k] >= lo[k] && q[k] <= hi[k]) }) { out.push(road); }
        }
        out
    }

    /// All there is in a box: its places, and the roads through it.
    pub fn view(&mut self, lo: [f64; 2], hi: [f64; 2]) -> (Vec<Place>, Vec<Rc<Road>>) {
        let inside = |p: [f64; 2], m: f64| (0..2).all(|k| p[k] >= lo[k] - m && p[k] <= hi[k] + m);
        let (mid, r, lane) = ([(lo[0] + hi[0]) / 2., (lo[1] + hi[1]) / 2.], dist(lo, hi) / 2., Kind::Hamlet.reach() + LANE);
        let mut places: Vec<Place> = [Kind::Town, Kind::Village].into_iter().flat_map(|k| self.places(k, mid, r + 1.)).collect();
        let mut roads = self.through(lo, hi, 0.);
        for o in self.settled(Kind::Hamlet, mid, r + lane) {
            if !inside(o.p, lane) { continue; }
            // Nobody lives where there is no way to.
            let (Some(way), Some(o)) = (self.lane(&o), self.place(&o)) else { continue };
            if way.points.len() > 1 && way.points.iter().any(|&q| inside(flat(q), 0.)) { roads.push(way); }
            places.push(o);
        }
        places.retain(|o| inside(o.p, 0.));
        (places, roads)
    }

    // The way.

    /// Where a lattice point is: the lattice is bent, as the world's own grid is, or roads over a
    /// plain would run straight and in sixteen directions.
    fn at(&mut self, q: (i64, i64)) -> [f64; 2] {
        if let Some(&p) = self.bent.get(&q) { return p; }
        let o = [q.0 as f64 * STEP, q.1 as f64 * STEP];
        let mut p = o;
        for (k, (far, scale)) in BENDS.into_iter().enumerate() {
            for (axis, v) in p.iter_mut().enumerate() { *v += far * (2. * self.world.noise(5001 + 2 * k as u64 + axis as u64, o, scale) - 1.); }
        }
        self.bent.insert(q, p);
        p
    }

    /// The lattice point nearest a point of the world.
    fn nearest(&mut self, p: [f64; 2]) -> (i64, i64) {
        let (i, j) = square(p, 1);
        let far = (BENDS.iter().map(|b| b.0).sum::<f64>() / STEP).ceil() as i64 + 1;
        (-far..=far).flat_map(|b| (-far..=far).map(move |a| (i + a, j + b))).map(|q| (dist(self.at(q), p), q)).min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))).unwrap().1
    }

    /// A lattice point's height, and the site's cell it is in where that is dry; None beyond the
    /// world.
    fn point(&mut self, q: (i64, i64)) -> Option<Footing> {
        if let Some(&p) = self.lattice.get(&q) { return p; }
        let level = self.site + 1;
        let p = self.at(q);
        let p = self.world.look(level, p).map(|(c, z)| {
            let n = self.world.node(level, c).unwrap();
            (z.max(0.), (!n.sea && !n.lake).then(|| self.world.parent(level, c)))
        });
        self.lattice.insert(q, p);
        p
    }

    /// How high a road runs at a lattice point: the land's height with its roughness dug and
    /// filled, over forty metres about it.
    pub fn bed(&mut self, q: (i64, i64)) -> Option<f64> {
        if let Some(&z) = self.beds.get(&q) { return z; }
        let (mut sum, mut total) = (0., 0.);
        for j in -2..=2i64 { for i in -2..=2i64 {
            let w = 9. - (i * i + j * j) as f64;
            if w > 0. && let Some((z, _)) = self.point((q.0 + i, q.1 + j)) { sum += w * z; total += w; }
        } }
        let z = self.point(q).map(|_| sum / total);
        self.beds.insert(q, z);
        z
    }

    /// The cheapest way over the coarser (0) or finer (1) cells, from any of some points to
    /// another: of the finer, within coarser ones if they are given.
    fn over(&mut self, k: usize, kind: Kind, from: &[[f64; 2]], to: [f64; 2], old: &[Name], inside: Option<&BTreeSet<Cell>>) -> Option<Vec<Cell>> {
        self.work.routes += 1;
        let (site, level) = (self.site, self.site - 1 + k as u32);
        let mut cell = |p: [f64; 2]| { let c = self.world.cell_at(site, p); if k == 0 { self.world.parent(site, c) } else { c } };
        let (from, to): (BTreeSet<Cell>, Cell) = (from.iter().map(|&p| cell(p)).collect(), cell(to));
        let mut worn: BTreeSet<(Cell, Cell)> = BTreeSet::new();
        for &n in old { if let Some(w) = self.way(n, k) { worn.extend(w.windows(2).map(|w| edge(w[0], w[1]))); } }
        let goal = self.world.node(level, to)?.p;
        let starts: Vec<[f64; 2]> = from.iter().filter_map(|&c| self.world.node(level, c)).map(|n| n.p).collect();
        let least = starts.iter().map(|&p| dist(p, goal)).fold(f64::INFINITY, f64::min);
        let most = ASTRAY.0 * least + if kind == Kind::Hamlet { LANE } else { ASTRAY.1 };
        let hope = if worn.is_empty() { 1. } else { WORN };
        let mut search = Search::default();
        for &c in &from { search.reach(c, 0., 0., None); }
        while let Some((k, c, d)) = search.next() {
            if c == to { return Some(search.back(k)); }
            let a = self.ground(level, c)?;
            for e in sides(c) {
                let Some(b) = self.ground(level, e) else { continue };
                if b.wet && e != to || inside.is_some_and(|w| !w.contains(&self.world.parent(level, e))) { continue; }
                if inside.is_none() && starts.iter().all(|&p| dist(p, b.p) + dist(b.p, goal) > most) { continue; }
                // As long as it must be to climb no more steeply than it may.
                let (l, rise) = (dist(a.p, b.p), (b.z - a.z).abs());
                let mut cost = l.hypot(rise / kind.grade()) + 0.3 * l * (b.slope / 0.3).powi(2).min(4.);
                // On to a river's cell, and off it, is half a bridge each.
                if (a.river > 0.) != (b.river > 0.) { cost += 0.5 * bridge(a.river.max(b.river)); }
                if worn.contains(&edge(c, e)) { cost *= WORN; }
                search.reach(e, d + cost, d + cost + hope * dist(b.p, goal), Some(k));
            }
        }
        None
    }

    /// The road itself, on the lattice: over the cells given, by points and headings.
    fn along(&mut self, name: Name, from: &[(i64, i64)], to: (i64, i64), old: &[Rc<Road>], inside: &BTreeSet<Cell>) -> Option<Road> {
        self.work.routes += 1;
        // The rivers there: stretches by the squares of the lattice they pass near.
        const SQUARE: i64 = 3;
        let level = self.site + 1;
        let mut rivers: HashMap<(i64, i64), Vec<Stretch>> = HashMap::default();
        // (And from the cells about, whose rivers may come in.)
        for c in spread(inside.iter().copied(), 1) {
            // Only a river's cell has the river in it, finer.
            if self.world.node(self.site, c).is_none_or(|n| n.area < STREAM) { continue; }
            for n in self.world.finer(self.site, c).values() {
                if n.sea || n.lake || n.area < STREAM { continue; }
                let Some(m) = n.to.and_then(|d| self.world.node(level, d)) else { continue };
                let (s, t) = (square(n.p, SQUARE), square(m.p, SQUARE));
                for j in s.1.min(t.1) - 1..=s.1.max(t.1) + 1 { for i in s.0.min(t.0) - 1..=s.0.max(t.0) + 1 { rivers.entry((i, j)).or_default().push((n.p, m.p, n.area)); } }
            }
        }
        let worn: std::collections::HashSet<_> = old.iter().flat_map(|r| r.lattice.windows(2)).map(|w| edge(w[0], w[1])).collect();
        let (g0, goal) = (name.0.grade(), self.at(to));
        // A way costs its length at least, or an old road's.
        let hope = if worn.is_empty() { 1. } else { WORN };
        // By a point and the heading it was come to by; 16 for where a way starts.
        let mut search = Search::default();
        for &q in from { search.reach((q, 16), 0., 0., None); }
        let found = loop {
            let (k, (q, heading), d) = search.next()?;
            if q == to { break k; }
            let (a, p) = (self.bed(q)?, self.at(q));
            for (h, step) in STEPS.iter().enumerate() {
                let turn = if heading == 16 { 0 } else { let t = (h + 16 - heading) % 16; t.min(16 - t) };
                if turn > 4 { continue; }
                let r = (q.0 + step.0, q.1 + step.1);
                let Some((_, cell)) = self.point(r) else { continue };
                if r != to && !cell.is_some_and(|c| inside.contains(&c)) { continue; }
                let Some(b) = self.bed(r) else { continue };
                let o = self.at(r);
                let l = dist(p, o);
                let g = (b - a).abs() / l;
                let mut each = 1. + (g / g0).powi(2) + 25. * (g / (1.5 * g0) - 1.).max(0.);
                let on = worn.contains(&edge(q, r));
                let mut cost = if on { WORN * l * each.min(6.) } else {
                    // The ground's lean across it, from two points beside it.
                    let (u, v) = ((r.0 - step.1.signum(), r.1 + step.0.signum()), (r.0 + step.1.signum(), r.1 - step.0.signum()));
                    if let (Some(x), Some(y)) = (self.bed(u), self.bed(v)) { each += 0.5 * ((x - y) / dist(self.at(u), self.at(v)) / 0.3).powi(2); }
                    l * (each + WANDER.0 * self.world.noise(5000, o, WANDER.1))
                };
                if let Some(near) = rivers.get(&square(p, SQUARE)) { for &(x, y, area) in near {
                    if cross(p, o, x, y) { cost += if on { 5. } else { bridge(area) }; }
                } }
                cost += TURN * (turn * turn) as f64;
                search.reach((r, h), d + cost, d + cost + hope * dist(o, goal), Some(k));
            }
        };
        self.work.steps += search.seen.len();
        self.work.longest = self.work.longest.max(search.seen.len());
        let lattice: Vec<(i64, i64)> = search.back(found).into_iter().map(|t| t.0).collect();
        let points: Vec<[f64; 3]> = lattice.iter().map(|&q| { let p = self.at(q); [p[0], p[1], self.bed(q).unwrap()] }).collect();
        let on: Vec<bool> = lattice.windows(2).map(|w| worn.contains(&edge(w[0], w[1]))).collect();
        let mut bridges = vec![];
        for (w, _) in points.windows(2).zip(&on).filter(|t| !t.1) {
            let (p, q) = (flat(w[0]), flat(w[1]));
            for &(x, y, area) in rivers.get(&square(p, SQUARE)).into_iter().flatten() { if cross(p, q, x, y) { bridges.push(([(p[0] + q[0]) / 2., (p[1] + q[1]) / 2.], width(area))); } }
        }
        Some(Road { name, points, lattice, worn: on, bridges })
    }
}

/// Cells, and those within a few of them.
fn spread(cells: impl IntoIterator<Item = Cell>, rings: usize) -> BTreeSet<Cell> {
    let mut out: BTreeSet<Cell> = cells.into_iter().collect();
    for _ in 0..rings { out = out.iter().flat_map(|&c| sides(c)).chain(out.iter().copied()).collect(); }
    out
}

/// The square a point is in, `n` of the lattice's steps a side.
fn square(p: [f64; 2], n: i64) -> (i64, i64) { let s = STEP * n as f64; ((p[0] / s).floor() as i64, (p[1] / s).floor() as i64) }

/// A search for the cheapest way: what it has come to, how dearly and from where.
struct Search<T> {
    seen: HashMap<T, usize>,
    all: Vec<(T, f64, Option<usize>)>,
    heap: BinaryHeap<Reverse<Entry>>,
    done: Vec<bool>,
}

impl<T> Default for Search<T> {
    fn default() -> Self { Search { seen: HashMap::default(), all: vec![], heap: BinaryHeap::new(), done: vec![] } }
}

impl<T: Copy + Eq + std::hash::Hash> Search<T> {
    /// A way to `t` for `cost`, at least `whole` by there to the end.
    fn reach(&mut self, t: T, cost: f64, whole: f64, from: Option<usize>) {
        let k = match self.seen.get(&t) {
            Some(&k) => { if cost >= self.all[k].1 { return; } self.all[k] = (t, cost, from); k }
            None => { self.seen.insert(t, self.all.len()); self.all.push((t, cost, from)); self.done.push(false); self.all.len() - 1 }
        };
        self.heap.push(Reverse(Entry(whole, k)));
    }

    /// The next to go on from: its number, what it is, and what it cost to come to.
    fn next(&mut self) -> Option<(usize, T, f64)> {
        loop {
            let Reverse(Entry(_, k)) = self.heap.pop()?;
            if std::mem::replace(&mut self.done[k], true) { continue; }
            return Some((k, self.all[k].0, self.all[k].1));
        }
    }

    fn back(&self, k: usize) -> Vec<T> {
        let (mut out, mut k) = (vec![self.all[k].0], k);
        while let Some(j) = self.all[k].2 { out.push(self.all[j].0); k = j; }
        out.reverse();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::tiles::tests::{island, to_draw, where_to_draw, Map};

    fn country(seed: u64) -> Country { Country::new(island(seed, 16)) }

    /// A stretch of the island where two rivers meet among hills.
    const HERE: ([f64; 2], [f64; 2]) = ([120.5e3, 121e3], [125.5e3, 126e3]);

    /// A map of a country (`RAYS_SETTLEMENTS_OUT`, a picture; `RAYS_TILES_AT` and
    /// `RAYS_TILES_WIDE`, metres): towns as red squares, villages orange, hamlets white; highways
    /// dark red, roads brown, lanes pale.
    #[test]
    #[ignore]
    fn write_settlement_map() {
        let var = |k: &str| std::env::var(k).ok();
        let mut c = Country::new(to_draw());
        let (at_, _) = where_to_draw(&c.world);
        let wide: f64 = var("RAYS_TILES_WIDE").map_or(20e3, |v| v.parse().unwrap());
        let corner = at_.map(|v| v - wide / 2.);
        let start = std::time::Instant::now();
        let (places, roads) = c.view(corner, corner.map(|v| v + wide));
        println!("{:.1} s; {:?} {:?}", start.elapsed().as_secs_f64(), c.work, c.world.work);
        let (px, site) = (wide / 1200., c.site);
        let (mut map, range) = Map::new(&mut c.world, site, corner, 1200, px);
        map.rivers(&mut c.world, site, STREAM);
        println!("{:.0} to {:.0} m", range[0], range[1]);
        for r in roads.iter().rev() {
            let (half, colour) = match r.name.0 { Kind::Town => (2.2, [150, 30, 20]), Kind::Village => (1.5, [120, 70, 30]), Kind::Hamlet => (1., [235, 225, 190]) };
            for w in r.points.windows(2) { map.line(flat(w[0]), flat(w[1]), half, colour); }
        }
        for o in &places {
            let (half, colour) = match o.kind { Kind::Town => (8., [200, 20, 20]), Kind::Village => (5., [240, 140, 20]), Kind::Hamlet => (3., [255, 255, 255]) };
            map.line(o.p, o.p, half + 1.5, [0, 0, 0]);
            map.line(o.p, o.p, half, colour);
        }
        for kind in [Kind::Town, Kind::Village, Kind::Hamlet] {
            let mut why: std::collections::BTreeMap<Why, usize> = Default::default();
            for o in places.iter().filter(|o| o.kind == kind) { *why.entry(o.why).or_default() += 1; }
            let grades = {
                let mut g: Vec<f64> = vec![];
                for r in roads.iter().filter(|r| r.name.0 == kind) { for w in r.points.windows(2) { g.push((w[0][2] - w[1][2]).abs() / dist(flat(w[0]), flat(w[1]))); } }
                g.sort_by(f64::total_cmp);
                [0.5, 0.9, 0.98].map(|q| g.get((q * (g.len().max(1) - 1) as f64) as usize).copied().unwrap_or(0.))
            };
            let named: Vec<_> = roads.iter().filter(|r| r.name.0 == kind).collect();
            println!("{:?}: {:?}; {} roads, {:.0} km, {} bridges, grades {:.3?}", kind, why, named.len(), named.iter().map(|r| r.length()).sum::<f64>() / 1e3, named.iter().map(|r| r.bridges.len()).sum::<usize>(), grades);
        }
        map.img.save(var("RAYS_SETTLEMENTS_OUT").expect("RAYS_SETTLEMENTS_OUT")).unwrap();
    }

    #[test]
    fn test_the_country_is_the_same_whatever_is_asked_first_and_from_wherever() {
        let (lo, hi) = HERE;
        let mut a = country(1);
        let first = a.view(lo, hi);
        let alone = a.work;
        println!("{} places, {} roads; alone {:?}, {:?}", first.0.len(), first.1.len(), alone, a.world.work);
        assert!(first.0.len() >= 5 && first.1.len() >= 4);
        // Come to from elsewhere: a hamlet over the hill, the next valley, and part of this.
        let mut b = country(1);
        for (x, y, s) in [(9e3, -3e3, 2e3), (-6e3, 5e3, 2e3), (2e3, 2e3, 1e3)] { b.view([lo[0] + x, lo[1] + y], [lo[0] + x + s, lo[1] + y + s]); }
        assert!(b.view(lo, hi) == first, "another way there, another country");
        // A quarter of it, alone, has what the whole has there.
        let mid = [lo[0] + 2500., lo[1] + 2500.];
        let (places, roads) = country(1).view(lo, mid);
        let inside = |p: [f64; 2]| (0..2).all(|k| p[k] >= lo[k] && p[k] <= mid[k]);
        let all: Vec<Place> = first.0.iter().filter(|o| inside(o.p)).copied().collect();
        assert!(!all.is_empty() && places.len() == all.len() && all.iter().all(|o| places.contains(o)), "{:?} {:?}", places, all);
        for r in first.1.iter().filter(|r| r.points.iter().any(|&q| inside(flat(q)))) { assert!(roads.contains(r), "{:?}", r.name); }
    }

    #[test]
    fn test_places_stand_apart_by_water_and_roads_reach_them_climb_little_and_cross_rivers_by_bridges() {
        let (lo, hi) = HERE;
        let mut c = country(1);
        let (places, roads) = c.view(lo, hi);
        let (site, fine) = (c.site, c.site + 1);
        // Places: each in its site, which are weighed by their cells' points.
        let slack = 3. * c.world.spacing(site - 1);
        for (k, a) in places.iter().enumerate() {
            for b in &places[..k] { assert!(dist(a.p, b.p) > a.kind.max(b.kind).apart() - slack, "{:?} {:?}", a, b); }
            let g = c.ground(site, c.world.cell_at(site, a.p)).unwrap();
            assert!(!g.wet, "{:?}", a);
            if a.kind < Kind::Hamlet || !roads.is_empty() {
                let near = roads.iter().flat_map(|r| [r.points[0], *r.points.last().unwrap()]).map(|e| dist(flat(e), a.p)).fold(f64::INFINITY, f64::min);
                assert!(near < 1.5 * STEP, "{:?} has no road: {}", a, near);
            }
        }
        // Nearer water than the land is, taken all over.
        let mut water = |p: [f64; 2]| { let at = c.world.cell_at(site, p); c.grounds(site, at, p, 3000.).iter().filter(|t| t.1.wet || t.1.river > 0.).map(|t| t.2).fold(3000., f64::min) };
        let theirs = places.iter().map(|o| water(o.p)).sum::<f64>() / places.len() as f64;
        let anywhere = (0..64).map(|k| water([lo[0] + 625. * (0.5 + (k % 8) as f64), lo[1] + 625. * (0.5 + (k / 8) as f64)])).sum::<f64>() / 64.;
        println!("{:.0} m from water, the land {:.0} m", theirs, anywhere);
        assert!(theirs < 0.5 * anywhere);
        for kind in [Kind::Town, Kind::Village, Kind::Hamlet] {
            let (mut grades, mut climb, mut over, mut longer) = (vec![], 0., 0., vec![]);
            for r in roads.iter().filter(|r| r.name.0 == kind) {
                let mut crossed = 0;
                for (k, w) in r.points.windows(2).enumerate() {
                    let (p, q) = (flat(w[0]), flat(w[1]));
                    grades.push((w[0][2] - w[1][2]).abs() / dist(p, q));
                    climb += (w[0][2] - w[1][2]).abs();
                    let at = c.world.cell_at(fine, q);
                    let n = c.world.node(fine, at).unwrap();
                    assert!(k + 2 == r.points.len() || !n.sea && !n.lake, "{:?} under water", r.name);
                    if r.worn[k] { continue; }
                    for j in -6..=6 { for i in -6..=6 {
                        let Some(n) = c.world.node(fine, (at.0 + i, at.1 + j)).filter(|n| !n.sea && !n.lake && n.area >= STREAM) else { continue };
                        if let Some(m) = n.to.and_then(|d| c.world.node(fine, d)) && cross(p, q, n.p, m.p) { crossed += 1; }
                    } }
                }
                assert_eq!(crossed, r.bridges.len(), "{:?} wades", r.name);
                // Straight there, over the same ground.
                let (a, b) = (flat(r.points[0]), flat(*r.points.last().unwrap()));
                let steps = (dist(a, b) / 30.).ceil().max(1.) as usize;
                let line: Vec<f64> = (0..=steps).filter_map(|k| { let t = k as f64 / steps as f64; let q = c.nearest([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]); c.bed(q) }).collect();
                over += line.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f64>();
                longer.push(r.length() / dist(a, b).max(1.));
            }
            if grades.is_empty() { continue; }
            grades.sort_by(f64::total_cmp);
            let steep = grades[(0.95 * (grades.len() - 1) as f64) as usize];
            println!("{:?}: 95% no steeper than {:.3}; climbing {:.0} m, straight {:.0} m; longer by {:.2?}", kind, steep, climb, over, longer);
            assert!(steep < 1.7 * kind.grade(), "{:?} {}", kind, steep);
            if kind == Kind::Village { assert!(climb < 0.7 * over); }
        }
        println!("{:?}", c.work);
        assert!(c.work.longest < 400_000, "a search of {} steps", c.work.longest);
    }

    #[test]
    fn test_the_lattice_isnt_folded() {
        let mut c = country(1);
        let mut least = f64::INFINITY;
        for k in 0..40_000i64 {
            let q = (6000 + k % 200 * 3, 6000 + k / 200 * 3);
            let (o, a, b) = (c.at(q), c.at((q.0 + 1, q.1)), c.at((q.0, q.1 + 1)));
            least = least.min(((a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])) / (STEP * STEP));
            if k % 97 == 0 { assert_eq!(c.nearest(o), q); }
        }
        println!("squares shrink to {:.2} at the least", least);
        assert!(least > 0.2);
    }
}
