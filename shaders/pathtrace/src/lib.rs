//! The GPU path tracer, in Rust, compiled to SPIR-V by rust-gpu: one invocation per pixel per
//! pass over the flattened scene (see the renderer's `gpu/mod.rs` for the buffers' layouts,
//! which these structs match). It ports the CPU wavefront integrator's shading
//! (`wavefront::integrator`): the same BSDFs, light sampling with the power heuristic, Russian
//! roulette and regularisation, in f32.
#![cfg_attr(target_arch = "spirv", no_std)]
// Ray queries are spirv-std's inline assembly (`ray_query!`), unstable on the SPIR-V target.
#![cfg_attr(all(target_arch = "spirv", feature = "ray_query"), feature(asm_experimental_arch))]
#![allow(clippy::too_many_arguments)]

// (Some are used only by the kernels' entry points, which the CPU build leaves out.)
#[allow(unused_imports)]
use spirv_std::glam::{UVec2, UVec3, UVec4, Vec2, Vec3, Vec4, Vec4Swizzles};
#[allow(unused_imports)]
use spirv_std::num_traits::Float;
#[allow(unused_imports)]
use spirv_std::spirv;

/// The hardware's traversal, where the device has it (`ray_query`).
pub mod ray_query;

/// glam, as the shader sees it, for building its buffers on the CPU.
pub use spirv_std::glam;

#[derive(Copy, Clone)]
#[cfg_attr(not(target_arch = "spirv"), derive(bytemuck::Pod, bytemuck::Zeroable))]
#[repr(C)]
pub struct Params {
    /// Width, height, where the sea's record is in `tables` plus one (0 for none: `PRIM_OCEAN`),
    /// max depth.
    pub dims: UVec4,
    /// Bounded primitives, planes, emitters, lights.
    pub counts: UVec4,
    /// In `tables`: emitter primitives, emitter cdf, sky radiance, sky marginal cdf.
    pub offs: UVec4,
    /// Sky conditional cdfs, sky width, sky height, flags.
    pub offs2: UVec4,
    /// Regularisation floor, black threshold, shadow bias, Russian roulette's first depth.
    pub misc: Vec4,
    /// The sun's direction and cos of its angular radius.
    pub sun_dir: Vec4,
    /// The sun's irradiance and angular radius.
    pub sun_irr: Vec4,
    /// Seed, Russian roulette on, the side of the queue a round reads, and the lanes: how
    /// many paths each pixel has at once (`slots`).
    pub seed: UVec4,
    /// Records of the air in `tables` (`AIR_*`), or `NO_AIR`: the sky's (for rays that escape),
    /// the aerial perspective's, the sun's (its reddening); and space's (`SPACE_*`).
    pub air: UVec4,
    /// The media (`MEDIUM_*`): where their records begin in `tables`, and how many; and the
    /// bits of the mean square slope of the sea's glitter as media see it (the renderer's
    /// `ocean::Sea`), 0 for no sea a glitter probe could find (`send_glitter_probe`); and
    /// where the Sobol' points' direction numbers are (`sobol_directions`).
    pub media: UVec4,
    /// The render's origin in the world (the renderer's `kernels::origin`: at the camera).
    /// Every position here is relative to it: rays, primitives, boxes, lights, centres. So
    /// f32 holds what is near the camera finely wherever in the world that is, and what is
    /// far to a constant fraction of its distance, which is a constant fraction of a pixel.
    /// Only what is tabulated by where it is in the world (the waves' tiles, the foam's and
    /// the clouds' noise) adds it back (`world`).
    pub origin: Vec4,
    /// How many shadow rays a vertex may leave (`SHADOW_*`, `trace_shadows`): one for each
    /// point light, each octave of the sun (the Oz approximation's, or one), an area light and
    /// the sky. Then the prototypes' triangles (`PRIM_INSTANCE`), and where in `tables` the
    /// instances' records begin and the tori's and cones' (`SHAPE_SIZE`).
    pub shadows: UVec4,
    /// Where in `tables` the clusters of leaves cards stand for begin (`CLUSTER_SIZE` each, then
    /// their constituents, `CONSTITUENT_SIZE` each: `card_leaf`), and how many there are; where
    /// the curves' records begin; and the bits of the brightest a sample may add to the image,
    /// 0 for no limit (a preview's, `clamp_sample`).
    pub cards: UVec4,
}

#[derive(Copy, Clone)]
#[cfg_attr(not(target_arch = "spirv"), derive(bytemuck::Pod, bytemuck::Zeroable))]
#[repr(C)]
pub struct Prim {
    /// A triangle's vertices, or a sphere's centre and radius, or a plane's y in v0.x.
    pub v0: Vec4,
    pub v1: Vec4,
    pub v2: Vec4,
    /// Vertex normals, for smooth triangles.
    pub n0: Vec4,
    pub n1: Vec4,
    pub n2: Vec4,
    /// Kind (0 triangle, 1 sphere, 2 plane), material, emitter + 1 (0 none), smooth.
    pub info: UVec4,
}

#[derive(Copy, Clone)]
#[cfg_attr(not(target_arch = "spirv"), derive(bytemuck::Pod, bytemuck::Zeroable))]
#[repr(C)]
/// An interior node of the BVH, holding its two children's boxes: a ray tests both at one
/// visit, goes into the nearer and keeps the farther for later only if it enters it (Aila and
/// Laine, "Understanding the Efficiency of Ray Traversal on GPUs", HPG 2009). Leaves have no
/// node of their own: a child is a leaf when its count isn't zero.
pub struct Node {
    pub amin: Vec3,
    /// Child a: a leaf's first item, or an interior node's index.
    pub a: u32,
    pub amax: Vec3,
    /// A leaf's items; 0 for an interior node. A child that isn't there (the second child of
    /// a tree that is one leaf) is the interior node `NO_CHILD`, which no ray enters.
    pub a_count: u32,
    pub bmin: Vec3,
    pub b: u32,
    pub bmax: Vec3,
    pub b_count: u32,
}

/// The index of a child that isn't there. (No box can say so: every ray "enters" an inverted
/// or infinite one, by the slab test.)
pub const NO_CHILD: u32 = 0xffff_ffff;

/// On a CPU, the tree four children to a node (`widen`): a binary node's children, or where one
/// is an interior node, that node's children in its place, their boxes in SIMD lanes by axis,
/// so a ray tests four at once and descends two levels a step. Only the binary nodes a
/// traversal visits have one, the roots' and every other level below, laid out depth first
/// with each node's children together.
#[cfg(not(target_arch = "spirv"))]
#[derive(Copy, Clone)]
#[repr(C, align(16))]
pub struct Wide {
    /// Each child's box: x, y and z lanes of the minima, then of the maxima.
    pub min: [[f32; 4]; 3],
    pub max: [[f32; 4]; 3],
    /// Each child as the traversal's stack holds it (`child`, an interior one by its wide
    /// node's index), or `NO_CHILD`.
    pub child: [u32; 4],
}

/// The tree four children to a node (`Wide`), from the binary one; and each binary node's
/// wide node (`NO_CHILD` for one that has none), by which an instance's root
/// (`instance_record`) is found.
#[cfg(not(target_arch = "spirv"))]
pub fn widen(nodes: &[Node]) -> (Vec<Wide>, Vec<u32>) {
    let slots = |n: &Node| [(n.amin, n.amax, n.a, n.a_count), (n.bmin, n.bmax, n.b, n.b_count)];
    // The roots: the scene's tree's, and each prototype's, which no node has as a child.
    let mut referenced = vec![false; nodes.len()];
    for n in nodes {
        for (_, _, c, count) in slots(n) {
            if c != NO_CHILD && count == 0 {
                referenced[c as usize] = true;
            }
        }
    }
    let mut index = vec![NO_CHILD; nodes.len()];
    let mut wide: Vec<Wide> = vec![];
    let empty = Wide { min: [[0.0; 4]; 3], max: [[0.0; 4]; 3], child: [NO_CHILD; 4] };
    let mut stack: Vec<u32> = vec![];
    for root in 0..nodes.len() {
        if referenced[root] {
            continue;
        }
        index[root] = wide.len() as u32;
        wide.push(empty);
        stack.push(root as u32);
        while let Some(i) = stack.pop() {
            let mut w = empty;
            let mut k = 0;
            let mut later: [u32; 4] = [NO_CHILD; 4];
            for (min, max, c, count) in slots(&nodes[i as usize]) {
                if c == NO_CHILD {
                    continue;
                }
                let pieces = if count > 0 { [(min, max, c, count), (min, max, NO_CHILD, 0)] } else { slots(&nodes[c as usize]) };
                let pieces = if count > 0 { &pieces[..1] } else { &pieces[..] };
                for &(min, max, g, count) in pieces {
                    if g == NO_CHILD {
                        continue;
                    }
                    for axis in 0..3 {
                        w.min[axis][k] = min[axis];
                        w.max[axis][k] = max[axis];
                    }
                    w.child[k] = if count > 0 {
                        child(g, count)
                    } else {
                        // Its wide node, made after this one's other children are placed.
                        index[g as usize] = wide.len() as u32;
                        wide.push(empty);
                        later[k] = g;
                        index[g as usize]
                    };
                    k += 1;
                }
            }
            wide[index[i as usize] as usize] = w;
            for &g in later.iter().rev() {
                if g != NO_CHILD {
                    stack.push(g);
                }
            }
        }
    }
    (wide, index)
}

/// Where the ray enters each of a wide node's boxes before `tmax`, or `INF`: `box_entry`'s
/// arithmetic in each lane, so the same distances to the bit.
#[cfg(not(target_arch = "spirv"))]
#[inline(always)]
fn wide_entry(w: &Wide, ro: Vec3, inv: Vec3, tmax: f32) -> [f32; 4] {
    let axis = |k: usize, o: f32, i: f32| {
        let (o, i) = (Vec4::splat(o), Vec4::splat(i));
        let t1 = (Vec4::from_array(w.min[k]) - o) * i;
        let t2 = (Vec4::from_array(w.max[k]) - o) * i;
        let nan = t1.cmpne(t1) | t2.cmpne(t2);
        (Vec4::select(nan, Vec4::splat(-INF), t1.min(t2)), Vec4::select(nan, Vec4::splat(INF), t2.max(t1)))
    };
    let (lx, hx) = axis(0, ro.x, inv.x);
    let (ly, hy) = axis(1, ro.y, inv.y);
    let (lz, hz) = axis(2, ro.z, inv.z);
    let near = lx.max(ly).max(lz);
    let far = hx.min(hy).min(hz);
    let miss = far.cmplt(Vec4::ZERO) | near.cmpgt(far) | near.cmpgt(Vec4::splat(tmax));
    let mut t = Vec4::select(miss, Vec4::splat(INF), near).to_array();
    for k in 0..4 {
        if w.child[k] == NO_CHILD {
            t[k] = INF;
        }
    }
    t
}

/// A child as the traversal's stack holds it: an interior node's index, or for a leaf, this
/// bit, its count less one in the next `LEAF_COUNT_BITS` and its first item in the rest.
pub const LEAF: u32 = 0x8000_0000;
pub const LEAF_COUNT_BITS: u32 = 3;
/// The most items a leaf may hold, and one more than the largest first item.
pub const MAX_LEAF: u32 = 1 << LEAF_COUNT_BITS;
pub const MAX_LEAF_ITEMS: u32 = 1 << (31 - LEAF_COUNT_BITS);

#[inline(always)]
fn child(index: u32, count: u32) -> u32 {
    if count > 0 { LEAF | ((count - 1) << (31 - LEAF_COUNT_BITS)) | index } else { index }
}

#[derive(Copy, Clone)]
#[cfg_attr(not(target_arch = "spirv"), derive(bytemuck::Pod, bytemuck::Zeroable))]
#[repr(C)]
pub struct Material {
    /// 0 diffuse, 1 plastic, 2 dielectric, 3 conductor, 4 emitter, 5 metal, 6 checker.
    pub kind: u32,
    /// A checkerboard's first material; an emitter's two-sidedness.
    pub a: u32,
    /// A checkerboard's second material.
    pub b: u32,
    pub pad: u32,
    /// Albedo, tint, radiance, or a conductor's eta.
    pub c0: Vec4,
    /// A conductor's k.
    pub c1: Vec4,
    /// Refractive index, roughness, checker x size, z size.
    pub p: Vec4,
}

#[derive(Copy, Clone)]
#[cfg_attr(not(target_arch = "spirv"), derive(bytemuck::Pod, bytemuck::Zeroable))]
#[repr(C)]
pub struct Light {
    /// Position, and kind (0 point, 1 spot, 2 a flat emitter's cosine lobe about `axis`).
    pub pos: Vec4,
    pub intensity: Vec4,
    /// A spot's axis, and the cos at the start of its falloff.
    pub axis: Vec4,
    /// The cos at its edge.
    pub extra: Vec4,
}

#[derive(Copy, Clone)]
#[cfg_attr(not(target_arch = "spirv"), derive(bytemuck::Pod, bytemuck::Zeroable))]
#[repr(C)]
pub struct CameraRay {
    /// Origin, and the sample's weight.
    pub o: Vec4,
    /// Direction, and the sample's number plus one if there is a ray (0 if the lens stopped it,
    /// or the pixel takes no sample in its lane): `start_paths` starts each path from its ray.
    pub d: Vec4,
}

// Constants the host shares (`gpu/mod.rs` uses these, so the two sides agree).

/// `Params::offs2.w`'s flags.
pub const FLAG_SAMPLE_LIGHTS: u32 = 1;
pub const FLAG_SAMPLE_ENV: u32 = 2;
pub const FLAG_SUN: u32 = 4;
pub const FLAG_AERIAL: u32 = 8;
/// The air along a camera ray is tested for shadow (`crepuscular_samples`): crepuscular rays.
pub const FLAG_CREPUSCULAR: u32 = 16;
/// A block's paths in two halves, by row, each with queues of its own, so that the host can
/// shade one's waiting paths while the device runs the other's rounds (the renderer's
/// `gpu::Half`): `start_paths` starts only the slots of its half's rows, even or odd.
pub const FLAG_ROWS_EVEN: u32 = 32;
pub const FLAG_ROWS_ODD: u32 = 64;
/// `Prim::info.x`.
pub const PRIM_TRIANGLE: u32 = 0;
pub const PRIM_SPHERE: u32 = 1;
pub const PRIM_PLANE: u32 = 2;
/// The sea (the renderer's `ocean::Ocean`; `ocean_hit`): one at most, after the planes, its
/// record in `tables` at `Params::dims.z` - 1.
pub const PRIM_OCEAN: u32 = 3;
/// A shape the kernels have no test for, which keeps its place among the primitives: the
/// host finds what a ray hits of it (the renderer's `wavefront::integrator`, between
/// `intersect_surface` and `intersect_media`, and `HostShapes` for shadow rays), and shades
/// it (`MAT_HOST`). Only where the host can be asked at each ray: on the CPU.
pub const PRIM_HOST: u32 = 4;
/// A copy of a prototype (a scatter's boulder, a set's shared shape): its test record's
/// `v0.x` is its index among the instances, as bits (`instance_record`), and its box is the
/// top tree's. The traversal goes into the prototype's own tree, its ray in the prototype's
/// space (`traverse`); a hit inside one has `hit.w` = 2 + the instance (`hit_instance`).
pub const PRIM_INSTANCE: u32 = 5;
/// A torus (the renderer's `flat::Prim::Torus`): its test record's `v0.x` its number, as
/// bits, among the shapes' records in `tables` from `Params::shadows.w` (`SHAPE_SIZE` each: its
/// map from the kernels' frame into its space, three rows of four, where it is the unit torus
/// about y, then its minor radius); its box in its shading record's `v1` and `v2`.
/// The id of the pipeline-overridable constant saying whether a scene has tori, cones or
/// curves (`Scene::analytic`).
pub const ANALYTIC_SHAPES: u32 = 0;

pub const PRIM_TORUS: u32 = 6;
/// A truncated cone or a cylinder (`flat::Prim::Cone`), kept as a torus is: its record's map
/// into the space where it rises from the origin up y to height 1, then its radii at the base
/// and the top and whether it is open (1) or closed by discs (0). A hit's `y` says what it hit
/// (`CONE_SIDE`, `CONE_BASE`, `CONE_CAP`).
pub const PRIM_CONE: u32 = 7;
/// The floats of a torus's or cone's record.
pub const SHAPE_SIZE: u32 = 16;
/// A segment of a Bézier curve (`flat::Prim::Curve`): its test record's `v0.x` its number, as
/// bits, among the curves' records in `tables` from `Params::cards.z` (`CURVE_SIZE` each: its
/// four control points, three floats each; its curve's width at its start and end and its own
/// range of u along the curve; how finely to split it and its kind, `CURVE_*`, and two unused;
/// and a ribbon's normals at the curve's start and end, four floats each); its box in its
/// shading record's `v1` and `v2`. A hit's `y` and `z` are u along the curve and v across it.
pub const PRIM_CURVE: u32 = 8;
pub const CURVE_SIZE: u32 = 28;
/// A curve's kinds (`flat::CURVE_*`): facing the ray, round, a ribbon turned by its normals.
pub const CURVE_FLAT: f32 = 0.0;
pub const CURVE_CYLINDER: f32 = 1.0;
pub const CURVE_RIBBON: f32 = 2.0;
/// The deepest a curve's segment is split (`curve::segment_hit`'s cap), and so its stack.
const CURVE_DEPTH: u32 = 10;
/// What of a cone a hit is on (its `y`).
pub const CONE_SIDE: f32 = 0.0;
pub const CONE_BASE: f32 = 1.0;
pub const CONE_CAP: f32 = 2.0;

/// Floats an instance takes in `tables` (from `Params::shadows.z`): the rows of the map from
/// the kernels' frame into its prototype's space, then its prototype's root node (as bits).
pub const INSTANCE_SIZE: u32 = 16;
/// Where in an instance's record its prototype's first triangle is (its index in `prims`, as
/// bits): for the hardware's hits (`ray_query`).
pub const INSTANCE_FIRST: u32 = 13;

/// The traversal's stack entry that leaves the instance it went into (`traverse`): no interior
/// node or leaf is that.
const INSTANCE_EXIT: u32 = 0x7fff_fffe;

/// The instance a hit is inside, from its `hit.w` (1 outside any; 2 + the instance inside one).
pub fn hit_instance(h: Vec4) -> u32 {
    if h.w >= 2.0 { (h.w - 2.0) as u32 } else { NONE }
}

/// Instance `k`'s map into its prototype's space (three rows of an affine map) and its
/// prototype's root node.
fn instance_record(s: &Scene, k: u32) -> (Vec4, Vec4, Vec4, u32) {
    let base = s.params.shadows.z + k * INSTANCE_SIZE;
    // (Not a closure over the tables: naga can't take one that holds a slice of a buffer.)
    (table_vec4(s.tables, base), table_vec4(s.tables, base + 4), table_vec4(s.tables, base + 8), at(s.tables, base + 12).to_bits())
}

/// Four floats of `tables` from `at`.
fn table_vec4(tables: &[f32], i: u32) -> Vec4 {
    Vec4::new(at(tables, i), at(tables, i + 1), at(tables, i + 2), at(tables, i + 3))
}

/// A direction from a prototype's space back out, as normals go: by the transpose of the map
/// into it (the inverse transpose of the instance's own map), normalised.
fn instance_normal(s: &Scene, k: u32, n: Vec3) -> Vec3 {
    let (r0, r1, r2, _) = instance_record(s, k);
    (r0.xyz() * n.x + r1.xyz() * n.y + r2.xyz() * n.z).normalize()
}

/// The floats of a cluster's record (`Params::cards`): where its constituents begin in
/// `tables` and how many (as bits), how much light its own leaves let through (the renderer's
/// `Clusters::lit`), and whether a ray leaving one of its cards passes the rest (1) or not.
pub const CLUSTER_SIZE: u32 = 4;
/// The floats of a constituent's: its normal, each coordinate folded onto the octahedron in 16
/// bits (the renderer's `lod::encode_normal`), its area relative to its cluster's largest, and
/// its face (as bits).
pub const CONSTITUENT_SIZE: u32 = 3;
/// The bits of a face below a forest's part (the renderer's `forest::PART_SHIFT`): a leaf's
/// number among its tree's.
pub const LEAF_FACE_BITS: u32 = (1 << 22) - 1;

/// The cluster a hit is on a card of, plus one (0 if it isn't on a card): a prototype's card
/// keeps it in its first vertex's `w` (`skipped`).
fn card_of(s: &Scene, prim: u32, h: Vec4) -> u32 {
    if hit_instance(h) == NONE || prim >= MEDIUM_HIT {
        return 0;
    }
    at(s.prims, PRIM_TEST * prim).w as u32
}

/// Cluster `c`'s record (`CLUSTER_SIZE`).
fn cluster_record(s: &Scene, c: u32) -> Vec4 {
    table_vec4(s.tables, s.params.cards.x + c * CLUSTER_SIZE)
}

/// A unit vector from its 16-bit octahedral coordinates (`lod::decode_normal`).
fn decode_octahedral(bits: u32) -> Vec3 {
    // (Each half sign-extended by an arithmetic shift: a shader has no 16-bit integers.)
    let x = ((bits as i32) >> 16) as f32 / 32767.0;
    let y = (((bits << 16) as i32) >> 16) as f32 / 32767.0;
    let z = 1.0 - x.abs() - y.abs();
    let (x, y) = if z < 0.0 { ((1.0 - y.abs()) * sign_of(x), (1.0 - x.abs()) * sign_of(y)) } else { (x, y) };
    Vec3::new(x, y, z).normalize()
}

/// 1 or -1 by the sign of `x` (+1 for 0), as f64's `signum` folds.
fn sign_of(x: f32) -> f32 {
    if x < 0.0 { -1.0 } else { 1.0 }
}

/// The leaf of cluster `c` a ray along `d` (in the prototype's space, unit) sees on one of its
/// cards, given `u` uniform in [0, 1): where its record is in `tables`, chosen in proportion to
/// the area each shows the ray, as the renderer's `lod::choose_among`.
fn card_leaf(s: &Scene, c: u32, d: Vec3, u: f32) -> u32 {
    let record = cluster_record(s, c);
    let (first, count) = (record.x.to_bits(), record.y.to_bits());
    let mut total = 0.0;
    let mut k = 0;
    while k < count {
        let at_item = first + k * CONSTITUENT_SIZE;
        total += at(s.tables, at_item + 1) * decode_octahedral(at(s.tables, at_item).to_bits()).dot(d).abs();
        k += 1;
    }
    let mut left = u * total;
    let mut chosen = 0;
    k = 0;
    while k < count {
        let at_item = first + k * CONSTITUENT_SIZE;
        let shown = at(s.tables, at_item + 1) * decode_octahedral(at(s.tables, at_item).to_bits()).dot(d).abs();
        chosen = k;
        if total <= 0.0 {
            // (None shows the ray any area: one by `u` alone.)
            chosen = ((u * count as f32) as u32).min(count - 1);
            break;
        }
        left -= shown;
        if left < 0.0 {
            break;
        }
        k += 1;
    }
    first + chosen * CONSTITUENT_SIZE
}

/// The constituent a ray (`ro`, `rd`) sees where it hits card `prim` of cluster `card` - 1 in
/// copy `k` (`card_leaf`, by `ray_hash`): where its record is.
fn card_leaf_at(s: &Scene, k: u32, card: u32, ro: Vec3, rd: Vec3, h: Vec4) -> u32 {
    let (r0, r1, r2, _) = instance_record(s, k);
    let local = Vec3::new(r0.xyz().dot(rd), r1.xyz().dot(rd), r2.xyz().dot(rd)).normalize();
    card_leaf(s, card - 1, local, ray_hash(ro, rd, h))
}

/// The face of the leaf a hit on `prim` is of, for its state (`leaf_colours`): a card's leaf
/// the ray sees (`card_leaf_at`), or the triangle's own (its shading record's `n1.w`).
fn leaf_face(s: &Scene, prim: u32, ro: Vec3, rd: Vec3, h: Vec4) -> u32 {
    let p = whole_prim(s, prim);
    let k = hit_instance(h);
    let card = p.v0.w as u32;
    let face = if k != NONE && card > 0 {
        at(s.tables, card_leaf_at(s, k, card, ro, rd, h) + 2).to_bits()
    } else {
        p.n1.w.to_bits()
    };
    face & LEAF_FACE_BITS
}

/// Three floats of `tables` from `i`.
fn table_vec3(s: &Scene, i: u32) -> Vec3 {
    Vec3::new(at(s.tables, i), at(s.tables, i + 1), at(s.tables, i + 2))
}

/// A leaf's reflectance and transmittance (the renderer's `Leaf::color`): its healthy ones,
/// or, through the seasons (its block `a` in `tables`, `b` leaves), its leaf's as far into
/// autumn (its colour between a shaded and a sunlit leaf's by its exposure) or death as its
/// age says.
fn leaf_colours(s: &Scene, mat: &Material, face: u32) -> (Vec3, Vec3) {
    let (green_r, green_t) = (mat.c0.xyz(), mat.c1.xyz());
    if face >= mat.b {
        return (green_r, green_t);
    }
    let age = at(s.tables, mat.a + 18 + 2 * face);
    let exposure = at(s.tables, mat.a + 18 + 2 * face + 1).clamp(0.0, 1.0);
    let autumn_r = table_vec3(s, mat.a) + (table_vec3(s, mat.a + 6) - table_vec3(s, mat.a)) * exposure;
    let autumn_t = table_vec3(s, mat.a + 3) + (table_vec3(s, mat.a + 9) - table_vec3(s, mat.a + 3)) * exposure;
    if age <= 1.0 {
        let t = age.clamp(0.0, 1.0);
        (green_r + (autumn_r - green_r) * t, green_t + (autumn_t - green_t) * t)
    } else {
        let t = (age - 1.0).clamp(0.0, 1.0);
        (autumn_r + (table_vec3(s, mat.a + 12) - autumn_r) * t, autumn_t + (table_vec3(s, mat.a + 15) - autumn_t) * t)
    }
}

/// A number uniform in [0, 1) from the bits of a ray and where it hit (as the renderer's
/// `lod::hash01`): a function of the ray, so a card's leaf is the same for the same ray.
fn ray_hash(ro: Vec3, rd: Vec3, h: Vec4) -> f32 {
    let mut x = pcg(ro.x.to_bits() ^ 0x9e37_79b9);
    x = pcg(x ^ ro.y.to_bits());
    x = pcg(x ^ ro.z.to_bits());
    x = pcg(x ^ rd.x.to_bits());
    x = pcg(x ^ rd.y.to_bits());
    x = pcg(x ^ rd.z.to_bits());
    x = pcg(x ^ h.y.to_bits());
    x = pcg(x ^ h.z.to_bits());
    (x >> 8) as f32 * (1.0 / 16777216.0)
}
/// The sea's record: the planet's radius (0 for the plane y = 0), where its waves displace the
/// surface (the centre's x and z, and how far from it), the waves' greatest height and slope,
/// how many tiles of waves there are and how many of them displace (the rest only tilt the
/// normal), and the choppy map's λ (the renderer's `WaveField::lambda`; 0 for none); then for
/// each tile (`OCEAN_TILE` numbers) its size in metres, its texels a side, where its texels
/// (height, and the slopes along x and z) begin from the record's start, and where its choppy
/// displacement's do (five numbers a texel, the renderer's `WaveTile::chop`; 0 for none).
pub const OCEAN_RADIUS: u32 = 0;
pub const OCEAN_CENTRE: u32 = 1;
pub const OCEAN_DETAIL: u32 = 3;
pub const OCEAN_MAX: u32 = 4;
pub const OCEAN_TILES: u32 = 6;
pub const OCEAN_LAMBDA: u32 = 8;
/// Where the sea's foam's record begins, from the sea's (as bits; 0 for none).
pub const OCEAN_FOAM: u32 = 9;
/// The planet's centre in the render's frame, and |c|² - r² for it, as the air's are
/// (`excess`): filled in by whoever lays the record out (the renderer's `kernels`).
pub const OCEAN_PLANET: u32 = 10;
pub const OCEAN_EXCESS: u32 = 13;
pub const OCEAN_HEADER: u32 = 14;
pub const OCEAN_TILE: u32 = 4;
/// The least Jacobian of the choppy map the slopes are sharpened by (the renderer's
/// `ocean::MIN_JACOBIAN`).
pub const OCEAN_MIN_JACOBIAN: f32 = 0.2;
/// The foam's record (the renderer's `ocean::Foam::export`): its albedo, the wind's direction
/// and speed, the spread of the lace's noise, and how many tiles; then for each tile its
/// texels a side, its size in metres and where its texels (fresh foam, residual foam) begin
/// from the record's start; then the noise's permutation (512 entries); then the texels.
pub const FOAM_WIND: u32 = 3;
pub const FOAM_TILES: u32 = 7;
pub const FOAM_HEADER: u32 = 8;
/// Residual foam's albedo, as a fraction of fresh foam's (the renderer's
/// `ocean::RESIDUAL_FOAM`).
pub const RESIDUAL_FOAM: f32 = 0.7;
/// `Material::kind`.
pub const MAT_DIFFUSE: u32 = 0;
pub const MAT_PLASTIC: u32 = 1;
pub const MAT_DIELECTRIC: u32 = 2;
pub const MAT_CONDUCTOR: u32 = 3;
pub const MAT_EMITTER: u32 = 4;
pub const MAT_METAL: u32 = 5;
pub const MAT_CHECKER: u32 = 6;
/// A material the kernels have no code for: the host shades the vertex (`PATH_HOST`).
pub const MAT_HOST: u32 = 7;
/// The sea's material (the renderer's `ocean::PhysicalOcean`, opaque water): what the water
/// body sends back (`c0`), what bubbles under a breaking crest add to that (`c1`), the
/// ripples' mean square slope (`p.y`), and the planet's radius for the local vertical (`p.x`;
/// 0 for a flat sea). Its foam, if any, is with the sea's record (`OCEAN_FOAM`, `sea_foam`).
pub const MAT_WATER: u32 = 8;
/// No surface's: a vertex in a medium (`MEDIUM_HIT`), which scatters by its phase function.
pub const MAT_MEDIUM: u32 = 9;
/// A ground shaded at its vertices (the renderer's `FlatScene::covers`): its triangles carry
/// their corners' covers' indices (in `v0.w`, `n1.w`, `n2.w`), its block of `tables` is at `a`
/// (`GROUND_*`), its water material is `b` (`NO_MATERIAL` for none). Resolved at each hit to
/// one material (`ground_material`).
pub const MAT_GROUND: u32 = 10;
/// The procedural rock (the renderer's `material::rock`, by `shared::rock`): at the hit, its
/// albedo and its bumped normal, then shaded as diffuse. `a` is where its block is in `tables`
/// (`ROCK_FOOTPRINT`, then its record: `load_rock`).
pub const MAT_ROCK: u32 = 11;
/// A leaf (the renderer's `material::leaf::Leaf`): diffuse on the side light arrives at, its
/// reflectance in `c0`, and out of the other side, its transmittance in `c1`, under a glossy
/// coat of refractive index `p.x` fuzzed by `p.y`; its lights counted by sampling them alone,
/// those behind it from its far side (`LEAF_THROUGH`).
pub const MAT_LEAF: u32 = 12;
/// How far through a leaf its far side is (`leaf::THROUGH`): where its transmitted rays and
/// the shadow rays to lights behind it start.
pub const LEAF_THROUGH: f32 = 0.001;
/// A rock's block begins with the camera's place (in the frame about the origin) and how wide
/// a pixel is a unit away times the square root of the samples a pixel, for its relief's
/// fractal detail to stop at the pixel's size (0 for no filtering).
pub const ROCK_FOOTPRINT: u32 = 4;
/// A rock's record (the renderer's `Rock::export`): its eight colours, 22 numbers, the
/// noise's offset (3) and octaves' rotation (9), its three thresholds, whether it has dark
/// and light grains, how many beds and layers; then the permutation (512), the fractal
/// rotations (144), the beds (3 each) and the layers (4 each).
pub const ROCK_HEADER: u32 = 65;

/// The rock whose block is at `block`, and its footprint (`ROCK_FOOTPRINT`).
pub fn load_rock(tables: &[f32], block: u32) -> (shared::rock::Rock<f32>, Vec4) {
    let footprint = Vec4::new(at(tables, block), at(tables, block + 1), at(tables, block + 2), at(tables, block + 3));
    let b = block + ROCK_FOOTPRINT;
    let n = b + 24;
    let bed_count = at(tables, b + 63) as u32;
    let perm = b + ROCK_HEADER;
    let rock = shared::rock::Rock {
        color: rock_rgb(tables, b), secondary: rock_rgb(tables, b + 3), dark_grain: rock_rgb(tables, b + 6), light_grain: rock_rgb(tables, b + 9),
        strata_color: rock_rgb(tables, b + 12), lichen_color: rock_rgb(tables, b + 15), variety_color: rock_rgb(tables, b + 18),
        varnish_color: rock_rgb(tables, b + 21),
        grain_size: at(tables, n), strata_spacing: at(tables, n + 1), strata_amount: at(tables, n + 2), bump: at(tables, n + 3),
        bump_size: at(tables, n + 4), cracks: at(tables, n + 5), scale: at(tables, n + 6), weathering: at(tables, n + 7),
        lichen: at(tables, n + 8), wetness: at(tables, n + 9), layer_warp: at(tables, n + 10), variety: at(tables, n + 11),
        varnish: at(tables, n + 12), flutes: at(tables, n + 13), cross_bedding: at(tables, n + 14), pits: at(tables, n + 15),
        pit_size: at(tables, n + 16), fractal: at(tables, n + 17), fractal_size: at(tables, n + 18), fractal_h: at(tables, n + 19),
        crackle: at(tables, n + 20), crackle_size: at(tables, n + 21),
        offset: rock_rgb(tables, n + 22),
        rotation: [at(tables, n + 25), at(tables, n + 26), at(tables, n + 27), at(tables, n + 28), at(tables, n + 29),
                   at(tables, n + 30), at(tables, n + 31), at(tables, n + 32), at(tables, n + 33)],
        dark_threshold: at(tables, n + 34), light_threshold: at(tables, n + 35), lichen_threshold: at(tables, n + 36),
        dark_grains: at(tables, n + 37) > 0.5, light_grains: at(tables, n + 38) > 0.5,
        perm, rotations: perm + 512, beds: perm + 656, bed_count,
        layers: perm + 656 + 3 * bed_count, layer_count: at(tables, b + 64) as u32,
    };
    (rock, footprint)
}

/// Three numbers at `i` in `tables`, as `shared::rock` takes a colour or a point.
fn rock_rgb(tables: &[f32], i: u32) -> (f32, f32, f32) {
    (at(tables, i), at(tables, i + 1), at(tables, i + 2))
}

/// A rock at `point` (in the frame about the origin), seen along `rd` with shading normal `ns`:
/// its albedo, its bumped normal facing the ray, as the renderer's `Rock::scatter` finds them,
/// and its wetness.
pub fn rock_at(s: &Scene, block: u32, point: Vec3, rd: Vec3, ns: Vec3) -> (Vec3, Vec3, f32) {
    let (rock, footprint) = load_rock(s.tables, block);
    let facing = if ns.dot(rd) > 0.0 { -ns } else { ns };
    let width = (point - footprint.xyz()).length() * footprint.w / rd.normalize().dot(facing).abs().max(0.2);
    let p = world(s, point);
    let (p, facing3) = ((p.x, p.y, p.z), (facing.x, facing.y, facing.z));
    let t = FloatTables(s.tables);
    let n = rock.bumped_normal(&t, p, facing3, width);
    let c = rock.albedo_after(&t, p, n, rock.albedo_before(&t, p));
    (Vec3::new(c.0, c.1, c.2), Vec3::new(n.0, n.1, n.2), rock.wetness)
}
pub const NO_MATERIAL: u32 = u32::MAX;
/// A ground's block: snow's albedo settled and firn (3 each), ice's white and blue (3 each),
/// ice's refractive index, its roughness white and blue, where the covers are (bits) and bare
/// ground's diffuse roughness.
pub const GROUND_SNOW: u32 = 0;
pub const GROUND_ICE: u32 = 6;
pub const GROUND_ICE_INDEX: u32 = 12;
pub const GROUND_ICE_ROUGHNESS: u32 = 13;
pub const GROUND_COVERS: u32 = 15;
/// How rough bare ground's diffuse surface is (Oren and Nayar's σ, radians: the renderer's
/// `GROUND_ROUGHNESS`), after where the covers are.
pub const GROUND_DIFFUSE_SIGMA: u32 = 16;
/// A vertex's cover: the bare ground's albedo (3), refractive index, roughness and coated share;
/// the shares of snow, the snow's age, of ice, the ice's blueness, and of water; and how the
/// bare ground's relief tilts the normal (3, `COVER_TILT`: the renderer's `Covered::tilt`).
pub const COVER_SIZE: u32 = 14;
/// Marks a triangle's first corner's cover (`v0.w`) as of a coarse bake (the flattening's
/// `bake_seen`: what no camera ray met, or too large on the screen), which serves paths after a
/// diffuse or glossy bounce only; a sharp path (`PATH_SPECULAR`: from the camera, or through
/// glass or water) that meets one leaves it to the host, which shades it at the hit.
pub const COVER_COARSE: u32 = 1 << 31;
pub const COVER_TILT: u32 = 11;
/// Water's refractive index.
pub const WATER_INDEX: f32 = 1.333;
/// Hits nearer than this are not hazed (as the renderer's `AERIAL_PERSPECTIVE_FROM`).
pub const AERIAL_FROM: f32 = 100.0;
/// No record (`Params::air`), table (`AIR_TABLES`) or moon.
pub const NO_AIR: u32 = 0xffff_ffff;
/// A record of the air in `tables` (`gpu::air_record`, after `skysphere::AirExport`): these
/// offsets within it. The earth's centre; its radius and the atmosphere's; |c|² - r² for each,
/// found in f64 (`excess`); the sun's direction; the Rayleigh and Mie scale heights; the
/// brightness; the Rayleigh coefficients; Mie's coefficient and anisotropy; ozone's; the
/// altitudes of the sky-view tables; then the tables' offsets (as bits), `NO_AIR` if absent.
pub const AIR_CENTRE: u32 = 0;
pub const AIR_RADII: u32 = 3;
pub const AIR_EXCESS: u32 = 5;
pub const AIR_SUN: u32 = 7;
pub const AIR_HEIGHTS: u32 = 10;
pub const AIR_BRIGHTNESS: u32 = 12;
pub const AIR_RAYLEIGH: u32 = 13;
pub const AIR_MIE: u32 = 16;
pub const AIR_OZONE: u32 = 18;
pub const AIR_LUT_ALTITUDES: u32 = 21;
/// The sun's depth table, multiple scattering's, the sky-view tables, the moon's record.
pub const AIR_TABLES: u32 = 29;
/// The aerosol's scattering and extinction per channel (`skysphere::AirExport::mie`).
pub const AIR_MIE_RGB: u32 = 33;
pub const AIR_MIE_EXTINCTION: u32 = 36;
pub const AIR_HEADER: u32 = 39;
/// As `skysphere`'s: the steps of a view ray, the tables' sizes, and the sky's calibration.
pub const SKY_STEPS: u32 = 32;
pub const SUN_TABLE_ALTITUDES: u32 = 64;
pub const SUN_TABLE_ANGLES: u32 = 256;
pub const MS_ALTITUDES: u32 = 32;
pub const MS_SUN_ANGLES: u32 = 32;
pub const LUT_SLICES: u32 = 8;
pub const LUT_WIDTH: u32 = 256;
pub const LUT_HEIGHT: u32 = 128;
pub const SKY_CALIBRATION: f32 = 0.38317;
/// A record of space in `tables` (`gpu::space_record`, after `procedural::space::Space`):
/// the galactic frame (centre, pole, east), brightness, threshold, the noise's rotation between
/// octaves (rows), then offsets and counts (as bits): the noise's permutation table, the
/// stars', the Milky Way's, the nebulae's and how many, the galaxies' and how many; `NO_AIR`
/// for those absent.
pub const SPACE_FRAME: u32 = 0;
pub const SPACE_BRIGHTNESS: u32 = 9;
pub const SPACE_THRESHOLD: u32 = 10;
pub const SPACE_ROTATION: u32 = 11;
pub const SPACE_TABLES: u32 = 20;
pub const SPACE_HEADER: u32 = 27;
/// The stars' record: σ, cells across a face, then offsets (as bits) of where each cell's stars
/// start (6 n² + 1 of them), the stars (direction, flux times colour) and each cell's total flux.
pub const STARS_HEADER: u32 = 5;
/// `MilkyWay::export`'s order: brightness, dust, disc colour, bulge colour, noise offsets.
pub const MILKY_SIZE: u32 = 14;
/// `Nebula::export`'s and `Galaxy::export`'s sizes.
pub const NEBULA_SIZE: u32 = 18;
pub const GALAXY_SIZE: u32 = 29;
/// As the renderer's `ggx::MIN_ALPHA`, `functions::POINT_SUN` and `light`'s limb darkening.
pub const MIN_ALPHA: f32 = 1e-3;
pub const POINT_SUN: f32 = 1e-3;
pub const LIMB_DARKENING: f32 = 0.6;
/// The BVH traversal's stack: one entry for each level of interior nodes, at most (the
/// farther child, while the nearer is descended into). The host refuses trees deeper than
/// this (`Buffers::build`); a binary tree built by the surface area heuristic over a million
/// triangles is about 40 levels deep.
pub const STACK: usize = 64;
const PI: f32 = core::f32::consts::PI;
const INF: f32 = 3.0e38;
const NONE: u32 = 0xffff_ffff;

/// The scene's buffers.
pub struct Scene<'a> {
    pub params: &'a Params,
    /// The primitives, packed (`pack_prims`): what a ray is tested against first, three
    /// vectors each, then what shading needs of them, five each.
    pub prims: &'a [Vec4],
    pub nodes: &'a [Node],
    pub materials: &'a [Material],
    pub lights: &'a [Light],
    pub tables: &'a [f32],
    /// The bounded primitives as the hardware traces them (`ray_query`).
    #[cfg(all(target_arch = "spirv", feature = "ray_query"))]
    pub acs: &'a spirv_std::ray_tracing::AccelerationStructure,
    /// On the CPU, the shapes the kernels have no test for (`PRIM_HOST`), for shadow rays.
    #[cfg(not(target_arch = "spirv"))]
    pub host: Option<&'a dyn HostShapes>,
    /// On the CPU, the tree four children to a node (`widen`), which the traversal takes in
    /// place of `nodes` where it is given; empty, it takes `nodes`.
    #[cfg(not(target_arch = "spirv"))]
    pub wide: &'a [Wide],
    /// Each binary node's wide node (`widen`), for instances' roots.
    #[cfg(not(target_arch = "spirv"))]
    pub wide_index: &'a [u32],
    /// Whether the scene has tori, cones or curves (`PRIM_TORUS`, `PRIM_CONE`, `PRIM_CURVE`): on
    /// the GPU a pipeline-overridable constant (`ANALYTIC_SHAPES`, set as the pipeline is made),
    /// so a scene without them has kernels without their code, which slowed every path through
    /// a kernel whether it ran or not (plan.md section 27). On the CPU, true.
    pub analytic: bool,
}

/// The host's shapes (`PRIM_HOST`), as a shadow ray asks after them: whether any lies along
/// the ray from `ro` in unit direction `rd` before `tmax`. A call to the host from the midst
/// of a kernel, so the CPU's alone; a device that can't make it refuses such scenes.
#[cfg(not(target_arch = "spirv"))]
pub trait HostShapes: Sync {
    /// The fraction of light in each channel that gets past the host's shapes from `ro` along
    /// `rd` as far as `tmax`: 0 or 1 for a solid shape, between for those light passes in
    /// part (media, transparent water), perhaps a random estimate of it.
    fn transmittance(&self, ro: Vec3, rd: Vec3, tmax: f32) -> Vec3;
    /// The light emitted from `y` on primitive `prim` (normal `n`, its geometric) towards
    /// `towards`, where its material is the host's (`MAT_HOST`, a textured light).
    fn emitted(&self, prim: u32, y: Vec3, n: Vec3, towards: Vec3) -> Vec3;
    /// A point `y` of the light that is the host's shape `prim` (after the primitives and the
    /// planes), seen from `org`, its normal, and its density per solid angle; from three
    /// numbers in [0, 1). A density of 0 for none.
    fn sample_light(&self, prim: u32, org: Vec3, u: [f32; 3]) -> (Vec3, Vec3, f32);
}

/// How much work traversal does, counted on the CPU build only (the shader has nowhere to
/// keep it): box tests and primitive tests since `stats::take` was last called on this thread.
/// They are the same on the GPU, which runs this code; `gpu::tests::measure_traversal` reports
/// them per ray.
///
/// Behind the `stats` feature, which the renderer's tests turn on: a render on the CPU runs
/// this code too, and a counter in thread-local storage at every box was a tenth of its
/// traversal.
#[cfg(all(not(target_arch = "spirv"), feature = "stats"))]
pub mod stats {
    use std::cell::Cell;
    thread_local! {
        pub static BOXES: Cell<u64> = const { Cell::new(0) };
        pub static PRIMS: Cell<u64> = const { Cell::new(0) };
        /// Nanoseconds spent in `trace`, while `TIMED` is on (two clock readings a ray).
        pub static TRACE_NS: Cell<u64> = const { Cell::new(0) };
        pub static TIMED: Cell<bool> = const { Cell::new(false) };
    }
    /// Time traversal from here on (or stop), on this thread; `trace_seconds` reads it.
    pub fn time_traversal(on: bool) {
        TIMED.with(|t| t.set(on));
        TRACE_NS.with(|c| c.set(0));
    }
    pub fn trace_seconds() -> f64 {
        TRACE_NS.with(|c| c.get()) as f64 * 1e-9
    }
    /// (box tests, primitive tests) since the last call, on this thread.
    pub fn take() -> (u64, u64) {
        (BOXES.with(|c| c.replace(0)), PRIMS.with(|c| c.replace(0)))
    }
}

#[inline(always)]
fn count_box() {
    #[cfg(all(not(target_arch = "spirv"), feature = "stats"))]
    stats::BOXES.with(|c| c.set(c.get() + 1));
}

#[inline(always)]
fn count_prim() {
    #[cfg(all(not(target_arch = "spirv"), feature = "stats"))]
    stats::PRIMS.with(|c| c.set(c.get() + 1));
}

/// `slice[i]` without the bounds check: the host sizes every buffer for the indices it writes
/// into the others (a checked index costs a branch to a panic each time, a third of the
/// shader's time on lavapipe).
#[inline(always)]
fn at<T: Copy>(slice: &[T], i: u32) -> T {
    unsafe { *slice.get_unchecked(i as usize) }
}

// ---- Random numbers: a counter-based hash (PCG), per pixel, pass and dimension. ----

pub fn pcg(v: u32) -> u32 {
    let state = v.wrapping_mul(747796405).wrapping_add(2891336453);
    let word = ((state >> ((state >> 28) + 4)) ^ state).wrapping_mul(277803737);
    (word >> 22) ^ word
}

/// The random number state for pixel `index` in pass `pass`.
pub fn path_seed(index: u32, pass: u32, seed: u32) -> u32 {
    pcg(index ^ pcg(pass.wrapping_mul(0x9e3779b9) ^ seed))
}

fn rand(state: &mut u32) -> f32 {
    *state = pcg(*state);
    (*state >> 8) as f32 * (1.0 / 16777216.0)
}

// ---- Sobol' points for a vertex's sampling decisions (the renderer's `sobol`: its
// documentation has the sources). A path's other numbers stay the hash's. ----

/// The bits of an index.
pub const SOBOL_BITS: usize = 32;

/// Direction numbers v_1 to v_32 of the first four dimensions, a dimension a component: the
/// first's 2^-k; then, by Joe and Kuo's degree s, polynomial a and initial values m,
/// (1, 0, [1]), (2, 1, [1, 3]) and (3, 1, [1, 3, 1]). Laid out in `tables` by the host
/// (`Params::media.w`, four a bit, as bits): a constant array indexed in a loop is copied
/// into each call's local memory by the WGSL's translators, 512 bytes a decision, which made
/// a path's shading half as slow again on the GPU.
pub const fn sobol_directions() -> [[u32; 4]; SOBOL_BITS] {
    let mut v = [[0u32; 4]; SOBOL_BITS];
    v[0] = [0x8000_0000, 0x8000_0000, 0x8000_0000, 0x8000_0000];
    v[1] = [0x4000_0000, 0xc000_0000, 0xc000_0000, 0xc000_0000];
    v[2] = [0x2000_0000, 0xa000_0000, 0x6000_0000, 0x2000_0000];
    let mut k = 3;
    while k < SOBOL_BITS {
        v[k] = [
            v[k - 1][0] >> 1,
            v[k - 1][1] ^ (v[k - 1][1] >> 1),
            v[k - 2][2] ^ (v[k - 2][2] >> 2) ^ v[k - 1][2],
            v[k - 3][3] ^ (v[k - 3][3] >> 3) ^ v[k - 2][3],
        ];
        k += 1;
    }
    v
}

/// The `index`-th Sobol' point's first four coordinates, unscrambled: the XOR of each
/// dimension's direction numbers for the set bits of `index`, as the renderer's
/// `sobol::sobol` (whose tables are these by the byte).
pub fn sobol4(tables: &[f32], directions: u32, index: u32) -> UVec4 {
    let mut x = UVec4::ZERO;
    // On a CPU, only the set bits, lowest first: the same XOR, without a branch on each of 32
    // bits that, the index being scrambled, a CPU mispredicts half the time.
    #[cfg(not(target_arch = "spirv"))]
    {
        let mut bits = index;
        while bits != 0 {
            let v = directions + 4 * bits.trailing_zeros();
            x ^= UVec4::new(at(tables, v).to_bits(), at(tables, v + 1).to_bits(), at(tables, v + 2).to_bits(), at(tables, v + 3).to_bits());
            bits &= bits - 1;
        }
        #[allow(clippy::needless_return)]
        return x;
    }
    #[allow(unreachable_code)]
    let mut k = 0;
    while k < SOBOL_BITS as u32 {
        if (index >> k) & 1 != 0 {
            let v = directions + 4 * k;
            x ^= UVec4::new(at(tables, v).to_bits(), at(tables, v + 1).to_bits(), at(tables, v + 2).to_bits(), at(tables, v + 3).to_bits());
        }
        k += 1;
    }
    x
}

/// Nested uniform scrambling of `x` by `seed` (the renderer's `sobol::owen_scramble`).
pub fn owen_scramble(x: u32, seed: u32) -> u32 {
    owen_hash(x.reverse_bits(), seed).reverse_bits()
}

/// `owen_scramble` in reversed bits: the Laine-Karras hash, in which each bit depends only on
/// those below it.
#[inline(always)]
fn owen_hash(mut v: u32, seed: u32) -> u32 {
    v ^= v.wrapping_mul(0x3d20adea);
    v = v.wrapping_add(seed);
    v = v.wrapping_mul((seed >> 16) | 1);
    v ^= v.wrapping_mul(0x05526c56);
    v ^= v.wrapping_mul(0x53a22864);
    v
}

/// Point `sample` of the four-dimensional Sobol' sequence (directions at `directions` in
/// `tables`), its index and each coordinate Owen-scrambled by seeds from `h`, as bits.
pub fn scrambled_point(tables: &[f32], directions: u32, sample: u32, h: u32) -> UVec4 {
    // On a CPU, which has no instruction to reverse bits (a dozen each, ten a point), the same
    // in reversed bits throughout: the index's scramble left reversed and its bits taken from
    // the top, the directions XORed reversed (`SOBOL_REVERSED`, not the tables'), so each
    // coordinate is reversed only at the end. The same bits as below.
    #[cfg(not(target_arch = "spirv"))]
    {
        let _ = (tables, directions);
        let mut bits = owen_hash(sample.reverse_bits(), h);
        let mut x = [0u32; 4];
        while bits != 0 {
            let k = bits.leading_zeros();
            let v = SOBOL_REVERSED[k as usize];
            x = [x[0] ^ v[0], x[1] ^ v[1], x[2] ^ v[2], x[3] ^ v[3]];
            bits &= !(0x8000_0000 >> k);
        }
        let x = [
            owen_hash(x[0], pcg(h ^ 1)),
            owen_hash(x[1], pcg(h ^ 2)),
            owen_hash(x[2], pcg(h ^ 3)),
            owen_hash(x[3], pcg(h ^ 4)),
        ];
        #[allow(clippy::needless_return)]
        return UVec4::new(x[0].reverse_bits(), x[1].reverse_bits(), x[2].reverse_bits(), x[3].reverse_bits());
    }
    #[allow(unreachable_code)]
    let x = sobol4(tables, directions, owen_scramble(sample, h));
    UVec4::new(owen_scramble(x.x, pcg(h ^ 1)), owen_scramble(x.y, pcg(h ^ 2)), owen_scramble(x.z, pcg(h ^ 3)), owen_scramble(x.w, pcg(h ^ 4)))
}

/// The direction numbers bit-reversed, for `scrambled_point` on a CPU.
#[cfg(not(target_arch = "spirv"))]
const SOBOL_REVERSED: [[u32; 4]; SOBOL_BITS] = {
    let v = sobol_directions();
    let mut r = [[0u32; 4]; SOBOL_BITS];
    let mut k = 0;
    while k < SOBOL_BITS {
        r[k] = [v[k][0].reverse_bits(), v[k][1].reverse_bits(), v[k][2].reverse_bits(), v[k][3].reverse_bits()];
        k += 1;
    }
    r
};

/// Vertices of a path whose decisions draw Sobol' points; deeper ones the hash's numbers, as
/// the renderer's samples do beyond `sobol::DIMENSIONS`: there stratification gains little.
pub const SOBOL_DEPTH: u32 = 6;
/// A vertex's groups of four dimensions: the next direction (and which lobe), a point on an
/// area light (and which light), and a direction to the sky with a point of the sun's disc.
pub const SOBOL_SCATTER: u32 = 0;
pub const SOBOL_LIGHT: u32 = 1;
pub const SOBOL_SKY: u32 = 2;

/// Four numbers in [0, 1) for a decision (`SOBOL_*`) at a path's vertex `depth`: for sample
/// `sample` of a pixel, point `sample` of a four-dimensional Sobol' sequence, Owen-scrambled
/// and shuffled by a seed of the pixel's and the decision's (Burley's padding, as the
/// renderer's `sobol::sample`), so a pixel's samples are stratified in each decision and
/// decisions are independent of each other. Deep in a path, the hash's numbers.
pub fn decide(s: &Scene, pixel: u32, sample: u32, depth: u32, which: u32, rng: &mut u32) -> Vec4 {
    if depth >= SOBOL_DEPTH {
        return Vec4::new(rand(rng), rand(rng), rand(rng), rand(rng));
    }
    let h = pcg(pcg(pixel ^ s.params.seed.x.wrapping_mul(0x9e3779b9)) ^ (depth * 3 + which + 1).wrapping_mul(0x85eb_ca6b));
    let scrambled = scrambled_point(s.tables, s.params.media.w, sample, h);
    Vec4::new((scrambled.x >> 8) as f32, (scrambled.y >> 8) as f32, (scrambled.z >> 8) as f32, (scrambled.w >> 8) as f32) * (1.0 / 16777216.0)
}

fn fract(x: f32) -> f32 {
    x - x.floor()
}

// ---- Geometry. ----

#[derive(Copy, Clone)]
struct Hit {
    t: f32,
    prim: u32,
}

/// A primitive's first vector, as the tests below name it.
struct TestRecord {
    v0: Vec4,
}

/// Vectors a primitive has in each part of the packed buffer: for the intersection test (a
/// triangle's first vertex and two edges, a sphere's centre and radius, a plane's height;
/// the kind in the second's w), and for shading (the other two vertices, with the material
/// and emitter + 1 in their w; three vertex normals, the first's w saying whether to use them).
pub const PRIM_TEST: u32 = 3;
pub const PRIM_SHADING: u32 = 5;
/// Indices are kept as floats there, exact up to this.
pub const MAX_PACKED_INDEX: u32 = 1 << 24;

/// A primitive whole again, from both parts: for shading, where the test's saving doesn't
/// matter and the original vertices do (an edge added back to a vertex isn't the vertex).
fn whole_prim(s: &Scene, i: u32) -> Prim {
    // (Every primitive: the bounded, the planes and shapes, then the prototypes' triangles.)
    let count = s.params.counts.x + s.params.counts.y + s.params.shadows.y;
    let v0 = at(s.prims, PRIM_TEST * i);
    let kind = at(s.prims, PRIM_TEST * i + 1).w as u32;
    let at_shading = PRIM_TEST * count + PRIM_SHADING * i;
    let v1 = at(s.prims, at_shading);
    let v2 = at(s.prims, at_shading + 1);
    let n0 = at(s.prims, at_shading + 2);
    Prim {
        v0, v1: v1.xyz().extend(0.0), v2: v2.xyz().extend(0.0),
        n0: n0.xyz().extend(0.0), n1: at(s.prims, at_shading + 3), n2: at(s.prims, at_shading + 4),
        info: UVec4::new(kind, v1.w as u32, v2.w as u32, n0.w as u32),
    }
}

/// The buffer the shader reads primitives from: every primitive's test record, then every
/// primitive's shading record (`PRIM_TEST`, `PRIM_SHADING`). Edges are differences of the
/// vertices as the shader's f32, so the test computes what it did from the vertices.
#[cfg(not(target_arch = "spirv"))]
pub fn pack_prims(prims: &[Prim]) -> Vec<Vec4> {
    let mut packed = Vec::with_capacity(prims.len() * (PRIM_TEST + PRIM_SHADING) as usize);
    for p in prims {
        let triangle = p.info.x == PRIM_TRIANGLE;
        let e1 = if triangle { p.v1.xyz() - p.v0.xyz() } else { Vec3::ZERO };
        let e2 = if triangle { p.v2.xyz() - p.v0.xyz() } else { Vec3::ZERO };
        packed.extend([p.v0, e1.extend(p.info.x as f32), e2.extend(0.0)]);
    }
    for p in prims {
        packed.extend([p.v1.xyz().extend(p.info.y as f32), p.v2.xyz().extend(p.info.z as f32), p.n0.xyz().extend(p.info.w as f32), p.n1, p.n2]);
    }
    packed
}

/// (t, b1, b2, 1) for a hit within (tmin, tmax), else zero.
pub fn intersect_prim(s: &Scene, i: u32, ro: Vec3, rd: Vec3, tmin: f32, tmax: f32) -> Vec4 {
    // The test's own record (`PRIM_TEST` vectors), not the whole primitive.
    let v0 = at(s.prims, PRIM_TEST * i);
    let e1 = at(s.prims, PRIM_TEST * i + 1);
    let kind = e1.w as u32;
    if kind == PRIM_TRIANGLE {
        let e2 = at(s.prims, PRIM_TEST * i + 2).xyz();
        let e1 = e1.xyz();
        let p = TestRecord { v0 };
        let pv = rd.cross(e2);
        let det = e1.dot(pv);
        if det.abs() < 1e-12 {
            return Vec4::ZERO;
        }
        let inv = 1.0 / det;
        let sv = ro - p.v0.xyz();
        let b1 = sv.dot(pv) * inv;
        if b1 < 0.0 || b1 > 1.0 {
            return Vec4::ZERO;
        }
        let q = sv.cross(e1);
        let b2 = rd.dot(q) * inv;
        if b2 < 0.0 || b1 + b2 > 1.0 {
            return Vec4::ZERO;
        }
        let t = e2.dot(q) * inv;
        if t <= tmin || t >= tmax {
            return Vec4::ZERO;
        }
        Vec4::new(t, b1, b2, 1.0)
    } else if kind == PRIM_SPHERE {
        let p = TestRecord { v0 };
        let oc = ro - p.v0.xyz();
        let b = oc.dot(rd);
        // A ray from outside going away from the centre misses, decided without the roots: a
        // shadow ray leaving a sphere otherwise re-hits it where sqrt is a few ULP out
        // (WebGPU allows that; SwiftShader's is), darkening every sphere.
        if b > 0.0 && oc.dot(oc) > p.v0.w * p.v0.w {
            return Vec4::ZERO;
        }
        // pbrt's discriminant, r² - |oc - b rd|², keeps a small, distant sphere's precision.
        let perp = oc - rd * b;
        let disc = p.v0.w * p.v0.w - perp.dot(perp);
        if disc < 0.0 {
            return Vec4::ZERO;
        }
        let sq = disc.sqrt();
        let mut t = -b - sq;
        if t <= tmin || t >= tmax {
            t = -b + sq;
        }
        if t <= tmin || t >= tmax {
            return Vec4::ZERO;
        }
        Vec4::new(t, 0.0, 0.0, 1.0)
    } else if kind == PRIM_PLANE {
        if rd.y.abs() < 1e-12 {
            return Vec4::ZERO;
        }
        let t = (v0.x - ro.y) / rd.y;
        if t <= tmin || t >= tmax {
            return Vec4::ZERO;
        }
        Vec4::new(t, 0.0, 0.0, 1.0)
    } else if kind == PRIM_OCEAN {
        // The sea, from where the ray's range begins (as `Geometry::intersects_beyond`).
        let t = tmin + ocean_hit(s, ro + rd * tmin, rd);
        if t <= tmin || t >= tmax {
            return Vec4::ZERO;
        }
        Vec4::new(t, 0.0, 0.0, 1.0)
    } else if s.analytic && kind == PRIM_TORUS {
        torus_hit(s, v0.x.to_bits(), ro, rd, tmin, tmax)
    } else if s.analytic && kind == PRIM_CONE {
        cone_hit(s, v0.x.to_bits(), ro, rd, tmin, tmax)
    } else if s.analytic && kind == PRIM_CURVE {
        curve_hit(s, v0.x.to_bits(), ro, rd, tmin, tmax)
    } else {
        // A shape the host intersects (`PRIM_HOST`): never by this.
        Vec4::ZERO
    }
}

/// Shape `k`'s map into its space, and its own numbers.
fn shape_record(s: &Scene, k: u32) -> (Vec4, Vec4, Vec4, Vec4) {
    let at_record = s.params.shadows.w + k * SHAPE_SIZE;
    (table_vec4(s.tables, at_record), table_vec4(s.tables, at_record + 4), table_vec4(s.tables, at_record + 8), table_vec4(s.tables, at_record + 12))
}

/// Torus `k`'s map into its space, and its minor radius.
fn torus_record(s: &Scene, k: u32) -> (Vec4, Vec4, Vec4, f32) {
    let (r0, r1, r2, own) = shape_record(s, k);
    (r0, r1, r2, own.x)
}

/// The nearer of a cone's crossings so far, (t, what), and one at `t` on `what`, if that is
/// within (`from`, `to`) and isn't the surface the ray starts on heading out of it (within
/// `eps` of its start, going the way `outward` points).
fn nearer_crossing(best: Vec2, t: f32, what: f32, outward: Vec3, d: Vec3, from: f32, to: f32, eps: f32) -> Vec2 {
    if t > from && t < to && t < best.x && !(t < eps && outward.dot(d) > 0.0) {
        Vec2::new(t, what)
    } else {
        best
    }
}

/// Out of the side of a cone of radii `base` and `cap` at `q` (in its space).
fn cone_outward(q: Vec3, base: f32, cap: f32) -> Vec3 {
    let around = Vec2::new(q.x, q.z);
    let out = if around.length() > 0.0 { around.normalize() } else { Vec2::new(1.0, 0.0) };
    Vec3::new(out.x, base - cap, out.y)
}

/// Where a ray meets cone `k` (`PRIM_CONE`), within (tmin, tmax), as `intersect_prim` gives
/// it, with what it hit in `y`: in its space, by the side's quadratic and the end discs, as the
/// renderer's `cone::Cone` does in f64. From where the ray enters its box, so that the
/// quadratic's terms are of the cone's own size, which f32 holds well, however far off the ray
/// began; the roots by the stable form (Press et al., Numerical Recipes, section 5.6). A ray
/// starting on it heading out counts no hit there (within 1e-5 of the height of its start).
fn cone_hit(s: &Scene, k: u32, ro: Vec3, rd: Vec3, tmin: f32, tmax: f32) -> Vec4 {
    let (r0, r1, r2, own) = shape_record(s, k);
    let (base, cap, open) = (own.x, own.y, own.z > 0.5);
    let o = ro.extend(1.0);
    let lo = Vec3::new(r0.dot(o), r1.dot(o), r2.dot(o));
    let ld = Vec3::new(r0.xyz().dot(rd), r1.xyz().dot(rd), r2.xyz().dot(rd));
    let scale = ld.length();
    if scale <= 0.0 {
        return Vec4::ZERO;
    }
    let d = ld / scale;
    let reach = base.max(cap);
    let inv = Vec3::ONE / d;
    let t1 = (Vec3::new(-reach, 0.0, -reach) - lo) * inv;
    let t2 = (Vec3::new(reach, 1.0, reach) - lo) * inv;
    let (n0, f0) = slab(t1.x, t2.x, -INF, INF);
    let (n1, f1) = slab(t1.y, t2.y, n0, f0);
    let (near, far) = slab(t1.z, t2.z, n1, f1);
    // (A ray along a face of the box has none to find: NaN fails the comparison.)
    let start = near.max(tmin * scale);
    let end = far.min(tmax * scale);
    #[allow(clippy::neg_cmp_op_on_partial_ord)]
    if !(start <= end) {
        return Vec4::ZERO;
    }
    // Distances from the box's entry (or the ray's start, within the box): `t` here.
    let p = lo + d * start;
    let eps = 1e-5;
    // Past the ray's start, by as much as the box's entry is short of it.
    let from = tmin * scale - start;
    let to = end - start + eps;
    let k_slope = cap - base;
    let rho0 = base + k_slope * p.y;
    let (op, dp) = (Vec2::new(p.x, p.z), Vec2::new(d.x, d.z));
    let a = dp.dot(dp) - k_slope * k_slope * d.y * d.y;
    let b = 2.0 * (dp.dot(op) - k_slope * d.y * rho0);
    let c = op.dot(op) - rho0 * rho0;
    let mut best = Vec2::new(INF, CONE_SIDE);
    let (mut ta, mut tb) = (INF, INF);
    if a.abs() > 1e-12 {
        let disc = b * b - 4.0 * a * c;
        if disc >= 0.0 {
            let q = -0.5 * (b + if b < 0.0 { -disc.sqrt() } else { disc.sqrt() });
            ta = q / a;
            tb = if q != 0.0 { c / q } else { ta };
        }
    } else if b != 0.0 {
        ta = -c / b;
    }
    let mut root = 0;
    while root < 2 {
        let t = if root == 0 { ta } else { tb };
        let q = p + d * t;
        if t < INF && q.y >= 0.0 && q.y <= 1.0 && base + k_slope * q.y >= 0.0 {
            best = nearer_crossing(best, t, CONE_SIDE, cone_outward(q, base, cap), d, from, to, eps);
        }
        root += 1;
    }
    if !open && d.y != 0.0 {
        let mut end_disc = 0;
        while end_disc < 2 {
            let (y, radius, what, out) = if end_disc == 0 { (0.0, base, CONE_BASE, -1.0) } else { (1.0, cap, CONE_CAP, 1.0) };
            let t = (y - p.y) / d.y;
            let q = op + dp * t;
            if q.dot(q) <= radius * radius {
                best = nearer_crossing(best, t, what, Vec3::new(0.0, out, 0.0), d, from, to, eps);
            }
            end_disc += 1;
        }
    }
    if best.x < INF {
        Vec4::new((start + best.x) / scale, best.y, 0.0, 1.0)
    } else {
        Vec4::ZERO
    }
}

/// The point of the cubic Bézier curve `c` at `u`, and its derivative there (the renderer's
/// `curve::evaluate`).
fn bezier(c0: Vec3, c1: Vec3, c2: Vec3, c3: Vec3, u: f32) -> (Vec3, Vec3) {
    let (a0, a1, a2) = (c0.lerp(c1, u), c1.lerp(c2, u), c2.lerp(c3, u));
    let (b0, b1) = (a0.lerp(a1, u), a1.lerp(a2, u));
    let d = b1 - b0;
    let deriv = if d.dot(d) > 0.0 { d * 3.0 } else { c3 - c0 };
    (b0.lerp(b1, u), deriv)
}

/// The blossom of the curve `c` at (`u0`, `u1`, `u2`) (`curve::blossom`): a control point of
/// one of its parts.
fn blossom(c0: Vec3, c1: Vec3, c2: Vec3, c3: Vec3, u0: f32, u1: f32, u2: f32) -> Vec3 {
    let (a0, a1, a2) = (c0.lerp(c1, u0), c1.lerp(c2, u0), c2.lerp(c3, u0));
    let (b0, b1) = (a0.lerp(a1, u1), a1.lerp(a2, u1));
    b0.lerp(b1, u2)
}

/// Spherical interpolation between unit vectors (`curve::slerp`).
fn slerp(a: Vec3, b: Vec3, t: f32) -> Vec3 {
    let angle = a.dot(b).clamp(-1.0, 1.0).acos();
    if angle < 1e-6 {
        return a;
    }
    ((a * ((1.0 - t) * angle).sin() + b * (t * angle).sin()) / angle.sin()).normalize()
}

/// The largest of a vector's coordinates' sizes.
fn max_abs(v: Vec3) -> f32 {
    v.x.abs().max(v.y.abs()).max(v.z.abs())
}

/// Where a ray meets curve segment `k` (`PRIM_CURVE`), within (tmin, tmax), with u along the
/// curve and v across it in the hit's `y` and `z`: as the renderer's `curve::segment_hit` finds
/// it, in the ray's frame, split as often as its control polygon bends, then tested as a line
/// of its width. Its recursion is a stack of parts, each a range of the segment's own u whose
/// control points are found again by blossoming, so the stack holds two numbers a part.
fn curve_hit(s: &Scene, k: u32, ro: Vec3, rd: Vec3, tmin: f32, tmax: f32) -> Vec4 {
    let record = s.params.cards.z + k * CURVE_SIZE;
    let (p0, p1, p2, p3) = (table_vec3(s, record), table_vec3(s, record + 3), table_vec3(s, record + 6), table_vec3(s, record + 9));
    let ends = table_vec4(s.tables, record + 12);
    let (eps, kind) = (at(s.tables, record + 16), at(s.tables, record + 17));
    let (n0, n1) = (table_vec3(s, record + 20), table_vec3(s, record + 24));
    let scale = rd.length();
    if scale <= 0.0 {
        return Vec4::ZERO;
    }
    let z = rd / scale;
    // An x axis across the curve keeps its bounds in the frame tight.
    let across = z.cross(p3 - p0);
    let (x, y) = if across.dot(across) > 1e-30 {
        let x = across.normalize();
        (x, z.cross(x))
    } else {
        basis(z)
    };
    let to_ray = |p: Vec3| Vec3::new((p - ro).dot(x), (p - ro).dot(y), (p - ro).dot(z));
    let (c0, c1, c2, c3) = (to_ray(p0), to_ray(p1), to_ray(p2), to_ray(p3));
    let l0 = max_abs(c0 - c1 * 2.0 + c2).max(max_abs(c1 - c2 * 2.0 + c3));
    let mut depth = 0;
    if l0 > 0.0 && eps > 0.0 {
        let r0 = ((core::f32::consts::SQRT_2 * 6.0 * l0 / (8.0 * eps)).log2().floor() as i32) / 2;
        depth = r0.clamp(0, CURVE_DEPTH as i32) as u32;
    }
    let (min, max) = (tmin * scale, tmax * scale);
    let (u_start, u_end) = (ends.z, ends.w);
    let mut best = Vec3::new(INF, 0.0, 0.0);
    let mut from = [0f32; CURVE_DEPTH as usize + 1];
    let mut to = [0f32; CURVE_DEPTH as usize + 1];
    let mut deep = [0u32; CURVE_DEPTH as usize + 1];
    from[0] = 0.0;
    to[0] = 1.0;
    deep[0] = depth;
    let mut sp = 1usize;
    while sp > 0 {
        sp -= 1;
        let (a, b, d) = (from[sp], to[sp], deep[sp]);
        let (q0, q1, q2, q3) = (blossom(c0, c1, c2, c3, a, a, a), blossom(c0, c1, c2, c3, a, a, b), blossom(c0, c1, c2, c3, a, b, b), blossom(c0, c1, c2, c3, b, b, b));
        let (ga, gb) = (u_start + (u_end - u_start) * a, u_start + (u_end - u_start) * b);
        let half = 0.5 * (ends.x * (1.0 - ga) + ends.y * ga).max(ends.x * (1.0 - gb) + ends.y * gb);
        let limit = best.x.min(max);
        let lo = q0.min(q1).min(q2.min(q3));
        let hi = q0.max(q1).max(q2.max(q3));
        if hi.x + half < 0.0 || lo.x - half > 0.0 || hi.y + half < 0.0 || lo.y - half > 0.0 || hi.z + half < min || lo.z - half > limit {
            continue;
        }
        if d > 0 {
            // The second half beneath the first, which is tried first.
            let m = 0.5 * (a + b);
            from[sp] = m;
            to[sp] = b;
            deep[sp] = d - 1;
            from[sp + 1] = a;
            to[sp + 1] = m;
            deep[sp + 1] = d - 1;
            sp += 2;
            continue;
        }
        // The ray must pass between the planes perpendicular to the part at its ends.
        if (q1.y - q0.y) * -q0.y + q0.x * (q0.x - q1.x) < 0.0 || (q2.y - q3.y) * -q3.y + q3.x * (q3.x - q2.x) < 0.0 {
            continue;
        }
        let dir = Vec2::new(q3.x - q0.x, q3.y - q0.y);
        let denom = dir.dot(dir);
        if denom == 0.0 {
            continue;
        }
        let w = (-Vec2::new(q0.x, q0.y)).dot(dir) / denom;
        let u = (ga + (gb - ga) * w).clamp(ga, gb);
        let mut width = ends.x * (1.0 - u) + ends.y * u;
        if kind == CURVE_RIBBON {
            // Narrower as the ribbon turns edge-on to the ray.
            width *= slerp(n0, n1, u).dot(z).abs();
        }
        let (pc, deriv) = bezier(q0, q1, q2, q3, w.clamp(0.0, 1.0));
        let d2 = pc.x * pc.x + pc.y * pc.y;
        if d2 > width * width * 0.25 || pc.z < min || pc.z > limit {
            continue;
        }
        let dist = d2.sqrt();
        let side = deriv.x * -pc.y + pc.x * deriv.y;
        let v = if side > 0.0 { 0.5 + dist / width.max(1e-30) } else { 0.5 - dist / width.max(1e-30) };
        best = Vec3::new(pc.z, u, v);
    }
    if best.x < INF && best.x > min {
        Vec4::new(best.x / scale, best.y, best.z, 1.0)
    } else {
        Vec4::ZERO
    }
}

/// The normal of curve segment `k` where a ray along `rd` hits it at u and v (the hit's `y` and
/// `z`), facing back along the ray (`curve::normal_from`).
fn curve_normal(s: &Scene, k: u32, rd: Vec3, u: f32, v: f32) -> Vec3 {
    let record = s.params.cards.z + k * CURVE_SIZE;
    let ends = table_vec4(s.tables, record + 12);
    let kind = at(s.tables, record + 17);
    let local = if ends.w > ends.z { ((u - ends.z) / (ends.w - ends.z)).clamp(0.0, 1.0) } else { 0.0 };
    let (_, d) = bezier(table_vec3(s, record), table_vec3(s, record + 3), table_vec3(s, record + 6), table_vec3(s, record + 9), local);
    let tangent = if d.dot(d) > 0.0 { d.normalize() } else { Vec3::X };
    let toward = -rd.normalize();
    let off = toward - tangent * toward.dot(tangent);
    let facing = if off.dot(off) > 0.0 { off.normalize() } else { toward };
    if kind == CURVE_CYLINDER {
        let side = tangent.cross(facing);
        let o = (2.0 * v - 1.0).clamp(-1.0, 1.0);
        (facing * (1.0 - o * o).max(0.0).sqrt() + side * o).normalize()
    } else if kind == CURVE_RIBBON {
        let n = slerp(table_vec3(s, record + 20), table_vec3(s, record + 24), u);
        if n.dot(toward) < 0.0 { -n } else { n }
    } else {
        facing
    }
}

/// The normal of cone `k` at `p` (in the kernels' frame) on what the hit's `y` names, out of
/// it.
fn cone_normal(s: &Scene, k: u32, p: Vec3, what: f32) -> Vec3 {
    let (r0, r1, r2, own) = shape_record(s, k);
    let o = p.extend(1.0);
    let q = Vec3::new(r0.dot(o), r1.dot(o), r2.dot(o));
    let n = if what == CONE_BASE {
        Vec3::new(0.0, -1.0, 0.0)
    } else if what == CONE_CAP {
        Vec3::Y
    } else {
        cone_outward(q, own.x, own.y)
    };
    (r0.xyz() * n.x + r1.xyz() * n.y + r2.xyz() * n.z).normalize()
}

/// The distance from `p` to the unit torus of minor radius `minor` about y, negative inside.
fn torus_distance(p: Vec3, minor: f32) -> f32 {
    let ring = Vec2::new(p.x, p.z).length() - 1.0;
    Vec2::new(ring, p.y).length() - minor
}

/// The most steps of `torus_hit`'s march.
const TORUS_STEPS: u32 = 160;
/// How near the unit torus `torus_hit` tries Newton's method onto it.
const NEAR_TORUS: f32 = 1e-3;

/// Where a ray meets torus `k`, within (tmin, tmax), as `intersect_prim` gives it: in the
/// torus's space, by sphere tracing its distance (John C. Hart, "Sphere tracing: a geometric
/// method for the antialiased ray tracing of implicit surfaces", The Visual Computer 12(10),
/// 527-545, 1996), which is exact for a torus, so the march never steps through it, from where
/// the ray enters its box to where it leaves, to within 1e-5 of its major radius: in f32,
/// where the renderer solves its quartic in f64 (`algebraic::Torus`), which single precision
/// can't. A ray starting on its surface (within that of it, at its origin or where it enters
/// the box, which the tube touches) and heading out of it counts no hit until it has stood
/// clear of it; heading in, it is a hit there.
fn torus_hit(s: &Scene, k: u32, ro: Vec3, rd: Vec3, tmin: f32, tmax: f32) -> Vec4 {
    let (r0, r1, r2, minor) = torus_record(s, k);
    let o = ro.extend(1.0);
    let lo = Vec3::new(r0.dot(o), r1.dot(o), r2.dot(o));
    let ld = Vec3::new(r0.xyz().dot(rd), r1.xyz().dot(rd), r2.xyz().dot(rd));
    let scale = ld.length();
    if scale <= 0.0 {
        return Vec4::ZERO;
    }
    let d = ld / scale;
    // The box, in distances along the unit direction there.
    let reach = 1.0 + minor;
    let inv = Vec3::ONE / d;
    let t1 = (Vec3::new(-reach, -minor, -reach) - lo) * inv;
    let t2 = (Vec3::new(reach, minor, reach) - lo) * inv;
    let (n0, f0) = slab(t1.x, t2.x, -INF, INF);
    let (n1, f1) = slab(t1.y, t2.y, n0, f0);
    let (near, far) = slab(t1.z, t2.z, n1, f1);
    let start = near.max(tmin * scale);
    let end = far.min(tmax * scale);
    if !(start <= end) {
        return Vec4::ZERO;
    }
    let eps = 1e-5;
    let mut t = start;
    let first = torus_distance(lo + d * t, minor);
    // (Inside, the march is towards the surface from within; within that of it, by the way the
    // ray heads, as outside.)
    let sign = if first < -eps { -1.0 } else { 1.0 };
    let mut clear = sign * first >= eps || sign * torus_outward(lo + d * t).dot(d) < 0.0;
    let mut step = 0;
    while step < TORUS_STEPS && t <= end {
        let gap = sign * torus_distance(lo + d * t, minor);
        if !clear && gap >= 2.0 * eps {
            clear = true;
        }
        if clear && gap < NEAR_TORUS {
            // Near it: on to where the ray crosses it by Newton's method on the distance along
            // the ray, a step kept only if it comes nearer (along a shallow chord it may
            // overshoot). Sphere tracing alone creeps along a ray nearly tangent to it, its
            // steps shrinking by a few per cent each; and stops short along one at a shallow
            // angle, by `eps` over the angle's cosine. A ray that passes it isn't brought onto
            // it, and marches on.
            let (mut u, mut g) = (t, gap);
            let mut k = 0;
            while k < 4 {
                let slope = sign * torus_outward(lo + d * u).normalize().dot(d);
                if slope >= -1e-4 {
                    break;
                }
                let next = u - g / slope;
                let after = sign * torus_distance(lo + d * next, minor);
                if after.abs() >= g.abs() {
                    break;
                }
                u = next;
                g = after;
                k += 1;
            }
            if g.abs() < eps && u <= end {
                let at = u / scale;
                return if at > tmin && at < tmax { Vec4::new(at, 0.0, 0.0, 1.0) } else { Vec4::ZERO };
            }
        }
        t += gap.max(eps);
        step += 1;
    }
    Vec4::ZERO
}

/// Out of the unit torus at `q` (in its space), from the nearest point of its core circle: the
/// direction its distance grows fastest.
fn torus_outward(q: Vec3) -> Vec3 {
    let around = Vec2::new(q.x, q.z);
    let centre = if around.length() > 0.0 { around.normalize() } else { Vec2::new(1.0, 0.0) };
    q - Vec3::new(centre.x, 0.0, centre.y)
}

/// The normal of torus `k` at `p` (in the kernels' frame), out of the torus.
fn torus_normal(s: &Scene, k: u32, p: Vec3) -> Vec3 {
    let (r0, r1, r2, _) = torus_record(s, k);
    let o = p.extend(1.0);
    let n = torus_outward(Vec3::new(r0.dot(o), r1.dot(o), r2.dot(o)));
    // Out of its space by the transpose of its map's inverse's (as `instance_normal`).
    (r0.xyz() * n.x + r1.xyz() * n.y + r2.xyz() * n.z).normalize()
}

// ---- The sea: the renderer's `ocean::Ocean`, its shape. A sphere (the planet) or a plane,
// displaced by waves near a centre and smooth beyond, with the waves' slopes in its normal
// everywhere; the waves' crests sharpened by the choppy displacement, which moves the
// surface sideways: a point's height is its source's on the undisplaced grid (`wave_source`). The waves are tiles of heights and slopes in `tables`; a planet's distances are
// kept in the forms `excess` and `sphere_roots` give, as the air's are. ----

struct Ocean {
    base: u32,
    radius: f32,
    centre: Vec2,
    detail: f32,
    tiles: u32,
    displaced: u32,
    lambda: f32,
    /// The planet's centre, and |c|² - r² (`excess`'s k for sea level).
    planet: Vec3,
    k: f32,
    /// The render's origin in the world, along x and z: where the waves' tiles are laid.
    shift: Vec2,
}

fn load_ocean(s: &Scene) -> Ocean {
    let base = s.params.dims.z - 1;
    Ocean {
        base,
        radius: at(s.tables, base + OCEAN_RADIUS),
        centre: Vec2::new(at(s.tables, base + OCEAN_CENTRE), at(s.tables, base + OCEAN_CENTRE + 1)),
        detail: at(s.tables, base + OCEAN_DETAIL),
        tiles: at(s.tables, base + OCEAN_TILES) as u32,
        displaced: at(s.tables, base + OCEAN_TILES + 1) as u32,
        lambda: at(s.tables, base + OCEAN_LAMBDA),
        planet: tv3(s, base + OCEAN_PLANET),
        k: at(s.tables, base + OCEAN_EXCESS),
        shift: Vec2::new(s.params.origin.x, s.params.origin.z),
    }
}

/// Where (x, z) lies in a tile of `n` texels a side over `size` metres, which repeats: the
/// four texels around it (at (0, 0), (1, 0), (0, 1) and (1, 1)) and how far it is between them.
fn tile_cell(size: f32, n: f32, x: f32, z: f32) -> (UVec4, Vec2) {
    let (u, v) = (x / size * n, z / size * n);
    let (u0, v0) = (u.floor(), v.floor());
    // (A tile is a power of two across, which the host sees to (`Ocean::export`): wrapped by
    // a mask, where six remainders were six divisions a lookup, and a march makes hundreds.)
    let n = n as i32;
    let i0 = u0 as i32 & (n - 1);
    let j0 = v0 as i32 & (n - 1);
    let i1 = (i0 + 1) & (n - 1);
    let j1 = (j0 + 1) & (n - 1);
    (UVec4::new((j0 * n + i0) as u32, (j0 * n + i1) as u32, (j1 * n + i0) as u32, (j1 * n + i1) as u32), Vec2::new(u - u0, v - v0))
}

/// `WaveTile::at`: a tile's height and slopes at (x, z), bilinear, the tile repeating.
fn wave_tile(s: &Scene, o: &Ocean, k: u32, x: f32, z: f32) -> Vec3 {
    let record = o.base + OCEAN_HEADER + OCEAN_TILE * k;
    let texels = o.base + at(s.tables, record + 2).to_bits();
    let (c, f) = tile_cell(at(s.tables, record), at(s.tables, record + 1), x, z);
    let t00 = tv3(s, texels + 3 * c.x);
    let t10 = tv3(s, texels + 3 * c.y);
    let t01 = tv3(s, texels + 3 * c.z);
    let t11 = tv3(s, texels + 3 * c.w);
    (t00 * (1.0 - f.x) + t10 * f.x) * (1.0 - f.y) + (t01 * (1.0 - f.x) + t11 * f.x) * f.y
}

/// `WaveTile::chop_at`: a tile's choppy displacement (D_x, D_z) at (x, z) of the undisplaced
/// grid, and its gradient (∂D_x/∂x, ∂D_z/∂z, ∂D_x/∂z).
fn chop_tile(s: &Scene, o: &Ocean, k: u32, x: f32, z: f32) -> (Vec2, Vec3) {
    let record = o.base + OCEAN_HEADER + OCEAN_TILE * k;
    let texels = o.base + at(s.tables, record + 3).to_bits();
    let (c, f) = tile_cell(at(s.tables, record), at(s.tables, record + 1), x, z);
    let w = Vec4::new((1.0 - f.x) * (1.0 - f.y), f.x * (1.0 - f.y), (1.0 - f.x) * f.y, f.x * f.y);
    let (mut d, mut j) = (Vec2::ZERO, Vec3::ZERO);
    let mut corner = 0;
    while corner < 4 {
        let (t, weight) = if corner == 0 { (c.x, w.x) } else if corner == 1 { (c.y, w.y) } else if corner == 2 { (c.z, w.z) } else { (c.w, w.w) };
        let i = texels + 5 * t;
        d += Vec2::new(at(s.tables, i), at(s.tables, i + 1)) * weight;
        j += tv3(s, i + 2) * weight;
        corner += 1;
    }
    (d, j)
}

/// `WaveField::source` and `squeeze`: where on the undisplaced grid the point now at (x, z)
/// came from, the choppy map p + λD(p) inverted by three rounds of fixed-point iteration; and
/// with `gradient`, the sum of the displacement's gradient there (a fourth round's reading).
fn wave_source(s: &Scene, o: &Ocean, x: f32, z: f32, gradient: bool) -> (Vec2, Vec3) {
    let here = Vec2::new(x, z);
    let mut p = here;
    let mut jacobian = Vec3::ZERO;
    // (On the CPU, a sea's hit inverts the map for its normal and then for its foam at the same
    // point: the foam's takes the normal's, `last_source`.)
    #[cfg(not(target_arch = "spirv"))]
    let key = (s.tables.as_ptr() as usize, o.base, x.to_bits(), z.to_bits());
    #[cfg(not(target_arch = "spirv"))]
    if !gradient && o.lambda != 0.0 {
        if let Some(p) = last_source::take(key) {
            return (p, jacobian);
        }
    }
    if o.lambda != 0.0 {
        let rounds = if gradient { 4 } else { 3 };
        let mut round = 0;
        while round < rounds {
            let (mut d, mut j) = (Vec2::ZERO, Vec3::ZERO);
            let mut k = 0;
            while k < o.displaced {
                let (dk, jk) = chop_tile(s, o, k, p.x, p.y);
                d += dk;
                j += jk;
                k += 1;
            }
            if round < 3 {
                p = here - d * o.lambda;
            } else {
                jacobian = j;
            }
            round += 1;
        }
        #[cfg(not(target_arch = "spirv"))]
        if gradient {
            last_source::put(key, p);
        }
    }
    (p, jacobian)
}

/// The last source `wave_source` found with its gradient on this thread, by the scene's tables,
/// the sea and the point (bits), taken by the next call at the same point without it.
#[cfg(not(target_arch = "spirv"))]
mod last_source {
    use glam::Vec2;
    use std::cell::Cell;
    type Key = (usize, u32, u32, u32);
    thread_local! {
        static LAST: Cell<Option<(Key, Vec2)>> = const { Cell::new(None) };
    }
    pub fn put(key: Key, p: Vec2) {
        LAST.with(|c| c.set(Some((key, p))));
    }
    pub fn take(key: Key) -> Option<Vec2> {
        LAST.with(|c| match c.take() {
            Some((k, p)) if k == key => Some(p),
            _ => None,
        })
    }
}

/// `WaveField::at`: the height of the tiles that displace, and the slopes of all; the choppy
/// surface's, whose slopes (asked for with `slopes`; a march needs only heights) are the
/// grid's through the inverse of the map's Jacobian.
fn waves(s: &Scene, o: &Ocean, x: f32, z: f32, slopes: bool) -> Vec3 {
    let (p, j) = wave_source(s, o, x, z, slopes);
    let (mut w, mut ripples) = (Vec3::ZERO, Vec3::ZERO);
    let mut k = 0;
    // (The tiles that don't displace only tilt the normals: a march, which asks for heights
    // alone, needn't read them.)
    let tiles = if slopes { o.tiles } else { o.displaced };
    while k < tiles {
        let q = if k < o.displaced { p } else { Vec2::new(x, z) };
        let v = wave_tile(s, o, k, q.x, q.y);
        if k < o.displaced {
            w += v;
        } else {
            ripples += Vec3::new(0.0, v.y, v.z);
        }
        k += 1;
    }
    if slopes && o.lambda != 0.0 {
        // ∇_x h = M⁻¹ ∇_p h for the symmetric M = I + λ∇D.
        let (a, d, b) = (1.0 + o.lambda * j.x, 1.0 + o.lambda * j.y, o.lambda * j.z);
        let det = (a * d - b * b).max(OCEAN_MIN_JACOBIAN);
        w = Vec3::new(w.x, (d * w.y - b * w.z) / det, (a * w.z - b * w.y) / det);
    }
    w + ripples
}

/// Whether the kernels have the sea (`Params::dims.z`, its tables' place plus one), which
/// `load_ocean` reads: water elsewhere (a landscape's lakes) has none.
fn has_sea(s: &Scene) -> bool {
    s.params.dims.z > 0
}

fn ocean_up(o: &Ocean, p: Vec3) -> Vec3 {
    if o.radius > 0.0 { (p - o.planet).normalize() } else { Vec3::Y }
}

/// `Ocean::below`: the stretch of the ray below altitude `level` (z is 0 if there is none).
fn ocean_below(o: &Ocean, ro: Vec3, rd: Vec3, level: f32) -> Vec3 {
    if o.radius > 0.0 {
        // |c|² - (r + level)².
        let k = o.k - (2.0 * o.radius * level + level * level);
        return match sphere_roots(ro, rd, o.planet, k) {
            Some((a, b)) => Vec3::new(a, b, 1.0),
            None => Vec3::ZERO,
        };
    }
    let level = level + o.planet.y;
    let t = (level - ro.y) / rd.y;
    if rd.y < 0.0 {
        Vec3::new(t, INF, 1.0)
    } else if rd.y > 0.0 {
        Vec3::new(-INF, t, 1.0)
    } else if ro.y < level {
        Vec3::new(-INF, INF, 1.0)
    } else {
        Vec3::ZERO
    }
}

/// `Ocean::detail_span`: where the ray is within the displaced region, horizontally.
fn ocean_detail_span(o: &Ocean, ro: Vec3, rd: Vec3) -> Vec3 {
    let from = Vec2::new(ro.x, ro.z) - o.centre;
    let d = Vec2::new(rd.x, rd.z);
    let a = d.dot(d);
    if a < 1e-18 {
        return if from.length() < o.detail { Vec3::new(-INF, INF, 1.0) } else { Vec3::ZERO };
    }
    let b = from.dot(d);
    let disc = b * b - a * (from.dot(from) - o.detail * o.detail);
    if disc < 0.0 {
        return Vec3::ZERO;
    }
    Vec3::new((-b - disc.sqrt()) / a, (-b + disc.sqrt()) / a, 1.0)
}

/// The smooth sea beyond the displaced region (`Ocean::intersects_rest`): the distance to it
/// along unit rd, negative if the ray misses it. The displaced sea near the camera is the
/// primitives' (`ocean::Ocean::build_mesh`): the kernels take only a meshed sea, so there is no
/// march here, whose code, never run, made every path's `intersect` a fifth slower.
fn ocean_hit(s: &Scene, ro: Vec3, rd: Vec3) -> f32 {
    let o = load_ocean(s);
    let detail = ocean_detail_span(&o, ro, rd);
    // The smooth surface, where it is beyond the displaced region.
    let level = ocean_below(&o, ro, rd, 0.0);
    let mut smooth = -1.0;
    if level.z > 0.0 {
        let outside_a = detail.z == 0.0 || level.x < detail.x || level.x > detail.y;
        let outside_b = detail.z == 0.0 || level.y < detail.x || level.y > detail.y;
        if level.x > 0.0 && level.x < INF && outside_a {
            smooth = level.x;
        } else if level.y > 0.0 && level.y < INF && outside_b {
            smooth = level.y;
        }
    }
    smooth
}

/// The sea's foam at a point of it (the foam of `PhysicalOcean::scatter`): where foam covers
/// the point (by one random number, over the fraction of it that foam covers), its albedo,
/// with w 1; else in x how much the bubbles under a breaking crest pale the water, with w 0.
fn sea_foam(s: &Scene, x: f32, z: f32, rng: &mut u32) -> Vec4 {
    let o = load_ocean(s);
    let (x, z) = (x + o.shift.x, z + o.shift.y);
    let place = at(s.tables, o.base + OCEAN_FOAM).to_bits();
    if place == 0 {
        return Vec4::ZERO;
    }
    let base = o.base + place;
    // `Foam::sample`: foam rides the water it formed in, on the undisplaced sea.
    let (p, _) = wave_source(s, &o, x, z, false);
    let tiles = at(s.tables, base + FOAM_TILES) as u32;
    let (mut clear_fresh, mut clear_residual) = (1.0, 1.0);
    let mut k = 0;
    while k < tiles {
        let record = base + FOAM_HEADER + 3 * k;
        let texels = base + at(s.tables, record + 2).to_bits();
        let (c, f) = tile_cell(at(s.tables, record + 1), at(s.tables, record), p.x, p.y);
        let w = Vec4::new((1.0 - f.x) * (1.0 - f.y), f.x * (1.0 - f.y), (1.0 - f.x) * f.y, f.x * f.y);
        let fresh = at(s.tables, texels + 2 * c.x) * w.x + at(s.tables, texels + 2 * c.y) * w.y + at(s.tables, texels + 2 * c.z) * w.z + at(s.tables, texels + 2 * c.w) * w.w;
        let residual = at(s.tables, texels + 2 * c.x + 1) * w.x + at(s.tables, texels + 2 * c.y + 1) * w.y + at(s.tables, texels + 2 * c.z + 1) * w.z + at(s.tables, texels + 2 * c.w + 1) * w.w;
        clear_fresh *= 1.0 - fresh;
        clear_residual *= 1.0 - residual;
        k += 1;
    }
    let (fresh, residual) = (1.0 - clear_fresh, 1.0 - clear_residual);
    let pattern = shared::sea::FoamPattern {
        wind: (at(s.tables, base + FOAM_WIND), at(s.tables, base + FOAM_WIND + 1)), speed: at(s.tables, base + FOAM_WIND + 2),
        lace_sd: at(s.tables, base + FOAM_WIND + 3), perm: base + FOAM_HEADER + 3 * tiles,
    };
    let tables = FloatTables(s.tables);
    let solid = pattern.ragged(&tables, fresh, (p.x, p.y));
    let lace = pattern.lace(&tables, residual, (p.x, p.y));
    let covered = solid.max(lace);
    if covered > 0.0 && rand(rng) < covered {
        let thin = if solid >= lace { 1.0 } else { RESIDUAL_FOAM };
        return (tv3(s, base) * thin).extend(1.0);
    }
    Vec4::new(fresh.max(0.5 * residual), 0.0, 0.0, 0.0)
}

/// `ocean_normal`, for the renderer's tests.
#[cfg(not(target_arch = "spirv"))]
pub fn sea_normal(s: &Scene, p: Vec3) -> Vec3 {
    ocean_normal(s, p)
}

/// `Ocean::normal_at`: the waves' slopes about the local vertical.
fn ocean_normal(s: &Scene, p: Vec3) -> Vec3 {
    let o = load_ocean(s);
    let up = ocean_up(&o, p);
    let east = (Vec3::X - up * up.x).normalize();
    let north = east.cross(up);
    let w = waves(s, &o, p.x + o.shift.x, p.z + o.shift.y, true);
    (up - east * w.y - north * w.z).normalize()
}

/// A triangle whose shading normal is read from a bump map (`info.w`): its corners' map
/// coordinates in `n0.xy`, `n1.xy`, `n2.xy`, and in `n0.z` where its map is in `tables`:
/// the map's size `m` (texels a side less one), a 3 by 3 matrix taking the map's normals
/// to the world's, row by row, and `(m + 1)^2` texels, octahedral normals in 16 bits a
/// coordinate; read bilinearly, as `BumpMap::normal`.
pub const SMOOTH_BUMPED: u32 = 3;

/// The normal a bump map gives a triangle's hit, or its geometric normal where the map's
/// would face away from it.
fn bump_normal(s: &Scene, p: &Prim, h: Vec4, g: Vec3) -> Vec3 {
    let b0 = 1.0 - h.y - h.z;
    let u = p.n0.x * b0 + p.n1.x * h.y + p.n2.x * h.z;
    let v = p.n0.y * b0 + p.n1.y * h.y + p.n2.y * h.z;
    let rec = p.n0.z.to_bits();
    let m = at(s.tables, rec).to_bits();
    let size = m as f32;
    let x = (u * size).clamp(0.0, size);
    let y = (v * size).clamp(0.0, size);
    let a = (x as u32).min(m.max(1) - 1);
    let b = (y as u32).min(m.max(1) - 1);
    let (fx, fy) = (x - a as f32, y - b as f32);
    let t = rec + 10 + b * (m + 1) + a;
    let local = (bump_texel(s, t) * (1.0 - fx) + bump_texel(s, t + 1) * fx) * (1.0 - fy)
        + (bump_texel(s, t + m + 1) * (1.0 - fx) + bump_texel(s, t + m + 2) * fx) * fy;
    let n = Vec3::new(bump_row(s, rec + 1).dot(local), bump_row(s, rec + 4).dot(local), bump_row(s, rec + 7).dot(local));
    if n.dot(n) > 0.0 && n.dot(g) > 0.0 {
        n.normalize()
    } else {
        g
    }
}

/// A bump map's texel at `i` in `tables`.
fn bump_texel(s: &Scene, i: u32) -> Vec3 {
    decode_octahedral(at(s.tables, i).to_bits())
}

/// A row of a bump map's matrix, from `i` in `tables`.
fn bump_row(s: &Scene, i: u32) -> Vec3 {
    Vec3::new(at(s.tables, i), at(s.tables, i + 1), at(s.tables, i + 2))
}

/// The geometric and shading normals of a hit.
pub fn normals(s: &Scene, i: u32, ro: Vec3, rd: Vec3, h: Vec4) -> (Vec3, Vec3) {
    let p = whole_prim(s, i);
    let kind = p.info.x;
    if kind == PRIM_TRIANGLE {
        let g = (p.v1.xyz() - p.v0.xyz()).cross(p.v2.xyz() - p.v0.xyz()).normalize();
        let mut n = g;
        if p.info.w == 1 {
            let i = p.n0.xyz() * (1.0 - h.y - h.z) + p.n1.xyz() * h.y + p.n2.xyz() * h.z;
            if i.dot(i) > 0.0 {
                n = i.normalize();
            }
        } else if p.info.w == 2 {
            // The sea's triangles: the waves' normal where it is hit, as the march's.
            n = ocean_normal(s, ro + rd * h.x);
        } else if p.info.w == SMOOTH_BUMPED {
            n = bump_normal(s, &p, h, g);
        }
        // A prototype's triangle, in an instance: its normals out of the prototype's space.
        let k = hit_instance(h);
        if k != NONE {
            // A card: the leaf of its cluster the ray sees (`card_leaf`), as the renderer's
            // `CardSet::shade`, its normal both.
            let card = p.v0.w as u32;
            if card > 0 {
                let leaf = instance_normal(s, k, decode_octahedral(at(s.tables, card_leaf_at(s, k, card, ro, rd, h)).to_bits()));
                return (leaf, leaf);
            }
            return (instance_normal(s, k, g), instance_normal(s, k, n));
        }
        (g, n)
    } else if kind == PRIM_SPHERE {
        let n = (ro + rd * h.x - p.v0.xyz()) / p.v0.w;
        (n, n)
    } else if kind == PRIM_OCEAN {
        let n = ocean_normal(s, ro + rd * h.x);
        (n, n)
    } else if s.analytic && kind == PRIM_TORUS {
        let n = torus_normal(s, p.v0.x.to_bits(), ro + rd * h.x);
        (n, n)
    } else if s.analytic && kind == PRIM_CONE {
        let n = cone_normal(s, p.v0.x.to_bits(), ro + rd * h.x, h.y);
        (n, n)
    } else if s.analytic && kind == PRIM_CURVE {
        let n = curve_normal(s, p.v0.x.to_bits(), rd, h.y, h.z);
        (n, n)
    } else if kind == PRIM_HOST {
        // The host's to find, with the rest of its vertex.
        (-rd, -rd)
    } else {
        // A plane faces each ray, as the renderer's `Plane`.
        let n = if rd.y > 0.0 { -Vec3::Y } else { Vec3::Y };
        (n, n)
    }
}

/// The interval (near, far) narrowed by one axis's slab, entered and left at p and q (in
/// either order); unchanged if either is NaN.
fn slab(p: f32, q: f32, near: f32, far: f32) -> (f32, f32) {
    // (By comparisons, not `min` and `max`: those allow for a NaN, at several instructions
    // each on a CPU, and here there is none. They were a quarter of a mesh's traversal.)
    #[allow(clippy::eq_op)]
    if p == p && q == q {
        let (lo, hi) = if p < q { (p, q) } else { (q, p) };
        (if lo > near { lo } else { near }, if hi < far { hi } else { far })
    } else {
        (near, far)
    }
}

/// Where the ray enters the box, if it does before `tmax`; otherwise `INF`. On a CPU, the
/// three slabs at once in SIMD lanes, each by a minimum and maximum whose ties and order are
/// `slab`'s comparisons', NaN lanes masked to limit nothing: no branch on the box's numbers,
/// which a CPU mispredicts as the tree is descended (the slabs' comparisons were the most
/// mispredicted branches of the traversal).
#[cfg(not(target_arch = "spirv"))]
#[inline(always)]
fn box_entry(bmin: Vec3, bmax: Vec3, ro: Vec3, inv: Vec3, tmax: f32) -> f32 {
    use spirv_std::glam::Vec3A;
    count_box();
    let (o, inv) = (Vec3A::from(ro), Vec3A::from(inv));
    let t1 = (Vec3A::from(bmin) - o) * inv;
    let t2 = (Vec3A::from(bmax) - o) * inv;
    // (`slab`'s lo is t1 if t1 < t2, else t2; its hi t2 if t1 < t2, else t1.)
    let nan = t1.cmpne(t1) | t2.cmpne(t2);
    let lo = Vec3A::select(nan, Vec3A::splat(-INF), t1.min(t2));
    let hi = Vec3A::select(nan, Vec3A::splat(INF), t2.max(t1));
    let (near, far) = (lo.max_element(), hi.min_element());
    if (far < 0.0) | (near > far) | (near > tmax) { INF } else { near }
}

/// Where the ray enters the box, if it does before `tmax`; otherwise `INF`.
#[cfg(target_arch = "spirv")]
fn box_entry(bmin: Vec3, bmax: Vec3, ro: Vec3, inv: Vec3, tmax: f32) -> f32 {
    count_box();
    let t1 = (bmin - ro) * inv;
    let t2 = (bmax - ro) * inv;
    // Per axis; a ray parallel to a slab and starting on its face makes 0 × ∞ = NaN, and
    // limits nothing (as `bvh::TraversalRay::enters`). Unrolled: a component indexed by a
    // variable is a pointer chosen by branch, which logical SPIR-V can't have.
    let (n0, f0) = slab(t1.x, t2.x, -INF, INF);
    let (n1, f1) = slab(t1.y, t2.y, n0, f0);
    let (near, far) = slab(t1.z, t2.z, n1, f1);
    if far < 0.0 || near > far || near > tmax { INF } else { near }
}

/// The nearest hit beyond `tmin`, or with `any_hit`, whether anything lies before `tmax`: the
/// primitive (`NONE` for none) and (t, b1, b2, 1) as `intersect_prim` gives them. Its normals
/// are `normals`' to find, where it is shaded.
fn trace(s: &Scene, ro: Vec3, rd: Vec3, tmin: f32, tmax: f32, any_hit: bool, skip: UVec2) -> (u32, Vec4) {
    #[cfg(all(not(target_arch = "spirv"), feature = "stats"))]
    if stats::TIMED.with(|t| t.get()) {
        let start = std::time::Instant::now();
        let found = traverse(s, ro, rd, tmin, tmax, any_hit, skip);
        stats::TRACE_NS.with(|c| c.set(c.get() + start.elapsed().as_nanos() as u64));
        return found;
    }
    #[cfg(all(target_arch = "spirv", feature = "ray_query"))]
    return ray_query::traverse(s, ro, rd, tmin, tmax, any_hit, skip);
    #[cfg(not(all(target_arch = "spirv", feature = "ray_query")))]
    traverse(s, ro, rd, tmin, tmax, any_hit, skip)
}

/// `trace`'s `skip` for a ray that passes no cards (`PathState::leave`).
pub const NO_SKIP: UVec2 = UVec2::new(NONE, 0);

/// Whether primitive `j`, met in copy `instance`, is a card of the cluster `skip` names
/// (`PathState::leave`): a prototype's card keeps its cluster plus one in its first vertex's
/// `w` (0 for a triangle that is no card).
#[inline(always)]
fn skipped(s: &Scene, j: u32, instance: u32, skip: UVec2) -> bool {
    skip.y != 0 && instance == skip.x && at(s.prims, PRIM_TEST * j).w as u32 == skip.y
}

#[inline(always)]
fn traverse(s: &Scene, ro: Vec3, rd: Vec3, tmin: f32, tmax: f32, any_hit: bool, skip: UVec2) -> (u32, Vec4) {
    let mut best = Hit { t: tmax, prim: NONE };
    let mut best_h = Vec4::ZERO;
    let np = s.params.counts.x;
    // One loop, and so one copy of `intersect_prim` once rust-gpu inlines everything: a leaf's
    // primitives j..end are tested first (to begin with, the planes, which follow the bounded
    // primitives), then the tree is descended: at each interior node into the nearer child
    // the ray enters, the farther going on the stack with the distance at which the ray
    // enters it, so that it can be dropped unvisited if something nearer has been hit by the
    // time it comes off.
    let mut j = np;
    let mut end = np + s.params.counts.y;
    // The ray as the tree being traversed sees it: the scene's, or inside an instance
    // (`instance`), its prototype's. Its direction isn't normalised there, so distances along
    // it are the same in both.
    let (world_ro, world_rd) = (ro, rd);
    let (mut ro, mut rd) = (ro, rd);
    let mut inv = Vec3::ONE / rd;
    let mut instance = NONE;
    let mut stack = [0u32; STACK];
    let mut entered = [0f32; STACK];
    let mut sp = 0usize;
    // The interior node to visit next, if there is one; the root, to begin with.
    let mut node = if np > 0 { 0 } else { NONE };
    loop {
        if j < end {
            count_prim();
            // An instance: into its prototype's tree, the rest of this leaf and the way back
            // out kept on the stack beneath it (where there is room for both).
            if instance == NONE && at(s.prims, PRIM_TEST * j + 1).w as u32 == PRIM_INSTANCE {
                if sp + 2 <= STACK {
                    let k = at(s.prims, PRIM_TEST * j).x.to_bits();
                    let (r0, r1, r2, root) = instance_record(s, k);
                    if j + 1 < end {
                        stack[sp] = child(j + 1, end - j - 1);
                        entered[sp] = -INF;
                        sp += 1;
                    }
                    stack[sp] = INSTANCE_EXIT;
                    entered[sp] = -INF;
                    sp += 1;
                    let o = world_ro.extend(1.0);
                    ro = Vec3::new(r0.dot(o), r1.dot(o), r2.dot(o));
                    rd = Vec3::new(r0.xyz().dot(world_rd), r1.xyz().dot(world_rd), r2.xyz().dot(world_rd));
                    inv = Vec3::ONE / rd;
                    instance = k;
                    node = root;
                    #[cfg(not(target_arch = "spirv"))]
                    if !s.wide.is_empty() {
                        node = s.wide_index[root as usize];
                    }
                    end = j;
                    continue;
                }
                j += 1;
                continue;
            }
            if skipped(s, j, instance, skip) {
                j += 1;
                continue;
            }
            let h = intersect_prim(s, j, ro, rd, tmin, best.t);
            if h.w > 0.0 {
                best.t = h.x;
                best.prim = j;
                best_h = if instance == NONE { h } else { h.truncate().extend(2.0 + instance as f32) };
                if any_hit {
                    return (best.prim, best_h);
                }
            }
            j += 1;
            continue;
        }
        // The next thing to do: the child chosen at the last node, or the stack's top.
        let mut next = node;
        node = NONE;
        if next == NONE {
            if sp == 0 {
                break;
            }
            sp -= 1;
            if entered[sp] >= best.t {
                continue;
            }
            next = stack[sp];
        }
        if next == INSTANCE_EXIT {
            // Back out of the instance, to the scene's ray.
            ro = world_ro;
            rd = world_rd;
            inv = Vec3::ONE / rd;
            instance = NONE;
            continue;
        }
        if next & LEAF != 0 {
            j = next & (MAX_LEAF_ITEMS - 1);
            end = j + ((next & !LEAF) >> (31 - LEAF_COUNT_BITS)) + 1;
            continue;
        }
        #[cfg(not(target_arch = "spirv"))]
        if !s.wide.is_empty() {
            let w = &s.wide[next as usize];
            let mut t = wide_entry(w, ro, inv, best.t);
            let mut c = w.child;
            // Nearest first: sorted by where the ray enters (ties keep their order), the
            // nearest visited next and the rest it enters on the stack, the nearer on top.
            // (By selects, not branches on distances as good as random.)
            let mut order = |i: usize, j: usize| {
                let swap = t[j] < t[i];
                let (ti, tj, ci, cj) = (t[i], t[j], c[i], c[j]);
                t[i] = if swap { tj } else { ti };
                t[j] = if swap { ti } else { tj };
                c[i] = if swap { cj } else { ci };
                c[j] = if swap { ci } else { cj };
            };
            order(0, 1);
            order(2, 3);
            order(0, 2);
            order(1, 3);
            order(1, 2);
            for k in (1..4).rev() {
                if t[k] < INF && sp < STACK {
                    stack[sp] = c[k];
                    entered[sp] = t[k];
                    sp += 1;
                }
            }
            if t[0] < INF {
                node = c[0];
            }
            continue;
        }
        let n = at(s.nodes, next);
        let ta = if n.a == NO_CHILD { INF } else { box_entry(n.amin, n.amax, ro, inv, best.t) };
        let tb = if n.b == NO_CHILD { INF } else { box_entry(n.bmin, n.bmax, ro, inv, best.t) };
        let ca = child(n.a, n.a_count);
        let cb = child(n.b, n.b_count);
        // The nearer first (a, if they tie), the farther kept if the ray enters it at all.
        let a_first = ta <= tb;
        let near = if a_first { ca } else { cb };
        let far = if a_first { cb } else { ca };
        let t_near = if a_first { ta } else { tb };
        let t_far = if a_first { tb } else { ta };
        if t_far < INF && sp < STACK {
            stack[sp] = far;
            entered[sp] = t_far;
            sp += 1;
        }
        if t_near < INF {
            node = near;
        }
    }
    (best.prim, best_h)
}

/// The traversal alone, for the renderer's tests of it: the nearest hit's distance and
/// primitive (`u32::MAX` for none) in (tmin, tmax), or any hit's.
#[cfg(not(target_arch = "spirv"))]
pub fn nearest(s: &Scene, ro: Vec3, rd: Vec3, tmin: f32, tmax: f32, any_hit: bool) -> (f32, u32) {
    let (prim, h) = trace(s, ro, rd, tmin, tmax, any_hit, NO_SKIP);
    (if prim == NONE { tmax } else { h.x }, prim)
}

/// The light in each channel that gets past what is in the way of a shadow ray: none if a
/// primitive is, otherwise what the host's shapes let through.
fn shadow_through(s: &Scene, ro: Vec3, rd: Vec3, tmax: f32, skip: UVec2) -> Vec3 {
    if trace(s, ro, rd, 0.0, tmax, true, skip).0 != NONE {
        return Vec3::ZERO;
    }
    #[cfg(not(target_arch = "spirv"))]
    if let Some(host) = s.host {
        return host.transmittance(ro, rd, tmax);
    }
    Vec3::ONE
}

// ---- Tables: emitters, the sky and aerial perspective. ----

/// The piece i with cdf[i] <= u < cdf[i + 1], of n starting at `off`.
fn search(s: &Scene, off: u32, n: u32, u: f32) -> u32 {
    // On a CPU, without a branch on the table: the same last index whose value is at most u
    // (of a non-decreasing table), by halving a range whose start moves by a conditional move.
    // The comparisons of a sky's sampling were a quarter of a CPU's mispredicted branches.
    #[cfg(not(target_arch = "spirv"))]
    {
        let (mut base, mut len) = (0, n);
        while len > 1 {
            let half = len / 2;
            base = if at(s.tables, off + base + half) <= u { base + half } else { base };
            len -= half;
        }
        #[allow(clippy::needless_return)]
        return base;
    }
    #[allow(unreachable_code)]
    let mut lo = 0;
    let mut hi = n;
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        if at(s.tables, off + mid) <= u {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

fn emitter_probability(s: &Scene, e: u32) -> f32 {
    let off = s.params.offs.y;
    at(s.tables, off + e + 1) - at(s.tables, off + e)
}

fn env_texel(s: &Scene, x: u32, y: u32) -> Vec3 {
    let w = s.params.offs2.y;
    let i = (s.params.offs.z + 3 * (y * w + x % w)) as usize;
    Vec3::new(at(s.tables, i as u32), at(s.tables, (i + 1) as u32), at(s.tables, (i + 2) as u32))
}

fn lerp3(a: Vec3, b: Vec3, t: f32) -> Vec3 {
    a + (b - a) * t
}

/// The baked sky in direction d, bilinear (around in azimuth, clamped at the poles).
fn env_lookup(s: &Scene, d: Vec3) -> Vec3 {
    let (w, h) = (s.params.offs2.y, s.params.offs2.z);
    let u = fract(d.z.atan2(d.x) / (2.0 * PI) + 0.5) * w as f32 - 0.5;
    let v = (d.y.clamp(-1.0, 1.0).acos() / PI * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
    let x0 = u.floor();
    let y0 = v.floor();
    let (fx, fy) = (u - x0, v - y0);
    let xi = ((x0 as i32 + w as i32) as u32) % w;
    let yi = y0 as u32;
    let y1 = (yi + 1).min(h - 1);
    let top = lerp3(env_texel(s, xi, yi), env_texel(s, xi + 1, yi), fx);
    let bottom = lerp3(env_texel(s, xi, y1), env_texel(s, xi + 1, y1), fx);
    lerp3(top, bottom, fy)
}

fn env_pdf(s: &Scene, d: Vec3) -> f32 {
    let (w, h) = (s.params.offs2.y, s.params.offs2.z);
    let u = fract(d.z.atan2(d.x) / (2.0 * PI) + 0.5);
    let v = d.y.clamp(-1.0, 1.0).acos() / PI;
    let x = ((u * w as f32) as u32).min(w - 1);
    let y = ((v * h as f32) as u32).min(h - 1);
    // sin θ from the direction itself, not back through the arccosine: a device's inverse
    // trigonometry is its own (Mesa's is a polynomial good to a part in 10^5), and through
    // this density it was in every pixel a sky lights. It still chooses the texel, which only
    // a direction on a texel's edge can tell.
    env_density(s, x, y, (1.0 - d.y * d.y).max(0.0).sqrt())
}

/// The density with which the sky's table gives a direction in its texel (x, y), sin θ from
/// the zenith.
fn env_density(s: &Scene, x: u32, y: u32, sin_theta: f32) -> f32 {
    let (w, h) = (s.params.offs2.y, s.params.offs2.z);
    if sin_theta <= 0.0 {
        return 0.0;
    }
    let marg = s.params.offs.w;
    let cond = s.params.offs2.x + y * (w + 1);
    let p_row = (at(s.tables, marg + y + 1) - at(s.tables, marg + y)) * h as f32;
    let p_col = (at(s.tables, cond + x + 1) - at(s.tables, cond + x)) * w as f32;
    p_row * p_col / (2.0 * PI * PI * sin_theta)
}
fn env_sample(s: &Scene, u1: f32, u2: f32) -> Vec4 {
    let (w, h) = (s.params.offs2.y, s.params.offs2.z);
    // A texel by the distributions, then a point uniformly within it (from what is left of
    // the uniform numbers), so the directions cover the sky, not only texel centres.
    let marg = s.params.offs.w;
    let y = search(s, marg, h, u1);
    let cond = s.params.offs2.x + y * (w + 1);
    let x = search(s, cond, w, u2);
    let within = |off: u32, i: u32, u: f32| {
        let (lo, hi) = (at(s.tables, off + i), at(s.tables, off + i + 1));
        if hi > lo { ((u - lo) / (hi - lo)).clamp(0.0, 0.99999) } else { 0.5 }
    };
    let u = (x as f32 + within(cond, x, u2)) / w as f32;
    let v = (y as f32 + within(marg, y, u1)) / h as f32;
    let phi = (u - 0.5) * 2.0 * PI;
    let theta = v * PI;
    let d = Vec3::new(theta.sin() * phi.cos(), theta.cos(), theta.sin() * phi.sin());
    // (Its density by the texel it was drawn in, not found again from the direction.)
    d.extend(env_density(s, x, y, (1.0 - d.y * d.y).max(0.0).sqrt()))
}

// ---- The atmosphere, per ray, as the renderer's `skysphere` (in f32). ----

/// A record of the air (`AIR_*`), read once.
#[derive(Copy, Clone)]
struct Air {
    centre: Vec3,
    earth: f32,
    top: f32,
    /// |c|² - r² for the earth and the atmosphere (`excess`).
    earth_k: f32,
    top_k: f32,
    sun: Vec3,
    rayleigh_height: f32,
    mie_height: f32,
    brightness: f32,
    rayleigh: Vec3,
    mie: Vec3,
    mie_extinction: Vec3,
    g: f32,
    ozone: Vec3,
    base: u32,
    sun_table: u32,
    multiple: u32,
    lut: u32,
    moon: u32,
}

/// Where a point of the render's frame is in the world's: for what is tabulated there.
fn world(s: &Scene, p: Vec3) -> Vec3 {
    p + s.params.origin.xyz()
}

fn tv3(s: &Scene, i: u32) -> Vec3 {
    Vec3::new(at(s.tables, i), at(s.tables, i + 1), at(s.tables, i + 2))
}

// (Closures that capture the scene's buffers are avoided here: naga rejects the struct of
// pointers rust-gpu can leave for them.)
fn load_air(s: &Scene, base: u32) -> Air {
    Air {
        centre: tv3(s, base + AIR_CENTRE), earth: at(s.tables, base + AIR_RADII), top: at(s.tables, base + AIR_RADII + 1),
        earth_k: at(s.tables, base + AIR_EXCESS), top_k: at(s.tables, base + AIR_EXCESS + 1), sun: tv3(s, base + AIR_SUN),
        rayleigh_height: at(s.tables, base + AIR_HEIGHTS), mie_height: at(s.tables, base + AIR_HEIGHTS + 1),
        brightness: at(s.tables, base + AIR_BRIGHTNESS),
        rayleigh: tv3(s, base + AIR_RAYLEIGH), mie: tv3(s, base + AIR_MIE_RGB), mie_extinction: tv3(s, base + AIR_MIE_EXTINCTION),
        g: at(s.tables, base + AIR_MIE + 1),
        ozone: tv3(s, base + AIR_OZONE),
        base,
        sun_table: at(s.tables, base + AIR_TABLES).to_bits(), multiple: at(s.tables, base + AIR_TABLES + 1).to_bits(),
        lut: at(s.tables, base + AIR_TABLES + 2).to_bits(), moon: at(s.tables, base + AIR_TABLES + 3).to_bits(),
    }
}

/// |p - c|² - r², for k = |c|² - r²: p·p - 2 p·c + k, which keeps its precision near the ground
/// at a planet's scale, where |p - c|² and r² are 4e13 and agree to six figures.
fn excess(p: Vec3, c: Vec3, k: f32) -> f32 {
    p.dot(p) - 2.0 * p.dot(c) + k
}

/// Height above the ground: (|p - c|² - r²) / (|p - c| + r).
fn altitude(a: &Air, p: Vec3) -> f32 {
    excess(p, a.centre, a.earth_k) / ((p - a.centre).length() + a.earth)
}

/// The roots of |o + t d|² = r² along unit d (nearer first), or None: in the stable form.
fn sphere_roots(o: Vec3, d: Vec3, c: Vec3, k: f32) -> Option<(f32, f32)> {
    let b = (o - c).dot(d);
    let cc = excess(o, c, k);
    let disc = b * b - cc;
    if disc < 0.0 {
        return None;
    }
    let q = -(b + if b < 0.0 { -disc.sqrt() } else { disc.sqrt() });
    if q == 0.0 {
        return Some((0.0, 0.0));
    }
    let (t0, t1) = (q, cc / q);
    Some(if t0 < t1 { (t0, t1) } else { (t1, t0) })
}

/// The distance to a sphere along unit d, as the renderer's `Sphere::intersects`: the nearer
/// root if not behind, else the farther; negative if none.
fn sphere_hit(o: Vec3, d: Vec3, c: Vec3, k: f32) -> f32 {
    match sphere_roots(o, d, c, k) {
        None => -1.0,
        Some((t0, t1)) => if t0 >= 0.0 { t0 } else { t1 },
    }
}

/// `SkyMaterial::view_ray_span`: where the ray is in the atmosphere, up to the ground.
fn view_ray_span(a: &Air, o: Vec3, d: Vec3) -> Option<(f32, f32)> {
    let (enter, leave) = sphere_roots(o, d, a.centre, a.top_k)?;
    if leave <= 0.0 {
        return None;
    }
    let start = enter.max(0.0);
    let mut end = leave;
    if excess(o, a.centre, a.earth_k) > 0.0 {
        let g = sphere_hit(o, d, a.centre, a.earth_k);
        if g >= 0.0 {
            end = end.min(g);
        }
    }
    if end <= start { None } else { Some((start, end)) }
}

/// Sample `k` of `path_samples(length, n)`: (distance, step).
fn path_sample(length: f32, n: u32, k: u32) -> (f32, f32) {
    let (lo, hi) = (k as f32 / n as f32, (k + 1) as f32 / n as f32);
    let u = (lo + hi) / 2.0;
    (length * u * u, length * (hi * hi - lo * lo))
}

/// Sample `k` of `SkyMaterial::span_samples(r, start, end, n)`: crowded about the ray's
/// closest approach to the planet.
fn span_sample(a: &Air, o: Vec3, d: Vec3, start: f32, end: f32, n: u32, k: u32) -> (f32, f32) {
    let focus = (-(o - a.centre).dot(d)).clamp(start, end);
    let (before, after) = (focus - start, end - focus);
    // Crowded towards b over [a, b], in order of distance; or away from a.
    let towards = |lo: f32, hi: f32, n: u32, k: u32| { let (t, step) = path_sample(hi - lo, n, n - 1 - k); (hi - t, step) };
    let away = |lo: f32, hi: f32, n: u32, k: u32| { let (t, step) = path_sample(hi - lo, n, k); (lo + t, step) };
    if before <= 1e-9 * (end - start) {
        away(start, end, n, k)
    } else if after <= 1e-9 * (end - start) {
        towards(start, end, n, k)
    } else {
        let n1 = ((n as f32 * before / (before + after)).round() as u32).clamp(1, n - 1);
        if k < n1 { towards(start, focus, n1, k) } else { away(focus, end, n - n1, k - n1) }
    }
}

/// Optical depths (Rayleigh, Mie, ozone) of a step at `height` (`SkyMaterial::depths`).
fn depths(a: &Air, height: f32, step: f32) -> Vec3 {
    let ozone = (1.0 - (height - 25_000.0).abs() / 15_000.0).max(0.0);
    Vec3::new((-height / a.rayleigh_height).exp() * step, (-height / a.mie_height).exp() * step, ozone * step)
}

fn transmittance(a: &Air, d: Vec3) -> Vec3 {
    let tau = a.rayleigh * d.x + a.mie_extinction * d.y + a.ozone * d.z;
    Vec3::new((-tau.x).exp(), (-tau.y).exp(), (-tau.z).exp())
}

fn scattered(a: &Air, d: Vec3) -> Vec3 {
    a.rayleigh * d.x + a.mie * d.y
}

/// Bilinear in a table of `cols`-wide rows of 3 at `off`, at fractional row u and column v.
fn bilinear3(s: &Scene, off: u32, rows: u32, cols: u32, u: f32, v: f32) -> Vec3 {
    let (i, j) = ((u as u32).min(rows - 2), (v as u32).min(cols - 2));
    let (fu, fv) = (u - i as f32, v - j as f32);
    let (r0, r1) = (off + 3 * (i * cols + j), off + 3 * ((i + 1) * cols + j));
    (tv3(s, r0) * (1.0 - fv) + tv3(s, r0 + 3) * fv) * (1.0 - fu) + (tv3(s, r1) * (1.0 - fv) + tv3(s, r1 + 3) * fv) * fu
}

/// `MultipleScattering::lookup`'s Ψ at `p`, or none if it is off.
fn multiple_at(s: &Scene, a: &Air, p: Vec3) -> Vec3 {
    if a.multiple == NO_AIR {
        return Vec3::ZERO;
    }
    let mu = (p - a.centre).normalize().dot(a.sun);
    let u = (altitude(a, p).max(0.0) / (a.top - a.earth)).sqrt().min(1.0) * (MS_ALTITUDES - 1) as f32;
    let v = (mu.clamp(-1.0, 1.0) + 1.0) / 2.0 * (MS_SUN_ANGLES - 1) as f32;
    bilinear3(s, a.multiple, MS_ALTITUDES, MS_SUN_ANGLES, u, v)
}

/// `SkyMaterial::sun_depths_at`: from the table, at the point where the line to the sun enters
/// the air if `p` is above it (none if it never does).
fn sun_depths_at(s: &Scene, a: &Air, p_in: Vec3) -> Vec3 {
    let mut p = p_in;
    if excess(p, a.centre, a.top_k) > 0.0 {
        let o = p - a.centre;
        let b = o.dot(a.sun);
        let disc = b * b - excess(p, a.centre, a.top_k);
        if b >= 0.0 || disc <= 0.0 {
            return Vec3::ZERO;
        }
        p += a.sun * (-b - disc.sqrt());
    }
    let up = (p - a.centre).normalize();
    let u = (altitude(a, p).max(0.0) / (a.top - a.earth)).sqrt().min(1.0) * (SUN_TABLE_ALTITUDES - 1) as f32;
    let v = (up.dot(a.sun).clamp(-1.0, 1.0) + 1.0) / 2.0 * (SUN_TABLE_ANGLES - 1) as f32;
    bilinear3(s, a.sun_table, SUN_TABLE_ALTITUDES, SUN_TABLE_ANGLES, u, v)
}

fn rayleigh_phase(mu: f32) -> f32 {
    3.0 / (16.0 * PI) * (1.0 + mu * mu)
}

fn mie_phase(mu: f32, g: f32) -> f32 {
    let g2 = g * g;
    3.0 / (8.0 * PI) * ((1.0 - g2) * (1.0 + mu * mu)) / ((2.0 + g2) * (1.0 + g2 - 2.0 * g * mu).powf(1.5))
}

/// `SkyMaterial::apply_phase`.
fn apply_phase(a: &Air, d: Vec3, rayleigh: Vec3, mie: Vec3, multiple: Vec3) -> Vec3 {
    let mu = d.dot(a.sun);
    (rayleigh * rayleigh_phase(mu) + mie * mie_phase(mu, a.g) + multiple) * a.brightness
}

/// `Air::scattering`: Rayleigh, Mie and multiple scattering along the view ray, before the
/// phase functions.
fn scattering(s: &Scene, a: &Air, o: Vec3, d: Vec3) -> (Vec3, Vec3, Vec3) {
    let (start, end) = match view_ray_span(a, o, d) {
        Some(span) => span,
        None => return (Vec3::ZERO, Vec3::ZERO, Vec3::ZERO),
    };
    let (mut rayleigh, mut mie, mut multiple) = (Vec3::ZERO, Vec3::ZERO, Vec3::ZERO);
    let mut depth = Vec3::ZERO;
    let mut k = 0;
    while k < SKY_STEPS {
        let (t, step) = span_sample(a, o, d, start, end, SKY_STEPS, k);
        let p = o + d * t;
        let here = depths(a, altitude(a, p), step);
        depth += here * 0.5;
        multiple += transmittance(a, depth) * scattered(a, here) * multiple_at(s, a, p);
        // The depths towards the sun from the table, as `Air::scattering` takes them.
        let lit = transmittance(a, depth + sun_depths_at(s, a, p));
        rayleigh += lit * here.x;
        mie += lit * here.y;
        depth += here * 0.5;
        k += 1;
    }
    (rayleigh * a.rayleigh, mie * a.mie, multiple)
}

/// One of `SkyViewLUT`'s slices, bilinear (`lookup_slice`).
fn lut_slice(s: &Scene, a: &Air, slice: u32, place: (UVec4, Vec4)) -> (Vec3, Vec3, Vec3) {
    let base = a.lut + slice * LUT_WIDTH * LUT_HEIGHT * 9;
    let (t, w) = (place.0 + UVec4::splat(base), place.1);
    // Rayleigh, Mie and multiple scattering, each bilinear.
    (lut_texels(s, t, w, 0), lut_texels(s, t, w, 3), lut_texels(s, t, w, 6))
}

/// Where a direction is in a slice of the table: its four texels, from the slice's start, and
/// their weights. The same in every slice, so found once for the two a lookup reads (its
/// arcsine and arctangent were a tenth of a simple scene's render when found for each).
fn lut_place(d: Vec3) -> (UVec4, Vec4) {
    let l = d.y.clamp(0.0, 1.0).asin();
    let v = (l / (PI / 2.0)).sqrt() * (LUT_HEIGHT - 1) as f32;
    let u = fract(d.z.atan2(d.x) / (2.0 * PI)) * LUT_WIDTH as f32;
    let x0 = (u.floor() as u32) % LUT_WIDTH;
    let y0 = (v.floor() as u32).min(LUT_HEIGHT - 2);
    let (x1, y1) = ((x0 + 1) % LUT_WIDTH, y0 + 1);
    let (fx, fy) = (u - u.floor(), v - y0 as f32);
    let t = UVec4::new(9 * (y0 * LUT_WIDTH + x0), 9 * (y0 * LUT_WIDTH + x1), 9 * (y1 * LUT_WIDTH + x0), 9 * (y1 * LUT_WIDTH + x1));
    (t, Vec4::new((1.0 - fx) * (1.0 - fy), fx * (1.0 - fy), (1.0 - fx) * fy, fx * fy))
}

fn lut_texels(s: &Scene, t: UVec4, w: Vec4, c: u32) -> Vec3 {
    tv3(s, t.x + c) * w.x + tv3(s, t.y + c) * w.y + tv3(s, t.z + c) * w.z + tv3(s, t.w + c) * w.w
}

/// The altitude of sky-view table `i`.
fn lut_altitude(s: &Scene, a: &Air, i: u32) -> f32 {
    at(s.tables, a.base + AIR_LUT_ALTITUDES + i)
}

/// `SkyViewLUT::lookup`: linear between the two tables about `altitude`; None above the top.
fn lut_lookup(s: &Scene, a: &Air, d: Vec3, altitude: f32) -> Option<(Vec3, Vec3, Vec3)> {
    if altitude > lut_altitude(s, a, LUT_SLICES - 1) {
        return None;
    }
    let aa = altitude.max(lut_altitude(s, a, 0));
    // The first table above `aa` (`partition_point`), at least the second, at most the last.
    let mut i = 0;
    while i < LUT_SLICES && lut_altitude(s, a, i) <= aa {
        i += 1;
    }
    let i = i.clamp(1, LUT_SLICES - 1);
    let (h0, h1) = (lut_altitude(s, a, i - 1), lut_altitude(s, a, i));
    let f = (aa - h0) / (h1 - h0);
    let place = lut_place(d);
    let (r0, m0, s0) = lut_slice(s, a, i - 1, place);
    let (r1, m1, s1) = lut_slice(s, a, i, place);
    Some((r0 * (1.0 - f) + r1 * f, m0 * (1.0 - f) + m1 * f, s0 * (1.0 - f) + s1 * f))
}

/// The light the air sends along the ray from `o` towards unit `d`, as the renderer's
/// `LUTSky::air_radiance` (or `SkyMaterial`'s, without tables): looked up above the horizon
/// below the highest table, integrated otherwise, and the same for its moonlight.
pub fn air_radiance(s: &Scene, record: u32, o: Vec3, d: Vec3) -> Vec3 {
    let mut out = Vec3::ZERO;
    let mut r = record;
    // The sky, then its moonlit copy: one call site of the integration.
    let mut n = 0;
    while r != NO_AIR && n < 2 {
        let a = load_air(s, r);
        let looked_up = if d.y < 0.0 || a.lut == NO_AIR { None } else { lut_lookup(s, &a, d, altitude(&a, o)) };
        let (rayleigh, mie, multiple) = match looked_up {
            Some(v) => v,
            None => scattering(s, &a, o, d),
        };
        out += apply_phase(&a, d, rayleigh, mie, multiple) * SKY_CALIBRATION;
        r = a.moon;
        n += 1;
    }
    out
}

/// `Air::segment`: for light reaching `o` along unit `d` from `distance` away, the fraction
/// the air between lets through, and the light it scatters in on the way.
fn segment(s: &Scene, record: u32, o: Vec3, d: Vec3, distance: f32) -> (Vec3, Vec3) {
    let a = load_air(s, record);
    let (start, end) = match view_ray_span(&a, o, d) {
        Some((start, end)) if start < distance => (start, end.min(distance)),
        _ => return (Vec3::ONE, Vec3::ZERO),
    };
    // Steps a quarter of the haze's scale height long, 4 to 32 (`Air::segment`).
    let steps = ((end - start) / (0.25 * a.mie_height)).ceil().clamp(4.0, SKY_STEPS as f32) as u32;
    let mut depth = Vec3::ZERO;
    let (mut rayleigh, mut mie, mut multiple) = (Vec3::ZERO, Vec3::ZERO, Vec3::ZERO);
    let mut k = 0;
    while k < steps {
        let (t, step) = span_sample(&a, o, d, start, end, steps, k);
        let p = o + d * t;
        let here = depths(&a, altitude(&a, p), step);
        depth += here * 0.5;
        multiple += transmittance(&a, depth) * scattered(&a, here) * multiple_at(s, &a, p);
        let lit = transmittance(&a, depth + sun_depths_at(s, &a, p));
        rayleigh += lit * here.x;
        mie += lit * here.y;
        depth += here * 0.5;
        k += 1;
    }
    let inscattered = apply_phase(&a, d, rayleigh * a.rayleigh, mie * a.mie, multiple) * SKY_CALIBRATION;
    (transmittance(&a, depth), inscattered)
}

/// The fraction of sunlight reaching `p` through the sun's air (`SkyMaterial::sun_transmittance`);
/// all of it without one.
pub fn sun_transmittance(s: &Scene, p: Vec3) -> Vec3 {
    let record = s.params.air.z;
    if record == NO_AIR {
        return Vec3::ONE;
    }
    let a = load_air(s, record);
    transmittance(&a, sun_depths_at(s, &a, p))
}

/// `SkyMaterial::transmittance_to_space`: the fraction of light from beyond the atmosphere
/// that crosses it to `o` along unit `d`; none through the ground.
fn transmittance_to_space(s: &Scene, record: u32, o: Vec3, d: Vec3) -> Vec3 {
    let a = load_air(s, record);
    if excess(o, a.centre, a.earth_k) > 0.0 && sphere_hit(o, d, a.centre, a.earth_k) >= 0.0 {
        return Vec3::ZERO;
    }
    let (start, end) = match view_ray_span(&a, o, d) {
        Some(span) => span,
        None => return Vec3::ONE,
    };
    let mut depth = Vec3::ZERO;
    let mut k = 0;
    while k < SKY_STEPS {
        let (t, step) = span_sample(&a, o, d, start, end, SKY_STEPS, k);
        depth += depths(&a, altitude(&a, o + d * t), step);
        k += 1;
    }
    transmittance(&a, depth)
}

/// What reaches `o` along unit `d` from beyond the scene: the sky's air, with space showing
/// through it where it could add more than its threshold (`SkyMaterial::space_seen`); space
/// alone; or the background's map.
pub fn background(s: &Scene, o: Vec3, d: Vec3) -> Vec3 {
    let (sky, space) = (s.params.air.x, s.params.air.w);
    if sky == NO_AIR && space == NO_AIR {
        return env_lookup(s, d);
    }
    let mut v = Vec3::ZERO;
    let mut through = Vec3::ONE;
    let mut with_space = space != NO_AIR;
    if sky != NO_AIR {
        v = air_radiance(s, sky, o, d);
        if with_space {
            let threshold = at(s.tables, space + SPACE_THRESHOLD);
            if space_bound(s, space, d) <= threshold * luminance(v) {
                with_space = false;
            } else {
                through = transmittance_to_space(s, sky, o, d);
                with_space = through.max_element() > 0.0;
            }
        }
    }
    if with_space {
        v += space_radiance(s, space, d) * through;
    }
    v
}

// ---- Space, as `procedural::space` (in f32). ----

/// Where space's parts are (`SPACE_TABLES`): the stars', the Milky Way's, the nebulae's
/// and how many, the galaxies' and how many.
fn space_tables(s: &Scene, space: u32) -> (u32, u32, u32, u32, u32, u32) {
    let t = space + SPACE_TABLES;
    (at(s.tables, t + 1).to_bits(), at(s.tables, t + 2).to_bits(), at(s.tables, t + 3).to_bits(),
     at(s.tables, t + 4).to_bits(), at(s.tables, t + 5).to_bits(), at(s.tables, t + 6).to_bits())
}

fn luminance(c: Vec3) -> f32 {
    0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Galactic longitude and latitude of unit `d` (`GalacticFrame::coordinates`).
fn galactic(s: &Scene, space: u32, d: Vec3) -> (f32, f32) {
    let (centre, pole, east) = (tv3(s, space + SPACE_FRAME), tv3(s, space + SPACE_FRAME + 3), tv3(s, space + SPACE_FRAME + 6));
    let b = d.dot(pole).clamp(-1.0, 1.0).asin();
    (d.dot(east).atan2(d.dot(centre)), b)
}

/// `PerlinNoise::noise`, with the permutation table at `perm`.
fn perlin(s: &Scene, perm: u32, p: Vec3) -> f32 {
    let f = Vec3::new(p.x.floor(), p.y.floor(), p.z.floor());
    let xi = ((f.x as i32) & 255) as u32;
    let yi = ((f.y as i32) & 255) as u32;
    let zi = ((f.z as i32) & 255) as u32;
    let (x, y, z) = (p.x - f.x, p.y - f.y, p.z - f.z);
    let fade = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (u, v, w) = (fade(x), fade(y), fade(z));
    let a = perm_at(s, perm, xi) + yi;
    let aa = perm_at(s, perm, a) + zi;
    let ab = perm_at(s, perm, a + 1) + zi;
    let b = perm_at(s, perm, xi + 1) + yi;
    let ba = perm_at(s, perm, b) + zi;
    let bb = perm_at(s, perm, b + 1) + zi;
    let g1 = grad(perm_at(s, perm, aa), x, y, z);
    let g2 = grad(perm_at(s, perm, ba), x - 1.0, y, z);
    let g3 = grad(perm_at(s, perm, ab), x, y - 1.0, z);
    let g4 = grad(perm_at(s, perm, bb), x - 1.0, y - 1.0, z);
    let g5 = grad(perm_at(s, perm, aa + 1), x, y, z - 1.0);
    let g6 = grad(perm_at(s, perm, ba + 1), x - 1.0, y, z - 1.0);
    let g7 = grad(perm_at(s, perm, ab + 1), x, y - 1.0, z - 1.0);
    let g8 = grad(perm_at(s, perm, bb + 1), x - 1.0, y - 1.0, z - 1.0);
    let lerp = |a: f32, b: f32, t: f32| a + t * (b - a);
    let (l1, l2, l3, l4) = (lerp(g1, g2, u), lerp(g3, g4, u), lerp(g5, g6, u), lerp(g7, g8, u));
    lerp(lerp(l1, l2, v), lerp(l3, l4, v), w)
}

fn perm_at(s: &Scene, perm: u32, i: u32) -> u32 {
    at(s.tables, perm + i) as u32
}

/// `PerlinNoise::grad`: one of the 12 edge directions of a cube, by `hash` % 12, dotted with
/// (x, y, z).
fn grad(hash: u32, x: f32, y: f32, z: f32) -> f32 {
    let h = hash % 12;
    let first = if h & 1 == 0 { 1.0 } else { -1.0 };
    let second = if h & 2 == 0 { 1.0 } else { -1.0 };
    if h < 4 {
        first * x + second * y
    } else if h < 8 {
        first * x + second * z
    } else {
        first * y + second * z
    }
}

/// `SeededNoise::fbm`: octaves of noise displaced by `offset`, each rotated, at twice the
/// frequency and half the amplitude.
fn fbm(s: &Scene, space: u32, offset: Vec3, p: Vec3, octaves: u32) -> f32 {
    let perm = at(s.tables, space + SPACE_TABLES).to_bits();
    let (r0, r1, r2) = (tv3(s, space + SPACE_ROTATION), tv3(s, space + SPACE_ROTATION + 3), tv3(s, space + SPACE_ROTATION + 6));
    let (mut sum, mut amplitude, mut total, mut q) = (0.0, 1.0, 0.0, p);
    let mut k = 0;
    while k < octaves {
        sum += perlin(s, perm, q + offset) * amplitude;
        total += amplitude;
        amplitude *= 0.5;
        q = Vec3::new(r0.dot(q), r1.dot(q), r2.dot(q)) * 2.03;
        k += 1;
    }
    if total > 0.0 { sum / total } else { 0.0 }
}

/// Where `warped_fbm` samples the three fields that displace its point: the `g`th.
fn warp_offset(g: u32) -> Vec3 {
    if g == 0 { Vec3::new(1.7, 9.2, 3.1) } else if g == 1 { Vec3::new(8.3, 2.8, 5.4) } else { Vec3::new(4.6, 7.1, 0.9) }
}

/// Coordinate `i` of `d` (no indexing by a variable, which logical SPIR-V can't do).
fn component(d: Vec3, i: u32) -> f32 {
    if i == 0 { d.x } else if i == 1 { d.y } else { d.z }
}

/// The cells of the stars that may show in unit `d` (`Stars::neighbourhood`), each passed to
/// `cell` as its index; `total` adds what it returns.
fn star_cells(s: &Scene, stars: u32, d: Vec3, want_bound: bool) -> Vec3 {
    let sigma = at(s.tables, stars);
    let n = at(s.tables, stars + 1).to_bits();
    let (starts, data, flux) = (at(s.tables, stars + 2).to_bits(), at(s.tables, stars + 3).to_bits(), at(s.tables, stars + 4).to_bits());
    let reach = 4.0 * sigma;
    let norm = 1.0 / (2.0 * PI * sigma * sigma);
    let mut sum = Vec3::ZERO;
    let mut face = 0;
    while face < 6 {
        let (axis, sign) = (face / 2, if face % 2 == 0 { 1.0 } else { -1.0 });
        let along = component(d, axis) * sign;
        let margin = 3.0 * reach;
        if along > 0.0 {
            let (u, v) = (component(d, (axis + 1) % 3) / along, component(d, (axis + 2) % 3) / along);
            if u.abs() <= 1.0 + margin && v.abs() <= 1.0 + margin {
                let ci = (((u + 1.0) / 2.0 * n as f32).floor() as i32).clamp(0, n as i32 - 1);
                let cj = (((v + 1.0) / 2.0 * n as f32).floor() as i32).clamp(0, n as i32 - 1);
                let mut i = (ci - 1).max(0);
                while i <= (ci + 1).min(n as i32 - 1) {
                    let mut j = (cj - 1).max(0);
                    while j <= (cj + 1).min(n as i32 - 1) {
                        let cell = (face * n + i as u32) * n + j as u32;
                        if want_bound {
                            sum.x += at(s.tables, flux + cell);
                        } else {
                            let (first, last) = (at(s.tables, starts + cell).to_bits(), at(s.tables, starts + cell + 1).to_bits());
                            let mut k = first;
                            while k < last {
                                let (dir, c) = (tv3(s, data + 6 * k), tv3(s, data + 6 * k + 3));
                                let r = d - dir;
                                let r2 = r.dot(r);
                                if r2 < reach * reach {
                                    sum += c * (norm * (-r2 / (2.0 * sigma * sigma)).exp());
                                }
                                k += 1;
                            }
                        }
                        j += 1;
                    }
                    i += 1;
                }
            }
        }
        face += 1;
    }
    if want_bound { Vec3::splat(sum.x * norm) } else { sum }
}

/// `milky_way::profile`: the disc's and the bulge's glow at (l, b).
fn milky_profile(l: f32, b: f32) -> (f32, f32) {
    let scale = 0.06 + 0.05 * l.abs() / PI;
    let disc = (-b.abs() / scale).exp() * (0.3 + 0.7 * (-(l / 1.4) * (l / 1.4)).exp());
    let bulge = 1.3 * (-(l * l + (b / 0.75) * (b / 0.75)) / (2.0 * 0.2 * 0.2)).exp();
    (disc, bulge)
}

/// A bound on space's luminance in unit `d` (`Space::bound`).
fn space_bound(s: &Scene, space: u32, d: Vec3) -> f32 {
    let (stars, milky, nebulae, n_nebulae, galaxies, n_galaxies) = space_tables(s, space);
    let (l, b) = galactic(s, space, d);
    let mut total = 0.0;
    if stars != NO_AIR {
        total += star_cells(s, stars, d, true).x;
    }
    if milky != NO_AIR {
        let (disc, bulge) = milky_profile(l, b);
        total += at(s.tables, milky) * (disc + bulge) * 4.73;
    }
    let mut k = 0;
    while k < n_nebulae {
        let r = nebulae + k * NEBULA_SIZE;
        if d.dot(tv3(s, r + 1)) >= at(s.tables, r + 5) {
            let kind = at(s.tables, r) as u32;
            let scale = if kind == 0 { 1.8 } else if kind == 1 { 1.0 } else if kind == 2 { 4.7 } else { 0.0 };
            total += at(s.tables, r + 6) * scale;
        }
        k += 1;
    }
    let mut k = 0;
    while k < n_galaxies {
        let r = galaxies + k * GALAXY_SIZE;
        if d.dot(tv3(s, r + 1)) >= at(s.tables, r + 5) {
            let spiral = at(s.tables, r) < 0.5;
            total += at(s.tables, r + 6) * if spiral { 1.0 + 4.0 * 0.12 * (1.0 + 1.8 * 2.2) } else { 1.0 };
        }
        k += 1;
    }
    total * at(s.tables, space + SPACE_BRIGHTNESS)
}

/// The radiance from space in unit `d` (`Space::radiance`): stars, the Milky Way's glow and
/// galaxies behind the dust, reddened by it, and the nebulae's light in front.
fn space_radiance(s: &Scene, space: u32, d: Vec3) -> Vec3 {
    let (stars, milky, nebulae, n_nebulae, galaxies, n_galaxies) = space_tables(s, space);
    let (l, b) = galactic(s, space, d);
    let mut behind = Vec3::ZERO;
    let mut tau = 0.0;
    if stars != NO_AIR {
        behind += star_cells(s, stars, d, false);
    }
    if milky != NO_AIR {
        let (brightness, dust) = (at(s.tables, milky), at(s.tables, milky + 1));
        let (disc_colour, bulge_colour) = (tv3(s, milky + 2), tv3(s, milky + 5));
        let (noise, dust_noise) = (tv3(s, milky + 8), tv3(s, milky + 11));
        // Its noise, in one call of fbm (rust-gpu inlines each call): the glow's two fields of
        // clouds (passes 0-1), the dust lane's offset (2), and the dust's two warped fields
        // (3-6 and 7-10: three fields that displace it, then the field itself; `warped_fbm`).
        let glows = brightness > 0.0;
        let dusty = dust > 0.0 && b.abs() <= 0.8;
        let (mut clouds, mut offset, mut fields) = (1.0, 0.0, Vec3::ZERO);
        let (mut qa, mut qb) = (Vec3::ZERO, Vec3::ZERO);
        let mut k = if glows { 0 } else { 2 };
        let end = if dusty { 11 } else { 2 };
        while k < end {
            let (field, p, octaves) = if k < 2 {
                (noise, d * if k == 0 { 4.0 } else { 23.0 }, 4)
            } else if k == 2 {
                (dust_noise, d * 1.5 + Vec3::splat(5.0), 3)
            } else {
                let second = k >= 7;
                let g = if second { k - 7 } else { k - 3 };
                let base = if second { d * 11.0 + Vec3::new(-3.0, 1.0, 7.0) } else { d * 7.0 };
                if g < 3 {
                    (dust_noise, base + warp_offset(g), 4)
                } else if second {
                    (dust_noise, base + qb, 5)
                } else {
                    (dust_noise, base + qa * 1.1, 7)
                }
            };
            let v = fbm(s, space, field, p, octaves);
            if k == 0 { clouds += 1.5 * v; } else if k == 1 { clouds += 0.8 * v; } else if k == 2 { offset = v; }
            else if k == 3 { qa.x = v; } else if k == 4 { qa.y = v; } else if k == 5 { qa.z = v; } else if k == 6 { fields.x = v; }
            else if k == 7 { qb.x = v; } else if k == 8 { qb.y = v; } else if k == 9 { qb.z = v; } else { fields.y = v; }
            k += 1;
        }
        // The glow (`MilkyWay::glow`).
        if glows {
            let (disc, bulge) = milky_profile(l, b);
            behind += (disc_colour * disc + bulge_colour * bulge) * (clouds.max(0.1).powf(1.3) * brightness);
        }
        // The dust (`MilkyWay::dust`).
        if dusty {
            let offset = 0.025 * offset;
            let width = 0.045 + 0.03 * l.abs() / PI;
            let lane = (-((b - offset) / width) * ((b - offset) / width)).exp();
            let filaments = smoothstep(0.0, 0.3, fields.x);
            let centre = 0.5 + 0.9 * (-(l / 1.5) * (l / 1.5)).exp();
            let clouds = (-(b / 0.3) * (b / 0.3)).exp() * smoothstep(0.25, 0.45, fields.y);
            tau += dust * (lane * (0.15 + 3.0 * filaments) * centre + 1.2 * clouds);
        }
    }
    let mut k = 0;
    while k < n_galaxies {
        behind += galaxy_radiance(s, space, galaxies + k * GALAXY_SIZE, d);
        k += 1;
    }
    let mut front = Vec3::ZERO;
    let mut k = 0;
    while k < n_nebulae {
        let (light, depth) = nebula_sample(s, space, nebulae + k * NEBULA_SIZE, d);
        front += light;
        tau += depth;
        k += 1;
    }
    let reddened = if tau <= 0.0 { Vec3::ONE } else { Vec3::new((-tau * 0.81).exp(), (-tau).exp(), (-tau * 1.25).exp()) };
    (behind * reddened + front) * at(s.tables, space + SPACE_BRIGHTNESS)
}

/// `nebula::colour`: a colour of unit luminance.
fn unit_colour(c: Vec3) -> Vec3 {
    c / luminance(c)
}

/// `Nebula::sample`: its light in unit `d`, and the optical depth of its dust. Each kind's
/// fields come from one call of warped fbm and one of fbm, with the kind's parameters.
fn nebula_sample(s: &Scene, space: u32, r: u32, d: Vec3) -> (Vec3, f32) {
    let kind = at(s.tables, r) as u32;
    let centre = tv3(s, r + 1);
    let (radius, cos_reach, brightness, dust) = (at(s.tables, r + 4), at(s.tables, r + 5), at(s.tables, r + 6), at(s.tables, r + 7));
    let (axis0, axis1) = (tv3(s, r + 8), tv3(s, r + 11));
    let (elongation, noise) = (at(s.tables, r + 14), tv3(s, r + 15));
    let c = d.dot(centre);
    if c < cos_reach {
        return (Vec3::ZERO, 0.0);
    }
    let w = d / c - centre;
    let (x, y) = (w.dot(axis0) / (radius * elongation), w.dot(axis1) / radius);
    let rr = (x * x + y * y).sqrt();
    let p = Vec3::new(x, y, 0.0) * 2.2;
    // Its noise, in one call of fbm: the ragged edge (pass 0); the gas of emission, reflection
    // and dark nebulae, warped (1-4, `warped_fbm`); a second field, emission's lanes or a
    // planetary nebula's wobble (5).
    let (gp, strength, gas_octaves) = if kind == 0 { (p, 1.2, 6) } else if kind == 1 { (p * 0.7, 0.8, 5) } else { (p, 1.0, 6) };
    let (sp, second_octaves) = if kind == 0 { (p * 1.7 + Vec3::new(-7.0, 2.0, 5.0), 5) } else { (p * 1.5, 4) };
    let (mut edge_field, mut gas_field, mut second) = (0.0, 0.0, 0.0);
    let mut q = Vec3::ZERO;
    let mut k = 0;
    while k < 6 {
        let wanted = k == 0 || (k <= 4 && kind != 2) || (k == 5 && (kind == 0 || kind == 2));
        if wanted {
            let (at_p, octaves) = if k == 0 {
                (p * 0.8 + Vec3::splat(3.0), 3)
            } else if k < 4 {
                (gp + warp_offset(k - 1), 4)
            } else if k == 4 {
                (gp + q * strength, gas_octaves)
            } else {
                (sp, second_octaves)
            };
            let v = fbm(s, space, noise, at_p, octaves);
            if k == 0 { edge_field = v; } else if k == 1 { q.x = v; } else if k == 2 { q.y = v; } else if k == 3 { q.z = v; }
            else if k == 4 { gas_field = v; } else { second = v; }
        }
        k += 1;
    }
    let edge = rr * (1.0 + 0.45 * edge_field);
    let h_alpha = unit_colour(Vec3::new(1.0, 0.12, 0.22));
    let o_iii = unit_colour(Vec3::new(0.1, 0.85, 0.75));
    if kind == 0 {
        let gas = smoothstep(-0.25, 0.45, gas_field);
        let envelope = smoothstep(1.05, 0.2, edge);
        let density = gas * envelope;
        let core = smoothstep(0.65, 0.0, edge) * gas;
        let lanes = smoothstep(0.1, 0.45, second) * envelope;
        let light = h_alpha * density + o_iii * (0.8 * core * core);
        (light * (brightness * (-2.0 * lanes).exp()), dust * lanes)
    } else if kind == 1 {
        let gas = smoothstep(-0.3, 0.5, gas_field);
        let density = gas * smoothstep(1.0, 0.0, edge).powf(1.5);
        (unit_colour(Vec3::new(0.35, 0.55, 1.0)) * (brightness * density), dust * density)
    } else if kind == 2 {
        let wobbled = rr * (1.0 + 0.15 * second);
        let shell = (-((wobbled - 0.65) / 0.18) * ((wobbled - 0.65) / 0.18)).exp();
        let inside = smoothstep(0.75, 0.2, wobbled);
        let star = (-(rr / 0.04) * (rr / 0.04)).exp() * 3.0;
        ((h_alpha * shell + o_iii * (0.7 * inside) + Vec3::splat(star)) * brightness, 0.0)
    } else {
        let thick = smoothstep(-0.2, 0.4, gas_field) * smoothstep(1.0, 0.3, edge);
        (Vec3::ZERO, dust * thick)
    }
}

/// `Galaxy::radiance`: its light in unit `d`.
fn galaxy_radiance(s: &Scene, space: u32, r: u32, d: Vec3) -> Vec3 {
    let elliptical = at(s.tables, r) > 0.5;
    let centre = tv3(s, r + 1);
    let (radius, cos_reach, brightness) = (at(s.tables, r + 4), at(s.tables, r + 5), at(s.tables, r + 6));
    let c = d.dot(centre);
    if c < cos_reach {
        return Vec3::ZERO;
    }
    let (normal, disc0, disc1, sky0, sky1) = (tv3(s, r + 7), tv3(s, r + 10), tv3(s, r + 13), tv3(s, r + 16), tv3(s, r + 19));
    let (axis_ratio, arms, pitch, phase, noise) = (at(s.tables, r + 22), at(s.tables, r + 23), at(s.tables, r + 24), at(s.tables, r + 25), tv3(s, r + 26));
    let w = (d / c - centre) / radius;
    let old = unit_colour(Vec3::new(1.0, 0.84, 0.64));
    let young = unit_colour(Vec3::new(0.7, 0.82, 1.0));
    if elliptical {
        let (x, y) = (w.dot(sky0), w.dot(sky1) / axis_ratio);
        let rr = (x * x + y * y).sqrt();
        return old * (brightness * (-2.5 * (rr / 0.3).powf(0.7)).exp());
    }
    let facing0 = normal.dot(centre);
    let facing = if facing0.abs() < 0.12 { if facing0 < 0.0 { -0.12 } else { 0.12 } } else { facing0 };
    let p = w - centre * (normal.dot(w) / facing);
    let (x, y) = (p.dot(disc0), p.dot(disc1));
    let rho = (x * x + y * y).sqrt();
    let theta = y.atan2(x);
    let wind = arms * (theta - (rho + 0.03).ln() / pitch) + phase;
    let arm = (0.5 + 0.5 * wind.cos()).powi(3) * facing.abs().sqrt();
    let knots = (1.0 + 1.2 * fbm(s, space, noise, Vec3::new(x, y, 0.0) * 9.0, 4)).max(0.0);
    let disc = (-rho / 0.28).exp() * smoothstep(1.15, 0.8, rho) * (1.0 / facing.abs()).min(4.0) * 0.12;
    let r_sky = w.length();
    let bulge = (-r_sky / 0.06).exp();
    let across = w.dot(sky1);
    let lane = 1.0 - 0.75 * (1.0 - facing.abs()) * (1.0 - facing.abs()) * (-(across / 0.035) * (across / 0.035)).exp() * (-r_sky / 0.7).exp();
    (old * (disc * (0.6 + 0.4 * (1.0 - arm)) + bulge) + young * (disc * arm * 1.8 * knots)) * (brightness * lane)
}

pub fn space_radiance_at(s: &Scene, d: Vec3) -> Vec3 {
    space_radiance(s, s.params.air.w, d)
}

pub fn space_bound_at(s: &Scene, d: Vec3) -> f32 {
    space_bound(s, s.params.air.w, d)
}

pub fn aerial_segment(s: &Scene, o: Vec3, d: Vec3, distance: f32) -> (Vec3, Vec3) {
    segment(s, s.params.air.y, o, d, distance)
}

// ---- Scattering. ----

fn reflect_about(v: Vec3, n: Vec3) -> Vec3 {
    v - n * 2.0 * n.dot(v)
}

fn schlick(cosine: f32, ior: f32) -> f32 {
    let r0 = ((1.0 - ior) / (1.0 + ior)).powi(2);
    r0 + (1.0 - r0) * (1.0 - cosine).powi(5)
}

/// `functions::fresnel_reflectance`.
pub fn fresnel_reflectance(cos_i: f32, ni_over_nt: f32, ior: f32) -> f32 {
    let sin2_t = ni_over_nt * ni_over_nt * (1.0 - cos_i * cos_i);
    if sin2_t >= 1.0 {
        return 1.0;
    }
    let cos_t = (1.0 - sin2_t).sqrt();
    schlick(cos_i.min(cos_t), ior)
}

/// Complex numbers, three at a time (one per colour channel): (real, imaginary).
type C3 = (Vec3, Vec3);

fn cmul(a: C3, b: C3) -> C3 {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

fn norm2(a: C3) -> Vec3 {
    a.0 * a.0 + a.1 * a.1
}

fn sqrt3(v: Vec3) -> Vec3 {
    Vec3::new(v.x.max(0.0).sqrt(), v.y.max(0.0).sqrt(), v.z.max(0.0).sqrt())
}

/// `ggx::conductor_reflectance` for each channel of a conductor with complex index of
/// refraction `eta` + i `k`, complex arithmetic spelled out. All three channels at once, so the
/// kernel has one copy of this rather than three.
pub fn conductor_reflectance3(cos_in: f32, eta: Vec3, k: Vec3) -> Vec3 {
    let cos_i = Vec3::splat(cos_in.clamp(0.0, 1.0));
    let sin2_i = Vec3::ONE - cos_i * cos_i;
    let n2 = cmul((eta, k), (eta, k));
    let d = norm2(n2);
    // sin²t = sin²i / n², cos t = √(1 - sin²t), principal root.
    let z = (Vec3::ONE - sin2_i * n2.0 / d, sin2_i * n2.1 / d);
    let r = sqrt3(norm2(z));
    let mut ct = (sqrt3((r + z.0) / 2.0), sqrt3((r - z.0) / 2.0));
    ct.1 = Vec3::new(
        if z.1.x < 0.0 { -ct.1.x } else { ct.1.x },
        if z.1.y < 0.0 { -ct.1.y } else { ct.1.y },
        if z.1.z < 0.0 { -ct.1.z } else { ct.1.z },
    );
    let a = (eta * cos_i, k * cos_i);
    let nct = cmul((eta, k), ct);
    let tiny = Vec3::splat(1e-30);
    let rp = norm2((a.0 - ct.0, a.1 - ct.1)) / norm2((a.0 + ct.0, a.1 + ct.1)).max(tiny);
    let rs = norm2((cos_i - nct.0, -nct.1)) / norm2((cos_i + nct.0, nct.1)).max(tiny);
    (rp + rs) / 2.0
}

/// One channel of `conductor_reflectance3`.
pub fn conductor_reflectance(cos_in: f32, eta: f32, k: f32) -> f32 {
    conductor_reflectance3(cos_in, Vec3::splat(eta), Vec3::splat(k)).x
}

/// A BSDF at a hit: kind 0 Lambert, 1 GGX, 2 plastic (GGX coat over Lambert); Fresnel 0
/// Schlick (`albedo` is F0), 1 dielectric (`ior`), 2 conductor (`albedo` eta, `k`).
#[derive(Copy, Clone)]
pub struct Lobe {
    pub kind: u32,
    pub fresnel: u32,
    pub alpha: f32,
    pub ior: f32,
    pub albedo: Vec3,
    pub k: Vec3,
    pub base: Vec3,
    pub n: Vec3,
    pub t: Vec3,
    pub b: Vec3,
    /// A diffuse lobe's roughness: Oren and Nayar's σ in radians (`bsdf::OrenNayarBSDF`), 0
    /// for Lambertian.
    pub sigma: f32,
}

/// `ocean::fresnel`: the reflectance of unpolarised light from air onto water.
fn water_fresnel(cos_i: f32) -> f32 {
    let cos_i = cos_i.clamp(0.0, 1.0);
    let sin_t = (1.0 - cos_i * cos_i).sqrt() / WATER_INDEX;
    let cos_t = (1.0 - sin_t * sin_t).max(0.0).sqrt();
    let rs = (cos_i - WATER_INDEX * cos_t) / (cos_i + WATER_INDEX * cos_t);
    let rp = (WATER_INDEX * cos_i - cos_t) / (WATER_INDEX * cos_i + cos_t);
    (rs * rs + rp * rp) / 2.0
}

/// `PhysicalOcean::ripple_density`: Beckmann's distribution of the ripples' normals `m` about
/// `n`, of mean square slope `roughness`.
fn ripple_density(n: Vec3, m: Vec3, roughness: f32) -> f32 {
    let c = n.dot(m);
    if c <= 0.0 {
        return 0.0;
    }
    let tan2 = (1.0 - c * c) / (c * c);
    (-tan2 / roughness).exp() / (PI * roughness * c * c * c * c)
}

fn basis(n: Vec3) -> (Vec3, Vec3) {
    // Duff et al.'s orthonormal basis.
    let s = if n.z >= 0.0 { 1.0 } else { -1.0 };
    let a = -1.0 / (s + n.z);
    let b = n.x * n.y * a;
    (Vec3::new(1.0 + s * n.x * n.x * a, s * b, -s * n.x), Vec3::new(b, s + n.y * n.y * a, -n.y))
}

impl Lobe {
    pub fn new(kind: u32, n: Vec3) -> Lobe {
        let (t, b) = basis(n);
        Lobe { kind, fresnel: 0, alpha: 1.0, ior: 1.5, albedo: Vec3::ZERO, k: Vec3::ZERO, base: Vec3::ZERO, n, t, b, sigma: 0.0 }
    }

    fn local(&self, v: Vec3) -> Vec3 {
        Vec3::new(v.dot(self.t), v.dot(self.b), v.dot(self.n))
    }

    fn world(&self, v: Vec3) -> Vec3 {
        self.t * v.x + self.b * v.y + self.n * v.z
    }

    fn fresnel(&self, cos: f32) -> Vec3 {
        if self.fresnel == 0 {
            let k = (1.0 - cos).max(0.0).powi(5);
            self.albedo * (1.0 - k) + Vec3::splat(k)
        } else if self.fresnel == 1 {
            Vec3::splat(fresnel_reflectance(cos, 1.0 / self.ior, self.ior))
        } else {
            conductor_reflectance3(cos, self.albedo, self.k)
        }
    }

    fn ggx_d(&self, m: Vec3) -> f32 {
        if m.z <= 0.0 {
            return 0.0;
        }
        let a2 = self.alpha * self.alpha;
        let k = (a2 - 1.0) * m.z * m.z + 1.0;
        a2 / (PI * k * k)
    }

    fn ggx_lambda(&self, w: Vec3) -> f32 {
        let cos2 = w.z * w.z;
        if cos2 >= 1.0 {
            return 0.0;
        }
        let a2tan2 = self.alpha * self.alpha * (w.x * w.x + w.y * w.y) / cos2;
        ((1.0 + a2tan2).sqrt() - 1.0) / 2.0
    }

    /// The microfacet lobe's f |cos θ_i| and density, sharing their terms.
    fn ggx_eval_pdf(&self, wo: Vec3, wi: Vec3) -> (Vec3, f32) {
        let (o, i) = (self.local(wo), self.local(wi));
        if o.z <= 0.0 || i.z <= 0.0 {
            return (Vec3::ZERO, 0.0);
        }
        let h = (o + i).normalize();
        let d = self.ggx_d(h);
        let lo = self.ggx_lambda(o);
        let g2 = 1.0 / (1.0 + lo + self.ggx_lambda(i));
        (self.fresnel(o.dot(h)) * (g2 * d / (4.0 * o.z)), d / (1.0 + lo) / (4.0 * o.z))
    }

    /// Heitz's sampling of visible normals (`GGX::sample_visible_normal`); zero if none.
    fn ggx_sample(&self, wo: Vec3, u1: f32, u2: f32) -> Vec3 {
        let o = self.local(wo);
        if o.z <= 0.0 {
            return Vec3::ZERO;
        }
        let vh = Vec3::new(self.alpha * o.x, self.alpha * o.y, o.z).normalize();
        let lensq = vh.x * vh.x + vh.y * vh.y;
        let t1 = if lensq > 0.0 { Vec3::new(-vh.y, vh.x, 0.0) / lensq.sqrt() } else { Vec3::X };
        let t2 = vh.cross(t1);
        let r = u1.sqrt();
        let phi = 2.0 * PI * u2;
        let p1 = r * phi.cos();
        let sv = 0.5 * (1.0 + vh.z);
        let p2 = (1.0 - sv) * (1.0 - p1 * p1).max(0.0).sqrt() + sv * r * phi.sin();
        let nh = t1 * p1 + t2 * p2 + vh * (1.0 - p1 * p1 - p2 * p2).max(0.0).sqrt();
        let m = Vec3::new(self.alpha * nh.x, self.alpha * nh.y, nh.z.max(0.0)).normalize();
        let i = m * (2.0 * o.dot(m)) - o;
        if i.z <= 0.0 {
            return Vec3::ZERO;
        }
        self.world(i)
    }

    fn lambert_eval(&self, albedo: Vec3, wi: Vec3) -> Vec3 {
        let c = wi.dot(self.n);
        if c <= 0.0 { Vec3::ZERO } else { albedo * (c / PI) }
    }

    /// Oren and Nayar's factor on a Lambertian lobe (`bsdf::OrenNayarBSDF::factor`): A + B
    /// max(0, cos(φ_i - φ_o)) sin α tan β; 1 where `sigma` is 0.
    fn oren_nayar(&self, wo: Vec3, wi: Vec3) -> f32 {
        if self.sigma <= 0.0 {
            return 1.0;
        }
        let s2 = self.sigma * self.sigma;
        let a = 1.0 - s2 / (2.0 * (s2 + 0.33));
        let b = 0.45 * s2 / (s2 + 0.09);
        let n = self.n;
        let (cos_i, cos_o) = (wi.dot(n).clamp(-1.0, 1.0), wo.dot(n).clamp(-1.0, 1.0));
        let (sin_i, sin_o) = ((1.0 - cos_i * cos_i).max(0.0).sqrt(), (1.0 - cos_o * cos_o).max(0.0).sqrt());
        let (pi, po) = (wi - n * cos_i, wo - n * cos_o);
        let cos_phi = if sin_i > 1e-4 && sin_o > 1e-4 { (pi.dot(po) / (sin_i * sin_o)).max(0.0) } else { 0.0 };
        let (sin_alpha, tan_beta) = if cos_i.abs() > cos_o.abs() {
            (sin_o, sin_i / cos_i.abs().max(1e-9))
        } else {
            (sin_i, sin_o / cos_o.abs().max(1e-9))
        };
        a + b * cos_phi * sin_alpha * tan_beta
    }

    fn coat_share(&self, wo: Vec3) -> f32 {
        fresnel_reflectance(wo.dot(self.n).max(0.0), 1.0 / self.ior, self.ior)
    }

    /// f |cos θ_i| and the density of sampling `wi`, together: the kernel evaluates a lobe
    /// at as few places as it can, since each is inlined.
    pub fn eval_pdf(&self, wo: Vec3, wi: Vec3) -> (Vec3, f32) {
        let c = wi.dot(self.n);
        let cos_pdf = c.max(0.0) / PI;
        if self.kind == 0 {
            return (self.lambert_eval(self.albedo, wi) * self.oren_nayar(wo, wi), cos_pdf);
        }
        let (f, pdf) = self.ggx_eval_pdf(wo, wi);
        if self.kind == 1 {
            return (f, pdf);
        }
        // The coat, plus the base dimmed by what the coat reflects; each sampled in proportion.
        let share = self.coat_share(wo);
        (f + self.lambert_eval(self.base, wi) * (1.0 - share), share * pdf + (1.0 - share) * cos_pdf)
    }

    /// f |cos θ_i|.
    pub fn eval(&self, wo: Vec3, wi: Vec3) -> Vec3 {
        self.eval_pdf(wo, wi).0
    }

    pub fn pdf(&self, wo: Vec3, wi: Vec3) -> f32 {
        self.eval_pdf(wo, wi).1
    }

    /// A direction, or zero if none.
    fn sample(&self, wo: Vec3, u1: f32, u2: f32, u3: f32) -> Vec3 {
        if self.kind == 0 || (self.kind == 2 && u3 >= self.coat_share(wo)) {
            cosine_sample(self.n, u1, u2)
        } else {
            self.ggx_sample(wo, u1, u2)
        }
    }
}

fn uniform_sphere(u: f32, v: f32) -> Vec3 {
    let theta = u * 2.0 * PI;
    let z = 2.0 * v - 1.0;
    let sn = (1.0 - z * z).max(0.0).sqrt();
    Vec3::new(sn * theta.cos(), sn * theta.sin(), z)
}

fn cosine_sample(n: Vec3, u: f32, v: f32) -> Vec3 {
    let d = n + uniform_sphere(u, v);
    if d.length() < 1e-6 { n } else { d.normalize() }
}

pub fn power_heuristic(p: f32, q: f32) -> f32 {
    if p >= INF {
        return 1.0;
    }
    let (p2, q2) = (p * p, q * q);
    if p2 + q2 == 0.0 { 0.0 } else { p2 / (p2 + q2) }
}

/// Field `k` of the covers at corners `c`, by barycentric weights `w`.
fn cover_field(s: &Scene, covers: u32, c: UVec4, w: Vec3, k: u32) -> f32 {
    at(s.tables, covers + c.x * COVER_SIZE + k) * w.x + at(s.tables, covers + c.y * COVER_SIZE + k) * w.y
        + at(s.tables, covers + c.z * COVER_SIZE + k) * w.z
}

/// Field `k` of the covers weighted by their coated shares as well (a coat's refractive index
/// and roughness, which only the coated part of the ground has), as the renderer's `Baked::mix`.
fn coated_field(s: &Scene, covers: u32, c: UVec4, w: Vec3, k: u32) -> f32 {
    let coat = Vec3::new(at(s.tables, covers + c.x * COVER_SIZE + 5), at(s.tables, covers + c.y * COVER_SIZE + 5), at(s.tables, covers + c.z * COVER_SIZE + 5)) * w;
    let total = coat.x + coat.y + coat.z;
    if total <= 0.0 {
        return cover_field(s, covers, c, w, k);
    }
    cover_field(s, covers, c, coat / total, k)
}

/// A ground shaded at its vertices (`MAT_GROUND`) as one material at this hit, as the
/// renderer's `LandscapeMedium::scatter_covered`: what covers it there interpolated from its
/// triangle's corners' covers by the hit's barycentric weights (`h.y`, `h.z`), and one of water,
/// snow (Lambertian of its spherical albedo, settled or firn by its age), ice (white or blue, a
/// rough dielectric over its body: a plastic) or bare ground (a plastic for its coated share,
/// else rough diffuse, Oren and Nayar's) chosen by their shares. And for bare ground, how its relief tilts the
/// shading normal (`COVER_TILT`; zero for the rest).
pub fn ground_material(s: &Scene, g: &Material, prim: u32, h: Vec4, rng: &mut u32) -> (Material, Vec3) {
    let block = g.a;
    let covers = at(s.tables, block + GROUND_COVERS).to_bits();
    let pr = whole_prim(s, prim);
    let c = UVec4::new(pr.v0.w.to_bits() & !COVER_COARSE, pr.n1.w.to_bits(), pr.n2.w.to_bits(), 0);
    let w = Vec3::new(1.0 - h.y - h.z, h.y, h.z);
    let mut m = Material { kind: MAT_DIFFUSE, a: 0, b: 0, pad: 0, c0: Vec4::ZERO, c1: Vec4::ZERO, p: Vec4::ZERO };
    let water = cover_field(s, covers, c, w, 10);
    if g.b != NO_MATERIAL && water > 0.0 && rand(rng) < water {
        return (at(s.materials, g.b), Vec3::ZERO);
    }
    let mut tilt = Vec3::ZERO;
    let (snow, ice) = (cover_field(s, covers, c, w, 6), cover_field(s, covers, c, w, 8));
    let u = rand(rng) * (snow + ice).max(1.0);
    if u < snow {
        let firn = rand(rng) < cover_field(s, covers, c, w, 7);
        m.c0 = tv3(s, block + GROUND_SNOW + if firn { 3 } else { 0 }).extend(0.0);
    } else if u < snow + ice {
        let blue = rand(rng) < cover_field(s, covers, c, w, 9);
        m.kind = MAT_PLASTIC;
        m.c0 = tv3(s, block + GROUND_ICE + if blue { 3 } else { 0 }).extend(0.0);
        m.p = Vec4::new(at(s.tables, block + GROUND_ICE_INDEX), at(s.tables, block + GROUND_ICE_ROUGHNESS + if blue { 1 } else { 0 }), 0.0, 0.0);
    } else {
        m.c0 = Vec3::new(cover_field(s, covers, c, w, 0), cover_field(s, covers, c, w, 1), cover_field(s, covers, c, w, 2)).extend(0.0);
        if rand(rng) < cover_field(s, covers, c, w, 5) {
            m.kind = MAT_PLASTIC;
            m.p = Vec4::new(coated_field(s, covers, c, w, 3), coated_field(s, covers, c, w, 4), 0.0, 0.0);
        } else {
            // Rough and matte (Oren and Nayar's, `p.z`), as the renderer's covered ground.
            m.p.z = at(s.tables, block + GROUND_DIFFUSE_SIGMA);
        }
        tilt = Vec3::new(cover_field(s, covers, c, w, COVER_TILT), cover_field(s, covers, c, w, COVER_TILT + 1), cover_field(s, covers, c, w, COVER_TILT + 2));
    }
    (m, tilt)
}

fn resolve_material(s: &Scene, m_in: u32, at_point: Vec3) -> u32 {
    // The squares are laid out in the world, not about the camera.
    let p = world(s, at_point);
    let mut m = m_in;
    let mut k = 0;
    while k < 4 {
        let mat = at(s.materials, m);
        if mat.kind != MAT_CHECKER {
            break;
        }
        let even_x = ((p.x.abs() / mat.p.z) as u32) % 2 == 0;
        let even_z = ((p.z.abs() / mat.p.w) as u32) % 2 == 0;
        let zig = if even_x { p.x > 0.0 } else { p.x <= 0.0 };
        let zag = if even_z { p.z > 0.0 } else { p.z <= 0.0 };
        m = if zig != zag { mat.a } else { mat.b };
        k += 1;
    }
    m
}

/// The light a sampled point `y` of emitting primitive `prim` (material `m`) sends towards
/// `towards`: its material's, or on the CPU the host's for a material that isn't data.
fn light_emitted(s: &Scene, prim: u32, m: u32, y: Vec3, n: Vec3, towards: Vec3) -> Vec3 {
    #[cfg(not(target_arch = "spirv"))]
    if at(s.materials, m).kind == MAT_HOST {
        return match s.host {
            Some(host) => host.emitted(prim, y, n, towards),
            None => Vec3::ZERO,
        };
    }
    #[cfg(target_arch = "spirv")]
    let _ = (prim, y);
    emitted(s, m, n, towards)
}

fn emitted(s: &Scene, m: u32, n: Vec3, towards: Vec3) -> Vec3 {
    let mat = at(s.materials, m);
    if mat.kind == MAT_EMITTER && (mat.a == 1 || towards.dot(n) > 0.0) { mat.c0.xyz() } else { Vec3::ZERO }
}

fn prim_area(s: &Scene, i: u32) -> f32 {
    let p = whole_prim(s, i);
    if p.info.x == PRIM_TRIANGLE {
        (p.v1.xyz() - p.v0.xyz()).cross(p.v2.xyz() - p.v0.xyz()).length() / 2.0
    } else {
        4.0 * PI * p.v0.w * p.v0.w
    }
}

/// 1 - cos θ_max for a sphere of radius² `r2` at distance² `d2`, without the cancellation of
/// 1 - √(1 - x) in f32 for small, distant spheres (x = r²/d²).
fn one_minus_cos_max(r2: f32, d2: f32) -> f32 {
    let x = (r2 / d2).min(1.0);
    x / (1.0 + (1.0 - x).sqrt())
}

pub fn sphere_pdf(c: Vec3, r: f32, org: Vec3, y: Vec3, n: Vec3) -> f32 {
    let d2 = (c - org).dot(c - org);
    let r2 = r * r;
    if d2 <= r2 * 1.000001 {
        let w = y - org;
        let dist2 = w.dot(w);
        let cos = n.dot(w).abs() / dist2.sqrt();
        return dist2 / (cos * 4.0 * PI * r2);
    }
    1.0 / (2.0 * PI * one_minus_cos_max(r2, d2))
}

/// A point on emitting primitive i seen from `org`, its normal, and the density per solid
/// angle: a sphere by its cone, a triangle by area.
fn sample_light(s: &Scene, i: u32, org: Vec3, u1: f32, u2: f32) -> (Vec3, Vec3, f32) {
    let p = whole_prim(s, i);
    if p.info.x == PRIM_SPHERE {
        let (c, r) = (p.v0.xyz(), p.v0.w);
        let to = c - org;
        let d2 = to.dot(to);
        if d2 <= r * r * 1.000001 {
            let n = uniform_sphere(u1, u2);
            let y = c + n * r;
            return (y, n, sphere_pdf(c, r, org, y, n));
        }
        // pbrt's cone sampling: the point is placed by its angle at the centre rather than by
        // intersecting the sampled direction with the sphere, which in f32 loses a small,
        // distant sphere entirely (d² - r² rounds to d²).
        let sin2_max = (r * r / d2).min(1.0);
        let sin_max = sin2_max.sqrt();
        let one_minus = one_minus_cos_max(r * r, d2);
        let sin2_t = if sin2_max < 0.00068523 {
            sin2_max * u1
        } else {
            let cos_t = 1.0 - u1 * one_minus;
            (1.0 - cos_t * cos_t).max(0.0)
        };
        let cos_t = (1.0 - sin2_t).max(0.0).sqrt();
        let cos_a = sin2_t / sin_max + cos_t * (1.0 - sin2_t / sin2_max).max(0.0).sqrt();
        let sin_a = (1.0 - cos_a * cos_a).max(0.0).sqrt();
        let phi = 2.0 * PI * u2;
        let w = to / d2.sqrt();
        let (t, b) = basis(w);
        let n = -(t * (sin_a * phi.cos()) + b * (sin_a * phi.sin()) + w * cos_a);
        return (c + n * r, n, 1.0 / (2.0 * PI * one_minus));
    }
    let su = u1.sqrt();
    let (b1, b2) = (1.0 - su, u2 * su);
    let y = p.v0.xyz() * b1 + p.v1.xyz() * b2 + p.v2.xyz() * (1.0 - b1 - b2);
    let n = (p.v1.xyz() - p.v0.xyz()).cross(p.v2.xyz() - p.v0.xyz()).normalize();
    (y, n, light_pdf(s, i, org, y, n))
}

/// `sample_light`, or for a light that isn't primitives (`PRIM_HOST`, a lightning channel), on
/// the CPU the host's sample of it, from three numbers.
fn sample_any_light(s: &Scene, i: u32, org: Vec3, u1: f32, u2: f32, u3: f32) -> (Vec3, Vec3, f32) {
    #[cfg(not(target_arch = "spirv"))]
    if whole_prim(s, i).info.x == PRIM_HOST {
        return match s.host {
            Some(host) => host.sample_light(i, org, [u1, u2, u3]),
            None => (Vec3::ZERO, Vec3::ZERO, 0.0),
        };
    }
    #[cfg(target_arch = "spirv")]
    let _ = u3;
    sample_light(s, i, org, u1, u2)
}

fn light_pdf(s: &Scene, i: u32, org: Vec3, y: Vec3, n: Vec3) -> f32 {
    let p = whole_prim(s, i);
    if p.info.x == PRIM_SPHERE {
        return sphere_pdf(p.v0.xyz(), p.v0.w, org, y, n);
    }
    let w = y - org;
    let d2 = w.dot(w);
    let cos = n.dot(w).abs() / d2.sqrt();
    if cos <= 0.0 { 0.0 } else { d2 / (cos * prim_area(s, i)) }
}

/// The sun's disc seen from `o` along `d` (`Sun::disc_radiance`): reddened by the air to `o`.
/// The angle between unit `d` and the sun's centre, from their chord: near the sun, cos θ is
/// within f32's rounding of 1 (the sun's 1 - cos r is 1.1e-5, f32's steps near 1 are 6e-8), so
/// the disc's edge, found from the cosine, was ragged.
fn sun_angle(s: &Scene, d: Vec3) -> f32 {
    2.0 * ((d - s.params.sun_dir.xyz()).length() / 2.0).min(1.0).asin()
}

/// The disc's solid angle, 2π (1 - cos r) = 4π sin²(r / 2), without the cancellation.
fn sun_solid_angle(s: &Scene) -> f32 {
    let h = (s.params.sun_irr.w / 2.0).sin();
    4.0 * PI * h * h
}

fn sun_disc(s: &Scene, o: Vec3, d: Vec3) -> Vec3 {
    let theta = sun_angle(s, d);
    if theta >= s.params.sun_irr.w {
        return Vec3::ZERO;
    }
    let mu = (1.0 - (theta / s.params.sun_irr.w).powi(2)).max(0.0).sqrt();
    s.params.sun_irr.xyz() * sun_transmittance(s, o) * ((1.0 - LIMB_DARKENING * (1.0 - mu)) / (1.0 - LIMB_DARKENING / 3.0) / sun_solid_angle(s))
}

fn sun_disc_pdf(s: &Scene, d: Vec3) -> f32 {
    if sun_angle(s, d) >= s.params.sun_irr.w { 0.0 } else { 1.0 / sun_solid_angle(s) }
}

/// A spot light's falloff towards `towards` (pbrt's smoothstep); one for a point light; the
/// cosine from its axis for a flat emitter's (`light::Profile::Cosine`).
fn spot(light: &Light, towards: Vec3) -> f32 {
    if light.pos.w < 0.5 {
        return 1.0;
    }
    if light.pos.w > 1.5 {
        return light.axis.xyz().dot(towards).max(0.0);
    }
    let (a, b) = (light.extra.x, light.axis.w);
    let x = light.axis.xyz().dot(towards);
    if a == b {
        return if x < a { 0.0 } else { 1.0 };
    }
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn offset_for(s: &Scene, p: Vec3) -> f32 {
    s.params.misc.z.max(2e-5 * (1.0 + p.abs().max_element())) * 2.0
}

/// Whether a path survives a bounce of weight `attenuate` (Russian roulette, as
/// `trace::continuation_weight`); a survivor's throughput is divided by its chance.
fn survives(s: &Scene, depth: u32, attenuate: Vec3, beta: &mut Vec3, rng: &mut u32) -> bool {
    if attenuate.length() <= s.params.misc.y {
        return false;
    }
    if s.params.seed.y == 1 && depth as f32 >= s.params.misc.w {
        let q = attenuate.max_element().min(1.0);
        if rand(rng) >= q {
            return false;
        }
        *beta /= q;
    }
    true
}

/// A path between bounces, one per pixel in the `paths` buffer: `bounce` advances it a vertex
/// at a time, and `sky_light` adds the light its vertex asked of the sky (`SkyQuery`). The host
/// starts it from a camera ray (`PathState::start`).
#[derive(Copy, Clone)]
#[cfg_attr(not(target_arch = "spirv"), derive(bytemuck::Pod, bytemuck::Zeroable))]
#[repr(C)]
pub struct PathState {
    /// The ray's origin, and the camera sample's weight.
    pub o: Vec4,
    /// Its direction, and the density it was sampled with (for MIS).
    pub d: Vec4,
    /// The throughput, and the depth.
    pub beta: Vec4,
    /// The light gathered so far, and the rays traced.
    pub l: Vec4,
    /// The random numbers' state, `PATH_*` flags, the primitive its ray hits (`NONE` for
    /// none), once `intersect` has found it, and which of its pixel's samples the path is
    /// (for `decide`; while it waits in the host's queue, its slot, `gather_host`).
    pub state: UVec4,
    /// That hit: its distance and barycentric coordinates (`intersect_prim`).
    pub hit: Vec4,
    /// The cards its ray and the shadow rays it carries pass (`Skip`): those of cluster
    /// `leave.y` - 1 in copy `leave.x`, the cluster of the card its last vertex lies on, which
    /// stand for leaves seen from outside it (the renderer's `lod::CardSet`); none if `leave.y`
    /// is 0. Set by the host, which shades every card; `z` and `w` unused.
    pub leave: UVec4,
}

/// `PathState::state.y`: still tracing; its last bounce was specular; it has scattered off a
/// rough surface (so regularisation applies); its light has been added to the image.
pub const PATH_ACTIVE: u32 = 1;
pub const PATH_SPECULAR: u32 = 2;
pub const PATH_SCATTERED: u32 = 4;
pub const PATH_ADDED: u32 = 8;
/// Waiting for the host: its ray hit a material the kernels have no code for (`MAT_HOST`), so
/// it is stopped at the hit, which it keeps (`hit`, `state.z`), and in the host's queue. The
/// host shades the vertex with the renderer's own material and queues the path again, or ends
/// it (the renderer's `gpu::host`).
pub const PATH_HOST: u32 = 16;
/// The last vertex counted the lights (area lights, the sun) wholly by sampling them, as some
/// of the host's materials do (the renderer's `LightSampling::Exclusive`): one the ray finds
/// adds nothing, though a sky does in full.
pub const PATH_LIGHTS_COUNTED: u32 = 32;
/// With `PATH_LIGHTS_COUNTED`: only the distant lights were (the renderer's
/// `LightSampling::Directional`, as the sea's glitter): an area light the ray finds counts in
/// full.
pub const PATH_DIRECTIONAL: u32 = 64;
/// The sunlight at the path's next vertex in a medium is shared with a sun probe
/// (`send_probe`), and the sun's glitter on a sea it meets with a glitter probe
/// (`send_glitter_probe`): that vertex takes the shares in the ray's `d.w` (`pack_shares`;
/// it holds no density then: the last vertex was a medium's, whose lights are counted by
/// sampling them).
pub const PATH_SUN_SHARED: u32 = 128;
/// From this bit of the flags up, eight bits: the medium the path last scattered in, plus one
/// (0 before it has scattered in any), which sets how its segments cross every medium
/// (`segment_scale`).
pub const PATH_MEDIUM_SHIFT: u32 = 8;
/// And eight more: how many times it has scattered in media, as the renderer counts them (a
/// first scattering reached off a surface counts two), up to 255.
pub const PATH_SCATTERINGS_SHIFT: u32 = 16;
/// Both.
pub const PATH_MEDIA: u32 = 0xffff << PATH_MEDIUM_SHIFT;
/// A walk of the path's found a density over its majorant grid's bound: its walks take the
/// media's proven bounds from here on (`shared::media::delta_track_weighted`).
pub const PATH_PROVEN: u32 = 1 << 24;
/// Its last vertex, shaded on the host, left the shadow rays of its light from the sun and the
/// sky for its next round to trace (the renderer's `functions::defer`): in `hit`, two of them,
/// each a direction (`pack_direction`) and the light to take from the path if it is blocked
/// (`pack_light`; none if 0, and `DEFERRED_SUN` for a ray along the sun's direction exactly,
/// `Params::sun_dir`, its direction then unread), traced from the path's origin as a
/// crepuscular sample's are (`find_all`). The host added that light to the path unshadowed.
/// Each is 30 bits held as a float (`bits_as_float`). How far each looks, in `state.z`
/// (`pack_distance`, 16 bits each: the first ray's below): what lies beyond doesn't block it.
pub const PATH_DEFERRED: u32 = 1 << 25;

/// A path that ended at its last vertex but for the shadow rays it left (`PATH_DEFERRED`): its
/// next round traces those alone, not its own ray, and ends it (`shade`). Those of the deepest
/// vertices, in crevices, are the costliest of all to trace on the host.
pub const PATH_SHADOWS_ONLY: u32 = 1 << 26;

/// `pack_distance`'s code for no bound.
pub const DISTANCE_UNBOUNDED: u32 = 0xffff;

/// A distance as 16 bits: its float's exponent, from 2^-32 to 2^31 (6 bits), and the top 10 of
/// its mantissa, so rounded down, by at most a part in 1024: a shadow ray to a light never
/// reaches the light. Beyond 2^31 (or infinite), `DISTANCE_UNBOUNDED`; below 2^-32, 0.
pub fn pack_distance(d: f32) -> u32 {
    let bits = d.max(0.0).to_bits();
    let e = ((bits >> 23) & 0xff) as i32 - 127 + 32;
    if e < 0 {
        return 0;
    }
    if e >= 63 {
        return DISTANCE_UNBOUNDED;
    }
    ((e as u32) << 10) | ((bits >> 13) & 0x3ff)
}

pub fn unpack_distance(code: u32) -> f32 {
    if code == DISTANCE_UNBOUNDED {
        return INF;
    }
    f32::from_bits(((((code >> 10) as i32 - 32 + 127) as u32) << 23) | ((code & 0x3ff) << 13))
}
pub const DEFERRED_SUN: u32 = 1 << 29;

/// 30 bits (below 2^30) as a float, a normal one whatever they are, so no device's copy of it
/// can change it (as one might a NaN's or a denormal's): bit 30, which with the exponent's
/// others all set would make a NaN, is clear and bit 29 set; the bits' 29th is the sign.
pub fn bits_as_float(bits: u32) -> f32 {
    f32::from_bits((bits & 0x1fff_ffff) | ((bits >> 29) << 31) | (1 << 29))
}

pub fn float_as_bits(f: f32) -> u32 {
    let b = f.to_bits();
    (b & 0x1fff_ffff) | ((b >> 31) << 29)
}

/// A shadow ray a vertex leaves for `trace_shadows`, in the shape of a sky query, after the
/// path's two of those in the queries' buffer (`shadow_slot`): from `o.xyz`, `o.w` long, along
/// `d.xyz`, through the media thinned by `d.w`; the light it brings if nothing blocks it in
/// `weight.xyz`; and in `weight.w` (`bits_as_float`, never 0 but for no ray) the path's flags
/// at the vertex, for the media it crosses, and these. The light of one that ends the sky's
/// sample is the sky query's weight, which becomes the path's second if the ray is clear.
pub const SHADOW_SKY: u32 = 1 << 27;
/// The same ray as the last, another octave of the sun's (the Oz approximation): blocked if it
/// was, without tracing it again.
pub const SHADOW_SAME: u32 = 1 << 28;
const SHADOW_FLAGS: u32 = (1 << 27) - 1;

/// Where path slot `index`'s shadow rays begin in the queries' buffer: after every slot's two
/// sky queries, `Params::shadows.x` a slot.
pub fn shadow_slot(params: &Params, index: u32) -> usize {
    (2 * slots(params) + index * params.shadows.x) as usize
}

fn shadow_record(o: Vec3, d: Vec3, distance: f32, thinned: f32, light: Vec3, flags: u32) -> SkyQuery {
    SkyQuery { o: o.extend(distance), d: d.extend(thinned), weight: light.extend(bits_as_float(flags)) }
}

/// A unit vector folded (`fold`) to 15 bits a coordinate: within 2e-4 radians.
pub fn pack_direction(v: Vec3) -> u32 {
    let e = fold(v);
    let q = |x: f32| ((x * 0.5 + 0.5).clamp(0.0, 1.0) * 32767.0 + 0.5) as u32;
    (q(e.x) << 15) | q(e.y)
}

pub fn unpack_direction(bits: u32) -> Vec3 {
    let q = |b: u32| (b as f32 / 32767.0) * 2.0 - 1.0;
    unfold(Vec2::new(q(bits >> 15), q(bits & 0x7fff)))
}

/// The light `pack_light` holds, by its brightest channel: at least 2^-20, below 2^12.
pub const LIGHT_LEAST: f32 = 1.0 / 1048576.0;
pub const LIGHT_MOST: f32 = 4080.0;

/// A colour whose brightest channel is between `LIGHT_LEAST` and `LIGHT_MOST`, as three 8-bit
/// mantissas of a shared 5-bit exponent (as OpenGL's `EXT_texture_shared_exponent`, narrower):
/// to a part in 256 of its brightest channel, the others rounded to steps of that. 29 bits; 0
/// for black. Outside those bounds, None.
pub fn pack_light(c: Vec3) -> Option<u32> {
    let c = c.max(Vec3::ZERO);
    let most = c.x.max(c.y).max(c.z);
    if most == 0.0 {
        return Some(0);
    }
    if most < LIGHT_LEAST || most >= LIGHT_MOST {
        return None;
    }
    // floor(log2(most)) from its bits, biased by 20; the mantissas' step 2^(that - 7).
    let mut e = (((most.to_bits() >> 23) & 0xff) as i32 - 127 + 20) as u32;
    if (most / light_step(e) + 0.5) as u32 >= 256 {
        e += 1;
    }
    if e > 31 {
        return None;
    }
    let step = light_step(e);
    let m = |x: f32| ((x / step + 0.5) as u32).min(255);
    Some(m(c.x) | (m(c.y) << 8) | (m(c.z) << 16) | (e << 24))
}

fn light_step(e: u32) -> f32 {
    f32::from_bits(((e as i32 - 20 - 7 + 127) as u32) << 23)
}

pub fn unpack_light(bits: u32) -> Vec3 {
    let bits = bits & !DEFERRED_SUN;
    if bits == 0 {
        return Vec3::ZERO;
    }
    Vec3::new((bits & 255) as f32, ((bits >> 8) & 255) as f32, ((bits >> 16) & 255) as f32) * light_step(bits >> 24)
}
/// `PathState::state.z` of a path whose ray collides in a medium before it hits anything: this
/// plus the medium's number (and `hit.x` how far along).
pub const MEDIUM_HIT: u32 = 0xffff_ff00;
/// The most media a scene may hold.
pub const MAX_MEDIA: u32 = 255;

impl PathState {
    /// Pixel `index`'s path in pass `pass` from its camera ray.
    pub fn start(index: u32, pass: u32, seed: u32, ray: &CameraRay) -> PathState {
        let live = ray.d.w >= 0.5;
        // The ray's direction is unit already (normalised by the host, in f64): not normalised
        // again, which on the GPU (`start_paths`) would round differently on each backend.
        let d = if live { ray.d.truncate() } else { Vec3::ZERO };
        PathState {
            o: ray.o, d: d.extend(0.0), beta: Vec4::new(1.0, 1.0, 1.0, 0.0), l: Vec4::ZERO,
            state: UVec4::new(path_seed(index, pass, seed), if live { PATH_ACTIVE | PATH_SPECULAR } else { PATH_ADDED }, 0, pass),
            hit: Vec4::ZERO,
            leave: UVec4::ZERO,
        }
    }
}

/// Light a vertex asks of the sky, which `sky_light` finds: the sky beyond (`background`) along
/// a ray from `o` (`o.w` < 0), or the air's in-scattering towards `o` from `o.w` away (aerial
/// perspective, `segment`), times `weight`; none if `weight` is zero. Two per pixel: the
/// escaping ray's or the hit's haze, and the sky's light sample.
#[derive(Copy, Clone)]
#[cfg_attr(not(target_arch = "spirv"), derive(bytemuck::Pod, bytemuck::Zeroable))]
#[repr(C)]
pub struct SkyQuery {
    pub o: Vec4,
    pub d: Vec4,
    pub weight: Vec4,
}

impl SkyQuery {
    pub const NONE: SkyQuery = SkyQuery { o: Vec4::ZERO, d: Vec4::ZERO, weight: Vec4::ZERO };

    fn sky(o: Vec3, d: Vec3, weight: Vec3) -> SkyQuery {
        SkyQuery { o: o.extend(-1.0), d: d.extend(0.0), weight: weight.extend(0.0) }
    }

    fn haze(o: Vec3, d: Vec3, distance: f32, weight: Vec3) -> SkyQuery {
        SkyQuery { o: o.extend(distance), d: d.extend(0.0), weight: weight.extend(0.0) }
    }
}

/// The light a query finds, times its weight.
pub fn sky_light(s: &Scene, q: &SkyQuery) -> Vec3 {
    let w = q.weight.xyz();
    if w.dot(w) == 0.0 {
        return Vec3::ZERO;
    }
    if q.o.w < 0.0 {
        w * background(s, q.o.xyz(), q.d.xyz())
    } else {
        w * segment(s, s.params.air.y, q.o.xyz(), q.d.xyz(), q.o.w).1
    }
}

/// `segment`'s transmittance alone: the depths along the ray, which the path needs at once
/// (its in-scattering is the sky kernel's).
fn aerial_transmittance(s: &Scene, o: Vec3, d: Vec3, distance: f32) -> Vec3 {
    let a = load_air(s, s.params.air.y);
    let (start, end) = match view_ray_span(&a, o, d) {
        Some((start, end)) if start < distance => (start, end.min(distance)),
        _ => return Vec3::ONE,
    };
    let steps = ((end - start) / (0.25 * a.mie_height)).ceil().clamp(4.0, SKY_STEPS as f32) as u32;
    let mut depth = Vec3::ZERO;
    let mut k = 0;
    while k < steps {
        let (t, step) = span_sample(&a, o, d, start, end, steps, k);
        depth += depths(&a, altitude(&a, o + d * t), step);
        k += 1;
    }
    transmittance(&a, depth)
}

/// Samples of the air's shadow per camera ray (the renderer's `trace::CREPUSCULAR_SAMPLES`).
pub const CREPUSCULAR_SAMPLES: u32 = 2;

/// Crepuscular rays (the renderer's `SkyMaterial::shadowed_loss`): the part of the sunlight
/// scattered once towards the camera along its ray, as far as what the ray meets, that
/// doesn't arrive because the air there is in shadow, behind clouds or below mountains. The
/// sky's radiance and the aerial haze (`segment`) take the air to be lit everywhere; this is
/// taken from them. Steps of the ray are chosen in proportion to the light each scatters and a
/// point picked in each: for each of the two samples, that point (its w 1, or 0 for no
/// sample) and the light to take from the path if the sun can't be seen from it
/// (`shadow_ray`, `shadowed`). Asked of a path whose ray's hit has just been found
/// (`intersect`), since the shadow rays are traced as its own was, by the same code; none
/// but for a camera's ray in a scene with such rays.
pub fn crepuscular_samples(s: &Scene, found: &PathState, rng: &mut u32) -> (Vec4, Vec3, Vec4, Vec3) {
    let none = (Vec4::ZERO, Vec3::ZERO, Vec4::ZERO, Vec3::ZERO);
    if found.beta.w != 0.0 || s.params.offs2.w & FLAG_CREPUSCULAR == 0 {
        return none;
    }
    let (o, d) = (found.o.xyz(), found.d.xyz());
    let distance = if found.state.z == NONE { INF } else { found.hit.x };
    if distance <= AERIAL_FROM {
        return none;
    }
    let a = load_air(s, s.params.air.y);
    let (start, end) = match view_ray_span(&a, o, d) {
        Some((start, end)) if start < distance => (start, end.min(distance)),
        _ => return none,
    };
    let mu = d.dot(a.sun);
    let (rayleigh, mie) = (rayleigh_phase(mu), mie_phase(mu, a.g));
    let scale = a.brightness * SKY_CALIBRATION;
    // As many steps as `segment` takes, which this light is taken from.
    let steps = ((end - start) / (0.25 * a.mie_height)).ceil().clamp(4.0, SKY_STEPS as f32) as u32;
    // Each step's light (`Air::single_scattering_steps`), twice over: for the total, then to
    // find the steps the samples fall in.
    let mut total = 0.0;
    let (mut u0, mut u1) = (0.0, 0.0);
    let (mut t0, mut t1) = (Vec4::ZERO, Vec4::ZERO);
    let (mut c0, mut c1) = (Vec3::ZERO, Vec3::ZERO);
    let mut pass = 0;
    while pass < 2 {
        let mut depth = Vec3::ZERO;
        let mut k = 0;
        while k < steps {
            let (t, step) = span_sample(&a, o, d, start, end, steps, k);
            let p = o + d * t;
            let here = depths(&a, altitude(&a, p), step);
            depth += here * 0.5;
            let lit = transmittance(&a, depth + sun_depths_at(s, &a, p));
            let c = lit * (a.rayleigh * (here.x * rayleigh) + a.mie * here.y * mie) * scale;
            depth += here * 0.5;
            let w = c.x + c.y + c.z;
            if pass == 0 {
                total += w;
            } else if w > 0.0 {
                // (The first step that takes a sample's number below zero is its own.)
                if u0 >= 0.0 {
                    u0 -= w;
                    if u0 < 0.0 {
                        t0 = Vec4::new(t, step, w, 0.0);
                        c0 = c;
                    }
                }
                if u1 >= 0.0 {
                    u1 -= w;
                    if u1 < 0.0 {
                        t1 = Vec4::new(t, step, w, 0.0);
                        c1 = c;
                    }
                }
            }
            k += 1;
        }
        if total <= 0.0 {
            return none;
        }
        u0 = rand(rng) * total;
        u1 = rand(rng) * total;
        pass += 1;
    }
    let beta = found.beta.xyz();
    let share = total / CREPUSCULAR_SAMPLES as f32;
    let (mut a0, mut a1) = (Vec4::ZERO, Vec4::ZERO);
    if t0.z > 0.0 {
        a0 = (o + d * (t0.x + (rand(rng) - 0.5) * t0.y)).extend(1.0);
        c0 *= beta * (share / t0.z);
    }
    if t1.z > 0.0 {
        a1 = (o + d * (t1.x + (rand(rng) - 0.5) * t1.y)).extend(1.0);
        c1 *= beta * (share / t1.z);
    }
    (a0, c0, a1, c1)
}

/// The ray from a crepuscular sample's point towards the sun, as a path's (the camera path
/// `found`, whose random numbers it draws on), to be traced as one (`intersect`).
pub fn shadow_ray(s: &Scene, found: &PathState, from: Vec4) -> PathState {
    let mut ray = *found;
    // (Not stopped where the path's own ray was: `intersect_surface`.)
    ray.leave.z = 0;
    ray.o = from.xyz().extend(found.o.w);
    ray.d = s.params.sun_dir.xyz().extend(0.0);
    ray.state.z = 0;
    ray.hit = Vec4::ZERO;
    ray
}

/// The camera path after a crepuscular sample's ray has been traced to `hit`: without the
/// sample's light if anything was in the sun's way, a surface or a medium's collision (one
/// estimate of what the medium lets through, times the walk's `weight`), and with the
/// random numbers the ray drew.
pub fn shadowed(found: &PathState, hit: &PathState, light: Vec3, weight: f32) -> PathState {
    let mut after = *found;
    after.state.x = hit.state.x;
    after.l.w += 1.0;
    // What gets through: none if anything collided, else the walk's weight (1 but where a
    // density exceeded its bound).
    let through = if hit.state.z != NONE { 0.0 } else { weight };
    after.l -= (light * (1.0 - through)).extend(0.0);
    after
}

/// The path with a new ray, still tracing.
#[allow(clippy::too_many_arguments)]
fn carry_on(p: &PathState, o: Vec3, d: Vec3, beta: Vec3, l: Vec3, rays: u32, rng: u32, flags: u32, prev_pdf: f32, depth: u32, q0: SkyQuery, q1: SkyQuery) -> (PathState, SkyQuery, SkyQuery) {
    (PathState { o: o.extend(p.o.w), d: d.extend(prev_pdf), beta: beta.extend(depth as f32), l: l.extend(rays as f32), state: UVec4::new(rng, flags, 0, p.state.w), hit: Vec4::ZERO, leave: UVec4::ZERO }, q0, q1)
}

/// The path, ended at this vertex (its sky queries still to be answered).
#[allow(clippy::too_many_arguments)]
fn finish(p: &PathState, o: Vec3, d: Vec3, beta: Vec3, l: Vec3, rays: u32, rng: u32, flags: u32, prev_pdf: f32, depth: u32, q0: SkyQuery, q1: SkyQuery) -> (PathState, SkyQuery, SkyQuery) {
    carry_on(p, o, d, beta, l, rays, rng, flags & !PATH_ACTIVE, prev_pdf, depth, q0, q1)
}

/// One vertex of a path (`PathState`): trace its ray; at what it hits, haze, emission, direct
/// light (asking the sky for its light sample), and the next ray, or the end. Returns the path
/// and its two sky queries.
#[cfg(not(target_arch = "spirv"))]
pub fn bounce(s: &Scene, p: &PathState, pixel: u32) -> (PathState, SkyQuery, SkyQuery) {
    let mut shadows = [SkyQuery::NONE; 16];
    assert!(s.params.shadows.x as usize <= shadows.len(), "more shadow rays a vertex than `bounce` holds");
    let (shaded, q0, mut q1) = shade::<WithMedia, AllClasses>(s, &intersect::<WithMedia>(s, p), pixel, &mut shadows, 0);
    let next = trace_shadows::<WithMedia>(s, &shaded, &shadows, 0, &mut q1);
    (next, q0, q1)
}

/// Whether a kernel has the media's code. A scene without media runs kernels compiled
/// without it (`NoMedia`): the clouds' density and the walks through them are a large part of
/// a kernel that has them, which every device would compile, and which a browser's software
/// device (SwiftShader, in the tests) doesn't survive compiling beside the rest. A constant of
/// the type, so the compiler drops the code rather than the device skipping it.
pub trait Media {
    const ON: bool;
}

pub struct WithMedia;
pub struct NoMedia;

impl Media for WithMedia {
    const ON: bool = true;
}

impl Media for NoMedia {
    const ON: bool = false;
}

/// The classes of vertex the shading kernels are split by (`Class`): each round's
/// `intersect_paths` puts each path in its class's queue (`class_of`), and a kernel for each
/// class the scene has shades that queue's paths. Each kernel holds only its class's code
/// beside what every vertex does (direct light, the next ray): the driver's compile of a
/// pipeline, most of the GPU's set-up, grows faster than the kernel, and a scene compiles
/// only the classes it has. (Laine, Karras and Aila, "Megakernels Considered Harmful:
/// Wavefront Path Tracing on GPUs", HPG 2013; pbrt-v4's wavefront integrator.)
///
/// What the sky and emitters are met by, the host's materials, and the plain surfaces
/// (diffuse, plastic, conductors, glass).
pub const CLASS_SURFACE: u32 = 0;
/// The sea's water and foam (`MAT_WATER`).
pub const CLASS_WATER: u32 = 1;
/// The procedural rock and the ground shaded at its vertices (`MAT_ROCK`, `MAT_GROUND`), and
/// the plain surfaces, which a ground's covers may be.
pub const CLASS_ROCK: u32 = 2;
/// Collisions in a medium (`MEDIUM_HIT`).
pub const CLASS_MEDIUM: u32 = 3;
pub const CLASSES: u32 = 4;

/// Which classes' code a shading kernel has, as `Media` says whether it has the media's: a
/// constant of the type, so the compiler drops the rest.
pub trait Class {
    const SURFACE: bool;
    const WATER: bool;
    const ROCK: bool;
    const MEDIUM: bool;
}

/// `CLASS_SURFACE`'s kernel.
pub struct Surfaces;
/// `CLASS_WATER`'s.
pub struct Water;
/// `CLASS_ROCK`'s.
pub struct Rocks;
/// `CLASS_MEDIUM`'s.
pub struct Collisions;
/// Every class: the CPU's kernels, whose compile is the renderer's own.
pub struct AllClasses;

impl Class for Surfaces {
    const SURFACE: bool = true;
    const WATER: bool = false;
    const ROCK: bool = false;
    const MEDIUM: bool = false;
}

impl Class for Water {
    const SURFACE: bool = false;
    const WATER: bool = true;
    const ROCK: bool = false;
    const MEDIUM: bool = false;
}

impl Class for Rocks {
    const SURFACE: bool = true;
    const WATER: bool = false;
    const ROCK: bool = true;
    const MEDIUM: bool = false;
}

impl Class for Collisions {
    const SURFACE: bool = false;
    const WATER: bool = false;
    const ROCK: bool = false;
    const MEDIUM: bool = true;
}

impl Class for AllClasses {
    const SURFACE: bool = true;
    const WATER: bool = true;
    const ROCK: bool = true;
    const MEDIUM: bool = true;
}

/// The class of the vertex a path's ray has just found (`intersect`).
pub fn class_of(s: &Scene, p: &PathState) -> u32 {
    let prim = p.state.z;
    if p.state.y & PATH_SHADOWS_ONLY != 0 || prim == NONE {
        return CLASS_SURFACE;
    }
    if prim >= MEDIUM_HIT {
        return CLASS_MEDIUM;
    }
    let point = p.o.xyz() + p.d.xyz() * p.hit.x;
    let kind = at(s.materials, resolve_material(s, whole_prim(s, prim).info.y, point)).kind;
    if kind == MAT_WATER {
        CLASS_WATER
    } else if kind == MAT_ROCK || kind == MAT_GROUND {
        CLASS_ROCK
    } else {
        CLASS_SURFACE
    }
}

/// What finds the first thing along a ray, a path's own or one traced for it: the kernels'
/// surfaces and media (`Kernel`), and on the CPU the host's shapes among them.
pub trait Finder {
    /// Whether the scene has media: only then does a path carry probes to trace.
    const MEDIA: bool;
    /// Whether the scene may have crepuscular rays (`FLAG_CREPUSCULAR` says whether it does):
    /// without, their sampling's code is left out of the kernel, which it made a third slower
    /// for every path, run or not.
    const CREPUSCULAR: bool = true;

    /// The ray (a path's `o`, `d`, flags and random numbers) with what it meets: `hit`, and
    /// the primitive or the medium in `state.z`; and the media's walk's weight
    /// (`intersect_media`).
    fn find(&self, s: &Scene, ray: &PathState) -> (PathState, f32);
}

/// The kernels' own finder: their surfaces, then the media as far as those; with crepuscular
/// rays' sampling if `C`.
pub struct Kernel<M: Media, C: Crepuscular = WithCrepuscular>(pub core::marker::PhantomData<(M, C)>);

/// Whether a kernel has crepuscular rays' code (`Finder::CREPUSCULAR`).
pub trait Crepuscular {
    const ON: bool;
}

pub struct WithCrepuscular;
pub struct NoCrepuscular;

impl Crepuscular for WithCrepuscular {
    const ON: bool = true;
}

impl Crepuscular for NoCrepuscular {
    const ON: bool = false;
}

impl<M: Media, C: Crepuscular> Finder for Kernel<M, C> {
    const MEDIA: bool = M::ON;
    const CREPUSCULAR: bool = C::ON;

    #[inline]
    fn find(&self, s: &Scene, ray: &PathState) -> (PathState, f32) {
        intersect_media::<M>(s, &intersect_surface(s, ray))
    }
}

/// The path with what its ray hits found (`PathState::hit`, and the primitive in `state.z`):
/// the first of a bounce's two stages, and all of its closest-hit traversal.
pub fn intersect<M: Media>(s: &Scene, p: &PathState) -> PathState {
    find_all(s, p, &Kernel::<M>(core::marker::PhantomData))
}

/// `intersect`, its kernel with crepuscular rays' code or without (`Crepuscular`).
pub fn intersect_by<M: Media, C: Crepuscular>(s: &Scene, p: &PathState) -> PathState {
    find_all(s, p, &Kernel::<M, C>(core::marker::PhantomData))
}

/// `intersect`, by `finder`: the path's own ray, and the rays traced for it, each a turn of
/// one loop, so that a kernel holds one traversal and one walk through the media. After the
/// path's ray, for a camera's in a scene with crepuscular rays, its two shadow rays
/// (`crepuscular_samples`); and for a path whose last vertex sent a sun probe (`send_probe`,
/// waiting in `hit`), the probe, and from the collision it meets its shadow ray to the sun;
/// and likewise its glitter probe (`send_glitter_probe`), and from the sea it meets.
pub fn find_all<F: Finder>(s: &Scene, p: &PathState, finder: &F) -> PathState {
    let (probe, glitter) = if F::MEDIA && p.state.y & PATH_SUN_SHARED != 0 { unpack_probes(p.hit, p.state.z) } else { (Vec4::ZERO, Vec4::ZERO) };
    let deferred = p.state.y & PATH_DEFERRED != 0;
    // (The deferred rays' directions, lights and reach are read from `p` where each is used,
    // not held across the loop's traversals: held, they made every path's a sixth slower on
    // Metal, a scene without host vertices too.)
    let mut own = *p;
    own.hit = Vec4::ZERO;
    own.state.z = 0;
    own.state.y &= !PATH_DEFERRED;
    let mut found = own;
    let mut ray = own;
    let (mut a0, mut c0, mut a1, mut c1) = (Vec4::ZERO, Vec3::ZERO, Vec4::ZERO, Vec3::ZERO);
    let (mut probed, mut probe_from) = (Vec3::ZERO, Vec3::ZERO);
    let mut job = 0;
    // (Without media no probes: their turns, and their code, are left out.)
    let jobs = if F::MEDIA { 7 } else { 3 };
    while job < jobs {
        if job == 1 || job == 2 {
            let from = if job == 1 { a0 } else { a1 };
            if from.w == 0.0 {
                job += 1;
                continue;
            }
            ray = shadow_ray(s, &found, from);
            // The sun's direction, but for a deferred ray its own.
            let (bits, light) = if job == 1 { (p.hit.x, p.hit.y) } else { (p.hit.z, p.hit.w) };
            let own_direction = deferred && float_as_bits(light) & DEFERRED_SUN == 0;
            ray.d = (if own_direction { unpack_direction(float_as_bits(bits)) } else { s.params.sun_dir.xyz() }).extend(0.0);
        }
        if F::MEDIA && (job == 3 || job == 5) {
            let sent = if job == 3 { probe } else { glitter };
            probed = Vec3::ZERO;
            if sent.w <= 0.0 {
                job += 2;
                continue;
            }
            // (From the vertex, as the path's own ray, which was found the same way.)
            ray = own;
            ray.d = sent.xyz().extend(0.0);
            ray.state.x = found.state.x;
        }
        if F::MEDIA && (job == 4 || job == 6) {
            if probed.dot(probed) == 0.0 {
                job += 1;
                continue;
            }
            ray = shadow_ray(s, &ray, probe_from.extend(1.0));
            ray.state.x = found.state.x;
        }
        // (A path with shadow rays alone to trace has no ray of its own: it meets nothing.)
        // (The traversal is outside any branch: wrapped in one, the kernel was a fifth slower on
        // Metal for every path. Such a path's own ray is the one it ended with, traced again.)
        let (mut hit, mut weight) = finder.find(s, &ray);
        if job == 0 && own.state.y & PATH_SHADOWS_ONLY != 0 {
            hit = own;
            hit.state.z = NONE;
            weight = 1.0;
        }
        if job == 0 {
            found = hit;
            // (The weight of the walk to what it meets, on all the path gathers from here.)
            found.beta = (found.beta.xyz() * weight).extend(found.beta.w);
            let mut rng = found.state.x;
            if deferred {
                // (A host's vertex's path's ray is never a camera's, which alone has crepuscular samples.)
                let from = |bits: u32| own.o.xyz().extend(if bits & !DEFERRED_SUN == 0 { 0.0 } else { 1.0 });
                let (l0, l1) = (float_as_bits(p.hit.y), float_as_bits(p.hit.w));
                (a0, a1) = (from(l0), from(l1));
                (c0, c1) = (unpack_light(l0), unpack_light(l1));
            } else if F::CREPUSCULAR {
                let samples = crepuscular_samples(s, &found, &mut rng);
                a0 = samples.0;
                c0 = samples.1;
                a1 = samples.2;
                c1 = samples.3;
            }
            found.state.x = rng;
        } else if F::MEDIA && job == 3 {
            found.state.x = hit.state.x;
            found.l.w += 1.0;
            if hit.state.z != NONE && hit.state.z >= MEDIUM_HIT {
                let (light, x, flags) = probe_sunlight(s, &own, probe, &hit);
                probed = light * weight;
                probe_from = x;
                // (Its shadow ray crosses the media as that vertex's would.)
                ray.state.y = flags;
            }
        } else if F::MEDIA && job == 5 {
            found.state.x = hit.state.x;
            found.l.w += 1.0;
            if hit.state.z != NONE && hit.state.z < MEDIUM_HIT {
                let (light, x) = probe_glitter(s, &own, glitter, &hit);
                probed = light * weight;
                probe_from = x;
            }
        } else if F::MEDIA && (job == 4 || job == 6) {
            found.state.x = hit.state.x;
            found.l.w += 1.0;
            if hit.state.z == NONE {
                found.l += (probed * weight).extend(0.0);
            }
        } else {
            // (A deferred ray is blocked only by what is nearer than its light.)
            let mut met = hit;
            if deferred && met.state.z != NONE && met.hit.x >= unpack_distance(if job == 1 { p.state.z & 0xffff } else { p.state.z >> 16 }) {
                met.state.z = NONE;
            }
            found = shadowed(&found, &met, if job == 1 { c0 } else { c1 }, weight);
        }
        job += 1;
    }
    found
}

/// The surface the path's ray hits, of those the kernels test.
pub fn intersect_surface(s: &Scene, p: &PathState) -> PathState {
    // A ray its own cluster's leaves stopped as it left (`shade`): it meets them there, on
    // the card it left (`leave.z`, plus one), whose leaf its own direction chooses.
    if p.leave.z != 0 {
        let mut found = *p;
        found.state.z = p.leave.z - 1;
        found.hit = Vec4::new(0.0, 0.0, 0.0, 2.0 + p.leave.x as f32);
        return found;
    }
    let (prim, h) = trace(s, p.o.xyz(), p.d.xyz(), 0.0, INF, false, p.leave.xy());
    let mut found = *p;
    found.state.z = prim;
    found.hit = h;
    found
}

/// The path's walk through the media as far as the surface `found` for it: a collision
/// before the surface is the vertex instead.
/// With the walk's weight: 1 unless a density exceeded its majorant grid's bound
/// (`shared::media::delta_track_weighted`), the factor on what this ray brings back.
pub fn intersect_media<M: Media>(s: &Scene, found: &PathState) -> (PathState, f32) {
    let mut found = *found;
    let mut weight = 1.0;
    if M::ON {
        let mut rng = found.state.x;
        let reach = if found.state.z == NONE { INF } else { found.hit.x };
        let (t, m, w) = media_collision(s, found.o.xyz(), found.d.xyz(), reach, &mut found.state.y, &mut rng);
        found.state.x = rng;
        weight = w;
        if m != NONE {
            found.state.z = MEDIUM_HIT + m;
            found.hit = Vec4::new(t, 0.0, 0.0, 0.0);
        }
    }
    (found, weight)
}

/// How a path with these flags scatters at a vertex in the medium at `medium`: how many times
/// it counts as having scattered in media, the fraction of the phase function's scattering
/// taken as none (delta-M truncation; 1 for isotropic, by the similarity relations), and the
/// albedo of what is left. All of the scattering if the camera sees the vertex directly
/// (through mirrors and glass too), and without its forward peak once the path has scattered
/// in a medium or left a surface.
fn medium_vertex(s: &Scene, medium: u32, flags_p: u32) -> (u32, f32, Vec3) {
    let mut scatterings = (flags_p >> PATH_SCATTERINGS_SHIFT) & 0xff;
    if scatterings == 0 && flags_p & PATH_SCATTERED != 0 && at(s.tables, medium + MEDIUM_SCALE) != 1.0 {
        scatterings = 1;
    }
    let mut peak = 0.0;
    if scatterings >= 1 {
        peak = at(s.tables, medium + MEDIUM_PEAK);
    }
    let a = medium + MEDIUM_ALBEDO;
    let whole = Vec3::new(at(s.tables, a), at(s.tables, a + 1), at(s.tables, a + 2));
    let mut albedo = whole * (1.0 - peak) / (Vec3::ONE - whole * peak);
    if scatterings as f32 >= at(s.tables, medium + MEDIUM_REDUCED_FROM) {
        let g = at(s.tables, medium + MEDIUM_MEAN_COSINE + scatterings.min(1));
        albedo = albedo * (1.0 - g) / (Vec3::ONE - albedo * g);
        peak = 1.0;
    }
    (scatterings, peak, albedo)
}

/// The path's flags once it has scattered at a vertex in medium number `m` that counted
/// `scatterings` before it.
fn scattered_in(flags_p: u32, m: u32, scatterings: u32) -> u32 {
    (flags_p & !PATH_MEDIA) | ((m + 1) << PATH_MEDIUM_SHIFT) | ((scatterings + 1).min(255) << PATH_SCATTERINGS_SHIFT)
}

/// Sun probes (the renderer's `VolumeMaterial::sun_probe`, which has the account): the
/// sunlight a path gathers at its next vertex in a cloud is the sun's times the phase function
/// between the path's direction and the sun's, whose forward peak makes the fireflies of
/// sunlit clouds. So it is estimated by two techniques, weighted by the balance heuristic: the
/// path's continuation `wi`, drawn from this vertex's phase function about the ray `rd`, and a
/// probe drawn from the same function about the sun, which meets the next vertex's peak. Both
/// find that vertex by the same free flight. Returns the continuation's share of the sunlight
/// at its next vertex, and the probe: its direction, and its estimate's weight against the
/// path's throughput (the phase function towards it over the two densities' sum), 0 for none.
fn send_probe(s: &Scene, medium: u32, peak: f32, rd: Vec3, wi: Vec3, rng: &mut u32) -> (f32, Vec4) {
    let sun = s.params.sun_dir.xyz();
    let ours = medium_phase(s.tables, medium, peak, rd.dot(wi));
    let share = ours / (ours + medium_phase(s.tables, medium, peak, sun.dot(wi)));
    let d = medium_scatter(s.tables, medium, peak, sun, rng);
    let towards = medium_phase(s.tables, medium, peak, rd.dot(d));
    let density = towards + medium_phase(s.tables, medium, peak, sun.dot(d));
    (share, d.extend(if density > 0.0 { towards / density } else { 0.0 }))
}

/// Two shares in [0, 1] as one float that holds them to a part in 4095 each.
fn pack_shares(a: f32, b: f32) -> f32 {
    (a.clamp(0.0, 1.0) * 4095.0 + 0.5).floor() * 4096.0 + (b.clamp(0.0, 1.0) * 4095.0 + 0.5).floor()
}

fn unpack_shares(packed: f32) -> (f32, f32) {
    let a = (packed / 4096.0).floor();
    (a / 4095.0, (packed - a * 4096.0) / 4095.0)
}

/// A unit vector as two numbers (an octahedron unfolded: Meyer et al., "On Floating-Point
/// Normal Vectors", EGSR 2010), and back.
fn fold(v: Vec3) -> Vec2 {
    let sum = v.x.abs() + v.y.abs() + v.z.abs();
    if sum == 0.0 {
        return Vec2::ZERO;
    }
    let n = v / sum;
    if n.z >= 0.0 {
        Vec2::new(n.x, n.y)
    } else {
        Vec2::new((1.0 - n.y.abs()) * if n.x >= 0.0 { 1.0 } else { -1.0 }, (1.0 - n.x.abs()) * if n.y >= 0.0 { 1.0 } else { -1.0 })
    }
}

fn unfold(e: Vec2) -> Vec3 {
    let z = 1.0 - e.x.abs() - e.y.abs();
    let t = (-z).max(0.0);
    Vec3::new(e.x - if e.x >= 0.0 { t } else { -t }, e.y - if e.y >= 0.0 { t } else { -t }, z).normalize()
}

/// The two probes a vertex sends, as a path carries them to the next round's `intersect`:
/// their directions folded into `hit`, and their weights (in [0, 1]; 0 for no probe) to 16
/// bits each in `state.z`, which a path between its rounds has no other use for.
fn pack_probes(sun: Vec4, glitter: Vec4) -> (Vec4, u32) {
    let (a, b) = (fold(sun.xyz()), fold(glitter.xyz()));
    let bits = |w: f32| (w.clamp(0.0, 1.0) * 65535.0 + 0.5) as u32;
    (Vec4::new(a.x, a.y, b.x, b.y), (bits(sun.w) << 16) | bits(glitter.w))
}

fn unpack_probes(hit: Vec4, weights: u32) -> (Vec4, Vec4) {
    let (a, b) = ((weights >> 16) as f32 / 65535.0, (weights & 0xffff) as f32 / 65535.0);
    (unfold(Vec2::new(hit.x, hit.y)).extend(a), unfold(Vec2::new(hit.z, hit.w)).extend(b))
}

/// The mean square slope of the sea's glitter as media see it (`Params::media`), or 0.
fn sea_glitter(s: &Scene) -> f32 {
    f32::from_bits(s.params.media.z)
}

/// The density, per steradian, of `glitter_towards`'s direction `d` from a point where up is
/// `up` (the renderer's `ocean::Sea::glitter_pdf`): Beckmann's density of the facet that
/// would reflect `d` into the sun's direction.
fn glitter_pdf(roughness: f32, up: Vec3, sun: Vec3, d: Vec3) -> f32 {
    if d.dot(up) >= 0.0 {
        return 0.0;
    }
    let h = sun - d;
    let norm = h.length();
    if norm < 1e-12 {
        return 0.0;
    }
    let m = h / norm;
    let lm = sun.dot(m);
    let c = up.dot(m);
    if lm <= 0.0 || c <= 0.0 {
        return 0.0;
    }
    let tan2 = (1.0 - c * c) / (c * c);
    let facets = (-tan2 / roughness).exp() / (PI * roughness * (c * c) * (c * c));
    facets * c / (4.0 * lm)
}

/// A direction towards the sea's glitter of the sun (`ocean::Sea::sample_glitter`): a facet
/// normal from the slopes' distribution, and the direction it reflects into the sun's; zero
/// if that wouldn't reach the sea.
fn glitter_towards(roughness: f32, up: Vec3, sun: Vec3, u1: f32, u2: f32) -> Vec3 {
    let r = (-roughness * (1.0 - u1).ln()).sqrt();
    let phi = 2.0 * PI * u2;
    let t = if up.x.abs() < 0.9 { Vec3::X } else { Vec3::Z };
    let a = (t - up * up.dot(t)).normalize();
    let b = up.cross(a);
    let m = (up + a * (r * phi.cos()) + b * (r * phi.sin())).normalize();
    let lm = sun.dot(m);
    if lm <= 0.0 {
        return Vec3::ZERO;
    }
    let d = sun - m * (2.0 * lm);
    if d.dot(up) < 0.0 { d } else { Vec3::ZERO }
}

/// Glitter probes (the renderer's `VolumeMaterial::glitter_probe`): the sun's glitter on the
/// sea lights the clouds above, their bases most, but a path scattering in a cloud finds it
/// only by chance, rarely and brightly. As with `send_probe`: that light by the path's
/// continuation `wi` and by a probe drawn towards the glitter. Returns the continuation's
/// share of the glitter where it meets the sea next, and the probe (its weight 0 for none).
fn send_glitter_probe(s: &Scene, medium: u32, peak: f32, point: Vec3, rd: Vec3, wi: Vec3, rng: &mut u32) -> (f32, Vec4) {
    let roughness = sea_glitter(s);
    let sun = s.params.sun_dir.xyz();
    let up = ocean_up(&load_ocean(s), point);
    if sun.dot(up) <= 0.0 {
        return (1.0, Vec4::ZERO);
    }
    let ours = medium_phase(s.tables, medium, peak, rd.dot(wi));
    let share = ours / (ours + glitter_pdf(roughness, up, sun, wi));
    let d = glitter_towards(roughness, up, sun, rand(rng), rand(rng));
    if d.dot(d) == 0.0 {
        return (share, Vec4::ZERO);
    }
    let towards = medium_phase(s.tables, medium, peak, rd.dot(d));
    let density = towards + glitter_pdf(roughness, up, sun, d);
    (share, d.extend(if density > 0.0 { towards / density } else { 0.0 }))
}

/// What a glitter probe that met the sea (`hit`, traced along `d` from the path's vertex)
/// would gather of the sun's glitter there (the renderer's `PhysicalOcean::glint`), before
/// its shadow ray: the light, times the path's throughput and the probe's weight; and where
/// its shadow ray starts. None from anything but the kernels' water.
fn probe_glitter(s: &Scene, p: &PathState, d: Vec4, hit: &PathState) -> (Vec3, Vec3) {
    let none = (Vec3::ZERO, Vec3::ZERO);
    let (ro, rd) = (p.o.xyz(), d.xyz());
    let x = ro + rd * hit.hit.x;
    let mat = at(s.materials, resolve_material(s, whole_prim(s, hit.state.z).info.y, x));
    if mat.kind != MAT_WATER {
        return none;
    }
    let (g, n) = normals(s, hit.state.z, ro, rd, hit.hit);
    let wo = -rd;
    let up = if mat.p.x > 0.0 && has_sea(s) { ocean_up(&load_ocean(s), x) } else { Vec3::Y };
    // Seen from beyond a wave's slope: the mean surface.
    let n = if n.dot(wo) <= 0.0 { up } else { n };
    let sun = s.params.sun_dir.xyz();
    if sun.dot(up) <= 0.0 || n.dot(sun) <= 0.0 {
        return none;
    }
    let h = (sun + wo).normalize();
    // (Regularised as `PhysicalOcean::glint` is: the probe is sent from a vertex in a medium,
    // so its path has scattered.)
    let floor = s.params.misc.x;
    let glint = water_fresnel(h.dot(wo)) * ripple_density(n, h, mat.p.y.max(floor * floor)) / (4.0 * n.dot(wo));
    if glint <= 1e-6 {
        return none;
    }
    let mut light = s.params.sun_irr.xyz() * sun_transmittance(s, x) * glint;
    if s.params.offs2.w & FLAG_AERIAL != 0 && hit.hit.x > AERIAL_FROM {
        light *= aerial_transmittance(s, ro, rd, hit.hit.x);
    }
    let ng = if g.dot(wo) < 0.0 { -g } else { g };
    (light * p.beta.xyz() * d.w, x + ng * offset_for(s, x))
}

/// What a probe that met a collision in a medium (`hit`, traced along `d` from the path's
/// vertex) would gather of the sun there, before its shadow ray: the light, times the path's
/// throughput and the probe's weight; the point; and the path's flags as that vertex's shadow
/// rays cross the media. No light where the sun is counted otherwise (the Oz approximation).
fn probe_sunlight(s: &Scene, p: &PathState, d: Vec4, hit: &PathState) -> (Vec3, Vec3, u32) {
    let m = hit.state.z & 0xff;
    let medium = s.params.media.x + m * MEDIUM_SIZE;
    let x = p.o.xyz() + d.xyz() * hit.hit.x;
    let (scatterings, peak, albedo) = medium_vertex(s, medium, p.state.y);
    let flags = scattered_in(p.state.y, m, scatterings) | PATH_SCATTERED;
    if at(s.tables, medium + MEDIUM_OZ) > 0.0 && scatterings > 0 {
        return (Vec3::ZERO, x, flags);
    }
    let sun = s.params.sun_dir.xyz();
    let mut light = albedo * medium_phase(s.tables, medium, peak, d.xyz().dot(sun)) * s.params.sun_irr.xyz() * sun_transmittance(s, x);
    // Through the air on the way, as the continuation's would be.
    if s.params.offs2.w & FLAG_AERIAL != 0 && hit.hit.x > AERIAL_FROM {
        light *= aerial_transmittance(s, p.o.xyz(), d.xyz(), hit.hit.x);
    }
    (light * p.beta.xyz() * d.w, x, flags)
}

/// The second stage, at what `intersect` found: haze, emission, direct light (its shadow rays
/// traced here, and the sky asked for its light sample), and the next ray, or the end.
///
/// Its shadow rays it leaves in `shadows` from `base` (at most `Params::shadows.x`, followed by
/// none), for `trace_shadows`, which adds their light; so a shading kernel has no traversal or
/// walk through media of its own.
pub fn shade<M: Media, C: Class>(s: &Scene, p: &PathState, pixel: u32, shadows: &mut [SkyQuery], base: usize) -> (PathState, SkyQuery, SkyQuery) {
    let (mut next, q0, q1) = shade_vertex::<M, C>(s, p, pixel, shadows, base);
    // A vertex the kernels shaded on a card of a cluster that a ray leaving it passes (the
    // renderer's `CardSet::leaving_own`): its rays pass the cluster's cards (`leave`), and its
    // next ray meets the cluster's own leaves first with the chance they stop light (the
    // renderer's `CardSet::stopped`; its shadow rays likewise, in `shade_vertex`). (Where the
    // host shades it, the host does all this: `kernels::host::shade`.)
    let prim = p.state.z;
    if next.state.y & PATH_HOST == 0 && p.state.y & PATH_SHADOWS_ONLY == 0 && prim != NONE && prim < MEDIUM_HIT {
        let card = card_of(s, prim, p.hit);
        if card > 0 {
            let record = cluster_record(s, card - 1);
            if record.w > 0.5 {
                next.leave = UVec4::new(hit_instance(p.hit), card, 0, 0);
                if next.state.y & PATH_ACTIVE != 0 {
                    let mut rng = next.state.x;
                    if rand(&mut rng) >= record.z {
                        next.leave.z = prim + 1;
                    }
                    next.state.x = rng;
                }
            }
        }
    }
    (next, q0, q1)
}

/// `shade`, but for the cards' leaving: the vertex itself.
#[inline(always)]
fn shade_vertex<M: Media, C: Class>(s: &Scene, p: &PathState, pixel: u32, shadows: &mut [SkyQuery], base: usize) -> (PathState, SkyQuery, SkyQuery) {
    shadows[base] = SkyQuery::NONE;
    let (ro, rd, prev_pdf) = (p.o.xyz(), p.d.xyz(), p.d.w);
    let mut beta = p.beta.xyz();
    let depth = p.beta.w as u32;
    let mut l = p.l.xyz();
    let mut rays = p.l.w as u32;
    let mut rng = p.state.x;
    // The share of the sun's light at this vertex that isn't a probe's (`send_probe`).
    // and of its glitter on the sea that isn't a glitter probe's.
    let (sun_share, glint_share) = if p.state.y & PATH_SUN_SHARED != 0 { unpack_shares(prev_pdf) } else { (1.0, 1.0) };
    let flags_p = p.state.y & !PATH_SUN_SHARED;
    let specular = flags_p & PATH_SPECULAR != 0;
    let counted = flags_p & PATH_LIGHTS_COUNTED != 0;
    let (mut q0, q1) = (SkyQuery::NONE, SkyQuery::NONE);
    let max_depth = s.params.dims.w;
    let flags = s.params.offs2.w;
    let n_emitters = s.params.counts.z;
    if flags_p & PATH_SHADOWS_ONLY != 0 {
        return finish(p, ro, rd, beta, l, rays, rng, flags_p & !PATH_SHADOWS_ONLY, prev_pdf, depth, q0, q1);
    }

    let hit = Hit { t: p.hit.x, prim: p.state.z };
    rays += 1;
    if hit.prim == NONE {
        // The sky, weighted against sampling it if the last vertex did, and the sun's disc.
        let mut w = 1.0;
        if !specular && !counted && flags & FLAG_SAMPLE_ENV != 0 {
            w = power_heuristic(prev_pdf, env_pdf(s, rd));
        }
        q0 = SkyQuery::sky(ro, rd, beta * w);
        if flags & FLAG_SUN != 0 {
            let ws = if specular { 1.0 } else if counted { 0.0 } else { power_heuristic(prev_pdf, sun_disc_pdf(s, rd)) };
            l += beta * sun_disc(s, ro, rd) * ws;
        }
        return finish(p, ro, rd, beta, l, rays, rng, flags_p, prev_pdf, depth, q0, q1);
    }
    // Aerial perspective: the air before the hit attenuates what lies beyond it, and adds its
    // own light (found by the sky kernel, weighted by the throughput before).
    if flags & FLAG_AERIAL != 0 && hit.t > AERIAL_FROM {
        q0 = SkyQuery::haze(ro, rd, hit.t, beta);
        beta *= aerial_transmittance(s, ro, rd, hit.t);
    }
    let point = ro + rd * hit.t;
    // A collision in a medium: a vertex with no surface, which scatters by a phase function.
    let in_medium = M::ON && C::MEDIUM && hit.prim >= MEDIUM_HIT;
    let medium = s.params.media.x + (hit.prim & 0xff) * MEDIUM_SIZE;
    let (mut hit_ng, mut hit_ns) = (-rd, -rd);
    let mut mat = Material { kind: MAT_MEDIUM, a: 0, b: 0, pad: 0, c0: Vec4::ZERO, c1: Vec4::ZERO, p: Vec4::ZERO };
    // A rock, shaded as the renderer's `Rock::scatter` is: diffuse about its bumped normal,
    // its lights sampled alone, its bounce mirrored back out where the bump turned it in.
    let mut rock = false;
    let mut wetness = 0.0;
    if !in_medium {
        let (g, n) = normals(s, hit.prim, ro, rd, p.hit);
        hit_ng = g;
        hit_ns = n;
        let prim = whole_prim(s, hit.prim);
        let m = resolve_material(s, prim.info.y, point);
        mat = at(s.materials, m);
        if C::ROCK && mat.kind == MAT_GROUND && specular && prim.v0.w.to_bits() & COVER_COARSE != 0 {
            // A coarse bake is for blurred paths only: a sharp one is shaded at its hit.
            mat.kind = MAT_HOST;
        } else if C::ROCK && mat.kind == MAT_GROUND {
            let (m, tilt) = ground_material(s, &mat, hit.prim, p.hit, &mut rng);
            mat = m;
            // Tilted by the bare ground's relief, as the renderer's `Covered::tilt` (not past
            // the ray's side of the surface).
            // (Not `normalize_or_zero`, whose infinite constant naga refuses.)
            let t = tilt - hit_ns * hit_ns.dot(tilt);
            let n = hit_ns * (1.0 - t.dot(t)).max(0.0).sqrt() + t;
            let length = n.length();
            if length > 0.0 && n.dot(rd) * hit_ns.dot(rd) > 0.0 {
                hit_ns = n / length;
            }
        }
        if C::ROCK && mat.kind == MAT_ROCK {
            let (albedo, n, wet) = rock_at(s, mat.a, point, rd, hit_ns);
            hit_ns = n;
            rock = true;
            wetness = wet;
            mat = Material { kind: MAT_DIFFUSE, a: 0, b: 0, pad: 0, c0: albedo.extend(0.0), c1: Vec4::ZERO, p: Vec4::ZERO };
        }
        if mat.kind == MAT_EMITTER {
            let le = emitted(s, m, hit_ns, -rd);
            let mut w = 1.0;
            if !specular && flags_p & PATH_DIRECTIONAL == 0 && flags & FLAG_SAMPLE_LIGHTS != 0 && prim.info.z > 0 {
                let lp = emitter_probability(s, prim.info.z - 1) * light_pdf(s, hit.prim, ro, point, hit_ng);
                w = if counted { 0.0 } else { power_heuristic(prev_pdf, lp) };
            }
            l += beta * le * w;
            return finish(p, ro, rd, beta, l, rays, rng, flags_p, prev_pdf, depth, q0, q1);
        }
    }
    if mat.kind == MAT_HOST {
        // Stopped here for the host, with the hit and the haze before it.
        let (mut parked, a, b) = finish(p, ro, rd, beta, l, rays, rng, flags_p | PATH_HOST, prev_pdf, depth, q0, q1);
        parked.state.z = hit.prim;
        parked.hit = p.hit;
        return (parked, a, b);
    }
    let wo = -rd;
    let ng = if hit_ng.dot(wo) < 0.0 { -hit_ng } else { hit_ng };
    // (A rock's bumped normal faces the ray's side of the surface already, and may lean away
    // from the ray itself at a glance, which the renderer's rock leaves as it is.)
    let ns = if !rock && hit_ns.dot(wo) < 0.0 { -hit_ns } else { hit_ns };
    let eps = offset_for(s, point);
    // (A medium has no surface to stand off.)
    let above = if in_medium { point } else { point + ng * eps };
    // In a medium: all its scattering if the camera sees this vertex directly (through
    // mirrors and glass too), and without its forward peak once the path has scattered in a
    // medium or left a surface (delta-M truncation), its albedo that of what is left.
    // And from as many scatterings as the similarity relations begin at, isotropically, with
    // the albedo they give (`peak` 1 then: none of the phase function's shape is left).
    let (mut scatterings, mut peak, mut medium_albedo) = (0, 0.0, Vec3::ZERO);
    if M::ON && in_medium {
        let v = medium_vertex(s, medium, flags_p);
        scatterings = v.0;
        peak = v.1;
        medium_albedo = v.2;
    }
    // The Oz approximation (the renderer's `VolumeMaterial::oz_sunlight`): at the path's first
    // scattering in any medium the sun is a sum of octaves, each through thinner media by a
    // broader phase function; at later ones it has been counted.
    let oz = if M::ON && in_medium { at(s.tables, medium + MEDIUM_OZ) as u32 } else { 0 };
    let sun_counted = oz > 0 && (flags_p >> PATH_SCATTERINGS_SHIFT) & 0xff > 0;
    let oz_by = if oz > 0 {
        Vec4::new(at(s.tables, medium + MEDIUM_OZ + 1), at(s.tables, medium + MEDIUM_OZ + 2), at(s.tables, medium + MEDIUM_OZ + 3), at(s.tables, medium + MEDIUM_MEAN_COSINE + 1))
    } else {
        Vec4::ONE
    };
    let floor_alpha = if flags_p & PATH_SCATTERED != 0 { s.params.misc.x } else { 0.0 };

    // Delta bounces: mirrors, glass, smooth coats.
    let mut delta = false;
    let mut next_dir = Vec3::ZERO;
    let mut next_from = above;
    let mut attenuate = Vec3::ONE;
    let mut lobe = Lobe::new(0, ns);
    // The sea (`PhysicalOcean::scatter`): the water body as a diffuse surface under what the
    // surface lets in, the sun's glitter through the ripples, and one reflection from a
    // sampled ripple. Its lights are counted by sampling them alone (no sky sample: the
    // reflection finds the sky).
    let mut water = C::WATER && mat.kind == MAT_WATER;
    // (Water that isn't the kernels' sea's, a landscape's lakes, has no sea's tables to read:
    // its mean surface is the one hit, facing the ray.)
    let water_up = if water && mat.p.x > 0.0 {
        if has_sea(s) { ocean_up(&load_ocean(s), point) } else if hit_ng.dot(rd) < 0.0 { hit_ng } else { -hit_ng }
    } else {
        Vec3::Y
    };
    // Seen from beyond a wave's slope: the mean surface.
    let water_n = if hit_ns.dot(wo) <= 0.0 { water_up } else { hit_ns };
    // Whitecaps: foam over a fraction of the point, chosen at random, scattering diffusely
    // about the mean surface, as any diffuse surface does; between the patches, bubbles under
    // the surface pale the water.
    let mut foamed = false;
    let mut leaf = false;
    let mut water_body = mat.c0.xyz();
    if water && has_sea(s) {
        let foam = sea_foam(s, point.x, point.z, &mut rng);
        if foam.w > 0.0 {
            water = false;
            foamed = true;
            lobe = Lobe::new(0, if water_up.dot(wo) > 0.0 { water_up } else { -water_up });
            lobe.albedo = foam.xyz();
        } else {
            water_body += mat.c1.xyz() * foam.x;
        }
    }
    if water {
        lobe = Lobe::new(0, water_n);
        lobe.albedo = water_body * (1.0 - water_fresnel(water_n.dot(wo)));
    } else if foamed {
        // (Its lobe is set.)
    } else if C::SURFACE && mat.kind == MAT_DIFFUSE {
        lobe.albedo = mat.c0.xyz();
        lobe.sigma = mat.p.z;
        // A wet rock's film of water, reflecting by water's Fresnel factor, blurred a little
        // (`Rock::scatter`): what goes into the surface is lost.
        if rock && wetness > 0.0 {
            let water_index = 1.33;
            let film = wetness * fresnel_reflectance(rd.dot(ns).abs() / rd.length(), 1.0 / water_index, water_index);
            if rand(&mut rng) < film {
                let ball = uniform_sphere(rand(&mut rng), rand(&mut rng)) * rand(&mut rng).powf(1.0 / 3.0);
                let d = reflect_about(rd.normalize(), ns) + ball * 0.05;
                if d.dot(ng) <= 0.0 {
                    return finish(p, ro, rd, beta, l, rays, rng, flags_p, prev_pdf, depth, q0, q1);
                }
                delta = true;
                next_dir = d;
                next_from = point + ng * eps;
            }
        }
    } else if C::SURFACE && mat.kind == MAT_PLASTIC {
        let alpha = (mat.p.y * mat.p.y).max(floor_alpha);
        if alpha >= MIN_ALPHA {
            lobe.kind = 2;
            lobe.fresnel = 1;
            lobe.alpha = alpha;
            lobe.ior = mat.p.x;
            lobe.base = mat.c0.xyz();
        } else if rand(&mut rng) < fresnel_reflectance(wo.dot(ns).abs(), 1.0 / mat.p.x, mat.p.x) {
            delta = true;
            next_dir = reflect_about(rd, ns);
        } else {
            lobe.albedo = mat.c0.xyz();
        }
    } else if C::SURFACE && (mat.kind == MAT_CONDUCTOR || mat.kind == MAT_METAL) {
        let alpha = (mat.p.y * mat.p.y).max(floor_alpha);
        lobe.kind = 1;
        lobe.alpha = alpha;
        lobe.albedo = mat.c0.xyz();
        lobe.k = mat.c1.xyz();
        lobe.fresnel = if mat.kind == MAT_METAL { 0 } else { 2 };
        if alpha < MIN_ALPHA {
            delta = true;
            next_dir = reflect_about(rd, ns);
            attenuate = lobe.fresnel(wo.dot(ns).abs());
        }
    } else if C::SURFACE && mat.kind == MAT_LEAF {
        // As `Leaf::scatter`: its waxy coat reflects with Fresnel's chance, fuzzed (a
        // reflection fuzzed into the leaf is lost); the rest is diffuse, both ways.
        leaf = true;
        // Its colours at this leaf, through the seasons (`b` leaves with states).
        if mat.b > 0 {
            let (r, t) = leaf_colours(s, &mat, leaf_face(s, hit.prim, ro, rd, p.hit));
            mat.c0 = r.extend(0.0);
            mat.c1 = t.extend(0.0);
        }
        let ior = mat.p.x;
        if ior > 1.0 && rand(&mut rng) < fresnel_reflectance(wo.dot(ns).abs(), 1.0 / ior, ior) {
            let ball = uniform_sphere(rand(&mut rng), rand(&mut rng)) * rand(&mut rng).powf(1.0 / 3.0);
            let d = reflect_about(rd.normalize(), ns) + ball * mat.p.y;
            if d.dot(ns) <= 0.0 {
                return finish(p, ro, rd, beta, l, rays, rng, flags_p, prev_pdf, depth, q0, q1);
            }
            delta = true;
            next_dir = d;
        }
    } else if C::SURFACE && mat.kind == MAT_DIELECTRIC {
        // As `functions::scatter_dielectric`.
        let n = hit_ns;
        let exiting = rd.dot(n) > 0.0;
        let outward = if exiting { -n } else { n };
        let ior = mat.p.x;
        let ni_over_nt = if exiting { ior } else { 1.0 / ior };
        let r = fresnel_reflectance(rd.dot(n).abs(), ni_over_nt, ior);
        let dt = rd.dot(outward);
        let disc = 1.0 - ni_over_nt * ni_over_nt * (1.0 - dt * dt);
        delta = true;
        if disc > 0.0 && rand(&mut rng) >= r {
            next_dir = ((rd - outward * dt) * ni_over_nt - outward * disc.sqrt()).normalize();
            next_from = point - outward * eps;
            attenuate = mat.c0.xyz();
        } else {
            next_dir = reflect_about(rd, n);
            next_from = point + outward * eps;
        }
    }

    if delta {
        if depth >= max_depth || !survives(s, depth, attenuate, &mut beta, &mut rng) {
            return finish(p, ro, rd, beta, l, rays, rng, flags_p, prev_pdf, depth, q0, q1);
        }
        beta *= attenuate;
        return carry_on(p, next_from, next_dir.normalize(), beta, l, rays, rng, (flags_p | PATH_SPECULAR) & !(PATH_LIGHTS_COUNTED | PATH_DIRECTIONAL), prev_pdf, depth + 1, q0, q1);
    }

    let mut flags_p = (flags_p | PATH_SCATTERED) & !(PATH_SPECULAR | PATH_LIGHTS_COUNTED | PATH_DIRECTIONAL);
    if in_medium {
        // Light leaving this vertex, towards the lights and onwards, has scattered here.
        flags_p = scattered_in(flags_p, hit.prim & 0xff, scatterings);
    }
    // A medium's lights, like the sea's, are counted by sampling them alone, and the sun as a
    // point; the sky is found by the path's next ray.
    let exclusive = water || in_medium || rock || leaf;
    // A leaf's far side, where its lights behind it are sampled from (`Leaf::scatter`'s `far`).
    let through = point + ng * eps - ns * LEAF_THROUGH.max(eps);
    // Direct light, one shadow ray at a time, with one evaluation of the lobe and one call
    // of `shadow_through` (so one copy of each once rust-gpu inlines everything): every point
    // light, then the sun, one area light and the sky. Each gives a direction, a distance,
    // the light arriving if nothing is in the way, and its density (0 for a delta light, so
    // no MIS weight).
    // On a card of a cluster whose own leaves shadow it: what they let through, each shadow
    // ray stopped by them with the rest's chance (`shade`).
    let card = if in_medium { 0 } else { card_of(s, hit.prim, p.hit) };
    let card_lit = if card > 0 { let record = cluster_record(s, card - 1); if record.w > 0.5 { record.z } else { 1.0 } } else { 1.0 };
    let n_lights = s.params.counts.w;
    let mut written = 0usize;
    let mut k = 0;
    while k < n_lights + 3 {
        let mut wi = Vec3::ZERO;
        let mut dist = 1e30;
        let mut li = Vec3::ZERO;
        let mut pdf = 0.0;
        if k < n_lights {
            let light = at(s.lights, k);
            let to = light.pos.xyz() - above;
            let d2 = to.dot(to);
            wi = to / d2.sqrt();
            dist = d2.sqrt();
            li = light.intensity.xyz() * spot(&light, -wi) / d2;
        } else if k == n_lights {
            // The sun: a point for lobes that can't resolve its disc, else its disc with MIS.
            if flags & FLAG_SUN != 0 && !sun_counted {
                let sd = s.params.sun_dir.xyz();
                let solid_angle = sun_solid_angle(s);
                if in_medium || lobe.pdf(wo, sd) * solid_angle < POINT_SUN {
                    wi = sd;
                    li = s.params.sun_irr.xyz() * sun_transmittance(s, above);
                    if in_medium {
                        li *= sun_share;
                    }
                } else {
                    // Uniformly in the cone, by 1 - cos θ (as `sun_angle`, without the
                    // rounding of cos θ near 1).
                    let u = decide(s, pixel, p.state.w, depth, SOBOL_SKY, &mut rng);
                    let one_minus = u.z * solid_angle / (2.0 * PI);
                    let cos_t = 1.0 - one_minus;
                    let sin_t = (one_minus * (2.0 - one_minus)).max(0.0).sqrt();
                    let phi = 2.0 * PI * u.w;
                    let (t, b) = basis(sd);
                    wi = t * (sin_t * phi.cos()) + b * (sin_t * phi.sin()) + sd * cos_t;
                    pdf = sun_disc_pdf(s, wi);
                    if pdf > 0.0 {
                        li = sun_disc(s, above, wi);
                    }
                }
            }
        } else if k == n_lights + 1 {
            // One area light, by power.
            if flags & FLAG_SAMPLE_LIGHTS != 0 && n_emitters > 0 {
                let u = decide(s, pixel, p.state.w, depth, SOBOL_LIGHT, &mut rng);
                let e = search(s, s.params.offs.y, n_emitters, u.z);
                let pmf = emitter_probability(s, e);
                let pi = at(s.tables, s.params.offs.x + e).to_bits();
                // (A light the host samples takes a third number: the point's fourth.)
                let (y, ny, light_pdf) = sample_any_light(s, pi, above, u.x, u.y, u.w);
                let to = y - above;
                let d = to.length();
                wi = to / d;
                dist = d * (1.0 - 1e-4) - eps;
                if light_pdf > 0.0 {
                    pdf = pmf * light_pdf;
                    li = light_emitted(s, pi, whole_prim(s, pi).info.y, y, ny, -wi);
                }
            }
        } else if !exclusive && flags & FLAG_SAMPLE_ENV != 0 {
            // The sky, by its brightness: its light found by the `sky` kernel (`q1`).
            let u = decide(s, pixel, p.state.w, depth, SOBOL_SKY, &mut rng);
            let es = env_sample(s, u.x, u.y);
            if es.w > 0.0 {
                wi = es.xyz();
                pdf = es.w;
                li = Vec3::ONE;
            }
        }
        // (A leaf's light from behind it reaches its far side.)
        let behind = leaf && wi.dot(ns) < 0.0;
        if li.dot(li) > 0.0 {
            let (mut f, lobe_pdf) = lobe.eval_pdf(wo, wi);
            if leaf {
                f = if behind { mat.c1.xyz() } else { mat.c0.xyz() } * (wi.dot(ns).abs() / PI);
            }
            let mut w = if pdf > 0.0 { power_heuristic(pdf, lobe_pdf) / pdf } else { 1.0 };
            if exclusive && pdf > 0.0 {
                // Light sampling alone.
                w = 1.0 / pdf;
            }
            if M::ON && in_medium {
                f = medium_albedo * medium_phase(s.tables, medium, peak, rd.dot(wi));
            }
            if water {
                // With the sun, its glitter: F D / (4 cos θv).
                if k == n_lights && wi.dot(water_up) > 0.0 && water_n.dot(wi) > 0.0 {
                    let h = (wi + wo).normalize();
                    // (Regularised after the path has scattered, as `PhysicalOcean::glint` is.)
                    let roughness = mat.p.y.max(floor_alpha * floor_alpha);
                    let glint = water_fresnel(h.dot(wo)) * ripple_density(water_n, h, roughness) / (4.0 * water_n.dot(wo));
                    if glint > 1e-6 {
                        f += Vec3::splat(glint * glint_share);
                    }
                }
            }
            if f.dot(f) > 0.0 && (card_lit >= 1.0 || rand(&mut rng) < card_lit) {
                // Left for `trace_shadows`, which finds whether it arrives: past the media in
                // the way too, and the sun, with Oz, an octave at a time, each its own ray.
                let octaves = if M::ON && k == n_lights && oz > 0 { oz } else { 1 };
                let (mut thinned, mut share) = (1.0, 1.0);
                let mut g = oz_by.w;
                let sky = if k == n_lights + 2 { SHADOW_SKY } else { 0 };
                let mut octave = 0;
                while octave < octaves && written < s.params.shadows.x as usize {
                    let fi = if octave == 0 { f } else { medium_albedo * shared::phase::henyey_greenstein(rd.dot(wi), g) };
                    let light = if sky != 0 { beta * fi * (share * w) } else { beta * fi * li * (share * w) };
                    let same = if octave > 0 { SHADOW_SAME } else { 0 };
                    shadows[base + written] = shadow_record(if behind { through } else { above }, wi, dist, thinned, light, (flags_p & SHADOW_FLAGS) | sky | same);
                    written += 1;
                    thinned *= oz_by.x;
                    share *= oz_by.y;
                    g *= oz_by.z;
                    octave += 1;
                }
            }
        }
        k += 1;
    }
    if written < s.params.shadows.x as usize {
        shadows[base + written] = SkyQuery::NONE;
    }
    // The next ray.
    if depth >= max_depth {
        return finish(p, ro, rd, beta, l, rays, rng, flags_p, prev_pdf, depth, q0, q1);
    }
    if M::ON && in_medium {
        // By the phase function, which the direction is drawn in proportion to.
        let wi = medium_scatter(s.tables, medium, peak, rd, &mut rng);
        if !survives(s, depth, medium_albedo, &mut beta, &mut rng) {
            return finish(p, ro, rd, beta, l, rays, rng, flags_p, prev_pdf, depth, q0, q1);
        }
        beta *= medium_albedo;
        // The next vertex's sunlight by the continuation and by a probe, where the phase
        // function is peaked enough to need it (and the sun isn't counted by the Oz
        // approximation's octaves, at the first vertex alone); and the sun's glitter on the
        // sea, where there is one, likewise.
        if flags & FLAG_SUN != 0 && at(s.tables, medium + MEDIUM_PROBES) > 0.0 {
            let mean_cosine = if peak >= 1.0 { 0.0 } else { at(s.tables, medium + MEDIUM_MEAN_COSINE + if peak > 0.0 { 1 } else { 0 }) };
            let (mut share, mut probe) = (1.0, Vec4::ZERO);
            if oz == 0 && mean_cosine > 0.2 {
                let sent = send_probe(s, medium, peak, rd, wi, &mut rng);
                share = sent.0;
                probe = sent.1;
            }
            let (mut glint_share, mut glitter) = (1.0, Vec4::ZERO);
            if sea_glitter(s) > 0.0 {
                let sent = send_glitter_probe(s, medium, peak, point, rd, wi, &mut rng);
                glint_share = sent.0;
                glitter = sent.1;
            }
            let (mut next, a, b) = carry_on(p, point, wi, beta, l, rays, rng, flags_p | PATH_LIGHTS_COUNTED | PATH_SUN_SHARED, pack_shares(share, glint_share), depth + 1, q0, q1);
            let packed = pack_probes(probe, glitter);
            next.hit = packed.0;
            next.state.z = packed.1;
            return (next, a, b);
        }
        return carry_on(p, point, wi, beta, l, rays, rng, flags_p | PATH_LIGHTS_COUNTED, 0.0, depth + 1, q0, q1);
    }
    if water {
        // A ripple's normal about the surface's (`sample_ripple`: Gaussian slopes), and the
        // reflection from it, weighted by Fresnel's equations.
        let r = (-mat.p.y * (1.0 - rand(&mut rng)).ln()).sqrt();
        let phi = 2.0 * PI * rand(&mut rng);
        let t = if water_n.x.abs() < 0.9 { Vec3::X } else { Vec3::Z };
        let a = (t - water_n * water_n.dot(t)).normalize();
        let b = water_n.cross(a);
        let m = (water_n - a * (r * phi.cos()) - b * (r * phi.sin())).normalize();
        let reflected = rd - m * 2.0 * m.dot(rd);
        let weight = Vec3::splat(water_fresnel(m.dot(wo).max(0.0)));
        if !(reflected.dot(water_up) > 0.0 && m.dot(wo) > 0.0) || !survives(s, depth, weight, &mut beta, &mut rng) {
            return finish(p, ro, rd, beta, l, rays, rng, flags_p, prev_pdf, depth, q0, q1);
        }
        beta *= weight;
        // From where the renderer's reflection leaves: the hit, off the surface by its bias,
        // then a millimetre up. Not `above`, whose offset is some ten times that: these rays
        // skim the waves, and how many meet the next one depends on where they start. (Both
        // at least what f32 resolves at this point, for a sea a planet wide.)
        let reach = 2e-6 * (1.0 + point.abs().max_element());
        let from = point + ng * s.params.misc.z.max(reach) + water_up * reach.max(1e-3);
        return carry_on(p, from, reflected.normalize(), beta, l, rays, rng, flags_p | PATH_LIGHTS_COUNTED, 0.0, depth + 1, q0, q1);
    }
    let u = decide(s, pixel, p.state.w, depth, SOBOL_SCATTER, &mut rng);
    if leaf {
        // Reflected or transmitted in proportion to the luminance of each (`Leaf::scatter`),
        // cosine-weighted about the normal on that side, from that side.
        let (reflects, transmits) = (mat.c0.xyz(), mat.c1.xyz());
        let luminance = |c: Vec3| c.dot(Vec3::new(0.2126, 0.7152, 0.0722));
        let (lr, lt) = (luminance(reflects), luminance(transmits));
        if lr + lt <= 0.0 {
            return finish(p, ro, rd, beta, l, rays, rng, flags_p, prev_pdf, depth, q0, q1);
        }
        let p_reflect = lr / (lr + lt);
        let (n_out, weight, from) = if u.w < p_reflect {
            (ns, reflects / p_reflect, point + ng * eps)
        } else {
            (-ns, transmits / (1.0 - p_reflect), through)
        };
        let wi = cosine_sample(n_out, u.x, u.y);
        if !survives(s, depth, weight, &mut beta, &mut rng) {
            return finish(p, ro, rd, beta, l, rays, rng, flags_p, prev_pdf, depth, q0, q1);
        }
        beta *= weight;
        return carry_on(p, from, wi, beta, l, rays, rng, flags_p | PATH_LIGHTS_COUNTED, 0.0, depth + 1, q0, q1);
    }
    if rock {
        // Cosine-weighted about the bumped normal, weighted by the albedo; mirrored in the
        // surface where the bump tilted it into it (`Rock::scatter`).
        let mut wi = lobe.sample(wo, u.x, u.y, u.z);
        if wi.dot(wi) == 0.0 {
            wi = ns;
        }
        let into = wi.dot(ng);
        if into < 0.0 {
            wi -= ng * (2.0 * into);
        }
        let weight = mat.c0.xyz();
        if !survives(s, depth, weight, &mut beta, &mut rng) {
            return finish(p, ro, rd, beta, l, rays, rng, flags_p, prev_pdf, depth, q0, q1);
        }
        beta *= weight;
        return carry_on(p, point + ng * eps, wi.normalize(), beta, l, rays, rng, flags_p | PATH_LIGHTS_COUNTED, 0.0, depth + 1, q0, q1);
    }
    let wi = lobe.sample(wo, u.x, u.y, u.z);
    let (f, pdf) = lobe.eval_pdf(wo, wi);
    if wi.dot(wi) == 0.0 || pdf <= 0.0 {
        return finish(p, ro, rd, beta, l, rays, rng, flags_p, prev_pdf, depth, q0, q1);
    }
    let weight = f / pdf;
    if !survives(s, depth, weight, &mut beta, &mut rng) {
        return finish(p, ro, rd, beta, l, rays, rng, flags_p, prev_pdf, depth, q0, q1);
    }
    beta *= weight;
    let side = if wi.dot(ng) < 0.0 { -ng } else { ng };
    carry_on(p, point + side * eps, wi, beta, l, rays, rng, flags_p, pdf, depth + 1, q0, q1)
}

/// The shadow rays `shade` left for path `p` (in `shadows` from `base`): whether each arrives,
/// past what blocks it (`shadow_through`) and the media in its way (`media_transmittance`), and the
/// light of those that do, added to the path; the sky's sample's ray, if clear, becomes the
/// path's second sky query (`q1`). The third of a round's stages, between the shading kernels
/// and the sky's: what holds a traversal and the walks, so the shading kernels needn't.
pub fn trace_shadows<M: Media>(s: &Scene, p: &PathState, shadows: &[SkyQuery], base: usize, q1: &mut SkyQuery) -> PathState {
    let mut next = *p;
    let mut l = p.l.xyz();
    let mut rays = p.l.w as u32;
    let mut rng = p.state.x;
    let mut through = Vec3::ONE;
    let mut j = 0;
    while j < s.params.shadows.x as usize {
        let r = shadows[base + j];
        if r.weight.w == 0.0 {
            break;
        }
        let bits = float_as_bits(r.weight.w);
        let (from, distance, wi) = (r.o.xyz(), r.o.w, r.d.xyz());
        if bits & SHADOW_SAME == 0 {
            rays += 1;
            // (Past the cards of the cluster its vertex is on, as the path's own next ray.)
            through = shadow_through(s, from, wi, distance, p.leave.xy());
        }
        if through.max_element() > 0.0 {
            let mut light = r.weight.xyz() * through;
            if M::ON {
                light *= media_transmittance(s, from, wi, distance, bits & SHADOW_FLAGS, true, r.d.w, &mut rng);
            }
            if bits & SHADOW_SKY != 0 {
                *q1 = SkyQuery::sky(from, wi, light);
            } else {
                l += light;
            }
        }
        j += 1;
    }
    next.l = l.extend(rays as f32);
    next.state.x = rng;
    next
}

/// The radiance along one camera ray, a vertex at a time as on the GPU (`bounce`, then its sky
/// queries): for the tests, on the CPU. `rays` counts the rays traced.
#[cfg(not(target_arch = "spirv"))]
pub fn radiance(s: &Scene, ro: Vec3, rd: Vec3, rng: &mut u32, rays: &mut u32) -> Vec3 {
    let ray = CameraRay { o: ro.extend(1.0), d: rd.normalize().extend(1.0) };
    let mut p = PathState::start(0, 0, 0, &ray);
    p.state.x = *rng;
    // Its decisions' points (`decide`) scrambled by the generator's state, so that calls with
    // one generator after another are independent samples.
    let pixel = pcg(*rng ^ 0x5bd1_e995);
    loop {
        let (next, q0, q1) = bounce(s, &p, pixel);
        p = next;
        p.l += (sky_light(s, &q0) + sky_light(s, &q1)).extend(0.0);
        if p.state.y & PATH_ACTIVE == 0 {
            break;
        }
    }
    *rng = p.state.x;
    *rays = p.l.w as u32;
    p.l.xyz()
}

/// The pixel this invocation serves (dispatched as rows of at most 65535 workgroups), if any.
#[cfg(target_arch = "spirv")]
fn pixel(gid: UVec3, params: &Params) -> Option<usize> {
    let index = gid.x + gid.y * (65535 * 64);
    if index >= params.dims.x * params.dims.y { None } else { Some(index as usize) }
}

// ---- Clouds: the renderer's own density functions (the `shared` crate, generic over the
// float they compute in), compiled here at f32 with their tables read from `tables`. ----

/// A buffer of floats as the shared functions read their tables: texels as they are, and
/// integers (a permutation) as the floats that hold them exactly.
pub struct FloatTables<'a>(pub &'a [f32]);

impl shared::Tables<f32> for FloatTables<'_> {
    #[inline]
    fn value(&self, i: u32) -> f32 {
        at(self.0, i)
    }

    #[inline]
    fn index(&self, i: u32) -> u32 {
        at(self.0, i) as u32
    }
}

/// A flat Nubis cloud layer's record in a table (`shared::clouds::NubisField`; the renderer's
/// `NubisCloudLayer::export`): its recipe's seven numbers in their fields' order, its densest
/// extinction, its weather map's corner (x, z), texel and texels a side, and the square it
/// fills (least x and z, greatest x and z); then the shape noise's permutation (512 entries),
/// the Worley texture, the weather map's corners and its texels' maxima.
pub const NUBIS_HEADER: u32 = 16;
pub const NUBIS_PERMUTATION: u32 = 512;

/// The layer whose record begins at `base`.
pub fn load_nubis(tables: &[f32], base: u32) -> shared::clouds::NubisField<f32> {
    let worley = base + NUBIS_HEADER + NUBIS_PERMUTATION;
    let n = at(tables, base + 11) as u32;
    let corners = worley + shared::clouds::WORLEY_N * shared::clouds::WORLEY_N * shared::clouds::WORLEY_N;
    shared::clouds::NubisField {
        recipe: shared::clouds::Nubis {
            base: at(tables, base), top: at(tables, base + 1), coverage: at(tables, base + 2), cloud_type: at(tables, base + 3),
            shape_size: at(tables, base + 4), detail_size: at(tables, base + 5), erosion: at(tables, base + 6),
            perm: base + NUBIS_HEADER, worley,
        },
        max_density: at(tables, base + 7),
        weather: shared::clouds::WeatherGrid {
            x: at(tables, base + 8), z: at(tables, base + 9), texel: at(tables, base + 10), n,
            corners, maxima: corners + (n + 1) * (n + 1),
        },
    }
}

/// The cloud's density, as a fraction of its densest, at `p` under weather `weather`: the
/// renderer's `NubisCloudLayer::fraction_at`, the same functions at f32.
pub fn nubis_fraction(tables: &[f32], base: u32, p: Vec3, weather: f32) -> f32 {
    let layer = load_nubis(tables, base).recipe;
    match layer.height(p.y) {
        Some(h) => layer.fraction(&FloatTables(tables), h, weather, p.x, p.y, p.z),
        None => 0.0,
    }
}

/// A kernel's random numbers (`rand`), as the shared walks draw them.
pub struct Hashed(pub u32);

impl shared::Random<f32> for Hashed {
    #[inline]
    fn next(&mut self) -> f32 {
        rand(&mut self.0)
    }
}

/// How much light gets through the cloud layer along the ray from `tmin` to `tmax`: the
/// renderer's `Volume::transmittance` for a box of it, the same walk
/// (`shared::media::ratio_track`) at f32. One estimate, whose mean is exp(-optical depth).
pub fn nubis_transmittance(tables: &[f32], base: u32, ro: Vec3, rd: Vec3, tmin: f32, tmax: f32, rng: &mut u32) -> f32 {
    let field = load_nubis(tables, base);
    // The stretch of the ray in the layer's box.
    let inv = Vec3::ONE / rd;
    let lo = Vec3::new(at(tables, base + 12), field.recipe.base, at(tables, base + 13));
    let hi = Vec3::new(at(tables, base + 14), field.recipe.top, at(tables, base + 15));
    let (a, b) = ((lo - ro) * inv, (hi - ro) * inv);
    let (near, far) = slab(a.x, b.x, tmin, tmax);
    let (near, far) = slab(a.y, b.y, near, far);
    let (near, far) = slab(a.z, b.z, near, far);
    if near >= far {
        return 1.0;
    }
    let mut random = Hashed(*rng);
    let medium = shared::clouds::NubisMedium(&field, &FloatTables(tables));
    let through = shared::media::ratio_track(&medium, (ro.x, ro.y, ro.z), (rd.x, rd.y, rd.z), near, far, 0.0, 1.0, 1.0, &mut random);
    *rng = random.0;
    match through {
        Some(t) => t,
        None => 0.0,
    }
}

/// How many estimates of the transmittance `probe_clouds` averages for a ray.
pub const PROBE_ESTIMATES: u32 = 64;

/// What `probe` is asked for: a Nubis layer's density, light through it along rays, or a layer
/// of altocumulus's density.
pub const PROBE_DENSITY: u32 = 0;
pub const PROBE_RAYS: u32 = 1;
pub const PROBE_ALTOCUMULUS: u32 = 2;
/// And of cirrus's.
pub const PROBE_CIRRUS: u32 = 3;
/// And of precipitation's, as a fraction of its greatest.
pub const PROBE_RAIN: u32 = 4;
/// And of mammatus's.
pub const PROBE_MAMMATUS: u32 = 5;
/// And of a cumulonimbus's.
pub const PROBE_CUMULONIMBUS: u32 = 6;

/// What `probe_clouds` computes for probe `i`: the density at a point (its w the weather),
/// or, with `PROBE_RAYS`, the mean of `PROBE_ESTIMATES` estimates of the transmittance along the ray
/// from `a` (its w how far) in direction `b`, from the random numbers `pcg(i)` begins.
pub fn probe(tables: &[f32], base: u32, i: u32, a: Vec4, b: Vec4, what: u32) -> f32 {
    if what == PROBE_ALTOCUMULUS {
        return load_benard(tables, base).fraction(&FloatTables(tables), a.x, a.y, a.z);
    }
    if what == PROBE_CIRRUS {
        return load_cirrus(tables, base).fraction(&FloatTables(tables), a.x, a.y, a.z);
    }
    if what == PROBE_CUMULONIMBUS {
        return load_cumulonimbus(tables, base).fraction(&FloatTables(tables), a.x, a.y, a.z).0;
    }
    if what == PROBE_MAMMATUS {
        return load_mammatus(tables, base).fraction(&FloatTables(tables), a.x, a.y, a.z);
    }
    if what == PROBE_RAIN {
        let rain = load_rain(tables, base);
        return rain.density(&FloatTables(tables), a.x, a.y, a.z) / rain.peak_extinction();
    }
    if what != PROBE_RAYS {
        return nubis_fraction(tables, base, a.xyz(), a.w);
    }
    let mut rng = pcg(i);
    let mut sum = 0.0;
    let mut k = 0;
    while k < PROBE_ESTIMATES {
        sum += nubis_transmittance(tables, base, a.xyz(), b.xyz(), 0.0, a.w, &mut rng);
        k += 1;
    }
    sum / PROBE_ESTIMATES as f32
}

/// The clouds on the device, for checking what the shared functions compute there against the
/// renderer's (`probe`): `counts.x` probes of the layer whose record is at `offs.x`, two
/// vectors each in `points`, the answer in the second's w; `counts.y` says what is asked
/// (`PROBE_*`). Not part of a render; the volume kernels will call these functions as this does.
#[cfg(target_arch = "spirv")]
#[spirv(compute(threads(64)))]
pub fn probe_clouds(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] params: &Params,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 1)] tables: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] points: &mut [Vec4],
) {
    if gid.x >= params.counts.x {
        return;
    }
    let i = gid.x as usize;
    let (a, b) = (points[2 * i], points[2 * i + 1]);
    points[2 * i + 1].w = probe(tables, params.offs.x, gid.x, a, b, params.counts.y);
}

// ---- Media in a render: a path's ray is tracked through each medium before the surface it
// hits (`media_collision`, in `intersect`), a collision is a vertex of the path (`shade`), and
// every shadow ray is dimmed by the media it crosses (`media_transmittance`). The walks, the
// densities and the phase functions are the renderer's own, from the `shared` crate; the
// vertex follows the renderer's `volume::VolumeMaterial::scatter`, which has the account of
// what it does and why. ----

/// A medium's record in `tables` (the renderer's `gpu::media_records`), `MEDIUM_SIZE` floats:
/// its kind; its box (least corner, greatest); its extinction (`MEDIUM_CONSTANT`) or the bits
/// of where its cloud layer's record is (`MEDIUM_NUBIS`, `MEDIUM_BENARD`, `MEDIUM_CIRRUS`, `MEDIUM_RAIN`, `MEDIUM_MAMMATUS`, `MEDIUM_CUMULONIMBUS`); the radius of the planet it curves
/// round, or 0 where it is flat; the factor on every medium's density for segments of a path
/// that last scattered here, and on its own for one that has left a surface (delta-M
/// truncation: the renderer's `Volume::truncated`); a lower bound on its extinction; its phase
/// function (`PHASE_*`: Henyey-Greenstein's g, or the droplets' blend's g, Draine's g and α,
/// and Draine's share); its albedo; the fraction of its scattering in the forward peak that
/// truncation takes as none; and for the similarity relations (the renderer's
/// `ScatteringApproximation::similarity_after`), that factor on densities once a path has
/// scattered as often as they begin at, that number, and the mean cosine of its scattering
/// whole and truncated; and the Oz approximation's octaves and factors (`MEDIUM_OZ`).
pub const MEDIUM_SIZE: u32 = 30;
pub const MEDIUM_BOX: u32 = 1;
pub const MEDIUM_DENSITY: u32 = 7;
pub const MEDIUM_RADIUS: u32 = 8;
pub const MEDIUM_SCALE: u32 = 9;
pub const MEDIUM_LOWER: u32 = 10;
pub const MEDIUM_PHASE: u32 = 11;
pub const MEDIUM_ALBEDO: u32 = 16;
pub const MEDIUM_PEAK: u32 = 19;
pub const MEDIUM_REDUCED_SCALE: u32 = 20;
pub const MEDIUM_REDUCED_FROM: u32 = 21;
pub const MEDIUM_MEAN_COSINE: u32 = 22;
/// The Oz approximation's octaves (0 without it), then its factors a octave on the extinction,
/// the weight and the mean cosine (the renderer's `volume::Oz`).
pub const MEDIUM_OZ: u32 = 24;
/// Whether its vertices send sun probes (the renderer's `VolumeMaterial::sun_probes`).
pub const MEDIUM_PROBES: u32 = 28;
/// The bits of where its majorant grid's record is (`GRID_*`), 0 for none.
pub const MEDIUM_GRID: u32 = 29;
/// A majorant grid's record (the renderer's `kernels::majorant_grid`): its least corner in
/// the world, a cell's size, the cells along each axis, then the cells x fastest, z slowest,
/// each the most density found at a lattice of points in it, times a margin. Sampled, so not
/// a proof of a bound: the walks stay unbiased where the density exceeds it
/// (`shared::media::delta_track_weighted`, and ratio tracking's signed estimates).
pub const GRID_LO: u32 = 0;
pub const GRID_CELL: u32 = 3;
pub const GRID_N: u32 = 6;
pub const GRID_CELLS: u32 = 9;
pub const MEDIUM_CONSTANT: u32 = 0;
pub const MEDIUM_NUBIS: u32 = 1;
pub const MEDIUM_BENARD: u32 = 2;
pub const MEDIUM_CIRRUS: u32 = 3;
pub const MEDIUM_RAIN: u32 = 4;
pub const MEDIUM_MAMMATUS: u32 = 5;
pub const MEDIUM_CUMULONIMBUS: u32 = 6;
pub const PHASE_HENYEY_GREENSTEIN: u32 = 0;
pub const PHASE_DROPLETS: u32 = 1;

/// A layer of altocumulus's record in a table (`shared::altocumulus::Benard`; the renderer's
/// `BenardAltocumulus::export`): its recipe's 23 numbers in their fields' order, and its seed's
/// bits, and its map of column tops (`Benard::tops`: its corner's x and z, its texel and its
/// texels a side, 0 for none); then the permutations of the lattice's warp and of the
/// patches (512 entries each), the Worley texture, and the map's tops.
pub const BENARD_HEADER: u32 = 28;

/// The layer whose record begins at `base`.
pub fn load_benard(tables: &[f32], base: u32) -> shared::altocumulus::Benard<f32> {
    // (No closure over `tables`: one that holds a slice is a struct naga refuses.)
    shared::altocumulus::Benard {
        base: at(tables, base), thickness: at(tables, base + 1), max_density: at(tables, base + 2), cell_size: at(tables, base + 3), coverage: at(tables, base + 4), regularity: at(tables, base + 5), anisotropy: at(tables, base + 6),
        wind: (at(tables, base + 7), at(tables, base + 8)), undulation: at(tables, base + 9), wavelength: at(tables, base + 10), patchiness: at(tables, base + 11), patch_size: at(tables, base + 12), warp: at(tables, base + 13),
        lumpiness: at(tables, base + 14), detail_size: at(tables, base + 15), erosion: at(tables, base + 16), center: (at(tables, base + 17), at(tables, base + 18)), extent: at(tables, base + 19), fade: at(tables, base + 20),
        castellanus: at(tables, base + 21), turret_height: at(tables, base + 22), seed: at(tables, base + 23).to_bits(),
        warp_perm: base + BENARD_HEADER, patch_perm: base + BENARD_HEADER + NUBIS_PERMUTATION,
        worley: base + BENARD_HEADER + 2 * NUBIS_PERMUTATION,
        tops: shared::clouds::WeatherGrid {
            x: at(tables, base + 24), z: at(tables, base + 25), texel: at(tables, base + 26), n: at(tables, base + 27) as u32,
            corners: 0,
            maxima: base + BENARD_HEADER + 2 * NUBIS_PERMUTATION + shared::clouds::WORLEY_N * shared::clouds::WORLEY_N * shared::clouds::WORLEY_N,
        },
    }
}

/// A layer of cirrus's record in a table (`shared::cirrus::Cirrus`; the renderer's
/// `HoganKewCirrus::export`): its recipe's 29 numbers in their fields' order; then the
/// permutations of the fibres' noise and of the flow's (512 entries each), and the generating
/// field.
pub const CIRRUS_HEADER: u32 = 29;

/// The layer whose record begins at `base`.
pub fn load_cirrus(tables: &[f32], base: u32) -> shared::cirrus::Cirrus<f32> {
    shared::cirrus::Cirrus {
        base: at(tables, base), top: at(tables, base + 1), max_density: at(tables, base + 2), generating_depth: at(tables, base + 3),
        fall_depth: at(tables, base + 4), sublimation: at(tables, base + 5), wind: (at(tables, base + 6), at(tables, base + 7)),
        shear: at(tables, base + 8), generating_wind: at(tables, base + 9), fall_speed: at(tables, base + 10),
        fall_speed_spread: at(tables, base + 11), veer: at(tables, base + 12), edge: at(tables, base + 13),
        flow_size: at(tables, base + 14), flow: at(tables, base + 15), fibre_width: at(tables, base + 16), fibres: at(tables, base + 17),
        turbulence_size: at(tables, base + 18), turbulence: at(tables, base + 19), drift: at(tables, base + 20),
        patchiness: at(tables, base + 21), patch_size: at(tables, base + 22), center: (at(tables, base + 23), at(tables, base + 24)),
        extent: at(tables, base + 25), fade: at(tables, base + 26), texel: at(tables, base + 27), threshold: at(tables, base + 28),
        detail_perm: base + CIRRUS_HEADER, curl_perm: base + CIRRUS_HEADER + NUBIS_PERMUTATION,
        field: base + CIRRUS_HEADER + 2 * NUBIS_PERMUTATION,
    }
}

/// Precipitation's record in a table (`shared::rain::Rain`; the renderer's
/// `Precipitation::export`): its recipe's 21 numbers in their fields' order (what falls as a
/// number, and whether it evaporates and melts as 0 or 1); then the permutations of the
/// cells' noise and of the streaks' (512 entries each).
pub const RAIN_HEADER: u32 = 21;

/// The precipitation whose record begins at `base`.
pub fn load_rain(tables: &[f32], base: u32) -> shared::rain::Rain<f32> {
    shared::rain::Rain {
        base: at(tables, base), ground: at(tables, base + 1), rain_rate: at(tables, base + 2), cell_size: at(tables, base + 3),
        coverage: at(tables, base + 4), fall_depth: at(tables, base + 5), shear: at(tables, base + 6),
        wind: (at(tables, base + 7), at(tables, base + 8)), streak_size: at(tables, base + 9), streakiness: at(tables, base + 10),
        base_variation: at(tables, base + 11), center: (at(tables, base + 12), at(tables, base + 13)), radius: at(tables, base + 14),
        fade: at(tables, base + 15), kind: at(tables, base + 16) as u32, hail_size: at(tables, base + 17),
        melting_level: at(tables, base + 18), evaporates: at(tables, base + 19) > 0.5, melts: at(tables, base + 20) > 0.5,
        cells: base + RAIN_HEADER, streaks: base + RAIN_HEADER + NUBIS_PERMUTATION,
    }
}

/// Mammatus's record in a table (`shared::mammatus::Mammatus`; the renderer's
/// `Mammatus::export`): its recipe's 29 numbers in their fields' order and its seed's bits;
/// then the permutation of its noise (512 entries).
pub const MAMMATUS_HEADER: u32 = 30;

/// The mammatus whose record begins at `base`.
pub fn load_mammatus(tables: &[f32], base: u32) -> shared::mammatus::Mammatus<f32> {
    shared::mammatus::Mammatus {
        base: at(tables, base), thickness: at(tables, base + 1), base_variation: at(tables, base + 2), base_size: at(tables, base + 3),
        sag: at(tables, base + 4), sag_distance: at(tables, base + 5), base_softness: at(tables, base + 6),
        top_variation: at(tables, base + 7), anvil_density: at(tables, base + 8), pouch_density: at(tables, base + 9),
        pouch_size: at(tables, base + 10), pouch_depth: at(tables, base + 11), coverage: at(tables, base + 12),
        regularity: at(tables, base + 13), clustering: at(tables, base + 14), cluster_size: at(tables, base + 15),
        edge_sharpness: at(tables, base + 16), roughness: at(tables, base + 17), detail_size: at(tables, base + 18),
        edge_direction: (at(tables, base + 19), at(tables, base + 20)), edge_distance: at(tables, base + 21),
        edge_raggedness: at(tables, base + 22), edge_taper: at(tables, base + 23), center: (at(tables, base + 24), at(tables, base + 25)),
        extent: at(tables, base + 26), fade: at(tables, base + 27), pouch_band: at(tables, base + 28),
        seed: at(tables, base + 29).to_bits(), perm: base + MAMMATUS_HEADER,
    }
}

/// A cumulonimbus's record in a table (`shared::cumulonimbus::Cumulonimbus`; the renderer's
/// `Cumulonimbus::export`): its recipe's 19 numbers in their fields' order and how many
/// towers it has; then the permutation of its noise (512 entries), the Worley texture of its
/// billows, and its towers (`TOWER_SIZE` numbers each).
pub const CUMULONIMBUS_HEADER: u32 = 20;

/// The cumulonimbus whose record begins at `base`.
pub fn load_cumulonimbus(tables: &[f32], base: u32) -> shared::cumulonimbus::Cumulonimbus<f32> {
    let worley = base + CUMULONIMBUS_HEADER + NUBIS_PERMUTATION;
    shared::cumulonimbus::Cumulonimbus {
        base: at(tables, base), tropopause: at(tables, base + 1), radius: at(tables, base + 2), lean: at(tables, base + 3),
        wind: (at(tables, base + 4), at(tables, base + 5)), upper_wind: at(tables, base + 6), outflow_speed: at(tables, base + 7),
        anvil_thickness: at(tables, base + 8), glaciation: at(tables, base + 9), density: at(tables, base + 10),
        ice_density: at(tables, base + 11), billowing: at(tables, base + 12), softness: at(tables, base + 13),
        billow: at(tables, base + 14), anvil_length: at(tables, base + 15), anvil_back: at(tables, base + 16),
        bottom: at(tables, base + 17), top: at(tables, base + 18), tower_count: at(tables, base + 19) as u32,
        perm: base + CUMULONIMBUS_HEADER, worley,
        towers: worley + shared::clouds::WORLEY_N * shared::clouds::WORLEY_N * shared::clouds::WORLEY_N,
    }
}

/// The most any kind of layer's loader reads from where its record begins, before the tables
/// it points to: a medium loads every kind's recipe from its own record when its layer is of
/// another kind (`load_medium`, so that one struct holds them all for rust-gpu), so the
/// tables run on this far past the last medium's (the renderer's `kernels::media_records`).
pub const LAYER_HEADER_MOST: u32 = most(&[NUBIS_HEADER, BENARD_HEADER, CIRRUS_HEADER, RAIN_HEADER, MAMMATUS_HEADER, CUMULONIMBUS_HEADER]);

const fn most(of: &[u32]) -> u32 {
    let mut m = 0;
    let mut i = 0;
    while i < of.len() {
        if of[i] > m {
            m = of[i];
        }
        i += 1;
    }
    m
}

/// A medium as the shared walks take one.
pub struct KernelMedium<'a> {
    pub tables: FloatTables<'a>,
    pub kind: u32,
    /// Where its majorant grid is (`MEDIUM_GRID`), 0 for none.
    pub grid: u32,
    pub sigma: f32,
    pub radius: f32,
    pub nubis: shared::clouds::NubisField<f32>,
    pub benard: shared::altocumulus::Benard<f32>,
    pub cirrus: shared::cirrus::Cirrus<f32>,
    pub rain: shared::rain::Rain<f32>,
    pub mammatus: shared::mammatus::Mammatus<f32>,
    pub cumulonimbus: shared::cumulonimbus::Cumulonimbus<f32>,
}

/// A medium's cloud layer in its own flat coordinates, of whichever kind: so that what is
/// around it (the planet's curve) is compiled once.
struct KernelLayer<'a> {
    tables: &'a FloatTables<'a>,
    kind: u32,
    nubis: &'a shared::clouds::NubisField<f32>,
    benard: &'a shared::altocumulus::Benard<f32>,
    cirrus: &'a shared::cirrus::Cirrus<f32>,
    rain: &'a shared::rain::Rain<f32>,
    mammatus: &'a shared::mammatus::Mammatus<f32>,
    cumulonimbus: &'a shared::cumulonimbus::Cumulonimbus<f32>,
}

impl shared::media::Medium<f32> for KernelLayer<'_> {
    fn density(&self, x: f32, y: f32, z: f32) -> f32 {
        if self.kind == MEDIUM_BENARD {
            self.benard.max_density * self.benard.fraction(self.tables, x, y, z)
        } else if self.kind == MEDIUM_CIRRUS {
            self.cirrus.max_density * self.cirrus.fraction(self.tables, x, y, z)
        } else if self.kind == MEDIUM_RAIN {
            self.rain.density(self.tables, x, y, z)
        } else if self.kind == MEDIUM_MAMMATUS {
            self.mammatus.density(self.tables, x, y, z)
        } else if self.kind == MEDIUM_CUMULONIMBUS {
            self.cumulonimbus.extinction(self.tables, x, y, z)
        } else {
            self.nubis.density(self.tables, x, y, z)
        }
    }

    fn bound(&self) -> f32 {
        if self.kind == MEDIUM_BENARD { self.benard.max_density } else if self.kind == MEDIUM_CIRRUS { self.cirrus.max_density } else if self.kind == MEDIUM_RAIN { self.rain.peak_extinction() } else if self.kind == MEDIUM_MAMMATUS { self.mammatus.bound() } else if self.kind == MEDIUM_CUMULONIMBUS { self.cumulonimbus.bound() } else { self.nubis.max_density }
    }

    fn majorant_from(&self, x: f32, y: f32, z: f32, dx: f32, dy: f32, dz: f32) -> (f32, f32) {
        if self.kind == MEDIUM_BENARD {
            self.benard.majorant_from(self.tables, x, y, z, dx, dy, dz)
        } else if self.kind == MEDIUM_CIRRUS {
            self.cirrus.majorant_from(y, dy)
        } else if self.kind == MEDIUM_RAIN {
            self.rain.majorant_from(y, dy)
        } else if self.kind == MEDIUM_MAMMATUS {
            self.mammatus.majorant_from(x, y, z, dx, dy, dz)
        } else if self.kind == MEDIUM_CUMULONIMBUS {
            self.cumulonimbus.majorant_from(y, dy)
        } else {
            self.nubis.majorant_from(self.tables, x, y, z, dx, dy, dz)
        }
    }
}

impl<'a> KernelMedium<'a> {
    fn layer(&'a self) -> KernelLayer<'a> {
        KernelLayer { tables: &self.tables, kind: self.kind, nubis: &self.nubis, benard: &self.benard, cirrus: &self.cirrus, rain: &self.rain, mammatus: &self.mammatus, cumulonimbus: &self.cumulonimbus }
    }
}

impl shared::media::Medium<f32> for KernelMedium<'_> {
    fn density(&self, x: f32, y: f32, z: f32) -> f32 {
        if self.kind == MEDIUM_CONSTANT {
            return self.sigma;
        }
        let q = if self.radius > 0.0 { shared::media::planet_local(self.radius, x, y, z) } else { (x, y, z) };
        self.layer().density(q.0, q.1, q.2)
    }

    fn bound(&self) -> f32 {
        if self.kind == MEDIUM_CONSTANT { self.sigma } else { self.layer().bound() }
    }

    fn majorant_from(&self, x: f32, y: f32, z: f32, dx: f32, dy: f32, dz: f32) -> (f32, f32) {
        self.majorant_along(x, y, z, dx, dy, dz, true)
    }

    /// Its majorant grid's bound, which is sampled, where the point is in the grid; else, or
    /// if not `sampled`, the layer's own.
    fn majorant_along(&self, x: f32, y: f32, z: f32, dx: f32, dy: f32, dz: f32, sampled: bool) -> (f32, f32) {
        if self.kind == MEDIUM_CONSTANT {
            return (self.sigma, INF);
        }
        if self.grid != 0 && sampled {
            // The cell, to its far side. (Not the least of it and the layer's bound: the
            // layer's costs more to find than its grid saves where cells are small.)
            let g = self.grid;
            let tables = self.tables.0;
            let lo = Vec3::new(at(tables, g + GRID_LO), at(tables, g + GRID_LO + 1), at(tables, g + GRID_LO + 2));
            let size = Vec3::new(at(tables, g + GRID_CELL), at(tables, g + GRID_CELL + 1), at(tables, g + GRID_CELL + 2));
            let n = UVec3::new(at(tables, g + GRID_N).to_bits(), at(tables, g + GRID_N + 1).to_bits(), at(tables, g + GRID_N + 2).to_bits());
            let f = (Vec3::new(x, y, z) - lo) / size;
            if f.x >= 0.0 && f.y >= 0.0 && f.z >= 0.0 && f.x < n.x as f32 && f.y < n.y as f32 && f.z < n.z as f32 {
                let c = UVec3::new(f.x as u32, f.y as u32, f.z as u32).min(n - UVec3::ONE);
                let cell = at(tables, g + GRID_CELLS + (c.z * n.y + c.y) * n.x + c.x);
                let exit = |f: f32, d: f32, size: f32| if d > 0.0 { (f.floor() + 1.0 - f) * size / d } else if d < 0.0 { (f - f.floor()) * size / -d } else { INF };
                // (Past the cell's face by a hair, so the next step starts in the next cell.)
                return (cell, exit(f.x, dx, size.x).min(exit(f.y, dy, size.y)).min(exit(f.z, dz, size.z)) * (1.0 + 1e-5) + 1e-4);
            }
        }
        let layer = self.layer();
        // (Round the planet by a change of coordinates, `OnPlanet`'s, and flat without one:
        // so that the layers' bounds, inlined at each call, are called from one place.)
        let (mut q, mut dq, mut speed) = ((x, y, z), (dx, dy, dz), 1.0);
        if self.radius > 0.0 {
            let curved = shared::media::planet_ray(self.radius, x, y, z, dx, dy, dz);
            if curved.2 <= 0.0 {
                return (layer.bound(), shared::media::curved_step());
            }
            q = curved.0;
            dq = curved.1;
            speed = curved.2;
        }
        let (majorant, length) = layer.majorant_from(q.0, q.1, q.2, dq.0, dq.1, dq.2);
        if self.radius > 0.0 { (majorant, (length / speed).min(shared::media::curved_step())) } else { (majorant, length) }
    }
}

/// The medium whose record begins at `base`.
pub fn load_medium(tables: &[f32], base: u32) -> KernelMedium<'_> {
    let kind = at(tables, base) as u32;
    // A medium has one layer's record at most: the other kinds' are any record's numbers,
    // unread.
    let record = at(tables, base + MEDIUM_DENSITY).to_bits();
    KernelMedium {
        tables: FloatTables(tables), kind, grid: at(tables, base + MEDIUM_GRID).to_bits(), sigma: at(tables, base + MEDIUM_DENSITY), radius: at(tables, base + MEDIUM_RADIUS),
        nubis: load_nubis(tables, if kind == MEDIUM_NUBIS { record } else { base }),
        benard: load_benard(tables, if kind == MEDIUM_BENARD { record } else { base }),
        cirrus: load_cirrus(tables, if kind == MEDIUM_CIRRUS { record } else { base }),
        rain: load_rain(tables, if kind == MEDIUM_RAIN { record } else { base }),
        mammatus: load_mammatus(tables, if kind == MEDIUM_MAMMATUS { record } else { base }),
        cumulonimbus: load_cumulonimbus(tables, if kind == MEDIUM_CUMULONIMBUS { record } else { base }),
    }
}

/// The stretch of the ray, within `tmin` to `tmax`, inside the medium's box: empty if the
/// first isn't less than the second.
fn medium_span(tables: &[f32], base: u32, ro: Vec3, rd: Vec3, tmin: f32, tmax: f32) -> (f32, f32) {
    let b = base + MEDIUM_BOX;
    let lo = Vec3::new(at(tables, b), at(tables, b + 1), at(tables, b + 2));
    let hi = Vec3::new(at(tables, b + 3), at(tables, b + 4), at(tables, b + 5));
    let inv = Vec3::ONE / rd;
    let (p, q) = ((lo - ro) * inv, (hi - ro) * inv);
    let (near, far) = slab(p.x, q.x, tmin, tmax);
    let (near, far) = slab(p.y, q.y, near, far);
    slab(p.z, q.z, near, far)
}

/// The factor on the density of the medium at `base` for a segment of a path with these
/// flags (the renderer's `Volume::segment_scale`): as the medium it last scattered in set it;
/// before any, the medium's own truncation once the path has `left` a vertex that isn't a
/// mirror's or glass's; and as given for what the camera sees directly.
fn segment_scale(s: &Scene, flags: u32, left: bool, base: u32) -> f32 {
    let last = (flags >> PATH_MEDIUM_SHIFT) & 0xff;
    // (Past the kernels' media: one the host walks, whose scale they don't know. As a path
    // that has left a vertex: `kernels::host::volume_state`.)
    if last > 0 && last <= s.params.media.y {
        let it = s.params.media.x + (last - 1) * MEDIUM_SIZE;
        let reduced = ((flags >> PATH_SCATTERINGS_SHIFT) & 0xff) as f32 >= at(s.tables, it + MEDIUM_REDUCED_FROM);
        at(s.tables, it + if reduced { MEDIUM_REDUCED_SCALE } else { MEDIUM_SCALE })
    } else if left || last > 0 {
        at(s.tables, base + MEDIUM_SCALE)
    } else {
        1.0
    }
}

/// The first collision of the ray in any medium before `reach`: how far, and which medium
/// (`NONE` if it gets through them all), by delta tracking.
pub fn media_collision(s: &Scene, ro: Vec3, rd: Vec3, reach: f32, flags: &mut u32, rng: &mut u32) -> (f32, u32, f32) {
    let mut best = reach;
    let mut which = NONE;
    // (1 unless a density exceeded a majorant grid's bound: `delta_track_weighted`, after
    // which the path's walks are by proven bounds, `PATH_PROVEN`.)
    let mut weight = 1.0;
    let mut sampled = *flags & PATH_PROVEN == 0;
    let flags_in = *flags;
    let mut random = Hashed(*rng);
    let left = flags_in & PATH_SCATTERED != 0;
    let mut m = 0;
    while m < s.params.media.y {
        let base = s.params.media.x + m * MEDIUM_SIZE;
        let (near, far) = medium_span(s.tables, base, ro, rd, 0.0, best);
        let scale = segment_scale(s, flags_in, left, base);
        if near < far && scale > 0.0 {
            let medium = load_medium(s.tables, base);
            // (The density is tabulated by where it is in the world.)
            let from = world(s, ro);
            if let Some(t) = shared::media::delta_track_weighted(&medium, (from.x, from.y, from.z), (rd.x, rd.y, rd.z), near, far, scale, &mut random, &mut weight, &mut sampled) {
                best = t;
                which = m;
            }
        }
        m += 1;
    }
    *rng = random.0;
    if !sampled {
        *flags |= PATH_PROVEN;
    }
    (best, which, weight)
}

/// How much light gets through the media along the ray as far as `tmax`: one estimate, by
/// residual ratio tracking, whose mean is exp(-optical depth). With every density times
/// `thinned` besides (an octave of the Oz approximation).
pub fn media_transmittance(s: &Scene, ro: Vec3, rd: Vec3, tmax: f32, flags: u32, left: bool, thinned: f32, rng: &mut u32) -> f32 {
    let mut through = 1.0;
    let mut random = Hashed(*rng);
    let mut m = 0;
    while m < s.params.media.y && through > 0.0 {
        let base = s.params.media.x + m * MEDIUM_SIZE;
        let (near, far) = medium_span(s.tables, base, ro, rd, 0.0, tmax);
        let scale = segment_scale(s, flags, left, base) * thinned;
        if near < far && scale > 0.0 {
            let medium = load_medium(s.tables, base);
            let lower = at(s.tables, base + MEDIUM_LOWER);
            let from = world(s, ro);
            through = match shared::media::ratio_track_from(&medium, (from.x, from.y, from.z), (rd.x, rd.y, rd.z), near, far, lower, scale, through, &mut random, flags & PATH_PROVEN == 0) {
                Some(left) => left,
                None => 0.0,
            };
        }
        m += 1;
    }
    *rng = random.0;
    through
}

/// The phase function of the medium at `base` for the cosine of the angle scattered through,
/// without a fraction `peak` of its scattering (delta-M truncation; 0 for all of it; 1 for
/// none of its shape: isotropic, as the similarity relations have it).
fn medium_phase(tables: &[f32], base: u32, peak: f32, cos: f32) -> f32 {
    let p = base + MEDIUM_PHASE;
    if peak >= 1.0 {
        shared::phase::henyey_greenstein(cos, 0.0)
    } else if at(tables, p) as u32 == PHASE_DROPLETS {
        shared::phase::HgDraine { g_hg: at(tables, p + 1), g_d: at(tables, p + 2), alpha: at(tables, p + 3), w_d: at(tables, p + 4) }.eval(cos)
    } else {
        shared::phase::henyey_greenstein(cos, shared::phase::without_peak(at(tables, p + 1), peak))
    }
}

/// A direction scattered into from `incoming`, in proportion to `medium_phase`.
fn medium_scatter(tables: &[f32], base: u32, peak: f32, incoming: Vec3, rng: &mut u32) -> Vec3 {
    let p = base + MEDIUM_PHASE;
    let v = (incoming.x, incoming.y, incoming.z);
    let d = if peak >= 1.0 {
        let (u1, u2) = (rand(rng), rand(rng));
        shared::phase::sample_henyey_greenstein(v, 0.0, u1, u2)
    } else if at(tables, p) as u32 == PHASE_DROPLETS {
        let mut random = Hashed(*rng);
        let d = shared::phase::HgDraine { g_hg: at(tables, p + 1), g_d: at(tables, p + 2), alpha: at(tables, p + 3), w_d: at(tables, p + 4) }.sample(v, &mut random);
        *rng = random.0;
        d
    } else {
        let (u1, u2) = (rand(rng), rand(rng));
        shared::phase::sample_henyey_greenstein(v, shared::phase::without_peak(at(tables, p + 1), peak), u1, u2)
    };
    Vec3::new(d.0, d.1, d.2)
}

// ---- Queues of paths: a round's dispatch covers the paths still alive, not every pixel. ----
//
// One buffer, `queue`, holds two queues of pixel indices, side 0 and side 1. A round reads the
// paths to advance from one side (`Params::seed.z`) and writes those still alive after it to
// the other; the next round swaps them. Each side has a header of four words: the dispatch that
// covers it (workgroups in x and y, then 1), as `dispatchWorkgroupsIndirect` reads it, and its
// count. Kernels append with atomics, keeping the header's dispatch in step with the count,
// so the host needs no kernel between rounds: it copies the filled side's header to the
// buffer the next dispatch is read from (a buffer bound for writing can't also be a
// dispatch's arguments), and a fresh header over the side just emptied.
//
// A third queue, the host's, takes the paths a round can't advance: those at a material the
// kernels have no code for. They wait there, out of both sides, until the rounds are done and
// the host reads them (`HOST_QUEUE`).
//
// Every access to the buffer is atomic: naga gives a buffer touched by atomic instructions
// an atomic element type, as WGSL and Metal require.

/// The wavefront's width: a path for each pixel in each lane. A pass may carry several samples
/// of every pixel at once, lane k's path for pixel i in slot `k * pixels + i` of the paths and
/// of the sky queries, and it is slots the queues hold. The rounds a pass takes don't grow with
/// its lanes, so neither do its dispatches, nor the times the host must be waited for; its
/// memory does. (The other way to keep a wavefront full, starting a pixel's next sample when
/// its path ends, was measured here and gave nothing: with one path a pixel a pass still waits
/// for its slowest pixel. See the renderer's `scheduler`.)
pub fn slots(params: &Params) -> u32 {
    params.dims.x * params.dims.y * params.seed.w
}

/// Words in the queue buffer before the queues' items: a header each for the two sides, the
/// host's queue and each class's (`CLASS_QUEUE`).
pub const QUEUE_HEADER: u32 = 4 * (CLASS_QUEUE + CLASSES);
/// The first class's queue, after the host's: the paths of a round whose vertices are of class
/// c (`class_of`) wait in queue `CLASS_QUEUE + c` for its shading kernel.
pub const CLASS_QUEUE: u32 = 3;
/// The host's queue, after the two sides: the paths stopped at a material the kernels have no
/// code for (`PATH_HOST`), for the host to read once the rounds are done (`gather_host`,
/// `scatter_host`).
pub const HOST_QUEUE: u32 = 2;
/// In a side's header, after the dispatch's three words.
pub const QUEUE_COUNT: u32 = 3;
/// The most workgroups a dispatch may have in one dimension (WebGPU's default limit).
pub const MAX_GROUPS: u32 = 65535;
pub const WORKGROUP: u32 = 64;

/// A header for an empty queue: no workgroups (but a depth of one), no items.
pub const EMPTY_QUEUE: [u32; 4] = [0, 0, 1, 0];

/// The header of a queue of `count` items, as a kernel's appends leave it.
pub fn queue_header(count: u32) -> [u32; 4] {
    let groups = count.div_ceil(WORKGROUP);
    [groups.min(MAX_GROUPS), groups.div_ceil(MAX_GROUPS), 1, count]
}

#[cfg(target_arch = "spirv")]
mod queue {
    use super::*;
    use spirv_std::arch::{atomic_i_add, atomic_load, atomic_store};
    use spirv_std::memory::{Scope, Semantics};

    // The widest scope Vulkan's memory model allows without a further capability.
    const SCOPE: u32 = Scope::QueueFamily as u32;
    const SEMANTICS: u32 = Semantics::NONE.bits();

    fn load(queue: &[u32], i: u32) -> u32 {
        unsafe { atomic_load::<u32, SCOPE, SEMANTICS>(queue.get_unchecked(i as usize)) }
    }

    /// The pixel this invocation is to advance: item `gid` of the side being read, if there
    /// is one.
    pub fn take(queue: &[u32], gid: UVec3, params: &Params) -> Option<u32> {
        take_from(queue, params.seed.z, gid, params)
    }

    /// Item `gid` of class `class`'s queue, if there is one.
    pub fn take_class(queue: &[u32], class: u32, gid: UVec3, params: &Params) -> Option<u32> {
        take_from(queue, CLASS_QUEUE + class, gid, params)
    }

    fn take_from(queue: &[u32], which: u32, gid: UVec3, params: &Params) -> Option<u32> {
        let i = gid.x + gid.y * (MAX_GROUPS * WORKGROUP);
        if i >= load(queue, which * 4 + QUEUE_COUNT) {
            return None;
        }
        Some(load(queue, QUEUE_HEADER + which * slots(params) + i))
    }

    /// Append `pixel` to class `class`'s queue.
    pub fn push_class(queue: &mut [u32], class: u32, pixel: u32, params: &Params) {
        append(queue, CLASS_QUEUE + class, pixel, params);
    }

    /// Append `pixel` to the side being written.
    pub fn push(queue: &mut [u32], pixel: u32, params: &Params) {
        append(queue, 1 - params.seed.z, pixel, params);
    }

    /// Append `pixel` to the host's queue.
    pub fn push_host(queue: &mut [u32], pixel: u32, params: &Params) {
        append(queue, HOST_QUEUE, pixel, params);
    }

    /// How many paths wait in the host's queue.
    pub fn host_count(queue: &[u32]) -> u32 {
        load(queue, HOST_QUEUE * 4 + QUEUE_COUNT)
    }

    /// Item `i` of the host's queue.
    pub fn host_item(queue: &[u32], i: u32, params: &Params) -> u32 {
        load(queue, QUEUE_HEADER + HOST_QUEUE * slots(params) + i)
    }

    /// Append `pixel` to queue `which` (a side, or the host's), keeping its header's dispatch
    /// in step with its count.
    fn append(queue: &mut [u32], which: u32, pixel: u32, params: &Params) {
        let header = (which * 4) as usize;
        unsafe {
            let slot = atomic_i_add::<u32, SCOPE, SEMANTICS>(queue.get_unchecked_mut(header + QUEUE_COUNT as usize), 1);
            atomic_store::<u32, SCOPE, SEMANTICS>(
                queue.get_unchecked_mut((QUEUE_HEADER + which * slots(params) + slot) as usize), pixel);
            // The first item of each workgroup extends the dispatch to cover it: across x
            // until that is full, then a row of y for every `MAX_GROUPS` groups.
            if slot % WORKGROUP == 0 {
                let group = slot / WORKGROUP;
                if group < MAX_GROUPS {
                    atomic_i_add::<u32, SCOPE, SEMANTICS>(queue.get_unchecked_mut(header), 1);
                }
                if group % MAX_GROUPS == 0 {
                    atomic_i_add::<u32, SCOPE, SEMANTICS>(queue.get_unchecked_mut(header + 1), 1);
                }
            }
        }
    }
}

/// A pass's paths, each from its camera ray (`PathState::start`), and the live ones queued for
/// the first round: on the GPU, so the host uploads the rays (32 bytes a path), not the paths.
/// Dispatched over every slot, with the parameters whose side (`seed.z`) is 1, so the queue it
/// fills is side 0, the first round's.
#[cfg(target_arch = "spirv")]
#[spirv(compute(threads(64)))]
pub fn start_paths(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] params: &Params,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 1)] rays: &[CameraRay],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] paths: &mut [PathState],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] queue: &mut [u32],
) {
    let j = gid.x + gid.y * (MAX_GROUPS * WORKGROUP);
    if j >= slots(params) {
        return;
    }
    let pixel = j % (params.dims.x * params.dims.y);
    let odd = (pixel / params.dims.x) % 2 == 1;
    if (params.offs2.w & FLAG_ROWS_EVEN != 0 && odd) || (params.offs2.w & FLAG_ROWS_ODD != 0 && !odd) {
        return;
    }
    let ray = rays[j as usize];
    let sample = if ray.d.w >= 0.5 { ray.d.w as u32 - 1 } else { 0 };
    let path = PathState::start(pixel, sample, params.seed.x, &ray);
    paths[j as usize] = path;
    if path.state.y & PATH_ACTIVE != 0 {
        queue::push(queue, j, params);
    }
}

/// The paths waiting for the host (`PATH_HOST`), copied side by side into `gathered` in the
/// order of the host's queue, each with its slot in `state.w`: what the host reads is then the
/// size of its work, not of the wavefront. Dispatched over the host's queue.
#[cfg(target_arch = "spirv")]
#[spirv(compute(threads(64)))]
pub fn gather_host(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] params: &Params,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 1)] paths: &mut [PathState],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] queue: &mut [u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] gathered: &mut [PathState],
) {
    let i = gid.x + gid.y * (MAX_GROUPS * WORKGROUP);
    if i >= queue::host_count(queue) {
        return;
    }
    let slot = queue::host_item(queue, i, params);
    let mut p = paths[slot as usize];
    p.state.w = slot;
    gathered[i as usize] = p;
}

/// The other way: the paths the host has shaded, from `gathered` back to their slots
/// (`state.w`), those that go on queued for the next round. Dispatched over the host's queue,
/// as `gather_host` was.
#[cfg(target_arch = "spirv")]
#[spirv(compute(threads(64)))]
pub fn scatter_host(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] params: &Params,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 1)] paths: &mut [PathState],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] queue: &mut [u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] gathered: &mut [PathState],
) {
    let i = gid.x + gid.y * (MAX_GROUPS * WORKGROUP);
    if i >= queue::host_count(queue) {
        return;
    }
    let mut p = gathered[i as usize];
    let slot = p.state.w;
    // (Its sample's number is still in its slot.)
    p.state.w = paths[slot as usize].state.w;
    paths[slot as usize] = p;
    if p.state.y & PATH_ACTIVE != 0 {
        queue::push(queue, slot, params);
    }
}

/// What each queued path's ray hits (`intersect`): a round's first kernel, small, and all of
/// its closest-hit traversal; each path then waits in the queue of its vertex's class
/// (`class_of`) for that class's shading kernel.
#[cfg(target_arch = "spirv")]
#[spirv(compute(threads(64)))]
pub fn intersect_paths(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(spec_constant(id = 0, default = 1))] analytic: u32,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] params: &Params,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 1)] prims: &[Vec4],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] nodes: &[Node],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] materials: &[Material],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] lights: &[Light],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] tables: &[f32],
    #[cfg(feature = "ray_query")]
    #[spirv(descriptor_set = 0, binding = 9)] acs: &spirv_std::ray_tracing::AccelerationStructure,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 6)] paths: &mut [PathState],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 7)] queue: &mut [u32],
) {
    let Some(pixel) = queue::take(queue, gid, params) else { return };
    let index = pixel as usize;
    let s = Scene { params, prims, nodes, materials, lights, tables, analytic: analytic != 0, #[cfg(feature = "ray_query")] acs };
    let found = intersect_by::<NoMedia, NoCrepuscular>(&s, &paths[index]);
    paths[index] = found;
    queue::push_class(queue, class_of(&s, &found), pixel, params);
}

/// `intersect_paths` for a scene with crepuscular rays (`FLAG_CREPUSCULAR`): their sampling's
/// code too, which other scenes' kernels leave out (`Crepuscular`).
#[cfg(target_arch = "spirv")]
#[spirv(compute(threads(64)))]
pub fn intersect_paths_crepuscular(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(spec_constant(id = 0, default = 1))] analytic: u32,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] params: &Params,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 1)] prims: &[Vec4],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] nodes: &[Node],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] materials: &[Material],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] lights: &[Light],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] tables: &[f32],
    #[cfg(feature = "ray_query")]
    #[spirv(descriptor_set = 0, binding = 9)] acs: &spirv_std::ray_tracing::AccelerationStructure,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 6)] paths: &mut [PathState],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 7)] queue: &mut [u32],
) {
    let Some(pixel) = queue::take(queue, gid, params) else { return };
    let index = pixel as usize;
    let s = Scene { params, prims, nodes, materials, lights, tables, analytic: analytic != 0, #[cfg(feature = "ray_query")] acs };
    let found = intersect_by::<NoMedia, WithCrepuscular>(&s, &paths[index]);
    paths[index] = found;
    queue::push_class(queue, class_of(&s, &found), pixel, params);
}

/// The rest of a vertex of each path in a class's queue (`shade`, at what `intersect_paths`
/// found), its sky queries in its pixel's two slots; those still alive are queued for the next
/// round. A pass runs `max_depth` + 1 rounds, each over the paths the last left alive:
/// `intersect_paths`, these (one for each class the scene has), `answer_sky`; then
/// `add_paths`. Only the medium's own kernel has the media's code (`Media`): the others'
/// shadow rays, which cross them, are `trace_shadows`'s.
#[cfg(target_arch = "spirv")]
#[inline(always)]
fn shade_queued<M: Media, C: Class>(s: &Scene, class: u32, gid: UVec3, paths: &mut [PathState], queue: &mut [u32], queries: &mut [SkyQuery]) {
    let params = s.params;
    let Some(pixel) = queue::take_class(queue, class, gid, params) else { return };
    let index = pixel as usize;
    let p = paths[index];
    let (next, q0, q1) = shade::<M, C>(s, &p, pixel % (params.dims.x * params.dims.y), queries, shadow_slot(params, pixel));
    paths[index] = next;
    queries[2 * index] = q0;
    queries[2 * index + 1] = q1;
    if next.state.y & PATH_ACTIVE != 0 {
        queue::push(queue, pixel, params);
    }
    if next.state.y & PATH_HOST != 0 {
        queue::push_host(queue, pixel, params);
    }
}

#[cfg(target_arch = "spirv")]
#[spirv(compute(threads(64)))]
pub fn shade_surfaces(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(spec_constant(id = 0, default = 1))] analytic: u32,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] params: &Params,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 1)] prims: &[Vec4],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] nodes: &[Node],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] materials: &[Material],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] lights: &[Light],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] tables: &[f32],
    #[cfg(feature = "ray_query")]
    #[spirv(descriptor_set = 0, binding = 9)] acs: &spirv_std::ray_tracing::AccelerationStructure,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 6)] paths: &mut [PathState],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 7)] queue: &mut [u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 8)] queries: &mut [SkyQuery],
) {
    let s = Scene { params, prims, nodes, materials, lights, tables, analytic: analytic != 0, #[cfg(feature = "ray_query")] acs };
    shade_queued::<NoMedia, Surfaces>(&s, CLASS_SURFACE, gid, paths, queue, queries);
}

#[cfg(target_arch = "spirv")]
#[spirv(compute(threads(64)))]
pub fn shade_water(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(spec_constant(id = 0, default = 1))] analytic: u32,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] params: &Params,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 1)] prims: &[Vec4],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] nodes: &[Node],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] materials: &[Material],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] lights: &[Light],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] tables: &[f32],
    #[cfg(feature = "ray_query")]
    #[spirv(descriptor_set = 0, binding = 9)] acs: &spirv_std::ray_tracing::AccelerationStructure,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 6)] paths: &mut [PathState],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 7)] queue: &mut [u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 8)] queries: &mut [SkyQuery],
) {
    let s = Scene { params, prims, nodes, materials, lights, tables, analytic: analytic != 0, #[cfg(feature = "ray_query")] acs };
    shade_queued::<NoMedia, Water>(&s, CLASS_WATER, gid, paths, queue, queries);
}

#[cfg(target_arch = "spirv")]
#[spirv(compute(threads(64)))]
pub fn shade_rocks(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(spec_constant(id = 0, default = 1))] analytic: u32,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] params: &Params,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 1)] prims: &[Vec4],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] nodes: &[Node],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] materials: &[Material],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] lights: &[Light],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] tables: &[f32],
    #[cfg(feature = "ray_query")]
    #[spirv(descriptor_set = 0, binding = 9)] acs: &spirv_std::ray_tracing::AccelerationStructure,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 6)] paths: &mut [PathState],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 7)] queue: &mut [u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 8)] queries: &mut [SkyQuery],
) {
    let s = Scene { params, prims, nodes, materials, lights, tables, analytic: analytic != 0, #[cfg(feature = "ray_query")] acs };
    shade_queued::<NoMedia, Rocks>(&s, CLASS_ROCK, gid, paths, queue, queries);
}

#[cfg(target_arch = "spirv")]
#[spirv(compute(threads(64)))]
pub fn shade_collisions(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(spec_constant(id = 0, default = 1))] analytic: u32,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] params: &Params,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 1)] prims: &[Vec4],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] nodes: &[Node],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] materials: &[Material],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] lights: &[Light],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] tables: &[f32],
    #[cfg(feature = "ray_query")]
    #[spirv(descriptor_set = 0, binding = 9)] acs: &spirv_std::ray_tracing::AccelerationStructure,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 6)] paths: &mut [PathState],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 7)] queue: &mut [u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 8)] queries: &mut [SkyQuery],
) {
    let s = Scene { params, prims, nodes, materials, lights, tables, analytic: analytic != 0, #[cfg(feature = "ray_query")] acs };
    shade_queued::<WithMedia, Collisions>(&s, CLASS_MEDIUM, gid, paths, queue, queries);
}

/// `intersect_paths` for a scene with media (`WithMedia`): the walk through them too.
#[cfg(target_arch = "spirv")]
#[spirv(compute(threads(64)))]
pub fn intersect_paths_media(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(spec_constant(id = 0, default = 1))] analytic: u32,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] params: &Params,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 1)] prims: &[Vec4],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] nodes: &[Node],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] materials: &[Material],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] lights: &[Light],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] tables: &[f32],
    #[cfg(feature = "ray_query")]
    #[spirv(descriptor_set = 0, binding = 9)] acs: &spirv_std::ray_tracing::AccelerationStructure,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 6)] paths: &mut [PathState],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 7)] queue: &mut [u32],
) {
    let Some(pixel) = queue::take(queue, gid, params) else { return };
    let index = pixel as usize;
    let s = Scene { params, prims, nodes, materials, lights, tables, analytic: analytic != 0, #[cfg(feature = "ray_query")] acs };
    let found = intersect_by::<WithMedia, NoCrepuscular>(&s, &paths[index]);
    paths[index] = found;
    queue::push_class(queue, class_of(&s, &found), pixel, params);
}

/// `intersect_paths_media` with crepuscular rays.
#[cfg(target_arch = "spirv")]
#[spirv(compute(threads(64)))]
pub fn intersect_paths_media_crepuscular(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(spec_constant(id = 0, default = 1))] analytic: u32,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] params: &Params,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 1)] prims: &[Vec4],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] nodes: &[Node],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] materials: &[Material],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] lights: &[Light],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] tables: &[f32],
    #[cfg(feature = "ray_query")]
    #[spirv(descriptor_set = 0, binding = 9)] acs: &spirv_std::ray_tracing::AccelerationStructure,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 6)] paths: &mut [PathState],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 7)] queue: &mut [u32],
) {
    let Some(pixel) = queue::take(queue, gid, params) else { return };
    let index = pixel as usize;
    let s = Scene { params, prims, nodes, materials, lights, tables, analytic: analytic != 0, #[cfg(feature = "ray_query")] acs };
    let found = intersect_by::<WithMedia, WithCrepuscular>(&s, &paths[index]);
    paths[index] = found;
    queue::push_class(queue, class_of(&s, &found), pixel, params);
}

/// The shadow rays the round's vertices left (`trace_shadows`): over the round's own queue (the
/// side `intersect_paths` read), after the shading kernels, before the sky's.
#[cfg(target_arch = "spirv")]
#[inline(always)]
fn trace_queued<M: Media>(s: &Scene, gid: UVec3, paths: &mut [PathState], queue: &mut [u32], queries: &mut [SkyQuery]) {
    let params = s.params;
    let Some(pixel) = queue::take(queue, gid, params) else { return };
    let index = pixel as usize;
    let mut q1 = queries[2 * index + 1];
    let next = trace_shadows::<M>(s, &paths[index], queries, shadow_slot(params, pixel), &mut q1);
    paths[index] = next;
    queries[2 * index + 1] = q1;
}

#[cfg(target_arch = "spirv")]
#[spirv(compute(threads(64)))]
pub fn trace_shadow_rays(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(spec_constant(id = 0, default = 1))] analytic: u32,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] params: &Params,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 1)] prims: &[Vec4],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] nodes: &[Node],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] materials: &[Material],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] lights: &[Light],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] tables: &[f32],
    #[cfg(feature = "ray_query")]
    #[spirv(descriptor_set = 0, binding = 9)] acs: &spirv_std::ray_tracing::AccelerationStructure,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 6)] paths: &mut [PathState],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 7)] queue: &mut [u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 8)] queries: &mut [SkyQuery],
) {
    let s = Scene { params, prims, nodes, materials, lights, tables, analytic: analytic != 0, #[cfg(feature = "ray_query")] acs };
    trace_queued::<NoMedia>(&s, gid, paths, queue, queries);
}

#[cfg(target_arch = "spirv")]
#[spirv(compute(threads(64)))]
pub fn trace_shadow_rays_media(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(spec_constant(id = 0, default = 1))] analytic: u32,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] params: &Params,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 1)] prims: &[Vec4],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] nodes: &[Node],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] materials: &[Material],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] lights: &[Light],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] tables: &[f32],
    #[cfg(feature = "ray_query")]
    #[spirv(descriptor_set = 0, binding = 9)] acs: &spirv_std::ray_tracing::AccelerationStructure,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 6)] paths: &mut [PathState],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 7)] queue: &mut [u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 8)] queries: &mut [SkyQuery],
) {
    let s = Scene { params, prims, nodes, materials, lights, tables, analytic: analytic != 0, #[cfg(feature = "ray_query")] acs };
    trace_queued::<WithMedia>(&s, gid, paths, queue, queries);
}

/// The light the sky queries of the paths just advanced find (`sky_light`), added to each
/// path's: the sky, space and the air's haze, in a kernel of their own, as they are most of
/// the shader's code. Dispatched over the round's own queue (the side `intersect_paths` read),
/// which holds every path the round advanced, whichever class shaded it.
#[cfg(target_arch = "spirv")]
#[spirv(compute(threads(64)))]
pub fn answer_sky(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(spec_constant(id = 0, default = 1))] analytic: u32,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] params: &Params,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 1)] prims: &[Vec4],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] nodes: &[Node],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] materials: &[Material],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] lights: &[Light],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] tables: &[f32],
    #[cfg(feature = "ray_query")]
    #[spirv(descriptor_set = 0, binding = 9)] acs: &spirv_std::ray_tracing::AccelerationStructure,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 6)] paths: &mut [PathState],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 7)] queue: &mut [u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 8)] queries: &mut [SkyQuery],
) {
    let Some(pixel) = queue::take(queue, gid, params) else { return };
    let index = pixel as usize;
    let s = Scene { params, prims, nodes, materials, lights, tables, analytic: analytic != 0, #[cfg(feature = "ray_query")] acs };
    let mut light = Vec3::ZERO;
    // Both slots, at one call site of `sky_light`.
    let mut k = 0;
    while k < 2 {
        // A copy: a reference into the buffer chosen by the loop would be a pointer chosen by
        // branch, which needs SPIR-V's variable pointers.
        let q = queries[2 * index + k];
        light += sky_light(&s, &q);
        k += 1;
    }
    if light.dot(light) > 0.0 {
        paths[index].l += light.extend(0.0);
    }
}

/// What a finished path adds to its pixel's sum: its light times the camera sample's weight,
/// and in w the rays it cast. A NaN (from some degenerate case) is dropped, as the CPU
/// renderers drop theirs; its rays were still cast. (Not `is_finite`: its infinite constant
/// is invalid for naga, which wgpu translates through.) Nothing for a pixel whose camera ray
/// the lens stopped (`PATH_ADDED` from the start).
pub fn path_sum(p: &PathState) -> Vec4 {
    if p.state.y & PATH_ADDED != 0 {
        return Vec4::ZERO;
    }
    let c = p.l.xyz() * p.o.w;
    #[allow(clippy::eq_op)]
    let not_nan = c.x == c.x && c.y == c.y && c.z == c.z;
    if not_nan { c } else { Vec3::ZERO }.extend(p.l.w)
}

// ---- A preview's denoiser: SVGF's spatial filter (Schied et al. 2017, without its
// temporal part), an à-trous wavelet transform (Dammertz et al. 2010) whose taps are weighed
// by how alike the pixels' first hits are (normal, depth) and their light, by its noise. The
// guides are written at each pixel's first hit (`write_guides`), the filter runs on the image
// after a frame's passes (`denoise_start`, `denoise_step`): the renderer's `GpuRenderer::frame`.
// Biased, so for previews only. ----

/// A denoising pass's parameters: the image's width and height, the step between taps in
/// pixels, and whether this is the last pass (which puts the albedo back); the normals'
/// exponent, the depth's tolerance (a share of the depth a pixel apart), and the light's (in
/// standard deviations of its noise).
#[derive(Copy, Clone)]
#[cfg_attr(not(target_arch = "spirv"), derive(bytemuck::Pod, bytemuck::Zeroable, Debug))]
#[repr(C)]
pub struct Denoise {
    pub dims: UVec4,
    pub sigma: Vec4,
}

/// A pixel's guides for the denoiser: the shading normal facing the eye and the distance of
/// its path's first hit (0 for none: the sky, or a collision in a medium), and the albedo its
/// light is divided by while it is filtered (so texture stays sharp; 1 where the material
/// isn't diffuse or plastic).
pub fn guide_of(s: &Scene, p: &PathState) -> (Vec4, Vec4) {
    let prim = p.state.z;
    if prim == NONE || prim >= MEDIUM_HIT {
        return (Vec4::ZERO, Vec4::ONE);
    }
    let (ro, rd) = (p.o.xyz(), p.d.xyz());
    let (_, n) = normals(s, prim, ro, rd, p.hit);
    let n = if n.dot(rd) > 0.0 { -n } else { n };
    let mat = at(s.materials, resolve_material(s, whole_prim(s, prim).info.y, ro + rd * p.hit.x));
    let albedo = if mat.kind == MAT_DIFFUSE || mat.kind == MAT_PLASTIC { mat.c0.xyz().max(Vec3::splat(0.02)) } else { Vec3::ONE };
    (n.extend(p.hit.x), albedo.extend(1.0))
}

/// Pixel `j`'s albedo in the guides: 1 where none was written (a camera ray the lens stopped).
fn guide_albedo(guides: &[Vec4], j: usize) -> Vec3 {
    let a = at(guides, (2 * j + 1) as u32);
    if a.w > 0.0 { a.xyz() } else { Vec3::ONE }
}

/// The B3 spline's weights, the à-trous filter's taps: 3/8 at the centre, 1/4 beside it,
/// 1/16 at the ends.
fn b3(k: i32) -> f32 {
    let k = k.abs();
    if k == 0 { 0.375 } else if k == 1 { 0.25 } else { 0.0625 }
}

/// The light to filter at pixel `i` (its mean, divided by its albedo), and in w its noise's
/// variance, from the luminance of its neighbours' in a 3 x 3 block: a frame of few samples
/// has too few of a pixel's own to tell.
pub fn denoise_first(d: &Denoise, guides: &[Vec4], accum: &[Vec4], i: usize) -> Vec4 {
    let (w, h) = (d.dims.x as i32, d.dims.y as i32);
    let (x, y) = ((i as i32) % w, (i as i32) / w);
    let light = |j: usize| -> Vec3 {
        let n = at(accum, (2 * j + 1) as u32).w.max(1.0);
        at(accum, (2 * j) as u32).xyz() / n / guide_albedo(guides, j)
    };
    let (mut sum, mut squares, mut count) = (0.0, 0.0, 0.0);
    let mut dy = -1;
    while dy <= 1 {
        let mut dx = -1;
        while dx <= 1 {
            let (qx, qy) = (x + dx, y + dy);
            if qx >= 0 && qx < w && qy >= 0 && qy < h {
                let l = luminance(light((qy * w + qx) as usize));
                sum += l;
                squares += l * l;
                count += 1.0;
            }
            dx += 1;
        }
        dy += 1;
    }
    let mean = sum / count;
    light(i).extend((squares / count - mean * mean).max(0.0))
}

/// One à-trous pass at pixel `i`: its neighbours `d.dims.z` apart in a 5 x 5 pattern, each
/// weighed by the spline and by how alike it is: normals by a power of their cosine, depths
/// relative to the distance apart, light by its noise. The variance filtered with the squares
/// of the weights; on the last pass the albedo put back.
pub fn denoise_pass(d: &Denoise, guides: &[Vec4], from: &[Vec4], i: usize) -> Vec4 {
    let (w, h, step) = (d.dims.x as i32, d.dims.y as i32, d.dims.z as i32);
    let (x, y) = ((i as i32) % w, (i as i32) / w);
    let c = at(from, i as u32);
    let gp = at(guides, (2 * i) as u32);
    let lp = luminance(c.xyz());
    let spread = d.sigma.z * c.w.max(0.0).sqrt() + 1e-6;
    let (mut sum, mut weights, mut variance) = (Vec3::ZERO, 0.0, 0.0);
    let mut dy = -2;
    while dy <= 2 {
        let mut dx = -2;
        while dx <= 2 {
            let (qx, qy) = (x + dx * step, y + dy * step);
            if qx >= 0 && qx < w && qy >= 0 && qy < h {
                let q = (qy * w + qx) as usize;
                let cq = at(from, q as u32);
                let gq = at(guides, (2 * q) as u32);
                let geometry = if gp.w <= 0.0 || gq.w <= 0.0 {
                    if gp.w <= 0.0 && gq.w <= 0.0 { 1.0 } else { 0.0 }
                } else {
                    let apart = (((dx * dx + dy * dy) as f32).sqrt() * step as f32).max(1.0);
                    let wn = gp.xyz().dot(gq.xyz()).max(0.0).powf(d.sigma.x);
                    let wz = (-(gp.w - gq.w).abs() / (d.sigma.y * gp.w * apart)).exp();
                    wn * wz
                };
                let wl = (-(lp - luminance(cq.xyz())).abs() / spread).exp();
                let k = b3(dx) * b3(dy) * geometry * wl;
                sum += cq.xyz() * k;
                weights += k;
                variance += k * k * cq.w;
            }
            dx += 1;
        }
        dy += 1;
    }
    let mut light = sum / weights;
    if d.dims.w != 0 {
        light *= guide_albedo(guides, i);
    }
    light.extend(variance / (weights * weights))
}

/// A pixel of the denoiser's image, from the invocation (as `pixel`, by the denoiser's size).
#[cfg_attr(not(target_arch = "spirv"), allow(dead_code))]
fn denoise_pixel(gid: UVec3, d: &Denoise) -> Option<usize> {
    let index = gid.x + gid.y * (65535 * 64);
    if index >= d.dims.x * d.dims.y { None } else { Some(index as usize) }
}

/// The guides at each pixel's first hit (`guide_of`), from round 0's queue just after
/// `intersect_paths` found what its paths hit; the first lane's (a pixel's first sample) only.
/// The scene's bindings, the guides in the sky queries' place.
#[cfg(target_arch = "spirv")]
#[spirv(compute(threads(64)))]
pub fn write_guides(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(spec_constant(id = 0, default = 1))] analytic: u32,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] params: &Params,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 1)] prims: &[Vec4],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] nodes: &[Node],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] materials: &[Material],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] lights: &[Light],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] tables: &[f32],
    #[cfg(feature = "ray_query")]
    #[spirv(descriptor_set = 0, binding = 9)] acs: &spirv_std::ray_tracing::AccelerationStructure,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 6)] paths: &mut [PathState],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 7)] queue: &mut [u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 8)] guides: &mut [Vec4],
) {
    let Some(slot) = queue::take(queue, gid, params) else { return };
    if slot >= params.dims.x * params.dims.y {
        return;
    }
    let s = Scene { params, prims, nodes, materials, lights, tables, analytic: analytic != 0, #[cfg(feature = "ray_query")] acs };
    let (a, b) = guide_of(&s, &paths[slot as usize]);
    guides[2 * slot as usize] = a;
    guides[2 * slot as usize + 1] = b;
}

/// The denoiser's first pass (`denoise_first`): the image's sums to the light to filter.
#[cfg(target_arch = "spirv")]
#[spirv(compute(threads(64)))]
pub fn denoise_start(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] d: &Denoise,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 1)] guides: &[Vec4],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] from: &[Vec4],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] to: &mut [Vec4],
) {
    let Some(i) = denoise_pixel(gid, d) else { return };
    to[i] = denoise_first(d, guides, from, i);
}

/// One of the denoiser's à-trous passes (`denoise_pass`).
#[cfg(target_arch = "spirv")]
#[spirv(compute(threads(64)))]
pub fn denoise_step(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] d: &Denoise,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 1)] guides: &[Vec4],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] from: &[Vec4],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] to: &mut [Vec4],
) {
    let Some(i) = denoise_pixel(gid, d) else { return };
    to[i] = denoise_pass(d, guides, from, i);
}

/// A sample's light no brighter in any channel than `most`, its colour kept (`most` 0: as it
/// is). Biased, so for previews only: it takes out the fireflies that rare paths to bright
/// lights make in a picture of few samples (`Params::cards`).
pub fn clamp_sample(add: Vec4, most: f32) -> Vec4 {
    let m = add.x.max(add.y).max(add.z);
    if most > 0.0 && m > most { (add.xyz() * (most / m)).extend(add.w) } else { add }
}

/// Every pixel's paths, finished, added to the image: once a pass, after its last round. The
/// image holds two vectors a pixel: the sum of its samples (and in w the rays they cast), and
/// the sum of their squares, channel by channel (and in w how many were added), from which
/// the host judges the pixel's noise (`scheduler::plan`).
#[cfg(target_arch = "spirv")]
#[spirv(compute(threads(64)))]
pub fn add_paths(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] params: &Params,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 1)] paths: &[PathState],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] accum: &mut [Vec4],
) {
    let Some(index) = pixel(gid, params) else { return };
    // Lane by lane, which is the order of the pixel's samples: the sums are those of as many
    // passes of one lane.
    let pixels = (params.dims.x * params.dims.y) as usize;
    let mut lane = 0;
    while lane < params.seed.w as usize {
        let add = clamp_sample(path_sum(&paths[lane * pixels + index]), f32::from_bits(params.cards.w));
        if add.w > 0.0 {
            let c = add.xyz();
            accum[2 * index] += add;
            accum[2 * index + 1] += (c * c).extend(1.0);
        }
        lane += 1;
    }
}
