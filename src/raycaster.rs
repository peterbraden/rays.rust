//! The realtime raycaster: one ray per pixel, no bounces, quick enough to follow the camera
//! while it is being dragged in the scene builder (`web/`), and the same ray for picking what
//! is under the pointer.
//!
//! It shares the path tracer's scene, camera and materials, but answers a different
//! question: not "how much light arrives along this ray" but "what does the viewer need to see
//! to know where they are". How a hit is turned into a colour is a `Shading`, so other views
//! (normals, depth, albedo, object ids...) are each a variant and a function here: add the
//! variant, its name in `Shading::NAMES` and `Shading::parse`, and its arm in `Raycaster::cast`
//! (and `render_rows`, for one that works on a band of pixels at once, as `Lit` does).
//! The page passes a shading by name (`?shading=` on its URL), through `web/raycaster.js`,
//! the worker and `Preview::raycast`.
//!
//! It sees the scene as it is built, and builds nothing more. Displaced terrain, which the path
//! tracer dices lazily into micropolygons as rays first reach each cell, is seen as its
//! heightmap's cells (`displaced::roughly`): dicing the ground a new view looks at took
//! seconds to minutes, which a camera being dragged can't wait for. So the raycaster shows the
//! terrain's shape at its heightmap's resolution, without the relief finer than that; and
//! `pick` sees the same surface, so a click selects what was drawn.
//!
//! The command line's `rays raycast` makes cheap previews with it (`camera_path`,
//! `render_frame`): a still, or with `--frames` an animation along a camera path (an orbit
//! about the `lookat` and a dolly towards it). The scene is built once for the whole path:
//! forests with a `"lod"` build each tree at the level of detail every frame's eye calls for
//! (the camera's `"views"`, `forest::Lod::eyes`) and show each frame its own
//! (`forest::show_view`), so `--shading lod` shows the levels changing as the camera moves.
//!
//! `Shading::Lit` is the raycaster's picture brought towards the path tracer's at the same
//! cost. A surface's material scatters as in a render, which gives its direct light (the sun's
//! and the lights' shadow rays) and what it passes on of light arriving; the light a bounce
//! would gather is taken from `Ambient`, a probe of a couple of thousand rays from the eye,
//! built once a camera, its surfaces lit by their direct light and each other's over a few
//! bounces, convolved into irradiance by normal. A vertex's own sample of the sky (the scene's
//! `environment`) is left out (`functions::without_sky_sampling`), since the probe has it,
//! which saves a shadow ray a pixel. Mirrors, glass, water and polished surfaces (a lobe
//! narrower than `NARROW_LOBE`) follow their ray a few bounces; the air in front is aerial
//! perspective, as in `trace`; and each pixel is averaged with its neighbours on the same
//! surface (`SMOOTHING_RADIUS`), against the speckle of one sample of each choice. With
//! `Raycaster::occlusion`, a ray a pixel (the material's own, short) finds what hides the
//! ambient light, averaged over a few pixels. Measured against path-traced references (256
//! samples) by `rays raycast --compare`, mean FLIP error, the headlight's then lit's, and the
//! time of a frame at 480 x 270 or so on four cores:
//!
//! | scene | headlight | lit | with occlusion | ms headlight, lit |
//! |---|---|---|---|---|
//! | `benchmarks/teapot-sky` | 0.589 | 0.128 | 0.102 | 23, 17 |
//! | `benchmarks/glossy-sun` | 0.214 | 0.093 | 0.102 | 28, 22 |
//! | `benchmarks/lamps` | 0.455 | 0.161 | 0.165 | 26, 30 |
//! | `demo` | 0.393 | 0.045 | 0.049 | 46, 36 |
//! | `scenes/displaced-terrain` | 0.548 | 0.129 | 0.126 | 1510, 1615 |
//! | `scenes/forest-aerial` | 0.486 | 0.113 | 0.145 | 379, 393 |
//! | `scenes/ocean-boat` | 0.138 | 0.105 | 0.107 | 36, 35 |
//!
//! Occlusion costs about a quarter more and helps only where things hide each other's sky
//! nearby (the floor about the teapot); in a forest it darkens the canopy that the path
//! tracer's bounces between leaves keep bright. What is left: a forest's canopy is a fifth too
//! dark (light scattered among its leaves), the speckle of choosing among many lights (lamps),
//! and what the probe at the eye can't know of shade elsewhere.
//!
//! Every pixel draws the same random numbers every time (`primary_ray` seeds them by its
//! index), so a still camera gives a still image and the same click picks the same thing,
//! whatever the lens.
use crate::camera::Camera;
use crate::color::Color;
use crate::geometry::seed_rand;
use crate::ray::Ray;
use crate::scene::Scene;
use crate::shapes::geometry::Geometry as _;

/// How the raycaster turns what a camera ray hits into a colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Shading {
    /// The surface's own answer to the ray (emission, the direct light it sampled, and
    /// anything that ends a path, such as the sky), with the light a bounce would have gathered
    /// replaced by a headlight: brighter where the surface faces the viewer. Linear radiance,
    /// encoded with the scene's `output` like the path tracer's picture.
    #[default]
    Headlight,
    /// As `Headlight`, but greyed, with what is seen at a level of detail (a forest's trees,
    /// `shapes::lod`) coloured by its level: red at full detail, then orange, yellow, green,
    /// cyan, blue, violet and magenta as detail is dropped (`LEVEL_COLOURS`), so that a camera
    /// path's frames show the levels changing (`rays raycast --shading lod --frames`).
    Lod,
    /// Towards the path tracer's picture at the raycaster's cost: each surface's own direct
    /// light (what its material samples), with the light a bounce would have gathered taken
    /// from what arrives at the camera from every direction (`Ambient`: the sky, and surfaces
    /// lit by their direct light, so the ground's bounce and a room's walls count), looked up
    /// by the surface's normal; mirrors, glass and water followed a few bounces; and the air in
    /// front of what is hit, as the path tracer's aerial perspective.
    Lit,
}

impl Shading {
    /// Every shading's name, as `parse` takes it.
    pub const NAMES: &'static [&'static str] = &["headlight", "lod", "lit"];

    /// The shading of this name, if there is one.
    pub fn parse(name: &str) -> Option<Shading> {
        match name {
            "headlight" => Some(Shading::Headlight),
            "lod" => Some(Shading::Lod),
            "lit" => Some(Shading::Lit),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Shading::Headlight => "headlight",
            Shading::Lod => "lod",
            Shading::Lit => "lit",
        }
    }
}

/// A raycaster: how it shades. It holds no scene, so one serves any scene and camera.
#[derive(Debug, Clone, Copy, Default)]
pub struct Raycaster {
    pub shading: Shading,
    /// Dice displaced terrain for the view as a render would (slower, and building more of
    /// the scene as it looks), rather than seeing its heightmap's cells (`seen_roughly`).
    pub diced: bool,
    /// In `Shading::Lit`, a ray a pixel to find what hides each surface's ambient light (a
    /// quarter slower; closer where things shade each other's sky, as under a teapot).
    pub occlusion: bool,
}

impl Raycaster {
    pub fn new(shading: Shading) -> Raycaster {
        Raycaster { shading, diced: false, occlusion: false }
    }

    /// The scene's camera ray through pixel (x, y) of an image `cols` by `rows` pixels, row 0
    /// at the top, whatever the scene's own size. Seeds the random numbers by the pixel, so it
    /// is the same ray every time.
    pub fn primary_ray(scene: &Scene, cols: usize, rows: usize, x: usize, y: usize) -> Ray {
        let (w, h) = (cols as f64, rows as f64);
        seed_rand(0, (y * cols + x) as u64);
        // The camera's rows run from the bottom; images' from the top.
        scene.camera.get_ray(x as f64 / w, (rows - 1 - y) as f64 / h, 0.5 / w, 0.5 / h)
    }

    /// The colour seen along one ray.
    pub fn cast(&self, r: &Ray, scene: &Scene) -> Color {
        self.seen(|| self.shade(r, scene))
    }

    /// `cast`, within `seen_roughly`.
    fn shade(&self, r: &Ray, scene: &Scene) -> Color {
        match self.shading {
            Shading::Headlight => headlight(r, scene, None),
            Shading::Lod => lod(r, scene, None),
            Shading::Lit => lit(r, scene, None),
        }
    }

    /// The colour of pixel (x, y), whose ray is `r`, within `seen_roughly`; `sky` the frame's
    /// lattice of the sky.
    fn pixel(&self, r: &Ray, x: usize, y: usize, sky: &mut SkyLattice, scene: &Scene) -> Color {
        match self.shading {
            Shading::Headlight => headlight(r, scene, Some((x, y, sky))),
            Shading::Lod => lod(r, scene, Some((x, y, sky))),
            Shading::Lit => lit(r, scene, Some((x, y, sky))),
        }
    }

    /// Render rows `y0 .. y1` of an image `cols` by `rows` pixels, three `f32`s a pixel into
    /// `out`, which holds `(y1 - y0) * cols * 3` values.
    pub fn render_rows(&self, scene: &Scene, cols: usize, rows: usize, y0: usize, y1: usize, out: &mut [f32]) {
        if self.shading == Shading::Lit {
            return self.seen(|| lit_rows(scene, cols, rows, y0, y1, self.occlusion, out));
        }
        self.seen(|| {
            let mut sky = SkyLattice::new(scene, cols, rows);
            for (row, y) in (y0 .. y1.min(rows)).enumerate() {
                for x in 0 .. cols {
                    let r = Self::primary_ray(scene, cols, rows, x, y);
                    let c = self.pixel(&r, x, y, &mut sky, scene).ignore_nan();
                    let i = (row * cols + x) * 3;
                    out[i] = c.rgb.x as f32;
                    out[i + 1] = c.rgb.y as f32;
                    out[i + 2] = c.rgb.z as f32;
                }
            }
        })
    }

    /// Run `f` seeing the scene roughly (`seen_roughly`) unless `diced`.
    fn seen<T>(&self, f: impl FnOnce() -> T) -> T {
        if self.diced { f() } else { seen_roughly(f) }
    }

    /// The object seen at pixel (x, y) of the scene's own image, from the top left: its index
    /// in the scene file's `objects` list. None for the background, or an object with no entry
    /// of its own.
    pub fn pick(scene: &Scene, x: usize, y: usize) -> Option<usize> {
        let (w, h) = (scene.image.width, scene.image.height);
        if x >= w || y >= h {
            return None;
        }
        let r = Self::primary_ray(scene, w, h, x, y);
        let hit = seen_roughly(|| scene.objects.nearest_intersection(&r, f64::INFINITY, 0.))?;
        scene.source_index(hit.object)
    }
}

/// A camera path of `frames` cameras from the scene file's `camera` (its JSON, variables
/// substituted): turned `orbit` degrees about the vertical through its `lookat` by the last,
/// and brought `dolly` times its distance from it (so 0.1 flies in tenfold, 4 backs off), by
/// equal ratios a frame, as levels of detail change by doublings of distance. Each frame's
/// camera is the scene's but for its `location`.
pub fn camera_path(camera: &serde_json::Value, frames: usize, orbit: f64, dolly: f64) -> Vec<serde_json::Value> {
    let v = |k: &str| crate::scenefile::SceneFile::parse_vec3(&camera[k]);
    let (from, at) = (v("location"), v("lookat"));
    (0 .. frames.max(1)).map(|k| {
        let t = if frames > 1 { k as f64 / (frames - 1) as f64 } else { 0. };
        let (s, c) = (orbit.to_radians() * t).sin_cos();
        let d = (from - at) * dolly.max(1e-6).powf(t);
        let eye = at + crate::na::Vector3::new(d.x * c - d.z * s, d.y, d.x * s + d.z * c);
        let mut cam = camera.clone();
        cam["location"] = serde_json::json!([eye.x, eye.y, eye.z]);
        cam
    }).collect()
}

/// A whole frame `cols` by `rows` from the scene's camera, on every thread, in bands of rows:
/// linear, three `f32`s a pixel, rows from the top, as `render_rows` writes them.
pub fn render_frame(rc: &Raycaster, scene: &Scene, cols: usize, rows: usize) -> Vec<f32> {
    use rayon::prelude::*;
    // A multiple of the sky's lattice, so each band's sky starts on its points.
    let band = 4 * SKY_STEP;
    let mut out = vec![0f32; cols * rows * 3];
    out.par_chunks_mut(band * cols * 3).enumerate().for_each(|(i, chunk)| {
        let y0 = i * band;
        rc.render_rows(scene, cols, rows, y0, (y0 + band).min(rows), chunk);
    });
    out
}

/// Run `f` seeing the scene as built, without building more of it (see the module's notes).
fn seen_roughly<T>(f: impl FnOnce() -> T) -> T {
    crate::shapes::displaced::roughly(f)
}

/// Pixels apart, across and down, of the points the sky is evaluated at (`SkyLattice`).
const SKY_STEP: usize = 4;

/// The sky of one frame, evaluated only every `SKY_STEP` pixels across and down and
/// interpolated between: it changes slowly across the image, and each evaluation integrates
/// the atmosphere along the ray, which was as costly as shading the ground. The lattice's
/// points are the frame's, whatever rows are being rendered, so bands of rows rendered apart
/// meet without seams. A sun's disc is softened to a few pixels.
struct SkyLattice<'s> {
    scene: &'s Scene,
    cols: usize,
    rows: usize,
    /// By lattice point and the sky object's address: its colour, or None where it can't be
    /// found (then the pixel is evaluated itself).
    seen: std::collections::HashMap<(usize, usize, usize), Option<Color>>,
}

impl<'s> SkyLattice<'s> {
    fn new(scene: &'s Scene, cols: usize, rows: usize) -> SkyLattice<'s> {
        SkyLattice { scene, cols, rows, seen: Default::default() }
    }

    /// The sky `object` at pixel (x, y), interpolated from the lattice's points around it.
    fn at(&mut self, x: usize, y: usize, object: &crate::sceneobject::SceneObject) -> Option<Color> {
        let span = |v: usize, n: usize| {
            let v0 = v - v % SKY_STEP;
            let v1 = (v0 + SKY_STEP).min(n - 1);
            (v0, v1, if v1 > v0 { (v - v0) as f64 / (v1 - v0) as f64 } else { 0. })
        };
        let (x0, x1, fx) = span(x, self.cols);
        let (y0, y1, fy) = span(y, self.rows);
        let mut corner = |cx: usize, cy: usize| -> Option<Color> {
            let key = (cx, cy, object as *const _ as usize);
            if let Some(c) = self.seen.get(&key) { return *c; }
            let c = Self::evaluate(self.scene, self.cols, self.rows, cx, cy, object);
            self.seen.insert(key, c);
            c
        };
        let top = corner(x0, y0)? * (1. - fx) + corner(x1, y0)? * fx;
        let bottom = corner(x0, y1)? * (1. - fx) + corner(x1, y1)? * fx;
        Some(top * (1. - fy) + bottom * fy)
    }

    /// The sky `object` along the ray through pixel (x, y), whatever is in front of it there.
    fn evaluate(scene: &Scene, cols: usize, rows: usize, x: usize, y: usize, object: &crate::sceneobject::SceneObject) -> Option<Color> {
        use crate::shapes::geometry::Geometry as _;
        let r = Raycaster::primary_ray(scene, cols, rows, x, y);
        let raw = object.intersects_beyond(&r, 0.)?;
        let hit = crate::intersection::Intersection { dist: raw.dist, point: raw.point, normal: raw.normal, face: raw.face, object, part: raw.part };
        let i = object.medium.material_at(hit.point).scatter(&r, &hit, scene);
        i.ray.is_none().then(|| i.emit + i.attenuate)
    }
}

/// `Shading::Headlight`. `lattice`, the pixel and the frame's sky, to take the sky from.
fn headlight(r: &Ray, s: &Scene, lattice: Option<(usize, usize, &mut SkyLattice)>) -> Color {
    // As `trace` begins a path: nothing carried over from the last one.
    crate::path::begin();
    let Some(hit) = s.objects.nearest_intersection(r, f64::INFINITY, 0f64) else {
        return s.render.background.radiance(&r.rd);
    };
    headlight_at(r, s, hit, lattice)
}

/// The colours of the levels of detail in `Shading::Lod`, from full detail (level 0) on;
/// levels beyond are the last.
pub const LEVEL_COLOURS: [[f64; 3]; 9] = [
    [0.90, 0.10, 0.08], [0.95, 0.45, 0.05], [0.95, 0.85, 0.10], [0.55, 0.85, 0.15], [0.10, 0.70, 0.25],
    [0.10, 0.75, 0.80], [0.15, 0.35, 0.95], [0.50, 0.25, 0.90], [0.85, 0.20, 0.75],
];

/// `Shading::Lod`: the headlight's picture in grey, but for what is seen at a level of detail,
/// coloured by its level and as bright as it is lit, three times over so it stands out.
fn lod(r: &Ray, s: &Scene, lattice: Option<(usize, usize, &mut SkyLattice)>) -> Color {
    crate::path::begin();
    let Some(hit) = s.objects.nearest_intersection(r, f64::INFINITY, 0f64) else {
        return s.render.background.radiance(&r.rd);
    };
    let object = hit.object;
    // (Just beyond the hit, so the same surface is found again.)
    let level = object.level_of_detail(r, 0., hit.dist * (1. + 1e-9) + 1e-9);
    let lit = headlight_at(r, s, hit, lattice);
    let luminance = |c: [f64; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let y = luminance([lit.rgb.x, lit.rgb.y, lit.rgb.z]).max(0.);
    match level {
        None => Color::new(y, y, y),
        Some(level) => {
            let c = LEVEL_COLOURS[level.min(LEVEL_COLOURS.len() - 1)];
            let k = 3. * y / luminance(c);
            Color::new(c[0] * k, c[1] * k, c[2] * k)
        },
    }
}

/// `headlight` once the ray's nearest `hit` is found.
fn headlight_at(r: &Ray, s: &Scene, hit: crate::intersection::Intersection, lattice: Option<(usize, usize, &mut SkyLattice)>) -> Color {
    if let Some((x, y, sky)) = lattice
        && hit.object.medium.material_at(hit.point).is_sky()
        && let Some(c) = sky.at(x, y, hit.object) {
        return c;
    }
    let facing = hit.facing_normal(r);
    let mut biased = hit;
    biased.point = hit.point + facing * s.render.shadow_bias;
    let medium = &hit.object.medium;
    let medium = medium.part(hit.part).unwrap_or(&**medium);
    let shaded = crate::trace::shading(r, medium, &biased, s);
    let interaction = medium.material_at(biased.point).scatter(r, &shaded, s);
    match interaction.ray {
        None => interaction.emit + interaction.attenuate,
        Some(_) => {
            let towards_viewer = shaded.normal.dot(&r.rd.normalize()).abs();
            interaction.emit + interaction.attenuate * (0.15 + 0.35 * towards_viewer)
        },
    }
}

/// How many bounces `Shading::Lit` follows mirrors, glass and water.
const SPECULAR_BOUNCES: usize = 3;

/// `Shading::Lit` for one ray, unfiltered (its ambient light unoccluded). `lattice`, the
/// pixel and the frame's sky, to take the sky from.
fn lit(r: &Ray, s: &Scene, lattice: Option<(usize, usize, &mut SkyLattice)>) -> Color {
    crate::path::begin();
    let ambient = Ambient::of(s);
    crate::material::functions::without_sky_sampling(|| lit_from(r, s, &ambient, lattice, 0, false).total())
}

/// Of the light the occluders of a surface's ambient light pass on, the share of what they
/// hide: the light they reflect of their own, which `Shading::Lit` doesn't shade.
const OCCLUDER_BOUNCE: f64 = 0.25;

/// How far, as a share of a surface's distance from the camera, `Shading::Lit` looks for what
/// hides its ambient light: near the camera, a stone's shadow under a ledge; far off, a
/// valley's under its cliffs.
const OCCLUSION_REACH: f64 = 0.3;

/// Pixels either side over which `Shading::Lit` averages each surface's light, taking out
/// most of the speckle of sampling the lights, a glossy surface's lobes and water's
/// reflection or refraction once a pixel (by depth and normal, so edges stay).
const SMOOTHING_RADIUS: i64 = 1;

/// Pixels either side over which `Shading::Lit` averages its occlusion samples.
const OCCLUSION_RADIUS: i64 = 2;

/// What `lit_from` finds along a camera ray: the light it sees but for the ambient light it
/// passes on, which is apart so its occlusion can be filtered across pixels.
#[derive(Clone, Copy)]
struct LitSample {
    rest: Color,
    /// The ambient light passed on, unoccluded.
    ambient: Color,
    /// Whether the occlusion ray got out (1) or not (0); NaN where none was cast.
    open: f32,
    /// The distance to the surface and the normal facing the camera, to filter by.
    depth: f32,
    normal: [f32; 3],
}

impl LitSample {
    fn of(c: Color) -> LitSample {
        LitSample { rest: c, ambient: Color::black(), open: f32::NAN, depth: f32::INFINITY, normal: [0.; 3] }
    }

    /// Unoccluded.
    fn total(&self) -> Color {
        self.rest + self.ambient
    }
}

/// `Shading::Lit`'s rows `y0 .. y1` of an image `cols` by `rows`, as `render_rows`: each pixel
/// a ray and its surface's occlusion sample, then the samples averaged over nearby pixels of
/// the same surface (by depth and normal) to darken the ambient light.
fn lit_rows(s: &Scene, cols: usize, rows: usize, y0: usize, y1: usize, occlusion: bool, out: &mut [f32]) {
    let y1 = y1.min(rows);
    let ambient = Ambient::of(s);
    let mut sky = SkyLattice::new(s, cols, rows);
    let samples: Vec<LitSample> = crate::material::functions::without_sky_sampling(|| {
        let mut v = Vec::with_capacity((y1 - y0) * cols);
        for y in y0 .. y1 {
            for x in 0 .. cols {
                let r = Raycaster::primary_ray(s, cols, rows, x, y);
                crate::path::begin();
                v.push(lit_from(&r, s, &ambient, Some((x, y, &mut sky)), 0, occlusion));
            }
        }
        v
    });
    // Each pixel's light, its ambient light darkened by the occlusion its surface's samples
    // nearby found; then that averaged over its neighbours on the same surface.
    let lit: Vec<Color> = (0 .. samples.len()).map(|k| {
        let p = &samples[k];
        let mut c = p.rest;
        if p.ambient.rgb.max() > 0. {
            let (mut sum, mut weight) = (0., 0.);
            alike(&samples, cols, k, OCCLUSION_RADIUS, |q, w| if !samples[q].open.is_nan() {
                sum += w * samples[q].open as f64;
                weight += w;
            });
            let open = if weight > 0. { sum / weight } else { 1. };
            c = c + p.ambient * (open + (1. - open) * OCCLUDER_BOUNCE);
        }
        c.ignore_nan()
    }).collect();
    for (k, p) in samples.iter().enumerate() {
        let c = if p.depth.is_finite() {
            let (mut sum, mut weight) = (Color::black(), 0.);
            alike(&samples, cols, k, SMOOTHING_RADIUS, |q, w| {
                sum = sum + lit[q] * w;
                weight += w;
            });
            if weight > 0. { sum * (1. / weight) } else { lit[k] }
        } else {
            lit[k]
        };
        out[k * 3] = c.rgb.x as f32;
        out[k * 3 + 1] = c.rgb.y as f32;
        out[k * 3 + 2] = c.rgb.z as f32;
    }
}

/// Each sample within `radius` pixels of sample `k` (itself too) in rows `cols` wide, with its
/// weight as being of the same surface: by how alike their normals and distances are.
fn alike(samples: &[LitSample], cols: usize, k: usize, radius: i64, mut each: impl FnMut(usize, f64)) {
    let p = &samples[k];
    if !p.depth.is_finite() { return; }
    let rows = (samples.len() / cols) as i64;
    let (x, y) = ((k % cols) as i64, (k / cols) as i64);
    let n = p.normal;
    for yy in (y - radius).max(0) ..= (y + radius).min(rows - 1) {
        for xx in (x - radius).max(0) ..= (x + radius).min(cols as i64 - 1) {
            let q = yy as usize * cols + xx as usize;
            let m = samples[q].normal;
            if !samples[q].depth.is_finite() { continue; }
            let facing = (n[0] * m[0] + n[1] * m[1] + n[2] * m[2]).max(0.) as f64;
            let apart = ((samples[q].depth - p.depth).abs() / (0.05 * p.depth)) as f64;
            each(q, facing.powi(8) * (-apart).exp());
        }
    }
}

/// What `lit` sees along `r`, `depth` specular bounces from the camera; with `occlusion`, a
/// ray to sample what hides a diffuse surface's ambient light.
fn lit_from(r: &Ray, s: &Scene, ambient: &Ambient, lattice: Option<(usize, usize, &mut SkyLattice)>, depth: usize, occlusion: bool) -> LitSample {
    let d = r.rd.normalize();
    let sun_disc = || s.sun.as_ref().map_or(Color::black(), |sun| sun.disc_radiance(&r.ro, &d));
    let Some(hit) = s.objects.nearest_intersection(r, f64::INFINITY, 0f64) else {
        return LitSample::of(s.render.background.radiance(&r.rd) + sun_disc());
    };
    let material = hit.object.medium.material_at(hit.point);
    if material.is_sky() {
        // The frame's lattice softens the sun's disc itself.
        if let Some((x, y, sky)) = lattice
            && let Some(c) = sky.at(x, y, hit.object) {
            return LitSample::of(c);
        }
        let i = material.scatter(r, &hit, s);
        return LitSample::of(i.emit + i.attenuate + sun_disc());
    }
    let dist = hit.dist;
    let mut biased = hit;
    biased.point = hit.point + hit.facing_normal(r) * s.render.shadow_bias.max(hit.spawn_offset());
    let medium = &hit.object.medium;
    let medium = medium.part(hit.part).unwrap_or(&**medium);
    let shaded = crate::trace::shading(r, medium, &biased, s);
    let i = medium.material_at(biased.point).scatter(r, &shaded, s);
    let facing = if shaded.normal.dot(&r.rd) < 0. { shaded.normal } else { -shaded.normal };
    let surface = |c: Color| LitSample { depth: dist as f32, normal: [facing.x as f32, facing.y as f32, facing.z as f32], ..LitSample::of(c) };
    let mut sample = match i.ray {
        None => surface(i.emit + i.attenuate),
        // Mirrors, glass, water and polished surfaces: what they show.
        Some(next) if narrow(i.light_sampling) && depth < SPECULAR_BOUNCES =>
            surface(i.emit + i.attenuate * lit_from(&next, s, ambient, None, depth + 1, false).total()),
        Some(next) => {
            // The side the material sent its ray to: the front for most, the back for light
            // through a leaf.
            let n = if shaded.normal.dot(&next.rd) > 0. { shaded.normal } else { -shaded.normal };
            // The material's own ray, drawn as a diffuse surface's light arrives (by the cosine).
            let open = if occlusion {
                let ray = Ray { ro: next.ro, rd: next.rd.normalize() };
                if s.objects.occluded(&ray, OCCLUSION_REACH * dist, 0.) { 0. } else { 1. }
            } else {
                f32::NAN
            };
            LitSample { ambient: i.attenuate * ambient.radiance(&n), open, ..surface(i.emit) }
        },
    };
    if let Some(sky) = &s.atmosphere && dist > crate::trace::AERIAL_PERSPECTIVE_FROM && dist < crate::light::SUN_SHADOW_DISTANCE {
        let (transmittance, inscattered) = sky.segment(&r.ro, &d, dist);
        sample.rest = sample.rest * transmittance + Color { rgb: inscattered };
        sample.ambient = sample.ambient * transmittance;
    }
    sample
}

/// Above this density (per steradian) of the direction a material chose, `Shading::Lit` follows
/// its ray rather than taking the ambient light: a lobe narrower than a quarter of a steradian,
/// where a diffuse surface's density is at most 1 / π.
const NARROW_LOBE: f64 = 4.;

/// Whether a vertex's scattered ray, as it sampled the lights, was drawn from a narrow lobe: a
/// mirror's or glass's (no light sampling) or a polished surface's.
fn narrow(sampling: crate::material::model::LightSampling) -> bool {
    use crate::material::model::LightSampling;
    match sampling {
        LightSampling::None => true,
        LightSampling::MIS { bsdf_pdf } => bsdf_pdf > NARROW_LOBE,
        _ => false,
    }
}

/// The light arriving at the camera from every direction, as the mean radiance a diffuse
/// surface facing each way would gather (irradiance over π), for `Shading::Lit`: a probe of
/// rays from the eye over the sphere, each seeing the sky, or a surface lit by its own direct
/// light and the sky's share of this (one bounce), convolved with the cosine into a table by
/// normal. Taken at the eye, it knows nothing of what shades a surface elsewhere (under a
/// tree, in a crevice), but it has the sky's colour and the ground's bounce.
pub struct Ambient {
    /// By normal, in latitude (from straight up) and longitude cells.
    table: Vec<Color>,
}

/// How many times light bounces between the surfaces the probe sees.
const PROBE_BOUNCES: usize = 4;

/// The probe's directions: latitude by longitude.
const PROBE: (usize, usize) = (32, 64);
/// The table's normals: latitude by longitude.
const TABLE: (usize, usize) = (16, 32);

impl Ambient {
    /// The scene's, for its camera: kept while the scene and the eye are the same.
    /// Leaves this thread's random numbers as they were: it is asked for pixel by pixel, after
    /// each is seeded.
    pub fn of(s: &Scene) -> std::sync::Arc<Ambient> {
        let (rng, sampler) = crate::geometry::rand_state();
        let a = Ambient::kept(s);
        crate::geometry::restore_rand(rng, sampler);
        a
    }

    fn kept(s: &Scene) -> std::sync::Arc<Ambient> {
        use std::sync::{Arc, Mutex, OnceLock};
        type Kept = ((usize, [u64; 3]), Arc<OnceLock<Arc<Ambient>>>);
        static KEPT: Mutex<Option<Kept>> = Mutex::new(None);
        let eye = Raycaster::primary_ray(s, 1, 1, 0, 0).ro;
        let key = (s as *const Scene as usize, [eye.x.to_bits(), eye.y.to_bits(), eye.z.to_bits()]);
        // The cell is shared under the lock, and filled outside it: the bands of a frame,
        // rendered together, wait for one probe.
        let cell = {
            let mut kept = KEPT.lock().unwrap();
            match &*kept {
                Some((k, cell)) if *k == key => cell.clone(),
                _ => {
                    let cell = Arc::new(OnceLock::new());
                    *kept = Some((key, cell.clone()));
                    cell
                },
            }
        };
        cell.get_or_init(|| Arc::new(Ambient::probe(s, &eye))).clone()
    }

    /// The unit direction at latitude `lat` (from +y) and longitude `lon`, in radians.
    fn direction(lat: f64, lon: f64) -> crate::na::Vector3<f64> {
        crate::na::Vector3::new(lat.sin() * lon.cos(), lat.cos(), lat.sin() * lon.sin())
    }

    fn probe(s: &Scene, eye: &crate::na::Vector3<f64>) -> Ambient {
        use rayon::prelude::*;
        use std::f64::consts::PI;
        let (rows, cols) = PROBE;
        // Each direction: its solid angle, and what is seen there: the sky's light, or a
        // surface's own (direct) light, what it passes on of light arriving and its normal.
        let seen: Vec<_> = (0 .. rows * cols).into_par_iter().map(|k| crate::material::functions::without_sky_sampling(|| {
            let (i, j) = (k / cols, k % cols);
            let (lat, lon) = ((i as f64 + 0.5) * PI / rows as f64, (j as f64 + 0.5) * 2. * PI / cols as f64);
            let d = Ambient::direction(lat, lon);
            let area = lat.sin() * (PI / rows as f64) * (2. * PI / cols as f64);
            seed_rand(1, k as u64);
            crate::path::begin();
            let r = Ray { ro: *eye, rd: d };
            let seen = match s.objects.nearest_intersection(&r, f64::INFINITY, 0f64) {
                None => (s.render.background.radiance(&d), Color::black(), None),
                Some(mut hit) => {
                    let n = if hit.normal.dot(&d) < 0. { hit.normal } else { -hit.normal };
                    hit.point += n * s.render.shadow_bias.max(hit.spawn_offset());
                    let material = hit.object.medium.material_at(hit.point);
                    let i = material.scatter(&r, &hit, s);
                    if material.is_sky() || i.ray.is_none() {
                        (i.emit + i.attenuate, Color::black(), None)
                    } else {
                        // Its own light, and what it passes on of the light arriving.
                        (i.emit, i.attenuate, Some(n))
                    }
                },
            };
            (d, area, seen)
        })).collect();
        let convolve = |radiance: &(dyn Fn(usize) -> Color + Sync)| -> Vec<Color> {
            let (rows, cols) = TABLE;
            (0 .. rows * cols).into_par_iter().map(|k| {
                let (i, j) = (k / cols, k % cols);
                let n = Ambient::direction((i as f64 + 0.5) * PI / rows as f64, (j as f64 + 0.5) * 2. * PI / cols as f64);
                let mut e = Color::black();
                for (m, (d, area, _)) in seen.iter().enumerate() {
                    let c = n.dot(d);
                    if c > 0. { e = e + radiance(m) * (c * area); }
                }
                e * (1. / PI)
            }).collect()
        };
        // The sky alone, then the surfaces lit by it as well as by their own light, and again
        // by that, bounce after bounce.
        let sky = Ambient { table: convolve(&|m| match &seen[m].2 { (c, _, None) => *c, _ => Color::black() }) };
        let mut lit = Ambient { table: sky.table.clone() };
        for _ in 0 .. PROBE_BOUNCES {
            lit = Ambient { table: convolve(&|m| match &seen[m].2 {
                (c, _, None) => *c,
                (emit, attenuate, Some(n)) => *emit + *attenuate * lit.radiance(n),
            }) };
        }
        let table = lit.table;
        Ambient { table }
    }

    /// The mean radiance arriving at a diffuse surface facing unit `n`.
    pub fn radiance(&self, n: &crate::na::Vector3<f64>) -> Color {
        use std::f64::consts::PI;
        let (rows, cols) = TABLE;
        let lat = n.y.clamp(-1., 1.).acos() / PI * rows as f64 - 0.5;
        let lon = n.z.atan2(n.x).rem_euclid(2. * PI) / (2. * PI) * cols as f64 - 0.5;
        let (i0, fi) = (lat.floor(), lat - lat.floor());
        let (j0, fj) = (lon.floor(), lon - lon.floor());
        let at = |i: f64, j: f64| {
            let i = (i.max(0.) as usize).min(rows - 1);
            let j = (j.rem_euclid(cols as f64) as usize) % cols;
            self.table[i * cols + j]
        };
        (at(i0, j0) * (1. - fj) + at(i0, j0 + 1.) * fj) * (1. - fi) + (at(i0 + 1., j0) * (1. - fj) + at(i0 + 1., j0 + 1.) * fj) * fi
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::tests::{turn, SCENE};
    use crate::preview::Preview;

    /// A plane of `albedo` under a uniform `background` and no lights, seen from above.
    fn plane_under_sky(albedo: f64, background: f64) -> Scene {
        crate::scenefile::SceneFile::from_string(format!(r#"{{
            "width": 8, "height": 6, "chunk_size": 2, "supersamples": 1, "samples_per_chunk": 1,
            "shadow_bias": 0.0001, "background": [{b}, {b}, {b}], "max_depth": 4,
            "camera": {{ "location": [0, 1, -1], "lookat": [0, 0, 0], "up": [0, 1, 0], "angle": 0.5 }},
            "materials": {{ "M": {{ "type": "lambertian", "albedo": [{a}, {a}, {a}] }} }}, "media": {{}}, "variables": {{}},
            "objects": [ {{ "type": "plane", "y": 0, "material": "M" }} ]
        }}"#, a = albedo, b = background))
    }

    /// Under a sky of the same radiance everywhere, a surface facing any way gathers that
    /// radiance, whatever the probe's cells.
    #[test]
    fn test_ambient_light_of_a_uniform_sky_is_its_radiance() {
        let s = crate::scenefile::SceneFile::from_string(r#"{
            "width": 4, "height": 4, "background": [0.5, 0.25, 1],
            "camera": { "location": [0, 0, 0], "lookat": [0, 0, 1], "up": [0, 1, 0], "angle": 0.5 },
            "materials": {}, "media": {}, "variables": {}, "objects": []
        }"#.to_string());
        let a = Ambient::of(&s);
        for n in [[0., 1., 0.], [0., -1., 0.], [1., 0., 0.], [0.3, -0.5, 0.8]] {
            let c = a.radiance(&crate::na::Vector3::new(n[0], n[1], n[2]).normalize());
            for (got, want) in c.rgb.iter().zip([0.5, 0.25, 1.]) {
                assert!((got - want).abs() < 0.01 * want, "{:?} facing {:?}", c, n);
            }
        }
    }

    /// Lit by a uniform sky alone, a diffuse plane is its albedo times the sky, as the path
    /// tracer would have it: the ambient light, without the headlight's guess.
    #[test]
    fn test_lit_shades_a_plane_under_the_sky_as_the_path_tracer() {
        let s = plane_under_sky(0.5, 1.);
        let (cols, rows) = (8, 6);
        let mut out = vec![0f32; cols * rows * 3];
        Raycaster::new(Shading::Lit).render_rows(&s, cols, rows, 0, rows, &mut out);
        for v in out {
            assert!((v - 0.5).abs() < 0.01, "{}", v);
        }
    }

    #[test]
    fn test_every_shading_is_named() {
        for name in Shading::NAMES {
            assert_eq!(Shading::parse(name).map(Shading::name), Some(*name));
        }
        assert_eq!(Shading::parse(Shading::default().name()), Some(Shading::default()));
        assert_eq!(Shading::parse("nonsense"), None);
    }

    /// Rows rendered in bands are the image rendered at once, and render again the same.
    #[test]
    fn test_raycast_shows_the_scene_at_any_size() {
        let _turn = turn();
        let p = Preview::new(SCENE);
        let rc = Raycaster::default();
        let (cols, rows) = (6, 4);
        let mut out = vec![0f32; cols * rows * 3];
        rc.render_rows(&p.scene, cols, rows, 0, 2, &mut out[.. cols * 2 * 3]);
        rc.render_rows(&p.scene, cols, rows, 2, 4, &mut out[cols * 2 * 3 ..]);
        let mut again = vec![0f32; cols * rows * 3];
        rc.render_rows(&p.scene, cols, rows, 0, rows, &mut again);
        assert_eq!(out, again);
        let px = |x: usize, y: usize| &out[(y * cols + x) * 3 .. (y * cols + x) * 3 + 3];
        // Sky at the top, lit ground at the bottom, and they differ.
        assert!(px(0, 0).iter().all(|v| *v > 0.) && px(0, 3).iter().all(|v| *v > 0.));
        assert_ne!(px(0, 0), px(0, 3));
    }

    /// A camera path starts at the scene's camera and ends turned and moved as asked.
    #[test]
    fn test_a_camera_path_orbits_and_dollies() {
        let camera = serde_json::json!({ "location": [0, 2, 10], "lookat": [0, 2, 0], "angle": 0.5 });
        let path = camera_path(&camera, 5, 90., 0.5);
        assert_eq!(path.len(), 5);
        let eye = |k: usize| crate::scenefile::SceneFile::parse_vec3(&path[k]["location"]);
        assert!((eye(0) - crate::na::Vector3::new(0., 2., 10.)).norm() < 1e-9);
        // A quarter turn, at half the distance.
        assert!((eye(4) - crate::na::Vector3::new(-5., 2., 0.)).norm() < 1e-9, "{}", eye(4));
        assert_eq!(path[4]["lookat"], camera["lookat"]);
        let still = &camera_path(&camera, 1, 90., 0.5)[0];
        assert_eq!(crate::scenefile::SceneFile::parse_vec3(&still["location"]), eye(0));
    }

    /// A whole frame on every thread is the rows rendered at once.
    #[test]
    fn test_a_frame_is_its_rows() {
        let _turn = turn();
        let p = Preview::new(SCENE);
        let rc = Raycaster::new(Shading::Lod);
        let (cols, rows) = (7, 37);
        let mut rows_at_once = vec![0f32; cols * rows * 3];
        rc.render_rows(&p.scene, cols, rows, 0, rows, &mut rows_at_once);
        assert_eq!(render_frame(&rc, &p.scene, cols, rows), rows_at_once);
    }

    #[test]
    fn test_pick_is_off_the_image_for_nothing() {
        let _turn = turn();
        let p = Preview::new(SCENE);
        assert_eq!(Raycaster::pick(&p.scene, 6, 3), Some(2));
        assert_eq!(Raycaster::pick(&p.scene, p.width(), 0), None);
    }

    /// What the raycaster costs on a scene, and what it shows: `RAYS_SCENE=<scene file>`
    /// (`RAYS_RAYCAST_OUT=<dir>` writes the frames as PNGs; `RAYS_RAYCAST_WIDTH`, default 240).
    /// Builds the scene, then raycasts on one thread, as a browser worker does, from the
    /// scene's camera and orbited about its `lookat`, timing the hits alone and the whole.
    /// `cargo test --release --lib measure_raycast -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn measure_raycast() {
        use crate::scenefile::{Overrides, SceneFile};
        let Ok(path) = std::env::var("RAYS_SCENE") else { return };
        let out = std::env::var("RAYS_RAYCAST_OUT").ok();
        let cols: usize = std::env::var("RAYS_RAYCAST_WIDTH").ok().and_then(|w| w.parse().ok()).unwrap_or(240);
        let t = web_time::Instant::now();
        let mut scene = SceneFile::from_file(&path, &Overrides::default());
        println!("{}: built in {:.1} s", path, t.elapsed().as_secs_f64());
        let doc = SceneFile::substitute_variables(SceneFile::read_document(&path).unwrap()).unwrap();
        let camera = doc["camera"].clone();
        let rows = (cols * scene.image.height / scene.image.width).max(1);
        let v = |k: &str| crate::na::Vector3::new(camera[k][0].as_f64().unwrap(), camera[k][1].as_f64().unwrap(), camera[k][2].as_f64().unwrap());
        let (at, from) = (v("lookat"), v("location"));
        let rc = Raycaster::default();
        for (i, turn) in [0f64, 0.3, -0.6, 1.5].iter().enumerate() {
            // Orbit about the vertical through `lookat`.
            let d = from - at;
            let (s, c) = turn.sin_cos();
            let moved = at + crate::na::Vector3::new(d.x * c - d.z * s, d.y, d.x * s + d.z * c);
            let mut cam = camera.clone();
            cam["location"] = serde_json::json!([moved.x, moved.y, moved.z]);
            scene.camera = SceneFile::parse_camera(cam, scene.image.width as u32, scene.image.height as u32);
            let t = web_time::Instant::now();
            let mut hits = 0;
            for y in 0 .. rows {
                for x in 0 .. cols {
                    let r = Raycaster::primary_ray(&scene, cols, rows, x, y);
                    hits += seen_roughly(|| scene.objects.nearest_intersection(&r, f64::INFINITY, 0.)).is_some() as usize;
                }
            }
            let hit_s = t.elapsed().as_secs_f64();
            if i == 0 {
                // Which objects the hits' time goes to.
                use crate::shapes::geometry::Geometry as _;
                let rays: Vec<Ray> = (0 .. rows * cols).map(|k| Raycaster::primary_ray(&scene, cols, rows, k % cols, k / cols)).collect();
                for o in scene.objects.items.iter().chain(&scene.objects.infinite_items) {
                    let t = web_time::Instant::now();
                    let n = seen_roughly(|| rays.iter().filter(|r| o.intersects_beyond(r, 0.).is_some()).count());
                    println!("    {:>24}: {:6.0} ms, {:3.0}% hit", o.geometry.kind(), t.elapsed().as_secs_f64() * 1e3, 100. * n as f64 / rays.len() as f64);
                }
                // And the shading's, by what was hit.
                let mut by: std::collections::BTreeMap<&str, (f64, usize)> = Default::default();
                for r in &rays {
                    let Some(hit) = seen_roughly(|| scene.objects.nearest_intersection(r, f64::INFINITY, 0.)) else { continue };
                    let t = web_time::Instant::now();
                    rc.cast(r, &scene);
                    let e = by.entry(hit.object.geometry.kind()).or_default();
                    e.0 += t.elapsed().as_secs_f64();
                    e.1 += 1;
                }
                for (kind, (secs, n)) in by {
                    println!("    shading {:>16}: {:6.0} ms over {} pixels ({:.1} µs each)", kind, secs * 1e3, n, secs * 1e6 / n as f64);
                }
            }
            let mut frame = vec![0f32; cols * rows * 3];
            let t = web_time::Instant::now();
            rc.render_rows(&scene, cols, rows, 0, rows, &mut frame);
            let all_s = t.elapsed().as_secs_f64();
            println!("  view {} ({:+.1} rad): {}x{}, {:.0}% hit; hits {:.0} ms, frame {:.0} ms ({:.1} µs/pixel)",
                i, turn, cols, rows, 100. * hits as f64 / (cols * rows) as f64, hit_s * 1e3, all_s * 1e3, all_s * 1e6 / (cols * rows) as f64);
            if let Some(dir) = &out {
                let mut rgba = vec![0u8; cols * rows * 4];
                crate::preview::encode_rgba(&frame, 1., &scene.output, &mut rgba);
                let name = std::path::Path::new(&path).file_stem().unwrap().to_string_lossy().to_string();
                image::save_buffer(format!("{}/{}-{}.png", dir, name, i), &rgba, cols as u32, rows as u32, image::ColorType::Rgba8).unwrap();
            }
        }
    }
}
