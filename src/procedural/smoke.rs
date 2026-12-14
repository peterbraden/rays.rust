//! # Smoke
//!
//! Smoke from a chimney, a bonfire or a vent, simulated: hot, sooty air leaving a source,
//! rising by its buoyancy, mixing with the air about it as it goes and bent over by the wind,
//! around whatever solid is in its way. The flow is the fluid module's (`fluid::Flow`), in a box
//! of open air over the ground (`fluid::flow::OPEN_AIR`); what is particular to smoke is here,
//! after R. Fedkiw, J. Stam and H. W. Jensen, "Visual Simulation of Smoke" (SIGGRAPH 2001):
//!
//! * **Temperature and soot**, carried with the flow: the excess temperature T' over the
//!   ambient air (K), and the soot's concentration (1 at the source; the renderer's `density`
//!   turns it into extinction).
//! * **Buoyancy**: f = (g T'/T₀ - α s) upwards, the Boussinesq approximation for hot air (T₀ the
//!   ambient temperature) less the soot's weight.
//! * **The source**: a ball where, each step, the air is made at least as hot and sooty as the
//!   source's and rises at least at its exit speed; flickering a little from step to step, as
//!   a fire's output does, which with vorticity confinement breaks the plume into eddies.
//! * **Mixing**: the turbulence finer than the grid as an eddy viscosity (Smagorinsky's, as the
//!   cumulus's), diffusing momentum, heat and soot alike; with it a plume entrains the air
//!   about it and widens with height as real ones do (Morton, Taylor and Turner, "Turbulent
//!   gravitational convection from maintained and instantaneous sources", Proc. R. Soc. A 234,
//!   1956: the radius about a sixth of the height, `test_a_plume_widens_with_height`).
//! * **Wind**: in the grid itself (not added over it, so it flows around solids), kept up near
//!   the box's sides by relaxing the air there towards it.
//!
//! The soot reaches the renderer as a voxel grid (`volume::grid::Grid`, `SmokeSimulation::soot_grid`).

use crate::fluid::flow::{strain_rate, OPEN_AIR};
use crate::fluid::{Field, Flow};
use crate::na::{Vector2, Vector3};
use crate::noise::worley_hash;
use crate::volume::grid::Grid;
use rayon::prelude::*;

const GRAVITY: f64 = 9.81;
/// Smagorinsky's constant.
const SMAGORINSKY: f64 = 0.17;
/// Cells from an open side over which the wind is restored, and how fast at the side (1/s).
const SPONGE_CELLS: usize = 4;
const SPONGE_RATE: f64 = 1.;

/// Where smoke comes from.
#[derive(Debug, Clone, Copy)]
pub struct Source {
    /// Its centre, m from the box's lowest corner, and radius (m).
    pub centre: Vector3<f64>,
    pub radius: f64,
    /// The air's excess temperature there (K), its soot (relative), and how fast it leaves,
    /// upwards (m/s).
    pub temperature: f64,
    pub soot: f64,
    pub speed: f64,
    /// How much its output flickers from step to step (0 for steady).
    pub flicker: f64,
}

#[derive(Debug, Clone)]
pub struct SmokeParams {
    /// Cells along x, y (up) and z, and their size (m).
    pub size: (usize, usize, usize),
    pub cell: f64,
    pub source: Source,
    /// Solid boxes (m from the box's lowest corner: least corner, greatest corner).
    pub solids: Vec<(Vector3<f64>, Vector3<f64>)>,
    /// The wind, m/s along x and z.
    pub wind: Vector2<f64>,
    /// The ambient air's temperature (K).
    pub ambient: f64,
    /// The soot's weight in the buoyancy (m/s² per unit of soot).
    pub soot_weight: f64,
    /// Vorticity confinement's strength.
    pub vorticity: f64,
    /// How fast the soot thins out (1/s) and the heat is lost other than by mixing (1/s).
    pub dissipation: f64,
    pub cooling: f64,
    /// The eddy diffusivity of heat and soot over the eddy viscosity (1 / turbulent Prandtl number).
    pub mixing: f64,
    /// The mixing length per metre from the source (`SmokeSimulation::eddy_viscosity`).
    pub mixing_length: f64,
    pub max_step: f64,
    /// How many cells the fastest air may cross in a step (`Flow::stable_step`).
    pub courant: f64,
    pub seed: u64,
    /// Whether to simulate on the GPU (`fluid::gpu`; the CPU where there is none). Its steps
    /// are in f32, so it parts from the CPU's as chaotic flows do: part of the cache's key.
    pub gpu: bool,
}

impl Default for SmokeParams {
    /// A chimney's smoke in a light breeze: a box 6 by 12 by 6 m at 12.5 cm, the stack's mouth
    /// near one end.
    fn default() -> SmokeParams {
        SmokeParams {
            size: (48, 96, 48),
            cell: 0.125,
            source: Source { centre: Vector3::new(1.5, 0.5, 3.), radius: 0.2, temperature: 150., soot: 1., speed: 1.5, flicker: 0.3 },
            solids: vec![],
            wind: Vector2::new(0.5, 0.),
            ambient: 273.,
            soot_weight: 0.,
            vorticity: 0.2,
            dissipation: 0.,
            cooling: 0.,
            mixing: 1.4,
            mixing_length: 0.025,
            max_step: 0.1,
            courant: 2.,
            seed: 0,
            gpu: false,
        }
    }
}

pub struct SmokeSimulation {
    pub params: SmokeParams,
    /// In f32: a step's work is mostly reading the fields, and the temperature is kept as its
    /// excess over the ambient, so seven digits are ample.
    pub flow: Flow<f32>,
    /// The excess temperature (K) and soot at the cells' centres.
    pub temperature: Field<f32>,
    pub soot: Field<f32>,
    pub time: f64,
    pub steps: u64,
    /// The source's cells.
    source: Vec<usize>,
}

impl SmokeSimulation {
    pub fn new(params: SmokeParams) -> SmokeSimulation {
        let mut flow: Flow<f32> = Flow::with_sides(params.size, params.cell, Vector2::zeros(), OPEN_AIR);
        let temperature = flow.centred_field();
        let soot = flow.centred_field();
        let solid: Vec<bool> = (0..flow.cells()).map(|n| {
            let p = temperature.position(n);
            params.solids.iter().any(|(lo, hi)| (0..3).all(|a| p[a] >= lo[a] && p[a] <= hi[a]))
        }).collect();
        flow.set_solid(solid);
        let source = (0..flow.cells()).filter(|n| (temperature.position(*n) - params.source.centre).norm() <= params.source.radius).collect();
        let mut sim = SmokeSimulation { params, flow, temperature, soot, time: 0., steps: 0, source };
        // The wind everywhere, then made to go around the solids.
        let wind = sim.params.wind;
        sim.flow.u.data.iter_mut().for_each(|u| *u = wind.x as f32);
        sim.flow.w.data.iter_mut().for_each(|w| *w = wind.y as f32);
        sim.flow.project();
        sim
    }

    /// The source's cells (indices of a centred field).
    pub fn source_cells(&self) -> &[usize] {
        &self.source
    }

    /// The smoke's centre of mass, m from the box's corner (for tests).
    pub fn centroid(&self) -> Option<Vector3<f64>> {
        let total: f64 = self.soot.data.iter().map(|x| *x as f64).sum();
        if total <= 0. {
            return None;
        }
        Some((0..self.soot.data.len()).map(|n| self.soot.position(n) * self.soot.data[n] as f64).sum::<Vector3<f64>>() / total)
    }

    /// Feeds the source: its cells at least as hot and sooty as it, rising at least as fast.
    fn feed(&mut self) {
        let s = self.params.source;
        let flicker = 1. + s.flicker * (2. * worley_hash(self.steps as u32, 7, 11, self.params.seed as u32) - 1.);
        let (nx, _, nz) = self.params.size;
        for &n in &self.source {
            // Each cell flickers on its own too, so the plume isn't a perfect cylinder.
            let local = 1. + s.flicker * (2. * worley_hash(n as u32, self.steps as u32, 3, self.params.seed as u32) - 1.);
            let f = (flicker * local).max(0.);
            self.temperature.data[n] = self.temperature.data[n].max((s.temperature * f) as f32);
            self.soot.data[n] = self.soot.data[n].max((s.soot * f) as f32);
            let (i, j, k) = (n % nx, n / (nx * nz), (n / nx) % nz);
            for face in [j, j + 1] {
                let m = self.flow.v.idx(i, face, k);
                if face > 0 {
                    self.flow.v.data[m] = self.flow.v.data[m].max((s.speed * f) as f32);
                }
            }
        }
    }

    /// The eddy viscosity (m²/s) per cell, ν = ℓ² |S|, capped where explicit diffusion of the
    /// scalars would be unstable over `dt`.
    ///
    /// The mixing length ℓ is the larger of Smagorinsky's, C_s h, and Prandtl's for the plume:
    /// a fixed share of its width, which in a self-similar plume grows in proportion to the
    /// distance travelled, so `mixing_length` times the distance from the source. The eddies
    /// that entrain the air about a plume are as wide as it, far wider than the grid's cells,
    /// and with Smagorinsky's length alone the plume is a laminar column at a Reynolds number of
    /// some hundred, accelerating as it rises (`measure_plume_spread`). Measured eddy
    /// viscosities of round plumes and jets, about 0.028 w b (w the centreline speed, b the
    /// half-width; S. B. Pope, "Turbulent Flows", 2000, section 5.1), make ℓ about a sixth of
    /// the half-width, and the half-width a tenth of the height: ℓ ≈ 0.017 times the distance.
    /// 0.025 matches the spread of a plume's concentration as Papanicolaou and List measured it
    /// ("Investigations of round vertical turbulent buoyant jets", J. Fluid Mech. 195, 1988:
    /// a Gaussian of e-folding radius 0.112 z), which 0.017 falls short of (0.097) and 0.03
    /// overshoots (0.126) on a grid of quarter-metre cells.
    fn eddy_viscosity(&self, dt: f64) -> Vec<f64> {
        let h = self.params.cell;
        let limit = h * h / (6. * self.params.mixing.max(1.) * dt);
        let (source, c) = (self.params.source.centre, self.params.mixing_length);
        let field = &self.temperature;
        self.flow.velocity_gradients().par_iter().enumerate().map(|(n, g)| {
            let l = (SMAGORINSKY * h).max(c * (field.position(n) - source).norm());
            (l * l * strain_rate(g).sqrt()).min(limit)
        }).collect()
    }

    /// Relaxes the horizontal wind towards the steady wind near the open sides (the faces of
    /// solids, moved too, are held still again by the projection).
    fn restore_wind(&mut self, dt: f64) {
        let wind = self.params.wind;
        let weight = |x: usize, n: usize| {
            let d = x.min(n - x);
            if d >= SPONGE_CELLS { 0. } else { 1. - (-dt * SPONGE_RATE * (1. - d as f64 / SPONGE_CELLS as f64)).exp() }
        };
        for (f, target) in [(&mut self.flow.u, wind.x), (&mut self.flow.w, wind.y)] {
            let (sx, sz) = (f.sx, f.sz);
            f.data.par_iter_mut().enumerate().for_each(|(m, x)| {
                let (i, k) = (m % sx, (m / sx) % sz);
                let a = weight(i, sx - 1).max(weight(k, sz - 1));
                if a > 0. {
                    *x += ((target - *x as f64) * a) as f32;
                }
            });
        }
    }

    pub fn step(&mut self, dt: f64) {
        self.feed();
        let velocity = self.flow.advected_velocity(dt);
        let [temperature, soot]: [Field<f32>; 2] = self.flow.advect_all(&[&self.temperature, &self.soot], dt).try_into().ok().unwrap();
        self.flow.set_velocity(velocity);
        (self.temperature, self.soot) = (temperature, soot);
        let nu = self.eddy_viscosity(dt);
        self.flow.diffuse_momentum(&nu, dt);
        self.flow.diffuse(&mut self.temperature, &nu, self.params.mixing, dt);
        self.flow.diffuse(&mut self.soot, &nu, self.params.mixing, dt);
        let (cool, thin) = ((-self.params.cooling * dt).exp(), (-self.params.dissipation * dt).exp());
        self.temperature.data.par_iter_mut().for_each(|t| *t = (*t as f64 * cool) as f32);
        self.soot.data.par_iter_mut().for_each(|s| *s = ((*s as f64 * thin) as f32).max(0.));
        let p = &self.params;
        let buoyancy: Vec<f64> = self.temperature.data.par_iter().zip(self.soot.data.par_iter())
            .map(|(t, s)| GRAVITY * *t as f64 / p.ambient - p.soot_weight * *s as f64).collect();
        let confinement = self.flow.vorticity_confinement(p.vorticity);
        self.flow.apply_forces(dt, Some(&buoyancy), &confinement);
        self.restore_wind(dt);
        self.flow.project();
        self.time += dt;
        self.steps += 1;
    }

    /// A step in which nothing crosses more than `courant` cells.
    pub fn stable_step(&self) -> f64 {
        self.flow.stable_step(self.params.max_step, self.params.courant)
    }

    /// Runs to `time` (s), reporting every simulated second.
    pub fn advance_to(&mut self, time: f64, mut progress: impl FnMut(&SmokeSimulation)) {
        let mut reported = self.time.floor();
        while self.time < time - 1e-9 {
            let dt = self.stable_step().min(time - self.time);
            self.step(dt);
            if self.time.floor() > reported {
                reported = self.time.floor();
                progress(self);
            }
        }
    }

    /// Runs to `time` (s) on the GPU if the parameters ask for it and it can, otherwise as
    /// `advance_to` does.
    pub fn run_to(&mut self, time: f64, progress: impl FnMut(&SmokeSimulation)) {
        #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
        if self.params.gpu && self.time < time - 1e-9 {
            match crate::fluid::gpu::GpuSmoke::new(self, true) {
                Ok(mut gpu) => {
                    eprintln!("  smoke: simulating on {}", gpu.adapter);
                    if let Err(e) = gpu.advance_to(self, time, progress) {
                        panic!("smoke: the GPU failed during the simulation ({})", e);
                    }
                    return;
                },
                Err(e) => eprintln!("  smoke: simulating on the CPU, as the GPU can't ({})", e),
            }
        }
        self.advance_to(time, progress);
    }

    /// Whether there is a GPU to simulate on: a hardware one, or any if `software`.
    pub fn gpu_available(software: bool) -> bool {
        #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
        return software || crate::gpu::GpuRenderer::hardware().is_ok();
        #[cfg(not(all(feature = "gpu", not(target_arch = "wasm32"))))]
        {
            let _ = software;
            false
        }
    }

    /// A field as a voxel grid for the renderer (`Grid`'s order: x fastest, then y, then z).
    fn grid_of(&self, f: &Field<f32>) -> Grid {
        let (nx, ny, nz) = self.params.size;
        let values = (0..nx * ny * nz).map(|g| {
            let (i, j, k) = (g % nx, (g / nx) % ny, g / (nx * ny));
            f.at(i, j, k).max(0.) as f32
        }).collect();
        Grid::new(nx, ny, nz, values)
    }

    /// The soot, as a voxel grid over the box.
    pub fn soot_grid(&self) -> Grid {
        self.grid_of(&self.soot)
    }

    /// The air's temperature (K, ambient plus excess), as a voxel grid over the box.
    pub fn temperature_grid(&self) -> Grid {
        let mut t = self.temperature.clone();
        t.data.iter_mut().for_each(|x| *x += self.params.ambient as f32);
        self.grid_of(&t)
    }

    /// The box's size (m).
    pub fn extent(&self) -> Vector3<f64> {
        let (nx, ny, nz) = self.params.size;
        Vector3::new(nx as f64, ny as f64, nz as f64) * self.params.cell
    }

    /// Writes the state to `path` (raw little-endian floats after a short header: the fields'
    /// in f32, the potential in f64): all a resumed simulation needs to carry on as this one
    /// would, the projection's potential too.
    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        let mut bytes = vec![];
        bytes.extend_from_slice(&self.time.to_le_bytes());
        bytes.extend_from_slice(&self.steps.to_le_bytes());
        for f in [&self.flow.u.data, &self.flow.v.data, &self.flow.w.data, &self.temperature.data, &self.soot.data] {
            for x in f.iter() {
                bytes.extend_from_slice(&x.to_le_bytes());
            }
        }
        for x in self.flow.potential.iter() {
            bytes.extend_from_slice(&x.to_le_bytes());
        }
        let tmp = path.with_extension("partial");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(tmp, path)
    }

    /// A simulation with `params`, its state read from `path`.
    pub fn load(params: SmokeParams, path: &std::path::Path) -> std::io::Result<SmokeSimulation> {
        let mut sim = SmokeSimulation::new(params);
        let bytes = std::fs::read(path)?;
        let fields: usize = [sim.flow.u.data.len(), sim.flow.v.data.len(), sim.flow.w.data.len(), sim.temperature.data.len(), sim.soot.data.len()].iter().sum();
        if bytes.len() != 16 + 4 * fields + 8 * sim.flow.potential.len() {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "wrong size"));
        }
        let word = |at: usize| <[u8; 8]>::try_from(&bytes[at..at + 8]).unwrap();
        sim.time = f64::from_le_bytes(word(0));
        sim.steps = u64::from_le_bytes(word(8));
        let mut at = 16;
        for f in [&mut sim.flow.u.data, &mut sim.flow.v.data, &mut sim.flow.w.data, &mut sim.temperature.data, &mut sim.soot.data] {
            for x in f.iter_mut() {
                *x = f32::from_le_bytes(<[u8; 4]>::try_from(&bytes[at..at + 4]).unwrap());
                at += 4;
            }
        }
        for x in sim.flow.potential.iter_mut() {
            *x = f64::from_le_bytes(word(at));
            at += 8;
        }
        Ok(sim)
    }

    /// The simulation at `time`, continuing from the latest state saved in `cache` (if given)
    /// for the same parameters at or before it, and saving the result there, so an animation's
    /// frames, rendered in order, each simulate only from the one before. Keeps the two latest.
    pub fn cached(params: SmokeParams, time: f64, cache: Option<&std::path::Path>) -> SmokeSimulation {
        let report = |s: &SmokeSimulation| eprintln!("  smoke: {:.0} of {:.0} s simulated ({} steps, {} iterations to project)",
            s.time, time, s.steps, s.flow.iterations);
        let Some(dir) = cache else {
            let mut sim = SmokeSimulation::new(params);
            sim.run_to(time, report);
            return sim;
        };
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        format!("{:?}", params).hash(&mut hasher);
        let prefix = format!("smoke-{:016x}-", hasher.finish());
        let _ = std::fs::create_dir_all(dir);
        let mut saved: Vec<(u64, std::path::PathBuf)> = std::fs::read_dir(dir).into_iter().flatten().flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let ms = name.strip_prefix(&prefix)?.strip_suffix(".state")?.parse::<u64>().ok()?;
                Some((ms, e.path()))
            }).collect();
        saved.sort();
        let wanted = (time * 1000.).round() as u64;
        let mut sim = saved.iter().rev().filter(|(ms, _)| *ms <= wanted)
            .find_map(|(_, path)| SmokeSimulation::load(params.clone(), path).ok())
            .unwrap_or_else(|| SmokeSimulation::new(params.clone()));
        if sim.time < time - 1e-9 {
            sim.run_to(time, report);
            let path = dir.join(format!("{}{:012}.state", prefix, wanted));
            if let Err(e) = sim.save(&path) {
                eprintln!("  smoke: couldn't cache the simulation in {}: {}", path.display(), e);
            }
            let newest = saved.iter().map(|(ms, _)| *ms).filter(|ms| *ms != wanted).max();
            for (ms, p) in saved.iter() {
                if *ms != wanted && Some(*ms) != newest {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        sim
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn still(size: (usize, usize, usize), cell: f64) -> SmokeParams {
        let (nx, _, nz) = size;
        let mut p = SmokeParams { size, cell, wind: Vector2::zeros(), ..SmokeParams::default() };
        p.source.centre = Vector3::new(nx as f64 * cell / 2., 2. * cell, nz as f64 * cell / 2.);
        p.source.radius = 2. * cell;
        p
    }

    #[test]
    fn test_smoke_rises_from_its_source() {
        let p = still((16, 32, 16), 0.25);
        let start = p.source.centre;
        let mut sim = SmokeSimulation::new(p);
        sim.advance_to(3., |_| {});
        let c = sim.centroid().unwrap();
        assert!(c.y > start.y + 1., "the smoke's centre is at {:.2} m, its source at {:.2}", c.y, start.y);
        // In still air it stays over the source.
        assert!(Vector2::new(c.x - start.x, c.z - start.z).norm() < 0.5, "drifted to {:?} from {:?}", c, start);
    }

    #[test]
    fn test_the_wind_bends_the_plume_over() {
        let mut p = still((32, 32, 16), 0.25);
        p.source.centre.x = 2.;
        p.wind = Vector2::new(1.5, 0.);
        let start = p.source.centre;
        let mut sim = SmokeSimulation::new(p);
        sim.advance_to(4., |_| {});
        let c = sim.centroid().unwrap();
        assert!(c.x > start.x + 1.5, "carried only to x = {:.2} from {:.2}", c.x, start.x);
        assert!(c.y > start.y + 0.5);
    }

    #[test]
    fn test_smoke_goes_around_a_solid() {
        // A slab over the source: the smoke spreads under it and rises past its edges.
        let mut p = still((24, 32, 24), 0.25);
        let c = p.source.centre;
        p.solids = vec![(Vector3::new(c.x - 1.5, 2.5, c.z - 1.5), Vector3::new(c.x + 1.5, 3., c.z + 1.5))];
        let mut sim = SmokeSimulation::new(p);
        sim.advance_to(6., |_| {});
        let solid = sim.flow.solid().unwrap().to_vec();
        assert!(solid.iter().zip(&sim.soot.data).all(|(s, x)| !s || *x == 0.), "smoke inside the slab");
        // Some has got above it, beside it, and none straight through.
        let above: f64 = (0..sim.soot.data.len()).filter(|n| sim.soot.position(*n).y > 3.5).map(|n| sim.soot.data[n] as f64).sum();
        assert!(above > 0.1, "{} above the slab", above);
        assert!(sim.flow.divergence().iter().all(|d| d.abs() < 1e-3));
    }

    /// The spread of a plume's soot about the source's axis per metre up, between 4 and 9 m,
    /// averaged over a few seconds, at steps crossing `courant` cells.
    fn plume_spread(courant: f64) -> f64 {
        let mut p = still((24, 48, 24), 0.25);
        p.source.radius = 0.5;
        p.courant = courant;
        let mut sim = SmokeSimulation::new(p);
        sim.advance_to(7., |_| {});
        let (nx, ny, nz) = sim.params.size;
        let (mut total, mut moment) = (vec![0.; ny], vec![0.; ny]);
        for t in 1..=6 {
            sim.advance_to(7. + 0.5 * t as f64, |_| {});
            for n in 0..nx * ny * nz {
                let q = sim.soot.position(n) - sim.params.source.centre;
                let j = n / (nx * nz);
                total[j] += sim.soot.data[n] as f64;
                moment[j] += sim.soot.data[n] as f64 * (q.x * q.x + q.z * q.z);
            }
        }
        let width = |j: usize| (moment[j] / total[j].max(1e-12)).sqrt();
        let (low, high) = (16, 36);
        let spread = (width(high) - width(low)) / ((high - low) as f64 * sim.params.cell);
        eprintln!("courant {}: spreading {:.3} a metre up ({:.2} m wide at {} m, {:.2} m at {} m), {} steps",
            courant, spread, width(low), low / 4, width(high), high / 4, sim.steps);
        spread
    }

    #[test]
    fn test_a_plume_widens_with_height() {
        // Morton, Taylor and Turner: a plume's radius grows in proportion to its height, by
        // about 0.11 a metre for its soot (Papanicolaou and List).
        let spread = plume_spread(SmokeParams::default().courant);
        assert!((0.08..0.15).contains(&spread), "spreads by {:.3} a metre up", spread);
    }

    /// The plume's spread at longer steps (`RAYS_COURANT="1,2,3"`).
    #[test]
    #[ignore]
    fn measure_spread_by_step() {
        for c in std::env::var("RAYS_COURANT").unwrap_or("1,2,3,4".into()).split(',') {
            let start = web_time::Instant::now();
            plume_spread(c.parse().unwrap());
            eprintln!("  {:.1} s", start.elapsed().as_secs_f64());
        }
    }

    #[test]
    fn test_a_saved_simulation_resumes_as_it_would_have_gone_on() {
        let p = still((16, 16, 16), 0.25);
        let dir = std::env::temp_dir().join(format!("rays-smoke-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("half.state");
        let mut sim = SmokeSimulation::new(p.clone());
        sim.advance_to(0.5, |_| {});
        sim.save(&path).unwrap();
        let mut resumed = SmokeSimulation::load(p, &path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        sim.advance_to(1., |_| {});
        resumed.advance_to(1., |_| {});
        assert_eq!(resumed.steps, sim.steps);
        assert!(resumed.soot.data == sim.soot.data && resumed.flow.v.data == sim.flow.v.data);
    }

    /// A plume's width up its height, for tuning (`RAYS_PLUME="cell,size,time,vorticity,flicker"`).
    #[test]
    #[ignore]
    fn measure_plume_spread() {
        let v: Vec<f64> = std::env::var("RAYS_PLUME").unwrap_or("0.25,32,12,0.2,0.3".into()).split(',').map(|x| x.parse().unwrap()).collect();
        let (cell, n, time) = (v[0], v[1] as usize, v[2]);
        let mut p = still((n, 2 * n, n), cell);
        p.source.radius = 0.5;
        p.vorticity = v[3];
        p.source.flicker = v[4];
        if let Some(c) = v.get(5) {
            p.mixing_length = *c;
        }
        let mut sim = SmokeSimulation::new(p);
        let start = web_time::Instant::now();
        sim.advance_to(time, |_| {});
        eprintln!("{} steps in {:.1} s", sim.steps, start.elapsed().as_secs_f64());
        let (nx, ny, nz) = sim.params.size;
        for j in (0..ny).step_by(4) {
            let (mut total, mut moment, mut rise) = (0., 0., 0.);
            for k in 0..nz {
                for i in 0..nx {
                    let m = sim.soot.idx(i, j, k);
                    let q = sim.soot.position(m) - sim.params.source.centre;
                    total += sim.soot.data[m] as f64;
                    moment += sim.soot.data[m] as f64 * (q.x * q.x + q.z * q.z);
                    rise = f64::max(rise, sim.flow.v.at(i, j, k));
                }
            }
            eprintln!("{:5.2} m: soot {:8.2}, rms radius {:.2} m, fastest {:.2} m/s", (j as f64 + 0.5) * cell, total, (moment / total.max(1e-12)).sqrt(), rise);
        }
    }

    /// Where a step's time goes, stage by stage (`RAYS_SMOKE_SIZE="nx,ny,nz,cell"`, steps).
    #[test]
    #[ignore]
    fn measure_step_stages() {
        let v: Vec<f64> = std::env::var("RAYS_SMOKE_SIZE").unwrap_or("64,80,32,0.15,40".into()).split(',').map(|x| x.parse().unwrap()).collect();
        let size = (v[0] as usize, v[1] as usize, v[2] as usize);
        let mut p = still(size, v[3]);
        p.wind = Vector2::new(1.2, 0.);
        p.source.centre.x = size.0 as f64 * v[3] / 4.;
        let mut sim = SmokeSimulation::new(p);
        sim.advance_to(2., |_| {});
        let mut times = [0f64; 8];
        let names = ["advect", "viscosity", "diffuse", "decay+buoyancy", "confinement", "forces", "wind", "project"];
        let mut iterations = 0;
        let start = web_time::Instant::now();
        for _ in 0..v[4] as usize {
            let dt = sim.stable_step();
            let mut t = web_time::Instant::now();
            let mut lap = |k: usize, t: &mut web_time::Instant| { times[k] += t.elapsed().as_secs_f64(); *t = web_time::Instant::now(); };
            sim.feed();
            let velocity = sim.flow.advected_velocity(dt);
            let [temperature, soot]: [Field<f32>; 2] = sim.flow.advect_all(&[&sim.temperature, &sim.soot], dt).try_into().ok().unwrap();
            sim.flow.set_velocity(velocity);
            (sim.temperature, sim.soot) = (temperature, soot);
            lap(0, &mut t);
            let nu = sim.eddy_viscosity(dt);
            lap(1, &mut t);
            sim.flow.diffuse_momentum(&nu, dt);
            sim.flow.diffuse(&mut sim.temperature, &nu, sim.params.mixing, dt);
            sim.flow.diffuse(&mut sim.soot, &nu, sim.params.mixing, dt);
            lap(2, &mut t);
            let p = &sim.params;
            let buoyancy: Vec<f64> = sim.temperature.data.par_iter().zip(sim.soot.data.par_iter())
                .map(|(t, s)| GRAVITY * *t as f64 / p.ambient - p.soot_weight * *s as f64).collect();
            lap(3, &mut t);
            let confinement = sim.flow.vorticity_confinement(p.vorticity);
            lap(4, &mut t);
            sim.flow.apply_forces(dt, Some(&buoyancy), &confinement);
            lap(5, &mut t);
            sim.restore_wind(dt);
            lap(6, &mut t);
            sim.flow.project();
            iterations += sim.flow.iterations;
            lap(7, &mut t);
            sim.time += dt;
            sim.steps += 1;
        }
        let total = start.elapsed().as_secs_f64();
        for (n, t) in names.iter().zip(times) {
            eprintln!("{:>16} {:7.3} s {:5.1}%", n, t, 100. * t / total);
        }
        eprintln!("{} steps in {:.2} s, {:.1} ms a step, {:.1} iterations a projection, time {:.2} s",
            v[4], total, 1e3 * total / v[4], iterations as f64 / v[4], sim.time);
    }
}
