//! A small combustion simulation for fire: fuel vapour from burning wood reacting with air in
//! a thin flame sheet, soot forming on the fuel's side and burning out where air reaches it,
//! carried by an incompressible flow that the heat lifts and expands.
//!
//! After D. Q. Nguyen, R. Fedkiw and H. W. Jensen, "Physically Based Modeling and Animation of
//! Fire" (SIGGRAPH 2002), whose flames are a thin reaction surface the gas expands across, and
//! the production solvers that followed (a fuel field burning into heat, vorticity confinement,
//! buoyancy; M. B. Nielsen, M. Bojsen-Hansen, K. Stamatelos and R. Bridson, "Physics-Based
//! Combustion Simulation", ACM Transactions on Graphics 41(5), 2022, for soot formed in hot fuel
//! and oxidised where air mixes in, which gives flames their ragged tips). Here:
//!
//! * **Fuel.** Wood above about 600 K gives off volatiles. Cells on the fuel's surfaces (a
//!   campfire's logs, or any closed shape: `Fuel`) inject hot fuel vapour, in patches that
//!   wander over it with time (`inject`), as real logs flame from spots and cracks rather than
//!   evenly.
//! * **Burning.** Fuel and oxygen react, one unit of fuel with `stoichiometry` of oxygen, at
//!   `burn_rate` times the reactants where the gas is above `ignition`, or as fast as eddies
//!   finer than the grid mix them where that is slower (`mixing_rates`): a fast reaction, so it
//!   happens where fuel meets air, a sheet about the fuel (a diffusion flame, as Burke and
//!   Schumann's). The heat it releases raises the temperature.
//! * **Expansion.** Heated gas expands: the flow's divergence is (1/T) DT/Dt from the reaction
//!   and the radiative cooling, imposed by the projection, so gas pushes out from the flame
//!   sheet as in Nguyen et al.'s jump conditions.
//! * **Soot** forms where fuel is hot, and burns where oxygen is hot; what cools before it burns
//!   leaves as smoke.
//! * **Heat** lifts the gas (buoyancy, g (T - T_a) / T_a) and radiates away (soot's T⁴ loss, a
//!   share of the heat).
//! * **Flow.** The gas's density and species carried as finite volumes (`transport`), so none
//!   is made or lost; the velocities by semi-Lagrangian advection with MacCormack's correction
//!   (sharp, so the sheet stays thin), mixing by eddies finer than the grid (`mix`:
//!   Smagorinsky's eddy viscosity, and heat and species by it over a turbulent Schmidt number),
//!   vorticity confinement for the eddies a coarse grid loses (R. Fedkiw, J. Stam and
//!   H. W. Jensen, "Visual Simulation of Smoke", SIGGRAPH 2001), and a projection with the gas's
//!   density varying (∇·(∇φ/ρ), the low-Mach equations', so the pressure draws the heavy air
//!   in harder than it pushes the flames' light gas) periodic across the ground and open at
//!   the top, by conjugate gradients preconditioned by Fourier modes and a tridiagonal solve
//!   up each column (as `harris_cumulus`); a sponge round the sides and top returns the air to ambient, so the
//!   periodic domain draws fresh air in.
//!
//! The simulation is deterministic, and its state at a time can be cached (`cached`), so the
//! frames of an animation each continue from the one before.

use crate::na::Vector3;
use crate::noise::PerlinNoise;
use crate::fluid::Field;
use crate::shapes::geometry::Geometry;
use std::sync::Arc;
use rayon::prelude::*;
use rustfft::num_complex::Complex;

/// Standard gravity, m/s².
const G: f64 = 9.81;
/// The ambient temperature, K.
pub const AMBIENT: f64 = 290.;

/// Air's heat capacity per volume at `AMBIENT`, J/(m³ K): ρ c_p, 1.2 kg/m³ times 1005 J/(kg K).
const AIR_HEAT_CAPACITY: f64 = 1206.;

/// Soot (relative) and temperature (K) on a grid, x fastest then y then z, with the box it
/// fills in the fire's frame (its low and high corners) and its cells each way.
pub type Grids = (Vector3<f64>, Vector3<f64>, [usize; 3], Vec<f32>, Vec<f32>);

/// Below these temperatures (K) the soot drawn fades out (`drawn_soot`).
const SOOT_FADE: (f64, f64) = (700., 1000.);

/// The soot drawn for a cell's soot (relative) at `t` (K): all of it in the flames, fading out
/// as it cools below them (at its pockets' temperature, `Combustion::soot_temperatures`): what
/// leaves the flames is drawn on its own as smoke from wood's measured yield (`smoke`), a
/// wood fire's pale organic aerosol more than black soot, so the soot is the flames' only.
pub fn drawn_soot(soot: f64, t: f64) -> f64 {
    soot.max(0.) * smoothstep(SOOT_FADE.0, SOOT_FADE.1, t)
}

/// Smagorinsky's constant, C_s.
const SMAGORINSKY: f64 = 0.17;
/// The turbulent Schmidt and Prandtl numbers: eddies carry heat and species twice as readily
/// as momentum, as in jets and plumes (about 0.5 to 0.7; Pope, "Turbulent Flows", ch. 10).
const TURBULENT_SCHMIDT: f64 = 0.5;
/// The most of explicit diffusion's stable step taken in each of `Combustion::mix`'s steps.
const MIX_STABILITY: f64 = 0.4;

/// Conjugate gradients' most iterations for a projection with a solid fuel, and the share of
/// the divergence it leaves (`Combustion::project_walled`).
const WALL_ITERATIONS: usize = 30;
const WALL_TOLERANCE: f64 = 1e-3;

/// How far from a solid fuel's surface the flame's heat is looked for, m, at least: a flame
/// stands a few millimetres off a burning surface, in its boundary layer, finer than the grid;
/// on the grid the flame sheet lies where the vapour has mixed with enough air, a cell or two
/// out, so the layer is never thinner than two cells (`flame_layer`).
const FLAME_REACH: f64 = 0.03;
/// The points along the surface's normal at which the layer's heat is read, evenly over it
/// whatever the cells.
const LAYER_SAMPLES: usize = 8;

/// FDS's constant for the sub-grid eddies' mixing time, C_u Δ² / ν_t (`Combustion::mixing_rates`).
const MIXING_CONSTANT: f64 = 0.4;

/// The most of a cell the flow crosses in a step of `Combustion::transport`.
const TRANSPORT_COURANT: f64 = 0.8;
/// The share of a solid fuel's surface given off before it is lit (a pilot, which lights it),
/// and how long a lit surface stays lit with no flame against it, s (its char glowing, its heat
/// soaked into the wood).
const FLAME_PILOT: f64 = 0.2;
const STAYS_LIT: f64 = 2.;
/// The heat flux from a flame into a surface: convection, W/(m² K), as under small fires'
/// flames (10 to 30, Drysdale ch. 2 and 5), and the radiation of a flame as thin as these,
/// its emissivity.
const WALL_CONVECTION: f64 = 20.;
const FLAME_EMISSIVITY: f64 = 0.1;
const STEFAN_BOLTZMANN: f64 = 5.670e-8;

/// What a solid fuel's surface is, as it burns: how fast it gives off fuel flaming in full,
/// kg/(m² s); the heat that gasifies it, J/kg, so that it gasifies as fast as the heat reaching
/// it allows (Drysdale ch. 5), up to that rate; the heat its fuel releases burning, J/kg; its
/// temperature as it burns, K; the share of its mass burned that leaves the flames as smoke;
/// and that smoke's extinction per gram in a cubic metre, m²/g, and single-scattering albedo,
/// which only the render reads (`Fire::objects`).
#[derive(Clone, Debug, PartialEq)]
pub struct Burns {
    pub burning_rate: f64,
    pub heat_of_gasification: f64,
    pub heat_of_combustion: f64,
    pub surface_temperature: f64,
    pub smoke_yield: f64,
    pub smoke_extinction: f64,
    pub smoke_albedo: [f64; 3],
    /// The soot's volume fraction for the simulation's relative 1: it radiates its heat away
    /// at that (`Combustion::react`), and is drawn so.
    pub soot_volume: f64,
}

impl Burns {
    /// Wood: 10 g/(m² s) flaming (Babrauskas, "Ignition Handbook", for wood's mass loss rate
    /// burning, `CombustionParams::blowing`), gasified by 1.8 MJ/kg (Tewarson's, in the SFPE
    /// Handbook, for Douglas fir), releasing its effective 12.4 MJ/kg and 0.015 of it as smoke
    /// (red oak's, Tewarson); its surface held about its ignition temperature (piloted, about
    /// 350 °C; Drysdale ch. 6 and 7) as the heat reaching it goes into gasifying the wood
    /// below. Not the vapour's 1000 K (`source_temperature`), which leaves through the glowing
    /// char: a surface as hot as that took almost all of a thin flame's heat back, and lit only
    /// a ball's top. Its own flames don't keep a lone piece burning on its sides (Drysdale: a
    /// single slab of wood goes out without heat from outside it), so a ball burns on top.
    ///
    /// Its smoke is a wood fire's, not a lab flame's soot: most of it organic aerosol from the
    /// wood's pyrolysis, which scatters far more than it absorbs, with the soot in it greying
    /// it. Smoke from fires of biomass, measured fresh, extinguishes about 4 to 5 m²/g in the
    /// visible and has a single-scattering albedo of 0.7 to 0.9, lowest where flaming dominates
    /// and falling towards the blue (brown carbon) (J. S. Reid, R. Koppmann, T. F. Eck and
    /// D. P. Eleuterio, "A review of biomass burning emissions part II: intensive physical
    /// properties of biomass burning particles", Atmospheric Chemistry and Physics 5, 2005):
    /// 4.5 m²/g and 0.78, 0.74, 0.68.
    ///
    /// Its soot: 5 × 10⁻⁸ of the volume for the simulation's relative 1, which makes the
    /// campfire radiate about a quarter of its heat, as measured wood fires this size do (0.2 to
    /// 0.4; Tewarson, SFPE Handbook). Measured wood flames' peaks of about 1 ppm, on the 2 cm
    /// grid's relative soot, radiated the gas down to 1,000 K in a twentieth of a second: the
    /// grid's soot is smeared over cells far larger than the sheets it forms in.
    pub fn wood() -> Burns {
        Burns {
            burning_rate: 0.010, heat_of_gasification: 1.8e6, heat_of_combustion: 12.4e6, surface_temperature: 620.,
            smoke_yield: 0.015, smoke_extinction: 4.5, smoke_albedo: [0.78, 0.74, 0.68], soot_volume: 5e-8,
        }
    }

    /// A surface soaked in paraffin (kerosene), as a pool of it `diameter` m across burns:
    /// Babrauskas's m∞ (1 - e^(-kβ D)), 0.039 kg/(m² s) and 3.5 /m, gasified by 0.67 MJ/kg and
    /// releasing 43.2 MJ/kg (V. Babrauskas, "Estimating large pool fire burning rates", Fire
    /// Technology 19, 1983); its surface at about its boiling point, 450 K; and sooty, 0.042 of
    /// it smoke (Tewarson), soot black as a lab flame's: 8.7 m²/g at 633 nm (G. W. Mulholland
    /// and C. Croarkin, "Specific extinction coefficient of flame generated smoke", Fire and
    /// Materials 24, 2000) and an albedo of 0.2 to 0.4. Its flames give back enough heat to keep
    /// it burning all over. Its soot is wood's times their smoke yields' ratio, 2.8 (a guess:
    /// paraffin's flames are sootier as its smoke is).
    pub fn paraffin(diameter: f64) -> Burns {
        Burns {
            burning_rate: 0.039 * (1. - (-3.5 * diameter.max(0.)).exp()),
            heat_of_gasification: 0.67e6, heat_of_combustion: 43.2e6, surface_temperature: 450., smoke_yield: 0.042,
            smoke_extinction: 8.7, smoke_albedo: [0.3, 0.27, 0.24], soot_volume: 1.4e-7,
        }
    }

    /// The heat flux that gasifies it as fast as it burns in full, W/m².
    pub fn full_flux(&self) -> f64 { self.burning_rate * self.heat_of_gasification }

    /// The heat it releases flaming in full, W/m².
    pub fn heat_release(&self) -> f64 { self.burning_rate * self.heat_of_combustion }
}

/// The heat flux into a surface at `surface` K from a flame layer at `t` K, W/m²: convected and
/// radiated (`WALL_CONVECTION`, `FLAME_EMISSIVITY`), none if the layer is cooler.
fn wall_flux(t: f64, surface: f64) -> f64 {
    (WALL_CONVECTION * (t - surface) + FLAME_EMISSIVITY * STEFAN_BOLTZMANN * (t.powi(4) - surface.powi(4))).max(0.)
}

/// How far alight a solid fuel's surface is (0 to 1), `lit` before a step of `dt` with a heat
/// flux `flux` (W/m², `wall_flux`) into it: lit by the flux over what burns it in full
/// (`full`, `Burns::full_flux`), and staying lit for `STAYS_LIT` once the flame has gone, held up by its own
/// glowing char and the heat in the wood.
///
/// The flux is from the flame layer's mean temperature, by its heat, over a layer of fixed
/// depth (`Combustion::flame_layer`): a mean over a fixed depth is about the same on any cells,
/// where the hottest gas near the surface, as this once was, is cooler the coarser they are,
/// their flame sheet smeared over a cell, and so lit 5% of a ball on 2.5 cm cells, 20% on 1.2
/// cm and 58% on 0.6 cm.
fn lit(lit: f64, dt: f64, flux: f64, full: f64) -> f64 {
    (lit * (-dt / STAYS_LIT).exp()).max((flux / full).clamp(0., 1.))
}

/// How fast a solid fuel's surface gives off vapour, as a share of `blowing`, as far as it is
/// `lit`: a surface flaming in full gives off wood's own rate (`blowing`), one not yet lit a
/// pilot's share of it. A burning surface's mass loss is the heat flux into it over the heat to
/// gasify it (Spalding's B number; D. Drysdale, "An Introduction to Fire Dynamics", 2011, ch.
/// 5): from the flame, and on a large fuel from its radiation and its own glowing char, which
/// keep it burning where cold air sweeps the flame off it, as flames leave a ball's sides and
/// underside. So the fire spreads over the surface from where it is lit, and keeps air in its
/// flames, where giving off fuel everywhere at once wrapped a ball in a fuel-rich shroud that
/// made smoke. `patches` vary it over the surface, flaring, about a mean of one: their mean
/// is about the share flaming, `coverage`.
fn flame_driven(patches: f64, coverage: f64, lit: f64) -> f64 {
    (0.5 + patches) * (FLAME_PILOT + (1. - FLAME_PILOT) * lit) / (0.5 + coverage)
}

/// A log of fuel: a cylinder from `a` to `b`, in the fire's frame (the bed's centre at the
/// origin, y up).
#[derive(Clone, Debug)]
pub struct Log {
    pub a: Vector3<f64>,
    pub b: Vector3<f64>,
    pub radius: f64,
}

impl Log {
    /// The distance from `p` to the log's axis, and the direction out from it.
    pub(crate) fn axis_offset(&self, p: &Vector3<f64>) -> (f64, Vector3<f64>) {
        let d = self.b - self.a;
        let t = ((p - self.a).dot(&d) / d.norm_squared()).clamp(0., 1.);
        let r = p - (self.a + d * t);
        let n = r.norm();
        (n, if n > 0. { r / n } else { Vector3::y() })
    }
}

/// What burns: the surfaces that give off fuel's vapour.
#[derive(Clone)]
pub enum Fuel {
    /// Logs, as cylinders.
    Logs(Vec<Log>),
    /// Any closed shape (one with an inside, `Geometry::inside`), in the scene's frame: the
    /// fire's frame's origin at `origin` there. `key` stands for it in the cache's key (its
    /// definition in the scene file).
    Shape { shape: Arc<dyn Geometry + Send + Sync>, origin: Vector3<f64>, key: String },
}

impl std::fmt::Debug for Fuel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fuel::Logs(logs) => logs.fmt(f),
            Fuel::Shape { origin, key, .. } => write!(f, "Shape({}, {:?})", key, origin),
        }
    }
}

impl Fuel {
    /// Which of `field`'s cells (its grid's corner at `corner` in the fire's frame) are inside
    /// the fuel, a wall to the gas: a shape's; none for logs, whose gas is calibrated flowing
    /// through them (`CombustionParams::campfire`), as it does about their thin cylinders.
    fn solid(&self, field: &Field, corner: Vector3<f64>) -> Vec<bool> {
        match self {
            Fuel::Logs(_) => vec![],
            Fuel::Shape { shape, origin, .. } => (0..field.data.len()).into_par_iter()
                .map(|n| shape.inside(&(field.position(n) + corner + origin))).collect(),
        }
    }

    /// The burning surfaces' cells on `field`'s grid, whose corner is at `corner` in the fire's
    /// frame: each cell's index, the direction out of the fuel, and the surface's area in it
    /// in cells' faces. Cells just outside it, not underneath it (vapour given off downwards
    /// would be pushed into the ground).
    ///
    /// A shape's surface is found from the share of each cell inside it (by 4³ points), whose
    /// gradient is the surface's area per volume and its normal, smooth as the shape is: a
    /// cell counted whole or not at all, by whether its neighbours are inside, gives the
    /// surface in steps, rings of flame where a curved surface crosses the cells' layers. The
    /// area is shared among the cells outside (whose gas burns), so it adds up to the shape's.
    fn sources(&self, field: &Field, corner: Vector3<f64>) -> Vec<(usize, Vector3<f64>, f64)> {
        let h = field.h;
        match self {
            Fuel::Logs(logs) => (0..field.data.len()).filter_map(|n| {
                let p = field.position(n) + corner;
                logs.iter().find_map(|l| {
                    let (d, out) = l.axis_offset(&p);
                    (d >= l.radius - 0.5 * h && d < l.radius + h && out.y > -0.3).then_some((n, out, 1.))
                })
            }).collect(),
            Fuel::Shape { shape, origin, .. } => {
                // Only cells within two of the shape's box can be near it.
                let b = shape.bounds();
                let (lo, hi) = (b.min.coords - origin - corner, b.max.coords - origin - corner);
                let range = |a: f64, z: f64, n: usize| {
                    let i = ((a / h - 2.5).floor().max(0.)) as usize;
                    let j = ((z / h + 2.5).ceil().max(0.) as usize).min(n);
                    i..j.max(i)
                };
                let (rx, ry, rz) = (range(lo.x, hi.x, field.sx), range(lo.y, hi.y, field.sy), range(lo.z, hi.z, field.sz));
                let (nx, ny, nz) = (rx.len(), ry.len(), rz.len());
                if nx < 3 || ny < 3 || nz < 3 {
                    return vec![];
                }
                let local = |m: usize| (m % nx, (m / nx) % ny, m / (nx * ny));
                let cell = |a: usize, b: usize, c: usize| origin + corner + Vector3::new((rx.start + a) as f64, (ry.start + b) as f64, (rz.start + c) as f64) * h;
                const S: usize = 4;
                let share: Vec<f64> = (0..nx * ny * nz).into_par_iter().map(|m| {
                    let (a, b, c) = local(m);
                    let base = cell(a, b, c);
                    let mut inside = 0;
                    for s in 0..S * S * S {
                        let q = Vector3::new((s % S) as f64 + 0.5, ((s / S) % S) as f64 + 0.5, (s / (S * S)) as f64 + 0.5) / S as f64;
                        inside += shape.inside(&(base + q * h)) as usize;
                    }
                    inside as f64 / (S * S * S) as f64
                }).collect();
                let at = |a: usize, b: usize, c: usize| share[a + nx * (b + ny * c)];
                // Each cell's gradient of the share (per cell), and whether its gas is outside.
                let cells: Vec<(usize, Vector3<f64>, bool)> = (0..nx * ny * nz).into_par_iter().filter_map(|m| {
                    let (a, b, c) = local(m);
                    if a == 0 || b == 0 || c == 0 || a + 1 == nx || b + 1 == ny || c + 1 == nz {
                        return None;
                    }
                    // Sobel's: central differences averaged across, for a normal steady
                    // where the surface only just reaches the cell.
                    let mut g = Vector3::zeros();
                    for (e, f) in (0..3).flat_map(|e| (0..3).map(move |f| (e, f))) {
                        let w = [1., 2., 1.][e] * [1., 2., 1.][f] / 32.;
                        g += w * Vector3::new(
                            at(a + 1, b + e - 1, c + f - 1) - at(a - 1, b + e - 1, c + f - 1),
                            at(a + e - 1, b + 1, c + f - 1) - at(a + e - 1, b - 1, c + f - 1),
                            at(a + e - 1, b + f - 1, c + 1) - at(a + e - 1, b + f - 1, c - 1));
                    }
                    let open = !shape.inside(&(cell(a, b, c) + Vector3::repeat(0.5 * h)));
                    (g.norm() > 1e-9).then(|| (field.idx(rx.start + a, ry.start + b, rz.start + c), g, open))
                }).collect();
                // The area in faces, all of it given to the open cells.
                let area: f64 = cells.iter().map(|(_, g, _)| g.norm()).sum();
                let open: f64 = cells.iter().filter(|c| c.2).map(|(_, g, _)| g.norm()).sum();
                if open <= 0. {
                    return vec![];
                }
                cells.into_iter().filter(|c| c.2).filter_map(|(n, g, _)| {
                    let out = -g / g.norm();
                    (out.y > -0.3).then(|| (n, out, g.norm() * area / open))
                }).collect()
            },
        }
    }
}

#[derive(Clone, Debug)]
pub struct CombustionParams {
    /// Cells in x, y and z (x and z powers of two).
    pub size: (usize, usize, usize),
    /// A cell's size, m.
    pub cell: f64,
    pub fuel: Fuel,
    /// How fast the fuel's vapour leaves the flaming wood, m/s: its volume flux per area, so
    /// the fuel given off is the same on any grid. Wood flaming gives off about 10 g/(m² s)
    /// of volatiles (V. Babrauskas, "Ignition Handbook", 2003, for wood's mass loss rate when
    /// burning), about 3 cm/s at 0.37 kg/m³ (their density at 1000 K).
    pub blowing: f64,
    /// The temperature fuel leaves the wood at, K.
    pub source_temperature: f64,
    /// What a solid fuel's surface is (`Burns`: wood for logs; its `burning_rate` is
    /// `blowing`'s, which a fire scales for another): how it lights, and its smoke.
    pub burns: Burns,
    /// The share of the wood's surface flaming at any time (0 to 1), and the size of its
    /// patches, m.
    pub coverage: f64,
    pub patch: f64,
    /// Below this the gas doesn't burn, K.
    pub ignition: f64,
    /// The reaction's rate per second, per unit of fuel and oxygen: the chemistry's, its most,
    /// where the gas is mixed finer than the grid (`mixing_limited`).
    pub burn_rate: f64,
    /// Whether a cell's fuel and air burn only as fast as eddies finer than the grid mix them
    /// (`Combustion::mixing_rates`), as FDS's eddy dissipation concept has them; otherwise at
    /// `burn_rate` wherever they share a cell, as if mixed through it.
    pub mixing_limited: bool,
    /// Whether the cells the wood gives its vapour off into burn at `burn_rate` all the same
    /// (`Combustion::mixing_rates`): the flame there stands millimetres off the wood, where the
    /// vapour meets air by molecular diffusion, not eddies.
    pub attached: bool,
    /// Whether the soot glows, forms and burns at the temperature of the pockets of gas it is
    /// in rather than at its cell's mean (`Combustion::soot_temperatures`): a cell of the flame's
    /// edge holds hot burning pockets beside cool air, and its mean is neither.
    pub subgrid_temperature: bool,
    /// Oxygen per unit of fuel.
    pub stoichiometry: f64,
    /// The temperature rise per unit of fuel burned, K: 9,500 makes a stoichiometric mixture
    /// (a fifth fuel) burn 1,900 K hotter, as wood's volatiles do in air.
    pub heat: f64,
    /// How fast hot gas radiates its heat away besides its soot's (`Burns::soot_volume`), as
    /// water vapour and carbon dioxide do: per second at 1,800 K, as T³. None by default: a
    /// fire this small is thin to their bands, and its soot radiates most of what leaves it.
    pub cooling: f64,
    /// A share of buoyancy: all of it for the campfire, whose gas then rises as McCaffrey
    /// measured fire plumes' centrelines to (about 2.6, 3.7 and 3.8 m/s at 0.15, 0.3 and 0.5 m
    /// for its ~30 kW; `flame_height` prints the rise and the heat released).
    pub buoyancy: f64,
    /// Vorticity confinement's strength.
    pub vorticity: f64,
    /// Drag on the flow per second: the momentum the grid's unresolved turbulence carries off
    /// into the still air about the plume. None for the campfire: drag everywhere also damps
    /// the eddies, and slowed its gas to half the measured rise near the logs.
    pub drag: f64,
    /// How fast air too fine for the grid mixes in, per second: oxygen restored, fuel and heat
    /// diluted (entrainment into the plume). It removes what it dilutes, heat and fuel, so it
    /// is a sink the real mixing isn't (`energy_budget`): none for the campfire, whose flames
    /// end at their height by the resolved mixing alone since its fuel is given off as fast
    /// as wood's is (`blowing`).
    pub entrainment: f64,
    /// A share of the mixing by eddies finer than the grid (`Combustion::mix`): 1 for
    /// Smagorinsky's eddy viscosity, 0 for none.
    pub subgrid: f64,
    /// Whether the projection takes the gas's density as it is, light where hot
    /// (`Combustion::project_walled`), or as uniform.
    pub variable_density: bool,
    /// Whether the projection's conjugate gradients are preconditioned by a multigrid V-cycle
    /// (`fluid::pressure::Poisson`, which knows the solid fuel), rather than by the exact solve
    /// for the box without it (an FFT across, tridiagonal up each column).
    pub multigrid: bool,
    /// Soot formed per second in hot fuel, and burned per second in hot oxygen.
    pub soot_formation: f64,
    pub soot_oxidation: f64,
    /// The wind, m/s, horizontal.
    pub wind: Vector3<f64>,
    pub seed: u64,
    /// The longest step, s.
    pub max_step: f64,
    /// The fastest the gas may move, m/s: a guard against the flow running away, which would
    /// shrink the steps without end.
    pub max_speed: f64,
    /// How often (s) each set of texture coordinates carried with the gas is renewed
    /// (`Combustion::texture`), the two sets half a period apart: about the time the gas takes
    /// to rise through the flames, before the rising stretches them beyond recognition.
    pub texture_period: f64,
}

impl CombustionParams {
    /// A campfire: two crossed logs over a bed of embers about half a metre across.
    pub fn campfire() -> CombustionParams {
        CombustionParams {
            size: (128, 128, 128),
            cell: 0.01,
            fuel: Fuel::Logs(campfire_logs(0.25)),
            blowing: 0.03,
            burns: Burns::wood(),
            source_temperature: 1000.,
            coverage: 0.3,
            patch: 0.2,
            ignition: 650.,
            burn_rate: 60.,
            mixing_limited: true,
            attached: true,
            subgrid_temperature: true,
            stoichiometry: 4.,
            heat: 9500.,
            cooling: 0.,
            buoyancy: 1.,
            vorticity: 2.5,
            drag: 0.,
            entrainment: 0.,
            subgrid: 1.,
            variable_density: true,
            multigrid: true,
            soot_formation: 2660.,
            soot_oxidation: 30.,
            wind: Vector3::zeros(),
            seed: 1,
            max_step: 1. / 120.,
            max_speed: 12.,
            texture_period: 0.12,
        }
    }

    /// The domain's size, m.
    pub fn extent(&self) -> Vector3<f64> {
        Vector3::new(self.size.0 as f64, self.size.1 as f64, self.size.2 as f64) * self.cell
    }
}

/// Where a simulation's heat (J, as the gas's heat capacity times its temperature's excess,
/// `Combustion::heat_content`) and fuel (m³ of vapour) have gone, summed over its steps.
#[derive(Clone, Copy, Debug, Default)]
pub struct Budget {
    pub seconds: f64,
    /// Heat: released by burning and radiated (by the mass of gas heated or cooled), brought by
    /// the fuel's vapour, taken by the air mixed in below the grid (entrainment) and by the
    /// sponge (the cells' content before and after), and changed by advection (the cells'
    /// content: with the expansion and contraction of what burns and cools, which counting by
    /// mass leaves out, and the scheme's own gains and losses).
    pub released: f64,
    pub injected: f64,
    pub radiated: f64,
    pub entrained: f64,
    pub sponged: f64,
    pub advected: f64,
    /// Fuel: injected, burned, taken by entrainment, by the sponge, and changed by advection.
    pub fuel_injected: f64,
    pub fuel_burned: f64,
    pub fuel_entrained: f64,
    pub fuel_sponged: f64,
    pub fuel_advected: f64,
}

/// How long the radiant output's averages remember, s (`Combustion::radiant`): longer than a
/// flame's puffing (a few per second), so the flicker is the soot's own, and short enough to
/// follow a fire growing or dying.
const RADIANT_MEMORY: f64 = 1.;

/// Soot's thermal emission per volume at `t` (K) and a volume fraction of 1, W/m³, where it is
/// thin: 4 κ_P σ T⁴, the Planck mean of an absorption c f_v / λ (Rayleigh's limit,
/// `fire::soot_absorption`) being κ_P = 4 ζ(5)/ζ(4) c f_v T / C₂ ≈ 3.83 c f_v T / C₂ (C₂ = hc/k;
/// M. F. Modest, "Radiative Heat Transfer", ch. 11).
pub fn soot_emission(t: f64) -> f64 {
    const STEFAN_BOLTZMANN: f64 = 5.670e-8;
    const C2: f64 = 0.014388;
    let c = crate::procedural::fire::soot_absorption(1.) * 550e-9;
    4. * STEFAN_BOLTZMANN * t.powi(4) * 3.832 * c * t / C2
}

/// The heat capacity per volume of gas at `t` (K), J/(m³ K): air's, its density as 1/T.
fn heat_capacity(t: f64) -> f64 {
    AIR_HEAT_CAPACITY * AMBIENT / t
}

/// How far cell `i` of `n` is into the sponge at the domain's sides (0 to 1).
fn side(i: usize, n: usize) -> f64 {
    let x = (i as f64 + 0.5) / n as f64;
    smoothstep(0.38, 0.5, (x - 0.5).abs())
}

/// Logs for a campfire of `radius`: a crossed pair and a third across them, with a bed of
/// embers (thin logs lying flat) between.
pub fn campfire_logs(radius: f64) -> Vec<Log> {
    let r = 0.24 * radius;
    let log = |a: [f64; 3], b: [f64; 3], k: f64| Log { a: Vector3::from(a) * radius, b: Vector3::from(b) * radius, radius: r * k };
    vec![
        log([-1.3, 0.24, -0.5], [1.3, 0.24, 0.6], 1.),
        log([-1.1, 0.24, 0.8], [1.2, 0.24, -0.7], 1.),
        log([-0.5, 0.62, -1.1], [0.4, 0.55, 1.1], 0.9),
        log([-0.6, 0.1, 0.1], [0.5, 0.1, -0.15], 0.45),
        log([0.1, 0.1, -0.6], [-0.2, 0.1, 0.5], 0.45),
    ]
}

pub struct Combustion {
    pub params: CombustionParams,
    pub time: f64,
    /// Velocities on the faces of the cells (x, y, z).
    pub u: Field,
    pub v: Field,
    pub w: Field,
    /// Fuel and oxygen (volume fractions), the temperature above ambient (K), and soot
    /// (relative), at the cells' centres.
    pub fuel: Field,
    pub oxygen: Field,
    pub heat: Field,
    pub soot: Field,
    /// The smoke: the soot that has left the flames, g per m³ of the gas at ambient
    /// temperature (so carried by mass, as the gases are; `smoke` gives it per m³ where it is).
    /// It doesn't burn and doesn't change the flow.
    pub smoke: Field,
    /// Two sets of texture coordinates carried with the gas, as displacements D from where each
    /// cell is (x, y, z of the first set, then the second's): DD/Dt = -u, each renewed (D = 0)
    /// every `texture_period`, half a period after the other. Sub-grid detail is noise looked up
    /// at them (`detailed_grids`), so it rises and curls with the flames rather than sliding
    /// through them (Kim, Thürey, James and Gross, "Wavelet Turbulence for Fluid Simulation",
    /// SIGGRAPH 2008).
    pub texture: Vec<Field>,
    /// Seconds spent so far in each part of a step: advecting the velocity, the species, the
    /// texture coordinates; injecting and reacting; forces; projecting.
    pub timing: [f64; 6],
    /// Projections solved by conjugate gradients, and their iterations in all.
    pub iterations: (usize, usize),
    /// Where the heat and fuel have gone since it was made or loaded (`Budget`).
    pub budget: Budget,
    /// The heat released (W) and the soot's thermal emission (W, `soot_emission`), each
    /// averaged over the last `RADIANT_MEMORY` seconds or so (exponentially), for
    /// `radiated_share`.
    pub radiant: [f64; 2],
    /// The burning surfaces' cells: each cell's index, the direction out of the fuel and the
    /// surface's area in it, in cells' faces (`Fuel::sources`).
    sources: Vec<(usize, Vector3<f64>, f64)>,
    /// The cells inside the fuel, if it is a wall to the gas (`Fuel::solid`; empty if not).
    solid: Vec<bool>,
    /// How far alight each of a shape's burning surfaces' cells is (`lit`; empty for logs).
    lit: Vec<f64>,
    /// The cells within two of the solid, where the velocities are carried plainly (`advect`;
    /// empty if none).
    near_wall: Vec<bool>,
    /// The multigrid for the projection's preconditioner (`multigrid`), made at its first use.
    multigrid: std::sync::OnceLock<crate::fluid::pressure::Poisson>,
    noise: PerlinNoise,
}

impl Combustion {
    pub fn new(params: CombustionParams) -> Combustion {
        let (nx, ny, nz) = params.size;
        assert!(nx.is_power_of_two() && nz.is_power_of_two(), "combustion: the grid's x and z sizes must be powers of two");
        let h = params.cell;
        let half = Vector3::new(0.5, 0.5, 0.5);
        let centre = Field::new(nx, ny, nz, h, half);
        let mut oxygen = centre.clone();
        oxygen.data.iter_mut().for_each(|o| *o = 1.);
        let mut sim = Combustion {
            u: Field::new(nx, ny, nz, h, Vector3::new(0., 0.5, 0.5)),
            v: Field::new(nx, ny + 1, nz, h, Vector3::new(0.5, 0., 0.5)),
            w: Field::new(nx, ny, nz, h, Vector3::new(0.5, 0.5, 0.)),
            fuel: centre.clone(),
            oxygen,
            heat: centre.clone(),
            texture: (0..6).map(|_| centre.clone()).collect(),
            timing: [0.; 6],
            iterations: (0, 0),
            budget: Budget::default(),
            radiant: [0.; 2],
            smoke: centre.clone(),
            soot: centre,
            sources: vec![],
            solid: vec![],
            lit: vec![],
            near_wall: vec![],
            multigrid: std::sync::OnceLock::new(),
            noise: PerlinNoise::with_seed(params.seed),
            time: 0.,
            params,
        };
        // The burning surfaces.
        sim.sources = sim.params.fuel.sources(&sim.fuel, sim.corner());
        sim.solid = sim.params.fuel.solid(&sim.fuel, sim.corner());
        if matches!(sim.params.fuel, Fuel::Shape { .. }) {
            sim.lit = vec![0.; sim.sources.len()];
        }
        let field = &sim.fuel;
        let solid = &sim.solid;
        if !solid.is_empty() {
            let (si, sj, sk) = (nx as i64, ny as i64, nz as i64);
            sim.near_wall = (0..solid.len()).into_par_iter().map(|n| {
                let (i, j, k) = field.ijk(n);
                (-2..=2i64).any(|b| (j as i64 + b) >= 0 && (j as i64 + b) < sj && (-2..=2i64).any(|a| (-2..=2i64).any(|c| {
                    solid[field.idx(((i as i64 + a).rem_euclid(si)) as usize, (j as i64 + b) as usize, ((k as i64 + c).rem_euclid(sk)) as usize)]
                })))
            }).collect();
        }
        sim
    }

    /// The domain's corner in the fire's frame: the grid's origin.
    pub fn corner(&self) -> Vector3<f64> {
        let e = self.params.extent();
        Vector3::new(-0.5 * e.x, 0., -0.5 * e.z)
    }

    #[inline]
    fn velocity(&self, p: &Vector3<f64>) -> Vector3<f64> {
        Vector3::new(self.u.sample(p) + self.params.wind.x, self.v.sample(p), self.w.sample(p) + self.params.wind.z)
    }

    #[inline]
    fn trace(&self, p: &Vector3<f64>, dt: f64) -> Vector3<f64> {
        let mid = p - self.velocity(p) * (0.5 * dt);
        p - self.velocity(&mid) * dt
    }

    /// `f` carried along the flow for `dt` by MacCormack's method, clamped to the values the
    /// forward step interpolated between; `ground` keeps the first level at zero (the vertical
    /// velocity at the ground).
    fn advect(&self, f: &Field, dt: f64, ground: bool) -> Field {
        let fixed = |n: usize| ground && f.ijk(n).1 == 0;
        let mut forward = f.clone();
        let mut bounds = vec![(0., 0.); f.data.len()];
        forward.data.par_iter_mut().zip(bounds.par_iter_mut()).enumerate().for_each(|(n, (out, b))| {
            if fixed(n) {
                *out = 0.;
                return;
            }
            let (value, lo, hi) = f.sample_bounded(&self.trace(&f.position(n), dt));
            *out = value;
            *b = (lo, hi);
        });
        let mut result = forward.clone();
        result.data.par_iter_mut().enumerate().for_each(|(n, out)| {
            if fixed(n) {
                return;
            }
            let back = forward.sample(&self.trace(&f.position(n), -dt));
            let (lo, hi) = bounds[n];
            // Beside a solid fuel the velocities are carried plainly, semi-Lagrangian:
            // MacCormack's correction traces back into the walls.
            *out = if self.near_wall.get(n) == Some(&true) {
                forward.data[n]
            } else {
                (forward.data[n] + 0.5 * (f.data[n] - back)).clamp(lo, hi)
            };
        });
        result
    }

    /// Where each cell's centre came from over `dt`, and where it goes.
    fn traces(&self, f0: &Field, dt: f64) -> Vec<(Vector3<f64>, Vector3<f64>)> {
        (0..f0.data.len()).into_par_iter().map(|n| {
            let p = f0.position(n);
            (self.trace(&p, dt), self.trace(&p, -dt))
        }).collect()
    }

    /// The gas's density, fuel, oxygen, soot and smoke carried by the flow for `dt`, as a
    /// finite volume scheme: each cell's content changes only by what crosses its faces, so
    /// none is made or lost however sharp the flow (semi-Lagrangian advection, which looks
    /// each cell's value up where its gas came from, conserves nothing, and its sharper
    /// variant made a ball's fuel several times over by the flame sheet's strained eddies).
    /// Returns the fields' new values (fuel, oxygen, temperature above ambient, soot, smoke).
    ///
    /// The gas's density relative to ambient, m = T_a / T, is carried by its mass flux, m u
    /// across each face, and each species (a share by volume, f) by that flux times its share
    /// there, so a uniform mixture stays uniform. The reaction has already heated or cooled
    /// the gas where it is (`react`), which set the flow's divergence (the projection), so the
    /// gas's expansion is taken back out, each cell's content plus itself times the
    /// divergence (as advective transport, Dm/Dt = 0 but for the reaction): the mass the heat
    /// pushed out of a cell is in the flux to its neighbours, and the cell, already lighter,
    /// keeps what it holds. Across the whole domain the two cancel, the expansion being the
    /// reaction's change of density over the step (`react`).
    ///
    /// Values at the faces are the upwind cell's and its slope limited by van Leer's limiter
    /// (MUSCL), over steps of Heun's method (strong-stability preserving) short enough that
    /// the flow crosses at most `TRANSPORT_COURANT` of a cell; closed at the solid fuel's
    /// faces and the ground, open at the top (outflow, or ambient air flowing in), periodic
    /// across.
    fn transport(&self, dt: f64) -> [Field; 5] {
        let (nx, ny, nz) = self.params.size;
        let slab = nx * nz;
        let h = self.params.cell;
        let cells = nx * ny * nz;
        let wind = self.params.wind;
        let solid = |c: usize| self.solid.get(c) == Some(&true);
        let id = |i: usize, j: usize, k: usize| i + nx * (k + nz * j);
        // Each cell's faces' velocities, out of it positive on its upper faces: x, y and z,
        // lower then upper; zero where closed.
        let faces: Vec<[f64; 6]> = (0..cells).into_par_iter().map(|c| {
            if solid(c) {
                return [0.; 6];
            }
            let (i, j, k) = (c % nx, c / slab, (c / nx) % nz);
            let (ip, kp) = ((i + 1) % nx, (k + 1) % nz);
            let open = |d: usize| !solid(d);
            [
                if open(id((i + nx - 1) % nx, j, k)) { self.u.at(i, j, k) + wind.x } else { 0. },
                if open(id(ip, j, k)) { self.u.at(ip, j, k) + wind.x } else { 0. },
                if j > 0 && open(id(i, j - 1, k)) { self.v.at(i, j, k) } else { 0. },
                if j + 1 == ny || open(id(i, j + 1, k)) { self.v.at(i, j + 1, k) } else { 0. },
                if open(id(i, j, (k + nz - 1) % nz)) { self.w.at(i, j, k) + wind.z } else { 0. },
                if open(id(i, j, kp)) { self.w.at(i, j, kp) + wind.z } else { 0. },
            ]
        }).collect();
        let courant = faces.par_iter().map(|f| {
            (f[0].abs().max(f[1].abs()) + f[2].abs().max(f[3].abs()) + f[4].abs().max(f[5].abs())) * dt / h
        }).reduce(|| 0., f64::max);
        let steps = (courant / TRANSPORT_COURANT).ceil().max(1.) as usize;
        let tau = dt / steps as f64;
        // Primitives: density, then the species' shares.
        let mut state: Vec<[f64; 5]> = (0..cells).into_par_iter().map(|c| {
            let e = self.heat.data[c].max(0.);
            [AMBIENT / (AMBIENT + e), self.fuel.data[c], self.oxygen.data[c], self.soot.data[c], self.smoke.data[c]]
        }).collect();
        const AIR: [f64; 5] = [1., 0., 1., 0., 0.];
        let conserved = |p: &[f64; 5]| [p[0], p[0] * p[1], p[0] * p[2], p[0] * p[3], p[0] * p[4]];
        let primitive = |c: [f64; 5]| {
            let m = c[0].clamp(1e-3, 1.);
            [m, (c[1] / m).clamp(0., 1.), (c[2] / m).clamp(0., 1.), (c[3] / m).max(0.), (c[4] / m).max(0.)]
        };
        // What crosses a face at speed `un` from cell `a` (whose own neighbour beyond is `aa`)
        // to cell `b` (whose neighbour beyond is `bb`): None for a cell that is solid or
        // outside, outside the top being ambient air for `b`.
        let limited = |a: f64, b: f64| if a * b <= 0. { 0. } else { 2. * a * b / (a + b) };
        let flux = |un: f64, aa: Option<&[f64; 5]>, a: &[f64; 5], b: &[f64; 5], bb: Option<&[f64; 5]>| -> [f64; 5] {
            if un == 0. {
                return [0.; 5];
            }
            let (up, back, down) = if un > 0. { (a, aa, b) } else { (b, bb, a) };
            let mut face = *up;
            if let Some(back) = back {
                for (f, ((u, k), d)) in face.iter_mut().zip(up.iter().zip(back).zip(down)) {
                    *f = u + 0.5 * limited(u - k, d - u);
                }
            }
            let m = un * face[0].max(0.);
            [m, m * face[1], m * face[2], m * face[3], m * face[4]]
        };
        let rates = |state: &[[f64; 5]]| -> Vec<[f64; 5]> {
            let get = |c: usize| (!solid(c)).then(|| &state[c]);
            (0..cells).into_par_iter().map(|c| {
                if solid(c) {
                    return [0.; 5];
                }
                let (i, j, k) = (c % nx, c / slab, (c / nx) % nz);
                let f = &faces[c];
                let me = &state[c];
                let (xm, xp) = ((i + nx - 1) % nx, (i + 1) % nx);
                let (zm, zp) = ((k + nz - 1) % nz, (k + 1) % nz);
                let (xmm, xpp) = ((i + nx - 2) % nx, (i + 2) % nx);
                let (zmm, zpp) = ((k + nz - 2) % nz, (k + 2) % nz);
                let below = |d: usize| if j >= d { get(id(i, j - d, k)) } else { None };
                let above = |d: usize| if j + d < ny { get(id(i, j + d, k)) } else { None };
                let zero = [0.; 5];
                let side = |near: Option<&[f64; 5]>| *near.unwrap_or(me);
                // Lower faces (into this cell) and upper (out of it).
                let x0 = if f[0] == 0. { zero } else { flux(f[0], get(id(xmm, j, k)), &side(get(id(xm, j, k))), me, get(id(xp, j, k))) };
                let x1 = if f[1] == 0. { zero } else { flux(f[1], get(id(xm, j, k)), me, &side(get(id(xp, j, k))), get(id(xpp, j, k))) };
                let y0 = if f[2] == 0. { zero } else { flux(f[2], below(2), &side(below(1)), me, above(1)) };
                let y1 = if f[3] == 0. { zero } else if j + 1 == ny {
                    flux(f[3], below(1), me, &AIR, None)
                } else {
                    flux(f[3], below(1), me, &side(above(1)), above(2))
                };
                let z0 = if f[4] == 0. { zero } else { flux(f[4], get(id(i, j, zmm)), &side(get(id(i, j, zm))), me, get(id(i, j, zp))) };
                let z1 = if f[5] == 0. { zero } else { flux(f[5], get(id(i, j, zm)), me, &side(get(id(i, j, zp))), get(id(i, j, zpp))) };
                let divergence = (f[1] - f[0] + f[3] - f[2] + f[5] - f[4]) / h;
                let held = conserved(me);
                let mut out = [0.; 5];
                for q in 0..5 {
                    out[q] = (x0[q] - x1[q] + y0[q] - y1[q] + z0[q] - z1[q]) / h + held[q] * divergence;
                }
                out
            }).collect()
        };
        let advance = |p: &[f64; 5], r: &[f64; 5]| {
            let c = conserved(p);
            primitive([c[0] + tau * r[0], c[1] + tau * r[1], c[2] + tau * r[2], c[3] + tau * r[3], c[4] + tau * r[4]])
        };
        for _ in 0..steps {
            let k1 = rates(&state);
            let s1: Vec<[f64; 5]> = state.par_iter().zip(&k1).map(|(p, r)| advance(p, r)).collect();
            let k2 = rates(&s1);
            state = state.par_iter().zip(s1.par_iter().zip(&k2)).map(|(p0, (p1, r))| {
                let (c0, c2) = (conserved(p0), conserved(&advance(p1, r)));
                primitive([0.5 * (c0[0] + c2[0]), 0.5 * (c0[1] + c2[1]), 0.5 * (c0[2] + c2[2]), 0.5 * (c0[3] + c2[3]), 0.5 * (c0[4] + c2[4])])
            }).collect();
        }
        let field = |q: usize| Field { data: state.par_iter().map(|p| if q == 0 { AMBIENT * (1. / p[0] - 1.) } else { p[q] }).collect(), ..self.fuel.clone() };
        [field(1), field(2), field(0), field(3), field(4)]
    }

    /// The texture coordinates carried with the gas for `dt` (DD/Dt = -u: looked up where each
    /// cell's gas came from, `traced`, less the velocity), each set zeroed when its period comes
    /// round. Semi-Lagrangian: they only place noise, so their own smoothing doesn't matter.
    fn advect_texture(&self, traced: &[(Vector3<f64>, Vector3<f64>)], dt: f64) -> Vec<Field> {
        let period = self.params.texture_period;
        let renewed = |set: usize| {
            let cycle = |t: f64| (t / period + 0.5 * set as f64).floor();
            cycle(self.time + dt) > cycle(self.time)
        };
        let mut out: Vec<Field> = self.texture.iter().map(|f| Field::new(f.sx, f.sy, f.sz, f.h, f.offset)).collect();
        let live: Vec<usize> = (0..2).filter(|&set| !renewed(set)).collect();
        let values: Vec<[f64; 6]> = (0..self.fuel.data.len()).into_par_iter().map(|m| {
            let mut d = [0.; 6];
            if live.is_empty() {
                return d;
            }
            let from = &traced[m].0;
            let u = self.velocity(&self.fuel.position(m)) * dt;
            for &set in &live {
                for a in 0..3 {
                    d[3 * set + a] = self.texture[3 * set + a].sample(from) - u[a];
                }
            }
            d
        }).collect();
        for (n, f) in out.iter_mut().enumerate() {
            f.data.par_iter_mut().zip(&values).for_each(|(x, v)| *x = v[n]);
        }
        out
    }

    /// The two texture sets' weights now: each rising from 0 when renewed to 1 half a period
    /// later and back; their squares' sum is renormalised where they are used.
    pub fn texture_weights(&self) -> (f64, f64) {
        let w = |phase: f64| {
            let x = self.time / self.params.texture_period + phase;
            1. - (2. * (x - x.floor()) - 1.).abs()
        };
        (w(0.), w(0.5))
    }

    /// A step short enough that nothing crosses more than a cell and a half.
    pub fn stable_step(&self) -> f64 {
        let fastest = |f: &Field| f.data.par_iter().map(|v| v.abs()).reduce(|| 0., f64::max);
        let speed = (fastest(&self.u) + self.params.wind.x.abs()).max(fastest(&self.v)).max(fastest(&self.w) + self.params.wind.z.abs());
        self.params.max_step.min(1.5 * self.params.cell / speed.min(self.params.max_speed).max(1e-9))
    }

    pub fn step(&mut self, dt: f64) {
        let mut clock = web_time::Instant::now();
        let mut lap = |k: usize, timing: &mut [f64; 6]| {
            let now = web_time::Instant::now();
            timing[k] += (now - clock).as_secs_f64();
            clock = now;
        };
        let mut timing = self.timing;
        let (heat0, fuel0) = (self.heat_content(), self.fuel_volume());
        let (u, v, w) = (self.advect(&self.u, dt, false), self.advect(&self.v, dt, true), self.advect(&self.w, dt, false));
        lap(0, &mut timing);
        let traced = self.traces(&self.fuel, dt);
        let [mut fuel, mut oxygen, mut heat, mut soot, mut smoke] = self.transport(dt);
        // Inside a solid fuel: no gas, the wood as hot as the vapour it gives off.
        let wood = self.params.source_temperature - AMBIENT;
        for (n, _) in self.solid.iter().enumerate().filter(|(_, s)| **s) {
            (fuel.data[n], oxygen.data[n], heat.data[n], soot.data[n], smoke.data[n]) = (0., 0., wood, 0., 0.);
        }
        lap(1, &mut timing);
        let texture = self.advect_texture(&traced, dt);
        lap(2, &mut timing);
        (self.u, self.v, self.w, self.fuel, self.oxygen, self.heat, self.soot, self.smoke) = (u, v, w, fuel, oxygen, heat, soot, smoke);
        self.texture = texture;
        let mixed = self.mix(dt);
        let (heat1, fuel1) = (self.heat_content(), self.fuel_volume());
        self.budget.advected += heat1 - heat0;
        self.budget.fuel_advected += fuel1 - fuel0;
        let mut injected = vec![0.; self.fuel.data.len()];
        self.inject(dt, &mut injected);
        let (heat2, fuel2) = (self.heat_content(), self.fuel_volume());
        self.budget.injected += heat2 - heat1;
        self.budget.fuel_injected += fuel2 - fuel1;
        let mut expansion = self.react(dt);
        for ((e, i), m) in expansion.iter_mut().zip(&injected).zip(&mixed) {
            *e += i + m;
        }
        lap(3, &mut timing);
        self.forces(dt);
        let (heat3, fuel3) = (self.heat_content(), self.fuel_volume());
        self.sponge(dt);
        self.budget.sponged += heat3 - self.heat_content();
        self.budget.fuel_sponged += fuel3 - self.fuel_volume();
        self.budget.seconds += dt;
        self.far_field(&mut expansion);
        lap(4, &mut timing);
        self.project(&expansion);
        let most = self.params.max_speed;
        for f in [&mut self.u, &mut self.v, &mut self.w] {
            f.data.par_iter_mut().for_each(|x| *x = x.clamp(-most, most));
        }
        lap(5, &mut timing);
        self.timing = timing;
        self.time += dt;
    }

    /// Each cell's eddy viscosity, m²/s: Smagorinsky's (C_s Δ)² |S|, |S| = √(2 S:S) from the
    /// resolved strain at the cells' centres, times `subgrid`; none in a solid fuel.
    fn eddy_viscosity(&self) -> Vec<f64> {
        let (nx, ny, nz) = self.params.size;
        let h = self.params.cell;
        let scale = self.params.subgrid * (SMAGORINSKY * h).powi(2);
        let c: Field = Field::new(nx, ny, nz, h, Vector3::zeros());
        let centre = |i: i64, j: usize, k: i64| {
            let (i0, k0) = (i.rem_euclid(nx as i64) as usize, k.rem_euclid(nz as i64) as usize);
            let (i1, k1) = ((i0 + 1) % nx, (k0 + 1) % nz);
            Vector3::new(
                0.5 * (self.u.at(i0, j, k0) + self.u.at(i1, j, k0)),
                0.5 * (self.v.at(i0, j, k0) + self.v.at(i0, j + 1, k0)),
                0.5 * (self.w.at(i0, j, k0) + self.w.at(i0, j, k1)),
            )
        };
        (0..nx * ny * nz).into_par_iter().map(|n| {
            if scale <= 0. || self.solid.get(n) == Some(&true) {
                return 0.;
            }
            let (i, j, k) = c.ijk(n);
            let (i, k) = (i as i64, k as i64);
            let (up, down) = ((j + 1).min(ny - 1), j.saturating_sub(1));
            let ddx = (centre(i + 1, j, k) - centre(i - 1, j, k)) / (2. * h);
            let ddy = (centre(i, up, k) - centre(i, down, k)) / ((up - down) as f64 * h);
            let ddz = (centre(i, j, k + 1) - centre(i, j, k - 1)) / (2. * h);
            let grad = crate::na::Matrix3::from_columns(&[ddx, ddy, ddz]);
            let s = (grad + grad.transpose()) * 0.5;
            scale * (2. * s.norm_squared()).sqrt()
        }).collect()
    }

    /// The mixing by eddies finer than the grid, over `dt`: as large-eddy simulations model it,
    /// the momentum diffused by Smagorinsky's eddy viscosity ν_t (`eddy_viscosity`), and heat
    /// and the species by ν_t over the turbulent Schmidt number, the gas's density weighting
    /// each face's flux (ρ D ∇Y, ρ c_p D ∇T, at constant pressure ρ T being constant), so none
    /// is made or lost. The grid resolves a fire's large eddies only coarsely, and its gas mixed
    /// with the air too little: the flames ran too tall, and the plume above too hot and too
    /// fast (`plume_of_a_scene` against Heskestad's and McCaffrey's). Returns the expansion of
    /// the gas heated or cooled, per second (as `react`'s), for the projection.
    fn mix(&mut self, dt: f64) -> Vec<f64> {
        let (nx, ny, nz) = self.params.size;
        let cells = nx * ny * nz;
        if self.params.subgrid <= 0. {
            return vec![0.; cells];
        }
        let slab = nx * nz;
        let h = self.params.cell;
        let nu = self.eddy_viscosity();
        let solid = |c: usize| self.solid.get(c) == Some(&true);
        let id = |i: usize, j: usize, k: usize| i + nx * (k + nz * j);
        // Each cell's open neighbours, but solid fuels' and those beyond the ground and top.
        let neighbours = |c: usize| -> [Option<usize>; 6] {
            let (i, j, k) = (c % nx, c / slab, (c / nx) % nz);
            let open = |d: usize| (!solid(d)).then_some(d);
            [
                open(id((i + nx - 1) % nx, j, k)), open(id((i + 1) % nx, j, k)),
                if j > 0 { open(id(i, j - 1, k)) } else { None },
                if j + 1 < ny { open(id(i, j + 1, k)) } else { None },
                open(id(i, j, (k + nz - 1) % nz)), open(id(i, j, (k + 1) % nz)),
            ]
        };
        // Scalars: each face's conductance ρ_f D_f / h², shared by both cells, over the cell's
        // own density for its change.
        let density: Vec<f64> = self.heat.data.iter().map(|e| AMBIENT / (AMBIENT + e.max(0.))).collect();
        let links: Vec<[(usize, f64); 6]> = (0..cells).into_par_iter().map(|c| {
            let mut out = [(c, 0.); 6];
            if solid(c) {
                return out;
            }
            for (o, d) in out.iter_mut().zip(neighbours(c)) {
                if let Some(d) = d {
                    let g = 0.5 * (density[c] + density[d]) * 0.5 * (nu[c] + nu[d]) / TURBULENT_SCHMIDT / (h * h);
                    *o = (d, g / density[c]);
                }
            }
            out
        }).collect();
        let stiffest = links.par_iter().map(|l| l.iter().map(|x| x.1).sum::<f64>()).reduce(|| 0., f64::max);
        let steps = (stiffest * dt / MIX_STABILITY).ceil().max(1.) as usize;
        let tau = dt / steps as f64;
        let diffuse = |f: &mut Field| {
            for _ in 0..steps {
                let next: Vec<f64> = (0..cells).into_par_iter().map(|c| {
                    let x = f.data[c];
                    x + tau * links[c].iter().map(|&(d, g)| g * (f.data[d] - x)).sum::<f64>()
                }).collect();
                f.data = next;
            }
        };
        let before = self.heat.data.clone();
        for f in [&mut self.fuel, &mut self.oxygen, &mut self.soot, &mut self.smoke, &mut self.heat] {
            diffuse(f);
        }
        let expansion = before.iter().zip(&self.heat.data).map(|(a, b)| (b - a) / dt / (AMBIENT + b.max(0.))).collect();
        // Momentum: each velocity's Laplacian times the viscosity at its face, the two cells'
        // either side; free slip at the ground, the top and the solid fuel.
        let face_nu = |a: usize, b: usize| if solid(a) || solid(b) { 0. } else { 0.5 * (nu[a] + nu[b]) };
        let stiffest = nu.par_iter().cloned().reduce(|| 0., f64::max) * 6. / (h * h);
        let steps = (stiffest * dt / MIX_STABILITY).ceil().max(1.) as usize;
        let tau = dt / steps as f64;
        // A face's viscosity and its neighbours in its own field (x, y and z, lower then upper).
        let smooth = |f: &mut Field, axis: usize| {
            let (sx, sy, sz) = (f.sx, f.sy, f.sz);
            let fid = |i: usize, j: usize, k: usize| i + sx * (k + sz * j);
            let rule: Vec<(f64, [Option<usize>; 6])> = (0..f.data.len()).into_par_iter().map(|n| {
                let (i, j, k) = (n % sx, n / (sx * sz), (n / sx) % sz);
                let v = match axis {
                    0 => face_nu(id((i + nx - 1) % nx, j, k), id(i, j, k)),
                    1 if j == 0 || j == ny => 0.,
                    1 => face_nu(id(i, j - 1, k), id(i, j, k)),
                    _ => face_nu(id(i, j, (k + nz - 1) % nz), id(i, j, k)),
                };
                (v, [
                    Some(fid((i + sx - 1) % sx, j, k)), Some(fid((i + 1) % sx, j, k)),
                    (j > 0).then(|| fid(i, j - 1, k)), (j + 1 < sy).then(|| fid(i, j + 1, k)),
                    Some(fid(i, j, (k + sz - 1) % sz)), Some(fid(i, j, (k + 1) % sz)),
                ])
            }).collect();
            for _ in 0..steps {
                let next: Vec<f64> = (0..f.data.len()).into_par_iter().map(|n| {
                    let (v, near) = &rule[n];
                    let x = f.data[n];
                    if *v == 0. {
                        return x;
                    }
                    x + tau * v / (h * h) * near.iter().flatten().map(|&m| f.data[m] - x).sum::<f64>()
                }).collect();
                f.data = next;
            }
        };
        smooth(&mut self.u, 0);
        smooth(&mut self.v, 1);
        smooth(&mut self.w, 2);
        expansion
    }

    /// No flow into or out of a solid fuel: its cells' faces closed. The projection, by
    /// Fourier modes, can't hold walls inside the domain; closing them after it leaves the flow
    /// a little off divergence-free beside them, which the next step's projection takes up, and
    /// the gas goes round the fuel rather than through it.
    fn walls(&mut self) {
        if self.solid.is_empty() {
            return;
        }
        let (nx, ny, nz) = self.params.size;
        let solid = |i: usize, j: usize, k: usize| self.solid[self.fuel.idx(i, j, k)];
        let closed = |f: &mut Field, shut: &dyn Fn(usize, usize, usize) -> bool| {
            let (sx, sy, sz) = (f.sx, f.sy, f.sz);
            for j in 0..sy {
                for k in 0..sz {
                    for i in 0..sx {
                        if shut(i, j, k) {
                            let n = f.idx(i, j, k);
                            f.data[n] = 0.;
                        }
                    }
                }
            }
        };
        // A face between cells is shut if either is solid (x and z wrap, y has the ground and
        // the top beyond its cells).
        closed(&mut self.u, &|i, j, k| solid(i, j, k) || solid((i + nx - 1) % nx, j, k));
        closed(&mut self.w, &|i, j, k| solid(i, j, k) || solid(i, j, (k + nz - 1) % nz));
        closed(&mut self.v, &|i, j, k| (j < ny && solid(i, j, k)) || (j > 0 && solid(i, j - 1, k)));
    }

    /// The surfaces give off fuel, hot, where they are flaming now: `blowing` m/s of vapour
    /// through each surface cell's face, mixed into the cell, the volume it adds pushed out by
    /// the flow (added to the divergence `target`).
    ///
    /// A shape's surface gives it off as fast as the flame heats it (`flame_driven`), the
    /// logs' where their patches flame.
    /// The temperature of the gas in the layer off a surface at `at` facing `out`, K: its mean
    /// by heat (the density deficit, which mixes by volume) over `FLAME_REACH`, or two cells if
    /// they are coarser, read at `LAYER_SAMPLES` points evenly over it.
    fn flame_layer(&self, at: &Vector3<f64>, out: &Vector3<f64>) -> f64 {
        let depth = FLAME_REACH.max(2. * self.params.cell);
        let q = (1..=LAYER_SAMPLES).map(|k| {
            let e = self.heat.sample(&(at + out * (depth * k as f64 / LAYER_SAMPLES as f64))).max(0.);
            e / (AMBIENT + e)
        }).sum::<f64>() / LAYER_SAMPLES as f64;
        AMBIENT / (1. - q.min(0.999))
    }

    fn inject(&mut self, dt: f64, target: &mut [f64]) {
        let p = &self.params;
        let corner = self.corner();
        // The vapour's volume per step, as a share of a cell's.
        let gain = p.blowing * dt / p.cell;
        let source_heat = p.source_temperature - AMBIENT;
        let t = self.time;
        let driven = matches!(p.fuel, Fuel::Shape { .. });
        let flaming: Vec<(f64, f64)> = self.sources.par_iter().enumerate().map(|(m, (n, out, _))| {
            let at = self.fuel.position(*n);
            let x = (at + corner) / p.patch;
            // Patches wandering over the wood, and flaring.
            let f = 0.5 + 0.5 * self.noise.fbm(x.x, x.y + 0.3 * t, x.z + 0.5 * t, 2, 0.5, 2.0) * 1.6;
            let patches = smoothstep(1. - p.coverage - 0.1, 1. - p.coverage + 0.1, f);
            if !driven {
                return (patches, 0.);
            }
            // The flame's heat reaching the surface.
            let alight = lit(self.lit[m], dt, wall_flux(self.flame_layer(&at, out), p.burns.surface_temperature), p.burns.full_flux());
            (flame_driven(patches, p.coverage, alight), alight)
        }).collect();
        if driven {
            self.lit = flaming.iter().map(|f| f.1).collect();
        }
        let flaming = flaming.into_iter().map(|f| f.0);
        for ((n, _, area), f) in self.sources.iter().zip(flaming) {
            if f <= 0. {
                continue;
            }
            let n = *n;
            let add = gain * f * area;
            self.fuel.data[n] = (self.fuel.data[n] + add) / (1. + add);
            self.oxygen.data[n] /= 1. + add;
            self.soot.data[n] /= 1. + add;
            self.smoke.data[n] /= 1. + add;
            // A shape's surface gives off its vapour at its own temperature however slowly;
            // the logs' patches cool as they stop flaming.
            self.heat.data[n] = self.heat.data[n].max(if driven { source_heat } else { source_heat * f });
            target[n] += add / dt;
        }
    }

    /// Burns fuel in oxygen, forms and burns soot, and radiates heat; returns the flow's
    /// divergence at each cell, (1/T) DT/Dt from these.
    /// Each cell's reaction rate, per second: the chemistry's `burn_rate`, or where the fuel
    /// and air in a cell aren't yet mixed below the grid, the rate at which they are mixed,
    /// 1/τ_mix (`mixing_limited`). A 2 cm cell holding both doesn't hold them mixed: they meet
    /// in pockets eddies stir together, so burning every cell's at once, as a fast reaction
    /// does, burned the campfire's fuel within 0.2 m of the logs, its flames half the height
    /// of Heskestad's. After FDS's eddy dissipation concept (K. McGrattan et al., "Fire Dynamics
    /// Simulator Technical Reference Guide", NIST SP 1018, 6th ed., ch. 5): τ_mix the shorter
    /// of the sub-grid eddies' turnover, C_u Δ² / ν_t (C_u 0.4, ν_t the Smagorinsky viscosity),
    /// and the time buoyancy takes to stir a cell Δ across, √(2Δ / g); so on finer cells the
    /// reaction is faster, as the mixing they resolve leaves less below them.
    fn mixing_rates(&self) -> Vec<f64> {
        let p = &self.params;
        if !p.mixing_limited {
            return vec![p.burn_rate; self.fuel.data.len()];
        }
        let h = p.cell;
        let buoyant = (2. * h / 9.81).sqrt();
        let nu = if p.subgrid > 0. { self.eddy_viscosity() } else { vec![0.; self.fuel.data.len()] };
        let mut rates: Vec<f64> = nu.par_iter().map(|nu| {
            let eddies = if *nu > 0. { MIXING_CONSTANT * h * h / nu } else { f64::INFINITY };
            p.burn_rate.min(1. / eddies.min(buoyant))
        }).collect();
        // At the wood the vapour burns in a sheet millimetres off it, fed by diffusion through
        // the layer it blows off (Drysdale ch. 5), far finer and quicker than the grid's
        // eddies: limited there, the flames stood off the logs, their base a dark gap.
        if p.attached {
            for (n, _, _) in &self.sources {
                rates[*n] = p.burn_rate;
            }
        }
        rates
    }

    /// Each cell's soot temperature, K, in the simulation's order: the temperature its soot's
    /// thermal emission (`soot_emission`, as T⁵) would have at one temperature, over the pockets
    /// of gas finer than the cell, as flamelet models of non-premixed flames find it (Peters,
    /// "Turbulent Combustion", ch. 3). Each cell's mixture fraction Z, its share of gas that
    /// came from the fuel, is conserved by burning: (s f - o + 1) / (s + 1), from 0 in air to 1
    /// in fuel vapour, stoichiometric at Z_st = 1 / (s + 1). Its spread within the cell is a
    /// presumed β distribution (`Pockets`) whose variance is the larger of the
    /// resolved gradient's across the cell, Δ² |∇Z|² / 12, and what fuel and oxygen still
    /// standing side by side say of it: unburned, they were never mixed, a share r =
    /// min(f, o / s) / min(Z, (1 - Z) / s) of the most Z(1 - Z), 0 where mixing has let one
    /// burn the other out. Each pocket is at the Burke-Schumann temperature of its Z, peaking
    /// at the heat of burning a stoichiometric mixture, scaled down so the pockets' mean is the
    /// cell's (what it has lost by radiating and mixing with air shared by all), and the soot
    /// lies where unburned fuel stays hot (Z above Z_st, as `react` forms it). Where no pocket
    /// holds soot by this, the cell's mean.
    pub fn soot_temperatures(&self) -> Vec<f64> {
        let p = &self.params;
        let mean = |n: usize| AMBIENT + self.heat.data[n].max(0.);
        if !p.subgrid_temperature {
            return (0..self.fuel.data.len()).into_par_iter().map(mean).collect();
        }
        let adiabatic = p.heat / (p.stoichiometry + 1.);
        self.mixture().into_par_iter().enumerate().map(|(n, (z, variance))| {
            let t = mean(n);
            if variance < 0. {
                return t;
            }
            Pockets::new(z, variance, t - AMBIENT, adiabatic, p.stoichiometry).and_then(|k| k.soot_temperature()).unwrap_or(t)
        }).collect()
    }

    /// Each cell's mixture fraction and its variance within the cell (`soot_temperatures`), in
    /// the simulation's order; the variance -1 where the cell is wood, or cool and sootless.
    fn mixture(&self) -> Vec<(f64, f64)> {
        let p = &self.params;
        let cells = self.fuel.data.len();
        let (nx, ny, nz) = p.size;
        let s = p.stoichiometry;
        let z: Vec<f64> = self.fuel.data.par_iter().zip(&self.oxygen.data)
            .map(|(f, o)| ((s * f.max(0.) - o.clamp(0., 1.) + 1.) / (s + 1.)).clamp(0., 1.)).collect();
        let solid = |n: usize| self.solid.get(n) == Some(&true);
        let slab = nx * nz;
        (0..cells).into_par_iter().map(|n| {
            let t = AMBIENT + self.heat.data[n].max(0.);
            if solid(n) || (t < 900. && self.soot.data[n] <= 0.) {
                return (z[n], -1.);
            }
            let (i, j, k) = ((n % slab) % nx, n / slab, (n % slab) / nx);
            // A neighbour's Z, or the cell's own where the neighbour is wood.
            let at = |m: usize| if solid(m) { z[n] } else { z[m] };
            let (l, r) = ((i + nx - 1) % nx + nx * k + slab * j, (i + 1) % nx + nx * k + slab * j);
            let (b, f) = (i + nx * ((k + nz - 1) % nz) + slab * j, i + nx * ((k + 1) % nz) + slab * j);
            let (d, u) = (i + nx * k + slab * j.saturating_sub(1), i + nx * k + slab * (j + 1).min(ny - 1));
            let dx = (at(r) - at(l)) * 0.5;
            let dz = (at(f) - at(b)) * 0.5;
            let dy = if d == u { 0. } else { (at(u) - at(d)) / ((u - d) / slab) as f64 };
            let resolved = (dx * dx + dy * dy + dz * dz) / 12.;
            let zn = z[n];
            let (fuel, oxygen) = (self.fuel.data[n].max(0.), self.oxygen.data[n].clamp(0., 1.));
            let most = zn.min((1. - zn) / s);
            let unmixed = if most > 1e-6 { (fuel.min(oxygen / s) / most).min(1.) } else { 0. };
            (zn, resolved.max(unmixed * zn * (1. - zn)))
        }).collect()
    }

    fn react(&mut self, dt: f64) -> Vec<f64> {
        let p = self.params.clone();
        let rates = self.mixing_rates();
        let soot_kelvin = self.soot_temperatures();
        let (fuel, oxygen, heat, soot, smoke) = (&mut self.fuel.data, &mut self.oxygen.data, &mut self.heat.data, &mut self.soot.data, &mut self.smoke.data);
        // The smoke made per unit of fuel's share burned, g/m³ at ambient: the heat it releases
        // per m³ (ρ_a c_p times its rise) over the heat of combustion, times the yield.
        let smoke_per_burned = p.burns.smoke_yield * AIR_HEAT_CAPACITY * p.heat / p.burns.heat_of_combustion * 1e3;
        let chunk = self.params.size.0 * self.params.size.2;
        // Each slab's divergence, and its part of the budget: heat released, radiated and
        // entrained, fuel burned and entrained.
        let slabs: Vec<(Vec<f64>, [f64; 6])> = fuel.par_chunks_mut(chunk).zip(oxygen.par_chunks_mut(chunk)).zip(heat.par_chunks_mut(chunk)).zip(soot.par_chunks_mut(chunk)).zip(smoke.par_chunks_mut(chunk)).zip(rates.par_chunks(chunk)).zip(soot_kelvin.par_chunks(chunk))
            .map(|((((((fs, os), es), ss), ks), rs), sts)| {
            let mut sums = [0.; 6];
            let out = fs.iter_mut().zip(os.iter_mut()).zip(es.iter_mut()).zip(ss.iter_mut()).zip(ks.iter_mut()).zip(rs).zip(sts).map(|((((((f, o), e), s), k), rate), st)| {
                let t = AMBIENT + *e;
                // The soot's pockets' temperature (`soot_temperatures`), raised as the cell is.
                let before = t;
                let mut raised = 0.;
                if t > p.ignition && *f > 0. && *o > 0. {
                    let r = (1. - (-rate * dt).exp()) * f.min(*o / p.stoichiometry);
                    *f -= r;
                    *o -= r * p.stoichiometry;
                    // Measured as given off by the fire (it escapes the flames' tips, as the
                    // grid's soot, which burns out there, doesn't).
                    *k += r * smoke_per_burned;
                    raised = r * p.heat;
                    *e += raised;
                    sums[3] += r;
                    // The heat given the gas that burned, by its mass (it then expands, its
                    // volume carried off by the flow's divergence).
                    sums[0] += heat_capacity(t) * raised;
                }
                let t = AMBIENT + *e;
                let hot = st + (t - before);
                // Soot forms in hot fuel and burns in hot oxygen: at the temperature of the
                // pockets it is in, where they are hotter than the cell, as at the flame's edge.
                *s += p.soot_formation * *f * smoothstep(1100., 1600., hot) * dt;
                *s *= (-p.soot_oxidation * *o * smoothstep(1200., 1700., hot) * dt).exp();
                // What the soot radiates, W/m³, where it is thin (net of what the room's
                // walls give it back).
                let radiating = s.max(0.) * p.burns.soot_volume * (soot_emission(hot) - soot_emission(AMBIENT)).max(0.);
                // Air finer than the grid mixes in.
                // A share of ambient air: fuel and soot diluted, oxygen restored.
                let mixed = 1. - (-p.entrainment * dt).exp();
                sums[4] += f.max(0.) * mixed;
                *f *= 1. - mixed;
                *s *= 1. - mixed;
                *k *= 1. - mixed;
                *o += (1. - *o) * mixed;
                // Radiated away by the soot, from the heat the cell holds, and by the gas (as T³
                // times the excess, a linearised T⁴ loss): the gas contracts as it cools.
                let content = |e: f64| heat_capacity(AMBIENT + e.max(0.)) * e.max(0.);
                let by_soot = if *e > 1e-9 { radiating / (heat_capacity(t) * *e) } else { 0. };
                let gas = p.cooling * (t / 1800.).powi(3);
                let lost = *e * (1. - (-(gas + by_soot) * dt).exp());
                sums[1] += heat_capacity(t) * lost;
                // The soot's part of it: no more than the cell holds, where its hottest pockets
                // would radiate faster than the cell's heat lasts.
                if by_soot > 0. {
                    sums[5] += heat_capacity(t) * lost * by_soot / (gas + by_soot) / dt;
                }
                *e -= lost;
                let cooled = content(*e);
                // Diluted by the air mixing in (which mixing at constant pressure leaves the
                // volume as it was).
                *e *= 1. - mixed;
                sums[2] += cooled - content(*e);
                (raised - lost) / dt / t
            }).collect();
            (out, sums)
        }).collect();
        let v = self.params.cell.powi(3);
        let mut expansion = Vec::with_capacity(fuel.len());
        let (mut released, mut glow) = (0., 0.);
        for (out, sums) in slabs {
            expansion.extend(out);
            released += sums[0] * v / dt;
            glow += sums[5] * v;
            self.budget.released += sums[0] * v;
            self.budget.radiated += sums[1] * v;
            self.budget.entrained += sums[2] * v;
            self.budget.fuel_burned += sums[3] * v;
            self.budget.fuel_entrained += sums[4] * v;
        }
        let remember = 1. - (-dt / RADIANT_MEMORY).exp();
        for (r, now) in self.radiant.iter_mut().zip([released, glow]) {
            *r += (now - *r) * remember;
        }
        expansion
    }

    /// Buoyancy and vorticity confinement.
    fn forces(&mut self, dt: f64) {
        let (nx, ny, nz) = self.params.size;
        let slab = nx * nz;
        let h = self.params.cell;
        let lift = G * self.params.buoyancy / AMBIENT;
        let calm = (-self.params.drag * dt).exp();
        for f in [&mut self.u, &mut self.v, &mut self.w] {
            f.data.par_iter_mut().for_each(|x| *x *= calm);
        }
        let eps = self.params.vorticity;
        let c: Field = Field::new(nx, ny, nz, h, Vector3::zeros());
        let centre = |i: i64, j: usize, k: i64| {
            let (i0, k0) = (i.rem_euclid(nx as i64) as usize, k.rem_euclid(nz as i64) as usize);
            let (i1, k1) = ((i0 + 1) % nx, (k0 + 1) % nz);
            Vector3::new(
                0.5 * (self.u.at(i0, j, k0) + self.u.at(i1, j, k0)),
                0.5 * (self.v.at(i0, j, k0) + self.v.at(i0, j + 1, k0)),
                0.5 * (self.w.at(i0, j, k0) + self.w.at(i0, j, k1)),
            )
        };
        let up = |j: usize| (j + 1).min(ny - 1);
        let down = |j: usize| j.saturating_sub(1);
        let omega: Vec<Vector3<f64>> = (0..nx * ny * nz).into_par_iter().map(|n| {
            let (i, j, k) = c.ijk(n);
            let (i, k) = (i as i64, k as i64);
            let dy = (up(j) - down(j)) as f64 * h;
            let ddx = (centre(i + 1, j, k) - centre(i - 1, j, k)) / (2. * h);
            let ddy = (centre(i, up(j), k) - centre(i, down(j), k)) / dy;
            let ddz = (centre(i, j, k + 1) - centre(i, j, k - 1)) / (2. * h);
            Vector3::new(ddy.z - ddz.y, ddz.x - ddx.z, ddx.y - ddy.x)
        }).collect();
        let mag = |i: i64, j: usize, k: i64| omega[c.idx(i.rem_euclid(nx as i64) as usize, j, k.rem_euclid(nz as i64) as usize)].norm();
        let confinement: Vec<Vector3<f64>> = (0..nx * ny * nz).into_par_iter().map(|n| {
            let (i, j, k) = c.ijk(n);
            let (i, k) = (i as i64, k as i64);
            let dy = (up(j) - down(j)) as f64 * h;
            let grad = Vector3::new(
                (mag(i + 1, j, k) - mag(i - 1, j, k)) / (2. * h),
                (mag(i, up(j), k) - mag(i, down(j), k)) / dy,
                (mag(i, j, k + 1) - mag(i, j, k - 1)) / (2. * h),
            );
            let norm = grad.norm();
            if norm < 1e-12 {
                return Vector3::zeros();
            }
            (grad / norm).cross(&omega[n]) * (eps * h)
        }).collect();
        let at = |i: usize, j: usize, k: usize| i + nx * (k + nz * j);
        self.u.data.par_iter_mut().enumerate().for_each(|(n, u)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            *u += dt * 0.5 * (confinement[at((i + nx - 1) % nx, j, k)].x + confinement[at(i, j, k)].x);
        });
        self.w.data.par_iter_mut().enumerate().for_each(|(n, w)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            *w += dt * 0.5 * (confinement[at(i, j, (k + nz - 1) % nz)].z + confinement[at(i, j, k)].z);
        });
        let heat = &self.heat.data;
        self.v.data.par_iter_mut().enumerate().for_each(|(n, v)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            if j == 0 {
                return;
            }
            let b = at(i, j.min(ny - 1), k);
            let a = at(i, j - 1, k);
            *v += dt * (lift * 0.5 * (heat[a] + heat[b]) + 0.5 * (confinement[a].y + confinement[b].y));
        });
    }

    /// Round the sides and over the top, the air returns to ambient: so the periodic domain
    /// draws fresh air in at the sides, and what leaves at the top is gone.
    fn sponge(&mut self, dt: f64) {
        let (nx, ny, nz) = self.params.size;
        let slab = nx * nz;
        let edge = side;
        let top = (ny as f64 * 0.8) as usize;
        let rate = 30.;
        let keep: Vec<f64> = (0..nx * ny * nz).into_par_iter().map(|n| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            let up = if j >= top { (j - top + 1) as f64 / (ny - top) as f64 } else { 0. };
            let s = edge(i, nx).max(edge(k, nz)).max(up);
            (-rate * s * dt).exp()
        }).collect();
        for (f, ambient) in [(&mut self.fuel, 0.), (&mut self.oxygen, 1.), (&mut self.heat, 0.), (&mut self.soot, 0.), (&mut self.smoke, 0.)] {
            f.data.par_iter_mut().zip(&keep).for_each(|(x, k)| *x = ambient + (*x - ambient) * k);
        }
        // Sideways flow calmed at the sides (the top must let the plume out).
        for f in [&mut self.u, &mut self.w] {
            f.data.par_iter_mut().enumerate().for_each(|(n, x)| {
                let (i, k) = (n % nx, (n / nx) % nz);
                *x *= (-rate * edge(i, nx).max(edge(k, nz)) * dt).exp();
            });
        }
    }

    /// Air drawn in from beyond the domain. The domain is periodic across the ground and closed
    /// below, so without this all the gas the plume lifts must come down again inside it, and
    /// does, down the plume's axis (a downdraft of 2 m/s that spread the flames over the
    /// ground). A real fire draws its air from far off, sideways: here each layer's sides (the
    /// sponge) give off as much air as the plume's upward flux (through its hot cells) gains
    /// across the layer, less what the layer's expansion already gives, so the plume's flux is
    /// supplied from the sides and leaves at the top.
    fn far_field(&self, target: &mut [f64]) {
        let (nx, ny, nz) = self.params.size;
        let slab = nx * nz;
        let h = self.params.cell;
        let top = (ny as f64 * 0.8) as usize;
        let heat = &self.heat.data;
        let up: Vec<f64> = (0..top).into_par_iter().map(|j| (0..slab).map(|m| {
            let n = j * slab + m;
            let hot = if j > 0 { 0.5 * (heat[n] + heat[n - slab]) } else { heat[n] };
            if hot > 50. { self.v.data[n].max(0.) } else { 0. }
        }).sum::<f64>() * h * h).collect();
        let weight: Vec<f64> = (0..slab).map(|m| side(m % nx, nx).max(side(m / nx, nz))).collect();
        let total: f64 = weight.iter().sum();
        let mut flux = 0.;
        for j in 0..top - 1 {
            let layer = &mut target[j * slab..(j + 1) * slab];
            let natural = flux + layer.iter().sum::<f64>() * h * h * h;
            let wanted = natural.max(up[j + 1]);
            let source = (wanted - natural) / (total * h * h * h);
            for (t, w) in layer.iter_mut().zip(&weight) {
                *t += source * w;
            }
            flux = wanted;
        }
    }

    /// Makes the flow's divergence `target`: subtracts the gradient of φ, where
    /// ∇²φ = ∇·u - target. Periodic in x and z (by Fourier modes), no flow through the ground,
    /// and φ zero above the top, which lets the gas out. With a solid fuel, no flow through its
    /// faces either (`project_walled`).
    fn project(&mut self, target: &[f64]) {
        if !self.solid.is_empty() || self.params.variable_density {
            return self.project_walled(target);
        }
        let rhs: Vec<f64> = self.divergence().iter().zip(target).map(|(d, t)| d - t).collect();
        let phi = self.poisson(&rhs);
        self.subtract_gradient(&phi, None);
    }

    /// Each face's 1/ρ relative to the ambient air's, by the mean of the density either side
    /// (`variable_density`; 1 without it), and zero where the face is closed by the solid fuel
    /// or the ground: on the u, v and w faces as the velocities are laid out. The top faces
    /// take their cell's.
    fn face_weights(&self) -> [Vec<f64>; 3] {
        let (nx, ny, nz) = self.params.size;
        let slab = nx * nz;
        let varying = self.params.variable_density;
        let density = |c: usize| if varying { AMBIENT / (AMBIENT + self.heat.data[c].max(0.)) } else { 1. };
        let solid = |c: usize| self.solid.get(c) == Some(&true);
        let between = |a: usize, b: usize| if solid(a) || solid(b) { 0. } else { 2. / (density(a) + density(b)) };
        let id = |i: usize, j: usize, k: usize| i + nx * (k + nz * j);
        let u = (0..self.u.data.len()).into_par_iter().map(|n| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            between(id((i + nx - 1) % nx, j, k), id(i, j, k))
        }).collect();
        let w = (0..self.w.data.len()).into_par_iter().map(|n| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            between(id(i, j, (k + nz - 1) % nz), id(i, j, k))
        }).collect();
        let v = (0..self.v.data.len()).into_par_iter().map(|n| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            match j {
                0 => 0.,
                j if j == ny => { let c = id(i, ny - 1, k); if solid(c) { 0. } else { 1. / density(c) } },
                j => between(id(i, j - 1, k), id(i, j, k)),
            }
        }).collect();
        [u, v, w]
    }

    /// φ where ∇²φ = `rhs`, with the domain's boundaries (`project`) and no walls.
    fn poisson(&self, rhs: &[f64]) -> Vec<f64> {
        let (nx, ny, nz) = self.params.size;
        let slab = nx * nz;
        let h = self.params.cell;
        let mut spectrum: Vec<Complex<f64>> = rhs.par_iter().map(|r| Complex::new(*r, 0.)).collect();
        spectrum.par_chunks_mut(slab).for_each(|s| crate::glare::fft2d(s, nx, nz, false));
        let columns: Vec<Vec<Complex<f64>>> = (0..slab).into_par_iter().map(|m| {
            let (a, b) = (m % nx, m / nx);
            let lambda = (2. * (std::f64::consts::TAU * a as f64 / nx as f64).cos() - 2.
                + 2. * (std::f64::consts::TAU * b as f64 / nz as f64).cos() - 2.) / (h * h);
            let rhs: Vec<Complex<f64>> = (0..ny).map(|j| spectrum[j * slab + m]).collect();
            solve_open_column(&rhs, lambda, h)
        }).collect();
        let norm = 1. / slab as f64;
        spectrum.par_chunks_mut(slab).enumerate().for_each(|(j, s)| {
            for (m, c) in s.iter_mut().enumerate() {
                *c = columns[m][j];
            }
            crate::glare::fft2d(s, nx, nz, true);
            for c in s.iter_mut() {
                *c *= norm;
            }
        });
        spectrum.into_iter().map(|c| c.re).collect()
    }

    /// Subtracts φ's gradient from the flow on the cells' faces, times each face's weight
    /// (`face_weights`) if given.
    fn subtract_gradient(&mut self, phi: &[f64], weights: Option<&[Vec<f64>; 3]>) {
        let weight = |a: usize, n: usize| weights.map_or(1., |w| w[a][n]);
        let (nx, ny, nz) = self.params.size;
        let slab = nx * nz;
        let h = self.params.cell;
        let phi = |i: usize, j: usize, k: usize| phi[i + nx * (k + nz * j)];
        self.u.data.par_iter_mut().enumerate().for_each(|(n, u)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            *u -= weight(0, n) * (phi(i, j, k) - phi((i + nx - 1) % nx, j, k)) / h;
        });
        self.w.data.par_iter_mut().enumerate().for_each(|(n, w)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            *w -= weight(2, n) * (phi(i, j, k) - phi(i, j, (k + nz - 1) % nz)) / h;
        });
        self.v.data.par_iter_mut().enumerate().for_each(|(n, v)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            if j == 0 {
                return;
            }
            // Above the top, φ is minus the top cell's (zero on the top face).
            let above = if j < ny { phi(i, j, k) } else { -phi(i, ny - 1, k) };
            *v -= weight(1, n) * (above - phi(i, j - 1, k)) / h;
        });
    }

    /// ∇·(β ∇φ) at each cell outside the solid fuel, β each face's weight (`face_weights`:
    /// 1/ρ, and zero closing the fuel's faces): the operator `project_walled` inverts (zero in
    /// the solid).
    fn walled_laplacian(&self, phi: &[f64], weights: &[Vec<f64>; 3]) -> Vec<f64> {
        let (nx, ny, nz) = self.params.size;
        let slab = nx * nz;
        let s = 1. / (self.params.cell * self.params.cell);
        let [bu, bv, bw] = weights;
        (0..phi.len()).into_par_iter().map(|n| {
            if self.solid.get(n) == Some(&true) {
                return 0.;
            }
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            let here = phi[n];
            let ip = (i + 1) % nx + nx * (k + nz * j);
            let im = (i + nx - 1) % nx + nx * (k + nz * j);
            let kp = i + nx * ((k + 1) % nz + nz * j);
            let km = i + nx * ((k + nz - 1) % nz + nz * j);
            let mut sum = bu[ip] * (phi[ip] - here) + bu[n] * (phi[im] - here)
                + bw[kp] * (phi[kp] - here) + bw[n] * (phi[km] - here);
            if j > 0 {
                sum += bv[n] * (phi[n - slab] - here);
            }
            // The face above is the v face j + 1, at the cell's own index plus a slab.
            if j + 1 < ny {
                sum += bv[n + slab] * (phi[n + slab] - here);
            } else {
                // φ zero on the top face: minus the top cell's above it.
                sum -= 2. * bv[n + slab] * here;
            }
            sum * s
        }).collect()
    }

    /// `project` with the solid fuel's faces closed and the gas's density varying: φ where
    /// ∇·(β ∇φ) = ∇·u - target outside the fuel, β each face's 1/ρ and zero where closed
    /// (`face_weights`), by conjugate gradients preconditioned by the open, uniform domain's
    /// exact solve (`poisson`). Then the flow is u - β ∇φ: divergence-free (but for `target`)
    /// and still at the fuel's faces.
    ///
    /// With the density varying, the pressure accelerates light hot gas more than the heavy
    /// air about it, as it does in a fire (the low-Mach equations: Du/Dt = -∇p/ρ + g (ρ_a -
    /// ρ)/ρ, whose buoyancy is `forces`'). A projection taking the density as uniform pushed
    /// the air in towards the flames no harder than the flames' own gas, and they drew in too
    /// little of it.
    fn project_walled(&mut self, target: &[f64]) {
        self.walls();
        let fluid = |v: &mut Vec<f64>, solid: &[bool]| v.iter_mut().zip(solid).for_each(|(x, s)| if *s { *x = 0. });
        // Summed in a fixed order, so the simulation is deterministic.
        let dot = |a: &[f64], b: &[f64]| a.par_chunks(4096).zip(b.par_chunks(4096))
            .map(|(a, b)| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>()).collect::<Vec<f64>>().iter().sum::<f64>();
        // In -A, positive definite.
        // The wind (added to the flow uniformly, `velocity`) is stopped at the fuel's faces as
        // the flow is, so the flow turns it aside: each cell beside the fuel takes its
        // divergence less the wind's through its closed faces.
        let (nx, nz) = (self.params.size.0, self.params.size.2);
        let wind = self.params.wind / self.params.cell;
        let blocked = |n: usize| {
            if self.solid.get(n) == Some(&true) {
                return 0.;
            }
            let (i, j, k) = self.fuel.ijk(n);
            let closed = |i: usize, k: usize| self.solid.get(self.fuel.idx(i, j, k)).map_or(0., |s| *s as u8 as f64);
            wind.x * (closed((i + 1) % nx, k) - closed((i + nx - 1) % nx, k)) + wind.z * (closed(i, (k + 1) % nz) - closed(i, (k + nz - 1) % nz))
        };
        let weights = self.face_weights();
        let mut r: Vec<f64> = self.divergence().iter().zip(target).enumerate().map(|(n, (d, t))| t + blocked(n) - d).collect();
        fluid(&mut r, &self.solid);
        let scale = dot(&r, &r).sqrt();
        let mut phi = vec![0.; r.len()];
        if scale > 0. {
            // Either approximates A⁻¹ up to a constant factor, which conjugate gradients ignore.
            let precondition = |sim: &Combustion, r: &[f64]| {
                let mut z: Vec<f64> = if sim.params.multigrid {
                    let mut z = vec![0.; r.len()];
                    sim.multigrid().approximate(r, &mut z);
                    z
                } else {
                    sim.poisson(r).into_iter().map(|x| -x).collect()
                };
                fluid(&mut z, &sim.solid);
                z
            };
            let mut z = precondition(self, &r);
            let mut p = z.clone();
            let mut rz = dot(&r, &z);
            self.iterations.0 += 1;
            for _ in 0..WALL_ITERATIONS {
                self.iterations.1 += 1;
                let ap: Vec<f64> = self.walled_laplacian(&p, &weights).into_iter().map(|x| -x).collect();
                let alpha = rz / dot(&p, &ap);
                phi.par_iter_mut().zip(&p).for_each(|(f, p)| *f += alpha * p);
                r.par_iter_mut().zip(&ap).for_each(|(r, a)| *r -= alpha * a);
                if dot(&r, &r).sqrt() < WALL_TOLERANCE * scale {
                    break;
                }
                z = precondition(self, &r);
                let next = dot(&r, &z);
                let beta = next / rz;
                rz = next;
                p.par_iter_mut().zip(&z).for_each(|(p, z)| *p = z + beta * *p);
            }
        }
        // -A φ = target - ∇·Mu: A φ = ∇·Mu - target, as `project`'s.
        self.subtract_gradient(&phi, Some(&weights));
        self.walls();
    }

    /// The multigrid for the box (periodic across, the ground closed, the top open) and its
    /// solid fuel.
    fn multigrid(&self) -> &crate::fluid::pressure::Poisson {
        self.multigrid.get_or_init(|| {
            let solid = (!self.solid.is_empty()).then_some(self.solid.as_slice());
            crate::fluid::pressure::Poisson::new(self.params.size, [true, false, true], [[false; 2], [false, true], [false; 2]], solid)
        })
    }

    /// The divergence at each cell's centre (for tests).
    pub fn divergence(&self) -> Vec<f64> {
        let (nx, ny, nz) = self.params.size;
        let h = self.params.cell;
        (0..nx * ny * nz).map(|n| {
            let (i, j, k) = (n % nx, n / (nx * nz), (n / nx) % nz);
            (self.u.at((i + 1) % nx, j, k) - self.u.at(i, j, k) + self.v.at(i, j + 1, k) - self.v.at(i, j, k)
                + self.w.at(i, j, (k + 1) % nz) - self.w.at(i, j, k)) / h
        }).collect()
    }

    /// Runs to `time`.
    pub fn advance_to(&mut self, time: f64) {
        while self.time < time - 1e-9 {
            let dt = self.stable_step().min(time - self.time);
            self.step(dt);
        }
    }

    /// The soot drawn (relative, `drawn_soot`) and temperature (K) at the cells' centres, for
    /// rendering, with the box they fill in the fire's frame.
    pub fn grids(&self) -> Grids {
        let (nx, ny, nz) = self.params.size;
        let slab = nx * nz;
        // The fields are stored level by level (x, then z); the grids are x, then y, then z.
        let mut soot = vec![0f32; nx * ny * nz];
        let mut kelvin = vec![0f32; nx * ny * nz];
        // The soot glows, and fades where it has cooled, at its pockets' temperature: a cell at
        // the flame's edge is on average cooler than its soot.
        let hot = self.soot_temperatures();
        for j in 0..ny {
            for k in 0..nz {
                for i in 0..nx {
                    let n = i + nx * k + slab * j;
                    let g = i + nx * (j + ny * k);
                    soot[g] = drawn_soot(self.soot.data[n], hot[n]) as f32;
                    kelvin[g] = hot[n] as f32;
                }
            }
        }
        let lo = self.corner();
        (lo, lo + self.params.extent(), [nx, ny, nz], soot, kelvin)
    }

    /// The smoke, g/m³ where it is (thinned by its gas's heat), at the cells' centres on the
    /// grid of `grids`: only where the gas has cooled below the flames' (faded out from 900 K
    /// to 600 K), since in the flames the soot it will leave as is drawn by the soot's own
    /// glowing field; drawn there too, it scattered the flames' light in speckles.
    pub fn smoke(&self) -> Vec<f32> {
        let (nx, ny, nz) = self.params.size;
        let slab = nx * nz;
        let mut out = vec![0f32; nx * ny * nz];
        for j in 0..ny {
            for k in 0..nz {
                for i in 0..nx {
                    let n = i + nx * k + slab * j;
                    let e = self.heat.data[n].max(0.);
                    let cool = 1. - smoothstep(600., 900., AMBIENT + e);
                    out[i + nx * (j + ny * k)] = (self.smoke.data[n].max(0.) * AMBIENT / (AMBIENT + e) * cool) as f32;
                }
            }
        }
        out
    }

    /// The gas's heat above ambient, J: its heat capacity per volume times its temperature's
    /// excess, over the cells.
    pub fn heat_content(&self) -> f64 {
        let v = self.params.cell.powi(3);
        self.heat.data.par_iter().map(|e| heat_capacity(AMBIENT + e.max(0.)) * e.max(0.)).sum::<f64>() * v
    }

    /// The share of the heat released that the soot radiates, averaged over the last second or
    /// so (`radiant`): measured fires of wood and other sooty fuels this size give off 0.2 to
    /// 0.4 (A. Tewarson, SFPE Handbook; Drysdale ch. 4). 0 before anything has burned.
    pub fn radiated_share(&self) -> f64 {
        let [released, glow] = self.radiant;
        if released > 0. { glow / released } else { 0. }
    }

    /// The fuel vapour, m³.
    pub fn fuel_volume(&self) -> f64 {
        self.fuel.data.par_iter().map(|f| f.max(0.)).sum::<f64>() * self.params.cell.powi(3)
    }

    /// The heat each cell's burning releases, W/m³, on the grid of `grids` (x fastest, then
    /// y, then z): fuel and oxygen reacting where the gas is above ignition, at the rate of a
    /// full step (`react`), times the gas's heat capacity per volume there (air's, ρ c_p, its
    /// density falling as 1/T at constant pressure).
    pub fn heat_release(&self) -> Vec<f32> {
        let p = &self.params;
        let (nx, ny, nz) = p.size;
        let slab = nx * nz;
        let rates = self.mixing_rates();
        let mut out = vec![0f32; nx * ny * nz];
        for j in 0..ny {
            for k in 0..nz {
                for i in 0..nx {
                    let n = i + nx * k + slab * j;
                    let (f, o) = (self.fuel.data[n], self.oxygen.data[n]);
                    let t = AMBIENT + self.heat.data[n].max(0.);
                    if t <= p.ignition || f <= 0. || o <= 0. {
                        continue;
                    }
                    let rate = (1. - (-rates[n] * p.max_step).exp()) / p.max_step;
                    let warming = rate * f.min(o / p.stoichiometry) * p.heat;
                    out[i + nx * (j + ny * k)] = (AIR_HEAT_CAPACITY * AMBIENT / t * warming) as f32;
                }
            }
        }
        out
    }

    /// As `grids`, `factor` times finer each way, with the turbulence too fine for the
    /// simulation's cells synthesised (after Kim, Thürey, James and Gross, "Wavelet Turbulence
    /// for Fluid Simulation", SIGGRAPH 2008). Each fine cell reads the simulation's soot and
    /// temperature from a point displaced by noise in `octaves` from the cell's size down, each
    /// half the last: by Kolmogorov's scaling an eddy of size ℓ moves its gas about ℓ in its own
    /// turnover time, so each octave displaces by its size, times `strength`, times how strongly
    /// the gas is churning there below the grid's scale (Smagorinsky's eddy viscosity from the
    /// resolved strain: the flame's sheared edges and breaking tips, not its still core). The
    /// noise is read at the texture coordinates carried with the gas (`texture`), the two sets
    /// blended as each is renewed in turn, so the detail rises and curls with the flames.
    pub fn detailed_grids(&self, factor: usize, strength: f64, octaves: usize) -> Grids {
        if factor <= 1 || strength <= 0. || octaves == 0 {
            return self.grids();
        }
        let (nx, ny, nz) = self.params.size;
        let h = self.params.cell;
        // How hard the gas churns below the grid's scale, 0 to 1, per cell: the sub-grid
        // velocity ν / (C_k Δ) from Smagorinsky's ν = (C_s Δ)² |S|, against 0.3 m/s.
        let mut eddies = self.fuel.clone();
        eddies.data.par_iter_mut().enumerate().for_each(|(m, out)| {
            let p = self.fuel.position(m);
            let g: [Vector3<f64>; 3] = [0, 1, 2].map(|a| {
                let e = Vector3::ith(a, h);
                (self.velocity(&(p + e)) - self.velocity(&(p - e))) / (2. * h)
            });
            // The strain rate, the velocity gradient's symmetric part.
            let grad = crate::na::Matrix3::from_columns(&g);
            let s2 = ((grad + grad.transpose()) * 0.5).norm_squared();
            let nu = (SMAGORINSKY * h).powi(2) * (2. * s2).sqrt();
            let speed = nu / (0.1 * h);
            *out = speed / (speed + 0.3);
        });
        // Cells within reach of soot or flame: the rest are read without detail.
        let reach = (strength * 2. * 3f64.sqrt()).ceil() as i64 + 1;
        let slab = nx * nz;
        let lit = |n: usize| self.soot.data[n] > 1e-4 || self.heat.data[n] > 300.;
        let mut active = vec![false; nx * ny * nz];
        for n in (0..nx * ny * nz).filter(|&n| lit(n)) {
            let (i, j, k) = ((n % slab) % nx, n / slab, (n % slab) / nx);
            for dj in -reach..=reach {
                let jj = j as i64 + dj;
                if jj < 0 || jj >= ny as i64 {
                    continue;
                }
                for dk in -reach..=reach {
                    for di in -reach..=reach {
                        let ii = (i as i64 + di).rem_euclid(nx as i64) as usize;
                        let kk = (k as i64 + dk).rem_euclid(nz as i64) as usize;
                        active[ii + nx * kk + slab * jj as usize] = true;
                    }
                }
            }
        }
        // How much hotter the soot's pockets are than the cell (`soot_temperatures`).
        let mut hotter = self.heat.clone();
        let hot = self.soot_temperatures();
        hotter.data.par_iter_mut().zip(&self.heat.data).zip(&hot).for_each(|((d, e), h)| *d = h - (AMBIENT + e.max(0.)));
        let (wa, wb) = self.texture_weights();
        let norm = 1. / (wa * wa + wb * wb).sqrt().max(1e-6);
        let [fx, fy, fz] = [nx * factor, ny * factor, nz * factor];
        let fine = h / factor as f64;
        let cells: Vec<(f32, f32)> = (0..fx * fy * fz).into_par_iter().map(|g| {
            let (i, j, k) = (g % fx, (g / fx) % fy, g / (fx * fy));
            let p = Vector3::new(i as f64 + 0.5, j as f64 + 0.5, k as f64 + 0.5) * fine;
            let coarse = (i / factor) + nx * (k / factor) + slab * (j / factor);
            let q = if active[coarse] {
                let churn = eddies.sample(&p);
                let mut offset = Vector3::zeros();
                if churn > 1e-3 {
                    for (set, w) in [(0, wa), (1, wb)] {
                        if w <= 0. {
                            continue;
                        }
                        let t = p + Vector3::new(self.texture[3 * set].sample(&p), self.texture[3 * set + 1].sample(&p), self.texture[3 * set + 2].sample(&p));
                        let mut size = h;
                        for octave in 0..octaves {
                            let x = t / size + Vector3::repeat(17.31 * (octave + 7 * set) as f64);
                            let n = |o: f64| self.noise.noise(x.x + o, x.y - o, x.z + 0.5 * o);
                            offset += Vector3::new(n(0.), n(31.7), n(73.1)) * (size * w);
                            size *= 0.5;
                        }
                    }
                }
                p + offset * (strength * churn * norm)
            } else {
                p
            };
            // By B-spline: trilinear reads would crease the fine grid along every cell's faces.
            let t = AMBIENT + self.heat.sample_smooth(&q).max(0.);
            let hot = (t + hotter.sample_smooth(&q)).max(AMBIENT);
            (drawn_soot(self.soot.sample_smooth(&q), hot) as f32, hot as f32)
        }).collect();
        let (soot, kelvin) = cells.into_iter().unzip();
        let lo = self.corner();
        (lo, lo + self.params.extent(), [fx, fy, fz], soot, kelvin)
    }

    fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        let mut bytes = self.time.to_le_bytes().to_vec();
        for r in self.radiant {
            bytes.extend_from_slice(&r.to_le_bytes());
        }
        for f in [&self.u, &self.v, &self.w, &self.fuel, &self.oxygen, &self.heat, &self.soot, &self.smoke].into_iter().chain(self.texture.iter()) {
            for x in &f.data {
                bytes.extend_from_slice(&(*x as f32).to_le_bytes());
            }
        }
        for x in &self.lit {
            bytes.extend_from_slice(&(*x as f32).to_le_bytes());
        }
        let tmp = path.with_extension("partial");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(tmp, path)
    }

    fn load(params: CombustionParams, path: &std::path::Path) -> std::io::Result<Combustion> {
        let mut sim = Combustion::new(params);
        let bytes = std::fs::read(path)?;
        let cells: usize = [&sim.u, &sim.v, &sim.w, &sim.fuel, &sim.oxygen, &sim.heat, &sim.soot, &sim.smoke].into_iter().chain(sim.texture.iter()).map(|f| f.data.len()).sum::<usize>() + sim.lit.len();
        if bytes.len() != 24 + 4 * cells {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "wrong size"));
        }
        sim.time = f64::from_le_bytes(bytes[..8].try_into().unwrap());
        for (r, b) in sim.radiant.iter_mut().zip(bytes[8..24].chunks_exact(8)) {
            *r = f64::from_le_bytes(b.try_into().unwrap());
        }
        let mut words = bytes[24..].chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap()) as f64);
        for f in [&mut sim.u, &mut sim.v, &mut sim.w, &mut sim.fuel, &mut sim.oxygen, &mut sim.heat, &mut sim.soot, &mut sim.smoke].into_iter().chain(sim.texture.iter_mut()) {
            for x in f.data.iter_mut() {
                *x = words.next().unwrap();
            }
        }
        for x in sim.lit.iter_mut() {
            *x = words.next().unwrap();
        }
        Ok(sim)
    }

    /// The simulation at `time`, continuing from the latest state saved in `cache` (if given)
    /// for the same parameters at or before it, and saving the result there: so an animation's
    /// frames, rendered in order, each simulate only from the one before. Keeps the two latest.
    pub fn cached(params: CombustionParams, time: f64, cache: Option<&std::path::Path>) -> Combustion {
        let Some(dir) = cache else {
            let mut sim = Combustion::new(params);
            sim.advance_to(time);
            return sim;
        };
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        format!("{:?}", params).hash(&mut hasher);
        let prefix = format!("fire-{:016x}-", hasher.finish());
        let _ = std::fs::create_dir_all(dir);
        let mut saved: Vec<(u64, std::path::PathBuf)> = std::fs::read_dir(dir).into_iter().flatten().flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let ms = name.strip_prefix(&prefix)?.strip_suffix(".state")?.parse::<u64>().ok()?;
                Some((ms, e.path()))
            }).collect();
        saved.sort();
        let wanted = (time * 1e4).round() as u64;
        let mut sim = saved.iter().rev().filter(|(t, _)| *t <= wanted)
            .find_map(|(_, path)| Combustion::load(params.clone(), path).ok())
            .unwrap_or_else(|| Combustion::new(params.clone()));
        if sim.time < time - 1e-9 {
            sim.advance_to(time);
            let path = dir.join(format!("{}{:012}.state", prefix, wanted));
            if let Err(e) = sim.save(&path) {
                eprintln!("  fire: couldn't cache the simulation in {}: {}", path.display(), e);
            }
            let newest = saved.iter().map(|(t, _)| *t).filter(|t| *t != wanted).max();
            for (t, p) in saved.iter() {
                if *t != wanted && Some(*t) != newest {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        sim
    }
}

/// The pockets of gas within a cell whose mixture fraction has `mean` and `variance`
/// (`Combustion::soot_temperatures`) and whose gas is `excess` K above ambient on average,
/// where burning a stoichiometric mixture (`stoichiometry` oxygen per fuel) raises it by
/// `adiabatic` K: the presumed β distribution of the mixture fraction, integrated over bins,
/// each bin's mass by its power of x or 1 - x exactly and the other factor at its middle, so
/// the peaks at 0 and 1 of a nearly unmixed cell are weighed right; each pocket at its
/// Burke-Schumann temperature, scaled so their mean is the cell's.
struct Pockets {
    /// Each bin's mixture fraction and share of the cell.
    bins: Vec<(f64, f64)>,
    z_st: f64,
    adiabatic: f64,
    /// The share of burning without loss the pockets' heat is, at most 1.
    scale: f64,
}

impl Pockets {
    const BINS: usize = 48;

    fn new(mean: f64, variance: f64, excess: f64, adiabatic: f64, stoichiometry: f64) -> Option<Pockets> {
        let m = mean.clamp(1e-4, 1. - 1e-4);
        let most = m * (1. - m);
        let v = variance.clamp(0., 0.95 * most);
        let mut bins: Vec<(f64, f64)> = if v.sqrt() < 0.5 / Self::BINS as f64 {
            vec![(m, 1.)]
        } else {
            let k = most / v - 1.;
            let (a, b) = (m * k, (1. - m) * k);
            (0..Self::BINS).map(|i| {
                let (x0, x1) = (i as f64 / Self::BINS as f64, (i + 1) as f64 / Self::BINS as f64);
                let x = 0.5 * (x0 + x1);
                let w = if x < 0.5 {
                    (x1.powf(a) - x0.powf(a)) / a * (1. - x).powf(b - 1.)
                } else {
                    ((1. - x0).powf(b) - (1. - x1).powf(b)) / b * x.powf(a - 1.)
                };
                (x, w)
            }).collect()
        };
        let total: f64 = bins.iter().map(|(_, w)| w).sum();
        if !(total > 0.) {
            return None;
        }
        bins.iter_mut().for_each(|(_, w)| *w /= total);
        let mut pockets = Pockets { bins, z_st: 1. / (stoichiometry + 1.), adiabatic, scale: 1. };
        let mean_rise: f64 = pockets.bins.iter().map(|(z, w)| w * pockets.rise(*z)).sum();
        if !(mean_rise > 0.) {
            return None;
        }
        // At most as hot as burning without loss.
        pockets.scale = (excess / mean_rise).min(1.);
        Some(pockets)
    }

    /// The Burke-Schumann temperature rise of a pocket of mixture fraction `z` burned in full.
    fn rise(&self, z: f64) -> f64 {
        self.adiabatic * if z < self.z_st { z / self.z_st } else { (1. - z) / (1. - self.z_st) }
    }

    /// A pocket's temperature, K.
    fn temperature(&self, z: f64) -> f64 {
        AMBIENT + self.scale * self.rise(z)
    }

    /// A pocket's soot, relatively: fuel left unburned where it is hot enough to form soot.
    fn soot(&self, z: f64) -> f64 {
        (z - self.z_st).max(0.) / (1. - self.z_st) * smoothstep(1100., 1600., self.temperature(z))
    }


    /// The temperature, K, at which the soot's thermal emission (as T⁵) is its pockets'; `None`
    /// where no pocket holds soot.
    fn soot_temperature(&self) -> Option<f64> {
        let (mut held, mut glow) = (0., 0.);
        for (z, w) in &self.bins {
            let s = w * self.soot(*z);
            held += s;
            glow += s * self.temperature(*z).powi(5);
        }
        (held > 1e-12).then(|| (glow / held).powf(0.2))
    }

}

fn smoothstep(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Solves (φ[j-1] - 2φ[j] + φ[j+1]) / h² + λ φ[j] = d[j] up a column, with no flux through
/// the ground (φ[-1] = φ[0]) and φ zero on the top face (φ[n] = -φ[n-1]), by Thomas' algorithm.
fn solve_open_column(d: &[Complex<f64>], lambda: f64, h: f64) -> Vec<Complex<f64>> {
    let n = d.len();
    let off = 1. / (h * h);
    let diag = |j: usize| {
        let ends = if j == 0 { -1. } else if j == n - 1 { -3. } else { -2. };
        ends * off + lambda
    };
    let mut c = vec![0.; n];
    let mut r = vec![Complex::new(0., 0.); n];
    c[0] = off / diag(0);
    r[0] = d[0] / diag(0);
    for j in 1..n {
        let m = diag(j) - off * c[j - 1];
        c[j] = if j < n - 1 { off / m } else { 0. };
        r[j] = (d[j] - r[j - 1] * off) / m;
    }
    let mut x = vec![Complex::new(0., 0.); n];
    x[n - 1] = r[n - 1];
    for j in (0..n - 1).rev() {
        x[j] = r[j] - x[j + 1] * c[j];
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_soot_glows_at_its_pockets_temperature() {
        // Mixed at a rich Z, every pocket is at the mean.
        let t = Pockets::new(0.3, 0., 1200., 1900., 4.).and_then(|k| k.soot_temperature()).unwrap();
        assert!((t - (AMBIENT + 1200.)).abs() < 1e-6, "{}", t);
        // Lean and mixed: no soot.
        assert!(Pockets::new(0.1, 0., 900., 1900., 4.).and_then(|k| k.soot_temperature()).is_none());
        // Half unmixed at the same mean: the soot's pockets are hotter than the cell, and no
        // hotter than burning without loss.
        let mean = 0.25;
        let spread = Pockets::new(mean, 0.5 * mean * (1. - mean), 500., 1900., 4.).and_then(|k| k.soot_temperature()).unwrap();
        assert!(spread > AMBIENT + 500. && spread < AMBIENT + 1900., "{}", spread);
        // More spread, the cell's heat in fewer, hotter pockets.
        let more = Pockets::new(mean, 0.8 * mean * (1. - mean), 500., 1900., 4.).and_then(|k| k.soot_temperature()).unwrap();
        assert!(more > spread, "{} {}", more, spread);
    }

    fn small() -> CombustionParams {
        CombustionParams { size: (32, 40, 32), cell: 0.04, ..CombustionParams::campfire() }
    }

    /// Soot's emission is 4π times its absorption, c f_v / λ, times Planck's law, over every
    /// wavelength.
    #[test]
    fn test_soot_emits_its_planck_mean() {
        let c = crate::procedural::fire::soot_absorption(1.) * 550e-9;
        for t in [1000., 1500., 2000.] {
            // nm, over 100 nm to 100 µm, logarithmically.
            let n = 20000;
            let (lo, hi) = (100f64.ln(), 1e5f64.ln());
            let sum: f64 = (0..n).map(|i| {
                let l = (lo + (hi - lo) * (i as f64 + 0.5) / n as f64).exp();
                4. * std::f64::consts::PI * c / (l * 1e-9) * crate::spectrum::planck(l, t) * l * 1e-9 * (hi - lo) / n as f64
            }).sum();
            assert!((soot_emission(t) / sum - 1.).abs() < 1e-3, "{} {} {}", t, soot_emission(t), sum);
        }
    }

    #[test]
    fn test_any_closed_shape_burns_from_its_surface() {
        // A ball resting on the ground, off the domain's centre in the scene.
        let origin = Vector3::new(3., 1., -2.);
        let (c, r) = (origin + Vector3::new(0.1, 0.3, 0.), 0.3);
        let shape = Arc::new(crate::shapes::sphere::Sphere::new(c, r));
        let fuel = Fuel::Shape { shape, origin, key: "ball".into() };
        let sim = Combustion::new(CombustionParams { fuel, ..small() });
        assert!(sim.sources.len() > 100, "{} cells", sim.sources.len());
        let h = sim.params.cell;
        // The areas add up to the ball's, less its underside (normals below -0.3: 35% of it).
        let area: f64 = sim.sources.iter().map(|s| s.2).sum::<f64>() * h * h;
        let expected = 0.65 * 4. * std::f64::consts::PI * r * r;
        assert!((area / expected - 1.).abs() < 0.15, "{} m² of {}", area, expected);
        for (n, out, weight) in &sim.sources {
            let p = sim.fuel.position(*n) + sim.corner() + origin;
            // Just outside the surface, facing out of it, and not underneath.
            let d = (p - c).norm();
            assert!(d >= r - 1e-9 && d < r + 2.5 * h, "a cell {} from the centre", d);
            // On this coarse grid (7.5 cells to the radius) the cells the surface only grazes
            // face it roughly.
            let facing = if *weight > 0.2 { 0.95 } else { 0.8 };
            assert!(out.dot(&((p - c) / d)) > facing, "facing {:?} at {:?}, weight {}", out, p - c, weight);
            assert!(out.y > -0.3);
        }
    }

    /// A ball of fuel in a stirred flow, with the walls, for the transport's tests: the flow
    /// projected to `target` divergence, and fuel in a blob beside the ball, below the top.
    fn stirred(target: f64) -> Combustion {
        let origin = Vector3::zeros();
        let shape = Arc::new(crate::shapes::sphere::Sphere::new(Vector3::new(0., 0.4, 0.), 0.25));
        let fuel = Fuel::Shape { shape, origin, key: "ball".into() };
        let mut sim = Combustion::new(CombustionParams { fuel, wind: Vector3::new(0.3, 0., -0.2), ..small() });
        let noise = PerlinNoise::with_seed(5);
        for (f, s) in [(&mut sim.u, 0.), (&mut sim.v, 10.), (&mut sim.w, 20.)] {
            for n in 0..f.data.len() {
                let p = f.position(n) * 4.;
                f.data[n] = 2. * noise.noise(p.x + s, p.y, p.z);
            }
        }
        let cells = sim.fuel.data.len();
        sim.project(&vec![target; cells]);
        let corner = sim.corner();
        for n in 0..cells {
            let p = sim.fuel.position(n) + corner;
            let blob = (-((p - Vector3::new(0.3, 0.5, 0.1)).norm_squared() / 0.02)).exp();
            sim.fuel.data[n] = 0.6 * blob;
            sim.oxygen.data[n] = 1. - 0.6 * blob;
            sim.heat.data[n] = 900. * blob;
        }
        sim
    }

    /// Carried in flux form, a mixture the same everywhere stays so whatever the flow does,
    /// the walls and the expansion too.
    #[test]
    fn test_transport_keeps_a_uniform_mixture_uniform() {
        let mut sim = stirred(3.);
        sim.fuel.data.iter_mut().for_each(|f| *f = 0.3);
        sim.oxygen.data.iter_mut().for_each(|f| *f = 0.7);
        let [fuel, oxygen, ..] = sim.transport(0.01);
        for (n, (f, o)) in fuel.data.iter().zip(&oxygen.data).enumerate() {
            if sim.solid[n] {
                continue;
            }
            assert!((f - 0.3).abs() < 1e-9 && (o - 0.7).abs() < 1e-9, "{} and {} at {:?}", f, o, sim.fuel.ijk(n));
        }
    }

    /// In a flow without divergence the fuel's mass (its share times the gas's density) is
    /// kept, past the ball's walls; semi-Lagrangian advection gained or lost a tenth.
    #[test]
    fn test_transport_keeps_the_fuel() {
        let mut sim = stirred(0.);
        let mass = |sim: &Combustion| sim.fuel.data.iter().zip(&sim.heat.data).zip(&sim.solid)
            .filter(|(_, s)| !**s).map(|((f, e), _)| f * AMBIENT / (AMBIENT + e.max(0.))).sum::<f64>();
        let before = mass(&sim);
        for _ in 0..5 {
            let [fuel, oxygen, heat, soot, smoke] = sim.transport(0.01);
            (sim.fuel, sim.oxygen, sim.heat, sim.soot, sim.smoke) = (fuel, oxygen, heat, soot, smoke);
        }
        let after = mass(&sim);
        assert!((after / before - 1.).abs() < 2e-3, "{} then {}", before, after);
    }

    /// The eddies finer than the grid spread the fuel and its heat, keeping both: each cell's
    /// share or temperature times its gas's density, which is its mass (or its heat, ρ T being
    /// constant at constant pressure) before it expands.
    #[test]
    fn test_mixing_keeps_the_fuel_and_heat() {
        let mut sim = stirred(0.);
        let density: Vec<f64> = sim.heat.data.iter().map(|e| AMBIENT / (AMBIENT + e.max(0.))).collect();
        let total = |f: &Field, sim: &Combustion| f.data.iter().zip(&density).zip(&sim.solid)
            .filter(|(_, s)| !**s).map(|((x, m), _)| x * m).sum::<f64>();
        let peak = |f: &Field| f.data.iter().cloned().fold(0., f64::max);
        let (fuel, heat, top) = (total(&sim.fuel, &sim), total(&sim.heat, &sim), peak(&sim.fuel));
        let expansion = sim.mix(0.05);
        assert!((total(&sim.fuel, &sim) / fuel - 1.).abs() < 1e-9, "{} then {}", fuel, total(&sim.fuel, &sim));
        assert!((total(&sim.heat, &sim) / heat - 1.).abs() < 1e-9, "{} then {}", heat, total(&sim.heat, &sim));
        assert!(peak(&sim.fuel) < top * 0.999, "the blob's peak {} then {}", top, peak(&sim.fuel));
        // The gas cooled at the blob's middle contracts, and heated about it expands.
        assert!(expansion.iter().any(|e| *e < 0.) && expansion.iter().any(|e| *e > 0.));
        let none = Combustion { params: CombustionParams { subgrid: 0., ..sim.params.clone() }, ..stirred(0.) };
        assert!(none.eddy_viscosity().iter().all(|v| *v == 0.));
    }

    #[test]
    fn test_projection_gives_the_divergence_asked() {
        // Uniform density without a solid: the exact solve (the conjugate gradients, with the
        // density varying or a solid, stop at `WALL_TOLERANCE`).
        let mut sim = Combustion::new(CombustionParams { variable_density: false, ..small() });
        let noise = PerlinNoise::with_seed(3);
        for (n, v) in sim.v.data.iter_mut().enumerate() {
            *v = noise.noise(n as f64 * 0.37, 0.1, 0.2);
        }
        for (n, u) in sim.u.data.iter_mut().enumerate() {
            *u = noise.noise(0.3, n as f64 * 0.21, 0.7);
        }
        let target: Vec<f64> = (0..sim.fuel.data.len()).map(|n| noise.noise(1.1, 2.2, n as f64 * 0.13)).collect();
        sim.project(&target);
        let worst = sim.divergence().iter().zip(&target).map(|(d, t)| (d - t).abs()).fold(0., f64::max);
        assert!(worst < 1e-8, "{}", worst);
    }

    /// With the gas's density varying, hot by a factor of four in a blob beside the ball, the
    /// projection still gives the divergence asked: its conjugate gradients converge though
    /// their preconditioner takes the density as uniform.
    #[test]
    fn test_projection_with_the_density_varying() {
        let hot = |variable_density: bool| {
            let mut sim = stirred(0.);
            sim.heat.data.iter_mut().for_each(|e| *e *= 1000. / 900.);
            sim.params.variable_density = variable_density;
            sim
        };
        let (mut sim, mut uniform) = (hot(true), hot(false));
        let cells = sim.fuel.data.len();
        let target: Vec<f64> = (0..cells).map(|n| if sim.heat.data[n] > 100. { 5. } else { 0. }).collect();
        sim.project(&target);
        uniform.project(&target);
        // The same divergence as the uniform projection's (which beside the ball is the
        // target's less the wind's through its faces).
        let worst = sim.divergence().iter().zip(&uniform.divergence()).zip(&sim.solid).filter(|(_, s)| !**s)
            .map(|((d, t), _)| (d - t).abs()).fold(0., f64::max);
        assert!(worst < 0.05, "{}", worst);
    }

    #[test]
    fn test_a_fire_burns_in_a_sheet_and_rises() {
        let mut sim = Combustion::new(small());
        sim.advance_to(1.0);
        let hottest = sim.heat.data.iter().cloned().fold(0., f64::max) + AMBIENT;
        assert!(hottest > 1300. && hottest < 2600., "{}", hottest);
        // Soot formed, and is carried up above the logs.
        let (nx, ny, nz) = sim.params.size;
        let level = |j: usize| (0..nx * nz).map(|m| sim.soot.data[j * nx * nz + m]).sum::<f64>();
        assert!(level(ny / 3) > 0., "no soot a third of the way up");
        // Flames burn where fuel meets air: fuel and oxygen are hardly ever both plentiful.
        let both = sim.fuel.data.iter().zip(&sim.oxygen.data).filter(|(f, o)| **f > 0.2 && **o > 0.5).count();
        let fuel = sim.fuel.data.iter().filter(|f| **f > 0.2).count();
        assert!(both * 10 < fuel.max(1), "{} of {}", both, fuel);
    }

    #[test]
    fn test_the_simulation_is_deterministic() {
        let mut a = Combustion::new(small());
        let mut b = Combustion::new(small());
        a.advance_to(0.2);
        b.advance_to(0.2);
        assert_eq!(a.soot.data, b.soot.data);
    }

    /// The texture coordinates ride the gas: in still air with a wind, a set's displacement is
    /// the wind's travel since it was renewed (less, for the steps' clamping, never more).
    #[test]
    fn test_texture_coordinates_ride_with_the_gas() {
        let p = CombustionParams { fuel: Fuel::Logs(vec![]), wind: Vector3::new(1.5, 0., 0.), texture_period: 1., ..small() };
        let mut sim = Combustion::new(p);
        sim.advance_to(0.3);
        // The first set was renewed at 0, the second at -0.5 (so at 0.5 next).
        let m = sim.texture[0].data.len() / 2;
        assert!((sim.texture[0].data[m] + 1.5 * 0.3).abs() < 1e-6, "{}", sim.texture[0].data[m]);
        assert!(sim.texture[1].data[m].abs() < 1e-9 && sim.texture[2].data[m].abs() < 1e-9);
        sim.advance_to(0.6);
        assert!((sim.texture[3].data[m] + 1.5 * 0.1).abs() < 0.02, "{}", sim.texture[3].data[m]);
        let (wa, wb) = sim.texture_weights();
        assert!((wa - 0.8).abs() < 1e-9 && (wb - 0.2).abs() < 1e-9, "{} {}", wa, wb);
    }

    /// Detail finer than the grid keeps the flames' soot and heat about where they were, and
    /// adds structure plain interpolation hasn't.
    #[test]
    fn test_detail_keeps_the_flames_and_adds_to_them() {
        let mut sim = Combustion::new(small());
        sim.advance_to(0.6);
        let (_, _, n, soot, kelvin) = sim.grids();
        let (_, _, m, fine, hot) = sim.detailed_grids(2, 1., 2);
        assert_eq!(m, [2 * n[0], 2 * n[1], 2 * n[2]]);
        let mean = |v: &[f32]| v.iter().map(|x| *x as f64).sum::<f64>() / v.len() as f64;
        // Within 15%: the soot lies in thin sheets at the flames' hot edges (where its pockets
        // are hottest, `soot_temperatures`), which moving by a cell shifts the most.
        assert!((mean(&fine) / mean(&soot) - 1.).abs() < 0.15, "{} {}", mean(&fine), mean(&soot));
        assert!((mean(&hot) / mean(&kelvin) - 1.).abs() < 0.02, "{} {}", mean(&hot), mean(&kelvin));
        let (_, _, _, plain, _) = sim.detailed_grids(2, 1e-9, 2);
        let moved = fine.iter().zip(&plain).map(|(a, b)| (a - b).abs() as f64).sum::<f64>() / plain.iter().map(|x| *x as f64).sum::<f64>();
        assert!(moved > 0.05, "{}", moved);
    }

    /// The simulated campfire from the front at several times, its soot's glow summed along
    /// the view: `RAYS_FIRE_LOOK=out.png cargo test --release look_at_the_simulation -- --ignored`
    /// (`RAYS_FIRE_PARAMS` a JSON object of overrides, as `"burn_rate": 80`).
    #[test]
    #[ignore]
    fn look_at_the_simulation() {
        let out = std::env::var("RAYS_FIRE_LOOK").unwrap();
        let p = overridden();
        let start = web_time::Instant::now();
        let mut sim = Combustion::new(p);
        let mut panels = vec![];
        for t in [1.0, 1.5, 2.0, 2.1, 2.2, 2.3] {
            sim.advance_to(t);
            let (_, _, n, soot, kelvin) = sim.grids();
            let hottest = kelvin.iter().cloned().fold(0., f32::max);
            let most = soot.iter().cloned().fold(0., f32::max);
            println!("t {:.1}: {:.0} s, hottest {:.0} K, most soot {:.2}", t, start.elapsed().as_secs_f64(), hottest, most);
            panels.push((n, soot, kelvin));
        }
        crate::procedural::fire::look::draw(&panels, &out);
    }

    /// How tall the flames are: the height below which 90% of their light lies (soot times a
    /// blackbody's luminance at its temperature), every 0.1 s from 2 to 3 s, and its mean:
    /// `RAYS_FIRE_PARAMS='{"cell": 0.02, "n": 64}' cargo test --release flame_height -- --ignored --nocapture`.
    /// The campfire's first half second (or `RAYS_FIRE_PARAMS`'s), its projection
    /// preconditioned by the multigrid and by the exact solve for the box without the fuel: the
    /// seconds in each part of the steps (advecting the velocity, the species, the texture;
    /// injecting and reacting; forces; projecting) and the iterations a projection.
    #[test]
    #[ignore]
    fn measure_projection() {
        let seconds: f64 = std::env::var("RAYS_FIRE_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(0.5);
        for multigrid in [true, false] {
            let mut sim = Combustion::new(CombustionParams { multigrid, ..overridden() });
            let start = web_time::Instant::now();
            sim.advance_to(seconds);
            let (solves, iterations) = sim.iterations;
            println!("multigrid {}: {:.1} s, parts {:.1?}, {:.1} iterations a projection over {} projections, heat {:.1} kW",
                multigrid, start.elapsed().as_secs_f64(), sim.timing, iterations as f64 / solves.max(1) as f64, solves,
                sim.heat_release().iter().map(|q| *q as f64).sum::<f64>() * sim.params.cell.powi(3) / 1e3);
        }
    }

    #[test]
    #[ignore]
    fn flame_height() {
        let p = overridden();
        let h = p.cell;
        // With `RAYS_FIRE_CACHE`, the states are kept there as a fire's are (`cached`).
        let cache = std::env::var("RAYS_FIRE_CACHE").ok().map(std::path::PathBuf::from);
        let mut sim = Combustion::new(p.clone());
        let (nx, ny, nz) = sim.params.size;
        let mut heights = vec![];
        let mut lights = vec![];
        // The rise in the hot gas at 0.15, 0.3 and 0.5 m: its mean and 90th percentile (near
        // the axis), against McCaffrey's centreline 2.6, 3.7 and 3.8 m/s for a fire of ~30 kW.
        let mut rises = [(0., 0.); 3];
        let mut power = 0.;
        // The soot that has cooled below 1000 K unburned (dark smoke, when rendered) per unit of
        // the soot's glow: the render scales the soot to radiate its share of the heat, so this
        // ratio, not either alone, is how dark the smoke over the flames is.
        let mut dark = 0.;
        // The soot's glow-weighted temperature, and the smoke's thickest optical depth across
        // the plume at 0.5 m (along x, at the fuel's extinction per gram).
        let (mut glowing, mut thickest) = (0., 0.);
        for k in 0..=10 {
            match &cache {
                Some(dir) => sim = Combustion::cached(p.clone(), 2. + 0.1 * k as f64, Some(dir)),
                None => sim.advance_to(2. + 0.1 * k as f64),
            }
            if k == 0 && cache.is_none() {
                let (solves, iterations) = sim.iterations;
                println!("to 2 s: {:.1} s in all, {:.1} s projecting, {:.1} iterations a projection (multigrid {})",
                    sim.timing.iter().sum::<f64>(), sim.timing[5], iterations as f64 / solves.max(1) as f64, sim.params.multigrid);
            }
            let level: Vec<f64> = (0..ny).map(|j| (0..nx * nz).map(|m| {
                let n = j * nx * nz + m;
                sim.soot.data[n].max(0.) * crate::terrain::eruption::luminance(AMBIENT + sim.heat.data[n].max(0.))
            }).sum()).collect();
            let total: f64 = level.iter().sum();
            let mut sum = 0.;
            let j = level.iter().position(|l| { sum += l; sum >= 0.9 * total }).unwrap_or(ny);
            heights.push((j as f64 + 0.5) * h);
            lights.push(total * h * h * h);
            power += sim.heat_release().iter().map(|q| *q as f64).sum::<f64>() * h * h * h / 11.;
            for (r, z) in rises.iter_mut().zip([0.15, 0.3, 0.5]) {
                let j = (z / h) as usize;
                let mut v: Vec<f64> = (0..nx * nz).filter(|m| sim.heat.data[j * nx * nz + m] > 300.).map(|m| sim.v.data[j * nx * nz + m]).collect();
                if v.is_empty() {
                    continue;
                }
                v.sort_by(|a, b| a.partial_cmp(b).unwrap());
                r.0 += v.iter().sum::<f64>() / v.len() as f64 / 11.;
                r.1 += v[v.len() * 9 / 10] / 11.;
            }
            let (cold, glow) = sim.soot.data.iter().zip(&sim.heat.data).fold((0., 0.), |(c, g), (s, e)| {
                let t = AMBIENT + e.max(0.);
                (c + if t < 1000. { s.max(0.) } else { 0. }, g + s.max(0.) * soot_emission(t))
            });
            dark += cold / glow.max(1e-30) / 11.;
            let weighted: f64 = sim.soot.data.iter().zip(&sim.heat.data).map(|(s, e)| {
                let t = AMBIENT + e.max(0.);
                s.max(0.) * soot_emission(t) * t
            }).sum();
            glowing += weighted / glow.max(1e-30) / 11.;
            let j = (0.5 / h) as usize;
            thickest += (0..nz).map(|kk| (0..nx).map(|i| sim.smoke.data[i + nx * (kk + nz * j)].max(0.)).sum::<f64>() * h * sim.params.burns.smoke_extinction)
                .fold(0., f64::max) / 11.;
            println!("t {:.2}: 90% of the light below {:.3} m, light {:.3e}", sim.time, (j as f64 + 0.5) * h, total * h * h * h);
        }
        println!("mean {:.3} m, light {:.3e}", heights.iter().sum::<f64>() / heights.len() as f64, lights.iter().sum::<f64>() / lights.len() as f64);
        println!("heat released {:.1} kW", power / 1e3);
        println!("cold soot per glow {:.3e} m³/W", dark);
        println!("soot's glowing temperature {:.0} K, smoke's optical depth across at 0.5 m {:.2}", glowing, thickest);
        for (r, z) in rises.iter().zip([0.15, 0.3, 0.5]) {
            println!("rise at {:.2} m: mean {:.2} m/s, 90th percentile {:.2}", z, r.0, r.1);
        }
    }

    /// Where the heat and fuel go: from a saved state (`RAYS_FIRE_STATE`), run on for
    /// `RAYS_FIRE_SECONDS` (0.1 s by default), each part of the budget as a power, kW.
    #[test]
    #[ignore]
    fn energy_budget() {
        let path = std::env::var("RAYS_FIRE_STATE").unwrap();
        let seconds: f64 = std::env::var("RAYS_FIRE_SECONDS").map_or(0.1, |s| s.parse().unwrap());
        let mut sim = Combustion::load(overridden(), std::path::Path::new(&path)).unwrap();
        let (heat, fuel) = (sim.heat_content(), sim.fuel_volume());
        sim.advance_to(sim.time + seconds);
        let b = sim.budget;
        let kw = |j: f64| j / b.seconds / 1e3;
        println!("over {:.3} s: heat in the gas {:.1} kJ then {:.1} kJ", b.seconds, heat / 1e3, sim.heat_content() / 1e3);
        println!("heat, kW: released {:.1}, brought by the fuel {:.1}; radiated {:.1}, entrained {:.1}, sponged {:.1}, advection {:+.1}",
            kw(b.released), kw(b.injected), kw(b.radiated), kw(b.entrained), kw(b.sponged), kw(b.advected));
        let ls = |m: f64| m / b.seconds * 1e3;
        println!("fuel, l/s: injected {:.2}, burned {:.2}, entrained {:.2}, sponged {:.2}, advection {:+.2}; {:.2} l in the gas then {:.2}",
            ls(b.fuel_injected), ls(b.fuel_burned), ls(b.fuel_entrained), ls(b.fuel_sponged), ls(b.fuel_advected), fuel * 1e3, sim.fuel_volume() * 1e3);
        // The convective flux out of the top: ρ c_p ΔT v over the top face.
        let (nx, ny, nz) = sim.params.size;
        let h = sim.params.cell;
        for z in [0.005, 0.015, 0.03, 0.05, 0.1, 0.2, 0.3, 0.45, 0.6, 0.8, 0.96] {
            let j = ((z / h) as usize).min(ny - 1);
            let (mut up, mut down, mut volume) = (0., 0., 0.);
            for m in 0..nx * nz {
                let n = j * nx * nz + m;
                let e = 0.5 * (sim.heat.data[n] + sim.heat.data[n.saturating_sub(nx * nz)]).max(0.);
                let flux = heat_capacity(AMBIENT + e) * e * sim.v.data[n];
                if flux > 0. { up += flux } else { down += flux }
                volume += sim.v.data[n];
            }
            println!("through {:.2} m: heat carried up {:.1} kW, down {:.1} kW; volume {:+.3} m³/s", j as f64 * h, up * h * h / 1e3, down * h * h / 1e3, volume * h * h);
        }
    }

    /// The flow's structure in a saved state (`RAYS_FIRE_STATE`): by height, the mean inflow
    /// towards the axis and rise in rings about it, and where the fuel and soot are.
    #[test]
    #[ignore]
    fn flow_structure() {
        let path = std::env::var("RAYS_FIRE_STATE").unwrap();
        let p = overridden();
        let sim = Combustion::load(p, std::path::Path::new(&path)).unwrap();
        let (nx, ny, nz) = sim.params.size;
        let h = sim.params.cell;
        let rings = [0.1, 0.2, 0.3, 0.4, 0.5, 0.64];
        for z in [0.02, 0.05, 0.1, 0.2, 0.3, 0.5, 0.8, 1.1] {
            let j = ((z / h) as usize).min(ny - 2);
            let mut sums = vec![(0., 0., 0., 0., 0.); rings.len()];
            for i in 0..nx {
                for k in 0..nz {
                    let x = (i as f64 + 0.5) * h - 0.5 * nx as f64 * h;
                    let y = (k as f64 + 0.5) * h - 0.5 * nz as f64 * h;
                    let r = (x * x + y * y).sqrt();
                    let Some(b) = rings.iter().position(|&e| r < e) else { continue };
                    let u = 0.5 * (sim.u.at(i, j, k) + sim.u.at((i + 1) % nx, j, k));
                    let w = 0.5 * (sim.w.at(i, j, k) + sim.w.at(i, j, (k + 1) % nz));
                    let v = 0.5 * (sim.v.at(i, j, k) + sim.v.at(i, j + 1, k));
                    let s = &mut sums[b];
                    s.0 += 1.;
                    s.1 += -(u * x + w * y) / r.max(1e-6);
                    s.2 += v;
                    s.3 += sim.fuel.at(i, j, k);
                    s.4 += sim.soot.at(i, j, k);
                }
            }
            let line: Vec<String> = sums.iter().zip(rings).map(|(s, e)| format!("<{:.2}: in {:+.2} up {:+.2} fuel {:.3} soot {:.3}", e, s.1 / s.0, s.2 / s.0, s.3 / s.0, s.4 / s.0)).collect();
            println!("z {:.2}: {}", z, line.join(" | "));
        }
        let fastest = sim.v.data.iter().cloned().fold(0., f64::max);
        println!("fastest rise {:.2} m/s", fastest);
        let q: f64 = sim.heat_release().iter().map(|q| *q as f64).sum::<f64>() * h * h * h;
        println!("heat released {:.1} kW", q / 1e3);
    }

    /// How turbulent the flow is: from a saved state (`RAYS_FIRE_STATE`, a 1 cm campfire's),
    /// by height in the flames, the mean rise, the rms of the velocity about its local mean
    /// (eddies under 9 cells) and about the band's mean, and spectra of the rise across the
    /// plume; then, run on for a second, the rise at a probe on the axis over time.
    #[test]
    #[ignore]
    fn turbulence_statistics() {
        let path = std::env::var("RAYS_FIRE_STATE").unwrap();
        let p = CombustionParams::campfire();
        let mut sim = Combustion::load(p, std::path::Path::new(&path)).unwrap();
        let (nx, ny, nz) = sim.params.size;
        let h = sim.params.cell;
        let stats = |sim: &Combustion| {
            let centre = |i: usize, j: usize, k: usize| Vector3::new(
                0.5 * (sim.u.at(i, j, k) + sim.u.at((i + 1) % nx, j, k)),
                0.5 * (sim.v.at(i, j, k) + sim.v.at(i, (j + 1).min(ny - 1), k)),
                0.5 * (sim.w.at(i, j, k) + sim.w.at(i, j, (k + 1) % nz)),
            );
            for j in (5..ny).step_by(5) {
                let hot: Vec<(usize, usize)> = (0..nx).flat_map(|i| (0..nz).map(move |k| (i, k)))
                    .filter(|&(i, k)| sim.heat.at(i, j, k) > 300.).collect();
                if hot.len() < 10 {
                    continue;
                }
                let vel: Vec<Vector3<f64>> = hot.iter().map(|&(i, k)| centre(i, j, k)).collect();
                let mean = vel.iter().sum::<Vector3<f64>>() / vel.len() as f64;
                let spread = (vel.iter().map(|v| (v - mean).norm_squared()).sum::<f64>() / vel.len() as f64 / 3.).sqrt();
                let small = (hot.iter().zip(&vel).map(|(&(i, k), v)| {
                    let mut local = Vector3::zeros();
                    for di in 0..9 {
                        for dk in 0..9 {
                            for dj in 0..9usize {
                                let jj = (j + dj).saturating_sub(4).min(ny - 1);
                                local += centre((i + nx + di - 4) % nx, jj, (k + nz + dk - 4) % nz);
                            }
                        }
                    }
                    (v - local / 729.).norm_squared()
                }).sum::<f64>() / vel.len() as f64 / 3.).sqrt();
                println!("z {:.2} m: {:4} hot cells, rise {:.2} m/s, horizontal {:.2}, rms about the band {:.2}, about 9 cells {:.2}",
                    (j as f64 + 0.5) * h, hot.len(), mean.y, (mean.x * mean.x + mean.z * mean.z).sqrt(), spread, small);
            }
        };
        stats(&sim);
        // The rise's spectrum along x, over rows through the flames, at three heights.
        let mut planner = rustfft::FftPlanner::new();
        let fft = planner.plan_fft_forward(nx);
        for z in [0.15, 0.3, 0.5] {
            let j = (z / h) as usize;
            let mut power = vec![0.; nx / 2];
            for k in 0..nz {
                if (0..nx).all(|i| sim.heat.at(i, j, k) < 300.) {
                    continue;
                }
                let mut row: Vec<rustfft::num_complex::Complex<f64>> = (0..nx).map(|i| rustfft::num_complex::Complex::new(sim.v.at(i, j, k), 0.)).collect();
                fft.process(&mut row);
                for (m, p) in power.iter_mut().enumerate().skip(1) {
                    *p += row[m].norm_sqr();
                }
            }
            let line: Vec<String> = [2, 4, 8, 16, 32, 63].iter().map(|&m| format!("{:.0} cm: {:.2e}", 100. * nx as f64 * h / m as f64, power[m])).collect();
            let slope = (power[24].ln() - power[6].ln()) / (24f64 / 6.).ln();
            println!("rise at {:.2} m by wavelength: {} (slope 6 to 24 cycles {:.2}; Kolmogorov -5/3)", z, line.join(", "), slope);
        }
        // A probe on the axis, 0.3 m up, for a second.
        let (i, j, k) = (nx / 2, (0.3 / h) as usize, nz / 2);
        let start = sim.time;
        let mut series = vec![];
        while sim.time < start + 1. {
            sim.advance_to(sim.time + 0.005);
            series.push((sim.v.at(i, j, k), sim.heat.at(i, j, k)));
        }
        let n = series.len() as f64;
        let mean = series.iter().map(|s| s.0).sum::<f64>() / n;
        let rms = (series.iter().map(|s| (s.0 - mean).powi(2)).sum::<f64>() / n).sqrt();
        let hot = series.iter().filter(|s| s.1 > 300.).count() as f64 / n;
        println!("probe on the axis 0.3 m up: rise {:.2} m/s, rms {:.2} (intensity {:.2}), hot {:.0}% of the time", mean, rms, rms / mean, 100. * hot);
        let crossings = series.windows(2).filter(|w| (w[0].0 - mean) * (w[1].0 - mean) < 0.).count();
        println!("{} crossings of the mean in 1 s", crossings);
        stats(&sim);
    }

    /// The campfire's parameters with overrides from `RAYS_FIRE_PARAMS`, a JSON object.
    pub(super) fn overridden() -> CombustionParams {
        let mut p = CombustionParams::campfire();
        if let Ok(j) = std::env::var("RAYS_FIRE_PARAMS") {
            let o: serde_json::Value = serde_json::from_str(&j).unwrap();
            let num = |k: &str, d: f64| o[k].as_f64().unwrap_or(d);
            p.burn_rate = num("burn_rate", p.burn_rate);
            p.heat = num("heat", p.heat);
            p.cooling = num("cooling", p.cooling);
            p.buoyancy = num("buoyancy", p.buoyancy);
            p.vorticity = num("vorticity", p.vorticity);
            p.soot_formation = num("soot_formation", p.soot_formation);
            p.soot_oxidation = num("soot_oxidation", p.soot_oxidation);
            p.blowing = num("blowing", p.blowing);
            p.coverage = num("coverage", p.coverage);
            p.cell = num("cell", p.cell);
            p.drag = num("drag", p.drag);
            p.entrainment = num("entrainment", p.entrainment);
            p.subgrid = num("subgrid", p.subgrid);
            p.variable_density = o["variable_density"].as_bool().unwrap_or(p.variable_density);
            p.multigrid = o["multigrid"].as_bool().unwrap_or(p.multigrid);
            p.mixing_limited = o["mixing_limited"].as_bool().unwrap_or(p.mixing_limited);
            p.attached = o["attached"].as_bool().unwrap_or(p.attached);
            p.subgrid_temperature = o["subgrid_temperature"].as_bool().unwrap_or(p.subgrid_temperature);
            p.patch = num("patch", p.patch);
            p.max_speed = num("max_speed", p.max_speed);
            p.ignition = num("ignition", p.ignition);
            if let Some(n) = o["n"].as_u64() {
                let n = n as usize;
                p.size = (n, o["ny"].as_u64().map_or(n * 3 / 2, |y| y as usize), n);
            }
        }
        p
    }
}

#[cfg(test)]
mod timing {
    use super::*;

    #[test]
    #[ignore]
    fn time_steps() {
        let mut sim = Combustion::new(super::tests::overridden());
        let start = web_time::Instant::now();
        let mut steps = 0;
        let limit: f64 = std::env::var("T").map_or(0.3, |v| v.parse().unwrap());
        while sim.time < limit {
            let dt = sim.stable_step();
            let t0 = web_time::Instant::now();
            sim.step(dt);
            steps += 1;
            if steps % 10 == 0 {
                let fast = sim.v.data.iter().map(|v| v.abs()).fold(0., f64::max);
                let side = sim.u.data.iter().map(|v| v.abs()).fold(0., f64::max);
                let hot = sim.heat.data.iter().cloned().fold(0., f64::max) + AMBIENT;
                let soot = sim.soot.data.iter().cloned().fold(0., f64::max);
                println!("step {} t {:.3} dt {:.4} took {:.2} s; v {:.1} u {:.1} hottest {:.0} soot {:.2}", steps, sim.time, dt, t0.elapsed().as_secs_f64(), fast, side, hot, soot);
            }
        }
        println!("{} steps in {:.1} s", steps, start.elapsed().as_secs_f64());
        for (name, t) in ["velocity", "species", "texture", "react", "forces", "project"].iter().zip(sim.timing) {
            println!("  {}: {:.1} s", name, t);
        }
    }
}
