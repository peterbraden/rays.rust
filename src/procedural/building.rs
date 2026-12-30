//! # Buildings
//!
//! A start on procedural buildings: for now one kind, a log cottage in snow, built from parts
//! a builder of other buildings will share. A building is laid out in its own frame (x along
//! the ridge, z out of the front, y up, the origin on the ground at the middle of its
//! footprint) as **walls** (each a frame: along it, up, and out of it) with **openings** in
//! them (doors and windows, each fitted with a frame, a sash or planks), a **roof** over them,
//! a **chimney**, and a **plinth** of stone under it all; then **weather** settles on it: snow
//! lying on the roof and the sills, and icicles hanging from the eaves. Each part is a mesh in
//! a material of its own (`Part`), so a scene can dress the building as it likes, and each
//! window's light is a patch of its own, so the light BVH and the sampling of area lights
//! find it.
//!
//! The cottage is the Nordic and Alpine log house: walls of horizontal logs, the side walls'
//! courses half a log higher than the front and back walls' so that they cross at the
//! corners, saddle-notched, their ends running past (the Scandinavian *laftverk*; Terje
//! Planke, *Tradisjonelt tømmerhus*, 2013, has the joints). Scribed logs sit a little into
//! each other, so each course is 1.7 radii above the last. The gable ends are logs too, cut
//! shorter course by course to the roof's pitch, and the roof rests on purlins and a ridge
//! beam that run out through the gables and carry the overhang there. Openings are cut
//! through whole courses, so their heads and sills come at the seams between logs, and are
//! lined with planks that hide the logs' cut ends. Stone is laid in courses of rounded
//! blocks, proud of a mortar core.
//!
//! Snow on a roof (`snow_pad`) is a slab lying on its plane, as deep as `snow` give or take
//! a fifth, rounded over its edges as a cushion is, and at the eaves curling over the edge in
//! a cornice that droops as it reaches out (snow creeps down a roof and over its edge before
//! it breaks off: Ronald L. Sack, "Snow loads on sloped roofs", 1988, and the overhangs in
//! the Swiss snow-load surveys). Icicles hang where meltwater from the roof refreezes at the
//! cold eaves: many short, a few long, tapering to a point, rippled where each drip froze.
use crate::geometry::Pcg32;
use crate::na::{Rotation3, Vector3};
use crate::noise::PerlinNoise;
use crate::shapes::mesh::{vertex_normals, IndexedMesh};
use std::f64::consts::{PI, TAU};

type V = Vector3<f64>;

/// The parts of a building, each in a material of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Part {
    /// Logs lying along x (the front and back walls, purlins and ridge), and along z (the
    /// gable walls): apart so that a wood's grain can follow each.
    LogsAlongX,
    LogsAlongZ,
    /// The logs' sawn ends.
    LogEnds,
    /// Moss stuffed between the logs.
    Chinking,
    Stone,
    /// Rubble walls laid of several stones (`Stone`, these, and `Stone3`), each its own colour.
    Stone2,
    Stone3,
    /// Stone dressed square: quoins, lintels, sills, copes.
    Dressed,
    /// Chimney pots.
    Pots,
    Mortar,
    Roof,
    /// Boards round the openings, sashes, bargeboards.
    Trim,
    Door,
    Iron,
    Snow,
    Icicles,
    Wreath,
    Ribbon,
}

impl Part {
    pub const ALL: [Part; 18] = [Part::LogsAlongX, Part::LogsAlongZ, Part::LogEnds, Part::Chinking, Part::Stone,
        Part::Stone2, Part::Stone3, Part::Dressed, Part::Pots, Part::Mortar, Part::Roof,
        Part::Trim, Part::Door, Part::Iron, Part::Snow, Part::Icicles, Part::Wreath, Part::Ribbon];

    /// Its name in a scene's `"materials"`.
    pub fn name(&self) -> &'static str {
        match self {
            Part::LogsAlongX | Part::LogsAlongZ => "logs",
            Part::LogEnds => "log_ends",
            Part::Chinking => "chinking",
            Part::Stone => "stone",
            Part::Stone2 => "stone_2",
            Part::Stone3 => "stone_3",
            Part::Dressed => "dressed_stone",
            Part::Pots => "pots",
            Part::Mortar => "mortar",
            Part::Roof => "roof",
            Part::Trim => "trim",
            Part::Door => "door",
            Part::Iron => "iron",
            Part::Snow => "snow",
            Part::Icicles => "icicles",
            Part::Wreath => "wreath",
            Part::Ribbon => "ribbon",
        }
    }
}

/// A frame in the building: a point and three axes, `u` and `v` across a surface and `n` out
/// of it.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub origin: V,
    pub u: V,
    pub v: V,
    pub n: V,
}

impl Frame {
    pub fn at(&self, u: f64, v: f64, n: f64) -> V {
        self.origin + self.u * u + self.v * v + self.n * n
    }
}

/// Meshes gathered by part.
#[derive(Default)]
pub struct Parts {
    pub meshes: std::collections::BTreeMap<Part, Vec<IndexedMesh>>,
}

impl Parts {
    pub fn add(&mut self, part: Part, mesh: IndexedMesh) {
        if !mesh.triangles.is_empty() {
            self.meshes.entry(part).or_default().push(mesh);
        }
    }

    pub fn triangles(&self) -> usize {
        self.meshes.values().flatten().map(|m| m.triangles.len()).sum()
    }
}

fn empty() -> IndexedMesh {
    IndexedMesh { positions: vec![], normals: vec![], triangles: vec![], texcoords: vec![], pattern: vec![] }
}

/// Add the triangle (a, b, c) of `m`'s vertices, wound so that its normal faces `towards`.
fn facing(m: &mut IndexedMesh, a: usize, b: usize, c: usize, towards: &V) {
    let p = &m.positions;
    let n = (p[b] - p[a]).cross(&(p[c] - p[a]));
    m.triangles.push(if n.dot(towards) >= 0. { [a, b, c] } else { [a, c, b] });
}

/// A flat quadrilateral, its own vertices, facing `towards`.
fn quad(m: &mut IndexedMesh, corners: [V; 4], towards: V) {
    let n = (corners[1] - corners[0]).cross(&(corners[2] - corners[0]));
    let n = if n.dot(&towards) >= 0. { n } else { -n };
    let n = n.try_normalize(1e-15).unwrap_or(towards);
    let k = m.positions.len();
    for c in corners {
        m.positions.push(c);
        m.normals.push(n);
    }
    facing(m, k, k + 1, k + 2, &n);
    facing(m, k, k + 2, k + 3, &n);
}

/// A box about `c` with half-extent vectors `a`, `b`, `e` (at right angles), flat faced.
pub fn cuboid(m: &mut IndexedMesh, c: V, a: V, b: V, e: V) {
    for (x, y, z) in [(a, b, e), (b, e, a), (e, a, b)] {
        for s in [1., -1.] {
            let f = c + x * s;
            quad(m, [f - y - z, f + y - z, f + y + z, f - y + z], x * s);
        }
    }
}

/// A flat triangle, its own vertices, facing `towards`.
fn triangle(m: &mut IndexedMesh, corners: [V; 3], towards: V) {
    let n = (corners[1] - corners[0]).cross(&(corners[2] - corners[0]));
    let n = if n.dot(&towards) >= 0. { n } else { -n };
    let n = n.try_normalize(1e-15).unwrap_or(towards);
    let k = m.positions.len();
    for c in corners {
        m.positions.push(c);
        m.normals.push(n);
    }
    facing(m, k, k + 1, k + 2, &n);
}

/// A box like `cuboid`, its edges and corners chamfered by `bevel`: nothing made by hand has
/// a perfectly sharp edge, and the chamfers catch the light along it.
pub fn bevelled(m: &mut IndexedMesh, c: V, a: V, b: V, e: V, bevel: f64) {
    let axes = [a, b, e];
    let bevel = bevel.min(0.45 * axes.iter().map(|x| x.norm()).fold(f64::INFINITY, f64::min));
    if bevel <= 0. {
        return cuboid(m, c, a, b, e);
    }
    let unit = axes.map(|x| x.normalize());
    // The corner with signs `s`, pulled in from it along the two axes other than `face`.
    let at = |s: [f64; 3], face: usize| -> V {
        let mut p = c + a * s[0] + b * s[1] + e * s[2];
        for k in 0 .. 3 {
            if k != face { p -= unit[k] * (s[k] * bevel); }
        }
        p
    };
    let signs = [-1., 1.];
    for face in 0 .. 3 {
        let (j, k) = ((face + 1) % 3, (face + 2) % 3);
        for sf in signs {
            let corner = |sj: f64, sk: f64| { let mut s = [0.; 3]; s[face] = sf; s[j] = sj; s[k] = sk; at(s, face) };
            quad(m, [corner(-1., -1.), corner(1., -1.), corner(1., 1.), corner(-1., 1.)], unit[face] * sf);
        }
    }
    // The chamfers along the edges: between faces `p` and `q`, running along the third axis.
    for (p, q, r) in [(0, 1, 2), (1, 2, 0), (2, 0, 1)] {
        for sp in signs {
            for sq in signs {
                let s = |sr: f64| { let mut s = [0.; 3]; s[p] = sp; s[q] = sq; s[r] = sr; s };
                quad(m, [at(s(-1.), p), at(s(1.), p), at(s(1.), q), at(s(-1.), q)], unit[p] * sp + unit[q] * sq);
            }
        }
    }
    for sx in signs {
        for sy in signs {
            for sz in signs {
                let s = [sx, sy, sz];
                triangle(m, [at(s, 0), at(s, 1), at(s, 2)], unit[0] * sx + unit[1] * sy + unit[2] * sz);
            }
        }
    }
}

/// An axis-aligned box from `lo` to `hi`, in frame `f` (coordinates along u, v, n), its edges
/// eased as a joiner's are.
fn block(m: &mut IndexedMesh, f: &Frame, lo: V, hi: V) {
    let c = (lo + hi) / 2.;
    let h = (hi - lo) / 2.;
    bevelled(m, f.at(c.x, c.y, c.z), f.u * h.x, f.v * h.y, f.n * h.z, 0.007);
}

/// Unit vectors at right angles to `d` (a unit vector).
fn perpendiculars(d: &V) -> (V, V) {
    let a = if d.x.abs() < 0.9 { V::x() } else { V::y() };
    let p = d.cross(&a).normalize();
    (p, d.cross(&p))
}

/// A tube from `a` to `b`, its radius `radius(s, angle)` at `s` from 0 to 1 along it; closed
/// by flat caps where the radius isn't zero.
fn tube(m: &mut IndexedMesh, a: V, b: V, around: usize, along: usize, radius: impl Fn(f64, f64) -> f64) {
    tube_into(m, None, a, b, around, along, &|_| V::zeros(), radius)
}

/// As `tube`, its axis moved by `bend(s)` at `s` along it, and its caps,
/// if `caps`, put in a mesh of their own (a log's sawn ends, in end grain).
#[allow(clippy::too_many_arguments)]
fn tube_into(m: &mut IndexedMesh, caps: Option<&mut IndexedMesh>, a: V, b: V, around: usize, along: usize,
             bend: &dyn Fn(f64) -> V, radius: impl Fn(f64, f64) -> f64) {
    let d = (b - a).normalize();
    let (p, q) = perpendiculars(&d);
    let axis = |s: f64| a + (b - a) * s + bend(s);
    let k = m.positions.len();
    for j in 0 ..= along {
        let s = j as f64 / along as f64;
        let centre = axis(s);
        for i in 0 .. around {
            let t = i as f64 / around as f64 * TAU;
            let r = radius(s, t);
            let out = p * t.cos() + q * t.sin();
            m.positions.push(centre + out * r);
            m.normals.push(out);
        }
    }
    for j in 0 .. along {
        for i in 0 .. around {
            let (i1, r0, r1) = ((i + 1) % around, k + j * around, k + (j + 1) * around);
            let out = m.normals[r0 + i];
            facing(m, r0 + i, r0 + i1, r1 + i1, &out);
            facing(m, r0 + i, r1 + i1, r1 + i, &out);
        }
    }
    let mut ends = empty();
    for (j, outward) in [(0, -d), (along, d)] {
        if radius(j as f64 / along as f64, 0.) <= 1e-9 { continue; }
        let centre = axis(j as f64 / along as f64);
        let c = ends.positions.len();
        ends.positions.push(centre);
        ends.normals.push(outward);
        for i in 0 .. around {
            ends.positions.push(m.positions[k + j * around + i]);
            ends.normals.push(outward);
        }
        for i in 0 .. around {
            facing(&mut ends, c, c + 1 + i, c + 1 + (i + 1) % around, &outward);
        }
    }
    match caps {
        Some(caps) => caps.append_mesh(ends),
        None => m.append_mesh(ends),
    }
}

/// A torus about `centre`, in the plane at right angles to `axis`, with a tube of radius
/// `tube_radius(angle round, angle about the tube)`.
fn torus(m: &mut IndexedMesh, centre: V, axis: V, major: f64, around: usize, about: usize, tube_radius: impl Fn(f64, f64) -> f64) {
    let (p, q) = perpendiculars(&axis.normalize());
    let k = m.positions.len();
    for i in 0 .. around {
        let a = i as f64 / around as f64 * TAU;
        let out = p * a.cos() + q * a.sin();
        for j in 0 .. about {
            let b = j as f64 / about as f64 * TAU;
            let dir = out * b.cos() + axis.normalize() * b.sin();
            m.positions.push(centre + out * major + dir * tube_radius(a, b));
            m.normals.push(dir);
        }
    }
    for i in 0 .. around {
        for j in 0 .. about {
            let (i1, j1) = ((i + 1) % around, (j + 1) % about);
            let at = |i: usize, j: usize| k + i * about + j;
            let a = i as f64 / around as f64 * TAU;
            let b = j as f64 / about as f64 * TAU;
            let out = (p * a.cos() + q * a.sin()) * b.cos() + axis.normalize() * b.sin();
            facing(m, at(i, j), at(i1, j), at(i1, j1), &out);
            facing(m, at(i, j), at(i1, j1), at(i, j1), &out);
        }
    }
}

/// A rounded block: a superellipsoid of half-extents `half` (exponent `p`: 2 a sphere, larger
/// boxier) along the frame's axes about `centre`, its surface roughened by `rough` (scene
/// units) of noise.
fn rounded_block(centre: V, axes: [V; 3], half: V, p: f64, rough: f64, noise: &PerlinNoise, detail: u32) -> IndexedMesh {
    let (dirs, triangles) = crate::procedural::rock::icosphere(detail);
    let positions: Vec<V> = dirs.iter().map(|d| {
        let d = d.normalize();
        let s: f64 = (0 .. 3).map(|i| (d[i] / half[i]).abs().powf(p)).sum();
        let local = d * s.powf(-1. / p);
        let world = centre + axes[0] * local.x + axes[1] * local.y + axes[2] * local.z;
        let w = world * 9.;
        let bump = (noise.fbm(w.x, w.y, w.z, 3, 0.5, 2.) - 0.5) * 2. * rough;
        let outward = (axes[0] * (local.x / half.x / half.x) + axes[1] * (local.y / half.y / half.y)
            + axes[2] * (local.z / half.z / half.z)).normalize();
        world + outward * bump
    }).collect();
    let normals = vertex_normals(&positions, &triangles);
    IndexedMesh { positions, normals, triangles, texcoords: vec![], pattern: vec![] }
}

/// Stones laid in courses about the sides of the box from `lo` to `hi` (in the building's
/// frame), each stone a rounded block standing up to `proud` out of the faces, and a mortar
/// core behind them. Only the sides are faced; the top and bottom are mortar.
fn masonry(parts: &mut Parts, lo: V, hi: V, course: f64, rng: &mut Pcg32, noise: &PerlinNoise) {
    let proud = 0.015;
    let mut core = empty();
    let inset = 0.012;
    cuboid(&mut core, (lo + hi) / 2., V::x() * ((hi.x - lo.x) / 2. - inset), V::y() * (hi.y - lo.y) / 2.,
        V::z() * ((hi.z - lo.z) / 2. - inset));
    parts.add(Part::Mortar, core);
    let mut stones = empty();
    let courses = ((hi.y - lo.y) / course).round().max(1.) as usize;
    let height = (hi.y - lo.y) / courses as f64;
    let depth = 0.14_f64.min((hi.x - lo.x).min(hi.z - lo.z) / 2.);
    // The four faces, as (a corner, along, out, length).
    let faces = [
        (V::new(lo.x, 0., hi.z), V::x(), V::z(), hi.x - lo.x),
        (V::new(hi.x, 0., hi.z), -V::z(), V::x(), hi.z - lo.z),
        (V::new(hi.x, 0., lo.z), -V::x(), -V::z(), hi.x - lo.x),
        (V::new(lo.x, 0., lo.z), V::z(), -V::x(), hi.z - lo.z),
    ];
    for j in 0 .. courses {
        let y = lo.y + (j as f64 + 0.5) * height;
        for (k, &(corner, along, out, length)) in faces.iter().enumerate() {
            // Courses take the corner in turn from one face and the next, as quoins do.
            let mut s = if (j + k) % 2 == 0 { 0. } else { depth * 0.8 };
            let end = length - if (j + k) % 2 == 0 { depth * 0.8 } else { 0. };
            while s < end - 0.05 {
                let mut l = height * (1.2 + rng.next_f64() * 1.6);
                if end - (s + l) < height * 0.6 { l = end - s; }
                let gap = 0.008 + rng.next_f64() * 0.006;
                let h = height / 2. - gap - rng.next_f64() * height * 0.08;
                let centre = corner + along * (s + l / 2.) + V::y() * (y + (rng.next_f64() - 0.5) * height * 0.08)
                    + out * (proud * rng.next_f64() - depth / 2.);
                let half = V::new((l / 2. - gap).max(0.02), h.max(0.02), depth / 2.);
                // A little turned and tipped, as stones are laid by hand.
                let r = Rotation3::from_euler_angles((rng.next_f64() - 0.5) * 0.06, (rng.next_f64() - 0.5) * 0.06, (rng.next_f64() - 0.5) * 0.05);
                let axes = [r * along, r * V::y(), r * out];
                let stone = rounded_block(centre, axes, half, 3.5 + rng.next_f64() * 2., 0.006, noise, 2);
                let base = stones.positions.len();
                stones.positions.extend(stone.positions);
                stones.normals.extend(stone.normals);
                stones.triangles.extend(stone.triangles.iter().map(|t| t.map(|i| i + base)));
                s += l;
            }
        }
    }
    parts.add(Part::Stone, stones);
}

/// A stone in a wall of frame `f`: filling `u` by `y` (less a joint of `gap` all round) and
/// `n` (from its back to its face), standing `proud` at most out of the face; `p` the
/// superellipsoid's exponent, from rounded rubble (2.5) to squared ashlar (8). A little turned
/// and tipped, as stones are laid by hand.
#[allow(clippy::too_many_arguments)]
fn stone(m: &mut IndexedMesh, f: &Frame, (u0, u1): (f64, f64), (y0, y1): (f64, f64), (n0, n1): (f64, f64), gap: f64,
         proud: f64, p: f64, rng: &mut Pcg32, noise: &PerlinNoise) {
    let half = V::new(((u1 - u0) / 2. - gap).max(0.02), ((y1 - y0) / 2. - gap).max(0.02), (n1 - n0) / 2.);
    let centre = f.at((u0 + u1) / 2., (y0 + y1) / 2., (n0 + n1) / 2. + proud * rng.next_f64());
    let turn = if p > 6. { 0.01 } else { 0.04 };
    let r = Rotation3::from_axis_angle(&crate::na::Unit::new_normalize(f.n), (rng.next_f64() - 0.5) * turn)
        * Rotation3::from_axis_angle(&crate::na::Unit::new_normalize(f.u), (rng.next_f64() - 0.5) * turn)
        * Rotation3::from_axis_angle(&crate::na::Unit::new_normalize(f.v), (rng.next_f64() - 0.5) * turn);
    let rough = if p > 7.5 { 0.003 } else { 0.01 };
    m.append_mesh(rounded_block(centre, [r * f.u, r * f.v, r * f.n], half, p, rough, noise, 2));
}

/// A plain box from `lo` to `hi` in frame `f` (coordinates along u, v, n).
fn cuboid_in(m: &mut IndexedMesh, f: &Frame, lo: V, hi: V) {
    let c = (lo + hi) / 2.;
    let h = (hi - lo) / 2.;
    cuboid(m, f.at(c.x, c.y, c.z), f.u * h.x, f.v * h.y, f.n * h.z);
}

/// Snow lying on a roof slope: the frame's origin on the ridge line, `v` down the slope to
/// `length` at the eaves, `n` out of it, `u` along the ridge over `u0` to `u1`. Unlike a
/// cushion (`snow_pad`) it is irregular as roof snow is:
///
/// - **depth** `depth` give or take a third, blending to `ridge_depth` at the ridge, where its
///   top rises straight up (`up`) to meet the other side's;
/// - **verges** scoured back by the wind a varying few centimetres to a quarter metre, so
///   the edge slates show, the snow's edge rounded and wandering;
/// - **melt**: where the house's warmth reaches through the roof, most near the ridge and
///   about whatever `warm` says (chimney stacks), patches thin out to bare roof, the snow
///   rounding off at their edges; `melt` from 0 (none) to 1;
/// - **the cornice** over the eaves, reaching `lip` give or take, sagging further where it
///   reaches further, and in stretches broken off short where it fell.
#[allow(clippy::too_many_arguments)]
pub fn roof_snow(frame: &Frame, (u0, u1): (f64, f64), length: f64, depth: f64, ridge_depth: f64, lip: f64, up: V,
                 melt: f64, warm: &dyn Fn(&V) -> f64, noise: &PerlinNoise) -> IndexedMesh {
    let spacing = 0.03;
    let nu = ((u1 - u0) / spacing).ceil() as usize;
    let most = lip * 1.8;
    let nv = ((length + most) / spacing).ceil() as usize;
    let rounded = |d: f64, radius: f64| -> f64 {
        if d <= 0. { return 0.; }
        let x = (d / radius).min(1.);
        (1. - (1. - x) * (1. - x)).sqrt()
    };
    // Noise, scaled to about one either side of zero (fBm's spread is narrow).
    let n1 = |x: f64, seed: f64| (noise.fbm(x, seed, seed * 0.37, 3, 0.5, 2.) - 0.5) / 0.12;
    let n3 = |p: V| (noise.fbm(p.x, p.y, p.z, 3, 0.5, 2.) - 0.5) / 0.12;
    let mut m = empty();
    let mut grid = |top: bool| {
        let k = m.positions.len();
        for j in 0 ..= nv {
            let v = (length + most) * j as f64 / nv as f64;
            for i in 0 ..= nu {
                let u = u0 + (u1 - u0) * i as f64 / nu as f64;
                let p = frame.at(u, v.min(length), 0.);
                let t = (v / 1.).clamp(0., 1.);
                let base = ridge_depth + (depth - ridge_depth) * t * t * (3. - 2. * t);
                let (w, x) = (p * 0.6, p * 4.);
                // Uneven over metres where the wind laid it, rippled over half metres.
                let deep = base * (1. + 0.12 * n3(w) + 0.04 * n3(p * 2. + V::repeat(17.)) + 0.015 * n3(x + V::repeat(31.)));
                // The verges, scoured back (the same at the ridge from either side).
                let vv = v.min(length);
                let scour = |seed: f64| 0.02 + 0.08 * (n1(vv * 1.3, seed) + 0.5).max(0.) * (0.6 + 0.8 * (vv / 2.).min(1.));
                let across = rounded(u - (u0 + scour(11.)), 0.5 * depth) * rounded((u1 - scour(23.)) - u, 0.5 * depth);
                // Melted through, near the ridge and about anything warm.
                let near_ridge = (1. - vv / length).max(0.).powi(2);
                let warmth = melt * 0.9 * near_ridge + warm(&p) + 0.22 * (0.35 + 0.65 * near_ridge) * n3(p * 0.4 + V::new(5., 0., 0.));
                let cover = ((0.45 - warmth) / 0.1).clamp(0., 1.).sqrt();
                // The cornice: its reach along the eaves, broken short in stretches.
                let broken = n1(u * 0.7, 50.) > 1.;
                let reach = lip * (1. + 0.6 * n1(u * 1.2, 41.)).max(0.25) * if broken { 0.15 } else { 1. };
                let droop = 0.25 * depth * (reach / lip.max(1e-9));
                let thick = deep * across * cover * if broken { 0.8 } else { 1. };
                let (hi, lo) = if v <= length {
                    (thick, 0.)
                } else {
                    let s = ((v - length) / reach.max(1e-6)).min(1.);
                    let curl = droop * s * s;
                    (thick * (1. - s * s).max(0.).sqrt() - curl, -curl - 0.15 * thick * (PI * s).sin())
                };
                let h = if top { hi } else { lo };
                let q = frame.at(u, v, 0.);
                m.positions.push(if j == 0 && top { q + up * (h / up.dot(&frame.n)) } else { q + frame.n * h });
            }
        }
        k
    };
    let top = grid(true);
    let bottom = grid(false);
    let at = |base: usize, i: usize, j: usize| base + j * (nu + 1) + i;
    for j in 0 .. nv {
        for i in 0 .. nu {
            for (base, out) in [(top, frame.n), (bottom, -frame.n)] {
                facing(&mut m, at(base, i, j), at(base, i + 1, j), at(base, i + 1, j + 1), &out);
                facing(&mut m, at(base, i, j), at(base, i + 1, j + 1), at(base, i, j + 1), &out);
            }
        }
    }
    m.normals = vertex_normals(&m.positions, &m.triangles);
    for i in 0 .. nu {
        let corners = [(top, i), (top, i + 1), (bottom, i + 1), (bottom, i)].map(|(base, i)| m.positions[at(base, i, 0)]);
        quad(&mut m, corners, -frame.v);
    }
    m
}

/// Slates on a roof slope (`frame` as `roof_snow`'s, on the boards' top): courses laid from
/// the eaves up, each slate overlapping the course below so a gauge of it shows, joints
/// broken course by course, each slate its own width, a little skew and tilted up at its
/// tail by the slates under it.
fn slates(m: &mut IndexedMesh, frame: &Frame, (u0, u1): (f64, f64), length: f64, rng: &mut Pcg32) {
    let (gauge, long, thick): (f64, f64, f64) = (0.2, 0.42, 0.008);
    let tilt = (2. * thick / long).atan();
    let mut tail = length + 0.04;
    let mut course = 0;
    while tail > 0.02 {
        let head = (tail - long).max(0.);
        let mut u = u0 - if course % 2 == 0 { 0. } else { 0.14 };
        while u < u1 {
            let w = 0.24 + rng.next_f64() * 0.1;
            let (a, b) = (u.max(u0), (u + w).min(u1));
            if b - a > 0.04 {
                let skew = (rng.next_f64() - 0.5) * 0.012;
                let r = Rotation3::from_axis_angle(&crate::na::Unit::new_normalize(frame.n), skew)
                    * Rotation3::from_axis_angle(&crate::na::Unit::new_normalize(frame.u), -tilt);
                let slide = (rng.next_f64() - 0.5) * 0.01;
                let mid = (head + tail) / 2. + slide;
                let centre = frame.at((a + b) / 2., mid, thick * 1.5);
                bevelled(m, centre, r * frame.u * ((b - a) / 2. - 0.003), r * frame.v * ((tail - head) / 2.), r * frame.n * (thick / 2.), 0.002);
            }
            u += w;
        }
        tail -= gauge;
        course += 1;
    }
}

/// Snow lying on a rectangle (`u0` to `u1` by `v0` to `v1` of `frame`, `n` up out of it), as
/// deep as `depth`, give or take a fifth, and rounded over its edges; along the `v1` edge
/// curling `lip` beyond it and drooping, a cornice. With `ridge`, the `v0` edge is a ridge: the
/// snow runs right to it, and its top there rises straight up (along `up`) to meet the snow
/// on the roof's other side, its depth there `ridge_depth` (blending to `depth` over a metre),
/// so the two sides meet.
#[allow(clippy::too_many_arguments)]
pub fn snow_pad(frame: &Frame, (u0, u1): (f64, f64), (v0, v1): (f64, f64), depth: f64, round: f64, lip: f64,
                ridge: Option<(V, f64)>, noise: &PerlinNoise, spacing: f64) -> IndexedMesh {
    let nu = ((u1 - u0) / spacing).ceil().max(2.) as usize;
    let length = v1 + lip - v0;
    let nv = (length / spacing).ceil().max(2.) as usize;
    let radius = depth * round;
    let edge = |d: f64| -> f64 {
        if d <= 0. { return 0.; }
        let x = (d / radius).min(1.);
        (1. - (1. - x) * (1. - x)).sqrt()
    };
    let droop = 0.3 * depth;
    let mut m = empty();
    let mut grid = |top: bool| {
        let k = m.positions.len();
        for j in 0 ..= nv {
            let v = v0 + length * j as f64 / nv as f64;
            for i in 0 ..= nu {
                let u = u0 + (u1 - u0) * i as f64 / nu as f64;
                let p = frame.at(u, v, 0.);
                // Uneven over metres where the wind laid it, and a little over decimetres.
                let (w, x) = (p * 0.6, p * 4.);
                let base = match ridge {
                    Some((_, at_ridge)) => { let t = ((v - v0) / 1.).clamp(0., 1.); at_ridge + (depth - at_ridge) * t * t * (3. - 2. * t) },
                    None => depth,
                };
                let deep = base * (1. + 0.35 * (noise.fbm(w.x, w.y, w.z, 3, 0.5, 2.) - 0.5)
                    + 0.06 * (noise.fbm(x.x + 31., x.y, x.z, 2, 0.5, 2.) - 0.5));
                let across = edge(u - u0) * edge(u1 - u);
                let from = if ridge.is_some() { 1. } else { edge(v - v0) };
                let (hi, lo) = if v <= v1 || lip <= 0. {
                    let to = if lip > 0. { 1. } else { edge(v1 - v) };
                    (deep * across * from * to, 0.)
                } else {
                    let t = ((v - v1) / lip).min(1.);
                    let curl = droop * t * t;
                    (deep * across * (1. - t * t).max(0.).sqrt() - curl,
                     -curl - 0.15 * deep * across * (PI * t).sin())
                };
                let h = if top { hi } else { lo };
                m.positions.push(match (ridge, j) {
                    (Some((up, _)), 0) if top => p + up * (h / up.dot(&frame.n)),
                    _ => p + frame.n * h,
                });
            }
        }
        k
    };
    let top = grid(true);
    let bottom = grid(false);
    let at = |base: usize, i: usize, j: usize| base + j * (nu + 1) + i;
    for j in 0 .. nv {
        for i in 0 .. nu {
            for (base, out) in [(top, frame.n), (bottom, -frame.n)] {
                facing(&mut m, at(base, i, j), at(base, i + 1, j), at(base, i + 1, j + 1), &out);
                facing(&mut m, at(base, i, j), at(base, i + 1, j + 1), at(base, i, j + 1), &out);
            }
        }
    }
    m.normals = vertex_normals(&m.positions, &m.triangles);
    // Closed at the ridge, by faces of their own, so as not to bend the top's normals.
    if ridge.is_some() {
        for i in 0 .. nu {
            let corners = [(top, i), (top, i + 1), (bottom, i + 1), (bottom, i)].map(|(base, i)| m.positions[at(base, i, 0)]);
            quad(&mut m, corners, -frame.v);
        }
    }
    m
}

/// Snow drifted on the ground (y = 0 in `frame`, `n` up): a surface as high as `depth` times
/// `profile(u, v)` (0 to 1) over `u0` to `u1` by `v0` to `v1`, its height and its line
/// wandering with noise, its ends tapering irregularly, and nothing in `gap` along u (a
/// doorway cleared). The ground beneath closes it.
fn drift(frame: &Frame, (u0, u1): (f64, f64), gap: Option<(f64, f64)>, profile: impl Fn(f64, f64) -> f64,
         depth: f64, (v0, v1): (f64, f64), noise: &PerlinNoise) -> IndexedMesh {
    let spacing = 0.05;
    let nu = ((u1 - u0) / spacing).ceil() as usize;
    let nv = ((v1 - v0) / spacing).ceil() as usize;
    let mut m = empty();
    let smooth = |x: f64| { let x = x.clamp(0., 1.); x * x * (3. - 2. * x) };
    for j in 0 ..= nv {
        let v = v0 + (v1 - v0) * j as f64 / nv as f64;
        for i in 0 ..= nu {
            let u = u0 + (u1 - u0) * i as f64 / nu as f64;
            let p = frame.at(u, 0., 0.);
            let (a, b) = (p * 0.5, p * 3.);
            // The line wanders, and the height varies along it.
            let shift = 0.35 * (noise.fbm(a.x + 7., a.y, a.z, 3, 0.5, 2.) - 0.5);
            let height = 0.6 + 0.8 * noise.fbm(a.x, a.y + 13., a.z, 3, 0.5, 2.);
            let ripple = 1. + 0.08 * (noise.fbm(b.x + v * 3., b.y, b.z - v * 3., 2, 0.5, 2.) - 0.5);
            // Tapering at the ends and at the doorway, over a metre or so, irregularly.
            let ragged = 0.5 + 1.2 * noise.fbm(a.x - 5., a.y, a.z + 3., 2, 0.5, 2.);
            let mut taper = smooth((u - u0) / ragged) * smooth((u1 - u) / ragged);
            if let Some((g0, g1)) = gap {
                let into = (g0 - u).max(u - g1);
                taper *= smooth(into / (0.25 + 0.3 * ragged));
            }
            // Nothing at the grid's own edges, so the drift meets the ground.
            let rim = smooth((v - v0) / 0.15) * smooth((v1 - v) / 0.3);
            let h = depth * height * ripple * taper * rim * profile(u, v - shift);
            m.positions.push(frame.at(u, v, h - 0.03));
        }
    }
    let at = |i: usize, j: usize| j * (nu + 1) + i;
    for j in 0 .. nv {
        for i in 0 .. nu {
            facing(&mut m, at(i, j), at(i + 1, j), at(i + 1, j + 1), &frame.n);
            facing(&mut m, at(i, j), at(i + 1, j + 1), at(i, j + 1), &frame.n);
        }
    }
    m.normals = vertex_normals(&m.positions, &m.triangles);
    m
}

/// An icicle hanging from `top`, `length` long and `radius` thick at the top: tapering to a
/// point, rippled, and bending a little as it grew.
fn icicle(m: &mut IndexedMesh, top: V, length: f64, radius: f64, rng: &mut Pcg32) {
    let phase = rng.next_f64() * TAU;
    let ripples = 4. + rng.next_f64() * 6.;
    let lean = V::new(rng.next_f64() - 0.5, 0., rng.next_f64() - 0.5) * 0.08 * length;
    let along = ((length / 0.02).ceil() as usize).clamp(6, 24);
    let start = m.positions.len();
    tube(m, top, top - V::y() * length, 7, along, |s, _| {
        radius * (1. - s).powf(1.3) * (1. + 0.15 * (TAU * ripples * s + phase).sin())
    });
    // The bend, more towards the tip.
    for k in start .. m.positions.len() {
        let s = ((top.y - m.positions[k].y) / length).clamp(0., 1.);
        m.positions[k] += lean * s * s;
    }
}

/// A door or a window, in a wall's frame: from `u0` to `u1` along it, `y0` to `y1` up.
#[derive(Clone, Copy, Debug)]
pub struct Opening {
    pub kind: OpeningKind,
    pub centre: f64,
    pub width: f64,
    /// Its bottom and top, asked for; cut to the seams between logs.
    pub bottom: f64,
    pub top: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OpeningKind { Door, Window }

/// A wall of logs: its frame (`u` along it from the middle, `v` up, `n` out), half its length
/// between the centres of the walls it meets, and whether it is a gable wall (along z, its
/// courses half a log higher, rising to the roof).
struct Wall {
    frame: Frame,
    half: f64,
    gable: bool,
    openings: Vec<Opening>,
}

/// Which gables carry a chimney stack: the gable at -x (`Left`, seen from the front), at +x
/// (`Right`), both, or neither.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Chimney { None, Left, Right, Both }

impl Chimney {
    /// Whether the gable at `end` (-1 or +1 along x) has a stack.
    pub fn on(&self, end: f64) -> bool {
        match self {
            Chimney::None => false,
            Chimney::Both => true,
            Chimney::Left => end < 0.,
            Chimney::Right => end > 0.,
        }
    }
}

/// What a cottage's walls are built of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Style {
    /// Logs crossing at the corners, on a stone plinth.
    Log,
    /// Rubble stone, half a metre thick, with dressed quoins, lintels and sills.
    Stone,
}

/// A cottage, see the module's documentation. Lengths in metres.
#[derive(Clone, Debug)]
pub struct Cottage {
    pub style: Style,
    /// The thickness of stone walls.
    pub wall_thickness: f64,
    /// Along the ridge, and across it, between the walls' centres.
    pub width: f64,
    pub depth: f64,
    /// The walls' height above the plinth, to the eaves.
    pub wall_height: f64,
    /// The roof's pitch, in degrees.
    pub pitch: f64,
    /// How far the roof reaches past the walls at the eaves, and at the gables.
    pub overhang: f64,
    pub gable_overhang: f64,
    pub log_radius: f64,
    /// How high the stone plinth stands out of the ground.
    pub plinth: f64,
    /// The depth of snow on the roof (0 for none).
    pub snow: f64,
    /// Icicles along the eaves: 0 none, 1 many.
    pub icicles: f64,
    /// How much the house's warmth has melted the snow on its roof, 0 to 1.
    pub melt: f64,
    /// Which chimneys it has: a stone cottage's stand on its gables, a log cottage's goes
    /// through its roof (any but `None`).
    pub chimney: Chimney,
    pub wreath: bool,
    pub seed: u64,
}

impl Default for Cottage {
    fn default() -> Cottage {
        Cottage {
            style: Style::Log, wall_thickness: 0.55,
            width: 7., depth: 5., wall_height: 2.5, pitch: 38., overhang: 0.6, gable_overhang: 0.5,
            log_radius: 0.13, plinth: 0.4, snow: 0.3, icicles: 0.5, melt: 0.2, chimney: Chimney::Both, wreath: true, seed: 0,
        }
    }
}

impl Cottage {
    /// A stone cottage of the British and Irish uplands: long and low, thick rubble walls,
    /// small deep-set windows, a slate roof barely overhanging, a chimney on each gable (and so no
    /// window in either).
    pub fn stone() -> Cottage {
        Cottage {
            style: Style::Stone, wall_thickness: 0.55,
            width: 7.5, depth: 5., wall_height: 2.4, pitch: 40., overhang: 0.2, gable_overhang: 0.06,
            plinth: 0., ..Cottage::default()
        }
    }
}

/// What a building is made of: its parts' meshes, and its windows' lights (each a
/// quadrilateral, corners in the order of `BilinearPatch::new`, facing out), in its own frame.
pub struct Built {
    pub parts: Parts,
    pub windows: Vec<[V; 4]>,
}

impl Cottage {
    /// The vertical distance between courses.
    fn course(&self) -> f64 { 1.7 * self.log_radius }

    fn tan(&self) -> f64 { self.pitch.clamp(5., 70.).to_radians().tan() }

    /// The top of the walls' highest logs, where the roof rests.
    pub fn wall_top(&self) -> f64 {
        if self.style == Style::Stone {
            return self.plinth + self.wall_height;
        }
        let r = self.log_radius;
        let n = ((self.wall_height - 2. * r) / self.course()).floor().max(0.);
        self.plinth + 2. * r + n * self.course()
    }

    /// The height of the roof's underside over the ridge: it rests on the top logs of the
    /// front and back walls, touching them along their outer sides.
    pub fn ridge(&self) -> f64 {
        if self.style == Style::Stone {
            // On the walls' outer edges.
            return self.wall_top() + (self.depth / 2. + self.outer()) * self.tan();
        }
        let r = self.log_radius;
        let cos = self.tan().atan().cos();
        self.wall_top() - r + self.depth / 2. * self.tan() + r / cos
    }

    /// How far the walls' outer faces stand out from their centres (for logs, the roof is
    /// measured from their centres).
    fn outer(&self) -> f64 {
        match self.style { Style::Log => 0., Style::Stone => self.wall_thickness / 2. }
    }

    /// The roof's underside at a distance `z` from the ridge.
    fn under_roof(&self, z: f64) -> f64 { self.ridge() - z.abs() * self.tan() }

    fn walls(&self) -> Vec<Wall> {
        let (w, d) = (self.width / 2., self.depth / 2.);
        let wall = |origin: V, u: V, n: V, half: f64, gable: bool| Wall {
            frame: Frame { origin, u, v: V::y(), n }, half, gable, openings: vec![],
        };
        let mut walls = vec![
            wall(V::new(0., 0., d), V::x(), V::z(), w, false),
            wall(V::new(0., 0., -d), -V::x(), -V::z(), w, false),
            wall(V::new(w, 0., 0.), -V::z(), V::x(), d, true),
            wall(V::new(-w, 0., 0.), V::z(), -V::x(), d, true),
        ];
        let base = self.plinth;
        // Stone cottages' windows are small (a lintel spans only so far) and their doors low.
        let (window_width, sill, head, door_width, door_head) = match self.style {
            Style::Log => (0.85, 0.85, 1.85, 0.9, 1.95),
            Style::Stone => (0.75, 0.9, 1.9, 0.9, 1.95),
        };
        let window = |centre: f64| Opening { kind: OpeningKind::Window, centre, width: window_width, bottom: base + sill, top: base + head };
        // The front: a door in the middle and a window either side, if there is room.
        walls[0].openings.push(Opening { kind: OpeningKind::Door, centre: 0., width: door_width, bottom: base, top: base + door_head });
        if self.width >= 4.5 {
            let x = (self.width / 4.).max(1.4);
            walls[0].openings.push(window(-x));
            walls[0].openings.push(window(x));
        }
        // A window at the back, and in each gable.
        walls[1].openings.push(window(0.));
        // A window in each gable; but a gable with a stack has its fireplace there, so none.
        let stacked = |end: f64| self.style == Style::Stone && self.chimney.on(end);
        if !stacked(1.) { walls[2].openings.push(window(0.)); }
        if !stacked(-1.) { walls[3].openings.push(window(0.)); }
        walls
    }

    pub fn build(&self) -> Built {
        let mut rng = Pcg32::new(self.seed, 0x60_77a6e);
        let noise = PerlinNoise::shuffled(self.seed.wrapping_add(17));
        let mut parts = Parts::default();
        let mut windows = vec![];
        let top = self.wall_top();
        let tan = self.tan();
        let (cos, sin) = { let t = tan.atan(); (t.cos(), t.sin()) };
        match self.style {
            Style::Log => self.log_walls(&mut parts, &mut windows, &mut rng, &noise),
            Style::Stone => self.stone_walls(&mut parts, &mut windows, &mut rng, &noise),
        }

        // The roof: a slab each side, mitred at the ridge. Boards on rafters, or slates on
        // sarking: the roof's edge shows under the snow.
        let thick = match self.style { Style::Log => 0.2, Style::Stone => 0.15 };
        let slope = (self.depth / 2. + self.outer() + self.overhang) / cos;
        let half = self.width / 2. + self.outer() + self.gable_overhang;
        let mut roof = empty();
        let mut snow = empty();
        let mut icicles = empty();
        for side in [1., -1.] {
            let down = V::new(0., -sin, cos * side);
            let up = V::new(0., cos, sin * side);
            let ridge = V::new(0., self.ridge(), 0.);
            let crest = ridge + V::y() * (thick / cos);
            let eave = ridge + down * slope;
            let eave_top = eave + up * thick;
            // The slab's cross-section, extruded along the ridge: its top, underside, eave
            // edge, the mitre at the ridge, and its two ends.
            let (a, b, c, d) = (ridge, crest, eave_top, eave);
            let x = |p: V, s: f64| p + V::x() * (half * s);
            quad(&mut roof, [x(b, -1.), x(b, 1.), x(c, 1.), x(c, -1.)], up);
            quad(&mut roof, [x(a, -1.), x(a, 1.), x(d, 1.), x(d, -1.)], -up);
            quad(&mut roof, [x(c, -1.), x(c, 1.), x(d, 1.), x(d, -1.)], down);
            quad(&mut roof, [x(a, -1.), x(a, 1.), x(b, 1.), x(b, -1.)], -down);
            quad(&mut roof, [x(a, 1.), x(b, 1.), x(c, 1.), x(d, 1.)], V::x());
            quad(&mut roof, [x(a, -1.), x(b, -1.), x(c, -1.), x(d, -1.)], -V::x());
            // Bargeboards along the gables' edges (a stone gable's verge is mortared).
            for end in [-1., 1.].into_iter().filter(|_| self.style == Style::Log) {
                let centre = ridge + down * (slope / 2.) + up * (thick / 2. - 0.03) + V::x() * (end * (half + 0.015));
                bevelled(&mut roof, centre, V::x() * 0.015, down * (slope / 2. + 0.01), up * (thick / 2. + 0.06), 0.006);
            }
            // On stone, slates; and on them the snow.
            let length = slope + thick * tan;
            let on = Frame { origin: crest, u: V::x(), v: down, n: up };
            let mut lies = on;
            if self.style == Style::Stone {
                slates(&mut roof, &on, (-half, half), length, &mut rng);
                lies.origin += up * 0.022;
            }
            if self.snow > 0. {
                // The wind scours the windward side (the back) and drops it in the lee; the two
                // sides meet at the ridge at their mean. The house's warmth melts it in patches,
                // most about the chimney stacks.
                let deep = self.snow * if side > 0. { 1.12 } else { 0.85 };
                let stacks: Vec<f64> = if self.style == Style::Stone {
                    [1., -1.].iter().filter(|&&e| self.chimney.on(e)).map(|e| e * (self.width / 2. + self.outer() - 0.3)).collect()
                } else { vec![] };
                let warm = |p: &V| stacks.iter().map(|&x| {
                    let d = ((p.x - x).abs() - 0.3).max(0.).hypot((p.z.abs() - 0.42).max(0.));
                    0.5 * (0.6 + self.melt) * (-(d / 0.4).powi(2)).exp()
                }).sum::<f64>();
                snow.append_mesh(roof_snow(&lies, (-half - 0.03, half + 0.03), length, deep, self.snow, 0.35 * deep,
                    V::y(), self.melt, &warm, &noise));
            }
            // Icicles along the eave, hanging from its edge where meltwater drips and freezes.
            if self.icicles > 0. {
                let from = eave_top + down * 0.03 - up * 0.02;
                let mut u = -half + 0.1;
                loop {
                    u += (0.03 + rng.next_f64() * 0.25) / self.icicles.clamp(0.05, 1.);
                    if u >= half - 0.1 { break; }
                    let length = 0.05 + 0.7 * rng.next_f64().powf(2.5) * (0.4 + self.icicles);
                    let radius = (length * (0.06 + 0.04 * rng.next_f64())).clamp(0.005, 0.03);
                    icicle(&mut icicles, from + V::x() * u, length, radius, &mut rng);
                }
            }
        }
        parts.add(Part::Roof, roof);
        // Half-round ridge tiles along a slate roof's crest.
        if self.style == Style::Stone {
            let mut ridge = empty();
            let y = self.ridge() + thick / cos + 0.01;
            let mut x = -half;
            while x < half - 0.01 {
                let next = (x + 0.45).min(half);
                tube(&mut ridge, V::new(x + 0.004, y, 0.), V::new(next - 0.004, y, 0.), 16, 2, |_, _| 0.09);
                x = next;
            }
            parts.add(Part::Pots, ridge);
        }

        // The chimney: on a stone cottage a stack on a gable or on each, else through the back
        // of the roof near one gable.
        if self.style == Style::Stone {
            for end in [1., -1.].into_iter().filter(|&e| self.chimney.on(e)) {
                self.gable_stack(&mut parts, &mut snow, end, thick, &mut rng, &noise);
            }
        } else if self.chimney != Chimney::None {
            let (cx, cz, w) = (self.width / 2. - 1.1, -0.45, 0.36);
            let height = self.ridge() + thick / cos + 0.8;
            masonry(&mut parts, V::new(cx - w, top - 0.3, cz - w), V::new(cx + w, height, cz + w), 0.2, &mut rng, &noise);
            let cap = V::new(cx, height + 0.04, cz);
            let mut slab = empty();
            bevelled(&mut slab, cap, V::x() * (w + 0.06), V::y() * 0.04, V::z() * (w + 0.06), 0.015);
            parts.add(Part::Stone, slab);
            if self.snow > 0. {
                let frame = Frame { origin: cap + V::y() * 0.04, u: V::x(), v: V::z(), n: V::y() };
                snow.append_mesh(snow_pad(&frame, (-w - 0.08, w + 0.08), (-w - 0.08, w + 0.08), self.snow * 0.6, 0.5, 0., None, &noise, 0.03));
            }
        }
        if self.snow > 0. {
            self.drifts(&mut snow, &noise);
        }
        parts.add(Part::Snow, snow);
        parts.add(Part::Icicles, icicles);
        Built { parts, windows }
    }

    /// Walls of logs crossing at the corners, on a stone plinth, and the purlins and ridge
    /// beam the roof rests on.
    fn log_walls(&self, parts: &mut Parts, windows: &mut Vec<[V; 4]>, rng: &mut Pcg32, noise: &PerlinNoise) {
        let r = self.log_radius;
        let s = self.course();
        let e = 2.2 * r;
        let top = self.wall_top();
        let tan = self.tan();
        let cos = tan.atan().cos();
        // The walls.
        let mut logs_x = empty();
        let mut logs_z = empty();
        let mut log_ends = empty();
        let mut chinking = empty();
        for mut wall in self.walls() {
            let f = wall.frame;
            let mut courses = vec![];
            let mut k = if wall.gable { -1 } else { 0 };
            loop {
                let y = self.plinth + r + (k as f64 + if wall.gable { 0.5 } else { 0. }) * s;
                // How far it reaches: past the corners, but under the roof.
                let under = (self.ridge() - y - r) / tan;
                let half = if wall.gable { (wall.half + e).min(under) } else { wall.half + e };
                if y + r > top + 1e-9 && (!wall.gable || half < 0.3) { break; }
                courses.push((y, half));
                k += 1;
            }
            // Cut the openings to the seams between the courses.
            for o in wall.openings.iter_mut() {
                let inside = |y: f64| y > o.bottom && y < o.top;
                let below = courses.iter().map(|c| c.0).filter(|&y| !inside(y) && y <= o.bottom).fold(f64::NEG_INFINITY, f64::max);
                let above = courses.iter().map(|c| c.0).filter(|&y| !inside(y) && y >= o.top).fold(f64::INFINITY, f64::min);
                if below.is_finite() { o.bottom = below + s / 2.; } else { o.bottom = self.plinth; }
                if above.is_finite() { o.top = above - s / 2.; }
            }
            for (index, &(y, half)) in courses.iter().enumerate() {
                // The log, less the openings it crosses.
                let mut pieces = vec![(-half, half)];
                for o in &wall.openings {
                    if y > o.bottom && y < o.top {
                        let (a, b) = (o.centre - o.width / 2., o.centre + o.width / 2.);
                        pieces = pieces.into_iter().flat_map(|(p, q)| {
                            if b <= p || a >= q { vec![(p, q)] } else { vec![(p, a.max(p)), (b.min(q), q)] }
                        }).filter(|(p, q)| q - p > 0.1).collect();
                    }
                }
                // The whole log, before it was cut for the openings. No two are alike, and none
                // is straight: thicker or thinner, tapering from butt to top (laid butt to top
                // course by course, so the wall stays level), bowed in or out of the wall and
                // sagging a little, out of round, swelling at knots.
                let thick = r * (1. + (rng.next_f64() - 0.5) * 0.24);
                let taper = (0.1 + rng.next_f64() * 0.12) * if index % 2 == 0 { 1. } else { -1. };
                let oval = rng.next_f64() * TAU;
                let phase = rng.next_f64() * TAU;
                let span = 2. * half;
                let bow = f.n * ((rng.next_f64() - 0.5) * 0.06 * (span / 6.).min(1.))
                    + V::y() * ((rng.next_f64() - 0.5) * 0.015 * (span / 6.).min(1.));
                let knots: Vec<(f64, f64, f64)> = (0 .. (span * 0.8) as usize + 1)
                    .map(|_| (rng.next_f64(), rng.next_f64() * TAU, 0.03 + rng.next_f64() * 0.05)).collect();
                for (mut p, mut q) in pieces {
                    // Ends past the corners aren't sawn to a line: each a little longer or shorter.
                    // (Those cut to the roof's line only shorter.)
                    let past = half >= wall.half + e - 1e-9;
                    let jitter = |x: f64| if past { (x - 0.4) * 0.12 } else { -x * 0.06 };
                    if p <= -half + 1e-9 { p -= jitter(rng.next_f64()); }
                    if q >= half - 1e-9 { q += jitter(rng.next_f64()); }
                    let length = q - p;
                    // Where along the whole log a point of this piece is.
                    let whole = |t: f64| ((p + t * length + half) / span).clamp(0., 1.);
                    let mesh = if f.u.x.abs() > 0.5 { &mut logs_x } else { &mut logs_z };
                    tube_into(mesh, Some(&mut log_ends), f.at(p, y, 0.), f.at(q, y, 0.), 20, ((length / 0.12).ceil() as usize).max(2),
                        &|t| bow * (PI * whole(t)).sin(), |t, a| {
                        let t = whole(t);
                        let knot: f64 = knots.iter().map(|&(at, round, size)| {
                            let along = (t - at) * span / 0.07;
                            let angle = (a - round + PI).rem_euclid(TAU) - PI;
                            size * (-(along * along) - angle * angle * 2.5).exp()
                        }).sum();
                        thick * (1. + taper * (t - 0.5)) * (1. + 0.04 * (2. * (a - oval)).cos() + 0.012 * (3. * a + phase).sin())
                            * (1. + 0.015 * (t * span * 2.3 + phase).sin() + knot)
                    });
                    // Moss stuffed in the seam under it, seen where logs don't quite meet.
                    let (a, b) = (p.max(-wall.half + r), q.min(wall.half - r));
                    if b - a > 0.05 {
                        block(&mut chinking, &f, V::new(a, y - s * 0.75, -r * 0.45), V::new(b, y - s * 0.25, r * 0.45));
                    }
                }
            }
            for o in &wall.openings {
                self.fit(parts, windows, &f, o, noise, rng);
            }
        }

        // Purlins and the ridge beam, under the roof, running out through the gables.
        let reach = self.width / 2. + self.gable_overhang - 0.05;
        for z in [-self.depth / 4., 0., self.depth / 4.] {
            let y = self.under_roof(z) - r * 0.9 / cos;
            tube_into(&mut logs_x, Some(&mut log_ends), V::new(-reach, y, z), V::new(reach, y, z), 20, 40, &|_| V::zeros(),
                |_, a| r * 0.9 * (1. + 0.03 * (2. * a).cos()));
        }
        parts.add(Part::LogsAlongX, logs_x);
        parts.add(Part::LogsAlongZ, logs_z);
        parts.add(Part::LogEnds, log_ends);
        parts.add(Part::Chinking, chinking);

        // The plinth.
        masonry(parts, V::new(-self.width / 2. - r * 1.2, -0.3, -self.depth / 2. - r * 1.2),
            V::new(self.width / 2. + r * 1.2, self.plinth, self.depth / 2. + r * 1.2), 0.23, rng, noise);

    }

    /// Walls of rubble stone, `wall_thickness` thick: rough courses of stones, each its own
    /// shape and one of several stones, set in lime mortar a little behind their faces; at the
    /// corners quoins, long dressed stones running through the wall, taken by one wall and the
    /// other in turn course by course; and over the openings lintels, under the windows sills.
    /// The gables rise in rubble to the roof.
    fn stone_walls(&self, parts: &mut Parts, windows: &mut Vec<[V; 4]>, rng: &mut Pcg32, noise: &PerlinNoise) {
        let t = self.wall_thickness;
        let face = t / 2.;
        let top = self.wall_top();
        let tan = self.tan();
        let cos = tan.atan().cos();
        // How far along a gable the wall may rise to `y`: into the roof's boards, which hide
        // its ragged top.
        let under = |y: f64| (self.ridge() + 0.08 / cos - y) / tan;
        // Courses, shared by all the walls, so that their quoins alternate. Rubble is laid
        // roughly level, its courses neither even nor regular.
        let mut courses = vec![];
        let mut y = self.plinth - 0.2;
        while y < self.ridge() + 0.1 {
            let h = 0.15 + rng.next_f64() * 0.15;
            courses.push((y, y + h));
            y += h;
        }
        let mut stones = [empty(), empty(), empty()];
        let mut dressed = empty();
        let mut core = empty();
        for wall in self.walls() {
            let f = wall.frame;
            let outer_half = wall.half + face;
            // What rubble must keep clear of: the openings, and their lintels and sills.
            let mut keep_clear: Vec<(f64, f64, f64, f64)> = vec![];
            for o in &wall.openings {
                let (u0, u1) = (o.centre - o.width / 2., o.centre + o.width / 2.);
                keep_clear.push((u0, u1, o.bottom - 0.3, o.top));
                keep_clear.push((u0 - 0.16, u1 + 0.16, o.top, o.top + 0.2));
                if o.kind == OpeningKind::Window {
                    keep_clear.push((u0 - 0.07, u1 + 0.07, o.bottom - 0.08, o.bottom));
                }
            }
            for (j, &(y0, y1)) in courses.iter().enumerate() {
                // Big stones laid in this course that rise into the next.
                let mut tall: Vec<(f64, f64, f64, f64)> = vec![];
                if !wall.gable && y0 >= top - 0.02 { break; }
                let y1 = if wall.gable { y1 } else { y1.min(top) };
                let below_eaves = y1 <= top + 1e-9;
                // This course takes the corners (quoins), or stops short of them where the
                // walls it meets take them.
                let owns = below_eaves && (j + wall.gable as usize).is_multiple_of(2);
                let (mut lo, mut hi) = if !below_eaves {
                    let reach = under(y1).min(outer_half);
                    (-reach, reach)
                } else if owns { (-outer_half, outer_half) } else { (-(wall.half - face), wall.half - face) };
                if hi - lo < 0.2 { if wall.gable && !below_eaves { break; } continue; }
                // Quoins first.
                if owns {
                    let (first, last) = (0.4 + rng.next_f64() * 0.22, 0.4 + rng.next_f64() * 0.22);
                    stone(&mut dressed, &f, (lo, lo + first), (y0, y1), (-face, face), 0.008, 0.01, 7., rng, noise);
                    stone(&mut dressed, &f, (hi - last, hi), (y0, y1), (-face, face), 0.008, 0.01, 7., rng, noise);
                    lo += first;
                    hi -= last;
                }
                // Split the course where it meets what it must keep clear of, and lay what's left.
                let mut cuts = vec![lo, hi];
                for &(a, b, ya, yb) in &keep_clear {
                    if ya < y1 && yb > y0 {
                        cuts.extend([a, b].into_iter().filter(|&u| u > lo && u < hi));
                    }
                }
                cuts.sort_by(|a, b| a.partial_cmp(b).unwrap());
                for w in cuts.windows(2) {
                    let (a, b) = (w[0], w[1]);
                    if b - a < 0.08 { continue; }
                    let mid = (a + b) / 2.;
                    // What height of the course is free here.
                    let (mut ya, mut yb) = (y0, y1);
                    for &(ca, cb, cya, cyb) in &keep_clear {
                        if ca < mid && cb > mid && cya < yb && cyb > ya {
                            if cya <= ya && cyb >= yb { ya = yb; break; }
                            if cya - ya > yb - cyb { yb = cya } else { ya = cyb }
                        }
                    }
                    if yb - ya < 0.07 { continue; }
                    let mut u = a;
                    while u < b - 0.05 {
                        let h = yb - ya;
                        let mut l = h * (0.9 + rng.next_f64() * 1.6);
                        if b - (u + l) < 0.15 { l = b - u; }
                        // Not every stone fills its course: some sit lower or stop short.
                        let shrink = rng.next_f64().powi(2) * 0.2 * h;
                        let (mut sa, mut sb) = if rng.next_f64() < 0.5 { (ya + shrink, yb) } else { (ya, yb - shrink) };
                        let depth = 0.16 + rng.next_f64() * 0.1;
                        let roll = rng.next_f64();
                        // Now and then a big stone, rising through the course above (where that
                        // is clear of openings and corners); the course above is laid round it.
                        let above = courses.get(j + 1).map(|c| c.1);
                        if let Some(above) = above.filter(|&above| roll < 0.1 && ya <= y0 + 1e-9 && yb >= y1 - 1e-9 && l > 0.3 && l < 0.8
                            && below_eaves && (wall.gable || above <= top) && u > -outer_half + 0.75 && u + l < outer_half - 0.75
                            && !keep_clear.iter().any(|&(ca, cb, cya, cyb)| ca < u + l && cb > u && cya < above && cyb > y1)) {
                            sb = above - shrink * 0.5;
                            sa = y0;
                            tall.push((u, u + l, y1, above));
                        }
                        let which = (rng.next_f64() * 3.) as usize % 3;
                        let (gap, p) = (0.006 + rng.next_f64() * 0.008, 4. + rng.next_f64() * 3.);
                        if roll > 0.85 && sb - sa > 0.2 {
                            // Or a course made up of two: a thin stone, or two, pinned under a
                            // thicker one, as snecked rubble is laid.
                            let thin = (sb - sa) * (0.3 + rng.next_f64() * 0.12);
                            let split = u + l * (0.35 + rng.next_f64() * 0.3);
                            for (p0, p1) in [(u, split), (split, u + l)] {
                                let w = (rng.next_f64() * 3.) as usize % 3;
                                stone(&mut stones[w], &f, (p0, p1), (sa, sa + thin), (face - depth, face), gap, 0.012, p + 1., rng, noise);
                            }
                            sa += thin;
                        }
                        // Squarish, packed close: faces roughly flat, edges knocked round.
                        stone(&mut stones[which], &f, (u, u + l), (sa, sb), (face - depth, face), gap, 0.015, p, rng, noise);
                        u += l;
                    }
                }
                keep_clear.extend(tall);
            }
            // The wall's mortar core, less its openings: rectangles between their edges, and
            // up the gable in steps under the roof.
            let ends = if wall.gable { wall.half - face } else { outer_half };
            let mut us = vec![-ends, ends];
            let mut ys = vec![self.plinth - 0.25, top];
            for o in &wall.openings {
                us.extend([o.centre - o.width / 2., o.centre + o.width / 2.]);
                ys.extend([o.bottom, o.top]);
            }
            us.sort_by(|a, b| a.partial_cmp(b).unwrap());
            ys.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let set = face - 0.025;
            for uw in us.windows(2) {
                for yw in ys.windows(2) {
                    let (mu, my) = ((uw[0] + uw[1]) / 2., (yw[0] + yw[1]) / 2.);
                    let open = wall.openings.iter().any(|o| (mu - o.centre).abs() < o.width / 2. && my > o.bottom && my < o.top);
                    if !open && uw[1] - uw[0] > 1e-6 && yw[1] - yw[0] > 1e-6 {
                        cuboid_in(&mut core, &f, V::new(uw[0], yw[0], -face), V::new(uw[1], yw[1], set));
                    }
                }
            }
            if wall.gable {
                let step = 0.1;
                let mut y = top;
                while under(y + step) > 0.05 {
                    let reach = under(y + step).min(outer_half);
                    cuboid_in(&mut core, &f, V::new(-reach, y, -face), V::new(reach, y + step, set));
                    y += step;
                }
            }
            for o in &wall.openings {
                self.fit_stone(parts, windows, &mut dressed, &f, o, noise, rng);
            }
        }
        for (part, mesh) in [Part::Stone, Part::Stone2, Part::Stone3].into_iter().zip(stones) {
            parts.add(part, mesh);
        }
        parts.add(Part::Dressed, dressed);
        parts.add(Part::Mortar, core);
    }

    /// Fit an opening in a stone wall: a lintel over it, and set back in its deep reveal a
    /// sash of six panes over a sill of dressed stone, or a planked door over a stone step.
    #[allow(clippy::too_many_arguments)]
    fn fit_stone(&self, parts: &mut Parts, windows: &mut Vec<[V; 4]>, dressed: &mut IndexedMesh, f: &Frame, o: &Opening,
                 noise: &PerlinNoise, rng: &mut Pcg32) {
        let face = self.wall_thickness / 2.;
        let (u0, u1) = (o.centre - o.width / 2., o.centre + o.width / 2.);
        let door = o.kind == OpeningKind::Door;
        // The lintel, a little proud.
        stone(dressed, f, (u0 - 0.16, u1 + 0.16), (o.top, o.top + 0.2), (face - 0.3, face + 0.012), 0.006, 0.006, 8., rng, noise);
        let mut trim = empty();
        // The frame, lining the opening where it is set back.
        let set = face - if door { 0.1 } else { 0.14 };
        let (y0, y1) = (if door { o.bottom + 0.1 } else { o.bottom }, o.top);
        let lining = 0.06;
        block(&mut trim, f, V::new(u0, y0, set - 0.05), V::new(u0 + lining, y1, set + 0.03));
        block(&mut trim, f, V::new(u1 - lining, y0, set - 0.05), V::new(u1, y1, set + 0.03));
        block(&mut trim, f, V::new(u0, y1 - lining, set - 0.05), V::new(u1, y1, set + 0.03));
        let (c0, c1, d1) = (u0 + lining, u1 - lining, y1 - lining);
        if door {
            // A step of dressed stone, and the door: planks, upright, with a backing behind
            // their gaps.
            stone(dressed, f, (u0 - 0.12, u1 + 0.12), (self.plinth - 0.2, o.bottom + 0.1), (face - 0.2, face + 0.32), 0.006, 0.006, 8., rng, noise);
            let mut planks = empty();
            let n = ((c1 - c0) / 0.15).round().max(3.) as usize;
            let w = (c1 - c0) / n as f64;
            for i in 0 .. n {
                let a = c0 + w * i as f64;
                let proud = 0.008 * rng.next_f64();
                block(&mut planks, f, V::new(a + 0.003, y0, set - 0.04), V::new(a + w - 0.003, d1, set + proud));
            }
            block(&mut planks, f, V::new(c0, y0, set - 0.07), V::new(c1, d1, set - 0.04));
            parts.add(Part::Door, planks);
            let mut iron = empty();
            let at = f.at(c1 - 0.12, y0 + 0.95, set + 0.015);
            torus(&mut iron, at - f.v * 0.04, f.u, 0.04, 16, 8, |_, _| 0.006);
            block(&mut iron, f, V::new(c1 - 0.15, y0 + 0.93, set), V::new(c1 - 0.09, y0 + 0.97, set + 0.015));
            parts.add(Part::Iron, iron);
            if self.wreath {
                self.wreath(parts, f, f.at(o.centre, y0 + 1.45, set + 0.05), rng);
            }
        } else {
            // The sill, projecting to throw the rain off, with snow on it.
            let sill = (o.bottom - 0.08, o.bottom);
            stone(dressed, f, (u0 - 0.07, u1 + 0.07), sill, (set - 0.02, face + 0.05), 0.005, 0.005, 8., rng, noise);
            if self.snow > 0. {
                let at = Frame { origin: f.at(o.centre, o.bottom, (set + face + 0.05) / 2.), u: f.u, v: f.n, n: V::y() };
                let half = (face + 0.05 - set) / 2.;
                parts.add(Part::Snow, snow_pad(&at, (-o.width / 2. - 0.06, o.width / 2. + 0.06), (-half, half),
                    (self.snow * 0.25).min(0.07), 0.6, 0., None, noise, 0.02));
            }
            // The sash: its frame, and glazing bars dividing it two panes wide and three high.
            let bar = 0.04;
            let (z0, z1) = (set - 0.03, set + 0.02);
            block(&mut trim, f, V::new(c0, y0, z0), V::new(c0 + bar, d1, z1));
            block(&mut trim, f, V::new(c1 - bar, y0, z0), V::new(c1, d1, z1));
            block(&mut trim, f, V::new(c0, y0, z0), V::new(c1, y0 + bar * 1.5, z1));
            block(&mut trim, f, V::new(c0, d1 - bar, z0), V::new(c1, d1, z1));
            let mu = (c0 + c1) / 2.;
            block(&mut trim, f, V::new(mu - 0.013, y0, z0 + 0.01), V::new(mu + 0.013, d1, z1 - 0.005));
            for k in 1 .. 3 {
                let my = y0 + (d1 - y0) * k as f64 / 3.;
                // The meeting rail of the two sashes is the stouter.
                let half = if k == 1 { 0.013 } else { 0.022 };
                block(&mut trim, f, V::new(c0, my - half, z0 + 0.01), V::new(c1, my + half, z1 - 0.005));
            }
            let z = set - 0.015;
            windows.push([f.at(c0, y0, z), f.at(c1, y0, z), f.at(c0, d1, z), f.at(c1, d1, z)]);
            let mut back = empty();
            block(&mut back, f, V::new(c0, y0, z - 0.03), V::new(c1, d1, z - 0.01));
            parts.add(Part::Trim, back);
        }
        parts.add(Part::Trim, trim);
    }

    /// A chimney stack on a gable (`end` +1 or -1 along x): built up from inside the gable
    /// wall, flush with its face, through the roof, capped with a dressed slab and two pots.
    fn gable_stack(&self, parts: &mut Parts, snow: &mut IndexedMesh, end: f64, thick: f64, rng: &mut Pcg32, noise: &PerlinNoise) {
        let cos = self.tan().atan().cos();
        let outside = end * (self.width / 2. + self.outer());
        let (deep, half) = (0.6, 0.42);
        let (xa, xb) = if end > 0. { (outside - deep, outside) } else { (outside, outside + deep) };
        let height = self.ridge() + thick / cos + 0.75;
        masonry(parts, V::new(xa, self.wall_top() - 0.2, -half), V::new(xb, height, half), 0.19, rng, noise);
        let cap = V::new((xa + xb) / 2., height + 0.05, 0.);
        let mut slab = empty();
        bevelled(&mut slab, cap, V::x() * (deep / 2. + 0.06), V::y() * 0.05, V::z() * (half + 0.06), 0.015);
        parts.add(Part::Dressed, slab);
        let mut pots = empty();
        for z in [-0.2, 0.2] {
            let base = cap + V::new(0., 0.05, z);
            let tall = 0.34 + rng.next_f64() * 0.12;
            tube(&mut pots, base, base + V::y() * tall, 20, 6, |s, _| 0.1 - 0.02 * s + if s > 0.85 { 0.012 } else { 0. });
        }
        parts.add(Part::Pots, pots);
        if self.snow > 0. {
            let at = Frame { origin: cap + V::y() * 0.05, u: V::x(), v: V::z(), n: V::y() };
            snow.append_mesh(snow_pad(&at, (-deep / 2. - 0.06, deep / 2. + 0.06), (-half - 0.06, half + 0.06), self.snow * 0.5, 0.5, 0., None, noise, 0.025));
        }
    }

    /// Snow heaped on the ground: in a bank along each eave's drip line, where what slides off
    /// the roof lands, and banked against the foot of every wall; cleared from the doorway.
    fn drifts(&self, snow: &mut IndexedMesh, noise: &PerlinNoise) {
        let r = match self.style { Style::Log => self.log_radius, Style::Stone => self.outer() };
        let (w, d) = (self.width / 2., self.depth / 2.);
        let door = 0.6;
        let reach = w + self.gable_overhang + 0.6;
        for side in [1., -1.] {
            // Under the eave, out where its edge drips; the bank and the snow against the wall
            // run together.
            let frame = Frame { origin: V::new(0., 0., side * (d + r)), u: V::x(), v: V::z() * side, n: V::y() };
            let line = self.overhang + 0.05;
            let gap = (side > 0.).then_some((-door, door));
            snow.append_mesh(drift(&frame, (-reach, reach), gap, |_, v| {
                // A ridge where the roof drips, and a little banked against the wall.
                let bank = (-((v - line) / 0.4).powi(2)).exp();
                let foot = (-(v / 0.3).powi(2)).exp() * 0.45;
                bank + foot * (1. - bank)
            }, self.snow * 1.1, (-0.1, line + 1.3), noise));
        }
        for side in [1., -1.] {
            // The gables: no roof drips there, only snow blown against the wall.
            let frame = Frame { origin: V::new(side * (w + r), 0., 0.), u: V::z(), v: V::x() * side, n: V::y() };
            snow.append_mesh(drift(&frame, (-d - 0.9, d + 0.9), None, |_, v| (-(v / 0.5).powi(2)).exp(),
                self.snow * 1.2, (-0.1, 1.4), noise));
        }
    }

    /// Fit an opening: line it with planks over the logs' cut ends; then a sash, its panes lit
    /// from within, and a sill with snow on it; or a door of planks, with a ring for a handle,
    /// and a wreath.
    fn fit(&self, parts: &mut Parts, windows: &mut Vec<[V; 4]>, f: &Frame, o: &Opening, noise: &PerlinNoise, rng: &mut Pcg32) {
        let r = self.log_radius;
        let (u0, u1) = (o.centre - o.width / 2., o.centre + o.width / 2.);
        let board = 0.11;
        let (front, back) = (r + 0.03, -r - 0.01);
        let mut trim = empty();
        let door = o.kind == OpeningKind::Door;
        // The opening, inside the lining.
        let (y0, y1) = (if door { o.bottom + 0.03 } else { o.bottom + 0.04 }, o.top - 0.04);
        let (c0, c1) = (u0 + 0.03, u1 - 0.03);
        // Jambs, head and sill.
        block(&mut trim, f, V::new(u0 - board, y0 - 0.06, back), V::new(c0, y1 + board, front));
        block(&mut trim, f, V::new(c1, y0 - 0.06, back), V::new(u1 + board, y1 + board, front));
        block(&mut trim, f, V::new(u0 - board, y1, back), V::new(u1 + board, y1 + board, front));
        if door {
            block(&mut trim, f, V::new(u0 - board, y0 - 0.06, back), V::new(u1 + board, y0, front + 0.04));
        } else {
            let sill = V::new(u1 + board + 0.05, y0, front + 0.09);
            block(&mut trim, f, V::new(u0 - board - 0.05, y0 - 0.06, back), sill);
            if self.snow > 0. {
                let top = Frame { origin: f.at(o.centre, y0, (back + sill.z) / 2.), u: f.u, v: f.n, n: V::y() };
                let half = (sill.z - back) / 2.;
                parts.add(Part::Snow, snow_pad(&top, (-o.width / 2. - board - 0.05, o.width / 2. + board + 0.05),
                    (-half, half + 0.01), (self.snow * 0.25).min(0.08), 0.6, 0., None, noise, 0.02));
            }
        }
        if door {
            // Planks, upright, a backing behind their gaps, and battens across.
            let mut planks = empty();
            let n = ((c1 - c0) / 0.15).round().max(3.) as usize;
            let w = (c1 - c0) / n as f64;
            for i in 0 .. n {
                let a = c0 + w * i as f64;
                let proud = 0.01 * rng.next_f64();
                block(&mut planks, f, V::new(a + 0.003, y0, -0.02), V::new(a + w - 0.003, y1, 0.03 + proud));
            }
            block(&mut planks, f, V::new(c0, y0, -0.05), V::new(c1, y1, -0.02));
            parts.add(Part::Door, planks);
            // A ring for a handle.
            let mut iron = empty();
            let at = f.at(c1 - 0.13, y0 + 1.0, 0.045);
            torus(&mut iron, at - f.v * 0.04, f.u, 0.04, 16, 8, |_, _| 0.006);
            block(&mut iron, f, V::new(c1 - 0.16, y0 + 0.98, 0.03), V::new(c1 - 0.10, y0 + 1.02, 0.045));
            parts.add(Part::Iron, iron);
            if self.wreath {
                self.wreath(parts, f, f.at(o.centre, y0 + 1.5, 0.08), rng);
            }
        } else {
            // The sash: a frame and glazing bars dividing it in four, in front of the panes'
            // light.
            let bar = 0.045;
            let (z0, z1) = (-0.03, 0.03);
            block(&mut trim, f, V::new(c0, y0, z0), V::new(c0 + bar, y1, z1));
            block(&mut trim, f, V::new(c1 - bar, y0, z0), V::new(c1, y1, z1));
            block(&mut trim, f, V::new(c0, y0, z0), V::new(c1, y0 + bar, z1));
            block(&mut trim, f, V::new(c0, y1 - bar, z0), V::new(c1, y1, z1));
            let (mu, my) = ((c0 + c1) / 2., (y0 + y1) / 2.);
            block(&mut trim, f, V::new(mu - 0.015, y0, z0 + 0.01), V::new(mu + 0.015, y1, z1 - 0.005));
            block(&mut trim, f, V::new(c0, my - 0.015, z0 + 0.01), V::new(c1, my + 0.015, z1 - 0.005));
            let z = -0.02;
            windows.push([f.at(c0, y0, z), f.at(c1, y0, z), f.at(c0, y1, z), f.at(c1, y1, z)]);
            // Behind the light, so nothing is seen through its back.
            let mut back = empty();
            block(&mut back, f, V::new(c0, y0, z - 0.03), V::new(c1, y1, z - 0.01));
            parts.add(Part::Trim, back);
        }
        parts.add(Part::Trim, trim);
    }

    /// A wreath of fir hung on the door, tied with a bow, with berries.
    fn wreath(&self, parts: &mut Parts, f: &Frame, centre: V, rng: &mut Pcg32) {
        let noise = PerlinNoise::shuffled(self.seed.wrapping_add(91));
        let mut fir = empty();
        torus(&mut fir, centre, f.n, 0.2, 72, 14, |a, b| {
            let p = V::new(a.cos() * 3., a.sin() * 3., b.cos() * 2.) * 4.;
            0.06 * (0.7 + 0.8 * noise.fbm(p.x, p.y, p.z, 3, 0.6, 2.2))
        });
        fir.normals = vertex_normals(&fir.positions, &fir.triangles);
        parts.add(Part::Wreath, fir);
        let mut ribbon = empty();
        let knot = centre - f.v * 0.2 + f.n * 0.05;
        cuboid(&mut ribbon, knot, f.u * 0.035, f.v * 0.03, f.n * 0.02);
        for side in [-1., 1.] {
            // The bow's loops, and tails hanging from the knot.
            let loop_centre = knot + f.u * (side * 0.065) + f.v * 0.01;
            torus(&mut ribbon, loop_centre, f.v, 0.04, 16, 6, |_, b| 0.012 * (1. + 0.3 * b.cos()));
            let tail = knot - f.v * 0.08 + f.u * (side * 0.03);
            let r = Rotation3::from_axis_angle(&crate::na::Unit::new_normalize(f.n), side * 0.25);
            cuboid(&mut ribbon, tail, r * f.u * 0.016, r * f.v * 0.08, f.n * 0.004);
        }
        // Berries, in clusters about the ring.
        for k in 0 .. 9 {
            let a = (k as f64 + rng.next_f64() * 0.5) / 9. * TAU;
            let at = centre + (f.u * a.cos() + f.v * a.sin()) * 0.2 + f.n * 0.07;
            for _ in 0 .. 3 {
                let jitter = (f.u * (rng.next_f64() - 0.5) + f.v * (rng.next_f64() - 0.5)) * 0.04;
                let berry = rounded_block(at + jitter, [f.u, f.v, f.n], V::repeat(0.012), 2., 0., &noise, 1);
                ribbon.append_mesh(berry);
            }
        }
        parts.add(Part::Ribbon, ribbon);
    }
}

/// A window seen from outside: a pane of glass over a lit room. The glass reflects by
/// Fresnel's equations (4% straight on, nearly everything at a glancing angle), so by day a
/// window shows the sky and its surroundings and is dark beyond; what it doesn't reflect is
/// the room's light, coming through. The room is drawn on the pane's texture coordinates:
/// curtains drawn back to either side, their folds letting some light through, and the room
/// brightest about a lamp low down, dimmer up towards the ceiling. As an emitter its light is
/// sampled like any area light, so it spills out onto the snow.
pub struct WindowPane {
    pub emission: crate::spectrum::Emission,
    pub intensity: f64,
    /// Each window's own room: where its lamp stands, how far its curtains are drawn, and its
    /// curtains' colour.
    lamp: (f64, f64),
    curtains: f64,
    curtain: crate::color::Color,
    folds: f64,
}

impl WindowPane {
    pub fn new(emission: crate::spectrum::Emission, intensity: f64, seed: u64) -> WindowPane {
        let mut rng = Pcg32::new(seed, 0x0f1);
        let colours = [[0.55, 0.12, 0.08], [0.7, 0.62, 0.45], [0.3, 0.38, 0.22], [0.75, 0.7, 0.62]];
        let c = colours[(rng.next_f64() * colours.len() as f64) as usize % colours.len()];
        WindowPane {
            emission, intensity,
            lamp: (0.2 + rng.next_f64() * 0.6, 0.15 + rng.next_f64() * 0.3),
            curtains: 0.12 + rng.next_f64() * 0.12,
            curtain: crate::color::Color::new(c[0], c[1], c[2]),
            folds: 9. + rng.next_f64() * 6.,
        }
    }

    /// The room's light through the pane at (u, v), relative to its mean.
    fn room(&self, uv: Option<crate::na::Vector2<f64>>) -> crate::color::Color {
        use crate::color::Color;
        let Some(uv) = uv else { return Color::new(0.8, 0.8, 0.8) };
        let (u, v) = (uv.x.clamp(0., 1.), uv.y.clamp(0., 1.));
        let (du, dv) = (u - self.lamp.0, (v - self.lamp.1) * 1.4);
        let glow = 0.35 + 1.4 * (-(du * du + dv * dv) / 0.09).exp();
        let ceiling = 1. - 0.45 * v * v;
        let room = glow * ceiling;
        // Curtains, hanging in folds, lit from behind.
        let edge = u.min(1. - u);
        let drawn = self.curtains * (1. - 0.35 * v);
        if edge < drawn {
            let fold = 0.55 + 0.45 * (std::f64::consts::TAU * self.folds * u).cos();
            return self.curtain * (room * 0.35 * fold);
        }
        Color::new(room, room, room)
    }

    fn transmitted(&self, normal: &V, towards: &V, uv: Option<crate::na::Vector2<f64>>) -> crate::color::Color {
        let cos = towards.dot(normal);
        if cos <= 0. {
            return crate::color::Color::black();
        }
        let f = crate::material::functions::schlick(cos, 1.5);
        self.emission.radiance() * self.intensity * self.room(uv).as_unbounded() * (1. - f)
    }
}

impl crate::material::model::MaterialModel for WindowPane {
    fn is_emitter(&self) -> bool { true }

    fn emitted(&self, normal: &V, towards: &V) -> crate::color::Color {
        self.transmitted(normal, towards, None)
    }

    fn emitted_at(&self, normal: &V, towards: &V, uv: Option<crate::na::Vector2<f64>>) -> crate::color::Color {
        self.transmitted(normal, towards, uv)
    }

    fn scatter(&self, r: &crate::ray::Ray, intersection: &crate::intersection::Intersection, _s: &crate::scene::Scene) -> crate::material::model::ScatteredRay {
        use crate::material::model::{LightSampling, ScatteredRay};
        let wo = -r.rd.normalize();
        let n = intersection.normal;
        let cos = wo.dot(&n);
        if cos <= 0. {
            // From inside: nothing to see.
            return ScatteredRay { ray: None, attenuate: crate::color::Color::black(), emit: crate::color::Color::black(), light_sampling: LightSampling::None };
        }
        let f = crate::material::functions::schlick(cos, 1.5);
        ScatteredRay {
            ray: Some(crate::ray::Ray { ro: intersection.point, rd: crate::material::functions::reflect(r.rd.normalize(), n) }),
            attenuate: crate::color::Color::new(f, f, f),
            emit: self.transmitted(&n, &wo, intersection.uv()),
            light_sampling: LightSampling::None,
        }
    }
}

/// Appending one mesh to another.
pub trait AppendMesh {
    fn append_mesh(&mut self, other: IndexedMesh);
}

impl AppendMesh for IndexedMesh {
    fn append_mesh(&mut self, other: IndexedMesh) {
        let base = self.positions.len();
        let normals = if other.normals.len() == other.positions.len() { other.normals } else { vertex_normals(&other.positions, &other.triangles) };
        if self.normals.len() != self.positions.len() {
            self.normals = vertex_normals(&self.positions, &self.triangles);
        }
        self.positions.extend(other.positions);
        self.normals.extend(normals);
        self.triangles.extend(other.triangles.iter().map(|t| t.map(|i| i + base)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_cottage_has_every_part_and_lit_windows() {
        let built = Cottage::default().build();
        let stone_only = [Part::Stone2, Part::Stone3, Part::Dressed, Part::Pots];
        for part in Part::ALL.into_iter().filter(|p| !stone_only.contains(p)) {
            assert!(built.parts.meshes.contains_key(&part), "no {:?}", part);
        }
        // Two front windows, one at the back and one in each gable.
        assert_eq!(built.windows.len(), 5);
        for m in built.parts.meshes.values().flatten() {
            assert_eq!(m.positions.len(), m.normals.len());
            assert!(m.positions.iter().all(|p| p.iter().all(|x| x.is_finite())));
            assert!(m.triangles.iter().all(|t| t.iter().all(|&i| i < m.positions.len())));
        }
    }

    /// A stone cottage has its rubble, quoins, mortar and chimney pots, its lit windows facing
    /// out (three, none being in a gable with a stack), and no stone rising through the roof.
    #[test]
    fn test_a_stone_cottage_is_built_under_its_roof() {
        let c = Cottage::stone();
        let built = c.build();
        for part in [Part::Stone, Part::Stone2, Part::Stone3, Part::Dressed, Part::Mortar, Part::Pots, Part::Roof, Part::Snow] {
            assert!(built.parts.meshes.contains_key(&part), "no {:?}", part);
        }
        assert_eq!(built.windows.len(), 3);
        for w in &built.windows {
            let patch = crate::shapes::bilinear::BilinearPatch::new(w[0], w[1], w[2], w[3]);
            let centre = (w[0] + w[3]) / 2.;
            assert!(patch.normal(0.5, 0.5).dot(&V::new(centre.x, 0., centre.z)) > 0.);
        }
        let cos = c.tan().atan().cos();
        let reach = c.width / 2. - 0.5;
        for part in [Part::Stone2, Part::Stone3] {
            for m in &built.parts.meshes[&part] {
                for p in m.positions.iter().filter(|p| p.x.abs() < reach) {
                    assert!(p.y <= c.under_roof(p.z) + 0.15 / cos, "{:?} through the roof", p);
                }
            }
        }
    }

    /// A gable with a chimney stack has no window under it; one without has.
    #[test]
    fn test_a_gable_with_a_stack_has_no_window() {
        let windows = |chimney| Cottage { chimney, ..Cottage::stone() }.build().windows;
        let in_gable = |w: &[V; 4], end: f64| ((w[0].x + w[3].x) / 2. * end) > Cottage::stone().width / 2. - 0.5;
        let left = windows(Chimney::Left);
        assert_eq!(left.len(), 4);
        assert!(left.iter().any(|w| in_gable(w, 1.)) && !left.iter().any(|w| in_gable(w, -1.)));
        assert_eq!(windows(Chimney::None).len(), 5);
    }

    /// The windows' lights face out of the walls they are in.
    #[test]
    fn test_windows_face_outwards() {
        for w in Cottage::default().build().windows {
            let patch = crate::shapes::bilinear::BilinearPatch::new(w[0], w[1], w[2], w[3]);
            let centre = (w[0] + w[3]) / 2.;
            let out = V::new(centre.x, 0., centre.z);
            assert!(patch.normal(0.5, 0.5).dot(&out) > 0., "{:?}", centre);
        }
    }

    /// No log reaches through the roof: every vertex of the walls is under its underside, or
    /// (where a knot or a bow swells a top log) hidden a little way into the roof's boards.
    #[test]
    fn test_logs_stay_under_the_roof() {
        let c = Cottage::default();
        let built = c.build();
        for part in [Part::LogsAlongX, Part::LogsAlongZ] {
            for m in &built.parts.meshes[&part] {
                for p in &m.positions {
                    assert!(p.y <= c.under_roof(p.z) + 0.05, "{:?} above the roof's {}", p, c.under_roof(p.z));
                }
            }
        }
    }

    /// The snow on the roof is as deep as asked, give or take its unevenness, and lies on the
    /// roof's top.
    #[test]
    fn test_roof_snow_lies_on_the_roof() {
        let c = Cottage { chimney: Chimney::None, ..Cottage::default() };
        let built = c.build();
        let snow = &built.parts.meshes[&Part::Snow];
        let top = snow.iter().flat_map(|m| m.positions.iter()).map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
        let crest = c.ridge() + 0.12 / c.tan().atan().cos();
        assert!(top > crest + 0.6 * c.snow && top < crest + 1.5 * c.snow / c.tan().atan().cos(), "{} over {}", top, crest);
    }

    /// A bevelled box's faces all face out of it, and it encloses the box less its corners.
    #[test]
    fn test_bevelled_boxes_face_outwards() {
        let mut m = empty();
        let (a, b, e) = (V::new(0.5, 0., 0.), V::new(0., 0.2, 0.1), V::new(0., -0.05, 0.1));
        bevelled(&mut m, V::new(1., 2., 3.), a, b, e, 0.02);
        assert_eq!(m.triangles.len(), 6 * 2 + 12 * 2 + 8);
        let mut volume = 0.;
        for t in &m.triangles {
            let [p, q, r] = t.map(|i| m.positions[i] - V::new(1., 2., 3.));
            let n = (q - p).cross(&(r - p));
            assert!(n.dot(&(p + q + r)) > -1e-12, "a face looks inwards");
            volume += p.dot(&q.cross(&r)) / 6.;
        }
        let whole = 8. * a.norm() * b.norm() * e.norm();
        assert!(volume < whole && volume > 0.9 * whole, "{} of {}", volume, whole);
    }

    #[test]
    fn test_snow_pad_is_watertight_at_its_edges() {
        let frame = Frame { origin: V::zeros(), u: V::x(), v: V::z(), n: V::y() };
        let pad = snow_pad(&frame, (-1., 1.), (-0.5, 0.5), 0.1, 1.3, 0., None, &PerlinNoise::shuffled(1), 0.05);
        // Top and bottom grids meet along the boundary: the first row of each is the same.
        let row = pad.positions.len() / 2;
        for i in 0 .. 10 {
            assert!((pad.positions[i] - pad.positions[row + i]).norm() < 1e-12);
        }
        let deepest = pad.positions.iter().map(|p| p.y).fold(0., f64::max);
        assert!(deepest > 0.08 && deepest < 0.13, "{}", deepest);
    }
}

