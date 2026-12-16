//! # River hydraulics: how much water, how deep, how fast
//!
//! The landscape's simulation routes water to find where rivers cut (`flow.rs`, `fluvial.rs`),
//! but it works in drainage area, not in water: it never says how much flows, how deep or how
//! fast. Those decide what a river looks like (glassy or white, a trickle over boulders or a
//! broad sheet), so this module computes them from what the simulation and the climate know,
//! with the relations hydrologists and river engineers use. It is step 1 of the water
//! workstream (plan.md section 24); the surfaces, whitewater and falls read it.
//!
//! ## Runoff: Budyko's curve
//!
//! Over years, rain on a catchment either evaporates (from the ground and through plants) or
//! runs off. Budyko observed that the split is set mostly by the aridity index φ = PET/P, the
//! potential evaporation (what the sun's energy could evaporate) over the rain: where φ is
//! small, evaporation is limited by energy and nearly all the rain it can't take runs off;
//! where φ is large, by water, and nearly all the rain evaporates. Fu's one-parameter form of
//! the curve (Fu 1981; as given by Zhang et al. 2004) is
//!
//! ```text
//! E/P = 1 + φ - (1 + φ^w)^(1/w)
//! ```
//!
//! which tends to E = PET as φ → 0 and to E = P as φ → ∞, never exceeding either. w ≈ 2.6 is the
//! value that best reproduces Budyko's own curve (as Zhang et al. give it; a default, not a fit
//! to catchments, which scatter about it); larger w (deep soils, forests) evaporates more. Runoff R = P - E
//! (`runoff`).
//!
//! ## Potential evaporation: Thornthwaite
//!
//! The climate model gives each place its annual mean temperature, its warmest and coldest
//! months and its rain (`climate::Local`), but not its radiation budget, so the potential
//! evaporation is Thornthwaite's (1948), which needs only monthly temperatures and day length:
//!
//! ```text
//! PET_m = 16 (L_m / 12) (N_m / 30) (10 T_m / I)^a   mm in month m, for T_m > 0 °C
//! I = Σ_m (T_m / 5)^1.514
//! a = 6.75·10⁻⁷ I³ - 7.71·10⁻⁵ I² + 1.792·10⁻² I + 0.49239
//! ```
//!
//! with T_m the month's mean temperature, L_m its mean day length in hours and N_m its days.
//! The months' temperatures are a cosine between the coldest and warmest (`monthly`), warmest
//! in July in the north and January in the south; day lengths are astronomical, from the
//! latitude and the sun's declination (`day_length`). Thornthwaite's formula is known to
//! underestimate in arid climates and is empirical above 26.5 °C, where he used a table; here
//! the power law is kept throughout (to check if hot deserts' rivers matter).
//!
//! ## Discharge
//!
//! A cell's mean discharge is the runoff over everything that drains through it:
//! Q = Σ R_j A_j over the cell and its donors (`discharge`), accumulated down the receiver
//! tree in order of drainage area (a donor always drains less area than its receiver). The
//! scene's `flow` multiplies it: 1 the mean annual flow, more for a flood, less for a dry
//! season.
//!
//! ## Depth and speed: Manning and Strickler
//!
//! In steady uniform flow the weight of the water down the slope balances the drag of the bed,
//! which Manning's formula expresses (Manning 1891; Chow 1959, ch. 5):
//!
//! ```text
//! V = R_h^(2/3) S^(1/2) / n        Q = V A_x
//! ```
//!
//! V the mean velocity (m/s), R_h = A_x / P_w the hydraulic radius (area over wetted
//! perimeter), S the slope and n Manning's roughness (s/m^(1/3)). For a rectangular channel of
//! width w and depth d, A_x = wd and P_w = w + 2d, and Q increases with d, so `normal_depth`
//! finds d by bisection. Wide channels have R_h ≈ d and d ≈ (Qn / (w √S))^(3/5).
//!
//! The roughness is the bed's grains: Strickler's n = d₅₀^(1/6) / 21.1, d₅₀ the median grain in
//! metres (`strickler`; Henderson's often-quoted 0.034 d^(1/6) with d in feet is d^(1/6) / 24.1
//! in metres, 15% smoother: the constant is worth checking against Strickler's paper). The grain size is what the river can just move when full: gravel-bed
//! rivers adjust so their bed is near the threshold of motion at bankfull flow, Shields's
//! number τ* = ρ g H S / ((ρ_s - ρ) g D) near a constant there (Parker et al. 2007), so
//! D = H S / (Δ τ*), Δ = 1.65 for quartz (`grain_size`). Parker (1978) put the bankfull
//! Shields number at about 1.2 times the critical; observed ratios run from 1 to 2, and Li et
//! al. (2015) find it rising with slope, so this is the rule's weakest constant. Grains are at
//! most boulders. Sand-bed rivers (dune-ripple reaches, the gentlest) aren't threshold
//! channels: their bed moves at most flows, so they are given sand rather than the rule's
//! (much coarser) grain.
//!
//! ## The channel's shape: a parabola
//!
//! A channel isn't a rectangle: at low flow the water gathers in its middle. Its cross-section
//! is taken as a parabola, its bankfull width B (the simulation's, c√A) and depth H, the bed
//! at height H (2x/B)² across it. Filled to depth d at the centre, the water is
//! T = B √(d/H) wide, its area A_x = (2/3) T d, its wetted perimeter about T + 8d²/(3T)
//! (`parabola_discharge`). In a wide parabola Q ∝ A_x R_h^(2/3) ∝ d^(13/6), so as the flow
//! rises at a place the depth grows as Q^0.46, the width as Q^0.23 and the speed as Q^0.31:
//! close to the exponents Leopold and Maddock measured at gauging stations (f = 0.40,
//! b = 0.26, m = 0.34), which a rectangle (width fixed, depth as Q^0.6) misses.
//!
//! The channel is full at its bankfull discharge, here `bankfull_ratio` times the mean flow,
//! and H is the depth at which the parabola carries it (with the grain size, and so the
//! roughness, found from H in turn: a few rounds settle both). The ratio is a model choice,
//! 10 by default: bankfull is roughly the flood of every year or two, which is several times to
//! tens of times the mean flow, more where snowmelt or storms make the floods, less where
//! groundwater evens the flow (a source for typical values is still to find).
//!
//! ## Near a control: gradually varied flow
//!
//! Where something sets the depth (a lake's level, a fall's lip, where the flow passes
//! through critical depth), the depth departs from normal for some way upstream, as the
//! gradually varied flow equation says: dy/dx = (S₀ - S_f) / (1 - Fr²), S_f the friction slope
//! at the local depth. On a mild channel (normal depth above critical), a fall's lip draws the
//! surface down (an M2 profile) to critical depth; a deeper control backs it up (M1).
//! `Channel::profile` integrates it by the direct step method.
//!
//! ## What the flow is like
//!
//! The Froude number Fr = V / √(g A_x / T) compares the flow's speed with that of waves on it.
//! Below 1 (subcritical, tranquil) waves travel upstream and the surface is smooth; above 1
//! (supercritical, rapid) nothing reaches upstream, the surface stands in waves, and where it
//! slows back below 1 it jumps. The friction velocity u* = √(g R_h S) scales the turbulence,
//! and the stream power per unit width ω = ρ g Q S / w its energy. And Montgomery and
//! Buffington (1997) sorted mountain channels into reach types that follow mostly from slope
//! (`ReachKind`): cascades, step-pools, plane beds, pool-riffles and dune-ripple sand beds, and
//! bedrock where there is no sediment to form any of them. The slope bounds are Buffington's
//! as Wohl and Merritt (2005) quote them (cascade above 0.065, step-pool 0.03 to 0.065,
//! plane-bed 0.015 to 0.03, pool-riffle below), with dune-ripple below 0.001; the 1997 paper's
//! Table 1 gives overlapping ranges (still to check), and they vary by region.
//!
//! ## References
//!
//! - M. I. Budyko, "Climate and Life", Academic Press, 1974.
//! - B. P. Fu, "On the calculation of the evaporation from land surface", Scientia
//!   Atmospherica Sinica 5(1), 1981 (in Chinese).
//! - L. Zhang, K. Hickel, W. R. Dawes, F. H. S. Chiew, A. W. Western, P. R. Briggs, "A rational
//!   function approach for estimating mean annual evapotranspiration", Water Resources
//!   Research 40, W02502, 2004, doi:10.1029/2003WR002710.
//! - C. W. Thornthwaite, "An approach toward a rational classification of climate",
//!   Geographical Review 38(1), 1948, doi:10.2307/210739.
//! - R. Manning, "On the flow of water in open channels and pipes", Transactions of the
//!   Institution of Civil Engineers of Ireland 20, 1891; V. T. Chow, "Open-Channel
//!   Hydraulics", McGraw-Hill, 1959.
//! - A. Strickler, "Beiträge zur Frage der Geschwindigkeitsformel und der Rauhigkeitszahlen
//!   für Ströme, Kanäle und geschlossene Leitungen", Mitteilungen des Eidgenössischen Amtes
//!   für Wasserwirtschaft 16, 1923.
//! - G. Parker, "Self-formed straight rivers with equilibrium banks and mobile bed. Part 2.
//!   The gravel river", J. Fluid Mechanics 89, 1978, doi:10.1017/S0022112078002499; C. Li,
//!   M. J. Czapiga, E. C. Eke, E. Viparelli, G. Parker, "Variable Shields number model for
//!   river bankfull geometry", J. Hydraulic Research 53(1), 2015,
//!   doi:10.1080/00221686.2014.939113.
//! - E. Wohl, D. M. Merritt, "Prediction of mountain stream morphology", Water Resources
//!   Research 41, W08419, 2005 (bibliographic details unverified).
//! - G. Parker, P. R. Wilcock, C. Paola, W. E. Dietrich, J. Pitlick, "Physical basis for
//!   quasi-universal relations describing bankfull hydraulic geometry of single-thread gravel
//!   bed rivers", JGR Earth Surface 112, F04005, 2007, doi:10.1029/2006JF000549.
//! - L. B. Leopold, T. Maddock, "The hydraulic geometry of stream channels and some
//!   physiographic implications", USGS Professional Paper 252, 1953, doi:10.3133/pp252.
//! - D. R. Montgomery, J. M. Buffington, "Channel-reach morphology in mountain drainage
//!   basins", GSA Bulletin 109(5), 1997,
//!   doi:10.1130/0016-7606(1997)109<0596:CRMIMD>2.3.CO;2.

use crate::terrain::channel::ChannelParams;
use crate::terrain::climate::{Climate, Local};
use crate::terrain::simulation::Terrain;
use std::f64::consts::{PI, TAU};

/// Gravity, m/s².
pub const G: f64 = 9.81;
/// Density of water, kg/m³.
pub const RHO: f64 = 1000.;
/// Submerged specific gravity of quartz grains, (ρ_s - ρ) / ρ.
const DELTA: f64 = 1.65;
/// Shields's number of the median grain at bankfull flow in gravel-bed rivers (Parker et al.
/// 2007 find a narrow range about this).
const BANKFULL_SHIELDS: f64 = 0.0489;
/// The finest and coarsest median grain, metres: sand, and boulders.
const SAND: f64 = 0.0005;
const BOULDERS: f64 = 2.;
/// Slopes gentler than this count as this steep (flats and lakes, where the routing's slope is
/// nothing or negative).
pub const MIN_SLOPE: f64 = 1e-5;
const SECONDS_PER_YEAR: f64 = 365.25 * 86400.;

/// Options: the scene's `"hydraulics"` on a landscape.
#[derive(Clone, Debug)]
pub struct HydraulicParams {
    /// The discharge shown, as a multiple of the mean annual flow.
    pub flow: f64,
    /// Bankfull discharge, as a multiple of the mean annual flow.
    pub bankfull_ratio: f64,
    /// Fu's parameter w in Budyko's curve.
    pub budyko_w: f64,
    /// Without a climate model: the rain (mm/yr), and the annual mean temperature and the
    /// seasons' half range (°C), everywhere.
    pub precipitation: f64,
    pub temperature: f64,
    pub season: f64,
}

impl Default for HydraulicParams {
    fn default() -> Self {
        HydraulicParams { flow: 1., bankfull_ratio: 10., budyko_w: 2.6, precipitation: 1000., temperature: 10., season: 8. }
    }
}

/// Montgomery and Buffington's reach types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReachKind {
    /// No sediment to make a bed of: the river runs on rock.
    Bedrock,
    /// Boulders tumbling in a steep, disorganised jumble, the water spilling over and round
    /// them in jets and falls.
    Cascade,
    /// Channel-spanning steps of boulders, each a small fall into a pool.
    StepPool,
    /// A featureless bed of cobbles: long glides and riffles.
    PlaneBed,
    /// Alternating deep pools and shallow riffles over gravel bars, the channel winding.
    PoolRiffle,
    /// Sand beds moulded into ripples and dunes: lowland rivers.
    DuneRipple,
}

impl ReachKind {
    /// The usual type of an alluvial reach of slope `s` (Montgomery and Buffington 1997, whose
    /// slope ranges overlap; here split where they meet).
    pub fn by_slope(s: f64) -> ReachKind {
        if s > 0.065 { ReachKind::Cascade }
        else if s > 0.03 { ReachKind::StepPool }
        else if s > 0.015 { ReachKind::PlaneBed }
        else if s > 0.001 { ReachKind::PoolRiffle }
        else { ReachKind::DuneRipple }
    }
}

/// The flow at a point of a river.
#[derive(Clone, Copy, Debug)]
pub struct Reach {
    /// m³/s.
    pub discharge: f64,
    /// The channel's width (bankfull), metres.
    pub width: f64,
    /// The water's width, metres.
    pub water_width: f64,
    /// The water's mean depth (its area over its width), metres: two thirds of its depth at
    /// the centre.
    pub depth: f64,
    /// The channel's depth at its centre when full, metres: deeper water spills over its banks.
    pub bankfull_depth: f64,
    /// Mean velocity, m/s.
    pub speed: f64,
    /// Bed slope.
    pub slope: f64,
    /// Median grain size of the bed, metres.
    pub grain: f64,
    /// Manning's n, s/m^(1/3).
    pub roughness: f64,
    /// Froude number.
    pub froude: f64,
    /// Friction velocity, m/s.
    pub shear_velocity: f64,
    /// Stream power per unit of bed area, W/m².
    pub stream_power: f64,
    pub kind: ReachKind,
}

/// A month's mean day length in hours at latitude `lat` (radians); `month` 0 is January. The
/// sun's declination by Cooper's formula at mid-month, the sunrise hour angle
/// cos ω = -tan φ tan δ, clamped for polar day and night.
pub fn day_length(lat: f64, month: usize) -> f64 {
    let day = 15.2 + 30.44 * month as f64;
    let declination = 23.44f64.to_radians() * (TAU * (284. + day) / 365.).sin();
    let c = (-lat.tan() * declination.tan()).clamp(-1., 1.);
    24. * c.acos() / PI
}

/// The twelve months' mean temperatures (°C) of climate `c` at latitude `lat`: a cosine about
/// the annual mean, warmest in July (north) or January (south).
pub fn monthly(c: &Local, lat: f64) -> [f64; 12] {
    let half = (c.summer - c.winter) / 2.;
    let peak = if lat >= 0. { 6. } else { 0. };
    std::array::from_fn(|m| c.mean + half * (TAU * (m as f64 - peak) / 12.).cos())
}

/// Thornthwaite's potential evapotranspiration, mm/yr.
pub fn thornthwaite(c: &Local, lat: f64) -> f64 {
    let t = monthly(c, lat);
    let heat: f64 = t.iter().map(|&tm| if tm > 0. { (tm / 5.).powf(1.514) } else { 0. }).sum();
    if heat <= 0. { return 0.; }
    let a = 6.75e-7 * heat.powi(3) - 7.71e-5 * heat.powi(2) + 1.792e-2 * heat + 0.49239;
    let days = 365.25 / 12.;
    (0..12).filter(|&m| t[m] > 0.)
        .map(|m| 16. * (day_length(lat, m) / 12.) * (days / 30.) * (10. * t[m] / heat).powf(a))
        .sum()
}

/// Mean evaporation (mm/yr) from rain `p` and potential evaporation `pet` (mm/yr) by Fu's form
/// of Budyko's curve with parameter `w`.
pub fn evaporation(p: f64, pet: f64, w: f64) -> f64 {
    if p <= 0. || pet <= 0. { return 0.; }
    let phi = pet / p;
    (p * (1. + phi - (1. + phi.powf(w)).powf(1. / w))).clamp(0., p.min(pet))
}

/// Mean runoff, mm/yr: the rain that doesn't evaporate.
pub fn runoff(c: &Local, lat: f64, w: f64) -> f64 {
    (c.precipitation - evaporation(c.precipitation, thornthwaite(c, lat), w)).max(0.)
}

/// Strickler's Manning roughness for median grain `d50` metres.
pub fn strickler(d50: f64) -> f64 { d50.powf(1. / 6.) / 21.1 }

/// The discharge (m³/s) of uniform flow `depth` deep in a rectangular channel.
pub fn manning_discharge(depth: f64, width: f64, slope: f64, n: f64) -> f64 {
    let area = width * depth;
    let radius = area / (width + 2. * depth);
    area * radius.powf(2. / 3.) * slope.sqrt() / n
}

/// The normal depth (m) of discharge `q` in a rectangular channel `width` wide.
pub fn normal_depth(q: f64, width: f64, slope: f64, n: f64) -> f64 {
    if q <= 0. { return 0.; }
    let (mut lo, mut hi) = (1e-6f64.ln(), 1e4f64.ln());
    for _ in 0..80 {
        let mid = 0.5 * (lo + hi);
        if manning_discharge(mid.exp(), width, slope, n) < q { lo = mid } else { hi = mid }
    }
    (0.5 * (lo + hi)).exp()
}

/// The bed's median grain (m) of a threshold channel `bankfull_depth` deep on `slope`.
pub fn grain_size(bankfull_depth: f64, slope: f64) -> f64 {
    (bankfull_depth * slope / (DELTA * BANKFULL_SHIELDS)).clamp(SAND, BOULDERS)
}

/// Area, top width and wetted perimeter of water `d` deep at the centre of a parabolic channel
/// `width` wide and `bankfull` deep.
fn parabola(d: f64, width: f64, bankfull: f64) -> (f64, f64, f64) {
    let top = width * (d / bankfull).sqrt();
    (2. / 3. * top * d, top, top + 8. * d * d / (3. * top.max(1e-12)))
}

/// The discharge (m³/s) of uniform flow `d` deep at the centre of a parabolic channel.
pub fn parabola_discharge(d: f64, width: f64, bankfull: f64, slope: f64, n: f64) -> f64 {
    let (area, _, perimeter) = parabola(d, width, bankfull);
    area * (area / perimeter).powf(2. / 3.) * slope.sqrt() / n
}

/// The depth at the centre (m) of discharge `q` in a parabolic channel.
pub fn parabola_depth(q: f64, width: f64, bankfull: f64, slope: f64, n: f64) -> f64 {
    if q <= 0. { return 0.; }
    let (mut lo, mut hi) = (1e-6f64.ln(), 1e4f64.ln());
    for _ in 0..80 {
        let mid = 0.5 * (lo + hi);
        if parabola_discharge(mid.exp(), width, bankfull, slope, n) < q { lo = mid } else { hi = mid }
    }
    (0.5 * (lo + hi)).exp()
}

/// The depth (m) of a parabolic channel `width` wide that carries `q` when full.
pub fn full_depth(q: f64, width: f64, slope: f64, n: f64) -> f64 {
    let (mut lo, mut hi) = (1e-6f64.ln(), 1e4f64.ln());
    for _ in 0..80 {
        let mid = 0.5 * (lo + hi);
        let h = mid.exp();
        if parabola_discharge(h, width, h, slope, n) < q { lo = mid } else { hi = mid }
    }
    (0.5 * (lo + hi)).exp()
}

/// A prismatic channel's cross-section: a parabola `width` wide and `bankfull` deep at the
/// centre when full, of Manning's roughness `n`, on `slope`.
#[derive(Clone, Copy, Debug)]
pub struct Channel {
    pub width: f64,
    pub bankfull: f64,
    pub slope: f64,
    pub n: f64,
}

impl Channel {
    /// Area, top width and wetted perimeter at depth `d` (at the centre).
    pub fn section(&self, d: f64) -> (f64, f64, f64) { parabola(d, self.width, self.bankfull) }

    /// The friction slope of discharge `q` at depth `d`: Manning's equation solved for S.
    pub fn friction_slope(&self, q: f64, d: f64) -> f64 {
        let (a, _, p) = self.section(d);
        (q * self.n / (a * (a / p).powf(2. / 3.))).powi(2)
    }

    /// The Froude number squared of discharge `q` at depth `d`: Q² T / (g A³).
    pub fn froude2(&self, q: f64, d: f64) -> f64 {
        let (a, t, _) = self.section(d);
        q * q * t / (G * a.powi(3))
    }

    /// The specific energy of discharge `q` at depth `d`: d + V² / 2g.
    pub fn energy(&self, q: f64, d: f64) -> f64 {
        let (a, _, _) = self.section(d);
        d + (q / a).powi(2) / (2. * G)
    }

    /// The normal depth of discharge `q`.
    pub fn normal(&self, q: f64) -> f64 { parabola_depth(q, self.width, self.bankfull, self.slope, self.n) }

    /// The critical depth of discharge `q`, where the Froude number is 1 (and the specific
    /// energy least).
    pub fn critical(&self, q: f64) -> f64 {
        let (mut lo, mut hi) = (1e-6f64.ln(), 1e4f64.ln());
        for _ in 0..80 {
            let mid = 0.5 * (lo + hi);
            if self.froude2(q, mid.exp()) > 1. { lo = mid } else { hi = mid }
        }
        (0.5 * (lo + hi)).exp()
    }

    /// The water surface profile upstream of a control where the depth is `control`: depths
    /// at distances upstream, by the direct step method (Chow 1959, ch. 10), from the control
    /// until within 1% of the normal depth or `length` metres. Each step changes the depth by
    /// a fixed fraction of the way to normal and finds the distance that takes from the
    /// energy equation, Δx = ΔE / (S₀ - S̄_f). For subcritical flow only (a mild channel, the
    /// normal depth above critical): an M1 profile backing up behind a control deeper than
    /// normal, or M2 drawing down towards a lower one, such as the critical depth at a fall's
    /// lip. Empty otherwise.
    pub fn profile(&self, q: f64, control: f64, length: f64) -> Vec<(f64, f64)> {
        let (yn, yc) = (self.normal(q), self.critical(q));
        if yn <= yc || control < yc * 0.999 { return vec![]; }
        let steps = 400;
        let mut out = vec![(0., control)];
        let (mut x, mut y) = (0., control);
        for k in 1..=steps {
            // Geometric steps towards normal, finer where the profile is steepest (near the
            // control).
            let next = yn + (control - yn) * (1. - k as f64 / steps as f64).powi(3);
            let sf = 0.5 * (self.friction_slope(q, y) + self.friction_slope(q, next));
            // Δx along the flow is negative going upstream: count it as distance upstream.
            let dx = -(self.energy(q, next) - self.energy(q, y)) / (self.slope - sf);
            if !dx.is_finite() || dx < 0. { break; }
            x += dx;
            y = next;
            out.push((x, y));
            if x > length || ((y - yn) / yn).abs() < 0.01 { break; }
        }
        out
    }
}

/// A waterfall's jet: water leaving a lip and falling freely.
///
/// At a free overfall the flow passes through critical depth a few depths back from the lip,
/// y_c = (q² / g)^(1/3) for discharge q per unit width, and leaves the lip at the brink depth,
/// about 0.715 y_c (Rouse 1936, as Rajaratnam and Muralidhar give it), at the speed continuity
/// gives, V₀ = q / y_b. From there it is ballistic: x = V₀ t, z = g t² / 2 (drag is small until
/// it breaks up), thinning as it speeds up, its thickness q / |V| by continuity.
///
/// Turbulence roughens it and takes air into it. The approach flow's turbulence at the lip,
/// Tu = u' / V₀, is its fluctuating velocity, about 1.2 times its shear velocity √(g d S)
/// (depth-averaged, after Nezu and Nakagawa), over the speed the jet leaves at
/// (`approach_turbulence`). The disturbance of its surfaces grows into it as it falls,
/// δ ≈ 0.38 Tu s over a path s (Ervine and Falvey 1987's spread of a turbulent jet), while
/// the jet thins: the aerated share of its thickness is δ over its half thickness, whole once
/// they meet (`Jet::aerated`). A little further on there is no core left, only drops and
/// spray: the break-up length, Castillo's for rectangular jets, L_b = B F² 1.05 / (1.14 Tu
/// F²)^0.82, B the brink depth and F its Froude number (Castillo et al. 2015). A fall taller
/// than that arrives as a column of spray, its drops slowed to their terminal speed (about
/// 9 m/s for raindrop-sized drops) rather than at √(2gH).
#[derive(Clone, Copy, Debug)]
pub struct Jet {
    /// Discharge per unit width, m²/s.
    pub q: f64,
    /// Width at the lip, metres.
    pub width: f64,
    /// Height of the fall, metres.
    pub height: f64,
    pub critical_depth: f64,
    pub brink_depth: f64,
    /// Speed at the lip, m/s.
    pub speed: f64,
    /// How far it falls before breaking up, metres.
    pub breakup: f64,
    /// The turbulence it leaves the lip with, u' / V₀ (`approach_turbulence`).
    pub turbulence: f64,
    /// How much of its thickness is aerated as it leaves the lip: whitewater above it.
    pub aerated: f64,
}

/// A jet's turbulence at the lip when nothing is known of its approach (Ervine and Falvey's
/// range for spillways and rivers, 0.01 to 0.08 and more).
pub const TURBULENCE: f64 = 0.05;

/// The turbulence intensity at a lip, u' / V₀, of a flow `depth` m deep on `slope` arriving at
/// a lip it leaves at `speed` m/s: its fluctuating velocity about 1.2 times its shear velocity
/// √(g d S) (Nezu and Nakagawa's profile, averaged over the depth), within the range natural
/// approach flows have: from 3%, a smooth weir's (Ervine and Falvey's 3 to 8% for jets off
/// smooth and rough lips: a river's bed and banks stir even water spilling from a pool), to 0.3.
pub fn approach_turbulence(depth: f64, slope: f64, speed: f64) -> f64 {
    (1.2 * (G * depth.max(0.) * slope.max(0.)).sqrt() / speed.max(1e-3)).clamp(0.03, 0.3)
}

/// The turbulence intensity at a lip, u' / V₀, that the lip's own roughness stirs in water
/// `brink_depth` m deep leaving it: the brink's shear velocity over its speed by Keulegan's law
/// for rough beds, κ / ln(12.2 h / k_s), for an equivalent roughness `roughness` m, times
/// Nezu and Nakagawa's 1.2. A rock lip as uneven as the water over it is deep stirs it through
/// its depth whatever the pool above (macro-roughness): water spilling from a still pool
/// over such a lip leaves it white, not glassy as from a smooth weir. Within
/// `approach_turbulence`'s range.
pub fn lip_turbulence(brink_depth: f64, roughness: f64) -> f64 {
    let ln = (12.2 * brink_depth.max(1e-3) / roughness.max(1e-3)).ln().max(1.);
    (1.2 * 0.41 / ln).clamp(0.03, 0.3)
}

/// Air bubbles' and drops' mean radius in aerated water, metres (a millimetre or two: Chanson's
/// bubble chords in aerated chutes and plunging jets).
pub const BUBBLE: f64 = 0.0015;
/// The mean air concentration of an aerated layer (about half, as in self-aerated chute
/// flows).
pub const AIR: f64 = 0.5;

/// The scattering optical depth through `thickness` metres of water aerated to `air` (its
/// volume fraction of air) in bubbles of radius `radius`: each bubble's cross section is twice
/// its geometric one (extinction efficiency 2 for particles much larger than the wavelength),
/// so σ = 2 π r² n = 1.5 air / r.
pub fn bubbles_optical_depth(thickness: f64, air: f64, radius: f64) -> f64 { 1.5 * air * thickness / radius }

/// How deep a jet's surface disturbance grows before it takes in air, metres: ripples smaller
/// than this are held by surface tension (a model choice, of a centimetre or two).
pub const AERATION_ONSET: f64 = 0.015;
/// Brink depth over critical depth at a free overfall (Rouse).
pub const BRINK: f64 = 0.715;
/// Terminal speed of falling drops, m/s.
pub const TERMINAL: f64 = 9.;

impl Jet {
    pub fn new(discharge: f64, width: f64, height: f64) -> Jet {
        let width = width.max(0.1);
        let q = discharge.max(1e-6) / width;
        let critical_depth = (q * q / G).cbrt();
        let brink_depth = BRINK * critical_depth;
        let speed = q / brink_depth;
        Jet { q, width, height, critical_depth, brink_depth, speed, breakup: height, turbulence: 0., aerated: 0. }.with_turbulence(TURBULENCE, 0.)
    }

    /// The jet leaving with turbulence `tu` (u' / V₀) and `aerated` of its thickness already
    /// aerated: its break-up length by Castillo's relation for rectangular jets.
    pub fn with_turbulence(self, tu: f64, aerated: f64) -> Jet {
        let froude2 = self.speed * self.speed / (G * self.brink_depth);
        let breakup = self.brink_depth * froude2 * 1.05 / (1.14 * tu * froude2).powf(0.82);
        Jet { breakup: breakup.min(self.height), turbulence: tu, aerated: aerated.clamp(0., 1.), ..self }
    }

    /// How much of the jet's thickness is aerated `z` metres below the lip, for turbulence `tu`
    /// there (the fall's own, or more or less in a streak of it): the surfaces' disturbance,
    /// 0.38 tu over the path fallen, over the half thickness, from what was aerated at the lip;
    /// its first `AERATION_ONSET` only ripples the surface without taking in air, so a smooth
    /// lip's jet falls glassy for a metre or two (as photographs of falls show: a translucent
    /// band under the lip, then white; from the first millimetre it was white at the lip).
    pub fn aerated(&self, z: f64, tu: f64) -> f64 {
        let t = self.time_to(z);
        let (x, z, thickness, _) = self.at(t);
        let disturbed = (0.38 * tu * x.hypot(z) - AERATION_ONSET).max(0.);
        (self.aerated + disturbed / (0.5 * thickness).max(1e-6)).min(1.)
    }

    /// Where the jet's centre is `t` seconds after the lip: how far out and how far down
    /// (metres), its thickness (metres) and speed (m/s).
    pub fn at(&self, t: f64) -> (f64, f64, f64, f64) {
        let vz = G * t;
        let speed = self.speed.hypot(vz);
        (self.speed * t, 0.5 * G * t * t, self.q / speed, speed)
    }

    /// The time to fall `z` metres.
    pub fn time_to(&self, z: f64) -> f64 { (2. * z.max(0.) / G).sqrt() }

    /// The speed it meets the pool at, m/s: ballistic while whole; once broken up, its drops
    /// slow towards their terminal speed (about 9 m/s), so no faster than that or than it
    /// was when it broke.
    pub fn impact_speed(&self) -> f64 {
        let at = |z: f64| self.speed.hypot((2. * G * z).sqrt());
        if self.height <= self.breakup { at(self.height) } else { at(self.height).min(at(self.breakup).max(DROP_TERMINAL)) }
    }

    /// How white a pool `depth` metres deep is with the air the jet plunging into it carries
    /// down, `ahead` metres downstream of where it lands and `across` to its side, 0 to 1.
    ///
    /// A plunging jet entrains air once it meets the water faster than about 1 m/s, the more
    /// the faster (Ervine et al. 1980; whitewater by 4 m/s). Its bubbles go down with it only
    /// so far: about Dp = 2.6 (V d)^0.7 metres (McKeogh and Ervine 1981, measured under round
    /// jets; here d the sheet's thickness, so V d its discharge per width), where the jet,
    /// slowed and turned by their buoyancy, lets them go. In a pool deeper than that they
    /// rise in a boil about the landing, as far out as they went down, the pool's outflow
    /// (q / depth) carrying them on while they rise (Dp / their rise speed). Where they reach
    /// the floor the jet turns along it instead, carrying them downstream as a plane jet
    /// whose centre slows as √(thickness / distance), u ≈ 2.4 V √(b / x), while they rise
    /// through the depth (T = depth / rise speed): integrating dx/dt = 2.4 V √b x^-1/2,
    /// x = (3.6 V √b T)^(2/3), tens of metres below a tall fall. (So carried in every pool, a
    /// small fall's white ran thirty metres down a pool four deep its bubbles never reached
    /// the floor of.) Upstream and to the sides they surface within about the depth they
    /// went to, the plume spreading as it goes. Each size of bubble's white is whole within
    /// half its reach and fades out to it; the bubbles are of a spread of sizes
    /// (`PLUNGE_BUBBLES`), the finer rising slower and carried further, so the white thins
    /// out downstream over a tail (with the millimetre bubbles alone, all of it ended at
    /// once, a line across the river).
    pub fn plunge(&self, depth: f64, ahead: f64, across: f64) -> f64 {
        let v = self.impact_speed();
        let strength = crate::math::smoothstep(ENTRAINMENT_ONSET, 4., v);
        if strength <= 0. { return 0.; }
        let depth = depth.max(0.1);
        let b = self.q / v;
        let reached = self.penetration().min(depth);
        // How far the jet's floor current carries them: none in a pool deeper than they go.
        let floor = crate::math::smoothstep(0.6, 1.2, self.penetration() / depth);
        PLUNGE_BUBBLES.iter().map(|&(rise, share)| {
            let drift = self.q / depth * reached / rise;
            let wall = (3.6 * v * b.sqrt() * depth / rise).powf(2. / 3.);
            let carried = drift + floor * (wall - drift).max(0.);
            let along = if ahead > 0. { ahead / (reached + carried) } else { -ahead / reached };
            let side = across / (0.5 * self.width + reached + 0.25 * carried);
            let r = along.hypot(side);
            share * (1. - crate::math::smoothstep(0.5, 1., r))
        }).sum::<f64>() * strength
    }

    /// What the jet leaves the pool `depth` metres deep carrying downstream, `ahead` metres
    /// below where it lands, the water leaving at `outflow` m/s: the share of the surface that
    /// is foam its bubbles left as they surfaced (`plunge`), and how churned the water still is
    /// by its turbulence, each 0 to 1 (`strength` as `plunge` takes it).
    ///
    /// The jet's energy goes into turbulence in the pool, eddies the size of the depth that
    /// well up at the surface as boils and decay as the water flows on: downstream of a
    /// hydraulic jump its intensity falls back to the river's own over some twenty to thirty
    /// depths (as Wu and Rajaratnam 1996 measured below jumps; unverified here), so here an
    /// e-folding of `TURBULENCE_DECAY` depths. The foam floats on with the surface water,
    /// fading with `RIVER_FOAM_LIFE` (an e-folding time) from where the bubbles rose. Upstream
    /// of the landing, within the depth, as `plunge`.
    pub fn churn(&self, depth: f64, ahead: f64, outflow: f64) -> (f64, f64) {
        let strength = crate::math::smoothstep(ENTRAINMENT_ONSET, 4., self.impact_speed());
        if strength <= 0. { return (0., 0.); }
        let depth = depth.max(0.1);
        if ahead < 0. {
            let near = 1. - crate::math::smoothstep(0.5 * depth, depth, -ahead);
            return (strength * near, strength * near);
        }
        let turbulence = (-ahead / (TURBULENCE_DECAY * depth)).exp();
        let risen = (ahead - self.penetration().min(depth)).max(0.);
        let foam = (-risen / (outflow.max(0.2) * RIVER_FOAM_LIFE)).exp();
        (strength * foam, strength * turbulence)
    }

    /// How deep its bubbles go under the pool's surface, metres, in water deep enough:
    /// McKeogh and Ervine's 2.6 (V d)^0.7, V d the discharge per width.
    pub fn penetration(&self) -> f64 {
        2.6 * self.q.max(0.).powf(0.7)
    }
}

/// Raindrop-sized drops' terminal speed in air, m/s.
pub const DROP_TERMINAL: f64 = 9.;
/// The speed a plunging jet entrains air from, m/s (Ervine et al. 1980: about 1).
pub const ENTRAINMENT_ONSET: f64 = 1.;
/// The speed bubbles a millimetre or more across rise through water, m/s.
pub const BUBBLE_RISE: f64 = 0.25;
/// The bubbles a plunging jet carries down: their rise speeds, m/s, and the share of the
/// white each makes. Bubbles from about a millimetre across up rise at about 0.25 m/s
/// whatever their size; smaller ones, rounder and slower, down to about 0.1 m/s at half a
/// millimetre (Clift, Grace and Weber 1978). Plunging jets' bubbles are mostly a few
/// millimetres across, with a tail of finer ones (Chanson 1997); the shares are a model
/// choice.
/// How far a plunge pool's turbulence carries downstream before falling by e, in depths of the
/// pool (`Jet::churn`).
pub const TURBULENCE_DECAY: f64 = 8.;
/// How long the foam a fall leaves on its river lasts, its e-folding time, seconds (a model
/// choice: river foam, held by suspended sediment and dissolved organic matter, outlasts the
/// sea's whitecaps, `ocean`'s few seconds).
pub const RIVER_FOAM_LIFE: f64 = 10.;
const PLUNGE_BUBBLES: [(f64, f64); 3] = [(BUBBLE_RISE, 0.6), (0.17, 0.25), (0.1, 0.15)];

/// The flow of mean discharge `mean` (m³/s), at `p`'s multiple of it, down a parabolic channel
/// `width` wide on `slope`, its bed of sediment or (`bedrock`) bare rock.
pub fn reach(mean: f64, width: f64, slope: f64, bedrock: bool, p: &HydraulicParams) -> Reach {
    let slope = slope.max(MIN_SLOPE);
    let width = width.max(1e-3);
    let kind = if bedrock { ReachKind::Bedrock } else { ReachKind::by_slope(slope) };
    // The bankfull depth and the bed's grains, each depending on the other.
    let bankfull_flow = (p.bankfull_ratio * mean).max(1e-9);
    let mut bankfull_depth = width / 12.;
    let mut grain = SAND;
    for _ in 0..4 {
        grain = if kind == ReachKind::DuneRipple { SAND } else { grain_size(bankfull_depth, slope) };
        bankfull_depth = full_depth(bankfull_flow, width, slope, strickler(grain)).max(1e-3);
    }
    let roughness = strickler(grain);
    let discharge = p.flow * mean;
    let centre = parabola_depth(discharge, width, bankfull_depth, slope, roughness);
    let (area, water_width, perimeter) = parabola(centre, width, bankfull_depth);
    let depth = if water_width > 0. { area / water_width } else { 0. };
    let speed = if area > 0. { discharge / area } else { 0. };
    Reach {
        discharge, width, water_width, depth, bankfull_depth, speed, slope, grain, roughness,
        froude: if depth > 0. { speed / (G * depth).sqrt() } else { 0. },
        shear_velocity: (G * area / perimeter.max(1e-12) * slope).sqrt(),
        stream_power: RHO * G * discharge * slope / water_width.max(1e-3),
        kind,
    }
}

/// The bankfull width (m) of a single-thread gravel-bed river carrying `bankfull` m³/s over
/// a bed of median grain `grain` (m), by Parker et al.'s quasi-universal relation (2007):
/// B̃ = 4.63 Q̂^0.0667, B̃ = g^(1/5) B / Q^(2/5), Q̂ = Q / (√(g D) D²). Fitted to gravel beds
/// (D from about 2 mm up), so finer beds are taken as 2 mm. (Coefficients checked in Zolezzi et
/// al. 2009 and secondary sources; the paper itself unread.)
pub fn parker_width(bankfull: f64, grain: f64) -> f64 {
    let d = grain.max(0.002);
    let q = bankfull.max(1e-9);
    let q_hat = q / ((G * d).sqrt() * d * d);
    4.63 * q_hat.powf(0.0667) * q.powf(0.4) / G.powf(0.2)
}

/// A river's reach as it shapes its own channel: its bankfull width by Parker et al.'s relation
/// (`parker_width`) for its bankfull flow and the grain its bed then has (each depending on
/// the other, so iterated), and the rest as `reach` has it for that width.
pub fn alluvial(mean: f64, slope: f64, bedrock: bool, p: &HydraulicParams) -> Reach {
    let bankfull = p.bankfull_ratio * mean;
    let mut width = parker_width(bankfull, 0.02);
    let mut r = reach(mean, width, slope, bedrock, p);
    for _ in 0..4 {
        width = parker_width(bankfull, r.grain);
        r = reach(mean, width, slope, bedrock, p);
    }
    r
}

/// A landscape's rivers: runoff and the flow at every cell.
pub struct Hydraulics {
    /// Mean runoff from each cell, mm/yr.
    pub runoff: Vec<f64>,
    /// The flow through each cell, at the scene's `flow`.
    pub reaches: Vec<Reach>,
    /// Mean discharge through each cell, m³/s.
    pub mean: Vec<f64>,
}

/// Mean discharge (m³/s) through each cell, from each cell's runoff (mm/yr), accumulated down
/// `receiver` (cells draining to themselves are outlets) in order of `drainage` area.
pub fn discharge(area: &[f64], runoff: &[f64], receiver: &[usize], drainage: &[f64]) -> Vec<f64> {
    let mut q: Vec<f64> = (0..area.len()).map(|i| runoff[i] * 1e-3 / SECONDS_PER_YEAR * area[i]).collect();
    let mut order: Vec<usize> = (0..area.len()).collect();
    order.sort_by(|&a, &b| drainage[a].total_cmp(&drainage[b]));
    for i in order {
        let r = receiver[i];
        if r != i { q[r] += q[i]; }
    }
    q
}

/// The flow through cell `i` of `t` for a mean discharge `q`, m³/s, down the slope to its
/// receiver.
fn reach_at(t: &Terrain, i: usize, q: f64, p: &HydraulicParams) -> Reach {
    let d = &t.domain;
    let r = t.receiver[i];
    let slope = if r == i { MIN_SLOPE } else {
        let dist = d.links(i).iter().find(|l| l.to == r).map_or_else(
            || d.dirs[i].angle(&d.dirs[r]) * d.radius, |l| l.dist);
        (t.bed[i] - t.bed[r]) / dist.max(1e-9)
    };
    alluvial(q, slope, t.sediment[i] < BARE, p)
}

/// Sediment thinner than this (metres) leaves the bed bare rock.
const BARE: f64 = 0.1;

impl Hydraulics {
    /// The rivers of `t`, its rain from `climate` if given (else `p`'s).
    pub fn new(t: &Terrain, climate: Option<&Climate>, p: &HydraulicParams) -> Hydraulics {
        let d = &t.domain;
        let n = d.len();
        let fixed = Local { mean: p.temperature, summer: p.temperature + p.season, winter: p.temperature - p.season, precipitation: p.precipitation };
        let runoff: Vec<f64> = (0..n).map(|i| {
            if t.sea[i] && t.bed[i] < 0. { return 0.; }
            let local = climate.map_or(fixed, |c| c.local(&d.dirs[i], t.bed[i]));
            runoff(&local, t.latitude[i], p.budyko_w)
        }).collect();
        let q = discharge(&d.area, &runoff, &t.receiver, &t.drainage);
        let reaches = (0..n).map(|i| reach_at(t, i, q[i], p)).collect();
        Hydraulics { runoff, reaches, mean: q }
    }

    /// With the water a nested patch takes in across its edge (`Terrain::inflow`): each entry's
    /// discharge, m³/s, the coarser simulation's at the cell it comes from, added from the
    /// cell it enters by down to where the patch's water leaves it.
    pub fn with_inflow(mut self, t: &Terrain, inflow: &[(usize, f64)], p: &HydraulicParams) -> Hydraulics {
        let n = t.domain.len();
        let mut touched = std::collections::BTreeSet::new();
        for &(cell, q) in inflow {
            let mut i = cell;
            for _ in 0..n {
                self.mean[i] += q;
                touched.insert(i);
                let r = t.receiver[i];
                if r == i { break; }
                i = r;
            }
        }
        for i in touched { self.reaches[i] = reach_at(t, i, self.mean[i], p); }
        self
    }

    /// As `new`, with the terrain's own climate model if it has one.
    pub fn of(t: &Terrain, p: &HydraulicParams) -> Hydraulics {
        let climate = t.params.climate.as_ref().map(|c| crate::terrain::climate::climate(c, &t.planet));
        Hydraulics::new(t, climate.as_deref(), p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temperate() -> Local { Local { mean: 10., summer: 18., winter: 2., precipitation: 800. } }

    #[test]
    fn test_manning_wide_channel() {
        // In a channel a thousand times wider than deep, R_h ≈ d and d = (Qn / (w√S))^(3/5).
        let (q, w, s, n) = (500., 1000., 1e-4, 0.03);
        let d = normal_depth(q, w, s, n);
        let wide = (q * n / (w * s.sqrt())).powf(0.6);
        assert!((d - wide).abs() / wide < 0.01, "{} vs {}", d, wide);
        // Exact in its own terms: the depth found carries the discharge.
        for &(q, w) in &[(0.01, 0.5), (3., 4.), (5000., 300.)] {
            let d = normal_depth(q, w, 0.01, 0.04);
            assert!((manning_discharge(d, w, 0.01, 0.04) - q).abs() / q < 1e-9);
        }
        assert_eq!(normal_depth(0., 10., 0.01, 0.03), 0.);
    }

    #[test]
    fn test_budyko_limits() {
        // Energy-limited: evaporation reaches the potential; water-limited: the rain.
        assert!((evaporation(10000., 500., 2.6) - 500.).abs() < 5.);
        assert!((evaporation(100., 5000., 2.6) - 100.).abs() < 1.);
        for &(p, pet) in &[(800., 600.), (300., 1200.), (2000., 400.)] {
            let e = evaporation(p, pet, 2.6);
            assert!(e > 0. && e <= p.min(pet), "{} {} {}", p, pet, e);
            // Larger w evaporates more.
            assert!(evaporation(p, pet, 3.5) > e);
        }
        assert_eq!(evaporation(0., 500., 2.6), 0.);
    }

    #[test]
    fn test_thornthwaite() {
        // A temperate mid-latitude climate evaporates a few hundred millimetres a year; a
        // frozen one nothing; a warm one more, as does a longer summer day.
        let pet = thornthwaite(&temperate(), 45f64.to_radians());
        assert!(pet > 500. && pet < 800., "{}", pet);
        let frozen = Local { mean: -20., summer: -5., winter: -35., precipitation: 200. };
        assert_eq!(thornthwaite(&frozen, 70f64.to_radians()), 0.);
        let warm = Local { mean: 22., summer: 26., winter: 18., ..temperate() };
        assert!(thornthwaite(&warm, 20f64.to_radians()) > 1.5 * pet);
        // The hemispheres mirror each other.
        let south = thornthwaite(&temperate(), -45f64.to_radians());
        assert!((south - pet).abs() / pet < 0.02, "{} vs {}", south, pet);
    }

    #[test]
    fn test_day_length() {
        assert!((day_length(0., 2) - 12.).abs() < 0.1);
        assert!(day_length(50f64.to_radians(), 5) > 16.);
        assert!(day_length(50f64.to_radians(), 11) < 8.5);
        assert_eq!(day_length(80f64.to_radians(), 5), 24.);
        assert_eq!(day_length(80f64.to_radians(), 11), 0.);
    }

    #[test]
    fn test_discharge_conserves_water() {
        // A chain 0 → 1 → 2 → 3 (an outlet), with a side branch 4 → 2.
        let area = [1e6; 5];
        let runoff = [300., 300., 300., 300., 600.];
        let receiver = [1, 2, 3, 3, 2];
        let drainage = [1e6, 2e6, 4e6, 5e6, 1e6];
        let q = discharge(&area, &runoff, &receiver, &drainage);
        let per = |mm: f64| mm * 1e-3 / SECONDS_PER_YEAR * 1e6;
        assert!((q[3] - (4. * per(300.) + per(600.))).abs() < 1e-12);
        assert!((q[2] - (3. * per(300.) + per(600.))).abs() < 1e-12);
        // 300 mm/yr over a square kilometre is about a hundredth of a cubic metre a second.
        assert!((per(300.) - 0.0095).abs() < 0.0002);
    }

    /// The exponent of `f` against discharge, by least squares over `reaches`.
    fn exponent(reaches: &[Reach], f: &dyn Fn(&Reach) -> f64) -> f64 {
        let pts: Vec<(f64, f64)> = reaches.iter().map(|r| (r.discharge.ln(), f(r).ln())).collect();
        let m = pts.len() as f64;
        let (mx, my) = pts.iter().fold((0., 0.), |(a, b), (x, y)| (a + x / m, b + y / m));
        let cov: f64 = pts.iter().map(|(x, y)| (x - mx) * (y - my)).sum();
        let var: f64 = pts.iter().map(|(x, _)| (x - mx).powi(2)).sum();
        cov / var
    }

    #[test]
    fn test_at_a_station_hydraulic_geometry() {
        // One channel, the flow rising from a tenth of its mean to bankfull: width, depth and
        // speed grow about as Leopold and Maddock measured at gauging stations (0.26, 0.40,
        // 0.34); the parabola's own exponents are 0.23, 0.46 and 0.31.
        let reaches: Vec<Reach> = (0..30).map(|k| {
            let p = HydraulicParams { flow: 0.1 * 100f64.powf(k as f64 / 29.), ..Default::default() };
            reach(20., 40., 0.002, false, &p)
        }).collect();
        let (b, f, m) = (exponent(&reaches, &|r| r.water_width), exponent(&reaches, &|r| r.depth), exponent(&reaches, &|r| r.speed));
        assert!((b - 0.23).abs() < 0.03 && (f - 0.46).abs() < 0.04 && (m - 0.31).abs() < 0.04, "{} {} {}", b, f, m);
        assert!((b + f + m - 1.).abs() < 1e-6);
        // At bankfull, the water fills the channel.
        let full = reach(20., 40., 0.002, false, &HydraulicParams { flow: 10., ..Default::default() });
        assert!((full.water_width - 40.).abs() < 0.1 && (1.5 * full.depth - full.bankfull_depth).abs() < 0.01, "{:?}", full);
    }

    #[test]
    fn test_downstream_hydraulic_geometry() {
        // Down a river in steady state, slope falls as A^-0.45 (the concavity of stream power)
        // and the channel widens as A^0.5; at the mean flow, depth and speed should then grow
        // with discharge roughly as Leopold and Maddock found downstream, d ∝ Q^0.4, V ∝ Q^0.1.
        let reaches: Vec<Reach> = (0..30).map(|k| {
            let a = 1e7 * 10f64.powf(k as f64 / 10.);
            reach(1e-8 * a, 0.003 * a.sqrt(), 0.05 * (a / 1e7).powf(-0.45), false, &HydraulicParams::default())
        }).collect();
        let f = exponent(&reaches, &|r| r.depth);
        let m = exponent(&reaches, &|r| r.speed);
        assert!(f > 0.3 && f < 0.55, "depth exponent {}", f);
        assert!(m > -0.05 && m < 0.25, "speed exponent {}", m);
    }

    #[test]
    fn test_rivers_are_as_wide_as_their_floods_and_beds_make_them() {
        // Parker et al.'s relation by hand: 25 m³/s at bankfull over 18.7 mm gravel,
        // Q̂ = 25 / (√(9.81 × 0.0187) × 0.0187²) = 1.67e5, B = 4.63 Q̂^0.0667 × 25^0.4 / 9.81^0.2.
        assert!((parker_width(25., 0.0187) - 23.6).abs() < 0.3, "{}", parker_width(25., 0.0187));
        // Over the same bed, width grows about as the square root of discharge (0.4 + 0.0667).
        let ratio = parker_width(250., 0.02) / parker_width(25., 0.02);
        assert!((ratio.log10() - 0.4667).abs() < 1e-3, "{}", ratio.log10());
        // A mountain river of 2.5 m³/s, flooding to 25: a channel some 20-30 m wide, a few
        // decimetres deep at its mean flow, and the width is the one its own grain gives.
        let r = alluvial(2.5, 0.01, false, &HydraulicParams::default());
        assert!(r.width > 15. && r.width < 35., "{:?}", r);
        assert!(r.depth > 0.15 && r.depth < 0.6, "{:?}", r);
        assert!((r.width - parker_width(25., r.grain)).abs() < 0.05 * r.width, "{:?}", r);
    }

    #[test]
    fn test_mountain_torrents_and_lowland_rivers() {
        // A steep mountain stream is coarse-bedded and shallow; a big lowland river is sandy,
        // metres deep and tranquil; both fill part of their channels at the mean flow.
        let p = HydraulicParams::default();
        let torrent = reach(1., 30., 0.05, false, &p);
        let lowland = reach(95., 300., 1e-4, false, &p);
        assert_eq!(torrent.kind, ReachKind::StepPool);
        assert_eq!(lowland.kind, ReachKind::DuneRipple);
        assert!(torrent.grain > 0.05 && lowland.grain < 0.01, "{} {}", torrent.grain, lowland.grain);
        assert!(torrent.depth > 0.05 && torrent.depth < 0.5, "{:?}", torrent);
        assert!(lowland.depth > 0.5 && lowland.depth < 5., "{:?}", lowland);
        assert!(lowland.froude < 0.5 && torrent.froude > lowland.froude, "{} {}", lowland.froude, torrent.froude);
        for r in [&torrent, &lowland] {
            assert!(r.water_width < r.width && 1.5 * r.depth < r.bankfull_depth);
        }
        assert_eq!(reach(1., 30., 0.05, true, &p).kind, ReachKind::Bedrock);
    }

    #[test]
    fn test_a_landscapes_rivers() {
        use crate::terrain::domain::Domain;
        use crate::terrain::simulation::TerrainParams;
        let mut p = TerrainParams::default();
        p.planet.seed = 5;
        p.step = 500.;
        let mut t = Terrain::new(Domain::patch(40., 10., 24, 500., 6.371e6), p);
        t.run_to(2000.);
        let h = Hydraulics::new(&t, None, &HydraulicParams::default());
        let biggest = (0..t.domain.len()).max_by(|&a, &b| t.drainage[a].total_cmp(&t.drainage[b])).unwrap();
        let r = h.reaches[biggest];
        // Runoff is a few hundred millimetres of the metre of rain; the biggest river carries
        // about that over its catchment.
        let ro = h.runoff[biggest];
        assert!(ro > 200. && ro < 800., "{}", ro);
        let expected = ro * 1e-3 / SECONDS_PER_YEAR * t.drainage[biggest];
        assert!((r.discharge - expected).abs() / expected < 0.2, "{} vs {}", r.discharge, expected);
        for r in &h.reaches {
            assert!(r.depth.is_finite() && r.speed.is_finite() && r.froude.is_finite());
        }
    }
    fn mild() -> Channel { Channel { width: 20., bankfull: 2., slope: 5e-4, n: 0.03 } }

    #[test]
    fn test_critical_depth_minimises_energy() {
        let c = mild();
        let yc = c.critical(10.);
        assert!((c.froude2(10., yc) - 1.).abs() < 1e-6);
        // The specific energy is least there.
        assert!(c.energy(10., yc) < c.energy(10., yc * 1.05) && c.energy(10., yc) < c.energy(10., yc * 0.95));
        // A wide parabola's critical depth: Q²T = g A³ with A = 2/3 T y and T ∝ √y.
        assert!(c.normal(10.) > yc, "a mild channel");
    }

    #[test]
    fn test_drawdown_to_a_fall_and_backwater_behind_a_dam() {
        let c = mild();
        let q = 10.;
        let (yn, yc) = (c.normal(q), c.critical(q));
        // M2: from critical depth at the lip, rising upstream towards normal.
        let m2 = c.profile(q, yc, 1e5);
        assert!(m2.len() > 10);
        assert!(m2.windows(2).all(|w| w[1].0 > w[0].0 && w[1].1 > w[0].1));
        assert!((m2.last().unwrap().1 - yn).abs() / yn < 0.011);
        // M1: from a dammed depth, falling upstream towards normal, over a longer distance.
        let m1 = c.profile(q, 2. * yn, 1e6);
        assert!(m1.windows(2).all(|w| w[1].0 > w[0].0 && w[1].1 < w[0].1));
        assert!((m1.last().unwrap().1 - yn).abs() / yn < 0.011);
        // Each satisfies the gradually varied flow equation along it.
        for p in [&m2, &m1] {
            for w in p.windows(2).skip(1) {
                let (dx, dy) = (w[1].0 - w[0].0, w[1].1 - w[0].1);
                let y = 0.5 * (w[0].1 + w[1].1);
                // (x runs upstream, so dy/dx along the flow is minus the step's.)
                let slope = -(c.slope - c.friction_slope(q, y)) / (1. - c.froude2(q, y));
                assert!((dy / dx - slope).abs() < 0.05 * slope.abs() + 1e-9, "{} vs {}", dy / dx, slope);
            }
        }
        // Steep channels have no subcritical profile.
        let steep = Channel { slope: 0.05, ..c };
        assert!(steep.profile(q, steep.critical(q), 1e4).is_empty());
    }

    #[test]
    fn test_a_plunge_pools_white_thins_out_over_a_tail() {
        // Its finer bubbles carried further, the white fades from nine tenths to a tenth over
        // at least as far again as it is whole for, not at a line.
        let j = Jet::new(5., 5., 20.);
        let at = |cover: f64| (0..4000).map(|i| i as f64 * 0.05).take_while(|&x| j.plunge(3., x, 0.) > cover).last().unwrap();
        let (whole, most, little) = (at(0.99), at(0.9), at(0.1));
        assert!(little - most > whole, "{} {} {}", whole, most, little);
        // And it goes on falling.
        let mut last = 1.;
        for i in 0..400 {
            let w = j.plunge(3., i as f64 * 0.2, 0.);
            assert!(w <= last + 1e-12, "{} {} {}", i, w, last);
            last = w;
        }
    }

    #[test]
    fn test_a_plunge_pools_white_reaches_past_a_jumps_roller() {
        // Where the jet's water leaves the pool along its floor it is a jump's inflow: as thick
        // as the jet (b = q / V) and as fast. A hydraulic jump's roller, the white of its
        // surface, is 8 (F1 - 1.5) inflow depths long (Hager, Bremen and Kawagoshi 1990, for
        // F1 of 2.5 to 8 and somewhat beyond); a pool's white is whole over at least that, its
        // bubbles surfacing past it, but not several times it in the pools a fall carves
        // (a few metres).
        // (Pools no deeper than its bubbles go, so the jet runs on along the floor.)
        for (discharge, width, height, depth) in [(1.5, 5., 5., 0.8), (5., 5., 10., 2.), (5., 5., 20., 2.), (25., 5., 20., 5.)] {
            let j = Jet::new(discharge, width, height);
            let v = j.impact_speed();
            let b = j.q / v;
            let roller = 8. * (v / (G * b).sqrt() - 1.5) * b;
            let whole = (0..2000).map(|i| i as f64 * 0.05).take_while(|&x| j.plunge(depth, x, 0.) > 0.99).last().unwrap();
            assert!(whole > roller && whole < 4. * roller, "{} {} {}: white {} roller {}", discharge, height, depth, whole, roller);
        }
    }

    #[test]
    fn test_a_pool_carries_its_churn_and_foam_downstream() {
        // An 18 m fall into a pool 2.6 m deep, the water leaving at 1.4 m/s.
        let j = Jet::new(0.55 * 16., 16., 18.);
        let (depth, u) = (2.6, 1.4);
        let (f0, t0) = j.churn(depth, 0., u);
        assert!(f0 > 0.99 && t0 > 0.99, "{} {}", f0, t0);
        // The turbulence falls by e over TURBULENCE_DECAY depths, and is all but gone by 30.
        let (_, t) = j.churn(depth, TURBULENCE_DECAY * depth, u);
        assert!((t - (-1f64).exp()).abs() < 1e-6, "{}", t);
        assert!(j.churn(depth, 30. * depth, u).1 < 0.03);
        // The foam floats on at the water's speed, fading over its lifetime from where the
        // bubbles surface: a tenth left after 2.3 lifetimes' travel past them.
        let risen = j.penetration().min(depth);
        let (f, _) = j.churn(depth, risen + 2.3 * u * RIVER_FOAM_LIFE, u);
        assert!((f - (-2.3f64).exp()).abs() < 1e-6, "{}", f);
        // Upstream of the landing, nothing beyond the depth; a trickle's slow jet, nothing.
        assert_eq!(j.churn(depth, -depth - 0.1, u), (0., 0.));
        assert_eq!(Jet::new(0.01, 1., 0.01).churn(depth, 1., u), (0., 0.));
    }

    #[test]
    fn test_a_deep_pools_white_is_a_boil_about_the_landing() {
        // 1 m³/s over a 5 m lip, 18 m down into a pool 4.6 m deep: its bubbles go down under a
        // metre, so they come up within a few metres, not along tens of metres of floor.
        let j = Jet::new(1., 5., 18.);
        let dp = j.penetration();
        assert!(dp > 0.6 && dp < 1.1, "{}", dp);
        let at = |depth: f64, cover: f64| (0..20000).map(|i| i as f64 * 0.05).take_while(|&x| j.plunge(depth, x, 0.) > cover).last().unwrap_or(0.);
        let (whole, faint) = (at(4.6, 0.99), at(4.6, 0.1));
        assert!(whole > 0.3 * dp && whole < 2. * dp, "{} {}", whole, dp);
        assert!(faint < 4., "{}", faint);
        // In a pool shallower than that the jet runs along its floor, carrying them further.
        assert!(at(0.6, 0.1) > 2. * faint, "{} {}", at(0.6, 0.1), faint);
        // And still whitest where it lands.
        assert!(j.plunge(4.6, 0., 0.) > 0.99 * j.plunge(4.6, 0.5, 0.));
    }

    #[test]
    fn test_a_waterfalls_jet() {
        // 20 m³/s over a 10 m lip, falling 100 m.
        let j = Jet::new(20., 10., 100.);
        assert!((j.critical_depth - (4f64 / G).cbrt()).abs() < 1e-12);
        // Critical flow: the Froude number at critical depth is 1.
        let vc = j.q / j.critical_depth;
        assert!((vc / (G * j.critical_depth).sqrt() - 1.).abs() < 1e-9);
        assert!(j.speed > vc && (j.speed * j.brink_depth - j.q).abs() < 1e-12);
        // Ballistic, and continuous: thickness times speed is the discharge per width.
        let t = j.time_to(30.);
        let (x, z, h, v) = j.at(t);
        assert!((z - 30.).abs() < 1e-9 && (x - j.speed * t).abs() < 1e-9);
        assert!((h * v - j.q).abs() < 1e-12 && h < j.brink_depth);
        // It breaks up after some metres, well before the foot of a tall fall; sooner the more
        // turbulent it leaves the lip.
        assert!(j.breakup > 3. && j.breakup < 20., "{}", j.breakup);
        assert_eq!(Jet::new(20., 10., 2.).breakup, 2.);
        // A tall fall's spray meets its pool no faster than its drops fall; a low one's jet
        // as fast as it fell.
        let tall = Jet::new(5., 5., 300.);
        assert!(tall.impact_speed() < 0.5 * (2. * G * 300.).sqrt());
        let low = Jet::new(5., 5., 1.);
        assert!((low.impact_speed() - low.speed.hypot((2. * G).sqrt())).abs() < 1e-9);
        // White where it lands, further downstream than upstream, fading away.
        let j = Jet::new(5., 5., 20.);
        assert!(j.plunge(3., 0., 0.) > 0.99);
        assert!(j.plunge(3., 4., 0.) > j.plunge(3., -4., 0.));
        // Carried far along a pool's floor where its bubbles reach it (2.6 m down).
        assert!(j.plunge(2., 15., 0.) > 0.5, "{}", j.plunge(2., 15., 0.));
        assert_eq!(j.plunge(3., 200., 0.), 0.);
        assert_eq!(j.plunge(3., 0., 40.), 0.);
        assert!(j.with_turbulence(0.15, 0.).breakup < 0.5 * j.breakup);
        // Glassy at the lip, aerated through within a few metres, sooner when turbulent or
        // already white.
        assert_eq!(j.aerated(0., 0.05), 0.);
        assert!(j.aerated(0.5, 0.05) < 0.5 && j.aerated(5., 0.05) == 1., "{} {}", j.aerated(0.5, 0.05), j.aerated(5., 0.05));
        assert!(j.aerated(0.5, 0.15) > j.aerated(0.5, 0.05));
        assert!(j.with_turbulence(0.05, 0.3).aerated(0.5, 0.05) > j.aerated(0.5, 0.05));
        // A lowland river's turbulence at a lip is a few per cent; a torrent's much more.
        assert!(approach_turbulence(1., 1e-3, 3.) < 0.05 && approach_turbulence(0.5, 0.1, 3.) > 0.2);
        // A rock lip as rough as the water over it is deep stirs it at a fifth of its speed;
        // a great flow over the same lip, much less.
        assert!((lip_turbulence(0.24, 0.25) - 0.2).abs() < 0.02, "{}", lip_turbulence(0.24, 0.25));
        assert!(lip_turbulence(3., 0.25) < 0.12);
        // Aerated water: a few centimetres of it, opaque.
        assert!(bubbles_optical_depth(0.05, AIR, BUBBLE) > 20.);
    }

}
