//! # Fluids
//!
//! The pressure solve shared by what in a scene is simulated rather than drawn (`pressure`:
//! the projection's Poisson equation, by an FFT across and a tridiagonal solve up each column,
//! or by conjugate gradients preconditioned with a multigrid V-cycle, `pressure::Poisson`, after
//! McAdams, Sifakis and Teran 2010). The fire's simulation (`procedural::combustion`) takes the
//! V-cycle as the preconditioner of its own conjugate gradients, whose faces are weighted by the
//! gas's density (`Poisson::approximate`).

pub mod pressure;
