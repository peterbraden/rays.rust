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
/// The V-cycle: two sweeps of red-black Gauss-Seidel (in place: a colour's cells read only the
/// other's), the residual restricted to a grid twice as coarse
/// (a coarse cell is fluid if any of its eight is; its residual four times their mean, as the
/// coarse grid's A is discretised with cells twice as wide), solved there likewise, its
/// correction added to each fine cell, then two sweeps in the opposite order; on the coarsest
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
    /// 1 / d_c, or zero where d_c is.
    inverse: Vec<f64>,
    /// Which of each cell's neighbours are fluid cells of the grid, a bit each: x-, x+, y-, y+,
    /// z-, z+ (none for cells that aren't fluid).
    links: Vec<u8>,
}

/// Sweeps of Gauss-Seidel before and after the coarse correction, and on the coarsest grid
/// (each way). Two halve the iterations one takes, for a third more work in each.
const SWEEPS: usize = 2;
const COARSEST_SWEEPS: usize = 10;
/// The chunk sums are taken in.
const CHUNK: usize = 4096;
/// Grids of fewer cells are worked on one thread: on more, the threads' overhead outweighs the
/// work.
const SERIAL: usize = 1 << 15;
/// All six neighbours fluid.
const ALL_LINKS: u8 = 63;

/// A pointer to the potential a sweep of red-black Gauss-Seidel updates in place: the cells of
/// one colour are written, each from its neighbours, all of the other colour, so no cell is
/// both read and written by the sweep, and the threads' writes are to distinct cells.
#[derive(Clone, Copy)]
struct Shared(*mut f64);
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

impl Level {
    fn new(n: [usize; 3], periodic: [bool; 3], open: [[bool; 2]; 3], fluid: Vec<bool>) -> Level {
        let mut level = Level { n, periodic, open, fluid, diag: vec![], inverse: vec![], links: vec![] };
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
        level.inverse = level.diag.iter().map(|d| if *d == 0. { 0. } else { 1. / d }).collect();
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

    /// Calls `f` for each row (k + nz j) of the grid, in parallel where the grid is large.
    #[inline]
    fn rows(&self, f: impl Fn(usize) + Sync + Send) {
        let rows = self.n[1] * self.n[2];
        if self.len() < SERIAL {
            (0..rows).for_each(f);
        } else {
            (0..rows).into_par_iter().with_min_len((2048 / self.n[0]).max(1)).for_each(f);
        }
    }

    /// Σ x over cell `c`'s fluid neighbours, `c` at (i, row) of the rows (k + nz j), by its
    /// `links`, reading x through `x`.
    #[inline(always)]
    fn neighbour_sum(&self, x: impl Fn(usize) -> f64, c: usize, i: usize, row: usize) -> f64 {
        let l = self.links[c];
        let [nx, _, nz] = self.n;
        let slab = nx * nz;
        let k = row % nz;
        if l == ALL_LINKS && i > 0 && i < nx - 1 && k > 0 && k < nz - 1 {
            return x(c - 1) + x(c + 1) + x(c - slab) + x(c + slab) + x(c - nx) + x(c + nx);
        }
        if l == 0 {
            return 0.;
        }
        let mut s = 0.;
        if l & 1 != 0 { s += x(if i == 0 { c + nx - 1 } else { c - 1 }); }
        if l & 2 != 0 { s += x(if i == nx - 1 { c + 1 - nx } else { c + 1 }); }
        if l & 4 != 0 { s += x(c - slab); }
        if l & 8 != 0 { s += x(c + slab); }
        if l & 16 != 0 { s += x(if k == 0 { c + slab - nx } else { c - nx }); }
        if l & 32 != 0 { s += x(if k == nz - 1 { c + nx - slab } else { c + nx }); }
        s
    }

    /// (A x)_c for cell `c` at (i, row).
    #[inline(always)]
    fn apply_at(&self, x: &[f64], c: usize, i: usize, row: usize) -> f64 {
        self.diag[c] * x[c] - self.neighbour_sum(|m| x[m], c, i, row)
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
                *o = self.apply_at(x, row * nx + i, i, row);
            }
        });
    }

    /// Half a sweep of Gauss-Seidel on A x = b, in place: the cells of one `colour`
    /// ((i + j + k) mod 2) solved for from their neighbours, of the other colour.
    fn relax(&self, b: &[f64], x: &mut [f64], colour: usize) {
        let [nx, _, nz] = self.n;
        assert_eq!(x.len(), self.len());
        let shared = Shared(x.as_mut_ptr());
        self.rows(move |row| {
            let shared = shared;
            // Safety: the cells written are those of `colour`, those read (neighbours) of the
            // other colour, all within the grid (`neighbour_sum`'s indices are its cells).
            let read = |m: usize| unsafe { *shared.0.add(m) };
            let (j, k) = (row / nz, row % nz);
            let base = row * nx;
            for i in ((colour + j + k) % 2..nx).step_by(2) {
                let c = base + i;
                let v = (b[c] + self.neighbour_sum(read, c, i, row)) * self.inverse[c];
                unsafe { *shared.0.add(c) = v };
            }
        });
    }

    /// Symmetric sweeps of red-black Gauss-Seidel on A x = b, from `x`: `forward` red then
    /// black, otherwise black then red, so a sweep before the coarse correction and one after
    /// are each other's adjoint.
    fn smooth(&self, b: &[f64], x: &mut [f64], sweeps: usize, forward: bool) {
        let order = if forward { [0, 1] } else { [1, 0] };
        for _ in 0..sweeps {
            for colour in order {
                self.relax(b, x, colour);
            }
        }
    }

    /// The residual b - A x onto the grid `coarse`: four times the mean of each eight fine
    /// cells, as half their sum.
    fn restrict_residual(&self, b: &[f64], x: &[f64], coarse: &Level, out: &mut [f64]) {
        let [nx, ny, nz] = self.n;
        let [cx, _, cz] = coarse.n;
        let fill = |row: usize, o: &mut [f64]| {
            let (cj, ck) = (row / cz, row % cz);
            for (ci, o) in o.iter_mut().enumerate() {
                let c = row * cx + ci;
                if !coarse.fluid[c] {
                    *o = 0.;
                    continue;
                }
                let mut sum = 0.;
                for j in 2 * cj..(2 * cj + 2).min(ny) {
                    for k in 2 * ck..(2 * ck + 2).min(nz) {
                        let frow = k + nz * j;
                        for i in 2 * ci..(2 * ci + 2).min(nx) {
                            let f = frow * nx + i;
                            if self.fluid[f] {
                                sum += b[f] - self.apply_at(x, f, i, frow);
                            }
                        }
                    }
                }
                *o = 0.5 * sum;
            }
        };
        if coarse.len() < SERIAL / 8 {
            out.chunks_mut(cx).enumerate().for_each(|(row, o)| fill(row, o));
        } else {
            out.par_chunks_mut(cx).enumerate().for_each(|(row, o)| fill(row, o));
        }
    }

    /// Adds the correction `e` on the grid `coarse` to each fluid cell of x under it.
    fn prolong(&self, e: &[f64], coarse: &Level, x: &mut [f64]) {
        let [nx, _, nz] = self.n;
        let [cx, _, cz] = coarse.n;
        let add = |row: usize, o: &mut [f64]| {
            let (j, k) = (row / nz, row % nz);
            let crow = (k / 2 + cz * (j / 2)) * cx;
            for (i, v) in o.iter_mut().enumerate() {
                if self.fluid[row * nx + i] {
                    *v += e[crow + i / 2];
                }
            }
        };
        if self.len() < SERIAL {
            x.chunks_mut(nx).enumerate().for_each(|(row, o)| add(row, o));
        } else {
            x.par_chunks_mut(nx).enumerate().for_each(|(row, o)| add(row, o));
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

/// A coarse grid's right-hand side and solution, kept for the whole solve.
struct Scratch {
    b: Vec<f64>,
    x: Vec<f64>,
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

    /// Each grid's cells along x, y and z, diagonal and links (which neighbours are fluid, a bit
    /// each: x-, x+, y-, y+, z-, z+) and which cells are fluid, finest first: for the GPU's
    /// multigrid (`fluid::gpu`).
    pub fn grids(&self) -> impl Iterator<Item = ([usize; 3], &[f64], &[u8], &[bool])> {
        self.levels.iter().map(|l| (l.n, l.diag.as_slice(), l.links.as_slice(), l.fluid.as_slice()))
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

    /// One V-cycle from level `l`: an approximation to A⁻¹ b, into `x`; `below` the coarser
    /// grids' scratch.
    fn cycle(&self, l: usize, b: &[f64], x: &mut [f64], below: &mut [Scratch]) {
        let level = &self.levels[l];
        x.fill(0.);
        let Some(coarse) = self.levels.get(l + 1) else {
            level.smooth(b, x, COARSEST_SWEEPS, true);
            level.smooth(b, x, COARSEST_SWEEPS, false);
            return;
        };
        level.smooth(b, x, SWEEPS, true);
        let (next, rest) = below.split_first_mut().unwrap();
        let Scratch { b: coarse_b, x: e } = next;
        level.restrict_residual(b, x, coarse, coarse_b);
        self.cycle(l + 1, coarse_b, e, rest);
        level.prolong(e, coarse, x);
        level.smooth(b, x, SWEEPS, false);
    }

    /// The preconditioner, M⁻¹ r, into `z`.
    fn precondition(&self, r: &[f64], z: &mut [f64], scratch: &mut [Scratch]) {
        self.cycle(0, r, z, scratch);
        self.centre(z);
    }

    /// One V-cycle: an approximation to A⁻¹ `r` into `z` (A the grid's h² times -∇², with its
    /// walls, open sides and solid cells), symmetric and positive definite: a preconditioner for
    /// a caller's own conjugate gradients, such as the fire's (`procedural::combustion`), whose
    /// faces are weighted by the gas's density.
    pub fn approximate(&self, r: &[f64], z: &mut [f64]) {
        let mut scratch: Vec<Scratch> = self.levels[1..].iter().map(|l| Scratch { b: vec![0.; l.len()], x: vec![0.; l.len()] }).collect();
        self.precondition(r, z, &mut scratch);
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
        let mut scratch: Vec<Scratch> = self.levels[1..].iter().map(|l| Scratch { b: vec![0.; l.len()], x: vec![0.; l.len()] }).collect();
        let mut z = vec![0.; b.len()];
        self.precondition(&r, &mut z, &mut scratch);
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
            self.precondition(&r, &mut z, &mut scratch);
            let rz_next = dot(&r, &z);
            let beta = rz_next / rz;
            rz = rz_next;
            p.par_iter_mut().zip(z.par_iter()).for_each(|(p, z)| *p = z + beta * *p);
        }
        most
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::noise::worley_hash;

    /// The multigrid solve's iterations and time on a few boxes open above and at the sides
    /// with a solid in them (`cargo test --release measure_multigrid -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn measure_multigrid() {
        for size in [(64, 80, 32), (64, 64, 64), (128, 128, 128)] {
            let (nx, ny, nz) = size;
            let solid: Vec<bool> = (0..nx * ny * nz).map(|c| {
                let (i, j, k) = (c % nx, c / (nx * nz), (c / nx) % nz);
                let d = [i as f64 - nx as f64 / 2., j as f64 - ny as f64 * 0.3, k as f64 - nz as f64 / 2.];
                (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() < 0.15 * nx as f64
            }).collect();
            let open = [[true, true], [false, true], [true, true]];
            let start = web_time::Instant::now();
            let poisson = Poisson::new(size, [false; 3], open, Some(&solid));
            let built = start.elapsed().as_secs_f64();
            let divergence: Vec<f64> = (0..nx * ny * nz).map(|c| if solid[c] { 0. } else { worley_hash(c as u32, 1, 2, 3) - 0.5 }).collect();
            for tolerance in [1e-3, 1e-5] {
                let mut phi = vec![0.; nx * ny * nz];
                let start = web_time::Instant::now();
                let k = poisson.solve(&divergence, 1., &mut phi, tolerance, 200);
                let t = start.elapsed().as_secs_f64();
                eprintln!("{:?}: {} levels (built in {:.3} s), tolerance {:.0e}: {} iterations, {:.3} s, {:.2} ms an iteration",
                    size, poisson.depth(), built, tolerance, k, t, 1e3 * t / k as f64);
            }
        }
    }
}
