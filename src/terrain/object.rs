//! # Terrain as a scene object
//!
//! Builds a terrain from a scene file's `"type": "landscape"` object (`"terrain"` is the
//! heightmap terrain of `procedural::heightmap`), runs it to the requested
//! time, and turns it into a smooth triangle mesh whose material varies with what is at each
//! point (ice, river, sea floor, bare rock on steep slopes, otherwise a tint by elevation).
//!
//! ```json
//! {
//!   "type": "landscape",
//!   "seed": 0,
//!   "time": 100000,
//!   "domain": { "type": "patch", "cells": 128, "spacing": 400 },
//!   "scale": 1000,
//!   "exaggeration": 1.5
//! }
//! ```
//!
//! - `time`: years of landscape evolution after the noise topography (default 0).
//! - `domain`: `{"type": "patch", "cells", "spacing" (m), "lat", "lon"}`, where a patch without
//!   `lat`/`lon` is placed on this seed's most mountainous spot (or, with `"near":
//!   "volcanoes"`, its most volcanic mountains, with `"near": "plateau"`, a plateau of flat
//!   strata in the subtropics (mesa country), with `"near": "rift"`, fault blocks in the
//!   subtropics (basin and range), with `"near": "hotspot"`, the young shield volcano of a
//!   hotspot standing highest above the sea, with `"near": "atoll"`, the youngest atoll of a
//!   hotspot's chain, or with `"near": "coast"`, a coast with
//!   mountains behind it); or `{"type": "planet",
//!   "cells"}`, a cubed sphere with `cells` x `cells` per face.
//! - Ground cover: ice, rivers, sea floor, bare rock on steep slopes (coloured by the bedrock
//!   at each point's height, `geology::Rock::colour`), alluvium (sediment over
//!   2 m deep), lava, then a tint by elevation; or `"material"`, the name of a material for
//!   all the ground but the rivers, typically `surface_layers` masked by what the simulation
//!   left (`field` nodes in its graphs: sediment, ice, flow, wetness and so on, see
//!   `graph::Field`).
//! - `scale`: metres per scene unit (default 1000). `exaggeration`: vertical exaggeration.
//! - A patch is drawn in a local frame: x east, y up, z south, sea level at y = 0, centred on
//!   the origin, ignoring the planet's curvature. A planet is drawn centred on `centre`
//!   (default the origin), its sea level a sphere of radius `radius / scale`.
//! - Processes: `radius` (m), `step` (years), `land_bias`, `mountain_height` (m),
//!   `uplift_rate` (m/yr), `belt_frequency`, `plateau_uplift` (m/yr), `plateau_height` (m), `rift_rate` (m/yr), `rift_relief` (m), `rift_spacing` (m), `hotspot_volcanoes` (true: chains of shield volcanoes, `hotspot`); `fluvial`: `{k, m, n, diffusivity, deposition, lateral, avulsion}`;
//!   `glacier` and `volcanoes`: `false` to disable, or overrides of `GlacierParams` and
//!   `VolcanoParams` by field name. Geology (`geology`, docs/geology.md): `"geology"`,
//!   overrides of `GeologyParams` by field name (`strata_thickness`, `contrast`,
//!   `fold_amplitude`, `fold_wavelength`, `fold_relief`, `fold_growth`, `fold_vergence`,
//!   `thrust_throw`, `fracturing`, `slope_strength`, `shortening_rate`, `karst_rate`, `infiltration`,
//!   `warp_amplitude`,
//!   `cover_thickness`, `exhumation`, `plutons`); also, at the top level, `strata_thickness`
//!   (m), `strata_contrast` and `fold_amplitude` (m); and `sediment_erodibility`,
//!   `lava_erodibility`, `sediment_glacial_erodibility`, `lava_glacial_erodibility`.
//! - `min_river_width`: draw rivers at least this wide, metres (default 0: their modelled
//!   widths, which may be thinner than a pixel from afar). On patches, rivers, meandering
//!   channels and ox-bow lakes are drawn as lines at their widths (`channel`).
//! - `isostasy`: the crust rising as erosion unloads it and sinking under ice
//!   (`terrain::isostasy`): `false` for none, or overrides of `IsostasyParams`
//!   (`elastic_thickness`, `mantle_density`, `rock_density`, `ice_density`, `relaxation`).
//! - `eustasy`: how far sea level falls at the glacial cycle's maximum, m (120; 0 for a
//!   constant sea level): at time zero, an interglacial, it is 0.
//! - `aeolian`: sand blown by the wind where it is too dry for plants (`terrain::aeolian`):
//!   `false` for none, or overrides of `AeolianParams` (`flux`, `vegetation` as [bare, covered]
//!   mm/yr, `exposure`, `deposition`, `sand_fraction`).
//! - `evaporation`: open-water evaporation relative to what the climate's temperature gives
//!   (1; 0 for none): lakes that would lose more than flows in never spill, and their basins
//!   are closed (`terrain::simulation`'s "Closed basins"). Needs a climate.
//! - `orographic`: rain made by the terrain (`terrain::orographic`), which rivers gather and
//!   glaciers' snow follows: `false` for the climate's rain everywhere, or overrides of
//!   `OrographicParams` (`wind_speed`, `fallout_time`, `scale_height`, `gain_length`,
//!   `sea_recharge`, `saturation_recovery`, `reference`).
//! - `channels`: `false` for no meandering, or overrides of `ChannelParams`; `marine`: `false`
//!   for no deltas, or `{diffusivity, depth_scale, jet, cliff_retreat, longshore}`.
//! - `map`: also write a shaded relief map to this PNG path; `geology_map`: also write one
//!   coloured by the rock exposed; `rain_map`: one coloured by the rain (for a full-scale
//!   landscape, each of the finest patch); `cover_map` (full scale): the ground cover's albedo
//!   seen from above about the site, to check what it makes of the simulations; `height_map`:
//!   the surface's heights as a 16-bit PNG (of the finest patch), north up, their range printed,
//!   for finding ground to look at.
//!
//! Water is not part of the terrain: add a plane at y = 0 (patch) or a sphere (planet).

use crate::color::Color;
use crate::geometry::rand;
use crate::material::lambertian::Lambertian;
use crate::material::model::MaterialModel;
use crate::material::texture::Medium;
use crate::na::Vector3;
use crate::bvh::GeometryBvh;
use crate::ray::Ray;
use crate::intersection::RawIntersection;
use crate::sceneobject::SceneObject;
use crate::scenefile::SceneFile;
use crate::shapes::bbox::BBox;
use crate::shapes::geometry::Geometry;
use crate::shapes::mesh::vertex_normals;
use crate::shapes::triangle::{SmoothTriangle, Triangle};
use crate::terrain::domain::{Domain, Layout};
use crate::terrain::features;
use crate::terrain::geology::Rock;
use crate::terrain::glacier::{slope_squared, GlacierParams};
use crate::terrain::map::{self, is_river, land_colour, write_map};
use crate::terrain::planet::Planet;
use crate::terrain::simulation::{Terrain, TerrainParams, ICE_FREE};
use crate::terrain::volcano::VolcanoParams;
use crate::terrain::channel::{point_cell, WaterLines};
use crate::terrain::scenery::{self, Clipmap, Frame, Ground, Hole, LandscapeMedium, Layer, Local, Relief, SceneryParams, Surface, Viewpoint};
use crate::world::{self, Description, Focus, Site, World};
use serde_json::Value;
use std::sync::Arc;

/// How the terrain's cells map into the scene.
#[derive(Clone)]
pub struct Placement {
    pub scale: f64,
    pub exaggeration: f64,
    pub centre: Vector3<f64>,
}

impl Placement {
    /// Scene position of direction `d` at height `h` metres.
    pub fn to_scene(&self, domain: &Domain, d: &Vector3<f64>, h: f64) -> Vector3<f64> {
        match &domain.layout {
            Layout::Patch { up, east, north, .. } => {
                let (x, z) = Domain::tangent(*up, *east, *north, domain.radius, d);
                Vector3::new(x, h * self.exaggeration, -z) / self.scale + self.centre
            }
            Layout::Sphere { .. } => self.centre + d * (domain.radius + h * self.exaggeration) / self.scale,
        }
    }

    /// The direction on the planet under scene position `p`, and its height there (metres).
    pub fn on_terrain(&self, domain: &Domain, p: &Vector3<f64>) -> (Vector3<f64>, f64) {
        let q = (p - self.centre) * self.scale;
        match &domain.layout {
            Layout::Patch { up, east, north, .. } => ((up * domain.radius + east * q.x - north * q.z).normalize(), q.y / self.exaggeration),
            Layout::Sphere { .. } => (q.normalize(), (q.norm() - domain.radius) / self.exaggeration),
        }
    }

    /// The cell under scene position `p`.
    pub fn cell_at(&self, domain: &Domain, p: &Vector3<f64>) -> usize {
        let q = (p - self.centre) * self.scale;
        match &domain.layout {
            Layout::Patch { up, east, north, .. } => domain.cell_at(&(up * domain.radius + east * q.x - north * q.z)),
            Layout::Sphere { .. } => domain.cell_at(&q),
        }
    }
}

pub struct TerrainGeometry {
    triangles: GeometryBvh<SmoothTriangle>,
    bounds: BBox,
    count: usize,
}

impl Geometry for TerrainGeometry {
    fn intersects(&self, r: &Ray) -> Option<RawIntersection> {
        self.triangles.nearest(r, 0., f64::INFINITY).map(|x| x.1)
    }
    fn intersects_range(&self, r: &Ray, min: f64, max: f64) -> Option<RawIntersection> {
        self.triangles.nearest(r, min, max).map(|x| x.1)
    }
    fn bounds(&self) -> BBox { self.bounds }
    fn primitives(&self) -> u64 { self.count as u64 }
}

/// A smooth mesh through the cells' corners, each at the mean surface height of the cells
/// meeting there.
pub fn mesh(t: &Terrain, place: &Placement) -> TerrainGeometry {
    let d = &t.domain;
    let surface = t.surface();
    let positions: Vec<Vector3<f64>> = d.corners.iter().zip(&d.corner_cells).map(|(dir, cells)| {
        let h = cells.iter().map(|&c| surface[c]).sum::<f64>() / cells.len() as f64;
        place.to_scene(d, dir, h)
    }).collect();
    let triangles: Vec<[usize; 3]> = d.quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
    let normals = vertex_normals(&positions, &triangles);
    let items: Vec<SmoothTriangle> = triangles.iter().map(|&[a, b, c]| {
        let face = Triangle::new(positions[a], positions[b], positions[c]).normal;
        let n = |i: usize| if normals[i] == Vector3::zeros() { face } else { normals[i] };
        SmoothTriangle::new(positions[a], positions[b], positions[c], n(a), n(b), n(c))
    }).collect();
    let bounds = items.iter().fold(BBox::empty(), |b, t| b.union(&t.bounds()));
    let count = items.len();
    TerrainGeometry { triangles: GeometryBvh::new(items), bounds, count }
}

/// Materials by what covers the ground, chosen per cell.
pub struct TerrainMedium {
    domain: Domain,
    place: Placement,
    /// Cell spacing in scene units.
    jitter: f64,
    class: Vec<u8>,
    materials: Vec<Box<dyn MaterialModel + Sync + Send>>,
    /// Rivers and lakes drawn as lines (patches).
    water: Option<WaterLines>,
    /// What the simulation left, for graphs' `field` nodes.
    fields: crate::terrain::fields::SimFields,
    /// The scene's material for the ground, in place of the cover classes.
    ground: Option<Box<dyn MaterialModel + Sync + Send>>,
}

const ICE: u8 = 0;
const RIVER: u8 = 1;
const SEA_FLOOR: u8 = 2;
const ROCK: u8 = 3;
const LAVA: u8 = 4;
const ALLUVIUM: u8 = 5;
const PLAYA: u8 = 6;
const SALT_LAKE: u8 = 7;
const BAND0: u8 = 8;
const BAND_HEIGHT: f64 = 250.;
const BANDS: usize = 20;
/// Slope (rise over run) above which no soil holds and bare rock shows.
const ROCK_SLOPE: f64 = 0.8;

impl TerrainMedium {
    /// `min_river_width`: draw rivers at least this wide, metres (thin ones vanish from afar).
    pub fn new(t: Terrain, place: Placement, min_river_width: f64, ground: Option<Box<dyn MaterialModel + Sync + Send>>) -> TerrainMedium {
        let fields = crate::terrain::fields::SimFields::new(&t);
        let slope2 = slope_squared(&t.domain, &t.bed);
        let water = map::water_lines(&t, min_river_width);
        let lines = water.is_some();
        let basins = t.basins();
        let class = (0..t.domain.len()).map(|i| {
            if t.ice[i] >= ICE_FREE { ICE }
            else if basins.salt_lake(i) { SALT_LAKE }
            else if basins.playa(&t, i) { PLAYA }
            else if t.bed[i] < 0. { SEA_FLOOR }
            else if is_river(&t, i) && !lines { RIVER }
            else if slope2[i] > ROCK_SLOPE * ROCK_SLOPE { ROCK }
            else if t.sediment[i] > map::ALLUVIUM { ALLUVIUM }
            else if t.fresh_lava(i) > 1. { LAVA }
            else { BAND0 + ((t.bed[i] / BAND_HEIGHT) as usize).min(BANDS - 1) as u8 }
        }).collect();
        let lambertian = |c: [f64; 3]| -> Box<dyn MaterialModel + Sync + Send> {
            Box::new(Lambertian { albedo: Color::new(c[0], c[1], c[2]).into() })
        };
        let mut materials = vec![
            lambertian([0.85, 0.9, 0.95]),
            lambertian([0.12, 0.2, 0.3]),
            lambertian([0.35, 0.33, 0.28]),
            lambertian([0.38, 0.36, 0.34]),
            lambertian(map::LAVA_COLOUR),
            lambertian(map::ALLUVIUM_COLOUR),
            lambertian([0.55, 0.54, 0.5]),
            lambertian([0.1, 0.25, 0.27]),
        ];
        for b in 0..BANDS { materials.push(lambertian(land_colour((b as f64 + 0.5) * BAND_HEIGHT))); }
        for r in Rock::ALL { materials.push(lambertian(r.colour())); }
        let jitter = t.domain.min_spacing() / place.scale;
        TerrainMedium { domain: t.domain, place, jitter, class, materials, water, fields, ground }
    }
}

impl Medium for TerrainMedium {
    fn material_at(&self, pt: Vector3<f64>) -> &(dyn MaterialModel + Sync + Send) {
        // Look up a random point within half a cell, so that, over many samples, materials
        // blend across cell boundaries rather than showing the grid's staircase.
        if let Some(water) = &self.water {
            let q = (pt - self.place.centre) * self.place.scale;
            let q = [q.x, -q.z];
            if water.wet(point_cell(&self.domain, q), q) { return &*self.materials[RIVER as usize]; }
        }
        if let Some(g) = &self.ground
            && (self.water.is_some() || self.class[self.place.cell_at(&self.domain, &pt)] != RIVER) {
            return &**g;
        }
        let j = Vector3::new(rand() - 0.5, rand() - 0.5, rand() - 0.5) * self.jitter;
        let class = self.class[self.place.cell_at(&self.domain, &(pt + j))];
        if class == ROCK {
            // Bare rock: the bedrock at the point's own height, so beds show as bands.
            let (d, h) = self.place.on_terrain(&self.domain, &pt);
            let rock = match self.fields.rock(&self.domain, &d, h) { Rock::Sediment => return &*self.materials[ROCK as usize], r => r };
            return &*self.materials[BAND0 as usize + BANDS + rock.index()];
        }
        &*self.materials[class as usize]
    }

    fn fields(&self) -> Option<&dyn crate::graph::Fields> { Some(self) }
}

impl crate::graph::Fields for TerrainMedium {
    fn field(&self, f: crate::graph::Field, p: &Vector3<f64>) -> Option<f64> {
        let (d, h) = self.place.on_terrain(&self.domain, p);
        self.fields.at(&self.domain, f, &d, h)
    }

    /// Round the sphere of a `planet` layout; a patch is laid out with y up.
    fn vertical(&self, p: &Vector3<f64>) -> Option<(Vector3<f64>, f64)> {
        match self.domain.layout {
            Layout::Patch { .. } => None,
            Layout::Sphere { .. } => {
                let q = p - self.place.centre;
                let r = q.norm();
                (r > 0.).then(|| (q / r, r - self.domain.radius / self.place.scale))
            },
        }
    }
}

fn number(o: &Value, k: &str, def: f64) -> f64 { SceneFile::parse_number(&o[k], def) }

/// Override fields of `GlacierParams` named in `o`.
fn glacier_params(o: &Value) -> GlacierParams {
    let mut g = GlacierParams::default();
    let fields: [(&str, &mut f64); 21] = [
        ("glen_a", &mut g.glen_a), ("glen_n", &mut g.glen_n), ("sliding", &mut g.sliding),
        ("erosion", &mut g.erosion), ("erosion_exponent", &mut g.erosion_exponent),
        ("ela_equator", &mut g.ela_equator), ("ela_pole", &mut g.ela_pole),
        ("ela_amplitude", &mut g.ela_amplitude), ("period", &mut g.period),
        ("balance_gradient", &mut g.balance_gradient), ("max_accumulation", &mut g.max_accumulation),
        ("max_step", &mut g.max_step), ("min_step", &mut g.min_step), ("max_speed", &mut g.max_speed), ("max_stiffness", &mut g.max_stiffness),
        ("acceleration", &mut g.acceleration),
        ("geothermal_flux", &mut g.geothermal_flux), ("ela_temperature", &mut g.ela_temperature),
        ("refreezing", &mut g.refreezing),
        ("debris", &mut g.debris), ("lodgement", &mut g.lodgement),
    ];
    for (k, v) in fields {
        if let Some(x) = o.get(k).and_then(|x| x.as_f64()) { *v = x; }
    }
    if let Some(x) = o.get("picard").and_then(|x| x.as_u64()) { g.picard = x.max(1) as usize; }
    g
}

/// The bedrock's parameters: the older top-level `strata_thickness`, `strata_contrast` and
/// `fold_amplitude`, then overrides of `GeologyParams` by field name in `"geology"`.
fn geology_params(o: &Value) -> crate::terrain::geology::GeologyParams {
    let mut g = crate::terrain::geology::GeologyParams::default();
    g.strata_thickness = number(o, "strata_thickness", g.strata_thickness);
    g.contrast = number(o, "strata_contrast", g.contrast);
    g.fold_amplitude = number(o, "fold_amplitude", g.fold_amplitude);
    let v = &o["geology"];
    let fields: [(&str, &mut f64); 17] = [
        ("strata_thickness", &mut g.strata_thickness), ("contrast", &mut g.contrast),
        ("fold_amplitude", &mut g.fold_amplitude), ("fold_wavelength", &mut g.fold_wavelength),
        ("fold_relief", &mut g.fold_relief), ("fold_growth", &mut g.fold_growth), ("fold_vergence", &mut g.fold_vergence),
        ("thrust_throw", &mut g.thrust_throw), ("fracturing", &mut g.fracturing),
        ("slope_strength", &mut g.slope_strength), ("shortening_rate", &mut g.shortening_rate),
        ("karst_rate", &mut g.karst_rate), ("infiltration", &mut g.infiltration),
        ("warp_amplitude", &mut g.warp_amplitude), ("cover_thickness", &mut g.cover_thickness),
        ("exhumation", &mut g.exhumation), ("plutons", &mut g.plutons),
    ];
    for (k, f) in fields {
        if let Some(x) = v.get(k).and_then(|x| x.as_f64()) { *f = x; }
    }
    g.fold_wavelength = g.fold_wavelength.max(100.);
    g.fold_vergence = g.fold_vergence.clamp(-0.95, 0.95);
    g
}

pub fn terrain_params(o: &Value) -> TerrainParams {
    let mut p = TerrainParams::default();
    p.planet.seed = SceneFile::parse_int(&o["seed"], 0) as u64;
    p.planet.radius = number(o, "radius", p.planet.radius);
    p.planet.land_bias = number(o, "land_bias", p.planet.land_bias);
    p.planet.mountain_height = number(o, "mountain_height", p.planet.mountain_height);
    p.planet.uplift_rate = number(o, "uplift_rate", p.planet.uplift_rate);
    p.planet.belt_frequency = number(o, "belt_frequency", p.planet.belt_frequency);
    p.planet.plateau_uplift = number(o, "plateau_uplift", p.planet.plateau_uplift);
    p.planet.plateau_height = number(o, "plateau_height", p.planet.plateau_height);
    p.planet.rift_rate = number(o, "rift_rate", p.planet.rift_rate);
    p.planet.rift_relief = number(o, "rift_relief", p.planet.rift_relief);
    p.planet.rift_spacing = number(o, "rift_spacing", p.planet.rift_spacing).max(1000.);
    p.planet.hotspot_volcanoes = o["hotspot_volcanoes"].as_bool().unwrap_or(p.planet.hotspot_volcanoes);
    p.step = number(o, "step", p.step);
    let f = &o["fluvial"];
    p.fluvial.k = number(f, "k", p.fluvial.k);
    p.fluvial.m = number(f, "m", p.fluvial.m);
    p.fluvial.n = number(f, "n", p.fluvial.n);
    p.fluvial.diffusivity = number(f, "diffusivity", p.fluvial.diffusivity);
    p.fluvial.deposition = number(f, "deposition", p.fluvial.deposition);
    p.fluvial.lateral = number(f, "lateral", p.fluvial.lateral);
    p.fluvial.avulsion = number(f, "avulsion", p.fluvial.avulsion);
    p.planet.geology = geology_params(o);
    // Plate tectonics: on by default at full scale, `false` for noise alone, or overrides of
    // `TectonicsParams` by field name.
    p.planet.tectonics = match &o["tectonics"] {
        Value::Bool(false) => None,
        Value::Null if o.get("scale").is_some() => None,
        v => {
            let mut t = crate::terrain::tectonics::TectonicsParams::default();
            let fields: [(&str, &mut f64); 9] = [
                ("age", &mut t.age), ("step", &mut t.step), ("continental_fraction", &mut t.continental_fraction),
                ("speed", &mut t.speed), ("rift_interval", &mut t.rift_interval), ("subduction_uplift", &mut t.subduction_uplift),
                ("collision_uplift", &mut t.collision_uplift), ("relaxation", &mut t.relaxation), ("remesh", &mut t.remesh),
            ];
            for (k, f) in fields {
                if let Some(x) = v.get(k).and_then(|x| x.as_f64()) { *f = x; }
            }
            for (k, f) in [("cells", &mut t.cells), ("plates", &mut t.plates), ("hotspots", &mut t.hotspots)] {
                if let Some(x) = v.get(k).and_then(|x| x.as_u64()) { *f = x as usize; }
            }
            Some(t)
        }
    };
    // The climate, from latitude: on by default at full scale, `false` for none, or overrides
    // of `ClimateParams` by field name.
    p.climate = match &o["climate"] {
        Value::Bool(false) => None,
        Value::Null if o.get("scale").is_some() => None,
        v => {
            let mut c = crate::terrain::climate::ClimateParams::default();
            let fields: [(&str, &mut f64); 6] = [
                ("tilt", &mut c.tilt), ("solar", &mut c.solar), ("hadley", &mut c.hadley),
                ("recycling", &mut c.recycling), ("orographic", &mut c.orographic), ("warming", &mut c.warming),
            ];
            for (k, f) in fields {
                if let Some(x) = v.get(k).and_then(|x| x.as_f64()) { *f = x; }
            }
            if let Some(x) = v.get("cells").and_then(|x| x.as_u64()) { c.cells = x as usize; }
            Some(c)
        }
    };
    // The crust's isostatic response: `false` for none, or overrides of `IsostasyParams`.
    p.isostasy = match &o["isostasy"] {
        Value::Bool(false) => None,
        v => {
            let mut x = crate::terrain::isostasy::IsostasyParams::default();
            let fields: [(&str, &mut f64); 5] = [
                ("elastic_thickness", &mut x.elastic_thickness), ("mantle_density", &mut x.mantle_density),
                ("rock_density", &mut x.rock_density), ("ice_density", &mut x.ice_density), ("relaxation", &mut x.relaxation),
            ];
            for (k, f) in fields {
                if let Some(n) = v.get(k).and_then(|n| n.as_f64()) { *f = n; }
            }
            x.relaxation = x.relaxation.max(1.);
            x.mantle_density = x.mantle_density.max(1.);
            Some(x)
        }
    };
    // Rain made by the terrain: `false` for none, or overrides of `OrographicParams`.
    p.orographic = match &o["orographic"] {
        Value::Bool(false) => None,
        v => {
            let mut x = crate::terrain::orographic::OrographicParams::default();
            let fields: [(&str, &mut f64); 7] = [
                ("saturation_recovery", &mut x.saturation_recovery), ("wind_speed", &mut x.wind_speed), ("fallout_time", &mut x.fallout_time), ("scale_height", &mut x.scale_height),
                ("gain_length", &mut x.gain_length), ("sea_recharge", &mut x.sea_recharge), ("reference", &mut x.reference),
            ];
            for (k, f) in fields {
                if let Some(n) = v.get(k).and_then(|n| n.as_f64()) { *f = n; }
            }
            x.reference = x.reference.max(1.);
            x.wind_speed = x.wind_speed.max(0.1);
            Some(x)
        }
    };
    p.aeolian = match &o["aeolian"] {
        Value::Bool(false) => None,
        v => {
            let mut x = crate::terrain::aeolian::AeolianParams::default();
            let fields: [(&str, &mut f64); 4] = [("flux", &mut x.flux), ("exposure", &mut x.exposure), ("deposition", &mut x.deposition), ("sand_fraction", &mut x.sand_fraction)];
            for (k, f) in fields {
                if let Some(n) = v.get(k).and_then(|n| n.as_f64()) { *f = n; }
            }
            if let Some([a, b]) = v.get("vegetation").and_then(|g| g.as_array()).and_then(|g| <[Value; 2]>::try_from(g.clone()).ok()) {
                x.vegetation = (a.as_f64().unwrap_or(x.vegetation.0), b.as_f64().unwrap_or(x.vegetation.1));
            }
            Some(x)
        }
    };
    p.eustasy = number(o, "eustasy", p.eustasy);
    p.evaporation = number(o, "evaporation", p.evaporation).max(0.);
    p.sediment_erodibility = number(o, "sediment_erodibility", p.sediment_erodibility);
    p.lava_erodibility = number(o, "lava_erodibility", p.lava_erodibility);
    p.sediment_glacial_erodibility = number(o, "sediment_glacial_erodibility", p.sediment_glacial_erodibility);
    p.lava_glacial_erodibility = number(o, "lava_glacial_erodibility", p.lava_glacial_erodibility);
    p.volcano = match &o["volcanoes"] {
        Value::Bool(false) => None,
        v => {
            let mut x = VolcanoParams::default();
            let fields: [(&str, &mut f64); 9] = [
                ("spacing", &mut x.spacing), ("density", &mut x.density), ("horizon", &mut x.horizon),
                ("duration", &mut x.duration), ("rate", &mut x.rate), ("cone_radius", &mut x.cone_radius),
                ("lava_fraction", &mut x.lava_fraction), ("flow_thickness", &mut x.flow_thickness),
                ("roughness", &mut x.roughness),
            ];
            for (k, f) in fields {
                if let Some(n) = v.get(k).and_then(|n| n.as_f64()) { *f = n; }
            }
            Some(x)
        }
    };
    p.channels = match &o["channels"] {
        Value::Bool(false) => None,
        v => {
            let mut x = crate::terrain::channel::ChannelParams::default();
            let fields: [(&str, &mut f64); 10] = [
                ("min_area", &mut x.min_area), ("max_slope", &mut x.max_slope), ("min_sediment", &mut x.min_sediment),
                ("width_coefficient", &mut x.width_coefficient), ("migration", &mut x.migration),
                ("friction", &mut x.friction), ("omega", &mut x.omega), ("gamma", &mut x.gamma),
                ("regrid", &mut x.regrid), ("oxbow_fill", &mut x.oxbow_fill),
            ];
            for (k, f) in fields {
                if let Some(n) = v.get(k).and_then(|n| n.as_f64()) { *f = n; }
            }
            Some(x)
        }
    };
    p.marine = match &o["marine"] {
        Value::Bool(false) => None,
        v => {
            let mut x = crate::terrain::marine::MarineParams::default();
            if let Some(n) = v.get("diffusivity").and_then(|n| n.as_f64()) { x.diffusivity = n; }
            if let Some(n) = v.get("depth_scale").and_then(|n| n.as_f64()) { x.depth_scale = n; }
            if let Some(n) = v.get("jet").and_then(|n| n.as_f64()) { x.jet = n.max(0.); }
            if let Some(n) = v.get("cliff_retreat").and_then(|n| n.as_f64()) { x.cliff_retreat = n.max(0.); }
            if let Some(n) = v.get("longshore").and_then(|n| n.as_f64()) { x.longshore = n.max(0.); }
            Some(x)
        }
    };
    p.glacier = match &o["glacier"] {
        Value::Bool(false) => None,
        Value::Object(_) => Some(glacier_params(&o["glacier"])),
        _ => Some(GlacierParams::default()),
    };
    p
}

/// Where a domain says it lies: `lat` and `lon`, or `near` a kind of place.
pub fn site_of(d: &Value) -> Site {
    match (d["lat"].as_f64(), d["lon"].as_f64(), d["near"].as_str()) {
        (Some(lat), Some(lon), _) => Site::At { lat, lon },
        (_, _, Some("volcanoes")) => Site::Volcanoes,
        (_, _, Some("coast")) => Site::Coast,
        (_, _, Some("plateau")) => Site::Plateau,
        (_, _, Some("rift")) => Site::Rift,
        (_, _, Some("hotspot")) => Site::Hotspot,
        (_, _, Some("atoll")) => Site::Atoll,
        (_, _, None | Some("mountains")) => Site::Mountains,
        (_, _, Some(x)) => panic!("Unknown terrain domain \"near\": {}", x),
    }
}

/// Where a patch lies: its centre's (latitude, longitude) in degrees.
pub fn site(d: &Value, params: &TerrainParams) -> (f64, f64) {
    match site_of(d) {
        Site::At { lat, lon } => (lat, lon),
        near => near.find(&Planet::new(params.planet.clone())),
    }
}

/// A line about the landscape as it is made, to whoever is listening (`world::report`).
fn say(message: String) {
    world::report(&world::Progress::note("landscape", message));
}

pub fn domain(o: &Value, params: &TerrainParams) -> Domain {
    let d = &o["domain"];
    let radius = params.planet.radius;
    match d["type"].as_str().unwrap_or("patch") {
        "planet" => Domain::sphere(SceneFile::parse_int(&d["cells"], 64), radius),
        "patch" => {
            let (lat, lon) = site(d, params);
            Domain::patch(lat, lon, SceneFile::parse_int(&d["cells"], 128), number(d, "spacing", 400.), radius)
        }
        t => panic!("Unknown terrain domain type: {}", t),
    }
}

/// The terrain an object describes, evolved to its `time`: from the cache directory given as
/// `cache`, if it has it.
pub fn evolved(o: &Value, params: TerrainParams) -> Terrain {
    let d = domain(o, &params);
    evolve(o, Terrain::new(d, params), &o["domain"].to_string())
}

/// Run `t` to the object's `time`, through its cache. `key` identifies the domain.
fn evolve(o: &Value, mut t: Terrain, key: &str) -> Terrain {
    let time = number(o, "time", 0.);
    let start = web_time::Instant::now();
    match o["cache"].as_str() {
        Some(dir) => t.run_cached(time, std::path::Path::new(dir), key),
        None => t.run_to(time),
    }
    println!("Terrain: {} cells evolved for {} years in {:.1?}", t.domain.len(), time, start.elapsed());
    let level = t.sea_level();
    if level.abs() > 1. {
        println!("Terrain: sea level is {:.0} m then (the glacial cycle's); the scene's sea should stand there", level);
    }
    // What the wind and the glaciers laid down.
    for (name, layer) in [("wind-blown sand", &t.sand), ("glacial till", &t.till)] {
        let thick = (0..t.domain.len()).filter(|&i| layer.get(i).is_some_and(|&x| x > map::ALLUVIUM));
        let area: f64 = thick.clone().map(|i| t.domain.area[i]).sum::<f64>() / 1e6;
        let deepest = layer.iter().cloned().fold(0., f64::max);
        if deepest > 0.1 { println!("Terrain: {} {:.0} km² more than {} m deep, {:.1} m at most", name, area, map::ALLUVIUM, deepest); }
    }
    let basins = t.basins();
    if basins.count > 0 {
        let km2 = |f: &dyn Fn(usize) -> bool| (0..t.domain.len()).filter(|&i| f(i)).map(|i| t.domain.area[i]).sum::<f64>() / 1e6 + 0.;
        println!("Terrain: {} closed basins, {:.0} km² of them under salt lakes", basins.count, km2(&|i| basins.water[i] > 0.5));
    }
    t
}

/// The landscape's `"material"`, if it names one, for its ground.
fn ground_material(o: &Value, materials: &serde_json::Map<String, Value>) -> Option<Box<dyn MaterialModel + Sync + Send>> {
    o.get("material").map(|m| SceneFile::require_material(m, materials, "landscape"))
}

pub fn create_terrain(o: &Value, materials: &serde_json::Map<String, Value>) -> SceneObject {
    create_landscape(o, materials).swap_remove(0)
}

/// The landscape, and at full scale the water in its rivers near the camera (a surface of its
/// own, which transparent water needs to see the ground beneath it), in that order.
pub fn create_landscape(o: &Value, materials: &serde_json::Map<String, Value>) -> Vec<SceneObject> {
    if let Some(params) = full_scale_params(o) {
        let (land, water) = full_scale_landscape(o, params, ground_material(o, materials));
        return std::iter::once(land).chain(water).collect();
    }
    let params = terrain_params(o);
    let t = evolved(o, params);
    if let Some(path) = o["map"].as_str() { write_map(&t, path, 2048); }
    if let Some(path) = o["geology_map"].as_str() { map::write_geology_map(&t, path, 2048); }
    if let Some(path) = o["rain_map"].as_str() { map::write_rain_map(&t, path, 2048); }
    if let Some(path) = o["height_map"].as_str() && let Some((lo, hi)) = map::write_height_map(&t, path) {
        println!("Terrain: heights from {:.1} to {:.1} m in {}", lo, hi, path);
    }
    let place = Placement {
        scale: number(o, "scale", 1000.),
        exaggeration: number(o, "exaggeration", 1.),
        centre: SceneFile::parse_vec3_def(o, "centre", Vector3::zeros()),
    };
    if o.get("features").is_some_and(|v| !matches!(v, Value::Bool(false))) { report_features(o, &scaled_survey(&t, &place, lens(o))); }
    let geometry = mesh(&t, &place);
    vec![SceneObject { geometry: Box::new(geometry), medium: Box::new(TerrainMedium::new(t, place, number(o, "min_river_width", 0.), ground_material(o, materials))) }]
}

pub use crate::world::Level;

/// The patch levels, finest first: `"levels": [{"cells", "spacing"}, ...]`, or by default the
/// domain's patch and coarser ones five times wider apart, until they are as coarse as the
/// planet's cells (spacing `globe`).
pub fn levels(o: &Value, globe: f64) -> Vec<Level> {
    if let Some(ls) = o["levels"].as_array() {
        return ls.iter().map(|l| Level { cells: SceneFile::parse_int(&l["cells"], 128), spacing: number(l, "spacing", 750.) }).collect();
    }
    let d = &o["domain"];
    let mut l = Level { cells: SceneFile::parse_int(&d["cells"], 128), spacing: number(d, "spacing", 750.) };
    let mut out = vec![l];
    while l.spacing * 5. < globe / 2. {
        l.spacing *= 5.;
        out.push(l);
    }
    out
}

/// Where the landscape needs most detail: `"focus"` (a scene point), or the ground the camera
/// looks over (`world::Focus`).
fn focus(o: &Value) -> Focus {
    if o.get("focus").is_some() { return Focus::Point(SceneFile::parse_vec3(&o["focus"])); }
    camera(o, false)
}

/// The scene's camera (passed in as `camera`) as a focus, its height `above_ground` or not.
fn camera(o: &Value, above_ground: bool) -> Focus {
    let location = SceneFile::parse_vec3_def(&o["camera"], "location", Vector3::new(0., 2., 0.));
    Focus::Camera { location, lookat: SceneFile::parse_vec3_def(&o["camera"], "lookat", location), above_ground }
}

/// The camera that adds a close level to the world when it is near the ground
/// (`world::close_level`): unless the scene gives its `levels`, or `"close_level": false`.
fn close(o: &Value, above_ground: bool) -> Option<Focus> {
    (o.get("levels").is_none() && o["close_level"].as_bool().unwrap_or(true)).then(|| camera(o, above_ground))
}

/// The spacing of the finest patch a world has (m), or the domain's without patches.
fn finest_spacing(o: &Value, patches: &[crate::terrain::simulation::Terrain]) -> f64 {
    patches.first().and_then(|t| match t.domain.layout {
        crate::terrain::domain::Layout::Patch { spacing, .. } => Some(spacing),
        _ => None,
    }).unwrap_or_else(|| number(&o["domain"], "spacing", 750.))
}

/// A full-scale landscape's surface as it is drawn (`drawn_relief`), its frame and its finest
/// patch's spacing: the world built (or read from its cache) as the landscape's own, for `o`
/// as the scene gives it, its camera in it (`SceneFile::landscape_as_built`). For looking at
/// the ground without rendering it (`terrain::inspect`).
pub fn drawn_surface(o: &Value) -> Option<(Relief, Frame, f64)> {
    let params = full_scale_params(o)?;
    let p = scenery_params(o);
    let description = world_description(o, &params, false);
    let world = world::build(&description, world_directory(o), &mut |e| { world::report(e); true }).unwrap_or_else(|e| panic!("{}", e));
    let frame = world.frame.clone();
    let World { planet, climate, globe, patches, close: close_level, .. } = world;
    let finest = finest_spacing(o, &patches);
    let layers = Arc::new(Layer::of_world(patches, globe, close_level, p.min_river_width, &p.hydraulics));
    let (relief, _) = drawn_relief(o, &params, &p, layers, &planet, climate, &frame, finest);
    Some((relief, frame, finest))
}

/// A landscape's `"cache"`: the directory its world is kept in.
pub fn world_directory(o: &Value) -> Option<&std::path::Path> {
    o["cache"].as_str().map(std::path::Path::new)
}

/// A landscape's parameters, if it is drawn at full scale: without a `scale`, the landscape is
/// drawn as itself, in metres on the scene's planet.
fn full_scale_params(o: &Value) -> Option<TerrainParams> {
    if o.get("scale").is_some() { return None; }
    let mut params = terrain_params(o);
    if o.get("radius").is_none() { params.planet.radius = crate::planet::EARTH_RADIUS; }
    Some(params)
}

/// The world a full-scale landscape builds (`world::build`); `above_ground`, the one built to
/// find the ground under a camera `"above_ground"` (`above_ground`), before the camera is put
/// there.
fn world_description(o: &Value, params: &TerrainParams, above_ground: bool) -> Description {
    let radius = params.planet.radius;
    let time = number(o, "time", 0.);
    let planet_cells = match &o["planet"] { Value::Bool(false) => None, v => Some(SceneFile::parse_int(&v["cells"], 64).max(2)) };
    let globe_spacing = planet_cells.map_or(f64::INFINITY, |n| std::f64::consts::FRAC_PI_2 * radius / n as f64);
    Description {
        params: params.clone(), site: site_of(&o["domain"]), time, planet_cells, levels: levels(o, globe_spacing),
        focus: match focus(o) {
            Focus::Camera { location, lookat, .. } if above_ground => Focus::Camera { location, lookat, above_ground: true },
            f => f,
        },
        exaggeration: scenery_params(o).exaggeration, close: close(o, above_ground),
    }
}

/// Where a landscape's world manifest is (`world-<key>.json` in its `cache`), if it is a
/// full-scale landscape with a cache; whether or not it has been built. A host without a
/// filesystem (a browser) fetches it, and the stages it lists, to `assets::provide` them
/// before building the scene. `o` is the landscape as the scene file's parser passes it on,
/// with the scene's `camera` (`SceneFile::world_manifests`); `above_ground`, the world built to
/// put a camera `"above_ground"` (see `world_description`).
pub fn world_manifest(o: &Value, above_ground: bool) -> Option<String> {
    let dir = world_directory(o)?;
    let d = world_description(o, &full_scale_params(o)?, above_ground);
    Some(dir.join(world::manifest_file(&d)).to_string_lossy().into_owned())
}

/// Scene points `y` metres above the ground under each (`x`, `y`, `z`) of `points`, on the
/// full-scale landscape `o` (a camera's `"above_ground"`, `SceneFile::from_scenefile`): its
/// world is built (from its `cache`, if it has one and was built before; a landscape without a
/// cache is simulated twice), and its surface with the planet's detail found under each point,
/// and the displacement the landscape will have about the camera (the first point) where the
/// points are within its reach (`ground_under`). None for a scaled landscape.
pub fn above_ground(o: &Value, points: &[Vector3<f64>]) -> Option<Vec<Vector3<f64>>> {
    let params = full_scale_params(o)?;
    let p = scenery_params(o);
    let description = world_description(o, &params, true);
    let world = world::build(&description, world_directory(o), &mut |e| { world::report(e); true }).unwrap_or_else(|e| panic!("{}", e));
    let frame = world.frame.clone();
    let World { planet, climate, globe, patches, close: close_level, .. } = world;
    let finest = finest_spacing(o, &patches);
    let layers = Arc::new(Layer::of_world(patches, globe, close_level, p.min_river_width, &p.hydraulics));
    let (relief, _) = drawn_relief(o, &params, &p, layers.clone(), &planet, climate.clone(), &frame, finest);
    let undisplaced = |q: &Vector3<f64>| {
        let (d, _) = frame.on_planet(&Vector3::new(q.x, 0., q.z));
        (d, relief.height(&d, &relief.slope(&d), 1.))
    };
    // The displacement is the one the landscape will be drawn with for a camera at the first
    // point's height above the ground (`procedural_displacement`).
    let camera = points.first().copied().unwrap_or_default();
    let (o, displacement) = procedural_displacement(o, camera.y, params.planet.seed);
    let ground = displacement.as_ref().map(|_| Arc::new(Ground::new(layers.clone(), climate, params.glacier.clone().unwrap_or_default(),
        description.time, params.planet.seed, frame.clone(), &p)));
    let reach = number(&o, "displacement_reach", 1000.);
    Some(points.iter().map(|q| {
        let (d, h) = undisplaced(q);
        let near = (q.x - camera.x).hypot(q.z - camera.z) < 0.9 * reach;
        let top = match (&displacement, &ground) {
            (Some(g), Some(ground)) if near => {
                let top = ground_under(&o, g, &relief, &frame, &p, ground.clone(), &d, h);
                if top > h + 0.05 {
                    say(format!("Landscape: the ground's detail stands {:.2} m higher under [{:.0}, {:.0}]", top - h, q.x, q.z));
                }
                top
            }
            _ => h,
        };
        frame.to_scene(&d, top + q.y)
    }).collect())
}

/// The relief a full-scale landscape `o` is drawn with, over its world's `layers`: with the
/// climate and treeline its bare rock is found by (`Relief::with_climate`: crags above the
/// trees), and an eruption's lava lakes in their pits (`"eruption"`), returned too. One
/// constructor for the landscape and for the ground a camera `"above_ground"` is put above
/// (`above_ground`), so the two are the same ground.
#[allow(clippy::too_many_arguments)]
fn drawn_relief(o: &Value, params: &TerrainParams, p: &SceneryParams, layers: Arc<Vec<Layer>>, planet: &Planet,
    climate: Option<Arc<crate::terrain::climate::Climate>>, frame: &Frame, finest: f64)
    -> (Relief, Option<(crate::terrain::eruption::Eruption, Vec<crate::terrain::scenery::Pit>)>)
{
    let relief = Relief::new(layers, planet, params.planet.radius, p.roughness, finest).with_climate(climate, p.treeline);
    // An eruption's lava lakes, each ponded level in a pit crater cut into the ground.
    let erupting = o["eruption"].as_bool().unwrap_or(false)
        .then(|| eruption(planet, &relief, frame, &params.climate.clone().unwrap_or_default()));
    match erupting {
        Some((e, pits)) => (relief.with_pits(pits.clone()), Some((e, pits))),
        None => (relief, None),
    }
}

/// The height (metres above sea level) of the landscape's displaced ground (`displacement`,
/// as `displaced_patches` draws it with `o`'s settings) at direction `d`, where the relief
/// is `h`: found by building the displaced surface over a few metres about `d` and casting a
/// ray down onto it, so that a camera put above it isn't inside a ledge or a dome of rock
/// (the relief alone leaves the detail out, metres of it on bare rock, `terrain::detail`).
/// Never below the highest point of the surface within a few centimetres, so a camera clears
/// the ground's roughness about it as well.
#[allow(clippy::too_many_arguments)]
fn ground_under(o: &Value, displacement: &Value, relief: &Relief, frame: &Frame, p: &SceneryParams, ground: Arc<Ground>, d: &Vector3<f64>, h: f64) -> f64 {
    use crate::procedural::heightmap::HeightGrid;
    use crate::shapes::displaced::DisplacedTerrain;
    let (tx, tz) = frame.tangent(d);
    let local = Local::under(frame, tx, tz);
    let view = Viewpoint { location: frame.to_scene(d, h + 2.) };
    let clipmap = Clipmap::new(relief, frame, &view, p);
    // Wide enough for the detail's sideways reach on the steepest ground (it moves the ground
    // along its normal), in cells fine enough for its relief.
    let half = 2. * crate::terrain::detail::REACH;
    let cell = number(o, "displacement_spacing", 2.).clamp(0.1, 0.25);
    let surface = Surface { relief, frame, local: &local, clipmap: &clipmap, cell };
    let grid = Arc::new(HeightGrid::sample(&surface, (-half, -half), (half, half), cell));
    let mut po = o.clone();
    po["displacement_detail"] = serde_json::json!({"level": 1});
    po["displacement_falloff"] = 0.into();
    po["camera"] = Value::Null;
    let displacement = SceneFile::parse_displacement(displacement, &po);
    let Ok(terrain) = DisplacedTerrain::of(grid, displacement, None, None) else { return h };
    let terrain = terrain.placed(local.origin, local.axes).with_fields(ground);
    let below = |x: f64, z: f64| terrain.intersects(&Ray { ro: Vector3::new(x, 1e4, z), rd: -Vector3::y() }).map(|i| i.point.y);
    // Under the point, and about it within a few centimetres.
    let r = 0.1;
    let around = [(0., 0.), (r, 0.), (-r, 0.), (0., r), (0., -r)];
    let top = around.iter().filter_map(|&(x, z)| below(x, z)).fold(f64::NEG_INFINITY, f64::max);
    if top.is_finite() {
        // Heights in the local frame are above sea level under the point.
        let (_, above) = frame.on_planet(&local.to_scene(&Vector3::new(0., top, 0.)));
        above
    } else { h }
}

/// How many of each kind of feature are given views, and how many views of each are written.
const SURVEYED_PER_KIND: usize = 4;
const REPORTED_VIEWS: usize = 3;

/// A landscape's features, found in its simulations, with views of them (`terrain::features`).
pub struct Survey {
    pub found: Vec<features::Found>,
    /// A direction on the planet and a height (m) to the scene.
    pub to_scene: Box<dyn Fn(&Vector3<f64>, f64) -> Vector3<f64>>,
    /// Whether its cameras are given with heights above the ground (a full-scale landscape's).
    pub above_ground: bool,
    /// For a full-scale landscape whose scene gives no `"focus"`: the scene point its patches
    /// were centred on for the survey, to keep them there when its camera moves to a view.
    pub focus: Option<Vector3<f64>>,
}

impl Survey {
    pub fn json(&self) -> Value { features::to_json(&self.found, &*self.to_scene, self.above_ground, REPORTED_VIEWS) }
}

/// The lens views are framed for: the landscape's camera's (passed in as `camera`).
fn lens(o: &Value) -> features::Lens {
    let c = &o["camera"];
    let default = features::Lens::default();
    let aspect = match (c["image_width"].as_f64(), c["image_height"].as_f64()) {
        (Some(w), Some(h)) if h > 0. => w / h,
        _ => default.aspect,
    };
    features::Lens { angle: c["angle"].as_f64().unwrap_or(default.angle), aspect }
}

/// The features of a full-scale landscape's patches (finest first, without a close level),
/// each searched where it is the finest; `globe`, the whole planet's simulation around them.
fn features_of(patches: &[Terrain], globe: Option<&Terrain>) -> Vec<features::Feature> {
    let radius = patches.first().map_or(1., |t| t.domain.radius);
    // Each patch's sea joined to the sea of the one around it, as drawn (`Layer::of_world`):
    // the coarsest's to the globe's.
    let globe = globe.map(|g| (g, scenery::sea(g, None)));
    let mut seas: Vec<Vec<bool>> = vec![vec![]; patches.len()];
    for k in (0..patches.len()).rev() {
        let around = if k + 1 < patches.len() { Some((&patches[k + 1].domain, &seas[k + 1][..])) }
            else { globe.as_ref().map(|(g, sea)| (&g.domain, &sea[..])) };
        seas[k] = scenery::sea(&patches[k], around);
    }
    let lists = (0..patches.len()).map(|k| {
        let finer: Vec<&Terrain> = patches[..k].iter().collect();
        features::find_by_the_sea(&patches[k], &features::Mask::of(&patches[k], &finer), &seas[k])
    }).collect();
    features::merge(lists, radius)
}

/// Trees a scene plants on a landscape (a `forest` or an `ecosystem`: the scene's parser sets
/// the landscape's `"trees"` for its survey), as views of its features see them: a canopy
/// `CANOPY` high over the land below the treeline (the climate's, or the landscape's fixed
/// `treeline`), which hides what is behind it and which a camera stands above. (Where exactly
/// they stand is decided later, by the ecosystem about the camera; this is where they may.)
struct Trees { climate: Option<Arc<crate::terrain::climate::Climate>>, treeline: Option<f64> }

/// How tall the canopy views are measured over is, metres (`Trees`).
const CANOPY: f64 = 25.;

impl Trees {
    /// For the landscape `o` with its world's `climate`, if its scene plants trees.
    fn of(o: &Value, climate: Option<Arc<crate::terrain::climate::Climate>>) -> Option<Trees> {
        o["trees"].as_bool().unwrap_or(false).then(|| Trees { climate, treeline: scenery_params(o).treeline })
    }

    /// The canopy's height above the ground at `d`, where the ground is `h` above the sea.
    fn height(&self, d: &Vector3<f64>, h: f64) -> f64 {
        let treeline = self.treeline.or_else(|| self.climate.as_ref().map(|c| c.local(d, 0.).treeline(0.)));
        let below = treeline.map_or(1., |t| 1. - crate::procedural::nubis_clouds::smoothstep(t - 150., t, h));
        CANOPY * below * crate::procedural::nubis_clouds::smoothstep(1., 5., h)
    }
}

/// Views of `found` over a full-scale landscape's `relief`, marched in steps of half its
/// `finest` spacing, over the `trees` its scene plants.
fn view_features(found: &[features::Feature], relief: &Relief, radius: f64, finest: f64, lens: features::Lens, trees: Option<&Trees>) -> Vec<features::Found> {
    let height = |d: &Vector3<f64>| relief.base(d);
    let cover = |d: &Vector3<f64>| trees.map_or(0., |t| t.height(d, relief.base(d)));
    let viewer = features::Viewer {
        surface: features::Surface { height: &height, radius, step: (finest / 2.).max(5.), cover: trees.is_some().then_some(&cover) },
        lens, judge: &features::Heuristic,
    };
    features::survey(&viewer, found, SURVEYED_PER_KIND)
}

/// The features of a scaled landscape, and views of them over its mesh.
fn scaled_survey(t: &Terrain, place: &Placement, lens: features::Lens) -> Survey {
    let found = features::find(t, &features::Mask::of(t, &[]));
    let corners = scenery::corner_heights(t);
    let height = |d: &Vector3<f64>| scenery::sample(&t.domain, &corners, d);
    let viewer = features::Viewer {
        surface: features::Surface { height: &height, radius: t.domain.radius, step: t.domain.min_spacing() / 2., cover: None },
        lens, judge: &features::Heuristic,
    };
    let found = features::survey(&viewer, &found, SURVEYED_PER_KIND);
    let (layout, radius, place) = (t.domain.layout.clone(), t.domain.radius, place.clone());
    let to_scene = move |d: &Vector3<f64>, h: f64| match &layout {
        Layout::Patch { up, east, north, .. } => {
            let (x, z) = Domain::tangent(*up, *east, *north, radius, d);
            Vector3::new(x, h * place.exaggeration, -z) / place.scale + place.centre
        }
        Layout::Sphere { .. } => place.centre + d * (radius + h * place.exaggeration) / place.scale,
    };
    Survey { found, to_scene: Box::new(to_scene), above_ground: false, focus: None }
}

/// The landscape `o`'s features and views of them, built (from its `cache`, if it has one and
/// was built before; otherwise simulated again) about its camera (passed in as `camera`), whose
/// `angle` and image size frame the views.
pub fn survey(o: &Value) -> Survey {
    let mut params = terrain_params(o);
    if o.get("scale").is_some() {
        let place = Placement {
            scale: number(o, "scale", 1000.),
            exaggeration: number(o, "exaggeration", 1.),
            centre: SceneFile::parse_vec3_def(o, "centre", Vector3::zeros()),
        };
        return scaled_survey(&evolved(o, params), &place, lens(o));
    }
    if o.get("radius").is_none() { params.planet.radius = crate::planet::EARTH_RADIUS; }
    let p = scenery_params(o);
    let radius = params.planet.radius;
    let planet_cells = match &o["planet"] { Value::Bool(false) => None, v => Some(SceneFile::parse_int(&v["cells"], 64).max(2)) };
    let globe_spacing = planet_cells.map_or(f64::INFINITY, |n| std::f64::consts::FRAC_PI_2 * radius / n as f64);
    let levels = levels(o, globe_spacing);
    // No close level: it would follow the camera, which is about to move.
    let description = Description {
        params, site: site_of(&o["domain"]), time: number(o, "time", 0.), planet_cells, levels,
        focus: focus(o), exaggeration: p.exaggeration, close: None,
    };
    let world = world::build(&description, world_directory(o), &mut |e| { world::report(e); true }).unwrap_or_else(|e| panic!("{}", e));
    let frame = world.frame.clone();
    let finest_half = description.levels.first().map_or(0., |l| l.cells as f64 * l.spacing / 2.);
    let focus = o.get("focus").is_none().then(|| frame.to_scene(&description.focus.centre(&frame, 0.5 * finest_half), 0.));
    let finest = finest_spacing(o, &world.patches);
    let found = features_of(&world.patches, world.globe.as_ref());
    let World { planet, climate, globe, patches, .. } = world;
    let layers = Layer::of_world(patches, globe, false, p.min_river_width, &p.hydraulics);
    let relief = Relief::new(Arc::new(layers), &planet, radius, p.roughness, finest);
    let found = view_features(&found, &relief, radius, finest, lens(o), Trees::of(o, climate).as_ref());
    Survey { found, to_scene: Box::new(move |d, h| frame.to_scene(d, h)), above_ground: true, focus }
}

/// The landscape's `"features"`: `true` prints the best of each kind and how to see it, a file
/// name (`.json`) writes them all, with their views as cameras, there too.
fn report_features(o: &Value, survey: &Survey) {
    let mut best: Vec<&features::Found> = vec![];
    for f in &survey.found {
        if !best.iter().any(|b| b.feature.kind == f.feature.kind) { best.push(f); }
    }
    say(format!("Landscape: {} features with views; the most salient of each kind:", survey.found.len()));
    for f in best { say(format!("  {}", features::describe(f, &*survey.to_scene))); }
    if let Some(path) = o["features"].as_str() {
        let text = serde_json::to_string_pretty(&survey.json()).unwrap();
        match std::fs::write(path, text) {
            Ok(()) => say(format!("Landscape: features and views written to {}", path)),
            Err(e) => say(format!("Landscape: couldn't write the features to {}: {}", path, e)),
        }
    }
}

/// A camera's `"feature"` (`features::Choice`) on the landscape `o` (with the scene's camera as
/// `camera`): the camera's `location`, `lookat` (and `above_ground`) for the view chosen, the
/// `focus` the landscape should keep its patches at (when it has none), and a description of
/// what it sees. An error saying what it has if it has no such feature, or no view of it.
pub fn feature_camera(o: &Value, choice: &features::Choice) -> Result<(Value, Option<Vector3<f64>>, String), String> {
    let survey = survey(o);
    let Some((found, shot)) = choice.pick(&survey.found) else {
        let mut kinds: Vec<&str> = vec![];
        for f in &survey.found {
            if !kinds.contains(&f.feature.kind.name()) { kinds.push(f.feature.kind.name()); }
        }
        let what = choice.kind.map_or("any feature".to_string(), |k| format!("a {}", k.name()));
        return Err(if kinds.is_empty() {
            format!("the landscape has no features with views, so not {}", what)
        } else {
            let n = survey.found.iter().filter(|f| choice.kind.is_none_or(|k| f.feature.kind == k)).count();
            format!("the landscape has {} of {} with views (rank {} asked for); it has: {}", n, what, choice.rank, kinds.join(", "))
        });
    };
    let camera = features::camera(shot, &*survey.to_scene, survey.above_ground);
    Ok((camera, survey.focus, features::describe(&features::Found { feature: found.feature.clone(), shots: vec![shot.clone()] }, &*survey.to_scene)))
}

/// The scenery's parameters from a landscape object.
fn scenery_params(o: &Value) -> SceneryParams {
    let mut p = SceneryParams::default();
    p.resolution = SceneFile::parse_int(&o["resolution"], p.resolution).max(8);
    p.min_spacing = number(o, "min_spacing", p.min_spacing).max(1e-3);
    p.globe = SceneFile::parse_int(&o["globe"], p.globe).max(2);
    p.roughness = number(o, "roughness", p.roughness);
    p.exaggeration = number(o, "exaggeration", p.exaggeration);
    p.snowline = o["snowline"].as_f64();
    p.treeline = o["treeline"].as_f64();
    p.min_river_width = number(o, "min_river_width", p.min_river_width);
    p.ground_materials = o["ground_materials"].as_bool().unwrap_or(p.ground_materials);
    p.hydraulics.flow = number(o, "river_flow", p.hydraulics.flow).max(0.);
    p.sea = o.get("ocean").and_then(crate::ocean::shore_waves);
    if let Some(w) = o["wind"].as_array() {
        p.wind = [w.first().and_then(|v| v.as_f64()).unwrap_or(0.), w.get(1).and_then(|v| v.as_f64()).unwrap_or(0.)];
    }
    p
}

/// A landscape at full scale over the whole planet (see `scenery`):
///
/// - `domain`: the site at the scene's origin: `{"lat", "lon"}` or `{"near": "mountains"}`
///   (or `"volcanoes"`, `"coast"`), and the finest patch's `cells` and `spacing`.
/// - `planet`: `{"cells": 64}`, cells per face edge of the whole planet's simulation (rivers
///   and hillslopes, no glaciers), or `false` for its noise topography alone.
/// - `levels`: patches nested about the `focus` (see `levels`; `[]` for none, as from orbit,
///   where the planet's own relief is drawn down to the domain's `spacing`), each driven at its edge by the
///   one around it. Glaciers and meandering channels only run on the finest (`"glacier"` and
///   `"channels"` as for a patch): at kilometres per cell the ice can't drain down valleys
///   narrower than a cell, and every river's bends are smaller than one.
/// - `close_level`: without `levels`, a camera within `world::CLOSE_HEIGHT` of the ground adds a
///   patch five times finer than the finest, about the ground it sees (`world::close_level`;
///   with the finest's glaciers, `world::take_glaciers`), unless this is `false`: below the finest cells the relief is synthetic, and up close a
///   simulation's gullies and spurs look far less made than the synthetic's smooth forms.
/// - `focus`: a scene point to centre the patches on; by default the ground the scene's camera
///   (passed in as `camera`) looks over. Patches are snapped to an eighth of their width, so
///   nearby cameras share them (and their cache).
/// - `cache`: the world directory: the plates, the climate, the site and each simulation are
///   kept there by key and taken from there when they are found, with a manifest of the
///   stages (`world`, which builds all of them). Without it they are built in memory.
/// - The mesh: `resolution` (vertices along a clipmap ring), `min_spacing` (m), `globe` (cells
///   per face edge beyond the rings), `roughness` of the detail below the finest cells.
/// - Ground cover: `snowline` and `treeline` (m; by default from the climate, by latitude),
///   `min_river_width` (m), `river_flow` (the rivers' discharge as a multiple of their mean
///   annual flow: `terrain::hydraulics`; near the camera rivers get channels and transparent
///   surfaces of their own, `terrain::rivers`); or `"material"`, a material for the ground but rivers and lakes,
///   whose graphs' `field` nodes read the simulations (blended between patches) and the climate.
/// - `displacement`: a graph displacing the ground about the camera at render time, as on a
///   `terrain` (see `displaced_patch`), with `displacement_detail`, `vertical_displacement`
///   and so on as there; `displacement_reach` (m, default 1000) out from under the camera on
///   each side, on a heightfield of `displacement_spacing` (m, default 2).
fn full_scale_landscape(o: &Value, params: TerrainParams, material: Option<Box<dyn MaterialModel + Sync + Send>>) -> (SceneObject, Vec<SceneObject>) {
    let p = scenery_params(o);
    // The world: the planet, the site, and the simulations nested about the focus, each
    // driving the next at its edge (`world`), kept in the `cache` directory if there is one.
    let description = world_description(o, &params, false);
    let (radius, time) = (params.planet.radius, description.time);
    let world = world::build(&description, world_directory(o), &mut |e| { world::report(e); true }).unwrap_or_else(|e| panic!("{}", e));
    let frame = world.frame.clone();
    let finest = finest_spacing(o, &world.patches);
    if let Some(t) = world.patches.first() {
        if let Some(path) = o["map"].as_str() { write_map(t, path, 2048); }
        if let Some(path) = o["geology_map"].as_str() { map::write_geology_map(t, path, 2048); }
        if let Some(path) = o["rain_map"].as_str() { map::write_rain_map(t, path, 2048); }
        if let Some(path) = o["height_map"].as_str() && let Some((lo, hi)) = map::write_height_map(t, path) {
            say(format!("Landscape: heights of its finest patch, {} cells of {} m, from {:.1} to {:.1} m in {}",
                t.domain.len(), finest, lo, hi, path));
        }
        // Where the glaciers are, to frame them.
        let ice = (0..t.domain.len()).filter(|&i| t.ice[i] >= crate::terrain::simulation::ICE_FREE);
        let cells = ice.clone().count();
        if let Some(i) = ice.max_by(|&a, &b| t.ice[a].total_cmp(&t.ice[b])) {
            let at = frame.to_scene(&t.domain.dirs[i], t.surface()[i]);
            let spacing = finest;
            say(format!("Landscape: glaciers cover {:.0} km²; the thickest ice, {:.0} m, is at [{:.0}, {:.0}, {:.0}]",
                cells as f64 * spacing * spacing / 1e6, t.ice[i], at.x, at.y, at.z));
        }
    }
    // Its features, found before the simulations are drawn (`terrain::features`).
    let features = o.get("features").filter(|v| !matches!(v, Value::Bool(false)))
        .map(|_| features_of(&world.patches[world.patches.len() - description.levels.len()..], world.globe.as_ref()));
    let World { planet, climate, globe, patches, close: close_level, .. } = world;
    let built = Layer::of_world(patches, globe, close_level, p.min_river_width, &p.hydraulics);

    let start = web_time::Instant::now();
    if let Some(path) = o["planet_map"].as_str() { crate::terrain::map::write_planet_map(&planet, path, 2048); }
    let layers = Arc::new(built);
    let (relief, erupting) = drawn_relief(o, &params, &p, layers.clone(), &planet, climate.clone(), &frame, finest);
    let relief = Arc::new(relief);
    if let Some(features) = features {
        let found = view_features(&features, &relief, radius, finest, lens(o), Trees::of(o, climate.clone()).as_ref());
        let frame = frame.clone();
        report_features(o, &Survey { found, to_scene: Box::new(move |d, h| frame.to_scene(d, h)), above_ground: true, focus: None });
    }
    let view = Viewpoint { location: SceneFile::parse_vec3_def(&o["camera"], "location", Vector3::new(0., 2., 0.)) };
    let (foot, height) = frame.on_planet(&view.location);
    let ground = relief.height(&foot, &relief.slope(&foot), 1.);
    if height < ground {
        say(format!("Landscape: WARNING: the camera is {:.1} m below the ground under it (the ground {:.1} m above sea level); \"above_ground\": true puts it above", ground - height, ground));
    } else {
        say(format!("Landscape: the camera is {:.1} m above the ground under it (the ground {:.1} m above sea level)", height - ground, ground));
    }
    let (o, displacement) = &procedural_displacement(o, height - ground, params.planet.seed);
    if let (Some(path), Some(c)) = (o["climate_map"].as_str(), &climate) { crate::terrain::map::write_climate_map(&planet, c, path, 2048); }
    // Built first, so the displacement's graphs can read its fields.
    let ground = Arc::new(Ground::new(layers, climate, params.glacier.clone().unwrap_or_default(), time, params.planet.seed, frame.clone(), &p));
    if let Some(path) = o["cover_map"].as_str() {
        let half = description.levels.first().map_or(32e3, |l| l.cells as f64 * l.spacing / 2.);
        write_cover_map(&ground, &relief, &frame, half, path, 1024);
    }
    let patches = displacement.as_ref().map(|d| displaced_patches(o, d, &relief, &frame, &view, &p, ground.clone()));
    let mesh = scenery::mesh(&relief, &frame, &view, &p, patches.as_ref().map(|(h, _)| h));
    let ground_for_water = ground.clone();
    let geometry: Box<dyn Geometry + Send + Sync> = match patches {
        Some((_, terrains)) => {
            let mut parts: Vec<Box<dyn Geometry + Send + Sync>> = vec![Box::new(mesh)];
            parts.extend(terrains);
            Box::new(crate::shapes::group::Group::new(parts))
        },
        None => Box::new(mesh),
    };
    say(format!("Landscape: {} triangles in {:.1?}", geometry.primitives(), start.elapsed()));
    let _ = ground_for_water.clipmap.set(Clipmap::new(&relief, &frame, &view, &p));
    let water = river_water(&relief, &frame, &view, &p, params.planet.seed);
    // The viewpoints it found (`river_water`) are on the patches as nested now: to keep them so
    // when the camera moves there, the landscape keeps its focus.
    if o.get("focus").is_none() {
        let half = description.levels.first().map_or(0., |l| l.cells as f64 * l.spacing / 2.);
        let f = frame.to_scene(&description.focus.centre(&frame, 0.5 * half), 0.);
        say(format!("Landscape: its patches are nested about [{:.0}, 0, {:.0}]; to keep them there for a viewpoint above, give the landscape \"focus\": [{:.0}, 0, {:.0}]", f.x, f.z, f.x, f.z));
    }
    let falls = waterfalls(&relief, &frame, params.planet.seed);
    let mut medium = LandscapeMedium::with_ground(ground, material);
    let mut lakes = vec![];
    if let Some((e, pits)) = erupting {
        let at: Vec<String> = e.lakes.iter().map(|(c, _)| format!("[{:.0}, {:.0}, {:.0}]", c.x, c.y, c.z)).collect();
        say(format!("Landscape: erupting, {} lava lakes (at {}) and {} channels", e.lakes.len(), at.join(", "), e.channels.len()));
        let (e, seed, sun) = (Arc::new(e), params.planet.seed, o["sun_intensity"].as_f64().unwrap_or(1.));
        lakes = lava_lakes(&e, &pits, &frame, seed, sun);
        medium = medium.with_eruption(e, seed, sun);
    }
    (SceneObject { geometry, medium: Box::new(medium) }, water.into_iter().chain(falls).chain(lakes).collect())
}

/// How far a lava lake stands below the lowest of its crater's rim, and its pit's floor below
/// the lake, metres; and the steepness of the pit's walls (rise over run).
const LAKE_BELOW_RIM: f64 = 25.;
const LAKE_DEPTH: f64 = 5.;
const PIT_WALL: f64 = 3.;

/// How far beyond a lava lake's edge the vent of the channel below it opens, metres: clear of
/// its pit's walls (which reach out tens of metres) and of the rim's own slope.
const VENT_BEYOND_RIM: f64 = 200.;
/// How far from a lava lake's edge a channel running into its pit ends, metres: at the rim,
/// beyond the pit's walls.
const VENT_CLEAR: f64 = 40.;

/// The surface of each of `eruption`'s lava lakes, level over the floor of its pit (`pits`,
/// in the same order): a disc reaching into the pit's walls, its crust black glass glowing as
/// the lava does on the ground (`ActiveLava`, from the landscape's `seed`, with the sun's
/// intensity `sun`).
fn lava_lakes(eruption: &Arc<crate::terrain::eruption::Eruption>, pits: &[crate::terrain::scenery::Pit], frame: &Frame, seed: u64, sun: f64) -> Vec<SceneObject> {
    use crate::terrain::eruption::ActiveLava;
    eruption.lakes.iter().zip(pits).map(|(&(c, r), pit)| {
        let up = (frame.to_scene(&pit.centre, 0.) - frame.centre()).normalize();
        let centre = frame.to_scene(&pit.centre, c.y);
        // Out to where the wall stands as high above the lake as the floor is below it.
        let disc = crate::shapes::disc::Disc::new(centre, up, r + LAKE_DEPTH / PIT_WALL, 0.);
        let crust = crate::material::lambertian::Lambertian { albedo: crate::textures::ColorTexture::Constant(Color::new(0.05, 0.05, 0.05)) };
        let lava = ActiveLava::new(eruption.clone(), Box::new(crust), seed, sun);
        SceneObject { geometry: Box::new(disc), medium: Box::new(crate::material::texture::Solid { m: Box::new(lava) }) }
    }).collect()
}

/// The eruption in progress about the scene (`terrain::eruption`): each young shield still
/// building within 200 km (`hotspot::activity` over a fifth), a lava lake in its summit crater
/// and channels from there and from a rift zone.
fn eruption(planet: &crate::terrain::planet::Planet, relief: &Relief, frame: &crate::terrain::scenery::Frame, climate: &crate::terrain::climate::ClimateParams) -> (crate::terrain::eruption::Eruption, Vec<crate::terrain::scenery::Pit>) {
    use crate::terrain::{eruption, hotspot};
    let radius = planet.params.radius;
    // (Heights above the sea: the channels and lakes are read in plan, and stop at the sea.)
    let ground = |x: f64, z: f64| {
        let d = frame.dir(x, z);
        relief.height(&d, &relief.slope(&d), 10.)
    };
    let (mut lakes, mut channels, mut pits, mut vents) = (vec![], vec![], vec![], vec![]);
    let shields = &planet.shields().list;
    let origin = frame.dir(0., 0.);
    for (i, s) in shields.iter().enumerate() {
        if hotspot::activity(s.age) < 0.2 || radius * s.dir.angle(&origin) > 200e3 { continue; }
        let summit = frame.to_scene(&s.dir, 0.);
        // The lake: in the summit's caldera, where the shield's own summit is (a place of the
        // planet's, the same from wherever the scene is seen: the ground about the camera is
        // finer than elsewhere).
        let low = (ground(summit.x, summit.z), summit.x, summit.z);
        // (A shield still beneath the sea erupts there, unseen.)
        if low.0 <= 0. { continue; }
        // The lake is level, ponded in a pit crater (as Halemaʻumaʻu's and Nyiragongo's are)
        // whose rim is the ground about it (which over the lake's breadth rises and falls tens
        // of metres): `LAKE_BELOW_RIM` under the lowest of the rim, the pit's floor under the
        // lake, its walls steep from the lake's edge out to the ground.
        let r = 150.;
        let rim = (0..3).flat_map(|k| (0..32).map(move |a| (r * (1. + 0.15 * k as f64), a as f64 * std::f64::consts::TAU / 32.)))
            .map(|(s, a)| ground(low.1 + s * a.cos(), low.2 + s * a.sin()))
            .fold(f64::INFINITY, f64::min);
        let level = rim - LAKE_BELOW_RIM;
        let floor = level - LAKE_DEPTH;
        // (None where the crater's rim is breached by the sea.)
        if level > 1. {
            pits.push(crate::terrain::scenery::Pit { centre: frame.dir(low.1, low.2), radius: r - LAKE_DEPTH / PIT_WALL, floor, wall: PIT_WALL });
            lakes.push((Vector3::new(low.1, level, low.2), r));
        }
        vents.push((i, low));
    }
    // Their channels, found over the ground with the pits cut into it, so that none crosses a
    // lake's pit (its walls are deeper than a channel spills across, `eruption::channel`): one
    // runs into a pit and ends at its rim, pouring over it. Where there is a lake, the
    // summit's channel starts from a vent on the flank below the pit (the lake, 25 m down its
    // walls, doesn't overflow: lava breaks out lower down, as Kīlauea's from Puʻu ʻŌʻō while
    // Halemaʻumaʻu's lake stood), `VENT_BEYOND_RIM` beyond its edge.
    let pitted = |x: f64, z: f64| {
        let d = frame.dir(x, z);
        pits.iter().fold(ground(x, z), |h, pit| pit.cut(radius * (d - pit.centre).norm(), h))
    };
    let clear = |c: eruption::Channel| -> Option<eruption::Channel> {
        let end = c.points.iter().position(|q| lakes.iter().any(|&(l, r): &(Vector3<f64>, f64)| (q.x - l.x).hypot(q.z - l.z) < r + VENT_CLEAR)).unwrap_or(c.points.len());
        (end >= 3).then(|| eruption::Channel { points: c.points[..end].to_vec(), widths: c.widths[..end].to_vec() })
    };
    for (i, low) in vents {
        let s = &shields[i];
        let start = match lakes.iter().find(|(c, _)| (c.x - low.1).hypot(c.z - low.2) < 1.) {
            // (On the side where the ground falls away furthest over the next kilometre: the
            // shield's flank, not a hollow of its summit.)
            Some(&(c, r)) => (0..64).map(|k| {
                let a = k as f64 * std::f64::consts::TAU / 64.;
                let at = |d: f64| (c.x + d * a.cos(), c.z + d * a.sin());
                let ((x, z), beyond) = (at(r + VENT_BEYOND_RIM), at(r + VENT_BEYOND_RIM + 1000.));
                (Vector3::new(x, pitted(x, z), z), pitted(beyond.0, beyond.1))
            }).min_by(|a, b| a.1.total_cmp(&b.1)).unwrap().0,
            None => Vector3::new(low.1, low.0, low.2),
        };
        channels.extend(clear(eruption::channel(start, &pitted, 6000., 25., i as u64)));
        if let Some(rift) = s.rift_points(radius).get(2) {
            let r = frame.to_scene(rift, 0.);
            channels.extend(clear(eruption::channel(Vector3::new(r.x, 0., r.z), &pitted, 8000., 35., i as u64 + 7)));
        }
    }
    // Its plumes carried by the climate's surface wind at the scene's latitude (the scene's x
    // is east, its z south): the trades at 6 to 8 m/s, light airs in the calms.
    let lat = origin.y.clamp(-1., 1.).asin();
    let (east, north) = crate::terrain::climate::wind(climate, lat);
    let strength = east.hypot(north);
    (eruption::Eruption::new(lakes, channels).with_wind(crate::na::Vector2::new(east, -north), 1. + 6. * strength), pits)
}

/// The rivers' water near the camera, where the mesh is fine enough to carve their channels
/// (`terrain::rivers`): transparent, so their beds show through.
/// The waterfalls' jets (`terrain::rivers::Fall`), each a curtain of falling water.
fn waterfalls(relief: &Relief, frame: &Frame, seed: u64) -> Vec<SceneObject> {
    use crate::shapes::mesh::{IndexedMesh, SmoothMesh};
    use crate::terrain::rivers::patch_dir;
    let mut out = vec![];
    for l in relief.layers.iter() {
        let Some(carve) = l.rivers.as_ref().and_then(|r| r.carve.get()) else { continue };
        for f in &carve.falls {
            let d = patch_dir(&l.domain, f.node.p);
            if !relief.layers.iter().find(|m| m.contains(&d)).is_some_and(|m| std::ptr::eq(m, l)) { continue; }
            let (vertices, triangles) = f.sheet(48, 8);
            let positions: Vec<Vector3<f64>> = vertices.iter().map(|(q, h, _)| frame.to_scene(&patch_dir(&l.domain, *q), *h)).collect();
            // Normals across the sheet: facing out along the jet, as a flat sheet's would.
            let out_dir = frame.to_scene(&patch_dir(&l.domain, f.point(1., 0.)), f.top) - frame.to_scene(&d, f.top);
            let normals = vec![out_dir.normalize(); positions.len()];
            let mesh = SmoothMesh::from_indexed(&[IndexedMesh { positions, normals, triangles, texcoords: vec![] }]);
            let material = crate::terrain::river_water::FallingWater {
                frame: frame.clone(), top: f.top, breakup: f.jet.breakup, noise: crate::noise::PerlinNoise::shuffled(seed.wrapping_add(0xfa11)),
            };
            let geometry = crate::terrain::river_water::Curtain { mesh, frame: frame.clone(), top: f.top, breakup: f.jet.breakup };
            out.push(SceneObject { geometry: Box::new(geometry), medium: Box::new(crate::material::texture::Solid { m: Box::new(material) }) });
        }
    }
    out
}

/// A camera at scene point `eye` looking at `at`, as a scene gives it: heights above the
/// ground (`"above_ground": true`), which stay right however the patches are drawn about the
/// camera (in absolute heights a viewpoint found on a coarse patch was hundreds of metres
/// underground once the patches nested about the camera there).
fn viewpoint(relief: &Relief, frame: &Frame, eye: &Vector3<f64>, at: &Vector3<f64>) -> String {
    let above = |p: &Vector3<f64>| {
        let (d, h) = frame.on_planet(p);
        let ground = relief.height(&d, &relief.slope(&d), 1.);
        let q = frame.to_scene(&d, 0.);
        format!("[{:.0}, {:.1}, {:.0}]", q.x, h - ground, q.z)
    };
    format!("\"location\": {}, \"lookat\": {}, \"above_ground\": true", above(eye), above(at))
}

fn river_water(relief: &Arc<Relief>, frame: &Frame, view: &Viewpoint, p: &SceneryParams, seed: u64) -> Option<SceneObject> {
    use crate::shapes::mesh::{IndexedMesh, SmoothMesh};
    use crate::terrain::rivers::patch_dir;
    let clipmap = Clipmap::new(relief, frame, view, p);
    let (mut positions, mut normals, mut triangles) = (vec![], vec![], vec![]);
    for l in relief.layers.iter() {
        let Some(carve) = l.rivers.as_ref().and_then(|r| r.carve.get()) else { continue };
        let keep = |q: crate::terrain::channel::Point, half: f64| {
            let d = patch_dir(&l.domain, q);
            // Where this layer's rivers are the ones drawn (`scenery::counting_most`).
            let finest = crate::terrain::scenery::counting_most(&relief.layers, &d).is_some_and(|m| std::ptr::eq(m, l));
            let (x, z) = frame.tangent(&d);
            finest && clipmap.local(x, z).is_some_and(|s| s < half)
        };
        let (mut vertices, mut tris) = carve.ribbon(keep);
        // Lakes: flat water at their levels over their cells of the drawn ground's basins
        // (`terrain::basins`), where this layer is drawn.
        if let Some(basins) = l.rivers.as_ref().and_then(|r| r.basins.get()) {
            let finest = |q: crate::terrain::channel::Point| { let d = patch_dir(&l.domain, q); crate::terrain::scenery::counting_most(&relief.layers, &d).is_some_and(|m| std::ptr::eq(m, l)) };
            for (lo, hi, level) in basins.water(finest) {
                let k = vertices.len();
                for (x, z) in [(lo[0], lo[1]), (hi[0], lo[1]), (hi[0], hi[1]), (lo[0], hi[1])] { vertices.push(([x, z], level)); }
                tris.push([k, k + 1, k + 2]);
                tris.push([k, k + 2, k + 3]);
            }
        }
        let base = positions.len();
        for (q, level) in vertices {
            let d = patch_dir(&l.domain, q);
            positions.push(frame.to_scene(&d, level));
            normals.push((frame.to_scene(&d, 0.) - frame.centre()).normalize());
        }
        triangles.extend(tris.into_iter().map(|t| [t[0] + base, t[1] + base, t[2] + base]));
    }
    // How many rivers each patch draws, and how much of it is ice.
    for l in relief.layers.iter() {
        let Some(r) = &l.rivers else { continue };
        if r.courses.is_empty() && l.spacing > 1e4 { continue; }
        let length: f64 = r.courses.iter().map(|c| c.nodes.windows(2).map(|w| crate::terrain::rivers::dist(w[0].p, w[1].p)).sum::<f64>()).sum();
        say(format!("Landscape: the {:.0} m patch has {} river courses, {:.0} km of them", l.spacing, r.courses.len(), length / 1000.));
    }
    // Where the nearest river is, to frame it.
    let near = relief.layers.iter().filter_map(|l| {
        let carve = l.rivers.as_ref()?.carve.get()?;
        let (foot, _) = frame.on_planet(&view.location);
        let q = crate::terrain::rivers::patch_point(&l.domain, &foot)?;
        let (p, level, node) = carve.nearest(q)?;
        // Only rivers drawn: where this layer is the finest.
        let d = patch_dir(&l.domain, p);
        if !relief.layers.iter().find(|m| m.contains(&d)).is_some_and(|m| std::ptr::eq(m, l)) { return None; }
        let at = frame.to_scene(&patch_dir(&l.domain, p), level);
        // A place to see it from: on a bank a few metres from the water, eyes 1.7 m above the
        // ground, looking along it 150 m, where the relief doesn't hide the water.
        let (_, along, _) = carve.water_at(p)?;
        let across = [-along[1], along[0]];
        let ground = |q: crate::terrain::channel::Point| { let d = patch_dir(&l.domain, q); relief.height(&d, &relief.slope(&d), 1.) };
        let shift = |o: crate::terrain::channel::Point, a: f64, c: f64| [o[0] + along[0] * a + across[0] * c, o[1] + along[1] * a + across[1] * c];
        let views = [(1., 1.), (-1., 1.), (1., -1.), (-1., -1.)].into_iter().flat_map(|(dir, side)| [4., 10., 25.].map(|off| (dir, side * (node.half + off))));
        let seen = views.filter_map(|(dir, side)| {
            let eye_q = shift(p, 0., side);
            let eye = ground(eye_q) + 1.7;
            let target = shift(p, 150. * dir, 0.);
            let clear = (1..30).all(|k| {
                let t = k as f64 / 30.;
                let q = [eye_q[0] + (target[0] - eye_q[0]) * t, eye_q[1] + (target[1] - eye_q[1]) * t];
                ground(q) + 0.3 < eye + (level - eye) * t
            });
            clear.then(|| (frame.to_scene(&patch_dir(&l.domain, eye_q), eye), frame.to_scene(&patch_dir(&l.domain, target), level)))
        }).next();
        Some(((at - view.location).norm(), at, node, seen))
    }).min_by(|a, b| a.0.total_cmp(&b.0));
    // The nearest lake, and a place on its shore to look across it from: walking out from
    // one of its stretches of water until the ground rises above it, eyes 1.7 m above the
    // ground there, looking back across.
    let lake = relief.layers.iter().filter_map(|l| {
        let r = l.rivers.as_ref()?;
        let (foot, _) = frame.on_planet(&view.location);
        let q = crate::terrain::rivers::patch_point(&l.domain, &foot)?;
        let ground = |q: crate::terrain::channel::Point| { let d = patch_dir(&l.domain, q); relief.height(&d, &relief.slope(&d), 1.) };
        let finest = |q: crate::terrain::channel::Point| { let d = patch_dir(&l.domain, q); relief.layers.iter().find(|m| m.contains(&d)).is_some_and(|m| std::ptr::eq(m, l)) };
        let mut cells: Vec<(crate::terrain::channel::Point, f64, f64, f64)> = r.basins.get()?.water(finest).into_iter()
            .map(|(lo, hi, level)| {
                let c = [(lo[0] + hi[0]) / 2., (lo[1] + hi[1]) / 2.];
                (c, 0.5 * (hi[1] - lo[1]), level, (c[0] - q[0]).hypot(c[1] - q[1]))
            }).collect();
        // Nearest first, so the search for a shore stops at the first that has one (each walks
        // the ground hundreds of times).
        cells.sort_by(|a, b| a.3.total_cmp(&b.3));
        cells.into_iter().find_map(|(c, half, level, dist)| {
            // The shore: towards the camera first, then round.
            let toward = (q[1] - c[1]).atan2(q[0] - c[0]);
            (0..8).map(|k| toward + k as f64 * std::f64::consts::FRAC_PI_4).find_map(|a| {
                let (dx, dz) = (a.cos(), a.sin());
                (1..200).map(|i| i as f64 * 0.05 * half).find(|&r| ground([c[0] + dx * r, c[1] + dz * r]) > level + 0.5)
                    .map(|r| {
                        let shore = [c[0] + dx * (r + 2.), c[1] + dz * (r + 2.)];
                        let eye = frame.to_scene(&patch_dir(&l.domain, shore), ground(shore) + 1.7);
                        let across = [c[0] - dx * 4. * half, c[1] - dz * 4. * half];
                        (dist, eye, frame.to_scene(&patch_dir(&l.domain, across), level))
                    })
            })
        })
    }).min_by(|a, b| a.0.total_cmp(&b.0));
    if let Some((distance, eye, at)) = lake {
        say(format!("Landscape: the nearest lake is {:.0} m away; see it with {}", distance, viewpoint(relief, frame, &eye, &at)));
    }
    // The waterfalls, the tallest and the nearest, to frame them; and a place to see the
    // tallest from: downstream and to one side, a little above the ground.
    // Each fall's height, discharge, lip, middle and viewpoint.
    type Seen = (f64, f64, Vector3<f64>, Vector3<f64>, Vector3<f64>);
    let falls: Vec<Seen> = relief.layers.iter().filter_map(|l| Some((l, l.rivers.as_ref()?.carve.get()?)))
        .flat_map(|(l, carve)| carve.falls.iter().filter(move |f| {
            // Only where this layer is the finest: elsewhere a finer one's rivers are drawn.
            let d = patch_dir(&l.domain, f.node.p);
            relief.layers.iter().find(|m| m.contains(&d)).is_some_and(|m| std::ptr::eq(m, l))
        }).map(move |f| {
            let h = f.top - f.foot;
            let at = frame.to_scene(&patch_dir(&l.domain, f.node.p), f.top);
            let middle = frame.to_scene(&patch_dir(&l.domain, f.point(f.jet.speed * f.jet.time_to(h / 2.), 0.)), f.top - h / 2.);
            let (mx, mh) = (f.jet.speed * f.jet.time_to(h / 2.), f.top - h / 2.);
            // A viewpoint that sees the fall's middle over the relief: downstream first, then
            // round to either side, near then farther.
            let ground = |q: crate::terrain::channel::Point| { let d = patch_dir(&l.domain, q); relief.height(&d, &relief.slope(&d), 1.) };
            let candidates = [3. * h + 60., 6. * h + 150.].into_iter().flat_map(|r| [0., 30., -30., 60., -60., 90., -90., 120., -120.].map(|deg: f64| (r, deg.to_radians())));
            let from = candidates.filter_map(|(r, a)| {
                let q = f.point(mx + r * a.cos(), r * a.sin());
                let eye = ground(q) + 2.;
                let clear = (1..40).all(|k| {
                    let t = k as f64 / 40.;
                    let p = f.point(mx + r * a.cos() * (1. - t), r * a.sin() * (1. - t));
                    t > 0.9 || ground(p) + 1. < eye + (mh - eye) * t
                });
                clear.then(|| frame.to_scene(&patch_dir(&l.domain, q), eye))
            }).next().unwrap_or(middle);
            (h, f.node.discharge, at, middle, from)
        })).collect();
    if let Some(tallest) = falls.iter().max_by(|a, b| a.0.total_cmp(&b.0)) {
        let nearest = falls.iter().min_by(|a, b| (a.2 - view.location).norm().total_cmp(&(b.2 - view.location).norm())).unwrap();
        let v = |p: &Vector3<f64>| format!("[{:.0}, {:.1}, {:.0}]", p.x, p.y, p.z);
        say(format!("Landscape: {} waterfalls; the tallest falls {:.0} m ({:.1} m³/s) from {}, {:.0} m away: see it with {}",
            falls.len(), tallest.0, tallest.1, v(&tallest.2), (tallest.2 - view.location).norm(), viewpoint(relief, frame, &tallest.4, &tallest.3)));
        say(format!("Landscape: the nearest waterfall, {:.0} m, is {:.0} m away at {}: see it with {}",
            nearest.0, (nearest.2 - view.location).norm(), v(&nearest.2), viewpoint(relief, frame, &nearest.4, &nearest.3)));
    }
    if let Some((distance, at, n, seen)) = near {
        say(format!("Landscape: the nearest river, {:.0} m wide and {:.2} m deep (Froude {:.2}, {:.0} mg/L of silt, grains {:.1} mm), is {:.0} m away at [{:.0}, {:.1}, {:.0}]",
            2. * n.half, 1.5 * n.depth, n.froude, n.turbidity, 1000. * n.grain, distance, at.x, at.y, at.z));
        if let Some((from, to)) = seen {
            say(format!("Landscape: see the river with {}", viewpoint(relief, frame, &from, &to)));
        }
    }
    if triangles.is_empty() { return None; }
    say(format!("Landscape: rivers' water in {} triangles", triangles.len()));
    let mesh = SmoothMesh::from_indexed(&[IndexedMesh { positions, normals, triangles, texcoords: vec![] }]);
    // Clear water, a little more absorbing than the sea's (its colour from suspended sediment
    // is for step 3).
    // Shaded by the flow under each point (`terrain::river_water`).
    let waves = crate::terrain::river_water::LakeWaves::new(relief, frame, p.wind, seed);
    let water = Arc::new(crate::terrain::river_water::RiverWater {
        relief: relief.clone(), frame: frame.clone(), noise: crate::noise::PerlinNoise::shuffled(seed.wrapping_add(0x5a7e5)),
        waves, currents: crate::terrain::river_water::RiverWaves::new(seed.wrapping_add(0x71de)),
    });
    let lookup = water.clone();
    let surface = crate::terrain::rivers::WaterSurface { mesh, centre: frame.centre(), attenuation: Box::new(move |p| lookup.attenuation(p)) };
    Some(SceneObject { geometry: Box::new(surface), medium: Box::new(crate::material::texture::Solid { m: Box::new(ArcMaterial(water)) }) })
}

/// A shared material.
struct ArcMaterial<M>(Arc<M>);

impl<M: MaterialModel + Sync + Send> MaterialModel for ArcMaterial<M> {
    fn scatter(&self, r: &Ray, i: &crate::intersection::Intersection, s: &crate::scene::Scene) -> crate::material::model::ScatteredRay { self.0.scatter(r, i, s) }
    fn sun_glint(&self, r: &Ray, i: &crate::intersection::Intersection, s: &crate::scene::Scene) -> Option<Color> { self.0.sun_glint(r, i, s) }
}

/// Cameras higher than this above the ground, metres, see no detail worth displacing: from
/// there a pixel covers more than the ground's own detail (`terrain::detail`) within the reach.
const DISPLACEMENT_HEIGHT: f64 = 2000.;

/// A full-scale landscape's displacement: the scene's graph (`"displacement"`), none if it is
/// `false`, or the landscape's own detail (`terrain::detail`, a `ground` node) if it is `true`
/// or `"ground"`, or if it isn't given and the camera is `height` metres above the ground,
/// within `DISPLACEMENT_HEIGHT`. For the landscape's own, the reach and the finest spacing,
/// unless the scene gives them, follow the camera's height: 40 times its height out, from 500 m
/// to 4 km, and about a hundredth of it, from 6 cm to 2 m. Returns the object with those settings,
/// and the graph.
fn procedural_displacement(o: &Value, height: f64, seed: u64) -> (Value, Option<Value>) {
    let own = || serde_json::json!({"node": "ground", "seed": seed});
    let graph = match o.get("displacement") {
        Some(Value::Bool(false)) => return (o.clone(), None),
        Some(Value::Bool(true)) => own(),
        Some(Value::String(s)) if s == "ground" => own(),
        Some(g) => return (o.clone(), Some(g.clone())),
        None if height.abs() <= DISPLACEMENT_HEIGHT => own(),
        None => return (o.clone(), None),
    };
    let mut o = o.clone();
    let height = height.abs().max(1.);
    if o.get("displacement_reach").is_none() { o["displacement_reach"] = (40. * height).clamp(500., 4000.).into(); }
    // A power of two, so the nested grids' cells, each twice the last, lie exactly on each
    // other's.
    if o.get("displacement_spacing").is_none() { o["displacement_spacing"] = 2f64.powf((height / 100.).clamp(1. / 16., 2.).log2().round()).into(); }
    // Quads two pixels across: the tiles a render dices are kept, and bounced light reaches
    // nearly every cell near the camera.
    if o.get("displacement_detail").is_none() { o["displacement_detail"] = serde_json::json!({"pixels": 2, "max_level": 7}); }
    (o, Some(graph))
}

/// The name the landscape's own boulders' material is given (`boulders`).
pub const BOULDER_MATERIAL: &str = "landscape boulders";

/// The landscape's own boulders, when it draws its own detail (`procedural_displacement`):
/// a `scatter` about the camera, and its rock material, unless the scene says `"boulders":
/// false` (or gives a displacement graph of its own, unless `"boulders": true`). Like the
/// detail they follow what the simulation left (`terrain::detail`):
///
/// - fallen blocks on scree, below the cliffs they came from: where the slope is moderate and
///   sediment lies thinly over rock, thickest at the foot of steep ground;
/// - erratics and boulder fields on till, in patches (moraines are strewn with boulders the ice
///   carried, sorted by nothing);
/// - none on sand, playas, water (lakes, rivers, the sea), alluvial flats or ice.
///
/// They are the bedrock most common about the camera (beneath any sediment, which the scree
/// broke from; found by rays cast down onto the ground in a grid over the area), in its `rock` material style and shape: granite and gneiss rounded by
/// weathering, sandstone, limestone and quartzite blocky along their joints and beds, shale and
/// schist in slabs, basalt in angular columns. They reach as far as they show: 30 times the
/// camera's height out, from 60 to 300 m.
pub fn boulders(o: &Value, landscape: &SceneObject) -> Option<(Value, Value)> {
    use crate::graph::Field;
    use crate::terrain::geology::Rock;
    if o.get("scale").is_some() { return None; }
    let own = matches!(o.get("displacement"), None | Some(Value::Bool(true))) || o["displacement"].as_str() == Some("ground");
    match o.get("boulders") {
        Some(Value::Bool(false)) => return None,
        Some(Value::Bool(true)) => {},
        _ if !own => return None,
        _ => {},
    }
    let camera = SceneFile::parse_vec3_def(&o["camera"], "location", Vector3::new(0., 2., 0.));
    let down = |x: f64, z: f64, from: f64| landscape.geometry.intersects(&Ray { ro: Vector3::new(x, from, z), rd: -Vector3::y() });
    let ground = down(camera.x, camera.z, camera.y + 1e4)?;
    let height = camera.y - ground.point.y;
    if height > DISPLACEMENT_HEIGHT && o.get("boulders").is_none() { return None; }
    let reach = (30. * height.abs()).clamp(60., 300.);
    // The rock most often bare about the camera.
    let fields = landscape.medium.fields()?;
    let mut counts = [0usize; 9];
    for j in 0..12 {
        for i in 0..12 {
            let (x, z) = (camera.x + (i as f64 / 11. - 0.5) * 2. * reach, camera.z + (j as f64 / 11. - 0.5) * 2. * reach);
            if let Some(hit) = down(x, z, camera.y + 1e4)
                && let Some(r) = fields.field(Field::Bedrock, &hit.point) {
                counts[(r.round() as usize).min(8)] += 1;
            }
        }
    }
    let rock = (1..9).max_by_key(|&k| (counts[k], k)).filter(|&k| counts[k] > 0).map_or(Rock::Granite, Rock::from_index);
    let (style, angularity) = match rock {
        Rock::Granite | Rock::Gneiss => ("granite", 0.35),
        Rock::Sandstone => ("sandstone", 0.75),
        Rock::Limestone => ("limestone", 0.7),
        Rock::Quartzite => ("quartzite", 0.8),
        Rock::Shale | Rock::Schist => ("slate", 0.85),
        Rock::Basalt => ("basalt", 0.9),
        Rock::Sediment => ("granite", 0.5),
    };
    let seed = o["seed"].as_u64().unwrap_or(0);
    use serde_json::json;
    let none_on = |field: &str, from: f64, to: f64| json!({"node": "field", "field": field, "from": from, "to": to});
    let density = json!({"node": "multiply", "inputs": [
        {"node": "max", "inputs": [
            // Fallen blocks on scree, thin sediment below steep ground.
            {"node": "multiply", "inputs": [
                {"node": "slope", "from": 18, "to": 30},
                {"node": "slope", "from": 48, "to": 38},
                none_on("sediment", 6., 0.3),
                // In patches: a talus apron isn't all blocks.
                {"node": "fractal", "scale": 30, "smallest": 5, "amplitude": 0.5},
                1.2]},
            // Boulders on till, in patches.
            {"node": "multiply", "inputs": [
                none_on("till", 1., 4.),
                {"node": "fractal", "scale": 60, "smallest": 10, "amplitude": 0.8},
                3.]}]},
        none_on("sand", 2., 0.5),
        none_on("playa", 0.5, 0.1),
        none_on("water", 0.5, 0.1),
        none_on("ice", 5., 1.)]});
    let scatter = json!({
        "type": "scatter", "seed": seed.wrapping_add(17), "surface": "landscape",
        "area": {"min": [camera.x - reach, camera.z - reach], "max": [camera.x + reach, camera.z + reach]},
        "spacing": 3, "clustering": 0.65, "density": density,
        "items": [{"boulder": {"angularity": angularity, "detail": 4}, "variants": 6, "size": [0.15, 1.8],
                   "sink": 0.2, "tilt": 15, "material": BOULDER_MATERIAL}]});
    let material = json!({"type": "rock", "preset": style, "seed": seed});
    say(format!("Landscape: its own boulders of {} within {:.0} m of the camera", style, reach));
    Some((scatter, material))
}

/// The populations and materials of an ecosystem's `"flora"` on the landscape `landscape`
/// (`terrain::flora`): `true`, or `{"strata": ["trees", "shrubs", "ground"], "reach": 300,
/// "far": 3000, "samples": 24}`. The communities found at `samples` x `samples` points as far
/// as `far` metres about the camera (`o`'s `"camera"`) choose the plants: each community's
/// trees by dart throwing out to `reach` and on a grid out to `far`, its shrubs out to half the
/// reach, its ground plants about the camera (`flora::populations`). None without a flora, or
/// where the landscape has no climate (no biomes); no populations where nothing grows.
pub fn flora(o: &Value, landscape: &SceneObject) -> Option<(Vec<Value>, serde_json::Map<String, Value>)> {
    let spec = match o.get("flora") {
        None | Some(Value::Bool(false)) => return None,
        Some(Value::Bool(true)) => serde_json::json!({}),
        Some(v) => v.clone(),
    };
    let strata: Vec<String> = spec["strata"].as_array().map_or(vec!["trees".into(), "shrubs".into(), "ground".into()],
        |a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect());
    let strata: Vec<&str> = strata.iter().map(|s| s.as_str()).collect();
    let reach = number(&spec, "reach", 300.);
    let far = number(&spec, "far", 3000.);
    // Surveyed as far as trees are planted, so the communities out there grow theirs.
    let survey = reach.max(far);
    let n = SceneFile::parse_int(&spec["samples"], 24).max(2);
    let camera = SceneFile::parse_vec3_def(&o["camera"], "location", Vector3::new(0., 2., 0.));
    let fields = landscape.medium.fields()?;
    // Each community's weight at each point (`flora::weight`), for the biome there.
    let graphs: Vec<(&'static crate::terrain::flora::Community, crate::graph::Graph)> = crate::terrain::flora::COMMUNITIES.iter()
        .map(|c| (c, crate::graph::Graph::parse(&crate::terrain::flora::weight(c)).expect("a community's weight"))).collect();
    let mut samples = vec![];
    for j in 0..n {
        for i in 0..n {
            let (x, z) = (camera.x + (i as f64 / (n - 1) as f64 - 0.5) * 2. * survey, camera.z + (j as f64 / (n - 1) as f64 - 0.5) * 2. * survey);
            let down = Ray { ro: Vector3::new(x, camera.y + 1e4, z), rd: -Vector3::y() };
            if let Some(hit) = landscape.geometry.intersects(&down) && let Some(b) = fields.biome(&hit.point) {
                let c = crate::graph::Context::new(hit.point, hit.normal, 0.).with_fields(Some(fields));
                samples.push(graphs.iter().filter(|(x, _)| x.biome == b).map(|(x, g)| (*x, g.eval(&c))).collect::<Vec<_>>());
            }
        }
    }
    if samples.is_empty() { return None; }
    let present = crate::terrain::flora::shares(&samples);
    if present.is_empty() { return Some((vec![], serde_json::Map::new())); }
    let communities: Vec<&'static crate::terrain::flora::Community> = present.iter().map(|(c, _)| *c).collect();
    let (populations, materials) = crate::terrain::flora::populations(&communities, &strata, SceneFile::parse_int(&o["seed"], 0) as u64, reach, far, (camera.x, camera.z));
    say(format!("Flora: {} about the camera; {} populations: {}",
        present.iter().map(|(c, s)| format!("{} ({}) {:.0}%", c.name, c.biome.name(), 100. * s)).collect::<Vec<_>>().join(", "),
        populations.len(),
        populations.iter().map(|p| p["forest"]["species"][0]["species"].as_str().map(String::from)
            .unwrap_or_else(|| format!("{} ground", p["grass"]["species"].as_array().map_or(0, |a| a.len())))).collect::<Vec<_>>().join(", ")));
    Some((populations, materials))
}

/// Write the ground cover's albedo (`Ground::albedo`), seen from straight above, over `half`
/// metres either side of the site, north up, `width` pixels square, display-encoded, to `path`:
/// for checking what the ground cover makes of the simulations without rendering.
fn write_cover_map(ground: &Ground, relief: &Relief, frame: &crate::terrain::scenery::Frame, half: f64, path: &str, width: usize) {
    use rayon::prelude::*;
    let pixels: Vec<[u8; 3]> = (0..width * width).into_par_iter().map(|k| {
        let (i, j) = (k % width, k / width);
        let x = ((i as f64 + 0.5) / width as f64 * 2. - 1.) * half;
        let z = (1. - (j as f64 + 0.5) / width as f64 * 2.) * half;
        let d = frame.dir(x, z);
        let slope = relief.slope(&d);
        let local = 2. * half / width as f64;
        let h = relief.height(&d, &slope, local);
        let normal = (frame.to_scene(&relief.normal(&d, &slope, local), 0.) - frame.centre()).normalize();
        let c = ground.albedo(&frame.to_scene(&d, h), &normal);
        let encode = |v: f64| (v.clamp(0., 1.).powf(1. / 2.2) * 255.) as u8;
        [encode(c.rgb.x), encode(c.rgb.y), encode(c.rgb.z)]
    }).collect();
    let mut img = image::RgbImage::new(width as u32, width as u32);
    for (k, c) in pixels.into_iter().enumerate() { img.put_pixel((k % width) as u32, (k / width) as u32, image::Rgb(c)); }
    img.save(path).unwrap();
}

/// The ground about the camera displaced at render time (`shapes::displaced`), out to
/// `displacement_reach` metres on each side: nested square patches of `displacement_cells`
/// cells a side (512), the finest `displacement_spacing` metres apart (2), each next twice as
/// coarse and twice as wide, leaving a hole for the one inside it, which meets it without
/// cracks (`displaced::Nest`); and the hole they leave in the clipmap's mesh. The outermost's
/// displacement fades out towards its edge over at least three of the rings' spacings there,
/// so the rings' triangles that overlap it (moved onto its surface) meet it undisplaced.
///
/// They stand upright in a `Local` frame on the planet under the camera, put into the scene by
/// transforms; the frame is snapped to whole multiples of the reach, and the patches to the
/// outermost's cells, so that nearby cameras (an animation's frames) share them, and their
/// graphs are evaluated at the scene's points, so the displacement stays put as they move. For
/// a camera with `motion`, they are centred on the middle of the path and reach the same
/// distance past either end.
fn displaced_patches(o: &Value, d: &Value, relief: &Relief, frame: &Frame, view: &Viewpoint, p: &SceneryParams, ground: Arc<Ground>)
    -> (Hole, Vec<Box<dyn Geometry + Send + Sync>>)
{
    use crate::procedural::heightmap::{HeightGrid, HeightSource};
    use crate::shapes::displaced::{DisplacedTerrain, Nest};
    let camera = &o["camera"];
    let start_at = view.location;
    let end_at = SceneFile::parse_vec3_def(&camera["motion"], "location", start_at);
    let middle = (start_at + end_at) / 2.;
    let finest = number(o, "displacement_spacing", 2.).max(0.01);
    let cells = (SceneFile::parse_int(&o["displacement_cells"], 512).max(8) / 4 * 4) as i64;
    let (tx, tz) = frame.tangent(&frame.on_planet(&middle).0);
    let reach = number(o, "displacement_reach", 1000.).max(1.);
    let coarse = |c: f64| (c / reach).round() * reach;
    let local = Local::under(frame, coarse(tx), coarse(tz));
    let (m, e) = (local.to_local(&middle), local.to_local(&end_at));
    let reach = reach + (e.x - m.x).hypot(e.z - m.z);
    // Patches k = 0 (finest) to n - 1: cells finest * 2^k, half-widths cells / 2 of them; a
    // single patch is cut to the reach.
    let half = |k: usize| (cells / 2) as f64 * finest * (1u64 << k) as f64;
    let n = (0..12).find(|&k| half(k) >= reach).unwrap_or(11) + 1;
    let outermost = finest * (1u64 << (n - 1)) as f64;
    let snap = |c: f64| (c / outermost).round() * outermost;
    let (cx, cz) = (snap(m.x), snap(m.z));
    let begun = web_time::Instant::now();
    let clipmap = Clipmap::new(relief, frame, view, p);
    // Diced for the camera as it sees them, in the frame (from the middle of its path, if it
    // moves).
    let mut po = o.clone();
    let json = |v: Vector3<f64>| serde_json::json!([v.x, v.y, v.z]);
    po["camera"]["lookat"] = json(local.to_local(&SceneFile::parse_vec3_def(camera, "lookat", middle)));
    po["camera"]["location"] = json(local.to_local(&middle));
    po["camera"]["up"] = json(local.axes.transpose() * SceneFile::parse_vec3_def(camera, "up", Vector3::y()));
    let mut matrix = crate::na::Matrix4::identity();
    matrix.fixed_view_mut::<3, 3>(0, 0).copy_from(&local.axes);
    matrix.fixed_view_mut::<3, 1>(0, 3).copy_from(&local.origin);
    let placement = crate::na::Affine3::from_matrix_unchecked(matrix);

    /// A patch's heights: the landscape's surface, joining the outer patch's within a few cells
    /// of its edge, so their bases agree where they meet.
    struct Joined<'a> { surface: &'a Surface<'a>, outer: Option<&'a HeightGrid>, min: (f64, f64), max: (f64, f64), band: f64 }
    impl HeightSource for Joined<'_> {
        fn height(&self, x: f64, z: f64) -> f64 {
            let Some(outer) = self.outer else { return self.surface.height(x, z) };
            let edge = (x - self.min.0).min(self.max.0 - x).min(z - self.min.1).min(self.max.1 - z);
            let t = (edge / self.band).clamp(0., 1.);
            let w = t * t * (3. - 2. * t);
            let theirs = outer.smooth(x, z).0;
            if w <= 0. { theirs } else { theirs + (self.surface.height(x, z) - theirs) * w }
        }
    }

    let mut parts: Vec<Box<dyn Geometry + Send + Sync>> = vec![];
    // The patch just made: the terrain, its heights and its corner.
    type Made = (Arc<DisplacedTerrain>, Arc<HeightGrid>, (f64, f64));
    let mut outer: Option<Made> = None;
    let mut hole = None;
    for k in (0..n).rev() {
        let cell = finest * (1u64 << k) as f64;
        let h = if n == 1 { (reach / cell).ceil() * cell } else { half(k) };
        let (min, max) = ((cx - h, cz - h), (cx + h, cz + h));
        let surface = Surface { relief, frame, local: &local, clipmap: &clipmap, cell };
        let joined = Joined { surface: &surface, outer: outer.as_ref().map(|o| &*o.1), min, max, band: 3. * cell };
        let grid = Arc::new(HeightGrid::sample(&joined, min, max, cell));
        let mut displacement = SceneFile::parse_displacement(d, &po);
        // Its graphs read the landscape's fields, which it is given only once built
        // (`with_fields`): the relief sampled to choose levels by parallax would be the
        // fieldless graph's, so its levels are chosen by parallax once it has them. The sun is
        // the scene's, so turned into the patch's frame.
        let parallax = displacement.detail.parallax.take();
        let sun = displacement.detail.light.take().map(|l| local.axes.transpose() * l);
        let falloff = if k == n - 1 {
            // The rings are coarsest at the outermost patch's corners.
            let coarsest = [min, (min.0, max.1), (max.0, min.1), max].iter().map(|&(x, z)| {
                let (tx, tz) = frame.tangent(&frame.on_planet(&local.to_scene(&Vector3::new(x, 0., z))).0);
                clipmap.local(tx, tz).unwrap_or(reach)
            }).fold(cell, f64::max);
            number(o, "displacement_falloff", 0.).max(3. * coarsest)
        } else { 0. };
        displacement.falloff = falloff;
        // The middle half of each but the finest is left to the next one in.
        let inner = (k > 0).then(|| { let q = (grid.nx / 4, 3 * grid.nx / 4); (q.0, q.1, q.0, q.1) });
        let nest = outer.as_ref().map(|(o, _, omin)| Nest {
            outer: o.clone(),
            offset: (((min.0 - omin.0) / cell).round() as i64, ((min.1 - omin.1) / cell).round() as i64),
        });
        let terrain = DisplacedTerrain::of(grid.clone(), displacement, inner, nest)
            .unwrap_or_else(|e| panic!("{}", e))
            .placed(local.origin, local.axes)
            .with_fields(ground.clone());
        let terrain = match parallax {
            Some(tolerance) => terrain.with_parallax(tolerance, sun),
            None => terrain,
        }.tighten();
        let terrain = Arc::new(terrain);
        parts.push(Box::new(crate::shapes::transform::Transform::new(terrain.clone() as Arc<dyn Geometry + Sync + Send>, placement)));
        if k == n - 1 {
            hole = Some(Hole { local: local.clone(), min, max, surface: grid.clone() });
        }
        say(format!("Landscape: displaced to {:.0} m about the camera on a {} x {} grid of {:.2} m{}",
            h, grid.nx, grid.nz, grid.cell, if falloff > 0. { format!(", fading over {:.0} m", falloff) } else { String::new() }));
        outer = Some((terrain, grid, min));
    }
    say(format!("Landscape: {} displaced patches in {:.1?}", n, begun.elapsed()));
    (hole.unwrap(), parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How the rivers of each nested patch of a scene's full-scale landscape meet those of the
    /// patch around it (`Relief::river_seams`). The scene from `RAYS_SCENE` (by default
    /// `demo/scenes/landscape.json`; its world from its `cache`, built if not there), the
    /// surface with detail down to `RAYS_LOCAL` metres (4). Run with
    /// `cargo test --release measure_river_seams -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn measure_river_seams() {
        let path = std::env::var("RAYS_SCENE").unwrap_or_else(|_| "demo/scenes/landscape.json".to_string());
        let local: f64 = std::env::var("RAYS_LOCAL").ok().and_then(|s| s.parse().ok()).unwrap_or(4.);
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let mut o = doc["objects"].as_array().unwrap().iter().find(|o| o["type"] == "landscape").expect("a landscape").clone();
        if o.get("camera").is_none() { o["camera"] = doc["camera"].clone(); }
        let params = full_scale_params(&o).expect("a full-scale landscape");
        let p = scenery_params(&o);
        let description = world_description(&o, &params, false);
        let world = world::build(&description, world_directory(&o), &mut |e| { world::report(e); true }).unwrap_or_else(|e| panic!("{}", e));
        let frame = world.frame.clone();
        let World { planet, climate, globe, patches, close: close_level, .. } = world;
        let finest = finest_spacing(&o, &patches);
        // Each patch's inlets (`Terrain::inflow`): what came in, and where it went.
        for t in &patches {
            let h = crate::terrain::hydraulics::Hydraulics::of(t, &p.hydraulics);
            for i in (0..t.domain.len()).filter(|&i| t.inflow[i] > 0.) {
                let r = t.receiver[i];
                let q = crate::terrain::channel::cell_point(&t.domain, i);
                println!("  inlet of the {:.0} m patch at [{:.0}, {:.0}]: {:.3e} m² in, own drainage {:.3e}, drains to {}{} ({:.3e} m², {:.2} m³/s), bed {:.0} m, its receiver's {:.0} m; sediment in {:.3e} m³/yr, its receiver's {:.3e}",
                    t.domain.area[i].sqrt(), q[0], q[1], t.inflow[i], t.drainage[i], r, if t.domain.boundary[r] { " (edge)" } else { "" },
                    t.drainage[r], h.mean[r], t.bed[i], t.bed[r], t.inflow_sediment[i], t.sediment_flux[r]);
                // Its path into the patch.
                let mut at = r;
                let mut path = String::new();
                for _ in 0..12 {
                    path += &format!(" {:.0}{}", t.bed[at], if t.domain.boundary[at] { "e" } else { "" });
                    if t.receiver[at] == at { path += " (out)"; break; }
                    at = t.receiver[at];
                }
                println!("    beds downstream:{}", path);
            }
            // Its largest outlets at its edge, and where in all its water leaves.
            let mut out: Vec<usize> = (0..t.domain.len()).filter(|&i| t.receiver[i] == i).collect();
            out.sort_by(|&a, &b| h.mean[b].total_cmp(&h.mean[a]));
            let total: f64 = out.iter().map(|&i| h.mean[i]).sum();
            let largest: Vec<String> = out.iter().take(6).map(|&i| { let q = crate::terrain::channel::cell_point(&t.domain, i); format!("[{:.0}, {:.0}] {:.2} ({}, bed {:.0} m)", q[0], q[1], h.mean[i], if t.domain.boundary[i] { "edge" } else if t.sea[i] { "sea" } else { "sink" }, t.bed[i]) }).collect();
            let outlets = t.outlets();
            println!("  the {:.0} m patch: {} inland cells their own receiver, not outlets", t.domain.area[0].sqrt(), (0..t.domain.len()).filter(|&i| t.receiver[i] == i && !outlets[i]).count());
            for &i in out.iter().take(6).filter(|&&i| !t.domain.boundary[i]) {
                let lower: Vec<String> = t.domain.edges(i).iter().map(|l| format!("{:.1}", t.bed[l.to] - t.bed[i])).collect();
                println!("    inland outlet {}: outlet {}, sea {}, inflow {:.2}, drainage {:.3e} m², neighbours' beds less its: {}", i, outlets[i], t.sea[i], t.inflow[i], t.drainage[i], lower.join(" "));
            }
            println!("  the {:.0} m patch's largest outlets (m³/s, of {:.1} leaving; sea level {:.0} m): {}", t.domain.area[0].sqrt(), total, t.sea_level(), largest.join(", "));
        }
        let layers = Arc::new(Layer::of_world(patches, globe, close_level, p.min_river_width, &p.hydraulics));
        let (relief, _) = drawn_relief(&o, &params, &p, layers, &planet, climate, &frame, finest);
        println!("{}, detail to {} m:", path, local);
        // A profile along a line of the scene (`RAYS_PROFILE`: x0,z0,x1,z1): the large-scale
        // surface, the ground before and after rivers' channels are carved, and which patch counts most.
        if let Some(v) = std::env::var("RAYS_PROFILE").ok().map(|s| s.split(',').map(|x| x.parse::<f64>().unwrap()).collect::<Vec<f64>>()) {
            let steps = std::env::var("RAYS_PROFILE_STEPS").ok().and_then(|s| s.parse().ok()).unwrap_or(60);
            for k in 0..=steps {
                let u = k as f64 / steps as f64;
                let (x, z) = (v[0] + (v[2] - v[0]) * u, v[1] + (v[3] - v[1]) * u);
                let (d, _) = frame.on_planet(&Vector3::new(x, 0., z));
                let slope = relief.slope(&d);
                println!("  profile [{:.0}, {:.0}]: playa {:.2}, base {:.1}, uncarved {:.1}, carved {:.1}, river {:?}",
                    x, z, relief.playa(&d), relief.base(&d), relief.uncarved(&d, &slope, local), relief.height(&d, &slope, local),
                    relief.river_at(&d).map(|r| (r.0.half.round(), r.0.discharge.round())));
                let g = relief.uncarved(&d, &slope, local);
                for (w, l) in scenery::shares(&relief.layers, &d) {
                    let Some((q, carve)) = l.carve(&d) else { continue };
                    println!("      {:.0} m layer: share {:.2}, cut {:.1}, water {:?}, level {:?}, channel {:?}", l.spacing, w, g - carve.carved(q, g, local),
                        carve.water_at(q).map(|r| (r.0.half.round(), r.0.discharge.round())),
                        carve.level(q, p.min_river_width).map(|v| (v.0 * 10.).round() / 10.),
                        carve.channel(q).map(|c| ((c.0 * 10.).round() / 10., c.1.round(), c.3.round())));
                    if let Some(n) = l.rivers.as_ref().and_then(|r| r.skeleton.nearest(q)) {
                        println!("        nearest river: {:.0} m from its centre, {:.0} m half wide, bed {:.1} m", n.centre, n.half, n.bed);
                    }
                }
            }
        }
        // The finest layer's courses' stretches of lake, the longest, and whether a lake is drawn
        // at their middle (the ground under the basins' level there).
        if let Some(l) = relief.layers.first() && let Some(r) = &l.rivers && let Some(carve) = r.carve.get() {
            let mut runs = carve.lake_stretches();
            runs.sort_by(|a, b| b.1.total_cmp(&a.1));
            println!("The {:.0} m patch's courses: {} stretches of lake, {:.0} m in all; the longest:", l.spacing, runs.len(), runs.iter().map(|r| r.1).sum::<f64>());
            for (q, length) in runs.iter().take(8) {
                let d = crate::terrain::rivers::patch_dir(&l.domain, *q);
                let h = relief.height(&d, &relief.slope(&d), local);
                let lake = r.basins.get().and_then(|b| b.lake(*q));
                let x = frame.to_scene(&d, h);
                println!("  {:.0} m at scene [{:.0}, {:.0}]: lake level {:?}, ground {:.1} m", length, x.x, x.z, lake.map(|v| (v * 10.).round() / 10.), h);
            }
        }
        // Each patch's lakes, by size and depth.
        for l in relief.layers.iter() {
            let Some(r) = l.rivers.as_ref() else { continue };
            let Some(b) = r.basins.get() else { continue };
            // Each lake's size, with the simulation's own lake levels under it (highest, lowest).
            let mut sizes: Vec<_> = b.sizes().into_iter().enumerate().map(|(i, s)| {
                let levels: Vec<f64> = b.points(i).iter().filter_map(|&q| r.simulated_lake(q)).collect();
                (s.0, s.1, s.2, s.3, levels.iter().copied().fold(f64::MIN, f64::max), levels.iter().copied().fold(f64::MAX, f64::min))
            }).collect();
            if sizes.is_empty() { continue; }
            sizes.sort_by(|a, b| a.0.total_cmp(&b.0));
            let shallow = |d: f64| sizes.iter().filter(|s| s.1 < d).count();
            println!("The {:.0} m patch's lakes: {} ({} below sea level); area median {:.0} m², largest {:.0} m²; deepest under 2 m: {}, under 5 m: {}",
                l.spacing, sizes.len(), sizes.iter().filter(|s| s.3 < 0.).count(), sizes[sizes.len() / 2].0, sizes[sizes.len() - 1].0, shallow(2.), shallow(5.));
            for s in sizes.iter().rev().take(4) {
                let x = frame.to_scene(&crate::terrain::rivers::patch_dir(&l.domain, s.2), 0.);
                println!("  {:.0} m², {:.1} m deep, level {:.1} m (the simulation's {:.1} to {:.1} m), at scene [{:.0}, {:.0}]", s.0, s.1, s.3, s.5, s.4, x.x, x.z);
            }
        }
        for seam in relief.river_seams(local, p.min_river_width) {
            println!("{}", seam);
            // Where the largest jumps are in the scene, to look at them.
            let Some(l) = relief.layers.iter().find(|l| l.spacing == seam.spacings.0) else { continue };
            for (q, inside, ..) in &seam.worst {
                let at = frame.to_scene(&crate::terrain::rivers::patch_dir(&l.domain, *q), *inside);
                println!("    [{:.0}, {:.0}] is at scene [{:.0}, {:.0}, {:.0}]", q[0], q[1], at.x, at.y, at.z);
            }
        }
    }

    #[test]
    fn test_placement_round_trips() {
        let place = Placement { scale: 1000., exaggeration: 2., centre: Vector3::new(1., 2., 3.) };
        for d in [Domain::patch(40., 10., 16, 500., 6.371e6), Domain::sphere(8, 6.371e6)] {
            for (i, dir) in d.dirs.iter().enumerate() {
                let p = place.to_scene(&d, dir, 1234.);
                assert_eq!(place.cell_at(&d, &p), i);
            }
        }
    }

    #[test]
    fn test_patch_is_drawn_with_north_away_from_the_viewer() {
        // A viewer on the +z side looking along -z sees north ahead and east to the right.
        let place = Placement { scale: 1., exaggeration: 1., centre: Vector3::zeros() };
        let d = Domain::patch(0., 0., 4, 100., 6.371e6);
        let (east_cell, north_cell) = (1 * 4 + 3, 3 * 4 + 1);
        assert!(place.to_scene(&d, &d.dirs[east_cell], 0.).x > 0.);
        assert!(place.to_scene(&d, &d.dirs[north_cell], 0.).z < 0.);
    }

    #[test]
    fn test_scene_object() {
        let o: Value = serde_json::from_str(r#"{
            "type": "landscape", "seed": 3, "time": 1000, "step": 500,
            "domain": { "type": "patch", "cells": 16, "spacing": 1000 },
            "scale": 1000,
            "glacier": { "acceleration": 20 }
        }"#).unwrap();
        let p = terrain_params(&o);
        assert_eq!(p.glacier.as_ref().unwrap().acceleration, 20.);
        let obj = create_terrain(&o, &serde_json::Map::new());
        assert_eq!(obj.geometry.primitives(), 16 * 16 * 2);
        // A ray straight down onto the middle hits the terrain.
        let r = Ray { ro: Vector3::new(0.1, 100., 0.1), rd: Vector3::new(0., -1., 0.) };
        let hit = obj.geometry.intersects(&r).expect("no hit");
        assert!(hit.normal.y > 0.);
        let off: Value = serde_json::from_str(r#"{ "glacier": false }"#).unwrap();
        assert!(terrain_params(&off).glacier.is_none());
    }

    /// The scene builder finds a landscape's world by the manifest it names, before building.
    #[test]
    fn test_world_manifest_is_the_one_a_build_writes() {
        let dir = std::env::temp_dir().join(format!("landscape-manifest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let doc = serde_json::json!({
            "camera": { "location": [0, 3000, 0], "lookat": [0, 0, -1000], "up": [0, 1, 0], "angle": 0.8 },
            "objects": [{
                "type": "landscape", "seed": 5, "time": 0, "cache": dir.to_string_lossy(),
                "domain": { "type": "patch", "cells": 16, "spacing": 1000 },
                "planet": { "cells": 8 }, "resolution": 32, "globe": 8
            }]
        });
        let manifests = SceneFile::world_manifests(doc.clone());
        assert_eq!(manifests.len(), 1);
        assert!(!std::path::Path::new(&manifests[0]).exists());
        let _scene = SceneFile::from_value_overridden(doc, &crate::scenefile::Overrides { width: Some(8), height: Some(6), seed: None });
        assert!(std::path::Path::new(&manifests[0]).exists(), "{} not written", manifests[0]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With a camera `"above_ground"`, the scene's world is keyed by where the camera is put,
    /// which a first world finds: that one is named until it can be read, then both are.
    #[test]
    fn test_world_manifests_follow_a_camera_above_the_ground() {
        let dir = std::env::temp_dir().join(format!("landscape-above-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let doc = serde_json::json!({
            "camera": { "location": [0, 3, 0], "lookat": [0, 3, -1000], "up": [0, 1, 0], "angle": 0.8, "above_ground": true },
            "objects": [{
                "type": "landscape", "seed": 5, "time": 0, "cache": dir.to_string_lossy(),
                "domain": { "type": "patch", "cells": 16, "spacing": 1000 },
                "planet": { "cells": 8 }, "resolution": 32, "globe": 8
            }]
        });
        let before = SceneFile::world_manifests(doc.clone());
        assert_eq!(before.len(), 1);
        assert!(!crate::world::readable(std::path::Path::new(&before[0])));
        let _scene = SceneFile::from_value_overridden(doc.clone(), &crate::scenefile::Overrides { width: Some(8), height: Some(6), seed: None });
        let after = SceneFile::world_manifests(doc);
        assert_eq!(after.len(), 2);
        assert_eq!(after[0], before[0]);
        assert_ne!(after[1], after[0]);
        for m in &after {
            assert!(crate::world::readable(std::path::Path::new(m)), "{} isn't a whole world", m);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_full_scale_landscape_lies_on_the_planet() {
        let o: Value = serde_json::from_str(r#"{
            "type": "landscape", "seed": 3, "time": 0,
            "domain": { "type": "patch", "cells": 16, "spacing": 1000 },
            "planet": { "cells": 8 }, "resolution": 32, "globe": 8,
            "camera": { "location": [0, 3000, 0], "lookat": [0, 0, -1000] }
        }"#).unwrap();
        assert_eq!(levels(&o, 2e5), vec![Level { cells: 16, spacing: 1000. }, Level { cells: 16, spacing: 5000. }, Level { cells: 16, spacing: 25000. }]);
        let obj = create_terrain(&o, &serde_json::Map::new());
        // A ray straight down onto the site meets ground within a few km of sea level.
        let r = Ray { ro: Vector3::new(10., 20000., 10.), rd: Vector3::new(0., -1., 0.) };
        let hit = obj.geometry.intersects(&r).expect("no hit");
        assert!(hit.dist > 10000. && hit.dist < 21000., "{}", hit.dist);
        // The ground goes on to the horizon and round the planet.
        let r = Ray { ro: Vector3::new(300000., 20000., 0.), rd: Vector3::new(0., -1., 0.) };
        assert!(obj.geometry.intersects(&r).is_some());
        let r = Ray { ro: Vector3::new(0., -2e7, 0.), rd: Vector3::new(0., 1., 0.) };
        assert!(obj.geometry.intersects(&r).is_some());
    }
}

