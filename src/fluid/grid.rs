//! Values on a regular grid: a cell's centre, or one of its faces.

use crate::na::Vector3;
use rayon::prelude::*;

/// What a field stores: f64, or f32 to halve what each step reads. Read as f64 by `get`, and
/// written from f64 by `put` (both the identity for f64).
pub trait Value: Copy + Default + PartialOrd + Send + Sync + std::fmt::Debug + 'static {
    fn get(self) -> f64;
    fn put(x: f64) -> Self;
}

impl Value for f64 {
    #[inline(always)]
    fn get(self) -> f64 {
        self
    }
    #[inline(always)]
    fn put(x: f64) -> f64 {
        x
    }
}

impl Value for f32 {
    #[inline(always)]
    fn get(self) -> f64 {
        self as f64
    }
    #[inline(always)]
    fn put(x: f64) -> f32 {
        x as f32
    }
}

/// Values on a grid of `sx` x `sy` x `sz` points, `h` apart, the first at `offset` cells from
/// the origin; wrapping along the axes that are `periodic` (by default x and z), clamped along
/// the others. Stored in horizontal slabs (x fastest), so each level is contiguous, as `V`
/// (`Value`): f64 by default, or f32, as the smoke's are, since a step's work is mostly reading
/// fields. Arithmetic is in f64 whichever is stored (`at` and `sample` give f64).
#[derive(Clone)]
pub struct Field<V: Value = f64> {
    pub data: Vec<V>,
    pub sx: usize,
    pub sy: usize,
    pub sz: usize,
    pub h: f64,
    pub offset: Vector3<f64>,
    /// Along x, y and z: whether the values wrap around.
    pub periodic: [bool; 3],
}

impl<V: Value> Field<V> {
    pub fn new(sx: usize, sy: usize, sz: usize, h: f64, offset: Vector3<f64>) -> Field<V> {
        Field { data: vec![V::default(); sx * sy * sz], sx, sy, sz, h, offset, periodic: [true, false, true] }
    }

    /// The same, wrapping along the axes that are `periodic`.
    pub fn with_periodic(mut self, periodic: [bool; 3]) -> Field<V> {
        self.periodic = periodic;
        self
    }

    /// At the cells' centres of an `nx` x `ny` x `nz` grid of cells `h` across.
    pub fn centred(nx: usize, ny: usize, nz: usize, h: f64) -> Field<V> {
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
        self.data[self.idx(i, j, k)].get()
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
            [d[b], d[b + 1], d[b + slab], d[b + slab + 1], d[b + sx], d[b + sx + 1], d[b + slab + sx], d[b + slab + sx + 1]].map(Value::get)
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

    /// Quadratic B-spline interpolation at `p` (as `volume::grid::Grid::smooth`): its gradient
    /// continuous, where trilinear interpolation's creases along every cell's faces show when the
    /// field is resampled finer and drawn close up (the fire's detail, `procedural::fire`).
    /// Wrapped along the periodic axes, clamped along the others, as `sample` is.
    pub fn sample_smooth(&self, p: &Vector3<f64>) -> f64 {
        let g = p / self.h - self.offset;
        let c = g.map(|v| v.round());
        let weights = |t: f64| [0.5 * (0.5 - t) * (0.5 - t), 0.75 - t * t, 0.5 * (0.5 + t) * (0.5 + t)];
        let (wx, wy, wz) = (weights(g.x - c.x), weights(g.y - c.y), weights(g.z - c.z));
        let index = |i: i64, n: usize, periodic: bool| if periodic { i.rem_euclid(n as i64) as usize } else { i.clamp(0, n as i64 - 1) as usize };
        let (x, y, z) = (c.x as i64 - 1, c.y as i64 - 1, c.z as i64 - 1);
        let mut sum = 0.;
        for (j, wy) in wy.iter().enumerate() {
            let jj = index(y + j as i64, self.sy, self.periodic[1]);
            for (k, wz) in wz.iter().enumerate() {
                let row = self.sx * (index(z + k as i64, self.sz, self.periodic[2]) + self.sz * jj);
                let w = wy * wz;
                for (i, wx) in wx.iter().enumerate() {
                    sum += w * wx * self.data[row + index(x + i as i64, self.sx, self.periodic[0])].get();
                }
            }
        }
        sum
    }

    /// Each level's mean.
    pub fn level_means(&self) -> Vec<f64> {
        let slab = self.sx * self.sz;
        self.data.par_chunks(slab).map(|c| c.iter().map(|x| x.get()).sum::<f64>() / slab as f64).collect()
    }
}
