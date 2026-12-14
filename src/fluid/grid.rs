//! Values on a regular grid: a cell's centre, or one of its faces.

use crate::na::Vector3;
use rayon::prelude::*;

/// Values on a grid of `sx` x `sy` x `sz` points, `h` apart, the first at `offset` cells from
/// the origin; wrapping along the axes that are `periodic` (by default x and z), clamped along
/// the others. Stored in horizontal slabs (x fastest), so each level is contiguous.
#[derive(Clone)]
pub struct Field {
    pub data: Vec<f64>,
    pub sx: usize,
    pub sy: usize,
    pub sz: usize,
    pub h: f64,
    pub offset: Vector3<f64>,
    /// Along x, y and z: whether the values wrap around.
    pub periodic: [bool; 3],
}

impl Field {
    pub fn new(sx: usize, sy: usize, sz: usize, h: f64, offset: Vector3<f64>) -> Field {
        Field { data: vec![0.; sx * sy * sz], sx, sy, sz, h, offset, periodic: [true, false, true] }
    }

    /// The same, wrapping along the axes that are `periodic`.
    pub fn with_periodic(mut self, periodic: [bool; 3]) -> Field {
        self.periodic = periodic;
        self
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

    /// With wrapping in x and z, where they are periodic (otherwise `i` and `k` must be in
    /// range).
    #[inline]
    pub fn wrapped(&self, i: i64, j: usize, k: i64) -> f64 {
        let wrap = |i: i64, n: usize, periodic: bool| if periodic { i.rem_euclid(n as i64) as usize } else { i as usize };
        self.at(wrap(i, self.sx, self.periodic[0]), j, wrap(k, self.sz, self.periodic[2]))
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
        // The lower of the two points along an axis, and how far towards the upper.
        let corner = |g: f64, n: usize, periodic: bool| -> (i64, f64) {
            if periodic {
                let g0 = g.floor();
                (g0 as i64, g - g0)
            } else {
                let g = g.clamp(0., (n - 1) as f64);
                let g0 = (g.floor() as usize).min(n - 2);
                (g0 as i64, g - g0 as f64)
            }
        };
        let (x0, fx) = corner(g.x, self.sx, self.periodic[0]);
        let (y0, fy) = corner(g.y, self.sy, false);
        let (z0, fz) = corner(g.z, self.sz, self.periodic[2]);
        let y0 = y0 as usize;
        let v = if x0 >= 0 && z0 >= 0 && (x0 as usize) + 1 < self.sx && (z0 as usize) + 1 < self.sz {
            // Clear of the wrapped edges: the eight by strides.
            let (sx, slab) = (self.sx, self.sx * self.sz);
            let b = self.idx(x0 as usize, y0, z0 as usize);
            let d = &self.data;
            [d[b], d[b + 1], d[b + slab], d[b + slab + 1], d[b + sx], d[b + sx + 1], d[b + slab + sx], d[b + slab + sx + 1]]
        } else {
            let c = |dx: i64, dy: usize, dz: i64| self.wrapped(x0 + dx, y0 + dy, z0 + dz);
            [c(0, 0, 0), c(1, 0, 0), c(0, 1, 0), c(1, 1, 0), c(0, 0, 1), c(1, 0, 1), c(0, 1, 1), c(1, 1, 1)]
        };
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
}
