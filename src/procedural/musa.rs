/// Bananas (Musa), and plants built as they are: a "trunk" that is no trunk but the leaves'
/// own sheaths rolled tightly together (the pseudostem), crowned by a few enormous leaves on
/// stout stalks, arching out and over, their blades torn by the wind into strips along their
/// veins. Weber and Penn's branching (`procedural::tree`) can't draw this: a banana leaf is a
/// single curved surface two metres long, not a spray of small flat ones. Chosen by the
/// species' `form` (`PlantForm::Musa`) and generated into the same `TreeMesh` a tree is.
///
/// How a banana is built, from Norman W. Simmonds, "Bananas", 2nd ed., Longman, 1966, ch. 2,
/// and the International Network for the Improvement of Banana and Plantain's "Descriptors for
/// Banana (Musa spp.)", IPGRI, 1996 (whose drawings and measures this follows):
/// - The pseudostem: 2 to 8 m, 20 to 40 cm across at its base, swelling at the corm and
///   tapering a little to the crown; its surface is the outermost sheaths, whose margins wrap
///   round it and overlap, so it shows long, shallow steps (`sheaths`).
/// - The leaves: emerging rolled, one at a time from the centre, the newest an upright "cigar"
///   (here, the last leaf, its halves still curled up together); spiralling round the stem; the
///   older ones lower and further out, each stalk (the petiole, a quarter of the blade's
///   length, deeply channelled above) rising less steeply and each blade arching over more,
///   the oldest with their tips hanging.
/// - The blade: oblong, up to 2.7 m by 0.6 m, its base rounded (each half a little different)
///   and its tip blunt; a stout midrib, keeled beneath; the two halves sloping down from it and
///   curving down towards the margin. The lateral veins are parallel and leave the midrib at
///   nearly a right angle ("penniparallel" venation, `shared::leaf::VEINS_PENNIPARALLEL`), with
///   no cross veins between them, so the blade tears along them: the wind shreds the older
///   leaves into strips from the margin in, some to the midrib, which droop and flutter apart
///   (`lobes`: tears for each metre of an old leaf's margin). The tears follow the same veins
///   the leaf's texture draws, so they line up.
/// - Dead leaves: they break at the stalk and hang down against the stem, brown and shrivelled,
///   their halves folding together (`dead_branches` of them, as a share of the live leaves).
///
/// The parameters (`TreeParams`) are read with these meanings: `scale` (`scale_v`) the
/// pseudostem's height; `ratio` its radius at the base over its height; `stems[1].branches`
/// the live leaves; `leaf_scale` a blade's length and `leaf_scale_x` its width over its length;
/// `lobes` how torn the oldest leaves are; `dead_branches` the dead leaves; `lean` (`lean_v`)
/// the stem's lean from the vertical, degrees.
///
/// Every leaf, live or dead, is `PER_LEAF` triangles (its blade, its midrib's keel and its
/// stalk), each carrying where on its leaf it is for the leaf's texture (`Triangle::uv`): `u`
/// across from the midrib and `v` along it, in units of the blade's length; and its corners'
/// normals (`Triangle::normals`), so the curved blade shades smoothly.
use crate::na::{UnitQuaternion, Vector3};
use crate::geometry::Pcg32;
use crate::noise::PerlinNoise;
use crate::shapes::mesh::vertex_normals;
use crate::shapes::triangle::{Triangle, SmoothTriangle};
use crate::shapes::geometry::Tagged;
use crate::material::leaf::LeafState;
use crate::procedural::tree::{TreeMesh, TreeParams};
use std::f64::consts::PI;
use std::sync::Arc;

/// Intervals along a blade, between its veins' starts on the midrib: tears are between them.
/// A triangle's corners: each a point and where on its leaf it is.
type Corners = [(Vector3<f64>, [f64; 2]); 3];

const STATIONS: usize = 44;
/// Intervals across each half of a blade, from the midrib to the margin.
const ACROSS: usize = 6;
/// Intervals along a stalk.
const STALK: usize = 6;
/// Triangles in a leaf: two halves, the midrib's keel (two faces) and the stalk's channel
/// (four faces).
pub const PER_LEAF: usize = 2 * STATIONS * ACROSS * 2 + STATIONS * 2 * 2 + STALK * 4 * 2;
/// The angle between the lateral veins and the midrib, degrees.
pub const VEIN_ANGLE: f64 = 74.;

fn smoothstep(a: f64, b: f64, x: f64) -> f64 {
    if b <= a {
        return if x > a { 1. } else { 0. };
    }
    let t = ((x - a) / (b - a)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// A leaf's half-width at `t` of the way along its blade, as a fraction of the widest: a
/// rounded base, `base` wide where it meets the stalk, sides nearly parallel, and a blunt tip.
fn outline(t: f64, base: f64) -> f64 {
    let t = t.clamp(0., 1.);
    let rise = base + (1. - base) * smoothstep(0., 0.14, t).sqrt();
    let taper = 1. - 0.12 * (t - 0.45).max(0.);
    let tip = if t > 0.8 { (1. - ((t - 0.8) / 0.2).powi(2)).max(0.).sqrt() } else { 1. };
    (rise * taper * tip).max(0.015)
}

/// What the midrib's curve is: points along it and their tangents, `n` steps of `ds`, its
/// heading `elevation(s)` degrees above the horizontal `h` at `s` along it.
struct Midrib {
    points: Vec<Vector3<f64>>,
    tangents: Vec<Vector3<f64>>,
    ds: f64,
}

impl Midrib {
    fn new(start: Vector3<f64>, h: Vector3<f64>, length: f64, elevation: &dyn Fn(f64) -> f64) -> Midrib {
        let n = 240;
        let ds = length / n as f64;
        let dir = |s: f64| {
            let e = elevation(s).to_radians();
            h * e.cos() + Vector3::y() * e.sin()
        };
        let mut points = vec![start];
        let mut tangents = vec![dir(0.)];
        let mut p = start;
        for k in 0 .. n {
            p += dir((k as f64 + 0.5) * ds) * ds;
            points.push(p);
            tangents.push(dir((k + 1) as f64 * ds));
        }
        Midrib { points, tangents, ds }
    }

    /// The point and tangent `s` along it, clamped to its ends.
    fn at(&self, s: f64) -> (Vector3<f64>, Vector3<f64>) {
        let n = self.points.len() - 1;
        let x = (s / self.ds).clamp(0., n as f64);
        let k = (x.floor() as usize).min(n - 1);
        let f = x - k as f64;
        (self.points[k] * (1. - f) + self.points[k + 1] * f,
         (self.tangents[k] * (1. - f) + self.tangents[k + 1] * f).normalize())
    }

    fn length(&self) -> f64 {
        self.ds * (self.points.len() - 1) as f64
    }
}

/// A tear in one half of a blade: between stations `at` - 1 and `at`, reaching `depth` of the
/// way in from the margin.
#[derive(Clone, Copy)]
struct Tear {
    at: usize,
    depth: f64,
}

/// One leaf's shape.
struct LeafShape {
    /// The blade's length and its widest half-width.
    length: f64,
    half_width: f64,
    /// Its base's half-width, a fraction of the widest, each side.
    base: [f64; 2],
    /// The angle each half slopes down from the midrib, and how much more it curves down by
    /// the margin, degrees (negative: up, as the newest leaf's rolled halves).
    slope: f64,
    curve: f64,
    /// How far the blade is turned about its midrib by its tip, degrees.
    twist: f64,
    /// The margin's waves: their height (fraction of the length) and phase.
    wave: f64,
    phase: f64,
    /// Crumpling, as a dead leaf's: displacement by noise, fraction of the length.
    crumple: f64,
}

struct Builder<'a> {
    p: &'a TreeParams,
    rng: Pcg32,
    noise: PerlinNoise,
    body: Vec<Arc<SmoothTriangle>>,
    leaves: Vec<Triangle>,
    states: Vec<LeafState>,
    heights: Vec<f64>,
}

impl Builder<'_> {
    fn uniform(&mut self) -> f64 {
        self.rng.next_f64()
    }

    fn vary(&mut self, x: f64, v: f64) -> f64 {
        x + (self.uniform() * 2. - 1.) * v
    }

    /// A leaf's triangle, with where on its leaf each corner is; nudged off degenerate.
    fn leaf_triangle(&mut self, a: (Vector3<f64>, [f64; 2]), b: (Vector3<f64>, [f64; 2]), c: (Vector3<f64>, [f64; 2]), normals: [Vector3<f64>; 3]) {
        let (mut bv, mut cv) = (b.0, c.0);
        if (bv - a.0).cross(&(cv - a.0)).norm() < 1e-12 {
            bv += Vector3::new(1e-5, -0.4e-5, 0.6e-5);
            cv += Vector3::new(-0.5e-5, 1.3e-5, 0.7e-5);
        }
        let uv = [a.1, b.1, c.1].map(|[u, v]| [u as f32, v as f32]);
        self.leaves.push(Triangle::new(a.0, bv, cv).with_uv(uv).with_normals(normals));
    }

    /// The pseudostem from `origin`, `height` tall, `radius` at its base, leaning towards
    /// `lean`: a smooth tube of overlapping sheaths, swelling at the corm. Returns the top's
    /// centre and the stem's axis.
    fn pseudostem(&mut self, origin: Vector3<f64>, height: f64, radius: f64, lean: UnitQuaternion<f64>) -> (Vector3<f64>, Vector3<f64>) {
        let axis = lean * Vector3::y();
        let side = lean * Vector3::x();
        let front = axis.cross(&side);
        let sides = 48;
        let rings = ((height / 0.05).ceil() as usize).clamp(24, 160);
        let sheaths = 3.;
        let spiral = self.vary(0.25, 0.1);
        let turn = self.uniform();
        let bow = self.vary(0., 0.03) * height;
        let mut positions = vec![];
        for k in 0 ..= rings {
            let t = k as f64 / rings as f64;
            let centre = origin + axis * (t * height - 0.04 * height) + side * (bow * (PI * t).sin());
            // Swelling at the corm, tapering to the crown.
            let r = radius * (1. - 0.22 * t + 0.22 * (-t * 14.).exp());
            for i in 0 .. sides {
                let theta = 2. * PI * i as f64 / sides as f64;
                // The sheaths' margins, steps winding slowly up the stem.
                let saw = (sheaths * theta / (2. * PI) + spiral * t * height + turn).fract();
                let step = 1. + 0.06 * (saw - 0.5) + 0.006 * (theta * 7. + t * 40.).sin();
                positions.push(centre + (side * theta.cos() + front * theta.sin()) * (r * step));
            }
        }
        let top = origin + axis * (0.96 * height) + side * (bow * (PI * 0.96).sin());
        positions.push(top + axis * (0.04 * height));
        let apex = positions.len() - 1;
        let mut triangles = vec![];
        for k in 0 .. rings {
            for i in 0 .. sides {
                let j = (i + 1) % sides;
                let (a, b, c, d) = (k * sides + i, k * sides + j, (k + 1) * sides + j, (k + 1) * sides + i);
                triangles.push([a, b, c]);
                triangles.push([a, c, d]);
            }
        }
        for i in 0 .. sides {
            triangles.push([rings * sides + i, rings * sides + (i + 1) % sides, apex]);
        }
        // Wound so the normals face out.
        let triangles: Vec<[usize; 3]> = triangles.into_iter().map(|[a, b, c]| [a, c, b]).collect();
        let normals = vertex_normals(&positions, &triangles);
        for [a, b, c] in triangles {
            let (x, y, z) = (positions[a], positions[b], positions[c]);
            let face = (y - x).cross(&(z - x));
            if face.norm() > 1e-14 {
                let nm = |k: usize| if normals[k] == Vector3::zeros() { face.normalize() } else { normals[k] };
                self.body.push(Arc::new(SmoothTriangle::new(x, y, z, nm(a), nm(b), nm(c))));
            }
        }
        (top, axis)
    }

    /// Tears for one half of a blade: `count` of them, apart, deep or shallow.
    fn tears(&mut self, count: usize) -> Vec<Tear> {
        let mut tears: Vec<Tear> = vec![];
        for _ in 0 .. count * 3 {
            if tears.len() >= count {
                break;
            }
            let at = 3 + (self.uniform() * (STATIONS - 6) as f64) as usize;
            if tears.iter().any(|t| (t.at as i64 - at as i64).abs() < 2) {
                continue;
            }
            let depth = 0.3 + 0.7 * self.uniform().sqrt();
            tears.push(Tear { at, depth });
        }
        tears.sort_by_key(|t| t.at);
        tears
    }

    /// A leaf: its stalk from `base` heading out along `h` at `stalk_elevation` degrees,
    /// `stalk` long, then its blade along `midrib`, shaped by `shape`, torn by `tears` (each
    /// half's), each strip between tears drooping by its `droops` (degrees).
    #[allow(clippy::too_many_arguments)]
    fn leaf(&mut self, base: Vector3<f64>, h: Vector3<f64>, stalk_elevation: f64, stalk: f64, blade_elevation: &dyn Fn(f64) -> f64,
            shape: &LeafShape, tears: [Vec<Tear>; 2]) {
        let length = shape.length;
        let side = Vector3::y().cross(&h).normalize();
        // The stalk: a channel, broadening into a sheath at its base, curving a little.
        let e0 = stalk_elevation;
        let e1 = blade_elevation(0.);
        let stalk_rib = Midrib::new(base, h, stalk, &|s| e0 + (e1 - e0) * (s / stalk));
        let end = stalk_rib.at(stalk_rib.length()).0;
        let rib = Midrib::new(end, h, length, blade_elevation);
        // The strips between each half's tears: from which station each runs, how far in it is
        // free, and how it droops and shifts.
        let mut halves = vec![];
        for half_tears in &tears {
            let mut bounds = vec![(0usize, 0.)];
            bounds.extend(half_tears.iter().map(|t| (t.at, t.depth)));
            bounds.push((STATIONS, 0.));
            let mut strips = vec![];
            for w in bounds.windows(2) {
                let free = 1. - w[0].1.min(w[1].1);
                let droop = if free < 1. { self.vary(50., 28.) } else { 0. };
                let shift = self.vary(0., 0.004) * length;
                strips.push((w[0].0, w[1].0, free, droop, shift));
            }
            halves.push(strips);
        }
        let crumple_at = Vector3::new(self.uniform(), self.uniform(), self.uniform()) * 500.;
        // Each triangle, and which part of the leaf it is on (each half of the blade, the
        // keel, the stalk), whose normals are smoothed apart: they meet at creases.
        let mut out: Vec<(Corners, u8)> = Vec::with_capacity(PER_LEAF);
        let noise = &self.noise;
        let crumple = |p: Vector3<f64>| {
            if shape.crumple <= 0. {
                return Vector3::zeros();
            }
            let q = crumple_at + p * (6. / length);
            let n = |o: f64| 2. * noise.fbm(q.x + o, q.y, q.z, 2, 0.5, 2.) - 1.;
            Vector3::new(n(0.), n(17.), n(41.)) * (shape.crumple * length)
        };
        // The frame at `s` along the blade: tangent, the side to the right, and up (the
        // blade's upper face), turned by the twist.
        let frame = |s: f64| {
            let (m, t) = rib.at(s);
            let up0 = t.cross(&side).normalize();
            let twist = (shape.twist * (s / length).powf(1.5)).to_radians();
            let (sin, cos) = twist.sin_cos();
            let right = side * cos + up0 * sin;
            let up = up0 * cos - side * sin;
            (m, t, right, up)
        };
        let half_width = |s: f64, k: usize| shape.half_width * outline(s / length, shape.base[k]);
        let cot = 1. / VEIN_ANGLE.to_radians().tan();
        let start = -shape.half_width * shape.base[0].max(shape.base[1]) * cot;
        let station = |i: usize| start + (length - start) * i as f64 / STATIONS as f64;

        // The two halves, right (sigma 1) then left.
        for (k, strips) in halves.iter().enumerate() {
            let sigma = if k == 0 { 1. } else { -1. };
            for &(from, to, free, droop, shift) in strips {
                // The point at station `i`, `x` of the way to the margin, on this strip.
                let point = |i: usize, x: f64| -> (Vector3<f64>, [f64; 2]) {
                    let loose = smoothstep(free, 1., x);
                    let si = station(i) + shift * loose;
                    // Along the vein from the midrib at `si`: find where on the midrib the
                    // point is abreast of.
                    let mut s = si.max(0.);
                    for _ in 0 .. 4 {
                        s = (si + x * half_width(s, k) * cot).clamp(0., length);
                    }
                    let w = half_width(s, k);
                    let (m, _, right, up) = frame(s);
                    // Across the half from the midrib, sloping and curving down, the strip's
                    // own droop where it is free.
                    let steps = 8;
                    let mut offset = Vector3::zeros();
                    for q in 0 .. steps {
                        let xi = x * (q as f64 + 0.5) / steps as f64;
                        let phi = (shape.slope + shape.curve * xi + droop * smoothstep(free, 1., xi)).to_radians();
                        offset += (right * (sigma * phi.cos()) - up * phi.sin()) * (w * x / steps as f64);
                    }
                    let wave = shape.wave * length * x.powi(3) * (shape.phase + s / length * 2. * PI * 11. + sigma).sin();
                    let p = m + offset + up * wave + crumple(m + offset) * x;
                    (p, [sigma * x * w / length, s / length])
                };
                for i in from .. to {
                    for j in 0 .. ACROSS {
                        let (x0, x1) = (j as f64 / ACROSS as f64, (j + 1) as f64 / ACROSS as f64);
                        let (a, b, c, d) = (point(i, x0), point(i + 1, x0), point(i + 1, x1), point(i, x1));
                        // The upper face towards the normal.
                        if sigma > 0. {
                            out.push(([a, b, c], k as u8));
                            out.push(([a, c, d], k as u8));
                        } else {
                            out.push(([a, c, b], k as u8));
                            out.push(([a, d, c], k as u8));
                        }
                    }
                }
            }
        }

        // The midrib's keel beneath the blade, deep at the base and tapering.
        let keel = |i: usize| {
            let s = station(i).clamp(0., length);
            let t = s / length;
            let (m, _, right, up) = frame(s);
            let w = 0.009 * length * (1. - 0.75 * t);
            let depth = 0.012 * length * (1. - 0.85 * t);
            let slope = shape.slope.to_radians();
            let l = m - right * (w * slope.cos()) - up * (w * slope.sin());
            let r = m + right * (w * slope.cos()) - up * (w * slope.sin());
            let c = crumple(m);
            ((l + c, [-w / length, t]), (m - up * depth + c, [0., t]), (r + c, [w / length, t]))
        };
        for i in 0 .. STATIONS {
            let (l0, c0, r0) = keel(i);
            let (l1, c1, r1) = keel(i + 1);
            // Facing down and out.
            out.push(([l0, c0, c1], 2));
            out.push(([l0, c1, l1], 2));
            out.push(([c0, r0, r1], 3));
            out.push(([c0, r1, c1], 3));
        }

        // The stalk: a deep channel, its rims rising either side.
        let ring = |i: usize| {
            let t = i as f64 / STALK as f64;
            let (m, tangent) = stalk_rib.at(t * stalk_rib.length());
            let up = tangent.cross(&side).normalize();
            let w = 0.011 * length * (1. + 3. * (1. - t).powi(3));
            let d = 0.009 * length;
            let uv = |x: f64| [x * 0.004, 0.];
            [(m - side * w + up * (0.35 * d), uv(-1.)), (m - side * (0.75 * w) - up * (0.6 * d), uv(-0.6)),
             (m - up * d, uv(0.)), (m + side * (0.75 * w) - up * (0.6 * d), uv(0.6)), (m + side * w + up * (0.35 * d), uv(1.))]
        };
        for i in 0 .. STALK {
            let (a, b) = (ring(i), ring(i + 1));
            for j in 0 .. 4 {
                out.push(([a[j], a[j + 1], b[j + 1]], 4));
                out.push(([a[j], b[j + 1], b[j]], 4));
            }
        }
        debug_assert_eq!(out.len(), PER_LEAF);
        // Smooth normals at its corners, from the faces about each (by area), so the blade
        // shades as the curved surface it is, its glints unbroken by facets.
        let key = |p: &Vector3<f64>, part: u8| [(p.x * 1e6).round() as i64, (p.y * 1e6).round() as i64, (p.z * 1e6).round() as i64, part as i64];
        let mut sums: std::collections::HashMap<[i64; 4], Vector3<f64>> = std::collections::HashMap::new();
        for (t, part) in &out {
            let face = (t[1].0 - t[0].0).cross(&(t[2].0 - t[0].0));
            for c in t {
                *sums.entry(key(&c.0, *part)).or_insert_with(Vector3::zeros) += face;
            }
        }
        for (t, part) in out {
            let face = (t[1].0 - t[0].0).cross(&(t[2].0 - t[0].0));
            let normals = t.map(|c| {
                let n = sums[&key(&c.0, part)];
                match n.try_normalize(1e-18) {
                    Some(n) if n.dot(&face) > 0. => n,
                    _ => face.try_normalize(1e-18).unwrap_or_else(Vector3::y),
                }
            });
            self.leaf_triangle(t[0], t[1], t[2], normals);
        }
    }

    fn banana(&mut self, origin: Vector3<f64>) {
        let p = self.p;
        let height = self.vary(p.scale, p.scale_v).max(0.3);
        let radius = p.ratio * height;
        let heading = self.uniform() * 360.;
        let lean_angle = self.vary(p.lean, p.lean_v);
        let lean = UnitQuaternion::from_axis_angle(&Vector3::y_axis(), heading.to_radians())
            * UnitQuaternion::from_axis_angle(&Vector3::x_axis(), lean_angle.to_radians());
        let (top, axis) = self.pseudostem(origin, height, radius, lean);
        let count = p.level(1).branches.max(1.).round() as usize;
        let spin = self.uniform() * 360.;
        let top_radius = radius * 0.78;

        for i in 0 .. count {
            // Oldest (lowest, outermost, most arched and torn) first; the newest still rolled.
            let q = if count > 1 { i as f64 / (count - 1) as f64 } else { 1. };
            let newest = count > 3 && i == count - 1;
            let azimuth = spin + 152. * i as f64 + self.vary(0., 8.);
            let h = UnitQuaternion::from_axis_angle(&Vector3::y_axis(), azimuth.to_radians()) * Vector3::x();
            let length = p.leaf_scale * (1. - 0.3 * q.powi(3)) * self.vary(1., 0.08) * if newest { 0.75 } else { 1. };
            let stalk = length * self.vary(0.24, 0.04) * if newest { 0.6 } else { 1. };
            let below = 0.32 * (1. - q) * height.min(4.) / 4.;
            let base = top - axis * below + h * (top_radius * 0.5);
            let stalk_elevation = if newest { 84. } else { 38. + 40. * q + self.vary(0., 6.) };
            let arch = if newest { 6. } else { (35. + 115. * (1. - q).powf(1.1)) * self.vary(1., 0.15) };
            let start = stalk_elevation - if newest { 0. } else { 6. + 8. * (1. - q) };
            let blade_elevation = move |s: f64| start - arch * (s / length).powf(1.6);
            let half_width = 0.5 * length * p.leaf_scale_x * if newest { 0.75 } else { 1. };
            let shape = LeafShape {
                length, half_width,
                base: [self.vary(0.3, 0.1), self.vary(0.3, 0.1)],
                slope: if newest { -60. } else { self.vary(6., 4.) + 5. * (1. - q) },
                curve: if newest { -70. } else { self.vary(6., 4.) + 8. * (1. - q) },
                twist: if newest { 0. } else { self.vary(0., 14.) },
                wave: if newest { 0. } else { 0.004 },
                phase: self.uniform() * 2. * PI,
                crumple: 0.,
            };
            // Older leaves are the more torn: tears for each metre of margin.
            let torn = p.lobes as f64 * (1. - q).powf(1.3) * length;
            let tears = if newest { [vec![], vec![]] } else {
                let n = [self.vary(torn, 0.5 * torn).round().max(0.) as usize, self.vary(torn, 0.5 * torn).round().max(0.) as usize];
                [self.tears(n[0]), self.tears(n[1])]
            };
            self.leaf(base, h, stalk_elevation, stalk, &blade_elevation, &shape, tears);
            // The oldest live leaves begin to yellow.
            self.states.push(LeafState { age: (0.35 * (1. - q).powi(5)) as f32, exposure: 0. });
            self.heights.push(base.y + 0.3 * length);
        }

        // Dead leaves, broken at the stalk and hanging against the stem.
        let dead = (p.dead_branches * count as f64).round() as usize;
        for _ in 0 .. dead {
            let azimuth = self.uniform() * 360.;
            let h = UnitQuaternion::from_axis_angle(&Vector3::y_axis(), azimuth.to_radians()) * Vector3::x();
            let length = p.leaf_scale * self.vary(0.6, 0.12);
            let at = self.vary(0.82, 0.1).min(0.95);
            let base = origin + axis * (at * height) + h * (radius * (1. - 0.22 * at) * 0.9);
            let stalk = self.vary(0.05, 0.02) * length;
            let hang = self.vary(-84., 5.);
            let blade_elevation = move |s: f64| hang + 6. * (s / length);
            let shape = LeafShape {
                length, half_width: 0.5 * length * p.leaf_scale_x * self.vary(0.55, 0.1),
                base: [0.3, 0.3], slope: self.vary(45., 15.), curve: self.vary(55., 20.),
                twist: self.vary(0., 40.), wave: 0., phase: 0., crumple: 0.03,
            };
            let n = (p.lobes as f64 * 0.8 * length).round() as usize;
            let tears = [self.tears(n), self.tears(n)];
            let stalk_elevation = hang + self.vary(25., 10.);
            self.leaf(base, h, stalk_elevation, stalk, &blade_elevation, &shape, tears);
            self.states.push(LeafState { age: 2., exposure: 0. });
            self.heights.push(base.y);
        }
    }
}

/// Generate the plant `p` describes, chosen by `seed`, with its base at `origin`.
pub fn generate(p: &TreeParams, seed: u64, origin: Vector3<f64>) -> TreeMesh {
    let mut b = Builder {
        p, rng: Pcg32::new(seed, 0x3a5a), noise: PerlinNoise::new(),
        body: vec![], leaves: vec![], states: vec![], heights: vec![],
    };
    b.banana(origin);
    let (low, high) = b.heights.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &y| (lo.min(y), hi.max(y)));
    let mut states = b.states;
    for (s, &y) in states.iter_mut().zip(&b.heights) {
        s.exposure = if high > low { ((y - low) / (high - low)) as f32 } else { 1. };
    }
    let leaves = b.leaves.chunks(PER_LEAF).enumerate()
        .flat_map(|(k, ts)| ts.iter().map(move |t| Arc::new(Tagged { item: t.clone(), face: k as u32 })))
        .collect();
    TreeMesh { bark: b.body, dead_bark: vec![], leaves, leaf_triangles: PER_LEAF, leaf_states: states }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::procedural::tree::{generate as grow, params};
    use serde_json::Value;

    #[test]
    fn test_bananas_have_whole_leaves_and_a_stem() {
        let m = grow(&params("banana", &Value::Null), 3, Vector3::zeros());
        assert!(m.bark.len() > 1000, "{} stem triangles", m.bark.len());
        assert_eq!(m.leaf_triangles, PER_LEAF);
        assert_eq!(m.leaves.len(), m.leaf_states.len() * PER_LEAF);
        assert!(m.leaf_states.len() >= 8);
        // Some dead, the rest alive.
        assert!(m.leaf_states.iter().any(|s| s.age == 2.));
        assert!(m.leaf_states.iter().any(|s| s.age < 1.));
        for t in &m.leaves {
            let n = t.item.normal;
            assert!(n.x.is_finite() && n.y.is_finite() && n.z.is_finite());
            assert!(t.item.has_uv());
        }
    }

    #[test]
    fn test_live_blades_face_up_and_arch_over() {
        let m = grow(&params("banana", &Value::Null), 5, Vector3::zeros());
        let blade = 2 * STATIONS * ACROSS * 2;
        // The oldest live leaf: its blade's first quarter faces up, its tip hangs below its base.
        let leaf = &m.leaves[0 .. PER_LEAF];
        let ups = leaf[.. blade].iter().filter(|t| t.item.uv[0][1] < 0.25 && t.item.normal.y > 0.).count();
        let near = leaf[.. blade].iter().filter(|t| t.item.uv[0][1] < 0.25).count();
        assert!(ups as f64 > 0.8 * near as f64, "{} of {}", ups, near);
        let y = |v: f32| leaf[.. blade].iter().filter(|t| (t.item.uv[0][1] - v).abs() < 0.03 && t.item.uv[0][0].abs() < 0.01)
            .map(|t| t.item.v0.y).fold(f64::NAN, f64::max);
        assert!(y(0.97) < y(0.05), "tip {} base {}", y(0.97), y(0.05));
    }
}

#[cfg(test)]
mod normal_tests {
    use super::*;
    use crate::procedural::tree::{generate as grow, params};
    use serde_json::Value;

    #[test]
    fn test_leaf_normals_lie_near_their_faces() {
        let m = grow(&params("banana", &Value::Null), 3, Vector3::zeros());
        let mut worst = 0f64;
        let mut over = 0;
        for t in &m.leaves {
            let t = &t.item;
            let n = t.normals.expect("leaf normals").map(crate::shapes::lod::decode_normal);
            for k in 0 .. 3 {
                let c = n[k].dot(&t.normal);
                worst = worst.max(c.clamp(-1., 1.).acos().to_degrees());
                if c < 0.8 {
                    over += 1;
                }
            }
        }
        assert!(over < m.leaves.len() / 50, "{} corners far from their faces (worst {} degrees)", over, worst);
    }
}
