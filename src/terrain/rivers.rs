//! # River surfaces: water at its own level, in a channel cut to its depth
//!
//! Step 2 of the water workstream (plan.md section 24). A landscape's rivers were a mask: ground
//! within half a river's width of a line between cell centres was shaded as water, at the
//! ground's own height, so a river ran up and down with the relief and had no depth. Here each
//! river is a smooth centreline carrying its hydraulics (`terrain::hydraulics`: width, depth,
//! the channel's bankfull depth), and gets:
//!
//! - a water level that never rises downstream and stays below its banks;
//! - a channel carved into the ground beneath it, as deep as the flow;
//! - a surface of its own (`ribbon`): transparent water through which the bed shows.
//!
//! ## Courses
//!
//! The simulation's river cells each drain to one receiver, so its rivers are a tree. A
//! course is a stretch of it between junctions: it starts at a source or a confluence and runs
//! down to the next confluence or the sea (`courses`). Meandering channels (`channel.rs`) are
//! stretches already drawn as fine centrelines, and replace the cells they cover, as they do in
//! the old mask. The cell-to-cell lines are smoothed by Chaikin's corner cutting (three rounds,
//! the ends kept so courses still meet at their junctions) and resampled at a few metres, finer
//! for narrower rivers. A tributary that joins a meandering channel part way along ends on the
//! channel's line.
//!
//! ## The level
//!
//! A river's surface lies below the floodplain it has cut into by the channel's freeboard: the
//! bankfull depth less the flow's depth (a river at bankfull flow is level with its banks;
//! below it, lower). So at each vertex the level is the lowest of the ground on the centreline
//! and on either bank, and the simulation's own bed there, less that freeboard. The bed matters
//! because the drawn surface is a spline through the cells' corners, each the mean of the
//! cells meeting there: in a narrow valley that lifts the floor towards its walls, by tens or
//! hundreds of metres and unevenly, while the simulation's bed is what its rivers were routed
//! down. Where the drawn ground stands above the level, the channel is cut down to it, with a
//! floodplain beside it and the valley's sides rising beyond (see "The channel"); then, walking downstream, never higher than the
//! level upstream of it (a running minimum, taking in what joins from tributaries). Where the
//! ground rises in the river's way (a spur its smoothed line cuts across, a bump of the
//! synthetic relief), the channel is cut through it. Courses are walked in order of the area
//! draining to their ends, which puts every course after all those flowing into it.
//!
//! Where a river passes through a basin (a glacier's overdeepening, a hollow the simulation's
//! routing filled), the water would fill it to its spill level: a lake. Stretches where that
//! fill would stand more than `LAKE` metres over the ground are found (`lakes`), left to the
//! mask as before (lakes as surfaces are step 8), and the river starts its level afresh where
//! it leaves them. What this leaves out: lake surfaces and the gradually varied flow's backwater and
//! drawdown near controls (the level follows the banks, not the energy equation; falls, step
//! 4, need it at their lips).
//!
//! ## The valley floor
//!
//! The landscape's relief below the simulation's cells is synthetic (`Relief::detail`: ridged
//! noise, stronger on steep ground), and knows nothing of rivers: on the steep sides of a
//! mountain valley its bumps are tens of metres high, and laid across a valley floor they would
//! dam the river, which would then have to cut canyons through them. A river clears its own
//! path, and the floor beside it, of relief at every scale it can reach: so each octave of the
//! detail fades out towards the water's edge, within half its wavelength or the river's
//! floodplain, a few widths (`cleared`), whichever is less, and the river's line keeps the
//! simulation's own, smooth surface (`Skeleton::nearest`).
//!
//! And the drawn surface is a spline through the cells' corners, each the mean of the cells
//! meeting there, which in a narrow valley lifts the floor towards the walls, by tens or
//! hundreds of metres and unevenly along the river: the simulation's bed is where its rivers
//! actually run. So within a cell of a river the drawn surface is blended down (or up) to the
//! simulation's bed beneath the river (`Relief::base`), and valleys keep their V with the
//! river at the bottom.
//!
//! ## The channel
//!
//! The bed's cross-section is the parabola the hydraulics take (`hydraulics::parabola`), its
//! deepest point 1.5 times the mean depth (a parabola's mean depth is two thirds of its
//! greatest), meeting the water's edge at the level and rising on to its rim at the bankfull
//! level, the freeboard above: as wide as the river in flood, its bed bare beside the water at
//! the mean flow. Beyond the rim the floodplain is flat at that level for `FLOODPLAIN` widths,
//! and the valley's side rises at `VALLEY_SIDE` to meet the drawn ground; on steep rivers
//! and about falls (`Vertex::gorge`), a gorge: no floodplain, its walls rising at
//! `GORGE_SIDE`. Each course is one swept shape, this cross-section along its long profile, and
//! a fall is a step in that profile (`Vertex::below`): at its lip the level drops to its foot,
//! the plunge pool below flat at the foot and deepened under the jet, and the step between is
//! the fall's face (`Carve::fall_step`), near vertical across the river and curving downstream
//! beside it into the gorge's walls, the amphitheatre a retreating fall leaves. The ground is the
//! lower of itself and that surface (`Carve::surface`). The carving is drawn only where the
//! mesh is fine enough to show it: fully where its spacing is under a quarter of the river's
//! width, fading out by half (`Carve::weight`), so far away the mask draws the river as before.
//! The water's surface (`ribbon`) is built over the same part, a little wider than the water
//! so its edges tuck into the banks.

use crate::na::Vector3;
use crate::procedural::nubis_clouds::smoothstep;
use crate::terrain::channel::{cell_point, point_cell, Point};
use crate::terrain::domain::{Domain, Layout};
use crate::terrain::hydraulics::Hydraulics;
use crate::terrain::map::is_river;
use crate::terrain::simulation::{Terrain, ICE_FREE};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::f64::consts::{PI, TAU};

/// A point of a river's centreline, before its level is known.
#[derive(Clone, Copy, Debug)]
pub struct Node {
    /// Patch tangent coordinates, metres.
    pub p: Point,
    /// Half the water's width, metres.
    pub half: f64,
    /// The flow's mean depth, metres.
    pub depth: f64,
    /// How far below the banks the water lies: bankfull depth less the flow's.
    pub freeboard: f64,
    /// The simulation's own ground at the river (its cells' beds, interpolated), metres.
    pub bed: f64,
    /// The bed's slope there.
    pub slope: f64,
    /// Whether it is on a meandering channel (`channel.rs`), already sinuous.
    pub meanders: bool,
    /// The bed's median grain, metres.
    pub grain: f64,
    /// Suspended sediment, g/m³ (`river_water`).
    pub turbidity: f64,
    /// The flow's Froude number.
    pub froude: f64,
    /// The flow shown, m³/s.
    pub discharge: f64,
}

impl Node {
    /// Still, clear water, for where no river is found.
    pub fn still() -> Node {
        Node { p: [0., 0.], half: 1., depth: 1., freeboard: 0., bed: 0., slope: 1e-5, meanders: false, grain: 0.01, turbidity: 0., froude: 0., discharge: 0. }
    }
}

/// A stretch of river between junctions, upstream to downstream.
#[derive(Clone, Debug)]
pub struct Course {
    pub nodes: Vec<Node>,
    /// The cells it starts and ends at (junctions, sources, outlets).
    pub start: usize,
    pub end: usize,
    /// Drainage area at its end, m²: courses are levelled in this order.
    pub area: f64,
    /// Cells part way along it where other courses end (tributaries joining a meandering
    /// channel), with the index of its node nearest each.
    pub joins: Vec<(usize, usize)>,
}

/// Chaikin's corner cutting, keeping the ends.
fn chaikin(nodes: &[Node]) -> Vec<Node> {
    if nodes.len() < 3 { return nodes.to_vec(); }
    let lerp = |a: &Node, b: &Node, t: f64| Node {
        p: [a.p[0] + (b.p[0] - a.p[0]) * t, a.p[1] + (b.p[1] - a.p[1]) * t],
        half: a.half + (b.half - a.half) * t,
        depth: a.depth + (b.depth - a.depth) * t,
        freeboard: a.freeboard + (b.freeboard - a.freeboard) * t,
        bed: a.bed + (b.bed - a.bed) * t,
        slope: a.slope + (b.slope - a.slope) * t,
        meanders: a.meanders || b.meanders,
        grain: a.grain + (b.grain - a.grain) * t,
        turbidity: a.turbidity + (b.turbidity - a.turbidity) * t,
        froude: a.froude + (b.froude - a.froude) * t,
        discharge: a.discharge + (b.discharge - a.discharge) * t,
    };
    let mut out = vec![nodes[0]];
    for (k, w) in nodes.windows(2).enumerate() {
        if k > 0 { out.push(lerp(&w[0], &w[1], 0.25)); }
        if k + 2 < nodes.len() { out.push(lerp(&w[0], &w[1], 0.75)); }
    }
    out.push(nodes[nodes.len() - 1]);
    out
}

/// Resampled so no step is longer than half the river's width (at least 2 m, at most 250).
fn densify(nodes: &[Node]) -> Vec<Node> {
    let mut out = vec![nodes[0]];
    for w in nodes.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        let len = (b.p[0] - a.p[0]).hypot(b.p[1] - a.p[1]);
        let step = a.half.min(b.half).clamp(2., 250.);
        let n = (len / step).ceil().max(1.) as usize;
        for s in 1..=n {
            let t = s as f64 / n as f64;
            out.push(Node {
                p: [a.p[0] + (b.p[0] - a.p[0]) * t, a.p[1] + (b.p[1] - a.p[1]) * t],
                half: a.half + (b.half - a.half) * t,
                depth: a.depth + (b.depth - a.depth) * t,
                freeboard: a.freeboard + (b.freeboard - a.freeboard) * t,
                bed: a.bed + (b.bed - a.bed) * t,
                slope: a.slope + (b.slope - a.slope) * t,
                meanders: a.meanders && b.meanders,
                grain: a.grain + (b.grain - a.grain) * t,
                turbidity: a.turbidity + (b.turbidity - a.turbidity) * t,
                froude: a.froude + (b.froude - a.froude) * t,
                discharge: a.discharge + (b.discharge - a.discharge) * t,
            });
        }
    }
    out
}

/// Meander wavelength over channel width (Leopold and Wolman 1960 found λ ≈ 10.9 w^1.01).
const MEANDER_WAVELENGTH: f64 = 11.;

/// The sinuosity (channel length over valley length) of a reach of slope `s`: winding on
/// gentle floodplains, nearly straight on steep ground. A model choice, to check against
/// measured relations (Schumm 1963 relates sinuosity to the banks' silt and clay instead).
fn sinuosity(s: f64) -> f64 {
    1.05 + 0.45 * (1. - smoothstep(0.001f64.ln(), 0.02f64.ln(), s.max(1e-6).ln()))
}

/// The course's line bent into meanders, unless already meandering: offset across itself by
/// a sine of wavelength `MEANDER_WAVELENGTH` widths, its amplitude giving the reach's
/// sinuosity (a sine of amplitude a and wavelength λ is longer than its axis by about
/// 1 + (πa/λ)², for small a), its phase wandering so the bends aren't regular, and the offset
/// tapering to nothing over a wavelength at each end so courses still meet at their junctions.
/// (Langbein and Leopold 1966's sine-generated curve is the better shape for large bends.)
fn bend(nodes: &[Node], seed: u64) -> Vec<Node> {
    if nodes.len() < 3 { return nodes.to_vec(); }
    let mut along = vec![0.];
    for w in nodes.windows(2) { along.push(along.last().unwrap() + dist(w[0].p, w[1].p)); }
    let total = *along.last().unwrap();
    let hash = |k: u64| ((seed.wrapping_mul(0x9e3779b97f4a7c15) ^ k.wrapping_mul(0xbf58476d1ce4e5b9)) >> 11) as f64 / (1u64 << 53) as f64;
    let (p1, p2, p3) = (TAU * hash(1), TAU * hash(2), TAU * hash(3));
    let mut phase = 0.;
    let mut out = nodes.to_vec();
    for j in 0..nodes.len() {
        let n = &nodes[j];
        // (A node dry at the mean flow is taken as a metre wide: its wavelength would be none,
        // and the phase past it infinite, every point beyond NaN.)
        let lambda = MEANDER_WAVELENGTH * 2. * n.half.max(0.5);
        if j > 0 { phase += TAU * (along[j] - along[j - 1]) / lambda; }
        if n.meanders { continue; }
        // From sinuosity P: πa/λ = √(P - 1).
        let a = lambda / PI * (sinuosity(n.slope) - 1.).sqrt();
        let taper = smoothstep(0., lambda, along[j]) * smoothstep(0., lambda, total - along[j]);
        let wander = 0.8 * (phase / 3.1 + p2).sin() + 0.5 * (phase / 7.3 + p3).sin();
        let y = a * taper * (phase + p1 + wander).sin() * (1. + 0.3 * (phase / 4.7 + p3).sin());
        let (pa, pb) = (nodes[j.saturating_sub(1)].p, nodes[(j + 1).min(nodes.len() - 1)].p);
        let (dx, dz) = (pb[0] - pa[0], pb[1] - pa[1]);
        let len = dx.hypot(dz).max(1e-9);
        out[j].p = [n.p[0] - dz / len * y, n.p[1] + dx / len * y];
    }
    out
}

pub fn dist(a: Point, b: Point) -> f64 { (a[0] - b[0]).hypot(a[1] - b[1]) }

/// The point of segment `a`-`b` nearest `q`, as the fraction along it, and the distance.
fn nearest_on(a: Point, b: Point, q: Point) -> (f64, f64) {
    let (ab, aq) = ([b[0] - a[0], b[1] - a[1]], [q[0] - a[0], q[1] - a[1]]);
    let len2 = ab[0] * ab[0] + ab[1] * ab[1];
    let t = if len2 > 0. { ((aq[0] * ab[0] + aq[1] * ab[1]) / len2).clamp(0., 1.) } else { 0. };
    (t, dist(q, [a[0] + ab[0] * t, a[1] + ab[1] * t]))
}

/// The rivers of patch `t` as courses, their hydraulics from `h`.
pub fn courses(t: &Terrain, h: &Hydraulics) -> Vec<Course> {
    if !matches!(t.domain.layout, Layout::Patch { .. }) { return vec![]; }
    let d = &t.domain;
    let outlets = t.outlets();
    let node_at = |i: usize, p: Point, meanders: bool| {
        let r = &h.reaches[i];
        Node { p, half: r.water_width / 2., depth: r.depth, freeboard: (r.bankfull_depth - 1.5 * r.depth).max(0.), bed: t.bed[i], slope: r.slope, meanders, grain: r.grain,
            turbidity: crate::terrain::river_water::concentration(t.sediment_flux[i], h.mean[i]), froude: r.froude, discharge: r.discharge }
    };
    // Edges of the river network: a cell to its receiver, or a meandering channel's line.
    let channels = &t.rivers.channels;
    let covered: BTreeMap<usize, usize> = channels.iter().enumerate().flat_map(|(k, c)| c.path.iter().map(move |&i| (i, k))).collect();
    let mut edges: BTreeMap<usize, (usize, Vec<Node>)> = BTreeMap::new();
    for (i, &outlet) in outlets.iter().enumerate() {
        let r = t.receiver[i];
        if !is_river(t, i) || outlet || t.ice[i] >= ICE_FREE || r == i { continue; }
        if covered.contains_key(&i) && covered.contains_key(&r) { continue; }
        edges.insert(i, (r, vec![node_at(i, cell_point(d, i), false), node_at(r, cell_point(d, r), false)]));
    }
    for c in channels {
        let nodes = c.points.iter().map(|&p| node_at(point_cell(d, p), p, true)).collect();
        edges.insert(c.start, (c.end, nodes));
    }
    // Courses: follow edges while the next node has one way in and one way on.
    let mut inflow: BTreeMap<usize, usize> = BTreeMap::new();
    for (to, _) in edges.values() { *inflow.entry(*to).or_default() += 1; }
    let mut courses = vec![];
    for &first in edges.keys() {
        if inflow.get(&first) == Some(&1) { continue; }
        let mut nodes: Vec<Node> = vec![];
        let mut at = first;
        let mut seen = BTreeSet::new();
        while let Some((to, line)) = edges.get(&at) {
            if !seen.insert(at) { break; }
            let skip = if nodes.is_empty() { 0 } else { 1 };
            nodes.extend_from_slice(&line[skip..]);
            at = *to;
            if inflow.get(&at) != Some(&1) || !edges.contains_key(&at) { break; }
        }
        if nodes.len() >= 2 {
            courses.push(Course { nodes, start: first, end: at, area: t.drainage[at], joins: vec![] });
        }
    }
    // Smooth, then fine enough to follow the ground, then bent.
    for c in &mut courses {
        let mut n = c.nodes.clone();
        for _ in 0..3 { n = chaikin(&n); }
        c.nodes = bend(&densify(&n), c.start as u64);
    }
    // Tributaries that end part way along a meandering channel: end on its line, and join it
    // there.
    let course_of_channel: HashMap<usize, usize> = courses.iter().enumerate()
        .filter(|(_, c)| channels.iter().any(|ch| ch.start == c.start)).map(|(k, c)| (c.start, k)).collect();
    for k in 0..courses.len() {
        let end = courses[k].end;
        let Some(&ch) = covered.get(&end) else { continue };
        let Some(&main) = course_of_channel.get(&channels[ch].start) else { continue };
        if main == k || channels[ch].start == end { continue; }
        let q = courses[k].nodes.last().unwrap().p;
        let (j, _) = courses[main].nodes.iter().enumerate()
            .min_by(|a, b| dist(a.1.p, q).total_cmp(&dist(b.1.p, q))).unwrap();
        let on = courses[main].nodes[j].p;
        courses[k].nodes.last_mut().unwrap().p = on;
        courses[main].joins.push((end, j));
    }
    courses.sort_by(|a, b| a.area.total_cmp(&b.area));
    carry_turbidity(&mut courses);
    courses
}

/// How fast a river's suspended load settles out of it, m/s: fine silt's, about 10 µm across,
/// by Stokes' law ((ρs - ρ) g d² / 18 μ, 9e-5 m/s). What colours a river is its silt and clay;
/// sand settles within metres, the silt only where the water is nearly still.
pub const SETTLING: f64 = 1e-4;

/// The share of the suspended load settling out at Rouse number `rouse` (the settling speed
/// over von Kármán's 0.4 times the shear velocity): none below about 0.8, where turbulence
/// keeps it mixed through the depth (wash load), all of it above 2.5, where none of it is held
/// up (the usual bounds of suspension: García, "Sedimentation Engineering", 2008, ch. 2).
pub fn settling_share(rouse: f64) -> f64 { smoothstep(0.8, 2.5, rouse) }

/// Carry each course's suspended sediment down it and into the courses it joins (`courses`,
/// in order of drainage area, so each after the courses arriving in it), as a load
/// (concentration times discharge) mixed with what joins it and diluted as clear water does:
/// each node's load at least what arrives from upstream, settling out at `SETTLING` over the
/// water's depth only where the flow is too slack to hold it (`settling_share`). (A node's own
/// concentration is its cell's sediment flux over its discharge, and a cell in a lake of the
/// simulation passes none on, keeping all that reaches it: a river drawn over the filled hollow
/// of one, or the cells below it, ran clear as glass, the colour of its bed, where the river
/// arriving was muddy. And settling everywhere at the silt's speed lost it within tens of
/// kilometres, where a river's turbulence carries it to the sea.)
pub fn carry_turbidity(courses: &mut [Course]) {
    // The load (concentration times discharge, g/s) and discharge arriving at each cell.
    let mut arriving: HashMap<usize, (f64, f64)> = HashMap::new();
    for c in courses.iter_mut() {
        let mut load = arriving.get(&c.start).map_or(0., |&(load, _)| load);
        let joins: HashMap<usize, usize> = c.joins.iter().map(|&(cell, j)| (j, cell)).collect();
        for j in 0..c.nodes.len() {
            if j > 0 {
                let (a, b) = (c.nodes[j - 1], c.nodes[j]);
                // Settling over the depth as the water runs the step: e^(-w x / (h U)), and
                // h U is the discharge over the width.
                let per_width = 0.5 * (a.discharge + b.discharge) / (a.half + b.half).max(1e-3);
                let shear = (9.81 * 0.5 * (a.depth + b.depth) * 0.5 * (a.slope + b.slope)).max(0.).sqrt();
                let share = settling_share(SETTLING / (0.4 * shear).max(1e-12));
                if share > 0. { load *= if per_width > 0. { (-share * SETTLING * dist(a.p, b.p) / per_width).exp() } else { 0. }; }
            }
            let n = &mut c.nodes[j];
            if let Some(&(joined, _)) = joins.get(&j).and_then(|cell| arriving.get(cell)) { load += joined; }
            load = load.max(n.turbidity * n.discharge);
            if n.discharge > 0. { n.turbidity = load / n.discharge; }
        }
        if let Some(last) = c.nodes.last() {
            let e = arriving.entry(c.end).or_insert((0., 0.));
            e.0 += last.turbidity * last.discharge;
            e.1 += last.discharge;
        }
    }
}

/// Confluences where a tributary arrives higher than this (metres) above the river it joins
/// fall to it; lower, they run down to it as rapids.
pub const FALL: f64 = 5.;

/// A waterfall: where a tributary leaves its channel above the river it joins.
#[derive(Clone, Debug)]
pub struct Fall {
    /// The course, and the index of its node at the lip.
    pub course: usize,
    pub lip: usize,
    /// The flow at the lip.
    pub node: Node,
    /// The direction it leaves in (patch coordinates, unit).
    pub along: Point,
    /// The water's levels at the lip and at the foot, metres.
    pub top: f64,
    pub foot: f64,
    /// Where it lands: the point of the river it joins.
    pub landing: Point,
    /// How far along its course below the lip its plunge pool reaches, metres: the water
    /// there stands at the foot, past where the jet lands.
    pub pool: f64,
    /// The slope of the river arriving at the lip, its drawn levels' over the stretch above it
    /// (`approach_slope`; the node's own is the simulation's bed's, over the fall itself).
    pub approach: f64,
    /// The jet's hydraulics (`hydraulics::Jet`).
    pub jet: crate::terrain::hydraulics::Jet,
    /// The noise its lip's uneven crest is drawn from (`river_water::Crest`), seeded by where
    /// it is (`Fall::seed`), so the rock of the brink and the water leaving it agree.
    pub crest: CrestNoise,
}

/// A fall's crest's noise (`Fall::crest`).
#[derive(Clone)]
pub struct CrestNoise(pub crate::noise::PerlinNoise);

impl std::fmt::Debug for CrestNoise {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "CrestNoise") }
}

impl CrestNoise {
    /// For a fall seeded `seed`: the noise `procedural::waterfall::Waterfall::new` draws its
    /// water from for that seed.
    pub fn new(seed: u64) -> CrestNoise { CrestNoise(crate::noise::PerlinNoise::shuffled(seed.wrapping_add(0xfa11))) }
}

/// A fall's seed from where its lip is, patch point `p`.
fn fall_seed(p: Point) -> u64 {
    crate::sobol::hash(crate::sobol::hash(0xfa115eed, p[0].to_bits()), p[1].to_bits())
}

/// How a fall's jet widens as it falls: its half width grows by this much a metre of fall (a
/// model choice of the order of the spread Ervine and Falvey measured in turbulent jets).
pub const SPREAD: f64 = 0.04;

/// The slope of a plunge pool's sides, rise over run: the angle of repose of loose gravel,
/// about 32° (Carrigy 1970 gives 30-35° for natural sands and gravels), at which the scoured
/// bed slumps back into the hole.
const REPOSE: f64 = 0.62;

impl Fall {
    /// How deep the jet scours its plunge pool below the water's surface, metres: Veronese's
    /// (1937) equilibrium scour of a plunging jet, d = 1.9 H^0.225 q^0.54 for a fall of H
    /// metres carrying q m²/s per metre of its width, as dam engineers still use it (Mason
    /// and Arumugam 1985 compare it with prototype scour); never shallower than the river.
    pub fn scour_depth(&self) -> f64 {
        (1.9 * (self.top - self.foot).max(0.).powf(0.225) * self.jet.q.max(0.).powf(0.54)).max(1.5 * self.node.depth)
    }

    /// How far its plunge pool is scoured below the river's own bed under the jet, metres
    /// (`scour_depth` less the river's depth).
    pub fn scour(&self) -> f64 { self.scour_depth() - 1.5 * self.node.depth }

    /// The plunge pool's half width: the jet's own where it lands (`SPREAD`), and beyond it the
    /// hole's sides rising from its floor to the water's edge at the angle of repose
    /// (`REPOSE`), so a fall stands in a bowl wider than itself, as the jet scours it and the
    /// fall's retreat undercuts the walls beside it. Never narrower than the river.
    pub fn bowl(&self) -> f64 {
        let landing = self.jet.width / 2. + SPREAD * (self.top - self.foot);
        (landing + self.scour_depth() / REPOSE).max(self.node.half)
    }

    /// The point `x` metres out from the lip along the jet and `y` across it (patch
    /// coordinates).
    /// Its seed, for drawing its water (`procedural::waterfall::Waterfall::new`): from where
    /// it is.
    pub fn seed(&self) -> u64 { fall_seed(self.node.p) }

    /// How high its lip's crest stands at `y` across it (as `point` measures), metres about
    /// its mean (`river_water::Crest::height`).
    pub fn crest_height(&self, y: f64) -> f64 {
        use crate::terrain::river_water::{Crest, LIP_RELIEF, LIP_SCALE};
        Crest { relief: LIP_RELIEF, scale: LIP_SCALE, head: 1., mean: 1., flip: 1., spread: None }.height(&self.crest.0, y)
    }

    pub fn point(&self, x: f64, y: f64) -> Point {
        let (a, n) = (self.along, [-self.along[1], self.along[0]]);
        [self.node.p[0] + a[0] * x + n[0] * y, self.node.p[1] + a[1] * x + n[1] * y]
    }

    /// The jet as a curtain of triangles: rows down its trajectory from the lip to the foot,
    /// widening as it falls; each vertex as (patch point, height, metres fallen).
    pub fn sheet(&self, rows: usize, columns: usize) -> Sheet {
        let height = self.top - self.foot;
        let end = self.jet.time_to(height);
        let mut vertices = vec![];
        for r in 0..=rows {
            // Finer near the lip, where the curve bends most.
            let t = end * (r as f64 / rows as f64).powf(1.5);
            let (x, z, _, _) = self.jet.at(t);
            let half = self.jet.width / 2. + SPREAD * z;
            for c in 0..=columns {
                let y = half * (2. * c as f64 / columns as f64 - 1.);
                vertices.push((self.point(x, y), self.top - z, z));
            }
        }
        let mut triangles = vec![];
        let w = columns + 1;
        for r in 0..rows {
            for c in 0..columns {
                let (a, b) = (r * w + c, (r + 1) * w + c);
                triangles.push([a, b, a + 1]);
                triangles.push([a + 1, b, b + 1]);
            }
        }
        (vertices, triangles)
    }
}

/// How far a fall's face's blocks stand out or are set back, from the most to the least, in
/// the run of a bed (its thickness over the face's slope), and how far apart its joints are,
/// in beds (model choices: rock breaks along joints about as far apart as its beds are thick,
/// and its blocks fall from the face one by one, so it stands in blocks of their size, not a
/// smooth wall; a joint's face then drops a bed or two, within the face's own height).
const JOINT_SETBACK: f64 = 1.6;
const JOINT_SPACING: f64 = 1.5;

/// The block of a face's jointed rock that `q` (patch coordinates) is in, as a number in 0 to 1:
/// Voronoi cells about points jittered on a grid `size` metres across, so the joints run every
/// way; blended across a joint over a twentieth of the cell, so the ground stays continuous,
/// and over at least `blur` metres either side of it: two of the spacings of the mesh drawing
/// it (`Carve::carved`). (Blended over a fifth of a metre, a joint was a step a couple of
/// metres high within one cell of the mesh about it, which drew it as a comb of teeth a cell
/// wide wherever the joint ran across the grid.)
fn joint_blocks(q: Point, size: f64, blur: f64) -> f64 {
    let (u, v) = (q[0] / size, q[1] / size);
    let (iu, iv) = (u.floor() as i64, v.floor() as i64);
    let (mut f1, mut f2, mut id1, mut id2) = (f64::MAX, f64::MAX, 0., 0.);
    for du in -1..=1 {
        for dv in -1..=1 {
            let (cu, cv) = ((iu + du) as u32, (iv + dv) as u32);
            let h = |s: u32| crate::noise::worley_hash(cu, cv, s, 0x101e);
            let d = (iu as f64 + du as f64 + h(0) - u).hypot(iv as f64 + dv as f64 + h(1) - v);
            if d < f1 { (f2, id2, f1, id1) = (f1, id1, d, h(2)); } else if d < f2 { (f2, id2) = (d, h(2)); }
        }
    }
    // (f2 - f1 is about twice the distance from the joint, in cells.)
    let w = 0.5 * smoothstep(0., (0.05f64).max(2. * blur / size), f2 - f1);
    (0.5 + w) * id1 + (0.5 - w) * id2
}

/// Noise in [-1, 1] at `q` (patch coordinates) on features about `scale` metres across, for
/// the ragged faces of falls (`Carve::fall_surface`).
fn face_noise(q: Point, scale: f64) -> f64 {
    static NOISE: std::sync::OnceLock<crate::noise::PerlinNoise> = std::sync::OnceLock::new();
    let n = NOISE.get_or_init(|| crate::noise::PerlinNoise::shuffled(0xa1c0));
    2. * n.fbm(q[0] / scale, q[1] / scale, 0.5, 3, 0.5, 2.) - 1.
}

/// The slope of a course arriving at its node `lip`, from its `levels` at distances `along` it:
/// over the stretch above the lip some widths long (twenty, and at least 30 m: the reach that
/// sets the flow arriving), not less than a gentle river's.
fn approach_slope(along: &[f64], levels: &[f64], lip: usize, half: f64) -> f64 {
    let reach = (40. * half).max(30.);
    let from = (0..lip).rev().find(|&j| along[lip] - along[j] >= reach).unwrap_or(0);
    if from == lip { return 1e-3; }
    ((levels[from] - levels[lip]) / (along[lip] - along[from]).max(1e-6)).max(1e-4)
}

/// Slopes steeper than this are bedrock steps: Montgomery and Buffington's steepest alluvial
/// channels, cascades, reach about 0.3.
pub const STEP: f64 = 0.3;
/// Falls with less water than this (m³/s) aren't drawn.
pub const TRICKLE: f64 = 0.1;

/// The falls on course `k` (`c`, its `levels` and `kind`): each run of the river steeper than
/// `STEP` drops what a cascade can't hold at its head into a plunge pool, flat at the foot as
/// far as the jet lands and a little beyond (`Fall::pool`), and runs on below as a cascade at
/// `STEP` to the run's foot: a fall of height Δ - `STEP` (L - pool) for a run that drops Δ over
/// L. Its levels are set to match (the cascade in a gorge, `Carve`; the gorge a waterfall
/// leaves as it retreats). At the simulation's resolution a hanging valley's step is such a run
/// over the tributary's last cell.
fn knickpoints(k: usize, c: &Course, levels: &mut [f64], kind: &[Kind]) -> Vec<Fall> {
    let n = c.nodes.len();
    let mut along = vec![0.; n];
    for i in 1..n { along[i] = along[i - 1] + dist(c.nodes[i - 1].p, c.nodes[i].p); }
    let steeper: Vec<bool> = (0..n.saturating_sub(1)).map(|i| kind[i] == Kind::River && kind[i + 1] == Kind::River
        && (levels[i] - levels[i + 1]) >= STEP * (along[i + 1] - along[i]).max(1e-9)).collect();
    let steep = |i: usize| steeper[i];
    let mut out = vec![];
    let mut i = 0;
    while i + 1 < n {
        if !steep(i) { i += 1; continue; }
        let start = i;
        while i + 1 < n && steep(i) { i += 1; }
        let (top, bottom) = (levels[start], levels[i]);
        let length = along[i] - along[start];
        let node = c.nodes[start];
        if (top - bottom) - STEP * length < FALL || start == 0 || node.discharge < TRICKLE { continue; }
        // The pool's length depends on how far the jet carries, which depends on the height,
        // which the pool takes from the cascade: twice round.
        let mut pool = 0.;
        for _ in 0..3 {
            let height = (top - bottom) - STEP * (length - pool).max(0.);
            let jet = crate::terrain::hydraulics::Jet::new(node.discharge, 2. * node.half, height);
            pool = jet.speed * jet.time_to(height) + 3. + 3. * node.half;
        }
        let height = (top - bottom) - STEP * (length - pool).max(0.);
        let foot = top - height;
        for j in start + 1..n {
            let x = along[j] - along[start];
            if j > i && x > pool { break; }
            levels[j] = if x <= pool && j <= i { foot } else { levels[j].min(foot - STEP * (x - pool).max(0.)) };
        }
        // Never rising downstream past the pool.
        for j in start + 2..n { levels[j] = levels[j].min(levels[j - 1]); }
        let prev = c.nodes[start - 1].p;
        let (dx, dz) = (node.p[0] - prev[0], node.p[1] - prev[1]);
        let len = dx.hypot(dz).max(1e-9);
        let jet = crate::terrain::hydraulics::Jet::new(node.discharge, 2. * node.half, height);
        let out_to = jet.speed * jet.time_to(height) + 3. + node.half;
        let landing = [node.p[0] + dx / len * out_to, node.p[1] + dz / len * out_to];
        let approach = approach_slope(&along, levels, start, node.half);
        out.push(Fall { course: k, lip: start, node, along: [dx / len, dz / len], top, foot, landing, pool, approach, jet, crest: CrestNoise::new(fall_seed(node.p)) });
    }
    out
}

/// A fall's curtain: vertices (patch point, height, metres fallen) and triangles.
pub type Sheet = (Vec<(Point, f64, f64)>, Vec<[usize; 3]>);

/// The waterfalls and rapids where courses join: each tributary that arrives above the level
/// of the river it joins (`levels` takes the lower of the two from there on) either runs down
/// to it over its last stretch (rapids, a drop under `FALL`) or leaves its channel at a lip on
/// the main river's bank and falls (a hanging valley's waterfall) into an inlet of the main
/// river, its pool, at the main river's level. `levels` are ramped for the rapids and set to
/// the foot past a lip.
pub fn falls(courses: &[Course], levels: &mut [Vec<f64>], kind: &mut [Vec<Kind>]) -> Vec<Fall> {
    let start_of: HashMap<usize, usize> = courses.iter().enumerate().map(|(k, c)| (c.start, k)).collect();
    let mut joined: HashMap<usize, (usize, usize)> = HashMap::new();
    for (m, c) in courses.iter().enumerate() {
        for &(cell, j) in &c.joins { joined.insert(cell, (m, j)); }
    }
    let mut out = vec![];
    // Knickpoints: runs steeper than any alluvial channel keeps.
    for (k, c) in courses.iter().enumerate() {
        out.extend(knickpoints(k, c, &mut levels[k], &kind[k]));
    }
    for (k, c) in courses.iter().enumerate() {
        let n = c.nodes.len();
        if n < 2 || kind[k][n - 1] != Kind::River { continue; }
        let Some((d, j)) = start_of.get(&c.end).map(|&d| (d, 0)).or_else(|| joined.get(&c.end).copied()) else { continue };
        if d == k || kind[d][j] != Kind::River { continue; }
        let (top, foot) = (levels[k][n - 1], levels[d][j]);
        let drop = top - foot;
        if drop <= 0.05 { continue; }
        let landing = courses[d].nodes[j].p;
        // How far back along the tributary each node is from its end.
        let mut back = vec![0.; n];
        for i in (0..n - 1).rev() { back[i] = back[i + 1] + dist(c.nodes[i].p, c.nodes[i + 1].p); }
        if drop < FALL {
            // Rapids: down to the main river's level over a stretch some times the drop.
            let reach = (10. * drop).max(4. * c.nodes[n - 1].half).max(20.);
            for i in 0..n {
                if back[i] < reach { levels[k][i] = levels[k][i].min(foot + drop * back[i] / reach); }
            }
            continue;
        }
        // A fall: the lip stands where the main river's valley side (`Carve::profile`) rises
        // to the tributary's level, beyond its channel and floodplain (nearer, the main
        // river's carving cut the lip away, and the tributary ran down its valley side); the
        // stretch between is the fall's pool, an inlet of the main river.
        let main = courses[d].nodes[j];
        // How far each node is from the main river's course, across its valley (not back
        // along the tributary: one running beside the main river for a while, within its
        // floodplain, kept the plain's level there, its water standing metres over the
        // floodplain the main river carved, and its fall hung in the air).
        // The main river is the course leaving the junction and, above it, the other courses
        // arriving there (a course runs between junctions): a tributary beside the main river
        // upstream of their junction is in that river's valley, however far it is from the
        // stretch below.
        let mains: Vec<&Course> = courses.iter().enumerate()
            .filter(|&(m, o)| m == d || (m != k && o.end == c.end))
            .map(|(_, o)| o).collect();
        let across: Vec<f64> = c.nodes.iter().map(|n| mains.iter().flat_map(|o| {
            let m = &o.nodes;
            (0..m.len().max(2) - 1).map(move |i| nearest_on(m[i].p, m[(i + 1).min(m.len() - 1)].p, n.p).1)
        }).fold(f64::INFINITY, f64::min)).collect();
        let plain = main.half * (1. + 2. * FLOODPLAIN) + 2.;
        let setback = plain + (drop - main.freeboard).max(0.) / VALLEY_SIDE;
        // A tributary hanging so high over a broad valley that its lip would stand far up the
        // valley's side comes down that side instead, as steep rapids: its levels the side's,
        // from the floodplain's edge up to where they meet its own. (As a fall, its pool, an
        // inlet at the main river's level, was a slot kilometres long and hundreds of metres
        // deep up the tributary, and the falls already found along it hung in the air.)
        // (And one that never leaves the main valley far enough for a fall.)
        let lip = (0..n).rev().find(|&i| back[i] >= setback && across[i] >= setback);
        let Some(lip) = lip.filter(|_| setback <= plain + HANGING) else {
            for i in 0..n {
                let side = foot + main.freeboard + (across[i].min(back[i]) - plain).max(0.) * VALLEY_SIDE;
                levels[k][i] = levels[k][i].min(side);
            }
            continue;
        };
        // The lip and the stretch beyond it are river, not lake (whose levels mean nothing).
        if kind[k][lip..].iter().any(|&x| x != Kind::River) || levels[k][lip] - foot < FALL { continue; }
        for l in levels[k].iter_mut().skip(lip + 1) { *l = foot; }
        let node = c.nodes[lip];
        let prev = c.nodes[lip.saturating_sub(1)].p;
        let (dx, dz) = (node.p[0] - prev[0], node.p[1] - prev[1]);
        let len = dx.hypot(dz).max(1e-9);
        let top = levels[k][lip];
        out.push(Fall {
            course: k, lip, node, along: [dx / len, dz / len], top, foot, landing, pool: back[lip],
            approach: approach_slope(&back.iter().map(|b| back[0] - b).collect::<Vec<_>>(), &levels[k], lip, node.half),
            jet: crate::terrain::hydraulics::Jet::new(node.discharge, 2. * node.half, top - foot),
            crest: CrestNoise::new(fall_seed(node.p)),
        });
    }
    // Only the falls whose lips still stand at their tops: a confluence's pool or a
    // tributary's descent of the valley side lowers the levels along a stretch, and falls
    // found there before no longer are.
    out.retain(|f| (levels[f.course][f.lip] - f.top).abs() < 1e-6);
    out
}

/// How far up a main valley's side a confluence's fall's lip may stand beyond the floodplain,
/// metres (a model choice): farther, the tributary runs down the valley's side.
const HANGING: f64 = 100.;

/// A river vertex with its level, and how far below the drawn ground that is; or in a lake.
/// With how far it is along its course, metres, and how many pool-riffle sequences
/// (`river_water::RIFFLE_SPACING` widths each) down it; the level just below it (`level` but at
/// a fall's lip, where it is the fall's foot: the step in the course's long profile); and how
/// much of a gorge its valley is, 0 to 1 (`Carve::new`); and how far its banks' wander has
/// run (`Segment::at`), in its stretches (`BANK_LENGTH` widths) down the course.
#[derive(Clone, Copy, Debug)]
struct Vertex { node: Node, level: f64, below: f64, cut: f64, kind: Kind, along: f64, riffles: f64, gorge: f64, wander: f64 }

/// What a stretch of a course is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    River,
    /// In a basin the water would fill (`lakes`): drawn by the mask, not carved.
    Lake,
}

/// The level at which water arrives at each junction cell, metres: the lowest of the courses
/// ending there.
type Arrivals = HashMap<usize, f64>;

/// Depressions deeper than this (metres) along a river are lakes.
pub const LAKE: f64 = 5.;

/// Which nodes of a course are in lakes: where filling it from its end to the spill levels
/// (each node no lower than the one after it) would stand more than `LAKE` over `raw`.
pub fn lakes(raw: &[f64]) -> Vec<bool> {
    fills(raw).iter().zip(raw).map(|(f, r)| f - r > LAKE).collect()
}

/// The level water would fill a course to from its end: each node no lower than the one after
/// it. In a lake, its spill level.
pub fn fills(raw: &[f64]) -> Vec<f64> {
    let mut fill = raw.to_vec();
    for j in (0..fill.len().saturating_sub(1)).rev() { fill[j] = fill[j].max(fill[j + 1]); }
    fill
}

/// How far a lake's surface reaches either side of the river through it, metres, at most: it
/// is drawn flat at its spill level over that, and the ground higher than that hides it, so
/// it fills its basin to the shore.
pub const SHORE: f64 = 250.;

/// Courses' levels: at each node the lowest of `raw` (the ground there and on its banks, less
/// the freeboard), the level upstream, and what tributaries bring; in lakes (`lake`, each
/// node's lake level if it is in one) the lake's level. So a river leaves a lake no higher
/// than the lake, and a river running into a lake is backed up to its level where its own
/// ground is lower (water can't stand below the lake it runs into).
pub fn levels(courses: &[Course], raw: &[Vec<f64>], lake: &[Vec<Option<f64>>]) -> Vec<Vec<f64>> {
    let mut arrivals: Arrivals = HashMap::new();
    let mut out = Vec::with_capacity(courses.len());
    for ((c, raw), lake) in courses.iter().zip(raw).zip(lake) {
        let mut running = arrivals.get(&c.start).copied().unwrap_or(f64::INFINITY);
        let joins: HashMap<usize, usize> = c.joins.iter().map(|&(cell, j)| (j, cell)).collect();
        let mut levels = Vec::with_capacity(raw.len());
        for (j, &r) in raw.iter().enumerate() {
            if let Some(level) = lake[j] {
                running = level;
                levels.push(level);
                // Backwater: the river before it stands at least at the lake's level.
                for x in levels.iter_mut().rev().skip(1) {
                    if *x >= level { break; }
                    *x = level;
                }
                continue;
            }
            running = running.min(r);
            if let Some(cell) = joins.get(&j) && let Some(&a) = arrivals.get(cell) { running = running.min(a); }
            levels.push(running);
        }
        let end = arrivals.entry(c.end).or_insert(f64::INFINITY);
        *end = end.min(running);
        out.push(levels);
    }
    out
}

/// The floodplain each side of a river, in widths of its water beyond the channel's rim (a model choice):
/// flat at the bankfull level, where the river overflows in flood.
const FLOODPLAIN: f64 = 3.;
/// Beyond the floodplain, the ground rises back to the drawn ground at this slope (rise over
/// run): the valley's side, or a terrace's scarp.
const VALLEY_SIDE: f64 = 0.5;
/// A gorge's walls' slope (rise over run; `Segment::gorge`).
const GORGE_SIDE: f64 = 2.;
/// The water's surface reaches this much beyond its edge, as a fraction of the half width and
/// in metres, to tuck under the banks: enough that its straight edges between nodes stay under
/// the banks round a bend (the channel's bed rises beyond the edge, so it is hidden there).
const TUCK: (f64, f64) = (0.15, 2.);
/// How much a river's width wanders about the hydraulics' (`Segment::at`): a share of it times
/// a noise of deviation about 0.16 (so a tenth either way, a quarter at most), over stretches
/// `BANK_LENGTH` widths long (model choices: a channel narrows and widens along its course at
/// bedrock, bars and bends, over a few widths, about the width its discharge sets).
const BANK_WANDER: f64 = 0.6;
const BANK_LENGTH: f64 = 3.;
/// The most the wander widens or narrows it, as a factor (for the water's strip, `ribbon`).
const BANK_MOST: f64 = 1. + 0.5 * BANK_WANDER;
/// The banks are sampled this far out (fraction of the half width, and metres).
const BANK_SAMPLE: (f64, f64) = (0.15, 1.);

/// A segment of a levelled river.
#[derive(Clone, Copy, Debug)]
struct Segment { a: Vertex, b: Vertex, course: u32, pool: Option<Pool>, banks: f64 }

/// A fall's plunge pool, for the segments below its lip that it widens (`Fall::pool_half`):
/// the lip's distance along the course, the pool's length and the bowl's half width.
#[derive(Clone, Copy, Debug)]
struct Pool { lip: f64, length: f64, bowl: f64 }

impl Segment {
    fn river(&self) -> bool { self.a.kind == Kind::River && self.b.kind == Kind::River }

    /// The river's half width, level and greatest depth at fraction `t` along: from the level
    /// below its first vertex (the foot, if that is a fall's lip) to its second's.
    /// In a fall's plunge pool, as wide as its bowl (`Fall::pool_half`).
    fn at(&self, t: f64) -> (f64, f64, f64) {
        let l = |x: f64, y: f64| x + (y - x) * t;
        let mut half = l(self.a.node.half, self.b.node.half);
        // Its banks wandering about the hydraulics' width (`BANK_WANDER`), over stretches
        // counted width by width down the course (`Vertex::wander`). (Read at metres along
        // over the width here, and the course's offset over it too, the noise swept through
        // whole stretches as the width changed by centimetres, far down a course: the banks
        // jumped by metres between points half a metre apart, a comb of fins along them.)
        if self.banks > 0. {
            let most = 0.5 * self.banks;
            half *= 1. + (self.banks * face_noise([l(self.a.wander, self.b.wander), 7.919 * self.course as f64], 1.)).clamp(-most, most);
        }
        (self.in_pool(t, half), l(self.a.below, self.b.level), 1.5 * l(self.a.node.depth, self.b.node.depth))
    }

    /// The half width `half` at fraction `t` along, widened in a fall's plunge pool to its bowl.
    fn in_pool(&self, t: f64, half: f64) -> f64 {
        let Some(p) = self.pool else { return half };
        let x = self.a.along + (self.b.along - self.a.along) * t - p.lip;
        if !(0. ..=p.length).contains(&x) { return half; }
        half.max(half + (p.bowl - half) * (1. - smoothstep(0.5 * p.length, p.length, x)))
    }

    /// The half width the valley floor is laid out from at fraction `t` along: the hydraulics',
    /// as `at` but for the banks' wander, which moves the channel's banks, not the valley's
    /// walls. (Laid out from the wandering banks, the valley's side, tens of metres out, swung
    /// in and out by the floodplain's width with each wander of the bank nearest, and from a
    /// little way off, where the nearest point sweeps quickly along the bank, it stood in lumps
    /// metres high a few metres apart.)
    fn floor_half(&self, t: f64) -> f64 {
        self.in_pool(t, self.a.node.half + (self.b.node.half - self.a.node.half) * t)
    }

    /// How much of a gorge the valley is at fraction `t` along, 0 to 1 (`Vertex::gorge`).
    fn gorge(&self, t: f64) -> f64 { self.a.gorge + (self.b.gorge - self.a.gorge) * t }

    /// The floodplain's width either side of the channel's rim, and the slope of the valley's
    /// side beyond it (rise over run), for a gorge as much as `gorge`.
    fn valley(&self, t: f64, gorge: f64) -> (f64, f64) {
        let half = self.a.node.half + (self.b.node.half - self.a.node.half) * t;
        ((1. - gorge) * FLOODPLAIN * 2. * half, VALLEY_SIDE + gorge * (GORGE_SIDE - VALLEY_SIDE))
    }

    /// How high the banks stand over the water at fraction `t` along: to the bankfull level.
    fn freeboard(&self, t: f64) -> f64 { self.a.node.freeboard + (self.b.node.freeboard - self.a.node.freeboard) * t }

    /// How far from the centreline the channel's rim is at fraction `t` along, for a channel
    /// meeting the water's edge `wide` out and `deepest` deep: the parabola through the edge,
    /// as deep as the water plus the freeboard (`Carve::surface_deeper`).
    fn rim(&self, t: f64, wide: f64, deepest: f64) -> f64 {
        wide * ((deepest + self.freeboard(t)) / deepest.max(1e-6)).sqrt()
    }

    /// How far beyond its centreline the carving can reach (or a lake's surface).
    fn reach(&self) -> f64 {
        if self.a.kind == Kind::Lake || self.b.kind == Kind::Lake { return self.a.node.half.max(self.b.node.half) + SHORE; }
        let s = |v: &Vertex| {
            let rim = (v.node.half * (1. + BANK_SAMPLE.0) + BANK_SAMPLE.1) * (1. + v.node.freeboard / (1.5 * v.node.depth).max(1e-3)).sqrt();
            rim + FLOODPLAIN * 2. * v.node.half + (v.cut + 2.) / VALLEY_SIDE
        };
        let pool = self.pool.map_or(0., |p| 1.5 * (p.bowl - self.a.node.half.min(self.b.node.half)).max(0.));
        s(&self.a).max(s(&self.b)) * BANK_MOST + pool
    }
}

/// A layer's levelled rivers, indexed for carving and for finding the water.
pub struct Carve {
    courses: Vec<Vec<Vertex>>,
    segments: Vec<Segment>,
    grid: HashMap<(i64, i64), Vec<u32>>,
    /// The grid's cell size, metres: about the segments' typical reach, so a wide river's
    /// segments don't each fill thousands of cells.
    cell: f64,
    pub falls: Vec<Fall>,
}

/// How steep a fall's face is overall (rise over run); it stands in beds, near vertical risers
/// and ledges between them (`Carve::fall_step`), so its risers are some seven times this.
const FACE: f64 = 2.;
/// How far a valley's slope is averaged over, metres at least and in widths of the river,
/// to decide how much of a gorge it is (`Vertex::gorge`).
const GORGE_WINDOW: (f64, f64) = (10., 2.);

impl Carve {
    /// `levels`, the drawn `ground` and what each stretch is (`kind`), at each course's nodes;
    /// and the course's `falls`.
    pub fn new(courses: &[Course], levels: &[Vec<f64>], ground: &[Vec<f64>], kind: &[Vec<Kind>], falls: Vec<Fall>) -> Carve {
        let mut courses: Vec<Vec<Vertex>> = courses.iter().zip(levels).zip(ground).zip(kind)
            .map(|(((c, l), g), k)| {
                let (mut along, mut riffles, mut wander) = (0., 0., 0.);
                c.nodes.iter().enumerate().zip(l).zip(g).zip(k).map(|((((j, &node), &level), &g), &kind)| {
                    if j > 0 {
                        let (step, last) = (dist(c.nodes[j - 1].p, node.p), &c.nodes[j - 1]);
                        along += step;
                        // Counted width by width, so the rhythm keeps its spacing where the
                        // river widens (metres along over the width here would jump by
                        // sequences between neighbouring points far down a course).
                        riffles += step / crate::terrain::river_water::riffle_spacing(last.half + node.half);
                        // Likewise the banks' wander, so its stretches stay a few widths long.
                        wander += step / (BANK_LENGTH * (last.half + node.half)).max(1e-6);
                    }
                    let cut = if kind == Kind::River { (g - level).max(0.) } else { 0. };
                    Vertex { node, level, below: level, cut, kind, along, riffles, gorge: 0., wander }
                }).collect()
            }).collect();
        for f in &falls { courses[f.course][f.lip].below = f.foot; }
        // How much of a gorge each valley is, by the river's slope about it, the falls' steps
        // left out: none on a gentle river, whole on a cascade (a model choice: from 2% to
        // 10%). A steep river cuts down through rock, between steep walls, with no floodplain.
        // Averaged along the course (a segment's own slope stepped from one to the next, and
        // with it the valley's walls), and whole about a fall, whose gorge it has cut as it
        // retreated.
        for (k, c) in courses.iter_mut().enumerate() {
            let n = c.len();
            // The drop, falls left out, from the start to each vertex.
            let mut fallen = vec![0.; n];
            for j in 1..n { fallen[j] = fallen[j - 1] + (c[j - 1].below - c[j].level).max(0.); }
            let gorges: Vec<f64> = (0..n).map(|j| {
                let w = GORGE_WINDOW.0.max(GORGE_WINDOW.1 * 2. * c[j].node.half);
                let lo = c[..j].iter().rposition(|v| v.along <= c[j].along - w / 2.).unwrap_or(0);
                let hi = c[j..].iter().position(|v| v.along >= c[j].along + w / 2.).map_or(n - 1, |i| i + j);
                let run = (c[hi].along - c[lo].along).max(1e-6);
                let mut g = if hi > lo { smoothstep(0.02, 0.1, (fallen[hi] - fallen[lo]) / run) } else { 0. };
                for f in falls.iter().filter(|f| f.course == k) {
                    let (x, margin) = (c[j].along - c[f.lip].along, 2. * f.node.half + 5.);
                    if x >= -margin && x <= f.pool + margin { g = 1.; }
                }
                g
            }).collect();
            for (v, g) in c.iter_mut().zip(gorges) { v.gorge = g; }
        }
        // Lakes are drawn as before (the mask; step 8 of the plan), so neither carved nor
        // given a surface.
        let segments: Vec<Segment> = courses.iter()
            .enumerate().flat_map(|(k, c)| {
                let falls = &falls;
                c.windows(2).map(move |w| {
                    // A segment below a fall's lip, within its pool.
                    let pool = falls.iter().filter(|f| f.course == k).find_map(|f| {
                        let lip = c[f.lip].along;
                        (w[1].along > lip && w[0].along < lip + f.pool).then(|| Pool { lip, length: f.pool, bowl: f.bowl() })
                    });
                    Segment { a: w[0], b: w[1], course: k as u32, pool, banks: BANK_WANDER }
                })
            })
            .collect();
        let mut reaches: Vec<f64> = segments.iter().filter(|s| s.river()).map(|s| s.reach()).collect();
        reaches.sort_by(|a, b| a.total_cmp(b));
        let cell = reaches.get(reaches.len() / 2).map_or(32., |r| (2. * r).clamp(32., 1024.));
        let mut grid: HashMap<(i64, i64), Vec<u32>> = HashMap::new();
        for (k, s) in segments.iter().enumerate() {
            let (w, r) = ([s.a, s.b], s.reach());
            let (lo, hi) = (
                [w[0].node.p[0].min(w[1].node.p[0]) - r, w[0].node.p[1].min(w[1].node.p[1]) - r],
                [w[0].node.p[0].max(w[1].node.p[0]) + r, w[0].node.p[1].max(w[1].node.p[1]) + r]);
            for gx in (lo[0] / cell).floor() as i64..=(hi[0] / cell).floor() as i64 {
                for gz in (lo[1] / cell).floor() as i64..=(hi[1] / cell).floor() as i64 {
                    grid.entry((gx, gz)).or_default().push(k as u32);
                }
            }
        }
        Carve { courses, segments, grid, cell, falls }
    }

    /// With its rivers' banks wandering `banks` times a noise about their width (`BANK_WANDER`;
    /// 0 for the hydraulics' width alone).
    pub fn with_banks(mut self, banks: f64) -> Carve {
        for s in &mut self.segments { s.banks = banks; }
        self
    }

    /// The river segments that may reach `q` (not lakes').
    fn near(&self, q: Point) -> impl Iterator<Item = &Segment> {
        self.near_any(q).filter(|s| s.river())
    }

    /// Each course's segment nearest `q` (within `near`), with where on it `q` is nearest
    /// (`nearest_on`: the fraction along and the distance). What a course is at `q` is its
    /// nearest segment's: the least of every segment's (the distance beyond the rim, for one)
    /// took the segments' ends' too, each segment's own width carried past its end, so the
    /// edges scalloped, one scallop a segment, where the river widens along them (a fall's
    /// pool), and the grass beside its banks came down to the water in a sawtooth.
    fn nearest_each(&self, q: Point) -> impl Iterator<Item = (&Segment, f64, f64)> {
        let mut nearest: BTreeMap<u32, (&Segment, f64, f64)> = BTreeMap::new();
        for s in self.near(q) {
            let (t, r) = nearest_on(s.a.node.p, s.b.node.p, q);
            if nearest.get(&s.course).is_none_or(|n| r < n.2) { nearest.insert(s.course, (s, t, r)); }
        }
        nearest.into_values()
    }

    fn near_any(&self, q: Point) -> impl Iterator<Item = &Segment> {
        let key = ((q[0] / self.cell).floor() as i64, (q[1] / self.cell).floor() as i64);
        self.grid.get(&key).into_iter().flatten().map(|&k| &self.segments[k as usize])
    }

    /// How far `q` is from the nearest river's water (0 in it), metres, along the courses as
    /// drawn (bent into their meanders); None beyond the carving's reach.
    pub fn edge(&self, q: Point) -> Option<f64> { self.nearest_bed(q).map(|b| b.0) }

    /// The river channel `q` is in or nearest: its level, half width (the water's), its bed's
    /// median grain, how far `q` is beyond its rim (negative inside the channel: its bed,
    /// under the water or bare beside it) and its bankfull level (the rim's), metres. None
    /// beyond the carving's reach.
    pub fn channel(&self, q: Point) -> Option<(f64, f64, f64, f64, f64)> {
        self.nearest_each(q).filter_map(|(s, t, r)| {
            if r > s.reach() { return None; }
            let (half, level, deepest) = s.at(t);
            let grain = s.a.node.grain + (s.b.node.grain - s.a.node.grain) * t;
            Some((level, half, grain, r - s.rim(t, half, deepest), level + s.freeboard(t)))
        }).min_by(|a, b| a.3.total_cmp(&b.3))
    }

    /// As `edge`, with the median grain of that river's bed there, metres.
    pub fn nearest_bed(&self, q: Point) -> Option<(f64, f64)> {
        self.nearest_each(q).filter_map(|(s, t, r)| {
            let grain = s.a.node.grain + (s.b.node.grain - s.a.node.grain) * t;
            (r <= s.reach()).then(|| ((r - s.at(t).0).max(0.), grain))
        }).min_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// The carved surface at `q`: the bed in the channel, the banks beside it; None away from
    /// rivers. With it, the half width of the river nearest.
    pub fn surface(&self, q: Point) -> Option<(f64, f64)> { self.surface_deeper(q, 0., 0.) }

    /// As `surface`, the channel at least `least` metres deep at its centre and `widen` metres
    /// wider each side, its bank's toe that far out.
    fn surface_deeper(&self, q: Point, least: f64, widen: f64) -> Option<(f64, f64)> {
        self.surface_and_face(q, least, widen).map(|(h, half, _)| (h, half))
    }

    /// How much `q` is on the face of a fall or the walls of the gorge it cut as it retreated
    /// (`fall_step`), 0 to 1: fresh rock, which the river and its spray strip, too steep for a
    /// soil (the simulation's slopes, at its cells, know nothing of it).
    pub fn fall_face(&self, q: Point) -> f64 {
        self.surface_and_face(q, 0., 0.).map_or(0., |(_, _, face)| face)
    }

    /// As `surface_deeper`, with how much of the surface there is a fall's face (`fall_face`).
    fn surface_and_face(&self, q: Point, least: f64, widen: f64) -> Option<(f64, f64, f64)> {
        // Each course's channel from its segment nearest `q` (the lowest of every segment's
        // would scallop the inside of each bend, one scallop a segment, which showed as a row
        // of bank above the water); the lowest of the courses' (where they meet).
        let mut nearest: BTreeMap<u32, (f64, f64, f64, f64)> = BTreeMap::new();
        for s in self.near(q) {
            let (t, r) = nearest_on(s.a.node.p, s.b.node.p, q);
            if r > s.reach() || nearest.get(&s.course).is_some_and(|n| n.0 <= r) { continue; }
            let (half, level, deepest) = s.at(t);
            let mut h = Carve::profile(s, t, r, (half, level, deepest), least, widen);
            let mut face: f64 = 0.;
            for f in self.falls.iter().filter(|f| f.course == s.course as usize) {
                if let Some((x, on)) = self.fall_step(f, s, (t, r), q, (least, widen), h) { h = x; face = face.max(on); }
            }
            nearest.insert(s.course, (r, h, half, face));
        }
        nearest.into_values().map(|(_, h, half, face)| (h, half, face)).min_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// The ground about fall `f` at `q`, where its course's segment nearest is `s` (`q` at
    /// fraction `t` along it, `r` from it) and the channel there is `h`; None away from the
    /// fall. The course's long profile steps down at the lip: above it the river's valley at
    /// the top's level, below it at the foot's, its pool deepened; between them the fall's
    /// face, near vertical (`FACE`), straight across the river and curving downstream either
    /// side of it, the amphitheatre a fall cuts as it retreats, its walls the gorge's below,
    /// ragged with noise.
    /// With how much of the ground there is the face (`fall_face`).
    fn fall_step(&self, f: &Fall, s: &Segment, (t, r): (f64, f64), q: Point, (least, widen): (f64, f64), h: f64) -> Option<(f64, f64)> {
        let lip = &self.courses[f.course][f.lip];
        let along = s.a.along + (s.b.along - s.a.along) * t;
        let height = f.top - f.foot;
        let reach = s.reach() + height / FACE;
        if along < lip.along - reach || along > lip.along + f.pool + reach { return None; }
        // How far downstream of the lip `q` is, across its line.
        let ahead = (q[0] - f.node.p[0]) * f.along[0] + (q[1] - f.node.p[1]) * f.along[1];
        let (half, _, deepest) = s.at(t);
        // The pool: deepest under the jet, shoaling to the river's own depth at its end.
        let pool = f.scour() * (1. - smoothstep(0.6 * f.pool, f.pool.max(1e-6), ahead));
        let below = Carve::profile(s, t, r, (half, f.foot, deepest + pool), least, widen);
        // Above the lip the course's own channel is the top's; below it the foot's.
        let (above, below) = if along <= lip.along {
            (h, below)
        } else {
            (Carve::profile(s, t, r, (half, f.top, deepest), least, widen), below.min(h))
        };
        // The brink as uneven as the crest the water leaves by (`Fall::crest_height`, which
        // shares the water out into lobes): its high places standing dry between them, as far
        // as the water is wide and a crest's features upstream. (Drawn level, the lip was a
        // plank across the top of the fall, the lobes leaving it from nowhere in particular.)
        let y = -(q[0] - f.node.p[0]) * f.along[1] + (q[1] - f.node.p[1]) * f.along[0];
        let brink = smoothstep(-crate::terrain::river_water::LIP_SCALE, 0., ahead)
            * (1. - smoothstep(f.node.half, f.node.half + 1., y.abs()));
        let above = above + brink * f.crest_height(y);
        // The face's line: across the pool at the lip, the cliff standing beside the curtain
        // out to the bowl's sides (`Fall::bowl`), and from there turning downstream at once,
        // the pool's walls (a circle about half the water's width across); ragged.
        let half = f.bowl();
        let radius = (0.5 * half).max(2.);
        let line = |r: f64| {
            let beyond = (r - half).max(0.);
            beyond * beyond / (2. * radius)
        };
        let beyond = (r - half).max(0.);
        // (Its outline wanders at the scale of the cliff, the joints breaking it into blocks
        // below that: wandering as far as its own wavelength, a face as steep as this stood in
        // a row of fins a couple of metres apart, along the whole pool.)
        let rough = (0.25 * height).min(half + 3.) * face_noise(q, (2. * height).max(8.)) * smoothstep(0., half + 1., beyond);
        // (Across the face's line, not along the river, so the face is as steep where it
        // turns.)
        let slope = (line(r + 0.5) - line((r - 0.5).max(0.))) / (r + 0.5 - (r - 0.5).max(0.));
        let dry = smoothstep(0., 0.25 * half + 2., beyond);
        let bed = (height / 5.).clamp(1.5, 6.);
        let wander = 0.35 * face_noise([q[1], q[0]], (3. * bed).max(4.));
        // Jointed into blocks, each weathered back its own way (`joint_blocks`), where the
        // face is dry.
        let blocks = JOINT_SETBACK * bed / FACE * (joint_blocks(q, JOINT_SPACING * bed, 2. * widen) - 0.5) * dry;
        let drop = |rough: f64| {
            let across = (ahead - line(r) - rough - blocks) / (1. + slope * slope).sqrt();
            // Down the face in beds: each a near vertical riser and a ledge, the beds' edges
            // wandering across the face, each bed's riser in its own place, so the ledges are
            // of uneven widths and the steps of uneven heights.
            let phase = FACE * across / bed + wander;
            let k = phase.floor();
            let at = 0.25 + 0.5 * crate::noise::worley_hash(k as i64 as u32, 7, 3, 0xbed5);
            // Each bed as thick as its own: its top and its base moved up or down by up to
            // three tenths of the mean.
            let base = |k: f64| k + 0.6 * (crate::noise::worley_hash(k as i64 as u32, 11, 5, 0xbed5) - 0.5);
            let (top, foot) = (base(k), base(k + 1.));
            // Only as sharp as the mesh drawing it can show (`widen`, its spacing: `carved`):
            // each riser at least a spacing wide, and the beds fading to the ramp they make
            // where a bed's riser and ledge are under four spacings across. (Sharp risers a
            // metre apart, met by vertices half a metre to a metre apart, were drawn as rows of
            // spikes: fins all over a fall's walls.)
            let riser = (0.1f64).max(0.5 * FACE * widen / bed);
            let shown = 1. - smoothstep(0.25, 0.5, widen * FACE / bed);
            let stepped = top + (foot - top) * smoothstep(at - riser, at + riser, phase - k);
            let beds = bed * (phase + (stepped - phase) * shown - wander);
            // Under the water the face drops sheer from the lip, cut back by the plunge (ledges
            // there stood out in front of the curtain and hid it); beds where it is dry.
            let sheer = 7.5 * FACE * across;
            sheer + (beds - sheer) * dry
        };
        let drop = drop(rough);
        // On the face where it has dropped from the top and not yet reached the foot.
        let face = smoothstep(0.2, 1., drop) * smoothstep(0.2, 1., above - drop - below);
        Some((below.max(above.min(above - drop)), face))
    }

    /// The surface of segment `s`'s channel `r` from its centreline at fraction `t` along (where
    /// its half width, level and deepest are `at`), at least `least` deep and `widen` wider
    /// (`surface_deeper`): the channel the hydraulics have (`hydraulics::parabola`), a parabola
    /// as deep as the water at its centre plus the freeboard, through the water's edge, so as
    /// wide as the river in flood, its bed above the water bare beside it; the floodplain at its
    /// rim, flat at the bankfull level (none in a gorge); and the valley's side rising beyond.
    fn profile(s: &Segment, t: f64, r: f64, at: (f64, f64, f64), least: f64, widen: f64) -> f64 {
        let (half, level, deepest) = at;
        let deepest = deepest.max(least);
        let wide = half + widen.min(TUCK.0 * half + 0.5 * TUCK.1);
        let freeboard = s.freeboard(t);
        let rim = s.rim(t, wide, deepest);
        let (floodplain, side) = s.valley(t, s.gorge(t));
        // The floodplain's edge from the valley floor's width, not the wandering banks'; and at
        // least as far out as the channel's rim.
        let floor = s.floor_half(t);
        let plain = (s.rim(t, floor + widen.min(TUCK.0 * floor + 0.5 * TUCK.1), deepest) + floodplain).max(rim);
        if r < rim { level - deepest + (deepest + freeboard) * (r / rim).powi(2) }
            else { level + freeboard + (r - plain).max(0.) * side }
    }

    /// How much of the carving a mesh of spacing `local` draws, for a river of half width
    /// `half`: all of it under half the half width, none from the whole.
    pub fn weight(half: f64, local: f64) -> f64 { 1. - smoothstep(0.5 * half, half, local) }

    /// Ground `g` at `q`, carved as a mesh of spacing `local` draws it: the channel at least
    /// half the spacing (and 0.3 m) deep, and its bank's toe a spacing out from the water's
    /// edge (as far as the water's surface tucks under the bank), so the mesh's straight edges
    /// between its vertices, spanning bed and bank, don't rise through a shallow river's water
    /// (they showed as a row of bank above it, one a vertex; through silty water the bed isn't
    /// seen anyway).
    pub fn carved(&self, q: Point, g: f64, local: f64) -> f64 {
        match self.surface_deeper(q, 0.5 * local + 0.3, local) {
            Some((s, half)) if s < g => g - Carve::weight(half, local) * (g - s),
            _ => g,
        }
    }

    /// The water at `q` if it is within a river (at least `min_width` wide): its level, its
    /// half width and the bed's grain; None beyond, and in lakes (`lakes` says where those
    /// are).
    pub fn level(&self, q: Point, min_width: f64) -> Option<(f64, f64, f64)> {
        let mut best: Option<(f64, f64, f64)> = None;
        for (s, t, r) in self.nearest_each(q) {
            let (half, level, _) = s.at(t);
            let grain = s.a.node.grain + (s.b.node.grain - s.a.node.grain) * t;
            if r < half.max(min_width / 2.) && best.is_none_or(|b| level < b.0) { best = Some((level, half, grain)); }
        }
        best
    }

    /// The flow at `q` if it is on a river's surface (as `ribbon` draws it): the node there,
    /// interpolated, the direction of flow (patch coordinates, unit), and where `q` is on the
    /// river: metres along its course and across it, and how many pool-riffle sequences down
    /// it (`Vertex::riffles`).
    pub fn water_at(&self, q: Point) -> Option<(Node, Point, [f64; 3])> {
        let mut best: Option<(f64, Node, Point, [f64; 3])> = None;
        for s in self.near(q) {
            let (t, r) = nearest_on(s.a.node.p, s.b.node.p, q);
            let (half, _, _) = s.at(t);
            if r > half * (1. + TUCK.0) + TUCK.1 + 0.5 || best.as_ref().is_some_and(|b| b.0 <= r) { continue; }
            let (a, b) = (&s.a.node, &s.b.node);
            let l = |x: f64, y: f64| x + (y - x) * t;
            let node = Node {
                p: q, half, depth: l(a.depth, b.depth), freeboard: l(a.freeboard, b.freeboard), bed: l(a.bed, b.bed),
                slope: l(a.slope, b.slope), meanders: a.meanders, grain: l(a.grain, b.grain),
                turbidity: l(a.turbidity, b.turbidity), froude: l(a.froude, b.froude),
                discharge: l(a.discharge, b.discharge),
            };
            let (dx, dz) = (b.p[0] - a.p[0], b.p[1] - a.p[1]);
            let len = dx.hypot(dz).max(1e-12);
            let (ux, uz) = (dx / len, dz / len);
            // Where on the river: how far along its course, how far across (left of the flow
            // positive), and how many pool-riffle sequences down it.
            let station = [l(s.a.along, s.b.along), (q[0] - a.p[0]) * -uz + (q[1] - a.p[1]) * ux, l(s.a.riffles, s.b.riffles)];
            best = Some((r, node, [ux, uz], station));
        }
        best.map(|(_, n, d, s)| (n, d, s))
    }

    /// How much deeper than the river's own channel the plunge pool of the fall above `q` is
    /// scoured at `q`, metres, as `fall_step` carves it: deepest under the jet, shoaling to
    /// nothing at the pool's end; none above the lip or away from a fall.
    pub fn scoured(&self, q: Point) -> f64 {
        self.below_fall(q).map_or(0., |(f, _)| {
            let ahead = (q[0] - f.node.p[0]) * f.along[0] + (q[1] - f.node.p[1]) * f.along[1];
            if ahead < 0. { 0. } else { f.scour() * (1. - smoothstep(0.6 * f.pool, f.pool.max(1e-6), ahead)) }
        })
    }

    /// The fall above `q` on the river `q` is on, nearest upstream, and how far down its course
    /// `q` is from where its jet lands, metres (negative between the lip and the landing).
    pub fn below_fall(&self, q: Point) -> Option<(&Fall, f64)> {
        let s = self.near(q).filter_map(|s| {
            let (t, r) = nearest_on(s.a.node.p, s.b.node.p, q);
            let (half, _, _) = s.at(t);
            (r <= half * (1. + TUCK.0) + TUCK.1 + 0.5).then_some((s, t, r))
        }).min_by(|a, b| a.2.total_cmp(&b.2))?;
        let (s, t, _) = s;
        let along = s.a.along + (s.b.along - s.a.along) * t;
        self.falls.iter().filter(|f| f.course == s.course as usize)
            .map(|f| (f, along - self.courses[f.course][f.lip].along))
            .filter(|&(_, below)| below >= 0.)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(f, below)| (f, below - f.jet.speed * f.jet.time_to(f.top - f.foot)))
    }

    /// The river node nearest `q` among those `keep` accepts, not in a lake: its point, level
    /// and node.
    pub fn nearest(&self, q: Point, keep: impl Fn(Point) -> bool) -> Option<(Point, f64, Node)> {
        self.courses.iter().flatten().filter(|v| v.kind == Kind::River && keep(v.node.p))
            .min_by(|a, b| dist(a.node.p, q).total_cmp(&dist(b.node.p, q)))
            .map(|v| (v.node.p, v.level, v.node))
    }

    /// The point `metres` along the course from its vertex nearest `q` (downstream, or upstream
    /// if negative), following its bends: the point and the water's level there; None past
    /// the course's end or off its river stretches.
    pub fn along(&self, q: Point, metres: f64) -> Option<(Point, f64)> {
        let (c, j) = self.courses.iter().enumerate().flat_map(|(c, vs)| vs.iter().enumerate().map(move |(j, v)| (c, j, v)))
            .min_by(|a, b| dist(a.2.node.p, q).total_cmp(&dist(b.2.node.p, q))).map(|(c, j, _)| (c, j))?;
        let course = &self.courses[c];
        let goal = course[j].along + metres;
        let k = course.iter().position(|v| v.along >= goal).filter(|_| metres >= 0.)
            .or_else(|| (metres < 0.).then(|| course.iter().rposition(|v| v.along <= goal)).flatten())?;
        let v = &course[k];
        (v.kind == Kind::River).then_some((v.node.p, v.level))
    }

    /// The river node carrying the most water among those `keep` accepts, not in a lake: its
    /// point, level and node.
    pub fn largest(&self, keep: impl Fn(Point) -> bool) -> Option<(Point, f64, Node)> {
        self.courses.iter().flatten().filter(|v| v.kind == Kind::River && keep(v.node.p))
            .max_by(|a, b| a.node.discharge.total_cmp(&b.node.discharge))
            .map(|v| (v.node.p, v.level, v.node))
    }

    /// The water's surface as triangles: for each course, a strip a little wider than the
    /// water, at its level, over the vertices `keep` accepts (by point and half width), each
    /// vertex as (patch point, level).
    pub fn ribbon(&self, keep: impl Fn(Point, f64) -> bool) -> (Vec<(Point, f64)>, Vec<[usize; 3]>) {
        let mut vertices = vec![];
        let mut triangles = vec![];
        for (k, c) in self.courses.iter().enumerate() {
            let mut previous: Option<(usize, usize)> = None;
            // As wide as a fall's bowl at the vertices in its pool and the first beyond, so the
            // pool's water, narrowing between them (`Segment::at`), stays within the strip.
            let bowl = |j: usize| self.falls.iter().filter(|f| f.course == k).find_map(|f| {
                let lip = c[f.lip].along;
                let after = c[..j].last().is_some_and(|w| w.along > lip && w.along < lip + f.pool);
                ((c[j].along > lip && c[j].along < lip + f.pool) || after).then(|| f.bowl())
            });
            for (j, v) in c.iter().enumerate() {
                // (Lakes are drawn by their cells, `Rivers::lake_cells`.)
                let half = v.node.half;
                if v.kind != Kind::River || !keep(v.node.p, half) { previous = None; continue; }
                let (a, b) = (c[j.saturating_sub(1)].node.p, c[(j + 1).min(c.len() - 1)].node.p);
                let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
                let len = dx.hypot(dz).max(1e-9);
                let w = bowl(j).map_or(BANK_MOST * half, |b| b.max(BANK_MOST * half)) * (1. + TUCK.0) + TUCK.1;
                let (nx, nz) = (-dz / len * w, dx / len * w);
                let p = v.node.p;
                let k = vertices.len();
                vertices.push(([p[0] + nx, p[1] + nz], v.level));
                vertices.push(([p[0] - nx, p[1] - nz], v.level));
                if let Some((l, r)) = previous {
                    triangles.push([l, r, k]);
                    triangles.push([r, k + 1, k]);
                }
                previous = Some((k, k + 1));
                // At a fall's lip the water goes on from the foot (its jet is drawn over the
                // step), across its pool.
                if v.below != v.level {
                    let w = self.falls.iter().find(|f| f.course == k && f.lip == j).map_or(w, |f| f.bowl() * (1. + TUCK.0) + TUCK.1);
                    let (nx, nz) = (-dz / len * w, dx / len * w);
                    let k = vertices.len();
                    vertices.push(([p[0] + nx, p[1] + nz], v.below));
                    vertices.push(([p[0] - nx, p[1] - nz], v.below));
                    previous = Some((k, k + 1));
                }
            }
        }
        (vertices, triangles)
    }
}

/// How far out to sample the banks of a river of half width `half`.
pub fn bank_offset(half: f64) -> f64 { half * (1. + BANK_SAMPLE.0) + BANK_SAMPLE.1 }

/// How far from a river the skeleton looks, metres: at most a cell's width of the patches it
/// is used on (valley floors are drawn at the simulation's beds over about a cell).
pub const CLEAR: f64 = 1024.;
const SKELETON_GRID: f64 = 256.;

/// How far beyond its edge a river clears the synthetic relief, metres: its floodplain, a few
/// widths, and at most half the relief's wavelength.
pub fn cleared(half: f64) -> f64 { 8. * half + 30. }

/// A segment of the skeleton: its ends, the half widths and the simulation's beds there.
type Bone = (Point, Point, f64, f64, f64, f64);

/// The courses' lines, coarsely, for the distance from the water (`Relief::detail`).
pub struct Skeleton {
    segments: Vec<Bone>,
    grid: HashMap<(i64, i64), Vec<u32>>,
}

impl Skeleton {
    pub fn new(courses: &[Course]) -> Skeleton {
        let mut segments = vec![];
        for c in courses {
            // Every few nodes: about every 50 m or more.
            let mut last = 0;
            for j in 1..c.nodes.len() {
                if dist(c.nodes[last].p, c.nodes[j].p) >= 50. || j + 1 == c.nodes.len() {
                    let (a, b) = (&c.nodes[last], &c.nodes[j]);
                    segments.push((a.p, b.p, a.half, b.half, a.bed, b.bed));
                    last = j;
                }
            }
        }
        let mut grid: HashMap<(i64, i64), Vec<u32>> = HashMap::new();
        for (k, &(a, b, ha, hb, _, _)) in segments.iter().enumerate() {
            let r = CLEAR + ha.max(hb);
            for gx in ((a[0].min(b[0]) - r) / SKELETON_GRID).floor() as i64..=((a[0].max(b[0]) + r) / SKELETON_GRID).floor() as i64 {
                for gz in ((a[1].min(b[1]) - r) / SKELETON_GRID).floor() as i64..=((a[1].max(b[1]) + r) / SKELETON_GRID).floor() as i64 {
                    grid.entry((gx, gz)).or_default().push(k as u32);
                }
            }
        }
        Skeleton { segments, grid }
    }

    /// The river nearest `q` (within `CLEAR`): how far `q` is from its centreline and from its
    /// water's edge (0 in the water), metres, its half width, and the simulation's bed there.
    pub fn nearest(&self, q: Point) -> Option<Nearest> {
        let key = ((q[0] / SKELETON_GRID).floor() as i64, (q[1] / SKELETON_GRID).floor() as i64);
        let mut best: Option<Nearest> = None;
        for &k in self.grid.get(&key).into_iter().flatten() {
            let (a, b, ha, hb, ba, bb) = self.segments[k as usize];
            let (t, r) = nearest_on(a, b, q);
            if r > CLEAR || best.is_some_and(|x| x.centre <= r) { continue; }
            let half = ha + (hb - ha) * t;
            best = Some(Nearest { centre: r, edge: (r - half).max(0.), half, bed: ba + (bb - ba) * t });
        }
        best
    }
}

/// The nearest river to a point (`Skeleton::nearest`).
#[derive(Clone, Copy, Debug)]
pub struct Nearest {
    pub centre: f64,
    pub edge: f64,
    pub half: f64,
    pub bed: f64,
}

impl Skeleton {
}

/// The rivers of a patch layer: their courses, and once its relief is known, their levels.
pub struct Rivers {
    pub courses: Vec<Course>,
    pub skeleton: Skeleton,
    pub carve: std::sync::OnceLock<Carve>,
    /// Where water stands on the ground as drawn (`terrain::basins`), once levelled.
    pub basins: std::sync::OnceLock<crate::terrain::basins::Basins>,
    /// The patch's half side and the basins' grid spacing, metres.
    extent: f64,
    step: f64,
    /// Where the simulation's water flows: from every cell to the one it drains to, over the
    /// simulation's own filled surface, as points and heights every few metres. Cut into the
    /// drawn ground's basins (`basins::Basins::build`), so the drawn ground's smoothing, which
    /// closes small valleys off, doesn't make lakes the simulation drains.
    paths: Vec<(Point, f64)>,
    /// The simulation's closed basins (`Terrain::basins`): their cells, by their centres on a
    /// grid of the simulation's spacing. Their water evaporates before it can spill, leaving a
    /// playa or a shallow salt lake, drawn as such; the drawn ground's filling would flood them
    /// to their rims, so lakes there are dropped (`level`). With them the cells lava flowed
    /// over in the run, which drain.
    terminal: std::collections::HashSet<(i64, i64)>,
    /// The cells that are the sea (`scenery::sea`), keyed as `terminal`: the drawn ground below
    /// sea level drains into them, and fills as lakes elsewhere.
    sea: std::collections::HashSet<(i64, i64)>,
    spacing: f64,
}

pub use crate::terrain::basins::LAKE_DEPTH;

/// Every cell's flow path to the cell it drains to, by the simulation's routing over its filled
/// surface (`flow::route`), as points `spacing` apart with heights interpolated along it.
fn flow_paths(t: &Terrain, spacing: f64) -> Vec<(Point, f64)> {
    let d = &t.domain;
    let n = d.len();
    let f = crate::terrain::flow::route(d, &t.bed, &t.outlets(), &vec![1.; n]);
    let mut out = vec![];
    for i in 0..n {
        let r = f.receiver[i];
        if r == i { continue; }
        let (a, b) = (cell_point(d, i), cell_point(d, r));
        let steps = (dist(a, b) / spacing).ceil().max(1.) as usize;
        for s in 0..=steps {
            let u = s as f64 / steps as f64;
            out.push(([a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u], f.filled[i] + (f.filled[r] - f.filled[i]) * u));
        }
    }
    out
}

impl Rivers {
    /// The rivers of `t`, whose cells `sea` are the sea (`scenery::sea`): where the drawn
    /// ground below sea level drains to.
    pub fn new(t: &Terrain, h: &Hydraulics, sea: &[bool]) -> Rivers {
        let courses = courses(t, h);
        let (extent, step) = match t.domain.layout {
            Layout::Patch { n, spacing, .. } => (0.5 * n as f64 * spacing, spacing / 8.),
            Layout::Sphere { .. } => (0., 1.),
        };
        let paths = if extent > 0. { flow_paths(t, step / 2.) } else { vec![] };
        let spacing = 8. * step;
        let terminal = if extent > 0. {
            let b = t.basins();
            // (And lava erupted in the run: fresh basalt, its flows' rubble and tubes, drains
            // whatever falls on it; ponds drawn in the hollows of its fields shone like snow.)
            (0..t.domain.len()).filter(|&i| b.closed[i] || t.lava_time.get(i).is_some_and(|&l| l > crate::terrain::simulation::NO_LAVA)).map(|i| {
                let q = cell_point(&t.domain, i);
                ((q[0] / spacing).round() as i64, (q[1] / spacing).round() as i64)
            }).collect()
        } else { Default::default() };
        let key = |i: usize| { let q = cell_point(&t.domain, i); ((q[0] / spacing).round() as i64, (q[1] / spacing).round() as i64) };
        let sea = if extent > 0. { (0..t.domain.len()).filter(|&i| sea[i]).map(key).collect() } else { Default::default() };
        Rivers { skeleton: Skeleton::new(&courses), courses, carve: std::sync::OnceLock::new(), basins: std::sync::OnceLock::new(), extent, step, paths, terminal, sea, spacing }
    }

    /// Level the courses over `ground` (patch point, spacing → height, metres, as drawn),
    /// unless done: each river's level from the ground at its centre and banks, less its
    /// freeboard, never rising downstream (its channel cut through the ground's bumps), but
    /// for deep basins along it; then where water stands on the ground (`basins`), the
    /// channels breaching it; and through the lakes that leaves, the lakes' levels.
    pub fn level(&self, ground: impl Fn(Point, f64) -> f64 + Sync) {
        if self.carve.get().is_some() { return; }
        use rayon::prelude::*;
        let sampled: Vec<Vec<(f64, f64)>> = self.courses.par_iter().map(|c| {
            (0..c.nodes.len()).map(|j| {
                let n = &c.nodes[j];
                let (a, b) = (c.nodes[j.saturating_sub(1)].p, c.nodes[(j + 1).min(c.nodes.len() - 1)].p);
                let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
                let len = dx.hypot(dz).max(1e-9);
                let o = bank_offset(n.half);
                let (nx, nz) = (-dz / len * o, dx / len * o);
                let local = (n.half / 2.).max(1.);
                let centre = ground(n.p, local);
                // The ground on the river's line and banks, and the simulation's own bed there:
                // routed by the simulation's fill, its only basins are real ones, where the
                // drawn ground's bumps across a valley (synthetic relief, smoothing) aren't.
                let g = centre.min(ground([n.p[0] + nx, n.p[1] + nz], local)).min(ground([n.p[0] - nx, n.p[1] - nz], local)).min(n.bed);
                (g - n.freeboard, centre)
            }).collect()
        }).collect();
        let raw: Vec<Vec<f64>> = sampled.iter().map(|c| c.iter().map(|x| x.0).collect()).collect();
        let drawn: Vec<Vec<f64>> = sampled.iter().map(|c| c.iter().map(|x| x.1).collect()).collect();
        // The rivers cut their channels (their levels never rising downstream), but for
        // stretches where filling would stand deep: those are lakes.
        let deep: Vec<Vec<bool>> = raw.iter().map(|r| lakes(r)).collect();
        let spills: Vec<Vec<Option<f64>>> = raw.iter().zip(&deep).map(|(r, k)| fills(r).into_iter().zip(k).map(|(f, &k)| k.then_some(f)).collect()).collect();
        let cut = levels(&self.courses, &raw, &spills);
        // Where water stands on the ground as drawn, the rivers' channels breaching it.
        let channels: Vec<(Point, f64)> = self.courses.iter().zip(&cut).zip(&deep)
            .flat_map(|((c, l), k)| c.nodes.iter().zip(l).zip(k).filter(|x| !*x.1).map(|((n, &l), _)| (n.p, l - 1.5 * n.depth)))
            .chain(self.paths.iter().copied())
            .collect();
        let basins = self.basins.get_or_init(|| {
            let s = self.spacing;
            // (Within a cell of the sea's: the drawn ground dips below sea level between the
            // cells along the shore.)
            let sea = |q: Point| {
                let (i, j) = ((q[0] / s).round() as i64, (q[1] / s).round() as i64);
                (-1..=1).any(|a| (-1..=1).any(|b| self.sea.contains(&(i + a, j + b))))
            };
            let mut b = crate::terrain::basins::Basins::build(self.extent, self.step, 8. * self.step, |q| ground(q, self.step), sea, &channels);
            b.drop_lakes(|q| self.terminal.contains(&((q[0] / s).round() as i64, (q[1] / s).round() as i64)));
            b
        });
        // The rivers' levels again, through the lakes the basins hold at the lakes' levels.
        let lake_levels: Vec<Vec<Option<f64>>> = self.courses.iter().map(|c| c.nodes.iter().map(|n| basins.lake(n.p)).collect()).collect();
        let mut lv = levels(&self.courses, &raw, &lake_levels);
        let mut kind: Vec<Vec<Kind>> = lake_levels.iter().map(|l| l.iter().map(|k| if k.is_some() { Kind::Lake } else { Kind::River }).collect()).collect();
        let found = falls(&self.courses, &mut lv, &mut kind);
        let _ = self.carve.set(Carve::new(&self.courses, &lv, &drawn, &kind, found));
    }
}

/// The rivers' water surface: a mesh that lets light up through it, as transparent water
/// does (`Geometry::transmits`), so the beds beneath are lit through it.
pub struct WaterSurface {
    pub mesh: crate::shapes::mesh::SmoothMesh,
    /// The planet's centre: the surface's normals face away from it, whichever way its
    /// triangles wind (the water material reads a normal facing down as light leaving the
    /// water from below, which made lakes seen from their shores dark).
    pub centre: Vector3<f64>,
    /// The water's attenuation per metre, per channel, at a point of the surface.
    pub attenuation: Attenuation,
    /// The share of light passing a point of the surface unscattered by what is in it (a
    /// stream's bubbles: `stream::StreamWater::clear`); all of it if none.
    pub clear: Option<Box<dyn Fn(&Vector3<f64>) -> f64 + Send + Sync>>,
    /// Where the water is (`scenery::Relief::holds_water`), if the mesh reaches beyond it:
    /// hits elsewhere are passed through. All of it if none.
    pub holds: Option<Box<dyn Fn(&Vector3<f64>) -> bool + Send + Sync>>,
}

/// The water's attenuation at a point (`WaterSurface`).
pub type Attenuation = Box<dyn Fn(&Vector3<f64>) -> crate::color::Color + Send + Sync>;

impl WaterSurface {
    fn up(&self, hit: Option<crate::intersection::RawIntersection>) -> Option<crate::intersection::RawIntersection> {
        hit.map(|mut h| {
            if h.normal.dot(&(h.point - self.centre)) < 0. { h.normal = -h.normal; }
            h
        })
    }

    /// The nearest hit on the water between `min` and `max` along `r`: on the mesh where it
    /// `holds` water. (A river's strip is drawn wider than the river so its edges tuck under
    /// the banks; where the ground beside the river drops below its level, as about a fall's
    /// amphitheatre, that margin hung in the air, black from below, sloping from the lip.)
    fn hit(&self, r: &crate::ray::Ray, min: f64, max: f64) -> Option<crate::intersection::RawIntersection> {
        use crate::shapes::geometry::Geometry as _;
        let Some(holds) = &self.holds else { return self.mesh.intersects_range(r, min, max) };
        let mut from = min;
        for _ in 0..8 {
            let h = self.mesh.intersects_range(r, from, max)?;
            if holds(&h.point) { return Some(h); }
            from = h.dist + 1e-4 * h.dist.max(1.);
        }
        None
    }
}

impl crate::shapes::geometry::Geometry for WaterSurface {
    fn intersects(&self, r: &crate::ray::Ray) -> Option<crate::intersection::RawIntersection> {
        if self.holds.is_none() { return self.up(self.mesh.intersects(r)); }
        self.up(self.hit(r, 0., f64::INFINITY))
    }
    fn intersects_beyond(&self, r: &crate::ray::Ray, min: f64) -> Option<crate::intersection::RawIntersection> {
        if self.holds.is_none() { return self.up(self.mesh.intersects_beyond(r, min)); }
        self.up(self.hit(r, min, f64::INFINITY))
    }
    fn intersects_range(&self, r: &crate::ray::Ray, min: f64, max: f64) -> Option<crate::intersection::RawIntersection> { self.up(self.hit(r, min, max)) }
    fn occludes(&self, r: &crate::ray::Ray, min: f64, max: f64) -> bool {
        if self.holds.is_none() { return self.mesh.occludes(r, min, max); }
        self.hit(r, min, max).is_some()
    }
    fn fast_intersects(&self, r: &crate::ray::Ray) -> bool {
        if self.holds.is_none() { return self.mesh.fast_intersects(r); }
        self.hit(r, 0., f64::INFINITY).is_some()
    }
    fn bounds(&self) -> crate::shapes::bbox::BBox { self.mesh.bounds() }
    fn primitives(&self) -> u64 { self.mesh.primitives() }
    fn kind(&self) -> &'static str { "river water" }
    fn transmits(&self) -> bool { true }

    fn transmittance(&self, r: &crate::ray::Ray, min: f64, max: f64) -> f64 {
        crate::color::luminance(&self.transmittance_color(r, min, max))
    }

    /// Light rising through the surface from under the water passes as the sea's does
    /// (`ocean::Ocean::transmittance_color`): Fresnel's transmission, and the water's absorption
    /// along the refracted path from the point the ray left; light going down into it is
    /// blocked (what is under water is reached through the surface's own shading).
    fn transmittance_color(&self, r: &crate::ray::Ray, min: f64, max: f64) -> crate::color::Color {
        use crate::color::Color;
        let Some(hit) = self.up(self.hit(r, min, max)) else { return Color::white() };
        let rd = r.rd.normalize();
        let cos_air = rd.dot(&hit.normal);
        if cos_air <= 0. { return Color::black(); }
        let depth = (hit.dist - min) * cos_air;
        let cos_water = (1. - (1. - cos_air * cos_air) / (crate::ocean::WATER_INDEX * crate::ocean::WATER_INDEX)).max(1e-3).sqrt();
        let a = (self.attenuation)(&hit.point).as_unbounded();
        let clear = self.clear.as_ref().map_or(1., |c| c(&hit.point));
        Color { rgb: a.rgb.map(|k| (-k * depth / cos_water).exp()) } * ((1. - crate::ocean::fresnel(cos_air)) * clear)
    }
}

/// The patch point of direction `d` on `domain`, if it is on the patch's side.
pub fn patch_point(domain: &Domain, d: &Vector3<f64>) -> Option<Point> {
    match &domain.layout {
        Layout::Patch { up, east, north, .. } if d.dot(up) > 0.1 => {
            let (x, z) = Domain::tangent(*up, *east, *north, domain.radius, d);
            Some([x, z])
        },
        _ => None,
    }
}

/// The direction of patch point `p` on `domain`.
pub fn patch_dir(domain: &Domain, p: Point) -> Vector3<f64> {
    match &domain.layout {
        Layout::Patch { up, east, north, .. } => (up * domain.radius + east * p[0] + north * p[1]).normalize(),
        Layout::Sphere { .. } => panic!("rivers are only modelled on patches"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_the_water_surface_is_only_where_it_holds_water() {
        use crate::shapes::geometry::Geometry;
        // A strip 20 m wide at y = 0, the water only on its half x < 0.
        let mesh = crate::shapes::mesh::SmoothMesh::from_indexed(&[crate::shapes::mesh::IndexedMesh {
            positions: vec![Vector3::new(-10., 0., -10.), Vector3::new(10., 0., -10.), Vector3::new(10., 0., 10.), Vector3::new(-10., 0., 10.)],
            normals: vec![], triangles: vec![[0, 2, 1], [0, 3, 2]], texcoords: vec![],
        }]);
        let water = WaterSurface { mesh, centre: Vector3::new(0., -100., 0.), attenuation: Box::new(|_| crate::color::Color::black()), clear: None,
            holds: Some(Box::new(|p| p.x < 0.)) };
        let down = |x: f64| crate::ray::Ray { ro: Vector3::new(x, 5., 0.), rd: Vector3::new(0., -1., 0.) };
        assert!(water.intersects(&down(-3.)).is_some_and(|h| (h.dist - 5.).abs() < 1e-9));
        assert!(water.intersects(&down(3.)).is_none());
        assert!(!water.occludes(&down(3.), 0., 10.) && water.occludes(&down(-3.), 0., 10.));
        // A sheet hanging over the water where none is held: passed through to the water.
        let mesh = crate::shapes::mesh::SmoothMesh::from_indexed(&[0., 2.].map(|y| crate::shapes::mesh::IndexedMesh {
            positions: vec![Vector3::new(-10., y, -10.), Vector3::new(10., y, -10.), Vector3::new(10., y, 10.), Vector3::new(-10., y, 10.)],
            normals: vec![], triangles: vec![[0, 2, 1], [0, 3, 2]], texcoords: vec![],
        }));
        let water = WaterSurface { holds: Some(Box::new(|p| p.y < 1.)), mesh, ..water };
        assert!(water.intersects(&down(3.)).is_some_and(|h| h.point.y.abs() < 1e-9));
    }

    fn node(x: f64, z: f64) -> Node { Node { p: [x, z], half: 5., depth: 1., freeboard: 0.5, bed: 0., slope: 1e-3, meanders: false, grain: 0.01, turbidity: 0., froude: 0.3, discharge: 1. } }

    #[test]
    fn test_a_dry_reach_bends_without_nan() {
        // A course with a stretch dry at the mean flow (no water, so no width) bends finitely.
        let mut n: Vec<Node> = (0..=400).map(|x| node(x as f64 * 5., 0.)).collect();
        for k in 100..120 { n[k].half = 0.; }
        let b = bend(&n, 7);
        assert!(b.iter().all(|x| x.p[0].is_finite() && x.p[1].is_finite()));
    }

    #[test]
    fn test_bends_give_the_sinuosity_and_keep_the_ends() {
        // A straight 2 km reach 10 m wide on a gentle slope, sampled every metre.
        let n: Vec<Node> = (0..=2000).map(|x| node(x as f64, 0.)).collect();
        let b = bend(&n, 7);
        assert_eq!(b[0].p, [0., 0.]);
        assert!(dist(b[2000].p, [2000., 0.]) < 1e-6);
        let length: f64 = b.windows(2).map(|w| dist(w[0].p, w[1].p)).sum();
        // Away from the tapered ends the target is 1.5; overall somewhat less.
        assert!(length / 2000. > 1.15 && length / 2000. < 1.6, "{}", length / 2000.);
        // A steep reach hardly bends; a meandering channel isn't bent again.
        let steep: Vec<Node> = n.iter().map(|v| Node { slope: 0.05, ..*v }).collect();
        let l: f64 = bend(&steep, 7).windows(2).map(|w| dist(w[0].p, w[1].p)).sum();
        assert!(l / 2000. < 1.08, "{}", l / 2000.);
        let channel: Vec<Node> = n.iter().map(|v| Node { meanders: true, ..*v }).collect();
        assert!(bend(&channel, 7).iter().zip(&n).all(|(a, b)| a.p == b.p));
    }

    fn course(start: usize, end: usize, area: f64, points: &[(f64, f64)]) -> Course {
        Course { nodes: points.iter().map(|&(x, z)| node(x, z)).collect(), start, end, area, joins: vec![] }
    }

    #[test]
    fn test_chaikin_keeps_ends_and_smooths() {
        let n = vec![node(0., 0.), node(100., 0.), node(100., 100.)];
        let s = chaikin(&chaikin(&n));
        assert_eq!(s[0].p, [0., 0.]);
        assert_eq!(s.last().unwrap().p, [100., 100.]);
        // The corner is cut: no point reaches it.
        assert!(s.iter().all(|v| dist(v.p, [100., 0.]) > 10.));
        let d = densify(&s);
        assert!(d.windows(2).all(|w| dist(w[0].p, w[1].p) <= 5. + 1e-9));
    }

    #[test]
    fn test_levels_never_rise_downstream_and_take_in_tributaries() {
        // Two tributaries meet at cell 9 and flow on to 20.
        let a = course(1, 9, 1., &[(0., 0.), (10., 0.), (20., 0.)]);
        let b = course(2, 9, 2., &[(0., 10.), (10., 10.), (20., 0.)]);
        let c = course(9, 20, 5., &[(20., 0.), (30., 0.), (40., 0.)]);
        let raw = vec![vec![10., 12., 8.], vec![9., 7., 11.], vec![15., 6., 9.]];
        let none: Vec<Vec<Option<f64>>> = raw.iter().map(|r| vec![None; r.len()]).collect();
        let l = levels(&[a, b, c], &raw, &none);
        assert_eq!(l[0], vec![10., 10., 8.]);
        assert_eq!(l[1], vec![9., 7., 7.]);
        // The main stem starts no higher than the lower tributary arrives.
        assert_eq!(l[2], vec![7., 6., 6.]);
    }

    #[test]
    fn test_a_tributary_hanging_high_over_a_broad_valley_runs_down_its_side() {
        // A tributary 1 km long, with a fall of its own 300 m from its end, arriving 400 m
        // above a river 5 m wide: its lip would stand 800 m up the valley's side.
        let pts: Vec<(f64, f64)> = (0..=1000).map(|x| (x as f64, 0.)).collect();
        let high = course(1, 9, 1., &pts);
        let main = course(9, 20, 5., &[(1000., 0.), (1100., 0.)]);
        let mut levels = vec![(0..=1000).map(|i| if i < 700 { 520. } else { 500. }).collect::<Vec<f64>>(), vec![100., 99.]];
        let mut kind = vec![vec![Kind::River; 1001], vec![Kind::River; 2]];
        let courses = [high, main];
        let f = falls(&courses, &mut levels, &mut kind);
        // No fall into a pool kilometres long, nor the knickpoint along the stretch it would have
        // flooded: the tributary comes down the valley's side, never below its foot plus the
        // freeboard, its levels never rising downstream.
        assert!(f.iter().all(|f| (levels[f.course][f.lip] - f.top).abs() < 1e-9), "{:?}", f.iter().map(|f| (f.lip, f.top)).collect::<Vec<_>>());
        assert!(f.iter().all(|f| f.top - f.foot < 100.), "{:?}", f.iter().map(|f| f.top - f.foot).collect::<Vec<_>>());
        let l = &levels[0];
        assert!(l.windows(2).all(|w| w[1] <= w[0] + 1e-9));
        let m = courses[1].nodes[0];
        assert!(l[1000] >= 100. + m.freeboard - 1e-9 && l[1000] < 110., "{}", l[1000]);
        assert!(l[900] > l[1000] + 30., "{} {}", l[900], l[1000]);
    }

    #[test]
    fn test_a_tributary_beside_its_river_comes_down_to_it() {
        // A tributary whose last 200 m run 20 m beside a river 10 m wide (its floodplain 35 m
        // out), its own level 12 m
        // above the river's: within the river's floodplain, it comes down to it, its fall (if
        // any) where it leaves the valley floor, not 200 m back along it where it still runs
        // beside the river.
        let mut pts: Vec<(f64, f64)> = (0..=100).map(|x| (x as f64, 120. - x as f64)).collect();
        pts.extend((1..=200).map(|x| (100. + x as f64, 20.)));
        let trib = course(1, 9, 1., &pts);
        let main = course(9, 20, 1., &(0..=300).map(|x| (x as f64, 0.)).collect::<Vec<_>>());
        let mut levels = vec![vec![112.; pts.len()], (0..=300).map(|x| 100. - 0.001 * x as f64).collect()];
        let mut kind = vec![vec![Kind::River; pts.len()], vec![Kind::River; 301]];
        let courses = [trib, main];
        let f = falls(&courses, &mut levels, &mut kind);
        let beside = 150; // 50 m into the stretch beside the river
        assert!(levels[0][beside] < 106., "{}", levels[0][beside]);
        for fall in &f { assert!(fall.lip < 100, "{}", fall.lip); }
    }

    #[test]
    fn test_a_tributary_beside_the_river_above_their_junction_comes_down_to_it() {
        // As above, but the river it runs beside is the stretch above their junction (another
        // course ending there), and the stretch below turns away south: it is still in the
        // river's valley.
        let mut pts: Vec<(f64, f64)> = (0..=100).map(|x| (x as f64, 120. - x as f64)).collect();
        pts.extend((1..=200).map(|x| (100. + x as f64, 20.)));
        let trib = course(1, 9, 1., &pts);
        let above = course(2, 9, 10., &(0..=300).map(|x| (x as f64, 0.)).collect::<Vec<_>>());
        let below = course(9, 20, 10., &(0..=300).map(|z| (300., -(z as f64))).collect::<Vec<_>>());
        let mut levels = vec![vec![112.; pts.len()], (0..=300).map(|x| 100.3 - 0.001 * x as f64).collect(),
            (0..=300).map(|z| 100. - 0.001 * z as f64).collect()];
        let mut kind = vec![vec![Kind::River; pts.len()], vec![Kind::River; 301], vec![Kind::River; 301]];
        let courses = [trib, above, below];
        let f = falls(&courses, &mut levels, &mut kind);
        assert!(levels[0][150] < 106., "{}", levels[0][150]);
        for fall in f.iter().filter(|f| f.course == 0) { assert!(fall.lip < 100, "{}", fall.lip); }
    }

    #[test]
    fn test_hanging_valleys_fall_and_small_steps_run_down() {
        // A tributary 100 m long joins, at cell 9, a river 5 m wide whose level is 30 m below
        // its own; another arrives at cell 9 only 2 m above it.
        let pts: Vec<(f64, f64)> = (0..=100).map(|x| (x as f64, 0.)).collect();
        let high = course(1, 9, 1., &pts);
        let low = course(2, 9, 1., &pts.iter().map(|&(x, z)| (x, z + 300.)).collect::<Vec<_>>());
        let main = course(9, 20, 5., &[(100., 0.), (200., 0.)]);
        let mut levels = vec![vec![130.; 101], vec![102.; 101], vec![100., 99.]];
        let mut kind = vec![vec![Kind::River; 101], vec![Kind::River; 101], vec![Kind::River; 2]];
        let courses = [high, low, main];
        let f = falls(&courses, &mut levels, &mut kind);
        assert_eq!(f.len(), 1);
        let fall = &f[0];
        assert_eq!(fall.course, 0);
        assert!((fall.top - fall.foot - 30.).abs() < 1e-9);
        // The lip is on the bank, beyond the main river's half width; past it the tributary's
        // water is its pool, an inlet of the main river, at its level.
        let m = courses[2].nodes[0];
        let setback = m.half * (1. + 2. * FLOODPLAIN) + 2. + (30. - m.freeboard) / VALLEY_SIDE;
        assert!(100. - fall.node.p[0] >= setback && 100. - fall.node.p[0] < setback + 1.5, "{:?}", fall.node.p);
        assert!(levels[0][fall.lip + 1..].iter().all(|&l| l == fall.foot) && levels[0][fall.lip] == fall.top);
        assert!((fall.pool - (100. - fall.node.p[0])).abs() < 1e-9);
        assert!(fall.jet.speed > 0. && fall.jet.height == 30.);
        // Its curtain runs from the lip down to the foot, widening; the ground is cut away
        // past the lip, not before it.
        let (v, t) = fall.sheet(10, 2);
        assert_eq!(t.len(), 10 * 2 * 2);
        assert!((v[0].1 - fall.top).abs() < 1e-9 && (v[v.len() - 1].1 - fall.foot).abs() < 1e-9);
        let width = |r: usize| dist(v[r * 3].0, v[r * 3 + 2].0);
        assert!(width(10) > width(0) && (width(0) - fall.jet.width).abs() < 1e-9);
        // The ground: the tributary's channel up to the lip, then the fall's face, near
        // vertical, then its pool, deeper than the river.
        let ground: Vec<Vec<f64>> = levels.iter().map(|l| l.iter().map(|x| x + 40.).collect()).collect();
        let carve = Carve::new(&courses, &levels, &ground, &kind, f.clone());
        let fall = &carve.falls[0];
        let at = |x: f64, y: f64| carve.surface(fall.point(x, y)).unwrap().0;
        let deepest = 1.5 * fall.node.depth;
        assert!((at(-3., 0.) - (fall.top - deepest)).abs() < 1e-6, "{}", at(-3., 0.));
        let (height, run) = (fall.top - fall.foot, (fall.top - fall.foot) / FACE);
        // Under the water it drops sheer from the lip to the pool's floor, as deep as the jet
        // scours it (`Fall::scour_depth`; this trickle, 0.1 m²/s, no deeper than the river).
        let floor = fall.foot - fall.scour_depth();
        assert!(fall.scour_depth() >= deepest);
        // A stream of half a cubic metre a second a metre falling 30 m scours about 3 m.
        let mut strong = fall.clone();
        strong.jet.q = 0.55;
        assert!((strong.scour_depth() - 1.9 * 30f64.powf(0.225) * 0.55f64.powf(0.54)).abs() < 1e-9 && (strong.scour_depth() - 2.96).abs() < 0.01, "{}", strong.scour_depth());
        assert!((at(0.5 * run, 0.) - floor).abs() < 1e-6, "{} {}", at(0.5 * run, 0.), floor);
        assert!((at(run + 3., 0.) - floor).abs() < 1e-6, "{} {}", at(run + 3., 0.), floor);
        // Beside the water the rock stands out downstream, and further out the face curves
        // downstream round the pool: the amphitheatre.
        // The pool is a bowl scoured wider than the fall (`Fall::bowl`), its water reaching
        // out to the bowl's sides beside the curtain; beyond them the rock stands out
        // downstream.
        let bowl = fall.bowl();
        assert!(bowl > 1.2 * fall.node.half && bowl < 3. * fall.node.half, "{} {}", bowl, fall.node.half);
        assert!(at(0.5 * run, 0.9 * bowl) < fall.foot, "{}", at(0.5 * run, 0.9 * bowl));
        assert!(carve.water_at(fall.point(0.5 * run, 0.9 * bowl)).is_some());
        assert!(at(0.5 * run, bowl + 6.) > at(0.5 * run, 0.) + 5., "{} {}", at(0.5 * run, bowl + 6.), at(0.5 * run, 0.));
        assert!(at(run + 3., 40.) > at(run + 3., 0.) + 10., "{} {}", at(run + 3., 40.), at(run + 3., 0.));
        // And the whole is one surface: no step on a fine grid steeper than the face.
        // (The face is a cliff, so its risers and the pool's walls are near vertical: a quarter
        // metre may span metres of it; a seam, where the long profile's levels met unmatched,
        // is the fall's whole height.)
        let step = 0.25;
        let grid: Vec<Vec<f64>> = (0..240).map(|i| (0..200).map(|k| at(-20. + step * i as f64, -25. + step * k as f64)).collect()).collect();
        for i in 0..239 {
            for k in 0..199 {
                for d in [grid[i + 1][k] - grid[i][k], grid[i][k + 1] - grid[i][k]] {
                    assert!(d.abs() < 0.5 * height, "{} at {} {}", d, i, k);
                }
            }
        }
        // Down the river below it, how far from where the jet lands; not above the lip, nor on
        // the other tributary beside it.
        let landing = fall.jet.speed * fall.jet.time_to(height);
        let (f2, below) = carve.below_fall(fall.point(30., 1.)).unwrap();
        assert!(f2.lip == fall.lip && (below - (30. - landing)).abs() < 0.5, "{} {}", below, 30. - landing);
        assert!(carve.below_fall(fall.point(-5., 0.)).is_none());
        assert!(carve.below_fall([50., 300.]).is_none());
        // The rapids: down to the main river's level at the junction, never rising.
        assert!((levels[1][100] - 100.).abs() < 1e-9);
        assert!(levels[1].windows(2).all(|w| w[1] <= w[0]));
        assert!(kind[1].iter().all(|&k| k == Kind::River));
    }

    #[test]
    fn test_bedrock_steps_fall() {
        // A river 1 km long, gentle, then dropping 60 m over 100 m, then gentle again.
        let pts: Vec<(f64, f64)> = (0..=1000).map(|x| (x as f64, 0.)).collect();
        let c = course(1, 2, 1., &pts);
        let mut levels: Vec<f64> = (0..=1000).map(|x| {
            let x = x as f64;
            if x < 500. { 200. - 0.01 * x } else if x < 600. { 195. - 0.6 * (x - 500.) } else { 135. - 0.01 * (x - 600.) }
        }).collect();
        let kind = vec![Kind::River; 1001];
        let f = knickpoints(0, &c, &mut levels, &kind);
        assert_eq!(f.len(), 1);
        let fall = &f[0];
        assert_eq!(fall.lip, 500);
        // It drops what a cascade can't hold over the run beyond its pool: 60 - 0.3 (100 -
        // pool) m; the pool flat at its foot past where the jet lands.
        assert!(fall.pool > 5. && fall.pool < 100., "{}", fall.pool);
        let landing = dist(fall.node.p, fall.landing);
        assert!(fall.pool > landing, "{} {}", fall.pool, landing);
        assert!((fall.top - fall.foot - (60. - STEP * (100. - fall.pool))).abs() < 1e-6, "{}", fall.top - fall.foot);
        assert!((501..=500 + fall.pool.floor() as usize).all(|j| levels[j] == fall.foot));
        // Below, the river runs on as a cascade to the run's foot, never rising.
        assert!((levels[500 + fall.pool.ceil() as usize] - (fall.foot - STEP * (fall.pool.ceil() - fall.pool))).abs() < 1e-6);
        assert!((levels[600] - 135.).abs() < 1e-6);
        assert!(levels.windows(2).all(|w| w[1] <= w[0] + 1e-12));
        // A gentle river has none.
        let mut gentle: Vec<f64> = (0..=1000).map(|x| 100. - 0.1 * x as f64).collect();
        assert!(knickpoints(0, &c, &mut gentle, &kind).is_empty());
    }

    #[test]
    fn test_a_falls_beds_are_no_sharper_than_the_mesh_drawing_them() {
        // The fall of `test_bedrock_steps_fall`, carved: its walls stand in beds, risers and
        // ledges a metre or two apart. Drawn by a mesh of spacing `local`, the surface between
        // two vertices is their line: so the carving, sampled halfway between, should be near
        // that line, or the mesh draws it as spikes (fins along the walls). Finely drawn, the
        // beds show.
        let pts: Vec<(f64, f64)> = (0..=1000).map(|x| (x as f64, 0.)).collect();
        let c = course(1, 2, 1., &pts);
        let mut levels: Vec<f64> = (0..=1000).map(|x| {
            let x = x as f64;
            if x < 500. { 200. - 0.01 * x } else if x < 600. { 195. - 0.6 * (x - 500.) } else { 135. - 0.01 * (x - 600.) }
        }).collect();
        let kind = vec![Kind::River; 1001];
        let f = knickpoints(0, &c, &mut levels, &kind);
        let ground = vec![210.; 1001];
        let carve = Carve::new(std::slice::from_ref(&c), &[levels], &[ground], &[kind], f);
        let stray = |local: f64| {
            let (mut sum, mut n) = (0., 0.);
            for i in 0..400 {
                for j in 0..160 {
                    let (x, y) = (440. + 0.5 * i as f64, -40. + 0.5 * j as f64);
                    for (dx, dy) in [(local, 0.), (0., local)] {
                        let g = |x: f64, y: f64| carve.carved([x, y], 210., local);
                        let mid = g(x + dx / 2., y + dy / 2.);
                        sum += (mid - 0.5 * (g(x, y) + g(x + dx, y + dy))).abs();
                        n += 1.;
                    }
                }
            }
            sum / n
        };
        // (Its risers sharp at any spacing, 0.17 m on average; its cliffs' edges, which any
        // mesh cuts, are most of what is left.)
        let coarse = stray(1.);
        assert!(coarse < 0.14, "drawn at 1 m, the carving strays {coarse} m from the mesh's lines on average");
    }

    #[test]
    fn test_lakes_fill_depressions() {
        // A basin 20 m deep between two stretches of river; a 2 m dip is carved, not a lake.
        let raw = [110., 108., 90., 88., 95., 104., 103., 101., 103., 100.];
        let k = lakes(&raw);
        assert_eq!(k, vec![false, false, true, true, true, false, false, false, false, false]);
        // Out of the lake the river runs on down its own ground; the lake stands at its spill.
        let c = course(1, 2, 1., &(0..10).map(|x| (x as f64, 0.)).collect::<Vec<_>>());
        let spill: Vec<Option<f64>> = fills(&raw).into_iter().zip(&k).map(|(f, &k)| k.then_some(f)).collect();
        let l = levels(std::slice::from_ref(&c), &[raw.to_vec()], &[spill]);
        assert_eq!(&l[0][2..5], &[104., 104., 104.]);
        assert_eq!(&l[0][5..], &[104., 103., 101., 101., 100.]);
        assert_eq!(&l[0][..2], &[110., 108.]);
        // A lake whose level the drawn ground knows better (the basins'), lower than the ground
        // the river leaves it over: the river leaves no higher than the lake. And upstream,
        // where the river's ground is below the lake's level, the lake backs it up.
        let raw = [110., 99., 98., 97., 97., 106., 105., 103., 103., 100.];
        let lake = [None, None, Some(101.), Some(101.), Some(101.), None, None, None, None, None];
        let l = levels(&[c], &[raw.to_vec()], &[lake.to_vec()]);
        assert_eq!(l[0], vec![110., 101., 101., 101., 101., 101., 101., 101., 101., 100.]);
    }

    #[test]
    fn test_riffles_keep_their_spacing_where_a_long_river_widens() {
        // A river 30 km long, widening from 10 m to 30 m: its pool-riffle sequences counted
        // width by width, so a metre down it is a metre's worth of sequences at its width there
        // (30 km over the width there moved by tens of sequences between points metres apart).
        let mut c = course(1, 2, 1., &(0..=300).map(|k| (100. * k as f64, 0.)).collect::<Vec<_>>());
        for (k, n) in c.nodes.iter_mut().enumerate() { n.half = 5. + 10. * k as f64 / 300.; }
        let n = c.nodes.len();
        let carve = Carve::new(&[c], &[vec![100.; n]], &[vec![104.; n]], &[vec![Kind::River; n]], vec![]).with_banks(0.);
        for x in [50., 15_020., 29_950.] {
            let (node, _, s) = carve.water_at([x, 0.]).unwrap();
            let (_, _, t) = carve.water_at([x + 1., 0.]).unwrap();
            let per_metre = t[2] - s[2];
            let spacing = crate::terrain::river_water::riffle_spacing(2. * node.half);
            assert!((per_metre * spacing - 1.).abs() < 0.01, "{} m: {} sequences a metre, spacing {}", x, per_metre, spacing);
        }
    }

    #[test]
    fn test_a_rivers_banks_wander_about_its_width() {
        // A straight river 10 m wide and 2 km long: its width wanders along it, a tenth or so
        // either way, never past BANK_MOST, its mean the hydraulics'.
        let c = course(1, 2, 1., &(0..=40).map(|k| (50. * k as f64, 0.)).collect::<Vec<_>>());
        let carve = Carve::new(&[c], &[vec![100.; 41]], &[vec![104.; 41]], &[vec![Kind::River; 41]], vec![]);
        let halves: Vec<f64> = (0..2000).map(|x| carve.surface([x as f64, 0.]).unwrap().1).collect();
        let mean = halves.iter().sum::<f64>() / halves.len() as f64;
        let (lo, hi) = halves.iter().fold((f64::MAX, 0f64), |(lo, hi), &h| (lo.min(h), hi.max(h)));
        assert!((mean - 5.).abs() < 0.3 && lo < 4.6 && hi > 5.4 && hi <= 5. * BANK_MOST && lo >= 5. * (2. - BANK_MOST), "{} {} {}", mean, lo, hi);
        // Without seams: the bank turns no more than some 20° from a metre to the next.
        let jump = halves.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f64::max);
        assert!(jump < 0.35, "{}", jump);
    }

    #[test]
    fn test_a_muddy_river_stays_muddy_across_a_hollow_and_settles_only_where_still() {
        // A muddy river (its cells' flux: 300 g/m³) ending at cell 7, where a course leaving
        // it starts over cells of a hollow the simulation filled, which pass on none.
        let mut a = course(1, 7, 1., &(0..=20).map(|k| (10. * k as f64, 0.)).collect::<Vec<_>>());
        let mut b = course(7, 9, 2., &(20..=80).map(|k| (10. * k as f64, 0.)).collect::<Vec<_>>());
        for n in a.nodes.iter_mut().chain(b.nodes.iter_mut()) { n.discharge = 10.; n.half = 10.; }
        for n in a.nodes.iter_mut() { n.turbidity = 300.; }
        let mut courses = vec![a, b];
        carry_turbidity(&mut courses);
        let b = &courses[1].nodes;
        // Still as muddy 600 m on: its turbulence keeps fine silt suspended (a metre deep on a
        // slope of 1e-3, shear velocity 0.1 m/s, Rouse number 0.0025).
        assert!(b[0].turbidity > 299. && b[60].turbidity > 299., "{} {}", b[0].turbidity, b[60].turbidity);
        // But where the water lies still, the silt settles out over the depth: e^(-1e-4 600 /
        // 0.5) of it left (half a cubic metre a second a metre wide).
        let mut a = course(1, 7, 1., &(0..=60).map(|k| (10. * k as f64, 0.)).collect::<Vec<_>>());
        for n in a.nodes.iter_mut() { (n.discharge, n.half, n.slope, n.turbidity) = (10., 10., 0., 0.); }
        a.nodes[0].turbidity = 300.;
        let mut courses = vec![a];
        carry_turbidity(&mut courses);
        let t = courses[0].nodes[60].turbidity;
        assert!((t - 300. * (-0.12f64).exp()).abs() < 1., "{t}");
        // Clear water flowing in along it dilutes it: twice the discharge, half as muddy.
        let mut a = course(1, 7, 1., &(0..=10).map(|k| (10. * k as f64, 0.)).collect::<Vec<_>>());
        for (k, n) in a.nodes.iter_mut().enumerate() { (n.discharge, n.turbidity) = (5. + 0.5 * k as f64, 0.); }
        a.nodes[0].turbidity = 300.;
        let mut courses = vec![a];
        carry_turbidity(&mut courses);
        assert!((courses[0].nodes[10].turbidity - 150.).abs() < 1., "{}", courses[0].nodes[10].turbidity);
        // And clear water joining it dilutes it by its share of the discharge.
        let mut a = course(1, 7, 1., &[(0., 0.), (100., 0.)]);
        let mut c = course(3, 7, 1., &[(0., 50.), (100., 0.)]);
        let mut b = course(7, 9, 2., &[(100., 0.), (110., 0.)]);
        for n in a.nodes.iter_mut().chain(c.nodes.iter_mut()) { n.discharge = 5.; n.half = 5.; }
        for n in a.nodes.iter_mut() { n.turbidity = 300.; }
        for n in b.nodes.iter_mut() { n.discharge = 10.; n.half = 8.; }
        let mut courses = vec![a, c, b];
        carry_turbidity(&mut courses);
        assert!((courses[2].nodes[0].turbidity - 150.).abs() < 1., "{}", courses[2].nodes[0].turbidity);
    }

    #[test]
    fn test_a_rivers_banks_wander_smoothly_far_down_a_course_whose_width_changes() {
        // 60 km of river whose width changes by centimetres from node to node, as the
        // hydraulics' does: the banks still wander over stretches a few widths long, not
        // jumping from one point to the next (read at metres along over the width, the noise
        // swept through whole stretches as the width changed, far down the course: fins).
        let pts: Vec<(f64, f64)> = (0..=6000).map(|k| (10. * k as f64, 0.)).collect();
        let mut c = course(1, 2, 1., &pts);
        for (k, n) in c.nodes.iter_mut().enumerate() { n.half = 10. + 0.5 * (0.37 * k as f64).sin(); }
        let n = c.nodes.len();
        let carve = Carve::new(&[c], &[vec![100.; n]], &[vec![104.; n]], &[vec![Kind::River; n]], vec![]);
        let halves: Vec<f64> = (0..800).map(|k| carve.surface([50000. + 0.25 * k as f64, 0.]).unwrap().1).collect();
        let jump = halves.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f64::max);
        assert!(jump < 0.06, "the bank moves {jump} m in a quarter metre");
    }

    #[test]
    fn test_the_valley_side_does_not_wander_with_the_banks() {
        // A straight river whose banks wander: its channel's width changes along it, but the
        // valley's side beyond the floodplain stands where it would without the wander.
        let pts: Vec<(f64, f64)> = (0..=40).map(|k| (10. * k as f64, 0.)).collect();
        let c = course(1, 2, 1., &pts);
        let carve = |banks: f64| Carve::new(&[c.clone()], &[vec![100.; 41]], &[vec![104.; 41]], &[vec![Kind::River; 41]], vec![]).with_banks(banks);
        let (plain, wandering) = (carve(0.), carve(BANK_WANDER));
        let mut widths = vec![];
        for k in 0..200 {
            let x = 100. + k as f64;
            widths.push(wandering.surface([x, 0.]).unwrap().1);
            let (a, b) = (plain.surface([x, 45.]).unwrap().0, wandering.surface([x, 45.]).unwrap().0);
            assert!((a - b).abs() < 1e-9, "at {x}: {a} without the wander, {b} with");
        }
        let (lo, hi) = widths.iter().fold((f64::MAX, f64::MIN), |(lo, hi), &w| (lo.min(w), hi.max(w)));
        assert!(hi - lo > 0.5, "the banks wander: {lo} to {hi}");
    }

    #[test]
    fn test_carved_channel() {
        // A straight river along x, level 100, 10 m wide, 1 m deep on average.
        let c = course(1, 2, 1., &[(0., 0.), (50., 0.), (100., 0.)]);
        let carve = Carve::new(&[c], &[vec![100., 100., 100.]], &[vec![104., 104., 104.]], &[vec![Kind::River; 3]], vec![]).with_banks(0.);
        let (centre, half) = carve.surface([50., 0.]).unwrap();
        assert_eq!(half, 5.);
        assert!((centre - 98.5).abs() < 1e-9, "{}", centre);
        // The channel is a parabola 1.5 m deep at the centre under the water, meeting the
        // water's edge at its level and rising on to its rim at the bankfull level, half a
        // metre up: 2 m above its bottom, so √(2 / 1.5) as wide as the water. Then the
        // floodplain, flat at that level for three widths; then the valley's side, 1 in 2.
        let rim = 5. * (2f64 / 1.5).sqrt();
        assert!((carve.surface([50., 5.]).unwrap().0 - 100.).abs() < 1e-9);
        assert!((carve.surface([50., 5.5]).unwrap().0 - (98.5 + 2. * (5.5 / rim).powi(2))).abs() < 1e-9);
        assert!((carve.surface([50., rim]).unwrap().0 - 100.5).abs() < 1e-9);
        assert!((carve.surface([50., 35.]).unwrap().0 - 100.5).abs() < 1e-9);
        assert!((carve.surface([50., rim + 40.]).unwrap().0 - 105.5).abs() < 1e-9);
        assert!(carve.surface([50., 200.]).is_none());
        // How far from the water: none in it, 3 m from a point 8 m off the line of a river 5 m
        // in half width; and unknown beyond the carving's reach.
        assert_eq!(carve.edge([50., 2.]), Some(0.));
        assert!((carve.edge([50., -8.]).unwrap() - 3.).abs() < 1e-9);
        assert_eq!(carve.edge([50., 200.]), None);
        assert_eq!(carve.nearest_bed([50., -8.]).map(|b| b.1), Some(0.01));
        // The channel reaches past the water to its rim: in it (bare bed) half a metre beyond
        // the water's edge, out of it a metre beyond the rim.
        assert!(carve.channel([50., 5.5]).unwrap().3 < 0.);
        assert!((carve.channel([50., rim + 1.]).unwrap().3 - 1.).abs() < 1e-9);
        // Ground above the water is cut down to the bed, but only where the mesh shows it.
        assert!((carve.carved([50., 0.], 104., 1.) - 98.5).abs() < 1e-9);
        assert_eq!(carve.carved([50., 0.], 104., 20.), 104.);
        assert_eq!(carve.carved([50., 0.], 97., 1.), 97.);
        // The water: within the river, at its level.
        assert_eq!(carve.level([50., 3.], 0.).map(|l| l.0), Some(100.));
        assert_eq!(carve.level([50., 7.], 0.), None);
        assert_eq!(carve.level([50., 7.], 20.).map(|l| l.0), Some(100.));
        // Its surface: a strip of two triangles a segment, a little wider than the water.
        let (v, t) = carve.ribbon(|_, _| true);
        assert_eq!(v.len(), 6);
        assert_eq!(t.len(), 4);
        assert!(v.iter().all(|(p, l)| *l == 100. && p[1].abs() > 5.));
    }

    #[test]
    fn test_a_landscapes_courses() {
        use crate::terrain::hydraulics::HydraulicParams;
        use crate::terrain::simulation::TerrainParams;
        let mut p = TerrainParams::default();
        p.planet.seed = 5;
        p.step = 500.;
        let mut t = Terrain::new(Domain::patch(40., 10., 32, 500., 6.371e6), p);
        t.run_to(3000.);
        let h = Hydraulics::new(&t, None, &HydraulicParams::default());
        let cs = courses(&t, &h);
        assert!(!cs.is_empty());
        // Each course ends where the next downstream starts, or at an outlet; in order of area.
        let starts: BTreeSet<usize> = cs.iter().map(|c| c.start).collect();
        let outlets = t.outlets();
        for c in &cs {
            assert!(starts.contains(&c.end) || outlets[c.end] || !is_river(&t, t.receiver[c.end]) || c.end == t.receiver[c.end],
                "course ending at {} goes nowhere", c.end);
            assert!(c.nodes.iter().all(|n| n.half > 0. && n.depth >= 0. && n.freeboard >= 0.));
        }
        assert!(cs.windows(2).all(|w| w[0].area <= w[1].area));
        // Levelled over the simulation's own surface, no course rises downstream.
        let r = Rivers::new(&t, &h, &crate::terrain::scenery::sea(&t, None));
        let corners = crate::terrain::scenery::corner_heights(&t);
        r.level(|q, _| crate::terrain::scenery::sample(&t.domain, &corners, &patch_dir(&t.domain, q)));
        let carve = r.carve.get().unwrap();
        for c in &carve.courses {
            assert!(c.windows(2).all(|w| w[0].kind != Kind::River || w[1].kind != Kind::River || w[1].level <= w[0].level));
        }
    }
}

