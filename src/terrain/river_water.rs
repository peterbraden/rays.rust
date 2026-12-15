//! # What a river's water looks like: its colour, its ripples and its foam
//!
//! Step 3 of the water workstream (plan.md section 24). A river's surface (`rivers::WaterSurface`)
//! is shaded by `RiverWater`, which looks up the flow beneath each point (`rivers::Carve::water_at`)
//! and sets the sea's physical water (`ocean::PhysicalOcean`) to it: the body's colour and
//! clarity from the sediment it carries, the ripples' roughness from its turbulence, and
//! whitewater where it breaks.
//!
//! ## Colour and clarity from suspended sediment
//!
//! A river carries the sediment its basin sheds. The simulation knows the flux (m³/yr of
//! deposit, `Terrain::sediment_flux`) and the hydraulics the discharge, so the mean
//! concentration is C = flux ρ_s (1 - φ) / Q, in g/m³ (mg/L), taking the deposit's porosity φ
//! as 0.35 and its grains as quartz (2650 kg/m³), and all of the flux as carried in suspension
//! (much of a mountain river's moves along its bed: an overestimate, to refine). Mountain
//! rivers come out at hundreds to thousands of mg/L, as glacial and flood waters are.
//!
//! The water's optics are those of ocean colour remote sensing. Clear river water absorbs as
//! the plain river did before (a, per channel: pure water and a little dissolved organic
//! matter); mineral particles add absorption a_p = C a*_p(λ), scattering b_p = C b*_p and
//! backscattering b_bp = C b*_bp. Then the light the water body sends back, as an irradiance
//! reflectance just under the surface, is R ≈ 0.33 b_b / (a + b_b) (Gordon et al. 1975; Morel
//! and Prieur 1977), b_b including water's own (b_bw, after Morel 1974). So clear water is dark
//! and blue, and silty water bright and brown-grey: the particles backscatter at all
//! wavelengths while absorbing mostly the blue. Seeing the bed through it, the light is lost
//! to absorption and scattering both, c = a + b, which is what `PhysicalOcean::absorption`
//! weighs the bed and the body by.
//!
//! The mass-specific coefficients: b*_bp = 0.012 m²/g for mineral particles (Neukermans et al.
//! 2012); b*_p = 0.5 m²/g (about what Babin et al. 2003 found for coastal particles; to check);
//! a*_p = 0.04 exp(-0.012 (λ - 440 nm)) m²/g (within the range Babin and Stramski 2004 measured
//! for mineral particles, which vary with their iron; to check). RGB is taken at 600, 550 and
//! 450 nm.
//!
//! ## Roughness from the flow
//!
//! A river's surface is roughened by the waves its flow raises over the bed's irregularities,
//! which steepen as the flow nears critical: a slow glide (Froude number 0.2) mirrors the
//! banks, a riffle (0.8) sparkles. Mean square slope 0.0005 + 0.02 Fr² (at most 0.25; a model
//! choice, to measure against eg. Horoshenkov et al.'s surface roughness of shallow turbulent
//! flows); wind's ripples are left out. (Taking it from the slope instead, as at first, made
//! even gentle rivers too rough to reflect anything.) Along a river the Froude number rises
//! and falls through pools and riffles every six widths or so (`riffles`), so its surface
//! alternates between glassy and broken.
//!
//! ## Whitewater
//!
//! Water breaks white where its surface can't stay whole: where the flow is rapid
//! (supercritical, Froude number over 1, so standing waves steepen and break) and where the
//! bed's stones reach up through it (relative submergence d / D, the depth over the grains'
//! size, near or below 1: the step-pools and cascades of mountain streams, where water pours
//! over and round boulders). The cover is
//!
//! ```text
//! W = min(0.9, smoothstep(0.7, 2, Fr) + (1 - smoothstep(0.5, 3, d / D)) smoothstep(0.2, 0.6, Fr))
//! ```
//!
//! (a model choice, after the onset of aeration in Chanson's measurements of rough chutes, to
//! fit), laid out as streaks along the flow, and shaded as the sea's foam is
//! (`ocean::Foam`'s albedo): a diffuse froth. Between the streaks the bubbles pale the water.
//!
//! ## References
//!
//! - H. R. Gordon, O. B. Brown, M. M. Jacobs, "Computed relationships between the inherent and
//!   apparent optical properties of a flat homogeneous ocean", Applied Optics 14(2), 1975.
//! - A. Morel, L. Prieur, "Analysis of variations in ocean color", Limnology and Oceanography
//!   22(4), 1977.
//! - G. Neukermans, H. Loisel, X. Mériaux, R. Astoreca, D. McKee, "In situ variability of
//!   mass-specific beam attenuation and backscattering of marine particles with respect to
//!   particle size, density, and composition", Limnology and Oceanography 57(1), 2012.
//! - M. Babin, A. Morel, V. Fournier-Sicre, F. Fell, D. Stramski, "Light scattering properties
//!   of marine particles in coastal and open ocean waters as related to the particle mass
//!   concentration", Limnology and Oceanography 48(2), 2003; M. Babin, D. Stramski,
//!   "Variations in the mass-specific absorption coefficient of mineral particles suspended in
//!   water", Limnology and Oceanography 49(3), 2004.
//! - H. Chanson, "Air Bubble Entrainment in Free-Surface Turbulent Shear Flows", Academic
//!   Press, 1997 (unverified).
//!
//! (Bibliographic details from search results and memory; to verify.)

use crate::color::Color;
use crate::geometry::rand;
use crate::intersection::Intersection;
use crate::material::model::{MaterialModel, ScatteredRay};
use crate::na::Vector3;
use crate::ocean::PhysicalOcean;
use crate::procedural::nubis_clouds::smoothstep;
use crate::ray::Ray;
use crate::scene::Scene;
use crate::terrain::rivers::Node;
use crate::terrain::scenery::{Frame, Relief};
use std::sync::Arc;

/// Wavelengths of the red, green and blue channels, nm.
const WAVELENGTHS: [f64; 3] = [600., 550., 450.];
/// Clear river water's absorption, m⁻¹: pure water's and a little dissolved organic matter's.
pub const CLEAR: [f64; 3] = [0.45, 0.09, 0.07];
/// Mass-specific coefficients of mineral particles, m²/g.
const BACKSCATTER: f64 = 0.012;
const SCATTER: f64 = 0.5;
/// Pure water's backscattering at 500 nm, m⁻¹, falling as λ^-4.32 (Morel 1974).
const WATER_BACKSCATTER: f64 = 0.0014;
/// The margin over which a patch of foam thins to none at its edge, as a share of the surface
/// (a model choice).
const FOAM_EDGE: f64 = 0.06;
/// How far the foam's density varies about its cover, in its logit (a model choice).
const FOAM_SPREAD: f64 = 3.;
/// The largest of the foam's lace, metres: its threads down to an eighth of that.
const FOAM_LACE: f64 = 0.3;
/// Thick foam's albedo (a sheet of fresh foam, brighter than the sea's whitecaps' mean, 0.6,
/// which is foam with water between).
const FOAM_THICK: f64 = 0.75;

/// Grains' density, kg/m³, and the deposit's porosity.
const QUARTZ: f64 = 2650.;
const POROSITY: f64 = 0.35;

/// Mean suspended sediment, g/m³, for a sediment flux `flux` (m³/yr of deposit) carried by a
/// mean discharge `q` (m³/s).
pub fn concentration(flux: f64, q: f64) -> f64 {
    if q <= 0. { return 0.; }
    let grams = flux.max(0.) * QUARTZ * (1. - POROSITY) * 1000.;
    (grams / (q * 365.25 * 86400.)).min(1e5)
}

/// Mineral particles' absorption per g/m³ at wavelength `l` nm.
fn particle_absorption(l: f64) -> f64 { 0.04 * (-0.012 * (l - 440.)).exp() }

/// Dissolved organic matter's absorption at 440 nm, m⁻¹, in water draining wet, wooded ground:
/// humic and fulvic acids leached from soil, litter and peat, which stain forest and bog
/// waters the colour of tea. Lakes' range from under 0.1 in alpine and arid catchments to over
/// 10 in bogs (Kirk, "Light and Photosynthesis in Aquatic Ecosystems", 3rd ed., 2011, ch. 3);
/// this, mid-range for forest lakes, is a model choice.
pub const HUMIC: f64 = 1.5;

/// Its absorption at wavelength `l` nm for 1 m⁻¹ at 440 nm: falling exponentially to the red,
/// slope 0.018 nm⁻¹ (typical of lakes' coloured dissolved organic matter; the same source).
fn humic_absorption(l: f64) -> f64 { (-0.018 * (l - 440.)).exp() }

/// The water's optics for suspended sediment `c` g/m³ and dissolved organic matter absorbing
/// `humic` m⁻¹ at 440 nm: the colour it sends back (an irradiance reflectance) and its
/// attenuation per metre, per channel.
pub fn optics(c: f64, humic: f64) -> (Color, Color) { aerated_optics(c, humic, 0.) }

/// Air bubbles entrained under whitewater, at full cover: a void fraction of about 1% of
/// bubbles about a millimetre across (as under breaking waves and plunging jets: Deane and
/// Stokes 2002; Chanson's aeration measurements), each scattering twice its cross-section
/// (geometric optics), so 1.5 α Q / r ≈ 30 m⁻¹, a few percent of it backwards (Zhang, Lewis
/// and Johnson 1998: about 0.02 to 0.04). Grey and absorbing nothing, so where the water is
/// churned it pales towards white through its own colour, tan in muddy water.
const BUBBLE_SCATTER: f64 = 30.;
const BUBBLE_BACKSCATTER: f64 = 0.03 * BUBBLE_SCATTER;

/// `optics` for water churned white over `cover` of its surface (0 to 1), its bubbles adding
/// their scattering (`BUBBLE_SCATTER`).
pub fn aerated_optics(c: f64, humic: f64, cover: f64) -> (Color, Color) {
    let (c, humic, air) = (c.max(0.), humic.max(0.), cover.clamp(0., 1.));
    let channel = |k: usize| {
        let (a, bb, b) = coefficients(c, humic, k);
        let (bb, b) = (bb + air * BUBBLE_BACKSCATTER, b + air * BUBBLE_SCATTER);
        (0.33 * bb / (a + bb), a + b)
    };
    let [r, g, b] = [channel(0), channel(1), channel(2)];
    (Color::new(r.0, g.0, b.0), Color::new(r.1, g.1, b.1))
}

/// The water's absorption, backscattering and scattering per metre in channel `k`, for
/// suspended sediment `c` g/m³ and dissolved organic matter absorbing `humic` m⁻¹ at 440 nm
/// (its scattering is the backscattering and the particles' forward scattering).
pub fn coefficients(c: f64, humic: f64, k: usize) -> (f64, f64, f64) {
    let l = WAVELENGTHS[k];
    let a = CLEAR[k] + c * particle_absorption(l) + humic * humic_absorption(l);
    let bb = WATER_BACKSCATTER * (l / 500.).powf(-4.32) + c * BACKSCATTER;
    (a, bb, bb + c * SCATTER)
}

/// The ripples' mean square slope for a reach of slope `s`.
pub fn roughness(froude: f64) -> f64 { (0.0005 + 0.02 * froude * froude).min(0.25) }

/// Pools and riffles alternate along a river every five to seven channel widths (Leopold,
/// Wolman and Miller 1964 give about 5-7; Keller and Melhorn 1978 likewise; unverified).
pub const RIFFLE_SPACING: f64 = 6.;

/// How far apart a river `width` wide has its riffles, metres (`RIFFLE_SPACING`).
pub fn riffle_spacing(width: f64) -> f64 { RIFFLE_SPACING * width.max(1.) }

/// The local Froude number over the reach's through its pools and riffles: deeper and slower
/// in the pools, shallower and faster over the riffles, `sequences` pool-riffle sequences down
/// the river (`rivers::Vertex::riffles`), `wander` (a noise in about -1 to 1, varying over
/// several sequences) shifting the rhythm so it isn't regular.
pub fn riffles(sequences: f64, wander: f64) -> f64 {
    1. + 0.6 * (std::f64::consts::TAU * sequences + 2.5 * wander).sin()
}

/// The fraction of the surface white with foam, for Froude number `froude` and relative
/// submergence `submergence` (depth over grain size).
pub fn whitewater(froude: f64, submergence: f64) -> f64 {
    (smoothstep(0.7, 2., froude) + (1. - smoothstep(0.5, 3., submergence)) * smoothstep(0.2, 0.6, froude)).min(0.9)
}

/// How much of a river's surface is foam, 0 to 1, where it is `cover` white, `u` metres along
/// its course and `v` across it: the foam in streaks drawn out along the flow, metres long and
/// a metre or so wide, broken by lacy holes, so where it is whole it is a sheet, and where it
/// thins it is patches and lace; each patch's edge soft over a margin, its foam thinning to
/// bubbles. Each noise's share below its value is taken by its distribution (near normal about
/// a half, deviation 0.08), so the share foam is about `cover` (thresholded on the noise
/// itself, its narrow spread made foam all or nothing over a step in `cover`, and a pool's
/// white was a patch with a cut edge). Along and across the course, not the scene point
/// projected on the flow's direction: hundreds of kilometres from the scene's origin, a degree's
/// turn between a river's nodes moved that by kilometres, and the foam broke into blocks.
fn foam_at(noise: &crate::noise::PerlinNoise, u: f64, v: f64, cover: f64, width: f64) -> Foam {
    if cover <= 0. { return Foam::default(); }
    let share = |n: f64| 1. / (1. + (-1.7 * (n - 0.5) / 0.08).exp());
    // How densely the foam lies, varying smoothly in streaks along the flow and patches:
    // `cover` moved up and down by them in its logit (so it stays within 0 and 1, varying
    // most where the water is half white).
    let streaks = share(noise.fbm(u / 6., v / 1.2, 0.37, 3, 0.5, 2.));
    let patches = share(noise.fbm(u / 1.5 + 17.1, v / 1. + 5.3, 2.9, 2, 0.5, 2.));
    let m = (0.5 + (0.6 * streaks + 0.4 * patches - 0.5) * 1.35).clamp(0., 1.);
    let density = 1. / (1. + (-(foam_logit(cover) + FOAM_SPREAD * (2. * m - 1.))).exp());
    // The foam itself is lace, threads about holes along the contours of a finer noise (|2n -
    // 1| of a uniform share is uniform too), as much of it foam as the density: thin threads
    // where it is sparse, a sheet with holes where dense. Where the pixel's footprint is wider
    // than its threads, the density itself, so nothing finer than a pixel is drawn. (With the
    // streaks and patches themselves cut at a threshold, the foam was chunks a metre across.)
    let resolved = 1. - smoothstep(FOAM_LACE / 8., FOAM_LACE, width);
    let drawn = if resolved > 0. {
        let n = share(noise.fbm(u / FOAM_LACE + 41.7, v / (0.8 * FOAM_LACE) + 9.1, 6.1, 3, 0.5, 2.));
        let lace = 1. - (2. * n - 1.).abs();
        smoothstep(1. - density - FOAM_EDGE, 1. - density + FOAM_EDGE, lace)
    } else { 0. };
    Foam { share: resolved * drawn + (1. - resolved) * density, thick: density }
}

/// The logit about which the foam's density varies, so that its mean over the streaks' and
/// patches' share (taken as uniform) is `cover`: for σ(L + S(2m - 1)), m uniform, the mean is
/// (ln(1 + e^(L+S)) - ln(1 + e^(L-S))) / 2S, solved for L by bisection. (Its logit alone made
/// sparse foam twice as much as its cover.)
fn foam_logit(cover: f64) -> f64 {
    let c = cover.clamp(1e-4, 1. - 1e-4);
    let soft = |x: f64| if x > 30. { x } else { x.exp().ln_1p() };
    let mean = |l: f64| (soft(l + FOAM_SPREAD) - soft(l - FOAM_SPREAD)) / (2. * FOAM_SPREAD);
    let (mut lo, mut hi) = (-30., 30.);
    for _ in 0..40 {
        let mid = 0.5 * (lo + hi);
        if mean(mid) < c { lo = mid } else { hi = mid }
    }
    0.5 * (lo + hi)
}

/// The boils a fall's turbulence wells up at a point of its river (`hydraulics::Jet::churn`):
/// eddies as large as the pool is deep rising as domes, their crowns smooth and spreading,
/// their rims rough where the water they push out meets the next one's, and there, at the
/// lines where the surface converges, the foam the fall left gathered. Laid out on cells
/// `BOIL_SIZE` depths across in the river's own coordinates (along and across it), so they
/// follow its bends; fading as the churn does.
#[derive(Clone, Copy, Debug, Default)]
struct Boils {
    /// The extra mean square slope of the ripples here (`RiverWaves::slopes`).
    roughness: f64,
    /// The dome's slopes, along the flow and across it.
    tilt: [f64; 2],
    /// How far from the line where it meets the next boil, metres, and how much foam the fall
    /// left here (`Plunge::foam`).
    edge: f64,
    foam: f64,
}

/// A boil's width, in depths of the pool it rises from (a model choice: eddies scale with the
/// depth, and boils are seen about once to twice as wide as the water is deep).
const BOIL_SIZE: f64 = 1.5;
/// A boil's crown's slope at its edge at full churn (a model choice: a dome a few centimetres
/// high over metres), and the ripples' extra mean square slope on its rim (churned water's, as
/// rough as flow at a Froude number of 1.5, `roughness`).
const BOIL_SLOPE: f64 = 0.06;
const BOIL_RIM: f64 = 0.045;
/// How wide the foam's lines at the boils' edges are, metres; how much longer the boils are
/// drawn out along the flow than across it (sheared by the current, the faster water at the
/// surface carrying their tops on); and the share of the fall's foam floating in streaks
/// between them (model choices).
const BOIL_LINE: f64 = 0.3;
const BOIL_STRETCH: f64 = 2.;
const BOIL_STREAKS: f64 = 0.3;

impl Boils {
    /// At a point of a river `station` (`Carve::water_at`) where the fall's effect is `p`.
    fn at(p: &crate::terrain::scenery::Plunge, station: Option<[f64; 3]>, noise: &crate::noise::PerlinNoise) -> Boils {
        let Some(station) = station else { return Boils::default() };
        if p.churn <= 1e-3 && p.foam <= 1e-3 { return Boils::default(); }
        let size = BOIL_SIZE * p.depth.max(0.5);
        // (The cells warped by noise of their own size, so the boils are rounded and their
        // edges curve, not polygons.)
        let (u, v) = (station[0] / (BOIL_STRETCH * size), station[1] / size);
        let (wu, wv) = (noise.noise(u, v, 5.3), noise.noise(u + 31.7, v, 8.9));
        let (f1, f2, to) = cells(u + 0.35 * wu, v + 0.35 * wv, 0x5b01);
        let edge = 0.5 * (f2 - f1) * size;
        // The crown slopes away from its centre, steepest towards its edge; the rim is rough.
        let r = f1.min(1.);
        let tilt = [-to[0] / f1.max(1e-6) * r * BOIL_SLOPE * p.churn / BOIL_STRETCH, -to[1] / f1.max(1e-6) * r * BOIL_SLOPE * p.churn];
        let rim = 1. - smoothstep(0., 0.25 * size, edge);
        Boils { roughness: BOIL_RIM * p.churn * (0.2 + 0.8 * rim), tilt, edge, foam: p.foam }
    }

    /// How white with foam the lines where the boils meet are here, at `station` on the river
    /// (the cover `foam_at` draws as lace): broken where the foam is gathered and where it has
    /// dispersed (by `noise`, along the flow), and thinning as it fades.
    fn lines(&self, noise: &crate::noise::PerlinNoise, station: [f64; 3]) -> f64 {
        if self.foam <= 1e-3 { return 0.; }
        let gathered = smoothstep(0.4, 0.6, noise.fbm(station[0] / 3. + 7.7, station[1] / 1.5, 3.3, 3, 0.5, 2.));
        self.foam.sqrt() * gathered * (1. - smoothstep(0.3 * BOIL_LINE, BOIL_LINE, self.edge))
    }
}

/// Worley's cells on a jittered unit grid at (`u`, `v`): the distances to the nearest and
/// second nearest feature points, and the offset of the nearest from the point.
fn cells(u: f64, v: f64, seed: u32) -> (f64, f64, [f64; 2]) {
    let (iu, iv) = (u.floor(), v.floor());
    let (mut f1, mut f2, mut to) = (f64::MAX, f64::MAX, [0., 0.]);
    for du in -1..=1 {
        for dv in -1..=1 {
            let (cu, cv) = (iu as i64 + du, iv as i64 + dv);
            let h = |s: u32| crate::noise::worley_hash(cu as u32, cv as u32, 0, seed.wrapping_add(s));
            let (x, y) = (cu as f64 + h(0) - u, cv as f64 + h(1) - v);
            let d = x.hypot(y);
            if d < f1 { f2 = f1; f1 = d; to = [x, y]; } else if d < f2 { f2 = d; }
        }
    }
    (f1, f2, to)
}

/// The foam at a point of a river (`foam_at`): how much of the surface it covers, and how
/// thick it is there, 0 (bubbles under the surface) to 1 (a sheet of foam).
#[derive(Default, Clone, Copy, Debug)]
struct Foam {
    share: f64,
    thick: f64,
}

impl Foam {
    /// Its albedo: thin foam is bubbles in a film of water, darker and taking the water's
    /// green-blue; thick foam is white (a model choice, the brightest about a sheet of sea
    /// foam's).
    fn albedo(&self) -> Color {
        let t = self.thick.sqrt();
        Color::new(0.30, 0.36, 0.36) * (1. - t) + Color::new(FOAM_THICK, FOAM_THICK, FOAM_THICK) * t
    }
}

/// The rivers' water, shaded by the flow under each point.
pub struct RiverWater {
    pub relief: Arc<Relief>,
    pub frame: Frame,
    pub noise: crate::noise::PerlinNoise,
    /// The lakes' waves.
    pub waves: LakeWaves,
    /// The rivers' standing waves.
    pub currents: RiverWaves,
}

/// The wavelength (m) of the waves that stand still on a current `speed` m/s and `depth` m
/// deep: those travelling upstream as fast as the water carries them down, ω(k) = k U, so
/// tanh(k d) = k U² / g by the dispersion of gravity waves over depth d. Behind each stone
/// and riffle they are what the surface of a shallow, quick river is patterned by, their
/// crests across the flow. Below critical flow (U² < g d) there is one such k; at and above,
/// none in shallow water, and the deep-water one, g / U², is taken.
pub fn stationary_wavelength(speed: f64, depth: f64) -> f64 {
    let (g, u2, d) = (9.81, speed.max(0.05).powi(2), depth.max(0.01));
    let deep = g / u2;
    let k = if u2 >= g * d { deep } else {
        // tanh(kd) - k U²/g falls through zero once, between deep (where tanh < 1 = k U²/g)
        // and 0.
        let (mut lo, mut hi) = (1e-9, deep);
        for _ in 0..60 {
            let mid = 0.5 * (lo + hi);
            if (mid * d).tanh() > mid * u2 / g { lo = mid } else { hi = mid }
        }
        0.5 * (lo + hi)
    };
    std::f64::consts::TAU / k
}

/// The rivers' surfaces: Tessendorf's waves, as the sea's (`ocean::WaveField`), peaking at the
/// stationary wavelength of each stretch's flow (`stationary_wavelength`), crests across the
/// flow, laid out along and across the river so they follow its bends; their slopes as rough
/// as the flow's Froude number makes them (`roughness`, a model choice, the share of it
/// above the ripples the material keeps). A field for each half power of two of wavelength,
/// made when first wanted.
pub struct RiverWaves {
    fields: Vec<std::sync::OnceLock<crate::ocean::WaveField>>,
    seed: u64,
}

/// The shortest river wavelength given a field of its own (2^(LOWEST/2) m) and how many.
const LOWEST: i32 = -6;
const BINS: usize = 16;
/// The ripples the material keeps (`roughness` at rest): the rest of the river's roughness is
/// in its waves.
const RIPPLES: f64 = 0.0005;

impl RiverWaves {
    pub fn new(seed: u64) -> RiverWaves {
        RiverWaves { fields: (0..BINS).map(|_| std::sync::OnceLock::new()).collect(), seed }
    }

    /// The slopes (along the flow and across it) of the waves on the river `node` at `station`
    /// (metres along and across it), `extra` mean square slope rougher than its Froude number
    /// makes it (churned by a fall, `Boils`).
    pub fn slopes(&self, node: &Node, station: [f64; 2], extra: f64) -> (f64, f64) {
        let speed = node.froude * (9.81 * node.depth.max(0.)).sqrt();
        if speed <= 0.01 { return (0., 0.); }
        let lambda = stationary_wavelength(speed, node.depth);
        let bin = ((2. * lambda.log2()).round() as i32 - LOWEST).clamp(0, BINS as i32 - 1);
        // (Built when first shaded, so apart from the render's threads, as it measures its
        // slopes in parallel: `geometry::build_apart`.)
        let field = self.fields[bin as usize].get_or_init(|| crate::geometry::build_apart(|| {
            let peak = 2f64.powf((bin + LOWEST) as f64 / 2.);
            let scale = (25. * peak / 487.).min(1.);
            crate::ocean::WaveField::sea(nalgebra::Vector2::new(speed, 0.), 0., self.seed.wrapping_add(bin as u64),
                crate::ocean::SeaState { peak: Some(peak), scale, choppiness: 0., resolved: Some(1.), ..Default::default() })
        }));
        let wanted = (roughness(node.froude) - RIPPLES).max(0.) + extra;
        if field.mean_square_slope <= 0. { return (0., 0.); }
        let k = (wanted / field.mean_square_slope).sqrt();
        let w = field.at(station[0], station[1]);
        (k * w.y, k * w.z)
    }
}

/// The waves the wind raises on the lakes (`ocean::WaveField::lake`): Tessendorf's, as on the
/// sea, but a young sea's, short of fetch. Each lake takes the field for its length along the
/// wind, rounded to a half power of two (so lakes of about the same size share one). The waves
/// are centimetres high, so they only tilt the surface's normals; the water is still drawn flat.
pub struct LakeWaves {
    fields: Vec<crate::ocean::WaveField>,
    /// For each layer of the relief, each lake's field.
    lakes: Vec<Vec<usize>>,
    /// The wind, and the fields for rivers' fetches (`RIVER_FETCH`), each half power of two of
    /// fetch from `RIVER_BINS.0`, made when first wanted.
    wind: nalgebra::Vector2<f64>,
    rivers: Vec<std::sync::OnceLock<crate::ocean::WaveField>>,
    seed: u64,
}

/// The wind's fetch along a river, in its widths: the straight stretch it blows along before
/// the river bends away, about half a meander's wavelength (11 widths; a model choice).
const RIVER_FETCH: f64 = 5.;
/// The rivers' fetches given fields: from 2^(RIVER_BINS.0 / 2) m (8 m), so many.
const RIVER_BINS: (i32, usize) = (6, 16);

impl LakeWaves {
    pub fn new(relief: &Relief, frame: &Frame, wind: [f64; 2], seed: u64) -> LakeWaves {
        let w = nalgebra::Vector2::new(wind[0], wind[1]);
        let rivers = (0..RIVER_BINS.1).map(|_| std::sync::OnceLock::new()).collect();
        if w.norm() < 0.1 {
            return LakeWaves { fields: vec![], lakes: vec![], wind: w, rivers, seed };
        }
        let bin = |fetch: f64| (2. * fetch.max(1.).log2()).round() as i32;
        let mut bins: Vec<i32> = vec![];
        let lengths: Vec<Vec<i32>> = relief.layers.iter().map(|l| {
            let Some(b) = l.rivers.as_ref().and_then(|r| r.basins.get()) else { return vec![] };
            // The wind in the patch's coordinates, from the scene's at the patch's centre.
            let o = crate::terrain::rivers::patch_dir(&l.domain, [0., 0.]);
            let at = frame.to_scene(&o, 0.);
            let towards = at + Vector3::new(w.x, 0., w.y).normalize() * 100.;
            let (d, _) = frame.on_planet(&towards);
            let dir = crate::terrain::rivers::patch_point(&l.domain, &d).map_or([1., 0.], |q| { let n = q[0].hypot(q[1]).max(1e-9); [q[0] / n, q[1] / n] });
            (0..b.count()).map(|k| { let f = bin(b.length(k as u32, dir)); if !bins.contains(&f) { bins.push(f); } f }).collect()
        }).collect();
        use rayon::prelude::*;
        let fields = bins.par_iter().map(|&f| crate::ocean::WaveField::lake(w, 2f64.powf(f as f64 / 2.), 0., seed.wrapping_add(f as u64))).collect();
        let lakes = lengths.into_iter().map(|l| l.into_iter().map(|f| bins.iter().position(|&b| b == f).unwrap()).collect()).collect();
        LakeWaves { fields, lakes, wind: w, rivers, seed }
    }

    /// The wind's waves' slopes (along scene x and z) at scene point `p` on a river `width`
    /// metres wide, its fetch the river's (`RIVER_FETCH`).
    pub fn river_slopes(&self, p: &Vector3<f64>, width: f64) -> Option<(f64, f64)> {
        if self.wind.norm() < 0.1 { return None; }
        let fetch = (RIVER_FETCH * width).max(10.);
        let bin = ((2. * fetch.log2()).round() as i32 - RIVER_BINS.0).clamp(0, RIVER_BINS.1 as i32 - 1);
        // (Apart from the render's threads, as `RiverWaves::slopes`'s.)
        let field = self.rivers[bin as usize].get_or_init(|| crate::geometry::build_apart(|| {
            let fetch = 2f64.powf((bin + RIVER_BINS.0) as f64 / 2.);
            crate::ocean::WaveField::lake(self.wind, fetch, 0., self.seed.wrapping_add(0x5717 + bin as u64))
        }));
        let w = field.at(p.x, p.z);
        Some((w.y, w.z))
    }

    /// The waves' slopes (along scene x and z) at scene point `p` on a lake, if it is on one.
    pub fn slopes(&self, relief: &Relief, frame: &Frame, p: &Vector3<f64>) -> Option<(f64, f64)> {
        if self.fields.is_empty() { return None; }
        let (d, _) = frame.on_planet(p);
        let k = relief.layers.iter().position(|l| l.contains(&d))?;
        let l = &relief.layers[k];
        let q = crate::terrain::rivers::patch_point(&l.domain, &d)?;
        let lake = l.rivers.as_ref()?.basins.get()?.lake_at(q)?;
        let w = self.fields[*self.lakes.get(k)?.get(lake as usize)?].at(p.x, p.z);
        Some((w.y, w.z))
    }
}

impl RiverWater {
    /// The water's attenuation per metre at scene point `p` (for light up through the surface).
    pub fn attenuation(&self, p: &Vector3<f64>) -> Color {
        optics(self.flow(p).map_or(0., |f| f.0.turbidity), self.relief.humic(&self.frame.on_planet(p).0)).1
    }

    /// The flow at scene point `p`, and its direction there (scene, unit); its Froude number
    /// varying through pools and riffles. With where `p` is on the river: metres along its
    /// course and across it, and pool-riffle sequences down it.
    fn flow(&self, p: &Vector3<f64>) -> Option<(Node, Vector3<f64>, [f64; 3])> {
        let (d, _) = self.frame.on_planet(p);
        let (mut node, along, station) = self.relief.river_at(&d)?;
        // The flow's direction, from the patch's tangent plane into the scene.
        let ahead = (self.frame.to_scene(&(d + along / self.frame.radius).normalize(), 0.) - self.frame.to_scene(&d, 0.)).normalize();
        // (Its rhythm wandering over a few sequences down the river: read along the course, as
        // scene points over the width moved by kilometres where the width changed a little.)
        let wander = self.noise.noise(station[2] / 3., 0.37, 4.1);
        node.froude *= riffles(station[2], wander);
        Some((node, ahead, station))
    }

    /// The sea's water as it is here.
    fn water(&self, node: &Node, foam: f64, p: &Vector3<f64>) -> PhysicalOcean {
        // Bubbles under the foam scatter in the water, paling it through its own colour.
        let (body, attenuation) = aerated_optics(node.turbidity, self.relief.humic(&self.frame.on_planet(p).0), foam);
        PhysicalOcean {
            water: body, roughness: RIPPLES, center: Some(self.frame.centre()),
            absorption: Some(attenuation), foam: None, surf: None,
        }
    }

    /// The foam's light, scattered diffusely about the mean surface, at `p`.
    fn foam_scatter(&self, r: &Ray, p: &Vector3<f64>, foam: &Foam, s: &Scene) -> ScatteredRay {
        let up = (p - self.frame.centre()).normalize();
        let albedo = foam.albedo().as_reflectance();
        crate::material::functions::scatter_bsdf(&crate::material::bsdf::LambertianBSDF { albedo, normal: up }, r, p, s)
    }
}

impl RiverWater {
    /// The hit as the waves tilt it, seen from above: its normal from their slopes, the river's
    /// (`RiverWaves`) where it flows, else the lake's. Unchanged from below, or where a wave
    /// would face away from the ray.
    fn on_waves<'a>(&self, r: &Ray, intersection: &Intersection<'a>, flow: Option<&(Node, Vector3<f64>, [f64; 3])>, boils: &Boils) -> Intersection<'a> {
        let p = intersection.point;
        let up = (p - self.frame.centre()).normalize();
        if r.rd.dot(&up) >= 0. { return *intersection; }
        // The wind's waves: a lake's, or on a river the fetch along it.
        let tx = (Vector3::x() - up * up.x).normalize();
        let tz = (Vector3::z() - up * up.z).normalize();
        let wind = self.waves.slopes(&self.relief, &self.frame, &p)
            .or_else(|| flow.and_then(|(node, _, _)| self.waves.river_slopes(&p, 2. * node.half)));
        let mut n = wind.map_or(up, |(sx, sz)| up - tx * sx - tz * sz);
        // And on a river, the waves standing on its current.
        if let Some((node, ahead, station)) = flow {
            let side = up.cross(ahead).normalize();
            let ahead = side.cross(&up);
            let (sa, sc) = self.currents.slopes(node, [station[0], station[1]], boils.roughness);
            // And the boils' domes.
            n -= ahead * (sa + boils.tilt[0]) + side * (sc + boils.tilt[1]);
        }
        if wind.is_none() && flow.is_none() { return *intersection; }
        let n = n.normalize();
        if r.rd.dot(&n) >= 0. { return *intersection; }
        Intersection { normal: n, ..*intersection }
    }
}

impl MaterialModel for RiverWater {
    fn scatter(&self, r: &Ray, intersection: &Intersection, s: &Scene) -> ScatteredRay {
        let flow = self.flow(&intersection.point);
        // Where a fall plunges, its pool churned white, and boiling downstream (`Relief::plunge`).
        let plunged = self.relief.plunge(&self.frame.on_planet(&intersection.point).0);
        let boils = Boils::at(&plunged, flow.as_ref().map(|f| f.2), &self.noise);
        let waved = self.on_waves(r, intersection, flow.as_ref(), &boils);
        let intersection = &waved;
        let plunge = plunged.white;
        // Seen from above, foam over as much of the surface as `foam_at` says, as finely as
        // the pixel's footprint there shows.
        let above = r.rd.dot(&intersection.normal) < 0.;
        let width = crate::textures::footprint(intersection, s).map_or(0., |(dx, dy)| dx.norm().max(dy.norm()));
        let Some((node, _, station)) = flow else {
            // (Off the river's course, in the scene's own axes.)
            let p = &intersection.point;
            let foam = foam_at(&self.noise, p.x, p.z, plunge, width);
            if plunge > 0. && above && rand() < 0.95 * foam.share {
                return self.foam_scatter(r, &intersection.point, &foam, s);
            }
            return self.water(&Node::still(), plunge, &intersection.point).scatter(r, intersection, s);
        };
        // The fall's foam floating downstream: thinly in streaks, and gathered into lines where
        // the boils meet, lace as the rest of the river's foam is.
        let left = (BOIL_STREAKS * boils.foam).max(boils.lines(&self.noise, station));
        let cover = whitewater(node.froude, 1.5 * node.depth / node.grain.max(1e-4)).max(plunge).max(left);
        let foam = foam_at(&self.noise, station[0], station[1], cover, width);
        if above && rand() < 0.95 * foam.share {
            return self.foam_scatter(r, &intersection.point, &foam, s);
        }
        self.water(&node, cover, &intersection.point).scatter(r, intersection, s)
    }

    fn sun_glint(&self, r: &Ray, intersection: &Intersection, s: &Scene) -> Option<Color> {
        let flow = self.flow(&intersection.point);
        let boils = Boils::at(&self.relief.plunge(&self.frame.on_planet(&intersection.point).0), flow.as_ref().map(|f| f.2), &self.noise);
        let waved = self.on_waves(r, intersection, flow.as_ref(), &boils);
        let intersection = &waved;
        let node = self.flow(&intersection.point).map_or(Node::still(), |f| f.0);
        self.water(&node, 0., &intersection.point).sun_glint(r, intersection, s)
    }
}

/// How much of a falling jet's curtain is water, `z` metres below its lip, for a jet that
/// breaks up after falling `breakup` metres: whole above that; below, its water gathered into
/// clumps and streamers falling apart, thinning to nine tenths over a few break-up lengths
/// (a model choice: the gaps between its ropes; its strands and packets, `FallOptics::strands`,
/// open it more finely. Without those, a curtain three fifths water was one even white sheet;
/// with them, two fifths and then three quarters were sticks with the rock between, where
/// photographs of falls show a white mass streaked and veiled.)
pub fn curtain(z: f64, breakup: f64) -> f64 {
    if z <= breakup { 1. } else { (-(z - breakup) / (3. * breakup + 15.)).exp().max(0.9) }
}

/// How much of the curtain is water where `want` of it is and its rope is `rope`
/// (`FallOptics::cover`).
fn cover_of(want: f64, rope: f64) -> f64 {
    let t = 1. - want;
    smoothstep(t - MISTY, t + MISTY, rope)
}

/// The mean over a curtain's ropes of their water's share (`FallOptics::share`), cover^4, where
/// it is cut at `t`: the ropes' value taken as uniform, cover = smoothstep(t - MISTY, t +
/// MISTY, r), by the midpoint rule.
pub fn rope_mean(t: f64) -> f64 {
    const N: usize = 64;
    let sum: f64 = (0..N).map(|k| smoothstep(t - MISTY, t + MISTY, (k as f64 + 0.5) / N as f64).powi(4)).sum();
    (sum / N as f64).max(1e-3)
}

/// Bubbles' and drops' asymmetry parameter: they scatter mostly forwards, refracting light
/// through and about them (about 0.85 for bubbles in water, and for drops in air).
const BUBBLE_G: f64 = 0.85;
/// Pure water's absorption coefficients in the red, green and blue, per metre (Pope and Fry).
const WATER_ABSORPTION: [f64; 3] = [0.35, 0.06, 0.015];
/// The margin over which a falling streamer's water thins to nothing at its sides, as a share
/// of the curtain (a model choice).
const MISTY: f64 = 0.12;
/// A falling jet's ropes: how wide and how long they are, metres, and how far each stands out
/// from the curtain (`FallOptics::rope`, `bump`; model choices, as falls are seen).
const ROPE_WIDTH: f64 = 0.3;
const ROPE_LENGTH: f64 = 8.;
const ROPE_RELIEF: f64 = 0.06;
/// The strands within the ropes: a few centimetres across and a metre or so long, the jet's
/// fine eddies drawn out by its acceleration (falls' water is fibrous at this scale, seen in
/// photographs as streaks; model choices), and how much more water the thickest of them holds
/// than the mean (`FallOptics::strands`: k + 1 for a factor (k + 1) u^k of a uniform u).
pub const STRAND_WIDTH: f64 = 0.12;
pub const STRAND_LENGTH: f64 = 1.2;
pub const STRAND_CONTRAST: f64 = 1.;
/// The packets down each strand: how far apart, metres, near the lip (drawn out further down),
/// and how much of their water is at their heads (model choices, as photographs show them).
pub const PACKET_LENGTH: f64 = 1.;
pub const PACKET_CONTRAST: f64 = 3.;
/// The least water a strand and a packet's tail hold, as shares of the mean (model choices:
/// without, a third of every packet was empty, and the broken jet was sticks with the rock
/// between; photographs show tails streaky white, not gaps).
const STRAND_FLOOR: f64 = 0.4;
const PACKET_FLOOR: f64 = 0.35;
const STRAND_RELIEF: f64 = 0.01;
/// The sheet's striations: how far apart, metres, how much they vary its whitening either way,
/// and how high they stand (model choices; `FallOptics::striation`).
const STRIATION_WIDTH: f64 = 0.03;
const STRIATION: f64 = 0.5;
const STRIATION_RELIEF: f64 = 0.004;

/// What a fall's jet is at a point of its curtain, from its hydraulics (`hydraulics::Jet`): how
/// much of its water is aerated, so how many bubbles (or, broken up, drops) a ray crosses, and
/// so how much light its surface reflects, how much it diffuses back and on through it, and how
/// much passes straight through. Glassy at the lip, where only the approach flow's own
/// whitewater is aerated; whitening as the disturbance of its surfaces grows into it, the
/// faster the more turbulent the flow it left (`Jet::aerated`), in streaks down the fall where
/// the turbulence is more or less, and soonest at its edges, torn by the air; broken into drops
/// below its break-up length, with gaps between them.
#[derive(Clone)]
pub struct FallOptics {
    pub frame: Frame,
    /// The lip's level, metres.
    pub top: f64,
    pub jet: crate::terrain::hydraulics::Jet,
    pub noise: crate::noise::PerlinNoise,
    /// The lip's middle (scene), the way across the fall (scene, unit) and the jet's half
    /// width at the lip, metres: its edges fray (`edge`).
    pub lip: Vector3<f64>,
    pub across: Vector3<f64>,
    pub half: f64,
    /// The water's own optics: its absorption, per metre, in each channel, and its particles'
    /// scattering and backscattering, per metre (`coefficients`: a river's suspended sediment
    /// and dissolved organic matter; pure water's absorbs alone).
    pub absorption: [f64; 3],
    pub scattering: f64,
    pub backscattering: f64,
    /// The lip's crest, uneven, sharing the water out across it (`Crest`).
    pub crest: Crest,
}

/// A fall's lip, as uneven as rock is: its crest's height varying across it by `relief`
/// (a deviation, metres) over features `scale` metres across, and the water over it shared
/// out by it as over a weir. Flowing critically over the brink, the water's head over each
/// point of the crest is its specific energy, 1.5 y_c for the mean critical depth y_c, less
/// that point's height, and the flow there q ∝ (head)^1.5 (the broad-crested weir's law), so
/// the low places take most of the water, in lobes, and the high ones little or none, dry
/// rock between. Thin water breaks up sooner (Castillo's length is in proportion to the brink
/// depth, q^(2/3)). The flow's mean over the crest (`mean`) keeps the discharge. As the jet
/// falls its turbulence spreads each lobe's water sideways (`FallOptics::lateral`), so the
/// lobes widen and merge: the flow spread by a Gaussian of each width is tabulated
/// (`Spread`).
#[derive(Clone, Debug)]
pub struct Crest {
    pub relief: f64,
    pub scale: f64,
    pub head: f64,
    pub mean: f64,
    /// The flow spread across the lip by each of a range of widths (none on a level crest).
    pub spread: Option<std::sync::Arc<Spread>>,
    /// 1, or -1 where the fall's frame measures across the lip the other way from its river's
    /// (`rivers::Fall::point`), so the water and the rock of the brink agree.
    pub flip: f64,
}

/// How uneven a fall's lip is, metres (a deviation), and how wide its features are, metres
/// (model choices: rock lips are uneven by decimetres in blocks of metres; it is the same
/// whatever the river, so small falls run in lobes and great ones as whole sheets).
pub const LIP_RELIEF: f64 = 0.25;
pub const LIP_SCALE: f64 = 2.5;

impl Crest {
    /// A level crest, the water even across it.
    pub fn flat() -> Crest { Crest { relief: 0., scale: 1., head: 1., mean: 1., flip: 1., spread: None } }

    /// A crest `relief` uneven over `scale`, for a jet `half` wide at its lip whose mean
    /// critical depth is `critical`, by `noise`.
    pub fn new(relief: f64, scale: f64, noise: &crate::noise::PerlinNoise, half: f64, critical: f64) -> Crest {
        let mut c = Crest { relief, scale, head: 1.5 * critical, mean: 1., flip: 1., spread: None };
        let n = 512;
        c.mean = ((0..n).map(|i| c.flow(noise, half * (2. * (i as f64 + 0.5) / n as f64 - 1.))).sum::<f64>() / n as f64).max(1e-9);
        if relief > 0. { c.spread = Some(std::sync::Arc::new(Spread::new(&c, noise, half))); }
        c
    }

    /// The flow over the crest at `y`, unnormalised, spread across by a Gaussian of deviation
    /// `sigma` metres (`Spread`; as `flow` where it is none).
    pub fn spread_flow(&self, noise: &crate::noise::PerlinNoise, y: f64, sigma: f64) -> f64 {
        match &self.spread {
            Some(t) if sigma > 0. => t.at(self.flip * y, sigma, || self.flow(noise, y)),
            _ => self.flow(noise, y),
        }
    }

    /// The crest's height at `y` across the lip, metres about its mean.
    pub fn height(&self, noise: &crate::noise::PerlinNoise, y: f64) -> f64 {
        if self.relief <= 0. { return 0.; }
        // (Three octaves' noise is near normal about a half, its deviation 0.08.)
        self.relief * (noise.fbm(self.flip * y / self.scale + 51.3, 0.77, 9.7, 3, 0.5, 2.) - 0.5) / 0.08
    }

    /// The flow over the crest at `y`, unnormalised: its head there to the 1.5.
    fn flow(&self, noise: &crate::noise::PerlinNoise, y: f64) -> f64 {
        (self.head - self.height(noise, y)).max(0.).powf(1.5)
    }
}

/// A crest's flow spread across the lip by Gaussians of a range of widths, each tabulated across
/// the lip and as far beyond its ends as the widest spreads it, so the water a jet falls with
/// is read at a lookup, not a sum: geometric in width from `SPREAD_LEAST`, each spaced a
/// quarter of its width (and no finer than `SPREAD_STEP` twice), from the flow sampled every
/// `SPREAD_STEP`, none past the lip's ends. Measured across as the crest is before it is
/// flipped (`Crest::flip`).
#[derive(Debug)]
pub struct Spread {
    y0: f64,
    levels: Vec<(f64, f64, Vec<f64>)>,
}

/// The narrowest of `Spread`'s widths, metres, the ratio between them, the widest, and the
/// spacing of the flow they spread.
const SPREAD_LEAST: f64 = 0.03;
const SPREAD_RATIO: f64 = 1.3;
const SPREAD_MOST: f64 = 8.;
const SPREAD_STEP: f64 = 0.025;

impl Spread {
    fn new(c: &Crest, noise: &crate::noise::PerlinNoise, half: f64) -> Spread {
        let unflipped = Crest { flip: 1., spread: None, ..c.clone() };
        let most = SPREAD_MOST.min(2. * half.max(0.5));
        let y0 = -half - 3. * most;
        let n = ((-2. * y0) / SPREAD_STEP).ceil() as usize + 1;
        let base: Vec<f64> = (0..n).map(|i| {
            let y = y0 + i as f64 * SPREAD_STEP;
            if y.abs() <= half { unflipped.flow(noise, y) } else { 0. }
        }).collect();
        let mut levels = vec![];
        let mut sigma = SPREAD_LEAST;
        while sigma <= most * SPREAD_RATIO {
            let dy = (sigma / 4.).max(2. * SPREAD_STEP);
            let m = ((-2. * y0) / dy).ceil() as usize + 1;
            let taps = (3. * sigma / SPREAD_STEP).ceil() as i64;
            let values = (0..m).map(|j| {
                let y = y0 + j as f64 * dy;
                let c = ((y - y0) / SPREAD_STEP).round() as i64;
                let (mut sum, mut weights) = (0., 0.);
                for k in -taps..=taps {
                    let i = c + k;
                    let w = (-0.5 * ((y0 + i as f64 * SPREAD_STEP - y) / sigma).powi(2)).exp();
                    weights += w;
                    if i >= 0 && (i as usize) < n { sum += w * base[i as usize]; }
                }
                sum / weights
            }).collect();
            levels.push((sigma, dy, values));
            sigma *= SPREAD_RATIO;
        }
        Spread { y0, levels }
    }

    /// The flow at `y` (unflipped) spread by `sigma`, `raw` the flow there unspread.
    fn at(&self, y: f64, sigma: f64, raw: impl FnOnce() -> f64) -> f64 {
        let read = |k: usize| {
            let (_, dy, v) = &self.levels[k];
            let x = (y - self.y0) / dy;
            if x < 0. || x >= (v.len() - 1) as f64 { return 0.; }
            let (i, t) = (x.floor() as usize, x.fract());
            v[i] * (1. - t) + v[i + 1] * t
        };
        if sigma < SPREAD_LEAST {
            let t = sigma / SPREAD_LEAST;
            return raw() * (1. - t) + read(0) * t;
        }
        let k = ((sigma / SPREAD_LEAST).ln() / SPREAD_RATIO.ln()).min((self.levels.len() - 1) as f64);
        let (i, t) = (k.floor() as usize, k.fract());
        if i + 1 >= self.levels.len() { return read(i); }
        read(i) * (1. - t) + read(i + 1) * t
    }
}

/// The light a ray meeting a fall's water at a point meets: what its surface reflects as a
/// mirror (`specular`), what passes straight through (`direct`), and of the rest, what is
/// diffused back (`back`) and on (`on`), as if the water absorbed nothing; the share of each
/// that the water's absorption leaves, in each channel (`tint` back, `tint_on` on), and of
/// light crossing it (`clear`).
#[derive(Clone, Copy, Debug)]
pub struct FallLight {
    pub specular: f64,
    pub direct: f64,
    pub back: f64,
    pub on: f64,
    pub tint: [f64; 3],
    pub tint_on: [f64; 3],
    pub clear: [f64; 3],
}

/// Kubelka and Munk's diffuse reflectance and transmittance of a slab of scattering optical
/// thickness `s` and absorbing `k` (their S d and K d).
fn kubelka_munk(s: f64, k: f64) -> (f64, f64) {
    if s < 1e-9 { return (0., (-k).exp()); }
    if k < 1e-9 { return (s / (1. + s), 1. / (1. + s)); }
    let a = 1. + k / s;
    let b = (a * a - 1.).sqrt();
    let x = b * s;
    // Divided through by cosh, so a thick slab doesn't overflow.
    let t = x.tanh();
    let d = a * t + b;
    (t / d, b / (d * x.cosh()))
}

impl FallOptics {
    /// The optics of water carrying suspended sediment `c` g/m³ and dissolved organic matter
    /// absorbing `humic` m⁻¹ at 440 nm (`coefficients`; the particles' scattering is grey, so
    /// its mean over the channels).
    pub fn of_water(c: f64, humic: f64) -> ([f64; 3], f64, f64) {
        let k = [0, 1, 2].map(|k| coefficients(c.max(0.), humic.max(0.), k));
        (k.map(|k| k.0), k.iter().map(|k| k.2).sum::<f64>() / 3., k.iter().map(|k| k.1).sum::<f64>() / 3.)
    }

    pub fn fallen(&self, p: &Vector3<f64>) -> f64 { self.top - self.frame.on_planet(p).1 }

    pub fn sideways(&self, p: &Vector3<f64>) -> f64 { (p - self.lip).dot(&self.across) }

    /// How much of the curtain at `p`, `z` below the lip, is water for being near its edges:
    /// all of it across the lip, the water leaving it whole from bank to bank; then fraying as
    /// it falls, by its break-up length all of it in the middle half of its width, thinning to
    /// none at its edge, the line between wandering with noise down the fall (a model choice: a
    /// fall's edges fray into strands and drops; cut straight, it was a band like a
    /// spillway's; frayed from the lip, the sheet under it was open at its sides, as no water
    /// leaving a lip is).
    fn edge(&self, p: &Vector3<f64>, z: f64) -> f64 {
        let half = self.half + crate::terrain::rivers::SPREAD * z;
        let y = self.sideways(p);
        let frayed = smoothstep(0., self.jet.breakup, z);
        if frayed <= 0. { return 1.; }
        let wander = self.noise.fbm(y.signum() * 2.3 + 0.7, z / 5., 0.41, 3, 0.5, 2.) - 0.5;
        let from = 1. - 0.5 * frayed;
        1. - smoothstep(from, 1. + 0.5 * (1. - frayed), y.abs() / half.max(0.1) + 0.5 * wander * frayed)
    }

    /// The ropes the water falls in at `p`, 0 (between them) to 1 (in one's core), about
    /// uniformly distributed: noise long down the fall and narrow across it, the approach
    /// flow's eddies drawn out as the jet accelerates, a few decimetres across and metres
    /// long, shortening somewhat as the broken jet's ropes break into clumps. The same ropes
    /// whiten first (`turbulence`), stay whole longest below the break-up (`cover`) and stand
    /// out in relief (`bump`), so a fall is streaked from its lip to its foot. (With a noise of
    /// its own for each, and the noise's narrow spread taken as it was, the fall whitened as
    /// one sheet and broke up in spots.)
    pub fn rope(&self, y: f64, z: f64) -> f64 {
        let past = (z - self.jet.breakup).max(0.);
        let long = ROPE_LENGTH / (1. + past / (2. * (self.jet.breakup + 5.)));
        let n = self.noise.fbm(y / ROPE_WIDTH + 3.7, z / long + 1.3, 7.9, 3, 0.5, 2.);
        // The noise is near normal about a half, its deviation 0.08: by its distribution's
        // logistic approximation, its share below each value.
        1. / (1. + (-1.7 * (n - 0.5) / 0.08).exp())
    }

    /// How the water within the ropes gathers into strands at `y` across the fall, `z` below
    /// the lip and `out` from its middle: a factor whose mean is one, so the discharge is kept.
    /// Across, columns a few centimetres to decimetres wide ((k + 1) u^k for the noise's share
    /// u, `rope`'s mapping, from none between them to k + 1 times the mean); down each, the
    /// waves on the jet's surface steepened into packets (Ervine and Falvey's disturbances,
    /// seen in every photograph of a fall as scalloped white heads pointing down with streaky
    /// tails above them): a sawtooth in the fall, (k + 1) s^k of its phase s, the water piled
    /// at each packet's head and thinning up its tail, the heads furthest down in the middle of
    /// each column, and the packets drawn out as the water speeds up. (Without them the drops
    /// were a fog with holes in it; with columns alone, smooth streaks.)
    pub fn strands(&self, y: f64, z: f64, out: f64) -> f64 { self.strands_in(y, z, out, self.rope(y, z)) }

    /// `strands`, given the rope at `y`, `z` (`Drops` has it already).
    pub fn strands_in(&self, y: f64, z: f64, out: f64, rope: f64) -> f64 { self.packets(y, z, out, rope).0 }

    /// `strands_in`, and how near a packet's head `y`, `z` is: s^k of its phase s, from 0 at
    /// its tail's top to 1 at its head (`Drops` stands the heads out of the cloud).
    pub fn packets(&self, y: f64, z: f64, out: f64, rope: f64) -> (f64, f64) {
        let long = STRAND_LENGTH * (1. + z / 10.).sqrt();
        let n = self.noise.fbm(y / STRAND_WIDTH + 11.3, z / long + 5.1, out / STRAND_WIDTH + 2.9, 2, 0.5, 2.);
        // Two octaves' deviation is 0.096.
        let share = |n: f64| 1. / (1. + (-1.7 * (n - 0.5) / 0.096).exp());
        let u = share(n);
        let column = STRAND_FLOOR + (1. - STRAND_FLOOR) * (STRAND_CONTRAST + 1.) * u.powf(STRAND_CONTRAST);
        let packet = PACKET_LENGTH * (1. + z / 10.).sqrt();
        let wobble = share(self.noise.fbm(y / (3. * STRAND_WIDTH) + 4.2, z / (4. * packet) + 0.7, 1.3, 2, 0.5, 2.));
        // Heads lowest in the middle of each rope, so scalloped a few decimetres across.
        let s = (z / packet + 2. * wobble - 1.2 * rope - 0.3 * u).rem_euclid(1.);
        let head = s.powf(PACKET_CONTRAST);
        (column * (PACKET_FLOOR + (1. - PACKET_FLOOR) * (PACKET_CONTRAST + 1.) * head), head)
    }

    /// The sheet's striations at `y` across and `z` below the lip, 0 to 1: the streamwise
    /// streaks a fast sheet's surface is combed into, a few centimetres apart and some
    /// decimetres long, finer than its strands (as photographs show the sheet under a lip).
    pub fn striation(&self, y: f64, z: f64) -> f64 {
        let n = self.noise.fbm(y / STRIATION_WIDTH + 31.1, z / (12. * STRIATION_WIDTH) + 2.3, 4.4, 2, 0.5, 2.);
        1. / (1. + (-1.7 * (n - 0.5) / 0.096).exp())
    }

    /// How much water there is at `p`, as a share of the jet's thickness: in a broken-up jet
    /// the water falls in its ropes (`rope`), open between them where they are below the share
    /// of the curtain that isn't water (`curtain`, `edge`); each rope thins to nothing at its
    /// sides over a margin, its drops sparser there, so its edges are misty, not cut. (Chosen
    /// at random for each sample, the drops were a speckle like gravel; cut sharp, the
    /// streamers were torn paper.)
    pub fn cover(&self, p: &Vector3<f64>) -> f64 {
        let z = self.fallen(p);
        let want = self.want(p, z);
        if want >= 1. { return 1.; }
        cover_of(want, self.rope(self.sideways(p), z))
    }

    /// How much of the jet's water per unit width (its thickness, `Jet::at`, a multiple of it)
    /// is at `p`, `z` below the lip, so that the discharge over the lip is the discharge at
    /// every height. The jet widens as it falls (`rivers::SPREAD`), thinning as much; it falls
    /// in ropes, and the water of the gaps between them is in them: at a rope's sides its water
    /// is spray, sparse drops (the whole jet's optical depth is some tens, so in proportion to
    /// its cover a fringe stayed white to its very edge; as its fourth power, the outer half of
    /// the margin is translucent, a model choice), and the rest is gathered into its core, as
    /// much as the share of the curtain that is water (`curtain`, `edge`) leaves out. (Leaving
    /// the gaps' and the frayed edges' water out, the curtain carried four fifths of the
    /// river's discharge at its lip and two fifths at its foot.)
    pub fn share(&self, p: &Vector3<f64>, z: f64) -> f64 {
        self.share_in(p, z, || self.rope(self.sideways(p), z))
    }

    /// `share`, given the rope at `p` when it is needed (`Drops` has it already).
    pub fn share_in(&self, p: &Vector3<f64>, z: f64, rope: impl FnOnce() -> f64) -> f64 {
        // (And as much water as the lip lets over there, `Crest`.)
        let widening = self.half / (self.half + crate::terrain::rivers::SPREAD * z) * self.spread_lip(self.sideways(p), z);
        let want = self.want(p, z);
        if want >= 1. { return widening; }
        if want <= 0. { return 0.; }
        widening * cover_of(want, rope()).powi(4) / rope_mean(1. - want)
    }

    /// How far the jet falls `y` across it before it is no longer a sheet but drops
    /// (`procedural::waterfall::Drops`): its break-up length, rope by rope, from four fifths
    /// of it to six fifths (so it ends in ropes, not a line across it).
    pub fn breaks_at(&self, y: f64) -> f64 {
        self.breakup_at(y, self.jet.breakup) * (0.8 + 0.4 * self.rope(y, self.jet.breakup))
    }

    /// The water over the lip where the jet `y` across, `z` below it, left it, as a share of
    /// the mean (`Crest`): the jet spreads as it falls, so that is `y` taken back to the lip's
    /// width.
    pub fn lip(&self, y: f64, z: f64) -> f64 {
        if self.crest.relief <= 0. { return 1.; }
        let back = self.half / (self.half + crate::terrain::rivers::SPREAD * z.max(0.)).max(1e-6);
        self.crest.flow(&self.noise, y * back) / self.crest.mean
    }

    /// How far the jet's turbulence has spread its water sideways `z` below the lip, metres (a
    /// deviation): Castillo's spread of a turbulent jet's edge, 1.14 Tu V₀² / g (√(2 g z / V₀²
    /// + 1) - 1) (Castillo 1989; Ervine, Falvey and Withers 1997 measured the same growth).
    pub fn lateral(&self, z: f64) -> f64 {
        let v2 = (self.jet.speed * self.jet.speed).max(1e-6);
        let g = crate::terrain::hydraulics::G;
        1.14 * self.jet.turbulence * v2 / g * ((2. * g * z.max(0.) / v2 + 1.).sqrt() - 1.)
    }

    /// The water `y` across, `z` below the lip, as a share of the mean (`lip`), each lobe's
    /// spread sideways by the jet's turbulence (`lateral`), so the lobes widen and merge as they
    /// fall and the fall's own edges soften, the water kept; the line between wet and dry
    /// wandering by about the spread, so it is ragged.
    pub fn spread_lip(&self, y: f64, z: f64) -> f64 {
        if self.crest.relief <= 0. { return 1.; }
        let back = self.half / (self.half + crate::terrain::rivers::SPREAD * z.max(0.)).max(1e-6);
        let sigma = self.lateral(z) * back;
        let wander = (self.noise.fbm(y / 0.6 + 17.9, z / 2. + 3.1, 6.6, 3, 0.5, 2.) - 0.5) / 0.08;
        let y = y * back + 0.5 * sigma * wander.clamp(-3., 3.);
        self.crest.spread_flow(&self.noise, y, sigma) / self.crest.mean
    }

    /// How far the jet `y` across falls before breaking up, `z` below the lip: the thinner its
    /// water there the sooner (as its brink depth, `Crest`), never past the mean's length (the
    /// sheet and the drops are drawn about that) nor before three quarters of it (where the
    /// drops begin, `waterfall::Drops`).
    fn breakup_at(&self, y: f64, z: f64) -> f64 {
        self.jet.breakup * self.lip(y, z).min(1.).powf(2. / 3.).max(0.75)
    }

    /// How much of the curtain at `p`, `z` below the lip, is water: as `curtain` makes it for
    /// its break-up there, and none where the lip's water, spread as it falls (`spread_lip`), is
    /// thin: dry rock between the lobes at the lip, closing as they spread and merge. On a level
    /// crest, frayed at its edges (`edge`). (Each lobe narrowing to its middle as its thin edges
    /// broke up, and the fall's own edges fraying inwards, left over half the fall's width bare
    /// a metre below its lip once its jet broke up there: strings, rock between. A broken jet's
    /// drops fall on, spreading.)
    fn want(&self, p: &Vector3<f64>, z: f64) -> f64 {
        let y = self.sideways(p);
        if self.crest.relief <= 0. { return curtain(z, self.breakup_at(y, z)) * self.edge(p, z); }
        curtain(z, self.breakup_at(y, z)) * smoothstep(0., 0.15, self.spread_lip(y, z))
    }

    /// Whether there is any of the sheet's water at `p` (`cover`): none past where its rope
    /// breaks up (`breaks_at`), where it falls as drops.
    pub fn water(&self, p: &Vector3<f64>) -> bool {
        self.fallen(p) < self.breaks_at(self.sideways(p)) && self.cover(p) > 0.01
    }

    /// How steeply the curtain's surface slopes across the fall at `p`, as its ropes round it:
    /// each stands out up to `ROPE_RELIEF` (a model choice), a little on the glassy sheet by
    /// the lip, where the eddies only ripple it, wholly once it is aerated. (A flat sheet, the
    /// fall was lit evenly, like a screen.)
    pub fn bump(&self, p: &Vector3<f64>) -> f64 {
        let z = self.fallen(p);
        let y = self.sideways(p);
        let relief = ROPE_RELIEF * (0.25 + 0.75 * self.jet.aerated(z.max(0.), self.jet.turbulence));
        let e = 0.2 * ROPE_WIDTH;
        let ropes = relief * (self.rope(y + e, z) - self.rope(y - e, z)) / (2. * e);
        // And each strand stands out a little from its rope.
        let f = 0.2 * STRAND_WIDTH;
        let strands = STRAND_RELIEF * (self.strands(y + f, z, 0.) - self.strands(y - f, z, 0.)) / (2. * f);
        // And the striations, ridges a few millimetres high, catching the light.
        let g = 0.2 * STRIATION_WIDTH;
        let striations = STRIATION_RELIEF * (self.striation(y + g, z) - self.striation(y - g, z)) / (2. * g);
        (ropes + strands + striations).clamp(-1.5, 1.5)
    }

    /// The turbulence at `p`, `z` below the lip: the fall's own, more in its ropes and less
    /// between them (by three tenths: by six, with the onset of aeration the weakest ropes
    /// stayed glassy to the break-up), and up to twice and a half at its edges, where the air tears at it and its
    /// side walls' boundary layers left it.
    fn turbulence(&self, p: &Vector3<f64>, z: f64) -> f64 {
        let y = self.sideways(p);
        let half = (self.half + crate::terrain::rivers::SPREAD * z).max(0.1);
        let streak = 2. * self.rope(y, z) - 1.;
        self.jet.turbulence * (1. + 0.3 * streak) * (1. + 1.5 * smoothstep(0.6, 1., y.abs() / half))
    }

    /// The light at a point `p` of the water, met at `cos` to the curtain's normal.
    pub fn light(&self, p: &Vector3<f64>, cos: f64) -> FallLight {
        let z = self.fallen(p).max(0.);
        let cos = cos.abs().max(0.05);
        let (_, _, thickness, _) = self.jet.at(self.jet.time_to(z));
        let thickness = thickness * self.share(p, z);
        // The strands whiten it more or less: a sheet is one body of water, so they gather its
        // air, not its water (gathering its water, the glassy sheet split into strings), the
        // thinnest whitening a little later than the mean (with none, they stayed clear to
        // the break-up, strings again).
        let strands = self.strands(self.sideways(p), z, 0.) * (1. + STRIATION * (2. * self.striation(self.sideways(p), z) - 1.));
        // Broken up, all of it is drops in air.
        let aerated = if z >= self.breakup_at(self.sideways(p), z) { 1. } else { (self.jet.aerated(z, self.turbulence(p, z)) * strands.max(0.6)).min(1.) };
        use crate::terrain::hydraulics::{bubbles_optical_depth, AIR, BUBBLE};
        // The disturbed layer takes in air as it deepens: at first the disturbance only
        // ruffles the surfaces, so its air grows with it, to a self-aerated layer's half once
        // it reaches through the jet (with a whole air layer from the first millimetres, a
        // jet was white at its lip). It swells by the air in it; the bubbles in it scatter.
        let air = AIR * aerated;
        let bulked = aerated * thickness / (1. - air);
        let across = thickness / cos;
        // The water's own particles scatter too: silt and clay, mostly forwards, so their
        // reduced scattering is about twice their backscattering. (With the bubbles alone, the
        // glassy sheet under the lip was as clear as pure water, the rock showing through it,
        // where a river's water over its lip is its own colour.)
        let tau = bubbles_optical_depth(bulked, air, BUBBLE) / cos + self.scattering * across;
        // Two streams through the slab (Kubelka and Munk's for a conservative scatterer, its
        // optical depth reduced by the forward peak): back R = τ' / (2 + τ'), through in all
        // 2 / (2 + τ'), of which e^-τ unscattered.
        let reduced = (1. - BUBBLE_G) * bubbles_optical_depth(bulked, air, BUBBLE) / cos + 2. * self.backscattering * across;
        let back = reduced / (2. + reduced);
        let direct = (-tau).exp();
        let on = (2. / (2. + reduced) - direct).max(0.);
        // The surface: Fresnel's reflection off the glassy water (Schlick's, water's 2%); where
        // it is aerated the surface is broken, its reflection part of the diffusion.
        let fresnel = 0.02 + 0.98 * (1. - cos).powi(5);
        let specular = fresnel * (1. - aerated);
        // Water's absorption: across it unscattered, by its path; diffused, absorbing as it
        // scatters, by Kubelka and Munk's slab, scattering as above (S d, half the reduced
        // optical depth, as the conservative two streams have it) and absorbing a per metre of
        // its water (K / S = a / b_b in the glassy sheet, so its thick limit is the river's own
        // hue). (Tinted after as a conservative slab, by tens of transport paths through it,
        // the glassy sheet of a muddy river was orange over its tan pool.)
        let clear = self.absorption.map(|a| (-a * across).exp());
        let mut tint = [1.; 3];
        let mut tint_on = [1.; 3];
        for k in 0..3 {
            let (r, t) = kubelka_munk(0.5 * reduced, self.absorption[k] * across);
            if back > 0. { tint[k] = (r / back).min(1.); }
            if on > 0. { tint_on[k] = ((t - direct * clear[k]).max(0.) / on).min(1.); }
        }
        FallLight { specular, direct, back, on, tint, tint_on, clear }
    }
}

/// How far light crossing a fall's glassy sheet is turned by its ripples, radians (a standard
/// deviation either way; `FallingWater`).
const RIPPLE_REFRACTION: f64 = 0.1;

/// Two independent standard normal numbers (Box and Muller).
fn gaussian_pair() -> (f64, f64) {
    let (u, v) = (rand().max(1e-12), rand());
    let r = (-2. * u.ln()).sqrt();
    let a = std::f64::consts::TAU * v;
    (r * a.cos(), r * a.sin())
}

/// A waterfall's falling water, as its hydraulics make it (`FallOptics`): a ray that misses
/// its drops passes on; one that meets its water is reflected by its surface, or passes
/// straight through, or is diffused back or on through it by its bubbles, translucent as a
/// leaf is (`material::leaf`), so a fall glows with the sun or the bright sky behind it.
pub struct FallingWater {
    pub optics: FallOptics,
}

impl MaterialModel for FallingWater {
    fn scatter(&self, r: &Ray, intersection: &Intersection, s: &Scene) -> ScatteredRay {
        let p = intersection.point;
        let on = |attenuate: Color| {
            let ro = p + r.rd.normalize() * 2. * crate::material::functions::surface_offset(intersection, s);
            ScatteredRay { emit: Color::black(), attenuate, light_sampling: crate::material::model::LightSampling::None, ray: Some(Ray { ro, rd: r.rd }) }
        };
        if !self.optics.water(&p) { return on(Color::white()); }
        // The curtain's normal tilted across the fall by its ropes' relief (`bump`).
        let near = intersection.facing(r);
        let tilted = (near.normal - self.optics.across * self.optics.bump(&p)).normalize();
        let near = if r.rd.dot(&tilted) < 0. { Intersection { normal: tilted, ..near } } else { near };
        let cos = r.rd.normalize().dot(&near.normal).abs();
        let l = self.optics.light(&p, cos);
        let u = rand();
        if u < l.specular {
            // Reflected by the glassy surface, as a mirror.
            let d = r.rd.normalize();
            let rd = d - 2. * d.dot(&near.normal) * near.normal;
            let ro = p + near.normal * 2. * crate::material::functions::surface_offset(&near, s);
            return ScatteredRay { emit: Color::black(), attenuate: Color::white(), light_sampling: crate::material::model::LightSampling::None, ray: Some(Ray { ro, rd }) };
        }
        // (The rest, 1 - specular, shared as the slab shares it.)
        if u < l.specular + (1. - l.specular) * l.direct {
            // Through it unscattered, but refracted by its rippled, striated surfaces, a tenth
            // of a radian or so either way (water's (n - 1) of slopes of a tenth to a third, at
            // each face), so what is behind is seen smeared, as through any falling water. (Passed
            // straight on, the rock showed sharp through the glassy sheet, as gaps in it.)
            let d = r.rd.normalize();
            let a = if d.x.abs() < 0.9 { Vector3::x() } else { Vector3::y() };
            let (e1, e2) = (d.cross(&a).normalize(), d.cross(&d.cross(&a)).normalize());
            let (g1, g2) = gaussian_pair();
            let rd = (d + (e1 * g1 + e2 * g2) * RIPPLE_REFRACTION).normalize();
            let ro = p + rd * 2. * crate::material::functions::surface_offset(intersection, s);
            let attenuate = Color::new(l.clear[0], l.clear[1], l.clear[2]).as_reflectance();
            return ScatteredRay { emit: Color::black(), attenuate, light_sampling: crate::material::model::LightSampling::None, ray: Some(Ray { ro, rd }) };
        }
        // Diffused: back from its near side or on from its far side, by the shares of the
        // light the slab scatters.
        let back = l.back / (l.back + l.on).max(1e-12);
        let (tint, tint_on) = (Color::new(l.tint[0], l.tint[1], l.tint[2]), Color::new(l.tint_on[0], l.tint_on[1], l.tint_on[2]));
        let (cr, ct) = ((tint * back).as_reflectance(), (tint_on * (1. - back)).as_reflectance());
        let far = Intersection { point: near.point - near.normal * 2. * crate::material::functions::surface_offset(&near, s), normal: -near.normal, ..near };
        let emit = crate::material::functions::direct_lighting(cr, &near, s) + crate::material::functions::direct_lighting(ct, &far, s);
        let continued = if rand() < back {
            crate::material::functions::scatter_lambertian(tint.as_reflectance(), &near)
        } else {
            crate::material::functions::scatter_lambertian(tint_on.as_reflectance(), &far)
        };
        ScatteredRay { emit, light_sampling: crate::material::model::LightSampling::Exclusive, ..continued }
    }
}

/// A waterfall's curtain as geometry: it lets light through where its water has broken into
/// drops, and where its water is clear (`FallOptics`).
pub struct Curtain {
    pub mesh: crate::shapes::mesh::SmoothMesh,
    pub optics: FallOptics,
}

impl crate::shapes::geometry::Geometry for Curtain {
    fn intersects(&self, r: &Ray) -> Option<crate::intersection::RawIntersection> { self.mesh.intersects(r) }
    fn intersects_beyond(&self, r: &Ray, min: f64) -> Option<crate::intersection::RawIntersection> { self.mesh.intersects_beyond(r, min) }
    fn intersects_range(&self, r: &Ray, min: f64, max: f64) -> Option<crate::intersection::RawIntersection> { self.mesh.intersects_range(r, min, max) }
    fn occludes(&self, r: &Ray, min: f64, max: f64) -> bool { self.mesh.occludes(r, min, max) }
    fn fast_intersects(&self, r: &Ray) -> bool { self.mesh.fast_intersects(r) }
    fn bounds(&self) -> crate::shapes::bbox::BBox { self.mesh.bounds() }
    fn primitives(&self) -> u64 { self.mesh.primitives() }
    fn kind(&self) -> &'static str { "waterfall" }
    fn transmits(&self) -> bool { true }

    fn transmittance(&self, r: &Ray, min: f64, max: f64) -> f64 {
        crate::color::luminance(&self.transmittance_color(r, min, max))
    }

    /// What passes straight through: all of it between the drops; through the water, what
    /// neither its surface reflects nor its bubbles scatter, less what the water absorbs. (The
    /// light it diffuses on is its own, `FallingWater`.)
    fn transmittance_color(&self, r: &Ray, min: f64, max: f64) -> Color {
        match self.mesh.intersects_range(r, min, max) {
            Some(hit) if self.optics.water(&hit.point) => {
                let l = self.optics.light(&hit.point, r.rd.normalize().dot(&hit.normal));
                Color::new(l.clear[0], l.clear[1], l.clear[2]) * ((1. - l.specular) * l.direct)
            }
            _ => Color::white(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_silt_brightens_and_browns_the_water_and_clouds_it() {
        let (clear, clear_c) = optics(0., 0.);
        let (silty, silty_c) = optics(200., 0.);
        // Clear water sends back little, most of it blue; silty water much more, most of it
        // red and green.
        assert!(clear.rgb.max() < 0.02 && clear.rgb.z > clear.rgb.x, "{:?}", clear);
        assert!(silty.rgb.min() > 0.05 && silty.rgb.x > silty.rgb.z, "{:?}", silty);
        // The bed shows through a metre of clear water, not through ten centimetres of silty.
        assert!((-clear_c.rgb.y).exp() > 0.8);
        assert!((-0.1 * silty_c.rgb.y).exp() < 0.01);
        // Reflectance saturates towards 0.33 b_b / b_b's limit as the water thickens with silt.
        let (thick, _) = optics(5000., 0.);
        assert!(thick.rgb.max() < 0.33 && thick.rgb.x > silty.rgb.x);
    }

    #[test]
    fn test_churned_water_pales_through_its_own_colour() {
        let (muddy, muddy_c) = optics(150., 0.);
        let (churned, churned_c) = aerated_optics(150., 0., 1.);
        // Bubbles brighten it and hide the bed, but leave muddy water tan: reddest, least blue.
        assert!(churned.rgb.min() > muddy.rgb.min() && churned_c.rgb.y > 20., "{:?} {:?}", churned, muddy);
        assert!(churned.rgb.x > churned.rgb.y && churned.rgb.y > churned.rgb.z, "{:?}", churned);
        assert!(muddy_c.rgb.y < churned_c.rgb.y);
        // Clear water churned is nearly white (a quarter or more back), not green-blue.
        let (white, _) = aerated_optics(0., 0., 1.);
        assert!(white.rgb.min() > 0.2 && white.rgb.max() - white.rgb.min() < 0.1, "{:?}", white);
    }

    #[test]
    fn test_forest_water_is_brown_and_dark() {
        let (clear, clear_c) = optics(0., 0.);
        let (forest, forest_c) = optics(0., HUMIC);
        // Its dissolved organic matter takes the blue most: the light it sends back is no
        // longer bluest, and less of it.
        assert!(forest.rgb.z < forest.rgb.y && forest.rgb.z < 0.5 * clear.rgb.z, "{:?} {:?}", forest, clear);
        // Through a metre of it the bed's blue is mostly gone, its red barely touched.
        assert!((-forest_c.rgb.z).exp() < 0.3 && (-forest_c.rgb.x).exp() > 0.5 * (-clear_c.rgb.x).exp());
    }

    #[test]
    fn test_an_uneven_lip_shares_its_water_out_and_keeps_it() {
        // 8.8 m³/s over a lip 16 m wide (critical depth 0.31 m), its crest uneven by 0.25 m:
        // the water's mean over the lip is the river's, but it runs in lobes, twice the mean
        // and more in the low places, with little or none on the high ones.
        let frame = Frame::new(0., 0., 6.371e6, 1.);
        let jet = crate::terrain::hydraulics::Jet::new(8.8, 16., 18.);
        let noise = crate::noise::PerlinNoise::shuffled(0xfa11);
        let crest = Crest::new(LIP_RELIEF, LIP_SCALE, &noise, 8., jet.critical_depth);
        let optics = FallOptics {
            frame, top: 0., jet, noise,
            lip: Vector3::zeros(), across: Vector3::new(1., 0., 0.), half: 8., absorption: WATER_ABSORPTION, scattering: 0., backscattering: 0., crest,
        };
        let n = 1600;
        let shares: Vec<f64> = (0..n).map(|i| optics.lip(8. * (2. * (i as f64 + 0.5) / n as f64 - 1.), 0.)).collect();
        let mean = shares.iter().sum::<f64>() / n as f64;
        assert!((mean - 1.).abs() < 0.01, "{}", mean);
        let most = shares.iter().cloned().fold(0., f64::max);
        let thin = shares.iter().filter(|&&s| s < 0.25).count() as f64 / n as f64;
        assert!(most > 2. && thin > 0.03 && thin < 0.5, "{} {}", most, thin);
        // A level lip is even.
        let flat = FallOptics { crest: Crest::flat(), ..optics.clone() };
        assert_eq!(flat.lip(3., 0.), 1.);
        // The thin water breaks up sooner.
        let (low, high) = (0..n).map(|i| 8. * (2. * (i as f64 + 0.5) / n as f64 - 1.)).fold((0., f64::MAX), |(lo, hi), y| {
            let b = optics.breakup_at(y, 0.);
            (f64::max(lo, b), f64::min(hi, b))
        });
        assert!(low == jet.breakup && high < 0.8 * jet.breakup, "{} {}", low, high);
    }

    #[test]
    fn test_a_falls_lobes_spread_and_merge_keeping_their_water() {
        // Its jet's turbulence spreads each lobe sideways as it falls (Castillo: half a metre
        // or so after ten metres at 20%), so the dry rock between them at the lip closes, and
        // the water across the fall is the same at every height.
        let frame = Frame::new(0., 0., 6.371e6, 1.);
        let jet = crate::terrain::hydraulics::Jet::new(8.8, 16., 18.).with_turbulence(0.2, 0.);
        let noise = crate::noise::PerlinNoise::shuffled(0xfa11);
        let crest = Crest::new(LIP_RELIEF, LIP_SCALE, &noise, 8., jet.critical_depth);
        let optics = FallOptics {
            frame, top: 0., jet, noise,
            lip: Vector3::zeros(), across: Vector3::new(1., 0., 0.), half: 8., absorption: WATER_ABSORPTION, scattering: 0., backscattering: 0., crest,
        };
        assert!(optics.lateral(10.) > 0.4 && optics.lateral(10.) < 1., "{}", optics.lateral(10.));
        let n = 4000;
        let across = |z: f64, f: &dyn Fn(f64) -> f64, reach: f64| (0..n).map(|i| f(reach * (2. * (i as f64 + 0.5) / n as f64 - 1.))).sum::<f64>() * 2. * reach / n as f64;
        let water = |z: f64| {
            let back = 8. / (8. + crate::terrain::rivers::SPREAD * z);
            across(z, &|y| back * optics.spread_lip(y, z), 8. + crate::terrain::rivers::SPREAD * z + 4. * optics.lateral(z))
        };
        let (top, foot) = (water(0.), water(10.));
        assert!((top - 16.).abs() < 0.3 && (foot - top).abs() < 0.03 * top, "{} {}", top, foot);
        let dry = |z: f64| across(z, &|y| if optics.spread_lip(y, z) < 0.15 { 1. } else { 0. }, 6.) / 12.;
        assert!(dry(0.) > 0.05 && dry(10.) < 0.5 * dry(0.), "{} {}", dry(0.), dry(10.));
    }

    #[test]
    fn test_a_broken_curtain_is_water_in_its_share() {
        let frame = Frame::new(0., 0., 6.371e6, 1.);
        let jet = crate::terrain::hydraulics::Jet::new(5., 20., 60.).with_turbulence(0.05, 0.);
        let optics = FallOptics {
            frame, top: 0., jet, noise: crate::noise::PerlinNoise::shuffled(3),
            lip: Vector3::zeros(), across: Vector3::new(1., 0., 0.), half: 10., absorption: WATER_ABSORPTION, scattering: 0., backscattering: 0., crest: Crest::flat(),
        };
        for z in [jet.breakup + 5., 55.] {
            let n = 4000;
            let wet: f64 = (0..n).map(|i| optics.cover(&Vector3::new(-2. + 4. * (i as f64) / n as f64, -z, 0.))).sum();
            let want = curtain(z, jet.breakup);
            assert!((wet / n as f64 - want).abs() < 0.15, "{} {} {}", z, wet, want);
        }
    }

    #[test]
    fn test_a_fall_carries_its_rivers_discharge_all_the_way_down() {
        // 3.3 m³/s over a lip 6 m wide, falling 18 m: at each height, the water across the
        // curtain times its speed, over a few patterns of its ropes, is the discharge.
        let frame = Frame::new(0., 0., 6.371e6, 1.);
        let jet = crate::terrain::hydraulics::Jet::new(3.3, 6., 18.).with_turbulence(0.03, 0.);
        for z in [0.5, 3., 9., 15.] {
            let (_, _, thickness, speed) = jet.at(jet.time_to(z));
            let half = 3. + crate::terrain::rivers::SPREAD * z;
            let (n, seeds) = (600, 20);
            let mut flux = 0.;
            for seed in 0..seeds {
                let o = FallOptics {
                    frame: frame.clone(), top: 0., jet, noise: crate::noise::PerlinNoise::shuffled(100 + seed),
                    lip: Vector3::zeros(), across: Vector3::x(), half: 3., absorption: WATER_ABSORPTION, scattering: 0., backscattering: 0., crest: Crest::flat(),
                };
                for k in 0..n {
                    let y = -half + 2. * half * (k as f64 + 0.5) / n as f64;
                    flux += thickness * o.share(&Vector3::new(y, -z, 0.), z) * speed * 2. * half / (n * seeds as usize) as f64;
                }
            }
            assert!((flux / 3.3 - 1.).abs() < 0.1, "{} {}", z, flux);
        }
    }

    #[test]
    fn test_a_fall_leaves_its_lip_whole_from_bank_to_bank() {
        // Under the lip there is water all the way across, to its very edges; its edges fray
        // only as it falls.
        let frame = Frame::new(0., 0., 6.371e6, 1.);
        let jet = crate::terrain::hydraulics::Jet::new(3.3, 6., 18.).with_turbulence(0.03, 0.);
        let o = FallOptics {
            frame, top: 0., jet, noise: crate::noise::PerlinNoise::shuffled(5),
            lip: Vector3::zeros(), across: Vector3::x(), half: 3., absorption: WATER_ABSORPTION, scattering: 0., backscattering: 0., crest: Crest::flat(),
        };
        for k in 0..=60 {
            let y = -2.99 + 5.98 * k as f64 / 60.;
            for z in [0.01, 0.1, 0.3] {
                let p = Vector3::new(y, -z, 0.);
                assert!(o.water(&p) && o.cover(&p) > 0.99, "{} {} {}", y, z, o.cover(&p));
            }
        }
        let frayed = (0..60).filter(|&k| !o.water(&Vector3::new(-3.1 + 0.1 * k as f64, -3. * jet.breakup, 0.))).count();
        assert!(frayed > 0);
    }

    #[test]
    fn test_strands_keep_the_water_and_part_it() {
        // Their factor's mean is one, so the discharge is kept; some of the curtain is between
        // strands and some in strands of twice the mean.
        let o = FallOptics {
            frame: Frame::new(0., 0., 6.371e6, 1.), top: 0., jet: crate::terrain::hydraulics::Jet::new(3.3, 6., 18.),
            noise: crate::noise::PerlinNoise::shuffled(7), lip: Vector3::zeros(), across: Vector3::x(), half: 3., absorption: WATER_ABSORPTION, scattering: 0., backscattering: 0., crest: Crest::flat(),
        };
        let s: Vec<f64> = (0..20000).map(|k| o.strands((k % 200) as f64 * 0.0137, (k / 200) as f64 * 0.173, 0.31)).collect();
        let mean = s.iter().sum::<f64>() / s.len() as f64;
        assert!((mean - 1.).abs() < 0.08, "{}", mean);
        assert!(s.iter().filter(|&&f| f < 0.5).count() > s.len() / 6);
        assert!(s.iter().filter(|&&f| f > 2.).count() > s.len() / 10);
    }

    #[test]
    fn test_a_curtain_is_whole_until_it_breaks_up() {
        assert_eq!(curtain(3., 8.), 1.);
        assert!(curtain(10., 8.) < 0.97 && curtain(10., 8.) > curtain(12., 8.));
        assert_eq!(curtain(1000., 8.), 0.9);
    }

    #[test]
    fn test_a_fall_is_glassy_at_its_lip_and_white_below() {
        // A fall 5 m wide at the scene's origin, its lip at height 0, on a planet of the Earth's
        // radius; points below the lip's middle.
        let frame = Frame::new(0., 0., 6.371e6, 1.);
        let jet = crate::terrain::hydraulics::Jet::new(5., 5., 30.);
        let optics = FallOptics {
            frame: frame.clone(), top: 0., jet, noise: crate::noise::PerlinNoise::shuffled(3),
            lip: Vector3::zeros(), across: Vector3::x(), half: 2.5, absorption: WATER_ABSORPTION, scattering: 0., backscattering: 0., crest: Crest::flat(),
        };
        let below = |z: f64| Vector3::new(0., -z, 0.);
        // At the lip: mostly passed straight through, a little reflected, barely diffused.
        let top = optics.light(&below(0.01), 1.);
        assert!(top.direct > 0.8 && top.back < 0.05, "{:?}", top);
        // Some metres down: white, sending back most of the light, little straight through.
        assert!(jet.breakup > 4., "{}", jet.breakup);
        // (In a strand: between them there is less water.)
        let thickest = (0..40).map(|k| Vector3::new(-1. + 0.05 * k as f64, -4., 0.))
            .max_by(|a, b| optics.strands(a.x, 4., 0.).total_cmp(&optics.strands(b.x, 4., 0.))).unwrap();
        let low = optics.light(&thickest, 1.);
        assert!(low.direct < 1e-3 && low.back > 0.6 && low.back + low.on + low.direct > 0.99, "{:?}", low);
        // Light diffused in it is barely tinted; what crosses it clear, a little cyan.
        assert!(low.tint[0] > 0.85 && low.tint[0] < low.tint[2]);
        // A more turbulent approach whitens it sooner.
        let rough = FallOptics { jet: jet.with_turbulence(0.25, 0.), ..optics.clone() };
        assert!(rough.light(&below(0.5), 1.).back > optics.light(&below(0.5), 1.).back);
        // A river's own water, with silt and a tea stain, is its own colour at the lip: it
        // sends some light back, lets less through, and tints what it sends, red over blue.
        let (absorption, scattering, backscattering) = FallOptics::of_water(20., HUMIC);
        let muddy = FallOptics { absorption, scattering, backscattering, ..optics.clone() };
        let (m, c) = (muddy.light(&below(0.01), 0.5), optics.light(&below(0.01), 0.5));
        assert!(m.back > 0.05 && m.back > 4. * c.back && m.direct < 0.5 * c.direct, "{:?} {:?}", m, c);
        assert!(m.tint[0] > m.tint[2] && m.clear[0] > m.clear[2], "{:?}", m);
        // A muddy river's glassy sheet, thick in its own silt, is the river's hue: what it
        // sends back in each channel, against the red, as the river's reflectance
        // (0.33 b_b / (a + b_b)) is, within a fifth.
        let (absorption, scattering, backscattering) = FallOptics::of_water(220., 0.);
        let sheet = FallOptics { absorption, scattering, backscattering, ..optics.clone() }.light(&below(0.3), 1.);
        let (river, _) = optics_of(220.);
        for k in 1..3 {
            let (a, b) = (sheet.back * sheet.tint[k] / (sheet.back * sheet.tint[0]), river[k] / river[0]);
            assert!((a / b - 1.).abs() < 0.2, "{} {} {:?}", k, a / b, sheet);
        }
    }

    fn optics_of(c: f64) -> ([f64; 3], [f64; 3]) {
        let (r, e) = optics(c, 0.);
        ([r.rgb.x, r.rgb.y, r.rgb.z], [e.rgb.x, e.rgb.y, e.rgb.z])
    }

    #[test]
    fn test_waves_stand_on_the_current() {
        // In deep water, waves stand still on a current U when their phase speed √(g/k) is U:
        // λ = 2π U² / g, 64 cm for 1 m/s.
        assert!((stationary_wavelength(1., 100.) - std::f64::consts::TAU / 9.81).abs() < 1e-6);
        // Over 29 cm, the same current: a little longer (kd is 2.8, so the bed barely slows
        // them), satisfying the dispersion relation, tanh(kd) = k U² / g.
        let l = stationary_wavelength(1., 0.29);
        let k = std::f64::consts::TAU / l;
        assert!(l > std::f64::consts::TAU / 9.81 && ((k * 0.29).tanh() - k / 9.81).abs() < 1e-6, "{}", l);
        // Nearer critical flow they lengthen without bound.
        assert!(stationary_wavelength(1.6, 0.29) > 3. * l);
    }

    #[test]
    fn test_a_river_is_as_rough_as_its_froude_number_makes_it() {
        let waves = RiverWaves::new(1);
        let mut node = Node::still();
        node.depth = 0.29;
        node.froude = 0.57;
        let n = 4000;
        let mss = (0..n).map(|i| {
            let (a, c) = waves.slopes(&node, [0.37 * i as f64, 0.11 * (i % 50) as f64], 0.);
            a * a + c * c
        }).sum::<f64>() / n as f64;
        let wanted = roughness(0.57) - RIPPLES;
        assert!((mss / wanted - 1.).abs() < 0.25, "{} vs {}", mss, wanted);
        // The crests lie across the flow: the slopes are steeper along it than across.
        let (along, across) = (0..n).map(|i| waves.slopes(&node, [0.37 * i as f64, 0.11 * (i % 50) as f64], 0.))
            .fold((0., 0.), |(x, y), (a, c)| (x + a * a, y + c * c));
        assert!(along > 2. * across, "{} {}", along, across);
        // Still water: none.
        assert_eq!(waves.slopes(&Node::still(), [3., 1.], 0.), (0., 0.));
    }

    #[test]
    fn test_foam_covers_its_share_and_fades_smoothly() {
        let noise = crate::noise::PerlinNoise::shuffled(5);
        // Close up, its lace drawn; from afar, its mean.
        for width in [0., 1.] {
            let mean = |cover: f64| (0..4000).map(|i| foam_at(&noise, (i % 63) as f64 * 0.71, (i / 63) as f64 * 0.23, cover, width).share).sum::<f64>() / 4000.;
            let mut last = 0.;
            for k in 1..=10 {
                let cover = k as f64 / 10.;
                let m = mean(cover);
                assert!((m - cover).abs() < 0.12, "{} {} {}", width, cover, m);
                // No step: a tenth more white, at most about a tenth more foam (and a bit).
                assert!(m - last < 0.2, "{} {} {} {}", width, cover, last, m);
                last = m;
            }
        }
        // Thick foam is bright; bubbles, darker and green-blue.
        let (thin, thick) = (Foam { share: 1., thick: 0. }.albedo(), Foam { share: 1., thick: 1. }.albedo());
        assert!(thick.rgb.x > 2. * thin.rgb.x && thin.rgb.z > thin.rgb.x);
    }

    #[test]
    fn test_waves_built_while_shading_leave_the_renders_threads_to_their_paths() {
        // A batch of paths shading river waves, built when first asked, with other batches
        // queued for the pool. Built on the render's threads, the build's thread would take up a
        // queued batch while it waited for its parallel work, over its own path's state, which
        // `path::Batch` catches.
        let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap();
        let mut node = Node::still();
        node.depth = 0.29;
        node.froude = 0.57;
        let waves = RiverWaves::new(7);
        pool.in_place_scope(|scope| {
            scope.spawn(|_| {
                let _tracing = crate::path::Batch::begin();
                let (a, c) = waves.slopes(&node, [0.37, 0.11], 0.);
                assert!(a.is_finite() && c.is_finite());
            });
            for _ in 0..400 {
                scope.spawn(|_| {
                    let _tracing = crate::path::Batch::begin();
                    std::thread::sleep(std::time::Duration::from_micros(200));
                });
            }
        });
    }

    #[test]
    fn test_whitewater_where_rapid_or_over_boulders() {
        // A deep lowland river: none. Rapid water: much. A shallow tumble over boulders, even
        // below critical: some.
        assert_eq!(whitewater(0.2, 50.), 0.);
        assert!(whitewater(2.5, 50.) > 0.8);
        let boulders = whitewater(0.7, 0.8);
        assert!(boulders > 0.5 && boulders <= 0.9, "{}", boulders);
        // A slow glide is nearly a mirror; a riffle near critical is rough.
        assert!(roughness(0.2) < 0.002 && roughness(0.9) > 0.015 && roughness(10.) == 0.25);
        let r: Vec<f64> = (0..60).map(|k| riffles(k as f64 / 60., 0.)).collect();
        assert!(r.iter().all(|&x| x > 0.3 && x < 1.7));
    }
}

