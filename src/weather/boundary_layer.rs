//! # The boundary layer
//!
//! The lowest kilometre or two of the air, as a sounding: its temperature and moisture by
//! height, and the particles it carries. Fog, haze and whether cumulus can form all follow
//! from it, rather than being set apart (R. B. Stull, "An Introduction to Boundary Layer
//! Meteorology", Kluwer 1988, chapters 1 and 12; C. D. Whiteman, "Mountain Meteorology",
//! Oxford University Press 2000, chapters 5 and 13; I. Gultepe et al., "Fog research: a review
//! of past achievements and future perspectives", Pure and Applied Geophysics 164, 2007).
//!
//! The sounding, from the ground up:
//!
//! - **The surface layer.** On a clear, calm night (and all day in a snowy winter, when the
//!   sun is too low and the snow too bright for the ground to warm) the ground radiates its
//!   heat away and chills the air touching it: a surface inversion, `surface_inversion` K
//!   colder at the ground than `surface_depth` m up, most of the change near the ground. On
//!   slopes the chilled air drains downhill and pools in the valleys, so the layer is measured
//!   from the *floor* the cold air pools over (`procedural::fog`), and deepens in deep valleys.
//! - **The mixed layer**, stirred by thermals by day (and left as a residual layer at night):
//!   its potential temperature and moisture uniform, so its temperature falls at the dry
//!   adiabatic `lapse_rate` and its dew point is the same throughout (`dew_point`).
//! - **The capping inversion** at `inversion_base`, `inversion_strength` K warmer over
//!   `inversion_depth` m: the lid of subsiding, dry air (`dryness`) that thermals can't rise
//!   through, unless they are warm enough.
//! - **The free troposphere**, cooling at `free_lapse` above it.
//!
//! What it makes:
//!
//! - **Fog** wherever the air is cooled below its dew point: liquid water by saturation
//!   adjustment (`thermo::condensed`), shared among droplets grown on the aerosol, so that
//!   polluted air (more nuclei) makes more, smaller droplets and a denser fog from the same
//!   water (S. Twomey, "The influence of pollution on the shortwave albedo of clouds", Journal
//!   of the Atmospheric Sciences 34, 1977). Its top is where the warming with height in the
//!   surface inversion brings the air back above its dew point: shallow ground fog on a
//!   lightly chilled night, a deep pool in a valley.
//! - **Haze**: the dry aerosol's extinction (`Aerosol`), swollen as its particles take up
//!   water in humid air (G. Hänel, "The properties of atmospheric aerosol particles as
//!   functions of the relative humidity at thermodynamic equilibrium with the surrounding
//!   moist air", Advances in Geophysics 19, 1976: f(RH) = (1 - RH)^-γ, so mist just short of
//!   saturation), held beneath the inversions: mixed through the boundary layer by day,
//!   trapped thick in the surface layer under a strong night or winter inversion (`trapping`),
//!   and thinning above the cap.
//! - **Cumulus, or not** (`BoundaryLayer::parcel`): a thermal lifted from the ground, a little
//!   warmer than the air (`excess`) and mixing with it as it rises (`entrainment`), cools at the
//!   dry adiabatic rate until it saturates at its lifting condensation level, the cloud's flat
//!   base, then at the moist rate, until its buoyancy (its kinetic energy) runs out. A
//!   surface inversion stops thermals at the ground; a capping inversion below the condensation
//!   level stops them before they can condense, so no cumulus; one above it caps the cumulus
//!   (and where the air under it is humid, the clouds spread out under it as stratocumulus).

use crate::weather::thermo::{self, DRY_LAPSE, GRAVITY, SEA_LEVEL_PRESSURE, WATER_DENSITY};

/// The particles the air carries: dust, smoke, sea salt, sulphates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aerosol {
    /// Extinction (per metre) of the dry aerosol in the mixed layer, at RH 40% or less: 3.9 /
    /// visibility (Koschmieder).
    pub extinction: f64,
    /// Cloud condensation nuclei (per cm³), which become fog's droplets.
    pub nuclei: f64,
    /// Hänel's exponent γ: how much the particles swell in humid air (0.2 for dust, 0.5 for
    /// continental, 0.7 for sea salt).
    pub growth: f64,
    /// Its colour, dry: its Ångström exponent (how much more it scatters blue than red, its
    /// extinction going as λ^-α) and its single-scattering albedo at 680, 550 and 440 nm (the
    /// share of its extinction that scatters, the rest absorbed: soot absorbs at every
    /// wavelength, dust most in the blue).
    pub angstrom: f64,
    pub albedo: [f64; 3],
}

impl Aerosol {
    /// Some aerosols, roughly as the literature has them (O. Hess, P. Koepke and I. Schult,
    /// "Optical properties of aerosols and clouds: the software package OPAC", Bulletin of the
    /// American Meteorological Society 79, 1998; J. H. Seinfeld and S. N. Pandis, "Atmospheric
    /// Chemistry and Physics", 2nd ed., Wiley 2006, chapters 2 and 17).
    pub fn preset(name: &str) -> Option<Aerosol> {
        // Visibilities about 300, 150, 80, 25 and 30 km dry; dust grows little in humid air.
        // Sea salt is large and nearly neutral, smoke and sulphate small (α near 1.5), and dust
        // large but absorbing in the blue (its iron oxides), so yellow-brown; urban air holds
        // soot (OPAC's types; Dubovik et al., "Variability of absorption and optical properties
        // of key aerosol types observed in worldwide locations", Journal of the Atmospheric
        // Sciences 59, 2002: ω 0.8 to 0.9 in cities, 0.97 for clean continental air).
        let (extinction, nuclei, growth, angstrom, albedo) = match name {
            "clean" | "arctic" => (1.3e-5, 60., 0.6, 1.3, [0.97, 0.97, 0.97]),
            "maritime" => (2.6e-5, 120., 0.7, 0.4, [0.99, 0.99, 0.99]),
            "continental" => (5e-5, 400., 0.5, 1.3, [0.92, 0.93, 0.93]),
            "urban" | "polluted" => (1.6e-4, 2000., 0.45, 1.5, [0.84, 0.83, 0.80]),
            "desert" | "dust" => (1.3e-4, 250., 0.2, 0.2, [0.97, 0.93, 0.84]),
            _ => return None,
        };
        Some(Aerosol { extinction, nuclei, growth, angstrom, albedo })
    }

    /// How much the extinction grows at relative humidity `rh` over its dry value (Hänel),
    /// from RH 40%, and taken no further than RH 99.5%: past that, the particles that would
    /// grow more are activated into droplets, which `BoundaryLayer::fog_extinction` counts.
    pub fn swelling(&self, rh: f64) -> f64 {
        let rh = rh.clamp(0.4, 0.995);
        ((1. - rh) / 0.6).powf(-self.growth)
    }

    /// Its colour at relative humidity `rh`: as its particles take up water they grow, so
    /// scatter more evenly across the spectrum (the Ångström exponent falling as the square
    /// root of the swelling), and their absorption, unchanged, is a smaller share of the more
    /// they scatter.
    pub fn colour(&self, rh: f64) -> (f64, [f64; 3]) {
        let f = self.swelling(rh);
        (self.angstrom / f.sqrt(), self.albedo.map(|w| 1. - (1. - w) / f))
    }

    /// The most `swelling` can be.
    pub fn most_swelling(&self) -> f64 {
        self.swelling(1.)
    }

    /// Fog droplets per cubic metre: a share of the nuclei, as fog's small supersaturations
    /// activate only the larger ones (Gultepe et al. 2007: 50 to 500 per cm³).
    pub fn droplets(&self) -> f64 {
        0.3 * self.nuclei * 1e6
    }
}

/// The sounding. Heights are above the ground (`ground`, an altitude) unless named as
/// altitudes; temperatures in °C.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoundaryLayer {
    /// The altitude (m) of the open ground the sounding is for.
    pub ground: f64,
    /// The air's temperature at the ground (°C), with any surface inversion's chill.
    pub temperature: f64,
    /// The mixed layer's dew point (°C): its moisture.
    pub dew_point: f64,
    /// How much warmer (K) the air is at the top of the surface inversion than at the
    /// ground, and how deep it is (m).
    pub surface_inversion: f64,
    pub surface_depth: f64,
    /// How high (m) the morning's heating has mixed the surface layer from the ground up:
    /// below it the air is stirred to the same potential temperature, so the inversion and
    /// any fog in it begin there, the fog's base lifting as the sun burns it off from below.
    pub mixed_below: f64,
    /// How the mixed layer cools with height, K/m (dry adiabatic when mixed).
    pub lapse_rate: f64,
    /// The capping inversion: its base above the ground (m, the mixed layer's top), how much
    /// warmer it is at its top (K), and how deep (m).
    pub inversion_base: f64,
    pub inversion_strength: f64,
    pub inversion_depth: f64,
    /// How the air cools above the cap, K/m.
    pub free_lapse: f64,
    /// The share of the mixed layer's vapour the air above the cap holds.
    pub dryness: f64,
    pub aerosol: Aerosol,
    /// How much thicker the haze is at the ground under a strong surface inversion, which
    /// traps the smoke and dust of the ground beneath it: by `trapping` per 5 K, up to 10.
    pub trapping: f64,
}

/// A thermal's ascent (`BoundaryLayer::parcel`): its lifting condensation level, if it
/// reaches it (the cloud's base), and the height (m above the ground) at which it stops.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Parcel {
    pub base: Option<f64>,
    pub top: f64,
}

impl Parcel {
    /// How deep a cloud it makes (m): 0 if it doesn't condense.
    pub fn cloud_depth(&self) -> f64 {
        self.base.map_or(0., |b| (self.top - b).max(0.))
    }
}

/// The most liquid water (kg/kg) fog holds, approached as the air is chilled further past its
/// dew point (Gultepe et al. 2007: radiation fog's liquid water content 0.05 to 0.3 g/m³,
/// seldom above 0.5).
pub const FOG_WATER: f64 = 3e-4;
/// How far below its dew point (K) mature fog holds its air, at its base (and three times as
/// far at its top): the water it holds (`mature_fog`).
const SUBSATURATION: f64 = 0.5;
/// Over how many kelvin of the ground's air below its dew point fog matures.
const MATURING: f64 = 1.5;
/// Over how many metres above the cap the vapour thins by e.
const MOISTURE_SCALE: f64 = 2500.;
/// Over how many metres above the cap the aerosol thins by e, and the share left just above it.
const AEROSOL_SCALE: f64 = 1500.;
const AEROSOL_ABOVE: f64 = 0.25;
/// The aerosol above the cap is cut off this many `AEROSOL_SCALE`s up (fading to nothing).
const AEROSOL_SCALES: f64 = 4.;

impl Default for BoundaryLayer {
    /// A mild, hazy afternoon: 15 °C, dew point 8 °C, a mixed layer 1200 m deep under a
    /// 2 K cap, continental aerosol.
    fn default() -> BoundaryLayer {
        BoundaryLayer {
            ground: 0., temperature: 15., dew_point: 8., surface_inversion: 0., surface_depth: 150., mixed_below: 0.,
            lapse_rate: DRY_LAPSE, inversion_base: 1200., inversion_strength: 2., inversion_depth: 200.,
            free_lapse: 0.0065, dryness: 0.5, aerosol: Aerosol::preset("continental").unwrap(), trapping: 1.,
        }
    }
}

impl BoundaryLayer {
    /// Pressure (Pa) at altitude `z`.
    pub fn pressure(z: f64) -> f64 {
        thermo::pressure_at(z, SEA_LEVEL_PRESSURE)
    }

    /// The mixed layer's vapour (kg/kg).
    pub fn vapour(&self) -> f64 {
        thermo::saturation_mixing_ratio(self.dew_point + 273.15, BoundaryLayer::pressure(self.ground))
    }

    /// The cap's top, above the ground.
    pub fn cap_top(&self) -> f64 {
        self.inversion_base + self.inversion_depth
    }

    /// How much colder the ground's air is than the mixed layer's, extrapolated down to it:
    /// the surface inversion's warming plus the mixed layer's lapse over its depth (once the
    /// inversion is more than a degree or so).
    fn chill(&self) -> f64 {
        // The layer of chilled air grows with the inversion, so a vanishing one leaves the mixed
        // layer reaching the ground.
        let s = self.surface_inversion.max(0.);
        let grown = (s / 1.5).min(1.);
        s + self.lapse_rate * self.surface_depth * grown * grown * (3. - 2. * grown)
    }

    /// The temperature (°C) at `h` m above the ground, without the surface layer: the mixed
    /// layer's, the cap's, the free air's.
    pub fn background(&self, h: f64) -> f64 {
        let t0 = self.temperature + self.chill();
        let zi = self.inversion_base;
        if h <= zi {
            return t0 - self.lapse_rate * h;
        }
        let ti = t0 - self.lapse_rate * zi;
        let d = self.inversion_depth.max(1.);
        if h <= zi + d {
            return ti + self.inversion_strength * (h - zi) / d;
        }
        ti + self.inversion_strength - self.free_lapse * (h - zi - d)
    }

    /// How deep the surface layer is over a pool `pool` times as cold as open ground.
    fn layer_depth(&self, pool: f64) -> f64 {
        self.surface_depth.max(1.) * pool.sqrt()
    }

    /// The dew point (°C) at altitude `z`.
    pub fn dew_point_at(&self, z: f64) -> f64 {
        thermo::dew_point(self.vapour_at(z - self.ground), BoundaryLayer::pressure(z)) - 273.15
    }

    /// Fog that has matured over a floor at altitude `floor`: how deep it is (m), and how far it
    /// has matured (0 to 1).
    ///
    /// Fog that forms in the chilled air at the ground doesn't stay a film there: its top
    /// radiates and cools, overturning it, and it deepens into a well-mixed saturated layer
    /// with the inversion lifted to its top (R. J. Price, "Radiation fog. Part I: observations of
    /// stability and drop size distributions", Boundary-Layer Meteorology 139, 2011). The cold
    /// it holds is the surface layer's (its chill, over a third of its depth), now spread
    /// through a layer at its dew point, so the fog is as deep as that cold, over how far the
    /// mixed layer's air is from its dew point. It matures as the ground's air falls
    /// `MATURING` K below its dew point.
    pub fn mature_fog(&self, floor: f64, pool: f64) -> (f64, f64) {
        if self.surface_inversion <= 0. {
            return (0., 0.);
        }
        let chill = self.chill() * pool;
        let deficit = self.background(floor - self.ground) - self.dew_point_at(floor);
        let margin = chill - deficit;
        if margin <= 0. {
            return (0., 0.);
        }
        let x = (margin / MATURING).min(1.);
        let content = chill * self.layer_depth(pool) / 3.;
        let depth = (content / (deficit + SUBSATURATION).max(0.5)).min((self.inversion_base - (floor - self.ground)).max(0.));
        (depth, x * x * (3. - 2. * x))
    }

    /// How much the surface layer chills the air at altitude `z`, `above` m over the floor its
    /// cold air pools on, `pool` times as much as over open ground: as first chilled, most at
    /// the floor and none at the layer's top; and as fog matures (`mature_fog`), the air through
    /// the fog's depth held just below its dew point (by `SUBSATURATION`, more towards the top,
    /// where mature fog holds most water), the inversion over its top. Below `mixed_below`
    /// (deeper in a pool, as the layer is) the morning's heating has mixed it.
    pub fn surface_chill(&self, z: f64, above: f64, pool: f64) -> f64 {
        if self.surface_inversion <= 0. {
            return 0.;
        }
        let depth = self.layer_depth(pool);
        let floor = z - above;
        // The morning's heating: below `mixed` the air is stirred to the potential temperature
        // the night's inversion had at its top, having spent `burned` of the night's cold.
        let mixed = (self.mixed_below * pool.sqrt()).min(depth);
        let u = mixed / depth;
        let burned = 1. - (1. - u) * (1. - u) * (1. + 2. * u);
        let x = (above.max(mixed) / depth).clamp(0., 1.);
        let first = self.chill() * pool * (1. - x) * (1. - x);
        if mixed > 0. && above < mixed {
            return first;
        }
        let (fog, maturity) = self.mature_fog(floor, pool);
        let maturity = maturity * (1. - burned);
        if maturity <= 0. {
            return first;
        }
        let held = |h: f64| {
            let at = floor + h;
            self.background(at - self.ground) - self.dew_point_at(at) + SUBSATURATION * (0.4 + 1.2 * (h / fog.max(1.)).min(1.))
        };
        let mature = if above < fog {
            held(above.max(0.))
        } else {
            let w = (above - fog) / (0.5 * depth);
            (held(fog) * (1. - w).max(0.).powi(2)).max(first)
        };
        first + (mature - first) * maturity
    }

    /// The temperature (°C) at altitude `z`, `above` m over the floor the cold air pools on.
    pub fn temperature_at(&self, z: f64, above: f64, pool: f64) -> f64 {
        self.background(z - self.ground) - self.surface_chill(z, above, pool)
    }

    /// How high above its floor (m) the surface layer can chill the air at all.
    pub fn chilled_height(&self, floor: f64, pool: f64) -> f64 {
        let depth = self.layer_depth(pool);
        depth.max(self.mature_fog(floor, pool).0 + 0.5 * depth)
    }

    /// Vapour (kg/kg) at `h` m above the ground: the mixed layer's, falling through the cap to
    /// `dryness` of it, then thinning.
    pub fn vapour_at(&self, h: f64) -> f64 {
        let q = self.vapour();
        let zi = self.inversion_base;
        let d = self.inversion_depth.max(1.);
        if h <= zi {
            q
        } else if h <= zi + d {
            q * (1. - (1. - self.dryness) * (h - zi) / d)
        } else {
            q * self.dryness * (-(h - zi - d) / MOISTURE_SCALE).exp()
        }
    }

    /// Relative humidity (0 to 1, more where supersaturated) at altitude `z`, `above` the
    /// floor, warmed by `warmth` K.
    pub fn humidity_at(&self, z: f64, above: f64, pool: f64, warmth: f64) -> f64 {
        let t = self.temperature_at(z, above, pool) + warmth + 273.15;
        thermo::relative_humidity(self.vapour_at(z - self.ground), t, BoundaryLayer::pressure(z))
    }

    /// Fog's liquid water (kg/kg) at altitude `z`, `above` the floor, warmed by `warmth` K: what
    /// the surface layer's chill condenses, beyond anything the mixed layer would hold there
    /// without it (which is the low cloud's: stratus, not fog).
    pub fn liquid_at(&self, z: f64, above: f64, pool: f64, warmth: f64) -> f64 {
        let chill = self.surface_chill(z, above, pool);
        if chill <= 0. {
            return 0.;
        }
        let t = self.background(z - self.ground) + warmth + 273.15;
        let q = self.vapour_at(z - self.ground);
        let p = BoundaryLayer::pressure(z);
        (thermo::condensed(q, t - chill, p) - thermo::condensed(q, t, p)).max(0.)
    }

    /// The extinction (per metre) of fog holding `liquid` kg/kg at altitude `z`: its water
    /// (at most about `FOG_WATER`) shared among the aerosol's droplets (`Aerosol::droplets`), each of radius r = (3 LWC /
    /// (4π ρ_w N))^⅓, so extinction 2 π r² N (the large particles' efficiency, 2). Returns the
    /// extinction and the radius (µm).
    pub fn fog_extinction(&self, liquid: f64, z: f64) -> (f64, f64) {
        if liquid <= 0. {
            return (0., 0.);
        }
        let n = self.aerosol.droplets();
        // Air chilled well past its dew point doesn't hold all the excess as fog: it settles
        // out as dew and frost on the ground, and the droplets fall, so fog rarely holds more
        // than a few tenths of a gram a kilogram.
        let liquid = FOG_WATER * (1. - (-liquid / FOG_WATER).exp());
        let lwc = liquid * thermo::air_density(273.15 + self.background(z - self.ground), BoundaryLayer::pressure(z));
        let r = (3. * lwc / (4. * std::f64::consts::PI * WATER_DENSITY * n)).cbrt();
        (2. * std::f64::consts::PI * r * r * n, r * 1e6)
    }

    /// How much aerosol there is at `h` m above the ground and `above` the floor, relative to
    /// the mixed layer's: trapped under a surface inversion, mixed to the cap, thinning above.
    pub fn aerosol_at(&self, h: f64, above: f64, pool: f64) -> f64 {
        let zi = self.inversion_base;
        let d = self.inversion_depth.max(1.);
        let mixed = if h <= zi {
            1.
        } else if h <= zi + d {
            1. - (1. - AEROSOL_ABOVE) * (h - zi) / d
        } else {
            let x = (h - zi - d) / AEROSOL_SCALE;
            let cut = (-AEROSOL_SCALES).exp();
            AEROSOL_ABOVE * (((-x).exp() - cut) / (1. - cut)).max(0.)
        };
        let trapped = if self.surface_inversion > 0. && self.trapping > 0. {
            let depth = self.surface_depth.max(1.) * pool.sqrt();
            let x = (above / depth).clamp(0., 1.);
            self.trapping * (self.surface_inversion * pool).min(10.) / 5. * (1. - x) * (1. - x)
        } else {
            0.
        };
        mixed * (1. + trapped)
    }

    /// The haze's extinction (per metre) at altitude `z`, `above` the floor, at relative
    /// humidity `rh`.
    pub fn haze_extinction(&self, z: f64, above: f64, pool: f64, rh: f64) -> f64 {
        self.aerosol.extinction * self.aerosol_at(z - self.ground, above, pool) * self.aerosol.swelling(rh)
    }

    /// The highest (m above the ground) there is any aerosol.
    pub fn aerosol_top(&self) -> f64 {
        self.cap_top() + AEROSOL_SCALES * AEROSOL_SCALE
    }

    /// The haze as the sky draws it (`skysphere`'s Mie aerosol, which also hazes distant
    /// ground): its extinction at sea level (per metre) and its scale height (m). An
    /// exponential as tall as the mixed layer's aerosol (mixed to the cap, thinning through it,
    /// a quarter of it above for some 1500 m), with the same column above the ground, swollen
    /// as the humidity rises with height. What the boundary layer holds beyond that near the
    /// ground (trapped under a surface inversion, swollen into mist by the fog) is its own
    /// (`procedural::fog`).
    pub fn sky_haze(&self) -> (f64, f64) {
        let cut = (-AEROSOL_SCALES).exp();
        let height = self.inversion_base + 0.5 * (1. + AEROSOL_ABOVE) * self.inversion_depth + AEROSOL_ABOVE * AEROSOL_SCALE * (1. - cut * (1. + AEROSOL_SCALES)) / (1. - cut);
        // The column, swollen as the humidity rises through the mixed layer, above the surface
        // layer's own.
        let top = self.aerosol_top();
        let steps = 200;
        let dz = top / steps as f64;
        let column: f64 = (0..steps).map(|k| {
            let h = (k as f64 + 0.5) * dz;
            let z = self.ground + h;
            self.haze_extinction(z, 1e5, 1., self.humidity_at(z, 1e5, 1., 0.)) * dz
        }).sum();
        (column / height * (self.ground / height).exp(), height)
    }

    /// The colour of the haze the sky draws (`sky_haze`): its Ångström exponent and
    /// single-scattering albedos (red, green, blue), averaged over its column by extinction.
    pub fn sky_colour(&self) -> (f64, [f64; 3]) {
        let top = self.aerosol_top();
        let steps = 100;
        let dz = top / steps as f64;
        let (mut weight, mut alpha, mut albedo) = (0., 0., [0.; 3]);
        for k in 0..steps {
            let z = self.ground + (k as f64 + 0.5) * dz;
            let rh = self.humidity_at(z, 1e5, 1., 0.);
            let e = self.haze_extinction(z, 1e5, 1., rh);
            let (a, w) = self.aerosol.colour(rh);
            weight += e;
            alpha += e * a;
            for c in 0..3 { albedo[c] += e * w[c]; }
        }
        if weight <= 0. {
            return (self.aerosol.angstrom, self.aerosol.albedo);
        }
        (alpha / weight, albedo.map(|w| w / weight))
    }

    /// The most aerosol there can be, relative to the mixed layer's.
    pub fn most_aerosol(&self, pool: f64) -> f64 {
        1. + if self.surface_inversion > 0. { self.trapping.max(0.) * (self.surface_inversion * pool).min(10.) / 5. } else { 0. }
    }

    /// The fog over a floor at altitude `floor` (m): its base and top above the floor, where
    /// the surface layer, chilled `pool` times as much as over open ground and warmed by
    /// `warmth` K, condenses fog (`liquid_at`); None where there is none. Its base is above the
    /// floor once the morning's heating has mixed the air under it (`mixed_below`).
    pub fn fog_layer(&self, floor: f64, pool: f64, warmth: f64) -> Option<(f64, f64)> {
        let step = 1.;
        let limit = self.chilled_height(floor, pool);
        let mut layer: Option<(f64, f64)> = None;
        let mut h = 0.;
        while h <= limit {
            if self.liquid_at(floor + h, h, pool, warmth) > 0. {
                layer = Some(layer.map_or((h, h + step), |(b, _)| (b, h + step)));
            }
            h += step;
        }
        layer
    }

    /// How high fog reaches over a floor at altitude `floor` (m): its top (`fog_layer`), 0
    /// where there is none.
    pub fn fog_depth(&self, floor: f64, pool: f64, warmth: f64) -> f64 {
        self.fog_layer(floor, pool, warmth).map_or(0., |l| l.1)
    }

    /// A thermal's ascent from the ground: `excess` K warmer than the air there, mixing
    /// `entrainment` of itself (per metre) with the air around it as it rises, lifted no higher
    /// than `limit` m. It rises while it has kinetic energy (from half a metre a second, then
    /// g ∫ T_v' / T_v dz); its base is where it saturates. Shallow cumulus entrain about 2e-3
    /// per metre (A. P. Siebesma and J. W. M. Cuijpers, "Evaluation of parametric assumptions
    /// for shallow cumulus convection", Journal of the Atmospheric Sciences 52, 1995), deep
    /// towers' wide cores less.
    pub fn parcel(&self, excess: f64, entrainment: f64, limit: f64) -> Parcel {
        let step = 50.;
        // Liquid water temperature and total water, which mixing conserves.
        let mut tl = self.temperature + excess + 273.15;
        let mut qt = self.vapour();
        let mut energy = 0.125;
        let mut base = None;
        let mut h = 0.;
        while h < limit {
            let h1 = h + step;
            let p = BoundaryLayer::pressure(self.ground + h1);
            tl -= DRY_LAPSE * step;
            let te = self.temperature_at(self.ground + h1, h1, 1.) + 273.15;
            let qe = self.vapour_at(h1);
            let mix = (entrainment * step).min(1.);
            tl += mix * (te - tl);
            qt += mix * (qe - qt);
            let (tp, l) = thermo::saturation_adjust(tl, qt, p);
            if l > 0. && base.is_none() {
                base = Some(h1);
            }
            let tvp = thermo::virtual_temperature(tp, qt - l, l);
            let tve = thermo::virtual_temperature(te, qe, 0.);
            energy += GRAVITY * (tvp - tve) / tve * step;
            if energy <= 0. {
                return Parcel { base, top: h1 };
            }
            h = h1;
        }
        Parcel { base, top: limit }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_profile_is_continuous() {
        let b = BoundaryLayer { surface_inversion: 6., ..Default::default() };
        let mut last = b.temperature_at(0., 0., 1.);
        assert!((last - b.temperature).abs() < 1e-12);
        let mut h = 1.;
        while h < 4000. {
            let t = b.temperature_at(h, h, 1.);
            assert!((t - last).abs() < 0.2, "{} at {}", t - last, h);
            last = t;
            h += 1.;
        }
        // Warmest at the surface inversion's top, then the mixed layer cools.
        assert!((b.temperature_at(150., 150., 1.) - 21.).abs() < 1e-9);
        assert!(b.background(1400.) > b.background(1200.));
    }

    #[test]
    fn test_clear_calm_night_makes_ground_fog() {
        // A humid evening, the ground chilled 6 K: fog in the lowest tens of metres, denser at the
        // ground, none above.
        let b = BoundaryLayer { temperature: 4., dew_point: 6., surface_inversion: 6., surface_depth: 150., ..Default::default() };
        let depth = b.fog_depth(0., 1., 0.);
        assert!(depth > 20. && depth < 150., "{}", depth);
        let at = |h: f64| b.fog_extinction(b.liquid_at(h, h, 1., 0.), h).0;
        // Mature fog: saturated through its depth, holding most water towards its top.
        assert!(at(1.) > 0.01 && at(depth * 0.8) > at(1.) && at(depth + 5.) == 0., "{} {} {}", at(1.), at(depth * 0.8), at(depth + 5.));
        // Pooled in a valley, it is deeper.
        assert!(b.fog_depth(0., 2., 0.) > depth + 20.);
        // A drier night has none.
        assert_eq!(BoundaryLayer { dew_point: 1., ..b }.fog_depth(0., 1., 0.), 0.);
    }

    #[test]
    fn test_morning_heating_lifts_the_fog() {
        let night = BoundaryLayer { temperature: 4., dew_point: 6., surface_inversion: 6., surface_depth: 150., ..Default::default() };
        let (base, top) = night.fog_layer(0., 1., 0.).unwrap();
        assert_eq!(base, 0.);
        // Mixed from below, the fog's base lifts from the ground, its top as it was.
        let morning = BoundaryLayer { mixed_below: 0.5 * top, ..night };
        let (b, t) = morning.fog_layer(0., 1., 0.).expect("lifted, not gone");
        assert!(b > 0.2 * top && (t - top).abs() < 0.25 * top, "{} {} against {}", b, t, top);
        // Mixed through, it is gone.
        assert!(BoundaryLayer { mixed_below: 150., ..night }.fog_layer(0., 1., 0.).is_none());
    }

    #[test]
    fn test_sky_haze_keeps_the_column() {
        let b = BoundaryLayer { ground: 300., ..Default::default() };
        let (c, h) = b.sky_haze();
        // The sky's column above the ground is the mixed layer's, near enough.
        let sky: f64 = (0..20000).map(|k| c * (-(b.ground + k as f64 + 0.5) / h).exp()).sum();
        let own: f64 = (0..20000).map(|k| {
            let z = b.ground + k as f64 + 0.5;
            b.haze_extinction(z, 1e4, 1., b.humidity_at(z, 1e4, 1., 0.))
        }).sum();
        assert!((sky / own - 1.).abs() < 0.05, "{} {}", sky, own);
        assert!(h > b.inversion_base && h < 3. * b.inversion_base);
    }

    #[test]
    fn test_aerosols_have_colours() {
        let dust = Aerosol::preset("desert").unwrap();
        let smog = Aerosol::preset("urban").unwrap();
        let sea = Aerosol::preset("maritime").unwrap();
        // Dust absorbs the blue; smog scatters it; sea salt is grey and bright.
        assert!(dust.albedo[2] < dust.albedo[0] - 0.1 && dust.angstrom < 0.5);
        assert!(smog.angstrom > 1.2 && smog.albedo[1] < 0.9 && sea.albedo[1] > 0.98);
        // Humid air dilutes the absorption and greys the scattering.
        let (a, w) = smog.colour(0.95);
        assert!(a < smog.angstrom && w[1] > smog.albedo[1]);
        assert_eq!(smog.colour(0.3), (smog.angstrom, smog.albedo));
    }

    #[test]
    fn test_polluted_fog_is_denser() {
        let b = BoundaryLayer::default();
        let dirty = BoundaryLayer { aerosol: Aerosol::preset("urban").unwrap(), ..b };
        let (clean, r) = b.fog_extinction(2e-4, 0.);
        let (dirty, rd) = dirty.fog_extinction(2e-4, 0.);
        // Visibility of a hundred metres or so; more, smaller droplets from more nuclei.
        assert!(clean > 0.02 && clean < 0.1, "{}", clean);
        assert!(dirty > 1.5 * clean && rd < r && (4. ..15.).contains(&r), "{} {} {} {}", clean, dirty, r, rd);
    }

    #[test]
    fn test_haze_swells_and_is_trapped() {
        let a = Aerosol::preset("continental").unwrap();
        assert_eq!(a.swelling(0.3), 1.);
        assert!(a.swelling(0.95) > 3. && a.swelling(0.95) < a.swelling(0.99));
        let b = BoundaryLayer { surface_inversion: 8., ..Default::default() };
        assert!(b.aerosol_at(0., 0., 1.) > 2. && (b.aerosol_at(500., 500., 1.) - 1.).abs() < 1e-12);
        assert!(b.aerosol_at(3000., 3000., 1.) < 0.25);
    }

    #[test]
    fn test_thermals_make_cumulus_under_a_high_cap() {
        // A warm afternoon: the condensation level (~1250 m) under a cap at 1800 m.
        let b = BoundaryLayer { temperature: 24., dew_point: 14., inversion_base: 1800., inversion_strength: 2., ..Default::default() };
        let p = b.parcel(1., 2e-3, 6000.);
        let base = p.base.expect("condenses");
        assert!((base - 1250.).abs() < 200., "{:?}", p);
        assert!(p.cloud_depth() > 300. && p.top < 3000., "{:?}", p);
    }

    #[test]
    fn test_inversion_below_condensation_level_stops_cumulus() {
        let b = BoundaryLayer { temperature: 24., dew_point: 14., inversion_base: 800., inversion_strength: 3., ..Default::default() };
        let p = b.parcel(1., 2e-3, 6000.);
        assert!(p.base.is_none() && p.top < 1100., "{:?}", p);
    }

    #[test]
    fn test_surface_inversion_stops_thermals() {
        let b = BoundaryLayer { temperature: 2., dew_point: -1., surface_inversion: 5., inversion_base: 1500., ..Default::default() };
        let p = b.parcel(1., 2e-3, 6000.);
        assert!(p.base.is_none() && p.top < 100., "{:?}", p);
    }

    #[test]
    fn test_weak_cap_lets_deep_convection_through() {
        // Tropical: warm, humid, a weak cap and a steep lapse above it.
        let b = BoundaryLayer { temperature: 30., dew_point: 24., inversion_base: 900., inversion_strength: 0.3, free_lapse: 0.0075, ..Default::default() };
        let p = b.parcel(1.5, 5e-4, 12000.);
        assert!(p.base.is_some() && p.top > 6000., "{:?}", p);
    }
}
