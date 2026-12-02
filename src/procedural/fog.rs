//! Fog and haze from the boundary layer: the medium a sounding (`weather::boundary_layer`)
//! makes over the scene's own ground.
//!
//! Where it is foggy, how deep and how dense, and how hazy the air is, all come from the
//! sounding's temperature and moisture at each point, not from a shape given for them:
//!
//! - **Cold air pools.** The surface inversion's chill hangs from the *floor* the cold air
//!   drains to (the lowest ground within `pool_size`, smoothed: as `valley_fog`'s), so at night
//!   the air in a valley is coldest at its bottom and warms with height above it, nearly level
//!   across the valley; over a ridge the floor is the valleys' beside it, so the ridge stands
//!   in the warmer air above the pools (the thermal belt). A deep valley (its rim, the highest
//!   ground within `pool_size`, far above its floor) collects more cold air than open ground
//!   (`pooling`): the layer there is deeper and colder.
//! - **Fog** is wherever that leaves the air below its dew point, so its top is where the
//!   warming with height brings the air back above it: level across each valley, rising and
//!   falling with the floor along it, filling basins to a common level and leaving the hills
//!   standing out of it; a shallow sheet of ground fog over open ground on a lightly chilled
//!   night. Its density is the liquid water that condenses, which grows from nothing at the top
//!   downwards, so the top is soft where the air is barely saturated and crisp where the
//!   inversion is strong.
//! - **Haze** is the aerosol, swollen in the damp air near the fog into mist, and trapped
//!   beneath a strong surface inversion.
//! - **Billows** are the air heaving: the profile displaced up and down by `heave` m over
//!   `billow_size`, and the temperature stirred by `turbulence` K over `detail_size`, so the top
//!   rises in rounded heaps and frays, and the fog thins in patches where the air is a little
//!   warmer.
//!
//! Heights are altitudes: above the planet's sphere when the scene has one
//! (`planet_radius`), so a sheet of fog follows its curve.

use crate::na::{Vector2, Vector3};
use crate::noise::PerlinNoise;
use crate::procedural::valley_fog::{smoothstep, Grid};
use crate::material::phase::PhaseFunction;
use crate::volume::DensityField;
use crate::weather::boundary_layer::BoundaryLayer;
use crate::weather::thermo;
use rayon::prelude::*;
use std::sync::OnceLock;

/// How many grid texels a side the tiles bounding the fog's top are.
const TILE: usize = 8;

/// How deep (m) a valley is, rim over floor, to pool its cold air fully (`Fog::pooling`).
const POOL_RELIEF: f64 = 500.;

/// The share of the region's half-width over which the fog and haze fade out at its edge.
const EDGE: f64 = 0.15;

/// The mean cosine of the haze's scattering: swollen continental and marine aerosol, 0.6 to 0.75
/// in the visible (Hess, Koepke and Schult 1998, OPAC).
const HAZE_G: f64 = 0.7;

pub struct Fog {
    pub air: BoundaryLayer,
    /// How much colder and deeper the surface layer is in a valley than over open ground: the
    /// chill times 1 + `pooling` (and its depth by the square root of that) where the valley's
    /// rim stands `POOL_RELIEF` above its floor.
    pub pooling: f64,
    /// How far the air heaves up and down (m), over billows `billow_size` m across.
    pub heave: f64,
    pub billow_size: f64,
    /// How much the temperature is stirred (K), over `detail_size` m.
    pub turbulence: f64,
    pub detail_size: f64,
    /// The haze the sky already draws (`BoundaryLayer::sky_haze`: extinction at sea level and
    /// scale height), which this medium leaves out, drawing only what is beyond it.
    pub sky: Option<(f64, f64)>,
    ground: Grid,
    floor: Grid,
    rim: Grid,
    center: Vector2<f64>,
    extent: f64,
    /// The planet's centre and radius, for altitudes; None for flat.
    planet: Option<(Vector3<f64>, f64)>,
    noise: PerlinNoise,
    bounds: OnceLock<Bounds>,
}

/// What bounds the fog, found from the grid when it is first needed.
struct Bounds {
    /// The highest the fog reaches over each tile of `TILE` texels a side.
    ceilings: Vec<f64>,
    /// The highest the haze reaches.
    haze_ceiling: f64,
    /// The densest the fog and the haze can be.
    fog: f64,
    haze: f64,
    /// The deepest the fog is over open ground and in the pools, for reports.
    deepest: f64,
}

impl Fog {
    /// The air of `air` over the square `extent` either side of `center` ([x, z]), on the
    /// ground found by `ground` on a grid `resolution` a side, its cold air pooling over hollows
    /// `pool_size` m across.
    #[allow(clippy::too_many_arguments)]
    pub fn new(air: BoundaryLayer, center: Vector2<f64>, extent: f64, resolution: usize, pool_size: f64, seed: u64,
               planet_radius: f64, ground: impl Fn(f64, f64) -> Option<f64> + Sync) -> Fog {
        let planet = (planet_radius > 0.).then(|| (Vector3::new(0., -planet_radius, 0.), planet_radius));
        let grid = Grid::of_ground(center, extent, resolution, ground);
        // Altitudes of the ground, above the sphere when there is one.
        let altitude = |x: f64, y: f64, z: f64| match planet {
            Some((c, r)) => (Vector3::new(x, y, z) - c).norm() - r,
            None => y,
        };
        let n = grid.n;
        let values = (0..n * n).map(|k| altitude(grid.origin.x + (k % n) as f64 * grid.texel, grid.values[k], grid.origin.y + (k / n) as f64 * grid.texel)).collect();
        let ground = Grid { values, ..grid };
        let floor = ground.pooled(pool_size, false);
        let rim = ground.pooled(pool_size, true);
        Fog {
            air, sky: None, pooling: 0.5, heave: 15., billow_size: 300., turbulence: 0.3, detail_size: 40.,
            ground, floor, rim, center, extent, planet,
            noise: PerlinNoise::shuffled(seed.wrapping_mul(31).wrapping_add(17)),
            bounds: OnceLock::new(),
        }
    }

    /// The altitude of `p`.
    pub fn altitude(&self, p: &Vector3<f64>) -> f64 {
        match self.planet {
            Some((c, r)) => (p - c).norm() - r,
            None => p.y,
        }
    }

    /// The ground's altitude, as sampled, and the floor cold air pools over.
    pub fn ground_at(&self, x: f64, z: f64) -> f64 {
        self.ground.at(x, z)
    }

    pub fn floor_at(&self, x: f64, z: f64) -> f64 {
        self.floor.at(x, z)
    }

    /// How many times the open ground's chill the pool over (x, z) holds.
    pub fn pool_at(&self, x: f64, z: f64) -> f64 {
        self.pool_from(self.rim.at(x, z) - self.floor.at(x, z))
    }

    fn pool_from(&self, relief: f64) -> f64 {
        1. + self.pooling * smoothstep(relief / POOL_RELIEF)
    }

    /// The lowest the ground is, and the highest the fog or haze reaches.
    pub fn bottom(&self) -> f64 {
        self.ground.values.iter().cloned().fold(f64::INFINITY, f64::min)
    }

    pub fn top_of_ground(&self) -> f64 {
        self.ground.values.iter().cloned().fold(f64::NEG_INFINITY, f64::max)
    }

    pub fn ceiling(&self) -> f64 {
        self.bounds().haze_ceiling.max(self.bounds().ceilings.iter().cloned().fold(f64::MIN, f64::max))
    }

    /// The square region it fills: [x, z] middle and half-width.
    pub fn region(&self) -> (Vector2<f64>, f64) {
        (self.center, self.extent)
    }

    /// The deepest the fog lies (m), and the densest it is (extinction per metre).
    pub fn deepest(&self) -> (f64, f64) {
        (self.bounds().deepest, self.bounds().fog)
    }

    fn tiles(&self) -> usize {
        (self.floor.n - 1).div_ceil(TILE)
    }

    /// Up a column over a floor at altitude `floor`, pooling `pool`, chilled `turbulence` more:
    /// how deep the fog reaches above the floor, and the most water it holds. Fog is only in
    /// the surface layer (`BoundaryLayer::liquid_at`).
    fn saturated(&self, floor: f64, pool: f64) -> (f64, f64) {
        let a = &self.air;
        let step = 2.;
        let surface = a.chilled_height(floor, pool);
        let (mut top, mut most) = (0f64, 0f64);
        let mut h = 0.;
        while h <= surface + step {
            let l = a.liquid_at(floor + h, h, pool, -self.turbulence);
            if l > 0. {
                top = h + step;
                most = most.max(l);
            }
            h += step;
        }
        (top, most)
    }

    fn bounds(&self) -> &Bounds {
        self.bounds.get_or_init(|| {
            let n = self.floor.n;
            // Each texel's column: how high its fog reaches, and its most water.
            let columns: Vec<(f64, f64, f64)> = (0..n * n).into_par_iter().map(|k| {
                let floor = self.floor.values[k];
                let pool = self.pool_from(self.rim.values[k] - floor);
                let (depth, most) = self.saturated(floor, pool);
                (if depth > 0. { floor + depth + self.heave + 10. } else { f64::MIN }, most, depth)
            }).collect();
            let t = self.tiles();
            let ceilings = (0..t * t).map(|k| {
                let (ti, tj) = (k % t, k / t);
                let mut highest = f64::MIN;
                for j in tj * TILE..=((tj + 1) * TILE).min(n - 1) {
                    for i in ti * TILE..=((ti + 1) * TILE).min(n - 1) {
                        highest = highest.max(columns[j * n + i].0);
                    }
                }
                highest
            }).collect();
            let most = columns.iter().map(|c| c.1).fold(0., f64::max);
            let lowest = self.bottom();
            // Denser air where lower: the fog's extinction at the lowest ground bounds it.
            let fog = 1.1 * self.air.fog_extinction(most, lowest - self.heave).0;
            let pool = 1. + self.pooling.max(0.);
            let haze = self.air.aerosol.extinction * self.air.most_aerosol(pool) * self.air.aerosol.most_swelling();
            let haze_ceiling = self.air.ground + self.air.aerosol_top() + self.heave;
            let deepest = columns.iter().map(|c| c.2).fold(0., f64::max);
            Bounds { ceilings, haze_ceiling, fog, haze, deepest }
        })
    }

    /// How the fog and haze fade out at the region's edge.
    fn edge(&self, p: &Vector3<f64>) -> f64 {
        let d = (Vector2::new(p.x, p.z) - self.center).abs().max();
        smoothstep((self.extent - d) / (EDGE * self.extent))
    }

    fn tile_ceiling(&self, x: f64, z: f64) -> f64 {
        let t = self.tiles();
        let size = self.floor.texel * TILE as f64;
        let u = ((x - self.floor.origin.x) / size).clamp(0., t as f64 - 1e-9);
        let v = ((z - self.floor.origin.y) / size).clamp(0., t as f64 - 1e-9);
        self.bounds().ceilings[v as usize * t + u as usize]
    }

    /// Extinction from the fog and from the haze at `p`, and the fog's droplets' radius (µm).
    pub fn extinctions(&self, p: &Vector3<f64>) -> (f64, f64, f64) {
        let edge = self.edge(p);
        if edge <= 0. {
            return (0., 0., 0.);
        }
        let alt = self.altitude(p);
        let b = self.bounds();
        if alt > b.haze_ceiling {
            return (0., 0., 0.);
        }
        let a = &self.air;
        let floor = self.floor.at(p.x, p.z);
        let pool = self.pool_at(p.x, p.z);
        // The air heaves: what is here came from `heave` above or below.
        let s = self.billow_size;
        let heave = self.heave * (2. * self.noise.fbm(p.x / s, 0.37, p.z / s, 3, 0.5, 2.) - 1.).clamp(-1., 1.);
        let z = alt + heave;
        let above = z - floor;
        let foggy = alt <= self.tile_ceiling(p.x, p.z);
        let warmth = if foggy && self.turbulence > 0. {
            let q = p / self.detail_size;
            self.turbulence * (2. * self.noise.fbm(q.x, q.y + 17.9, q.z + 71.3, 3, 0.5, 2.) - 1.).clamp(-1., 1.)
        } else {
            0.
        };
        let t = a.temperature_at(z, above, pool) + warmth + 273.15;
        let pressure = BoundaryLayer::pressure(z);
        let q = a.vapour_at(z - a.ground);
        let (fog, radius) = if foggy { a.fog_extinction(a.liquid_at(z, above, pool, warmth), z) } else { (0., 0.) };
        let rh = thermo::relative_humidity(q, t, pressure);
        let haze = a.haze_extinction(z, above, pool, rh);
        let haze = match self.sky {
            Some((c, h)) => (haze - c * (-alt / h).exp()).max(0.),
            None => haze,
        };
        (fog * edge, haze * edge, radius)
    }
}

impl DensityField for Fog {
    fn density(&self, p: &Vector3<f64>) -> f64 {
        let (fog, haze, _) = self.extinctions(p);
        fog + haze
    }

    fn majorant(&self) -> f64 {
        let b = self.bounds();
        b.fog + b.haze
    }

    /// Over each tile of the grid, only haze above the highest the fog reaches there, and
    /// nothing above the haze: rays above the fog, and over the hills standing out of it, take
    /// long steps. (Heights along the ray are its y, never more than its altitude, so the
    /// bounds hold over a planet too.)
    fn majorant_from(&self, p: &Vector3<f64>, d: &Vector3<f64>) -> (f64, f64) {
        let b = self.bounds();
        let ahead = p + d * 0.01;
        let t = self.tiles();
        let size = self.floor.texel * TILE as f64;
        let u = ((ahead.x - self.floor.origin.x) / size).clamp(0., t as f64 - 1e-9);
        let v = ((ahead.z - self.floor.origin.y) / size).clamp(0., t as f64 - 1e-9);
        let (ti, tj) = (u.floor() as usize, v.floor() as usize);
        let ceiling = b.ceilings[tj * t + ti];
        let exit = |c: f64, lo: f64, dc: f64| -> f64 {
            if dc > 0. { (lo + size - c) / dc } else if dc < 0. { (lo - c) / dc } else { f64::INFINITY }
        };
        let (x0, z0) = (self.floor.origin.x + ti as f64 * size, self.floor.origin.y + tj as f64 * size);
        let in_tile = {
            let ex = if (d.x < 0. && ti == 0) || (d.x > 0. && ti == t - 1) { f64::INFINITY } else { exit(ahead.x, x0, d.x) };
            let ez = if (d.z < 0. && tj == 0) || (d.z > 0. && tj == t - 1) { f64::INFINITY } else { exit(ahead.z, z0, d.z) };
            ex.min(ez).max(0.)
        };
        // Up to the next of the fog's ceiling and the haze's, by height.
        let to = |h: f64| if d.y != 0. { (h - ahead.y) / d.y } else { f64::INFINITY };
        let (majorant, level) = if ahead.y < ceiling {
            (b.fog + b.haze, to(ceiling))
        } else if ahead.y < b.haze_ceiling {
            (b.haze, if d.y < 0. { to(ceiling) } else { to(b.haze_ceiling) })
        } else {
            (0., to(b.haze_ceiling))
        };
        let length = if level > 0. { in_tile.min(level) } else { in_tile };
        (majorant, length + 0.01)
    }

    /// Fog droplets where there is fog.
    fn particle_radius(&self, p: &Vector3<f64>) -> Option<f64> {
        let (fog, _, r) = self.extinctions(p);
        (fog > 0.).then_some(r)
    }

    /// Fog's droplets or the haze, by their shares of the scattering at `p`, chosen by a hash
    /// of the point. Droplets a few micrometres across scatter by Mie's phase function for
    /// their size (`PhaseFunction::water_droplets`, from their radius here): most of their light
    /// within a few degrees of straight on, so into the sun fog shows a bright aureole close
    /// about it over a fainter glow. Swollen haze particles, a micrometre or so, scatter far
    /// less sharply forwards (`HAZE_G`).
    fn phase_at(&self, p: &Vector3<f64>) -> Option<PhaseFunction> {
        let (fog, haze, r) = self.extinctions(p);
        if fog + haze <= 0. {
            return None;
        }
        let bits = [p.x, p.y, p.z].iter().fold(0x0066_6f67_u64, |h, c| crate::sobol::hash(h, c.to_bits()));
        let u = (bits >> 11) as f64 / (1u64 << 53) as f64;
        Some(if u * (fog + haze) < fog {
            PhaseFunction::water_droplets((2. * r).clamp(5., 50.))
        } else {
            PhaseFunction::HenyeyGreenstein { g: HAZE_G }
        })
    }
}

/// Let the sky draw the boundary layer's haze (`BoundaryLayer::sky_haze`): a skysphere
/// without its own `mie_coefficient` and `mie_thickness` takes them (and the haze's colour,
/// `mie_angstrom` and `mie_albedo`, `BoundaryLayer::sky_colour`, and its `mie_anisotropy`) from the scene's first `boundary_layer` (unless it says `"sky": false`), which then
/// leaves out what the sky draws, as it does what a sky with its own aerosol draws
/// (`"sky_haze"`). So the haze isn't counted twice, and most of it is drawn by the sky without
/// noise, the medium only adding what gathers near the ground.
pub fn share_haze_with_sky(objects: &mut [serde_json::Value]) {
    use serde_json::{json, Value};
    let Some(b) = objects.iter().position(|o| o["type"] == "boundary_layer" && o["sky"] != Value::Bool(false)) else { return };
    let Some(s) = objects.iter().position(|o| o["type"] == "skysphere") else { return };
    let sky = &mut objects[s];
    // The haze's extinction at sea level, and its scale height.
    let (c, h) = if sky.get("mie_coefficient").is_some() || sky.get("mie_thickness").is_some() {
        let m = crate::skysphere::parse_sky_material(sky);
        (m.mie_coefficient * m.mie_extinction.y, m.mie_thickness)
    } else {
        let air = crate::scenefile::SceneFile::parse_sounding(&objects[b]);
        let (c, h) = air.sky_haze();
        let (angstrom, albedo) = air.sky_colour();
        let sky = &mut objects[s];
        // The sky's coefficient is the haze's scattering at 550 nm, its albedo the rest.
        sky["mie_coefficient"] = json!(c * albedo[1]);
        sky["mie_thickness"] = json!(h);
        if sky.get("mie_angstrom").is_none() {
            sky["mie_angstrom"] = json!(angstrom);
        }
        if sky.get("mie_albedo").is_none() {
            sky["mie_albedo"] = json!(albedo);
        }
        if sky.get("mie_anisotropy").is_none() {
            sky["mie_anisotropy"] = json!(HAZE_G);
        }
        (c, h)
    };
    objects[b]["sky_haze"] = json!([c, h]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Pcg32;

    /// Parallel ridges along z, 400 m high and 2 km apart, on a plain at 0 beyond |x| 3 km.
    fn ridges(x: f64, _z: f64) -> Option<f64> {
        Some(if x.abs() < 3000. { 200. * (1. - (x * std::f64::consts::PI / 1000.).cos()) } else { 0. })
    }

    /// A clear, calm, humid night: the ground chilled 5 K.
    fn night() -> BoundaryLayer {
        BoundaryLayer { temperature: 3., dew_point: 4., surface_inversion: 5., surface_depth: 120., ..Default::default() }
    }

    fn fog(air: BoundaryLayer) -> Fog {
        Fog::new(air, Vector2::new(0., 0.), 8000., 257, 1500., 1, 0., ridges)
    }

    #[test]
    fn test_night_fog_fills_valleys_deeper_than_the_plain() {
        let f = fog(night());
        let valley = f.floor_at(0., 0.);
        let deep = (0..60).map(|k| k as f64 * 5.).take_while(|h| f.extinctions(&Vector3::new(0., valley + h, 0.)).0 > 0.).last().unwrap();
        let plain = (0..60).map(|k| k as f64 * 5.).take_while(|h| f.extinctions(&Vector3::new(-5500., h + 0.1, 0.)).0 > 0.).last().unwrap_or(0.);
        assert!(deep > plain + 20. && plain > 5., "valley {} plain {}", deep, plain);
        // Ridge tops stand above it.
        let crest = ridges(1000., 0.).unwrap();
        assert_eq!(f.extinctions(&Vector3::new(1000., crest + 2., 0.)).0, 0.);
        // Dense at the bottom: visibility of a few hundred metres or less.
        assert!(f.extinctions(&Vector3::new(0., valley + 2., 0.)).0 > 0.01);
    }

    #[test]
    fn test_no_fog_by_day() {
        let day = BoundaryLayer { temperature: 14., dew_point: 4., surface_inversion: 0., ..Default::default() };
        let f = fog(day);
        assert_eq!(f.deepest().0, 0.);
        let (fog, haze, _) = f.extinctions(&Vector3::new(0., 5., 0.));
        assert_eq!(fog, 0.);
        assert!(haze > 0. && haze < 1e-3);
    }

    #[test]
    fn test_inversion_traps_haze() {
        let f = fog(BoundaryLayer { dew_point: -5., ..night() });
        let low = f.extinctions(&Vector3::new(-5500., 1., 0.)).1;
        let high = f.extinctions(&Vector3::new(-5500., 600., 0.)).1;
        assert!(low > 1.5 * high, "{} {}", low, high);
    }

    #[test]
    fn test_majorant_bounds_density() {
        let f = fog(night());
        let mut rng = Pcg32::new(4, 0);
        for _ in 0..3000 {
            let p = Vector3::new(rng.next_f64() * 16000. - 8000., rng.next_f64() * 1500. - 100., rng.next_f64() * 16000. - 8000.);
            let d = crate::geometry::point_on_unit_sphere(rng.next_f64(), rng.next_f64());
            let (m, len) = f.majorant_from(&p, &d);
            assert!(len > 0.);
            for k in 0..10 {
                let q = p + d * (len.min(5000.) * k as f64 / 10.);
                assert!(f.density(&q) <= m + 1e-12, "{} > {} at {}", f.density(&q), m, q);
            }
        }
    }

    #[test]
    fn test_droplets_scatter_in_fog_and_haze_above() {
        let f = fog(night());
        let valley = f.floor_at(0., 0.);
        let mut droplets = 0;
        for k in 0..200 {
            let p = Vector3::new(k as f64 * 0.37, valley + 2., 0.);
            let a = f.phase_at(&p).unwrap();
            assert_eq!(a, f.phase_at(&p).unwrap(), "the same at the same point");
            if matches!(a, PhaseFunction::HgDraine { .. }) { droplets += 1; }
        }
        // Fog's extinction dwarfs the haze's in it.
        assert!(droplets > 180, "{}", droplets);
        let above = f.phase_at(&Vector3::new(0., valley + 1000., 0.)).unwrap();
        assert_eq!(above, PhaseFunction::HenyeyGreenstein { g: HAZE_G });
    }

    #[test]
    fn test_the_sky_takes_the_haze() {
        let mut objects = vec![
            serde_json::json!({"type": "skysphere"}),
            serde_json::json!({"type": "boundary_layer", "temperature": 5, "dew_point": -10, "aerosol": "urban"}),
        ];
        share_haze_with_sky(&mut objects);
        let c = objects[0]["mie_coefficient"].as_f64().unwrap();
        assert!(c > 1e-4, "urban haze: {}", c);
        // The sky scatters what of the extinction isn't absorbed, more in the blue.
        let albedo = objects[0]["mie_albedo"][1].as_f64().unwrap();
        assert!((objects[1]["sky_haze"][0].as_f64().unwrap() * albedo - c).abs() < 1e-12 && albedo < 0.95, "{} {} {}", objects[1]["sky_haze"], albedo, c);
        assert!(objects[0]["mie_angstrom"].as_f64().unwrap() > 0.8);
        // Without it, the medium draws the haze itself; with it, only what is beyond the sky's.
        let mut f = fog(BoundaryLayer { dew_point: -5., ..night() });
        let p = Vector3::new(-5500., 300., 0.);
        let alone = f.extinctions(&p).1;
        f.sky = Some(f.air.sky_haze());
        assert!(f.extinctions(&p).1 < 0.3 * alone, "{} {}", f.extinctions(&p).1, alone);
        // A sky with its own aerosol keeps it.
        let mut own = vec![serde_json::json!({"type": "skysphere", "mie_coefficient": 3e-5}), objects[1].clone()];
        share_haze_with_sky(&mut own);
        assert_eq!(own[0]["mie_coefficient"].as_f64(), Some(3e-5));
    }

    #[test]
    fn test_follows_the_planet() {
        // Flat ground on a planet: the fog's depth over the sphere is the same far off.
        let r = crate::planet::EARTH_RADIUS;
        let sphere = |x: f64, z: f64| Some((r * r - x * x - z * z).sqrt() - r);
        let mut f = Fog::new(night(), Vector2::zeros(), 6000., 129, 1500., 1, r, sphere);
        f.heave = 0.;
        f.turbulence = 0.;
        let at = |x: f64, h: f64| f.extinctions(&Vector3::new(x, sphere(x, 0.).unwrap() + h, 0.)).0;
        assert!(at(3000., 3.) > 0. && (at(3000., 3.) - at(0., 3.)).abs() < 0.2 * at(0., 3.));
    }
}

