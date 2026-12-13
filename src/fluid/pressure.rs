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

/// # The projection around obstacles
///
/// Where the box has walls or open sides across, or solid cells, the FFT can't diagonalise the
/// Laplacian, so it is solved iteratively: conjugate gradients preconditioned by a multigrid
/// V-cycle (A. McAdams, E. Sifakis and J. Teran, "A Parallel Multigrid Poisson Solver for Fluids
/// Simulation on Large Grids", SCA 2010), which takes a number of iterations nearly independent
/// of the grid's size, against the hundreds plain CG takes at 64³.
///
/// The system, for the fluid cells, is A φ = b with b = -h² ∇·u and
///
/// ```text
/// (A φ)_c = d_c φ_c - Σ φ_n   (the sum over the fluid neighbours n of c),
/// ```
///
/// d_c counting the fluid neighbours and the open sides (where φ is zero) beside c; solid cells
/// and walls contribute nothing (no flow through them). A is symmetric and positive
/// (semi-definite without open sides, when φ is fixed only up to a constant and b is made to
/// sum to zero).
///
/// The V-cycle: a sweep of red-black Gauss-Seidel, the residual restricted to a grid twice as coarse
/// (a coarse cell is fluid if any of its eight is; its residual four times their mean, as the
/// coarse grid's A is discretised with cells twice as wide), solved there likewise, its
/// correction added to each fine cell, then a sweep in the opposite order; on the coarsest
/// grid, sweeps alone, there and back. Every step is linear, the sweeps after are the adjoints
/// of those before and the restriction is the prolongation's transpose (scaled), so the
/// preconditioner is symmetric, as CG needs. Sums are taken in fixed chunks, so the
/// result doesn't depend on how many threads there are.
pub struct Poisson {
    levels: Vec<Level>,
    /// Whether φ is fixed only up to a constant (no open side).
    singular: bool,
}

struct Level {
    n: [usize; 3],
    periodic: [bool; 3],
    open: [[bool; 2]; 3],
    fluid: Vec<bool>,
    /// d_c, the diagonal; zero for cells not fluid (and for fluid cells closed in on all sides).
    diag: Vec<f64>,
    /// Which of each cell's neighbours are fluid cells of the grid, a bit each: x-, x+, y-, y+,
    /// z-, z+ (none for cells that aren't fluid).
    links: Vec<u8>,
}

/// Sweeps of Gauss-Seidel before and after the coarse correction, and on the coarsest grid
/// (each way).
const SWEEPS: usize = 1;
const COARSEST_SWEEPS: usize = 10;
/// The chunk sums are taken in.
const CHUNK: usize = 4096;

impl Level {
    fn new(n: [usize; 3], periodic: [bool; 3], open: [[bool; 2]; 3], fluid: Vec<bool>) -> Level {
        let mut level = Level { n, periodic, open, fluid, diag: vec![], links: vec![] };
        level.diag = (0..level.len()).into_par_iter().map(|c| {
            if !level.fluid[c] {
                return 0.;
            }
            let mut d = 0.;
            level.neighbours(c, |m| match m {
                Some(m) => if level.fluid[m] { d += 1. },
                None => d += 1.,
            });
            d
        }).collect();
        level.links = (0..level.len()).into_par_iter().map(|c| {
            let mut bits = 0u8;
            if level.fluid[c] {
                let mut bit = 0;
                level.neighbours_all(c, |m| {
                    if m.is_some_and(|m| level.fluid[m]) {
                        bits |= 1 << bit;
                    }
                    bit += 1;
                });
            }
            bits
        }).collect();
        level
    }

    /// Σ x over cell `c`'s fluid neighbours, `c` at (i, row) of the rows of x (k + nz j), by
    /// its `links`.
    #[inline(always)]
    fn neighbour_sum(&self, x: &[f64], c: usize, i: usize, row: usize) -> f64 {
        let l = self.links[c];
        if l == 0 {
            return 0.;
        }
        let [nx, _, nz] = self.n;
        let slab = nx * nz;
        let k = row % nz;
        let mut s = 0.;
        if l & 1 != 0 { s += x[if i == 0 { c + nx - 1 } else { c - 1 }]; }
        if l & 2 != 0 { s += x[if i == nx - 1 { c + 1 - nx } else { c + 1 }]; }
        if l & 4 != 0 { s += x[c - slab]; }
        if l & 8 != 0 { s += x[c + slab]; }
        if l & 16 != 0 { s += x[if k == 0 { c + slab - nx } else { c - nx }]; }
        if l & 32 != 0 { s += x[if k == nz - 1 { c + nx - slab } else { c + nx }]; }
        s
    }

    fn len(&self) -> usize {
        self.n[0] * self.n[1] * self.n[2]
    }

    #[inline]
    fn coords(&self, c: usize) -> [usize; 3] {
        let [nx, _, nz] = self.n;
        [c % nx, c / (nx * nz), (c / nx) % nz]
    }

    #[inline]
    fn index(&self, x: [usize; 3]) -> usize {
        x[0] + self.n[0] * (x[2] + self.n[2] * x[1])
    }

    /// Calls `f` for each of cell `c`'s six neighbours: `Some` of a cell in the grid, `None` for
    /// an open side; walls are left out.
    #[inline]
    fn neighbours(&self, c: usize, mut f: impl FnMut(Option<usize>)) {
        self.each_neighbour(c, |m| if let Some(m) = m { f(m) });
    }

    /// Calls `f` for each of cell `c`'s six neighbours in turn, x-, x+, y-, y+, z-, z+: `Some`
    /// of a cell in the grid, `None` beyond the box.
    fn neighbours_all(&self, c: usize, mut f: impl FnMut(Option<usize>)) {
        self.each_neighbour(c, |m| f(m.flatten()));
    }

    /// For each neighbour in turn: `Some(Some)` a cell, `Some(None)` an open side, `None` a wall.
    #[inline]
    fn each_neighbour(&self, c: usize, mut f: impl FnMut(Option<Option<usize>>)) {
        let x = self.coords(c);
        for a in 0..3 {
            let n = self.n[a];
            for (end, step) in [(0, n - 1), (1, 1)] {
                let mut y = x;
                if self.periodic[a] {
                    y[a] = (x[a] + step) % n;
                } else if end == 0 && x[a] == 0 || end == 1 && x[a] == n - 1 {
                    f(if self.open[a][end] { Some(None) } else { None });
                    continue;
                } else {
                    y[a] = if end == 0 { x[a] - 1 } else { x[a] + 1 };
                }
                f(Some(Some(self.index(y))));
            }
        }
    }

    /// A x.
    fn apply(&self, x: &[f64], out: &mut [f64]) {
        let nx = self.n[0];
        out.par_chunks_mut(nx).enumerate().for_each(|(row, o)| {
            for (i, o) in o.iter_mut().enumerate() {
                let c = row * nx + i;
                *o = self.diag[c] * x[c] - self.neighbour_sum(x, c, i, row);
            }
        });
    }

    /// Half a sweep of Gauss-Seidel on A x = b: the cells of one `colour` ((i + j + k) mod 2)
    /// solved for from their neighbours, of the other colour. Read from `x`, written to `next`.
    fn relax(&self, b: &[f64], x: &[f64], next: &mut [f64], colour: usize) {
        let [nx, _, nz] = self.n;
        next.par_chunks_mut(nx).enumerate().for_each(|(row, o)| {
            let (j, k) = (row / nz, row % nz);
            for (i, o) in o.iter_mut().enumerate() {
                let c = row * nx + i;
                let d = self.diag[c];
                *o = if (i + j + k) % 2 != colour {
                    x[c]
                } else if d == 0. {
                    0.
                } else {
                    (b[c] + self.neighbour_sum(x, c, i, row)) / d
                };
            }
        });
    }

    /// Symmetric sweeps of red-black Gauss-Seidel on A x = b, from `x`: `forward` red then
    /// black, otherwise black then red, so a sweep before the coarse correction and one after
    /// are each other's adjoint.
    fn smooth(&self, b: &[f64], x: &mut Vec<f64>, sweeps: usize, forward: bool) {
        let mut next = vec![0.; x.len()];
        let order = if forward { [0, 1] } else { [1, 0] };
        for _ in 0..sweeps {
            for colour in order {
                self.relax(b, x, &mut next, colour);
                std::mem::swap(x, &mut next);
            }
        }
    }

    /// The grid twice as coarse, if this one can be halved: a periodic axis must have an even
    /// number of cells, and every axis at least four.
    fn coarser(&self) -> Option<Level> {
        if (0..3).any(|a| self.n[a] < 4 || self.periodic[a] && self.n[a] % 2 == 1) {
            return None;
        }
        let n = self.n.map(|n| n.div_ceil(2));
        let mut fluid = vec![false; n[0] * n[1] * n[2]];
        for c in 0..self.len() {
            if self.fluid[c] {
                let x = self.coords(c);
                fluid[x[0] / 2 + n[0] * (x[2] / 2 + n[2] * (x[1] / 2))] = true;
            }
        }
        Some(Level::new(n, self.periodic, self.open, fluid))
    }

    /// The coarse cell over fine cell `c` on the grid `coarse`.
    #[inline]
    fn parent(&self, c: usize, coarse: &Level) -> usize {
        let x = self.coords(c);
        coarse.index([x[0] / 2, x[1] / 2, x[2] / 2])
    }
}

/// Σ a b, in fixed chunks.
fn dot(a: &[f64], b: &[f64]) -> f64 {
    let parts: Vec<f64> = a.par_chunks(CHUNK).zip(b.par_chunks(CHUNK)).map(|(a, b)| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>()).collect();
    parts.iter().sum()
}

/// The largest |x|.
fn largest(x: &[f64]) -> f64 {
    x.par_iter().map(|v| v.abs()).reduce(|| 0., f64::max)
}

impl Poisson {
    /// For a grid of `size` cells, periodic along the axes so marked, its sides open where
    /// `open` (low end, high end, along x, y and z), and its cells solid where `solid`.
    pub fn new(size: (usize, usize, usize), periodic: [bool; 3], open: [[bool; 2]; 3], solid: Option<&[bool]>) -> Poisson {
        let n = [size.0, size.1, size.2];
        let fluid: Vec<bool> = match solid {
            Some(s) => s.iter().map(|s| !s).collect(),
            None => vec![true; n[0] * n[1] * n[2]],
        };
        let mut levels = vec![Level::new(n, periodic, open, fluid)];
        while levels.len() < 12 {
            match levels.last().unwrap().coarser() {
                Some(l) => levels.push(l),
                None => break,
            }
        }
        let singular = !(0..3).any(|a| !periodic[a] && (open[a][0] || open[a][1]));
        Poisson { levels, singular }
    }

    /// How many grids the V-cycle uses.
    pub fn depth(&self) -> usize {
        self.levels.len()
    }

    /// Makes `x` sum to zero over the fine grid's fluid cells, where φ is only defined up to a
    /// constant.
    fn centre(&self, x: &mut [f64]) {
        if !self.singular {
            return;
        }
        let fine = &self.levels[0];
        let fluid: Vec<f64> = fine.fluid.iter().map(|f| if *f { 1. } else { 0. }).collect();
        let count = dot(&fluid, &fluid);
        if count == 0. {
            return;
        }
        let mean = dot(x, &fluid) / count;
        x.par_iter_mut().zip(fine.fluid.par_iter()).for_each(|(v, f)| if *f { *v -= mean });
    }

    /// One V-cycle from level `l`: an approximation to A⁻¹ b.
    fn cycle(&self, l: usize, b: &[f64]) -> Vec<f64> {
        let level = &self.levels[l];
        let mut x = vec![0.; b.len()];
        let Some(coarse) = self.levels.get(l + 1) else {
            level.smooth(b, &mut x, COARSEST_SWEEPS, true);
            level.smooth(b, &mut x, COARSEST_SWEEPS, false);
            return x;
        };
        level.smooth(b, &mut x, SWEEPS, true);
        let mut ax = vec![0.; b.len()];
        level.apply(&x, &mut ax);
        // The residual onto the coarse grid: four times the mean of each eight, as half their sum.
        let coarse_b: Vec<f64> = (0..coarse.len()).into_par_iter().map(|c| {
            if !coarse.fluid[c] {
                return 0.;
            }
            let x = coarse.coords(c);
            let mut sum = 0.;
            for (dx, dy, dz) in [(0, 0, 0), (1, 0, 0), (0, 1, 0), (1, 1, 0), (0, 0, 1), (1, 0, 1), (0, 1, 1), (1, 1, 1)] {
                let y = [2 * x[0] + dx, 2 * x[1] + dy, 2 * x[2] + dz];
                if y[0] < level.n[0] && y[1] < level.n[1] && y[2] < level.n[2] {
                    let f = level.index(y);
                    if level.fluid[f] {
                        sum += b[f] - ax[f];
                    }
                }
            }
            0.5 * sum
        }).collect();
        let e = self.cycle(l + 1, &coarse_b);
        x.par_iter_mut().enumerate().for_each(|(c, v)| if level.fluid[c] { *v += e[level.parent(c, coarse)] });
        level.smooth(b, &mut x, SWEEPS, false);
        x
    }

    /// The preconditioner, M⁻¹ r.
    fn precondition(&self, r: &[f64]) -> Vec<f64> {
        let mut z = self.cycle(0, r);
        self.centre(&mut z);
        z
    }

    /// Solves ∇²φ = `divergence` (1/s, at the cells' centres) for cells `h` across, into `phi`,
    /// starting from what is there, until no residual exceeds `tolerance` times the largest
    /// at the start (or `most` iterations); returns the iterations taken.
    pub fn solve(&self, divergence: &[f64], h: f64, phi: &mut [f64], tolerance: f64, most: usize) -> usize {
        let fine = &self.levels[0];
        let mut b: Vec<f64> = divergence.par_iter().zip(fine.fluid.par_iter()).map(|(d, f)| if *f { -h * h * d } else { 0. }).collect();
        self.centre(&mut b);
        let goal = tolerance * largest(&b);
        phi.par_iter_mut().zip(fine.fluid.par_iter()).for_each(|(p, f)| if !*f { *p = 0. });
        let mut q = vec![0.; b.len()];
        fine.apply(phi, &mut q);
        let mut r: Vec<f64> = b.par_iter().zip(q.par_iter()).map(|(b, q)| b - q).collect();
        if largest(&r) <= goal {
            return 0;
        }
        let mut z = self.precondition(&r);
        let mut p = z.clone();
        let mut rz = dot(&r, &z);
        for iteration in 1..=most {
            fine.apply(&p, &mut q);
            let pq = dot(&p, &q);
            if pq <= 0. {
                return iteration;
            }
            let alpha = rz / pq;
            phi.par_iter_mut().zip(p.par_iter()).for_each(|(x, p)| *x += alpha * p);
            r.par_iter_mut().zip(q.par_iter()).for_each(|(r, q)| *r -= alpha * q);
            if largest(&r) <= goal {
                return iteration;
            }
            z = self.precondition(&r);
            let rz_next = dot(&r, &z);
            let beta = rz_next / rz;
            rz = rz_next;
            p.par_iter_mut().zip(z.par_iter()).for_each(|(p, z)| *p = z + beta * *p);
        }
        most
    }
}
