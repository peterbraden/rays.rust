//! # A world built in stages, with a state on disk
//!
//! A full-scale landscape is several computations, each reading the ones before it: the
//! plates leave a crust, the climate is worked out over the planet that crust shapes, a site
//! is found on it, the whole planet is eroded on a coarse grid, and patches nested about the
//! site are eroded on finer ones, each driven at its edge by the one around it. Together they
//! take from seconds to hours, and until this module they ran inside scene parsing, printing
//! as they went, with only the patches' evolution kept between runs. This module owns that
//! build: what the stages are, what each reads, where its result is kept, and how far a build
//! has got. It is piece 1 of `plan.md` section 14; the pieces after it (a viewpoint chosen from
//! the terrain, one seed to a scene file, a render farm that ships a built world) read what is
//! built here.
//!
//! ## Stages and keys
//!
//! | stage | what it computes | reads | kept as |
//! |---|---|---|---|
//! | `plates` | plate tectonics: the crust (`tectonics`) | | `plates-<key>.json` |
//! | `climate` | temperature, seasons, rain (`climate`) | plates | `climate-<key>.json` |
//! | `site` | where the scene's origin is on the planet | plates | `site-<key>.json` |
//! | `planet` | the whole planet's erosion (`simulation`) | plates, climate | `planet-<key>-<years>.json` |
//! | `patch <spacing> m` | a nested patch's, coarsest first | the stage around it, plates, climate | `patch-<key>-<years>.json` |
//! | `patch <spacing> m` | a close level's, for a camera near the ground (`close_level`), last | the finest patch, plates, climate | `patch-<key>-<years>.json` |
//!
//! The planet's relief below the crust's grid is noise evaluated where it is asked for
//! (`planet`), so it has no state and no stage: `plates` is all of the planet that is kept.
//!
//! A stage's key is a hash of its name, its own parameters (which include the seed) and the
//! keys of the stages it reads, so it names one result: change a parameter and that stage and
//! every stage reading it have new keys, while the others keep theirs and are found again. A
//! patch's own parameters are where it lies and how fine it is, not the camera that put it
//! there: patches are snapped to an eighth of their width, so nearby cameras (an animation's
//! frames) come to the same keys and share the patches.
//!
//! The landscape's evolution is resumable in time (`simulation`: the state at t2 is the state
//! at t1 advanced), and the keys follow which stages that holds for. The planet's stage is
//! driven by nothing outside itself, so its key leaves the time out and its files are named by
//! their years: a build to a later time starts from the latest earlier one. A patch's edge
//! moves at the rate the stage around it changed over the whole time, so a patch evolved to
//! one time is not on the way to another: its key includes the time. Either way a long stage
//! writes where it has got to every `CHECKPOINT` seconds (`...-<years>.part.json`), so a build
//! that is killed loses at most that much; a state is only taken up at a whole number of
//! steps, because steps of different lengths give (slightly) different landscapes.
//!
//! The hash is FNV-1a, written out here, rather than the standard library's hasher, whose
//! algorithm may change between releases of Rust: these keys name files that should outlive
//! the compiler. They don't know when the code of a stage changes; `FORMAT` is in every key
//! for that, to be raised when a change to a stage's computation should orphan what was built
//! before (as with a render's saved samples, the alternative is to delete the directory).
//!
//! Every stage draws its random numbers from the landscape's one seed, on streams of its own
//! (`Planet`'s octaves, the plates' generator). The plan asks for sub-seeds hashed from the
//! seed and the stage's name, so that one stage can be reseeded alone; that would change every
//! existing landscape, so it waits for the `world` scene object (piece 4), which has no
//! pictures to keep.
//!
//! ## The world directory
//!
//! Results are files in one directory (a landscape's `"cache"`), each wrapped with its
//! stage's name, its key and the seconds it took, and written under a temporary name then
//! renamed, so a reader never sees half a file and two builds may share a directory. They are
//! JSON, as the patches' snapshots were: `serde_json` is built with `float_roundtrip`, so the
//! numbers come back to the bit, which is what lets a reused world give the same picture as a
//! fresh one. They are not small, but small beside the time they save: for
//! `demo/scenes/landscape.json` a crust on the default 96 cells a face edge is 3.1 MB, the
//! climate on 64 is 1.6 MB, the planet's simulation 1.9 MB and each patch of 128 x 128 cells
//! about 1.4 MB, 11 MB in all with the pictures.
//!
//! Stages are found by their keys, not through any index, so scenes of one world share its
//! planet and whichever patches they have in common. Beside them, each build writes a
//! manifest, `world-<key>.json` (the key a hash of the build's whole description): its stages
//! in order, each with its key, what it reads, its status (`pending`, `running`, `stopped`,
//! `done`), how far it has got, the seconds it took (for a reused stage, the seconds it took
//! when it was built), its file, a line about it, and a small picture where one is cheap: the
//! planet's map for `plates`, the biomes for `climate`, shaded relief for the simulations
//! (`terrain::map`). The manifest is rewritten as stages start, checkpoint and finish, so it
//! can be watched; nothing reads it to decide what to build.
//!
//! With no directory the same stages run in memory and nothing is written (as on a host with
//! no file system: a directory that can't be made is the same as none).
//!
//! The crust and the climate are also shared within a process (`tectonics::crust_from`,
//! `climate::climate_from`), because `Planet::new` is called from many places that have no
//! world to ask (every `Terrain`, the weather, the relief). The stages here fill those shared
//! maps, from the directory when it has them, so that everything after reads the same crust.
//!
//! ## Progress
//!
//! `build` takes a callback and tells it `Progress` events: the stage, the fraction of it
//! done, and sometimes a line of text or the path of a picture just written. The type is
//! plain data that serialises, so a server can stream it as it is. The callback returns
//! whether to carry on: on `false` the build saves the stage it is in and returns `Stopped`,
//! and the next build with the same description takes it up from there. (The plates and the
//! climate aren't interrupted part-way: they are the short stages, and a stop takes effect
//! when they finish.)
//!
//! A scene's `landscape` is built from inside scene parsing, which has no callback to pass,
//! so it reports through `report`: to whatever a host installed with `set_reporter`, or else
//! to `print`, which is the command line's output: the lines the build used to print itself,
//! and, for a stage that has said nothing for `QUIET` seconds, how far it has got.

use crate::na::Vector3;
use crate::terrain::climate::{Climate, ClimateParams, ClimateState};
use crate::terrain::domain::Domain;
use crate::terrain::planet::{Planet, PlanetParams};
use crate::terrain::scenery::{self, Frame};
use crate::terrain::simulation::{Snapshot, Terrain, TerrainParams};
use crate::terrain::tectonics::{Crust, CrustState};
use serde_derive::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use web_time::Instant;

/// In every key: raise it when a stage's computation changes, so that what was built before
/// isn't taken for what would be built now.
pub const FORMAT: u32 = 26;
/// A running stage saves where it has got to this often, seconds.
pub const CHECKPOINT: f64 = 30.;
/// `print` says how far a stage has got when nothing has been printed for this long, seconds.
pub const QUIET: f64 = 10.;
/// Width of the stages' pictures, pixels.
const PICTURE: usize = 512;

/// What a build tells its caller as it goes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    /// The stage's name, as in the manifest.
    pub stage: String,
    /// How much of the stage is done, 0 to 1.
    pub fraction: f64,
    /// A line about it, for a person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// A picture of the stage just written: its path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
}

impl Progress {
    /// A line of text with nothing to measure.
    pub fn note(stage: &str, message: String) -> Progress {
        Progress { stage: stage.to_string(), fraction: 1., message: Some(message), picture: None }
    }
}

type Reporter = Box<dyn Fn(&Progress) + Send + Sync>;
static REPORTER: Mutex<Option<Reporter>> = Mutex::new(None);

/// Send the progress of worlds built inside scene parsing to `reporter` (a server's stream,
/// say) instead of printing it; None to print again.
pub fn set_reporter(reporter: Option<Reporter>) {
    *REPORTER.lock().unwrap() = reporter;
}

/// Report an event from a build that was given no callback of its own.
pub fn report(e: &Progress) {
    match &*REPORTER.lock().unwrap() {
        Some(r) => r(e),
        None => print(e),
    }
}

/// The command line's reporter: an event's message, or, if nothing has been printed for
/// `QUIET` seconds, how far its stage has got.
pub fn print(e: &Progress) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    match &e.message {
        Some(m) => println!("{}", m),
        None if e.fraction < 1. && last.is_some_and(|t| t.elapsed().as_secs_f64() >= QUIET) => {
            println!("World: {}, {:.0}%", e.stage, 100. * e.fraction);
        },
        None => {
            last.get_or_insert_with(Instant::now);
            return;
        },
    }
    *last = Some(Instant::now());
}

/// A build was told to stop (its callback returned false) in this stage. What it had done is
/// saved, where there is a directory.
#[derive(Clone, Debug, PartialEq)]
pub struct Stopped { pub stage: String }

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "the world's build was stopped at {}", self.stage) }
}

/// A key: the FNV-1a hash (64 bits) of `parts`, each ended so that no two lists run together.
pub fn key(parts: &[&str]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    let mut eat = |b: u8| { h ^= b as u64; h = h.wrapping_mul(0x100000001b3); };
    for b in FORMAT.to_string().bytes() { eat(b); }
    for p in parts {
        eat(0);
        for b in p.bytes() { eat(b); }
    }
    format!("{:016x}", h)
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status { Pending, Running, Stopped, Done }

/// A stage of a build, as the manifest lists it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stage {
    pub name: String,
    /// None until the build reaches the stage: a patch's key needs the site, which is a
    /// stage's result.
    pub key: Option<String>,
    /// The stages whose results it reads, by name.
    pub reads: Vec<String>,
    pub status: Status,
    /// Whether its result was found (in the directory, or already in this process) rather than
    /// computed by this build.
    pub reused: bool,
    /// How much of it is done, 0 to 1.
    pub fraction: f64,
    /// Seconds it took to compute, over however many builds; for a reused stage, when it was
    /// built (0 if that isn't known).
    pub seconds: f64,
    /// Its result, a file in the directory (None in memory, and for a stage with nothing to
    /// keep); while it runs, its latest checkpoint.
    pub file: Option<String>,
    /// A small picture of it, a file in the directory.
    pub picture: Option<String>,
    /// A line about the result.
    pub summary: Option<String>,
}

impl Stage {
    fn pending(name: &str) -> Stage {
        Stage { name: name.to_string(), key: None, reads: vec![], status: Status::Pending, reused: false, fraction: 0., seconds: 0., file: None, picture: None, summary: None }
    }
}

/// What a world is made of and how far its build has got: `world-<key>.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    /// The hash of the build's description.
    pub key: String,
    pub seed: u64,
    /// In the order they are built.
    pub stages: Vec<Stage>,
}

impl Manifest {
    pub fn read(path: &Path) -> Option<Manifest> {
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
    }

    pub fn stage(&self, name: &str) -> Option<&Stage> { self.stages.iter().find(|s| s.name == name) }

    /// Whether every stage is done.
    pub fn done(&self) -> bool { self.stages.iter().all(|s| s.status == Status::Done) }

    fn entry(&mut self, name: &str) -> &mut Stage {
        let i = match self.stages.iter().position(|s| s.name == name) {
            Some(i) => i,
            None => { self.stages.push(Stage::pending(name)); self.stages.len() - 1 },
        };
        &mut self.stages[i]
    }
}

/// A stage's result as it is kept: with what it is and what it cost.
#[derive(Deserialize)]
struct Saved<T> { key: String, seconds: f64, state: T }
#[derive(Serialize)]
struct Saving<'a, T> { stage: &'a str, key: &'a str, seconds: f64, state: &'a T }

/// The world directory, if there is one. Where it can't be written (a browser has no
/// filesystem), what its host has provided of it (`assets::provide`, eg. a world built on
/// the command line, fetched by the scene builder) is still read, and the rest is built in
/// memory.
struct Store { dir: Option<PathBuf>, writable: bool }

impl Store {
    fn open(dir: Option<&Path>) -> Store {
        let Some(d) = dir else { return Store { dir: None, writable: false } };
        match std::fs::create_dir_all(d) {
            Ok(()) => Store { dir: Some(d.to_path_buf()), writable: true },
            Err(_) if !crate::assets::provided_in(&d.to_string_lossy()).is_empty() => Store { dir: Some(d.to_path_buf()), writable: false },
            Err(e) => { eprintln!("World: can't keep anything in {}: {}", d.display(), e); Store { dir: None, writable: false } },
        }
    }

    fn path(&self, file: &str) -> Option<PathBuf> { self.dir.as_ref().map(|d| d.join(file)) }

    fn has(&self, file: &str) -> bool {
        self.path(file).is_some_and(|p| p.exists() || crate::assets::is_provided(&p.to_string_lossy()))
    }

    /// The result in `file`, if it is there, whole, and of this key.
    fn read<T: serde::de::DeserializeOwned>(&self, file: &str, key: &str) -> Option<Saved<T>> {
        let bytes = crate::assets::read(&self.path(file)?.to_string_lossy()).ok()?;
        let saved: Saved<T> = serde_json::from_slice(&bytes).ok()?;
        (saved.key == key).then_some(saved)
    }

    /// Write `value` as `file` (`pretty`: laid out to be read): under another name first, so
    /// that the file is never there in part. Whether it was written.
    fn write_json<T: serde::Serialize>(&self, file: &str, value: &T, pretty: bool) -> bool {
        if !self.writable { return false; }
        let Some(path) = self.path(file) else { return false };
        #[cfg(not(target_arch = "wasm32"))]
        let process = std::process::id();
        #[cfg(target_arch = "wasm32")]
        let process = 0;
        let partial = path.with_extension(format!("tmp{}", process));
        let written = std::fs::File::create(&partial).map_err(|e| e.to_string())
            .and_then(|f| {
                let out = std::io::BufWriter::new(f);
                if pretty { serde_json::to_writer_pretty(out, value) } else { serde_json::to_writer(out, value) }.map_err(|e| e.to_string())
            })
            .and_then(|()| std::fs::rename(&partial, &path).map_err(|e| e.to_string()));
        if let Err(e) = &written {
            eprintln!("World: couldn't write {}: {}", path.display(), e);
            let _ = std::fs::remove_file(&partial);
        }
        written.is_ok()
    }

    fn write<T: serde::Serialize>(&self, file: &str, stage: &str, key: &str, seconds: f64, state: &T) -> Option<String> {
        self.write_json(file, &Saving { stage, key, seconds, state }, false).then(|| file.to_string())
    }

    /// The states kept of an evolving stage: files named `prefix`, then years, then `.json`
    /// (a result) or `.part.json` (a checkpoint); the latest first, results before checkpoints
    /// of the same years.
    fn states(&self, prefix: &str) -> Vec<(u64, bool, String)> {
        let Some(dir) = &self.dir else { return vec![] };
        let mut names: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().flatten()
            .filter_map(|e| e.file_name().into_string().ok()).collect();
        names.extend(crate::assets::provided_in(&dir.to_string_lossy()));
        names.sort();
        names.dedup();
        let mut found: Vec<(u64, bool, String)> = names.into_iter().filter_map(|name| {
            let rest = name.strip_prefix(prefix)?.strip_suffix(".json")?;
            let (years, part) = match rest.strip_suffix(".part") { Some(y) => (y, true), None => (rest, false) };
            Some((years.parse().ok()?, part, name))
        }).collect();
        found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        found
    }

    /// Remove the checkpoints of `prefix` up to `years`: a later state has replaced them.
    fn clear_checkpoints(&self, prefix: &str, years: u64, but: Option<&str>) {
        for (y, part, name) in self.states(prefix) {
            if part && y <= years && but != Some(name.as_str()) && let Some(p) = self.path(&name) {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

/// Where the scene's origin is on the planet.
#[derive(Clone, Debug, PartialEq)]
pub enum Site {
    /// Latitude and longitude, degrees.
    At { lat: f64, lon: f64 },
    /// The seed's most mountainous spot, ...
    Mountains,
    /// ... its most volcanic mountains, ...
    Volcanoes,
    /// ... a coast with mountains behind it, ...
    Coast,
    /// ... a plateau of flat strata in the subtropics (mesa country), ...
    Plateau,
    /// ... a stretched province of fault blocks in the subtropics (basin and range), ...
    Rift,
    /// ... a hotspot's young shield volcano, the one standing highest above the sea, ...
    Hotspot,
    /// ... or the youngest atoll of a hotspot's chain.
    Atoll,
}

/// Samples of the planet a site is chosen from.
const SITE_SAMPLES: usize = 20000;

impl Site {
    /// The site's latitude and longitude on `planet`, degrees.
    pub fn find(&self, planet: &Planet) -> (f64, f64) {
        match self {
            Site::At { lat, lon } => (*lat, *lon),
            Site::Mountains => planet.most_mountainous(SITE_SAMPLES),
            Site::Volcanoes => planet.most_volcanic(SITE_SAMPLES),
            Site::Coast => planet.most_coastal(SITE_SAMPLES),
            Site::Plateau => planet.most_plateau(SITE_SAMPLES),
            Site::Rift => planet.most_rifted(SITE_SAMPLES),
            Site::Hotspot => planet.young_shield().unwrap_or_else(|| planet.most_volcanic(SITE_SAMPLES)),
            Site::Atoll => planet.atoll().or_else(|| planet.young_shield()).unwrap_or_else(|| planet.most_volcanic(SITE_SAMPLES)),
        }
    }
}

/// What the patches are centred on, as scene points: one given, or the ground a camera looks
/// over (below it, moved towards where it looks by up to half the finest patch's half-width).
/// A camera `above_ground` has its location's height above the ground, not the sea (a scene
/// camera's `"above_ground"`, before it is placed on the world this builds).
#[derive(Clone, Debug, PartialEq)]
pub enum Focus {
    Point(Vector3<f64>),
    Camera { location: Vector3<f64>, lookat: Vector3<f64>, above_ground: bool },
}

impl Focus {
    /// Its direction from the planet's centre, with the camera's reach `ahead` metres.
    pub fn centre(&self, frame: &Frame, ahead: f64) -> Vector3<f64> {
        match self {
            Focus::Point(p) => frame.on_planet(p).0,
            Focus::Camera { location, lookat, above_ground } => {
                // A camera above the ground has heights above it, not scene heights: its feet
                // are where `object::above_ground` puts it, under (x, 0, z). (From the scene
                // point at that height the foot is off by the planet's curvature, 14 cm for
                // a lookat 250 m up 3.6 km away, enough to snap the patches differently from
                // the scene built about the camera once it is placed.)
                let foot_of = |p: &Vector3<f64>| frame.on_planet(&if *above_ground { Vector3::new(p.x, 0., p.z) } else { *p }).0;
                let foot = foot_of(location);
                let (x, z) = frame.tangent(&foot);
                let (lx, lz) = frame.tangent(&foot_of(lookat));
                let (dx, dz) = (lx - x, lz - z);
                let len = dx.hypot(dz);
                if len < 1e-9 { return foot; }
                let k = len.min(ahead) / len;
                frame.dir(x + dx * k, z + dz * k)
            },
        }
    }
}

/// A patch level: cells along a side, and their spacing (m).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level { pub cells: usize, pub spacing: f64 }

/// A world to build: what a full-scale `landscape` asks for.
#[derive(Clone, Debug)]
pub struct Description {
    /// The processes' parameters, the seed and the planet's among them.
    pub params: TerrainParams,
    pub site: Site,
    /// Years of landscape evolution.
    pub time: f64,
    /// Cells per face edge of the whole planet's simulation; None for its noise topography
    /// alone.
    pub planet_cells: Option<usize>,
    /// The patches nested about the focus, finest first.
    pub levels: Vec<Level>,
    pub focus: Focus,
    /// The scene's vertical exaggeration (it places the focus).
    pub exaggeration: f64,
    /// The scene's camera (a `Focus::Camera`), if one close to the ground (`CLOSE_HEIGHT`) is to
    /// add a patch `CLOSE_FINER` times finer than the finest level about the ground it sees, or
    /// about `focus` if that is a point (`close_level`).
    pub close: Option<Focus>,
}

/// A focus camera within this height of the ground, metres, sees the relief finer than the
/// finest level's cells: its gullies and spurs are drawn from a simulation of their own.
pub const CLOSE_HEIGHT: f64 = 2000.;

/// How much finer the close level is than the finest.
pub const CLOSE_FINER: f64 = 5.;

impl Description {
    /// The names of the stages a build of this goes through, in order.
    pub fn stages(&self) -> Vec<String> {
        let mut names = vec![];
        if self.params.planet.tectonics.is_some() { names.push("plates".to_string()); }
        if self.params.climate.is_some() { names.push("climate".to_string()); }
        names.push("site".to_string());
        if self.planet_cells.is_some() { names.push("planet".to_string()); }
        for k in (0..self.levels.len()).rev() { names.push(self.patch_name(k)); }
        names
    }

    /// The stage of level `k` (0 the finest): named by its spacing, and by its place in the
    /// nest too if another level has the same.
    fn patch_name(&self, k: usize) -> String {
        let spacing = self.levels[k].spacing;
        if self.levels.iter().filter(|l| l.spacing == spacing).count() > 1 { format!("patch {} m ({})", spacing, k) } else { format!("patch {} m", spacing) }
    }
}

/// A built world.
pub struct World {
    /// The site's latitude and longitude, degrees.
    pub site: (f64, f64),
    /// The scene's frame there.
    pub frame: Frame,
    pub planet: Planet,
    pub climate: Option<Arc<Climate>>,
    /// The whole planet's simulation.
    pub globe: Option<Terrain>,
    /// The patches, finest first.
    pub patches: Vec<Terrain>,
    /// Whether the finest patch is a close level (`close_level`).
    pub close: bool,
    pub manifest: Manifest,
    /// Where the manifest is, if there is a directory.
    pub manifest_path: Option<PathBuf>,
}

struct Builder<'a> {
    store: Store,
    manifest: Manifest,
    manifest_file: Option<String>,
    on_progress: &'a mut dyn FnMut(&Progress) -> bool,
    stopped: bool,
    checkpoint: f64,
    /// The keys of the stages reached so far, by name.
    keys: HashMap<String, String>,
}

/// What a stage ended with.
struct Outcome { reused: bool, seconds: f64, file: Option<String>, picture: Option<String>, summary: Option<String> }

impl Builder<'_> {
    fn new<'a>(dir: Option<&Path>, on_progress: &'a mut dyn FnMut(&Progress) -> bool) -> Builder<'a> {
        Builder {
            store: Store::open(dir), manifest: Manifest { format: FORMAT, key: String::new(), seed: 0, stages: vec![] }, manifest_file: None,
            on_progress, stopped: false, checkpoint: CHECKPOINT, keys: HashMap::new(),
        }
    }

    fn save(&self) {
        if let Some(f) = &self.manifest_file { self.store.write_json(f, &self.manifest, true); }
    }

    fn tell(&mut self, stage: &str, fraction: f64, message: Option<String>, picture: Option<String>) {
        if !(self.on_progress)(&Progress { stage: stage.to_string(), fraction, message, picture }) { self.stopped = true; }
    }

    /// The key of a stage from its own parameters and the stages it reads (those of them this
    /// world has), and their names for the manifest.
    fn chain(&self, own: &[&str], reads: &[&str]) -> (String, Vec<String>) {
        let reads: Vec<&str> = reads.iter().copied().filter(|r| self.keys.contains_key(*r)).collect();
        let parts: Vec<&str> = own.iter().copied().chain(reads.iter().map(|r| self.keys[*r].as_str())).collect();
        (key(&parts), reads.iter().map(|r| r.to_string()).collect())
    }

    /// Start a stage, unless the build has been stopped.
    fn begin(&mut self, name: &str, key: &str, reads: Vec<String>) -> Result<(), Stopped> {
        if self.stopped { return Err(Stopped { stage: name.to_string() }); }
        self.keys.insert(name.to_string(), key.to_string());
        let s = self.manifest.entry(name);
        s.key = Some(key.to_string());
        s.reads = reads;
        s.status = Status::Running;
        self.save();
        self.tell(name, 0., None, None);
        Ok(())
    }

    fn finish(&mut self, name: &str, o: Outcome) {
        let s = self.manifest.entry(name);
        s.status = Status::Done;
        s.fraction = 1.;
        s.reused = o.reused;
        s.seconds = o.seconds;
        s.file = o.file;
        s.picture = o.picture.clone();
        s.summary = o.summary.clone();
        self.save();
        let picture = o.picture.and_then(|p| self.store.path(&p)).map(|p| p.display().to_string());
        self.tell(name, 1., o.summary, picture);
    }

    /// The picture `file` of a stage, drawn by `draw` (given its path) if it isn't there.
    /// None where the directory can't be written and the picture wasn't provided.
    fn picture(&self, file: String, draw: impl FnOnce(&str)) -> Option<String> {
        if self.store.has(&file) { return Some(file); }
        if !self.store.writable { return None; }
        draw(self.store.path(&file)?.to_str()?);
        Some(file)
    }


    /// Evolve the patch `name` of level `l` about `centre`, refining the last of `built` (named
    /// in `outer`) if that resolves it, and add it; whether it refined it.
    #[allow(clippy::too_many_arguments)]
    fn patch(&mut self, d: &Description, name: &str, l: &Level, (glaciers, channels): (bool, bool), centre: &Vector3<f64>, frame: &Frame,
        outer: &mut Option<(String, Vec<f64>)>, built: &mut Vec<Terrain>) -> Result<bool, Stopped>
    {
        let (params, time, radius) = (&d.params, d.time, d.params.planet.radius);
        let (fx, fz) = frame.tangent(centre);
        let begun = Instant::now();
        let width = l.cells as f64 * l.spacing;
        let snap = |c: f64| snap(c, width);
        // To a billionth of a degree (0.1 mm): trigonometry got them, which differs in the last
        // bit between platforms (a browser's libm and the system's), and the key below, and so
        // whether a world built on one is found on another, depends on every digit.
        let quantise = |degrees: f64| (degrees * 1e9).round() / 1e9;
        let (lat, lon) = Domain::lat_lon(&frame.dir(snap(fx), snap(fz)));
        let (lat, lon) = (quantise(lat), quantise(lon));
        let mut lp = params.clone();
        if !glaciers { lp.glacier = None; }
        if !channels { lp.channels = None; }
        let own = format!("{:?} {:?} {:?} {} {:?} {:?}", lp, lat, lon, l.cells, l.spacing, time);
        let around: Vec<&str> = outer.iter().map(|(n, _)| n.as_str()).chain(["plates", "climate"]).collect();
        let (key, reads) = self.chain(&["patch", &own], &around);
        let mut t = Terrain::new(Domain::patch(lat, lon, l.cells, l.spacing, radius), lp);
        let initial = scenery::corner_heights(&t);
        // A patch nested in a simulation refines it (plan.md section 28): it starts from that
        // simulation's evolved ground, with its own relief at the scales that one's cells don't
        // resolve, takes in the water crossing its edge, and ends with that one's shape at its
        // scale; its edges stay at that one's ground (no `boundary_rate`). Simulated on their
        // own from time zero, the levels were two landscapes sharing an edge, rivers and coasts
        // hundreds of metres apart. (All from the stage around, in its key.)
        // (Only where that simulation's cells resolve the patch's shape, `REFINED_CELLS`
        // across it: a patch inside one or two of a coarse planet's cells, refined from it, lost
        // the mountains the site was chosen for under a level sea.)
        let finer = built.last().map(|around| (around.domain.min_spacing() / l.spacing).max(1.))
            .filter(|&f| l.cells as f64 / f >= REFINED_CELLS);
        if let Some(around) = built.last() { t.inlets = inlets(&t, around); }
        if let (Some(around), Some(finer)) = (built.last(), finer) {
            start_from(&mut t, around, finer);
        }
        if let Some(around) = built.last() { t.inflow = inflow(&t, around); t.restart(); }
        // A refined patch starts from ground the simulation around it has already worn down
        // through the whole span: run again from time zero, its rivers cut that much deeper
        // a second time (on a coast world's close level, gorges 85 m below the beds of the
        // rivers about it, which taking its shape, a cell's average, barely touches). So it
        // runs only the last `1 / finer` of the span, to the same present (sea level,
        // glaciers): the time its own features, `finer` times smaller, take to form, as
        // knickpoints retreat and valleys widen at speeds that don't depend on their size.
        if let Some(finer) = finer {
            let step = t.params.step;
            t.time = ((time - time / finer) / step).floor().max(0.) * step;
        }
        *outer = Some((name.to_string(), initial));
        let mut evolved = self.evolve(name, &key, reads, t, time, begun)?;
        if let (Some(around), Some(finer)) = (built.last(), finer) {
            take_shape(&mut evolved, around, finer);
        }
        built.push(evolved);
        Ok(finer.is_some())
    }

    /// The planet: its plates, from the directory or simulated.
    fn planet(&mut self, params: &PlanetParams) -> Result<Planet, Stopped> {
        let Some(tp) = &params.tectonics else { return Ok(Planet::new(params.clone())) };
        let name = "plates";
        let (key, reads) = self.chain(&[name, &format!("{:?} {} {:?}", tp, params.seed, params.radius)], &[]);
        self.begin(name, &key, reads)?;
        let file = format!("plates-{}.json", key);
        let begun = Instant::now();
        let mut outcome = None;
        let crust = crate::terrain::tectonics::crust_from(tp, params.seed, params.radius, || {
            if let Some(saved) = self.store.read::<CrustState>(&file, &key)
                && let Some(c) = Crust::from_state(saved.state, tp.cells, tp.hotspots, params.radius) {
                outcome = Some((true, saved.seconds, Some(format!("Tectonics: the crust of {} cells read from {}", c.plate.len(), file))));
                return c;
            }
            let on_progress = &mut *self.on_progress;
            let mut stopped = false;
            let (c, summary) = crate::terrain::tectonics::simulate(tp, params.seed, params.radius, &mut |fraction| {
                stopped |= !on_progress(&Progress { stage: name.to_string(), fraction, message: None, picture: None });
            });
            self.stopped |= stopped;
            let seconds = begun.elapsed().as_secs_f64();
            self.store.write(&file, name, &key, seconds, &c.state());
            outcome = Some((false, seconds, Some(summary)));
            c
        });
        // Made earlier in this process (by another build, or something with no world to ask):
        // nothing to say, but the directory should have it.
        let (reused, seconds, summary) = outcome.unwrap_or_else(|| {
            if self.store.dir.is_some() && !self.store.has(&file) { self.store.write(&file, name, &key, 0., &crust.state()); }
            (true, 0., None)
        });
        let planet = Planet::new(params.clone());
        let picture = self.picture(format!("plates-{}.png", key), |path| crate::terrain::map::write_planet_map(&planet, path, PICTURE));
        let file = self.store.has(&file).then_some(file);
        self.finish(name, Outcome { reused, seconds, file, picture, summary });
        Ok(planet)
    }

    /// The planet's climate, from the directory or computed.
    fn climate(&mut self, params: Option<&ClimateParams>, planet: &Planet) -> Result<Option<Arc<Climate>>, Stopped> {
        let Some(cp) = params else { return Ok(None) };
        let name = "climate";
        let (key, reads) = self.chain(&[name, &format!("{:?} {:?}", cp, planet.params)], &["plates"]);
        self.begin(name, &key, reads)?;
        let file = format!("climate-{}.json", key);
        let begun = Instant::now();
        let mut outcome = None;
        let climate = crate::terrain::climate::climate_from(cp, planet, || {
            if let Some(saved) = self.store.read::<ClimateState>(&file, &key)
                && let Some(c) = Climate::from_state(saved.state, cp.clone(), planet.params.radius) {
                outcome = Some((true, saved.seconds, Some(format!("Climate: {} cells read from {}", c.cells(), file))));
                return c;
            }
            let c = Climate::new(cp.clone(), planet);
            let seconds = begun.elapsed().as_secs_f64();
            self.store.write(&file, name, &key, seconds, &c.state());
            outcome = Some((false, seconds, Some(format!("Climate: {} cells in {:.1?}", c.cells(), begun.elapsed()))));
            c
        });
        let (reused, seconds, summary) = outcome.unwrap_or_else(|| {
            if self.store.dir.is_some() && !self.store.has(&file) { self.store.write(&file, name, &key, 0., &climate.state()); }
            (true, 0., None)
        });
        let picture = self.picture(format!("climate-{}.png", key), |path| crate::terrain::map::write_climate_map(planet, &climate, path, PICTURE));
        let file = self.store.has(&file).then_some(file);
        self.finish(name, Outcome { reused, seconds, file, picture, summary });
        Ok(Some(climate))
    }

    /// Where the scene's origin is: latitude and longitude, degrees.
    fn site(&mut self, site: &Site, planet: &Planet) -> Result<(f64, f64), Stopped> {
        let name = "site";
        let (key, reads) = self.chain(&[name, &format!("{:?} {:?}", site, planet.params)], &["plates"]);
        self.begin(name, &key, reads)?;
        let line = |(lat, lon): (f64, f64)| Some(format!("Landscape: the scene's origin is at {:.3}°, {:.3}°", lat, lon));
        if let Site::At { lat, lon } = site {
            // Nothing to find, so nothing to keep.
            self.finish(name, Outcome { reused: false, seconds: 0., file: None, picture: None, summary: line((*lat, *lon)) });
            return Ok((*lat, *lon));
        }
        let file = format!("site-{}.json", key);
        let begun = Instant::now();
        let (at, reused, seconds) = match self.store.read::<(f64, f64)>(&file, &key) {
            Some(saved) => (saved.state, true, saved.seconds),
            None => {
                let at = site.find(planet);
                let seconds = begun.elapsed().as_secs_f64();
                self.store.write(&file, name, &key, seconds, &at);
                (at, false, seconds)
            },
        };
        let file = self.store.has(&file).then_some(file);
        self.finish(name, Outcome { reused, seconds, file, picture: None, summary: line(at) });
        Ok(at)
    }

    /// Run `t` to `time` years as stage `name`, whose files begin with the first word of its
    /// name and its `key`: from the latest state the directory has of it, saving where it gets
    /// to. `begun` is when the stage's work began (making `t` is part of it).
    fn evolve(&mut self, name: &str, key: &str, reads: Vec<String>, mut t: Terrain, time: f64, begun: Instant) -> Result<Terrain, Stopped> {
        self.begin(name, key, reads)?;
        let prefix = format!("{}-{}-", name.split(' ').next().unwrap_or(name), key);
        let wanted = time.round() as u64;
        let done = |t: &Terrain| t.time >= time - 1e-9;
        // Seconds earlier builds spent on the state this one starts from.
        let mut before = 0.;
        let mut file = None;
        if time > 0. {
            let step = t.params.step;
            let whole = |at: f64| { let steps = at / step; (steps - steps.round()).abs() < 1e-9 };
            let usable = |s: &Snapshot| s.fits(&t) && s.time() <= time + 1e-9 && (whole(s.time()) || (s.time() - time).abs() < 1e-9);
            let found = self.store.states(&prefix).into_iter().filter(|(years, _, _)| *years <= wanted)
                .find_map(|(_, _, f)| self.store.read::<Snapshot>(&f, key).filter(|s| usable(&s.state)).map(|s| (f, s)));
            if let Some((f, saved)) = found {
                before = saved.seconds;
                t.restore(saved.state);
                file = Some(f);
            }
        }
        let reused = file.is_some() && done(&t);
        if !reused { file = None; }
        let mut seconds = before;
        if !done(&t) {
            let mut last = Instant::now();
            let this = &mut *self;
            t.run_while(time, &mut |t| {
                let fraction = (t.time / time).min(1.);
                this.tell(name, fraction, None, None);
                if !done(t) && (this.stopped || last.elapsed().as_secs_f64() >= this.checkpoint) {
                    let years = t.time.round() as u64;
                    let part = format!("{}{}.part.json", prefix, years);
                    let seconds = before + begun.elapsed().as_secs_f64();
                    let written = this.store.write(&part, name, key, seconds, &t.snapshot());
                    if written.is_some() { this.store.clear_checkpoints(&prefix, years, Some(&part)); }
                    let s = this.manifest.entry(name);
                    s.file = written;
                    s.fraction = fraction;
                    s.seconds = seconds;
                    this.save();
                    last = Instant::now();
                }
                !this.stopped
            });
            if !done(&t) {
                self.manifest.entry(name).status = Status::Stopped;
                self.save();
                return Err(Stopped { stage: name.to_string() });
            }
            seconds = before + begun.elapsed().as_secs_f64();
            file = self.store.write(&format!("{}{}.json", prefix, wanted), name, key, seconds, &t.snapshot());
            if file.is_some() { self.store.clear_checkpoints(&prefix, wanted, None); }
        }
        let summary = if reused {
            format!("Terrain: {} cells evolved for {} years, read from {}", t.domain.len(), time, file.as_deref().unwrap_or(""))
        } else {
            format!("Terrain: {} cells evolved for {} years in {:.1?}", t.domain.len(), time, begun.elapsed())
        };
        let picture = self.picture(format!("{}{}.png", prefix, wanted), |path| crate::terrain::map::write_map(&t, path, PICTURE));
        self.finish(name, Outcome { reused, seconds, file, picture, summary: Some(summary) });
        Ok(t)
    }
}

/// Build the world `d` describes, keeping its stages in `dir` (and taking from there the ones
/// it has), or in memory with none. `on_progress` is told how it goes, and returns whether to
/// carry on: after `false` the build saves where it is and returns `Stopped`.
pub fn build(d: &Description, dir: Option<&Path>, on_progress: &mut dyn FnMut(&Progress) -> bool) -> Result<World, Stopped> {
    build_with(d, dir, on_progress, CHECKPOINT)
}

/// Whether the world whose manifest is at `path` can be read whole, without simulating any of
/// it: the manifest and every stage's file are there, on disk or provided (`assets`), and
/// every stage is done.
pub fn readable(path: &Path) -> bool {
    let Some(manifest) = crate::assets::read(&path.to_string_lossy()).ok().and_then(|b| serde_json::from_slice::<Manifest>(&b).ok()) else { return false };
    let dir = path.parent().unwrap_or(Path::new(""));
    manifest.done() && manifest.stages.iter().all(|s| s.file.as_ref().is_none_or(|f| {
        let p = dir.join(f);
        p.exists() || crate::assets::is_provided(&p.to_string_lossy())
    }))
}

/// The world's key: a hash of its description.
fn world_key(d: &Description) -> String {
    key(&["world", &format!("{:?}", d)])
}

/// The name of the world's manifest in its directory: `world-<key>.json`.
pub fn manifest_file(d: &Description) -> String {
    format!("world-{}.json", world_key(d))
}

fn build_with(d: &Description, dir: Option<&Path>, on_progress: &mut dyn FnMut(&Progress) -> bool, checkpoint: f64) -> Result<World, Stopped> {
    let mut b = Builder::new(dir, on_progress);
    b.checkpoint = checkpoint;
    let world_key = world_key(d);
    b.manifest = Manifest { format: FORMAT, key: world_key.clone(), seed: d.params.planet.seed, stages: d.stages().iter().map(|n| Stage::pending(n)).collect() };
    b.manifest_file = Some(manifest_file(d));
    b.save();

    let params = &d.params;
    let radius = params.planet.radius;
    let time = d.time;
    let planet = b.planet(&params.planet)?;
    let climate = b.climate(params.climate.as_ref(), &planet)?;
    let site = b.site(&d.site, &planet)?;
    let frame = Frame::new(site.0, site.1, radius, d.exaggeration);

    // The simulations, coarsest first, each driving the next at its edge. Of the one around
    // the next: its name, and its surface at the cells' corners before it evolved.
    let mut outer: Option<(String, Vec<f64>)> = None;
    let mut built: Vec<Terrain> = vec![];
    if let Some(n) = d.planet_cells {
        let begun = Instant::now();
        let mut gp = params.clone();
        // At the planet's cells, kilometres wide, the ice can't drain down valleys.
        gp.glacier = None;
        let (key, reads) = b.chain(&["planet", &format!("{:?} {}", gp, n)], &["plates", "climate"]);
        let t = Terrain::new(Domain::sphere(n, radius), gp);
        outer = Some(("planet".to_string(), scenery::corner_heights(&t)));
        built.push(b.evolve("planet", &key, reads, t, time, begun)?);
    }
    let finest_half = d.levels.first().map_or(0., |l| l.cells as f64 * l.spacing / 2.);
    let centre = d.focus.centre(&frame, 0.5 * finest_half);
    for (k, l) in d.levels.iter().enumerate().rev() {
        // Glaciers and meandering channels are both finer than a coarse patch's cells: they
        // only run on the finest, where they are drawn.
        b.patch(d, &d.patch_name(k), l, (k == 0, k == 0), &centre, &frame, &mut outer, &mut built)?;
    }
    let mut close = false;
    if let (Some(l), Some(camera)) = (close_level(d, &frame, built.last()), &d.close) {
        close = true;
        // About the camera; or, where the scene pins its `focus`, about that, as the patches
        // are (about the camera, a camera moved a few hundred metres drew a different close
        // level with its rivers elsewhere).
        let centre = match &d.focus {
            Focus::Point(_) => d.focus.centre(&frame, 0.),
            Focus::Camera { .. } => camera.centre(&frame, 0.25 * l.cells as f64 * l.spacing),
        };
        // Its glaciers are the finest level's: ice moving over cells this fine needs steps
        // too short to run (25 times as many as there for the same cells), and the ice's
        // surface is smooth at a few hundred metres anyway.
        let refined = b.patch(d, &format!("patch {} m", l.spacing), &l, (false, true), &centre, &frame, &mut outer, &mut built)?;
        let n = built.len();
        let (around, close) = built.split_at_mut(n - 1);
        // (A close level too small for the patch around to resolve still takes its shape.)
        if !refined { take_shape(&mut close[0], &around[n - 2], CLOSE_FINER); }
        take_glaciers(&mut close[0], &around[n - 2]);
    }
    let mut patches = built;
    let globe = d.planet_cells.map(|_| patches.remove(0));
    patches.reverse();
    let manifest_path = b.manifest_file.as_deref().and_then(|f| b.store.path(f));
    Ok(World { site, frame, planet, climate, globe, patches, close, manifest: b.manifest, manifest_path })
}

/// The edge cells of the patch `t` that are not outlets (`Terrain::inlets`): all but those
/// where the water of `around`, the simulation it is nested in, leaves the patch for good.
/// Each edge cell's water is followed down `around`'s receivers from its cell there: the edge
/// is open if the water leaves the patch and doesn't come back in, as a river does that runs
/// out through a lake beside the patch and on through it again, and leaves it there, within
/// two of `around`'s cells, not after crossing the patch. So a river that comes in leaves
/// where `around`'s does, not by the nearest stretch of edge. (If no edge cell would be open,
/// all are.)
fn inlets(t: &Terrain, around: &Terrain) -> Vec<bool> {
    let crate::terrain::domain::Layout::Patch { up, east, north, n, spacing } = t.domain.layout else { return vec![] };
    let half = 0.5 * n as f64 * spacing;
    let inside = |c: usize| {
        if around.domain.dirs[c].dot(&up) <= 0.5 { return false; }
        let p = Domain::tangent(up, east, north, t.domain.radius, &around.domain.dirs[c]);
        p.0.abs() < half && p.1.abs() < half
    };
    let near = 2. * around.domain.min_spacing();
    // Whether the water of `around`'s cell `c` leaves the patch for good, and close to `q`.
    let leaves = |c: usize, q: (f64, f64)| {
        let mut out = false;
        let mut i = c;
        for _ in 0..around.domain.len() {
            if !inside(i) {
                if !out {
                    let p = Domain::tangent(up, east, north, t.domain.radius, &around.domain.dirs[i]);
                    if (p.0 - q.0).hypot(p.1 - q.1) > near { return false; }
                }
                out = true;
            } else if out { return false; }
            let r = around.receiver[i];
            if r == i { break; }
            i = r;
        }
        out
    };
    let closed: Vec<bool> = (0..t.domain.len()).map(|i| {
        if !t.domain.boundary[i] { return false; }
        let c = around.domain.cell_at(&t.domain.dirs[i]);
        !leaves(c, Domain::tangent(up, east, north, t.domain.radius, &t.domain.dirs[i]))
    }).collect();
    if (0..closed.len()).any(|i| t.domain.boundary[i] && !closed[i]) { closed } else { vec![false; closed.len()] }
}

/// The streams of the simulation a patch is nested in that it starts with laid in its ground
/// (`start_from`): those draining at least this many of that simulation's cells.
const STREAM_CELLS: f64 = 2.;

/// A patch refines the simulation it is nested in (`start_from`, `take_shape`) only if it spans
/// this many of that simulation's cells, so that they resolve its shape.
const REFINED_CELLS: f64 = 8.;

/// Start the patch `t` from `around`, the simulation it is nested in, `finer` times coarser:
/// its ground and sediment `around`'s at the end of its run, interpolated, plus `t`'s own noise
/// relief at the scales `around`'s cells don't resolve (its first ground less that smoothed over
/// one of `around`'s cells), fading to none at the patch's edge, which is `around`'s ground,
/// and on the floors of `around`'s valleys, from two of its cells' drainage to twenty.
fn start_from(t: &mut Terrain, around: &Terrain, finer: f64) {
    let crate::terrain::domain::Layout::Patch { n, .. } = t.domain.layout else { return };
    let corners = |v: &[f64]| scenery::corner_values(around, v);
    let (bed, sediment) = (corners(&around.bed), corners(&around.sediment));
    // How much of `around`'s cells' water drains through each place (in their logarithm, cells'
    // worth): its own relief is laid on the hillsides, not on the floors of `around`'s valleys,
    // which its rivers have planed (laid on them, it stood higher than the fall along the
    // valley, and the patch's rivers left the valleys for its hollows).
    let cell = around.domain.area.iter().sum::<f64>() / around.domain.len() as f64;
    let cells: Vec<f64> = around.drainage.iter().map(|a| (a / cell).max(1.).log10()).collect();
    let cells = corners(&cells);
    let r = (finer / 2.).round().max(1.) as isize;
    let mut smooth = t.bed.clone();
    for _ in 0..2 {
        smooth = box_filter(&smooth, n, r);
    }
    let fade = 2. * finer;
    for i in 0..t.domain.len() {
        let d = t.domain.dirs[i];
        let (x, z) = (i % n, i / n);
        let edge = x.min(z).min(n - 1 - x).min(n - 1 - z) as f64;
        let own = crate::procedural::nubis_clouds::smoothstep(0., fade, edge);
        let floor = crate::procedural::nubis_clouds::smoothstep(0.3, 1.3, scenery::sample(&around.domain, &cells, &d));
        t.bed[i] = scenery::sample(&around.domain, &bed, &d) + own * (1. - floor) * (t.bed[i] - smooth[i]);
        t.sediment[i] = scenery::sample(&around.domain, &sediment, &d).max(0.);
    }
    // And `around`'s streams laid in it at their own beds' heights, from each cell to the one it
    // drains to: interpolated from its cells' corners (each the mean of the cells about it), a
    // stream a cell wide was smeared into its banks, and dammed where it runs diagonally.
    let crate::terrain::domain::Layout::Patch { up, east, north, spacing, .. } = t.domain.layout else { return };
    let half = 0.5 * n as f64 * spacing;
    let at = |d: &Vector3<f64>| (d.dot(&up) > 0.5).then(|| Domain::tangent(up, east, north, t.domain.radius, d));
    let outlets = around.outlets();
    for j in 0..around.domain.len() {
        let r = around.receiver[j];
        if r == j || outlets[j] || around.drainage[j] < STREAM_CELLS * cell { continue; }
        let (Some(a), Some(b)) = (at(&around.domain.dirs[j]), at(&around.domain.dirs[r])) else { continue };
        let steps = ((b.0 - a.0).hypot(b.1 - a.1) / (0.4 * spacing)).ceil().max(1.) as usize;
        for k in 0..=steps {
            let s = k as f64 / steps as f64;
            let p = [a.0 + (b.0 - a.0) * s, a.1 + (b.1 - a.1) * s];
            if p[0].abs() >= half || p[1].abs() >= half { continue; }
            let c = crate::terrain::channel::point_cell(&t.domain, p);
            let h = around.bed[j] + (around.bed[r] - around.bed[j]) * s;
            if h < t.bed[c] {
                t.sediment[c] = (t.sediment[c] - (t.bed[c] - h)).max(0.);
                t.bed[c] = h;
            }
        }
    }
    t.restart();
}

/// The water the patch `t` takes in across its edge from `around`, the simulation it is
/// nested in (`Terrain::inflow`): wherever water in `around` flows from a cell outside the
/// patch to one inside it, that cell's drainage enters the patch where the flow crosses into
/// it, by the lowest of the patch's cells within a cell and a half of the crossing, just
/// inside the patch's edge cells (which drain out): in the river's valley, which the patch
/// starts with (`start_from`).
fn inflow(t: &Terrain, around: &Terrain) -> Vec<(u32, u32, f64)> {
    let crate::terrain::domain::Layout::Patch { up, east, north, n, spacing } = t.domain.layout else { return vec![] };
    let half = 0.5 * n as f64 * spacing;
    let margin = 2. * spacing;
    let inside = |p: (f64, f64)| p.0.abs() < half - margin && p.1.abs() < half - margin;
    let at = |d: &Vector3<f64>| (d.dot(&up) > 0.5).then(|| Domain::tangent(up, east, north, t.domain.radius, d));
    let outlets = around.outlets();
    let reach = 1.5 * spacing;
    let steps = (reach / spacing).ceil() as i64;
    let mut found = vec![];
    for j in 0..around.domain.len() {
        let r = around.receiver[j];
        // (A cell's own drainage alone is no river.)
        if r == j || outlets[j] || around.drainage[j] <= 2. * around.domain.area[j] { continue; }
        let (Some(a), Some(b)) = (at(&around.domain.dirs[j]), at(&around.domain.dirs[r])) else { continue };
        if inside(a) || !inside(b) { continue; }
        let mut entry = b;
        for k in 1..=64 {
            let s = k as f64 / 64.;
            let p = (a.0 + (b.0 - a.0) * s, a.1 + (b.1 - a.1) * s);
            if inside(p) { entry = p; break; }
        }
        // The lowest cell along the river's line within the reach of where it comes in: its
        // stream is laid there (`start_from`), and off the line it may be another valley.
        let length = (b.0 - a.0).hypot(b.1 - a.1).max(1e-9);
        let along = ((b.0 - a.0) / length, (b.1 - a.1) / length);
        let lowest = (0..=4 * steps)
            .map(|k| (entry.0 + along.0 * k as f64 * spacing / 4., entry.1 + along.1 * k as f64 * spacing / 4.))
            .filter(|&p| inside(p))
            .map(|p| crate::terrain::channel::point_cell(&t.domain, [p.0, p.1]))
            .min_by(|&x, &y| t.bed[x].total_cmp(&t.bed[y]).then(x.cmp(&y)));
        if let Some(cell) = lowest { found.push((cell as u32, j as u32, around.drainage[j])); }
    }
    found
}

/// A patch's centre, `c` metres along a tangent axis, snapped to an eighth of its `width`, so
/// nearby foci share it (and its cache). Quantised to a millimetre first: a focus at a round
/// number of metres, as scenes give them, can lie on a boundary between two snaps, and the
/// camera put above the ground (`object::above_ground`) and the scene then built about it reach
/// it by different arithmetic, which nested them about different patches (and stood the camera
/// tens of metres off the ground it was put on).
fn snap(c: f64, width: f64) -> f64 {
    ((c * 1e3).round() / 1e3 / (width / 8.)).round() * (width / 8.)
}

/// The close level `d` adds (`Description::close_level`), if its focus is a camera within
/// `CLOSE_HEIGHT` of the ground of `finest`, the finest patch built: as many cells as the finest
/// level, `CLOSE_FINER` times finer.
fn close_level(d: &Description, frame: &Frame, finest: Option<&Terrain>) -> Option<Level> {
    let (Some(Focus::Camera { location, above_ground, .. }), Some(l), Some(t)) = (&d.close, d.levels.first(), finest) else { return None };
    let height = if *above_ground { location.y } else {
        let (foot, h) = frame.on_planet(location);
        h - scenery::sample(&t.domain, &scenery::corner_heights(t), &foot)
    };
    (height < CLOSE_HEIGHT).then_some(Level { cells: l.cells, spacing: l.spacing / CLOSE_FINER })
}

/// Give the close level the shape of the patch around it at that patch's scale, keeping its
/// own finer relief: its surface raised or lowered by the difference between the two,
/// smoothed over `finer` of its cells (one cell of the patch around it). Run five times finer,
/// its rivers cut their valleys tens of metres deeper than the coarser patch's, which would
/// leave its edges standing as walls against the ground around it. At its edges it is that
/// patch's ground exactly, its own relief growing in over the next two of that patch's cells:
/// its simulation holds its edges at their first heights while the ground inside wears down,
/// leaving a rim with gullies along it.
///
/// And where that patch has a closed basin's floor (`Basins::floor`), the close level's is its
/// level floor: the close level's edges are outlets, so its rivers drained the basin and cut
/// gullies across the floor where the water stands and dries.
fn take_shape(close: &mut Terrain, around: &Terrain, finer: f64) {
    let crate::terrain::domain::Layout::Patch { n, .. } = close.domain.layout else { return };
    let surface = scenery::corner_values(around, &around.surface());
    let outer: Vec<f64> = close.domain.dirs.iter().map(|d| scenery::sample(&around.domain, &surface, d)).collect();
    let raw: Vec<f64> = (0..close.domain.len()).map(|i| outer[i] - close.bed[i] - close.ice[i]).collect();
    // Two box filters a cell of the patch around wide: a tent, smooth enough not to show.
    let r = (finer / 2.).round().max(1.) as isize;
    let mut diff = raw.clone();
    for _ in 0..2 {
        diff = box_filter(&diff, n, r);
    }
    let basins = around.basins();
    let floors: Vec<f64> = (0..around.domain.len()).map(|i| if basins.closed[i] && basins.floor[i] { 1. } else { 0. }).collect();
    let floors = scenery::corner_values(around, &floors);
    let fade = 2. * finer;
    for (i, b) in close.bed.iter_mut().enumerate() {
        let (x, z) = (i % n, i / n);
        let edge = x.min(z).min(n - 1 - x).min(n - 1 - z) as f64;
        let own = crate::procedural::nubis_clouds::smoothstep(0., fade, edge);
        // (Out to a cell beyond, where the ground cover's ragged shores of salt reach:
        // `scenery::Ground::cover`.)
        let floor = crate::procedural::nubis_clouds::smoothstep(0.02, 0.25, scenery::sample(&around.domain, &floors, &close.domain.dirs[i]));
        *b += raw[i] + own * (1. - floor) * (diff[i] - raw[i]);
    }
}

/// A box filter of radius `r` cells over an `n` x `n` grid (cell (i, j) at j * n + i), along
/// each axis in turn, clamped at the edges.
fn box_filter(v: &[f64], n: usize, r: isize) -> Vec<f64> {
    let pass = |v: &[f64], at: &dyn Fn(usize, usize) -> usize| {
        let mut out = vec![0.; v.len()];
        for line in 0..n {
            for k in 0..n {
                let (lo, hi) = ((k as isize - r).max(0) as usize, ((k as isize + r) as usize).min(n - 1));
                let sum: f64 = (lo..=hi).map(|m| v[at(line, m)]).sum();
                out[at(line, k)] = sum / (hi - lo + 1) as f64;
            }
        }
        out
    };
    let rows = pass(v, &|j, i| j * n + i);
    pass(&rows, &|i, j| j * n + i)
}

/// Give `close`, a close level evolved without glaciers, those of `around`, the patch around it:
/// where `around` has ice, its ice, and its bed and sediment beneath, fading into `close`'s own
/// over the ice's first 30 m of thickness; and its till wherever it has more (moraines left by
/// the ice, as a field: their relief is too fine for `around`).
fn take_glaciers(close: &mut Terrain, around: &Terrain) {
    if around.params.glacier.is_none() { return; }
    let corners = |v: &[f64]| scenery::corner_values(around, v);
    let (ice, bed, sediment, till) = (corners(&around.ice), corners(&around.bed), corners(&around.sediment), corners(&around.till));
    for i in 0..close.domain.len() {
        let d = close.domain.dirs[i];
        let at = |c: &[f64]| scenery::sample(&around.domain, c, &d);
        let h = at(&ice).max(0.);
        if h > 0. {
            let w = crate::procedural::nubis_clouds::smoothstep(0., 30., h);
            close.bed[i] += w * (at(&bed) - close.bed[i]);
            close.sediment[i] += w * (at(&sediment).max(0.) - close.sediment[i]);
            close.ice[i] = h;
        }
        // (Till is sediment: where the ice left more than the close level's own rivers did,
        // the ground there is till to that depth.)
        let t = at(&till).max(0.);
        if t > close.till[i] {
            close.till[i] = t;
            close.sediment[i] = close.sediment[i].max(t);
        }
    }
}

/// What `survey` finds of a world.
pub struct Survey {
    pub planet: Planet,
    pub climate: Option<Arc<Climate>>,
    /// The site's latitude and longitude, degrees.
    pub site: (f64, f64),
}

/// The planet, its climate and the site of a world, without its landscape: what the weather
/// reads of one. Taken from `dir` where it has them, and kept there, as `build` does (but with
/// no manifest: this is part of a build, not one).
pub fn survey(params: &TerrainParams, site: &Site, dir: Option<&Path>, on_progress: &mut dyn FnMut(&Progress) -> bool)
    -> Result<Survey, Stopped>
{
    let mut b = Builder::new(dir, on_progress);
    let planet = b.planet(&params.planet)?;
    let climate = b.climate(params.climate.as_ref(), &planet)?;
    let site = b.site(site, &planet)?;
    Ok(Survey { planet, climate, site })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::tectonics::TectonicsParams;

    /// A world small enough to build in a second or two.
    fn tiny(seed: u64) -> Description {
        let mut params = TerrainParams::default();
        params.planet.seed = seed;
        params.planet.tectonics = Some(TectonicsParams { cells: 12, age: 20., ..TectonicsParams::default() });
        params.climate = Some(ClimateParams { cells: 8, warming: -8., ..ClimateParams::default() });
        params.step = 500.;
        Description {
            params, site: Site::Mountains, time: 3000., planet_cells: Some(6),
            levels: vec![Level { cells: 16, spacing: 1000. }, Level { cells: 12, spacing: 5000. }],
            focus: Focus::Camera { location: Vector3::new(0., 3000., 0.), lookat: Vector3::new(0., 0., -1000.), above_ground: false },
            exaggeration: 1., close: None,
        }
    }

    fn directory(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("world-test-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn quietly(d: &Description, dir: Option<&Path>) -> World {
        build(d, dir, &mut |_| true).unwrap()
    }

    fn same(a: &World, b: &World) {
        assert_eq!(a.site, b.site);
        assert_eq!(a.patches.len(), b.patches.len());
        for (x, y) in a.patches.iter().chain(&a.globe).zip(b.patches.iter().chain(&b.globe)) {
            assert_eq!(x.time, y.time);
            assert_eq!(x.bed, y.bed);
            assert_eq!(x.ice, y.ice);
            assert_eq!(x.sediment, y.sediment);
            assert_eq!(x.drainage, y.drainage);
            assert_eq!(x.precipitation, y.precipitation);
        }
    }

    /// A world directory that can't be written, as in a browser, is read from the files its
    /// host provided: a world built elsewhere is taken whole from them, and nothing is written.
    #[test]
    fn test_a_world_is_read_from_provided_files() {
        let d = tiny(31);
        let dir = directory("provided");
        let built = quietly(&d, Some(&dir));
        // Under a file, so no directory can be made there.
        let elsewhere = PathBuf::from(format!("Cargo.toml/world-provided-{}", std::process::id()));
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let name = e.file_name().into_string().unwrap();
            crate::assets::provide(&elsewhere.join(&name).to_string_lossy(), std::fs::read(e.path()).unwrap());
        }
        assert!(crate::assets::is_provided(&elsewhere.join(manifest_file(&d)).to_string_lossy()));
        let again = quietly(&d, Some(&elsewhere));
        same(&built, &again);
        assert!(again.manifest.stages.iter().all(|s| s.reused), "{:?}", again.manifest.stages);
        assert!(again.manifest_path.is_none_or(|p| !p.exists()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_a_focus_on_a_snaps_boundary_snaps_the_same_way_however_it_was_reached() {
        // 3600 m is half way between snaps of 2400 m (a patch 19.2 km wide).
        let at = snap(3600., 19200.);
        for c in [3600. - 1e-9, 3600. + 1e-9, 3600. - 1e-6, 3600. + 1e-6, 3600.0001] {
            assert_eq!(snap(c, 19200.), at, "{}", c);
        }
        assert_eq!(snap(-3600. + 1e-9, 19200.), snap(-3600., 19200.));
        assert_eq!(snap(1000., 19200.), 0.);
        assert_eq!(snap(1300., 19200.), 2400.);
    }

    #[test]
    fn test_a_close_level_takes_the_shape_of_the_patch_around_it() {
        // The finest level, and a close level five times finer about the camera.
        let mut d = tiny(5);
        d.close = Some(Focus::Camera { location: Vector3::new(0., 300., 0.), lookat: Vector3::new(0., 0., -1000.), above_ground: true });
        let w = quietly(&d, None);
        let (close, around) = (&w.patches[0], &w.patches[1]);
        assert_eq!(w.patches.len(), 3);
        assert_eq!(close.domain.area[0].sqrt().round(), 200.);
        let corners = scenery::corner_values(around, &around.surface());
        // At the scale of the patch around it, the close level is that patch's ground: no
        // higher or lower on the whole, nor along its edges, where it meets that patch.
        let surface = close.surface();
        let outer: Vec<f64> = close.domain.dirs.iter().map(|d| scenery::sample(&around.domain, &corners, d)).collect();
        let offset = |keep: &dyn Fn(usize) -> bool| {
            let cells: Vec<usize> = (0..surface.len()).filter(|&i| keep(i)).collect();
            cells.iter().map(|&i| surface[i] - outer[i]).sum::<f64>() / cells.len() as f64
        };
        let (whole, edges) = (offset(&|_| true), offset(&|i| close.domain.boundary[i]));
        assert!(whole.abs() < 3. && edges.abs() < 0.01, "{} {}", whole, edges);
        // A constant is its own average.
        assert!(box_filter(&vec![2.; 25], 5, 2).iter().all(|&v| (v - 2.).abs() < 1e-12));
    }

    /// The finest patch's rivers run where the coarser patch's do: by each stretch of the
    /// coarser patch's rivers across the finest, the finest has a cell within one of the
    /// coarser cells' spacing draining at least half as much, away from the finer patch's sea
    /// and the coarser one's lakes (across a lake, water takes any path over its level; the
    /// lake is drawn, not it). Over worlds of several seeds, evolved long enough to have cut
    /// rivers. (In a warm climate: under glaciers the water is routed over the ice.)
    #[test]
    fn test_a_patchs_rivers_run_where_the_coarser_patchs_do() {
        let (mut stretches, mut followed) = (0, 0);
        // (Seeds of their own: the plates of a seed another test builds are shared in memory.)
        for seed in [21, 22, 23] {
            let mut d = tiny(seed);
            d.levels = vec![Level { cells: 40, spacing: 400. }, Level { cells: 32, spacing: 2000. }];
            d.time = 100_000.;
            if let Some(c) = d.params.climate.as_mut() { c.warming = 0.; }
            let w = quietly(&d, None);
            let (fine, coarse) = (&w.patches[0], &w.patches[1]);
            let crate::terrain::domain::Layout::Patch { up, east, north, n, spacing } = fine.domain.layout else { panic!() };
            let half = 0.5 * n as f64 * spacing - 2. * spacing;
            let reach = coarse.domain.min_spacing();
            let sea = fine.sea_cells();
            let surface = coarse.surface();
            let filled = crate::terrain::flow::route(&coarse.domain, &surface, &coarse.outlets(), &vec![1.; coarse.domain.len()]).filled;
            for j in 0..coarse.domain.len() {
                let r = coarse.receiver[j];
                if r == j || !crate::terrain::map::is_river(coarse, j) { continue; }
                if filled[j] > surface[j] + 1. || filled[r] > surface[r] + 1. { continue; }
                let a = Domain::tangent(up, east, north, fine.domain.radius, &coarse.domain.dirs[j]);
                let b = Domain::tangent(up, east, north, fine.domain.radius, &coarse.domain.dirs[r]);
                let m = (0.5 * (a.0 + b.0), 0.5 * (a.1 + b.1));
                if m.0.abs() > half || m.1.abs() > half { continue; }
                let near: Vec<usize> = (0..fine.domain.len()).filter(|&i| {
                    let p = crate::terrain::channel::cell_point(&fine.domain, i);
                    (p[0] - m.0).hypot(p[1] - m.1) < reach
                }).collect();
                // (Where the finer patch has the sea, a river ends: its coast needn't be the
                // coarser one's.)
                if near.iter().any(|&i| sea[i]) { continue; }
                stretches += 1;
                let most = near.iter().map(|&i| fine.drainage[i]).fold(0., f64::max);
                if most >= 0.5 * coarse.drainage[j] { followed += 1; }
            }
        }
        assert!(stretches >= 10, "only {} stretches of the coarser patches' rivers cross the finest", stretches);
        assert!(followed as f64 >= 0.9 * stretches as f64, "{} of {} stretches followed", followed, stretches);
    }

    /// With the focus pinned to a point, the close level is about it, not the camera: cameras
    /// a kilometre apart near the ground see the same close level.
    #[test]
    fn test_a_pinned_focus_pins_the_close_level() {
        let at = |x: f64| {
            let mut d = tiny(5);
            d.focus = Focus::Point(Vector3::new(0., 0., 0.));
            d.close = Some(Focus::Camera { location: Vector3::new(x, 300., 0.), lookat: Vector3::new(x, 0., -1000.), above_ground: true });
            quietly(&d, None)
        };
        let (a, b) = (at(0.), at(1000.));
        assert_eq!(a.patches.len(), 3);
        assert_eq!(a.patches[0].domain.dirs, b.patches[0].domain.dirs);
        assert_eq!(a.patches[0].bed, b.patches[0].bed);
    }

    /// The rivers crossing into a patch from the simulation around it carry their water
    /// through it: every cell from where one enters to where the patch's water leaves drains
    /// at least what it brought.
    #[test]
    fn test_rivers_carry_their_water_into_the_patches_nested_in_them() {
        let w = quietly(&tiny(5), None);
        let entries: usize = w.patches.iter().map(|t| t.inflow.len()).sum();
        assert!(entries > 0, "no river crosses into a patch");
        for t in &w.patches {
            for &(cell, _, area) in &t.inflow {
                let mut i = cell as usize;
                for _ in 0..t.domain.len() {
                    assert!(t.drainage[i] >= area * (1. - 1e-9), "cell {} drains {} of the {} that came in", i, t.drainage[i], area);
                    if t.receiver[i] == i { break; }
                    i = t.receiver[i];
                }
            }
        }
    }

    #[test]
    fn test_keys_are_fnv_and_keep_their_parts_apart() {
        // FNV-1a of the format, a zero byte and "a", worked by hand from the definition.
        let mut h: u64 = 0xcbf29ce484222325;
        for b in FORMAT.to_string().bytes().chain([0, b'a']) { h = (h ^ b as u64).wrapping_mul(0x100000001b3); }
        assert_eq!(key(&["a"]), format!("{:016x}", h));
        assert_ne!(key(&["ab", "c"]), key(&["a", "bc"]));
        assert_ne!(key(&["a", ""]), key(&["a"]));
    }

    #[test]
    fn test_progress_is_data_a_server_can_stream() {
        let e = Progress { stage: "planet".to_string(), fraction: 0.25, message: None, picture: None };
        let json = serde_json::to_string(&e).unwrap();
        assert_eq!(json, r#"{"stage":"planet","fraction":0.25}"#);
        assert_eq!(serde_json::from_str::<Progress>(&json).unwrap(), e);
    }

    #[test]
    fn test_manifest_lists_what_the_world_is_made_of() {
        let dir = directory("manifest");
        let d = tiny(11);
        let mut events = vec![];
        let w = build(&d, Some(&dir), &mut |e| { events.push(e.clone()); true }).unwrap();
        let names: Vec<&str> = w.manifest.stages.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["plates", "climate", "site", "planet", "patch 5000 m", "patch 1000 m"]);
        assert!(w.manifest.done());
        // What is on disk is what the build returned, and every stage's files are there.
        let path = w.manifest_path.clone().unwrap();
        assert_eq!(path.file_name().unwrap().to_str().unwrap(), format!("world-{}.json", w.manifest.key));
        assert_eq!(Manifest::read(&path).unwrap(), w.manifest);
        for s in &w.manifest.stages {
            assert!(s.key.is_some() && s.summary.is_some(), "{:?}", s);
            assert!(dir.join(s.file.as_ref().unwrap()).exists(), "{:?}", s);
            if s.name != "site" { assert!(dir.join(s.picture.as_ref().unwrap()).exists(), "{:?}", s); }
        }
        // A stage reads the ones its key was made from.
        assert_eq!(w.manifest.stage("patch 1000 m").unwrap().reads, ["patch 5000 m", "plates", "climate"]);
        assert_eq!(w.manifest.stage("planet").unwrap().reads, ["plates", "climate"]);
        // Events: each stage from 0 to 1, in order, fractions never falling within a stage.
        for pair in events.windows(2) {
            assert!(pair[0].stage != pair[1].stage || pair[0].fraction <= pair[1].fraction, "{:?}", pair);
        }
        for n in names {
            let of: Vec<&Progress> = events.iter().filter(|e| e.stage == n).collect();
            assert_eq!(of.first().unwrap().fraction, 0.);
            assert_eq!(of.last().unwrap().fraction, 1.);
            assert!(of.last().unwrap().message.is_some());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_second_build_reuses_everything_and_is_the_same_world() {
        let dir = directory("reuse");
        let d = tiny(12);
        let memory = quietly(&d, None);
        assert!(memory.manifest_path.is_none() && memory.manifest.stages.iter().all(|s| s.file.is_none()));
        let first = quietly(&d, Some(&dir));
        assert!(first.manifest.stages.iter().filter(|s| s.name != "plates" && s.name != "climate").all(|s| !s.reused));
        let files = |dir: &Path| { let mut f: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| (e.file_name(), e.metadata().unwrap().modified().unwrap())).collect(); f.sort(); f };
        let before = files(&dir);
        let second = quietly(&d, Some(&dir));
        assert!(second.manifest.stages.iter().all(|s| s.reused && s.status == Status::Done), "{:?}", second.manifest);
        // The seconds a reused stage reports are those it took to build.
        assert_eq!(second.manifest.stage("patch 1000 m").unwrap().seconds, first.manifest.stage("patch 1000 m").unwrap().seconds);
        // Nothing but the manifest was written again.
        let after = files(&dir);
        let unchanged = |f: &&(std::ffi::OsString, std::time::SystemTime)| !f.0.to_str().unwrap().starts_with("world-");
        assert_eq!(before.iter().filter(unchanged).collect::<Vec<_>>(), after.iter().filter(unchanged).collect::<Vec<_>>());
        same(&memory, &first);
        same(&memory, &second);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_the_planet_and_climate_come_back_from_their_files_to_the_bit() {
        let dir = directory("planet");
        let d = tiny(13);
        let w = quietly(&d, Some(&dir));
        let store = Store::open(Some(&dir));
        let radius = d.params.planet.radius;
        let stage = w.manifest.stage("plates").unwrap();
        let saved = store.read::<CrustState>(stage.file.as_ref().unwrap(), stage.key.as_ref().unwrap()).unwrap();
        let crust = Crust::from_state(saved.state, 12, d.params.planet.tectonics.as_ref().unwrap().hotspots, radius).unwrap();
        let ours = w.planet.crust.as_ref().unwrap();
        assert_eq!(serde_json::to_string(&crust.state()).unwrap(), serde_json::to_string(&ours.state()).unwrap());
        let stage = w.manifest.stage("climate").unwrap();
        let saved = store.read::<ClimateState>(stage.file.as_ref().unwrap(), stage.key.as_ref().unwrap()).unwrap();
        let climate = Climate::from_state(saved.state, d.params.climate.clone().unwrap(), radius).unwrap();
        let ours = w.climate.as_ref().unwrap();
        for dir in [Vector3::new(1., 0., 0.), Vector3::new(0.3, 0.8, -0.5).normalize(), Vector3::new(-0.6, -0.2, 0.7).normalize()] {
            assert_eq!(crust.elevation(&dir), w.planet.crust.as_ref().unwrap().elevation(&dir));
            assert_eq!(crust.plate_at(&dir), w.planet.crust.as_ref().unwrap().plate_at(&dir));
            let (a, b) = (climate.local(&dir, 100.), ours.local(&dir, 100.));
            assert_eq!((a.mean, a.summer, a.winter, a.precipitation), (b.mean, b.summer, b.winter, b.precipitation));
            assert_eq!(climate.continentality(&dir), ours.continentality(&dir));
        }
        // A file of another key, or of another grid, isn't taken for this one.
        assert!(store.read::<CrustState>(w.manifest.stage("plates").unwrap().file.as_ref().unwrap(), "0000000000000000").is_none());
        let saved = store.read::<CrustState>(w.manifest.stage("plates").unwrap().file.as_ref().unwrap(), w.manifest.stage("plates").unwrap().key.as_ref().unwrap()).unwrap();
        assert!(Crust::from_state(saved.state, 16, d.params.planet.tectonics.as_ref().unwrap().hotspots, radius).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_stopped_build_resumes_to_the_same_world() {
        let dir = directory("resume");
        let d = tiny(14);
        // Stop half way through the finest patch.
        let stopped = build(&d, Some(&dir), &mut |e| !(e.stage == "patch 1000 m" && e.fraction >= 0.5)).err().unwrap();
        assert_eq!(stopped, Stopped { stage: "patch 1000 m".to_string() });
        let path = dir.join(format!("world-{}.json", key(&["world", &format!("{:?}", d)])));
        let m = Manifest::read(&path).unwrap();
        let s = m.stage("patch 1000 m").unwrap();
        assert_eq!((s.status, s.fraction), (Status::Stopped, 0.5));
        assert_eq!(m.stage("patch 5000 m").unwrap().status, Status::Done);
        let part = format!("patch-{}-1500.part.json", s.key.as_ref().unwrap());
        assert!(dir.join(&part).exists());
        // And at a stage's start: nothing of it is begun.
        let again = build(&d, Some(&dir), &mut |e| e.stage != "patch 5000 m").err().unwrap();
        assert_eq!(again.stage, "patch 1000 m");
        // Taken up: the stages before are reused, the patch goes on from its checkpoint.
        let mut first = None;
        let w = build(&d, Some(&dir), &mut |e| { if e.stage == "patch 1000 m" && e.fraction > 0. && first.is_none() { first = Some(e.fraction); } true }).unwrap();
        assert!(first.unwrap() > 0.5, "{:?}", first);
        assert!(w.manifest.done());
        assert!(w.manifest.stage("patch 5000 m").unwrap().reused);
        assert!(!w.manifest.stage("patch 1000 m").unwrap().reused);
        assert!(!dir.join(&part).exists(), "the checkpoint is replaced by the result");
        same(&w, &quietly(&d, None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_checkpoints_are_written_as_a_stage_runs() {
        let dir = directory("checkpoint");
        let d = tiny(15);
        // A checkpoint after every step: each replaces the one before, and the result them all.
        let mut most = 0;
        let w = build_with(&d, Some(&dir), &mut |_| {
            most = most.max(std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_str().unwrap().ends_with(".part.json")).count());
            true
        }, 0.).unwrap();
        assert!(most >= 1 && most <= 3, "{}", most);
        assert!(std::fs::read_dir(&dir).unwrap().flatten().all(|e| !e.file_name().to_str().unwrap().contains(".part.")));
        same(&w, &quietly(&d, None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_a_change_rebuilds_from_the_stage_it_touches() {
        let dir = directory("tweak");
        let d = tiny(16);
        let first = quietly(&d, Some(&dir));
        // Glaciers only run on the finest patch: nothing else reads their parameters.
        let mut colder = d.clone();
        colder.params.glacier.as_mut().unwrap().ela_amplitude += 100.;
        let w = quietly(&colder, Some(&dir));
        for s in &w.manifest.stages {
            assert_eq!(s.reused, s.name != "patch 1000 m", "{:?}", s);
            let was = first.manifest.stage(&s.name).unwrap();
            assert_eq!(s.key == was.key, s.name != "patch 1000 m", "{:?}", s);
        }
        assert_ne!(w.manifest.key, first.manifest.key);
        // The rivers run everywhere: every simulation is rebuilt, the planet and its climate
        // are not.
        let mut wetter = d.clone();
        wetter.params.fluvial.k *= 2.;
        let w = quietly(&wetter, Some(&dir));
        for s in &w.manifest.stages {
            assert_eq!(s.reused, ["plates", "climate", "site"].contains(&s.name.as_str()), "{:?}", s);
        }
        // Later in time: the planet's simulation goes on from where it was, the patches (whose
        // edges follow it over the whole time) start again.
        let mut later = d.clone();
        later.time = 4000.;
        let mut from = None;
        let w = build(&later, Some(&dir), &mut |e| { if e.stage == "planet" && e.fraction > 0. && from.is_none() { from = Some(e.fraction); } true }).unwrap();
        assert_eq!(from, Some(0.875), "from 3000 years, the first step ends at 3500 of 4000");
        assert_eq!(w.manifest.stage("planet").unwrap().key, first.manifest.stage("planet").unwrap().key);
        same(&w, &quietly(&later, None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_survey_shares_the_worlds_planet() {
        let dir = directory("survey");
        let d = tiny(17);
        let Survey { planet, climate, site } = survey(&d.params, &d.site, Some(&dir), &mut |_| true).unwrap();
        let w = quietly(&d, Some(&dir));
        assert_eq!(site, w.site);
        assert!(Arc::ptr_eq(planet.crust.as_ref().unwrap(), w.planet.crust.as_ref().unwrap()));
        assert!(Arc::ptr_eq(climate.as_ref().unwrap(), w.climate.as_ref().unwrap()));
        assert!(w.manifest.stage("site").unwrap().reused);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
