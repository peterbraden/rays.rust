//! Values on a regular grid: a cell's centre, or one of its faces.

use crate::na::Vector3;
use rayon::prelude::*;

/// Values on a grid of `sx` x `sy` x `sz` points, `h` apart, the first at `offset` cells from
/// the origin; periodic in x and z, clamped in y. Stored in horizontal slabs (x fastest), so
/// each level is contiguous.
#[derive(Clone)]
pub struct Field {
    pub data: Vec<f64>,
    pub sx: usize,
    pub sy: usize,
    pub sz: usize,
    pub h: f64,
    pub offset: Vector3<f64>,
}

impl Field {
    pub fn new(sx: usize, sy: usize, sz: usize, h: f64, offset: Vector3<f64>) -> Field {
        Field { data: vec![0.; sx * sy * sz], sx, sy, sz, h, offset }
    }

    /// At the cells' centres of an `nx` x `ny` x `nz` grid of cells `h` across.
    pub fn centred(nx: usize, ny: usize, nz: usize, h: f64) -> Field {
        Field::new(nx, ny, nz, h, Vector3::new(0.5, 0.5, 0.5))
    }

    #[inline]
    pub fn idx(&self, i: usize, j: usize, k: usize) -> usize {
        i + self.sx * (k + self.sz * j)
    }

    #[inline]
    pub fn ijk(&self, n: usize) -> (usize, usize, usize) {
        (n % self.sx, n / (self.sx * self.sz), (n / self.sx) % self.sz)
    }

    #[inline]
    pub fn at(&self, i: usize, j: usize, k: usize) -> f64 {
        self.data[self.idx(i, j, k)]
    }

    /// With wrapping in x and z.
    #[inline]
    pub fn wrapped(&self, i: i64, j: usize, k: i64) -> f64 {
        self.at(i.rem_euclid(self.sx as i64) as usize, j, k.rem_euclid(self.sz as i64) as usize)
    }

    /// Where the `n`th value is.
    pub fn position(&self, n: usize) -> Vector3<f64> {
        let (i, j, k) = self.ijk(n);
        (Vector3::new(i as f64, j as f64, k as f64) + self.offset) * self.h
    }

    /// Trilinear interpolation at `p`, with the smallest and largest of the values used.
    #[inline]
    pub fn sample_bounded(&self, p: &Vector3<f64>) -> (f64, f64, f64) {
        let g = p / self.h - self.offset;
        let (x0, z0) = (g.x.floor(), g.z.floor());
        let (fx, fz) = (g.x - x0, g.z - z0);
        let (x0, z0) = (x0 as i64, z0 as i64);
        let gy = g.y.clamp(0., (self.sy - 1) as f64);
        let y0 = (gy.floor() as usize).min(self.sy - 2);
        let fy = gy - y0 as f64;
        let c = |dx: i64, dy: usize, dz: i64| self.wrapped(x0 + dx, y0 + dy, z0 + dz);
        let v = [c(0, 0, 0), c(1, 0, 0), c(0, 1, 0), c(1, 1, 0), c(0, 0, 1), c(1, 0, 1), c(0, 1, 1), c(1, 1, 1)];
        let lx = |a: f64, b: f64| a + (b - a) * fx;
        let (a, b) = (lx(v[0], v[1]), lx(v[2], v[3]));
        let (c0, d) = (lx(v[4], v[5]), lx(v[6], v[7]));
        let near = a + (b - a) * fy;
        let far = c0 + (d - c0) * fy;
        let lo = v.iter().cloned().fold(f64::MAX, f64::min);
        let hi = v.iter().cloned().fold(f64::MIN, f64::max);
        (near + (far - near) * fz, lo, hi)
    }

    #[inline]
    pub fn sample(&self, p: &Vector3<f64>) -> f64 {
        self.sample_bounded(p).0
    }

    /// Each level's mean.
    pub fn level_means(&self) -> Vec<f64> {
        let slab = self.sx * self.sz;
        self.data.par_chunks(slab).map(|c| c.iter().sum::<f64>() / slab as f64).collect()
    }

    /// One explicit step of diffusion for `dt`, a cell-centred field's, with a diffusivity of
    /// `ratio` times `nu` (per cell, m²/s; averaged at each face): fluxes between neighbours,
    /// none through the bottom or the top. Stable while dt K / h² stays under 1/6.
    pub fn diffuse(&mut self, nu: &[f64], ratio: f64, dt: f64) {
        let (nx, ny, nz) = (self.sx, self.sy, self.sz);
        let slab = nx * nz;
        let tau = dt / (self.h * self.h);
        let c = |i: usize, j: usize, k: usize| i + nx * (k + nz * j);
        let half = 0.5 * ratio;
        let old = self.data.clone();
        self.data.par_iter_mut().enumerate().for_each(|(n, x)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            let here = old[n];
            let mut change = 0.;
            let mut flux = |m: usize| change += half * (nu[n] + nu[m]) * (old[m] - here);
            flux(c((i + 1) % nx, j, k));
            flux(c((i + nx - 1) % nx, j, k));
            flux(c(i, j, (k + 1) % nz));
            flux(c(i, j, (k + nz - 1) % nz));
            if j + 1 < ny { flux(c(i, j + 1, k)); }
            if j > 0 { flux(c(i, j - 1, k)); }
            *x = here + tau * change;
        });
    }
}
