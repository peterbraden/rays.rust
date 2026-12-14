//! The wavefront path tracer on the CPU (Pharr, Jakob and Humphreys, "Physically Based
//! Rendering", 4th ed., chapter 15; cited below as PBR).
//!
//! The recursive tracer (`trace`) follows one path at a time to its end, branching on what it
//! hits through trait objects. A wavefront renderer instead keeps every path of a pass (one
//! sample per pixel) in a queue and advances them all together, one stage at a time, each
//! stage a single loop over many paths doing one kind of work (PBR section 15.2).
//!
//! The stages are the kernels' (`shaders/pathtrace`: the one copy of the wavefront's
//! intersection and shading, in f32, over the scene laid out as its records, `kernels`),
//! which the GPU runs as a shader (`gpu`) and this runs as the same crate compiled for the
//! CPU. A round, over the paths still alive:
//!
//! 1. Intersect: the surface each path's ray hits (`pathtrace::intersect_surface`); then the
//!    shapes the kernels have no test for, by their own code (`FlatScene::shapes`,
//!    `pathtrace::PRIM_HOST`); then the walk through the media as far as that
//!    (`intersect_media`).
//! 2. Shade (`pathtrace::shade`): the sky or a light the ray found, haze, direct light with
//!    its shadow rays, and the next ray; with what it asks of the sky (`SkyQuery`).
//! 3. The sky's answers (`pathtrace::sky_light`).
//! 4. The host's vertices: paths stopped at a material or a shape the kernels have no code
//!    for (`pathtrace::PATH_HOST`) are shaded by the scene's own `MaterialModel::scatter`
//!    (`kernels::host::shade`, `host_bounce`), and go on.
//!
//! and round again until no path is left. On the GPU the host's vertices wait in a queue that
//! is read back; here they are in memory, and the host is asked at once, shadow rays included
//! (`pathtrace::HostShapes`), which is why a shape only the host can intersect renders here
//! and not there. Nothing else differs: the same code, the same random numbers (a hash a
//! path; a Sobol' point a host vertex), so the same picture but for the two machines'
//! arithmetic.
//!
//! The pass's pixels are split into batches of a few thousand paths, run in parallel, each
//! through all the stages: a whole image's queue streamed through memory at every stage made
//! the stages memory-bound, twice as slow as the recursive tracer.
//!
//! This replaced stages of its own in f64, a second copy of the kernels' shading that had to
//! be kept in step with them and with `trace` (plan.md section 15). What it gave up with
//! them, until the kernels have it: Sobol' points for the paths' own vertices, and the light
//! BVH (area lights are chosen by power).

use crate::intersection::Intersection;
use crate::kernels::Buffers;
use crate::material::model::LightSampling;
use crate::scheduler::{Stage, Stats};
use crate::color::Color;
use crate::material::bsdf::power_heuristic;
use crate::na::Vector3;
use crate::ray::Ray;
use crate::rendercontext::RenderContext;
use crate::scene::{PathTermination, Scene};
use crate::wavefront::flat::{FlatMaterial, FlatScene, Hit};
use pathtrace::glam::{Vec3, Vec4};
use pathtrace::{PathState, SkyQuery, PATH_ACTIVE, PATH_HOST};
use rayon::prelude::*;
use std::sync::Mutex;

/// One path's state between stages.
struct Path {
    pixel: u32,
    ray: Ray,
    /// Throughput: the product of the BSDF weights so far.
    beta: Color,
    /// Radiance gathered so far.
    l: Color,
    /// The camera's and filter's weight for the sample.
    weight: f64,
    depth: u32,
    /// Whether the last bounce was a delta (a mirror or glass), or there was none: then a
    /// light the ray hits counts in full.
    specular: bool,
    /// The density the last bounce sampled its direction with, for MIS.
    prev_pdf: f64,
    /// The path's own Sobol' sample (as the recursive tracer's `begin_sample`, but carried
    /// with the path rather than in the thread).
    sampler: crate::sobol::SampleState,
    /// Whether the path has scattered off a non-delta BSDF, after which glossy lobes are
    /// regularised (`ggx::regularised`).
    scattered: bool,
    /// Whether the last bounce's light sampling counted the lights in full
    /// (`LightSampling::Exclusive`, which only a host material answers): then a light the ray
    /// hits adds nothing, though a sky does.
    lights_counted: bool,
    /// Of those, only the distant ones (`LightSampling::Directional`): an area light the ray
    /// finds counts in full.
    directional: bool,
    hit: Option<Hit>,
    done: bool,
    /// Its scatterings in media and the scale they left on densities (`HostVertex::volume`).
    volume: (u32, f64),
    /// `HostVertex::diffused`.
    diffused: bool,
}

impl Path {
    fn u(&mut self) -> f64 {
        self.sampler.next()
    }
}


/// Paths per batch: a queue small enough to stay in cache through every stage, and enough
/// batches to keep every thread busy.
const BATCH: usize = 4096;

/// What `Kernels::samples` rendered, for each pixel asked for: the sum of its samples and of
/// their squares, the rays they cast and the seconds they took; and what the stages did.
pub struct Samples {
    pub sums: Vec<Color>,
    pub squares: Vec<Color>,
    pub rays: Vec<u64>,
    pub seconds: Vec<f64>,
    pub stats: Stats,
}

/// A flat scene laid out for the kernels, with the scene whose own code answers for what they
/// lack: what a pass on the CPU runs over. What it owns is its `Layout`, which a holder of the
/// scene (the browser's `Preview`) keeps between passes and lends to a `Kernels` each time.
pub struct Kernels<'a> {
    s: &'a Scene,
    flat: &'a FlatScene,
    layout: std::sync::Arc<Layout>,
    /// Whether the host's vertices leave their shadow rays to the kernels' next round
    /// (`kernels::host::shade`), as the GPU's do: here no faster, the kernels being on the
    /// same processor, but the same picture, which tests compare.
    pub defer_shadows: bool,
}

/// The kernels' buffers for a flat scene, and what the host keeps beside them.
pub struct Layout {
    pub buffers: Buffers,
    /// Whether the host walks some of the scene's media by their own code
    /// (`FlatScene::shapes`): its paths' state there is resumed for each (`host_path`).
    host_media: bool,
    /// The host's shapes (`Buffers::host_shapes`) in a tree by their bounds, each its index in
    /// `FlatScene::shapes`, and those unbounded, tested by every ray: a scene may have
    /// thousands (a forest's trees, each a set of instances), which every ray tested in turn.
    host_tree: (crate::bvh::Bvh, Vec<usize>),
    host_unbounded: Vec<usize>,
}

impl Layout {
    /// The layout of `flat`, laid out as `buffers` (`Buffers::build`).
    pub fn new(flat: &FlatScene, buffers: Buffers) -> Layout {
        let host_media = flat.shapes.iter().any(|(o, _)| o.geometry.is_stochastic());
        let bounds = |k: usize| flat.shapes[k].0.geometry.bounds();
        let bounded = |b: &crate::shapes::bbox::BBox| (b.min.coords - b.max.coords).iter().all(|d| d.is_finite() && *d <= 0.);
        let (finite, host_unbounded): (Vec<usize>, Vec<usize>) = buffers.host_shapes.iter().partition(|&&k| bounded(&bounds(k)));
        let host_tree = crate::bvh::Bvh::build(finite, |&k| bounds(k));
        Layout { buffers, host_media, host_tree, host_unbounded }
    }
}

/// `s` laid out for the kernels on the CPU: shaded by them where they can, or else by the host
/// throughout, they finding the hits (`FlatScene::build_host`); why not, if neither can.
pub fn lay_out(s: &Scene) -> Result<(FlatScene, std::sync::Arc<Layout>), String> {
    let laid = |flat: FlatScene| -> Result<(FlatScene, std::sync::Arc<Layout>), String> {
        let buffers = Buffers::build(s, &flat)?;
        let layout = std::sync::Arc::new(Layout::new(&flat, buffers));
        Ok((flat, layout))
    };
    match FlatScene::build(s).and_then(laid) {
        Ok(laid_out) => Ok(laid_out),
        Err(why) => FlatScene::build_host(s).and_then(laid).map_err(|e| format!("{}; {}", why, e)),
    }
}

impl std::ops::Deref for Kernels<'_> {
    type Target = Layout;
    fn deref(&self) -> &Layout {
        &self.layout
    }
}

/// A kernel's ray (in the frame about `origin`), as the scene's own code takes one.
fn host_ray(ro: Vec3, rd: Vec3, origin: &Vector3<f64>) -> Ray {
    Ray { ro: Vector3::new(ro.x as f64, ro.y as f64, ro.z as f64) + origin, rd: Vector3::new(rd.x as f64, rd.y as f64, rd.z as f64).normalize() }
}

/// Shadow rays past the shapes the kernels can't test.
impl pathtrace::HostShapes for Kernels<'_> {
    fn transmittance(&self, ro: Vec3, rd: Vec3, tmax: f32) -> Vec3 {
        let r = host_ray(ro, rd, &self.buffers.origin);
        let (min, max) = (crate::wavefront::flat::MIN_SHAPE, tmax as f64);
        // (From a vertex the kernels shaded: none of the host's surfaces.)
        crate::shapes::leaving::with(None, || {
            let mut through = Color::white();
            // What shape `k` lets through, into `through`; whether that leaves nothing.
            let mut past = |k: usize| {
                let began = web_time::Instant::now();
                let geometry = &self.flat.shapes[k].0.geometry;
                // Media and transparent water let light through in part, which their own code
                // says (an estimate, for a medium); the rest are hit or not.
                let part = if geometry.is_stochastic() || geometry.transmits() {
                    geometry.transmittance_color(&r, min, max)
                } else if geometry.occludes_rest(&r, min, max) {
                    Color::black()
                } else {
                    Color::white()
                };
                through = through * part;
                let seconds = began.elapsed().as_secs_f64();
                crate::scheduler::count_object(crate::kernels::host::shape_key(self.flat, k), |o| {
                    o.shadow_rays += 1;
                    o.shadow_seconds += seconds;
                });
                through.rgb.max() <= 0.
            };
            let (tree, order) = &self.host_tree;
            if self.host_unbounded.iter().any(|&k| past(k)) || tree.any_hit(&r, min, max, |i| past(order[i])) {
                return Vec3::ZERO;
            }
            Vec3::new(through.rgb.x as f32, through.rgb.y as f32, through.rgb.z as f32)
        })
    }

    fn sample_light(&self, prim: u32, org: Vec3, u: [f32; 3]) -> (Vec3, Vec3, f32) {
        let listed = self.flat.prim_count() + self.flat.planes.len();
        let Some((light, _)) = (prim as usize).checked_sub(listed).and_then(|k| self.flat.shapes.get(k)) else { return (Vec3::ZERO, Vec3::ZERO, 0.) };
        let f64s = |v: Vec3| Vector3::new(v.x as f64, v.y as f64, v.z as f64);
        let f32s = |v: &Vector3<f64>| Vec3::new(v.x as f32, v.y as f32, v.z as f32);
        let org = f64s(org) + self.buffers.origin;
        match light.geometry.sample_from(&org, [u[0] as f64, u[1] as f64, u[2] as f64]) {
            Some((y, n, pdf)) if pdf > 0. => (f32s(&(y - self.buffers.origin)), f32s(&n), pdf as f32),
            _ => (Vec3::ZERO, Vec3::ZERO, 0.),
        }
    }

    fn emitted(&self, prim: u32, y: Vec3, n: Vec3, towards: Vec3) -> Vec3 {
        let FlatMaterial::Host { object } = self.flat.hit_material(prim) else { return Vec3::ZERO };
        let light = &self.flat.hosts[*object as usize];
        let f64s = |v: Vec3| Vector3::new(v.x as f64, v.y as f64, v.z as f64);
        let (y, n, towards) = (f64s(y) + self.buffers.origin, f64s(n), f64s(towards));
        // As the path tracer evaluates a sampled point of an area light
        // (`functions::sample_area_light_from`).
        let uv = if light.geometry.primitives() == 1 { light.geometry.uv(&y, 0) } else { None };
        let at = crate::graph::Context::lifted(y, n).with_fields(light.medium.fields());
        let c = light.medium.material_at(y).emitted_in(&at, &towards, uv);
        Vec3::new(c.rgb.x as f32, c.rgb.y as f32, c.rgb.z as f32)
    }
}

/// The CPU's finder: the kernels' surfaces, the host's shapes by their own code, then the
/// media as far as what those found.
struct WithHost<'a, M: pathtrace::Media> {
    kernels: &'a Kernels<'a>,
    host_shapes: &'a [usize],
    listed: usize,
    media: std::marker::PhantomData<M>,
    /// Set before a path's rays are found, the first of which is its own: where the host
    /// walks media, chromatic ones' collisions along it change the path's ratios
    /// (`volume::chromatic::settle`), not those along the rays traced for it.
    own: std::cell::Cell<bool>,
}

impl<M: pathtrace::Media> pathtrace::Finder for WithHost<'_, M> {
    const MEDIA: bool = M::ON;

    fn find(&self, scene: &pathtrace::Scene, p: &PathState) -> (PathState, f32) {
        let own = self.own.replace(false);
        if self.kernels.host_media {
            crate::volume::chromatic::begin_query();
        }
        // The host's hit, if it is the nearest, at its own distance: a chromatic walk's
        // collision is known by it (`chromatic::settle`), which f32 rounds.
        let mut exact: Option<(u32, f64)> = None;
        let mut found = pathtrace::intersect_surface(scene, p);
        if !self.host_shapes.is_empty() {
            let r = host_ray(p.o.truncate(), p.d.truncate(), &self.kernels.buffers.origin);
            let reach = if found.state.z == u32::MAX { f64::INFINITY } else { found.hit.x as f64 };
            let flat = self.kernels.flat;
            let test = |k: usize, reach: f64| {
                let began = web_time::Instant::now();
                let x = flat.shapes[k].0.geometry.intersects_rest(&r, crate::wavefront::flat::MIN_SHAPE, reach);
                let seconds = began.elapsed().as_secs_f64();
                crate::scheduler::count_object(crate::kernels::host::shape_key(flat, k), |o| {
                    o.rays += 1;
                    o.intersect_seconds += seconds;
                });
                x
            };
            // The unbounded shapes, then the tree's, each as far as the nearest found yet.
            let mut nearest: Option<(usize, f64)> = None;
            for &k in &self.kernels.host_unbounded {
                if let Some(x) = test(k, nearest.map_or(reach, |n| n.1)) {
                    nearest = Some((k, x.dist));
                }
            }
            let (tree, order) = &self.kernels.host_tree;
            if let Some((i, x)) = tree.nearest(&r, crate::wavefront::flat::MIN_SHAPE, nearest.map_or(reach, |n| n.1), |i, best| test(order[i], best)) {
                nearest = Some((order[i], x.dist));
            }
            if let Some((shape, dist)) = nearest {
                found.state.z = (self.listed + shape) as u32;
                found.hit = Vec4::new(dist as f32, 0., 0., 1.);
                exact = Some(((self.listed + shape) as u32, dist));
                crate::scheduler::count_object(crate::kernels::host::shape_key(flat, shape), |o| o.hits += 1);
            }
        }
        let (found, weight) = pathtrace::intersect_media::<M>(scene, &found);
        if own && self.kernels.host_media {
            let at = match exact {
                Some((prim, dist)) if found.state.z == prim => Some(dist),
                _ => (found.state.z != u32::MAX).then_some(found.hit.x as f64),
            };
            crate::volume::chromatic::settle(at);
        }
        (found, weight)
    }
}

impl<'a> Kernels<'a> {
    /// The scene as the kernels read it, or why they can't render it.
    pub fn new(s: &'a Scene, flat: &'a FlatScene) -> Result<Kernels<'a>, String> {
        Ok(Kernels::with(s, flat, Buffers::build(s, flat)?))
    }

    /// As `new`, with the scene's buffers already laid out (`Buffers::build`).
    pub fn with(s: &'a Scene, flat: &'a FlatScene, buffers: Buffers) -> Kernels<'a> {
        Kernels::laid_out(s, flat, std::sync::Arc::new(Layout::new(flat, buffers)))
    }

    /// As `new`, with `flat`'s layout kept from before (`Layout::new`).
    pub fn laid_out(s: &'a Scene, flat: &'a FlatScene, layout: std::sync::Arc<Layout>) -> Kernels<'a> {
        Kernels { s, flat, layout, defer_shadows: false }
    }

    /// Lend this thread path `p`'s state (`path`) before the host's code runs on it, all of it
    /// that the host reads, in one place: the sample's time; with `media` (where the host walks
    /// media by their own code, `host_media`, or shades throughout), its state in media as the
    /// kernels' record keeps it and numbers for them its own, keyed by its pixel, sample and
    /// round, so the picture is the same whichever thread traces it; and what the host keeps
    /// of it beside the record (`host_only`). `shadows` for a vertex's shadow rays, which
    /// leave it.
    #[allow(clippy::too_many_arguments)]
    fn lend(&self, p: &PathState, pixel: u32, sample: u32, round: usize, shadows: bool, media: bool,
            host_only: Option<&crate::path::HostOnly>) {
        if self.s.render.motion {
            crate::motion::begin_sample(crate::kernels::sample_time(self.s, pixel as usize, sample as usize));
        }
        if let Some(h) = host_only {
            match h.wavelengths {
                Some(w) => crate::spectrum::begin_sample(w),
                None => { crate::spectrum::end_sample(); },
            }
        }
        if media {
            let left = shadows || p.state.y & pathtrace::PATH_SCATTERED != 0;
            crate::kernels::host::resume_path(self.flat, p.state.y, left);
            let stream = crate::sobol::hash(self.s.render.seed ^ 0x6d65_6469, ((pixel as u64) << 20) | ((sample as u64) << 1) | shadows as u64);
            crate::geometry::seed_rand(stream, round as u64);
        }
        if let Some(h) = host_only {
            crate::volume::chromatic::resume(h.chroma.0, h.chroma.1);
        }
    }

    /// Render sample `k` of every pixel: each pixel's radiance (times its weight), the number
    /// of rays cast, and what the stages did (`scheduler::Stats`).
    pub fn pass(&self, k: usize) -> (Vec<Color>, u64, Stats) {
        let pixels: Vec<usize> = (0..self.s.image.width * self.s.image.height).collect();
        let done = self.samples(&pixels, &vec![k; pixels.len()], &vec![1; pixels.len()]);
        (done.sums, done.rays.iter().sum(), done.stats)
    }

    /// Render `count[i]` samples of pixel `pixels[i]` (its index in the image) from its sample
    /// `first[i]`, as the scheduler planned (`scheduler::plan`): a region's pass
    /// (`rendercontext::RenderableChunk`). A sample is the same whichever pass it is in, and a
    /// pixel's are added in their order, so the sums are those of as many passes of one.
    pub fn samples(&self, pixels: &[usize], first: &[usize], count: &[usize]) -> Samples {
        let n = pixels.len();
        let passes = count.iter().copied().max().unwrap_or(0);
        let media = !self.flat.media.is_empty();
        // Batches of paths run in parallel, each through all the stages: a queue that streams
        // through memory once per stage would make the stages memory-bound on a CPU (on a GPU,
        // the whole image's queue is the batch).
        let batches: Vec<_> = (0..n.div_ceil(BATCH) * passes).into_par_iter()
            .map(|j| {
                // (Pass by pass: so a pixel's samples are collected in their order.)
                let (lane, b) = (j / n.div_ceil(BATCH), j % n.div_ceil(BATCH));
                // (Each pixel by its place in the whole frame, whose rays and numbers a cropped
                // image's pixel has: `kernels::frame_pixel`.)
                let paths: Vec<(u32, u32, u32)> = (b * BATCH..((b + 1) * BATCH).min(n)).filter(|&i| lane < count[i])
                    .map(|i| (i as u32, crate::kernels::frame_pixel(self.s, pixels[i]) as u32, (first[i] + lane) as u32)).collect();
                // (A scene without media runs the stages compiled without them, as on the GPU.)
                if media { self.batch::<pathtrace::WithMedia>(&paths) } else { self.batch::<pathtrace::NoMedia>(&paths) }
            })
            .collect();
        let mut out = Samples { sums: vec![Color::black(); n], squares: vec![Color::black(); n], rays: vec![0; n], seconds: vec![0.; n], stats: Stats::default() };
        out.stats.passes = passes as u64;
        for (done, seconds, stats) in batches {
            out.stats.merge(&stats);
            // A batch's time, shared among its paths by the rays each traced.
            let traced: u64 = done.iter().map(|d| d.2).sum();
            for (i, c, rays) in done {
                let i = i as usize;
                out.sums[i] = out.sums[i] + c;
                out.squares[i] = out.squares[i] + Color { rgb: c.rgb.component_mul(&c.rgb) };
                out.rays[i] += rays;
                out.seconds[i] += seconds * rays as f64 / traced.max(1) as f64;
            }
        }
        out
    }

    /// The paths `paths` (each its place in the caller's list, its pixel and its sample's
    /// number), stage by stage: each finished path's place, radiance and rays; the seconds
    /// the batch took; and what its stages did.
    // (Never inlined: a profiler collects inside it, `--toggle-collect=*Kernels*batch*`.)
    #[inline(never)]
    fn batch<M: pathtrace::Media>(&self, wanted: &[(u32, u32, u32)]) -> (Vec<(u32, Color, u64)>, f64, Stats) {
        let _tracing = crate::path::Batch::begin();
        if self.flat.all_host {
            return self.batch_host(wanted);
        }
        let began = crate::time_map::thread_time();
        let (s, flat) = (self.s, self.flat);
        let host_shapes = &self.buffers.host_shapes;
        let scene = self.buffers.scene(if host_shapes.is_empty() && flat.host_emitters == 0 { None } else { Some(self) });
        let listed = flat.prim_count() + flat.planes.len();
        // Each stage's batch is counted and timed (`scheduler::Stats`): two clock readings a
        // stage a round, against thousands of paths.
        let mut stats = Stats::default();
        let mut clock = web_time::Instant::now();
        let mut lap = |stats: &mut Stats, stage: Stage, items: usize| {
            let now = web_time::Instant::now();
            stats.record(stage, items as u64, (now - clock).as_secs_f64());
            clock = now;
        };
        // Camera rays, and the paths they start (`pathtrace::start_paths` on the GPU).
        let mut paths: Vec<((u32, u32, u32), PathState)> = wanted.iter().filter_map(|&(place, pixel, k)| {
            let ray = crate::kernels::camera_ray(s, pixel as usize, k as usize, &self.buffers.origin);
            (ray.d.w >= 0.5).then(|| ((place, pixel, k), PathState::start(pixel, k, self.buffers.params.seed.x, &ray)))
        }).collect();
        lap(&mut stats, Stage::Generate, paths.len());
        let mut done = Vec::with_capacity(paths.len());
        // Where the host walks media, each path's hero channel and ratios for chromatic ones
        // (`volume::chromatic`), by its place, once it has met one.
        let mut chroma: std::collections::HashMap<u32, (Option<usize>, [f64; 3])> = std::collections::HashMap::new();
        // (Sized for the first round, the largest, so they don't grow by copying.)
        let mut queries: Vec<(usize, SkyQuery, SkyQuery)> = Vec::with_capacity(paths.len());
        let mut shadows: Vec<SkyQuery> = Vec::with_capacity(paths.len() * self.buffers.params.shadows.x as usize);
        let mut round = 0;
        while !paths.is_empty() {
            stats.round(round, paths.len() as u64);
            round += 1;
            // 1. Intersect: the kernels' surfaces, the host's shapes, then the media; a
            // path's own ray and those traced for it (`pathtrace::find_all`).
            let finder = WithHost::<M> { kernels: self, host_shapes, listed, media: std::marker::PhantomData, own: std::cell::Cell::new(false) };
            // (A path whose ray leaves a vertex the host shaded names it, for the scene's shapes
            // its ray meets: `kernels::host::leaving`, `shapes::leaving`. The rays traced for
            // it start elsewhere, which the shapes see.)
            // (Kept for the round: the host finds a hit on its shapes again when it shades it.)
            let vertices: Vec<_> = paths.iter().map(|(_, p)| crate::kernels::host::leaving(p, &self.buffers.origin)).collect();
            let integrated = crate::volume::light::any_integrated(self.s);
            for (((place, pixel, k), p), vertex) in paths.iter_mut().zip(&vertices) {
                let own = self.host_media.then(|| crate::path::HostOnly { wavelengths: None, chroma: chroma.get(place).copied().unwrap_or((None, [1.; 3])) });
                self.lend(p, *pixel, *k, round, false, self.host_media, own.as_ref());
                if self.host_media {
                    finder.own.set(true);
                }
                *p = crate::shapes::leaving::with(*vertex, || pathtrace::find_all(&scene, p, &finder));
                if self.host_media {
                    // A chromatic medium's walk changed the path's ratios, and so the weight of
                    // what it gathers from here on: folded into its throughput, which every
                    // vertex after, the kernels' or the host's, gathers by.
                    let (before, (hero, ratios)) = (chroma.get(place).map_or([1.; 3], |c| c.1), crate::volume::chromatic::state());
                    if ratios != before || hero.is_some() {
                        let (w0, w1) = (crate::volume::chromatic::weight_of(before), crate::volume::chromatic::weight_of(ratios));
                        let by = |k: usize| if w0.rgb[k] > 0. { (w1.rgb[k] / w0.rgb[k]) as f32 } else { 0. };
                        p.beta = Vec4::new(p.beta.x * by(0), p.beta.y * by(1), p.beta.z * by(2), p.beta.w);
                        chroma.insert(*place, (hero, ratios));
                    }
                }
                if integrated {
                    self.emission_along(p);
                }
            }
            lap(&mut stats, Stage::Intersect, paths.len());
            // 2. Shade, leaving each vertex's shadow rays; then trace them (`trace_shadows`),
            // in the same order as the GPU's kernels, so the same random numbers.
            queries.clear();
            let k = self.buffers.params.shadows.x as usize;
            shadows.clear();
            shadows.resize(paths.len() * k, SkyQuery::NONE);
            let mut sky = Vec::with_capacity(paths.len());
            for (i, ((_, pixel, _), p)) in paths.iter_mut().enumerate() {
                let (next, q0, q1) = pathtrace::shade::<M, pathtrace::AllClasses>(&scene, p, *pixel, &mut shadows, i * k);
                *p = next;
                sky.push((q0, q1));
            }
            lap(&mut stats, Stage::Shade, paths.len());
            for (i, (((_, pixel, sample), p), (q0, q1))) in paths.iter_mut().zip(sky.iter_mut()).enumerate() {
                self.lend(p, *pixel, *sample, round, true, self.host_media, None);
                *p = pathtrace::trace_shadows::<M>(&scene, p, &shadows, i * k, q1);
                if q0.weight.truncate().length_squared() > 0. || q1.weight.truncate().length_squared() > 0. {
                    queries.push((i, *q0, *q1));
                }
            }
            lap(&mut stats, Stage::Shadow, paths.len());
            // 3. The sky's answers: a vertex's two summed, then added, as `answer_sky` adds
            // them on the GPU (in any other order the sums differ in their last bits).
            for (i, q0, q1) in &queries {
                let light = Vec3::ZERO + pathtrace::sky_light(&scene, q0) + pathtrace::sky_light(&scene, q1);
                if light.dot(light) > 0. {
                    paths[*i].1.l += light.extend(0.);
                }
            }
            lap(&mut stats, Stage::Sky, queries.len());
            // 4. The host's vertices.
            let mut waiting = 0;
            for (((_, pixel, k), p), vertex) in paths.iter_mut().zip(&vertices).filter(|((_, p), _)| p.state.y & PATH_HOST != 0) {
                let (began, key) = (web_time::Instant::now(), crate::kernels::host::object_key(flat, p.state.z));
                *p = crate::kernels::host::shade(s, flat, &self.buffers.origin, p, *pixel, *k, *vertex, self.defer_shadows);
                if let Some(key) = key {
                    let seconds = began.elapsed().as_secs_f64();
                    stats.object(key).vertices += 1;
                    stats.object(key).shade_seconds += seconds;
                    stats.object(key).deferred += crate::kernels::host::deferred_rays(p);
                }
                waiting += 1;
            }
            if waiting > 0 {
                lap(&mut stats, Stage::Host, waiting);
            }
            // Finished paths leave the queue.
            paths.retain(|((place, _, _), p)| {
                if p.state.y & PATH_ACTIVE != 0 {
                    return true;
                }
                let sum = pathtrace::path_sum(p);
                done.push((*place, Color::new(sum.x as f64, sum.y as f64, sum.z as f64), sum.w as u64));
                false
            });
        }
        lap(&mut stats, Stage::Accumulate, done.len());
        // The host's shapes' work, counted on this thread as the rounds went.
        stats.merge_objects(&crate::scheduler::take_objects());
        (done, crate::time_map::thread_time() - began, stats)
    }
}

/// As `trace`: segments shorter than this cross too little air to matter.
const AERIAL_PERSPECTIVE_FROM: f64 = 100.;

/// A path the host shades throughout (`Kernels::batch_host`), beside its state as the kernels
/// keep it: its place, pixel and sample, its wavelengths in spectral mode (the hero alone, once
/// it has passed dispersive glass), and its hero channel and ratios in chromatic media.
struct HostPath {
    place: u32,
    pixel: u32,
    sample: u32,
    p: PathState,
    own: crate::path::HostOnly,
}

impl Kernels<'_> {
    /// `batch` for a scene the host shades throughout (`FlatScene::all_host`: spectral, or with
    /// media sampled equi-angularly): each round the kernels find what the paths' rays hit
    /// (`pathtrace::find_all`, with the host's shapes and media), and the host does the rest as
    /// the path tracer does (`trace::trace_from`): what a ray that escapes sees, the air before
    /// a hit, the glow of the lights in media along the way, and the vertex
    /// (`kernels::host::shade`), each path at its own wavelengths, time and state in media.
    fn batch_host(&self, wanted: &[(u32, u32, u32)]) -> (Vec<(u32, Color, u64)>, f64, Stats) {
        let began = crate::time_map::thread_time();
        let (s, flat) = (self.s, self.flat);
        let origin = self.buffers.origin;
        let scene = self.buffers.scene(Some(self));
        let listed = flat.prim_count() + flat.planes.len();
        let mut stats = Stats::default();
        let mut clock = web_time::Instant::now();
        let mut lap = |stats: &mut Stats, stage: Stage, items: usize| {
            let now = web_time::Instant::now();
            stats.record(stage, items as u64, (now - clock).as_secs_f64());
            clock = now;
        };
        let mut paths: Vec<HostPath> = wanted.iter().filter_map(|&(place, pixel, k)| {
            let wavelengths = s.render.spectral.then(|| crate::kernels::sample_wavelengths(s, pixel as usize, k as usize));
            match wavelengths {
                Some(w) => crate::spectrum::begin_sample(w),
                None => { crate::spectrum::end_sample(); },
            }
            let ray = crate::kernels::camera_ray(s, pixel as usize, k as usize, &origin);
            (ray.d.w >= 0.5).then(|| HostPath { place, pixel, sample: k, p: PathState::start(pixel, k, self.buffers.params.seed.x, &ray), own: crate::path::HostOnly::new(wavelengths) })
        }).collect();
        lap(&mut stats, Stage::Generate, paths.len());
        let finder = WithHost::<pathtrace::NoMedia> { kernels: self, host_shapes: &self.buffers.host_shapes, listed, media: std::marker::PhantomData, own: std::cell::Cell::new(false) };
        let mut done = Vec::with_capacity(paths.len());
        let mut round = 0;
        while !paths.is_empty() {
            stats.round(round, paths.len() as u64);
            for h in paths.iter_mut() {
                let vertex = crate::kernels::host::leaving(&h.p, &origin);
                self.lend(&h.p, h.pixel, h.sample, round, false, true, Some(&h.own));
                finder.own.set(true);
                let ray = host_ray(h.p.o.truncate(), h.p.d.truncate(), &origin);
                let found = crate::shapes::leaving::with(vertex, || pathtrace::find_all(&scene, &h.p, &finder));
                // A chromatic walk's ratios' weight, into the throughput (as `batch`).
                let (hero, ratios) = crate::volume::chromatic::state();
                let mut p = found;
                if ratios != h.own.chroma.1 {
                    let (w0, w1) = (crate::volume::chromatic::weight_of(h.own.chroma.1), crate::volume::chromatic::weight_of(ratios));
                    let by = |k: usize| if w0.rgb[k] > 0. { (w1.rgb[k] / w0.rgb[k]) as f32 } else { 0. };
                    p.beta = Vec4::new(p.beta.x * by(0), p.beta.y * by(1), p.beta.z * by(2), p.beta.w);
                }
                h.own.chroma = (hero, ratios);
                h.p = self.host_step(&p, &ray, h.pixel, h.sample, vertex);
                // (Dispersive glass may have left the hero wavelength alone.)
                if h.own.wavelengths.is_some() {
                    h.own.wavelengths = crate::spectrum::current();
                }
            }
            round += 1;
            lap(&mut stats, Stage::Host, paths.len());
            paths.retain(|h| {
                if h.p.state.y & PATH_ACTIVE != 0 {
                    return true;
                }
                let sum = pathtrace::path_sum(&h.p);
                let c = Color::new(sum.x as f64, sum.y as f64, sum.z as f64);
                // A spectral sample's radiance becomes a colour (`rendercontext`'s pixels).
                let c = match h.own.wavelengths {
                    Some(w) => w.to_srgb(&c),
                    None => c,
                };
                done.push((h.place, c, sum.w as u64));
                false
            });
        }
        crate::spectrum::end_sample();
        crate::motion::end_sample();
        lap(&mut stats, Stage::Accumulate, done.len());
        stats.merge_objects(&crate::scheduler::take_objects());
        (done, crate::time_map::thread_time() - began, stats)
    }

    /// One round of a path the host shades throughout, after the kernels found what its `ray`
    /// hits (`p`), as `trace::trace_from` goes on from there.
    /// Glowing media's light along a path's ray up to what it hit (`volume::light::
    /// emission_along`), each point weighted against the lights the vertex it left sampled, as
    /// a collision there is (`host_vertex`), added to what it gathered.
    fn emission_along(&self, p: &mut PathState) {
        let (s, flat) = (self.s, self.flat);
        let ray = host_ray(p.o.truncate(), p.d.truncate(), &self.buffers.origin);
        let miss = p.state.z == u32::MAX;
        let dist = if miss { f64::INFINITY } else { p.hit.x as f64 };
        let collision = !miss && flat.shape_of(p.state.z).is_some_and(|k| flat.shapes[k].0.geometry.is_stochastic());
        let surface = if collision { s.objects.nearest_surface(&ray, dist) } else { dist };
        let flags = p.state.y;
        let specular = flags & (pathtrace::PATH_SPECULAR | pathtrace::PATH_DIRECTIONAL) != 0;
        let counted = flags & pathtrace::PATH_LIGHTS_COUNTED != 0;
        if counted && !specular {
            return;
        }
        let prev_pdf = p.d.w as f64;
        let glow = crate::volume::light::emission_along(s, &ray, surface, &|_, v, y| {
            match flat.volume_light(v.id) {
                Some(prim) => crate::volume::light::collision_weight(specular, counted, prev_pdf,
                    || flat.light_pdf(prim, &ray.ro, y, &Vector3::y())),
                None => 1.,
            }
        });
        let light = Color::new(p.beta.x as f64, p.beta.y as f64, p.beta.z as f64) * glow;
        p.l += Vec4::new(light.rgb.x as f32, light.rgb.y as f32, light.rgb.z as f32, 0.);
    }

    fn host_step(&self, p: &PathState, ray: &Ray, pixel: u32, sample: u32, vertex: Option<crate::shapes::leaving::Leaving>) -> PathState {
        let (s, flat) = (self.s, self.flat);
        let mut next = *p;
        let f32s = |c: &Color| Vec3::new(c.rgb.x as f32, c.rgb.y as f32, c.rgb.z as f32);
        let beta = Color::new(p.beta.x as f64, p.beta.y as f64, p.beta.z as f64);
        let depth = p.beta.w as u32;
        let miss = p.state.z == u32::MAX;
        let dist = if miss { f64::INFINITY } else { p.hit.x as f64 };
        let reaches_sky = dist >= crate::light::SUN_SHADOW_DISTANCE;
        // How the vertex the ray left sampled the lights (`trace`'s `prior`).
        let flags = p.state.y;
        let prior = if flags & pathtrace::PATH_SPECULAR != 0 {
            LightSampling::None
        } else if flags & pathtrace::PATH_LIGHTS_COUNTED != 0 {
            if flags & pathtrace::PATH_DIRECTIONAL != 0 { LightSampling::Directional } else { LightSampling::Exclusive }
        } else {
            LightSampling::MIS { bsdf_pdf: p.d.w as f64 }
        };
        let mut light = Color::black();
        // Crepuscular rays, from the camera: the air in shadow along the way.
        if let (Some(sky), Some(sun)) = (&s.atmosphere, &s.sun)
            && depth == 0 && sky.crepuscular_rays && dist > AERIAL_PERSPECTIVE_FROM {
            let shadowed = sky.shadowed_loss(&ray.ro, &ray.rd, dist, 2, |q| sun.transmittance_from(q, s).rgb.mean());
            light = light - Color { rgb: shadowed };
        }
        // The lights' glow in media sampled equi-angularly, up to the surface the ray reaches
        // (past a collision): before the collision's vertex, which finds its stretch of the ray
        // by the walk this leaves (`volume::EQUIANGULAR_RAY`).
        // And glowing media's light integrated along the ray (`volume::light::emission_along`).
        let (equiangular, integrated) = (crate::volume::any_equiangular(s), crate::volume::light::any_integrated(s));
        if equiangular || integrated {
            let collision = !miss && flat.shape_of(p.state.z).is_some_and(|k| flat.shapes[k].0.geometry.is_stochastic());
            let surface = if collision { s.objects.nearest_surface(ray, dist) } else { dist };
            if equiangular {
                light = light + crate::volume::equiangular_inscattering(ray, surface, s);
            }
            if integrated {
                light = light + crate::volume::light::emission_along_in_scene(s, ray, surface, prior);
            }
        }
        if miss {
            // The sky, the background, or the sun's disc.
            let mut color = sky_radiance(ray, s, flat);
            if let (Some(env), LightSampling::MIS { bsdf_pdf }) = (&s.environment, prior) {
                color = color * power_heuristic(bsdf_pdf, env.pdf(&ray.rd));
            }
            if let Some(sun) = &s.sun {
                let w = match prior {
                    LightSampling::None => 1.,
                    LightSampling::Exclusive | LightSampling::Directional | LightSampling::Probed { .. } => 0.,
                    LightSampling::MIS { bsdf_pdf } => power_heuristic(bsdf_pdf, sun.disc_pdf(&ray.rd)),
                };
                if w > 0. {
                    color = color + sun.disc_radiance(&ray.ro, &ray.rd) * w;
                }
            }
            next.l += f32s(&(beta * (light + color))).extend(0.);
            next.state.y &= !PATH_ACTIVE;
            return next;
        }
        // The air before the hit: its haze, and what it lets through to the vertex.
        let mut beta = beta;
        if let Some(sky) = &s.atmosphere && dist > AERIAL_PERSPECTIVE_FROM && !reaches_sky {
            let (transmittance, inscattered) = sky.segment(&ray.ro, &ray.rd, dist);
            light = light + Color { rgb: inscattered };
            next.l += f32s(&(beta * light)).extend(0.);
            beta = beta * Color { rgb: transmittance };
        } else {
            next.l += f32s(&(beta * light)).extend(0.);
        }
        next.beta = f32s(&beta).extend(p.beta.w);
        next.state.y |= PATH_HOST;
        crate::kernels::host::shade(s, flat, &self.buffers.origin, &next, pixel, sample, vertex, false)
    }
}

/// What a ray that escaped the flattened scene sees: the skysphere, by its material, or the
/// background.
pub fn sky_radiance(r: &Ray, s: &Scene, flat: &FlatScene) -> Color {
    use crate::shapes::geometry::Geometry;
    if let Some(sky) = &flat.sky
        && let Some(x) = sky.geometry.intersects(r) {
        let i = crate::intersection::Intersection { dist: x.dist, point: x.point, normal: x.normal, face: x.face, part: x.part, object: sky };
        let m = sky.medium.material_at(x.point);
        let out = m.scatter(r, &i, s);
        return out.emit + out.attenuate;
    }
    s.render.background.radiance(&r.rd)
}

/// A vertex on a material that isn't data (`FlatMaterial::Host`): the scene's own material
/// answers, as it does the recursive tracer (`trace::trace_sample`, which this follows). It
/// gathers its direct light itself, with its own shadow rays through the scene's own
/// acceleration structure, and returns the next ray; the path's sampler and its regularisation
/// state are lent to the thread for the call, since that code draws from `geometry::rand()`.
///
/// This is the CPU's side of the scheduler's CPU queue (`scheduler`): work the stages have no
/// code for, done one path at a time by code that has. It is why such paths sort last in the
/// shading stage and are counted apart (`Stage::Host`): what they cost is what porting their
/// material would save.
fn host_bounce(p: &mut Path, s: &Scene, o: &std::sync::Arc<crate::sceneobject::SceneObject>, h: &Hit, covered: Option<&crate::material::model::Covered>) {
    host_bounce_deferring(p, s, o, h, covered, false);
}

/// `host_bounce`, keeping the vertex's sun's and sky's shadow rays if `defer` and its material
/// allows (`MaterialModel::direct_emit`; not from covers, whose water doesn't): returns them,
/// their light times the throughput.
fn host_bounce_deferring(p: &mut Path, s: &Scene, o: &std::sync::Arc<crate::sceneobject::SceneObject>, h: &Hit,
                         covered: Option<&crate::material::model::Covered>, defer: bool) -> Vec<crate::material::functions::Deferred> {
    let found = Intersection { dist: h.dist, point: h.point, normal: h.shading, face: h.face, object: o, part: h.part };
    // Off the surface, on the side the ray arrived from (`trace::trace_intersection`).
    let bias = s.render.shadow_bias.max(found.spawn_offset());
    let hit = Intersection { point: found.point + found.facing_normal(&p.ray) * bias, ..found };
    // (A part of a combined shape may have its own medium, `csg::Tagged`, as in
    // `trace::trace_sample`.)
    let medium = o.medium.part(h.part).unwrap_or(&*o.medium);
    let shaded = crate::trace::shading(&p.ray, medium, &hit, s);
    // A moon is sampled as a light (`Scene::moonlight`): a ray that finds it counts it as one
    // that finds the sun's disc (`trace::trace_sample`).
    if let Some(moon) = s.moonlight.as_ref().filter(|m| m.is_on(&hit.point)) {
        let w = match (p.specular, p.lights_counted) {
            (true, _) => 1.,
            (_, true) => 0.,
            _ => power_heuristic(p.prev_pdf, moon.light.disc_pdf(&p.ray.rd)),
        };
        if w == 0. {
            p.done = true;
            return Vec::new();
        }
        p.beta = p.beta * w;
    }
    crate::material::ggx::set_scattered(p.scattered);
    // Its shadow rays cross the media as the path's segments do (`Volume::segment_scale`), and
    // leave a vertex (`trace::trace_sample`).
    crate::volume::resume_path(p.volume.0, p.volume.1, p.scattered);
    crate::volume::set_diffused(p.diffused);
    crate::volume::at_vertex();
    // (Whether the vertex the ray left counted the point lights, as `trace::trace_sample`.)
    crate::terrain::eruption::set_lights_sampled(!p.specular && !p.directional);
    crate::geometry::begin_sampler(crate::sampler::SampleState::Sobol(p.sampler.clone()));
    // Shaded from its vertices' covers if it has them (a landscape's ground), else by its material.
    let mut deferred = Vec::new();
    let from_covers = covered.and_then(|c| o.medium.scatter_covered(&p.ray, &shaded, c, s));
    let interaction = match from_covers {
        Some(x) => x,
        None => {
            let material = medium.material_at(hit.point);
            if defer && material.direct_emit() {
                crate::material::functions::defer();
            }
            let x = material.scatter(&p.ray, &shaded, s);
            deferred = crate::material::functions::take_deferred();
            x
        }
    };
    for d in &mut deferred {
        d.light = p.beta * d.light;
    }
    if let Some(crate::sampler::SampleState::Sobol(sampler)) = crate::geometry::take_sampler() {
        p.sampler = sampler;
    }
    p.scattered = crate::material::ggx::has_scattered();
    // (A collision in a medium counts its scattering: `kernels::host::shade` keeps it.)
    p.volume = crate::volume::path_state();
    p.l = p.l + p.beta * interaction.emit;
    let Some(ray) = interaction.ray else {
        // No ray: the weight is the vertex's own colour.
        p.l = p.l + p.beta * interaction.attenuate;
        p.done = true;
        return deferred;
    };
    if p.depth >= s.render.max_depth as u32 || !continue_with(p, s, &interaction.attenuate) {
        p.done = true;
        return deferred;
    }
    p.beta = p.beta * interaction.attenuate;
    // What the next vertex counts of a light it finds (`trace::light_weight`).
    (p.specular, p.lights_counted, p.prev_pdf) = match interaction.light_sampling {
        LightSampling::None => (true, false, 0.),
        // (A host vertex sends no probes, `volume::without_probes`, so no shares to carry.)
        LightSampling::Exclusive | LightSampling::Directional | LightSampling::Probed { .. } => (false, true, 0.),
        LightSampling::MIS { bsdf_pdf } => (false, false, bsdf_pdf),
    };
    p.directional = interaction.light_sampling == LightSampling::Directional;
    p.ray = Ray { ro: ray.ro, rd: ray.rd.normalize() };
    p.depth += 1;
    deferred
}

/// A vertex of a path kept elsewhere (the GPU's: `gpu::host`), for `host_vertex`: the ray that
/// arrived, the throughput, and what the vertex before did; after it, the next ray, or `done`,
/// and in `l` the light the vertex added.
pub struct HostVertex {
    pub ray: Ray,
    pub beta: Color,
    pub l: Color,
    pub depth: u32,
    pub specular: bool,
    pub lights_counted: bool,
    pub directional: bool,
    pub prev_pdf: f64,
    pub scattered: bool,
    /// How many times the path has scattered in media, and the factor that left on their
    /// densities for its segments (`volume::resume_path`); (0, 1) before any.
    pub volume: (u32, f64),
    /// Whether it has gathered the sunlight diffused through a medium (`volume::set_diffused`).
    pub diffused: bool,
    pub done: bool,
    /// Whether to keep its sun's and sky's shadow rays for the device to trace, where its
    /// material allows (`functions::defer`); and after it, those kept, their light times the
    /// throughput, already in `l` unshadowed, also if the path ended here.
    pub defer: bool,
    pub deferred: Vec<crate::material::functions::Deferred>,
}

/// `host_bounce` for a path kept elsewhere, at `hit`, drawing its numbers from `sampler`.
/// Nothing if the hit's material is one the stages shade.
pub fn host_vertex(s: &Scene, flat: &FlatScene, v: &mut HostVertex, hit: &Hit, sampler: crate::sobol::SampleState) {
    // A shape the host intersects is the host's to shade whatever its material; else a
    // material that isn't data.
    let listed = flat.prim_count() + flat.planes.len();
    let o = if let Some(k) = flat.shape_of(hit.prim) {
        &flat.shapes[k].0
    } else if let FlatMaterial::Host { object } = flat.hit_material(hit.prim) {
        &flat.hosts[*object as usize]
    } else {
        return;
    };
    // A light the host shades, which the stages sample by area too: counted against that as
    // the path tracer counts its area lights (`trace::trace_sample`).
    if flat.emitter_index.get(hit.prim as usize).is_some_and(Option::is_some) {
        let w = if v.specular || v.directional {
            1.
        } else if v.lights_counted {
            0.
        } else {
            power_heuristic(v.prev_pdf, flat.light_pdf(hit.prim, &v.ray.ro, &hit.point, &hit.geometric))
        };
        if w == 0. {
            v.done = true;
            return;
        }
        v.beta = v.beta * w;
    } else if flat.all_host && s.is_sampled_light(o) {
        // Where the host shades every vertex, its lights are the scene's, sampled by its own
        // code: counted as the path tracer counts them (`trace::trace_sample`).
        let w = if v.specular || v.directional {
            1.
        } else if v.lights_counted {
            0.
        } else {
            power_heuristic(v.prev_pdf, crate::material::functions::area_light_pdf(&v.ray.ro, &hit.point, &hit.geometric, o, s))
        };
        if w == 0. {
            v.done = true;
            return;
        }
        v.beta = v.beta * w;
    }
    // A collision in a glowing medium counts its emission against its light's samples
    // (`volume::light`), as the kernels sampled it, or the scene where the host shades all.
    if let Some(id) = crate::volume::light::emitting(o, &hit.point) {
        let weight = if flat.all_host {
            let light = s.area_lights.iter().find(|l| l.geometry.volume_light().map(|l| l.id) == Some(id) && s.is_sampled_light(l));
            light.map(|l| crate::volume::light::collision_weight(v.specular || v.directional, v.lights_counted, v.prev_pdf,
                || crate::material::functions::area_light_pdf(&v.ray.ro, &hit.point, &hit.geometric, l, s)))
        } else {
            flat.volume_light(id).map(|prim| crate::volume::light::collision_weight(v.specular || v.directional, v.lights_counted, v.prev_pdf,
                || flat.light_pdf(prim, &v.ray.ro, &hit.point, &hit.geometric)))
        };
        if let Some(w) = weight {
            crate::volume::light::set_weight(w);
        }
    }
    let mut p = Path {
        pixel: 0, ray: v.ray, beta: v.beta, l: v.l, weight: 1., depth: v.depth, specular: v.specular, prev_pdf: v.prev_pdf, sampler,
        scattered: v.scattered, lights_counted: v.lights_counted, directional: v.directional, hit: Some(*hit), done: false, volume: v.volume,
        diffused: v.diffused,
    };
    let covered = (hit.prim as usize) < listed && !flat.prim_cover.is_empty();
    // (Its next vertex may be the kernels', which wouldn't take a probe's share of its
    // sunlight: `volume::without_probes`.)
    // (And it chooses lights as they do: `scene::without_light_bvh`; unless every vertex is
    // the host's, which counts the lights it hits by the scene's own choice.)
    let mut bounce = || crate::volume::without_probes(|| host_bounce_deferring(&mut p, s, o, hit, covered.then(|| flat.covered_at(hit.prim, &hit.point, v.specular)).flatten().as_ref(), v.defer));
    let mut deferred = if flat.all_host { bounce() } else { crate::scene::without_light_bvh(bounce) };
    if p.done && !v.defer {
        // No next round to trace them: here, taking back what is blocked. (Deferring, the
        // caller gives the path a round for them alone: `kernels::host::shade`.)
        for d in deferred.drain(..) {
            let through = s.objects.transmittance(&d.ray, d.distance, f64::MIN_POSITIVE);
            p.l = p.l - d.light * (Color::white() - through);
        }
    }
    *v = HostVertex {
        ray: p.ray, beta: p.beta, l: p.l, depth: p.depth, specular: p.specular, lights_counted: p.lights_counted, directional: p.directional, prev_pdf: p.prev_pdf,
        scattered: p.scattered, done: p.done, volume: p.volume, diffused: p.diffused, defer: v.defer, deferred,
    };
}

/// Whether the path goes on after a bounce of weight `attenuate`, by the scene's Russian
/// roulette (as `trace::continuation_weight`); a survivor's throughput is scaled to match.
fn continue_with(p: &mut Path, s: &Scene, attenuate: &Color) -> bool {
    if attenuate.as_vec().norm() <= s.black_threshold {
        p.done = true;
        return false;
    }
    if let PathTermination::RussianRoulette { min_depth } = s.render.path_termination
        && p.depth >= min_depth as u32 {
        let q = attenuate.as_vec().max().min(1.);
        if p.u() >= q {
            p.done = true;
            return false;
        }
        p.beta = p.beta / q;
    }
    true
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::scenefile::SceneFile;

    /// The mean of a pass's pixels over `passes` passes.
    pub fn mean_image(s: &Scene, passes: usize) -> Vec<Color> {
        let flat = FlatScene::build(s).unwrap();
        let kernels = Kernels::new(s, &flat).unwrap();
        let mut sum = vec![Color::black(); s.image.width * s.image.height];
        for k in 0..passes {
            let (img, _, _) = kernels.pass(k);
            for (a, b) in sum.iter_mut().zip(img) {
                *a = *a + b;
            }
        }
        sum.into_iter().map(|c| c / passes as f64).collect()
    }

    /// Pixel completion on the CPU (`scheduler::plan`, as the GPU's
    /// `test_samples_adaptively`): with adaptive sampling the quiet pixels stop and the noisy
    /// ones carry on, each taking its own next samples; the picture is the one from sampling
    /// every pixel in full; and a render stopped part-way and resumed from its film ends
    /// where an uninterrupted one does, pixel for pixel.
    #[test]
    fn test_samples_adaptively() {
        let mut s = SceneFile::from_string(r#"{
            "width": 24, "height": 16, "supersamples": 64, "background": [0.2, 0.25, 0.3], "max_depth": 6,
            "path_termination": "russian_roulette",
            "sun": { "direction": [-1, 2, -1], "intensity": 2 },
            "camera": { "location": [0, 1.5, -5], "lookat": [0, 0.5, 0], "up": [0, 1, 0], "angle": 0.6 },
            "materials": {
                "F": { "type": "lambertian", "albedo": [0.6, 0.6, 0.6] },
                "P": { "type": "plastic", "albedo": [0.7, 0.2, 0.1], "roughness": 0.3 },
                "E": { "type": "diffuse-light", "color": [1, 0.9, 0.8], "intensity": 8 }
            },
            "objects": [
                { "type": "plane", "y": 0, "material": "F" },
                { "type": "sphere", "location": [-1.2, 0.5, 0], "radius": 0.5, "material": "P" },
                { "type": "torus", "center": [1, 0.4, 0], "major": 0.6, "minor": 0.2, "material": "F" },
                { "type": "sphere", "location": [0, 2.5, 1], "radius": 0.3, "material": "E" }
            ]
        }"#.to_string());
        let (w, h) = (s.image.width, s.image.height);
        let film = |s: &Scene, rc: RenderContext| {
            let flat = FlatScene::build(s).unwrap();
            let rc = Mutex::new(rc);
            crate::rendercontext::render(s, &rc, &Kernels::new(s, &flat).unwrap(), |_| None::<()>, |_| ());
            rc.into_inner().unwrap()
        };
        // A scene set up twice is laid out the same, to the bit.
        {
            let flat = FlatScene::build(&s).unwrap();
            let (a, b) = (Kernels::new(&s, &flat).unwrap(), Kernels::new(&s, &flat).unwrap());
            assert!(a.buffers.tables.iter().zip(&b.buffers.tables).all(|(x, y)| x.to_bits() == y.to_bits()), "the kernels' tables differ between two builds");
        }
        let full = film(&s, RenderContext::new(w, h, false, "test.png"));
        assert!((0..w * h).all(|i| full.samples_at(i % w, i / w) == 64));
        // A block's sums are its passes': sample k of a pixel is the same wherever it is taken.
        let passes = mean_image(&s, 64);
        for i in 0..w * h {
            let (a, b) = (full.get_pixel(i % w, i / w).rgb, passes[i].rgb);
            assert!((a - b).norm() < 1e-9 * (1. + b.norm()), "pixel {}: in blocks {:?}, in passes {:?}", i, a, b);
        }

        s.render.adaptive = Some(crate::scene::Adaptive { threshold: 0.05, min_samples: 8 });
        let adaptive = film(&s, RenderContext::new(w, h, false, "test.png"));
        let counts: Vec<usize> = (0..w * h).map(|i| adaptive.samples_at(i % w, i / w)).collect();
        let (least, most) = (*counts.iter().min().unwrap(), *counts.iter().max().unwrap());
        assert!(least >= 8 && most <= 64 && least < most, "samples from {} to {}", least, most);
        assert!(counts.iter().sum::<usize>() < w * h * 64 * 9 / 10, "{} samples of {}", counts.iter().sum::<usize>(), w * h * 64);
        let mean = |rc: &RenderContext| (0..w * h).fold(Vector3::zeros(), |a, i| a + rc.get_pixel(i % w, i / w).rgb) / (w * h) as f64;
        let (a, f) = (mean(&adaptive), mean(&full));
        for ch in 0..3 {
            assert!((a[ch] - f[ch]).abs() < 0.03 * f[ch], "channel {}: adaptive {} vs full {}", ch, a[ch], f[ch]);
        }

        s.render.supersamples = 16;
        let part = film(&s, RenderContext::new(w, h, false, "test.png"));
        s.render.supersamples = 64;
        let resumed = film(&s, part);
        for i in 0..w * h {
            let (x, y) = (i % w, i / w);
            assert_eq!(resumed.samples_at(x, y), adaptive.samples_at(x, y), "pixel {}'s samples", i);
            assert_eq!(resumed.get_pixel(x, y), adaptive.get_pixel(x, y), "pixel {}", i);
        }
    }

    /// The render's frame is about the camera (`kernels::origin`), so where in the world a
    /// scene stands doesn't matter to the kernels' f32: the same scene 7,000 km from the
    /// world's origin, where a float's steps are half a metre, is the same picture pixel for
    /// pixel; primitives, a plane, lights, an emitter, plastic and glass. (Laid out about the
    /// world's origin instead, its primitives are on a float's grid there.)
    ///
    /// Only the kernels' part of a scene: what the scene's own code does, it does in the
    /// world's frame, in f64, and not all of it the same everywhere. Found with this test: a
    /// torus (then the host's to intersect: a quartic in the world's coordinates) and rough glass
    /// (the host's to shade: its rays start off the surface by a fraction of the point's
    /// distance from the world's origin, `Intersection::spawn_offset`) each change a tenth of
    /// this picture's pixels out there. Moving a shape or a material into the kernels is what
    /// mends that.
    #[test]
    fn test_a_scene_far_from_the_origin_is_the_scene_at_it() {
        let scene = |d: [f64; 3]| {
            let at = |p: [f64; 3]| format!("[{}, {}, {}]", p[0] + d[0], p[1] + d[1], p[2] + d[2]);
            SceneFile::from_string(format!(r#"{{
                "width": 24, "height": 16, "background": [0.2, 0.25, 0.3], "max_depth": 5, "path_termination": "russian_roulette",
                "sun": {{ "direction": [-1, 2, -1], "intensity": 2 }},
                "lights": [ {{ "location": {light}, "intensity": 4 }} ],
                "camera": {{ "location": {eye}, "lookat": {look}, "up": [0, 1, 0], "angle": 0.6, "aperture": 0 }},
                "materials": {{
                    "F": {{ "type": "lambertian", "albedo": [0.6, 0.6, 0.6] }},
                    "P": {{ "type": "plastic", "albedo": [0.7, 0.2, 0.1], "roughness": 0.3 }},
                    "R": {{ "type": "dielectric", "refractive_index": 1.5 }},
                    "E": {{ "type": "diffuse-light", "color": [1, 0.9, 0.8], "intensity": 8 }}
                }},
                "objects": [
                    {{ "type": "plane", "y": {floor}, "material": "F" }},
                    {{ "type": "sphere", "location": {ball}, "radius": 0.5, "material": "P" }},
                    {{ "type": "sphere", "location": {glass}, "radius": 0.4, "material": "R" }},
                    {{ "type": "box", "min": {lo}, "max": {hi}, "material": "F" }},
                    {{ "type": "sphere", "location": {lamp}, "radius": 0.3, "material": "E" }}
                ]
            }}"#, light = at([1., 3., -1.]), eye = at([0., 1.5, -5.]), look = at([0., 0.5, 0.]), floor = d[1], ball = at([-1.2, 0.5, 0.]),
                glass = at([0., 0.4, -0.8]), lo = at([-0.4, 0., 0.6]), hi = at([0.4, 0.8, 1.4]), lamp = at([0., 2.5, 1.])))
        };
        let (near, far) = (scene([0., 0., 0.]), scene([3_000_000., 200_000., -7_000_000.]));
        let (a, b) = (mean_image(&near, 32), mean_image(&far, 32));
        let (w, h) = (near.image.width, near.image.height);
        let differing = (0..w * h).filter(|&i| (a[i].rgb - b[i].rgb).norm() > 1e-3 * (0.05 + a[i].rgb.norm())).count();
        assert_eq!(differing, 0, "{} of {} pixels differ", differing, w * h);
        let (ta, tb) = (tiles(&a, w, h, 3, 2), tiles(&b, w, h, 3, 2));
        for t in 0..6 {
            for ch in 0..3 {
                assert!((ta[t][ch] - tb[t][ch]).abs() < 0.01 * ta[t][ch] + 1e-4, "tile {} channel {}: at the origin {} vs far from it {}", t, ch, ta[t][ch], tb[t][ch]);
            }
        }
        // And about the world's origin, the far scene's primitives are on a float's grid there.
        let flat = FlatScene::build(&far).unwrap();
        let world = crate::kernels::Buffers::build_at(&far, &flat, &Vector3::zeros()).unwrap();
        let local = crate::kernels::Buffers::build(&far, &flat).unwrap();
        let fine = |b: &crate::kernels::Buffers| b.records().iter().filter(|p| p.info.x == pathtrace::PRIM_TRIANGLE)
            .any(|p| (p.v0.x.fract() != 0. && (p.v0.x * 2.).fract() != 0.) || (p.v1.x * 2.).fract() != 0. || (p.v2.x * 2.).fract() != 0.);
        assert!(fine(&local) && !fine(&world));
    }

    #[test]
    fn test_white_furnace() {
        // White diffuse objects under a white sky: every pixel white.
        let s = SceneFile::from_string(r#"{
            "width": 16, "height": 16, "background": [1, 1, 1], "max_depth": 1000, "path_termination": "russian_roulette",
            "camera": { "location": [0, 1, -4], "lookat": [0, 0, 0], "up": [0, 1, 0], "angle": 0.6 },
            "materials": { "W": { "type": "lambertian", "albedo": [1, 1, 1] } },
            "objects": [ { "type": "sphere", "location": [0, 0, 0], "radius": 1, "material": "W" },
                         { "type": "box", "min": [1.2, -1, -0.5], "max": [2, 0, 0.5], "material": "W" } ]
        }"#.to_string());
        // Sky sampling and BSDF sampling, combined by MIS, make each estimate noisy, though
        // their mean is exactly one.
        let image = mean_image(&s, 64);
        let mean = image.iter().map(|c| c.rgb.x).sum::<f64>() / image.len() as f64;
        assert!((mean - 1.).abs() < 0.01, "{}", mean);
        // (A pixel's own noise is that of the kernels' hashed random numbers, wider than the
        // Sobol' points the stages here once drew.)
        for c in image {
            assert!((c.rgb.x - 1.).abs() < 0.3, "{:?}", c.rgb);
        }
    }

    /// The image's mean radiance in each of `nx` × `ny` tiles.
    pub fn tiles(image: &[Color], w: usize, h: usize, nx: usize, ny: usize) -> Vec<Vector3<f64>> {
        let mut out = vec![Vector3::zeros(); nx * ny];
        for (i, c) in image.iter().enumerate() {
            let (x, y) = (i % w, i / w);
            out[(y * ny / h) * nx + x * nx / w] += c.rgb / ((w / nx) * (h / ny)) as f64;
        }
        out
    }

    /// What the review of the flat scene found missing from the tests: a two-sided plane light,
    /// a one-sided quad light under a mirroring transform, a sphere light small and far enough
    /// to trouble f32 (out of the camera's view: a camera ray that hit it would dominate its
    /// tile), and glass.
    pub fn hard_scene() -> Scene {
        SceneFile::from_string(r#"{
            "width": 16, "height": 16, "background": [0, 0, 0], "max_depth": 6, "path_termination": "russian_roulette",
            "camera": { "location": [0, 1.5, -5], "lookat": [0, 1, 0], "up": [0, 1, 0], "angle": 0.7 },
            "materials": {
                "F": { "type": "lambertian", "albedo": [0.6, 0.6, 0.6] },
                "G": { "type": "dielectric", "refractive_index": 1.5 },
                "SKY": { "type": "diffuse-light", "color": [0.2, 0.25, 0.3], "intensity": 1 },
                "QUAD": { "type": "diffuse-light", "color": [1, 0.8, 0.6], "intensity": 3 },
                "STAR": { "type": "diffuse-light", "color": [1, 1, 1], "intensity": 4e8 }
            },
            "objects": [
                { "type": "plane", "y": 0, "material": "F" },
                { "type": "plane", "y": 8, "material": "SKY" },
                { "type": "transform", "item": { "type": "quad", "points": [[-1, 3, -1], [-1, 3, 1], [1, 3, -1], [1, 3, 1]] },
                  "scale": [-1, 1, 1], "material": "QUAD" },
                { "type": "sphere", "location": [0, 0.6, 0], "radius": 0.6, "material": "G" },
                { "type": "sphere", "location": [-1.8, 0.5, 0.5], "radius": 0.5, "material": "F" },
                { "type": "sphere", "location": [-40, 7, -30], "radius": 0.01, "material": "STAR" }
            ]
        }"#.to_string())
    }

    #[test]
    fn test_agrees_with_the_path_tracer_on_hard_cases() {
        let s = hard_scene();
        let n = 256;
        let wavefront = mean_image(&s, n);
        let (w, h) = (s.image.width, s.image.height);
        let mut path = vec![Color::black(); w * h];
        for (index, p) in path.iter_mut().enumerate() {
            let (x, y) = (index % w, index / w);
            for k in 0..n {
                crate::geometry::seed_rand(9, (k * w * h + index) as u64);
                let (u, v) = (crate::geometry::rand(), crate::geometry::rand());
                let (ray, weight) = s.camera.get_ray_weighted(x as f64 / w as f64, y as f64 / h as f64, u / w as f64, v / h as f64).unwrap();
                *p = *p + crate::trace::trace(&ray, 0, &s).1 * (weight / n as f64);
            }
        }
        let (a, b) = (tiles(&wavefront, w, h, 2, 2), tiles(&path, w, h, 2, 2));
        for t in 0..4 {
            for ch in 0..3 {
                assert!((a[t][ch] - b[t][ch]).abs() < 0.05 * b[t][ch] + 1e-3, "tile {} channel {}: wavefront {} vs path {}", t, ch, a[t][ch], b[t][ch]);
            }
        }
    }

    /// The recursive tracer's mean image over `n` samples a pixel.
    pub fn path_image(s: &Scene, n: usize) -> Vec<Color> {
        path_image_seeded(s, n, 9)
    }

    /// `path_image`, its samples' numbers from `seed`'s streams.
    pub fn path_image_seeded(s: &Scene, n: usize, seed: u64) -> Vec<Color> {
        let (w, h) = (s.image.width, s.image.height);
        let mut path = vec![Color::black(); w * h];
        for (index, p) in path.iter_mut().enumerate() {
            let (x, y) = (index % w, index / w);
            for k in 0..n {
                crate::geometry::seed_rand(seed, (k * w * h + index) as u64);
                let (u, v) = (crate::geometry::rand(), crate::geometry::rand());
                // (A time and wavelengths for each sample, as `rendercontext` draws them.)
                if s.render.motion {
                    crate::motion::begin_sample(s.render.shutter.time(crate::geometry::rand()));
                }
                if s.render.spectral {
                    crate::spectrum::begin_sample(crate::spectrum::Wavelengths::sample_visible(crate::geometry::rand()));
                }
                let (ray, weight) = s.camera.get_ray_weighted(x as f64 / w as f64, y as f64 / h as f64, u / w as f64, v / h as f64).unwrap();
                let c = crate::trace::trace(&ray, 0, s).1;
                let c = match crate::spectrum::end_sample() {
                    Some(w) => w.to_srgb(&c),
                    None => c,
                };
                *p = *p + c * (weight / n as f64);
            }
        }
        path
    }

    /// Materials that aren't data (layered, rough glass, a texture) no longer stop a scene
    /// being flattened: they are host materials, shaded by the scene's own code, among
    /// materials the stages shade, under every kind of light (a sun, a point light, an area
    /// light, the sky), whose weights the two kinds of vertex must agree on.
    #[test]
    fn test_host_materials_agree_with_the_path_tracer() {
        let s = host_scene();
        let flat = FlatScene::build(&s).unwrap();
        assert_eq!(flat.hosts.len(), 3);
        let n = 256;
        let (_, _, stats) = Kernels::new(&s, &flat).unwrap().pass(0);
        assert!(stats.stage(Stage::Host).items > 0 && stats.stage(Stage::Shade).items > 0);
        let (w, h) = (s.image.width, s.image.height);
        let (a, b) = (tiles(&mean_image(&s, n), w, h, 3, 2), tiles(&path_image(&s, n), w, h, 3, 2));
        for t in 0..6 {
            for ch in 0..3 {
                assert!((a[t][ch] - b[t][ch]).abs() < 0.05 * b[t][ch] + 1e-3, "tile {} channel {}: wavefront {} vs path {}", t, ch, a[t][ch], b[t][ch]);
            }
        }
    }

    /// The procedural rock in the kernels (`pathtrace::MAT_ROCK`, by `shared::rock`), a floor
    /// and a wet sphere of it (its film reflecting) beside a diffuse one, under a sun, a point light and a sky: none of it
    /// the host's, and the picture the path tracer's (whose rock samples its lights by
    /// `functions::direct_lighting`, the kernels' as diffuse, so alike in expectation).
    #[test]
    fn test_rock_in_the_kernels_agrees_with_the_path_tracer() {
        let s = SceneFile::from_string(r#"{
            "width": 24, "height": 16, "background": [0.2, 0.25, 0.3], "max_depth": 6, "path_termination": "russian_roulette",
            "sun": { "direction": [-1, 2, -1], "intensity": 2 },
            "lights": [ { "location": [1, 2, -1], "intensity": 3 } ],
            "camera": { "location": [0, 1.5, -4], "lookat": [0, 0.4, 0], "up": [0, 1, 0], "angle": 0.6 },
            "materials": {
                "R": { "type": "rock", "preset": "sandstone", "scale": 0.3, "bump": 0.6, "seed": 4, "pits": 0.5, "fractal": 0.4 },
                "G": { "type": "rock", "preset": "granite", "scale": 0.5, "seed": 2, "lichen": 0.3, "wetness": 0.8 },
                "F": { "type": "lambertian", "albedo": [0.6, 0.6, 0.6] }
            },
            "objects": [
                { "type": "plane", "y": 0, "material": "R" },
                { "type": "sphere", "location": [-0.7, 0.45, 0], "radius": 0.45, "material": "G" },
                { "type": "sphere", "location": [0.7, 0.4, 0.2], "radius": 0.4, "material": "F" }
            ]
        }"#.to_string());
        let flat = FlatScene::build(&s).unwrap();
        assert!(flat.hosts.is_empty() && flat.materials.iter().filter(|m| matches!(m, FlatMaterial::Rock { .. })).count() == 2);
        let n = 256;
        let (w, h) = (s.image.width, s.image.height);
        let (a, b) = (tiles(&mean_image(&s, n), w, h, 3, 2), tiles(&path_image(&s, n), w, h, 3, 2));
        for t in 0..6 {
            for ch in 0..3 {
                assert!((a[t][ch] - b[t][ch]).abs() < 0.05 * b[t][ch] + 1e-3, "tile {} channel {}: wavefront {} vs path {}", t, ch, a[t][ch], b[t][ch]);
            }
        }
    }

    /// A wet rock's film in the kernels (`pathtrace::MAT_ROCK`): a floor of wet basalt seen at a
    /// glance, where its film reflects most of a bright sky and the dark stone little, gives
    /// the path tracer's picture; without the film it would be dark.
    #[test]
    fn test_a_wet_rocks_film_in_the_kernels_agrees_with_the_path_tracer() {
        let s = SceneFile::from_string(r#"{
            "width": 24, "height": 16, "background": [0.9, 0.95, 1.0], "max_depth": 6, "path_termination": "russian_roulette",
            "camera": { "location": [0, 0.15, -4], "lookat": [0, 0, 4], "up": [0, 1, 0], "angle": 0.5 },
            "materials": { "B": { "type": "rock", "preset": "basalt", "scale": 0.3, "seed": 6, "wetness": 1 } },
            "objects": [ { "type": "plane", "y": 0, "material": "B" } ]
        }"#.to_string());
        let flat = FlatScene::build(&s).unwrap();
        assert!(flat.hosts.is_empty(), "a wet rock is the kernels'");
        let n = 256;
        let (w, h) = (s.image.width, s.image.height);
        let (a, b) = (tiles(&mean_image(&s, n), w, h, 3, 2), tiles(&path_image(&s, n), w, h, 3, 2));
        // (The floor is the lower tiles, the first three; their light most of it the film's.)
        for t in 0..6 {
            for ch in 0..3 {
                assert!((a[t][ch] - b[t][ch]).abs() < 0.05 * b[t][ch] + 1e-3, "tile {} channel {}: wavefront {} vs path {}", t, ch, a[t][ch], b[t][ch]);
            }
        }
    }

    /// Media beside vertices the host shades (a layered floor, a superellipsoid of its own code): the
    /// host's shadow rays cross the medium by the scene's own code with the path's state
    /// there (`kernels::host::volume_state`: truncated once the path has left a vertex, and as
    /// its last scattering in the medium left it), so the picture is the path tracer's, with
    /// delta-M truncation alone, with the similarity relations and with the Oz approximation.
    #[test]
    fn test_media_beside_host_vertices_agree_with_the_path_tracer() {
        for density in [r#""density": 1.5"#, r#""density": 6, "similarity_after": 2"#, r#""density": 6, "oz": true"#] {
            let s = SceneFile::from_string(format!(r#"{{
                "width": 24, "height": 16, "background": [0.2, 0.25, 0.3], "max_depth": 24, "path_termination": "russian_roulette",
                "sun": {{ "direction": [-1, 2, -1], "intensity": 2 }},
                "lights": [ {{ "location": [1, 3, -1], "intensity": 4 }} ],
                "camera": {{ "location": [0, 1.5, -5], "lookat": [0, 0.6, 0], "up": [0, 1, 0], "angle": 0.6 }},
                "materials": {{
                    "F": {{ "type": "coated_diffuse", "albedo": [0.6, 0.6, 0.6], "roughness": 0.3 }},
                    "M": {{ "type": "lambertian", "albedo": [0.7, 0.5, 0.3] }},
                    "E": {{ "type": "diffuse-light", "color": [1, 0.9, 0.8], "intensity": 8 }}
                }},
                "objects": [
                    {{ "type": "quad", "points": [[-6, 0, -6], [-6, 0, 6], [6, 0, -6], [6, 0, 6]], "material": "F" }},
                    {{ "type": "transform", "item": {{ "type": "superellipsoid", "e": 0.5, "n": 0.5 }}, "scale": [0.6, 0.25, 0.6], "translate": [1.5, 0.3, 0], "material": "M" }},
                    {{ "type": "sphere", "location": [-0.3, 1.6, -0.2], "radius": 0.25, "material": "M" }},
                    {{ "type": "quad", "points": [[-0.5, 2.5, 0.5], [0.5, 2.5, 0.5], [-0.5, 2.5, 1.5], [0.5, 2.5, 1.5]], "material": "E" }},
                    {{ "type": "volume", "min": [-1.2, 0.2, -0.8], "max": [0.8, 1.3, 0.8], {density}, "albedo": [0.9, 0.8, 0.7], "g": 0.8 }}
                ]
            }}"#, density = density));
            let flat = FlatScene::build(&s).unwrap();
            assert!(flat.media.len() == 1 && !flat.hosts.is_empty() && !flat.shapes.is_empty());
            let n = 512;
            let (_, _, stats) = Kernels::new(&s, &flat).unwrap().pass(0);
            assert!(stats.stage(Stage::Host).items > 0);
            let (w, h) = (s.image.width, s.image.height);
            let (a, b) = (tiles(&mean_image(&s, n), w, h, 3, 2), tiles(&path_image(&s, n), w, h, 3, 2));
            for t in 0..6 {
                for ch in 0..3 {
                    assert!((a[t][ch] - b[t][ch]).abs() < 0.05 * b[t][ch] + 1e-3, "{}: tile {} channel {}: wavefront {} vs path {}", density, t, ch, a[t][ch], b[t][ch]);
                }
            }
        }
    }

    /// Media the kernels have no code for (filling a shape, sunlight diffused through them,
    /// raindrops' bows, chromatic, glowing) are walked by their own code as shapes the host intersects, their
    /// collisions vertices the host shades: the picture is the path tracer's, tile by tile,
    /// beside a medium the kernels do walk, a surface the host shades and one they shade.
    #[test]
    fn test_media_the_host_walks_agree_with_the_path_tracer() {
        for medium in [
            r#""shape": { "type": "sphere", "location": [-0.2, 0.8, 0], "radius": 0.7 }, "density": 3, "albedo": [0.9, 0.8, 0.7]"#,
            r#""min": [-1.2, 0.2, -0.8], "max": [0.8, 1.3, 0.8], "density": 4, "diffusion": true, "albedo": [0.9, 0.8, 0.7]"#,
            r#""min": [-1.2, 0.2, -0.8], "max": [0.8, 1.3, 0.8], "density": 1.5, "rainbow": true, "albedo": [0.9, 0.8, 0.7]"#,
            // Chromatic: the path's ratios kept by the host, their weight in its throughput.
            r#""min": [-1.2, 0.2, -0.8], "max": [0.8, 1.3, 0.8], "sigma_a": [0.2, 0.8, 2], "sigma_s": [1.5, 1.5, 1.5]"#,
            // Glowing: its light gathered at its collisions, the host's vertices.
            r#""min": [-1.2, 0.2, -0.8], "max": [0.8, 1.3, 0.8], "density": 2, "albedo": [0.5, 0.5, 0.5], "emission": [1, 0.4, 0.1]"#,
        ] {
            let s = SceneFile::from_string(format!(r#"{{
                "width": 24, "height": 16, "background": [0.2, 0.25, 0.3], "max_depth": 24, "path_termination": "russian_roulette",
                "sun": {{ "direction": [-1, 2, -1], "intensity": 2 }},
                "camera": {{ "location": [0, 1.5, -5], "lookat": [0, 0.6, 0], "up": [0, 1, 0], "angle": 0.6 }},
                "materials": {{
                    "F": {{ "type": "lambertian", "albedo": [0.6, 0.6, 0.6] }},
                    "M": {{ "type": "lambertian", "albedo": [0.7, 0.5, 0.3] }}
                }},
                "objects": [
                    {{ "type": "quad", "points": [[-6, 0, -6], [-6, 0, 6], [6, 0, -6], [6, 0, 6]], "material": "F" }},
                    {{ "type": "torus", "location": [1.5, 0.3, 0], "major": 0.5, "minor": 0.2, "material": "M" }},
                    {{ "type": "volume", "min": [0.9, 0.1, -1], "max": [2.2, 1.2, 1], "density": 1, "albedo": [0.9, 0.9, 0.9], "g": 0.5 }},
                    {{ "type": "volume", {medium}, "g": 0.8 }}
                ]
            }}"#, medium = medium));
            let flat = FlatScene::build(&s).unwrap();
            assert_eq!(flat.media.len(), 1, "{}", medium);
            assert!(flat.shapes.iter().any(|(o, _)| o.geometry.is_stochastic()), "{}", medium);
            let (_, _, stats) = Kernels::new(&s, &flat).unwrap().pass(0);
            assert!(stats.stage(Stage::Host).items > 0);
            let n = 512;
            let (w, h) = (s.image.width, s.image.height);
            let (a, b) = (tiles(&mean_image(&s, n), w, h, 3, 2), tiles(&path_image(&s, n), w, h, 3, 2));
            for t in 0..6 {
                for ch in 0..3 {
                    assert!((a[t][ch] - b[t][ch]).abs() < 0.05 * b[t][ch] + 1e-3, "{}: tile {} channel {}: wavefront {} vs path {}", medium, t, ch, a[t][ch], b[t][ch]);
                }
            }
        }
    }

    /// Lights that aren't primitives (a sphere stretched by a transform, a star-shaped prism)
    /// are triangles the stages sample by area (`Geometry::tessellate`, `Prism::flatten`): the
    /// picture is the path tracer's, tile by tile.
    #[test]
    fn test_lights_tessellated_agree_with_the_path_tracer() {
        let s = SceneFile::from_string(r#"{
            "width": 24, "height": 16, "background": [0, 0, 0], "max_depth": 6,
            "camera": { "location": [0, 1.5, -5], "lookat": [0, 0.6, 0], "up": [0, 1, 0], "angle": 0.6 },
            "materials": {
                "F": { "type": "lambertian", "albedo": [0.6, 0.6, 0.6] },
                "E": { "type": "diffuse-light", "color": [1, 0.8, 0.5], "intensity": 6 },
                "S": { "type": "diffuse-light", "color": [0.5, 0.7, 1], "intensity": 3 }
            },
            "objects": [
                { "type": "quad", "points": [[-6, 0, -6], [-6, 0, 6], [6, 0, -6], [6, 0, 6]], "material": "F" },
                { "type": "transform", "item": { "type": "sphere", "location": [0, 0, 0], "radius": 1 }, "scale": [0.2, 0.5, 0.2], "translate": [-0.8, 1.2, 0], "material": "E" },
                { "type": "transform", "item": { "type": "prism", "height1": 0, "height2": 0.1,
                    "points": [[0.6, 0], [0.18, 0.13], [0.19, 0.57], [-0.07, 0.22], [-0.49, 0.35], [-0.22, 0], [-0.49, -0.35], [-0.07, -0.22], [0.19, -0.57], [0.18, -0.13], [0.6, 0]] },
                  "rotate": { "pitch": 90 }, "translate": [0.9, 1.0, 0.5], "material": "S" }
            ]
        }"#.to_string());
        let flat = FlatScene::build(&s).unwrap();
        assert!(flat.shapes.is_empty() && flat.emitters.len() > 100);
        let n = 4096;
        let (w, h) = (s.image.width, s.image.height);
        let (a, b) = (tiles(&mean_image(&s, n), w, h, 3, 2), tiles(&path_image(&s, n), w, h, 3, 2));
        for t in 0..6 {
            for ch in 0..3 {
                assert!((a[t][ch] - b[t][ch]).abs() < 0.05 * b[t][ch] + 1e-3, "tile {} channel {}: wavefront {} vs path {}", t, ch, a[t][ch], b[t][ch]);
            }
        }
    }

    /// A glowing medium (`volume::light`) lights the floor under it as its collisions alone
    /// do, more smoothly: the wavefront, the path tracer and the medium unsampled agree, tile
    /// by tile, the glow seen and the floor it lights.
    #[test]
    fn test_a_glowing_medium_lights_as_its_collisions_do() {
        let scene = |light: bool| SceneFile::from_string(format!(r#"{{
            "width": 24, "height": 16, "background": [0, 0, 0], "max_depth": 4,
            "camera": {{ "location": [0, 1.4, -2.5], "lookat": [0, 0.3, 0], "up": [0, 1, 0], "angle": 0.9 }},
            "materials": {{ "F": {{ "type": "lambertian", "albedo": [0.6, 0.6, 0.6] }} }},
            "objects": [
                {{ "type": "plane", "y": 0, "material": "F" }},
                {{ "type": "volume", "min": [-0.3, 0.4, -0.3], "max": [0.3, 1.0, 0.3], "density": 2, "albedo": [0.3, 0.3, 0.3],
                   "noise": {{ "scale": 4, "threshold": 0.3, "octaves": 2 }},
                   "emission": {{ "color": [1, 0.6, 0.3], "scale": 3 }}, "light": {light} }}
            ]
        }}"#).to_string());
        let (lit, unlit) = (scene(true), scene(false));
        assert_eq!(lit.area_lights.len(), 1, "the medium is a light");
        assert!(unlit.area_lights.is_empty());
        let (w, h) = (lit.image.width, lit.image.height);
        let a = tiles(&mean_image(&lit, 1024), w, h, 3, 2);
        let b = tiles(&path_image(&lit, 1024), w, h, 3, 2);
        let c = tiles(&mean_image(&unlit, 4096), w, h, 3, 2);
        for t in 0..6 {
            for ch in 0..3 {
                assert!((a[t][ch] - b[t][ch]).abs() < 0.05 * b[t][ch] + 2e-3, "tile {} channel {}: wavefront {} vs path {}", t, ch, a[t][ch], b[t][ch]);
                assert!((a[t][ch] - c[t][ch]).abs() < 0.05 * c[t][ch] + 2e-3, "tile {} channel {}: sampled {} vs collisions {}", t, ch, a[t][ch], c[t][ch]);
            }
        }
    }

    /// A glowing medium's light is found among the emitters (`FlatScene::volume_light`) after
    /// the primitives have been given up for the kernels' packed copy (`share_prims`, as the
    /// command line does), counting them as before.
    #[test]
    fn test_a_volume_light_is_found_with_the_primitives_shared() {
        let s = SceneFile::from_string(r#"{
            "width": 8, "height": 8, "background": [0, 0, 0],
            "camera": { "location": [0, 1.4, -2.5], "lookat": [0, 0.3, 0], "up": [0, 1, 0], "angle": 0.9 },
            "materials": { "F": { "type": "lambertian", "albedo": [0.6, 0.6, 0.6] } },
            "objects": [
                { "type": "plane", "y": 0, "material": "F" },
                { "type": "box", "min": [0.5, 0, 0.5], "max": [0.9, 0.4, 0.9], "material": "F" },
                { "type": "volume", "min": [-0.3, 0.4, -0.3], "max": [0.3, 1.0, 0.3], "density": 2, "albedo": [0.3, 0.3, 0.3],
                  "emission": { "color": [1, 0.6, 0.3], "scale": 3 } }
            ]
        }"#.to_string());
        let id = s.area_lights.iter().find_map(|l| l.geometry.volume_light()).expect("the medium is a light").id;
        let mut flat = FlatScene::build(&s).unwrap();
        let before = flat.volume_light(id);
        assert!(before.is_some());
        let buffers = Buffers::build(&s, &flat).unwrap();
        flat.share_prims(buffers.prims.clone(), buffers.origin);
        assert!(flat.prims.is_empty());
        assert_eq!(flat.volume_light(id), before);
    }

    /// A textured light (a checkerboard quad), which the host shades: the stages sample it by
    /// area as any light, asking the host for its light where they sample
    /// (`HostShapes::emitted`), and a path that hits it counts it against that
    /// (`FlatScene::light_pdf`), so the picture is the path tracer's, tile by tile, the light
    /// seen and the floor it lights.
    #[test]
    fn test_textured_lights_agree_with_the_path_tracer() {
        let s = SceneFile::from_string(r#"{
            "width": 24, "height": 16, "background": [0, 0, 0], "max_depth": 4,
            "camera": { "location": [0, 1.2, -3], "lookat": [0, 0.5, 0], "up": [0, 1, 0], "angle": 0.8 },
            "materials": {
                "F": { "type": "lambertian", "albedo": [0.6, 0.6, 0.6] },
                "L": { "type": "diffuse-light", "color": [1, 0.9, 0.7], "intensity": 2,
                       "texture": { "texture": "demo/textures/checker.png", "scale": 0.25 } }
            },
            "objects": [
                { "type": "plane", "y": 0, "material": "F" },
                { "type": "quad", "points": [[-1, 0.2, 1], [1, 0.2, 1], [-1, 1.4, 1.3], [1, 1.4, 1.3]], "material": "L" }
            ]
        }"#.to_string());
        let flat = FlatScene::build(&s).unwrap();
        assert!(flat.host_emitters == 1 && !flat.emitters.is_empty(), "the light is sampled");
        let n = 1024;
        let (w, h) = (s.image.width, s.image.height);
        let (a, b) = (tiles(&mean_image(&s, n), w, h, 3, 2), tiles(&path_image(&s, n), w, h, 3, 2));
        for t in 0..6 {
            for ch in 0..3 {
                assert!((a[t][ch] - b[t][ch]).abs() < 0.04 * b[t][ch] + 1e-3, "tile {} channel {}: wavefront {} vs path {}", t, ch, a[t][ch], b[t][ch]);
            }
        }
    }

    /// Motion blur: what moves is the host's (a moving transform doesn't flatten), the camera
    /// too, each sample at its own time (`kernels::sample_time`), which the host sets for all it
    /// does for the sample's path; so the picture is the path tracer's, tile by tile.
    #[test]
    fn test_motion_blur_agrees_with_the_path_tracer() {
        let s = SceneFile::from_string(r#"{
            "width": 24, "height": 16, "background": [0.3, 0.35, 0.4], "max_depth": 4, "shutter": [0, 1],
            "sun": { "direction": [-1, 2, -1], "intensity": 2 },
            "camera": { "location": [0, 1.2, -4], "lookat": [0, 0.5, 0], "up": [0, 1, 0], "angle": 0.7,
                        "motion": { "location": [0.3, 1.2, -4] } },
            "materials": {
                "F": { "type": "lambertian", "albedo": [0.6, 0.6, 0.6] },
                "R": { "type": "lambertian", "albedo": [0.8, 0.2, 0.1] }
            },
            "objects": [
                { "type": "plane", "y": 0, "material": "F" },
                { "type": "transform", "item": { "type": "sphere", "location": [0, 0, 0], "radius": 0.4 },
                  "translate": [-1, 0.4, 0], "motion": { "translate": [1, 0.6, 0] }, "material": "R" }
            ]
        }"#.to_string());
        assert!(s.render.motion);
        let flat = FlatScene::build(&s).unwrap();
        assert_eq!(flat.shapes.len(), 1, "the moving sphere is the host's");
        let n = 512;
        let (w, h) = (s.image.width, s.image.height);
        let (a, b) = (tiles(&mean_image(&s, n), w, h, 3, 2), tiles(&path_image(&s, n), w, h, 3, 2));
        for t in 0..6 {
            for ch in 0..3 {
                assert!((a[t][ch] - b[t][ch]).abs() < 0.03 * b[t][ch] + 1e-3, "tile {} channel {}: wavefront {} vs path {}", t, ch, a[t][ch], b[t][ch]);
            }
        }
    }

    /// Lights that aren't primitives but sample themselves (a torus, a disc) are shapes the host
    /// intersects, which the stages choose among their lights and ask the host to sample
    /// (`HostShapes::sample_light`); a path that hits one counts it by that density
    /// (`FlatScene::light_pdf`): the picture is the path tracer's, tile by tile.
    #[test]
    fn test_lights_the_host_samples_agree_with_the_path_tracer() {
        let s = SceneFile::from_string(r#"{
            "width": 24, "height": 16, "background": [0, 0, 0], "max_depth": 4,
            "camera": { "location": [0, 1.5, -4], "lookat": [0, 0.5, 0], "up": [0, 1, 0], "angle": 0.7 },
            "materials": {
                "F": { "type": "lambertian", "albedo": [0.6, 0.6, 0.6] },
                "E": { "type": "diffuse-light", "color": [1, 0.8, 0.5], "intensity": 3 },
                "D": { "type": "diffuse-light", "color": [0.4, 0.6, 1], "intensity": 4 }
            },
            "objects": [
                { "type": "plane", "y": 0, "material": "F" },
                { "type": "transform", "item": { "type": "torus", "major": 0.4, "minor": 0.08 }, "translate": [-0.7, 0.6, 0], "material": "E" },
                { "type": "disc", "center": [0.8, 0.9, 0.3], "normal": [-0.3, -1, 0], "radius": 0.35, "material": "D" }
            ]
        }"#.to_string());
        let flat = FlatScene::build(&s).unwrap();
        assert_eq!((flat.shapes.len(), flat.emitters.len(), flat.host_emitters), (2, 2, 2), "both lights the host's");
        let n = 1024;
        let (w, h) = (s.image.width, s.image.height);
        let (a, b) = (tiles(&mean_image(&s, n), w, h, 3, 2), tiles(&path_image(&s, n), w, h, 3, 2));
        for t in 0..6 {
            for ch in 0..3 {
                assert!((a[t][ch] - b[t][ch]).abs() < 0.04 * b[t][ch] + 1e-3, "tile {} channel {}: wavefront {} vs path {}", t, ch, a[t][ch], b[t][ch]);
            }
        }
    }

    /// A transparent sea (light passes it, to what is under it) is the host's shape, and its
    /// water the host's material: the kernels' water reads their sea's tables, which a sea of
    /// the host's doesn't have (a landscape's crashed). The picture is the path tracer's.
    #[test]
    fn test_a_transparent_sea_agrees_with_the_path_tracer() {
        let s = SceneFile::from_string(r#"{
            "width": 24, "height": 16, "max_depth": 6, "background": [0.4, 0.5, 0.7],
            "sun": { "direction": [-0.4, 1, 0.6], "intensity": 3 },
            "camera": { "location": [0, 2, -6], "lookat": [0, -0.5, 0], "up": [0, 1, 0], "angle": 0.7 },
            "materials": { "R": { "type": "lambertian", "albedo": [0.8, 0.6, 0.2] } },
            "objects": [
                { "type": "ocean", "wind": [3, 1], "planet_radius": 0, "transparent": true, "absorption": [0.6, 0.2, 0.1],
                  "choppiness": 0, "whitecaps": 0, "detail_center": [0, 0], "detail_distance": 30 },
                { "type": "sphere", "location": [0, -0.8, 0], "radius": 0.6, "material": "R" }
            ]
        }"#.to_string());
        let flat = FlatScene::build(&s).unwrap();
        let buffers = crate::kernels::Buffers::build(&s, &flat).unwrap();
        assert!(!buffers.host_shapes.is_empty(), "the sea is the host's");
        let n = 256;
        let (w, h) = (s.image.width, s.image.height);
        let (a, b) = (tiles(&mean_image(&s, n), w, h, 3, 2), tiles(&path_image(&s, n), w, h, 3, 2));
        for t in 0..6 {
            for ch in 0..3 {
                assert!((a[t][ch] - b[t][ch]).abs() < 0.05 * b[t][ch] + 1e-3, "tile {} channel {}: wavefront {} vs path {}", t, ch, a[t][ch], b[t][ch]);
            }
        }
    }

    /// Spectral rendering, and media sampled equi-angularly, are the host's throughout
    /// (`FlatScene::all_host`, `Kernels::batch_host`): the kernels find the hits, the host does
    /// the rest as the path tracer does, so the picture is the path tracer's, tile by tile: under
    /// a sky with its sun, a dispersive glass sphere, a lamp and a bulb in fog.
    #[test]
    fn test_the_host_throughout_agrees_with_the_path_tracer() {
        for extra in [r#""spectral": false"#, r#""spectral": true"#] {
            let s = SceneFile::from_string(format!(r#"{{
                "width": 24, "height": 16, "max_depth": 8, "path_termination": "russian_roulette", {extra},
                "camera": {{ "location": [0, 1.2, -4], "lookat": [0, 0.6, 0], "up": [0, 1, 0], "angle": 0.7 }},
                "lights": [ {{ "location": [0.8, 1.4, -0.5], "intensity": 3, "color": [1, 0.8, 0.6] }} ],
                "materials": {{
                    "F": {{ "type": "lambertian", "albedo": [0.6, 0.5, 0.4] }},
                    "G": {{ "type": "dielectric", "refractive_index": "SF11" }},
                    "E": {{ "type": "diffuse-light", "color": [0.4, 0.7, 1], "intensity": 4 }}
                }},
                "objects": [
                    {{ "type": "skysphere", "sun_direction": [0.5, 0.6, -0.6] }},
                    {{ "type": "plane", "y": 0, "material": "F" }},
                    {{ "type": "sphere", "location": [-0.5, 0.5, 0.3], "radius": 0.5, "material": "G" }},
                    {{ "type": "sphere", "location": [1, 1.2, 1], "radius": 0.2, "material": "E" }},
                    {{ "type": "volume", "min": [-3, 0, -2], "max": [3, 2.5, 3], "density": 0.15, "albedo": [0.9, 0.9, 0.9], "g": 0.3, "equiangular": true }}
                ]
            }}"#, extra = extra));
            let flat = FlatScene::build(&s).unwrap();
            assert!(flat.all_host && flat.emitters.is_empty());
            let n = 1024;
            let (w, h) = (s.image.width, s.image.height);
            let (a, b) = (tiles(&mean_image(&s, n), w, h, 3, 2), tiles(&path_image(&s, n), w, h, 3, 2));
            for t in 0..6 {
                for ch in 0..3 {
                    assert!((a[t][ch] - b[t][ch]).abs() < 0.05 * b[t][ch] + 1e-3, "{}: tile {} channel {}: wavefront {} vs path {}", extra, t, ch, a[t][ch], b[t][ch]);
                }
            }
        }
    }

    /// A crop (`ImageOpts::crop`): each of its pixels is the whole frame's, sample for sample,
    /// its rays and numbers the frame's pixel's (`kernels::frame_pixel`), also where the host
    /// shades throughout (spectral).
    #[test]
    fn test_a_crop_is_the_frames_pixels() {
        for spectral in [false, true] {
            let scene = || SceneFile::from_string(format!(r#"{{
                "width": 12, "height": 8, "max_depth": 4, "background": [0.3, 0.4, 0.6], "spectral": {spectral},
                "sun": {{ "direction": [-1, 2, -1], "intensity": 2 }},
                "camera": {{ "location": [0, 1.5, -4], "lookat": [0, 0.5, 0], "up": [0, 1, 0], "angle": 0.7 }},
                "materials": {{ "F": {{ "type": "lambertian", "albedo": [0.6, 0.5, 0.4] }} }},
                "objects": [
                    {{ "type": "plane", "y": 0, "material": "F" }},
                    {{ "type": "torus", "location": [0, 0.4, 0], "major": 0.6, "minor": 0.25, "material": "F" }}
                ]
            }}"#, spectral = spectral));
            let whole = scene();
            let mut cropped = scene();
            cropped.image.crop(3, 1, 5, 4).unwrap();
            let render = |s: &Scene| {
                let flat = FlatScene::build(s).unwrap();
                let kernels = Kernels::new(s, &flat).unwrap();
                let n = s.image.width * s.image.height;
                kernels.samples(&(0..n).collect::<Vec<_>>(), &vec![0; n], &vec![4; n]).sums
            };
            let (a, b) = (render(&whole), render(&cropped));
            for y in 0..4 {
                for x in 0..5 {
                    // (The crop's rows from the top, the renderer's from the bottom.)
                    let (fx, fy, _) = cropped.image.in_frame(x, y);
                    assert_eq!(b[y * 5 + x].rgb, a[fy * 12 + fx].rgb, "spectral {}: pixel ({}, {})", spectral, x, y);
                }
            }
        }
    }

    /// Combined shapes whose parts have materials of their own: a transformed box in its own
    /// material, flattened with each primitive's part (`Geometry::flatten_tagged`,
    /// `FlatScene::prim_part`), and a union of spheres in two materials, a shape the host
    /// intersects and shades by the part it hits; one of each part's materials the kernels',
    /// the other the host's. The picture is the path tracer's, tile by tile.
    #[test]
    fn test_parts_in_materials_of_their_own_agree_with_the_path_tracer() {
        let s = SceneFile::from_string(r#"{
            "width": 24, "height": 16, "max_depth": 4, "background": [0.4, 0.5, 0.7],
            "sun": { "direction": [-1, 2, -1], "intensity": 2 },
            "camera": { "location": [0, 1.4, -4], "lookat": [0, 0.5, 0], "up": [0, 1, 0], "angle": 0.7 },
            "materials": {
                "F": { "type": "lambertian", "albedo": [0.6, 0.6, 0.6] },
                "R": { "type": "lambertian", "albedo": [0.8, 0.2, 0.1] },
                "C": { "type": "checker", "colors": [[0.9, 0.9, 0.2], [0.1, 0.2, 0.8]], "scale": [6, 6] }
            },
            "objects": [
                { "type": "plane", "y": 0, "material": "F" },
                { "type": "transform", "item": { "type": "box", "min": [-0.4, 0, -0.4], "max": [0.4, 0.6, 0.4], "material": "C" },
                  "rotate": { "yaw": 30 }, "translate": [-0.8, 0, 0.3] },
                { "type": "union", "items": [
                    { "type": "sphere", "location": [0.8, 0.45, 0], "radius": 0.45, "material": "R" },
                    { "type": "sphere", "location": [1.2, 0.75, 0.2], "radius": 0.3, "material": "C" }
                ] }
            ]
        }"#.to_string());
        let flat = FlatScene::build(&s).unwrap();
        assert!(!flat.prim_part.is_empty(), "the box flattened by part");
        assert_eq!(flat.shapes.len(), 1, "the union is the host's");
        let n = 512;
        let (w, h) = (s.image.width, s.image.height);
        let (a, b) = (tiles(&mean_image(&s, n), w, h, 3, 2), tiles(&path_image(&s, n), w, h, 3, 2));
        for t in 0..6 {
            for ch in 0..3 {
                assert!((a[t][ch] - b[t][ch]).abs() < 0.03 * b[t][ch] + 1e-3, "tile {} channel {}: wavefront {} vs path {}", t, ch, a[t][ch], b[t][ch]);
            }
        }
    }

    /// The host's vertices on triangles read from the kernels' packed buffer
    /// (`FlatScene::share_prims`: single precision about the camera) render the picture they
    /// did from the f64 primitives, far from the world's origin: a host-shaded box and a
    /// terrain, lit by an area light whose density the host weighs (`light_pdf`).
    #[test]
    fn test_shared_primitives_render_the_same_picture() {
        let s = SceneFile::from_string(r#"{
            "width": 24, "height": 16, "max_depth": 4, "background": [0.1, 0.12, 0.15],
            "camera": { "location": [3000, 1.4, -4], "lookat": [3000, 0.5, 0], "up": [0, 1, 0], "angle": 0.7 },
            "materials": {
                "F": { "type": "lambertian", "albedo": [0.6, 0.6, 0.6] },
                "L": { "type": "diffuse-light", "color": [1, 0.9, 0.8], "intensity": 8 },
                "C": { "type": "checker", "colors": [[0.9, 0.9, 0.2], [0.1, 0.2, 0.8]], "scale": [6, 6] }
            },
            "objects": [
                { "type": "terrain", "material": "C",
                  "heightmap": { "type": "noise", "min": [2996, -4], "max": [3004, 4], "cell_size": 0.25, "amplitude": 0.3, "scale": 3, "seed": 3 } },
                { "type": "box", "min": [2999.4, 0, -0.4], "max": [3000.2, 0.9, 0.4], "material": "C" },
                { "type": "quad", "points": [[2998.5, 2.5, -1], [3000.5, 2.5, -1], [2998.5, 2.5, 1], [3000.5, 2.5, 1]], "material": "L" },
                { "type": "sphere", "location": [3001, 0.6, 0.2], "radius": 0.3, "material": "F" }
            ]
        }"#.to_string());
        let n = 64;
        let image = |share: bool| {
            let mut flat = FlatScene::build(&s).unwrap();
            let buffers = Buffers::build(&s, &flat).unwrap();
            if share {
                flat.share_prims(buffers.prims.clone(), buffers.origin);
                assert!(flat.prims.is_empty());
            }
            let kernels = Kernels::with(&s, &flat, buffers);
            let mut sum = vec![Color::black(); s.image.width * s.image.height];
            for k in 0..n {
                for (a, b) in sum.iter_mut().zip(kernels.pass(k).0) {
                    *a = *a + b;
                }
            }
            sum
        };
        let (own, shared) = (image(false), image(true));
        let total = |i: &[Color]| i.iter().map(|c| c.rgb.sum()).sum::<f64>();
        let differs = own.iter().zip(&shared).map(|(a, b)| (a.rgb - b.rgb).abs().sum()).sum::<f64>();
        assert!(total(&own) > 0. && differs <= 1e-3 * total(&own), "{} of {} differs", differs, total(&own));
    }

    /// Instances (`FlatScene::instances`): a scatter's copies of a few boulders are kept as
    /// each boulder once and each copy an instance of it, which the kernels' traversal goes
    /// into (`pathtrace::PRIM_INSTANCE`); the picture is the path tracer's, tile by tile, with
    /// the boulders' material the kernels' and the host's.
    #[test]
    fn test_instances_agree_with_the_path_tracer() {
        for material in [r#""material": "B""#, r#""material": "C""#] {
            let s = SceneFile::from_string(format!(r#"{{
                "width": 24, "height": 16, "max_depth": 4, "background": [0.4, 0.5, 0.7],
                "sun": {{ "direction": [-1, 2, -1], "intensity": 2 }},
                "camera": {{ "location": [0, 2.5, -7], "lookat": [0, 0, 0], "up": [0, 1, 0], "angle": 0.8 }},
                "materials": {{
                    "F": {{ "type": "lambertian", "albedo": [0.6, 0.6, 0.6] }},
                    "B": {{ "type": "lambertian", "albedo": [0.7, 0.4, 0.3] }},
                    "C": {{ "type": "checker", "colors": [[0.9, 0.9, 0.2], [0.1, 0.2, 0.8]], "scale": [8, 8] }}
                }},
                "objects": [
                    {{ "type": "plane", "y": 0, "material": "F" }},
                    {{ "type": "scatter", "seed": 4, "area": {{"min": [-5, -4], "max": [5, 6]}}, "spacing": 1.2,
                      "items": [ {{ "boulder": {{ "angularity": 0.6, "detail": 2 }}, "variants": 2, "size": [0.3, 0.7], {material} }} ] }}
                ]
            }}"#, material = material));
            let flat = FlatScene::build(&s).unwrap();
            assert!(flat.prototypes.len() == 2 && flat.instances.len() > 10, "{} prototypes, {} instances", flat.prototypes.len(), flat.instances.len());
            let n = 256;
            let (w, h) = (s.image.width, s.image.height);
            let (a, b) = (tiles(&mean_image(&s, n), w, h, 3, 2), tiles(&path_image(&s, n), w, h, 3, 2));
            for t in 0..6 {
                for ch in 0..3 {
                    assert!((a[t][ch] - b[t][ch]).abs() < 0.03 * b[t][ch] + 1e-3, "{}: tile {} channel {}: wavefront {} vs path {}", material, t, ch, a[t][ch], b[t][ch]);
                }
            }
        }
    }

    /// A forest's trees (`forest::Stand`) at full detail are instances of their models, their
    /// bark and leaves shaded by the kernels, each triangle its part's material: the picture is
    /// the path tracer's, tile by tile.
    #[test]
    fn test_a_forests_trees_as_instances_agree_with_the_path_tracer() {
        let s = SceneFile::from_string(r#"{
            "width": 24, "height": 16, "max_depth": 4, "background": [0.4, 0.5, 0.7],
            "sun": { "direction": [-1, 2, -1], "intensity": 2 },
            "camera": { "location": [0, 3, -12], "lookat": [0, 1, 0], "up": [0, 1, 0], "angle": 0.8 },
            "materials": { "F": { "type": "lambertian", "albedo": [0.5, 0.5, 0.4] },
                           "B": { "type": "lambertian", "albedo": [0.3, 0.2, 0.1] },
                           "L": { "type": "leaf", "reflectance": [0.1, 0.3, 0.05], "transmittance": [0.1, 0.2, 0.05] } },
            "geometries": { "ground": { "type": "plane", "y": 0 } },
            "objects": [ { "type": "plane", "y": 0, "material": "F" },
                { "type": "forest", "seed": 1, "surface": "ground", "spacing": 2.5, "variants": 2, "lod": false,
                "area": { "min": [-8, -4], "max": [8, 8] },
                "species": [ { "species": "shrub", "bark": "B", "leaves": "L", "params": { "leaves": 6 } } ] } ]
        }"#.to_string());
        let flat = FlatScene::build(&s).unwrap();
        assert!(!flat.prototypes.is_empty() && flat.instances.len() > flat.prototypes.len(), "{} prototypes, {} instances, {} shapes", flat.prototypes.len(), flat.instances.len(), flat.shapes.len());
        // Its bark and leaves the kernels' own (`MaterialModel::face_parts`): no host's.
        assert!(flat.hosts.is_empty() && flat.materials.iter().any(|m| matches!(m, FlatMaterial::Leaf { .. })), "{} host materials", flat.hosts.len());
        let n = 256;
        let (w, h) = (s.image.width, s.image.height);
        let (a, b) = (tiles(&mean_image(&s, n), w, h, 3, 2), tiles(&path_image(&s, n), w, h, 3, 2));
        for t in 0..6 {
            for ch in 0..3 {
                assert!((a[t][ch] - b[t][ch]).abs() < 0.04 * b[t][ch] + 1e-3, "tile {} channel {}: wavefront {} vs path {}", t, ch, a[t][ch], b[t][ch]);
            }
        }
    }

    /// `image` without its fireflies: each pixel over four times the median of its eight
    /// neighbours (in a channel) replaced by that median, so that a rare path's light doesn't
    /// decide a comparison of tiles. Light that is spread, as a bias is, it leaves alone.
    pub fn despeckled(image: &[Color], w: usize, h: usize) -> Vec<Color> {
        (0..w * h).map(|i| {
            let (x, y) = ((i % w) as i64, (i / w) as i64);
            Color { rgb: Vector3::from_fn(|ch, _| {
                let mut around: Vec<f64> = (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (x + dx, y + dy)))
                    .filter(|&(u, v)| (u, v) != (x, y) && u >= 0 && v >= 0 && u < w as i64 && v < h as i64)
                    .map(|(u, v)| image[v as usize * w + u as usize].rgb[ch]).collect();
                around.sort_by(f64::total_cmp);
                let median = around[around.len() / 2];
                let own = image[i].rgb[ch];
                if own > 4. * median { median } else { own }
            }) }
        }).collect()
    }

    /// Tori as the kernels' own primitives (`flat::Prim::Torus`, `pathtrace::PRIM_TORUS`), one
    /// turned and stretched, in materials the kernels shade, casting shadows on each other and
    /// the floor: the picture is the path tracer's, tile by tile.
    #[test]
    fn test_tori_agree_with_the_path_tracer() {
        let s = SceneFile::from_string(r#"{
            "width": 24, "height": 16, "max_depth": 4, "background": [0.4, 0.5, 0.7],
            "sun": { "direction": [-1, 2, -1], "intensity": 2 },
            "camera": { "location": [0, 1.6, -2.8], "lookat": [0.1, 0.45, 0], "up": [0, 1, 0], "angle": 0.8 },
            "materials": { "F": { "type": "lambertian", "albedo": [0.6, 0.6, 0.6] },
                           "R": { "type": "plastic", "albedo": [0.8, 0.1, 0.1], "refractive_index": 1.5, "roughness": 0.2 },
                           "G": { "type": "lambertian", "albedo": [0.2, 0.7, 0.3] } },
            "objects": [ { "type": "plane", "y": 0, "material": "F" },
                { "type": "transform", "item": { "type": "torus", "major": 0.7, "minor": 0.25, "material": "R" },
                  "rotate": { "roll": 90, "yaw": 30 }, "translate": [-0.6, 0.95, 0.3] },
                { "type": "transform", "item": { "type": "torus", "major": 0.5, "minor": 0.2, "material": "G" },
                  "scale": [1.4, 0.8, 1], "translate": [0.9, 0.16, -0.2] } ]
        }"#.to_string());
        let flat = FlatScene::build(&s).unwrap();
        assert!(flat.shapes.is_empty() && flat.prims.iter().filter(|p| matches!(p, crate::wavefront::flat::Prim::Torus { .. })).count() == 2);
        let n = 512;
        let (w, h) = (s.image.width, s.image.height);
        let (a, b) = (tiles(&despeckled(&mean_image(&s, n), w, h), w, h, 3, 2), tiles(&despeckled(&path_image(&s, n), w, h), w, h, 3, 2));
        for t in 0..6 {
            for ch in 0..3 {
                assert!((a[t][ch] - b[t][ch]).abs() < 0.015 * b[t][ch] + 1e-3, "tile {} channel {}: wavefront {} vs path {}", t, ch, a[t][ch], b[t][ch]);
            }
        }
    }

    /// Cones and cylinders as the kernels' own primitives (`flat::Prim::Cone`,
    /// `pathtrace::PRIM_CONE`): a cone, a tilted closed cylinder and an open one lying down,
    /// seen into, in materials the kernels shade, casting shadows: the picture is the path
    /// tracer's, tile by tile.
    #[test]
    fn test_cones_agree_with_the_path_tracer() {
        let s = SceneFile::from_string(r#"{
            "width": 24, "height": 16, "max_depth": 4, "background": [0.4, 0.5, 0.7],
            "sun": { "direction": [-1, 2, -1], "intensity": 2 },
            "camera": { "location": [0, 1.6, -2.8], "lookat": [0.1, 0.45, 0], "up": [0, 1, 0], "angle": 0.8 },
            "materials": { "F": { "type": "lambertian", "albedo": [0.6, 0.6, 0.6] },
                           "R": { "type": "plastic", "albedo": [0.8, 0.1, 0.1], "refractive_index": 1.5, "roughness": 0.2 },
                           "G": { "type": "lambertian", "albedo": [0.2, 0.7, 0.3] },
                           "B": { "type": "lambertian", "albedo": [0.2, 0.3, 0.8] } },
            "objects": [ { "type": "plane", "y": 0, "material": "F" },
                { "type": "cone", "base": [-0.9, 0, 0.3], "cap": [-0.9, 1.3, 0.3], "base_radius": 0.5, "cap_radius": 0.05, "material": "R" },
                { "type": "cylinder", "base": [0.1, 0, 0.6], "cap": [0.5, 1.1, 0.8], "radius": 0.3, "material": "G" },
                { "type": "cylinder", "base": [0.6, 0.31, -0.6], "cap": [1.3, 0.31, -0.1], "radius": 0.3, "open": true, "material": "B" } ]
        }"#.to_string());
        let flat = FlatScene::build(&s).unwrap();
        assert!(flat.shapes.is_empty() && flat.prims.iter().filter(|p| matches!(p, crate::wavefront::flat::Prim::Cone { .. })).count() == 3);
        let n = 512;
        let (w, h) = (s.image.width, s.image.height);
        let (a, b) = (tiles(&despeckled(&mean_image(&s, n), w, h), w, h, 3, 2), tiles(&despeckled(&path_image(&s, n), w, h), w, h, 3, 2));
        for t in 0..6 {
            for ch in 0..3 {
                assert!((a[t][ch] - b[t][ch]).abs() < 0.015 * b[t][ch] + 1e-3, "tile {} channel {}: wavefront {} vs path {}", t, ch, a[t][ch], b[t][ch]);
            }
        }
    }

    /// Leaves the kernels shade (`FlatMaterial::Leaf`, `pathtrace::MAT_LEAF`): sheets of leaf,
    /// glossy and not, lit through from behind by the sun and a lamp and from in front by the
    /// sky, one in front of another so light passes through both: the picture is the path
    /// tracer's (`Leaf::scatter`), tile by tile.
    #[test]
    fn test_leaves_agree_with_the_path_tracer() {
        let s = SceneFile::from_string(r#"{
            "width": 24, "height": 16, "max_depth": 6, "background": [0.4, 0.5, 0.7],
            "sun": { "direction": [0.4, 1, 1.2], "intensity": 2 },
            "lights": [ { "location": [-0.5, 1.2, 1.5], "intensity": 3 } ],
            "camera": { "location": [0, 1.2, -3], "lookat": [0, 0.7, 0], "up": [0, 1, 0], "angle": 0.8 },
            "materials": { "F": { "type": "lambertian", "albedo": [0.5, 0.5, 0.4] },
                           "L": { "type": "leaf", "reflectance": [0.3, 0.5, 0.2], "transmittance": [0.35, 0.45, 0.15], "refractive_index": 1.5, "roughness": 0.3 },
                           "M": { "type": "leaf", "reflectance": [0.5, 0.3, 0.1], "transmittance": [0.4, 0.2, 0.05], "refractive_index": 1 } },
            "objects": [ { "type": "plane", "y": 0, "material": "F" },
                { "type": "quad", "points": [[-1.2, 0.2, 0.2], [0.1, 0.3, 0], [-1.1, 1.5, 0.4], [0.2, 1.6, 0.2]], "material": "L" },
                { "type": "quad", "points": [[-0.3, 0.1, 0.9], [1.3, 0.2, 0.6], [-0.2, 1.6, 1.1], [1.4, 1.7, 0.8]], "material": "M" },
                { "type": "quad", "points": [[0.3, 0.4, -0.3], [1.0, 0.5, -0.4], [0.2, 1.1, -0.1], [0.9, 1.2, -0.2]], "material": "L" } ]
        }"#.to_string());
        let flat = FlatScene::build(&s).unwrap();
        assert!(flat.shapes.is_empty() && flat.hosts.is_empty() && flat.materials.iter().filter(|m| matches!(m, FlatMaterial::Leaf { .. })).count() == 3,
                "{} shapes, {} hosts", flat.shapes.len(), flat.hosts.len());
        let n = 1024;
        let (w, h) = (s.image.width, s.image.height);
        let (a, b) = (tiles(&despeckled(&mean_image(&s, n), w, h), w, h, 3, 2), tiles(&despeckled(&path_image(&s, n), w, h), w, h, 3, 2));
        for t in 0..6 {
            for ch in 0..3 {
                assert!((a[t][ch] - b[t][ch]).abs() < 0.015 * b[t][ch] + 1e-3, "tile {} channel {}: wavefront {} vs path {}", t, ch, a[t][ch], b[t][ch]);
            }
        }
    }

    /// A forest in autumn (`test_an_autumn_forest_agrees_with_the_path_tracer`), seen at
    /// levels of detail `lod` (a forest's `"lod"`).
    pub fn autumn_scene(lod: &str) -> Scene {
        SceneFile::from_string(format!(r#"{{
                "width": 24, "height": 16, "max_depth": 6, "background": [0.4, 0.5, 0.7],
                "sun": {{ "direction": [0.3, 1, 1.5], "intensity": 2 }},
                "camera": {{ "location": [0, 2, -7], "lookat": [0, 1.5, 0], "up": [0, 1, 0], "angle": 0.7 }},
                "materials": {{ "F": {{ "type": "lambertian", "albedo": [0.5, 0.5, 0.4] }},
                               "B": {{ "type": "lambertian", "albedo": [0.3, 0.2, 0.1] }},
                               "L": {{ "type": "leaf", "reflectance": [0.3, 0.5, 0.2], "transmittance": [0.3, 0.45, 0.15],
                                      "autumn": {{ "reflectance": [0.5, 0.4, 0.05], "transmittance": [0.4, 0.3, 0.02] }},
                                      "autumn_sun": {{ "reflectance": [0.5, 0.15, 0.05], "transmittance": [0.4, 0.1, 0.02] }} }} }},
                "geometries": {{ "ground": {{ "type": "plane", "y": 0 }} }},
                "objects": [ {{ "type": "plane", "y": 0, "material": "F" }},
                    {{ "type": "forest", "seed": 1, "surface": "ground", "spacing": 3, "variants": 2, "lod": {lod}, "autumn": 0.6,
                    "area": {{ "min": [-8, -4], "max": [8, 8] }},
                    "species": [ {{ "species": "hazel", "bark": "B", "leaves": "L", "params": {{ "leaf_fall": 0 }} }} ] }} ]
            }}"#, lod = lod))
    }

    /// A forest in autumn, at full detail and as cards: each leaf as far into autumn or death as
    /// its state says (`FlatMaterial::Leaf`'s seasons, `pathtrace::leaf_colours`), by the face
    /// of the triangle hit or of the leaf a card shows (`leaf_face`), the kernels' throughout:
    /// the picture is the path tracer's, tile by tile.
    #[test]
    fn test_an_autumn_forest_agrees_with_the_path_tracer() {
        for lod in ["false", r#"{ "pixels": 16 }"#] {
            let s = autumn_scene(lod);
            let flat = FlatScene::build(&s).unwrap();
            assert!(flat.hosts.is_empty() && flat.materials.iter().any(|m| matches!(m, FlatMaterial::Leaf { seasons: Some(_), .. })),
                    "lod {}: {} host materials", lod, flat.hosts.len());
            let n = 512;
            let (w, h) = (s.image.width, s.image.height);
            let (a, b) = (tiles(&despeckled(&mean_image(&s, n), w, h), w, h, 3, 2), tiles(&despeckled(&path_image(&s, n), w, h), w, h, 3, 2));
            // (By luminance to 1.5%, and red and green to 3%. Not blue: little of it is these
            // leaves', most comes through gaps from the sky, and it varies by up to 6% a tile
            // from one render to another, where red and green vary by under 1%; over eight
            // renders of each the two agree in blue too, to within the noise,
            // `measure_autumn_cards_against_the_path_tracer`.)
            let luminance = |c: &Vector3<f64>| 0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z;
            for t in 0..6 {
                assert!((luminance(&a[t]) - luminance(&b[t])).abs() < 0.015 * luminance(&b[t]), "lod {}: tile {}: wavefront {} vs path {}", lod, t, luminance(&a[t]), luminance(&b[t]));
                for ch in 0..2 {
                    assert!((a[t][ch] - b[t][ch]).abs() < 0.03 * b[t][ch], "lod {}: tile {} channel {}: wavefront {} vs path {}", lod, t, ch, a[t][ch], b[t][ch]);
                }
            }
        }
    }

    /// Curves of every kind, in the kernels' materials and the host's
    /// (`test_curves_agree_with_the_path_tracer`).
    pub fn curves_scene() -> Scene {
        SceneFile::from_string(r#"{
            "width": 24, "height": 16, "max_depth": 4, "background": [0.4, 0.5, 0.7],
            "sun": { "direction": [-1, 2, -1], "intensity": 2 },
            "camera": { "location": [0, 1, -2.2], "lookat": [0, 0.5, 0], "up": [0, 1, 0], "angle": 0.8 },
            "materials": { "F": { "type": "lambertian", "albedo": [0.6, 0.6, 0.6] },
                           "R": { "type": "plastic", "albedo": [0.8, 0.1, 0.1], "refractive_index": 1.5, "roughness": 0.2 },
                           "G": { "type": "lambertian", "albedo": [0.2, 0.7, 0.3] },
                           "H": { "type": "hair", "eumelanin": 0.8 } },
            "objects": [ { "type": "plane", "y": 0, "material": "F" },
                { "type": "curves", "kind": "cylinder", "material": "R", "curves": [
                    { "points": [[-1, 0.1, 0], [-0.5, 1.2, 0.2], [0, -0.2, 0.1], [0.4, 0.9, 0]], "width": 0.08 },
                    { "points": [[-0.6, 0.2, 0.5], [-0.2, 0.9, 0.4], [0.3, 0.1, 0.6], [0.8, 0.8, 0.5]], "width": [0.1, 0.03] } ] },
                { "type": "curves", "kind": "flat", "material": "G", "curves": [
                    { "points": [[0.2, 0.05, -0.3], [0.5, 0.6, -0.2], [0.7, 0.1, -0.3], [1, 0.7, -0.2]], "width": 0.07 } ] },
                { "type": "curves", "kind": "ribbon", "material": "G", "curves": [
                    { "points": [[-1, 0.6, -0.4], [-0.6, 0.9, -0.3], [-0.3, 0.5, -0.4], [0, 0.8, -0.3]], "width": 0.12, "normals": [[0, 1, 0.3], [0.3, 0.5, -1]] } ] },
                { "type": "curves", "kind": "cylinder", "material": "H", "curves": [
                    { "points": [[0.6, 0.2, 0.3], [0.8, 0.6, 0.2], [0.6, 0.9, 0.4], [0.9, 1.1, 0.3]], "width": 0.05 } ] },
                { "type": "fur", "center": [-0.3, 0.35, -0.6], "radius": 0.08, "count": 200, "length": 0.15, "width": [0.012, 0.004], "droop": 0.2, "curl": 0.3, "kind": "flat", "seed": 1, "material": "R" } ]
        }"#.to_string())
    }

    /// Curves as the kernels' own primitives (`flat::Prim::Curve`, `pathtrace::PRIM_CURVE`):
    /// round strands, flat ones facing the ray, a ribbon and a ball of fur, in materials the
    /// kernels shade, casting shadows, and a strand of hair the host shades (by the curve's
    /// tangent, found through its face): the picture is the path tracer's, tile by tile.
    #[test]
    fn test_curves_agree_with_the_path_tracer() {
        let s = curves_scene();
        let flat = FlatScene::build(&s).unwrap();
        assert!(flat.shapes.is_empty() && flat.hosts.len() == 1, "{} host shapes, {} host materials", flat.shapes.len(), flat.hosts.len());
        let n = 512;
        let (w, h) = (s.image.width, s.image.height);
        let (a, b) = (tiles(&despeckled(&mean_image(&s, n), w, h), w, h, 3, 2), tiles(&despeckled(&path_image(&s, n), w, h), w, h, 3, 2));
        for t in 0..6 {
            for ch in 0..3 {
                assert!((a[t][ch] - b[t][ch]).abs() < 0.015 * b[t][ch] + 1e-3, "tile {} channel {}: wavefront {} vs path {}", t, ch, a[t][ch], b[t][ch]);
            }
        }
    }

    /// A forest of bright leaves lit from behind at coarse levels of detail, for the tests of
    /// cards (`test_a_forest_of_cards_agrees_with_the_path_tracer`).
    fn cards_scene() -> Scene {
        SceneFile::from_string(r#"{
            "width": 24, "height": 16, "max_depth": 8, "background": [0.4, 0.5, 0.7],
            "sun": { "direction": [0.3, 1, 1.5], "intensity": 2 },
            "camera": { "location": [0, 2, -7], "lookat": [0, 1.5, 0], "up": [0, 1, 0], "angle": 0.7 },
            "materials": { "F": { "type": "lambertian", "albedo": [0.5, 0.5, 0.4] },
                           "B": { "type": "lambertian", "albedo": [0.3, 0.2, 0.1] },
                           "L": { "type": "leaf", "reflectance": [0.45, 0.5, 0.4], "transmittance": [0.45, 0.45, 0.4] } },
            "geometries": { "ground": { "type": "plane", "y": 0 } },
            "objects": [ { "type": "plane", "y": 0, "material": "F" },
                { "type": "forest", "seed": 1, "surface": "ground", "spacing": 3, "variants": 2, "lod": { "pixels": 16 },
                "area": { "min": [-8, -4], "max": [8, 8] },
                "species": [ { "species": "hazel", "bark": "B", "leaves": "L" } ] } ]
        }"#.to_string())
    }

    /// A forest seen at coarse levels of detail (`"lod"`): its trees' leaves are cards
    /// (`lod::CardSet`), which flatten as triangles of prototypes tagged by their clusters
    /// (`FlatScene::clusters`); the kernels shade a hit as a leaf of the card's cluster
    /// (`pathtrace::card_leaf`), and a ray leaving a card passes its cluster's other cards
    /// (`PathState::leave`) unless its leaves stop it (`shade`). Bright leaves lit from behind,
    /// so light through the clusters counts: without passing the cards a tile is 20% dark;
    /// without the leaves' stop of the next ray 5% bright, of the shadow rays 11%; with the card's
    /// own normal for its leaves' 2% out. The picture is the path tracer's, tile by tile, to 1.5%: a
    /// render's tiles vary by 0.2-0.6% with its random numbers, and the two differ by at most
    /// 0.3% over eight renders of each (`measure_cards_against_the_path_tracer`).
    #[test]
    fn test_a_forest_of_cards_agrees_with_the_path_tracer() {
        let s = cards_scene();
        let flat = FlatScene::build(&s).unwrap();
        let own = flat.clusters.iter().filter(|c| c.own).count();
        assert!(!flat.prototypes.is_empty() && own > 0, "{} prototypes, {} clusters, {} of them own, {} shapes", flat.prototypes.len(), flat.clusters.len(), own, flat.shapes.len());
        // Its leaves the kernels' (`pathtrace::card_leaf`, `shade`), and its bark: no host's.
        assert!(flat.hosts.is_empty(), "{} host materials", flat.hosts.len());
        let n = 512;
        let (w, h) = (s.image.width, s.image.height);
        // (Without fireflies, `despeckled`: the path tracer's render has a pixel 130 times its
        // neighbours, the sun through a gap, which alone would move its tile by 3%.)
        let (a, b) = (tiles(&despeckled(&mean_image(&s, n), w, h), w, h, 3, 2), tiles(&despeckled(&path_image(&s, n), w, h), w, h, 3, 2));
        for t in 0..6 {
            for ch in 0..3 {
                assert!((a[t][ch] - b[t][ch]).abs() < 0.015 * b[t][ch], "tile {} channel {}: wavefront {} vs path {}", t, ch, a[t][ch], b[t][ch]);
            }
        }
    }

    /// How far the kernels' forest of cards is from the path tracer's, against how far two
    /// renders of either differ by their random numbers alone: `replicates` independent renders
    /// of each (the kernels by their render seed, the path tracer by its streams), and each
    /// tile's difference of means over its standard error, raw and without fireflies, as the
    /// test compares them (`despeckled`).
    /// Run with `--ignored --nocapture` (`RAYS_REPLICATES`, `RAYS_SAMPLES`).
    #[test]
    #[ignore]
    fn measure_cards_against_the_path_tracer() {
        measure_against_the_path_tracer(cards_scene());
    }

    /// `measure_cards_against_the_path_tracer` for the autumn forest as cards
    /// (`test_an_autumn_forest_agrees_with_the_path_tracer`).
    #[test]
    #[ignore]
    fn measure_autumn_cards_against_the_path_tracer() {
        measure_against_the_path_tracer(autumn_scene(r#"{ "pixels": 16 }"#));
    }

    /// How far the kernels' picture of `s` is from the path tracer's, against how far two
    /// renders of either differ by their random numbers alone (`measure_cards_against_the_path_tracer`).
    fn measure_against_the_path_tracer(mut s: Scene) {
        let replicates: usize = std::env::var("RAYS_REPLICATES").map_or(8, |v| v.parse().unwrap());
        let n: usize = std::env::var("RAYS_SAMPLES").map_or(512, |v| v.parse().unwrap());
        let (w, h) = (s.image.width, s.image.height);
        // Each replicate's tiles, raw and clamped, for each renderer.
        let mut runs: [[Vec<Vec<Vector3<f64>>>; 2]; 2] = Default::default();
        for r in 0..replicates {
            s.render.seed = 1000 + r as u64;
            let a = mean_image(&s, n);
            let b = path_image_seeded(&s, n, 1000 + r as u64);
            for (k, image) in [a, b].iter().enumerate() {
                runs[k][0].push(tiles(image, w, h, 3, 2));
                runs[k][1].push(tiles(&despeckled(image, w, h), w, h, 3, 2));
            }
        }
        let stats = |xs: &[Vec<Vector3<f64>>], t: usize, ch: usize| {
            let m = xs.iter().map(|x| x[t][ch]).sum::<f64>() / xs.len() as f64;
            let var = xs.iter().map(|x| (x[t][ch] - m).powi(2)).sum::<f64>() / (xs.len() - 1) as f64;
            (m, (var / xs.len() as f64).sqrt())
        };
        for (c, name) in ["raw", "despeckled"].iter().enumerate() {
            eprintln!("{} ({} renders of {} samples each):", name, replicates, n);
            eprintln!("  tile ch   kernels  ±se      path     ±se      diff     z     one render's sd/mean");
            for t in 0..6 {
                for ch in 0..3 {
                    let (ma, sa) = stats(&runs[0][c], t, ch);
                    let (mb, sb) = stats(&runs[1][c], t, ch);
                    let se = (sa * sa + sb * sb).sqrt();
                    eprintln!("  {}    {}   {:.5} {:.5}  {:.5} {:.5}  {:+.2}%  {:+.1}   {:.1}% / {:.1}%", t, ch, ma, sa, mb, sb,
                              100. * (ma - mb) / mb, (ma - mb) / se, 100. * sa * (replicates as f64).sqrt() / ma, 100. * sb * (replicates as f64).sqrt() / mb);
                }
            }
        }
    }

    /// A cloud over a sea, lit from above by the sun and from below by its glitter: the
    /// kernels' vertices in the cloud send sun probes and glitter probes
    /// (`pathtrace::send_probe`, `send_glitter_probe`) as the path tracer's do, and share the
    /// light with them, so the picture is the path tracer's, tile by tile; with the phase
    /// function whole, and with the Oz approximation, under which only the glitter is probed.
    #[test]
    fn test_probes_agree_with_the_path_tracer() {
        for scattering in [r#""density": 0.6"#, r#""density": 0.6, "oz": true"#] {
            let s = SceneFile::from_string(format!(r#"{{
                "width": 24, "height": 16, "background": [0.3, 0.4, 0.6], "max_depth": 24, "path_termination": "russian_roulette",
                "sun": {{ "direction": [-0.4, 1, 0.6], "intensity": 3 }},
                "camera": {{ "location": [0, 1.2, -14], "lookat": [0, 2.6, 0], "up": [0, 1, 0], "angle": 0.8 }},
                "objects": [
                    {{ "type": "ocean", "wind": [7, 2], "choppiness": 0, "whitecaps": 0, "planet_radius": 0, "detail_center": [0, -6], "detail_distance": 30 }},
                    {{ "type": "volume", "min": [-9, 3, -6], "max": [9, 5, 8], {scattering}, "albedo": [0.95, 0.95, 0.95], "g": 0.85 }}
                ]
            }}"#, scattering = scattering));
            let flat = FlatScene::build(&s).unwrap();
            assert!(flat.media.len() == 1 && flat.media[0].sun_probes && s.sea.is_some());
            let buffers = crate::kernels::Buffers::build(&s, &flat).unwrap();
            assert!(f32::from_bits(buffers.params.media.z) > 0., "the kernels' water, for glitter probes to find");
            let n = 768;
            let (w, h) = (s.image.width, s.image.height);
            let (a, b) = (tiles(&mean_image(&s, n), w, h, 3, 2), tiles(&path_image(&s, n), w, h, 3, 2));
            for t in 0..6 {
                for ch in 0..3 {
                    assert!((a[t][ch] - b[t][ch]).abs() < 0.04 * b[t][ch] + 1e-3, "{}: tile {} channel {}: wavefront {} vs path {}", scattering, t, ch, a[t][ch], b[t][ch]);
                }
            }
        }
    }

    /// Crepuscular rays (`pathtrace::crepuscular_samples`): under a slab that shadows the air, with
    /// a gap the sun shines through, the sky and the haze before the ground lose what the
    /// path tracer takes from them (`SkyMaterial::shadowed_loss`), tile by tile; and they lose
    /// something, or this tests nothing.
    /// A slab with a gap over the ground, which shadows the air the camera looks through, with
    /// crepuscular rays or without.
    pub fn crepuscular_scene(rays: bool) -> Scene {
        SceneFile::from_string(format!(r#"{{
            "width": 24, "height": 16, "max_depth": 3, "sun": {{ "intensity": 3 }},
            "camera": {{ "location": [0, 300, -6000], "lookat": [0, 1500, 0], "up": [0, 1, 0], "angle": 0.9, "aperture": 0 }},
            "materials": {{ "F": {{ "type": "lambertian", "albedo": [0.3, 0.3, 0.3] }} }},
            "objects": [
                {{ "type": "skysphere", "sun_direction": [0.3, 0.5, 1], "crepuscular_rays": {rays} }},
                {{ "type": "quad", "points": [[-40000, 0, -40000], [-40000, 0, 40000], [40000, 0, -40000], [40000, 0, 40000]], "material": "F" }},
                {{ "type": "box", "min": [-30000, 4000, -30000], "max": [-600, 4200, 30000], "material": "F" }},
                {{ "type": "box", "min": [600, 4000, -30000], "max": [30000, 4200, 30000], "material": "F" }}
            ]
        }}"#, rays = rays))
    }

    #[test]
    fn test_crepuscular_rays_agree_with_the_path_tracer() {
        let (s, plain) = (crepuscular_scene(true), crepuscular_scene(false));
        assert!(s.sun.is_some() && s.atmosphere.as_ref().unwrap().crepuscular_rays);
        let (w, h) = (s.image.width, s.image.height);
        let n = 256;
        let (a, b) = (tiles(&mean_image(&s, n), w, h, 3, 2), tiles(&path_image(&s, n), w, h, 3, 2));
        let without = tiles(&mean_image(&plain, n), w, h, 3, 2);
        let mut lost = 0.;
        for t in 0..6 {
            for ch in 0..3 {
                assert!((a[t][ch] - b[t][ch]).abs() < 0.04 * b[t][ch] + 1e-4, "tile {} channel {}: wavefront {} vs path {}", t, ch, a[t][ch], b[t][ch]);
            }
            lost += (without[t][2] - a[t][2]) / without[t][2] / 6.;
        }
        assert!(lost > 0.03, "the shadowed air takes {} of the picture's blue", lost);
    }

    /// Shapes that aren't primitives (superellipsoids) are kept whole and intersected by their
    /// own code, among primitives, whether their materials are the stages' or their own; they
    /// shadow and are shadowed as the rest.
    #[test]
    fn test_shapes_their_own_code_intersects_agree_with_the_path_tracer() {
        let s = shapes_scene();
        let flat = FlatScene::build(&s).unwrap();
        assert_eq!((flat.shapes.len(), flat.hosts.len()), (2, 1));
        let n = 256;
        let (w, h) = (s.image.width, s.image.height);
        let (a, b) = (tiles(&mean_image(&s, n), w, h, 3, 2), tiles(&path_image(&s, n), w, h, 3, 2));
        for t in 0..6 {
            for ch in 0..3 {
                assert!((a[t][ch] - b[t][ch]).abs() < 0.05 * b[t][ch] + 1e-3, "tile {} channel {}: wavefront {} vs path {}", t, ch, a[t][ch], b[t][ch]);
            }
        }
    }

    #[test]
    fn test_the_host_counts_its_work_by_object() {
        let s = shapes_scene();
        let flat = FlatScene::build(&s).unwrap();
        let (_, _, stats) = Kernels::new(&s, &flat).unwrap().pass(0);
        // Every vertex the host shaded is some object's.
        let vertices: u64 = stats.objects.iter().map(|o| o.vertices).sum();
        assert!(vertices > 0);
        assert_eq!(vertices, stats.stage(Stage::Host).items);
        // Each shape the host intersects was tested against the paths' rays, and nearest for
        // some; and against shadow rays from the vertices the kernels shaded (the floor's).
        for k in 0..flat.shapes.len() {
            let o = &stats.objects[crate::kernels::host::shape_key(&flat, k)];
            assert!(o.rays > 0 && o.hits > 0 && o.hits <= o.rays && o.shadow_rays > 0, "shape {}: {:?}", k, o);
        }
        // And named for the report, the shapes after the materials.
        let names = crate::kernels::host::object_names(&s, &flat);
        assert_eq!(names.iter().map(|n| n.1).collect::<Vec<_>>(), vec!["material", "shape", "shape"]);
        assert!(names[1].0.starts_with("objects[1] ") && names[2].0.starts_with("objects[2] "), "{:?}", names);
    }

    /// A host's vertices' shadow rays left to the kernels' next round (as the GPU's are) give
    /// the picture traced on the host does, but for the light's packing: on a floor of crackled
    /// rock (a material the host shades, others being the kernels', whose light may be deferred) shadowed from a sun and a
    /// point light by a sphere and a box the kernels shade, and a rock ball of its own. Were
    /// the kernels to ignore the kept rays, the shadows would be lit; were they to trace the
    /// point light's past the light, the box behind it would shadow the floor. And with paths
    /// that end at their first vertex, whose kept rays take a round of their own
    /// (`PATH_SHADOWS_ONLY`).
    #[test]
    fn test_shadow_rays_traced_by_the_kernels_are_the_hosts() {
        for depth in [4, 0] {
            shadow_rays_traced_by_the_kernels_are_the_hosts(depth);
        }
    }

    fn shadow_rays_traced_by_the_kernels_are_the_hosts(max_depth: u32) {
        let s = SceneFile::from_string(r#"{
            "width": 32, "height": 24, "background": [0.2, 0.25, 0.3], "max_depth": MAX_DEPTH,
            "sun": { "direction": [-1, 2, -1], "intensity": 2 },
            "lights": [ { "location": [1, 1.5, 0.5], "intensity": 3 } ],
            "camera": { "location": [0, 2.5, -5], "lookat": [0, 0.3, 0], "up": [0, 1, 0], "angle": 0.6 },
            "materials": {
                "R": { "type": "rock", "preset": "granite", "scale": 0.2, "seed": 3, "crackle": 0.3 },
                "F": { "type": "lambertian", "albedo": [0.6, 0.6, 0.6] }
            },
            "objects": [
                { "type": "plane", "y": 0, "material": "R" },
                { "type": "sphere", "location": [0.3, 0.5, -0.3], "radius": 0.4, "material": "F" },
                { "type": "sphere", "location": [-1.2, 0.35, 0.2], "radius": 0.35, "material": "R" },
                { "type": "box", "min": [1.8, 2.2, 1.1], "max": [2.6, 2.6, 1.7], "material": "F" }
            ]
        }"#.replace("MAX_DEPTH", &max_depth.to_string()));
        let flat = FlatScene::build(&s).unwrap();
        let render = |defer: bool| {
            let mut kernels = Kernels::new(&s, &flat).unwrap();
            kernels.defer_shadows = defer;
            let mut sum = vec![Color::black(); s.image.width * s.image.height];
            let mut deferred = 0;
            for k in 0..64 {
                let (img, _, stats) = kernels.pass(k);
                deferred += stats.objects.iter().map(|o| o.deferred).sum::<u64>();
                for (a, b) in sum.iter_mut().zip(img) {
                    *a = *a + b;
                }
            }
            (sum, deferred)
        };
        let (traced, none) = render(false);
        let (kept, deferred) = render(true);
        assert_eq!(none, 0);
        let vertices = s.image.width * s.image.height * 64;
        assert!(deferred as usize > vertices / 2, "depth {}: {} rays deferred", max_depth, deferred);
        // The same paths, so pixel by pixel: to the packing (a part in 256 of a ray's light).
        let mean: f64 = traced.iter().map(|c| c.rgb.sum()).sum::<f64>() / traced.len() as f64;
        for (k, (a, b)) in traced.iter().zip(&kept).enumerate() {
            let d = (a.rgb - b.rgb).abs().max();
            assert!(d <= 0.01 * mean + 0.005 * a.rgb.max(), "depth {}, pixel {}: {:?} against {:?}", max_depth, k, b, a);
        }
    }

    /// Two superellipsoids, which the host intersects, on a floor the kernels shade, under a sun
    /// and a point light.
    fn shapes_scene() -> Scene {
        SceneFile::from_string(r#"{
            "width": 24, "height": 16, "background": [0.2, 0.25, 0.3], "max_depth": 6, "path_termination": "russian_roulette",
            "sun": { "direction": [-1, 2, -1], "intensity": 2 },
            "lights": [ { "location": [1, 3, -1], "intensity": 4 } ],
            "camera": { "location": [0, 2, -5], "lookat": [0, 0.4, 0], "up": [0, 1, 0], "angle": 0.6 },
            "materials": {
                "F": { "type": "lambertian", "albedo": [0.6, 0.6, 0.6] },
                "P": { "type": "coated_diffuse", "albedo": [0.7, 0.2, 0.1], "roughness": 0.2 },
                "C": { "type": "conductor", "metal": "Au", "roughness": 0.2 }
            },
            "objects": [
                { "type": "plane", "y": 0, "material": "F" },
                { "type": "transform", "item": { "type": "superellipsoid", "e": 0.5, "n": 0.5 }, "scale": [0.9, 0.35, 0.9], "translate": [-0.9, 0.35, 0], "material": "C" },
                { "type": "transform", "item": { "type": "superellipsoid", "e": 1, "n": 0.3 }, "scale": [0.5, 0.6, 0.5], "translate": [1, 0.6, 0], "material": "P" },
                { "type": "sphere", "location": [0, 0.3, -1.2], "radius": 0.3, "material": "F" }
            ]
        }"#.to_string())
    }

    /// Three host materials (a texture, a layered one, rough glass) among two the stages
    /// shade and an area light, under a sun, a point light and a sky.
    pub fn host_scene() -> Scene {
        SceneFile::from_string(r#"{
            "width": 24, "height": 16, "background": [0.2, 0.25, 0.3], "max_depth": 6, "path_termination": "russian_roulette",
            "sun": { "direction": [-1, 2, -1], "intensity": 2 },
            "lights": [ { "location": [1, 3, -1], "intensity": 4 } ],
            "camera": { "location": [0, 1.5, -5], "lookat": [0, 0.5, 0], "up": [0, 1, 0], "angle": 0.6 },
            "materials": {
                "F": { "type": "checker", "colors": [[0.7, 0.7, 0.7], [0.3, 0.3, 0.4]], "scale": [4, 4] },
                "P": { "type": "coated_diffuse", "albedo": [0.7, 0.2, 0.1], "roughness": 0.2 },
                "G": { "type": "rough_dielectric", "refractive_index": 1.5, "roughness": 0.3 },
                "C": { "type": "conductor", "metal": "Au", "roughness": 0.2 },
                "D": { "type": "lambertian", "albedo": [0.6, 0.6, 0.6] },
                "E": { "type": "diffuse-light", "color": [1, 0.9, 0.8], "intensity": 8 }
            },
            "objects": [
                { "type": "quad", "points": [[-6, 0, -6], [-6, 0, 6], [6, 0, -6], [6, 0, 6]], "material": "F" },
                { "type": "sphere", "location": [-1.2, 0.5, 0], "radius": 0.5, "material": "P" },
                { "type": "sphere", "location": [0, 0.5, 0], "radius": 0.5, "material": "G" },
                { "type": "sphere", "location": [1.2, 0.5, 0], "radius": 0.5, "material": "C" },
                { "type": "sphere", "location": [0, 0.3, -1.2], "radius": 0.3, "material": "D" },
                { "type": "quad", "points": [[-0.5, 2.5, 0.5], [0.5, 2.5, 0.5], [-0.5, 2.5, 1.5], [0.5, 2.5, 1.5]], "material": "E" }
            ]
        }"#.to_string())
    }

    /// The kernels' Sobol' points are the renderer's (`sobol`), computed without its tables;
    /// and a pixel's samples of a decision are stratified: of 64, one in each 64th of each of
    /// the first two coordinates, as a (0, 2)-sequence's are, however scrambled.
    #[test]
    fn test_the_kernels_sobol_points_are_the_renderers() {
        let mut rng = crate::geometry::Pcg32::new(3, 5);
        let directions: Vec<f32> = pathtrace::sobol_directions().iter().flatten().map(|&v| f32::from_bits(v)).collect();
        for i in 0..20_000u32 {
            let index = if i < 4096 { i } else { rng.next_u32() };
            let x = pathtrace::sobol4(&directions, 0, index);
            for (d, x) in [x.x, x.y, x.z, x.w].into_iter().enumerate() {
                assert_eq!(x, crate::sobol::sobol(index, d), "point {} dimension {}", index, d);
            }
            let seed = rng.next_u32();
            assert_eq!(pathtrace::owen_scramble(index, seed), crate::sobol::owen_scramble(index, seed));
        }
        let s = SceneFile::from_string(r#"{ "width": 4, "height": 4, "background": [0, 0, 0],
            "camera": { "location": [0, 0, -5], "lookat": [0, 0, 0], "up": [0, 1, 0], "angle": 0.6 },
            "materials": { "F": { "type": "lambertian", "albedo": [0.6, 0.6, 0.6] } },
            "objects": [ { "type": "sphere", "location": [0, 0, 5], "radius": 1, "material": "F" } ] }"#.to_string());
        let flat = FlatScene::build(&s).unwrap();
        let buffers = crate::kernels::Buffers::build(&s, &flat).unwrap();
        let scene = buffers.scene(None);
        for (pixel, depth, which) in [(0, 0, pathtrace::SOBOL_SCATTER), (7, 2, pathtrace::SOBOL_LIGHT), (11, 5, pathtrace::SOBOL_SKY)] {
            let (mut xs, mut ys) = ([false; 64], [false; 64]);
            for sample in 0..64 {
                let u = pathtrace::decide(&scene, pixel, sample, depth, which, &mut 0);
                assert!((0. ..1.).contains(&u.x) && (0. ..1.).contains(&u.y) && (0. ..1.).contains(&u.z) && (0. ..1.).contains(&u.w));
                let (x, y) = ((u.x * 64.) as usize, (u.y * 64.) as usize);
                assert!(!xs[x] && !ys[y], "pixel {} depth {}: two samples in a stratum", pixel, depth);
                (xs[x], ys[y]) = (true, true);
            }
        }
    }

    /// A checkerboard's squares are where the world has them, not about the camera (whose
    /// frame the kernels compute in): from a camera an odd number of squares from the origin,
    /// each tile of the picture is the path tracer's.
    #[test]
    fn test_a_checkerboard_is_laid_out_in_the_world() {
        let s = SceneFile::from_string(r#"{
            "width": 24, "height": 16, "background": [0.5, 0.5, 0.5], "max_depth": 3,
            "camera": { "location": [7, 9, -15], "lookat": [7, 0, -14.9], "up": [0, 0, 1], "angle": 0.5, "aperture": 0 },
            "materials": {
                "A": { "type": "lambertian", "albedo": [0.9, 0.9, 0.9] },
                "B": { "type": "lambertian", "albedo": [0.05, 0.05, 0.05] }
            },
            "media": { "CHECKS": { "type": "checkered-y-plane", "m1": "A", "m2": "B", "xsize": 5, "zsize": 5 } },
            "objects": [ { "type": "checkeredplane", "y": 0, "medium": "CHECKS" } ]
        }"#.to_string());
        let n = 256;
        let kernels = mean_image(&s, n);
        let (w, h) = (s.image.width, s.image.height);
        let path: Vec<Color> = (0..w * h).map(|index| {
            let (x, y) = (index % w, index / w);
            let mut sum = Color::black();
            for k in 0..n {
                crate::geometry::seed_rand(7, (k * w * h + index) as u64);
                let (u, v) = (crate::geometry::rand(), crate::geometry::rand());
                let (ray, weight) = s.camera.get_ray_weighted(x as f64 / w as f64, y as f64 / h as f64, u / w as f64, v / h as f64).unwrap();
                sum = sum + crate::trace::trace(&ray, 0, &s).1 * weight;
            }
            sum / n as f64
        }).collect();
        let (a, b) = (tiles(&kernels, w, h, 6, 4), tiles(&path, w, h, 6, 4));
        // (The picture has both kinds of square, or it tests nothing.)
        let brightness: Vec<f64> = b.iter().map(|t| t[0]).collect();
        assert!(brightness.iter().cloned().fold(0., f64::max) > 3. * brightness.iter().cloned().fold(f64::INFINITY, f64::min), "{:?}", brightness);
        for t in 0..a.len() {
            assert!((a[t][0] - b[t][0]).abs() < 0.1 * b[t][0] + 1e-3, "tile {}: the kernels {} vs the path tracer {}", t, a[t][0], b[t][0]);
        }
    }

    /// The wavefront integrator and the recursive tracer estimate the same image.
    #[test]
    fn test_agrees_with_the_path_tracer() {
        let s = SceneFile::from_string(r#"{
            "width": 24, "height": 16, "background": [0.2, 0.25, 0.3], "max_depth": 6, "path_termination": "russian_roulette",
            "sun": { "direction": [-1, 2, -1], "intensity": 2 },
            "lights": [ { "location": [1, 3, -1], "intensity": 4 } ],
            "camera": { "location": [0, 1.5, -5], "lookat": [0, 0.5, 0], "up": [0, 1, 0], "angle": 0.6 },
            "materials": {
                "F": { "type": "lambertian", "albedo": [0.6, 0.6, 0.6] },
                "P": { "type": "plastic", "albedo": [0.7, 0.2, 0.1], "roughness": 0.3 },
                "G": { "type": "dielectric", "refractive_index": 1.5 },
                "C": { "type": "conductor", "metal": "Au", "roughness": 0.2 },
                "E": { "type": "diffuse-light", "color": [1, 0.9, 0.8], "intensity": 8 }
            },
            "objects": [
                { "type": "plane", "y": 0, "material": "F" },
                { "type": "sphere", "location": [-1.2, 0.5, 0], "radius": 0.5, "material": "P" },
                { "type": "sphere", "location": [0, 0.5, 0], "radius": 0.5, "material": "G" },
                { "type": "sphere", "location": [1.2, 0.5, 0], "radius": 0.5, "material": "C" },
                { "type": "sphere", "location": [0, 2.5, 1], "radius": 0.3, "material": "E" }
            ]
        }"#.to_string());
        let n = 256;
        let wavefront = mean_image(&s, n);
        // The recursive tracer, through the same camera rays' pixels.
        let (w, h) = (s.image.width, s.image.height);
        let mut total = (Vector3::zeros(), Vector3::zeros());
        for (index, c) in wavefront.iter().enumerate() {
            let (x, y) = (index % w, index / w);
            let mut sum = Color::black();
            for k in 0..n {
                crate::geometry::seed_rand(7, (k * w * h + index) as u64);
                let (u, v) = (crate::geometry::rand(), crate::geometry::rand());
                let (ray, weight) = s.camera.get_ray_weighted(x as f64 / w as f64, y as f64 / h as f64, u / w as f64, v / h as f64).unwrap();
                sum = sum + crate::trace::trace(&ray, 0, &s).1 * weight;
            }
            total.0 += c.rgb;
            total.1 += (sum / n as f64).rgb;
        }
        for ch in 0..3 {
            assert!((total.0[ch] - total.1[ch]).abs() < 0.03 * total.1[ch], "channel {}: wavefront {} vs path {}", ch, total.0[ch], total.1[ch]);
        }
    }
}
