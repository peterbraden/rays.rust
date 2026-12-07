//! A path's state on the thread tracing it, gathered in one place.
//!
//! Shapes, materials and media are asked about a ray without being told which path it serves,
//! so what they need to know of the path (its random numbers, its time and wavelengths, what it
//! has done in media) is kept per thread, and each thread traces one path at a time. That state
//! is spread over the modules that read it; this module names all of it (`State`), so that a
//! path can be begun (`begin`), set aside and taken up again (`save`, `restore`) whole, and so
//! that a new piece of it can't be added without being counted here
//! (`test_every_thread_local_is_accounted_for`).
//!
//! The wavefront's host takes up paths the kernels keep (`wavefront::integrator`): what it
//! lends the thread for each is rebuilt from the kernels' record (`PathState`), its flags
//! decoded and encoded back in one place (`kernels::host::Flags`, tested by the round trip),
//! and, for state only the host has, from `HostOnly`, which the host keeps beside the record.
//! The kernels' record stays the truth for what it holds: on the GPU a path takes bounces on
//! the device between the host's visits, which change it.
//!
//! Nothing passes from one vertex to the next through a thread-local: what a vertex sends the
//! next (the probes' shares, whether it sampled the lights) the integrator carries with the
//! ray, as the kernels' record does, and lends to the next vertex only while shading it
//! (`arriving`, `LENT_TO_A_VERTEX`).

use crate::geometry::Pcg32;
use std::cell::Cell;
use crate::sampler::SampleState;
use crate::spectrum::Wavelengths;

/// All of a path's state on this thread.
#[derive(Clone)]
pub struct State {
    /// `rand()`'s generator, and the sampler it draws from while there is one.
    pub rng: Pcg32,
    pub sampler: Option<SampleState>,
    /// The sample's time (`motion::time`).
    pub time: f64,
    /// Its wavelengths in spectral mode (`spectrum::current`).
    pub wavelengths: Option<Wavelengths>,
    /// What it has done in media (`volume::PathMedia`).
    pub media: crate::volume::PathMedia,
    /// Its hero channel and ratios in chromatic media, and their pending collisions.
    pub chroma: crate::volume::chromatic::Chroma,
    /// Whether it has scattered yet, for GGX's regularisation (`ggx::has_scattered`).
    pub scattered: bool,
}

/// Start a new path on this thread: nothing in media, no scattering yet. (Its numbers, time
/// and wavelengths are the sample's, set by whoever starts the sample.)
pub fn begin() {
    crate::volume::begin_path();
    crate::material::ggx::begin_path();
}

/// This thread's path's state, whole.
pub fn save() -> State {
    let (rng, sampler) = crate::geometry::rand_state();
    State {
        rng,
        sampler,
        time: crate::motion::time(),
        wavelengths: crate::spectrum::current(),
        media: crate::volume::save_path(),
        chroma: crate::volume::chromatic::save(),
        scattered: crate::material::ggx::has_scattered(),
    }
}

/// Take up a path as `save` left it.
pub fn restore(s: &State) {
    crate::geometry::restore_rand(s.rng.clone(), s.sampler.clone());
    crate::motion::begin_sample(s.time);
    match s.wavelengths {
        Some(w) => crate::spectrum::begin_sample(w),
        None => {
            crate::spectrum::end_sample();
        }
    }
    crate::volume::restore_path(&s.media);
    crate::volume::chromatic::restore(&s.chroma);
    crate::material::ggx::set_scattered(s.scattered);
}

/// What the wavefront's host keeps of a path beside the kernels' record, because the record
/// has no room for it: its wavelengths in spectral mode (the hero alone once it has passed
/// dispersive glass), and its hero channel and ratios in chromatic media. Scenes that need
/// either are the host's throughout (`FlatScene::all_host`), which the GPU refuses, so on the
/// device this is always as `new` makes it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HostOnly {
    pub wavelengths: Option<Wavelengths>,
    pub chroma: (Option<usize>, [f64; 3]),
}

impl HostOnly {
    pub fn new(wavelengths: Option<Wavelengths>) -> HostOnly {
        HostOnly { wavelengths, chroma: (None, [1.; 3]) }
    }

    /// Lend them to this thread (as `restore` would, for these parts).
    pub fn lend(&self) {
        match self.wavelengths {
            Some(w) => crate::spectrum::begin_sample(w),
            None => {
                crate::spectrum::end_sample();
            }
        }
        crate::volume::chromatic::resume(self.chroma.0, self.chroma.1);
    }
}

/// What the vertex being shaded is told of the one its ray left, which the integrator carries
/// with the ray (in `trace`, as its `prior`; in the kernels, in the path's record) and lends
/// to the vertex while shading it (`arriving`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arriving {
    /// Its share of the sunlight it gathers, and a sea's of the sun's glitter, against the
    /// probes the vertex the ray left sent (`LightSampling::Probed`).
    pub sun_share: f64,
    pub glint_share: f64,
    /// Whether the vertex the ray left sampled the scene's point lights, which count glowing
    /// lava's light (`terrain::eruption::ActiveLava::lights`): not a camera ray, a specular
    /// bounce, or one that sampled only distant lights.
    pub lights_sampled: bool,
}

impl Arriving {
    /// A ray from a vertex that sent no probes and sampled no lights (a camera's).
    pub const NONE: Arriving = Arriving { sun_share: 1., glint_share: 1., lights_sampled: false };

    /// A ray from a vertex that sampled the lights as `prior`.
    pub fn after(prior: crate::material::model::LightSampling) -> Arriving {
        use crate::material::model::LightSampling;
        let (sun_share, glint_share) = match prior {
            LightSampling::Probed { sun_share, glint_share } => (sun_share, glint_share),
            _ => (1., 1.),
        };
        let lights_sampled = matches!(prior, LightSampling::MIS { .. } | LightSampling::Exclusive | LightSampling::Probed { .. });
        Arriving { sun_share, glint_share, lights_sampled }
    }
}

thread_local! {
    /// What the vertex being shaded is told of the one its ray left (`arriving`).
    static ARRIVING: Cell<Arriving> = const { Cell::new(Arriving::NONE) };
}

/// Run `f`, the shading of a vertex, told `what` of the vertex its ray left. Elsewhere a vertex
/// is told `Arriving::NONE`: all of its sunlight and glitter, no lights sampled.
pub fn arriving<R>(what: Arriving, f: impl FnOnce() -> R) -> R {
    let was = ARRIVING.with(|a| a.replace(what));
    let r = f();
    ARRIVING.with(|a| a.set(was));
    r
}

/// The share of the sunlight a vertex in a medium gathers, against the probe the vertex its
/// ray left sent (`VolumeMaterial::sun_probe`).
pub fn sun_share() -> f64 {
    ARRIVING.with(|a| a.get().sun_share)
}

/// The share of the sun's glitter a sea counts, against the glitter probe the vertex its ray
/// left sent (`VolumeMaterial::glitter_probe`).
pub fn glint_share() -> f64 {
    ARRIVING.with(|a| a.get().glint_share)
}

/// Whether the vertex the ray being shaded left sampled the point lights (`Arriving`).
pub fn lights_sampled() -> bool {
    ARRIVING.with(|a| a.get().lights_sampled)
}

thread_local! {
    /// Whether this thread is tracing paths (`Batch`).
    static TRACING: Cell<bool> = const { Cell::new(false) };
}

/// This thread at work on paths, until dropped: an integrator holds one over each unit of work
/// a thread takes up (a batch of paths, a pixel, a host's vertex).
///
/// A path's state is this thread's while it holds one, so nothing a vertex calls may wait on
/// rayon's pool: a thread waiting there takes up other work meanwhile, which may be another
/// batch of paths, whose state would overwrite this one's (and which may wait for the same
/// table, a deadlock). Work a vertex needs done in parallel is done apart from the render's
/// threads (`geometry::build_apart`). Taking up a second batch inside the first is that
/// mistake made, and panics here rather than rendering the wrong picture.
pub struct Batch(());

impl Batch {
    pub fn begin() -> Batch {
        if TRACING.with(|t| t.replace(true)) {
            panic!("a thread took up paths while tracing others: something a vertex calls waited on rayon's pool \
                    (build it apart from the render's threads, `geometry::build_apart`)");
        }
        Batch(())
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        TRACING.with(|t| t.set(false));
    }
}

/// The thread-locals that are a path's state, all in `State`: (file, name).
pub const PATH_STATE: &[(&str, &str)] = &[
    ("src/geometry.rs", "RNG"),
    ("src/geometry.rs", "SOBOL"),
    ("src/motion.rs", "TIME"),
    ("src/spectrum.rs", "CURRENT"),
    ("src/volume.rs", "PATH"),
    ("src/volume.rs", "VERTICES"),
    ("src/volume.rs", "DIFFUSED"),
    ("src/volume.rs", "EQUIANGULAR_RAY"),
    ("src/volume/chromatic.rs", "HERO"),
    ("src/volume/chromatic.rs", "RATIOS"),
    ("src/volume/chromatic.rs", "PENDING"),
    ("src/material/ggx.rs", "PATH_SCATTERED"),
];

/// Thread-locals that the integrator sets from what it carries with the path for one vertex's
/// shading or one ray's tracing, and restores after (`with`-style), so nothing passes through
/// them from one vertex to the next: what the vertex is told of the one before (`arriving`),
/// the vertex the rays traced leave (`shapes::leaving::with`), and where a vertex's kept shadow
/// rays go (`material::functions::deferring`). To become arguments where the code they pass
/// through can take them (into `shaders/shared`, which can't hold thread-locals).
pub const LENT_TO_A_VERTEX: &[(&str, &str)] = &[
    ("src/path.rs", "ARRIVING"),
    ("src/shapes/leaving.rs", "FROM"),
    ("src/material/functions.rs", "DEFERRED"),
];

/// Thread-locals that aren't a path's: settings scoped to a call (`with`-style), caches and
/// statistics.
pub const NOT_PATH_STATE: &[(&str, &str)] = &[
    ("src/volume.rs", "NO_PROBES"),
    ("src/scene.rs", "WITHOUT_LIGHT_BVH"),
    ("src/shapes/displaced.rs", "ROUGHLY"),
    ("src/shapes/displaced.rs", "LAST_BASE"),
    ("src/scenefile.rs", "KEEP_OBJECTS"),
    ("src/scenefile.rs", "KEPT_OBJECTS"),
    ("src/procedural/cauliflower.rs", "FRONT_TREES"),
    ("src/weather/fields.rs", "HEAP_CELLS"),
    ("src/scheduler.rs", "OBJECTS"),
    ("src/path.rs", "TRACING"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_thread_taking_up_paths_inside_its_own_panics() {
        let outer = Batch::begin();
        assert!(std::panic::catch_unwind(|| { let _inner = Batch::begin(); }).is_err());
        drop(outer);
        // Released, it takes up paths again.
        let _again = Batch::begin();
    }

    /// Every `static` declared in a `thread_local!` block under `src/`: (file, name).
    fn thread_locals() -> Vec<(String, String)> {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        walk(&root.join("src"), &mut files);
        let mut found = Vec::new();
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            let name = f.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            // Each `thread_local! {` block, to its closing brace.
            for (at, _) in text.match_indices("thread_local! {") {
                let block = &text[at + "thread_local! ".len()..];
                let mut depth = 0;
                let end = block.char_indices().find_map(|(i, c)| {
                    depth += match c { '{' => 1, '}' => -1, _ => 0 };
                    (depth == 0).then_some(i)
                }).unwrap_or(block.len());
                for line in block[..end].lines() {
                    if let Some(s) = line.trim_start().strip_prefix("static ") {
                        let id: String = s.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                        found.push((name.clone(), id));
                    }
                }
            }
        }
        found.sort();
        found.dedup();
        found
    }

    #[test]
    fn test_every_thread_local_is_accounted_for() {
        let listed: Vec<(String, String)> = PATH_STATE.iter().chain(LENT_TO_A_VERTEX).chain(NOT_PATH_STATE)
            .map(|(f, n)| (f.to_string(), n.to_string())).collect();
        let found = thread_locals();
        let unlisted: Vec<_> = found.iter().filter(|t| !listed.contains(t)).collect();
        assert!(unlisted.is_empty(),
                "thread-locals not accounted for in src/path.rs: {:?}. A path's state belongs in \
                 `path::State` (and `PATH_STATE`); anything else in `LENT_TO_A_VERTEX` or `NOT_PATH_STATE`, \
                 with a reason", unlisted);
        let gone: Vec<_> = listed.iter().filter(|t| !found.contains(t)).collect();
        assert!(gone.is_empty(), "listed in src/path.rs but no longer thread-locals: {:?}", gone);
    }

    /// Change every piece of the path's state, as tracing would.
    fn disturb(seed: u64) {
        crate::geometry::seed_rand(seed, 3);
        crate::geometry::begin_sample(seed, 5);
        crate::geometry::rand();
        crate::motion::begin_sample(seed as f64 * 0.25);
        crate::spectrum::begin_sample(crate::spectrum::Wavelengths::sample_visible(0.1 * seed as f64));
        crate::volume::resume_path(seed as u32, 0.5 / seed as f64, true);
        crate::volume::set_diffused(seed % 2 == 0);
        crate::volume::at_vertex();
        crate::volume::chromatic::resume(Some(seed as usize % 3), [seed as f64, 1., 2.]);
        crate::volume::chromatic::record(seed as f64, [1., 2., 3.], seed % 2 == 1);
        crate::material::ggx::scattered();
    }

    #[test]
    fn test_paths_interleaved_on_a_thread_are_each_their_own() {
        // Path A, set aside for path B, then taken up again: as A left it, and its numbers
        // go on as they would have.
        begin();
        disturb(1);
        let a = save();
        let a_next = {
            let s = save();
            let n = (crate::geometry::rand(), crate::geometry::rand());
            restore(&s);
            n
        };
        begin();
        disturb(2);
        let b = save();
        restore(&a);
        assert!(same(&save(), &a));
        assert_eq!((crate::geometry::rand(), crate::geometry::rand()), a_next);
        restore(&b);
        assert!(same(&save(), &b));
        assert!(!same(&a, &b));
        // `begin` leaves nothing in media or scattering from the path before.
        begin();
        let fresh = save();
        assert_eq!(fresh.media, crate::volume::PathMedia { scatterings: 0, scale: 1., vertices: 0, diffused: false, equiangular: None });
        assert!(!fresh.scattered);
        restore(&State { wavelengths: None, time: 0., ..fresh });
    }

    /// The parts of two states that can be compared (the generators by what they draw next).
    fn same(x: &State, y: &State) -> bool {
        let draws = |s: &State| {
            let mut rng = s.rng.clone();
            let mut sampler = s.sampler.clone();
            (rng.next_f64(), sampler.as_mut().map(|s| s.next()))
        };
        draws(x) == draws(y) && x.time == y.time && x.wavelengths == y.wavelengths
            && x.media == y.media && x.chroma == y.chroma && x.scattered == y.scattered
    }
}
