//! The flow: velocities on a staggered grid, carried along by themselves, pushed by forces and
//! kept divergence-free, in a box whose sides wrap round, are walls or are open, with solid
//! cells inside it.

use crate::fluid::grid::{Field, Value};
use crate::fluid::pressure::{self, Poisson};
use crate::na::{Vector2, Vector3};
use rayon::prelude::*;
use std::sync::Arc;

/// What one side of the box is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Boundary {
    /// It wraps round to the opposite side (which must be periodic too).
    Periodic,
    /// Nothing flows through it; fluid slips freely along it.
    Wall,
    /// Fluid flows in and out freely, the pressure beyond it the ambient (smoke leaving the top,
    /// fog spilling out of a valley).
    Open,
}

/// The box's sides, along x, y (up) and z, each its low end then its high end.
pub type Sides = [[Boundary; 2]; 3];

/// Periodic across (x and z), walls at the bottom and the top: the cumulus's domain, which
/// `pressure::solve_periodic` solves exactly.
pub const PERIODIC_ACROSS: Sides = [
    [Boundary::Periodic, Boundary::Periodic],
    [Boundary::Wall, Boundary::Wall],
    [Boundary::Periodic, Boundary::Periodic],
];

/// Ground below and open everywhere else: a patch of the open air.
pub const OPEN_AIR: Sides = [
    [Boundary::Open, Boundary::Open],
    [Boundary::Wall, Boundary::Open],
    [Boundary::Open, Boundary::Open],
];

/// An incompressible flow on a grid of `size` cells `cell` across, its sides `sides`, with a
/// steady `wind` carrying everything as well, and cells that are `solid` (obstacles, the ground
/// under a valley) in it.
#[derive(Clone)]
pub struct Flow<V: Value = f64> {
    pub size: (usize, usize, usize),
    pub cell: f64,
    /// The steady wind, m/s along x and z, added to the grid's velocities.
    pub wind: Vector2<f64>,
    pub sides: Sides,
    /// Which cells are solid, by `Field::idx` of a centred field; none if `None`.
    solid: Option<Arc<Vec<bool>>>,
    /// Velocities on the faces of the cells, along x, y (up) and z: `u` on the faces between
    /// cells across x, `v` on those between levels, `w` across z. Along an axis that isn't
    /// periodic there is one more face than cells, the first and last on the box's sides.
    /// Faces on a wall or beside a solid cell are held at zero.
    pub u: Field<V>,
    pub v: Field<V>,
    pub w: Field<V>,
    /// The last projection's potential (iterative solves start from it, so a saved simulation
    /// that is to resume identically keeps it).
    pub potential: Vec<f64>,
    /// How many iterations the last projection took (0 if solved exactly).
    pub iterations: usize,
    /// The iterative projection stops once no cell's residual exceeds this fraction of the
    /// largest divergence it started from.
    pub tolerance: f64,
    poisson: Option<Arc<Poisson>>,
}

impl<V: Value> Flow<V> {
    /// Still air (but for the wind), periodic across and walled above and below.
    pub fn new(size: (usize, usize, usize), cell: f64, wind: Vector2<f64>) -> Flow<V> {
        Flow::with_sides(size, cell, wind, PERIODIC_ACROSS)
    }

    /// Still air in a box with `sides`.
    pub fn with_sides(size: (usize, usize, usize), cell: f64, wind: Vector2<f64>, sides: Sides) -> Flow<V> {
        let (nx, ny, nz) = size;
        for (a, s) in sides.iter().enumerate() {
            assert!((s[0] == Boundary::Periodic) == (s[1] == Boundary::Periodic), "fluid: a periodic side needs a periodic opposite");
            assert!(a != 1 || s[0] != Boundary::Periodic, "fluid: the vertical can't be periodic");
        }
        let periodic = [sides[0][0] == Boundary::Periodic, false, sides[2][0] == Boundary::Periodic];
        assert!(nx >= 4 && ny >= 4 && nz >= 4, "fluid: the grid needs at least 4 cells along each axis");
        let h = cell;
        let extra = |a: usize| !periodic[a] as usize;
        Flow {
            size,
            cell,
            wind,
            sides,
            solid: None,
            u: Field::new(nx + extra(0), ny, nz, h, Vector3::new(0., 0.5, 0.5)).with_periodic(periodic),
            v: Field::new(nx, ny + 1, nz, h, Vector3::new(0.5, 0., 0.5)).with_periodic(periodic),
            w: Field::new(nx, ny, nz + extra(2), h, Vector3::new(0.5, 0.5, 0.)).with_periodic(periodic),
            potential: vec![0.; nx * ny * nz],
            iterations: 0,
            tolerance: 1e-5,
            poisson: None,
        }
    }

    /// Makes the cells for which `solid` (of a centred field's index) is true solid.
    pub fn set_solid(&mut self, solid: Vec<bool>) {
        assert_eq!(solid.len(), self.cells());
        self.solid = if solid.iter().any(|s| *s) { Some(Arc::new(solid)) } else { None };
        self.poisson = None;
        self.hold();
    }

    pub fn solid(&self) -> Option<&[bool]> {
        self.solid.as_deref().map(|s| s.as_slice())
    }

    #[inline]
    fn is_solid(&self, n: usize) -> bool {
        self.solid.as_ref().is_some_and(|s| s[n])
    }

    /// The cells' count.
    pub fn cells(&self) -> usize {
        self.size.0 * self.size.1 * self.size.2
    }

    /// Cells along axis `a`.
    #[inline]
    fn n(&self, a: usize) -> usize {
        [self.size.0, self.size.1, self.size.2][a]
    }

    #[inline]
    pub fn periodic(&self, a: usize) -> bool {
        self.sides[a][0] == Boundary::Periodic
    }

    /// Whether the projection can be solved exactly (`pressure::solve_periodic`).
    fn exactly_solvable(&self) -> bool {
        self.sides == PERIODIC_ACROSS && self.solid.is_none() && self.size.0.is_power_of_two() && self.size.2.is_power_of_two()
    }

    #[inline]
    fn cell_idx(&self, i: usize, j: usize, k: usize) -> usize {
        i + self.size.0 * (k + self.size.2 * j)
    }

    /// A field at the cells' centres, zero.
    pub fn centred_field(&self) -> Field<V> {
        let (nx, ny, nz) = self.size;
        Field::centred(nx, ny, nz, self.cell).with_periodic([self.periodic(0), false, self.periodic(2)])
    }

    /// The cells either side of cell `x` along axis `a`, and how many cells apart they are:
    /// wrapping round if it is periodic, otherwise the cell itself at the ends.
    #[inline]
    fn around(&self, x: usize, a: usize) -> (usize, usize, usize) {
        let n = self.n(a);
        if self.periodic(a) {
            ((x + n - 1) % n, (x + 1) % n, 2)
        } else {
            let (lo, hi) = (x.saturating_sub(1), (x + 1).min(n - 1));
            (lo, hi, hi - lo)
        }
    }

    /// The face on the upper side of cell `x` along axis `a`.
    #[inline]
    fn upper_face(&self, x: usize, a: usize) -> usize {
        if self.periodic(a) { (x + 1) % self.n(a) } else { x + 1 }
    }

    /// The cells either side of face `f` along axis `a`: none beyond the box.
    #[inline]
    fn beside(&self, f: usize, a: usize) -> (Option<usize>, Option<usize>) {
        let n = self.n(a);
        if self.periodic(a) {
            (Some((f + n - 1) % n), Some(f))
        } else {
            (f.checked_sub(1), (f < n).then_some(f))
        }
    }

    fn component(&self, a: usize) -> &Field<V> {
        [&self.u, &self.v, &self.w][a]
    }

    /// Whether the velocity across face (i, j, k) of component `a` is held at zero: on a wall,
    /// or beside a solid cell.
    #[inline]
    fn held(&self, a: usize, (i, j, k): (usize, usize, usize)) -> bool {
        let f = [i, j, k][a];
        let (lo, hi) = self.beside(f, a);
        let cell = |x: usize| {
            let mut c = [i, j, k];
            c[a] = x;
            self.cell_idx(c[0], c[1], c[2])
        };
        let side = |end: usize, x: Option<usize>| match x {
            None => self.sides[a][end] == Boundary::Wall,
            Some(x) => self.is_solid(cell(x)),
        };
        side(0, lo) || side(1, hi)
    }

    /// Sets the faces on walls and beside solids to zero.
    fn hold(&mut self) {
        for a in 0..3 {
            let field = self.component(a);
            let held: Vec<bool> = (0..field.data.len()).into_par_iter().map(|n| self.held(a, field.ijk(n))).collect();
            let f = match a { 0 => &mut self.u, 1 => &mut self.v, _ => &mut self.w };
            f.data.par_iter_mut().zip(held.par_iter()).for_each(|(x, h)| if *h { *x = V::default() });
        }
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
    /// the forward step interpolated between (so no new extremes).
    pub fn advect<W: Value>(&self, f: &Field<W>, dt: f64) -> Field<W> {
        self.advect_where(&[f], dt, |_| false).pop().unwrap()
    }

    /// Several fields carried along the flow for `dt`, as by `advect`; fields stored at the same
    /// points share the paths traced back and forth from them, most of the work.
    pub fn advect_all<W: Value>(&self, fields: &[&Field<W>], dt: f64) -> Vec<Field<W>> {
        let mut out: Vec<Option<Field<W>>> = vec![None; fields.len()];
        let mut done = vec![false; fields.len()];
        for a in 0..fields.len() {
            if done[a] {
                continue;
            }
            let group: Vec<usize> = (a..fields.len()).filter(|&b| !done[b] && same_points(fields[a], fields[b])).collect();
            let advected = self.advect_where(&group.iter().map(|&b| fields[b]).collect::<Vec<_>>(), dt, |_| false);
            for (b, f) in group.into_iter().zip(advected) {
                done[b] = true;
                out[b] = Some(f);
            }
        }
        out.into_iter().map(|f| f.unwrap()).collect()
    }

    /// As `advect_all` for fields all stored at the same points, the values where `fixed` held
    /// at zero.
    fn advect_where<W: Value>(&self, fields: &[&Field<W>], dt: f64, fixed: impl Fn(usize) -> bool + Sync) -> Vec<Field<W>> {
        let f = fields[0];
        let count = f.data.len();
        // Where each point's fluid was dt ago, and where it will be dt on.
        let (from, to): (Vec<Vector3<f64>>, Vec<Vector3<f64>>) = (0..count).into_par_iter().map(|n| {
            if fixed(n) {
                return (Vector3::zeros(), Vector3::zeros());
            }
            let p = f.position(n);
            // Both traces start with the velocity here: as `trace`, it found once.
            let v = self.velocity(&p);
            let along = |dt: f64| p - self.velocity(&(p - v * (0.5 * dt))) * dt;
            (along(dt), along(-dt))
        }).unzip();
        fields.par_iter().map(|f| {
            let mut forward = (*f).clone();
            let mut bounds = vec![(0f64, 0f64); count];
            forward.data.par_iter_mut().zip(bounds.par_iter_mut()).enumerate().for_each(|(n, (out, b))| {
                if fixed(n) {
                    *out = W::default();
                    *b = (0., 0.);
                    return;
                }
                let (value, lo, hi) = f.sample_bounded(&from[n]);
                *out = W::put(value);
                *b = (lo, hi);
            });
            let mut result = forward.clone();
            result.data.par_iter_mut().enumerate().for_each(|(n, out)| {
                if fixed(n) {
                    return;
                }
                let back = forward.sample(&to[n]);
                let (lo, hi) = bounds[n];
                *out = W::put((forward.data[n].get() + 0.5 * (f.data[n].get() - back)).clamp(lo, hi));
            });
            result
        }).collect()
    }

    /// The velocities carried along by themselves for `dt` (to be set with `set_velocity` once
    /// whatever else the same flow carries has been advected).
    pub fn advected_velocity(&self, dt: f64) -> (Field<V>, Field<V>, Field<V>) {
        let along = |a: usize| {
            let f = self.component(a);
            self.advect_where(&[f], dt, |n| self.held(a, f.ijk(n))).pop().unwrap()
        };
        (along(0), along(1), along(2))
    }

    pub fn set_velocity(&mut self, (u, v, w): (Field<V>, Field<V>, Field<V>)) {
        (self.u, self.v, self.w) = (u, v, w);
    }

    /// The velocity at the centre of cell (i, j, k).
    #[inline]
    pub fn centred(&self, i: usize, j: usize, k: usize) -> Vector3<f64> {
        let (i1, k1) = (self.upper_face(i, 0), self.upper_face(k, 2));
        Vector3::new(
            0.5 * (self.u.at(i, j, k) + self.u.at(i1, j, k)),
            0.5 * (self.v.at(i, j, k) + self.v.at(i, j + 1, k)),
            0.5 * (self.w.at(i, j, k) + self.w.at(i, j, k1)),
        )
    }

    /// Velocity gradients at the cells' centres, from the centred velocity: [d/dx, d/dy, d/dz]
    /// of (u, v, w).
    pub fn velocity_gradients(&self) -> Vec<[Vector3<f64>; 3]> {
        let (nx, ny, nz) = self.size;
        let h = self.cell;
        (0..nx * ny * nz).into_par_iter().map(|n| {
            let (i, j, k) = (n % nx, n / (nx * nz), (n / nx) % nz);
            let ((il, ih, di), (jl, jh, dj), (kl, kh, dk)) = (self.around(i, 0), self.around(j, 1), self.around(k, 2));
            [
                (self.centred(ih, j, k) - self.centred(il, j, k)) / (di as f64 * h),
                (self.centred(i, jh, k) - self.centred(i, jl, k)) / (dj as f64 * h),
                (self.centred(i, j, kh) - self.centred(i, j, kl)) / (dk as f64 * h),
            ]
        }).collect()
    }

    /// The squared strain rate |S|² = 2 S_ij S_ij at each cell's centre, from `velocity_gradients`.
    pub fn strain_rates(grads: &[[Vector3<f64>; 3]]) -> Vec<f64> {
        grads.par_iter().map(strain_rate).collect()
    }

    /// Diffuses momentum for `dt` with an eddy viscosity `nu` per cell (m²/s; averaged onto each
    /// face): one explicit step of ν ∇²u; free slip along walls.
    pub fn diffuse_momentum(&mut self, nu: &[f64], dt: f64) {
        let h = self.cell;
        let tau = dt / (h * h);
        let diffuse = |a: usize| -> Vec<V> {
            let f = self.component(a);
            let dims = [f.sx, f.sy, f.sz];
            // Along axis b from coordinate x: wrapping round, or held at the ends.
            let step = |x: usize, b: usize, up: bool| -> usize {
                let n = dims[b];
                match (b != 1 && f.periodic[b], up) {
                    (true, true) => (x + 1) % n,
                    (true, false) => (x + n - 1) % n,
                    (false, true) => (x + 1).min(n - 1),
                    (false, false) => x.saturating_sub(1),
                }
            };
            (0..f.data.len()).into_par_iter().map(|n| {
                let (i, j, k) = f.ijk(n);
                let x = f.data[n].get();
                if self.held(a, (i, j, k)) {
                    return f.data[n];
                }
                let at = |i: usize, j: usize, k: usize| f.at(i, j, k);
                let (ip, im, kp, km) = (step(i, 0, true), step(i, 0, false), step(k, 2, true), step(k, 2, false));
                let (jp, jm) = (step(j, 1, true), step(j, 1, false));
                let lap = at(ip, j, k) + at(im, j, k) + at(i, j, kp) + at(i, j, km) + at(i, jp, k) + at(i, jm, k) - 6. * x;
                let face = [i, j, k][a];
                let cell = |x: usize| {
                    let mut c = [i, j, k];
                    c[a] = x;
                    nu[self.cell_idx(c[0], c[1], c[2])]
                };
                let nu_face = match self.beside(face, a) {
                    (Some(lo), Some(hi)) => 0.5 * (cell(lo) + cell(hi)),
                    (Some(x), None) | (None, Some(x)) => cell(x),
                    (None, None) => 0.,
                };
                V::put(x + tau * nu_face * lap)
            }).collect()
        };
        let u = diffuse(0);
        let w = diffuse(2);
        let v = diffuse(1);
        self.u.data = u;
        self.v.data = v;
        self.w.data = w;
    }

    /// One explicit step for `dt` of diffusion of `f`, at the cells' centres, with a diffusivity
    /// of `ratio` times `nu` (per cell, m²/s; averaged at each face): fluxes between neighbours,
    /// none through the box's sides (but those that wrap round) or into solid cells. Stable
    /// while dt K / h² stays under 1/6.
    pub fn diffuse<W: Value>(&self, f: &mut Field<W>, nu: &[f64], ratio: f64, dt: f64) {
        let (nx, ny, nz) = self.size;
        let slab = nx * nz;
        let tau = dt / (f.h * f.h);
        let c = |i: usize, j: usize, k: usize| i + nx * (k + nz * j);
        let half = 0.5 * ratio;
        let (px, pz) = (self.periodic(0), self.periodic(2));
        let old = f.data.clone();
        f.data.par_iter_mut().enumerate().for_each(|(n, x)| {
            if self.is_solid(n) {
                return;
            }
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            let here = old[n].get();
            let mut change = 0.;
            let mut flux = |m: usize| if !self.is_solid(m) { change += half * (nu[n] + nu[m]) * (old[m].get() - here) };
            if px { flux(c((i + 1) % nx, j, k)); } else if i + 1 < nx { flux(c(i + 1, j, k)); }
            if px { flux(c((i + nx - 1) % nx, j, k)); } else if i > 0 { flux(c(i - 1, j, k)); }
            if pz { flux(c(i, j, (k + 1) % nz)); } else if k + 1 < nz { flux(c(i, j, k + 1)); }
            if pz { flux(c(i, j, (k + nz - 1) % nz)); } else if k > 0 { flux(c(i, j, k - 1)); }
            if j + 1 < ny { flux(c(i, j + 1, k)); }
            if j > 0 { flux(c(i, j - 1, k)); }
            *x = W::put(here + tau * change);
        });
    }

    /// Vorticity confinement's force per unit mass at each cell's centre: ε h (N x ω), N the
    /// direction in which the vorticity's magnitude grows; zero for `eps` 0.
    pub fn vorticity_confinement(&self, eps: f64) -> Vec<Vector3<f64>> {
        let (nx, ny, nz) = self.size;
        let h = self.cell;
        if eps <= 0. {
            return vec![Vector3::zeros(); nx * ny * nz];
        }
        let ijk = |n: usize| (n % nx, n / (nx * nz), (n / nx) % nz);
        let omega: Vec<Vector3<f64>> = (0..nx * ny * nz).into_par_iter().map(|n| {
            let (i, j, k) = ijk(n);
            let ((il, ih, di), (jl, jh, dj), (kl, kh, dk)) = (self.around(i, 0), self.around(j, 1), self.around(k, 2));
            let ddx = (self.centred(ih, j, k) - self.centred(il, j, k)) / (di as f64 * h);
            let ddy = (self.centred(i, jh, k) - self.centred(i, jl, k)) / (dj as f64 * h);
            let ddz = (self.centred(i, j, kh) - self.centred(i, j, kl)) / (dk as f64 * h);
            Vector3::new(ddy.z - ddz.y, ddz.x - ddx.z, ddx.y - ddy.x)
        }).collect();
        let mag = |i: usize, j: usize, k: usize| omega[self.cell_idx(i, j, k)].norm();
        (0..nx * ny * nz).into_par_iter().map(|n| {
            let (i, j, k) = ijk(n);
            let ((il, ih, di), (jl, jh, dj), (kl, kh, dk)) = (self.around(i, 0), self.around(j, 1), self.around(k, 2));
            let grad = Vector3::new(
                (mag(ih, j, k) - mag(il, j, k)) / (di as f64 * h),
                (mag(i, jh, k) - mag(i, jl, k)) / (dj as f64 * h),
                (mag(i, j, kh) - mag(i, j, kl)) / (dk as f64 * h),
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
        let updated = |a: usize| -> Vec<V> {
            let f = self.component(a);
            (0..f.data.len()).into_par_iter().map(|n| {
                let (i, j, k) = f.ijk(n);
                let x = f.data[n];
                if self.held(a, (i, j, k)) {
                    return x;
                }
                let cell = |x: usize| {
                    let mut c = [i, j, k];
                    c[a] = x;
                    self.cell_idx(c[0], c[1], c[2])
                };
                let (lo, hi) = match self.beside([i, j, k][a], a) {
                    (Some(lo), Some(hi)) => (cell(lo), cell(hi)),
                    (Some(x), None) | (None, Some(x)) => (cell(x), cell(x)),
                    (None, None) => return x,
                };
                V::put(x.get() + dt * 0.5 * match (a, buoyancy) {
                    (1, Some(b)) => b[lo] + b[hi] + force[lo].y + force[hi].y,
                    _ => force[lo][a] + force[hi][a],
                })
            }).collect()
        };
        let (u, v, w) = (updated(0), updated(1), updated(2));
        self.u.data = u;
        self.v.data = v;
        self.w.data = w;
    }

    /// Makes the velocity divergence-free: subtracts the gradient of φ, where ∇²φ = ∇·u, φ zero
    /// beyond open sides. Solved exactly where the box allows (`pressure::solve_periodic`),
    /// otherwise iteratively (`pressure::Poisson`) from the last projection's potential.
    pub fn project(&mut self) {
        let h = self.cell;
        self.hold();
        let divergence = self.divergence();
        if self.exactly_solvable() {
            self.potential = pressure::solve_periodic(divergence, self.size, h);
            self.iterations = 0;
        } else {
            if self.poisson.is_none() {
                self.poisson = Some(Arc::new(Poisson::new(self.size, [self.periodic(0), false, self.periodic(2)],
                    self.sides.map(|s| s.map(|b| b == Boundary::Open)), self.solid.as_deref().map(|s| s.as_slice()))));
            }
            let poisson = self.poisson.clone().unwrap();
            self.iterations = poisson.solve(&divergence, h, &mut self.potential, self.tolerance, 200);
        }
        let subtract = |a: usize| -> Vec<V> {
            let f = self.component(a);
            let phi = &self.potential;
            (0..f.data.len()).into_par_iter().map(|n| {
                let (i, j, k) = f.ijk(n);
                if self.held(a, (i, j, k)) {
                    return V::default();
                }
                let cell = |x: Option<usize>| x.map_or(0., |x| {
                    let mut c = [i, j, k];
                    c[a] = x;
                    phi[self.cell_idx(c[0], c[1], c[2])]
                });
                let (lo, hi) = self.beside([i, j, k][a], a);
                V::put(f.data[n].get() - (cell(hi) - cell(lo)) / h)
            }).collect()
        };
        let (u, v, w) = (subtract(0), subtract(1), subtract(2));
        self.u.data = u;
        self.v.data = v;
        self.w.data = w;
    }

    /// The divergence at each cell's centre (1/s); zero in solid cells.
    pub fn divergence(&self) -> Vec<f64> {
        let (nx, ny, nz) = self.size;
        let slab = nx * nz;
        let h = self.cell;
        (0..nx * ny * nz).into_par_iter().map(|n| {
            if self.is_solid(n) {
                return 0.;
            }
            let (i, j, k) = (n % nx, n / slab, (n / nx) % nz);
            let du = self.u.at(self.upper_face(i, 0), j, k) - self.u.at(i, j, k);
            let dv = self.v.at(i, j + 1, k) - self.v.at(i, j, k);
            let dw = self.w.at(i, j, self.upper_face(k, 2)) - self.w.at(i, j, k);
            (du + dv + dw) / h
        }).collect()
    }

    /// A step in which nothing crosses more than `courant` cells, and no longer than
    /// `max_step`. The advection is stable at any step (MacCormack's, clamped), but the further
    /// a step carries the fluid the less the paths traced through it follow its turns.
    pub fn stable_step(&self, max_step: f64, courant: f64) -> f64 {
        let fastest = |f: &Field<V>| f.data.par_iter().map(|v| v.get().abs()).reduce(|| 0., f64::max);
        let speed = (fastest(&self.u) + self.wind.x.abs())
            .max(fastest(&self.v))
            .max(fastest(&self.w) + self.wind.y.abs());
        max_step.min(courant * self.cell / speed.max(1e-9))
    }
}

/// Whether two fields' values are at the same points.
fn same_points<W: Value>(a: &Field<W>, b: &Field<W>) -> bool {
    (a.sx, a.sy, a.sz, a.h, a.offset, a.periodic) == (b.sx, b.sy, b.sz, b.h, b.offset, b.periodic)
}

/// |S|² = 2 S_ij S_ij from the velocity gradient g[a][b] = d u_b / d x_a.
#[inline]
#[allow(clippy::needless_range_loop)]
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
        let mut flow: Flow = Flow::new(size, 10., Vector2::zeros());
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
        let mut flow: Flow = Flow::new((32, 4, 8), 1., Vector2::new(2., 0.));
        let mut f = flow.centred_field();
        for k in 0..8 { for j in 0..4 { for i in 4..8 { let n = f.idx(i, j, k); f.data[n] = 1.; } } }
        let total: f64 = f.data.iter().sum();
        // Four steps of half a second at 2 m/s: four cells along x, exactly.
        for _ in 0..4 {
            let v = flow.advected_velocity(0.5);
            f = flow.advect(&f, 0.5);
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
        let mut flow: Flow = Flow::new((16, 16, 8), 1., Vector2::zeros());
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

    /// Random velocities on every face that isn't held.
    fn stir(flow: &mut Flow) {
        for a in 0..3 {
            let f = flow.component(a).clone();
            let values: Vec<f64> = (0..f.data.len()).map(|n| {
                if flow.held(a, f.ijk(n)) { 0. } else { worley_hash(n as u32, a as u32, 2, 3) - 0.5 }
            }).collect();
            match a { 0 => flow.u.data = values, 1 => flow.v.data = values, _ => flow.w.data = values }
        }
    }

    fn worst_divergence(flow: &Flow) -> f64 {
        flow.divergence().iter().fold(0f64, |m, d| m.max(d.abs()))
    }

    #[test]
    fn test_multigrid_agrees_with_the_exact_solve() {
        let mut flow = stirred((16, 8, 16));
        let divergence = flow.divergence();
        let exact = pressure::solve_periodic(divergence.clone(), flow.size, flow.cell);
        let poisson = Poisson::new(flow.size, [true, false, true], [[false; 2]; 3], None);
        assert!(poisson.depth() >= 2);
        let mut phi = vec![0.; flow.cells()];
        let iterations = poisson.solve(&divergence, flow.cell, &mut phi, 1e-10, 200);
        assert!(iterations < 40, "{} iterations", iterations);
        // The same up to a constant.
        let offset = phi[0] - exact[0];
        let worst = phi.iter().zip(&exact).fold(0f64, |m, (a, b)| m.max((a - offset - b).abs()));
        let scale = exact.iter().fold(0f64, |m, x| m.max(x.abs()));
        assert!(worst < 1e-7 * scale, "differs by {} of {}", worst, scale);
        flow.project();
        assert_eq!(flow.iterations, 0);
    }

    #[test]
    fn test_projection_around_a_solid_sphere_in_a_walled_box() {
        let wall = [Boundary::Wall, Boundary::Wall];
        let size = (32, 24, 16);
        let mut flow: Flow = Flow::with_sides(size, 0.5, Vector2::zeros(), [wall, wall, wall]);
        let centre = Vector3::new(8., 6., 4.);
        let solid: Vec<bool> = (0..flow.cells()).map(|n| (flow.centred_field().position(n) - centre).norm() < 3.).collect();
        flow.set_solid(solid.clone());
        flow.tolerance = 1e-8;
        stir(&mut flow);
        flow.project();
        assert!(flow.iterations > 0 && flow.iterations < 40, "{} iterations", flow.iterations);
        let worst = worst_divergence(&flow);
        assert!(worst < 1e-5, "divergence {} after projecting", worst);
        // Nothing through the walls or into the sphere.
        for a in 0..3 {
            let f = flow.component(a);
            for n in 0..f.data.len() {
                if flow.held(a, f.ijk(n)) {
                    assert_eq!(f.data[n], 0.);
                }
            }
        }
        // Projecting again changes little.
        let before = flow.clone();
        flow.project();
        assert!(flow.u.data.iter().zip(&before.u.data).all(|(a, b)| (a - b).abs() < 1e-5));
    }

    #[test]
    fn test_a_rising_column_draws_air_in_at_open_sides_and_out_at_the_top() {
        // Air pushed up through a column over the ground, as a plume's buoyancy does: in the
        // open, the projection draws air in from the sides and lets it out at the top; in a
        // closed box, it can only turn round.
        let through = |sides: Sides| {
            let mut flow: Flow = Flow::with_sides((16, 16, 16), 1., Vector2::zeros(), sides);
            flow.tolerance = 1e-8;
            for j in 1..16 {
                for (i, k) in [(7, 7), (7, 8), (8, 7), (8, 8)] {
                    let n = flow.v.idx(i, j, k);
                    flow.v.data[n] = 1.;
                }
            }
            flow.project();
            assert!(worst_divergence(&flow) < 1e-6);
            assert!(flow.v.data[..16 * 16].iter().all(|v| *v == 0.), "the ground is a wall");
            let top: f64 = (0..16 * 16).map(|m| flow.v.at(m % 16, 16, m / 16)).sum();
            let sides: f64 = (0..16 * 16).map(|m| flow.u.at(0, m / 16, m % 16) - flow.u.at(16, m / 16, m % 16)
                + flow.w.at(m % 16, m / 16, 0) - flow.w.at(m % 16, m / 16, 16)).sum();
            (top, sides)
        };
        let (top, sides) = through(OPEN_AIR);
        assert!(top > 0.5, "{} leaves through the top", top);
        assert!((top - sides).abs() < 1e-6 * top.max(1.), "{} in at the sides, {} out at the top", sides, top);
        let wall = [Boundary::Wall, Boundary::Wall];
        let (top, sides) = through([wall, wall, wall]);
        assert!(top == 0. && sides == 0.);
    }

    #[test]
    fn test_multigrid_iterations_hardly_grow_with_the_grid() {
        let wall = [Boundary::Wall, Boundary::Wall];
        let iterations = |n: usize| {
            let mut flow: Flow = Flow::with_sides((n, n, n), 1., Vector2::zeros(), [wall, [Boundary::Wall, Boundary::Open], wall]);
            stir(&mut flow);
            flow.project();
            assert!(worst_divergence(&flow) < 1e-4);
            flow.iterations
        };
        let (small, large) = (iterations(16), iterations(64));
        assert!(large <= small + 8, "{} iterations at 16³, {} at 64³", small, large);
    }

    /// Times projections around a sphere in the open air, cold and warm started, at a few sizes
    /// (`cargo test --release measure_projection -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn measure_projection() {
        for n in [32, 64, 128] {
            let mut flow: Flow = Flow::with_sides((n, n, n), 1., Vector2::zeros(), OPEN_AIR);
            let centre = Vector3::new(0.5, 0.3, 0.5) * n as f64;
            let field = flow.centred_field();
            flow.set_solid((0..flow.cells()).map(|m| (field.position(m) - centre).norm() < 0.15 * n as f64).collect());
            stir(&mut flow);
            let start = web_time::Instant::now();
            flow.project();
            let cold = (start.elapsed().as_secs_f64(), flow.iterations);
            // A small change, as from one step to the next.
            for x in flow.u.data.iter_mut().step_by(7) { *x += 0.01; }
            let start = web_time::Instant::now();
            flow.project();
            let warm = (start.elapsed().as_secs_f64(), flow.iterations);
            let poisson = flow.poisson.clone().unwrap();
            let divergence = flow.divergence();
            let mut phi = vec![0.; flow.cells()];
            let start = web_time::Instant::now();
            let solved = poisson.solve(&divergence, flow.cell, &mut phi, flow.tolerance, 200);
            let solve = start.elapsed().as_secs_f64();
            for tolerance in [1e-4, 1e-5] {
                let mut phi = vec![0.; flow.cells()];
                let start = web_time::Instant::now();
                let k = poisson.solve(&divergence, flow.cell, &mut phi, tolerance, 200);
                eprintln!("  tolerance {:.0e}: {} iterations, {:.3} s", tolerance, k, start.elapsed().as_secs_f64());
            }
            let start = web_time::Instant::now();
            flow.hold();
            let hold = start.elapsed().as_secs_f64();
            eprintln!("{}³: cold {:.3} s ({} iterations), warm {:.3} s ({} iterations), divergence {:.1e}; the solve alone {:.3} s ({} iterations), holding the faces {:.3} s",
                n, cold.0, cold.1, warm.0, warm.1, worst_divergence(&flow), solve, solved, hold);
        }
    }
}
