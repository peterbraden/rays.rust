//! # A landscape at full scale, over a whole planet
//!
//! The simulation describes a planet, or patches of it, at resolutions of kilometres to
//! hundreds of metres. To see it as a landscape, rather than as a model of one on a table, it is
//! drawn here as the rest of the scene is: in metres, lying on the planet the skysphere and the
//! ocean assume (its centre at (0, -R, 0), so a chosen site is at the scene's origin at sea
//! level, with x east, y up and z south), with true heights, and with what a camera anywhere on
//! or above it needs.
//!
//! ## Nested simulations
//!
//! The heights come from `Layer`s, finest first: patches nested around the place the camera
//! looks at, each a few times finer than the one around it, and the whole planet (a cubed
//! sphere) beneath them all. Each patch fades into the next over its outermost cells, and
//! everything is a function of a point's direction from the planet's centre, so the layers need
//! not share a frame. A patch's simulation is driven at its edge by the one around it: its edge
//! cells rise and fall as that one's surface did there (`Terrain::boundary_rate`), as a regional
//! weather model is driven by a global one.
//!
//! A coarse layer has smoothed away the relief it can't resolve. Where only coarse layers reach,
//! that relief is put back from the planet's own initial topography: its octaves finer than the
//! layer's cells and coarser than the finest patch's (`Relief::base`), so a distant range has
//! the ridges a finer simulation would have started from.
//!
//! ## Detail below the grid
//!
//! Below the finest simulation's resolution, synthetic relief adds what no simulation
//! resolves, in proportion to the local slope: rough on mountainsides, little on valley floors
//! and plains. This is "amplification" of a coarse terrain (as in Guérin et al., "Sparse
//! representation of terrains for procedural modeling", Computer Graphics Forum 35(2), 2016),
//! shaped as water shapes slopes: gullies running straight down the large-scale slope, with
//! narrow beds and broad spurs rounded by creep, each octave running down the sides of the
//! coarser ones' so they branch (`Relief::gullies`, after the "erosion noise" of Clay John and
//! Fewes), and a little plain noise to break their lines. (Isotropic ridged noise, which this
//! replaced, rose in rounded mounds and crests going every way, which read as made.) It is drawn
//! down to whatever spacing the mesh has at that point, and no finer than `RELIEF_FINEST`. Up
//! close, the world adds a simulation five times finer than its finest about the camera
//! (`world::close_level`), so the gullies a few hundred metres apart are eroded, not drawn.
//!
//! ## Adaptive resolution: a clipmap about the camera
//!
//! The mesh is finest under the camera and coarser with distance, so that each triangle covers
//! a few pixels wherever it is seen: a geometry clipmap (Losasso and Hoppe, "Geometry clipmaps:
//! terrain rendering using nested regular grids", SIGGRAPH 2004). Square rings of N x N
//! vertices are centred under the camera, each with twice the spacing of the one within it, the
//! finest spacing set by the camera's height above the ground. Each ring's centre is snapped to
//! its parent's grid, so the edge of a ring lies on its parent's grid lines; there the ring's
//! odd vertices are put on the straight edge between its even ones, so the two meet without
//! cracks, and its noise fades towards its parent's octaves (geomorphing) so their heights
//! agree. Beyond the rings, out of reach of the tangent plane, a cubed-sphere mesh covers the
//! rest of the planet coarsely.
//!
//! With a `"displacement"`, the ground about the camera is instead a heightfield of this
//! surface (`Surface`) displaced at render time (`shapes::displaced`), and the rings leave it
//! out (`Hole`); see docs/displacement.md.
//!
//! ## Ground cover
//!
//! From what the simulations left at each point (glacier ice, alluvium, lava, rivers) and the
//! climate they ran in, by latitude: snow above the snowline (the glaciers' equilibrium line
//! altitude at the final time) on slopes gentle enough to hold it, bare rock on steep slopes
//! and above the alpine meadows, forest below the treeline, grassland and fields on the valley
//! floors. Albedos are those of real surfaces (conifer forest about 0.05, grass 0.1, rock 0.2),
//! so the sun and sky light it as they would the real thing. Snow and glacier ice are
//! `material::snow`'s, worked out from ice's absorption: snow is settled high up and older,
//! coarser and dustier towards the snowline, where it turns to firn; below the snowline a
//! glacier is bare ice, mostly the white, bubble-rich ice of its weathered surface with bluer
//! ice showing through, and streaked with rock debris towards its snout. Rivers and lakes are
//! water, reflecting the sky by Fresnel's equations as the ocean does.

use crate::color::Color;
use crate::geometry::rand;
use crate::intersection::Intersection;
use crate::material::bsdf::LambertianBSDF;
use crate::material::lambertian::Lambertian;
use crate::material::functions::scatter_bsdf;
use crate::material::model::{MaterialModel, ScatteredRay};
use crate::material::snow::{Ice, IceStyle, Snow, SnowStyle};
use crate::material::texture::Medium;
use crate::na::Vector3;
use crate::noise::{PerlinNoise, SeededNoise};
use crate::ocean::PhysicalOcean;
use crate::procedural::nubis_clouds::smoothstep;
use crate::ray::Ray;
use crate::scene::Scene;
use crate::shapes::mesh::{IndexedMesh, SmoothMesh};
use crate::terrain::channel::{point_cell, WaterLines};
use crate::terrain::geology::Rock;
use crate::terrain::domain::{sphere_dir, Domain, Layout};
use crate::terrain::climate::{Biome, Climate};
use crate::terrain::glacier::GlacierParams;
use crate::terrain::map;
use crate::terrain::planet::Planet;
use crate::terrain::simulation::{Terrain, ICE_FREE};
use rayon::prelude::*;
use std::sync::Arc;

/// The scene's frame on the planet: the site at the scene's origin, and the mapping between
/// the planet and the scene.
#[derive(Clone, Debug)]
pub struct Frame {
    pub up: Vector3<f64>,
    pub east: Vector3<f64>,
    pub north: Vector3<f64>,
    pub radius: f64,
    /// Vertical exaggeration (1 for the real thing).
    pub exaggeration: f64,
}

impl Frame {
    /// The frame with the site at (`lat`, `lon`) degrees at the scene's origin.
    pub fn new(lat: f64, lon: f64, radius: f64, exaggeration: f64) -> Frame {
        let (up, east, north) = Domain::frame(lat, lon);
        Frame { up, east, north, radius, exaggeration }
    }

    /// The planet's centre in the scene.
    pub fn centre(&self) -> Vector3<f64> { Vector3::new(0., -self.radius, 0.) }

    /// Direction from the planet's centre of the point x metres east and z north on the site's
    /// tangent plane (gnomonic, as the domain's patches).
    pub fn dir(&self, x: f64, z: f64) -> Vector3<f64> {
        (self.up * self.radius + self.east * x + self.north * z).normalize()
    }

    /// The tangent-plane coordinates (east, north) of direction `d`, which must be on the
    /// site's side of the planet.
    pub fn tangent(&self, d: &Vector3<f64>) -> (f64, f64) {
        Domain::tangent(self.up, self.east, self.north, self.radius, d)
    }

    /// The scene position of direction `d` at height `h` metres.
    pub fn to_scene(&self, d: &Vector3<f64>, h: f64) -> Vector3<f64> {
        let v = d * (self.radius + h * self.exaggeration);
        Vector3::new(v.dot(&self.east), v.dot(&self.up) - self.radius, -v.dot(&self.north))
    }

    /// Direction and height (metres) of scene position `p`.
    pub fn on_planet(&self, p: &Vector3<f64>) -> (Vector3<f64>, f64) {
        let v = self.east * p.x + self.up * (p.y + self.radius) - self.north * p.z;
        let r = v.norm();
        (v / r, (r - self.radius) / self.exaggeration)
    }
}

/// Options for drawing a landscape at full scale.
#[derive(Clone, Debug)]
pub struct SceneryParams {
    /// Vertices along each side of a clipmap ring (rounded to a multiple of 4).
    pub resolution: usize,
    /// The finest mesh spacing, metres.
    pub min_spacing: f64,
    /// Amplitude of the sub-grid relief, in wavelengths per unit slope (a quarter of this).
    pub roughness: f64,
    pub exaggeration: f64,
    /// Snowline and treeline, metres; None to take them from the climate.
    pub snowline: Option<f64>,
    pub treeline: Option<f64>,
    /// Rivers are drawn at least this wide, metres.
    pub min_river_width: f64,
    /// The rivers' hydraulics (the flow they show).
    pub hydraulics: crate::terrain::hydraulics::HydraulicParams,
    /// Cells per face edge of the mesh over the whole planet.
    pub globe: usize,
    /// The wind over the lakes (scene x and z, m/s), which raises their waves.
    pub wind: [f64; 2],
    /// The waves washing the shores: significant height out at sea (m) and period (s), from
    /// the scene's ocean (`ocean::shore_waves`).
    pub sea: Option<(f64, f64)>,
    /// Shade bare rock, scree, sand and gravel with the library's natural materials
    /// (`material::library`), each rock its own; else with plain colours.
    pub ground_materials: bool,
}

impl Default for SceneryParams {
    fn default() -> SceneryParams {
        SceneryParams {
            resolution: 384, min_spacing: 0.5, roughness: 1., exaggeration: 1.,
            snowline: None, treeline: None, min_river_width: 0., hydraulics: Default::default(), globe: 192, ground_materials: true,
            wind: [4., 0.],
            sea: None,
        }
    }
}

/// Cubic Catmull-Rom interpolation between b and c, at t in [0, 1].
fn catmull_rom(a: f64, b: f64, c: f64, d: f64, t: f64) -> f64 {
    b + 0.5 * t * (c - a + t * (2. * a - 5. * b + 4. * c - d + t * (3. * (b - c) + d - a)))
}

/// Surface height (ground plus ice) at each of a domain's cell corners: the mean of the cells
/// meeting there.
pub fn corner_heights(t: &Terrain) -> Vec<f64> {
    corner_values(t, &t.surface())
}

/// A field `v` of `t`'s cells at its domain's corners, each the mean of the cells about it.
pub fn corner_values(t: &Terrain, v: &[f64]) -> Vec<f64> {
    t.domain.corner_cells.iter()
        .map(|cells| cells.iter().map(|&c| v[c]).sum::<f64>() / cells.len() as f64)
        .collect()
}

/// Heights at a domain's corners, as a smooth function of direction.
pub fn sample(domain: &Domain, corners: &[f64], d: &Vector3<f64>) -> f64 {
    match &domain.layout {
        Layout::Patch { up, east, north, n, spacing } => {
            let (x, z) = Domain::tangent(*up, *east, *north, domain.radius, d);
            let n = *n as i64;
            let corner = |i: i64, j: i64| corners[(j.clamp(0, n) * (n + 1) + i.clamp(0, n)) as usize];
            let u = x / spacing + n as f64 / 2.;
            let v = z / spacing + n as f64 / 2.;
            let (i, j) = (u.floor() as i64, v.floor() as i64);
            let (fu, fv) = (u - i as f64, v - j as f64);
            let row = |jj: i64| catmull_rom(corner(i - 1, jj), corner(i, jj), corner(i + 1, jj), corner(i + 2, jj), fu);
            catmull_rom(row(j - 1), row(j), row(j + 1), row(j + 2), fv)
        }
        Layout::Sphere { n } => {
            // Bilinear on the face: corners on a face's edge are shared with the next face and
            // have the same heights, so this is continuous across them.
            let (f, u, v) = Domain::sphere_coords(*n, d);
            let n = *n;
            let corner = |i: usize, j: usize| corners[f * (n + 1) * (n + 1) + j.min(n) * (n + 1) + i.min(n)];
            let (i, j) = ((u.floor() as usize).min(n - 1), (v.floor() as usize).min(n - 1));
            let (fu, fv) = (u - i as f64, v - j as f64);
            let a = corner(i, j) * (1. - fu) + corner(i + 1, j) * fu;
            let b = corner(i, j + 1) * (1. - fu) + corner(i + 1, j + 1) * fu;
            a * (1. - fv) + b * fv
        }
    }
}

/// Which of `t`'s cells are the sea, drawn as sea floor and shore: ground below sea level
/// joined, through ground below it, to the sea of the simulation around it (`around`: its
/// domain and its sea), or for the coarsest, to its own simulation's sea (`Terrain::outlets`).
///
/// A nested patch's simulation starts from its own first topography and keeps as sea every
/// body below sea level that held some sea then (`Terrain::outlets`), so where the coarser
/// simulation around it has since filled the coast in, the patch keeps pockets of "sea" tens
/// of kilometres inland, walled off from the coast: drawn as sea floor and beach, they were
/// sandy patches far from the sea (and an ocean flooded them). Ground below sea level that
/// isn't joined to the sea is ground like any other, its hollows filled as lakes where the
/// drawn ground holds water (`terrain::basins`).
pub fn sea(t: &Terrain, around: Option<(&Domain, &[bool])>) -> Vec<bool> {
    let n = t.domain.len();
    let wet: Vec<bool> = (0..n).map(|i| t.bed[i] < 0.).collect();
    let mut sea: Vec<bool> = match around {
        Some((domain, theirs)) => (0..n).map(|i| wet[i] && theirs[domain.cell_at(&t.domain.dirs[i])]).collect(),
        None => {
            let outlets = t.outlets();
            (0..n).map(|i| wet[i] && outlets[i] && t.sea.get(i).copied().unwrap_or(true)).collect()
        }
    };
    let mut stack: Vec<usize> = (0..n).filter(|&i| sea[i]).collect();
    while let Some(c) = stack.pop() {
        for l in t.domain.edges(c) {
            if wet[l.to] && !sea[l.to] { sea[l.to] = true; stack.push(l.to); }
        }
    }
    sea
}

const ICE: u8 = 0;
const SEA_FLOOR: u8 = 1;
const ALLUVIUM: u8 = 2;
const LAVA: u8 = 3;
const LAND: u8 = 4;
const TILL: u8 = 5;

/// One simulation, as drawn: its surface heights and what covers its ground.
pub struct Layer {
    pub domain: Domain,
    /// Cell spacing, metres (nominal, for the sphere).
    pub spacing: f64,
    corners: Vec<f64>,
    class: Vec<u8>,
    /// Which of its cells are the sea (`sea`).
    sea: Vec<bool>,
    /// Whether its ground's classes are read from the layer around it instead (a close level:
    /// `Layer::of_world`).
    borrowed_class: bool,
    /// The spacing its closed basins (playas, terminal lakes) are resolved at: its own, or a
    /// close level's, the patch around it's (`SimFields::take_basins`).
    basin_spacing: f64,
    water: Option<WaterLines>,
    /// Its rivers as courses, levelled and carved once the relief is known.
    pub rivers: Option<crate::terrain::rivers::Rivers>,
    min_river_width: f64,
    /// Width of the band inside a patch's edge over which it blends into what is around it.
    blend: f64,
    /// What the simulation left, for graphs' `field` nodes.
    fields: crate::terrain::fields::SimFields,
    /// The prevailing wind, a unit vector in the patch's tangent plane at its centre, and the
    /// direction across it there (None for no wind, or a whole planet): the dunes' trend.
    wind: Option<(Vector3<f64>, Vector3<f64>)>,
}

impl Layer {
    /// The layer drawn from `t` alone: its sea is its simulation's (`sea`).
    pub fn new(t: Terrain, min_river_width: f64, hydraulics: &crate::terrain::hydraulics::HydraulicParams) -> Layer {
        Layer::within(t, None, min_river_width, hydraulics)
    }

    /// The layer drawn from `t`, nested in the layer `around` (the next coarser), whose sea
    /// decides where its own is (`sea`).
    pub fn within(t: Terrain, around: Option<&Layer>, min_river_width: f64, hydraulics: &crate::terrain::hydraulics::HydraulicParams) -> Layer {
        let corners = corner_heights(&t);
        let sea = sea(&t, around.map(|l| (&l.domain, &l.sea[..])));
        let water = crate::terrain::hydraulics::Hydraulics::of(&t, hydraulics);
        let fields = crate::terrain::fields::SimFields::with_hydraulics(&t, &water);
        let mut rivers = matches!(t.domain.layout, Layout::Patch { .. }).then(|| crate::terrain::rivers::Rivers::new(&t, &water, &sea));
        let water = map::water_lines(&t, min_river_width);
        let class = (0..t.domain.len()).map(|i| {
            if t.ice[i] >= ICE_FREE { ICE }
            // (Where the sea reaches: ground below its level inland, a depression it doesn't
            // flood, was drawn as sea floor and beach, sandy patches far from the coast.)
            else if sea[i] { SEA_FLOOR }
            else if t.fresh_lava(i) > 1. && t.sediment[i] < map::ALLUVIUM { LAVA }
            else if map::is_till(&t, i) { TILL }
            else if t.sediment[i] > map::ALLUVIUM { ALLUVIUM }
            else { LAND }
        }).collect();
        let (spacing, blend) = match t.domain.layout {
            // The simulation holds a patch's edge at its first topography (moved as its
            // surroundings were), so the cells nearest the edge are the least like a landscape:
            // blend over a tenth of the patch, or at least three cells.
            Layout::Patch { n, spacing, .. } => (spacing, (0.05 * n as f64 * spacing).max(3. * spacing)),
            Layout::Sphere { n } => (std::f64::consts::FRAC_PI_2 * t.domain.radius / n as f64, 0.),
        };
        // Its rivers onto the coarser patch's, towards its edge (`Rivers::follow`).
        if let (Some(r), Some(a), Layout::Patch { n, .. }) = (rivers.as_mut(), around, &t.domain.layout)
            && let Some(ar) = a.rivers.as_ref() {
            use crate::terrain::rivers::{patch_dir, patch_point};
            let half = *n as f64 * spacing / 2.;
            r.follow(ar,
                |p| patch_point(&a.domain, &patch_dir(&t.domain, p)),
                |p| patch_point(&t.domain, &patch_dir(&a.domain, p)),
                |p| 1. - smoothstep(half - blend, half, p[0].abs().max(p[1].abs())),
                1.5 * a.spacing);
        }
        let norm = t.wind.0.hypot(t.wind.1);
        let wind = match &t.domain.layout {
            Layout::Patch { up, east, north, .. } if norm > 0. => {
                let along = (east * t.wind.0 + north * t.wind.1) / norm;
                Some((along, up.cross(&along)))
            }
            _ => None,
        };
        Layer { spacing, corners, class, sea, borrowed_class: false, basin_spacing: spacing, water, rivers, min_river_width, blend, fields, wind, domain: t.domain }
    }

    /// Tangent coordinates of `d` on a patch, if it is on the patch's side of the planet.
    fn tangent(&self, d: &Vector3<f64>) -> Option<(f64, f64)> {
        match &self.domain.layout {
            Layout::Patch { up, east, north, .. } if d.dot(up) > 0.1 => Some(Domain::tangent(*up, *east, *north, self.domain.radius, d)),
            _ => None,
        }
    }

    fn half(&self) -> f64 {
        match self.domain.layout { Layout::Patch { n, spacing, .. } => n as f64 * spacing / 2., Layout::Sphere { .. } => f64::INFINITY }
    }

    pub fn contains(&self, d: &Vector3<f64>) -> bool {
        match self.domain.layout {
            Layout::Sphere { .. } => true,
            Layout::Patch { .. } => self.tangent(d).is_some_and(|(x, z)| x.abs().max(z.abs()) < self.half()),
        }
    }

    /// How much the layer counts at `d`: 1 within, falling to 0 at a patch's edge.
    fn weight(&self, d: &Vector3<f64>) -> f64 {
        match self.domain.layout {
            Layout::Sphere { .. } => 1.,
            Layout::Patch { .. } => match self.tangent(d) {
                Some((x, z)) => 1. - smoothstep(self.half() - self.blend, self.half(), x.abs().max(z.abs())),
                None => 0.,
            },
        }
    }

    /// The simulated surface at `d`, smoothly interpolated between the cells' corners.
    pub fn simulated(&self, d: &Vector3<f64>) -> f64 { sample(&self.domain, &self.corners, d) }

    fn class_at(&self, d: &Vector3<f64>) -> u8 { self.class[self.domain.cell_at(d)] }

    /// The class at `d` from the fields interpolated there (ice, sediment, till), as `new`
    /// classes cells; the sea floor by the cell's own class. (Not fresh lava: `Ground::lava`
    /// draws it, from its age interpolated; by the cells' own class, a close level's lava
    /// cells, grown over long since, stood as squares among the alluvium about them.)
    fn class_smooth(&self, d: &Vector3<f64>) -> u8 {
        let cell = self.class_at(d);
        if cell == SEA_FLOOR { return cell; }
        let at = |f: crate::graph::Field| self.fields.at(&self.domain, f, d, 0.).unwrap_or(0.);
        if at(crate::graph::Field::Ice) >= ICE_FREE { return ICE; }
        let (sediment, till) = (at(crate::graph::Field::Sediment), at(crate::graph::Field::Till));
        if till > map::ALLUVIUM && till >= 0.5 * sediment { TILL }
        else if sediment > map::ALLUVIUM { ALLUVIUM }
        else { LAND }
    }

    /// What is at direction `d` and height `h`: the surface of water (a river drawn on the
    /// ground, or an ox-bow lake), a river's bed under its own surface, or land. `surfaced`
    /// says whether a river of the given half width has a surface of its own at `d` (near
    /// the camera: `rivers::Carve::ribbon`), where the ground under it is never water.
    fn river_at(&self, d: &Vector3<f64>, h: f64, surfaced: impl Fn(f64) -> bool) -> RiverAt {
        let Some((x, z)) = self.tangent(d) else { return RiverAt::Land };
        let (Some(water), q) = (&self.water, [x, z]) else { return RiverAt::Land };
        // (Not across a playa: the rivers that reach a closed basin's floor spread and sink
        // into it, or feed its lake, drawn as brine. Routed on, cell to cell, they were drawn
        // as straight lines across the salt.)
        if self.fields.at(&self.domain, crate::graph::Field::Playa, d, 0.).unwrap_or(0.) > 0.3 { return RiverAt::Land; }
        let wet = |w: bool| if w { RiverAt::Water } else { RiverAt::Land };
        match self.rivers.as_ref().and_then(|r| r.carve.get()) {
            Some(carve) => match carve.level(q, self.min_river_width) {
                Some((level, half, grain)) if h < level - 0.05 || surfaced(half) => if h < level + 0.05 { RiverAt::Bed(grain) } else { RiverAt::Land },
                Some(_) => RiverAt::Water,
                None => match self.rivers.as_ref().and_then(|r| r.basins.get()?.lake(q)) {
                    // Under a lake's surface (`terrain::basins`), its bed.
                    Some(level) if h < level + 0.05 => RiverAt::Bed(0.0005),
                    // In a river's channel above its water, where the mesh draws the channel:
                    // a bare bar, its edge ragged where plants take hold (up to 0.6 m either
                    // way over a few metres, a model choice; the rim is a smooth curve).
                    _ => match carve.channel(q) {
                        // Wet up to where water wicks from the river (`capillary_rise`).
                        Some((level, half, grain, out)) if out < ragged(q) && surfaced(half) =>
                            if h < level + capillary_rise(grain) { RiverAt::Bed(grain) } else { RiverAt::Bar(grain) },
                        _ => wet(water.wet_oxbow(point_cell(&self.domain, q), q)),
                    },
                },
            },
            None => wet(water.wet(point_cell(&self.domain, q), q)),
        }
    }

    /// The layers of a world's `patches` (finest first) and its `globe`; a close level
    /// (`close`, the finest) drawn with the closed basins of the patch around it
    /// (`SimFields::take_basins`), and its ground classes.
    pub fn of_world(patches: Vec<Terrain>, globe: Option<Terrain>, close: bool, min_river_width: f64, hydraulics: &crate::terrain::hydraulics::HydraulicParams) -> Vec<Layer> {
        let n = patches.len();
        // Coarsest first, each finer one's sea joined to the one around it.
        let mut layers: Vec<Layer> = vec![];
        for t in patches.into_iter().chain(globe).rev() {
            let layer = Layer::within(t, layers.last(), min_river_width, hydraulics);
            layers.push(layer);
        }
        layers.reverse();
        if close && n >= 2 {
            let (fine, around) = layers.split_at_mut(1);
            fine[0].fields.take_basins(&fine[0].domain, &around[0].fields, &around[0].domain);
            fine[0].basin_spacing = around[0].spacing;
            // And what covers its ground: its own simulation, with its edges held, leaves more or
            // less sediment than the patch around it does over the same ground, so its classes
            // would stand out as a square of their own. (Read from the patch around it, at that
            // patch's cells, `Ground::cover`.)
            fine[0].borrowed_class = true;
        }
        layers
    }

    /// Whether `d` is by the sea: in a cell of sea floor or beside one.
    fn by_the_sea(&self, d: &Vector3<f64>) -> bool {
        let Some((x, z)) = self.tangent(d) else { return false };
        let i = point_cell(&self.domain, [x, z]);
        self.class[i] == SEA_FLOOR || self.domain.links(i).iter().any(|l| self.class[l.to] == SEA_FLOOR)
    }

    /// The patch point of direction `d`, if it is on the patch's side of the planet.
    pub(crate) fn carve_point(&self, d: &Vector3<f64>) -> Option<crate::terrain::channel::Point> {
        self.tangent(d).map(|(x, z)| [x, z])
    }

    /// The carving of its rivers at direction `d`, if levelled: patch point and carve.
    pub(crate) fn carve(&self, d: &Vector3<f64>) -> Option<(crate::terrain::channel::Point, &crate::terrain::rivers::Carve)> {
        let carve = self.rivers.as_ref()?.carve.get()?;
        let (x, z) = self.tangent(d)?;
        Some(([x, z], carve))
    }
}

/// Dean's scale parameter for a beach of median grain `d50` (mm), m^(1/3): A = 0.21 D^0.48
/// (R. G. Dean, "Equilibrium beach profiles: characteristics and applications", J. Coastal
/// Research 7(1), 1991, after Moore 1982; D in millimetres, which gives the tabulated 0.1 for
/// 0.2 mm sand).
pub fn dean_a(d50: f64) -> f64 { 0.21 * d50.max(0.01).powf(0.48) }

/// The beach's median grain, mm: a medium sand (a model choice, until the coast's sediment is
/// known).
pub const BEACH_SAND: f64 = 0.3;

/// The slope of a sandy beach's face, where the swash runs: set by the sand more than the
/// land (coarser, steeper: Bascom, 1951), about 1 in 12 for a medium sand (a model choice; the
/// simulation's slopes, over hundreds of metres, don't see it).
const FORESHORE: f64 = 0.08;

/// The depth below which waves no longer reshape the sea floor, metres: a typical depth of
/// closure for moderate coasts (6-10 m; a model choice for Hallermeier's, which needs the
/// waves of the year's storms).
pub const CLOSURE_DEPTH: f64 = 8.;

/// Ground at height `h` (metres above sea level) on a slope `steepness`, as the waves shape the
/// shoreface below sea level: Dean's equilibrium profile, the depth A y^(2/3) at distance y
/// from the shore (Dean 1977, 1991), y taken as the drawn depth over the slope (the drawn
/// ground a ramp from the shoreline). It is shallower than a ramp, concave, the waves' energy
/// spent evenly across it; beyond the depth of closure the drawn sea floor returns. Only ever
/// shallower than drawn. (Ground below sea level inland, rare, is taken as sea floor too.)
pub fn shoreface(h: f64, steepness: f64) -> f64 {
    if h >= 0. || h <= -2. * CLOSURE_DEPTH { return h; }
    let drawn = -h;
    let y = drawn / steepness.max(1e-3);
    let dean = dean_a(BEACH_SAND) * y.powf(2. / 3.);
    let shaped = 1. - smoothstep(CLOSURE_DEPTH, 2. * CLOSURE_DEPTH, drawn);
    -(drawn - shaped * (drawn - dean).max(0.))
}

/// How high water wicks up a bed of median grain `grain` (m) above the river beside it, metres:
/// Jurin's height h = 2γ / (ρ g r) for water's surface tension γ = 0.073 N/m, its pores'
/// radius r taken as a fifth of the grain (a common approximation): 15 cm in fine sand,
/// millimetres in gravel. Below it the bed is wet, and dark.
pub fn capillary_rise(grain: f64) -> f64 {
    2. * 0.073 / (1000. * 9.81 * 0.2 * grain.max(1e-5))
}

/// How far a river's bare bar reaches beyond its channel's rim at patch point `q`, metres:
/// smooth noise, up to 0.6 either way at a few metres' scale.
fn ragged(q: crate::terrain::channel::Point) -> f64 {
    static NOISE: std::sync::OnceLock<crate::noise::PerlinNoise> = std::sync::OnceLock::new();
    let n = NOISE.get_or_init(|| crate::noise::PerlinNoise::shuffled(0xba25));
    0.6 * (2. * n.noise(q[0] / 3., q[1] / 3., 0.5) - 1.)
}

/// What the ground is at a point, as far as water goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RiverAt {
    Land,
    /// The surface of water drawn on the ground (a river from afar, a lake).
    Water,
    /// A river's bed, under its own surface; with the median grain, metres.
    Bed(f64),
    /// A river's bed bare beside its water, in its channel below the bankfull level: the bars
    /// floods scour too often for plants to hold; with the median grain, metres.
    Bar(f64),
    /// The sea's swash running up a shore (`Ground::shore`).
    Swash(Swash),
}

/// What the swash leaves at a point of the shore.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Swash {
    /// Sand under a film of water, glassy, reflecting the sky.
    Film,
    /// Foam's lace on the film: along the uprush's leading edge, and streaks behind it.
    Lace,
    /// Wet sand above where this uprush reached.
    Wet,
}

/// How a mountainside is exposed at a point, at the scale of the simulation (`exposure`).
pub(crate) struct Exposure {
    /// How much of the ground is bare rock, 0 to 1.
    pub bare: f64,
    /// The bedrock there, read at the simulated surface's height (so a bed's outcrop traces
    /// cleanly across a slope, not raggedly over each crag).
    pub rock: Rock,
    /// The simulated surface's height, metres, the cosine of its slope, and the way up it (a
    /// unit tangent, zero on the flat).
    pub surface: f64,
    pub cos: f64,
    pub uphill: Vector3<f64>,
}

/// How far beyond a river's edge, metres, the valley floor at its simulation's bed fades back
/// into the drawn surface (`Relief::base`), for a river of half width `half` on a layer of
/// cells `spacing` apart: a cell, but within the distance rivers are looked for
/// (`rivers::CLEAR`, `Skeleton::nearest`). A coarse layer's cell is kilometres, and its floor,
/// cut off where the nearest river was no longer found, stood hundreds of metres below the
/// ground there in a wall along each side of the valley.
fn floor_reach(half: f64, spacing: f64) -> f64 {
    spacing.min(0.9 * crate::terrain::rivers::CLEAR - half).max(0.1 * crate::terrain::rivers::CLEAR)
}

/// The layers that count at `d`, finest first, each with its share of the surface there: as
/// the heights are blended (`Relief::splined`), each its weight times what the finer ones left.
/// The shares add up to one where the globe is among the layers.
pub(crate) fn shares<'a>(layers: &'a [Layer], d: &Vector3<f64>) -> Vec<(f64, &'a Layer)> {
    let mut rest = 1.;
    let mut out = vec![];
    for l in layers {
        let w = l.weight(d) * rest;
        if w > 0. {
            out.push((w, l));
            rest -= w;
        }
        if rest <= 1e-12 { break; }
    }
    out
}

/// The layer whose share of the surface at `d` is the largest (`shares`): what can't be blended
/// between them (whether a point is a river's water, which river is nearest) is that one's, so
/// the drawing hands over from one patch's rivers to the next's half way through the band
/// where their surfaces blend, not at the patch's edge, where the finer one counts for nothing.
pub(crate) fn counting_most<'a>(layers: &'a [Layer], d: &Vector3<f64>) -> Option<&'a Layer> {
    shares(layers, d).into_iter().max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, l)| l)
        .or_else(|| layers.iter().find(|l| l.contains(d)))
}

/// Where rock is bare, from the mountain's own forms at the scale of the finest simulation at
/// `d` (on a planet of `radius`), not from each crag's facets (which scattered rock and grass
/// over every slope at the scale of tens of metres):
///
/// - steep ground, steepness by the bed's hardness: hard beds (quartzite, granite, limestone,
///   sandstone) bare from about 25° up, standing as continuous cliff bands along their outcrop,
///   soft ones (shale, schist) holding soil and grass to about 45°;
/// - ridges and crests, where soil is shed (the simulation's convexity), and not hollows;
/// - well above the `treeline`, where frost shatters rock and little holds a soil;
/// - not where sediment lies metres thick, nor under ice.
///
/// Blended between the layers as their surfaces are (`Layer::weight`): each layer judges its
/// slopes at its own spacing, and a coarser one finds a mountainside gentler, so taking only
/// the finest layer containing `d` made bare rock, and the crags and couloirs drawn on it
/// (`Relief::detail`), stop at a patch's edge, in steps of up to hundreds of metres. The
/// bedrock, which can't be averaged, is the layer's that counts most there.
pub(crate) fn exposure(layers: &[Layer], radius: f64, d: &Vector3<f64>, treeline: Option<f64>) -> Option<Exposure> {
    let mut rest = 1.;
    let mut sum: Option<(Exposure, f64)> = None;
    for l in layers {
        let w = l.weight(d) * rest;
        if w > 0. {
            let Some(e) = layer_exposure(l, radius, d, treeline) else { continue };
            sum = Some(match sum {
                None => (Exposure { bare: w * e.bare, surface: w * e.surface, cos: w * e.cos, uphill: w * e.uphill, rock: e.rock }, w),
                Some((s, most)) => {
                    let rock = if w > most { e.rock } else { s.rock };
                    (Exposure { bare: s.bare + w * e.bare, surface: s.surface + w * e.surface, cos: s.cos + w * e.cos, uphill: s.uphill + w * e.uphill, rock }, most.max(w))
                }
            });
            rest -= w;
        }
        if rest <= 1e-12 { break; }
    }
    let (mut e, _) = sum?;
    // (Weights that fell short of one, where the globe isn't among the layers, are made up.)
    let total = 1. - rest.max(0.);
    if total < 1. && total > 0. { e.bare /= total; e.surface /= total; e.cos /= total; e.uphill /= total; }
    e.uphill = if e.uphill.norm() > 1e-6 { e.uphill.normalize() } else { Vector3::zeros() };
    Some(e)
}

/// `exposure` as layer `l` alone has it.
fn layer_exposure(l: &Layer, radius: f64, d: &Vector3<f64>, treeline: Option<f64>) -> Option<Exposure> {
    if !l.contains(d) { return None; }
    let (t1, t2) = Relief::tangents(d);
    let e = l.spacing;
    let at = |a: f64, b: f64| l.simulated(&(d + (t1 * a + t2 * b) / radius).normalize());
    let (gx, gz) = ((at(e, 0.) - at(-e, 0.)) / (2. * e), (at(0., e) - at(0., -e)) / (2. * e));
    let cos = 1. / (1. + gx * gx + gz * gz).sqrt();
    let up = t1 * gx + t2 * gz;
    let uphill = if up.norm() > 1e-6 { up.normalize() } else { Vector3::zeros() };
    let surface = l.simulated(d);
    let field = |f: crate::graph::Field| l.fields.at(&l.domain, f, d, surface).unwrap_or(0.);
    let (sediment, ice, convex) = (field(crate::graph::Field::Sediment), field(crate::graph::Field::Ice), field(crate::graph::Field::Convexity));
    let rock = l.fields.bedrock(&l.domain, d, surface);
    let hard = (-rock.scores().0).clamp(-1., 1.);
    // (Cosines: 0.92 is 23°, 0.83 is 34°, 0.74 is 42°.)
    let threshold = 0.83 + 0.09 * hard;
    let steep = 1. - smoothstep(threshold - 0.05, threshold + 0.03, cos);
    let ridge = smoothstep(4., 20., convex) * (1. - smoothstep(0.96, 0.995, cos));
    let hollow = smoothstep(4., 20., -convex);
    let alpine = treeline.map_or(0., |t| smoothstep(150., 700., surface - t)) * (1. - smoothstep(0.96, 0.995, cos));
    let soil = smoothstep(1., 6., sediment) * smoothstep(0.6, 0.75, cos);
    let bare = (steep.max(0.6 * ridge).max(alpine) - 0.6 * hollow).clamp(0., 1.) * (1. - soil) * (1. - smoothstep(2., 20., ice));
    Some(Exposure { bare, rock, surface, cos, uphill })
}

/// A number from -1 to 1 for scene point `p`, as if random, but the same for the same point.
fn point_dither(p: &Vector3<f64>) -> f64 {
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    for v in [p.x, p.y, p.z] {
        x = (x ^ v.to_bits()).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x ^= x >> 31;
    }
    x = (x ^ (x >> 29)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 32;
    (x >> 11) as f64 / (1u64 << 53) as f64 * 2. - 1.
}

/// How far biomes' climates are blurred where they meet (`Ground::wandering_climate`): by
/// up to this many degrees of temperature, and this share of the rain (as a logarithm), at
/// the most; of which patchy noise makes this much, and each sample's dither this much.
/// Rain falls over tens of kilometres, so its biomes' ecotones are kilometres wide; with
/// height the air cools 6.5 degrees a kilometre, so those up a slope are a few hundred metres.
const ECOTONE_DEGREES: f64 = 1.5;
const ECOTONE_RAIN: f64 = 0.25;
const ECOTONE_PATCHES: f64 = 0.6;
const ECOTONE_DITHER: f64 = 0.4;

/// Heights of the landscape, from its layers and the planet's own topography.
/// The large-scale surface's slope at a point: its gradient (uphill, metres per metre, in the
/// planet's frame, along the surface) and the steepness, its length up to 1.5.
#[derive(Clone, Copy, Debug)]
pub struct Slope { pub steepness: f64, pub gradient: Vector3<f64> }

pub struct Relief {
    pub layers: Arc<Vec<Layer>>,
    planet: Planet,
    radius: f64,
    /// The finest layer's spacing: the synthetic detail starts below it.
    finest: f64,
    roughness: f64,
    noise: SeededNoise,
    /// The climate and a fixed treeline, if any, for where rock is bare above the trees
    /// (`Relief::rocky`; as the ground cover's, `Ground::treeline`).
    climate: Option<Arc<Climate>>,
    treeline: Option<f64>,
    /// Pit craters cut into the surface (`Relief::with_pits`).
    pits: Vec<Pit>,
}

/// A pit crater: a flat floor `floor` metres above the sea, `radius` metres across its foot
/// from the direction `centre`, walled by a cone rising `wall` metres per metre out from there
/// until it meets the ground. An eruption's lava lake fills one (`object::eruption`).
#[derive(Clone, Copy, Debug)]
pub struct Pit { pub centre: Vector3<f64>, pub radius: f64, pub floor: f64, pub wall: f64 }

impl Pit {
    /// The height `h` at `along` metres from the pit's centre (the chord, which over a pit is
    /// the distance over the planet to well under a millimetre) with the pit cut into it.
    pub fn cut(&self, along: f64, h: f64) -> f64 {
        h.min(self.floor + self.wall * (along - self.radius).max(0.))
    }
}

/// The longest wavelength of synthetic detail is a power of two metres, so the octaves are the
/// same everywhere.
const LONGEST_DETAIL: f64 = 65536.;

/// ... and the shortest, metres: below it the ground's own detail (`terrain::detail`), drawn
/// from its geology, takes over. (Synthetic relief, ridged noise then, down to the displaced patches' centimetre
/// cells raised sharp ridges a metre high a few metres apart on steep faces, which the ground's
/// detail then stood on as fins.)
const RELIEF_FINEST: f64 = 12.;

/// On bare steep rock (`Relief::rocky`): how much deeper the gullies are cut (as couloirs),
/// the crags' height per unit of the detail's amplitude, and the longest crags, metres.
const CRAG_GULLIES: f64 = 3.;
const CRAG_HEIGHT: f64 = 0.25;
const CRAG_LONGEST: f64 = 600.;

/// How far apart each lattice point's gullies run, relative to their octave's wavelength (from
/// the first to the second), and how far off the fall line they may turn, degrees
/// (`Relief::gullies`).
const GULLY_SPACING: (f64, f64) = (0.6, 1.6);
const GULLY_TURN: f64 = 25.;

/// The phase of gullies' waves `wavelength` apart whose sum is `v` (-1 to 1, as
/// `Relief::gullies` gives it), 0 on their ribs to π in their beds, rounded near each over
/// about two of the mesh's spacings `local` (a parabola there, joined to the straight sides
/// with their slope), so the couloirs' V is as sharp as the mesh can carry and no sharper:
/// below about eight spacings a wave, wholly rounded. Smooth in `v` at both ends too, where
/// the phase alone (`acos`) rises from them as a square root.
fn rounded(v: f64, local: f64, wavelength: f64) -> f64 {
    use std::f64::consts::PI;
    let a = v.clamp(-1., 1.).acos();
    let w = (4. * PI * local / wavelength).clamp(1e-9, PI / 2.);
    if a < w {
        a * a / (2. * w) + w / 2.
    } else if a > PI - w {
        PI - ((PI - a) * (PI - a) / (2. * w) + w / 2.)
    } else {
        a
    }
}

/// Lava erupted in the landscape's time from which ground counts as a volcano's young cone
/// (`Relief::constructional`), to where it wholly does, metres; and how much shallower its
/// gullies are there.
const CONSTRUCTED: (f64, f64) = (10., 60.);
const YOUNG_GULLIES: f64 = 0.7;

/// The longest wavelength of bare rock's shading relief (`Ground::rough_rock`), metres, and how
/// much of it tilts the normal.
const ROUGH_ROCK: f64 = 32.;
const ROUGH_ROCK_AMOUNT: f64 = 0.8;

/// The brightest bare rock's albedo, before it is greyed towards this (`Land::scatter`).
const PALEST_ROCK: f64 = 0.22;

/// Scree is fresher stone than the weathered faces it falls from: a little paler.
fn fresh_scree(b: Bare) -> f64 {
    if matches!(b, Bare::Scree | Bare::Rubble) { 1.2 } else { 1. }
}

/// The factor greying rock of albedo `albedo` (`rock` of the surface, 0 to 1) to `PALEST_ROCK`.
fn palest_rock(albedo: Color, rock: f64) -> f64 {
    let lum = albedo.rgb.x * 0.2126 + albedo.rgb.y * 0.7152 + albedo.rgb.z * 0.0722;
    let dim = if lum > PALEST_ROCK { PALEST_ROCK / lum } else { 1. };
    1. + rock * (dim - 1.)
}

/// How rough bare ground is, degrees: the spread of the slopes of its grains, stones and
/// cracks (`bsdf::OrenNayarBSDF`; Oren and Nayar found 20-40 for sand, plaster and soil).
const GROUND_ROUGHNESS: f64 = 30.;

impl Relief {
    /// `finest`: the spacing below which detail is synthetic; layers coarser than it have the
    /// planet's own relief down to it put back.
    pub fn new(layers: Arc<Vec<Layer>>, planet: &Planet, radius: f64, roughness: f64, finest: f64) -> Relief {
        let seed = planet.params.seed;
        let relief = Relief {
            layers, radius, finest, roughness,
            planet: Planet::new(planet.params.clone()),
            noise: SeededNoise::new(seed.wrapping_add(0x5ce7e)),
            climate: None,
            treeline: None,
            pits: vec![],
        };
        // The rivers' levels follow the uncarved ground (`rivers`).
        for l in relief.layers.iter() {
            if let Some(r) = &l.rivers {
                r.level(|q, local| {
                    let d = crate::terrain::rivers::patch_dir(&l.domain, q);
                    relief.uncarved(&d, &relief.slope(&d), local)
                });
            }
        }
        relief
    }

    /// With the `climate` and fixed `treeline` (if any) the ground cover has: where the rock is
    /// bare above the trees, its crags are drawn on gentler slopes.
    pub fn with_climate(mut self, climate: Option<Arc<Climate>>, treeline: Option<f64>) -> Relief {
        self.climate = climate;
        self.treeline = treeline;
        self
    }

    /// With `pits` cut into its surface (`Relief::height`).
    pub fn with_pits(mut self, pits: Vec<Pit>) -> Relief {
        self.pits = pits;
        self
    }

    /// The treeline at `d`, metres, as the ground cover's (`Ground::treeline`); None without a
    /// climate or a fixed one.
    fn treeline(&self, d: &Vector3<f64>) -> Option<f64> {
        self.treeline.or_else(|| self.climate.as_ref().map(|c| c.local(d, 0.).treeline(0.)))
    }

    /// The large-scale height at `d`, before synthetic detail: each layer blending into the
    /// next, coarser layers with the planet's own relief finer than their cells put back.
    pub fn base(&self, d: &Vector3<f64>) -> f64 {
        let h = self.splined(d);
        // Valley floors at the simulation's beds, where its rivers run (`terrain::rivers`):
        // each layer's by its share of the surface, so a patch's rivers' floors fade out
        // towards its edge as its surface does, rather than ending in a wall there.
        let mut pull = 0.;
        for (w, l) in shares(&self.layers, d) {
            let Some(n) = l.rivers.as_ref().zip(l.carve_point(d)).and_then(|(r, q)| r.skeleton.nearest(q)) else { continue };
            pull += w * (1. - smoothstep(n.half, n.half + floor_reach(n.half, l.spacing), n.centre)) * (n.bed - h);
        }
        h + pull
    }

    /// The large-scale height from the layers' splines and the planet's relief.
    fn splined(&self, d: &Vector3<f64>) -> f64 {
        let mut rest = 1.;
        let mut h = 0.;
        // The planet's relief down to twice the finest spacing, found with the first layer to
        // want it (`Planet::elevations`) and kept for the others.
        let mut fine = None;
        for l in self.layers.iter() {
            let w = l.weight(d) * rest;
            if w > 0. {
                let mut v = l.simulated(d);
                if l.spacing > 1.01 * self.finest {
                    // Relief between twice this layer's spacing and twice the finest's: none on
                    // a closed basin's level floor (as the finest has none there).
                    let floor = l.fields.at(&l.domain, crate::graph::Field::Playa, d, 0.).unwrap_or(0.);
                    let (f, coarse) = match fine {
                        Some(f) => (f, self.planet.elevation(d, 2. * l.spacing)),
                        None => {
                            let [f, coarse] = self.planet.elevations(d, [2. * self.finest, 2. * l.spacing]);
                            fine = Some(f);
                            (f, coarse)
                        },
                    };
                    v += (f - coarse) * (1. - smoothstep(0.02, 0.2, floor));
                }
                h += w * v;
                rest -= w;
            }
            if rest <= 1e-12 { return h; }
        }
        h + rest * fine.unwrap_or_else(|| self.planet.elevation(d, 2. * self.finest))
    }

    /// Two directions perpendicular to `d` and each other.
    fn tangents(d: &Vector3<f64>) -> (Vector3<f64>, Vector3<f64>) {
        let a = if d.y.abs() < 0.9 { Vector3::y() } else { Vector3::x() };
        let t1 = d.cross(&a).normalize();
        (t1, d.cross(&t1))
    }

    /// `d` moved `a` metres along `t1` and `b` along `t2` (over the surface).
    fn step(&self, d: &Vector3<f64>, t1: &Vector3<f64>, t2: &Vector3<f64>, a: f64, b: f64) -> Vector3<f64> {
        (d + (t1 * a + t2 * b) / self.radius).normalize()
    }

    /// The slope of the large-scale surface at `d`, over about a cell of the finest layer.
    pub fn slope(&self, d: &Vector3<f64>) -> Slope {
        let (t1, t2) = Relief::tangents(d);
        let e = self.finest;
        let gx = self.base(&self.step(d, &t1, &t2, e, 0.)) - self.base(&self.step(d, &t1, &t2, -e, 0.));
        let gz = self.base(&self.step(d, &t1, &t2, 0., e)) - self.base(&self.step(d, &t1, &t2, 0., -e));
        let gradient = (t1 * gx + t2 * gz) / (2. * e);
        Slope { steepness: gradient.norm().min(1.5), gradient }
    }

    /// Synthetic relief at `d`, for a surface of slope `slope`, drawn down to wavelengths the
    /// mesh's spacing `local` there can carry: gullies down the slope (`gullies`), and a little
    /// noise to break them up.
    pub fn detail(&self, d: &Vector3<f64>, slope: &Slope, local: f64) -> f64 {
        let p = d * self.radius;
        // Rivers clear their floodplains of relief at every scale (`terrain::rivers`): each
        // layer's by its share of the surface.
        let rivers: Vec<(f64, crate::terrain::rivers::Nearest)> = shares(&self.layers, d).into_iter()
            .filter_map(|(w, l)| Some((w, l.rivers.as_ref()?.skeleton.nearest(l.carve_point(d)?)?))).collect();
        let mut sum = 0.;
        // How much of it is bare, steep rock (`rocky`): there the gullies are cut deeper into
        // couloirs between sharp ribs, and the faces between are broken into crags.
        let rocky = self.rocky(d, slope);
        // A volcano's cone built in the landscape's time is a constructional surface, of flows
        // and tephra laid over it, not dissected rock: smooth, its gullies shallow.
        let built = self.constructional(d);
        // The slope as the gullies so far leave it: each octave's run down the sides of the
        // coarser ones, so they branch.
        let mut gradient = slope.gradient;
        let mut wavelength = LONGEST_DETAIL;
        let mut octave = 0.;
        while wavelength >= local.max(RELIEF_FINEST) {
            // The simulation only resolves features several cells across: below about eight
            // cells its slopes are smoothed by its own diffusion.
            let resolved = smoothstep(4. * self.finest, 8. * self.finest, wavelength);
            let carried = 1. - smoothstep(wavelength / 4., wavelength / 2., local);
            let cleared = 1. - rivers.iter().map(|(w, n)| w * (1. - smoothstep(0., (wavelength / 2.).min(crate::terrain::rivers::cleared(n.half)), n.edge))).sum::<f64>();
            let w = (1. - resolved) * carried * cleared;
            if w > 0. {
                let amplitude = w * self.roughness * wavelength;
                let (g, dg, v) = self.gullies(&p, d, &gradient, wavelength, octave);
                // As deep as their slope allows: on a slope s, gullies a wavelength apart are
                // about a tenth of it deep per unit of slope; none on the flat.
                let depth = 0.1 * amplitude * slope.steepness * (1. + CRAG_GULLIES * rocky) * (1. - YOUNG_GULLIES * built);
                // On rock, V-shaped couloirs and knife-edged ribs rather than creep's rounded
                // spurs: straight sides, by the waves' phase (a triangle wave where they are
                // one wave), sharp only at the beds and the ribs. (Raised to a power, the
                // profile stood as a step half way up every side: square flutes.) The beds and
                // ribs rounded over a couple of the mesh's spacings (`rounded`): sharp to the
                // last centimetre, a rib sampled on the ground's fine grid stood as a fin one
                // vertex wide, which the ground's detail, reading its slope, cut into a slot
                // (straight dark seams across bare rock).
                let g = if rocky > 0. { g + rocky * (1. - 2. * rounded(v, local, wavelength) / std::f64::consts::PI - g) } else { g };
                sum += depth * g;
                gradient += dg * depth;
                // Noise everywhere, a little more on slopes, to break the gullies' lines.
                let q = (p + Vector3::new(31.7, 17.3, 5.1) * (octave * wavelength)) / wavelength;
                sum += 0.06 * amplitude * (0.15 + slope.steepness) * self.noise.noise(q * 1.3);
                // Crags: ridged noise, sharp crests and cracks between, on bare rock at the
                // scales of buttresses and towers (tens to hundreds of metres).
                if rocky > 0. && wavelength <= CRAG_LONGEST {
                    let n = self.noise.noise(q * 0.9 + Vector3::new(7.3, 1.1, 4.4));
                    sum += CRAG_HEIGHT * amplitude * rocky * rocky * ((1. - n.abs()).powi(2) - 0.45);
                }
            }
            wavelength /= 2.;
            octave += 1.;
        }
        sum
    }

    /// How much of the ground at `d` is bare rock, 0 to 1 (`exposure`), where crags are drawn.
    /// (Without a climate or a fixed treeline, none counts as alpine.)
    fn rocky(&self, d: &Vector3<f64>, slope: &Slope) -> f64 {
        // (Crags rise from slopes: on a gentle ridge, bare or not, the rock lies in slabs.)
        let steep = smoothstep(0.1, 0.4, slope.steepness);
        if steep <= 0. { return 0.; }
        steep * exposure(&self.layers, self.radius, d, self.treeline(d)).map_or(0., |e| e.bare) * (1. - self.constructional(d))
    }

    /// How much the ground at `d` is a volcano's cone built in the landscape's time, 0 to 1:
    /// by the thickness of the lava and tephra erupted there (`graph::Field::Lava`), blended
    /// between the layers as their surfaces are. A young cone's slopes are its flows' and its
    /// ash's, smooth and barely gullied (Fuji's, Mayon's), not the crags and couloirs frost and
    /// ice cut into old rock above the trees.
    fn constructional(&self, d: &Vector3<f64>) -> f64 {
        let (mut rest, mut lava) = (1., 0.);
        for l in self.layers.iter() {
            let w = l.weight(d) * rest;
            if w > 0. {
                lava += w * l.fields.at(&l.domain, crate::graph::Field::Lava, d, 0.).unwrap_or(0.);
                rest -= w;
            }
            if rest <= 1e-12 { break; }
        }
        smoothstep(CONSTRUCTED.0, CONSTRUCTED.1, lava)
    }

    /// Gullies `wavelength` apart running down a surface of slope `gradient` (uphill, metres per
    /// metre) at `p` (`d` from the planet's centre), from -1 in their beds to 1 on the spurs
    /// between, their gradient (per metre), and the sum of the waves before it was shaped into
    /// that profile, -1 to 1. Erosion's pattern (as in Fewes's "erosion
    /// noise", after Clay John's): waves across the slope from points scattered on a lattice of
    /// the wavelength, each fading with distance, so they run straight down the slope and are
    /// broken where one point's waves give way to another's. The beds are narrow and the spurs
    /// broad and rounded, as creep leaves them.
    fn gullies(&self, p: &Vector3<f64>, d: &Vector3<f64>, gradient: &Vector3<f64>, wavelength: f64, octave: f64) -> (f64, Vector3<f64>, f64) {
        let g = gradient - d * d.dot(gradient);
        let steep = g.norm();
        if steep < 1e-6 { return (0., Vector3::zeros(), 0.); }
        let down = g / steep;
        let across = d.cross(&down);
        let q = p / wavelength;
        // The cells of every lattice point within `REACH` of q (each holds one).
        const REACH: f64 = 1.5;
        let cell = q.map(|x| (x - REACH).floor());
        let (mut v, mut dv, mut total) = (0., Vector3::zeros(), 0.);
        let seed = (octave as u64).wrapping_mul(0x632b_e59b_d9b4_e019) ^ 0x9e37_79b9;
        for i in 0..4 {
            for j in 0..4 {
                for k in 0..4 {
                    let c = cell + Vector3::new(i as f64, j as f64, k as f64);
                    // (None of a cell wholly beyond reach.)
                    let gap = (c - q).zip_map(&(q - c), |a, b| a.max(b - 1.).max(0.));
                    if gap.norm_squared() >= REACH * REACH { continue; }
                    let mut h = seed;
                    for x in [c.x, c.y, c.z] { h = (h ^ (x as i64 as u64)).wrapping_mul(0xbf58_476d_1ce4_e5b9); h ^= h >> 29; }
                    let r = |s: u32| ((h >> s) & 0xffff) as f64 / 65535.;
                    let at = c + Vector3::new(r(0), r(16), r(32));
                    let o = q - at;
                    // A Gaussian falling to nothing at `REACH`, so that no point counts that
                    // isn't among these cells: points come in and out of them as q crosses a
                    // cell's face, and taken from the 3 x 3 x 3 cells about q, a Gaussian's tail
                    // still weighed up to 0.13 there, so the ground stepped, by up to metres,
                    // along the lattice's planes (on rock, where the couloirs' profile sharpens
                    // the sum near its ribs and beds, straight seams crossing in Xs).
                    let weight = (-2. * o.norm_squared()).exp() - (-2. * REACH * REACH).exp();
                    if weight <= 0. { continue; }
                    // Each point's waves at a spacing and a heading of their own (a share of
                    // a wavelength either way, and up to `GULLY_TURN` off the fall line): with
                    // one spacing and heading for all, their sum was one wave at exactly the
                    // wavelength everywhere, straight parallel flutes, corduroy.
                    let h2 = (h ^ (h >> 31)).wrapping_mul(0x94d0_49bb_1331_11eb);
                    let (u, t) = (((h2 >> 16) & 0xffff) as f64 / 65535., ((h2 >> 40) & 0xffff) as f64 / 65535.);
                    let spacing = GULLY_SPACING.0 * (GULLY_SPACING.1 / GULLY_SPACING.0).powf(u);
                    let turn = GULLY_TURN.to_radians() * (2. * t - 1.);
                    let heading = (across * turn.cos() + down * turn.sin()) / spacing;
                    let phase = std::f64::consts::TAU * (o.dot(&heading) + r(48));
                    v += weight * phase.cos();
                    dv -= heading * (weight * phase.sin() * std::f64::consts::TAU / wavelength);
                    total += weight;
                }
            }
        }
        // (Fading to none where no point is near, rather than switching off there.)
        let total = total.max(0.1);
        let (v, dv) = (v / total, dv / total);
        // Narrow beds, broad spurs: a profile rising steeply out of each bed.
        let shaped = 1. - 2. * (1. - (0.5 + 0.5 * v).clamp(0., 1.)).powf(1.5);
        let slope = 1.5 * (1. - (0.5 + 0.5 * v).clamp(0., 1.)).sqrt();
        (shaped, dv * slope, v)
    }

    /// How much of the ground at `d` is a closed basin's floor (`graph::Field::Playa`), 0 to 1,
    /// blended between the layers as their surfaces are.
    pub(crate) fn playa(&self, d: &Vector3<f64>) -> f64 {
        let (mut rest, mut playa) = (1., 0.);
        for l in self.layers.iter() {
            let w = l.weight(d) * rest;
            if w > 0. {
                playa += w * l.fields.at(&l.domain, crate::graph::Field::Playa, d, 0.).unwrap_or(0.);
                rest -= w;
            }
            if rest <= 0. { break; }
        }
        playa.clamp(0., 1.)
    }

    /// The wind-blown sand at `d`, metres, blended between the layers as their surfaces are,
    /// and the wind of the layer that counts most there.
    fn sand(&self, d: &Vector3<f64>) -> (f64, Option<(Vector3<f64>, Vector3<f64>)>) {
        let (mut rest, mut sand, mut wind, mut most) = (1., 0., None, 0.);
        for l in self.layers.iter() {
            let w = l.weight(d) * rest;
            if w > 0. {
                sand += w * l.fields.at(&l.domain, crate::graph::Field::Sand, d, 0.).unwrap_or(0.);
                if w > most { most = w; wind = l.wind; }
                rest -= w;
            }
            if rest <= 1e-12 { break; }
        }
        (sand, wind)
    }

    /// Dunes on the wind-blown sand at `d` (`terrain::aeolian`), metres, drawn where the mesh's
    /// spacing `local` can carry them. Ridges across the prevailing wind, `DUNE_SPACING` apart:
    /// a long windward slope rising to the crest, then the slip face down the lee at the
    /// angle of repose's steepness over a short run; their height grows with the sand's depth,
    /// up to a twelfth of their spacing (transverse dunes are 10-15 times as far apart as they
    /// are high: Lancaster, "Geomorphology of Desert Dunes", 1995). Their crests wander, and
    /// where the sand is thin they break into separate crescents, barchans, the more so the
    /// thinner it is.
    pub fn dunes(&self, d: &Vector3<f64>, local: f64) -> f64 {
        let (sand, wind) = self.sand(d);
        self.dunes_on(d, local, sand, wind)
    }

    fn dunes_on(&self, d: &Vector3<f64>, local: f64, sand: f64, wind: Option<(Vector3<f64>, Vector3<f64>)>) -> f64 {
        const DUNE_SPACING: f64 = 400.;
        let carried = 1. - smoothstep(DUNE_SPACING / 6., DUNE_SPACING / 3., local);
        if carried <= 0. { return 0.; }
        let Some((downwind, side)) = wind else { return 0. };
        // Dunes fade in with the sand, so the ground doesn't step where it begins.
        let fade = smoothstep(0.2, 1.5, sand);
        if fade <= 0. { return 0.; }
        // Distances along and across the wind, in the patch's own frame.
        let p = d * self.radius;
        let (along, across) = (p.dot(&downwind), p.dot(&side));
        // Noise along the crests, changing only slowly along the wind, so that each dune keeps
        // its shape from its windward foot to its slip face.
        let crests = |scale: f64, stretch: f64, o: f64| self.noise.noise(Vector3::new(across / (scale * DUNE_SPACING), along / (stretch * scale * DUNE_SPACING), o));
        // Wandering crests.
        let phase = along / DUNE_SPACING + 0.5 * crests(2.5, 3., 8.1) + 0.2 * crests(0.8, 2., 4.6);
        let s = phase.rem_euclid(1.);
        const SLIP: f64 = 0.15;
        let profile = if s < 1. - SLIP { s / (1. - SLIP) } else { (1. - s) / SLIP } - 0.5;
        // The sand gathers into dunes standing on the ground between them, rather than
        // spreading as a thin sheet: they are 8 m high on thin sand, higher where there is
        // more, up to a twelfth of their spacing, and cover as much of the ground as the
        // sand's volume allows (a dune's profile holds half its height on average), the rest
        // bare between barchans.
        let height = (8. + 0.5 * sand).min(DUNE_SPACING / 12.);
        let cover = (sand / (0.5 * height)).min(1.);
        // Where along the crests the dunes stand: as much of them as `cover`.
        let threshold = 0.6 - 1.2 * cover;
        let present = if cover >= 1. { 1. } else { smoothstep(threshold - 0.1, threshold + 0.1, crests(1., 1.5, 1.9)) };
        // The sand the dunes take is taken from the surface beneath them, which already
        // stands on all of it.
        carried * fade * (present * height * (profile + 0.5) - sand.min(0.5 * height * cover))
    }

    /// The surface's height at `d` with detail down to spacing `local`, given its large-scale
    /// slope there.
    pub fn height(&self, d: &Vector3<f64>, slope: &Slope, local: f64) -> f64 {
        let g = self.uncarved(d, slope, local);
        let g = shoreface(g, slope.steepness);
        // Each layer's channels by its share of the surface, as their floors (`base`).
        let cut: f64 = shares(&self.layers, d).into_iter()
            .filter_map(|(w, l)| l.carve(d).map(|(q, carve)| w * (g - carve.carved(q, g, local)))).sum();
        let g = g - cut;
        self.pits.iter().fold(g, |g, pit| pit.cut(self.radius * (d - pit.centre).norm(), g))
    }

    /// The river at direction `d`, if `d` is on a river's surface: the flow there, and its
    /// direction (a unit vector in the planet's frame).
    pub fn river_at(&self, d: &Vector3<f64>) -> Option<(crate::terrain::rivers::Node, Vector3<f64>, [f64; 2])> {
        let l = counting_most(&self.layers, d)?;
        let (q, carve) = l.carve(d)?;
        let (node, along, station) = carve.water_at(q)?;
        match &l.domain.layout {
            Layout::Patch { east, north, .. } => Some((node, east * along[0] + north * along[1], station)),
            Layout::Sphere { .. } => None,
        }
    }

    /// The height before rivers cut their channels.
    pub fn uncarved(&self, d: &Vector3<f64>, slope: &Slope, local: f64) -> f64 {
        let (sand, wind) = self.sand(d);
        // Drifting sand buries the ground's small relief, and a closed basin's floor is level:
        // the water spreads and dries over it, the sediment settling flat (no gullies, which
        // its own cells are too coarse for the simulation to have filled).
        let floor = 1. - smoothstep(0.02, 0.2, self.playa(d));
        let buried = (1. - 0.8 * smoothstep(0.5, 4., sand)) * floor;
        // (Nor do dunes cross it: its damp crust holds the sand, which heaps at its margins.)
        self.base(d) + buried * self.detail(d, slope, local) + floor * self.dunes_on(d, local, sand, wind)
    }

    /// The surface's normal at `d` (outwards, in planet coordinates), by finite differences
    /// over the mesh's spacing.
    pub fn normal(&self, d: &Vector3<f64>, slope: &Slope, local: f64) -> Vector3<f64> {
        let (t1, t2) = Relief::tangents(d);
        let e = local / 2.;
        let h = |a: f64, b: f64| self.height(&self.step(d, &t1, &t2, a, b), slope, local);
        let gx = (h(e, 0.) - h(-e, 0.)) / (2. * e);
        let gz = (h(0., e) - h(0., -e)) / (2. * e);
        (d - t1 * gx - t2 * gz).normalize()
    }
}

/// The camera, as the mesh needs it.
#[derive(Clone, Debug)]
pub struct Viewpoint {
    /// Where the camera is, in the scene.
    pub location: Vector3<f64>,
}

/// One mesh vertex, before the planet frame is applied: its direction, and the mesh's spacing
/// there.
struct Vertex { d: Vector3<f64>, local: f64 }

/// The layout of the clipmap's rings: square rings of `2 half + 1` vertices a side, each centred
/// on twice its spacing's grid near the camera's foot (`cx`, `cz` on the tangent plane), the
/// first `s0` apart, out to `reach`.
pub struct Clipmap {
    half: i64,
    s0: f64,
    reach: f64,
    cx: f64,
    cz: f64,
}

impl Clipmap {
    pub fn new(relief: &Relief, frame: &Frame, view: &Viewpoint, p: &SceneryParams) -> Clipmap {
        let n = (p.resolution / 4).max(4) * 4;
        let half = (n / 2) as i64;
        let (foot, cam_h) = frame.on_planet(&view.location);
        let ground = relief.base(&foot);
        let above = (cam_h - ground.max(0.)).max(1.);
        // The nearest ground is about the camera's height away: there a ring's spacing is its
        // half-width over N / 4.
        let s0 = (above * 4. / n as f64).max(p.min_spacing);
        // Out to the horizon, and the mountains beyond it, or a quarter of the way round.
        let reach = ((2. * relief.radius * (cam_h.max(0.) + 9000.)).sqrt() + (2. * relief.radius * 9000f64).sqrt())
            .min(0.3 * relief.radius);
        // From far off, the globe's mesh is fine enough: the rings stay within reach.
        let s0 = s0.min(reach / half as f64);
        let (cx, cz) = frame.tangent(&foot);
        Clipmap { half, s0, reach, cx, cz }
    }

    /// Ring `level`'s centre, in units of s0: snapped to twice its spacing, so it lies on its
    /// parent's grid.
    fn centre(&self, level: u32) -> (i64, i64) {
        let step = 1i64 << level;
        let snap = |c: f64| ((c / self.s0 / (2 * step) as f64).round() as i64) * 2 * step;
        (snap(self.cx), snap(self.cz))
    }

    /// The spacing the relief is drawn to at tangent-plane point (`x`, `z`) by the ring it lies
    /// in: its own spacing, tending to its parent's towards its edge (see `mesh`); None beyond
    /// the rings.
    pub fn local(&self, x: f64, z: f64) -> Option<f64> {
        let (gx, gz) = (x / self.s0, z / self.s0);
        for level in 0..=30 {
            let step = 1i64 << level;
            let (kx, kz) = self.centre(level);
            let w = (self.half * step) as f64;
            let r = (gx - kx as f64).abs().max((gz - kz as f64).abs()) / w;
            if r <= 1. {
                return Some(self.s0 * step as f64 * (1. + smoothstep(0.75, 1., r)));
            }
            if w * self.s0 >= self.reach { break; }
        }
        None
    }
}

/// A frame on the planet's tangent plane at a point of the ground, in the scene: x east, y up
/// and z south there, as the scene's own axes are at its origin, so that a heightfield in it
/// stands upright however far from the origin it is.
#[derive(Clone, Debug)]
pub struct Local {
    /// Where sea level is under the point, and the frame's axes (columns), in the scene.
    pub origin: Vector3<f64>,
    pub axes: crate::na::Matrix3<f64>,
}

impl Local {
    /// The frame under tangent-plane point (`x`, `z`) of `frame`.
    pub fn under(frame: &Frame, x: f64, z: f64) -> Local {
        let d = frame.dir(x, z);
        let (lat, lon) = Domain::lat_lon(&d);
        let (up, east, north) = Domain::frame(lat, lon);
        // Planet directions into the scene: as Frame::to_scene, without the translation.
        let scene = |v: Vector3<f64>| Vector3::new(v.dot(&frame.east), v.dot(&frame.up), -v.dot(&frame.north));
        Local {
            origin: frame.to_scene(&d, 0.),
            axes: crate::na::Matrix3::from_columns(&[scene(east), scene(up), -scene(north)]),
        }
    }

    pub fn to_scene(&self, p: &Vector3<f64>) -> Vector3<f64> { self.origin + self.axes * p }

    pub fn to_local(&self, p: &Vector3<f64>) -> Vector3<f64> { self.axes.transpose() * (p - self.origin) }
}

/// A part of the ground drawn by something else (a displaced patch about the camera): a square
/// in a `Local` frame's x and z, and the surface it has there, which the mesh's vertices inside
/// it are moved onto, so the mesh's triangles that overlap its edge follow it.
pub struct Hole {
    pub local: Local,
    pub min: (f64, f64),
    pub max: (f64, f64),
    pub surface: Arc<crate::procedural::heightmap::HeightGrid>,
}

impl Hole {
    /// Whether scene point `p` is over the square.
    fn inside(&self, p: &Vector3<f64>) -> bool {
        let q = self.local.to_local(p);
        q.x > self.min.0 && q.x < self.max.0 && q.z > self.min.1 && q.z < self.max.1
    }
}

/// The landscape's surface as a heightfield over a `Local` frame's x and z: the relief drawn
/// to the spacing of the clipmap ring each point lies in, or `cell` where that is finer, so
/// that where it meets the rings it agrees with them.
pub struct Surface<'a> {
    pub relief: &'a Relief,
    pub frame: &'a Frame,
    pub local: &'a Local,
    pub clipmap: &'a Clipmap,
    pub cell: f64,
}

impl crate::procedural::heightmap::HeightSource for Surface<'_> {
    fn height(&self, x: f64, z: f64) -> f64 {
        let at = |y: f64| self.frame.on_planet(&self.local.to_scene(&Vector3::new(x, y, z)));
        let (d, _) = at(0.);
        let (tx, tz) = self.frame.tangent(&d);
        let spacing = self.clipmap.local(tx, tz).unwrap_or(self.cell).max(self.cell);
        let slope = self.relief.slope(&d);
        // The point above (x, z) at the surface's height: moving up the column barely turns
        // the direction from the planet's centre, so this settles in a few steps.
        let mut y = 0.;
        for _ in 0..4 {
            let (d, h) = at(y);
            y += (self.relief.height(&d, &slope, spacing) - h) * self.frame.exaggeration;
        }
        y
    }
}

/// The landscape's mesh: clipmap rings about the camera, and a coarse globe beyond them,
/// leaving out the triangles wholly inside `patch`.
pub fn mesh(relief: &Relief, frame: &Frame, view: &Viewpoint, p: &SceneryParams, patch: Option<&Hole>) -> SmoothMesh {
    let clipmap = Clipmap::new(relief, frame, view, p);
    let Clipmap { half, s0, reach, .. } = clipmap;
    let mut vertices: Vec<Vertex> = vec![];
    let mut triangles: Vec<[usize; 3]> = vec![];
    // Odd vertices on each ring's outer edge, to put on the straight edge between their
    // neighbours: (vertex, neighbour, neighbour).
    let mut seams: Vec<(usize, usize, usize)> = vec![];
    // Each ring's centre and extent, in units of s0.
    let mut hole: Option<(i64, i64, i64)> = None;
    let mut level = 0;
    let outer;
    loop {
        let step = 1i64 << level;
        let s = s0 * step as f64;
        let (kx, kz) = clipmap.centre(level);
        let w = half * step;
        let base = vertices.len();
        let width = 2 * half as usize + 1;
        for j in 0..width as i64 {
            for i in 0..width as i64 {
                let (gx, gz) = (kx + (i - half) * step, kz + (j - half) * step);
                // Geomorphing: towards the edge, the spacing the noise is drawn to tends to the
                // parent's, so heights agree where the rings meet.
                let r = ((gx - kx).abs().max((gz - kz).abs())) as f64 / w as f64;
                let local = s * (1. + smoothstep(0.75, 1., r));
                vertices.push(Vertex { d: frame.dir(gx as f64 * s0, gz as f64 * s0), local });
            }
        }
        let v = |i: usize, j: usize| base + j * width + i;
        for j in 0..width - 1 {
            for i in 0..width - 1 {
                let (gx, gz) = (kx + (i as i64 - half) * step, kz + (j as i64 - half) * step);
                if let Some((hx, hz, hw)) = hole {
                    let inside = |g: i64, c: i64| g >= c - hw && g + step <= c + hw;
                    if inside(gx, hx) && inside(gz, hz) { continue; }
                }
                triangles.push([v(i, j), v(i + 1, j), v(i + 1, j + 1)]);
                triangles.push([v(i, j), v(i + 1, j + 1), v(i, j + 1)]);
            }
        }
        for k in (1..width - 1).step_by(2) {
            let last = width - 1;
            seams.push((v(k, 0), v(k - 1, 0), v(k + 1, 0)));
            seams.push((v(k, last), v(k - 1, last), v(k + 1, last)));
            seams.push((v(0, k), v(0, k - 1), v(0, k + 1)));
            seams.push((v(last, k), v(last, k - 1), v(last, k + 1)));
        }
        hole = Some((kx, kz, w));
        if w as f64 * s0 >= reach || level >= 30 {
            outer = (kx as f64 * s0, kz as f64 * s0, w as f64 * s0);
            break;
        }
        level += 1;
    }
    // The rest of the planet: a cubed sphere, leaving out the cells the rings cover.
    let g = p.globe.max(2);
    let in_rings = |d: &Vector3<f64>| d.dot(&frame.up) > 0.2 && {
        let (x, z) = frame.tangent(d);
        (x - outer.0).abs() <= outer.2 && (z - outer.1).abs() <= outer.2
    };
    let spacing = std::f64::consts::FRAC_PI_2 * relief.radius / g as f64;
    for f in 0..6 {
        let base = vertices.len();
        let coord = |i: usize| -1. + 2. * i as f64 / g as f64;
        for j in 0..=g {
            for i in 0..=g {
                vertices.push(Vertex { d: sphere_dir(f, coord(i), coord(j)), local: spacing });
            }
        }
        let v = |i: usize, j: usize| base + j * (g + 1) + i;
        for j in 0..g {
            for i in 0..g {
                let quad = [v(i, j), v(i + 1, j), v(i + 1, j + 1), v(i, j + 1)];
                if quad.iter().all(|&k| in_rings(&vertices[k].d)) { continue; }
                // The face's axes are u x v = outwards, so this is anticlockwise from outside.
                triangles.push([quad[0], quad[1], quad[2]]);
                triangles.push([quad[0], quad[2], quad[3]]);
            }
        }
    }
    // Heights and normals.
    let shaped: Vec<(Vector3<f64>, Vector3<f64>)> = vertices.par_iter().map(|v| {
        let slope = relief.slope(&v.d);
        let h = relief.height(&v.d, &slope, v.local);
        let n = relief.normal(&v.d, &slope, v.local);
        // Rotated into the scene: to_scene is a rotation about the planet's centre.
        let normal_scene = frame.to_scene(&n, 0.) - frame.centre();
        (frame.to_scene(&v.d, h), normal_scene.normalize())
    }).collect();
    let mut positions: Vec<Vector3<f64>> = shaped.iter().map(|x| x.0).collect();
    let mut normals: Vec<Vector3<f64>> = shaped.iter().map(|x| x.1).collect();
    for (k, a, b) in seams {
        positions[k] = (positions[a] + positions[b]) / 2.;
        normals[k] = (normals[a] + normals[b]).normalize();
    }
    if let Some(patch) = patch {
        // Within the patch, onto its surface (straight up its frame, as it is a heightfield).
        for (p, n) in positions.iter_mut().zip(normals.iter_mut()) {
            if patch.inside(p) {
                let mut q = patch.local.to_local(p);
                let (y, hx, hz) = patch.surface.smooth(q.x, q.z);
                q.y = y;
                *p = patch.local.to_scene(&q);
                *n = patch.local.axes * Vector3::new(-hx, 1., -hz).normalize();
            }
        }
        triangles.retain(|t| !t.iter().all(|&k| patch.inside(&positions[k])));
    }
    SmoothMesh::from_indexed(&[IndexedMesh { positions, normals, triangles, texcoords: vec![] }])
}

/// What covers the ground, where.
pub struct Ground {
    frame: Frame,
    layers: Arc<Vec<Layer>>,
    /// A fixed snowline and treeline, metres; else from the climate.
    snowline: Option<f64>,
    treeline: Option<f64>,
    /// The climate model; without one, the glaciers' snowline by latitude, at `time`.
    climate: Option<Arc<Climate>>,
    glaciers: GlacierParams,
    time: f64,
    noise: PerlinNoise,
    /// Snow, high on the mountains and near the snowline; a glacier's white surface ice and
    /// the bluer ice beneath.
    snow: [Snow; 2],
    ice: [Ice; 2],
    /// The mesh's spacing about the camera, once known: where rivers have surfaces of their
    /// own.
    pub clipmap: std::sync::OnceLock<Clipmap>,
    /// The library's materials for each kind of bare ground (`Bare::index`), if used.
    materials: Vec<Option<Box<dyn MaterialModel + Sync + Send>>>,
    /// The waves washing the shores (`SceneryParams::sea`).
    sea: Option<(f64, f64)>,
    /// The crowns of the trees ecosystems planted on it: forest floor under them.
    canopy: crate::terrain::canopy::Slot,
    /// Where the flora's communities grow, for the woods beyond those trees.
    regions: crate::terrain::flora::Regions,
}

/// What lies bare on the ground at a point, under any snow or ice: plants and soil (the
/// cover's colour), or bare rock of a kind, or loose stones, sand or gravel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Bare {
    Plain, Scree, Sand, Gravel,
    /// A dry river bed's packed, rounded pebbles.
    Pebbles,
    /// Beach shingle: small flat stones and grit.
    Shingle,
    /// Till's unsorted angular rubble, soil in its gaps.
    Rubble,
    /// Bare soil: the tropics' red laterite, and brown earth with stones elsewhere.
    Laterite, Dirt,
    /// Sandstone weathered in a desert to an ochre crust with dark varnish.
    Crust,
    /// Sandstone's cliffs, thin-bedded.
    Bedded,
    /// Foliated schist and gneiss in faces.
    Foliated,
    /// Rock in humid, wooded country: slabs grown over with moss and lichen, and dark rock
    /// speckled with lichen.
    Mossy, Lichened,
    /// Forest floor under trees (`terrain::canopy`): humus, fallen leaves and needles, moss.
    Floor,
    /// Woods seen from afar, beyond the trees planted about the camera: a canopy of crowns,
    /// broadleaved and conifers (`flora::Regions::woods`).
    Woods, Conifers,
    /// Lava flowed in the landscape's time (`lava_material`): fresh pāhoehoe, black with a
    /// glassy skin, in lobes with ropy folds; fresh ʻaʻā, rubble of clinker, rusty where it
    /// oxidised; and old lava of either, its skin weathered off, browner, spotted with lichen.
    Pahoehoe, Aa, OldLava,
    /// A desert's open ground between its plants: a hot desert's stones packed in an ochre
    /// crust of fine soil, and a cold desert's dry gravelly soil, pale lime crust showing.
    Pavement, Caliche,
    Rock(Rock),
}

impl Bare {
    /// The kinds that aren't a rock of their own, in the order of their indices.
    const LOOSE: [Bare; 22] = [
        Bare::Plain, Bare::Scree, Bare::Sand, Bare::Gravel, Bare::Pebbles, Bare::Shingle, Bare::Rubble,
        Bare::Laterite, Bare::Dirt, Bare::Crust, Bare::Bedded, Bare::Foliated, Bare::Mossy, Bare::Lichened,
        Bare::Floor, Bare::Woods, Bare::Conifers, Bare::Pahoehoe, Bare::Aa, Bare::OldLava, Bare::Pavement, Bare::Caliche,
    ];
    const COUNT: usize = Bare::LOOSE.len() + 9;

    fn index(self) -> usize {
        match self {
            Bare::Rock(r) => Bare::LOOSE.len() + r.index(),
            s => Bare::LOOSE.iter().position(|&l| l == s).expect("a loose kind"),
        }
    }

    fn from_index(k: usize) -> Bare {
        if k < Bare::LOOSE.len() { Bare::LOOSE[k] } else { Bare::Rock(Rock::from_index(k - Bare::LOOSE.len())) }
    }

    /// How much it is bare rock, weathered at the scales a mountainside shows from afar
    /// (`Ground::weathering`): rock in full, loose rock half.
    fn rocky(self) -> f64 {
        match self {
            Bare::Rock(_) | Bare::Bedded | Bare::Foliated | Bare::Lichened | Bare::Crust => 1.,
            Bare::Scree | Bare::Rubble => 0.5,
            _ => 0.,
        }
    }

    /// How much of its library material's hue gives way to the cover's (`rock_hue`): rock's
    /// mostly its lithology's (`ROCK_HUE`), and loose stony ground's and soil's half the
    /// biome's, as the presets are each a scan's own colour. Not moss, woods or lava, whose
    /// colours are their own.
    fn hue(self) -> f64 {
        match self {
            Bare::Sand | Bare::Gravel | Bare::Pebbles | Bare::Shingle | Bare::Laterite | Bare::Dirt
                | Bare::Pavement | Bare::Caliche => LOOSE_HUE,
            s => ROCK_HUE * s.rocky(),
        }
    }

    /// The library's material for it: rocks by their lithology (slate for shale), the rest by
    /// what they are, many of them presets fitted to photographs (`scripts/fit-material.py`).
    fn library(self) -> Option<&'static str> {
        Some(match self {
            Bare::Plain => return None,
            Bare::Scree => "scree",
            Bare::Sand => "dune_sand",
            Bare::Gravel => "river_gravel",
            Bare::Pebbles => "pebble_bed",
            Bare::Shingle => "shingle",
            Bare::Rubble => "angular_rubble",
            Bare::Laterite => "laterite",
            Bare::Dirt => "trail_dirt",
            Bare::Crust => "ochre_crust",
            Bare::Bedded => "bedded_sandstone",
            Bare::Foliated => "foliated_rock",
            Bare::Mossy => "mossy_slab",
            Bare::Lichened => "lichened_ironstone",
            Bare::Pavement => "desert_pavement",
            Bare::Caliche => "caliche_ground",
            Bare::Floor | Bare::Woods | Bare::Conifers | Bare::Pahoehoe | Bare::Aa | Bare::OldLava => return None,
            Bare::Rock(r) => match r {
                Rock::Sediment => "scree",
                Rock::Shale => "slate",
                Rock::Sandstone => "sandstone",
                Rock::Limestone => "limestone_cliff",
                Rock::Quartzite => "quartzite",
                Rock::Schist => "schist",
                Rock::Gneiss => "gneiss",
                Rock::Granite => "granite_outcrop",
                Rock::Basalt => "basalt",
            },
        })
    }
}

/// The shares of each kind of bare ground at a point, as the cover's colours are blended.
#[derive(Clone, Copy, Debug)]
struct Shares([f64; Bare::COUNT]);

impl Shares {
    fn of(s: Bare) -> Shares {
        let mut w = [0.; Bare::COUNT];
        w[s.index()] = 1.;
        Shares(w)
    }

    /// As `mix` blends colours: `t` of `other` into these.
    fn mix(&mut self, other: Shares, t: f64) {
        let t = t.clamp(0., 1.);
        for (a, b) in self.0.iter_mut().zip(other.0) { *a = *a * (1. - t) + b * t; }
    }

    /// One of them, chosen by its share.
    fn pick(&self) -> Bare {
        let mut x = rand() * self.0.iter().sum::<f64>();
        for (k, &w) in self.0.iter().enumerate() {
            if x < w || k == Bare::COUNT - 1 {
                return Bare::from_index(k);
            }
            x -= w;
        }
        Bare::Plain
    }
}

/// What covers the ground at a point: the shares of snow and of glacier ice, the rest bare
/// ground of colour `ground`.
#[derive(Clone, Copy, Debug)]
pub struct Cover {
    pub ground: Color,
    pub snow: f64,
    /// How old the snow is, from 0 (settled) to 1 (old snow and firn).
    pub snow_age: f64,
    pub ice: f64,
    /// How much of the ice is blue rather than white, 0 to 1.
    pub blue: f64,
    /// What lies bare under the snow and ice, chosen by the shares of the kinds there.
    pub surface: Bare,
}

/// Albedos of real surfaces (linear, as the renderer's colours are).
const ROCK: [f64; 3] = [0.20, 0.18, 0.16];
const SCREE: [f64; 3] = [0.26, 0.25, 0.23];
const FOREST: [f64; 3] = [0.028, 0.042, 0.022];
const GRASS: [f64; 3] = [0.07, 0.10, 0.04];
const MEADOW: [f64; 3] = [0.11, 0.11, 0.06];
/// The forest floor's litter: fallen leaves, browner, and needles, redder; and its moss.
const LEAF_LITTER: [f64; 3] = [0.16, 0.11, 0.06];
const NEEDLE_LITTER: [f64; 3] = [0.14, 0.08, 0.045];
const MOSS: [f64; 3] = [0.05, 0.08, 0.025];
/// Woods from afar, broadleaved and conifers: their canopy materials' mean albedos, as the
/// instanced trees nearer look from far off (their leaves lit, their gaps shadowed).
const BROADLEAF_CANOPY: [f64; 3] = [0.056, 0.09, 0.035];
const CONIFER_CANOPY: [f64; 3] = [0.035, 0.056, 0.028];
/// Shrubs' crowns from afar, with their shadows.
const SCRUB: [f64; 3] = [0.045, 0.05, 0.03];

/// A canopy seen from afar (`Bare::Woods`): crowns `spacing` metres apart, each a dome of
/// leaves (the `cells` node's `stones`: random heights, rounded, gaps between), lit on the side
/// facing the sun by its relief (4 m tall), its colour from `gap` deep between crowns through
/// `mid` to `top` on their tops.
fn canopy_material(spacing: f64, gap: [f64; 3], mid: [f64; 3], top: [f64; 3], seed: u64) -> serde_json::Value {
    let crowns = serde_json::json!({"node": "cells", "style": "stones", "plan": true, "scale": spacing, "seed": seed % 100_000});
    serde_json::json!({"type": "lambertian",
        "albedo": {"pattern": crowns, "color_map": [[0, gap], [0.3, mid], [1, top]], "interpolation": "smooth"},
        "normal": {"graph": crowns, "amount": 4}})
}
/// Lava's materials, close up (`Bare::Pahoehoe`, `Aa`, `OldLava`).
///
/// - Pāhoehoe: flowed in lobes a few metres across that swell and stack, its skin black
///   basaltic glass with a faint silvery sheen, folded into ropes a decimetre apart where the
///   crust was dragged by the lava beneath; plastic, for the glass's gloss.
/// - ʻAʻā: a rubble of clinker, angular, spiny fragments from centimetres to a metre, dull
///   dark brown-black, rusty red where it oxidised hot.
/// - Old lava: its glassy skin spalled off within decades and the rock weathered brown-grey,
///   spotted with pale lichen (Stereocaulon, the first to settle on Hawaii's flows).
fn lava_material(kind: Bare, seed: u64) -> serde_json::Value {
    let seed = seed % 100_000;
    match kind {
        Bare::Pahoehoe => {
            let lobes = serde_json::json!({"node": "cells", "style": "stones", "plan": true, "scale": 5, "seed": seed});
            let ropes = serde_json::json!({"node": "phasor", "wavelength": 0.12, "plan": true, "seed": seed + 1});
            let grain = serde_json::json!({"node": "fractal", "scale": 0.5, "smallest": 0.01, "seed": seed + 2});
            serde_json::json!({"type": "plastic", "refractive_index": 1.55, "roughness": 0.5,
                "albedo": {"pattern": {"node": "fractal", "scale": 3, "smallest": 0.05, "seed": seed + 3}, "interpolation": "smooth",
                    "color_map": [[0, [0.028, 0.028, 0.032]], [0.5, [0.04, 0.04, 0.045]], [1, [0.07, 0.07, 0.08]]]},
                "normal": {"graph": {"node": "add", "inputs": [
                    {"node": "multiply", "inputs": [0.6, lobes]},
                    {"node": "multiply", "inputs": [0.03, ropes]},
                    {"node": "multiply", "inputs": [0.015, grain]}]}, "amount": 1}})
        }
        Bare::Aa => {
            let clinker = serde_json::json!({"node": "cells", "style": "stones", "scale": 0.35, "seed": seed});
            serde_json::json!({"type": "lambertian",
                "albedo": {"pattern": {"node": "fractal", "scale": 1.5, "smallest": 0.03, "seed": seed + 1}, "interpolation": "smooth",
                    "color_map": [[0, [0.028, 0.026, 0.025]], [0.55, [0.045, 0.039, 0.034]], [0.8, [0.07, 0.045, 0.034]], [1, [0.1, 0.05, 0.03]]]},
                "normal": {"graph": {"node": "add", "inputs": [
                    {"node": "multiply", "inputs": [0.3, clinker]},
                    {"node": "multiply", "inputs": [0.05, {"node": "fractal", "scale": 0.1, "smallest": 0.005, "seed": seed + 2}]}]}, "amount": 1}})
        }
        _ => {
            serde_json::json!({"type": "lambertian",
                "albedo": {"pattern": {"node": "fractal", "scale": 0.8, "smallest": 0.02, "seed": seed}, "interpolation": "smooth",
                    "color_map": [[0, [0.06, 0.052, 0.045]], [0.5, [0.09, 0.078, 0.066]], [0.7, [0.1, 0.092, 0.082]], [0.78, [0.17, 0.17, 0.16]], [1, [0.22, 0.22, 0.2]]]},
                "normal": {"graph": {"node": "cells", "style": "stones", "plan": true, "scale": 2, "seed": seed + 1}, "amount": 0.3}})
        }
    }
}
/// A library material made matte, as rock and soil out on a landscape are: its glossy layers
/// (`plastic`, for polished or freshly broken stone) made `lambertian`, keeping their colours
/// and bumps, and its diffuse layers rough (`GROUND_ROUGHNESS`, Oren and Nayar's model: rough
/// ground looks flatter than a smooth matte surface, and brighter back towards the sun). Weathered rock is rough at every scale down to its grains, which scatter what a
/// smooth surface would reflect as a sheen; drawn glossy, a mountainside looked like plastic.
fn weathered(m: &mut serde_json::Value) {
    match m {
        serde_json::Value::Object(o) => {
            if o.get("type").and_then(|t| t.as_str()) == Some("plastic") {
                o.insert("type".into(), serde_json::json!("lambertian"));
                o.remove("roughness");
                o.remove("refractive_index");
            }
            for v in o.values_mut() { weathered(v); }
        }
        serde_json::Value::Array(a) => for v in a.iter_mut() { weathered(v); },
        _ => {}
    }
    rough(m);
}

/// A material's diffuse layers (`lambertian`, `soil`) made rough (`GROUND_ROUGHNESS`), as the
/// ground's are wherever it is shaded at its vertices (`LandscapeMedium::scatter_covered`): a
/// Lambertian layer reflected a fifth more than its vertices' Oren and Nayar's from above, and
/// drew rings about the camera where the mesh changed between the two.
fn rough(m: &mut serde_json::Value) {
    match m {
        serde_json::Value::Object(o) => {
            if matches!(o.get("type").and_then(|t| t.as_str()), Some("lambertian") | Some("soil")) && o.get("roughness").is_none() {
                o.insert("roughness".into(), serde_json::json!(GROUND_ROUGHNESS));
            }
            for v in o.values_mut() { rough(v); }
        }
        serde_json::Value::Array(a) => for v in a.iter_mut() { rough(v); },
        _ => {}
    }
}

/// Open ground of albedo `g` (grass, meadow, tundra, steppe) on ground whose normal is `flat`
/// (its cosine to the vertical) made patchy, by noise `n(scale, offset)` in [0, 1]: drier and
/// paler on steep, well-drained ground and in patches hundreds of metres across, lusher in
/// others, and lighter and darker from field to field.
fn open_ground(g: Color, flat: f64, n: &dyn Fn(f64, f64) -> f64) -> Color {
    let dry = smoothstep(0.45, 0.75, n(700., 0.61) + 0.4 * (1. - flat));
    let lush = smoothstep(0.55, 0.75, n(350., 0.19)) * (1. - dry);
    let straw = Color::new(g.rgb.x * 1.7 + 0.03, g.rgb.y * 1.35 + 0.02, g.rgb.z * 1.1 + 0.01);
    let green = Color::new(g.rgb.x * 0.8, g.rgb.y * 1.05, g.rgb.z * 0.8);
    let g = g * (1. - dry - lush) + straw * dry + green * lush;
    g * (0.75 + 0.3 * n(220., 0.83) + 0.2 * n(60., 0.47))
}

/// Fresh lava's albedos, seen from afar: pāhoehoe, ʻaʻā, and old lava, weathered and lichened.
const PAHOEHOE: [f64; 3] = [0.04, 0.04, 0.045];
const AA: [f64; 3] = [0.05, 0.042, 0.036];
const OLD_LAVA: [f64; 3] = [0.08, 0.074, 0.067];

const FIELDS: [f64; 3] = [0.13, 0.13, 0.07];
const GRAVEL: [f64; 3] = [0.24, 0.23, 0.21];
const SAND: [f64; 3] = [0.32, 0.28, 0.21];
const BASALT: [f64; 3] = [0.06, 0.055, 0.05];
/// Playas: salt crust (halite and gypsum, about half the light; Bonneville's is brighter
/// still), and the clay pan where there is less salt.
const SALT: [f64; 3] = [0.58, 0.57, 0.54];
const CLAY_PAN: [f64; 3] = [0.36, 0.32, 0.27];
/// Dune sand: quartz, pale where fresh, red where old (the Namib's, the Simpson's).
const DUNE_SAND: [f64; 3] = [0.46, 0.37, 0.24];
const RED_SAND: [f64; 3] = [0.45, 0.25, 0.12];

fn colour(c: [f64; 3]) -> Color { Color::new(c[0], c[1], c[2]) }

fn mix_colour(a: Color, b: Color, t: f64) -> Color { let t = t.clamp(0., 1.); a * (1. - t) + b * t }

impl Ground {
    pub fn new(layers: Arc<Vec<Layer>>, climate: Option<Arc<Climate>>, glaciers: GlacierParams, time: f64, seed: u64, frame: Frame, p: &SceneryParams) -> Ground {
        Ground {
            frame, layers, snowline: p.snowline, treeline: p.treeline, climate, glaciers, time,
            noise: PerlinNoise::shuffled(seed.wrapping_add(77)),
            // (Old snow, not firn, as the aged: firn's dust and coarse grains, albedo 0.75 to
            // 0.84 and yellow-brown, made a mountain's snowfields look dirty from afar, where
            // they look white.)
            snow: [Snow::new(SnowStyle::preset("settled"), 1., seed), Snow::new(SnowStyle::preset("old"), 1., seed)],
            ice: [Ice::new(IceStyle::preset("white")), Ice::new(IceStyle::preset("glacier"))],
            clipmap: std::sync::OnceLock::new(),
            sea: p.sea,
            materials: (0..Bare::COUNT).map(|k| {
                let s = Bare::from_index(k);
                if !p.ground_materials { return None; }
                let salt = seed.wrapping_mul(31).wrapping_add(k as u64);
                // Forest floor is the soil material's (`material::soil`); the rest the library's.
                let (mut definition, name) = match s {
                    Bare::Floor => (serde_json::json!({"type": "soil", "preset": "forest_floor", "seed": salt}), "forest_floor"),
                    Bare::Woods => (canopy_material(8., [0.017, 0.028, 0.011], [0.042, 0.07, 0.028], [0.105, 0.17, 0.056], salt), "woods"),
                    Bare::Conifers => (canopy_material(5., [0.011, 0.017, 0.01], [0.028, 0.045, 0.022], [0.063, 0.1, 0.05], salt), "conifers"),
                    Bare::Pahoehoe | Bare::Aa | Bare::OldLava => (lava_material(s, salt), "lava"),
                    // (Matte: `weathered`.)
                    s => {
                        let name = s.library()?;
                        let mut m = crate::material::library::expand(&serde_json::json!({"type": "library", "name": name, "seed": salt})).ok()?;
                        weathered(&mut m);
                        (m, name)
                    }
                };
                rough(&mut definition);
                Some(crate::scenefile::SceneFile::parse_material_definition(&definition, name, &serde_json::Map::new()))
            }).collect(),
            canopy: Default::default(),
            regions: Default::default(),
        }
    }

    /// The snowline at `d`, metres: where summer stays below freezing, or the glaciers'
    /// equilibrium line by latitude.
    pub fn snowline(&self, d: &Vector3<f64>) -> f64 {
        if let Some(s) = self.snowline { return s; }
        match &self.climate {
            Some(c) => c.local(d, 0.).snowline(0.),
            None => self.glaciers.ela(d.y.clamp(-1., 1.).asin(), self.time),
        }
    }

    /// The treeline at `d`, metres: where the warmest month reaches 10 °C, or 800 m below the
    /// snowline.
    pub fn treeline(&self, d: &Vector3<f64>) -> f64 {
        if let Some(t) = self.treeline { return t; }
        match &self.climate {
            Some(c) => c.local(d, 0.).treeline(0.),
            None => self.snowline(d) - 800.,
        }
    }

    /// The finest layer at `d`.
    fn layer_at(&self, d: &Vector3<f64>) -> Option<&Layer> {
        self.layers.iter().find(|l| l.contains(d))
    }

    /// The rock exposed at `d`, `h` metres up (`SimFields::rock`): from the finest simulation
    /// that is more than half of the blend there, so it isn't averaged between simulations.
    pub fn rock(&self, d: &Vector3<f64>, h: f64) -> Option<Rock> {
        let l = self.layers.iter().find(|l| l.weight(d) > 0.5).or(self.layers.last())?;
        Some(l.fields.rock(&l.domain, d, h))
    }

    /// The colour of bare rock at `d`, `h` metres up: the bedrock's own (a sediment-covered
    /// cell's steep slopes show the default rock), weathered towards a common grey, with the
    /// rock's own texture: shale and schist finely laminated, sandstone in beds with iron
    /// stains, limestone pale with dark streaks where water runs down it, granite speckled with
    /// pale weathered patches, gneiss in bands of foliation, quartzite cut by dark joints,
    /// basalt dark with rusty weathering. Seen from afar the textures average out (they are
    /// metres across), so the rock's colour is what shows.
    fn stone(&self, d: &Vector3<f64>, h: f64) -> Color {
        let Some(rock) = self.rock(d, h).filter(|&r| r != Rock::Sediment) else { return colour(ROCK) };
        let q = d * self.frame.radius;
        // Noise in [-1/2, 1/2] at scale `s` metres, stretched `v` times vertically.
        let n = |s: f64, v: f64, o: f64| self.noise.fbm(q.x / s + o * 13., q.y / s + h / (s * v), q.z / s, 3, 0.5, 2.) - 0.5;
        let band = |period: f64, phase: f64| (std::f64::consts::TAU * (h + phase) / period).sin();
        let base = colour(ROCK) * 0.3 + colour(rock.colour()) * 0.7;
        let (light, tint) = match rock {
            Rock::Shale => (0.12 * band(1.5, 2. * n(20., 1., 0.1)), [1., 1., 1.]),
            Rock::Schist => (0.1 * band(0.8, 3. * n(15., 1., 0.2)) + 0.15 * n(3., 1., 0.3), [1., 1., 1.03]),
            Rock::Sandstone => {
                // (Iron stains over whole beds and hillsides, subtle: strong and tens of metres
                // across they read from the air as orange blotches.)
                let iron = (n(120., 0.5, 0.4) + 0.2).max(0.);
                (0.1 * band(6., 10. * n(60., 1., 0.5)), [1. + 0.25 * iron, 1. + 0.05 * iron, 1. - 0.15 * iron])
            }
            Rock::Limestone => {
                // Streaks: noise along the ground only, so they run straight down the face.
                let streak = self.noise.fbm(q.x / 4., q.y / 4. + 7.7, q.z / 4., 2, 0.5, 2.) - 0.5;
                (-0.35 * (streak + 0.15).max(0.) * 2. + 0.05 * band(4., 0.), [1., 1., 1.])
            }
            Rock::Granite => (0.18 * n(0.6, 1., 0.6) + 0.25 * (n(80., 1., 0.7) + 0.1).max(0.), [1.02, 1., 0.98]),
            Rock::Gneiss => {
                // Foliation dipping across the ground, not level like bedding.
                let dip = q.dot(&Vector3::new(0.6, 0.3, 0.74)) * 0.5;
                (0.22 * band(3., dip + 4. * n(30., 1., 0.8)), [1., 1., 1.])
            }
            Rock::Quartzite => {
                let joint = (self.noise.fbm(q.x / 6., q.y / 6. + h / 6., q.z / 6. + 3.3, 2, 0.5, 2.) - 0.5).abs();
                (-0.3 * (1. - smoothstep(0., 0.03, joint)), [1., 1., 1.])
            }
            Rock::Basalt => {
                let rust = (n(10., 1., 0.9) + 0.1).max(0.);
                (0.1 * n(2., 1., 1.), [1. + 1.2 * rust, 1. + 0.4 * rust, 1.])
            }
            Rock::Sediment => (0., [1., 1., 1.]),
        };
        let shade = 1. + light;
        Color::new(base.rgb.x * tint[0] * shade, base.rgb.y * tint[1] * shade, base.rgb.z * tint[2] * shade)
    }

    /// The normal to shade bare rock with at scene point `p`, whose surface's normal is
    /// `normal`: tilted by the slope of a rough relief of ridged noise from `ROUGH_ROCK` metres
    /// down to a few, `amount` of it (0 to 1). Rock is broken at every scale into faces the sun
    /// lights differently, which from afar are the grain of a mountainside.
    pub fn rough_rock(&self, p: &Vector3<f64>, normal: &Vector3<f64>, amount: f64) -> Vector3<f64> {
        let a = if normal.y.abs() < 0.9 { Vector3::y() } else { Vector3::x() };
        let t1 = normal.cross(&a).normalize();
        let t2 = normal.cross(&t1);
        // Ridged octaves, each as tall as a third of its wavelength: sharp crests, cracks between.
        let relief = |q: Vector3<f64>| {
            let (mut sum, mut s) = (0., ROUGH_ROCK);
            while s >= 4. {
                let n = self.noise.noise(q.x / s + 3.7, q.y / s + 1.3, q.z / s + 8.1) - 0.5;
                sum += 0.33 * s * (1. - 4. * n.abs()).max(-1.);
                s /= 2.;
            }
            sum
        };
        let e = 1.;
        let dx = (relief(p + t1 * e) - relief(p - t1 * e)) / (2. * e);
        let dz = (relief(p + t2 * e) - relief(p - t2 * e)) / (2. * e);
        (normal - (t1 * dx + t2 * dz) * amount).normalize()
    }

    /// The landform at `d`, at the scale of the finest simulation there: the cosine of its
    /// surface's slope, and its convexity (metres above its neighbours: ridges and ribs
    /// positive, gullies and hollows negative).
    fn landform(&self, d: &Vector3<f64>) -> (f64, f64) {
        let Some(l) = self.layer_at(d) else { return (1., 0.) };
        let (t1, t2) = Relief::tangents(d);
        let e = l.spacing;
        let at = |a: f64, b: f64| l.simulated(&(d + (t1 * a + t2 * b) / self.frame.radius).normalize());
        let (gx, gz) = ((at(e, 0.) - at(-e, 0.)) / (2. * e), (at(0., e) - at(0., -e)) / (2. * e));
        let convex = l.fields.at(&l.domain, crate::graph::Field::Convexity, d, 0.).unwrap_or(0.);
        (1. / (1. + gx * gx + gz * gz).sqrt(), convex)
    }

    /// How a lava field's flows differ at scene point `p` (ground of kind `kind`), as a factor
    /// on its albedo (1 off lava): lobes and flows tens to hundreds of metres across, each its
    /// own age, so more or less oxidised, dusted and grown with lichen, browner and paler or
    /// blacker. Without them a lava field was one flat black.
    pub fn lava_tone(&self, p: &Vector3<f64>, kind: Bare) -> f64 {
        if !matches!(kind, Bare::Pahoehoe | Bare::Aa | Bare::OldLava) { return 1.; }
        let (d, h) = self.frame.on_planet(p);
        let q = d * self.frame.radius;
        let n = |s: f64, o: f64| self.noise.fbm(q.x / s + o * 13., h / s + o * 7., q.z / s, 3, 0.5, 2.);
        // Flows: the noise's cells, sharp-edged as one flow lies over another.
        // (Older flows paler and browner; from afar the field was one dark tone.)
        let flows = smoothstep(0.44, 0.48, n(260., 0.37)) * 0.6 + smoothstep(0.47, 0.51, n(90., 0.81)) * 0.35;
        let lichen = smoothstep(0.5, 0.6, n(40., 0.13));
        0.8 + 0.5 * flows + 0.3 * lichen * flows
    }

    /// Lichen on dark rock at scene point `p` (of albedo `albedo`, `rock` of it rock), as a
    /// factor on its albedo: crustose lichens and weathering rinds paler than the rock, in
    /// patches tens of metres across over most of a dark face (basalt, schist and shale weather
    /// so). Without them a dark mountainside was one flat tone.
    pub fn lichen(&self, p: &Vector3<f64>, albedo: Color, rock: f64) -> f64 {
        let lum = albedo.rgb.x * 0.2126 + albedo.rgb.y * 0.7152 + albedo.rgb.z * 0.0722;
        let dark = 1. - smoothstep(0.06, 0.14, lum);
        if dark * rock <= 0. || lum <= 0. { return 1.; }
        let (d, h) = self.frame.on_planet(p);
        let q = d * self.frame.radius;
        let n = |s: f64, o: f64| self.noise.fbm(q.x / s + o * 13., h / s + o * 7., q.z / s, 3, 0.5, 2.);
        let patches = smoothstep(0.4, 0.62, n(35., 0.17) + 0.25 * (n(220., 0.59) - 0.5));
        // Paler towards a lichen's own albedo, about 0.16.
        1. + dark * rock * patches * ((0.16 / lum).min(3.) - 1.) * 0.7
    }

    /// How weathering marks bare rock at scene point `p`, as a factor on its albedo about 1: at
    /// the scales of the faces of its crags, tens of metres, which are what a mountainside
    /// shows from afar (finer, they average away in a pixel). Joints and cracks, dark lines
    /// tens of metres apart where the faces are broken; ledges along the beds, 15 to 35 m
    /// apart, shadowed beneath, their spacing wandering; streaks down the faces where water runs
    /// and lichen grows; and lighter and darker patches. Without them each face of a crag was
    /// one smooth colour, shaded as smoothly as moulded plastic.
    pub fn weathering(&self, p: &Vector3<f64>) -> f64 {
        let (d, h) = self.frame.on_planet(p);
        let q = d * self.frame.radius;
        // Noise roughly in [-1/2, 1/2] at scale `s` metres, stretched `v` times vertically.
        // (Stretched: Perlin noise's values hug its middle.)
        let n = |s: f64, v: f64, o: f64| (3. * (self.noise.fbm(q.x / s + o * 13., h / (s * v) + o * 7., q.z / s, 3, 0.5, 2.) - 0.5)).clamp(-0.5, 0.5);
        let crack = |s: f64, o: f64| 1. - smoothstep(0., 0.06, n(s, 1., o).abs());
        let cracks = 0.5 * crack(25., 0.17).max(0.8 * crack(70., 0.41));
        let period = 15. + 20. * (n(300., 1., 0.63) + 0.5);
        let bed = (h / period + 2. * n(120., 0.3, 0.29)).rem_euclid(1.);
        let ledge = 0.4 * (1. - smoothstep(0., 0.2, bed)) * smoothstep(-0.1, 0.15, n(80., 1., 0.77));
        // Streaks down the faces, where water runs off the ledges and lichen and algae follow it:
        // noise across the face a few metres wide, stretched a hundred metres down it, so they
        // run unbroken over the crags' faces, darker in bands.
        let (t1, t2) = Relief::tangents(&d);
        let across = self.noise.fbm(q.dot(&t1) / 7. + 4.1, q.dot(&t2) / 7. + 0.9, h / 140. + 2.3, 3, 0.5, 2.);
        let streak = 0.45 * smoothstep(0.52, 0.68, across) * (0.6 + 0.4 * smoothstep(0.3, 0.6, self.noise.fbm(q.dot(&t1) / 300., q.dot(&t2) / 300., 0.5, 2, 0.5, 2.)));
        let patches = 0.5 * n(45., 1., 0.91) + 0.25 * n(12., 1., 0.37);
        ((1. - cracks) * (1. - ledge) * (1. - streak) * (1. + patches)).max(0.2)
    }

    /// Whether scene point `p` is in a river or lake.
    pub fn wet(&self, p: &Vector3<f64>) -> bool {
        self.river_at(p) == RiverAt::Water
    }

    /// What `p` is as far as water goes (`Layer::river_at`).
    pub fn river_at(&self, p: &Vector3<f64>) -> RiverAt {
        let (d, h) = self.frame.on_planet(p);
        if let Some(shore) = self.shore(p, h).filter(|_| self.layer_at(&d).is_some_and(|l| l.by_the_sea(&d))) { return shore; }
        let surfaced = |half: f64| self.clipmap.get().is_some_and(|c| {
            let (x, z) = self.frame.tangent(&d);
            c.local(x, z).is_some_and(|s| s < half)
        });
        counting_most(&self.layers, &d).map_or(RiverAt::Land, |l| l.river_at(&d, h, surfaced))
    }

    /// The shore at `p` (`h` metres above sea level), where the sea's waves wash it, up to the
    /// height they run up (`ocean::runup`, Stockdon's, on a beach face of `FORESHORE`). At any
    /// moment each uprush has reached somewhere between the setup (`ocean::setup`, the waves'
    /// mean level at the shore) and that, varying along the shore in tongues tens of metres
    /// long: below its edge a film of water over the sand, with lace of foam in a ragged line
    /// at the edge and in streaks behind it; above, wet sand; and above the run-up, wet as far
    /// again as water wicks up the sand (`capillary_rise`). None above, or without a sea.
    fn shore(&self, p: &Vector3<f64>, h: f64) -> Option<RiverAt> {
        let (h0, period) = self.sea?;

        let wet = capillary_rise(BEACH_SAND / 1000.);
        let reach = crate::ocean::runup(h0, period, FORESHORE);
        if h < -0.05 || h > reach + wet { return None; }
        if h > reach { return Some(RiverAt::Swash(Swash::Wet)); }
        let setup = crate::ocean::setup(h0, period, FORESHORE);
        // Where this uprush has reached, its edge ragged by a finer noise.
        let tongue = (0.5 + 0.7 * self.noise.noise(p.x / 15., p.z / 15., 3.7)).clamp(0., 1.);
        let ragged = 0.015 * self.noise.noise(p.x / 0.4, p.z / 0.4, 9.1);
        let edge = setup + (reach - setup) * tongue + ragged;
        // The lace at the edge, a few centimetres of height (a few decimetres up the beach),
        // broken in places; and streaks of it left behind on the film.
        const LACE: f64 = 0.02;
        if h > edge + LACE { return Some(RiverAt::Swash(Swash::Wet)); }
        let lace = if h > edge - LACE {
            self.noise.noise(p.x / 0.7, p.z / 0.7, 1.3) > -0.3
        } else {
            // Behind the edge, as the backwash drains, the lace left in thin streaks down the
            // beach, fewer the further below the edge (the longer ago the water passed).
            let down = self.downhill(p);
            let (along, across) = (p.x * -down.y + p.z * down.x, p.x * down.x + p.z * down.y);
            let below = ((edge - h) / (edge + 0.05).max(1e-3)).clamp(0., 1.);
            self.noise.noise(along / 0.12, across / 1.5, 5.3) > 0.45 + 0.35 * below
        };
        Some(RiverAt::Swash(if lace { Swash::Lace } else { Swash::Film }))
    }

    /// Which way is down the ground's large-scale slope at scene point `p` (scene x and z,
    /// unit), from the finest simulation's heights twenty metres about it; along x where it is
    /// flat or outside them.
    fn downhill(&self, p: &Vector3<f64>) -> crate::na::Vector2<f64> {
        let e = 20.;
        let at = |dx: f64, dz: f64| {
            let (d, _) = self.frame.on_planet(&(p + Vector3::new(dx, 0., dz)));
            self.layer_at(&d).map(|l| l.simulated(&d))
        };
        let (Some(xp), Some(xm), Some(zp), Some(zm)) = (at(e, 0.), at(-e, 0.), at(0., e), at(0., -e)) else { return crate::na::Vector2::x() };
        let g = -crate::na::Vector2::new(xp - xm, zp - zm);
        if g.norm() > 1e-9 { g.normalize() } else { crate::na::Vector2::x() }
    }

    /// Whether scene point `p` is under a closed basin's terminal lake: brine, shallow over a
    /// pale floor of salt and clay.
    ///
    /// Read, as the playa about it is (`cover`), at a point warped by noise (and jittered a
    /// little for each sample): the lake's depth is a field at the cells' corners, so its shore
    /// read straight would trace their outline, a rounded rectangle a few cells across.
    pub fn salt_lake(&self, p: &Vector3<f64>) -> bool {
        let (d, _) = self.frame.on_planet(p);
        let Some(layer) = self.layer_at(&d) else { return false };
        let cell = layer.basin_spacing;
        let q = d * self.frame.radius;
        let n = |s: f64, o: f64| self.noise.fbm(q.x / s + o * 17., q.y / s, q.z / s, 4, 0.5, 2.);
        // (Little jitter: a shore is sharp, if ragged.)
        let warp = |o: f64| cell * (4. * (n(2. * cell, o) - 0.5) + 0.6 * (n(0.4 * cell, o + 0.37) - 0.5) + 0.15 * (n(0.08 * cell, o + 0.71) - 0.5) + 0.1 * (rand() - 0.5));
        let (e, _) = self.frame.on_planet(&(p + Vector3::new(warp(0.61), 0., warp(0.83))));
        self.layer_at(&e).is_some_and(|l| l.fields.salt_lake(&l.domain, &e) > crate::terrain::simulation::SALT_LAKE_DEPTH)
    }

    /// How much of the ground at scene point `p` is a playa (`graph::Field::Playa`), blended
    /// between the simulations as their surfaces are.
    fn playa(&self, p: &Vector3<f64>) -> f64 {
        crate::graph::Fields::field(self, crate::graph::Field::Playa, p).unwrap_or(0.)
    }

    /// The climate at `d`, `h` metres up, its edges wandering with the weather from year to
    /// year (noise in temperature and rain), as the ground cover and `biome` nodes see it. None
    /// without a climate.
    ///
    /// And blurred, so that biomes meet in ecotones a few kilometres wide rather than along a
    /// line: by patchy noise a few hundred metres across, so near the line each biome holds
    /// ground in tongues and islands within the other, and by `dither` (-1 to 1), which the
    /// ground cover draws afresh for each sample, so that over a pixel's samples it blends the
    /// biomes in the proportions found there. (Placement and graphs read it dithered by a hash
    /// of the point, `point_dither`: the same for a tree's candidate each time, and as varied
    /// from one point to the next.)
    fn wandering_climate(&self, d: &Vector3<f64>, h: f64, dither: f64) -> Option<crate::terrain::climate::Local> {
        let q = d * self.frame.radius;
        let n = |s: f64, o: f64| self.noise.fbm(q.x / s + o * 17., q.y / s, q.z / s, 4, 0.5, 2.);
        let mut local = self.climate.as_ref()?.local(d, h);
        let blur = ECOTONE_PATCHES * 2. * (n(500., 0.29) - 0.5) + ECOTONE_DITHER * dither;
        local.mean += 3. * (n(40000., 0.15) - 0.5) + ECOTONE_DEGREES * blur;
        local.summer += 3. * (n(40000., 0.15) - 0.5) + ECOTONE_DEGREES * blur;
        local.winter += ECOTONE_DEGREES * blur;
        local.precipitation *= (1.2 * (n(25000., 0.45) - 0.5) + ECOTONE_RAIN * blur).exp();
        Some(local)
    }

    /// On a glacier at `d`, `h` metres up under a snowline at `snowline`: how much of it snow
    /// lies on (over its accumulation zone, above the snowline), and how much of the ice below
    /// is covered by the rock debris it carries, 0 to 1. Debris lies in moraines carried along
    /// the flow (streaks down the glacier, along the simulated surface's fall line) and
    /// spreads towards the snout, but most of the ice is bare. (It grew with the depth below
    /// the snowline until a tongue far below it was all rubble, beige from afar.)
    fn glacier_surface(&self, d: &Vector3<f64>, h: f64, snowline: f64) -> (f64, f64) {
        let q = d * self.frame.radius;
        let n = |s: f64, o: f64| self.noise.fbm(q.x / s + o * 17., q.y / s, q.z / s, 4, 0.5, 2.);
        let snow = smoothstep(snowline - 300., snowline + 100., h + (n(700., 0.2) - 0.5) * 300.);
        let low = smoothstep(snowline - 300., snowline - 1500., h);
        let uphill = exposure(&self.layers, self.frame.radius, d, None).map_or(Vector3::zeros(), |e| e.uphill);
        let medial = if uphill.norm() > 1e-6 {
            let across = q.dot(&d.cross(&uphill));
            1. - smoothstep(0.03, 0.09, (self.noise.fbm(across / 250. + 3.1, 0.7, 1.9, 2, 0.5, 2.) - 0.5).abs())
        } else { 0. };
        let debris = (1. - snow) * (0.8 * medial * smoothstep(0.3, 0.6, n(500., 0.13)) + smoothstep(0.62, 0.8, n(350., 0.6) + 0.12 * low)).min(1.);
        (snow, debris)
    }

    /// The mean albedo at scene point `p`, whose surface normal is `normal`.
    pub fn albedo(&self, p: &Vector3<f64>, normal: &Vector3<f64>) -> Color {
        let c = self.cover(p, normal);
        let snow = self.snow[0].albedo() * (1. - c.snow_age) + self.snow[1].albedo() * c.snow_age;
        let ice = self.ice[0].reflectance() * (1. - c.blue) + self.ice[1].reflectance() * c.blue;
        c.ground * (1. - c.snow - c.ice) + snow * c.snow + ice * c.ice
    }

    /// What covers the ground at scene point `p`, whose surface normal is `normal`.
    pub fn cover(&self, p: &Vector3<f64>, normal: &Vector3<f64>) -> Cover {
        let up = (p - self.frame.centre()).normalize();
        let flat = normal.dot(&up);
        let (d, h) = self.frame.on_planet(p);
        let r = self.frame.radius;
        // What the simulation left here, looked up within half a cell of the point so that
        // over many samples the classes blend rather than show the grid.
        let q = d * r;
        let n = |s: f64, o: f64| self.noise.fbm(q.x / s + o * 17., q.y / s, q.z / s, 4, 0.5, 2.);
        // From a layer chosen by the layers' blend there, so that where one patch gives way to
        // the one around it (each with its own sediment, by its own simulation) the classes
        // mix over the blend, along a ragged line, rather than switch along its square edge.
        let threshold = (0.5 * rand() + 0.5 + 2. * (n(300., 0.47) - 0.5)).clamp(0.02, 0.98);
        let chosen = self.layers.iter().position(|l| l.weight(&d) > threshold)
            .or_else(|| self.layers.iter().position(|l| l.contains(&d)));
        // Read from the simulation's fields interpolated between its cells' corners, at a point
        // warped by noise over a couple of cells and jittered a little, so the classes' edges
        // are ragged lines, not the cells' outlines (a coarse patch's glaciers stood as
        // staircases and blocks across its 150 m cells).
        let read = |l: &Layer| {
            let (t1, t2) = Relief::tangents(&d);
            let s = l.spacing;
            let warp = |o: f64| s * (1.6 * (n(2. * s, o) - 0.5) + 0.4 * (n(0.5 * s, o + 0.37) - 0.5) + 0.3 * (rand() - 0.5));
            let j = (d + (t1 * warp(0.19) + t2 * warp(0.71)) / r).normalize();
            match if l.contains(&j) { Some(l) } else { self.layer_at(&j) } {
                Some(l) => l.class_smooth(&j),
                None => LAND,
            }
        };
        let class = match chosen {
            Some(k) => {
                let own = read(&self.layers[k]);
                // A close level's sediment (bare land, alluvium, till) is the patch around it's;
                // its ice (the patch's glaciers, taken at its own cells) and sea its own. (Its
                // lava is drawn by its age, `Ground::lava`, over whichever.)
                let kept = |c: u8| matches!(c, ICE | SEA_FLOOR);
                match self.layers.get(k + 1) {
                    Some(around) if self.layers[k].borrowed_class && !kept(own) => {
                        let theirs = read(around);
                        if kept(theirs) { own } else { theirs }
                    }
                    _ => own,
                }
            }
            None => LAND,
        };
        // Fine variation, seen close up.
        let grain = 0.85 + 0.3 * n(7., 0.21);
        let mix = |a: Color, b: Color, t: f64| { let t = t.clamp(0., 1.); a * (1. - t) + b * t };
        let snowline = self.snowline(&d);
        let treeline = self.treeline(&d);
        // Snow ages near the snowline: coarser and a little dustier (old snow).
        let age = |h: f64| 0.7 * (1. - smoothstep(snowline - 200., snowline + 300., h + (n(300., 0.35) - 0.5) * 200.));
        // Lava flowed in the landscape's time: bare where it is young, weathering, and grown
        // over in its turn (at the end).
        let lava = self.lava(&d, h, &n);
        if class == ICE {
            // Snow over the glacier's accumulation zone, bare ice below the snowline, and
            // debris on it (`glacier_surface`).
            let (snow, debris) = self.glacier_surface(&d, h, snowline);
            // Ice doesn't hold to cliffs: the rock walls above and beside a glacier show.
            let held = smoothstep(0.6, 0.8, flat);
            // Bare ice: the weathered surface's white ice, bluer ice where it is fresh (in
            // bands, as the ice's layers and the summer's melt expose it).
            let blue = smoothstep(0.45, 0.7, n(80., 0.4) + 0.3 * (n(15., 0.45) - 0.5));
            let stone = self.stone(&d, h) * (0.7 + 0.6 * n(250., 0.7)) * grain;
            let ground = mix(stone, colour(GRAVEL) * (0.8 + 0.4 * n(40., 0.65)), held);
            // Crevasses: where the ice steepens it speeds up and stretches, and opens in
            // cracks across its flow (along the slope's contours), tens of metres apart, their
            // walls deep blue ice (a few metres of it is enough to absorb the red).
            let downhill = normal - up * flat;
            let steep = 1. - smoothstep(0.94, 0.985, flat);
            let crevasse = if steep > 0. && downhill.norm() > 1e-6 {
                let along = q.dot(&downhill.normalize());
                let phase = (along / 30. + 3. * n(120., 0.85)).rem_euclid(1.);
                held * steep * (1. - smoothstep(0.08, 0.22, phase)) * smoothstep(0.35, 0.5, n(60., 0.95))
            } else { 0. };
            let bare_ice = held * (1. - snow) * (1. - debris);
            let ice = bare_ice + crevasse * (1. - bare_ice);
            let snow = held * snow * (1. - crevasse);
            // What shows bare: the rock walls about the ice, and its debris, a rubble of
            // stones (as the ground's relief draws it, `terrain::detail`), by their shares of it.
            let rubble = held * debris * (1. - crevasse);
            let mut surface = Shares::of(Bare::Plain);
            surface.mix(Shares::of(Bare::Rubble), rubble / (1. - snow - ice).max(1e-9));
            return Cover {
                ground,
                snow,
                snow_age: age(h),
                ice,
                blue: if ice > 0. { (bare_ice * (1. - crevasse) * blue + crevasse) / ice } else { 0. },
                surface: surface.pick(),
            };
        }
        let tree = treeline + (n(1500., 0.3) - 0.5) * 400.;
        // What grows here: by the climate's biome, its edges wandering with the weather from
        // year to year (noise in temperature and rain); without a climate, forest and grass.
        // And whether it is dry, tropical, and wooded (moss and lichen on its rock); and the
        // woods: how much of the ground their crowns cover, and how much of that conifers'.
        // Where trees were planted about the camera (`canopy::Slot::planted`) they are the
        // woods, and the ground between them is the woods' floor as far as the woods would
        // close their canopy there (`shaded`), else open: grass doesn't grow in the shade of a
        // forest, and between a rainforest's planted trees, fewer than its crowns, it stood as
        // a lawn.
        let planted = self.canopy.planted(p.x, p.z);
        let below = (1. - smoothstep(tree - 150., tree + 50., h)) * smoothstep(0.7, 0.8, flat);
        let (mut ground, dry, tropical, wooded, trees, needles, shaded, desert) = match &self.climate {
            Some(_) => {
                let local = self.wandering_climate(&d, h, 2. * rand() - 1.).expect("a climate");
                let biome = Biome::of(&local);
                // The open ground: grass in clearings of the forests, the biome's own else.
                let mut g = colour(match biome {
                    Biome::Ice => SCREE,
                    b if b.forest() => GRASS,
                    b => b.albedo(),
                });
                if biome == Biome::Rainforest {
                    // A rainforest's ground between its trees: no grass, but dark leaf litter
                    // and the green of seedlings, ferns and moss in the gloom, in patches.
                    // (Drawn as a savanna's open grass, it stood as a tan lawn.)
                    let green = smoothstep(0.35, 0.65, n(40., 0.37) + 0.3 * (n(6., 0.71) - 0.5));
                    g = mix(colour(LEAF_LITTER) * 0.7, colour(MOSS), green) * (0.85 + 0.3 * n(150., 0.52));
                } else if matches!(biome, Biome::HotDesert | Biome::ColdDesert) {
                    // Dunes, pans and darker stony desert.
                    g = g * (0.75 + 0.5 * n(3000., 0.8) + 0.15 * n(150., 0.3));
                } else {
                    // Open ground is patchy at every scale that shows from afar: drier, paler
                    // grass on steeper and well-drained ground and in patches, lusher in others
                    // (soil, aspect and grazing), and lighter and darker from field to field.
                    g = open_ground(g, flat, &n);
                }
                // The woods of the communities that grow here (`flora`), as the trees about the
                // camera are planted, thinner and thicker from place to place.
                let at = crate::graph::Context::new(*p, *normal, 0.).with_fields(Some(self as &dyn crate::graph::Fields));
                let (woods, needles) = self.regions.woods(biome, &at);
                let closed = (woods * (0.6 + 0.8 * n(400., 0.5))).clamp(0., 1.) * below;
                let trees = closed * (1. - planted);
                g = mix(g, mix(colour(BROADLEAF_CANOPY), colour(CONIFER_CANOPY), needles), trees);
                // And beyond the shrubs planted about the camera, theirs: dark crowns over the
                // open ground, clumped (else the planted shrubs ended in a disc).
                let scrub = (self.regions.scrub(biome, &at) * (0.5 + 1.0 * n(150., 0.23))).clamp(0., 1.)
                    * (1. - self.canopy.shrubs_planted(p.x, p.z)) * (1. - smoothstep(snowline - 300., snowline, h)) * (1. - trees);
                g = mix(g, colour(SCRUB), scrub);
                (g, local.precipitation < local.dry_threshold(), matches!(biome, Biome::Rainforest | Biome::Savanna), biome.forest(), trees, needles, closed * planted,
                    match biome { Biome::HotDesert => Some(Bare::Pavement), Biome::ColdDesert => Some(Bare::Caliche), Biome::Rainforest => Some(Bare::Floor), _ => None })
            }
            None => {
                let closed = smoothstep(0.38, 0.55, n(2500., 0.5) + 0.12 * n(60., 0.55) + 0.25 * (1. - flat)) * below;
                let forest = closed * (1. - planted);
                (mix(colour(GRASS), colour(FOREST), forest), false, false, forest > 0.5, forest, 0.3, closed * planted, None)
            }
        };
        // Alpine meadow from the treeline up, patchy as the open ground below, and broken by
        // stony ground where the soil thins.
        let meadow = mix(open_ground(colour(MEADOW), flat, &n), colour(SCREE) * (0.8 + 0.4 * n(45., 0.13)), 0.6 * smoothstep(0.5, 0.75, n(180., 0.91) + 0.3 * (1. - flat)));
        ground = mix(ground, meadow, smoothstep(tree - 100., tree + 200., h));
        // The kinds of bare ground, blended as their colours are: the woods' canopy first. (A
        // desert's open ground is stony soil, and a rainforest's its floor, drawn by their
        // materials; elsewhere it is grass, its colour. Drawn as its colour in a desert too,
        // it was a smooth putty.)
        let open = desert.unwrap_or(Bare::Plain);
        let mut shares = Shares::of(open);
        let mut canopy = Shares::of(Bare::Woods);
        canopy.mix(Shares::of(Bare::Conifers), needles);
        shares.mix(canopy, trees);
        if class == TILL {
            // Till and moraines: unsorted rubble, boulders in a grey matrix of rock flour,
            // thinly grown over where it is warm enough (moraines left by the last glaciers
            // carry forest and pasture).
            let rubble = colour(SCREE) * (0.75 + 0.5 * n(12., 0.95)) * (1. - 0.3 * smoothstep(0.6, 0.7, n(3., 0.15)));
            let grown = if dry { 0.15 } else { 0.6 * (1. - smoothstep(tree - 200., tree + 100., h)) };
            let g = grown * smoothstep(0.3, 0.6, n(200., 0.45));
            ground = mix(rubble, ground, g);
            shares = Shares::of(Bare::Rubble);
            shares.mix(Shares::of(open), g);
        }
        if class == ALLUVIUM {
            // Valley floors: fields and meadows where it is wet enough, gravel where it is too
            // high or too dry for them.
            let fields = mix(colour(GRASS), colour(FIELDS), smoothstep(0.4, 0.6, n(350., 0.8)));
            let barren = if dry { 1. } else { smoothstep(tree, tree + 300., h) };
            ground = mix(fields, colour(GRAVEL), barren);
            // Where it is dry, the beds the floods last ran in: packed, rounded pebbles.
            shares.mix(Shares::of(if dry { Bare::Pebbles } else { Bare::Gravel }), barren);
        }
        // Playas: the flat floors of closed basins, white with salt where the water last
        // evaporated, cracked into polygons a few metres across, darker and browner where the
        // clay is damp or dust has blown over it.
        // The simulation's playas and sand are fields at its cells' corners, so their edges
        // would be round blobs a cell across: read them at a point warped by noise (ragged
        // shores and tongues of sand) and jittered within a cell for each sample, so that
        // they fade into the ground around over a cell.
        // (At the spacing the basins are resolved at: a close level's are the patch around it's,
        // whose cells, warped over the close level's own, stood as squares.)
        let cell = self.layer_at(&d).map_or(100., |l| l.basin_spacing);
        let warp = |o: f64| cell * (1.6 * (n(2. * cell, o) - 0.5) + 0.25 * (n(0.4 * cell, o + 0.37) - 0.5) + (rand() - 0.5));
        let edge = p + Vector3::new(warp(0.61), 0., warp(0.83));
        let playa = self.playa(&edge);
        let mut pan = 0.;
        if playa > 0. {
            // A playa is level by nature: the crust forms where the water stood and dried, on
            // ground within ten degrees or so of level, and none on slopes steeper than twenty
            // within the basin (the hummocks and gullies of the ground's own relief, finer than
            // the simulation's cells), which keep the ground around. (The sides of the crust's
            // own cracks show darker, as the cracks do.)
            let extent = smoothstep(0.35, 0.65, playa + 0.3 * (n(600., 0.25) - 0.5)) * smoothstep(0.94, 0.985, flat);
            if extent > 0. {
                let salt = smoothstep(0.35, 0.6, n(900., 0.75) + 0.3 * playa);
                let crust = mix(colour(CLAY_PAN), colour(SALT), salt);
                // Old shorelines, rings of pale salt and darker clay where the water stood at
                // each level as it dried, following the floor's edge; and damp patches, darker,
                // where groundwater is near, hundreds of metres across.
                let ring = (playa * 9. + 1.5 * n(300., 0.66)).rem_euclid(1.);
                let shoreline = 0.12 * (1. - smoothstep(0., 0.12, ring)) * (1. - smoothstep(0.6, 1., playa));
                let damp = 0.3 * smoothstep(0.55, 0.75, n(350., 0.48) + 0.2 * (n(80., 0.12) - 0.5));
                let crust = crust * ((1. + shoreline) * (1. - damp));
                // Polygonal cracks: the ridges of a noise's cells, thin dark lines.
                let crack = 1. - 0.35 * (1. - smoothstep(0.0, 0.025, (n(4., 0.15) - 0.5).abs()));
                ground = mix(ground, crust * crack * (0.92 + 0.16 * n(40., 0.35)), extent);
                // (Salt crust has no library material: a plain colour.)
                shares.mix(Shares::of(Bare::Plain), extent);
                pan = extent;
            }
        }
        // Wind-blown sand, over all but steep rock (slip faces stand at about 33°), its colour
        // varying between dune fields: redder where it is older and its grains are coated in
        // iron oxide.
        let sand = crate::graph::Fields::field(self, crate::graph::Field::Sand, &edge).unwrap_or(0.);
        if sand > 0.5 {
            // (Not over a playa's floor, whose damp crust holds the sand: it heaps at the margins,
            // as the relief's dunes do, `Relief::uncarved`. Drawn over it, the rift's playas
            // were buried.)
            let extent = smoothstep(0.5, 2.5, sand + 2. * (n(300., 0.85) - 0.5)) * smoothstep(0.75, 0.85, flat) * (1. - pan);
            let dune = mix(colour(DUNE_SAND), colour(RED_SAND), smoothstep(0.3, 0.7, n(8000., 0.55)));
            ground = mix(ground, dune * (0.9 + 0.2 * n(20., 0.15)), extent);
            shares.mix(Shares::of(Bare::Sand), extent);
        }
        // Beaches: low ground by the sea (in a cell of sea floor or beside one, read at the
        // warped point so the strip's edge is ragged). (Low ground anywhere, it was: a coastal
        // plain a few metres above the sea was drawn as sand and shingle far inland.)
        let e = self.frame.on_planet(&edge).0;
        let by_the_sea = self.layer_at(&e).is_some_and(|l| l.by_the_sea(&e));
        let beach = if by_the_sea { 1. - smoothstep(2., 12., h + 8. * n(150., 0.4)) } else { 0. };
        ground = mix(ground, colour(SAND), beach);
        // Sand, and shingle along stretches of the shore.
        let mut shore = Shares::of(Bare::Sand);
        shore.mix(Shares::of(Bare::Shingle), smoothstep(0.5, 0.6, n(400., 0.15)));
        shares.mix(shore, beach);
        // Bare rock where the mountain's forms leave it (`exposure`: steep ground by the bed's
        // hardness, so hard beds stand as cliff bands; ridges; high above the trees), its edges
        // ragged; and on any facet steep enough to be a cliff.
        // (Read at a point warped by noise over a couple of the layer's cells: on a coarse patch
        // the simulation's slopes and convexity are smooth over its cells, and bare rock read
        // straight lay in soft blobs a few cells across.)
        let ex = {
            let cell = self.layer_at(&d).map_or(30., |l| l.spacing);
            let (t1, t2) = Relief::tangents(&d);
            let warp = |o: f64| cell * (1.5 * (n(2.5 * cell, o) - 0.5) + 0.5 * (n(0.6 * cell, o + 0.41) - 0.5));
            let w = (d + (t1 * warp(0.83) + t2 * warp(0.29)) / r).normalize();
            exposure(&self.layers, r, &w, Some(tree))
        };
        let exposed = ex.as_ref().map_or(0., |e| smoothstep(0.35, 0.65, e.bare + 0.6 * (n(90., 0.57) - 0.5)));
        let bare_rock = exposed.max(1. - smoothstep(0.4, 0.55, flat));
        // Scree below the rock that sheds it: aprons at the foot of cliff bands and cones below
        // gullies, wherever bare rock lies upslope within a few hundred metres, on ground steep
        // enough for it to rest on as it falls.
        let scree = match &ex {
            Some(e) if e.uphill.norm() > 0. => {
                let (t1, t2) = Relief::tangents(&d);
                let up = e.uphill;
                let mut above: f64 = 0.;
                for (dist, w) in [(40., 1.), (100., 0.85), (200., 0.6), (350., 0.35)] {
                    let jitter = 25. * (n(70., 0.11 + dist / 1000.) - 0.5);
                    let side = t1 * up.dot(&t2) - t2 * up.dot(&t1);
                    let u = (d + (up * dist + side * jitter) / r).normalize();
                    if let Some(x) = exposure(&self.layers, r, &u, Some(tree)) { above = above.max(w * x.bare); }
                }
                smoothstep(0.3, 0.7, above + 0.4 * (n(60., 0.93) - 0.5)) * (1. - smoothstep(0.9, 0.985, e.cos))
            }
            _ => 0.,
        };
        let rock = bare_rock.max(scree);
        let loose = if rock > 0. { ((rock - bare_rock) / rock).clamp(0., 1.) } else { 0. };
        // The rock's own kind at the simulated surface's height (so beds trace cleanly).
        let hs = ex.as_ref().map_or(h, |e| e.surface);
        // Rock varies at the scales of crags, faces and whole mountainsides (weathering,
        // lichen, the beds and intrusions that make them), warmer and cooler from face to face.
        let warm = 0.25 * (2. * n(500., 0.27) - 1.);
        let shade = 0.55 + 0.35 * n(250., 0.7) + 0.3 * n(60., 0.37) + 0.25 * n(1200., 0.53);
        let stone = mix(self.stone(&d, hs), colour(SCREE), loose);
        let stone = Color::new(stone.rgb.x * (1. + warm), stone.rgb.y, stone.rgb.z * (1. - warm)) * shade;
        ground = mix(ground, stone, rock) * grain;
        if rock > 0. {
            let r = self.rock(&d, hs).filter(|&r| r != Rock::Sediment).unwrap_or(Rock::Sediment);
            let mut bare = Shares::of(Bare::Rock(r));
            if r == Rock::Sediment && !dry {
                // Bare sediment is scree on steep ground and high up, and soil below the
                // treeline where it lies at a slant: red earth in the tropics, brown with
                // stones elsewhere.
                let soil = (1. - smoothstep(tree - 300., tree, h)) * smoothstep(0.6, 0.8, flat);
                bare.mix(Shares::of(if tropical { Bare::Laterite } else { Bare::Dirt }), soil);
            }
            let cliff = 1. - smoothstep(0.35, 0.6, flat);
            match r {
                // Sandstone's cliffs show its thin beds; elsewhere in a desert it weathers to an
                // ochre crust under dark varnish.
                Rock::Sandstone => {
                    if dry { bare.mix(Shares::of(Bare::Crust), 0.7 * (1. - cliff)); }
                    bare.mix(Shares::of(Bare::Bedded), cliff);
                }
                // Schist's and gneiss's foliation, in their steeper faces, along stretches of a
                // mountainside. (In patches tens of metres across it mottled the rock with two
                // tones, at the crags' own scale.)
                Rock::Schist | Rock::Gneiss => bare.mix(Shares::of(Bare::Foliated), (1. - smoothstep(0.5, 0.75, flat)) * smoothstep(0.4, 0.6, n(400., 0.33))),
                _ => {}
            }
            if wooded && r != Rock::Sediment {
                // In woods, rock grows lichen and, where it lies at a slant rather than stands
                // as a cliff, moss.
                let below = 1. - smoothstep(tree - 200., tree + 100., h);
                // (By stretches of slope, not in blotches.)
                let patches = smoothstep(0.4, 0.6, n(250., 0.71));
                if matches!(r, Rock::Basalt | Rock::Shale | Rock::Schist | Rock::Gneiss) {
                    bare.mix(Shares::of(Bare::Lichened), 0.4 * below * (1. - patches));
                }
                bare.mix(Shares::of(Bare::Mossy), 0.7 * below * patches * smoothstep(0.45, 0.8, flat));
            }
            bare.mix(Shares::of(Bare::Scree), loose);
            shares.mix(bare, rock);
        }
        // Forest floor under the trees planted on it (`terrain::canopy`): humus and litter,
        // red-brown needles under conifers, browner leaves under broadleaves, and moss where it
        // isn't dry; soil holds under trees on all but cliffs, which stay bare. (And between
        // them, as far as the woods would shade it, `shaded`.)
        let (under, needles, shrub) = match self.canopy.under(p.x, p.z) {
            (under, _, _) if shaded > under => (shaded, needles, 0.),
            crowns => crowns,
        };
        if under > 0. {
            let litter = mix(colour(LEAF_LITTER), colour(NEEDLE_LITTER), needles) * (0.8 + 0.4 * n(2., 0.6));
            let moss = if dry { 0. } else { 0.6 * smoothstep(0.5, 0.7, n(5., 0.8)) };
            // (Where it is dry, little: a desert's shrubs drop few leaves, and they blow away.
            // Nor do a shrub's few leaves bury rock: on a bare summit it stands on the rock.)
            let hold = under * smoothstep(0.3, 0.5, flat) * if dry { 0.25 } else { 1. } * (1. - shrub * rock);
            ground = mix(ground, mix(litter, colour(MOSS), moss) * grain, hold);
            shares.mix(Shares::of(Bare::Floor), hold);
        }
        // Snow lies above the snowline where slopes are gentle enough to hold it, and drifts
        // lower in sheltered places. It follows the ground: blown off ridges and gathered in
        // hollows (the simulation's convexity, metres above its neighbours), and lying in
        // streaks down the fall line, in the gullies and couloirs avalanches and drift fill,
        // rather than in blobs.
        let line = snowline + (n(900., 0.1) - 0.5) * 500.;
        let convexity = crate::graph::Fields::field(self, crate::graph::Field::Convexity, p).unwrap_or(0.);
        let hollow = -(convexity / 25.).clamp(-1., 1.);
        let downhill = normal - up * flat;
        let streaks = if downhill.norm() > 1e-3 {
            let along = downhill.normalize();
            let across = up.cross(&along);
            let (a, c) = (q.dot(&along), q.dot(&across));
            self.noise.fbm(c / 30. + 5.3, a / 240. + 2.9, 0.37, 3, 0.5, 2.) - 0.5
        } else { n(120., 0.3) - 0.5 };
        let held = flat + 0.12 * hollow + 0.3 * streaks + 0.05 * (n(60., 0.3) - 0.5);
        // (Crisp edges: snow lies or it doesn't. A wide blend left a band where samples chose
        // between snow and rough grey rock, a grey speckle like dirty snow.)
        let snow = smoothstep(line - 80., line + 80., h + 150. * hollow) * smoothstep(0.785, 0.815, held);
        if let Some((colour, kinds, bare)) = lava {
            ground = mix(ground, colour * grain, bare);
            shares.mix(kinds, bare);
        }
        Cover { ground, snow, snow_age: age(h), ice: 0., blue: 0., surface: shares.pick() }
    }

    /// Lava at direction `d`, `h` metres up: its colour from afar, its kinds close up, and how
    /// much of the ground it holds bare, 0 to 1. Fresh pāhoehoe or ʻaʻā (`Field::Aa`) loses its
    /// glassy skin and weathers browner over decades, lichen settling on it where it is wet;
    /// then plants take it over, in a few centuries in a rain forest (Hawaii's wet windward
    /// flows carry forest within 300-400 years) and over tens of thousands where it is dry (its
    /// dry leeward flows stand bare for millennia): about 500 years at 2,000 mm of rain a year,
    /// as the rain to the -1.5. Each layer's lava blended into the coarser ones' as their
    /// surfaces are (their flows took their own ways), read at a point jittered within a cell
    /// and warped, so the flows' edges are ragged. None where no lava has flowed.
    fn lava(&self, d: &Vector3<f64>, h: f64, n: &dyn Fn(f64, f64) -> f64) -> Option<(Color, Shares, f64)> {
        use crate::graph::{Field, LAVA_NEVER};
        let rain = self.wandering_climate(d, h, 0.).map_or(1000., |c| c.precipitation).max(50.);
        let regrowth = (500. * (2000. / rain).powf(1.5)).clamp(200., 50_000.);
        // Patchy: plants take the cracks and the hollows first.
        let patches = n(30., 0.47) - 0.5;
        let lichen = smoothstep(500., 2000., rain) * smoothstep(0.6, 0.75, n(4., 0.91));
        let (t1, t2) = Relief::tangents(d);
        let r = self.frame.radius;
        let (mut bare, mut sum, mut most) = (0., Color::new(0., 0., 0.), (0., None));
        let mut rest = 1.;
        for l in self.layers.iter() {
            let w = l.weight(d) * rest;
            if w <= 0. { continue; }
            rest -= w;
            let cell = l.spacing;
            let warp = |o: f64| cell * (1.6 * (n(2. * cell, o) - 0.5) + (rand() - 0.5));
            let j = (d + (t1 * warp(0.29) + t2 * warp(0.53)) / r).normalize();
            // (By its age, interpolated between the cells' corners, not the cells' classes,
            // whose squares show from afar: past the flows' edges it rises steeply to never.)
            let age = l.fields.at(&l.domain, Field::LavaAge, &j, h).unwrap_or(LAVA_NEVER);
            if age >= LAVA_NEVER { continue; }
            let aa = l.fields.at(&l.domain, Field::Aa, &j, h).unwrap_or(1.);
            let grown = smoothstep(0.3, 1.2, age / regrowth + 0.5 * patches);
            if grown >= 1. { continue; }
            // Its glassy skin spalls and the rock oxidises browner over decades to centuries,
            // whatever the rain (Hawaii's 1859 flow is brown where 1984's is still black).
            let weathered = smoothstep(20., 400., age * (1. + 0.6 * patches));
            let fresh = mix_colour(colour(PAHOEHOE), colour(AA), aa);
            let old = mix_colour(colour(OLD_LAVA), Color::new(0.26, 0.26, 0.24), 0.3 * lichen);
            let c = mix_colour(fresh, old, weathered) * (0.85 + 0.3 * n(80., 0.13));
            let b = w * (1. - grown);
            bare += b;
            sum = sum + c * b;
            if b > most.0 {
                let mut kinds = Shares::of(Bare::Pahoehoe);
                kinds.mix(Shares::of(Bare::Aa), aa);
                kinds.mix(Shares::of(Bare::OldLava), weathered);
                most = (b, Some(kinds));
            }
            if rest <= 0. { break; }
        }
        let kinds = most.1?;
        Some((sum * (1. / bare), kinds, bare))
    }
}

/// Evaluations of the cover a vertex's shading averages (`Ground::bake`): the cover picks its
/// class and its kind of bare ground at random, as a hit's shading does, blending them over a
/// pixel's samples; a vertex stands for its own area, so it takes several.
pub const BAKE_SAMPLES: u32 = 8;

/// Evaluations of the cover a coarse bake takes (`Ground::bake_with`; `flat::bake_seen`): for
/// vertices only paths after a diffuse bounce see, whose footprints blend the cover's classes
/// over many vertices.
pub const COARSE_BAKE_SAMPLES: u32 = 1;

impl Ground {
    /// What covers the ground at the hit `i` (`Covered`), for shading at vertices: the cover
    /// averaged over `BAKE_SAMPLES` evaluations, each on a Sobol' point of its own seeded by the
    /// point, so that a vertex bakes alike whatever thread and order it is baked in; the bare
    /// ground as its library material bakes there, or its colour, and tilted by its relief
    /// there (`Covered::tilt`: the woods' crowns and lava's lobes are metres across, as far
    /// apart as the vertices or more; baked flat, the woods lost half their contrast).
    pub fn bake(&self, i: &Intersection, s: &Scene) -> crate::material::model::Covered {
        self.bake_with(i, s, BAKE_SAMPLES)
    }

    /// `bake` from `samples` evaluations of the cover.
    pub fn bake_with(&self, i: &Intersection, s: &Scene, samples: u32) -> crate::material::model::Covered {
        use crate::material::model::{Baked, Covered};
        let seed = [i.point.x, i.point.y, i.point.z].iter().fold(0x6772_6f75_6e64, |h, c| crate::sobol::hash(h, c.to_bits()));
        let mut out = Covered::bare(Baked::diffuse(Color::black()));
        // Each kind's material baked once a vertex, with its tilt: it is the point's,
        // whichever evaluation of the cover chose it.
        let mut materials: [Option<(Option<Baked>, Vector3<f64>)>; Bare::COUNT] = [None; Bare::COUNT];
        // Rock's faceting and weathering at the vertex, for whichever evaluations find rock:
        // its facets' tilt (`rough_rock`, at full strength) and the weathering's factor.
        let mut rocky: Option<(Vector3<f64>, f64)> = None;
        for k in 0..samples {
            crate::geometry::begin_sample(seed, k);
            let c = self.cover(&i.point, &i.normal);
            let kind = c.surface.index();
            let (material, tilt) = *materials[kind].get_or_insert_with(|| match self.materials.get(kind).and_then(|m| m.as_deref()) {
                Some(m) => (m.bake(i, s), m.baked_normal(i, s).map_or(Vector3::zeros(), |n| crate::material::model::tilt(&i.normal, &n))),
                None => (None, Vector3::zeros()),
            });
            let mut bare = material.unwrap_or_else(|| Baked::diffuse(c.ground));
            // Rock greyed, weathered and lichened, and rock and loose ground given the cover's
            // hue, as a hit's are (`palest_rock`, `weathering`, `lichen`, `Bare::hue`,
            // `fresh_scree`), and rock broken into facets (`rough_rock`) on its material's
            // relief: so the kernels shade it as the host does (they had none of these, and
            // drew a mountainside's rock a third brighter and smooth).
            let rock = c.surface.rocky();
            let hue = rock_hue(c.ground, bare.albedo, c.surface.hue());
            let mut tilt = tilt;
            let mut f = palest_rock(bare.albedo, rock) * self.lava_tone(&i.point, c.surface);
            if rock > 0. {
                let (facets, weathering) = *rocky.get_or_insert_with(|| {
                    let n = self.rough_rock(&i.point, &i.normal, ROUGH_ROCK_AMOUNT);
                    (crate::material::model::tilt(&i.normal, &n), self.weathering(&i.point))
                });
                f *= fresh_scree(c.surface) * (1. + rock * (weathering - 1.)) * self.lichen(&i.point, bare.albedo, rock);
                tilt += facets * rock;
            }
            bare.albedo = Color { rgb: bare.albedo.rgb.component_mul(&hue) } * f;
            crate::geometry::end_sample();
            let w = 1. / (k + 1) as f64;
            out = Covered {
                bare: out.bare.mix(&bare, w),
                rock: out.rock + (rock - out.rock) * w,
                snow: out.snow + (c.snow - out.snow) * w,
                snow_age: out.snow_age + (c.snow_age - out.snow_age) * w,
                ice: out.ice + (c.ice - out.ice) * w,
                blue: out.blue + (c.blue - out.blue) * w,
                water: 0.,
                tilt: out.tilt + (tilt - out.tilt) * w,
            };
        }
        out
    }
}

impl crate::graph::Fields for Ground {
    /// Round the planet, whose centre is the planet's radius below the scene's origin.
    fn vertical(&self, p: &Vector3<f64>) -> Option<(Vector3<f64>, f64)> {
        let v = p + Vector3::y() * self.frame.radius;
        let r = v.norm();
        (r > 0.).then(|| (v / r, r - self.frame.radius))
    }

    /// The simulations' fields, each layer's blended into the coarser ones around it as their
    /// surfaces are; the climate's, and the snowline and treeline as the ground cover has them.
    fn biome(&self, p: &Vector3<f64>) -> Option<Biome> {
        let (d, h) = self.frame.on_planet(p);
        self.wandering_climate(&d, h, point_dither(p)).map(|l| Biome::of(&l))
    }

    fn canopy(&self) -> Option<&crate::terrain::canopy::Slot> { Some(&self.canopy) }

    fn field(&self, f: crate::graph::Field, p: &Vector3<f64>) -> Option<f64> {
        use crate::graph::Field;
        let (d, h) = self.frame.on_planet(p);
        match f {
            Field::Elevation => return Some(h),
            Field::Snowline => return Some(h - self.snowline(&d)),
            Field::Treeline => return Some(h - self.treeline(&d)),
            Field::River => {
                // From the rivers as drawn, near them (the skeleton's straight segments cut
                // across their bends by metres); from the skeleton farther out.
                let far = crate::terrain::rivers::CLEAR;
                return Some(counting_most(&self.layers, &d)
                    .and_then(|l| {
                        let q = l.carve_point(&d)?;
                        let rivers = l.rivers.as_ref()?;
                        rivers.carve.get().and_then(|c| c.edge(q)).or_else(|| Some(rivers.skeleton.nearest(q)?.edge))
                    })
                    .map_or(far, |e| e.min(far)));
            },
            Field::Channel => {
                // Beyond the channel's rim near a river drawn at full scale; else from its water.
                let far = crate::terrain::rivers::CLEAR;
                return Some(counting_most(&self.layers, &d)
                    .and_then(|l| {
                        let q = l.carve_point(&d)?;
                        let rivers = l.rivers.as_ref()?;
                        rivers.carve.get().and_then(|c| c.channel(q)).map(|c| c.3.max(0.)).or_else(|| Some(rivers.skeleton.nearest(q)?.edge))
                    })
                    .map_or(far, |e| e.min(far)));
            },
            Field::Water => {
                // Under the sea: ground below its level where the sea is (`sea`).
                let sea = h < 0. && self.layer_at(&d).is_some_and(|l| l.class_at(&d) == SEA_FLOOR);
                return Some(if sea || self.river_at(p) != RiverAt::Land { 1. } else { 0. });
            },
            Field::Grain => {
                // Near a river drawn at full scale, its bed's; else the simulation's.
                if let Some(g) = counting_most(&self.layers, &d).and_then(|l| l.rivers.as_ref()?.carve.get()?.nearest_bed(l.carve_point(&d)?)) {
                    return Some(g.1);
                }
            },
            Field::Temperature | Field::Precipitation => {
                let local = self.climate.as_ref()?.local(&d, h);
                return Some(if f == Field::Temperature { local.mean } else { local.precipitation });
            },
            // A rock's number can't be blended between simulations.
            Field::Rock => return self.rock(&d, h).map(|r| r.index() as f64),
            Field::Bedrock => return self.layers.iter().find(|l| l.weight(&d) > 0.5).or(self.layers.last())
                .map(|l| l.fields.bedrock(&l.domain, &d, h).index() as f64),
            Field::Hardness => return self.rock(&d, h).map(|r| -r.scores().0),
            Field::Canopy => return Some(self.canopy.under(p.x, p.z).0),
            Field::Debris => return Some(self.glacier_surface(&d, h, self.snowline(&d)).1),
            _ => {},
        }
        let (mut sum, mut left) = (0., 1.);
        for l in self.layers.iter() {
            let w = l.weight(&d);
            if w <= 0. { continue; }
            sum += left * w * l.fields.at(&l.domain, f, &d, h)?;
            left *= 1. - w;
            if left <= 1e-6 { break; }
        }
        // Beyond every simulation (with no planet-wide one), the last one's edge.
        if left > 1e-6 && let Some(l) = self.layers.last() {
            sum += left * l.fields.at(&l.domain, f, &d, h)?;
        }
        Some(sum)
    }
}

pub struct Land {
    ground: Arc<Ground>,
}

impl MaterialModel for Land {
    /// Snow, ice and bare ground by `scatter_bsdf`, or bare ground by its library materials.
    fn direct_emit(&self) -> bool { self.ground.materials.iter().flatten().all(|m| m.direct_emit()) }

    fn scatter(&self, r: &Ray, intersection: &Intersection, s: &Scene) -> ScatteredRay {
        let i = &intersection.facing(r);
        let g = &self.ground;
        let c = g.cover(&i.point, &i.normal);
        // The surfaces covering the point by their shares: snow, ice, and bare ground that is
        // only its colour, as one BSDF (`MixBSDF`), so every sample sees each of them (chosen
        // one per sample by its share, a little dark debris on blue ice in shadow, or snow on
        // a slope of grass, showed as speckle); bare ground shaded by a material of its own
        // (the library's) chosen by its share.
        let bare = (1. - c.snow - c.ice).max(0.);
        let plain = g.materials.get(c.surface.index()).is_none_or(|m| m.is_none())
            && c.surface.rocky() == 0. && g.lava_tone(&i.point, c.surface) == 1.;
        let shares = [c.snow * (1. - c.snow_age), c.snow * c.snow_age, c.ice * (1. - c.blue), c.ice * c.blue, if plain { bare } else { 0. }];
        let total: f64 = shares.iter().sum();
        if bare < 1. && total > 0. && (plain || rand() >= bare) {
            let snow = |k: usize| (shares[k] > 0.).then(|| g.snow[k].bsdf(&i.point, &i.normal, Some(s)));
            let ice = |k: usize| (shares[2 + k] > 0.).then(|| g.ice[k].bsdf(&i.normal, Some(s)));
            let (snow, ice) = ([snow(0), snow(1)], [ice(0), ice(1)]);
            let ground = (shares[4] > 0.).then(|| crate::material::bsdf::OrenNayarBSDF { albedo: c.ground.as_reflectance(), normal: i.normal, sigma: GROUND_ROUGHNESS.to_radians() });
            let mut parts: Vec<(f64, &dyn crate::material::bsdf::BSDF)> = Vec::with_capacity(5);
            parts.extend(snow.iter().zip(&shares[0..2]).filter_map(|(b, &w)| Some((w / total, b.as_ref()? as &dyn crate::material::bsdf::BSDF))));
            parts.extend(ice.iter().zip(&shares[2..4]).filter_map(|(b, &w)| Some((w / total, b.as_ref()? as &dyn crate::material::bsdf::BSDF))));
            if let Some(b) = &ground { parts.push((shares[4] / total, b)); }
            return match parts.as_slice() {
                [(_, one)] => scatter_bsdf(*one, r, &i.point, s),
                _ => scatter_bsdf(&crate::material::bsdf::MixBSDF { parts: &parts }, r, &i.point, s),
            };
        }
        // Bare ground: its library material, or its colour; bare rock weathered at the
        // scales between the relief's and the material's own (`Ground::weathering`).
        // Bare rock shaded as broken into facets below what the mesh carries
        // (`Ground::rough_rock`): a face of a crag, smooth to the mesh's spacing and
        // shaded smoothly, looked moulded. (What covers the ground is chosen by the
        // surface's own normal, so snow and rock keep the crags' forms.)
        let weathered = c.surface.rocky();
        let rough;
        let at = if weathered > 0. {
            let n = g.rough_rock(&i.point, &i.normal, ROUGH_ROCK_AMOUNT * weathered);
            // (Not tilted past the ray's side of the surface.)
            rough = if n.dot(&r.rd) < 0. { Intersection { normal: n, ..*intersection } } else { *intersection };
            &rough
        } else { intersection };
        let mut sr = match g.materials.get(c.surface.index()).and_then(|m| m.as_deref()) {
            // With its own relief (a library preset's `"normal"`, the woods' crowns, lava's
            // ropes and clinker), which the trace takes from the material it finds at the hit
            // (`trace::shading`), and so never from one chosen here. (Not tilted past the
            // ray's side of the surface.)
            Some(m) => match m.shading_normal(at, s).filter(|n| (n.dot(&r.rd) < 0.) == (at.normal.dot(&r.rd) < 0.)) {
                Some(n) => m.scatter(r, &Intersection { normal: n, ..*at }, s),
                None => m.scatter(r, at, s),
            },
            None => scatter_bsdf(&crate::material::bsdf::OrenNayarBSDF { albedo: c.ground.as_reflectance(), normal: at.normal, sigma: GROUND_ROUGHNESS.to_radians() }, r, &i.point, s),
        };
        // (Its light sampled at the vertex is in `emit`, through the same albedo, so both
        // are scaled.) Lava's flows (`lava_tone`); rock weathered, greyed where pale
        // (weathered faces are rarely brighter than about a fifth from afar: drawn as
        // pale as fresh stone they looked like dirty snow), lichened where dark.
        let tone = g.lava_tone(&i.point, c.surface);
        if tone != 1. {
            sr.attenuate = sr.attenuate * tone;
            sr.emit = sr.emit * tone;
        }
        // Rock's hue mostly the cover's for its lithology (`Ground::stone`), and loose
        // ground's partly its biome's (`Bare::hue`), the preset's pattern of light and dark
        // kept: the presets are fitted to close-up scans each with its own colour, and a
        // sandstone cliff's stood orange against the grey of the same rock about it, a cold
        // desert's caliche salmon on its grey slopes.
        let pull = c.surface.hue();
        if weathered > 0. || pull > 0. {
            let hue = rock_hue(c.ground.as_reflectance(), sr.attenuate, pull);
            let f = if weathered > 0. {
                (1. + weathered * (g.weathering(&i.point) - 1.)) * palest_rock(sr.attenuate, weathered)
                    * g.lichen(&i.point, sr.attenuate, weathered) * fresh_scree(c.surface)
            } else { 1. };
            sr.attenuate = Color { rgb: sr.attenuate.rgb.component_mul(&hue) } * f;
            sr.emit = Color { rgb: sr.emit.rgb.component_mul(&hue) } * f;
        }
        sr
    }
}

/// How much of bare rock's hue is the cover's rather than its library material's
/// (`rock_hue`).
const ROCK_HUE: f64 = 0.7;
/// And loose ground's (`Bare::hue`).
const LOOSE_HUE: f64 = 0.5;

/// Factors on each channel of `albedo` taking `amount` of the way to the hue (the colour over
/// its luminance) of `cover`, its luminance kept; each within a factor of two.
fn rock_hue(cover: Color, albedo: Color, amount: f64) -> Vector3<f64> {
    let lum = |c: &Vector3<f64>| (0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z).max(1e-6);
    let (a, b) = (cover.rgb / lum(&cover.rgb), albedo.rgb / lum(&albedo.rgb));
    if amount <= 0. || b.min() <= 1e-6 { return Vector3::new(1., 1., 1.); }
    let ratio = a.zip_map(&b, |x, y| (x / y).clamp(0.5, 2.));
    // (Renormalised, so the luminance stays the material's.)
    let f = Vector3::new(1., 1., 1.) + (ratio - Vector3::new(1., 1., 1.)) * amount.min(1.);
    f / lum(&b.component_mul(&f)).max(1e-6)
}

/// The landscape's materials: water in its rivers and lakes, land elsewhere (the ground cover,
/// or the scene's own material).
/// Water drawn on the ground (rivers too narrow for the mesh to carve, from afar; ox-bows):
/// shaded as level water, its normal the local vertical rather than the ground's, so it
/// mirrors what is across it as the water would. (On the ground's own slopes the reflections
/// went into the hillside, and the water looked dark.)
pub struct FlatWater {
    pub water: PhysicalOcean,
    pub centre: Vector3<f64>,
}

impl MaterialModel for FlatWater {
    fn scatter(&self, r: &Ray, i: &Intersection, s: &Scene) -> ScatteredRay {
        self.water.scatter(r, &Intersection { normal: (i.point - self.centre).normalize(), ..*i }, s)
    }
    fn sun_glint(&self, r: &Ray, i: &Intersection, s: &Scene) -> Option<Color> {
        self.water.sun_glint(r, &Intersection { normal: (i.point - self.centre).normalize(), ..*i }, s)
    }    fn water(&self) -> Option<crate::material::model::Water> {
        self.water.water()
    }
}

pub struct LandscapeMedium {
    ground: Arc<Ground>,
    land: Box<dyn MaterialModel + Sync + Send>,
    /// Whether `land` is the ground's own cover (`Land`), rather than the scene's material.
    own: bool,
    /// An eruption in progress, its lava glowing (`terrain::eruption`).
    active: Option<crate::terrain::eruption::ActiveLava>,
    water: FlatWater,
    /// Rivers' beds, under water: sand, and gravel and coarser.
    beds: [Lambertian; 2],
    /// Foam on the swash.
    foam: Lambertian,
    /// The shore's sand, the library's beach sand, wet (dark and glossy, with ripples) where
    /// the swash has drained, and under its film of water, glassier still (the library's `wet`
    /// overlay).
    wet_sand: Box<dyn MaterialModel + Sync + Send>,
    film: Box<dyn MaterialModel + Sync + Send>,
    /// Their bars, bare beside the water: sand, and gravel and coarser (the material
    /// library's).
    bars: [Box<dyn MaterialModel + Sync + Send>; 2],
    /// Terminal lakes: shallow brine over a pale floor, greener and brighter than rivers.
    brine: PhysicalOcean,
}

impl LandscapeMedium {
    pub fn new(ground: Ground, material: Option<Box<dyn MaterialModel + Sync + Send>>) -> LandscapeMedium {
        LandscapeMedium::with_ground(Arc::new(ground), material)
    }

    /// As `new`, with ground shared with something else that reads it (a displaced patch's
    /// graphs).
    pub fn with_ground(ground: Arc<Ground>, material: Option<Box<dyn MaterialModel + Sync + Send>>) -> LandscapeMedium {
        let centre = ground.frame.centre();
        LandscapeMedium {
            own: material.is_none(),
            land: material.unwrap_or_else(|| Box::new(Land { ground: ground.clone() })),
            // Rivers are shallow and carry silt, sending back more green and brown than the sea.
            water: FlatWater { water: PhysicalOcean { water: Color::new(0.01, 0.018, 0.018), roughness: 0.004, center: Some(centre), foam: None, absorption: None, surf: None }, centre },
            brine: PhysicalOcean { water: Color::new(0.03, 0.07, 0.065), roughness: 0.003, center: Some(centre), foam: None, absorption: None, surf: None },
            active: None,
            ground,
            beds: [Lambertian { albedo: crate::textures::ColorTexture::Constant(bed_albedo(SAND_ALBEDO)) }, Lambertian { albedo: crate::textures::ColorTexture::Constant(bed_albedo(GRAVEL_ALBEDO)) }],
            foam: Lambertian { albedo: crate::textures::ColorTexture::Constant(Color::new(0.6, 0.6, 0.6)) },
            wet_sand: crate::scenefile::SceneFile::parse_material_definition(&wet_sand(), "wet_sand", &serde_json::Map::new()),
            film: crate::scenefile::SceneFile::parse_material_definition(
                &serde_json::json!({"type": "library", "name": "wet", "amount": 0.35, "over": wet_sand()}), "swash_film", &serde_json::Map::new()),
            bars: ["beach_sand", "river_gravel"].map(|name| crate::scenefile::SceneFile::parse_material_definition(&serde_json::json!({"type": "library", "name": name}), name, &serde_json::Map::new())),
        }
    }

    /// With `eruption`'s lava glowing on the ground cover.
    pub fn with_eruption(mut self, eruption: Arc<crate::terrain::eruption::Eruption>, seed: u64, sun_intensity: f64) -> LandscapeMedium {
        self.active = Some(crate::terrain::eruption::ActiveLava::new(eruption, Box::new(Land { ground: self.ground.clone() }), seed, sun_intensity));
        self
    }

    /// Whether its ground is shaded at vertices: only the ground's own cover, and not while an
    /// eruption's lava glows on it, which is the hit's own.
    fn bakes(&self) -> bool {
        self.own && self.active.is_none()
    }
}

/// The library's beach sand, all of it wet (its waterline, a scene height, far above).
fn wet_sand() -> serde_json::Value {
    serde_json::json!({"type": "library", "name": "beach_sand", "waterline": 1e9})
}

/// Dry sand and river gravel (cobbles of mixed rock), as albedos.
const SAND_ALBEDO: [f64; 3] = [0.55, 0.50, 0.40];
const GRAVEL_ALBEDO: [f64; 3] = [0.30, 0.28, 0.25];

/// A dry albedo wetted. A film of water over the grains turns back, by total internal
/// reflection at its surface, much of the light the grains scatter up, so it meets the grains
/// again and more of it is absorbed (Ångström's model, which Lekner and Dorf, "Why some things
/// are darker when wet", Applied Optics 27(7), 1988, doi:10.1364/AO.27.001278, extend). With x
/// the fraction of diffuse light the water's surface turns back (about 0.6 for water) and a the
/// grains' albedo, the light that escapes after any number of returns is a (1 - x) / (1 - a x).
/// Here the dry albedo stands in for a (to check against their paper, which also accounts for
/// the water changing the grains' own scattering); bright sand darkens by a third, dark gravel
/// by half, as wet sand and stones do.
fn bed_albedo(dry: [f64; 3]) -> Color {
    const X: f64 = 0.6;
    let wet = |a: f64| a * (1. - X) / (1. - a * X);
    Color::new(wet(dry[0]), wet(dry[1]), wet(dry[2]))
}

impl Medium for LandscapeMedium {
    fn eruption(&self) -> Option<&Arc<crate::terrain::eruption::Eruption>> { self.active.as_ref().map(|a| &a.eruption) }
    fn lights(&self) -> Vec<crate::light::Light> { self.active.as_ref().map_or_else(Vec::new, |a| a.lights()) }

    fn material_at(&self, pt: Vector3<f64>) -> &(dyn MaterialModel + Sync + Send) {
        if let Some(a) = &self.active && a.eruption.heat(&pt).is_some() { return a; }
        match self.ground.river_at(&pt) {
            RiverAt::Water => &self.water,
            RiverAt::Bed(grain) => &self.beds[(grain > 0.002) as usize],
            RiverAt::Bar(grain) => &*self.bars[(grain > 0.002) as usize],
            RiverAt::Swash(Swash::Lace) => &self.foam,
            RiverAt::Swash(Swash::Film) => &*self.film,
            RiverAt::Swash(Swash::Wet) => &*self.wet_sand,
            RiverAt::Land if self.ground.salt_lake(&pt) => &self.brine,
            RiverAt::Land => &*self.land,
        }
    }

    fn fields(&self) -> Option<&dyn crate::graph::Fields> { Some(&*self.ground) }

    fn ground(&self) -> Option<crate::material::model::GroundExport> {
        if !self.bakes() {
            return None;
        }
        let g = &self.ground;
        Some(crate::material::model::GroundExport {
            snow: [g.snow[0].albedo(), g.snow[1].albedo()],
            ice: [g.ice[0].albedo(), g.ice[1].albedo()],
            ice_index: crate::material::snow::ICE_REFRACTIVE_INDEX,
            ice_roughness: [g.ice[0].style.roughness.sqrt(), g.ice[1].style.roughness.sqrt()],
            water: self.water.water(),
            diffuse_sigma: GROUND_ROUGHNESS.to_radians(),
        })
    }

    /// Shaded from what its vertices' covers say, interpolated, as `Land::scatter` shades from
    /// the cover at the hit: one of water, snow, ice or bare ground, by their shares; bare ground
    /// a plastic for its coated share, else Lambertian, of its baked parameters.
    fn scatter_covered(&self, r: &Ray, i: &Intersection, c: &crate::material::model::Covered, s: &Scene) -> Option<ScatteredRay> {
        if !self.bakes() {
            return None;
        }
        if c.water > 0. && rand() < c.water {
            let water: &dyn MaterialModel = if self.ground.salt_lake(&i.point) { &self.brine } else { &self.water };
            return Some(water.scatter(r, i, s));
        }
        let facing = &i.facing(r);
        let g = &self.ground;
        // The bare ground's relief (`Covered::tilt`), on the ray's side of the surface (and not
        // tilted past it, as `Land::scatter` keeps it).
        let relief = || {
            let side = if facing.normal.dot(&i.normal) < 0. { -1. } else { 1. };
            let n = crate::material::model::tilted(&facing.normal, &(c.tilt * side));
            if n.dot(&r.rd) < 0. { Intersection { normal: n, ..*facing } } else { *facing }
        };
        Some(match crate::material::snow::pick(&[(1. - c.snow - c.ice).max(0.), c.snow, c.ice]) {
            1 => scatter_bsdf(&g.snow[(rand() < c.snow_age) as usize].bsdf(&facing.point, &facing.normal, Some(s)), r, &facing.point, s),
            2 => scatter_bsdf(&g.ice[(rand() < c.blue) as usize].bsdf(&facing.normal, Some(s)), r, &facing.point, s),
            _ => {
                let b = &c.bare;
                let bumped = relief();
                if b.coat > 0. && rand() < b.coat {
                    crate::material::plastic::Plastic { albedo: b.albedo.into(), refractive_index: b.refractive_index, roughness: b.roughness, roughness_map: None }.scatter(r, &bumped, s)
                } else {
                    // Rough and matte, as `Land::scatter` draws it (rock's facets and weathering
                    // baked, `Ground::bake`).
                    let bsdf = crate::material::bsdf::OrenNayarBSDF { albedo: b.albedo.as_reflectance(), normal: bumped.normal, sigma: GROUND_ROUGHNESS.to_radians() };
                    scatter_bsdf(&bsdf, r, &facing.point, s)
                }
            },
        })
    }

    /// The ground's cover (`Ground::bake`), wet where a river or lake is: only for the
    /// landscape's own ground, not a scene's material in its place.
    fn bake_at(&self, i: &Intersection, s: &Scene) -> Option<crate::material::model::Covered> {
        self.bake_landscape(i, s, BAKE_SAMPLES)
    }

    fn bake_coarse_at(&self, i: &Intersection, s: &Scene) -> Option<crate::material::model::Covered> {
        self.bake_landscape(i, s, COARSE_BAKE_SAMPLES)
    }
}

impl LandscapeMedium {
    /// `bake_at` from `samples` evaluations of the cover (`Ground::bake_with`).
    fn bake_landscape(&self, i: &Intersection, s: &Scene, samples: u32) -> Option<crate::material::model::Covered> {
        if !self.bakes() {
            return None;
        }
        let mut c = self.ground.bake_with(i, s, samples);
        if self.ground.wet(&i.point) || self.ground.salt_lake(&i.point) {
            c.water = 1.;
        }
        Some(c)
    }
}

/// Where a river crosses the edge of a patch nested in another, as one of the two simulations
/// draws it (`Relief::river_seams`).
#[cfg(test)]
#[derive(Clone, Copy, Debug)]
pub struct Crossing {
    /// The finer patch's tangent coordinates, metres.
    pub p: [f64; 2],
    /// Flowing into the finer patch (or, for the finer patch's own rivers, starting at its edge).
    pub inward: bool,
    pub half: f64,
    pub discharge: f64,
    /// The water's level, if levelled there.
    pub level: Option<f64>,
    /// The simulation's bed there, metres: below the sea's level, a river running out to sea
    /// past the edge, which a finer patch reaching the coast first needn't match.
    pub bed: f64,
}

/// How the rivers of each patch meet those of the patch around it at its edge, where the
/// drawing hands over from one to the other (`Layer::contains`): see `Relief::river_seams`.
#[cfg(test)]
pub struct Seam {
    /// The two layers' cell spacings, finer first.
    pub spacings: (f64, f64),
    /// The coarser patch's rivers crossing the finer one's edge, each with its partner among the
    /// finer patch's (`fine`), if one is within `REACH` coarse cells: its index there and the
    /// distance between them.
    pub coarse: Vec<(Crossing, Option<(usize, f64)>)>,
    /// The finer patch's rivers that end (or start) within 2 of its cells of its edge.
    pub fine: Vec<Crossing>,
    /// Along the edge, every `step` metres: the surface's jump across it (just inside less just
    /// outside, metres), whether a river is within its cleared floor on either side, and whether
    /// one side is a river's water and the other not.
    pub jumps: Vec<(f64, bool, bool)>,
    pub step: f64,
    /// How many river courses each patch has, finer first.
    pub courses: (usize, usize),
    /// The largest jumps: where (the finer patch's coordinates), the heights just inside and
    /// just outside, and whether each side's cell is the sea.
    pub worst: Vec<([f64; 2], f64, f64, bool, bool)>,
    /// At the largest jumps: the large-scale surface (`Relief::base`) and how much is bare,
    /// steep rock (`Relief::rocky`), inside and outside.
    pub diag: Vec<([f64; 2], f64, f64, f64, f64)>,
}

#[cfg(test)]
impl Seam {
    /// How far apart, in coarse cells, two crossings may be and still be one river's.
    pub const REACH: f64 = 2.;
}

#[cfg(test)]
impl std::fmt::Display for Seam {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let (fs, cs) = self.spacings;
        writeln!(f, "Seam between the {} m patch and the {} m one around it:", fs, cs)?;
        writeln!(f, "  river courses: {} in the fine patch, {} in the coarse one", self.courses.0, self.courses.1)?;
        let matched: Vec<_> = self.coarse.iter().filter_map(|(c, m)| m.map(|(k, d)| (c, &self.fine[k], d))).collect();
        writeln!(f, "  the coarse patch's rivers crossing the edge: {} ({} in, {} out), {} with a fine river within {} coarse cells",
            self.coarse.len(), self.coarse.iter().filter(|c| c.0.inward).count(), self.coarse.iter().filter(|c| !c.0.inward).count(),
            matched.len(), Seam::REACH)?;
        writeln!(f, "  the fine patch's rivers reaching its edge: {} ({} starting there, {} ending there)",
            self.fine.len(), self.fine.iter().filter(|c| c.inward).count(), self.fine.iter().filter(|c| !c.inward).count())?;
        writeln!(f, "  {:>3} {:>9} {:>9} {:>7} {:>10} {:>10} {:>7} {:>8} {:>7}", "", "x", "z", "offset", "Q coarse", "Q fine", "w ratio", "dlevel", "bed")?;
        for (c, m) in &self.coarse {
            let dir = if c.inward { "in" } else { "out" };
            match m {
                Some((k, d)) => {
                    let n = &self.fine[*k];
                    let dl = c.level.zip(n.level).map_or("-".to_string(), |(a, b)| format!("{:.1}", b - a));
                    writeln!(f, "  {:>3} {:>9.0} {:>9.0} {:>7.0} {:>10.2} {:>10.2} {:>7.2} {:>8} {:>7.0}", dir, c.p[0], c.p[1], d, c.discharge, n.discharge, n.half / c.half, dl, c.bed)?;
                }
                None => writeln!(f, "  {:>3} {:>9.0} {:>9.0} {:>7} {:>10.2} {:>10} {:>7} {:>8} {:>7.0}{}", dir, c.p[0], c.p[1], "none", c.discharge, "-", "-", "-", c.bed,
                    if c.bed < 0. { " at sea" } else { "" })?,
            }
        }
        let smallest = self.coarse.iter().map(|c| c.0.discharge).fold(f64::INFINITY, f64::min);
        let taken: std::collections::HashSet<usize> = self.coarse.iter().filter_map(|(_, m)| m.map(|(k, _)| k)).collect();
        let orphans: Vec<&Crossing> = self.fine.iter().enumerate().filter(|(k, _)| !taken.contains(k)).map(|(_, c)| c).collect();
        writeln!(f, "  fine rivers at the edge with no coarse partner: {}, {} of them carrying more than the smallest coarse crossing ({:.2} m³/s)",
            orphans.len(), orphans.iter().filter(|c| c.discharge > smallest).count(), smallest)?;
        if !matched.is_empty() {
            let mut offsets: Vec<f64> = matched.iter().map(|m| m.2).collect();
            offsets.sort_by(f64::total_cmp);
            let mut ratios: Vec<f64> = matched.iter().map(|(c, n, _)| n.discharge / c.discharge.max(1e-9)).collect();
            ratios.sort_by(f64::total_cmp);
            writeln!(f, "  matched offset: median {:.0} m ({:.2} fine cells), max {:.0} m; fine/coarse discharge: median {:.2}, min {:.2}, max {:.2}",
                offsets[offsets.len() / 2], offsets[offsets.len() / 2] / fs, offsets[offsets.len() - 1],
                ratios[ratios.len() / 2], ratios[0], ratios[ratios.len() - 1])?;
        }
        let stats = |keep: &dyn Fn(&(f64, bool, bool)) -> bool| {
            let mut j: Vec<f64> = self.jumps.iter().filter(|x| keep(x)).map(|x| x.0.abs()).collect();
            j.sort_by(f64::total_cmp);
            if j.is_empty() { return "none".to_string(); }
            let q = |p: f64| j[((j.len() - 1) as f64 * p).round() as usize];
            format!("{} points, |jump| median {:.2} m, 90% {:.2} m, 99% {:.2} m, max {:.2} m", j.len(), q(0.5), q(0.9), q(0.99), q(1.))
        };
        writeln!(f, "  the surface across the edge, every {:.0} m:", self.step)?;
        writeln!(f, "    away from rivers: {}", stats(&|x| !x.1))?;
        writeln!(f, "    near rivers:      {}", stats(&|x| x.1))?;
        writeln!(f, "    water on one side only: {} points", self.jumps.iter().filter(|x| x.2).count())?;
        writeln!(f, "  the largest jumps:")?;
        for (p, a, b, sa, sb) in &self.worst {
            writeln!(f, "    at [{:.0}, {:.0}]: inside {:.1} m{}, outside {:.1} m{}; base {:.1} / {:.1}, rocky {:.2} / {:.2}", p[0], p[1], a, if *sa { " (sea)" } else { "" }, b, if *sb { " (sea)" } else { "" },
                self.diag.iter().find(|x| x.0 == *p).map_or(0., |x| x.1), self.diag.iter().find(|x| x.0 == *p).map_or(0., |x| x.2),
                self.diag.iter().find(|x| x.0 == *p).map_or(0., |x| x.3), self.diag.iter().find(|x| x.0 == *p).map_or(0., |x| x.4))?;
        }
        Ok(())
    }
}

#[cfg(test)]
impl Relief {
    /// How each patch's rivers meet the rivers of the patch around it where the drawing hands
    /// over from one to the other, at its edge: which cross there on each side and how far
    /// apart, how much water each carries, and how far the surface (with detail down to
    /// `local` metres, the river channels carved as a mesh that fine would) steps across the
    /// edge. The globe has no rivers, so the coarsest patch has no seam.
    pub fn river_seams(&self, local: f64, min_width: f64) -> Vec<Seam> {
        use crate::terrain::rivers::{patch_dir, Course};
        let mut seams = vec![];
        for k in 0..self.layers.len().saturating_sub(1) {
            let (fine, coarse) = (&self.layers[k], &self.layers[k + 1]);
            let (Some(fr), Some(cr)) = (&fine.rivers, &coarse.rivers) else { continue };
            let half = fine.half();
            let to_fine = |l: &Layer, p: [f64; 2]| fine.tangent(&patch_dir(&l.domain, p)).map(|(x, z)| [x, z]);
            let to_coarse = |p: [f64; 2]| coarse.tangent(&patch_dir(&fine.domain, p)).map(|(x, z)| [x, z]);
            let inside = |p: [f64; 2]| p[0].abs().max(p[1].abs()) < half;
            let level = |l: &Layer, q: [f64; 2]| l.rivers.as_ref()?.carve.get()?.level(q, 0.).map(|v| v.0);
            // The coarse patch's rivers crossing the edge, segment by segment.
            let mut crossings = vec![];
            for c in &cr.courses {
                for w in c.nodes.windows(2) {
                    let (Some(a), Some(b)) = (to_fine(coarse, w[0].p), to_fine(coarse, w[1].p)) else { continue };
                    if inside(a) == inside(b) { continue; }
                    // Where along the segment it leaves the square: by bisection.
                    let (mut lo, mut hi) = (0., 1.);
                    for _ in 0..40 {
                        let m = 0.5 * (lo + hi);
                        let p = [a[0] + (b[0] - a[0]) * m, a[1] + (b[1] - a[1]) * m];
                        if inside(p) == inside(a) { lo = m } else { hi = m }
                    }
                    let t = 0.5 * (lo + hi);
                    let lerp = |x: f64, y: f64| x + (y - x) * t;
                    let q = [lerp(w[0].p[0], w[1].p[0]), lerp(w[0].p[1], w[1].p[1])];
                    crossings.push(Crossing {
                        p: [lerp(a[0], b[0]), lerp(a[1], b[1])], inward: !inside(a),
                        half: lerp(w[0].half, w[1].half), discharge: lerp(w[0].discharge, w[1].discharge), level: level(coarse, q), bed: lerp(w[0].bed, w[1].bed),
                    });
                }
            }
            // The fine patch's rivers that reach its edge: their ends within 1.5 cells of it.
            let near_edge = |p: [f64; 2]| half - p[0].abs().max(p[1].abs()) < 2. * fine.spacing;
            let end = |c: &Course, j: usize, inward: bool| {
                let n = &c.nodes[j];
                near_edge(n.p).then(|| Crossing { p: n.p, inward, half: n.half, discharge: n.discharge, level: level(fine, n.p), bed: n.bed })
            };
            let ends: Vec<Crossing> = fr.courses.iter()
                .flat_map(|c| [end(c, 0, true), end(c, c.nodes.len() - 1, false)]).flatten().collect();
            let reach = Seam::REACH * coarse.spacing;
            let coarse_matched = crossings.into_iter().map(|c| {
                let m = ends.iter().enumerate().filter(|(_, e)| e.inward == c.inward)
                    .map(|(i, e)| (i, crate::terrain::rivers::dist(e.p, c.p)))
                    .filter(|m| m.1 < reach).min_by(|a, b| a.1.total_cmp(&b.1));
                (c, m)
            }).collect();
            // The surface just inside and just outside the edge, all the way round.
            let step = fine.spacing / 4.;
            let eps = 0.25;
            let mut points = vec![];
            let count = (2. * half / step).floor() as usize;
            for side in 0..4 {
                for i in 0..count {
                    let t = -half + (i as f64 + 0.5) * step;
                    let (p, n) = match side {
                        0 => ([half, t], [-1., 0.]),
                        1 => ([-half, t], [1., 0.]),
                        2 => ([t, half], [0., -1.]),
                        _ => ([t, -half], [0., 1.]),
                    };
                    points.push(([p[0] + n[0] * eps, p[1] + n[1] * eps], [p[0] - n[0] * eps, p[1] - n[1] * eps]));
                }
            }
            use rayon::prelude::*;
            let sampled: Vec<Option<(f64, f64, bool, bool, bool, bool)>> = points.par_iter().map(|&(pin, pout)| {
                let (din, dout) = (patch_dir(&fine.domain, pin), patch_dir(&fine.domain, pout));
                // Only where the drawing does hand over between these two.
                let at = |d: &Vector3<f64>| self.layers.iter().position(|l| l.contains(d));
                if at(&din) != Some(k) || at(&dout) != Some(k + 1) { return None; }
                let h = |d: &Vector3<f64>| self.height(d, &self.slope(d), local);
                let qout = to_coarse(pout)?;
                // As far as a river's valley floor reaches (`Relief::base`: a cell of its layer).
                let near = |r: &crate::terrain::rivers::Rivers, q, spacing: f64| r.skeleton.nearest(q)
                    .is_some_and(|n| n.edge < crate::terrain::rivers::cleared(n.half).max(spacing));
                let wet = |l: &Layer, q| l.rivers.as_ref().and_then(|r| r.carve.get()?.level(q, min_width)).is_some();
                let sea = |l: &Layer, d: &Vector3<f64>| l.sea[l.domain.cell_at(d)];
                Some((h(&din), h(&dout), near(fr, pin, fine.spacing) || near(cr, qout, coarse.spacing), wet(fine, pin) != wet(coarse, qout), sea(fine, &din), sea(coarse, &dout)))
            }).collect();
            let jumps = sampled.iter().flatten().map(|s| (s.0 - s.1, s.2, s.3)).collect();
            let mut worst: Vec<([f64; 2], f64, f64, bool, bool)> = points.iter().zip(&sampled)
                .filter_map(|(p, s)| s.map(|s| (p.0, s.0, s.1, s.4, s.5))).collect();
            worst.sort_by(|a, b| (b.1 - b.2).abs().total_cmp(&(a.1 - a.2).abs()));
            worst.truncate(8);
            let diag = worst.iter().map(|w| {
                let n = if w.0[0].abs() > w.0[1].abs() { [-w.0[0].signum(), 0.] } else { [0., -w.0[1].signum()] };
                let (din, dout) = (patch_dir(&fine.domain, [w.0[0] + n[0] * eps, w.0[1] + n[1] * eps]), patch_dir(&fine.domain, [w.0[0] - n[0] * eps, w.0[1] - n[1] * eps]));
                (w.0, self.base(&din), self.base(&dout), self.rocky(&din, &self.slope(&din)), self.rocky(&dout, &self.slope(&dout)))
            }).collect();
            seams.push(Seam { spacings: (fine.spacing, coarse.spacing), coarse: coarse_matched, fine: ends, jumps, step,
                courses: (fr.courses.len(), cr.courses.len()), worst, diag });
        }
        seams
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_the_sea_is_what_joins_the_sea_around() {
        // A coarse patch, land but for a strip of sea along its west side, and a fine patch
        // in it reaching the strip; the fine one below sea level in a channel from its west
        // edge and in a pocket inland, both sea at its time zero.
        let params = TerrainParams::default();
        let radius = 6.371e6;
        let mut coarse = Terrain::new(Domain::patch(40., 10., 16, 1000., radius), params.clone());
        let mut fine = Terrain::new(Domain::patch(40., 10., 16, 500., radius), params);
        let n = 16;
        for k in 0..coarse.domain.len() { coarse.bed[k] = if k % n < 5 { -20. } else { 30. }; }
        for k in 0..fine.domain.len() { fine.bed[k] = 30.; }
        for i in 0..6 { fine.bed[8 * n + i] = -5.; }
        for i in 10..13 { for j in 10..13 { fine.bed[j * n + i] = -5.; } }
        fine.sea = fine.bed.iter().map(|&b| b < 0.).collect();
        coarse.sea = coarse.bed.iter().map(|&b| b < 0.).collect();
        let theirs = sea(&coarse, None);
        assert!(theirs[5 * n] && !theirs[5 * n + 5]);
        let ours = sea(&fine, Some((&coarse.domain, &theirs)));
        assert!(ours[8 * n] && ours[8 * n + 5], "the channel joined to the sea isn't sea");
        assert!(!ours[11 * n + 11], "the pocket inland is sea");
        assert!(!ours[3 * n + 3], "land is sea");
    }

    #[test]
    fn test_rock_gullies_are_continuous() {
        // Bare steep rock far above the trees, couloired and cragged: its relief, sampled every
        // 2 cm across and down the slope, never steps (a change many times the last), as it did
        // by metres where the gullies' lattice points came in and out of their neighbourhood.
        let mut params = TerrainParams::default();
        params.planet.radius = 6.36e6;
        let planet = Planet::new(params.planet.clone());
        let (lat, lon) = (20., 10.);
        let mut t = Terrain::new(Domain::patch(lat, lon, 16, 1000., params.planet.radius), params.clone());
        let n = t.domain.len();
        t.bed = (0..n).map(|k| 3000. + 600. * (k % 16) as f64).collect();
        let r = Relief::new(Arc::new(vec![Layer::new(t, 0., &Default::default())]), &planet, params.planet.radius, 0.3, 100.)
            .with_climate(None, Some(0.));
        let frame = Frame::new(lat, lon, params.planet.radius, 1.);
        let d = frame.dir(0., 1000.);
        assert!(r.rocky(&d, &r.slope(&d)) > 0.5);
        for (dx, dz) in [(1., 0.), (0., 1.), (0.6, 0.8)] {
            let step = 0.02;
            let (mut steps, mut last) = (vec![], None);
            for k in 0..30000 {
                let s = -300. + step * k as f64;
                let d = frame.dir(s * dx, 1000. + s * dz);
                let h = r.detail(&d, &r.slope(&d), 1.);
                if let Some((before, change)) = last {
                    let now: f64 = h - before;
                    let change: f64 = change;
                    if now.abs() > 0.02 && now.abs() > 4. * change.abs() { steps.push((s, now)); }
                    last = Some((h, now));
                } else {
                    last = Some((h, 0.));
                }
            }
            assert!(steps.is_empty(), "along ({}, {}) the relief steps at {:?}", dx, dz, &steps[..steps.len().min(5)]);
        }
    }

    #[test]
    fn test_rock_takes_its_lithologys_hue_keeping_its_lightness() {
        let lum = |c: Vector3<f64>| 0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z;
        // An orange preset over grey rock: greyer, as light as it was.
        let (grey, orange) = (Color::new(0.2, 0.2, 0.2), Color::new(0.45, 0.25, 0.12));
        let f = rock_hue(grey, orange, 1.);
        let out = orange.rgb.component_mul(&f);
        assert!((lum(out) - lum(orange.rgb)).abs() < 1e-9, "{} vs {}", lum(out), lum(orange.rgb));
        assert!(out.x / out.z < 0.6 * orange.rgb.x / orange.rgb.z, "{:?}", out);
        // None of it, and nothing changes; already the hue, and nothing changes.
        assert_eq!(rock_hue(grey, orange, 0.), Vector3::new(1., 1., 1.));
        assert!((rock_hue(orange * 0.5, orange, 1.) - Vector3::new(1., 1., 1.)).norm() < 1e-9);
    }

    /// Every kind of bare ground is its own index, and names a material the library has.
    #[test]
    fn test_every_kind_of_bare_ground_is_in_the_library() {
        let names = crate::material::library::names();
        for k in 0..Bare::COUNT {
            let b = Bare::from_index(k);
            assert_eq!(b.index(), k);
            if let Some(name) = b.library() {
                assert!(names.contains(&name), "{:?}: no preset {}", b, name);
            }
        }
    }
    use crate::terrain::simulation::TerrainParams;

    fn frame() -> Frame { Frame::new(45., 7., 6.36e6, 1.) }

    #[test]
    fn test_the_shoreface_takes_deans_profile() {
        // Dean's A for 0.2 mm sand is the tabulated 0.1 m^(1/3); coarser sand, steeper.
        assert!((dean_a(0.2) - 0.097).abs() < 0.002, "{}", dean_a(0.2));
        assert!(dean_a(1.) > dean_a(0.3));
        // On a 1:16 ramp, drawn 1 m deep 16 m out: Dean's 0.118 × 16^(2/3) = 0.75 m.
        let s = 1. / 16.;
        assert!((shoreface(-1., s) + 0.749).abs() < 0.01, "{}", shoreface(-1., s));
        // The shoreline stays, the land is untouched, and the profile deepens offshore, back to
        // the drawn floor beyond twice the depth of closure.
        assert_eq!(shoreface(0., s), 0.);
        assert_eq!(shoreface(5., s), 5.);
        let profile: Vec<f64> = (1..40).map(|k| shoreface(-0.5 * k as f64, s)).collect();
        assert!(profile.windows(2).all(|w| w[1] < w[0]), "{:?}", profile);
        assert_eq!(shoreface(-17., s), -17.);
        // Never deeper than drawn: a gentle drawn floor stays as it is.
        assert_eq!(shoreface(-0.2, 0.001), -0.2);
    }

    #[test]
    fn test_water_wicks_higher_in_finer_beds() {
        // Jurin's law over 0.5 mm sand (pores 0.1 mm): about 15 cm; over 5 cm gravel, 1.5 mm.
        assert!((capillary_rise(0.0005) - 0.149).abs() < 0.002, "{}", capillary_rise(0.0005));
        assert!(capillary_rise(0.05) < 0.002);
    }

    #[test]
    fn test_site_is_the_scene_origin_and_the_planet_curves_away() {
        let f = frame();
        let o = f.to_scene(&f.dir(0., 0.), 0.);
        assert!(o.norm() < 1e-6, "{:?}", o);
        // East is +x, north is -z, and 100 km away the ground has dropped by d² / 2R.
        let e = f.to_scene(&f.dir(100_000., 0.), 0.);
        assert!(e.x > 99_000. && (e.y + 100_000f64.powi(2) / (2. * 6.36e6)).abs() < 10., "{:?}", e);
        let n = f.to_scene(&f.dir(0., 1000.), 0.);
        assert!(n.z < -999., "{:?}", n);
        let up = f.to_scene(&f.dir(0., 0.), 2000.);
        assert!((up - Vector3::new(0., 2000., 0.)).norm() < 1e-6);
    }

    #[test]
    fn test_on_planet_inverts_to_scene() {
        let f = frame();
        let d = f.dir(12_345., -6_789.);
        let p = f.to_scene(&d, 1234.);
        let (d2, h) = f.on_planet(&p);
        assert!((d2 - d).norm() < 1e-12 && (h - 1234.).abs() < 1e-6);
        let (x, z) = f.tangent(&d2);
        assert!((x - 12_345.).abs() < 1e-6 && (z + 6_789.).abs() < 1e-6);
    }

    #[test]
    fn test_catmull_rom_passes_through_its_points() {
        assert_eq!(catmull_rom(1., 2., 4., 8., 0.), 2.);
        assert!((catmull_rom(1., 2., 4., 8., 1.) - 4.).abs() < 1e-12);
        // And reproduces a straight line.
        assert!((catmull_rom(0., 1., 2., 3., 0.3) - 1.3).abs() < 1e-12);
    }

    fn layers() -> (Planet, Arc<Vec<Layer>>, (f64, f64)) {
        let mut params = TerrainParams::default();
        params.planet.radius = 6.36e6;
        let planet = Planet::new(params.planet.clone());
        let (lat, lon) = planet.most_mountainous(2000);
        let fine = Terrain::new(Domain::patch(lat, lon, 16, 1000., params.planet.radius), params.clone());
        let coarse = Terrain::new(Domain::patch(lat + 0.01, lon, 16, 4000., params.planet.radius), params.clone());
        let globe = Terrain::new(Domain::sphere(16, params.planet.radius), params);
        (planet, Arc::new(vec![Layer::new(fine, 0., &Default::default()), Layer::new(coarse, 0., &Default::default()), Layer::new(globe, 0., &Default::default())]), (lat, lon))
    }

    #[test]
    fn test_a_vertex_bakes_alike_wherever_it_is_baked() {
        // The cover's averaged shares and the bare ground's parameters, its library materials
        // included, for shading at vertices: in range, and the same baked on any thread in any
        // order (the cover's numbers are the point's own, not the thread's).
        let (_, layers, (lat, lon)) = layers();
        let frame = Frame::new(lat, lon, 6.36e6, 1.);
        let ground = Ground::new(layers, None, GlacierParams::default(), 0., 3, frame.clone(), &SceneryParams::default());
        let s = crate::scenefile::SceneFile::from_string(r#"{ "camera": { "location": [0, 1, -5], "lookat": [0, 0, 0], "up": [0, 1, 0], "angle": 0.5 },
            "materials": { "m": { "type": "lambertian", "albedo": [0.5, 0.5, 0.5] } },
            "objects": [ { "type": "sphere", "location": [0, 0, 0], "radius": 1, "material": "m" } ] }"#.to_string());
        let object = &s.objects.items()[0];
        let points: Vec<(Vector3<f64>, Vector3<f64>)> = (0..64).map(|k| {
            let (x, z) = ((k % 8) as f64 * 1700. - 6000., (k / 8) as f64 * 1700. - 6000.);
            let d = frame.dir(x, z);
            let up = (frame.to_scene(&d, 1.) - frame.to_scene(&d, 0.)).normalize();
            // Level, and steep, where the rock shows.
            let normal = if k % 2 == 0 { up } else { (up + Vector3::new(1., 0., 0.)).normalize() };
            (frame.to_scene(&d, 500. + 40. * k as f64), normal)
        }).collect();
        let bake = |&(point, normal): &(Vector3<f64>, Vector3<f64>)| {
            let i = Intersection { dist: 1., point, normal, face: 0, object, part: 0 };
            ground.bake(&i, &s)
        };
        let here: Vec<_> = points.iter().map(bake).collect();
        let elsewhere: Vec<_> = { use rayon::prelude::*; points.par_iter().rev().map(bake).collect::<Vec<_>>().into_iter().rev().collect() };
        assert_eq!(here, elsewhere);
        for c in &here {
            assert!(c.snow >= 0. && c.ice >= 0. && c.snow + c.ice <= 1. + 1e-9 && (0. ..=1.).contains(&c.snow_age) && (0. ..=1.).contains(&c.blue), "{:?}", c);
            assert!(c.bare.albedo.rgb.iter().all(|a| (0. ..=1.).contains(a)) && (0. ..=1.).contains(&c.bare.coat), "{:?}", c);
        }
        // None shows coated rock: the landscape's ground is matte, its library plastics drawn
        // diffuse (`weathered`).
        assert!(here.iter().all(|c| c.bare.coat == 0.), "coated rock among {:?}", here.iter().map(|c| c.bare.coat).collect::<Vec<_>>());
    }

    #[test]
    fn test_every_ground_material_bakes_to_what_its_hits_average() {
        // Each kind of bare ground's library material bakes (one that didn't was drawn in the
        // cover's plain colour wherever the ground was shaded at its vertices, in rings about
        // the camera), to about the mean of what its hits reflect over the same ground.
        let (_, layers, (lat, lon)) = layers();
        let frame = Frame::new(lat, lon, 6.36e6, 1.);
        let ground = Ground::new(layers, None, GlacierParams::default(), 0., 3, frame, &SceneryParams::default());
        let s = crate::scenefile::SceneFile::from_string(r#"{ "camera": { "location": [0, 1, -5], "lookat": [0, 0, 0], "up": [0, 1, 0], "angle": 0.5 },
            "materials": { "m": { "type": "lambertian", "albedo": [0.5, 0.5, 0.5] } },
            "objects": [ { "type": "sphere", "location": [0, 0, 0], "radius": 1, "material": "m" } ] }"#.to_string());
        let object = &s.objects.items()[0];
        let lum = |c: Color| 0.2126 * c.rgb.x + 0.7152 * c.rgb.y + 0.0722 * c.rgb.z;
        let mut rng = crate::geometry::Pcg32::new(5, 1);
        crate::geometry::seed_rand(2, 3);
        let mut far = Vec::new();
        for (k, m) in ground.materials.iter().enumerate() {
            let Some(m) = m.as_deref() else { continue };
            let (mut baked, mut hits) = (0., 0.);
            let n = 2000;
            for _ in 0..n {
                let point = Vector3::new(rng.next_f64() * 8. - 4., 0., rng.next_f64() * 8. - 4.);
                let i = Intersection { dist: 1., point, normal: Vector3::y(), face: 0, object, part: 0 };
                let b = m.bake(&i, &s).unwrap_or_else(|| panic!("{:?} doesn't bake", Bare::from_index(k)));
                let r = Ray { ro: point + Vector3::new(0.3, 2., 0.), rd: Vector3::new(-0.3, -2., 0.).normalize() };
                // Shaded at a vertex as `scatter_covered` shades bare ground.
                baked += lum(if rand() < b.coat {
                    crate::material::plastic::Plastic { albedo: b.albedo.into(), refractive_index: b.refractive_index, roughness: b.roughness, roughness_map: None }.scatter(&r, &i, &s).attenuate
                } else {
                    let at_vertex = crate::material::bsdf::OrenNayarBSDF { albedo: b.albedo.as_reflectance(), normal: i.normal, sigma: GROUND_ROUGHNESS.to_radians() };
                    scatter_bsdf(&at_vertex, &r, &point, &s).attenuate
                });
                let i = Intersection { dist: 2., ..i };
                // (Unbumped: a vertex stands for its relief as the surface, `BumpedMaterial::bake`,
                // and scree's stones tilted towards the view reflect a sixth more from above.)
                hits += lum(m.scatter(&r, &i, &s).attenuate);
            }
            let (baked, hits) = (baked / n as f64, hits / n as f64);
            if (baked / hits - 1.).abs() >= 0.15 { far.push(format!("{:?}: baked {:.3}, hits {:.3}", Bare::from_index(k), baked, hits)); }
        }
        assert!(far.is_empty(), "{:?}", far);
    }

    #[test]
    fn test_dunes_fade_in_with_the_sand() {
        // Sand thickening from nothing across a patch: the dunes' relief changes by no more
        // than their slopes allow from one metre to the next, even where the sand begins.
        let mut params = TerrainParams::default();
        params.planet.radius = 6.36e6;
        let planet = Planet::new(params.planet.clone());
        let (lat, lon) = (20., 10.);
        let mut t = Terrain::new(Domain::patch(lat, lon, 16, 1000., params.planet.radius), params.clone());
        let n = t.domain.len();
        let east: Vec<f64> = (0..n).map(|k| (k % 16) as f64).collect();
        t.sediment = east.iter().map(|x| (x - 6.).max(0.) * 0.5).collect();
        t.sand = t.sediment.clone();
        t.wind = (0., 1.);
        let relief = Relief::new(Arc::new(vec![Layer::new(t, 0., &Default::default())]), &planet, params.planet.radius, 0., 1000.);
        let frame = Frame::new(lat, lon, params.planet.radius, 1.);
        // Across the wind (which blows north), from no sand to several metres.
        for row in 0..8 {
            let z = -2000. + 500. * row as f64;
            let h: Vec<f64> = (0..5000).map(|k| relief.dunes(&frame.dir(-3500. + k as f64, z), 5.)).collect();
            let steepest = h.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f64::max);
            assert!(steepest < 0.3, "row {}: a step of {} m", row, steepest);
        }
    }

    #[test]
    fn test_relief_larger_than_the_vertices_bakes() {
        // The woods' crowns and lava's lobes, metres across, baked at vertices a metre apart
        // and their tilts interpolated between them, light the ground under a low sun as their
        // own normals at each hit do: as bright, with as much contrast, and crown by crown.
        // (Baked flat, they were the surface's normal: no contrast at all.)
        let (_, layers, (lat, lon)) = layers();
        let frame = Frame::new(lat, lon, 6.36e6, 1.);
        let ground = Ground::new(layers, None, GlacierParams::default(), 0., 3, frame, &SceneryParams::default());
        let s = crate::scenefile::SceneFile::from_string(r#"{ "camera": { "location": [0, 30, -60], "lookat": [20, 0, 20], "up": [0, 1, 0], "angle": 0.5 },
            "materials": { "m": { "type": "lambertian", "albedo": [0.5, 0.5, 0.5] } },
            "objects": [ { "type": "sphere", "location": [0, -1000, 0], "radius": 1, "material": "m" } ] }"#.to_string());
        let object = &s.objects.items()[0];
        let sun = Vector3::new(0.7, 0.35, 0.3).normalize();
        let lit = |n: &Vector3<f64>| n.dot(&sun).max(0.);
        let at = |x: f64, z: f64| Intersection { dist: 1., point: Vector3::new(x, 0., z), normal: Vector3::y(), face: 0, object, part: 0 };
        for kind in [Bare::Woods, Bare::Pahoehoe] {
            let m = ground.materials[kind.index()].as_deref().expect("a material");
            let tilt = |x: f64, z: f64| m.baked_normal(&at(x, z), &s).map_or(Vector3::zeros(), |n| crate::material::model::tilt(&Vector3::y(), &n));
            let mut rng = crate::geometry::Pcg32::new(9, 1);
            let (mut hits, mut baked, mut diff) = (vec![], vec![], 0.);
            for _ in 0..3000 {
                let (x, z) = (rng.next_f64() * 40., rng.next_f64() * 40.);
                let (x0, z0) = (x.floor(), z.floor());
                let (fx, fz) = (x - x0, z - z0);
                let t = tilt(x0, z0) * ((1. - fx) * (1. - fz)) + tilt(x0 + 1., z0) * (fx * (1. - fz))
                    + tilt(x0, z0 + 1.) * ((1. - fx) * fz) + tilt(x0 + 1., z0 + 1.) * (fx * fz);
                let b = lit(&crate::material::model::tilted(&Vector3::y(), &t));
                let h = lit(&m.shading_normal(&at(x, z), &s).unwrap_or(Vector3::y()));
                diff += (b - h).abs();
                hits.push(h);
                baked.push(b);
            }
            let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
            let spread = |v: &[f64]| { let m = mean(v); (v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / v.len() as f64).sqrt() };
            let (mh, mb, sh, sb) = (mean(&hits), mean(&baked), spread(&hits), spread(&baked));
            println!("{:?}: hits {:.3} ± {:.3}, baked {:.3} ± {:.3}, flat {:.3}, mean difference {:.3}", kind, mh, sh, mb, sb, lit(&Vector3::y()), diff / 3000.);
            assert!((mb / mh - 1.).abs() < 0.05, "{:?}: baked {} hits {}", kind, mb, mh);
            assert!(sh > 0.1 * mh, "{:?} has no relief to bake: {} ± {}", kind, mh, sh);
            // (Crown by crown. Pāhoehoe's ropes, a decimetre apart, are finer than the
            // vertices, and the hits here, unlike those on a displaced surface, aren't filtered
            // to their spacing: the baked keep its lobes' contrast, most of it.)
            let kept = if kind == Bare::Woods { 0.75 } else { 0.6 };
            assert!(sb > kept * sh && sb < 1.25 * sh, "{:?}: baked contrast {} hits {}", kind, sb, sh);
            if kind == Bare::Woods {
                assert!(diff / 3000. < 0.3 * sh, "{:?}: baked {} from the hits on average", kind, diff / 3000.);
            }
        }
    }

    #[test]
    fn test_dunes_face_their_slip_faces_downwind() {
        // A patch covered in 30 m of sand under a wind towards the east: along the wind the
        // dunes rise gently and drop steeply; without sand there are none.
        let mut params = TerrainParams::default();
        params.planet.radius = 6.36e6;
        let planet = Planet::new(params.planet.clone());
        let (lat, lon) = (20., 10.);
        let mut t = Terrain::new(Domain::patch(lat, lon, 16, 1000., params.planet.radius), params.clone());
        let n = t.domain.len();
        t.sediment = vec![30.; n];
        t.sand = vec![30.; n];
        t.wind = (1., 0.);
        let relief = Relief::new(Arc::new(vec![Layer::new(t, 0., &Default::default())]), &planet, params.planet.radius, 0., 1000.);
        let frame = Frame::new(lat, lon, params.planet.radius, 1.);
        // Lines along the wind, some through dunes and some between crescents.
        let mut lines = 0;
        for z in 0..12 {
            let profile: Vec<f64> = (0..4000).map(|k| relief.dunes(&frame.dir(-2000. + k as f64, -3000. + 500. * z as f64), 5.)).collect();
            let (mut rise, mut drop) = (0f64, 0f64);
            for w in profile.windows(2) {
                rise = rise.max(w[1] - w[0]);
                drop = drop.max(w[0] - w[1]);
            }
            let span = profile.iter().cloned().fold(f64::MIN, f64::max) - profile.iter().cloned().fold(f64::MAX, f64::min);
            // About one crest every 400 m.
            let crests = profile.windows(3).filter(|w| w[1] > w[0] && w[1] >= w[2] && w[1] > 0.).count();
            assert!((7..=14).contains(&crests), "{} crests in 4 km", crests);
            if span < 15. { continue; }
            lines += 1;
            assert!(drop > 3. * rise, "rise {} drop {} per metre", rise, drop);
            assert!(drop < 1., "slip faces {} per metre", drop);
        }
        assert!(lines >= 6, "dunes on {} lines of 12", lines);
        // Too coarse a mesh carries none.
        assert_eq!(relief.dunes(&frame.dir(0., 0.), 500.), 0.);
    }

    #[test]
    fn test_gullies_are_not_one_wave() {
        // Across a uniform slope, gullies wander: not one wave at the octave's wavelength and
        // heading everywhere, straight parallel flutes, corduroy (`GULLY_SPACING`, `GULLY_TURN`).
        // Measured by how much their slopes share one direction (the coherence of the
        // structure tensor of their gradient, 1 for parallel lines).
        let params = TerrainParams::default();
        let planet = Planet::new(params.planet.clone());
        let t = Terrain::new(Domain::patch(20., 10., 16, 1000., 6.36e6), params.clone());
        let relief = Relief::new(Arc::new(vec![Layer::new(t, 0., &Default::default())]), &planet, 6.36e6, 1., 1000.);
        let frame = Frame::new(20., 10., 6.36e6, 1.);
        let wavelength = 64.;
        let uphill = (frame.dir(0., 1.) - frame.dir(0., 0.)).normalize() * 0.5;
        let at = |x: f64, z: f64| {
            let d = frame.dir(x, z);
            relief.gullies(&(d * 6.36e6), &d, &uphill, wavelength, 3.).2
        };
        let (n, step) = (200, 4.);
        let v: Vec<Vec<f64>> = (0..n).map(|i| (0..n).map(|j| at(i as f64 * step, j as f64 * step)).collect()).collect();
        let (mut xx, mut xz, mut zz) = (0., 0., 0.);
        for i in 1..n - 1 {
            for j in 1..n - 1 {
                let (gx, gz) = (v[i + 1][j] - v[i - 1][j], v[i][j + 1] - v[i][j - 1]);
                xx += gx * gx;
                xz += gx * gz;
                zz += gz * gz;
            }
        }
        let coherence = ((xx - zz) * (xx - zz) + 4. * xz * xz).sqrt() / (xx + zz);
        println!("gullies' coherence {}", coherence);
        assert!(coherence < 0.85, "the gullies are parallel lines: coherence {}", coherence);
    }

    #[test]
    fn test_a_young_volcanic_cone_is_smooth_not_craggy() {
        // A steep slope far above the treeline: bare rock, cragged and gullied as couloirs;
        // the same slope built of lava in the landscape's time is a young cone's, smooth.
        let mut params = TerrainParams::default();
        params.planet.radius = 6.36e6;
        let planet = Planet::new(params.planet.clone());
        let (lat, lon) = (20., 10.);
        let relief = |lava: f64| {
            let mut t = Terrain::new(Domain::patch(lat, lon, 16, 1000., params.planet.radius), params.clone());
            let n = t.domain.len();
            t.bed = (0..n).map(|k| 3000. + 600. * (k % 16) as f64).collect();
            t.lava = vec![lava; n];
            Relief::new(Arc::new(vec![Layer::new(t, 0., &Default::default())]), &planet, params.planet.radius, 0.3, 100.)
                .with_climate(None, Some(0.))
        };
        let frame = Frame::new(lat, lon, params.planet.radius, 1.);
        let (old, young) = (relief(0.), relief(200.));
        let spread = |r: &Relief| {
            let h: Vec<f64> = (0..400).map(|k| { let d = frame.dir(-2000. + 10. * k as f64, 1000.); r.detail(&d, &r.slope(&d), 10.) }).collect();
            let mean = h.iter().sum::<f64>() / h.len() as f64;
            (h.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / h.len() as f64).sqrt()
        };
        let d = frame.dir(0., 1000.);
        assert!(old.rocky(&d, &old.slope(&d)) > 0.5, "old rock is bare: {}", old.rocky(&d, &old.slope(&d)));
        assert_eq!(young.rocky(&d, &young.slope(&d)), 0.);
        let (a, b) = (spread(&old), spread(&young));
        assert!(b < 0.5 * a, "young cone's relief {} m, old rock's {} m", b, a);
    }

    #[test]
    fn test_relief_is_continuous_across_its_layers() {
        let (planet, layers, (lat, lon)) = layers();
        let r = Relief::new(layers.clone(), &planet, 6.36e6, 1., 1000.);
        let f = Frame::new(lat, lon, 6.36e6, 1.);
        // Across each patch's edge (the coarse one is centred a little to the north).
        for (half, z0) in [(8000., 0.), (32000., 0.01f64.to_radians() * 6.36e6)] {
            for z in [-5000., 0., 3000.] {
                let a = r.base(&f.dir(half - 1e-3, z0 + z));
                let b = r.base(&f.dir(half + 1e-3, z0 + z));
                assert!((a - b).abs() < 0.5, "{} vs {}", a, b);
            }
        }
        // At the centre, it is the finest layer.
        let c = f.dir(0., 0.);
        assert!((r.base(&c) - layers[0].simulated(&c)).abs() < 1e-9);
        // The globe is continuous across a face's edge.
        let e = sphere_dir(0, 1., 0.3);
        let (a, b) = (r.base(&(e + Vector3::new(0., 0., -1e-9)).normalize()), r.base(&(e + Vector3::new(0., 0., 1e-9)).normalize()));
        assert!((a - b).abs() < 1., "{} vs {}", a, b);
    }

    #[test]
    fn test_clipmap_is_finest_under_the_camera_and_covers_the_planet() {
        let (planet, layers, (lat, lon)) = layers();
        let r = Relief::new(layers, &planet, 6.36e6, 1., 1000.);
        let f = Frame::new(lat, lon, 6.36e6, 1.);
        let p = SceneryParams { resolution: 32, globe: 8, ..SceneryParams::default() };
        let m = mesh(&r, &f, &Viewpoint { location: Vector3::new(0., 5000., 0.) }, &p, None);
        use crate::shapes::geometry::Geometry;
        // A ray straight down from the camera meets the ground.
        let down = Ray { ro: Vector3::new(1., 20000., 1.), rd: Vector3::new(0., -1., 0.) };
        let hit = m.intersects(&down).expect("no ground under the camera");
        assert!(hit.dist > 10000. && hit.dist < 21000., "{}", hit.dist);
        // Rays aimed at the planet's centre from all round it meet the ground.
        for d in [Vector3::new(1., 0., 0.), Vector3::new(0., -1., 0.), Vector3::new(-0.3, 0.2, 0.9)] {
            let d: Vector3<f64> = d.normalize();
            let ro = f.centre() + d * 7e6;
            assert!(m.intersects(&Ray { ro, rd: -d }).is_some(), "{:?}", d);
        }
        // The rings are crack-free: rays down through a ring's edge all hit.
        for k in 0..400 {
            let x = -40000. + 200. * k as f64;
            let r = Ray { ro: Vector3::new(x, 20000., 0.37 * x), rd: Vector3::new(0., -1., 0.) };
            assert!(m.intersects(&r).is_some(), "crack at {}", x);
        }
    }

    #[test]
    fn test_local_frames_stand_upright() {
        let f = Frame::new(45., 7., 6.36e6, 1.);
        // At the scene's origin, the scene's own axes.
        let o = Local::under(&f, 0., 0.);
        assert!(o.origin.norm() < 1e-6 && (o.axes - crate::na::Matrix3::identity()).norm() < 1e-9);
        // Far off, up is away from the planet's centre, and the axes are a rotation.
        let far = Local::under(&f, 150e3, -90e3);
        let radial = (far.origin - f.centre()).normalize();
        assert!((far.axes.column(1) - radial).norm() < 1e-9);
        assert!((far.axes.transpose() * far.axes - crate::na::Matrix3::identity()).norm() < 1e-9);
        assert!((far.axes.determinant() - 1.).abs() < 1e-9);
        let p = Vector3::new(3., 4., 5.);
        assert!((far.to_local(&far.to_scene(&p)) - p).norm() < 1e-6);
    }

    #[test]
    fn test_displaced_patch_meets_the_rings() {
        use crate::shapes::displaced::{DisplacedTerrain, Detail};
        use crate::shapes::geometry::Geometry;
        let (planet, layers, (lat, lon)) = layers();
        let r = Relief::new(layers, &planet, 6.36e6, 1., 1000.);
        let f = Frame::new(lat, lon, 6.36e6, 1.);
        let p = SceneryParams { resolution: 64, globe: 8, ..SceneryParams::default() };
        // At the scene's origin, and far enough off that the ground's up is turned a degree
        // and a half from the scene's.
        for (x0, z0) in [(0., 0.), (140e3, -70e3)] {
            let local = Local::under(&f, x0, z0);
            let (d, h) = f.on_planet(&local.origin);
            let ground = r.height(&d, &r.slope(&d), 2.) - h;
            // The synthetic detail, which the rings carry less of than the patch, grows with
            // the slope (`Relief::detail`), and so may their difference near the patch's edge.
            // The octaves the rings leave out, up to about twice their cells (a few metres here),
            // sum to about half that wavelength times (0.05 + slope); with a margin.
            let tolerance = 6. * (0.05 + r.slope(&d).steepness);
            let view = Viewpoint { location: local.to_scene(&Vector3::new(0., ground + 50., 0.)) };
            let clipmap = Clipmap::new(&r, &f, &view, &p);
            let surface = Surface { relief: &r, frame: &f, local: &local, clipmap: &clipmap, cell: 2. };
            let grid = Arc::new(crate::procedural::heightmap::HeightGrid::sample(&surface, (-200., -200.), (200., 200.), 2.));
            let hole = Hole { local: local.clone(), min: (-200., -200.), max: (200., 200.), surface: grid.clone() };
            let rings = mesh(&r, &f, &view, &p, None);
            let flat = crate::graph::Graph::parse(&serde_json::json!(0)).unwrap();
            let patch = DisplacedTerrain::new(grid.clone(), flat, false, &Detail::default()).unwrap();
            let mut m = crate::na::Matrix4::identity();
            m.fixed_view_mut::<3, 3>(0, 0).copy_from(&local.axes);
            m.fixed_view_mut::<3, 1>(0, 3).copy_from(&local.origin);
            let placed = crate::shapes::transform::Transform::new(Arc::new(patch) as Arc<dyn Geometry + Sync + Send>,
                crate::na::Affine3::from_matrix_unchecked(m));
            let both = crate::shapes::group::Group::new(vec![Box::new(mesh(&r, &f, &view, &p, Some(&hole))), Box::new(placed)]);
            // Rays straight down the frame's up, and heights along it.
            let down = |x: f64, z: f64| Ray { ro: local.to_scene(&Vector3::new(x, ground + 20000., z)), rd: -local.axes.column(1).into_owned() };
            let y = |g: &dyn Geometry, x: f64, z: f64| g.intersects(&down(x, z)).map(|h| local.to_local(&h.point).y);
            let mut last: Option<f64> = None;
            for k in 0..400 {
                let x = 120. + 0.37 * k as f64;
                let z = 0.3 * x - 40.;
                // No crack where the patch meets the rings, and no step.
                let h = y(&both, x, z).unwrap_or_else(|| panic!("crack at {} ({}, {})", x, x0, z0));
                if let Some(l) = last {
                    // Where the patch gives way to the rings, as much as they may differ: each may be
                    // `tolerance` from the surface, on either side.
                    assert!((h - l).abs() < (2. * tolerance).max(1.), "step of {} at {} ({}, {})", h - l, x, x0, z0);
                }
                last = Some(h);
                // Inside, the patch's surface (as diced); near its edge, from 180 m, where the rings
                // may stand a little above it, close to the rings'.
                if x < 180. {
                    assert!((h - grid.smooth(x, z).0).abs() < 0.01, "{} vs the patch's {} at {} ({}, {})", h, grid.smooth(x, z).0, x, x0, z0);
                }
                if (180. ..200.).contains(&x) {
                    let ring = y(&rings, x, z).unwrap();
                    assert!((h - ring).abs() < tolerance, "{} vs the rings' {} at {} ({}, {}), within {}", h, ring, x, x0, z0, tolerance);
                }
            }
        }
    }
}

