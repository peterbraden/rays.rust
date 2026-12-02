//! Traversal by the device's ray tracing hardware, for the shader built with the `ray_query`
//! feature (`shaders/builder`; native GPUs only: WebGPU has no ray queries): what `traverse`
//! does with the BVH, done by a ray query (`SPV_KHR_ray_query`) through acceleration structures
//! the host builds from the same primitives (`gpu::rt`).
//!
//! The host builds two bottom-level structures, each its own instance in the top-level one:
//! the triangles, which the hardware intersects itself, and every other bounded primitive as
//! its box (an AABB), which the hardware only finds the ray may hit, and this code tests with
//! `intersect_prim`, as `traverse` does, committing the hit with
//! `OpRayQueryGenerateIntersectionKHR`. The instance's custom index says which it is, and a
//! table maps the primitive's index within its structure to its index in `prims`.
//!
//! The unbounded primitives (planes, the sea) are tested first, as by `traverse`, and the
//! query then searches only nearer than any hit among them.
//!
//! On the CPU this module holds the layout of the table alone, which the host writes.

/// The binding of the top-level acceleration structure in the kernels that trace.
pub const BINDING: u32 = 9;

/// The instance custom index of the triangles' structure, and of the boxes'.
pub const TRIANGLES: u32 = 0;
pub const BOXES: u32 = 1;
/// The custom index of the first copy of a prototype (`super::PRIM_INSTANCE`): instance k is
/// `INSTANCES + k`, its own structure the prototype's triangles in its space, its hits'
/// primitives the prototype's (from its first, in the instance's record).
pub const INSTANCES: u32 = 2;

/// Where the map from the hardware's primitives to `prims` is in `tables`: `Params::origin.w`
/// holds its offset plus one, as bits (0: none, and the shader traces by the BVH). The table is
/// the number of triangles and of boxes, then the index in `prims` of each triangle in the
/// triangles' structure, then of each box in the boxes'.
pub const MAP_HEADER: u32 = 2;

#[cfg(all(target_arch = "spirv", feature = "ray_query"))]
fn map_base(s: &super::Scene) -> u32 {
    s.params.origin.w.to_bits() - 1
}

#[cfg(all(target_arch = "spirv", feature = "ray_query"))]
fn map(s: &super::Scene, instance: u32, primitive: u32) -> u32 {
    if instance >= INSTANCES {
        let record = s.params.shadows.z + (instance - INSTANCES) * super::INSTANCE_SIZE;
        return super::at(s.tables, record + super::INSTANCE_FIRST).to_bits() + primitive;
    }
    let base = map_base(s);
    let skip = if instance == BOXES { super::at(s.tables, base).to_bits() } else { 0 };
    super::at(s.tables, base + MAP_HEADER + skip + primitive).to_bits()
}

/// A hit's `w` (`super::hit_instance`): 2 + the copy it is in, or 1.
#[cfg(all(target_arch = "spirv", feature = "ray_query"))]
fn hit_w(instance: u32) -> f32 {
    if instance >= INSTANCES { (2 + instance - INSTANCES) as f32 } else { 1.0 }
}

/// `OpRayQueryGenerateIntersectionKHR`, which spirv-std 0.11 lacks: commit a hit at `t` with
/// the current candidate, a box.
#[cfg(all(target_arch = "spirv", feature = "ray_query"))]
unsafe fn generate_intersection(q: &spirv_std::ray_tracing::RayQuery, t: f32) {
    unsafe { core::arch::asm!("OpRayQueryGenerateIntersectionKHR {q} {t}", q = in(reg) q, t = in(reg) t) }
}

/// `traverse`, by a ray query: the nearest hit in (`tmin`, `tmax`), or with `any_hit`, the
/// first found.
///
/// It keeps to the rules under which wgpu lets a shader trace without its checks of each
/// query (`ShaderRuntimeChecks::ray_query_initialization_tracking`, off for this shader, since
/// on Metal they are a test on every call): a query is initialized before it proceeds, a
/// candidate is read, confirmed or generated only while `proceed` returns true, and what it
/// committed only once it has returned false. So it never asks the query how near its
/// committed hit is during the traversal. Without boxes it needn't: the triangles are opaque,
/// the hardware commits them itself and no candidate comes back. With boxes (spheres, tori), whose
/// hits must be nearer than what is committed, the triangles come back too (`NO_OPAQUE`), and
/// it confirms those nearer than the nearest it has kept, which bounds the boxes' hits.
#[cfg(all(target_arch = "spirv", feature = "ray_query"))]
#[inline(always)]
pub(super) fn traverse(s: &super::Scene, ro: super::Vec3, rd: super::Vec3, tmin: f32, tmax: f32, any_hit: bool, skip: super::UVec2) -> (u32, super::Vec4) {
    use spirv_std::ray_tracing::{CandidateIntersection, CommittedIntersection, RayFlags, RayQuery};
    use super::{intersect_prim, NONE, Vec4};

    let mut best_t = tmax;
    let mut best_prim = NONE;
    let mut best_h = Vec4::ZERO;
    // The unbounded primitives, as `traverse` tests them before the tree.
    let np = s.params.counts.x;
    let mut j = np;
    let end = np + s.params.counts.y;
    let boxes = np > 0 && super::at(s.tables, map_base(s) + 1).to_bits() > 0;
    // A ray passing a cluster's cards (`PathState::leave`) sees the triangles as candidates
    // too, to pass those.
    let candidates = boxes || skip.y != 0;
    spirv_std::ray_query!(let mut q);
    let mut querying = false;
    // One loop, and one call of `intersect_prim` (inlined, the sea and all), as in `traverse`:
    // the unbounded primitives first, then the boxes the query finds.
    loop {
        let prim;
        let from_query;
        if j < end {
            prim = j;
            j += 1;
            from_query = false;
        } else {
            if !querying {
                // A ray the hardware may be given: finite (NaN fails the comparison too), as
                // the rules for tracing without wgpu's checks require. (Not `is_finite`, whose
                // infinite constant naga translates poorly.)
                let largest = ro.abs().max_element().max(rd.abs().max_element()).max(tmin.abs());
                #[allow(clippy::neg_cmp_op_on_partial_ord)]
                if np == 0 || !(largest < 1e30) {
                    break;
                }
                let kind = if candidates { RayFlags::NO_OPAQUE } else { RayFlags::OPAQUE };
                let flags = if any_hit { kind | RayFlags::TERMINATE_ON_FIRST_HIT } else { kind };
                unsafe { q.initialize(s.acs, flags, 0xff, ro, tmin, rd, best_t) };
                querying = true;
            }
            if !unsafe { q.proceed() } {
                break;
            }
            let instance: u32 = unsafe { q.get_candidate_intersection_instance_custom_index() };
            let primitive: u32 = unsafe { q.get_candidate_intersection_primitive_index() };
            if unsafe { q.get_candidate_intersection_type() } == CandidateIntersection::Triangle {
                // (Only with boxes or cards to pass: otherwise the hardware commits triangles
                // itself.)
                let t: f32 = unsafe { q.get_candidate_intersection_t() };
                let prim = map(s, instance, primitive);
                let copy = if instance >= INSTANCES { instance - INSTANCES } else { NONE };
                if t < best_t && !super::skipped(s, prim, copy, skip) {
                    // (Read before confirming, which changes the query: one read for both.)
                    let b: super::Vec2 = unsafe { q.get_candidate_intersection_barycentrics() };
                    unsafe { q.confirm_intersection() };
                    best_t = t;
                    best_prim = prim;
                    best_h = Vec4::new(t, b.x, b.y, hit_w(instance));
                    if any_hit {
                        unsafe { q.terminate() };
                        return (best_prim, best_h);
                    }
                }
                continue;
            }
            prim = map(s, instance, primitive);
            from_query = true;
        }
        let h = intersect_prim(s, prim, ro, rd, tmin, best_t);
        if h.w > 0.0 {
            if from_query {
                unsafe { generate_intersection(&q, h.x) };
            }
            best_t = h.x;
            best_prim = prim;
            best_h = h;
            if any_hit {
                if from_query {
                    unsafe { q.terminate() };
                }
                return (best_prim, best_h);
            }
        }
    }
    // Without boxes or cards to pass, a triangle the hardware committed is nearer than any plane kept above,
    // which bounded the query. (With them, whatever it committed is kept already.)
    if querying && !candidates && unsafe { q.get_committed_intersection_type() } == CommittedIntersection::Triangle {
        let instance: u32 = unsafe { q.get_committed_intersection_instance_custom_index() };
        let primitive: u32 = unsafe { q.get_committed_intersection_primitive_index() };
        let t: f32 = unsafe { q.get_committed_intersection_t() };
        let b: super::Vec2 = unsafe { q.get_committed_intersection_barycentrics() };
        return (map(s, instance, primitive), Vec4::new(t, b.x, b.y, hit_w(instance)));
    }
    (best_prim, best_h)
}
