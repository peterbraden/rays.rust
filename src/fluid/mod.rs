//! # Fluids
//!
//! Incompressible flow on a grid, for whatever in a scene is simulated rather than drawn: the
//! air a cumulus grows in (`procedural::harris_cumulus`, the first user), and to come, smoke
//! from a chimney, fog draining down a valley, and water.
//!
//! The method is J. Stam's "Stable Fluids" (SIGGRAPH 1999) as graphics has refined it since
//! (R. Bridson, "Fluid Simulation for Computer Graphics", 2nd ed., 2015, is the reference for
//! everything here):
//!
//! * **The grid** (`Field`): values at the cells' centres or on their faces (a staggered, MAC,
//!   grid: each velocity component on the faces it crosses), stored in horizontal slabs so a
//!   level is contiguous. Periodic across (x and z), closed at the bottom and the top (y).
//! * **The flow** (`Flow`): the three face velocities and a steady wind carrying everything.
//!   Advection is semi-Lagrangian with MacCormack's correction (Selle, Fedkiw, Kim, Liu and
//!   Rossignac, "An Unconditionally Stable MacCormack Method", 2008), clamped to the values it
//!   interpolated between, so shapes keep their edges without overshooting; vorticity
//!   confinement (Fedkiw, Stam and Jensen, "Visual Simulation of Smoke", SIGGRAPH 2001) gives
//!   back the swirls the grid's interpolation smooths away; and an eddy viscosity (Smagorinsky's,
//!   from the strain rate) takes away the energy that would cascade to eddies finer than the grid.
//! * **The pressure** (`pressure`): the projection that makes the flow divergence-free, solved
//!   exactly and without iterating where the domain allows it: an FFT across the periodic
//!   directions and a tridiagonal solve up each column.
//!
//! What a simulation adds (heat, water, smoke, the forces they make) is its own: it holds a
//! `Flow` and its scalar `Field`s, and each step advects them with the flow, applies its
//! physics and its forces (`Flow::apply_forces`), and projects.
//!
//! ## Where this is going
//!
//! Smoke, fog and water need what the cumulus didn't: walls and obstacles (the ground under a
//! valley's fog, a cottage under its smoke), which the FFT can't solve around, so a
//! multigrid-preconditioned conjugate gradient over the cells that aren't solid; a free surface
//! for water (a level set, or FLIP particles); and speed, from f32 and the GPU's kernels.

pub mod flow;
pub mod grid;
pub mod pressure;

pub use flow::Flow;
pub use grid::Field;
