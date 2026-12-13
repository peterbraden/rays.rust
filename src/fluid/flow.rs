//! The flow: velocities on a staggered grid, carried along by themselves, pushed by forces and
//! kept divergence-free.

use crate::fluid::grid::Field;
use crate::fluid::pressure;
use crate::na::{Vector2, Vector3};
use rayon::prelude::*;

/// An incompressible flow on a grid of `size` cells `cell` across: periodic in x and z, closed
/// at the bottom and the top (no flow through them; free slip along them), with a steady `wind`
/// carrying everything as well.
#[derive(Clone)]
pub struct Flow {
    pub size: (usize, usize, usize),
    pub cell: f64,
    /// The steady wind, m/s along x and z, added to the grid's velocities.
    pub wind: Vector2<f64>,
    /// Velocities on the faces of the cells, along x, y (up) and z: `u` on the faces between
    /// cells across x, `v` on those between levels (one more of them than levels, the first and
    /// last the bottom and the top, held at zero), `w` across z.
    pub u: Field,
    pub v: Field,
    pub w: Field,
}

impl Flow {
    /// Still air (but for the wind).
    pub fn new(size: (usize, usize, usize), cell: f64, wind: Vector2<f64>) -> Flow {
        let (nx, ny, nz) = size;
        assert!(nx.is_power_of_two() && nz.is_power_of_two(), "fluid: the grid's x and z sizes must be powers of two");
        assert!(ny >= 4, "fluid: the grid needs at least 4 levels");
        let h = cell;
        Flow {
            size,
            cell,
            wind,
            u: Field::new(nx, ny, nz, h, Vector3::new(0., 0.5, 0.5)),
            v: Field::new(nx, ny + 1, nz, h, Vector3::new(0.5, 0., 0.5)),
            w: Field::new(nx, ny, nz, h, Vector3::new(0.5, 0.5, 0.)),
        }
    }

    /// The cells' count.
    pub fn cells(&self) -> usize {
        self.size.0 * self.size.1 * self.size.2
    }

    /// A field at the cells' centres, zero.
    pub fn centred_field(&self) -> Field {
        let (nx, ny, nz) = self.size;
        Field::centred(nx, ny, nz, self.cell)
    }

    /// The velocity at `p`: the grid's plus the wind.
    #[inline]
    pub fn velocity(&self, p: &Vector3<f64>) -> Vector3<f64> {
        Vector3::new(self.u.sample(p) + self.wind.x, self.v.sample(p), self.w.sample(p) + self.wind.y)
    }

    /// Where the fluid at `p` was `dt` ago (second-order Runge-Kutta).
    #[inline]
    pub fn trace(&self, p: &Vector3<f64>, dt: f64) -> Vector3<f64> {
        let mid = p - self.velocity(p) * (0.5 * dt);
        p - self.velocity(&mid) * dt
    }

    /// `f` carried along the flow for `dt`, by MacCormack's method: a semi-Lagrangian step
    /// forward, one back, and half the round trip's error corrected, clamped to the values
    /// the forward step interpolated between (so no new extremes). `walls` keeps the first and
    /// last levels at zero (the vertical velocity at the bottom and the top).
    pub fn advect(&self, f: &Field, dt: f64, walls: bool) -> Field {
        let fixed = |g: &Field, n: usize| walls && { let j = g.ijk(n).1; j == 0 || j == g.sy - 1 };
        let mut forward = f.clone();
        let mut bounds = vec![(0., 0.); f.data.len()];
        forward.data.par_iter_mut().zip(bounds.par_iter_mut()).enumerate().for_each(|(n, (out, b))| {
            if fixed(f, n) {
                *out = 0.;
                *b = (0., 0.);
                return;
            }
            let (value, lo, hi) = f.sample_bounded(&self.trace(&f.position(n), dt));
            *out = value;
            *b = (lo, hi);
        });
        let mut result = forward.clone();
        result.data.par_iter_mut().enumerate().for_each(|(n, out)| {
            if fixed(f, n) {
                return;
            }
            let back = forward.sample(&self.trace(&f.position(n), -dt));
            let (lo, hi) = bounds[n];
            *out = (forward.data[n] + 0.5 * (f.data[n] - back)).clamp(lo, hi);
        });
        result
    }

    /// The velocities carried along by themselves for `dt` (to be set with `set_velocity` once
    /// whatever else the same flow carries has been advected).
    pub fn advected_velocity(&self, dt: f64) -> (Field, Field, Field) {
        (self.advect(&self.u, dt, false), self.advect(&self.v, dt, true), self.advect(&self.w, dt, false))
    }

    pub fn set_velocity(&mut self, (u, v, w): (Field, Field, Field)) {
        (self.u, self.v, self.w) = (u, v, w);
    }

    /// The velocity at the centre of cell (i, j, k), wrapping i and k.
    #[inline]
    pub fn centred(&self, i: i64, j: usize, k: i64) -> Vector3<f64> {
        let (nx, _, nz) = self.size;
        let (i0, k0) = (i.rem_euclid(nx as i64) as usize, k.rem_euclid(nz as i64) as usize);
        let (i1, k1) = ((i0 + 1) % nx, (k0 + 1) % nz);
        Vector3::new(
            0.5 * (self.u.at(i0, j, k0) + self.u.at(i1, j, k0)),
            0.5 * (self.v.at(i0, j, k0) + self.v.at(i0, j + 1, k0)),
            0.5 * (self.w.at(i0, j, k0) + self.w.at(i0, j, k1)),
        )
    }

    /// Velocity gradients at the cells' centres, from the centred velocity: [d/dx, d/dy, d/dz]
    /// of (u, v, w).
    pub fn velocity_gradients(&self) -> Vec<[Vector3<f64>; 3]> {
        let (nx, ny, nz) = self.size;
        let h = self.cell;
        (0..nx * ny * nz).into_par_iter().map(|n| {
            let (i, j, k) = ((n % nx) as i64, n / (nx * nz), ((n / nx) % nz) as i64);
            let (up, down) = ((j + 1).min(ny - 1), j.saturating_sub(1));
            [
                (self.centred(i + 1, j, k) - self.centred(i - 1, j, k)) / (2. * h),
                (self.centred(i, up, k) - self.centred(i, down, k)) / ((up - down) as f64 * h),
                (self.centred(i, j, k + 1) - self.centred(i, j, k - 1)) / (2. * h),
            ]
        }).collect()
    }

    /// The squared strain rate |S|² = 2 S_ij S_ij at each cell's centre, from `velocity_gradients`.
    pub fn strain_rates(grads: &[[Vector3<f64>; 3]]) -> Vec<f64> {
        grads.par_iter().map(strain_rate).collect()
    }

    /// Diffuses momentum for `dt` with an eddy viscosity `nu` per cell (m²/s; averaged onto each
    /// face): one explicit step of ν ∇²u; free slip at the bottom and the top.
    pub fn diffuse_momentum(&mut self, nu: &[f64], dt: f64) {
        let (nx, ny, nz) = self.size;
        let h = self.cell;
        let slab = nx * nz;
        let c = |i: usize, j: usize, k: usize| i + nx * (k + nz * j);
        let tau = dt / (h * h);
        let diffuse = |f: &Field, nu_face: &(dyn Fn(usize, usize, usize) -> f64 + Sync), vertical: bool| -> Vec<f64> {
            (0..f.data.len()).into_par_iter().map(|n| {
                let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
                let x = f.data[n];
                if vertical && (j == 0 || j == ny) {
                    return x;
                }
                let at = |i: usize, j: usize, k: usize| f.data[i + nx * (k + nz * j)];
                let (ip, im, kp, km) = ((i + 1) % nx, (i + nx - 1) % nx, (k + 1) % nz, (k + nz - 1) % nz);
                let (jp, jm) = ((j + 1).min(f.sy - 1), j.saturating_sub(1));
                let lap = at(ip, j, k) + at(im, j, k) + at(i, j, kp) + at(i, j, km) + at(i, jp, k) + at(i, jm, k) - 6. * x;
                x + tau * nu_face(i, j, k) * lap
            }).collect()
        };
        let nu_u = |i: usize, j: usize, k: usize| 0.5 * (nu[c((i + nx - 1) % nx, j, k)] + nu[c(i, j, k)]);
        let nu_w = |i: usize, j: usize, k: usize| 0.5 * (nu[c(i, j, (k + nz - 1) % nz)] + nu[c(i, j, k)]);
        let nu_v = |i: usize, j: usize, k: usize| 0.5 * (nu[c(i, j - 1, k)] + nu[c(i, j.min(ny - 1), k)]);
        let u = diffuse(&self.u, &nu_u, false);
        let w = diffuse(&self.w, &nu_w, false);
        let v = diffuse(&self.v, &nu_v, true);
        self.u.data = u;
        self.v.data = v;
        self.w.data = w;
    }

    /// Vorticity confinement's force per unit mass at each cell's centre: ε h (N x ω), N the
    /// direction in which the vorticity's magnitude grows; zero for `eps` 0.
    pub fn vorticity_confinement(&self, eps: f64) -> Vec<Vector3<f64>> {
        let (nx, ny, nz) = self.size;
        let h = self.cell;
        if eps <= 0. {
            return vec![Vector3::zeros(); nx * ny * nz];
        }
        // Only for its indexing.
        let c = Field::new(nx, 1, nz, h, Vector3::zeros());
        let up = |j: usize| (j + 1).min(ny - 1);
        let down = |j: usize| j.saturating_sub(1);
        let omega: Vec<Vector3<f64>> = (0..nx * ny * nz).into_par_iter().map(|n| {
            let (i, j, k) = c.ijk(n);
            let (i, k) = (i as i64, k as i64);
            let dy = (up(j) - down(j)) as f64 * h;
            let ddx = (self.centred(i + 1, j, k) - self.centred(i - 1, j, k)) / (2. * h);
            let ddy = (self.centred(i, up(j), k) - self.centred(i, down(j), k)) / dy;
            let ddz = (self.centred(i, j, k + 1) - self.centred(i, j, k - 1)) / (2. * h);
            Vector3::new(ddy.z - ddz.y, ddz.x - ddx.z, ddx.y - ddy.x)
        }).collect();
        let mag = |i: i64, j: usize, k: i64| omega[c.idx(i.rem_euclid(nx as i64) as usize, j, k.rem_euclid(nz as i64) as usize)].norm();
        (0..nx * ny * nz).into_par_iter().map(|n| {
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
        }).collect()
    }

    /// Accelerates the flow for `dt` by forces per unit mass at the cells' centres, averaged
    /// onto the faces: `force`, and `buoyancy` upwards if given.
    pub fn apply_forces(&mut self, dt: f64, buoyancy: Option<&[f64]>, force: &[Vector3<f64>]) {
        let (nx, ny, nz) = self.size;
        let slab = nx * nz;
        let centre_idx = |i: usize, j: usize, k: usize| i + nx * (k + nz * j);
        self.u.data.par_iter_mut().enumerate().for_each(|(n, u)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            let a = centre_idx((i + nx - 1) % nx, j, k);
            *u += dt * 0.5 * (force[a].x + force[centre_idx(i, j, k)].x);
        });
        self.w.data.par_iter_mut().enumerate().for_each(|(n, w)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            let a = centre_idx(i, j, (k + nz - 1) % nz);
            *w += dt * 0.5 * (force[a].z + force[centre_idx(i, j, k)].z);
        });
        self.v.data.par_iter_mut().enumerate().for_each(|(n, v)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            if j == 0 || j == ny {
                return;
            }
            let (a, b) = (centre_idx(i, j - 1, k), centre_idx(i, j, k));
            *v += dt * 0.5 * match buoyancy {
                Some(buoyancy) => buoyancy[a] + buoyancy[b] + force[a].y + force[b].y,
                None => force[a].y + force[b].y,
            };
        });
    }

    /// Makes the velocity divergence-free: subtracts the gradient of φ, where ∇²φ = ∇·u
    /// (`pressure::solve_periodic`).
    pub fn project(&mut self) {
        let (nx, ny, nz) = self.size;
        let slab = nx * nz;
        let h = self.cell;
        let divergence = self.divergence();
        let phi = pressure::solve_periodic(divergence, self.size, h);
        let phi = |i: usize, j: usize, k: usize| phi[i + nx * (k + nz * j)];
        self.u.data.par_iter_mut().enumerate().for_each(|(n, u)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            *u -= (phi(i, j, k) - phi((i + nx - 1) % nx, j, k)) / h;
        });
        self.w.data.par_iter_mut().enumerate().for_each(|(n, w)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            *w -= (phi(i, j, k) - phi(i, j, (k + nz - 1) % nz)) / h;
        });
        self.v.data.par_iter_mut().enumerate().for_each(|(n, v)| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            if j > 0 && j < ny {
                *v -= (phi(i, j, k) - phi(i, j - 1, k)) / h;
            }
        });
    }

    /// The divergence at each cell's centre (1/s).
    pub fn divergence(&self) -> Vec<f64> {
        let (nx, ny, nz) = self.size;
        let slab = nx * nz;
        let h = self.cell;
        (0..nx * ny * nz).into_par_iter().map(|n| {
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            let du = self.u.at((i + 1) % nx, j, k) - self.u.at(i, j, k);
            let dv = self.v.at(i, j + 1, k) - self.v.at(i, j, k);
            let dw = self.w.at(i, j, (k + 1) % nz) - self.w.at(i, j, k);
            (du + dv + dw) / h
        }).collect()
    }

    /// A step short enough that nothing crosses more than a cell, and no longer than `max_step`.
    pub fn stable_step(&self, max_step: f64) -> f64 {
        let fastest = |f: &Field| f.data.par_iter().map(|v| v.abs()).reduce(|| 0., f64::max);
        let speed = (fastest(&self.u) + self.wind.x.abs())
            .max(fastest(&self.v))
            .max(fastest(&self.w) + self.wind.y.abs());
        max_step.min(self.cell / speed.max(1e-9))
    }
}

/// |S|² = 2 S_ij S_ij from the velocity gradient g[a][b] = d u_b / d x_a.
#[inline]
pub fn strain_rate(g: &[Vector3<f64>; 3]) -> f64 {
    let mut s2 = 0.;
    for a in 0..3 {
        for b in 0..3 {
            let sab = 0.5 * (g[a][b] + g[b][a]);
            s2 += sab * sab;
        }
    }
    2. * s2
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::noise::worley_hash;

    fn stirred(size: (usize, usize, usize)) -> Flow {
        let mut flow = Flow::new(size, 10., Vector2::zeros());
        for (n, x) in flow.u.data.iter_mut().enumerate() { *x = worley_hash(n as u32, 1, 2, 3) - 0.5; }
        for (n, x) in flow.w.data.iter_mut().enumerate() { *x = worley_hash(n as u32, 4, 5, 6) - 0.5; }
        let (nx, ny, nz) = size;
        for (n, x) in flow.v.data.iter_mut().enumerate() {
            let j = n / (nx * nz);
            *x = if j == 0 || j == ny { 0. } else { worley_hash(n as u32, 7, 8, 9) - 0.5 };
        }
        flow
    }

    #[test]
    fn test_projection_leaves_no_divergence_and_is_idempotent() {
        let mut flow = stirred((16, 8, 8));
        assert!(flow.divergence().iter().any(|d| d.abs() > 1e-3));
        flow.project();
        let worst = flow.divergence().iter().fold(0f64, |m, d| m.max(d.abs()));
        assert!(worst < 1e-10, "divergence {} after projecting", worst);
        let before = flow.clone();
        flow.project();
        for (a, b) in [(&flow.u, &before.u), (&flow.v, &before.v), (&flow.w, &before.w)] {
            assert!(a.data.iter().zip(&b.data).all(|(x, y)| (x - y).abs() < 1e-10));
        }
    }

    #[test]
    fn test_the_wind_carries_a_field_without_spreading_its_total() {
        let mut flow = Flow::new((32, 4, 8), 1., Vector2::new(2., 0.));
        let mut f = flow.centred_field();
        for k in 0..8 { for j in 0..4 { for i in 4..8 { let n = f.idx(i, j, k); f.data[n] = 1.; } } }
        let total: f64 = f.data.iter().sum();
        // Four steps of half a second at 2 m/s: four cells along x, exactly.
        for _ in 0..4 {
            let v = flow.advected_velocity(0.5);
            f = flow.advect(&f, 0.5, false);
            flow.set_velocity(v);
        }
        for i in 0..32 {
            let x = f.at(i, 1, 3);
            let want = if (8..12).contains(&i) { 1. } else { 0. };
            assert!((x - want).abs() < 1e-9, "cell {}: {} (wanted {})", i, x, want);
        }
        assert!((f.data.iter().sum::<f64>() - total).abs() < 1e-9);
    }

    #[test]
    fn test_confinement_pushes_across_a_vortex_not_along_it() {
        // A vortex tube along z: the force lies in x-y.
        let mut flow = Flow::new((16, 16, 8), 1., Vector2::zeros());
        let c = 8.;
        for n in 0..flow.u.data.len() {
            let p = flow.u.position(n);
            flow.u.data[n] = -(p.y - c) * (-((p.x - c).powi(2) + (p.y - c).powi(2)) / 8.).exp();
        }
        for n in 0..flow.v.data.len() {
            let p = flow.v.position(n);
            flow.v.data[n] = (p.x - c) * (-((p.x - c).powi(2) + (p.y - c).powi(2)) / 8.).exp();
        }
        let force = flow.vorticity_confinement(0.1);
        let biggest = force.iter().fold(0f64, |m, f| m.max(f.norm()));
        assert!(biggest > 1e-4);
        assert!(force.iter().all(|f| f.z.abs() < 1e-12));
    }
}
