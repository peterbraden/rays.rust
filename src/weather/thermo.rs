//! # The air's thermodynamics
//!
//! What the weather, its soundings (`weather::air`) and the simulated cumulus
//! (`procedural::harris_cumulus`) share: pressure with height, saturation over water and ice
//! (Tetens' and Magnus's formulas), the dew point, the lapse rates of dry and saturated air,
//! and how much water condenses out of air cooled past saturation (R. R. Rogers and M. K. Yau,
//! "A Short Course in Cloud Physics", 3rd ed., Pergamon 1989, chapters 2 and 3; M. L. Salby,
//! "Fundamentals of Atmospheric Physics", Academic Press 1996, chapter 5).
//!
//! Temperatures are in kelvin, pressures in pascals and mixing ratios in kg of water per kg of
//! dry air, unless a name says otherwise.

pub const GRAVITY: f64 = 9.81;
/// Specific heat of dry air at constant pressure, J/(kg K); its gas constant; latent heat of
/// vaporisation, J/kg.
pub const CP: f64 = 1005.;
pub const RD: f64 = 287.;
pub const LV: f64 = 2.5e6;
/// Latent heat of fusion, J/kg.
pub const LF: f64 = 3.34e5;
/// Water vapour's gas constant, J/(kg K).
pub const RV: f64 = 461.5;
/// Between these temperatures (K) cloud is mixed-phase, all water above and all ice below
/// (homogeneous freezing at about -38 °C).
pub const FREEZING: f64 = 273.15;
pub const GLACIATED: f64 = 235.15;
pub const P0: f64 = 1e5;
pub const KAPPA: f64 = RD / CP;
/// The dry adiabatic lapse rate, g / c_p: 9.8 K per kilometre.
pub const DRY_LAPSE: f64 = GRAVITY / CP;
/// Sea-level pressure of the standard atmosphere, Pa.
pub const SEA_LEVEL_PRESSURE: f64 = 101_325.;
/// Density of liquid water, kg/m³.
pub const WATER_DENSITY: f64 = 1000.;

/// Pressure (Pa) at height `z` (m) above ground where the pressure is `surface`, with the
/// standard atmosphere's lapse rate.
pub fn pressure_at(z: f64, surface: f64) -> f64 {
    surface * (1. - 2.25577e-5 * z).max(0.01).powf(5.25588)
}

/// The Exner function (p/p₀)^κ: temperature over potential temperature, at pressure `p`.
pub fn exner_of(p: f64) -> f64 {
    (p / P0).powf(KAPPA)
}

/// Saturation mixing ratio (kg/kg) over water at temperature `t` (K) and pressure `p` (Pa),
/// by Tetens' formula.
pub fn saturation_mixing_ratio(t: f64, p: f64) -> f64 {
    380.2 / p * (17.67 * (t - 273.15) / (t - 29.65)).exp()
}

/// Saturation mixing ratio over ice (Magnus's formula over ice), kg/kg.
pub fn saturation_mixing_ratio_ice(t: f64, p: f64) -> f64 {
    let c = t - 273.15;
    380.2 / p * (22.46 * c / (272.62 + c)).exp()
}

/// The share of a cloud's condensate that is ice at temperature `t`: none above freezing, all
/// below about -38 °C, linear between (the diagnostic mixed phase of bulk models, eg. the
/// ECMWF's).
pub fn ice_fraction(t: f64) -> f64 {
    ((FREEZING - t) / (FREEZING - GLACIATED)).clamp(0., 1.)
}

/// Air's density (kg/m³) at temperature `t` and pressure `p`.
pub fn air_density(t: f64, p: f64) -> f64 {
    p / (RD * t)
}

/// The dew point (K) of air holding `q` kg/kg of vapour at pressure `p`: the temperature at
/// which it would be saturated, by Tetens' formula (`saturation_mixing_ratio`) inverted.
pub fn dew_point(q: f64, p: f64) -> f64 {
    let x = (q.max(1e-9) * p / 380.2).ln();
    273.15 + 243.5 * x / (17.67 - x)
}

/// Relative humidity (0 to 1, and beyond when supersaturated) of air at `t` holding `q`.
pub fn relative_humidity(q: f64, t: f64, p: f64) -> f64 {
    q / saturation_mixing_ratio(t, p)
}

/// The lapse rate (K/m) of saturated air at `t` and `p`, cooling as it rises more slowly than
/// dry air (`DRY_LAPSE`) as condensing water warms it: g (1 + L q_s / (R_d T)) / (c_p + L² q_s
/// / (R_v T²)). About 4 K/km in the warm tropics, 6.5 near freezing, approaching dry air's when
/// cold.
pub fn moist_lapse(t: f64, p: f64) -> f64 {
    let qs = saturation_mixing_ratio(t, p);
    GRAVITY * (1. + LV * qs / (RD * t)) / (CP + LV * LV * qs / (RV * t * t))
}

/// The water (kg/kg) that condenses from air at `t` holding `q` beyond saturation: the excess
/// over the saturation mixing ratio, less what the latent heat it releases re-evaporates
/// (saturation adjustment to first order: (q - q_s) / (1 + L² q_s / (c_p R_v T²))).
pub fn condensed(q: f64, t: f64, p: f64) -> f64 {
    let qs = saturation_mixing_ratio(t, p);
    if q <= qs {
        return 0.;
    }
    (q - qs) / (1. + LV * LV * qs / (CP * RV * t * t))
}

/// The temperature and liquid water (kg/kg) of air with liquid water temperature `tl` (T - L l /
/// c_p, which is conserved as air mixes, and falls at the dry adiabatic rate as it rises,
/// saturated or not) holding `qt` water in all, at `p`: Newton's method on T - L (q_t - q_s(T))
/// / c_p = T_l when saturated.
pub fn saturation_adjust(tl: f64, qt: f64, p: f64) -> (f64, f64) {
    if qt <= saturation_mixing_ratio(tl, p) {
        return (tl, 0.);
    }
    let mut t = tl;
    for _ in 0..5 {
        let qs = saturation_mixing_ratio(t, p);
        let slope = qs * 17.67 * 243.5 / ((t - 29.65) * (t - 29.65));
        t -= (t - LV / CP * (qt - qs) - tl) / (1. + LV / CP * slope);
    }
    (t, (qt - saturation_mixing_ratio(t, p)).max(0.))
}

/// Virtual temperature: the temperature dry air would need for the density of moist air at
/// `t` holding `q` vapour and `l` condensate (which only weighs).
pub fn virtual_temperature(t: f64, q: f64, l: f64) -> f64 {
    t * (1. + 0.608 * q - l)
}

/// The height (m) above where it starts that air at `t` with dew point `td` saturates when
/// lifted: Espy's 125 m per degree of dew-point depression, near enough (the dew point itself
/// falls about 1.8 K/km).
pub fn lifting_condensation_level(t: f64, td: f64) -> f64 {
    (t - td).max(0.) / (DRY_LAPSE - 0.0018)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dew_point_inverts_saturation() {
        for t in [250., 273.15, 288., 303.] {
            for p in [7e4, 1e5] {
                let q = saturation_mixing_ratio(t, p);
                assert!((dew_point(q, p) - t).abs() < 1e-9, "{} {}", t, dew_point(q, p));
                assert!((relative_humidity(q, t, p) - 1.).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn test_moist_lapse_rates() {
        // About 4 K/km in warm tropical air, 6 near freezing, near dry air's when very cold.
        let warm = moist_lapse(300., 1e5) * 1000.;
        let cool = moist_lapse(273., 9e4) * 1000.;
        let cold = moist_lapse(230., 4e4) * 1000.;
        assert!((3.4..4.4).contains(&warm), "{}", warm);
        assert!((5.5..7.).contains(&cool), "{}", cool);
        assert!(cold > 9. && cold < DRY_LAPSE * 1000., "{}", cold);
    }

    #[test]
    fn test_condensation_follows_cooling() {
        let p = 1e5;
        let q = saturation_mixing_ratio(283., p);
        assert_eq!(condensed(q, 284., p), 0.);
        // Cooling saturated air 1 K at 10 °C condenses some 0.3 g/kg: less than the drop in
        // the saturation mixing ratio, as latent heat warms it back.
        let l = condensed(q, 282., p);
        let drop = q - saturation_mixing_ratio(282., p);
        assert!(l > 0.35 * drop && l < drop && (2e-4..5e-4).contains(&l), "{} {}", l, drop);
    }

    #[test]
    fn test_saturation_adjustment_conserves() {
        let p = 9e4;
        let qt = 1.2e-2;
        let (t, l) = saturation_adjust(280., qt, p);
        assert!(l > 0. && (t - LV / CP * l - 280.).abs() < 1e-6);
        assert!((qt - l - saturation_mixing_ratio(t, p)).abs() < 1e-9);
        assert_eq!(saturation_adjust(300., qt, p), (300., 0.));
    }

    #[test]
    fn test_espy() {
        assert!((lifting_condensation_level(293., 283.) - 1250.).abs() < 30.);
    }
}
