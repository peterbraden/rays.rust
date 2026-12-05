//! Media that emit light, as flames and hot gas do (Pharr, Jakob and Humphreys, "Physically
//! Based Rendering", 4th ed., section 11.1.4, and its `GridMedium` with `Le` and the
//! temperature grid of `NanoVDBMedium`).
//!
//! A medium emits radiance L_e per unit absorption: along a ray it adds σ_a(x) L_e(x) per unit
//! length, as much as it absorbs of light of radiance L_e. Delta tracking picks collisions with
//! density σ_t T, so at a collision the emission estimate is σ_a / σ_t L_e = (1 - α) L_e, α the
//! single-scattering albedo: added at each collision, as surfaces add theirs at a hit. A medium
//! that only scatters (α = 1) emits nothing, however hot.
//!
//! The emission is a colour, or blackbody radiation (Planck's law) at a temperature, constant
//! or from a field such as a fire's temperature grid. Unlike pbrt, which normalises each
//! temperature's spectrum to a peak of one, the radiance follows Planck's law in brightness as
//! well as colour, so a flame's 1800 K core outshines its 1200 K edges about 800 times, as a
//! real one does: `scale` sets the luminance at the hottest temperature (the field's majorant).

use crate::color::Color;
use crate::na::Vector3;
use crate::spectrum::{current, planck, spectrum_to_xyz, xyz_to_srgb};
use crate::volume::DensityField;
use std::sync::Arc;

/// Temperatures in the RGB table.
const TABLE_SIZE: usize = 512;

pub enum Source {
    /// A colour, as an illuminant.
    Color(Color),
    /// Blackbody radiation at the field's temperature (kelvin), zero below `cutoff`.
    Temperature { field: Arc<dyn DensityField>, cutoff: f64 },
    /// A flame (`VolumeEmission::flame`): soot glowing at the temperature, and light from the
    /// reaction itself in its bands, each in proportion to its share of the absorption.
    Flame { temperature: Arc<dyn DensityField>, cutoff: f64, soot: Arc<dyn DensityField>, glow: Arc<dyn DensityField>, band: Band },
}

/// Light given off in bands, as a spectrum: radiance per unit absorption.
pub struct Band {
    /// Spectral radiance, W/(m² sr m), at a wavelength in nm.
    pub spectrum: fn(f64) -> f64,
    /// The spectrum's linear sRGB (`spectrum_to_xyz`), for RGB mode.
    rgb: Color,
}

impl Band {
    pub fn new(spectrum: fn(f64) -> f64) -> Band {
        Band { spectrum, rgb: xyz_to_srgb(&spectrum_to_xyz(spectrum)) }
    }
}

pub struct VolumeEmission {
    /// Which emitting medium this is, for its light (`volume::light`) to name.
    pub id: usize,
    source: Source,
    scale: f64,
    /// For temperatures: one over the luminance of a blackbody at the hottest, so that it has
    /// luminance `scale`.
    norm: f64,
    hottest: f64,
    /// Linear sRGB of a blackbody (times `norm`) at temperatures from 0 to `hottest`, for RGB
    /// mode.
    table: Vec<Color>,
    /// The emissivity's slope with wavelength: radiance B(λ, T) (550 nm / λ)^tilt. Zero for a
    /// grey emitter; soot's absorption, and so its emission, goes as 1/λ (`absolute_soot`).
    tilt: f64,
    /// Whether its light is counted along every ray that crosses it (`VolumeLight::along`),
    /// so collisions add none (`VolumeMaterial::scatter`).
    integrated: std::sync::atomic::AtomicBool,
}

/// The next emitting medium's `id`.
static NEXT_ID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn next_id() -> usize { NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed) }

/// The scene's radiance per W / (m² sr m) of spectral radiance (as `spectrum::planck` gives
/// it) under a sun of `sun_intensity`, on the scale the scene's physically bright things share
/// (`terrain::eruption::radiance_per_nit`): a spectrum's Y (`spectrum_to_xyz`, normalised so a
/// constant one has Y = 1) times 683 lm/W ∫ȳ dλ is its luminance, cd/m².
pub fn radiance_per_planck(sun_intensity: f64) -> f64 {
    683e-9 * crate::spectrum::y_integral() * crate::terrain::eruption::radiance_per_nit(sun_intensity)
}

impl VolumeEmission {
    /// Whether its light is counted along rays (`VolumeLight::along`) rather than at collisions.
    pub fn is_integrated(&self) -> bool { self.integrated.load(std::sync::atomic::Ordering::Relaxed) }

    /// Count its light along rays from now on (`VolumeLight::integrated`).
    pub fn integrate(&self) { self.integrated.store(true, std::sync::atomic::Ordering::Relaxed) }

    pub fn color(c: Color, scale: f64) -> VolumeEmission {
        VolumeEmission { id: next_id(), source: Source::Color(c), scale, norm: 1., hottest: 0., table: vec![], tilt: 0., integrated: Default::default() }
    }

    /// Blackbody emission at the field's temperature, with luminance `scale` at its hottest.
    pub fn temperature(field: Arc<dyn DensityField>, cutoff: f64, scale: f64) -> VolumeEmission {
        let hottest = field.majorant();
        assert!(hottest > 0., "An emitting medium's temperatures must be above zero");
        let norm = 1. / spectrum_to_xyz(|l| planck(l, hottest)).y;
        VolumeEmission::planck(field, cutoff, scale, norm, 0.)
    }

    /// Blackbody emission at the field's temperature as bright as Planck's law makes it, on the
    /// scale of a sun of `sun_intensity` (`radiance_per_planck`): a flame's soot, whose
    /// emission is then its absorption's, σ_a B(T).
    pub fn absolute(field: Arc<dyn DensityField>, cutoff: f64, sun_intensity: f64) -> VolumeEmission {
        VolumeEmission::planck(field, cutoff, radiance_per_planck(sun_intensity), 1., 0.)
    }

    /// As `absolute`, for soot, whose absorption coefficient falls as 1/λ (small absorbing
    /// particles: H. C. Hottel and F. P. Broughton, "Determination of True Temperature and Total
    /// Radiation from Luminous Gas Flames", Industrial and Engineering Chemistry 4, 1932): the
    /// medium's grey σ_a is soot's at 550 nm, and its emission σ_a(λ) B(λ, T) is tilted to
    /// match, a little bluer than a blackbody's.
    pub fn absolute_soot(field: Arc<dyn DensityField>, cutoff: f64, sun_intensity: f64) -> VolumeEmission {
        VolumeEmission::planck(field, cutoff, radiance_per_planck(sun_intensity), 1., 1.)
    }

    fn planck(field: Arc<dyn DensityField>, cutoff: f64, scale: f64, norm: f64, tilt: f64) -> VolumeEmission {
        let hottest = field.majorant();
        assert!(hottest > 0., "An emitting medium's temperatures must be above zero");
        let table = (0..TABLE_SIZE).map(|i| {
            let t = hottest * i as f64 / (TABLE_SIZE - 1) as f64;
            xyz_to_srgb(&(spectrum_to_xyz(|l| planck(l, t) * (550. / l).powf(tilt)) * norm))
        }).collect();
        VolumeEmission { id: next_id(), source: Source::Temperature { field, cutoff }, scale, norm, hottest, table, tilt, integrated: Default::default() }
    }

    /// A flame's emission: soot, whose absorption is `soot` (per metre), glowing as
    /// `absolute_soot` at `temperature`; and the reaction's own light, its absorption `glow`
    /// and its radiance per unit of that `band` (in W/(m² sr m), on the scale of a sun of
    /// `sun_intensity` as `absolute`). The medium's absorption must be the sum of the two
    /// (`volume::Sum`), so that σ_a L_e is the soot's σ B(T) plus the band's σ_g L_band: each
    /// part's emission where it is, whatever the other's.
    pub fn flame(temperature: Arc<dyn DensityField>, cutoff: f64, soot: Arc<dyn DensityField>, glow: Arc<dyn DensityField>, band: Band, sun_intensity: f64) -> VolumeEmission {
        let mut e = VolumeEmission::planck(temperature.clone(), cutoff, radiance_per_planck(sun_intensity), 1., 1.);
        e.source = Source::Flame { temperature, cutoff, soot, glow, band };
        e
    }

    /// A blackbody's radiance at `t`, tilted and scaled as this emission's.
    fn blackbody(&self, t: f64, cutoff: f64) -> Color {
        if t <= cutoff || t <= 0. {
            return Color::black();
        }
        match current() {
            Some(w) => w.map(|l| planck(l, t) * (550. / l).powf(self.tilt) * self.norm * self.scale),
            None => {
                let x = (t / self.hottest).min(1.) * (TABLE_SIZE - 1) as f64;
                let i = (x as usize).min(TABLE_SIZE - 2);
                let f = x - i as f64;
                (self.table[i] * (1. - f) + self.table[i + 1] * f) * self.scale
            },
        }
    }

    /// The emitted radiance at `p`, at the current sample's wavelengths in spectral mode.
    pub fn radiance(&self, p: &Vector3<f64>) -> Color {
        match &self.source {
            Source::Color(c) => c.as_illuminant() * self.scale,
            Source::Temperature { field, cutoff } => self.blackbody(field.density(p), *cutoff),
            Source::Flame { temperature, cutoff, soot, glow, band } => {
                let (s, g) = (soot.density(p).max(0.), glow.density(p).max(0.));
                if s + g <= 0. {
                    return Color::black();
                }
                let light = match current() {
                    Some(w) => w.map(|l| (band.spectrum)(l) * self.scale),
                    None => band.rgb * self.scale,
                };
                (self.blackbody(temperature.density(p), *cutoff) * s + light * g) * (1. / (s + g))
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::luminance;
    use crate::volume::ConstantDensity;

    #[test]
    fn test_hottest_has_the_given_luminance() {
        let e = VolumeEmission::temperature(Arc::new(ConstantDensity(1800.)), 0., 3.);
        let c = e.radiance(&Vector3::zeros());
        assert!((luminance(&c) - 3.).abs() < 0.01, "{}", c);
        // Orange-red: far more red than blue.
        assert!(c.rgb.x > 5. * c.rgb.z, "{}", c);
    }

    #[test]
    fn test_a_flame_emits_each_parts_light_where_it_is() {
        fn band(l: f64) -> f64 { if (l - 450.).abs() < 20. { 1e9 } else { 0. } }
        let flame = |soot: f64, glow: f64| VolumeEmission::flame(Arc::new(ConstantDensity(1500.)), 800., Arc::new(ConstantDensity(soot)), Arc::new(ConstantDensity(glow)), Band::new(band), 1.);
        let p = Vector3::zeros();
        // Soot alone glows as a blackbody; the reaction alone, in its band; and together, each
        // by its share of the absorption, so σ_a L_e is the sum of the parts'.
        let sooty = flame(2., 0.).radiance(&p);
        let blue = flame(0., 3.).radiance(&p);
        assert!(sooty.rgb.x > 5. * sooty.rgb.z && blue.rgb.z > 5. * blue.rgb.x, "{} {}", sooty, blue);
        let both = flame(2., 3.).radiance(&p) * 5.;
        let parts = sooty * 2. + blue * 3.;
        assert!((both.rgb - parts.rgb).norm() < 1e-9 * parts.rgb.norm(), "{} {}", both, parts);
    }

    #[test]
    fn test_cooler_is_dimmer_by_plancks_law() {
        struct Ramp;
        impl DensityField for Ramp {
            fn density(&self, p: &Vector3<f64>) -> f64 { p.x }
            fn majorant(&self) -> f64 { 1800. }
        }
        let e = VolumeEmission::temperature(Arc::new(Ramp), 500., 1.);
        let hot = luminance(&e.radiance(&Vector3::new(1800., 0., 0.)));
        let cool = luminance(&e.radiance(&Vector3::new(1200., 0., 0.)));
        // Visible emission falls steeply with temperature: about 800 times from 1800 to 1200 K
        // (Wien's approximation at 600 nm: exp(14388 µm K / 0.6 µm × (1/1200 - 1/1800) K⁻¹)).
        assert!(hot / cool > 600. && hot / cool < 1100., "{}", hot / cool);
        assert_eq!(e.radiance(&Vector3::new(400., 0., 0.)), Color::black());
    }
}
