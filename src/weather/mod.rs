//! # Weather
//!
//! A day's weather over the whole planet, generated from a seed, and the clouds it makes,
//! each kind where the weather would put it, together: the sky as a whole, not one layer.
//!
//! The weather is built in two parts, in a geographic frame (north +y, as the landscape's):
//!
//! 1. **The climate's background** (`Weather::column`). By latitude and season: the
//!    intertropical convergence zone (ITCZ), following the sun, where the trade winds meet and
//!    rise in clusters of cumulonimbus; the sinking, drying air of the subtropical highs; the
//!    storm tracks; the cold, stable poles. The surface temperature (from the landscape's
//!    climate, `terrain::climate`, if the scene has one, or else North's energy balance by
//!    latitude) sets the tropopause and how unstable the air is; daytime heating (from the
//!    sun's direction, peaking mid-afternoon) stirs up convection over land; the sea keeps the
//!    air moist. Noise at synoptic and mesoscale sizes breaks it up.
//! 2. **Weather systems** (`systems`): extratropical cyclones with their fronts, anticyclones,
//!    and tropical cyclones, placed at random along the storm tracks, the subtropics and the
//!    warm tropical oceans (or as the scene says), each adding its pattern of ascent, moisture
//!    and frontal cloud.
//!
//! From these, at each point, a column of air (`Column`): its relative humidity, ascent,
//! instability, the height of the boundary layer's inversion and of the lifting condensation
//! level (125 m per °C of dew-point depression, about 25 m per percent of humidity short of
//! saturation), and the tropopause. And from the column, its clouds, in the four families the
//! WMO's atlas sorts them into by height, and rain:
//!
//! - **Low**: stratus where the air is near saturation and stable, stratocumulus under the
//!   inversion (thickest over the sea beneath subsiding air), fair-weather cumulus where the
//!   ground heats the air, all based at the condensation level.
//! - **Mid**: altostratus and nimbostratus where air rises on a large scale (fronts, the comma
//!   heads of lows), altocumulus in moist layers aloft.
//! - **High**: cirrus along the jets and ahead of warm fronts, thickening to cirrostratus; the
//!   anvils of deep convection spread out as cirrus.
//! - **Deep convection**: cumulus congestus and cumulonimbus (`fields::Convective`), rising from
//!   the condensation level towards the tropopause where the air is unstable and rising, with
//!   anvils spread downwind, and the shields of anvils over clusters of storms.
//! - **Precipitation**: rain (or snow, where it is below freezing) from nimbostratus and
//!   beneath cumulonimbus, evaporating as it falls through dry air (virga).
//!
//! With `time`, it all runs on: the systems move along their tracks, mature and die (and new
//! ones are born), the background drifts and changes, and the clouds drift with the wind,
//! boil, and live out their lives (`fields`), all continuously, for animation.
//!
//! Each family is evaluated once per texel corner of an equi-angular cube map over the planet
//! (`planet::CubeMap`), and each renders as one global volume (`fields`), so the families stay
//! consistent with each other: the rain falls from the cloud above it, the anvils spread from
//! the storms beneath them, the cirrus thickens ahead of the front that brings the rain.

pub mod systems;
pub mod fields;
pub mod scene;
pub mod thermo;
pub mod boundary_layer;

use crate::na::{Vector2, Vector3};
use crate::geometry::Pcg32;
use crate::noise::PerlinNoise;
use crate::planet::CubeMap;
use crate::procedural::nubis_clouds::{lerp, remap, smoothstep, stretched};
use crate::terrain::climate::{self, Climate, ClimateParams};
use crate::weather::systems::{Effects, FrontalParams, Kind, System};
use std::f64::consts::{PI, TAU};
use std::sync::{Arc, Mutex, OnceLock};
use std::collections::HashMap;

/// Seconds in a day.
pub const DAY: f64 = 86400.;

/// A system the scene asks for, rather than one placed at random.
#[derive(Clone, Debug)]
pub struct SystemSpec {
    pub kind: Kind,
    /// Where: latitude and longitude (degrees), or metres east and north of the scene's origin.
    pub lat_lon: Option<(f64, f64)>,
    pub offset: Option<Vector2<f64>>,
    pub radius: Option<f64>,
    pub intensity: Option<f64>,
    pub stage: Option<f64>,
    /// Degrees, anticlockwise.
    pub tilt: Option<f64>,
    pub eye: Option<f64>,
    /// Eastward and poleward, m/s: by default as its kind moves.
    pub velocity: Option<Vector2<f64>>,
}

#[derive(Clone, Debug)]
pub struct WeatherParams {
    pub seed: u64,
    /// The latitude and longitude (degrees) at the scene's origin.
    pub site: (f64, f64),
    pub radius: f64,
    /// The sun's direction in the scene, which sets the season (its declination) and where it
    /// is day; None for a season by `day_of_year` and middling heating everywhere.
    pub sun: Option<Vector3<f64>>,
    /// Day of the year (0 to 365, 172 the June solstice), when there is no sun to say.
    pub day_of_year: f64,
    /// Hours after noon that convection peaks.
    pub convection_lag: f64,
    /// Scales the moisture everywhere, and how unstable the air is.
    pub humidity: f64,
    /// How much of the surface is land (0 to 1) when there is no landscape to say: by default
    /// none, a planet of sea.
    pub land: f64,
    pub instability: f64,
    /// Scales the cover of each family of cloud.
    pub low: f64,
    pub mid: f64,
    pub high: f64,
    pub deep: f64,
    /// Systems placed at random: cyclones and anticyclones per hemisphere, tropical cyclones
    /// in all.
    pub cyclones: usize,
    pub anticyclones: usize,
    pub tropical_cyclones: usize,
    /// Typical radius of a cyclone, metres.
    pub cyclone_size: f64,
    /// Latitudes (degrees) of the storm tracks and the ITCZ; None to follow the climate and
    /// season.
    pub storm_track: Option<f64>,
    pub itcz: Option<f64>,
    pub systems: Vec<SystemSpec>,
    pub fronts: FrontalParams,
    /// Sizes of the synoptic and mesoscale variations, metres.
    pub synoptic_size: f64,
    pub mesoscale_size: f64,
    /// Heights of the tropopause at the equator and the poles, metres.
    pub tropopause: (f64, f64),
    /// The climate, when the scene has no landscape to take it from.
    pub climate: ClimateParams,
    /// Texels along each cube face of the maps.
    pub map_size: usize,
    /// The spacing of convective cells, metres.
    pub cell_size: f64,
    /// Seconds since the weather began, for animation: systems move, grow and die, the
    /// background drifts and changes, and the clouds drift with the wind and evolve.
    pub time: f64,
    /// How systems move (m/s eastward, and poleward) and how long they live (s): cyclones
    /// along the storm tracks, highs slowly, tropical cyclones westward and poleward.
    pub cyclone_velocity: Vector2<f64>,
    pub anticyclone_velocity: Vector2<f64>,
    pub tropical_velocity: Vector2<f64>,
    pub cyclone_lifetime: f64,
    pub anticyclone_lifetime: f64,
    pub tropical_lifetime: f64,
    /// How fast the background drifts east (m/s), and the periods over which its synoptic
    /// and mesoscale patterns change (s).
    pub drift: f64,
    pub synoptic_period: f64,
    pub mesoscale_period: f64,
}

impl WeatherParams {
    /// Defaults, with counts of systems drawn from the seed.
    pub fn new(seed: u64) -> WeatherParams {
        let mut rng = Pcg32::new(seed, 7);
        let mut pick = |lo: usize, hi: usize| lo + (rng.next_f64() * (hi - lo + 1) as f64) as usize;
        let cyclones = pick(3, 6);
        let anticyclones = pick(2, 4);
        let tropical_cyclones = [0, 0, 1, 1, 1, 2, 2, 3][pick(0, 7)];
        let day_of_year = Pcg32::new(seed, 8).next_f64() * 365.;
        WeatherParams {
            seed, site: (45., 0.), radius: crate::planet::EARTH_RADIUS, sun: None, day_of_year,
            convection_lag: 3., humidity: 1., land: 0., instability: 1., low: 1., mid: 1., high: 1., deep: 1.,
            cyclones, anticyclones, tropical_cyclones, cyclone_size: 1.2e6, storm_track: None, itcz: None,
            systems: vec![], fronts: FrontalParams::default(), synoptic_size: 1.2e6, mesoscale_size: 2e5,
            tropopause: (16500., 9000.), climate: ClimateParams::default(), map_size: 512, cell_size: 20000.,
            time: 0., cyclone_velocity: Vector2::new(12., 1.5), anticyclone_velocity: Vector2::new(3., 0.),
            tropical_velocity: Vector2::new(-5., 2.), cyclone_lifetime: 4. * DAY, anticyclone_lifetime: 9. * DAY,
            tropical_lifetime: 8. * DAY, drift: 8., synoptic_period: 3. * DAY, mesoscale_period: 0.5 * DAY,
        }
    }
}

/// Converts between the scene's directions (from the planet's centre, with the origin's
/// straight up +y) and geographic ones (north +y), as `terrain::scenery::Frame` does.
#[derive(Clone, Copy, Debug)]
pub struct GeoFrame {
    pub up: Vector3<f64>,
    pub east: Vector3<f64>,
    pub north: Vector3<f64>,
}

impl GeoFrame {
    pub fn new(lat: f64, lon: f64) -> GeoFrame {
        let (up, east, north) = crate::terrain::domain::Domain::frame(lat, lon);
        GeoFrame { up, east, north }
    }

    pub fn to_geo(&self, s: &Vector3<f64>) -> Vector3<f64> {
        self.east * s.x + self.up * s.y - self.north * s.z
    }

    pub fn to_scene(&self, g: &Vector3<f64>) -> Vector3<f64> {
        Vector3::new(g.dot(&self.east), g.dot(&self.up), -g.dot(&self.north))
    }
}

/// A cloud in a column: how much of the sky it covers (0 to 1), its base and top (metres
/// above sea level), and its form (0 stratiform to 1 cumuliform).
#[derive(Clone, Copy, Debug, Default)]
pub struct Cloud {
    pub cover: f64,
    pub base: f64,
    pub top: f64,
    pub form: f64,
}

/// The weather at a point.
#[derive(Clone, Copy, Debug, Default)]
pub struct Column {
    pub low: Cloud,
    pub mid: Cloud,
    /// Deep convection: the cover is the share of convective cells that are active; the top
    /// is that of the tallest.
    pub deep: Cloud,
    /// Cirrus cover.
    pub high: f64,
    /// Precipitation: extinction (per metre) at the cloud's base, where it falls from (metres),
    /// and the depth over which it evaporates (metres).
    pub rain: f64,
    pub rain_base: f64,
    pub rain_fall: f64,
    /// The wind aloft, geographic (m/s).
    pub wind: Vector3<f64>,
    /// The air's temperature at the ground (°C, by the time of day), relative humidity of the
    /// boundary layer (0 to 1, at the day's mean temperature), ground
    /// height (m), and the tropopause (m).
    pub temperature: f64,
    pub humidity: f64,
    pub ground: f64,
    pub tropopause: f64,
    /// The boundary layer's sounding: its inversions, moisture and aerosol, from which come
    /// fog, haze, the cloud's base and whether cumulus form.
    pub air: crate::weather::boundary_layer::BoundaryLayer,
}

impl Column {
    /// How deep fog lies over open ground (m).
    pub fn fog(&self) -> f64 {
        self.air.fog_depth(self.air.ground, 1., 0.)
    }
}

/// What the weather knows of the ground, from the landscape.
pub struct Ground {
    pub planet: Arc<crate::terrain::planet::Planet>,
    pub climate: Option<Arc<Climate>>,
}

pub struct Weather {
    pub params: WeatherParams,
    pub frame: GeoFrame,
    pub systems: Vec<System>,
    ground: Option<Ground>,
    /// Zonal mean temperature by sin(latitude), for a planet without a landscape.
    zonal: Vec<f64>,
    /// The sun's declination (radians), and its direction (geographic), moved on by the
    /// afternoon's lag, for heating.
    declination: f64,
    heating_sun: Option<Vector3<f64>>,
    /// The sun's direction (geographic), not lagged: the surface layer's heat budget.
    sun_geo: Option<Vector3<f64>>,
    synoptic: PerlinNoise,
    mesoscale: PerlinNoise,
    aloft: PerlinNoise,
    maps: OnceLock<Arc<Maps>>,
}

/// The maps a render reads (in the scene's directions).
pub struct Maps {
    pub low: LayerMaps,
    pub mid: LayerMaps,
    pub deep: LayerMaps,
    /// The wind aloft (scene vectors, m/s), for spreading anvils.
    pub wind: [CubeMap; 3],
    /// The anvils' shields over clusters of storms (cover).
    pub anvil: CubeMap,
    /// Bounds for deep convection, which reaches out from its cells' centres: the most cover,
    /// the highest top, the lowest and the highest base nearby.
    pub deep_reach: CubeMap,
    pub deep_top_reach: CubeMap,
    pub deep_base_low: CubeMap,
    pub deep_base_high: CubeMap,
    /// The lowest top nearby, negated: where the anvils' shields can begin.
    pub deep_top_low: CubeMap,
    pub high: Arc<CubeMap>,
    pub rain: CubeMap,
    pub rain_base: CubeMap,
    pub rain_fall: CubeMap,
}

/// A family of cloud's maps: cover, base, top and form, and the base negated (whose texel
/// maximum is the lowest base over the texel).
pub struct LayerMaps {
    pub cover: CubeMap,
    pub base: CubeMap,
    pub top: CubeMap,
    pub form: CubeMap,
    pub base_low: CubeMap,
    /// The form negated, whose texel maximum is the least cumuliform over the texel.
    pub form_low: CubeMap,
}

impl Weather {
    pub fn new(params: WeatherParams, ground: Option<Ground>) -> Weather {
        let frame = GeoFrame::new(params.site.0, params.site.1);
        let tilt = params.climate.tilt.to_radians();
        let sun_geo = params.sun.map(|s| frame.to_geo(&s.normalize()));
        let declination = match sun_geo {
            // The sun's latitude, as far as the tilt allows: a scene's sun is placed for the
            // look of the sky, not always for a season the planet could have.
            Some(s) => s.y.clamp(-1., 1.).asin().clamp(-tilt, tilt),
            None => (tilt.sin() * (TAU * (params.day_of_year + params.time / DAY - 80.) / 365.25).sin()).asin(),
        };
        // Convection peaks hours after noon, where the sun has moved on: heat by a sun as
        // many hours behind, ie. further east.
        let heating_sun = sun_geo.map(|s| {
            let a = params.convection_lag / 24. * TAU;
            let (c, sn) = (a.cos(), a.sin());
            // About the axis (y): longitude increases towards -z from +x (`Domain::frame`).
            Vector3::new(s.x * c + s.z * sn, s.y, -s.x * sn + s.z * c)
        });
        let zonal = climate::energy_balance(&params.climate, 180);
        let seed = params.seed;
        let mut w = Weather {
            frame, systems: vec![], ground, zonal, declination, heating_sun, sun_geo,
            synoptic: PerlinNoise::shuffled(seed.wrapping_mul(7).wrapping_add(1)),
            mesoscale: PerlinNoise::shuffled(seed.wrapping_mul(7).wrapping_add(2)),
            aloft: PerlinNoise::shuffled(seed.wrapping_mul(7).wrapping_add(3)),
            maps: OnceLock::new(),
            params,
        };
        w.systems = w.place_systems();
        w
    }

    /// The sun's declination over the tilt: +1 at the June solstice, -1 at December's.
    fn season(&self) -> f64 {
        let tilt = self.params.climate.tilt.to_radians();
        if tilt > 1e-6 { (self.declination / tilt).clamp(-1., 1.) } else { 0. }
    }

    pub fn itcz(&self) -> f64 {
        self.params.itcz.unwrap_or(4. + 0.4 * self.declination.to_degrees())
    }

    /// The storm track's latitude in a hemisphere (sign of `h`), degrees from the equator:
    /// further poleward in summer.
    pub fn storm_track(&self, h: f64) -> f64 {
        self.params.storm_track.unwrap_or(self.params.climate.hadley + 17. + 4. * self.season() * h.signum())
    }

    fn is_sea(&self, g: &Vector3<f64>) -> bool {
        self.ground.as_ref().is_none_or(|gr| gr.planet.regional_elevation(g) < 0.)
    }

    fn geo(lat: f64, lon: f64) -> Vector3<f64> {
        let (lat, lon) = (lat.to_radians(), lon.to_radians());
        Vector3::new(lat.cos() * lon.cos(), lat.sin(), -lat.cos() * lon.sin())
    }

    /// How a kind of system moves (eastward and poleward, m/s) and how long it lives (s).
    fn motion(&self, kind: Kind) -> (Vector2<f64>, f64) {
        let p = &self.params;
        match kind {
            Kind::Cyclone => (p.cyclone_velocity, p.cyclone_lifetime),
            Kind::Anticyclone => (p.anticyclone_velocity, p.anticyclone_lifetime),
            Kind::Tropical => (p.tropical_velocity, p.tropical_lifetime),
        }
    }

    /// Where a system that started at `centre` is after `dt` seconds moving at `velocity`
    /// (eastward and poleward, m/s): along its latitude, and towards its pole.
    fn moved(&self, centre: &Vector3<f64>, velocity: &Vector2<f64>, dt: f64) -> Vector3<f64> {
        let lat = centre.y.clamp(-1., 1.).asin();
        let lon = (-centre.z).atan2(centre.x);
        let r = self.params.radius;
        let h = if lat >= 0. { 1. } else { -1. };
        let lat2 = (lat + h * velocity.y * dt / r).clamp(-1.45, 1.45);
        let lon2 = lon + velocity.x * dt / (r * ((lat + lat2) / 2.).cos().max(0.2));
        Weather::geo(lat2.to_degrees(), lon2.to_degrees())
    }

    /// The scene's systems, then random ones along the storm tracks, in the subtropics and
    /// over warm seas, all as they are at `time`.
    ///
    /// The scene's systems start where they are put and move as their kind does; a cyclone
    /// goes on occluding (its `stage` rising over its lifetime) and, once occluded, fills.
    /// The random ones live in slots: each is born, moves, grows and dies over its kind's
    /// lifetime, at an age set by the slot's phase, then is born again somewhere new (by the
    /// slot's next cycle's seed). Strength rises from nothing at birth and falls to nothing at
    /// death, so through time nothing appears or vanishes all at once.
    fn place_systems(&self) -> Vec<System> {
        let p = &self.params;
        let t = p.time;
        let mut rng = Pcg32::new(p.seed, 11);
        let mut u = || rng.next_f64();
        let mut out = vec![];
        for s in &p.systems {
            let centre = match (s.lat_lon, s.offset) {
                (Some((lat, lon)), _) => Weather::geo(lat, lon),
                (None, Some(o)) => {
                    // Along the surface from the origin: east and north.
                    let d = o.norm();
                    let dir = if d > 0. { (self.frame.east * o.x + self.frame.north * o.y) / d } else { Vector3::zeros() };
                    let a = d / p.radius;
                    self.frame.up * a.cos() + dir * a.sin()
                },
                (None, None) => self.frame.up,
            };
            let (radius, eye) = match s.kind {
                Kind::Cyclone => (p.cyclone_size, 0.),
                Kind::Anticyclone => (1.8e6, 0.),
                Kind::Tropical => (5e5, 2.2e4),
            };
            let (velocity, lifetime) = self.motion(s.kind);
            let velocity = s.velocity.unwrap_or(velocity);
            let stage = s.stage.unwrap_or(0.5) + if s.kind == Kind::Cyclone { t / lifetime } else { 0. };
            // Occluded, a cyclone fills.
            let filling = if s.kind == Kind::Cyclone { 1. - smoothstep(1., 1.4, stage) } else { 1. };
            out.push(System::new(s.kind, self.moved(&centre, &velocity, t), s.radius.unwrap_or(radius),
                s.intensity.unwrap_or(0.85) * filling, stage.min(1.), s.tilt.unwrap_or(0.).to_radians(), s.eye.unwrap_or(eye)));
        }
        // A slot's age (0 to 1 of its lifetime) and cycle at `t`, by its phase.
        let cycle = |phase: f64, lifetime: f64| {
            let x = t / lifetime + phase;
            (x - x.floor(), x.floor() as i64)
        };
        // The life cycle's strength: rising after birth, fading before death.
        let life = |age: f64| smoothstep(0., 0.12, age) * (1. - smoothstep(0.8, 1., age));
        let gauss = |u1: f64, u2: f64| (-2. * u1.max(1e-12).ln()).sqrt() * (TAU * u2).cos();
        // Each cycle of each slot its own draws.
        let draws = |slot: u64, n: i64| Pcg32::new(p.seed ^ slot.wrapping_mul(0x9E37_79B9_7F4A_7C15), (n as u64).wrapping_add(1 << 40));
        let mut slot = 0u64;
        for h in [1., -1.] {
            // Cyclones: a family along each storm track, each born on its own stretch of it.
            let n = p.cyclones;
            let start = u() * 360.;
            for k in 0..n {
                slot += 1;
                let (velocity, lifetime) = self.motion(Kind::Cyclone);
                let (age, c) = cycle(u(), lifetime);
                let mut r = draws(slot, c);
                let mut v = || r.next_f64();
                let lat = h * (self.storm_track(h) + 7. * gauss(v(), v())).clamp(25., 75.);
                let lon = start + 360. * k as f64 / n as f64 + (v() - 0.5) * 240. / n as f64;
                let born = Weather::geo(lat, lon);
                let (radius, intensity, tilt) = (p.cyclone_size * (0.7 + 0.6 * v()), 0.55 + 0.45 * v(), (v() - 0.5) * 0.7);
                out.push(System::new(Kind::Cyclone, self.moved(&born, &velocity, age * lifetime), radius,
                    intensity * life(age), (age * 1.15).min(1.), tilt, 0.));
            }
            // Highs: the subtropical ridge, between the lows.
            let n = p.anticyclones;
            let start = u() * 360.;
            for k in 0..n {
                slot += 1;
                let (velocity, lifetime) = self.motion(Kind::Anticyclone);
                let (age, c) = cycle(u(), lifetime);
                let mut r = draws(slot, c);
                let mut v = || r.next_f64();
                let lat = h * (p.climate.hadley + 2. + 5. * gauss(v(), v())).clamp(15., 50.);
                let lon = start + 360. * k as f64 / n as f64 + (v() - 0.5) * 120. / n as f64;
                let born = Weather::geo(lat, lon);
                let (radius, intensity, tilt) = (1.3e6 + 1.2e6 * v(), 0.5 + 0.5 * v(), (v() - 0.5) * 0.6);
                out.push(System::new(Kind::Anticyclone, self.moved(&born, &velocity, age * lifetime), radius,
                    intensity * life(age), 0., tilt, 0.));
            }
        }
        // Tropical cyclones: mostly in the summer hemisphere, born over the sea.
        for _ in 0..p.tropical_cyclones {
            slot += 1;
            let (velocity, lifetime) = self.motion(Kind::Tropical);
            let (age, c) = cycle(u(), lifetime);
            let mut r = draws(slot, c);
            let mut v = || r.next_f64();
            let h = if v() < 0.5 + 0.4 * self.season() { 1. } else { -1. };
            for _attempt in 0..50 {
                let (lat, lon) = (h * (8. + 12. * v()), v() * 360.);
                let born = Weather::geo(lat, lon);
                if self.is_sea(&born) {
                    let (radius, intensity, tilt, eye) = (3.5e5 + 3e5 * v(), 0.7 + 0.3 * v(), v() * TAU, 1.2e4 + 2e4 * v());
                    let here = self.moved(&born, &velocity, age * lifetime);
                    // Over land, cut off from the warm sea, it dies.
                    let landfall = if self.is_sea(&here) { 1. } else { 0.4 };
                    out.push(System::new(Kind::Tropical, here, radius, intensity * life(age) * landfall, 0., tilt, eye));
                    break;
                }
            }
        }
        out
    }

    /// The surface temperature (°C), annual rainfall (mm), ground height (m), how much is sea
    /// (0 to 1), and continentality at `g`.
    fn surface(&self, g: &Vector3<f64>) -> (f64, f64, f64, f64, f64) {
        let lat = g.y.clamp(-1., 1.).asin();
        let season = self.season() * lat.signum();
        match &self.ground {
            Some(gr) => {
                let e = gr.planet.regional_elevation(g);
                let sea = 1. - smoothstep(-40., 40., e);
                let ground = e.max(0.);
                match &gr.climate {
                    Some(c) => {
                        let l = c.local(g, ground);
                        let t = l.mean + season * (l.summer - l.winter) / 2.;
                        (t, l.precipitation, ground, sea, c.continentality(g))
                    },
                    None => {
                        let (t, p) = self.zonal_climate(lat, season, 1. - sea);
                        (t - climate::LAPSE_RATE * ground, p, ground, sea, 1. - sea)
                    },
                }
            },
            None => {
                let land = self.params.land;
                let (t, p) = self.zonal_climate(lat, season, land);
                (t, p, 0., 1. - land, land)
            },
        }
    }

    /// Temperature (°C) and rainfall (mm/yr) at latitude `lat` by the zonal climate, in the
    /// season (+1 summer), damped by the sea (`land` 0).
    fn zonal_climate(&self, lat: f64, season: f64, land: f64) -> (f64, f64) {
        let n = self.zonal.len();
        let k = (((lat.sin() + 1.) / 2. * n as f64) as usize).min(n - 1);
        let c = &self.params.climate;
        // The solstices' insolation (not `insolation`, whose annual mean, a year's sum, is unused
        // here and took most of the time to build the maps).
        let tilt = c.tilt.to_radians();
        let (june, december) = (climate::daily_insolation(c.solar, lat, tilt), climate::daily_insolation(c.solar, lat, -tilt));
        let swing = (june - december).abs() / 2. * (0.02 + 0.07 * land);
        (self.zonal[k] + season * swing, climate::zonal_precipitation(c, lat))
    }

    /// How strongly the ground is being heated by the sun (0 to 1), in the afternoon.
    fn heating(&self, g: &Vector3<f64>) -> f64 {
        match &self.heating_sun {
            Some(s) => g.dot(s).max(0.).sqrt(),
            None => 0.5,
        }
    }

    /// Noise over the planet (0 to 1) with features `size` across, drifting east with the
    /// background flow and changing over `period`: two independent fields, a cos ωt + b sin ωt,
    /// which has the same statistics at every time but changes continuously.
    fn evolving(&self, noise: &PerlinNoise, g: &Vector3<f64>, size: f64, octaves: u32, period: f64, offset: Vector3<f64>) -> f64 {
        let p = &self.params;
        // Back to where the air now here was at the start: west, about the axis (y).
        let g = rotate_about_y(g, -p.drift * p.time / p.radius);
        let q = g * (p.radius / size) + offset;
        let w = TAU * p.time / period;
        let a = noise.fbm(q.x, q.y, q.z, octaves, 0.5, 2.) - 0.5;
        let b = if w.sin() != 0. { noise.fbm(q.x + 57.3, q.y + 19.1, q.z + 83.7, octaves, 0.5, 2.) - 0.5 } else { 0. };
        stretched(0.5 + a * w.cos() + b * w.sin())
    }

    /// The surface layer's heat budget at `g` over the last day and a half (K·m, per unit of
    /// the air's heat capacity, ρ c_p = 1200 J/(m³ K)): the cold it holds, and how much of that
    /// the morning's heating has spent.
    ///
    /// By night the ground loses heat by longwave radiation, a net 12 to 27 W/m² once its own
    /// heat flowing up from below is counted (more in dry air, more over snow, which insulates
    /// the ground and radiates well), only when the air is `still` (clear and calm: cloud sends
    /// the radiation back, wind mixes warmer air down). That cold gathers in the surface
    /// inversion. By day the sun's heating, half of what the ground absorbs going into the air
    /// (the rest into the ground and into evaporation), less what snow and fog reflect and
    /// cloud stops, spends it from below, mixing the layer from the ground up, until it is
    /// gone; then nothing gathers until the cooling outruns the heating again in the evening.
    /// So the inversion deepens through the night, lingers a while after dawn, and in a snowy
    /// winter, where the low sun on the snow can't spend it, lasts all day (R. B. Stull, "An
    /// Introduction to Boundary Layer Meteorology", chapters 7 and 12: nocturnal cooling of
    /// 500 to 1000 K·m; the mixed layer's growth by the heat put in).
    fn surface_budget(&self, g: &Vector3<f64>, snow: f64, humidity: f64, overcast: f64, still: f64) -> (f64, f64) {
        let Some(sun) = self.sun_geo else { return (0., 0.) };
        const STEP: f64 = 0.5;
        const HOURS: f64 = 36.;
        let capacity = 1200.;
        let loss = (12. + 15. * (1. - humidity).clamp(0., 1.) + 12. * snow) * still;
        let albedo = 0.2 + 0.6 * snow;
        let (mut cold, mut spent) = (0f64, 0f64);
        let steps = (HOURS / STEP) as usize;
        for k in 0..steps {
            let hours_ago = HOURS - k as f64 * STEP;
            // The sun as it was then: back about the axis, as `heating_sun` is.
            let a = hours_ago / 24. * TAU;
            let (c, sn) = (a.cos(), a.sin());
            let then = Vector3::new(sun.x * c + sun.z * sn, sun.y, -sun.x * sn + sun.z * c);
            let height = g.dot(&then).max(0.);
            // Fog reflects much of the sunlight back up before it reaches the ground.
            let fog = smoothstep(0., 400., cold - spent);
            let heating = 0.5 * 1000. * height * (1. - albedo) * (1. - 0.75 * overcast) * (1. - 0.5 * fog);
            let mut cooled = (loss - heating) * STEP * 3600. / capacity;
            if cooled > 0. {
                // Cooling first undoes the day's mixing, then chills further.
                let undone = cooled.min(spent);
                spent -= undone;
                cooled -= undone;
                cold += cooled;
            } else {
                spent -= cooled;
                if spent >= cold {
                    cold = 0.;
                    spent = 0.;
                }
            }
        }
        (cold, spent)
    }

    /// The boundary layer's sounding at `g` (`boundary_layer`), by the time of day.
    ///
    /// Over land the air at the ground warms by day and cools by night about the day's mean
    /// `temperature`, by more in dry air (3 to 10 K either way), following the sun hours behind
    /// it (`convection_lag`), as the heating does. On a clear (`overcast` 0), calm night the
    /// cooling is held in a surface inversion over the ground, a few hundred metres deep by
    /// dawn, and lasts into the morning until the sun's heating mixes it away. Snow on the
    /// ground (a mean below freezing) reflects most of the sun and radiates well, so in a snowy
    /// winter the low sun hardly warms it and the inversion lasts all day, colder and deeper.
    /// Over the sea, warm moist air over cooler water makes a shallow inversion of its own
    /// (advection fog). The mixed layer above is capped at `inversion` m by an inversion as
    /// strong as the subsidence makes it, dry above, with an aerosol of the sea, the land or
    /// the desert.
    #[allow(clippy::too_many_arguments)]
    pub fn boundary_layer(&self, g: &Vector3<f64>, temperature: f64, ground: f64, humidity: f64, land: f64, sea: f64, rainfall: f64,
                          instability: f64, subsidence: f64, inversion: f64, overcast: f64, wind: f64) -> crate::weather::boundary_layer::BoundaryLayer {
        use crate::weather::boundary_layer::{Aerosol, BoundaryLayer};
        use crate::weather::thermo::{dew_point, saturation_mixing_ratio, DRY_LAPSE};
        // The sun's height (sine), as the heating follows it, hours behind.
        let sun = self.heating_sun.map_or(0.25, |s| g.dot(&s));
        let snow = land * (1. - smoothstep(-4., 2., temperature));
        let shape = 2. * smoothstep(-0.25, 0.55, sun * (1. - 0.6 * snow)) - 1.;
        let range = land * (3. + 7. * (1. - humidity).clamp(0., 1.));
        let calm = 1. - smoothstep(2.5, 7., wind);
        let still = calm * (1. - overcast);
        let night = (-shape).max(0.);
        // The surface layer's cold, from the night's cooling less the morning's heating.
        let (cold, spent) = self.surface_budget(g, snow, humidity, overcast, still);
        let (surface_depth, chill, mixed_below) = if cold > 0. && land > 0. {
            let depth = (7. * cold.sqrt()).clamp(30., 800.);
            // How far up the heating has mixed it: what of the cold it has spent, of a layer
            // chilled as (1 - h/depth)², is 1 - (1 - u)² (1 + 2u) at u = mixed / depth.
            let f = (spent / cold).clamp(0., 1.);
            let (mut lo, mut hi) = (0f64, 1f64);
            for _ in 0..30 {
                let u = 0.5 * (lo + hi);
                if 1. - (1. - u) * (1. - u) * (1. + 2. * u) < f { lo = u } else { hi = u }
            }
            (depth, land * 3. * cold / depth, lo * depth)
        } else {
            (60., 0., 0.)
        };
        let sea_chill = sea * 3. * remap(humidity, 0.85, 1.) * (1. - instability) * (1. - 0.5 * smoothstep(5., 12., wind));
        // The residual layer warms by day and cools a little at night; the ground's air is
        // colder by the surface layer's chill.
        let t = temperature + range * shape.max(0.) - 0.3 * range * night - chill - sea_chill;
        let surface_inversion = (chill - DRY_LAPSE * surface_depth).max(0.) + sea_chill;
        // The mixed layer holds the vapour of air at the day's mean temperature and humidity,
        // short of saturating at the ground itself (that is the low cloud's, as stratus).
        let p = BoundaryLayer::pressure(ground);
        let q = humidity * saturation_mixing_ratio(temperature + 273.15, p);
        let td = dew_point(q, p) - 273.15;
        let mut air = BoundaryLayer {
            ground, temperature: t, dew_point: td, surface_inversion, surface_depth: surface_depth.max(1.), mixed_below,
            // The subsidence inversion lies on the surface layer's, where they meet.
            lapse_rate: DRY_LAPSE, inversion_base: inversion.max(surface_depth + 100.), inversion_strength: (0.8 + 5. * subsidence) * (1. - 0.7 * instability),
            inversion_depth: 200., free_lapse: 0.006 + 0.0025 * instability, dryness: (0.6 - 0.4 * subsidence).clamp(0.1, 1.),
            aerosol: Aerosol::preset("maritime").unwrap(), trapping: 1.,
        };
        let residual = air.background(0.);
        air.dew_point = td.min(residual - 1.2);
        // The aerosol: the sea's, the land's, or dust where it is dry.
        let (m, c, d) = (Aerosol::preset("maritime").unwrap(), Aerosol::preset("continental").unwrap(), Aerosol::preset("desert").unwrap());
        let dust = land * (1. - smoothstep(150., 400., rainfall));
        let w = [sea, land - dust, dust];
        let mix = |f: fn(&Aerosol) -> f64| w[0] * f(&m) + w[1] * f(&c) + w[2] * f(&d);
        air.aerosol = Aerosol {
            extinction: mix(|a| a.extinction), nuclei: mix(|a| a.nuclei), growth: mix(|a| a.growth), angstrom: mix(|a| a.angstrom),
            albedo: [mix(|a| a.albedo[0]), mix(|a| a.albedo[1]), mix(|a| a.albedo[2])],
        };
        air
    }

    /// The weather at `g`, a geographic unit vector.
    pub fn column(&self, g: &Vector3<f64>) -> Column {
        let p = &self.params;
        let lat = g.y.clamp(-1., 1.).asin();
        let latd = lat.to_degrees();
        let (temperature, rainfall, ground, sea, continentality) = self.surface(g);
        let land = 1. - sea;
        let heating = self.heating(g);
        let synoptic = self.evolving(&self.synoptic, g, p.synoptic_size, 4, p.synoptic_period, Vector3::zeros());
        let meso = self.evolving(&self.mesoscale, g, p.mesoscale_size, 3, p.mesoscale_period, Vector3::zeros());
        let meso2 = self.evolving(&self.aloft, g, p.mesoscale_size / 1.7, 3, p.mesoscale_period, Vector3::zeros());
        let jet_noise = self.evolving(&self.aloft, g, p.synoptic_size / 1.6, 3, p.synoptic_period, Vector3::new(31.7, 0., 0.));

        // The tropopause: high over the warm tropics, low over the poles.
        let sea_level = temperature + climate::LAPSE_RATE * ground;
        let tropopause = lerp(p.tropopause.1, p.tropopause.0, smoothstep(-15., 25., sea_level));

        // The background: moisture from the climate's rainfall, the ITCZ rising, the
        // subtropics sinking, varied at synoptic scale.
        let itcz = (-((latd - self.itcz()) / 4.).powi(2)).exp();
        let subtropics = (-((latd.abs() - (p.climate.hadley - 2.)) / 7.).powi(2)).exp();
        // The sea keeps the air above it moist, even under the subtropics' sinking air.
        let mut humidity = 0.42 + 0.1 * sea + 0.3 * smoothstep(200., 1800., rainfall) - 0.15 * continentality + 0.3 * (synoptic - 0.5);
        let mut ascent = 0.9 * itcz * (0.4 + 0.9 * meso) - 0.5 * subtropics - 0.2 * smoothstep(70., 85., latd.abs())
            + 0.5 * (synoptic - 0.5);
        let mut instability = 0.6 * smoothstep(20., 29., sea_level) * sea
            + land * heating * smoothstep(8., 30., temperature)
            + 0.15 * smoothstep(10., 25., temperature);
        let mut inversion = 1200. + 1000. * land * heating + 300. * (meso - 0.5);

        // The systems.
        let mut e = Effects::default();
        let fp = p.fronts;
        for s in &self.systems {
            if let Some(local) = s.local(g, p.radius) {
                s.effects(&local, &mut e, &fp, tropopause, sea);
            }
        }
        humidity = ((humidity + e.humidity + 0.2 * itcz) * p.humidity).clamp(0.05, 1.);
        ascent += e.ascent;
        let subsidence = (-ascent).max(0.);
        instability = ((instability + e.instability + 0.3 * itcz * sea) * p.instability - 0.6 * subsidence).clamp(0., 1.);
        // Over the sea, the boundary layer deepens over warmer water: the inversion is low over
        // cool water on the subtropical highs' eastern flanks, under their stratocumulus, and
        // rises over warmer water downstream, the trade-wind cumulus beneath it (B. Albrecht et
        // al., "The Atlantic Stratocumulus Transition Experiment", Bulletin of the American
        // Meteorological Society 76, 1995).
        let warm_sea = sea * smoothstep(18., 27., sea_level);
        inversion = (inversion + e.inversion - 700. * subsidence * (1. - 0.6 * warm_sea)).max(300.) + 1400. * warm_sea;
        let clear = e.clear.clamp(0., 1.);

        // Sheets of cloud above the boundary layer, which keep the ground from cooling at night.
        let stratiform = remap(ascent, 0.3, 0.9) * remap(humidity, 0.6, 0.9) * (1. - 0.85 * instability);
        let alto = remap(meso2, 0.55, 0.8) * remap(humidity, 0.4, 0.75) * (1. - remap(ascent.abs(), 0.2, 0.6));
        let stratus = remap(humidity, 0.8, 0.98) * (1. - 0.7 * instability);
        let overcast = e.mid.max(e.low).max(stratiform).max(0.8 * alto).max(stratus).clamp(0., 1.) * (1. - 0.8 * clear);

        // The boundary layer's sounding (`boundary_layer`), from which come the cloud's base,
        // whether thermals make cumulus, and fog.
        let wind = self.surface_wind(g).norm();
        let air = self.boundary_layer(g, temperature, ground, humidity, land, sea, rainfall, instability, subsidence, inversion, overcast, wind);
        // The condensation level of the mixed layer's air, for the sheets of cloud in it.
        let lcl = crate::weather::thermo::lifting_condensation_level(air.background(0.), air.dew_point).max(150.);
        let base = ground + lcl;
        // A thermal from the ground: its base and how high it rises. A surface inversion stops
        // it at the ground; a cap below its condensation level stops it before it condenses.
        let parcel = air.parcel(0.3 + 1.5 * instability, 2e-3, air.cap_top() + 3000.);
        let condenses = smoothstep(0., 300., parcel.cloud_depth());
        let thermals = smoothstep(100., 400., parcel.top);
        // Through the cap: deep convection can only grow where thermals break through it.
        let breaks_through = smoothstep(0., 2000., parcel.top - air.cap_top());

        // Deep convection, where the air is unstable, rising and moist and thermals break
        // through the cap; never in an eye.
        let deep = ((instability * remap(ascent, -0.05, 0.6) * remap(humidity, 0.5, 0.85) * remap(meso, 0.3, 0.75) * breaks_through).max(e.deep)
            * (1. - e.eye) * p.deep).clamp(0., 1.);
        let deep_top = tropopause * (0.8 + 0.2 * instability);

        // Low cloud: stratus where near saturation and stable, stratocumulus under subsiding
        // air over the sea, cumulus where thermals reach their condensation level, held under
        // the inversion; where a cap stops them short of it in humid air, they spread out under
        // it as stratocumulus.
        let marine = sea * remap(subsidence, 0., 0.5) * remap(humidity, 0.5, 0.8) * smoothstep(12., 25., latd.abs()) * (1. - smoothstep(40., 55., latd.abs()));
        // Shallow cumulus over warm seas, capped by the inversion rather than stopped by the
        // subsidence above it: the trade-wind cumulus.
        let shallow = 0.6 * sea * smoothstep(14., 26., sea_level) * (1. - 0.5 * clear);
        let convective = 0.65 * instability.max(shallow) * remap(humidity, 0.4, 0.8) * (1. - 0.6 * deep);
        let cumulus = convective * condenses;
        let spread = convective * (1. - condenses) * thermals * remap(humidity, 0.6, 0.85) * 0.8;
        let background = [(stratus, 0.05), (marine, 0.4), (cumulus, 0.95), (spread, 0.45)];
        let weight: f64 = background.iter().map(|c| c.0).sum::<f64>() + e.low_weight;
        let low_form = (background.iter().map(|c| c.0 * c.1).sum::<f64>() + e.low_form + 0.01 * 0.5) / (weight + 0.01);
        let low_cover = (stratus.max(marine).max(cumulus).max(spread) * (0.3 + 0.9 * synoptic) * (0.5 + 0.9 * (meso - 0.5)).max(0.)).max(e.low * (0.7 + 0.9 * (meso - 0.5)).clamp(0.2, 1.)).clamp(0., 1.) * p.low;
        let low_depth = lerp(lerp(250., 600., meso), 400. + 1800. * instability.max(0.6 * shallow), low_form);
        // Sheets lie under the cap; cumulus rise as far as their thermals.
        let under_cap = (air.inversion_base - lcl).max(250.);
        let thermal_top = (parcel.top - lcl).max(250.);
        let low = Cloud { cover: low_cover.clamp(0., 1.), base, top: base + low_depth.min(lerp(under_cap, thermal_top, smoothstep(0.3, 0.9, low_form))), form: low_form };

        // Mid cloud: frontal (from the systems), altostratus where rising on a large scale,
        // altocumulus in moist layers aloft.
        // Where the air is unstable its ascent goes into convection, not sheets of cloud (the
        // anvils' shields are the stratiform part of the storms).
        let alto_base = ground.max(0.) + 2800. + 2500. * meso;
        let eps = 0.01;
        let w_mid = e.mid_weight + stratiform + alto + eps;
        let mid_base = (e.mid_base + stratiform * 2500. + (alto + eps) * alto_base) / w_mid;
        let mid_top = (e.mid_top + stratiform * 6500. + (alto + eps) * (alto_base + 500.)) / w_mid;
        let mid_form = ((alto + eps) * 0.55 + stratiform * 0.05 + e.mid_weight * 0.05) / w_mid;
        let mid_cover = (e.mid.max(stratiform).max(0.8 * alto) * (1. - 0.8 * clear) * p.mid).clamp(0., 1.);
        let mid_base = mid_base.max(base).min(tropopause - 1500.);
        let mid = Cloud { cover: mid_cover, base: mid_base, top: mid_top.min(tropopause - 500.).max(mid_base + 300.), form: mid_form };

        // Cirrus: along the jets, broken up; over the ITCZ; and from the systems.
        let jets = (-((latd.abs() - self.storm_track(latd) + 5.) / 10.).powi(2)).exp();
        let high = ((0.75 * jets * remap(jet_noise, 0.35, 0.75)).max(0.5 * itcz * meso2).max(e.high)
            * (1. - 0.7 * clear * (1. - e.high)) * p.high).clamp(0., 1.);

        // Rain from nimbostratus and the systems; snow where it is freezing, which in the same
        // fall shows several times the extinction.
        let mut rain_rate = e.rain + 1.5 * stratiform * (1. - smoothstep(2000., 3500., mid.base)) * mid.cover;
        rain_rate *= p.humidity.min(1.5);
        let snow = if air.temperature_at(ground, 0., 1.) < 1. { 3. } else { 1. };
        let rain = crate::procedural::precipitation::rain_extinction(rain_rate) * snow;
        let rain_base = if mid.cover > low.cover { mid.base } else { low.base.min(mid.base) };
        // Falling through dry air it evaporates within a few hundred metres: virga.
        let rain_fall = lerp(600., 30000., remap(humidity, 0.45, 0.95));

        Column {
            low, mid, high,
            deep: Cloud { cover: deep, base, top: deep_top.max(base + 2000.), form: 1. },
            rain, rain_base, rain_fall,
            wind: self.wind_aloft(g, latd),
            temperature: air.temperature_at(ground, 0., 1.), humidity, ground, tropopause, air,
        }
    }

    /// The wind aloft (geographic, m/s): the jets, the tropics' easterlies, and the systems'
    /// circulation, weakened with height.
    pub fn wind_aloft(&self, g: &Vector3<f64>, latd: f64) -> Vector3<f64> {
        let east = Vector3::y().cross(g);
        let east = if east.norm() > 1e-9 { east.normalize() } else { Vector3::x() };
        let jet = 35. * (-((latd.abs() - self.storm_track(latd)) / 9.).powi(2)).exp() - 8. * (-((latd - self.itcz()) / 14.).powi(2)).exp();
        let mut w = east * jet;
        for s in &self.systems {
            if let Some(local) = s.local(g, self.params.radius) {
                let c = s.circulation(&local);
                w += s.to_geo(&c) * if s.kind == Kind::Tropical { -0.3 } else { 0.6 };
            }
        }
        // Horizontal.
        w - g * g.dot(&w)
    }

    /// The wind near the ground (geographic, m/s, at 10 m): the general circulation's surface
    /// winds (the trades blowing west and towards the equator, the westerlies under the storm
    /// tracks, the polar easterlies) and the systems' own circulation round their centres, which
    /// is already the flow near the ground (`System::circulation`: slowed by friction and turned
    /// in across the isobars), the general circulation's dying away near a high's centre.
    pub fn surface_wind(&self, g: &Vector3<f64>) -> Vector3<f64> {
        let latd = g.y.clamp(-1., 1.).asin().to_degrees();
        let east = Vector3::y().cross(g);
        let east = if east.norm() > 1e-9 { east.normalize() } else { Vector3::x() };
        let north = g.cross(&east);
        let a = latd.abs();
        let bump = |centre: f64, width: f64| (-((a - centre) / width).powi(2)).exp();
        let trades = bump(self.params.climate.hadley * 0.5, 12.);
        let zonal = -7. * trades + 8. * bump(self.storm_track(latd), 10.) - 4. * bump(75., 8.);
        // Equatorward in the trades.
        let meridional = -latd.signum() * 3. * trades;
        // Near a high's centre the pressure gradient, and with it the wind, dies away: the
        // general circulation's winds are those of its highs and lows.
        let calm = self.systems.iter().filter(|s| s.kind == Kind::Anticyclone)
            .filter_map(|s| s.local(g, self.params.radius).map(|l| s.intensity * (-(l.norm() / s.radius).powi(2)).exp()))
            .fold(0., f64::max);
        let mut w = (east * zonal + north * meridional) * (1. - 0.9 * calm.clamp(0., 1.));
        for s in &self.systems {
            if let Some(local) = s.local(g, self.params.radius) {
                w += s.to_geo(&s.circulation(&local));
            }
        }
        w - g * g.dot(&w)
    }

    /// What is overhead at the scene's origin, in words.
    pub fn overhead(&self) -> String {
        let c = self.column(&self.frame.up);
        let name = |l: &Cloud, sheet: &str, mixed: &str, heap: &str| {
            let kind = if l.form < 0.3 { sheet } else if l.form < 0.7 { mixed } else { heap };
            format!("{} {:.0}% ({:.0}-{:.0} m)", kind, 100. * l.cover, l.base, l.top)
        };
        let mid = if c.mid.base < 2000. && c.mid.top - c.mid.base > 3000. { "nimbostratus" } else { "altostratus" };
        // Visibility in rain, by Koschmieder's 3.9 / extinction.
        let rain = if c.rain > 1e-6 { format!("{} ({:.1} km visibility)", if c.temperature < 1. { "snow" } else { "rain" }, 3.9 / c.rain / 1000.) } else { "dry".into() };
        let a = &c.air;
        let parcel = a.parcel(0.3, 2e-3, a.cap_top() + 3000.);
        let thermals = match parcel.base {
            Some(b) if parcel.top > b => format!("thermals condense at {:.0} m and rise to {:.0} m", a.ground + b, a.ground + parcel.top),
            _ => format!("thermals stop at {:.0} m, short of condensing", a.ground + parcel.top),
        };
        let fog = c.fog();
        let surface = if a.surface_inversion > 0.1 {
            format!("a surface inversion of {:.1} K over {:.0} m{}", a.surface_inversion, a.surface_depth,
                if fog > 0. { format!(" holding fog {:.0} m deep", fog) } else { String::new() })
        } else {
            "no surface inversion".into()
        };
        format!("low {}, mid {}, cirrus {:.0}%, cumulonimbus {:.0}% (to {:.0} m), {}; {:.0} °C, dew point {:.0} °C, humidity {:.0}%; \
            {}; a cap of {:.1} K at {:.0} m; {}",
            name(&c.low, "stratus", "stratocumulus", "cumulus"), name(&c.mid, mid, "altocumulus", "altocumulus"),
            100. * c.high, 100. * c.deep.cover, c.deep.top, rain, c.temperature, a.dew_point, 100. * c.humidity,
            surface, a.inversion_strength, a.ground + a.inversion_base, thermals)
    }

    /// The maps, built on first use.
    pub fn maps(&self) -> Arc<Maps> {
        self.maps.get_or_init(|| crate::geometry::build_apart(|| Arc::new(self.build_maps()))).clone()
    }

    fn build_maps(&self) -> Maps {
        use rayon::prelude::*;
        let start = web_time::Instant::now();
        let n = self.params.map_size.max(2);
        let dirs = CubeMap::corner_directions(n);
        const K: usize = 26;
        let values: Vec<[f32; K]> = dirs.par_iter().map(|d| {
            let c = self.column(&self.frame.to_geo(d));
            let w = self.frame.to_scene(&c.wind);
            let l = |x: &Cloud| [x.cover, x.base, x.top, x.form, -x.base, -x.form];
            let mut v = [0f32; K];
            let all: Vec<f64> = l(&c.low).into_iter().chain(l(&c.mid)).chain(l(&c.deep))
                .chain([w.x, w.y, w.z, c.high, c.rain, c.rain_base, c.rain_fall, c.tropopause]).collect();
            for (k, x) in all.into_iter().enumerate() { v[k] = x as f32; }
            v
        }).collect();
        let map = |k: usize| CubeMap::from_corners(n, values.iter().map(|v| v[k]).collect());
        let layer = |k: usize| LayerMaps { cover: map(k), base: map(k + 1), top: map(k + 2), form: map(k + 3), base_low: map(k + 4), form_low: map(k + 5) };
        let (low, mid, deep) = (layer(0), layer(6), layer(12));
        let wind = [map(18), map(19), map(20)];
        let (high, rain, rain_base, rain_fall) = (Arc::new(map(21)), map(22), map(23), map(24));
        drop(values);

        // Second pass: what reaches out from the convective cells. The anvils' shield, spread
        // downwind of clusters of storms; and the reach of the cells themselves, for bounds.
        let reach = self.params.cell_size * 1.25 / self.params.radius;
        let stencil: Vec<(f64, f64)> = std::iter::once((0., 0.)).chain((0..12).flat_map(|k| {
            let a = TAU * k as f64 / 12.;
            [(a.cos() * reach, a.sin() * reach), (a.cos() * reach * 0.5, a.sin() * reach * 0.5)]
        })).collect();
        let second: Vec<[f32; 6]> = dirs.par_iter().map(|d| {
            let (t1, t2) = tangents(d);
            let at = |x: f64, y: f64| (d + t1 * x + t2 * y).normalize();
            let (mut cover, mut top, mut low_base, mut high_base, mut low_top) = (0f64, f64::MIN, f64::MAX, f64::MIN, f64::MAX);
            for (x, y) in &stencil {
                let s = at(*x, *y);
                cover = cover.max(deep.cover.at(&s));
                top = top.max(deep.top.at(&s));
                low_top = low_top.min(deep.top.at(&s));
                low_base = low_base.min(deep.base.at(&s));
                high_base = high_base.max(deep.base.at(&s));
            }
            // Upwind, the storms whose anvils are carried here.
            let wv = Vector3::new(wind[0].at(d), wind[1].at(d), wind[2].at(d));
            let speed = wv.norm();
            let mut anvil = 0f64;
            if speed > 1e-6 {
                for k in 1..=6 {
                    let back = (d - wv / speed * (k as f64 * 30e3 / self.params.radius)).normalize();
                    let c = deep.cover.at(&back);
                    anvil = anvil.max(smoothstep(0.3, 0.75, c) * (1. - 0.12 * k as f64));
                }
            }
            anvil = anvil.max(smoothstep(0.35, 0.8, deep.cover.at(d)));
            [cover as f32, top as f32, -low_base as f32, high_base as f32, anvil as f32, -low_top as f32]
        }).collect();
        let map2 = |k: usize| CubeMap::from_corners(n, second.iter().map(|v| v[k]).collect());
        let maps = Maps {
            deep_reach: map2(0), deep_top_reach: map2(1), deep_base_low: map2(2), deep_base_high: map2(3), anvil: map2(4), deep_top_low: map2(5),
            low, mid, deep, wind, high, rain, rain_base, rain_fall,
        };
        println!("Weather: {} systems, maps of {} texels in {:.1?}", self.systems.len(), 6 * n * n, start.elapsed());
        maps
    }

    /// A satellite's view of the clouds over the whole planet (equirectangular, `width` wide),
    /// with the fronts drawn on, to see the weather before rendering it.
    pub fn write_map(&self, path: &str, width: usize) {
        use rayon::prelude::*;
        let maps = self.maps();
        let (w, h) = (width, width / 2);
        let pixels: Vec<[u8; 3]> = (0..w * h).into_par_iter().map(|k| {
            let (x, y) = (k % w, k / w);
            let lon = (x as f64 + 0.5) / w as f64 * TAU - PI;
            let lat = PI / 2. - (y as f64 + 0.5) / h as f64 * PI;
            let g = Weather::geo(lat.to_degrees(), lon.to_degrees());
            let s = self.frame.to_scene(&g);
            let ground: [f64; 3] = if self.is_sea(&g) { [0.02, 0.06, 0.16] } else {
                match self.ground.as_ref().and_then(|gr| gr.climate.as_ref()) {
                    Some(c) => crate::terrain::climate::Biome::of(&c.local(&g, self.ground.as_ref().unwrap().planet.regional_elevation(&g).max(0.))).albedo(),
                    None => [0.12, 0.11, 0.07],
                }
            };
            let opacity = |cover: f64, k: f64| (cover * k).clamp(0., 1.);
            let clear = (1. - opacity(maps.low.cover.at(&s), 0.75)) * (1. - opacity(maps.mid.cover.at(&s), 0.85))
                * (1. - opacity(maps.deep.cover.at(&s), 0.95)) * (1. - opacity(maps.high.at(&s), 0.4))
                * (1. - opacity(maps.anvil.at(&s), 0.7));
            let c = |k: usize| {
                let v = ground[k] * 1.8 * clear + 0.92 * (1. - clear);
                (v.clamp(0., 1.).powf(1. / 2.2) * 255.) as u8
            };
            [c(0), c(1), c(2)]
        }).collect();
        let mut img = image::RgbImage::new(w as u32, h as u32);
        for (k, p) in pixels.iter().enumerate() {
            img.put_pixel((k % w) as u32, (k / w) as u32, image::Rgb(*p));
        }
        // The fronts: warm red, cold blue, occluded purple; lows and highs as dots.
        let mut plot = |g: &Vector3<f64>, colour: [u8; 3], size: i64| {
            let lat = g.y.clamp(-1., 1.).asin();
            let lon = (-g.z).atan2(g.x);
            let x = ((lon + PI) / TAU * w as f64) as i64;
            let y = ((PI / 2. - lat) / PI * h as f64) as i64;
            for dy in -size..=size {
                for dx in -size..=size {
                    let (px, py) = ((x + dx).rem_euclid(w as i64), y + dy);
                    if py >= 0 && py < h as i64 {
                        img.put_pixel(px as u32, py as u32, image::Rgb(colour));
                    }
                }
            }
        };
        for s in self.systems.iter().filter(|s| s.intensity > 0.15) {
            let colour = match s.kind { Kind::Cyclone => [200, 30, 30], Kind::Anticyclone => [30, 60, 200], Kind::Tropical => [230, 120, 0] };
            plot(&s.centre, colour, 3);
            for (k, f) in s.fronts.iter().enumerate() {
                let colour = [[220, 40, 40], [40, 90, 230], [160, 50, 200]][k.min(2)];
                for pair in f.points.windows(2) {
                    for t in 0..8 {
                        let v = pair[0] + (pair[1] - pair[0]) * (t as f64 / 8.);
                        let arc = v.norm() / self.params.radius;
                        let dir = if v.norm() > 0. { s.to_geo(&(v / v.norm())) } else { Vector3::zeros() };
                        plot(&(s.centre * arc.cos() + dir * arc.sin()), colour, 0);
                    }
                }
            }
        }
        // And the scene's site.
        plot(&self.frame.up, [255, 255, 0], 2);
        img.save(path).unwrap_or_else(|e| panic!("Can't write the weather map {}: {}", path, e));
        println!("Weather: wrote a map to {}", path);
    }
}

/// `g` turned east by `angle` radians about the geographic axis (+y): longitude increases
/// towards -z from +x (`Domain::frame`), so east is y × g.
pub(crate) fn rotate_about_y(g: &Vector3<f64>, angle: f64) -> Vector3<f64> {
    rotate(g, &Vector3::y(), angle)
}

/// `v` turned by `angle` radians about the unit `axis`, right-handed (Rodrigues).
pub(crate) fn rotate(v: &Vector3<f64>, axis: &Vector3<f64>, angle: f64) -> Vector3<f64> {
    let (s, c) = angle.sin_cos();
    v * c + axis.cross(v) * s + axis * axis.dot(v) * (1. - c)
}

/// Two unit vectors perpendicular to `d` and each other.
pub(crate) fn tangents(d: &Vector3<f64>) -> (Vector3<f64>, Vector3<f64>) {
    let a = if d.x.abs() < 0.9 { Vector3::x() } else { Vector3::y() };
    let t1 = d.cross(&a).normalize();
    (t1, d.cross(&t1))
}

/// The weather for a scene object's description, built once per process and shared by the
/// layers it renders as.
pub fn weather(key: &str, build: impl FnOnce() -> Weather) -> Arc<Weather> {
    static CACHE: OnceLock<Mutex<HashMap<String, Arc<Weather>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = cache.lock().unwrap();
    if let Some(w) = map.get(key) {
        return w.clone();
    }
    let w = Arc::new(build());
    map.insert(key.to_string(), w.clone());
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    fn weather(seed: u64) -> Weather {
        let mut p = WeatherParams::new(seed);
        p.map_size = 32;
        Weather::new(p, None)
    }

    /// Weather at 50°N with the sun at `elevation` degrees over the origin (the heating lags it
    /// by `convection_lag`, here none).
    fn with_sun(elevation: f64) -> Weather {
        let mut p = WeatherParams::new(1);
        p.map_size = 32;
        p.site = (50., 10.);
        p.convection_lag = 0.;
        let e = elevation.to_radians();
        p.sun = Some(Vector3::new(0., e.sin(), -e.cos()));
        Weather::new(p, None)
    }

    /// The sounding at 50°N, 10°E, inland and still, `hour` hours after noon, the sun at
    /// declination `declination` degrees: (temperature, humidity) the day's mean.
    fn sounding_at(hour: f64, declination: f64, temperature: f64, humidity: f64) -> crate::weather::boundary_layer::BoundaryLayer {
        let mut p = WeatherParams::new(1);
        p.map_size = 32;
        p.site = (50., 10.);
        let frame = GeoFrame::new(50., 10.);
        p.sun = Some(frame.to_scene(&Weather::geo(declination, 10. - 15. * hour)));
        let w = Weather::new(p, None);
        w.boundary_layer(&w.frame.up, temperature, 100., humidity, 1., 0., 800., 0.1, 0.2, 900., 0., 1.)
    }

    #[test]
    fn test_fog_forms_overnight_and_burns_off_in_the_morning() {
        // An autumn night, the sun rising about 6:40.
        let fog = |hour: f64| {
            let a = sounding_at(hour - 12., -5., 9., 0.9);
            (a.fog_layer(a.ground, 1., 0.), a)
        };
        let (evening, _) = fog(19.);
        let (dawn, a) = fog(6.5);
        let (morning, m) = fog(10.);
        let (noon, n) = fog(12.5);
        assert!(evening.is_none_or(|l| l.1 < dawn.unwrap().1), "{:?} {:?}", evening, dawn);
        let (base, top) = dawn.unwrap_or_else(|| panic!("fog at dawn: {:?}", a));
        assert!(base == 0. && top > 20., "{} {}", base, top);
        // Mid-morning it lifts from the ground, or has gone; by noon it is gone.
        assert!(m.mixed_below > 0. && morning.is_none_or(|l| l.0 > 0.), "{:?} {:?}", morning, m);
        assert!(noon.is_none() && n.surface_inversion < 0.5, "{:?} {:?}", noon, n);
    }

    #[test]
    #[ignore]
    fn print_a_morning() {
        for k in 0..30 {
            let hour = 16. + k as f64;
            let a = sounding_at(hour % 24. - 12., -5., 9., 0.9);
            println!("{:4.1} h: T {:5.1} Td {:5.1} S {:4.1} over {:4.0} mixed {:4.0}  fog {:?}", hour % 24., a.temperature, a.dew_point,
                a.surface_inversion, a.surface_depth, a.mixed_below, a.fog_layer(a.ground, 1., 0.));
        }
    }

    #[test]
    fn test_inversion_lasts_the_day_over_snow() {
        // Midwinter, a snowy mean of -6 °C: at noon the low sun hasn't spent the night's cold.
        let a = sounding_at(0.5, -22., -6., 0.85);
        assert!(a.surface_inversion > 3. && a.mixed_below < a.surface_depth, "{:?}", a);
    }

    #[test]
    fn test_clear_calm_winter_nights_make_ground_fog() {
        let w = with_sun(-30.);
        let g = w.frame.up;
        // Inland, near freezing, humid: (temperature, ground, humidity, land, sea, rainfall,
        // instability, subsidence, inversion, overcast, wind).
        let night = |overcast: f64, wind: f64| w.boundary_layer(&g, 1., 100., 0.85, 1., 0., 800., 0.1, 0.2, 900., overcast, wind);
        let still = night(0., 1.);
        assert!(still.surface_inversion > 4. && still.temperature < -2., "{:?}", still);
        let depth = still.fog_depth(still.ground, 1., 0.);
        assert!(depth > 10. && depth < 300., "{} {:?}", depth, still);
        // A windy or overcast night mixes or blankets the air: no fog.
        assert_eq!(night(0., 9.).fog_depth(100., 1., 0.), 0.);
        assert_eq!(night(1., 1.).fog_depth(100., 1., 0.), 0.);
        // By day it has gone.
        let day = with_sun(15.).boundary_layer(&g, 1., 100., 0.85, 1., 0., 800., 0.1, 0.2, 900., 0., 1.);
        assert_eq!(day.fog_depth(100., 1., 0.), 0.);
        // (Over snow it lasts the day: `test_inversion_lasts_the_day_over_snow`.)
        assert!(day.surface_inversion < 0.5, "{:?}", day);
    }

    #[test]
    fn test_inversions_prevent_cumulus() {
        let w = with_sun(55.);
        let g = w.frame.up;
        // A summer afternoon inland, under a high cap: thermals condense into cumulus.
        let open = w.boundary_layer(&g, 20., 100., 0.6, 1., 0., 800., 0.6, 0., 1800., 0., 3.);
        assert!(open.surface_inversion == 0. && open.parcel(1.2, 2e-3, 5000.).cloud_depth() > 200., "{:?} {:?}", open, open.parcel(1.2, 2e-3, 5000.));
        // A high's subsiding air brings a strong cap down below their condensation level.
        let capped = w.boundary_layer(&g, 20., 100., 0.6, 1., 0., 800., 0.6, 0.8, 700., 0., 3.);
        assert_eq!(capped.parcel(1.2, 2e-3, 5000.).cloud_depth(), 0., "{:?}", capped);
        // At night thermals don't rise at all.
        let night = with_sun(-20.).boundary_layer(&g, 20., 100., 0.6, 1., 0., 800., 0.6, 0., 1800., 0., 1.);
        assert!(night.parcel(1.2, 2e-3, 5000.).top < 200.);
    }

    #[test]
    fn test_surface_winds() {
        let mut p = WeatherParams::new(3);
        p.map_size = 8;
        p.systems = vec![];
        let calm = Weather::new(p.clone(), None);
        let at = |w: &Weather, latd: f64| {
            let g = Vector3::new(latd.to_radians().cos(), latd.to_radians().sin(), 0.);
            let v = w.surface_wind(&g);
            let east = Vector3::y().cross(&g).normalize();
            (v.dot(&east), v.dot(&g.cross(&east)), v.norm())
        };
        // The trades blow west and towards the equator; the westerlies east under the storm
        // tracks.
        let (u, v, _) = at(&calm, 15.);
        assert!(u < -3. && v < 0., "{} {}", u, v);
        let (u, v, _) = at(&calm, -15.);
        assert!(u < -3. && v > 0., "{} {}", u, v);
        let (u, _, _) = at(&calm, calm.storm_track(50.));
        assert!(u > 4., "{}", u);
        // Round a tropical cyclone, a storm.
        let mut p = p;
        p.systems = vec![SystemSpec { kind: Kind::Tropical, lat_lon: Some((18., 0.)), offset: None, radius: None, intensity: None,
            stage: None, tilt: None, eye: None, velocity: None }];
        let storm = Weather::new(p, None);
        let s = &storm.systems[0];
        let near = (1..200).map(|k| {
            let latd = 18. + k as f64 * 0.02;
            at(&storm, latd).2
        }).fold(0., f64::max);
        assert!(near > 25., "{} (eye {}, radius {})", near, s.eye, s.radius);
    }

    #[test]
    fn test_frame_round_trips() {
        let f = GeoFrame::new(50., -20.);
        assert!((f.to_geo(&Vector3::y()) - f.up).norm() < 1e-12);
        let s = Vector3::new(0.3, -0.5, 0.8).normalize();
        assert!((f.to_scene(&f.to_geo(&s)) - s).norm() < 1e-12);
        // The geographic north pole is up and away from the viewer (-z) at the site.
        let pole = f.to_scene(&Vector3::y());
        assert!(pole.z < 0. && pole.y > 0.);
    }

    #[test]
    fn test_systems_are_placed_by_seed() {
        let (a, b) = (weather(1), weather(2));
        assert!(!a.systems.is_empty());
        let centres = |w: &Weather| w.systems.iter().map(|s| s.centre).collect::<Vec<_>>();
        assert_eq!(centres(&a), centres(&weather(1)));
        assert_ne!(centres(&a), centres(&b));
        // Cyclones in the storm tracks, highs in the subtropics, both hemispheres.
        for s in &a.systems {
            let lat = s.centre.y.asin().to_degrees().abs();
            match s.kind {
                Kind::Cyclone => assert!((25. ..=75.).contains(&lat)),
                Kind::Anticyclone => assert!((15. ..=50.).contains(&lat)),
                Kind::Tropical => assert!((10. ..=25.).contains(&lat)),
            }
        }
        assert!(a.systems.iter().any(|s| s.centre.y > 0.) && a.systems.iter().any(|s| s.centre.y < 0.));
    }

    #[test]
    fn test_warm_front_sequence() {
        // Approaching a warm front from the cold side: cirrus far ahead, then the mid cloud's
        // base lowering, and rain only near the front.
        let mut p = WeatherParams::new(3);
        p.cyclones = 0;
        p.anticyclones = 0;
        p.tropical_cyclones = 0;
        p.systems = vec![SystemSpec { kind: Kind::Cyclone, lat_lon: Some((50., 0.)), offset: None, radius: Some(1.2e6),
            intensity: Some(1.), stage: Some(0.3), tilt: Some(0.), eye: None, velocity: None }];
        let w = Weather::new(p, None);
        let s = &w.systems[0];
        // Points ahead of (poleward of) the middle of the warm front, at increasing distances.
        let warm = &s.fronts[0];
        let mid = warm.points[12];
        let normal = { let t = warm.points[13] - warm.points[11]; Vector2::new(-t.y, t.x).normalize() };
        let at = |d: f64| {
            let v = mid + normal * d;
            let arc = v.norm() / w.params.radius;
            w.column(&(s.centre * arc.cos() + s.to_geo(&(v / v.norm())) * arc.sin()))
        };
        let (near, middle, far) = (at(100e3), at(450e3), at(1000e3));
        assert!(near.mid.cover > 0.5 && middle.mid.cover > 0.3, "{:?} {:?}", near.mid, middle.mid);
        assert!(near.mid.base < middle.mid.base, "{} {}", near.mid.base, middle.mid.base);
        assert!(far.high > 0.3 && far.mid.cover < near.mid.cover, "{} {}", far.high, far.mid.cover);
        assert!(near.rain > 0. && near.rain > far.rain);
    }

    #[test]
    fn test_columns_are_sane() {
        let w = weather(5);
        let mut rng = Pcg32::new(1, 0);
        let mut deep_tropics = 0.;
        let mut deep_poles = 0.;
        for _ in 0..3000 {
            let g = crate::geometry::point_on_unit_sphere(rng.next_f64(), rng.next_f64());
            let c = w.column(&g);
            for l in [&c.low, &c.mid, &c.deep] {
                assert!((0. ..=1.).contains(&l.cover) && l.top > l.base, "{:?}", l);
                assert!((0. ..=1.).contains(&l.form));
            }
            assert!(c.deep.top <= c.tropopause + 1. && c.mid.top <= c.tropopause);
            assert!((0. ..=1.).contains(&c.high) && c.rain >= 0.);
            let lat = g.y.asin().to_degrees().abs();
            if lat < 15. { deep_tropics += c.deep.cover; }
            if lat > 65. { deep_poles += c.deep.cover; }
        }
        assert!(deep_tropics > 5. * deep_poles, "{} {}", deep_tropics, deep_poles);
    }

    #[test]
    fn test_maps_match_columns() {
        let w = weather(6);
        let maps = w.maps();
        let d = crate::planet::CubeSphere { size: 32 }.direction(2, 7., 11.);
        let c = w.column(&w.frame.to_geo(&d));
        assert!((maps.low.cover.at(&d) - c.low.cover).abs() < 1e-5);
        assert!((maps.mid.top.at(&d) - c.mid.top).abs() < 1e-2);
        assert!((maps.mid.base_low.at(&d) + c.mid.base).abs() < 1e-2);
        assert!(maps.deep_reach.at(&d) >= c.deep.cover - 1e-6);
    }

    fn at_time(seed: u64, time: f64) -> Weather {
        let mut p = WeatherParams::new(seed);
        p.map_size = 32;
        p.time = time;
        Weather::new(p, None)
    }

    #[test]
    fn test_systems_move_and_live() {
        // Over a few minutes each random system moves a little, and the count never changes.
        let (a, b) = (at_time(4, 1e5), at_time(4, 1e5 + 600.));
        assert_eq!(a.systems.len(), b.systems.len());
        for (x, y) in a.systems.iter().zip(&b.systems) {
            let moved = (x.centre - y.centre).norm() * a.params.radius;
            let speed = match x.kind { Kind::Cyclone => 12.1, Kind::Anticyclone => 3., Kind::Tropical => 5.4 };
            assert!((moved / 600. - speed).abs() < 0.2 * speed + 0.5, "{:?}: {} m/s", x.kind, moved / 600.);
            assert!((x.intensity - y.intensity).abs() < 0.02 && (x.stage - y.stage).abs() < 0.01);
        }
        // Cyclones drift east.
        let c = a.systems.iter().position(|s| s.kind == Kind::Cyclone).unwrap();
        let east = Vector3::y().cross(&a.systems[c].centre).normalize();
        assert!((b.systems[c].centre - a.systems[c].centre).dot(&east) > 0.);
        // A scene's cyclone occludes and fills.
        let spec = SystemSpec { kind: Kind::Cyclone, lat_lon: Some((50., 0.)), offset: None, radius: None, intensity: Some(1.),
            stage: Some(0.2), tilt: None, eye: None, velocity: None };
        let with = |t: f64| { let mut p = WeatherParams::new(4); p.time = t; p.systems = vec![spec.clone()]; Weather::new(p, None).systems[0].clone() };
        let (young, old, gone) = (with(0.), with(2. * DAY), with(6. * DAY));
        assert!(old.stage > young.stage && old.intensity == 1. && gone.intensity < 0.05);
    }

    #[test]
    fn test_weather_changes_smoothly() {
        // Seconds apart, at any time (across slots' rebirths too), columns barely change;
        // days apart they're another sky.
        let mut rng = Pcg32::new(9, 0);
        let points: Vec<Vector3<f64>> = (0..3000).map(|_| crate::geometry::point_on_unit_sphere(rng.next_f64(), rng.next_f64())).collect();
        let change = |t1: f64, t2: f64| {
            let (a, b) = (at_time(3, t1), at_time(3, t2));
            points.iter().map(|g| {
                let (x, y) = (a.column(g), b.column(g));
                (x.low.cover - y.low.cover).abs().max((x.mid.cover - y.mid.cover).abs()).max((x.deep.cover - y.deep.cover).abs()).max((x.high - y.high).abs())
            }).fold(0., f64::max)
        };
        // (The steepest thresholds change some points by a few hundredths a minute, and a tenth
        // as much in six seconds: steep, but no jumps.)
        for t in [0., 1.3 * DAY, 3.7 * DAY, 9.1 * DAY] {
            let step = change(t, t + 6.);
            assert!(step < 0.015, "at {}: {}", t, step);
        }
        assert!(change(0., 2. * DAY) > 0.5);
    }

    #[test]
    fn test_season_advances_without_a_sun() {
        let at = |t: f64| { let mut p = WeatherParams::new(1); p.day_of_year = 80.; p.time = t; Weather::new(p, None) };
        let (a, b) = (at(0.), at(30. * DAY));
        assert!((a.declination - b.declination).abs() > 0.05);
    }
}
