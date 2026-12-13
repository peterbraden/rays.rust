//! The pressure projection: the potential φ whose gradient, taken from the velocity, leaves it
//! divergence-free, ∇²φ = ∇·u.

use rayon::prelude::*;
use rustfft::num_complex::Complex;

/// Solves ∇²φ = `divergence` (at the cells' centres, slab by slab as `Field` stores them) on a
/// grid of `size` cells `h` across, periodic in x and z and with no flow through the bottom or
/// the top, exactly: in Fourier modes across, where the Laplacian of each mode is λ, and up each
/// column a tridiagonal system per mode (`solve_column`). x and z must be powers of two.
pub fn solve_periodic(divergence: Vec<f64>, size: (usize, usize, usize), h: f64) -> Vec<f64> {
    let (nx, ny, nz) = size;
    let slab = nx * nz;
    let mut spectrum: Vec<Complex<f64>> = divergence.into_par_iter().map(|d| Complex::new(d, 0.)).collect();
    spectrum.par_chunks_mut(slab).for_each(|s| crate::glare::fft2d(s, nx, nz, false));
    // Up each column, mode by mode.
    let columns: Vec<Vec<Complex<f64>>> = (0..slab).into_par_iter().map(|m| {
        let (a, b) = (m % nx, m / nx);
        let lambda = (2. * (std::f64::consts::TAU * a as f64 / nx as f64).cos() - 2.
            + 2. * (std::f64::consts::TAU * b as f64 / nz as f64).cos() - 2.) / (h * h);
        let rhs: Vec<Complex<f64>> = (0..ny).map(|j| spectrum[j * slab + m]).collect();
        solve_column(&rhs, lambda, h)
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
    spectrum.into_par_iter().map(|c| c.re).collect()
}

/// Solves (φ[j-1] - 2φ[j] + φ[j+1]) / h² + λ φ[j] = d[j] up a column, with zero flux through
/// the ends (φ[-1] = φ[0], φ[n] = φ[n-1]); for λ = 0, where φ is only defined up to a
/// constant, with φ[0] = 0.
pub fn solve_column(d: &[Complex<f64>], lambda: f64, h: f64) -> Vec<Complex<f64>> {
    let n = d.len();
    let h2 = h * h;
    let off = 1. / h2;
    let diag = |j: usize| {
        let ends = if j == 0 || j == n - 1 { -1. } else { -2. };
        ends / h2 + lambda
    };
    let pinned = lambda.abs() < 1e-12 / h2;
    // Thomas' algorithm.
    let mut c = vec![0.; n];
    let mut r = vec![Complex::new(0., 0.); n];
    let (b0, c0, d0) = if pinned { (1., 0., Complex::new(0., 0.)) } else { (diag(0), off, d[0]) };
    c[0] = c0 / b0;
    r[0] = d0 / b0;
    for j in 1..n {
        let a = off;
        let cj = if j < n - 1 { off } else { 0. };
        let m = diag(j) - a * c[j - 1];
        c[j] = cj / m;
        r[j] = (d[j] - r[j - 1] * a) / m;
    }
    let mut x = vec![Complex::new(0., 0.); n];
    x[n - 1] = r[n - 1];
    for j in (0..n - 1).rev() {
        x[j] = r[j] - x[j + 1] * c[j];
    }
    x
}
