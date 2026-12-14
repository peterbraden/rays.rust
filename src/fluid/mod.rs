//! # Fluids
//!
//! Incompressible flow on a grid, for whatever in a scene is simulated rather than drawn: the
//! air a cumulus grows in (`procedural::harris_cumulus`, the first user), smoke from a chimney
//! (`procedural::smoke`), the fire's projection (`procedural::combustion`, preconditioned by
//! `pressure::Poisson::approximate`), and to come, fog draining down a valley, and water.
//!
//! The method is J. Stam's "Stable Fluids" (SIGGRAPH 1999) as graphics has refined it since
//! (R. Bridson, "Fluid Simulation for Computer Graphics", 2nd ed., 2015, is the reference for
//! everything here):
//!
//! * **The grid** (`Field`): values at the cells' centres or on their faces (a staggered, MAC,
//!   grid: each velocity component on the faces it crosses), stored in horizontal slabs so a
//!   level is contiguous.
//! * **The box** (`flow::Sides`): each side periodic, a wall (no flow through it, free slip
//!   along it) or open (flow in and out freely, the pressure beyond it the ambient); and cells
//!   inside it that are solid (`Flow::set_solid`: the ground, a building), whose faces are held
//!   still.
//! * **The flow** (`Flow`): the three face velocities and a steady wind carrying everything.
//!   Advection is semi-Lagrangian with MacCormack's correction (Selle, Fedkiw, Kim, Liu and
//!   Rossignac, "An Unconditionally Stable MacCormack Method", 2008), clamped to the values it
//!   interpolated between, so shapes keep their edges without overshooting; vorticity
//!   confinement (Fedkiw, Stam and Jensen, "Visual Simulation of Smoke", SIGGRAPH 2001) gives
//!   back the swirls the grid's interpolation smooths away; and an eddy viscosity (Smagorinsky's,
//!   from the strain rate) takes away the energy that would cascade to eddies finer than the grid.
//! * **The pressure** (`pressure`): the projection that makes the flow divergence-free. Exactly
//!   and without iterating where the box is periodic across with walls above and below and
//!   nothing solid in it (an FFT across and a tridiagonal solve up each column); otherwise by
//!   conjugate gradients preconditioned with a multigrid V-cycle (`pressure::Poisson`), in some
//!   seven to twelve iterations whatever the grid's size: 64³ in 0.06 s, 128³ in 0.35 s on
//!   four cores (`measure_projection`, `pressure::tests::measure_multigrid`).
//!
//! Advection is most of a step's work: each point's path traced back and forth through the
//! flow, which fields stored at the same points share (`Flow::advect_all`). Steps may carry the
//! fastest air across more than a cell (`Flow::stable_step`'s `courant`): the smoke takes two.
//!
//! What a simulation adds (heat, water, smoke, the forces they make) is its own: it holds a
//! `Flow` and its scalar `Field`s, and each step advects them with the flow, applies its
//! physics and its forces (`Flow::apply_forces`), and projects.
//!
//! ## Where this is going
//!
//! Smoke and fog need simulations of their own over this (a source of heat and soot; cold air
//! over the scene's ground), handing their density to the renderer as a voxel grid
//! (`volume::grid`); smoke has one (`procedural::smoke`). Water needs a free surface (a level
//! set, or FLIP particles, with the surface's cells open). The smoke's step also runs on the GPU
//! (`gpu`, with `--features gpu`: the same step as compute kernels, `shaders/fluid`).
//!
//! Fields store f64 or f32 (`grid::Value`, f64 by default); arithmetic is f64 either way. The
//! smoke's are f32, half the memory; the cumulus's f64, as its θ of 300 K changes by 1e-5 K a
//! step.

pub mod flow;
#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub mod gpu;
pub mod grid;
pub mod pressure;

pub use flow::Flow;
pub use grid::Field;
