//! Shallow water over uneven ground: the depth and velocity of water flowing over a bed, in
//! two dimensions, to steady flow.
//!
//! The shallow water (Saint-Venant) equations, the flow's depth h and momentum (hu, hv) over a
//! bed B, conserve mass and momentum with the water pressure hydrostatic:
//!
//! ```text
//! ∂h/∂t + ∂(hu)/∂x + ∂(hv)/∂z = 0
//! ∂(hu)/∂t + ∂(hu² + ½ g h²)/∂x + ∂(huv)/∂z = -g h ∂B/∂x - friction
//! ∂(hv)/∂t + ∂(huv)/∂x + ∂(hv² + ½ g h²)/∂z = -g h ∂B/∂z - friction
//! ```
//!
//! They make jumps of their own accord where rapid flow meets slow (as shocks, with Bélanger's
//! sequent depths), and water drawn down over steps; over the stones of a rocky stream they give
//! the flow its pattern: the tongues through chutes, the eddies behind stones, the jumps in
//! pools. What they leave out is the water's vertical acceleration (so a nappe over a step falls
//! as a steep chute, and short waves travel as long ones).
//!
//! They are solved by Kurganov and Petrova's central-upwind scheme (2007), which keeps water
//! at rest at rest over any bed (well balanced: the bed's slope and the pressure's gradient
//! cancel exactly), never makes a depth negative, and takes dry ground and stones standing out
//! of the water as they come. The bed is given at the corners of the cells, continuous and
//! piecewise bilinear; the state, the surface's elevation w = h + B and the momenta, by cell,
//! reconstructed piecewise linearly with the generalised minmod limiter (θ = 1.3) and kept above
//! the bed; the fluxes between cells from the one-sided local speeds of the waves; the velocity
//! from the momentum by their desingularised division, so thin films stay finite; two stages of
//! Runge-Kutta (Heun's, strong stability preserving), each a step a quarter of the time a wave
//! takes to cross a cell. Friction, by Manning's law for the bed's finer grains (the stones
//! large enough to stand on the grid are in the bed itself, their drag the pressure on them),
//! is taken implicitly after each step, so it can't reverse the flow.
//!
//! Water enters across the upstream edge at a given discharge per metre, at the depth that
//! discharge flows at uniformly there (by Manning's law on the bed's slope); leaves freely
//! across the downstream edge; and the sides are walls.
//!
//! - A. Kurganov, G. Petrova, "A second-order well-balanced positivity preserving
//!   central-upwind scheme for the Saint-Venant system", Communications in Mathematical
//!   Sciences 5(1), 2007.

#![allow(clippy::needless_range_loop)]

use rayon::prelude::*;

const G: f64 = 9.81;
/// The limiter's parameter, between 1 (most dissipative) and 2.
const THETA: f64 = 1.3;
/// The share of the largest stable step taken (a quarter of a cell's crossing in two
/// dimensions for positivity).
const CFL: f64 = 0.24;
/// Depths below this are dry, for dividing momentum by depth (metres).
const DRY: f64 = 1e-4;

/// A cell's state: the surface's elevation and the momenta along x and z.
type State = [f64; 3];

/// Water over a bed on a grid of square cells.
pub struct ShallowWater {
    pub nx: usize,
    pub nz: usize,
    pub cell: f64,
    /// The bed at the cells' corners, (nx + 1) by (nz + 1), row by row along x.
    corners: Vec<f64>,
    /// The bed at the cells' centres and at the middles of their faces: x faces (nx + 1 by nz),
    /// z faces (nx by nz + 1).
    centre: Vec<f64>,
    face_x: Vec<f64>,
    face_z: Vec<f64>,
    /// The state of each cell.
    pub state: Vec<State>,
    /// Manning's n.
    pub manning: f64,
    /// The discharge per metre entering across the upstream (x = 0) edge at each row, m²/s.
    pub inflow: Vec<f64>,
    /// The slope the inflow comes down, for its uniform depth (else the bed's over the first
    /// few cells).
    pub inflow_slope: Option<f64>,
    /// The time simulated, s.
    pub time: f64,
}

/// The generalised minmod of three slopes.
fn minmod(a: f64, b: f64, c: f64) -> f64 {
    if a > 0. && b > 0. && c > 0. { a.min(b).min(c) }
    else if a < 0. && b < 0. && c < 0. { a.max(b).max(c) }
    else { 0. }
}

/// Depths below which the velocity is desingularised (metres): films thinner than this move
/// slower than their momentum over their depth (as their friction would hold them anyway).
/// (At 0.1 mm, the reconstruction's thin films at the stones' edges ran at hundreds of metres a
/// second, and the steps were a hundredth of what the flow itself needs.)
const FILM: f64 = 5e-3;

/// Velocity from momentum and depth, desingularised (Kurganov and Petrova's (2.17)).
fn speed(h: f64, m: f64) -> f64 {
    let h4 = h.powi(4);
    std::f64::consts::SQRT_2 * h * m / (h4 + h4.max(FILM.powi(4))).sqrt()
}

/// The one-sided values of a cell's state at its faces: west, east, south, north.
#[derive(Clone, Copy, Default)]
struct Faces { w: [State; 4] }

impl ShallowWater {
    /// Dry ground `corners` ((nx + 1) by (nz + 1) heights, row by row along x) of cells `cell`
    /// across, its friction Manning's `manning`.
    pub fn new(corners: Vec<f64>, nx: usize, nz: usize, cell: f64, manning: f64) -> ShallowWater {
        assert_eq!(corners.len(), (nx + 1) * (nz + 1));
        let c = |i: usize, j: usize| corners[j * (nx + 1) + i];
        let face_x: Vec<f64> = (0..nz).flat_map(|j| (0..=nx).map(move |i| (i, j))).map(|(i, j)| 0.5 * (c(i, j) + c(i, j + 1))).collect();
        let face_z: Vec<f64> = (0..=nz).flat_map(|j| (0..nx).map(move |i| (i, j))).map(|(i, j)| 0.5 * (c(i, j) + c(i + 1, j))).collect();
        let centre: Vec<f64> = (0..nz).flat_map(|j| (0..nx).map(move |i| (i, j)))
            .map(|(i, j)| 0.25 * (c(i, j) + c(i + 1, j) + c(i, j + 1) + c(i + 1, j + 1))).collect();
        let state = centre.iter().map(|&b| [b, 0., 0.]).collect();
        ShallowWater { nx, nz, cell, corners, centre, face_x, face_z, state, manning, inflow: vec![0.; nz], inflow_slope: None, time: 0. }
    }

    fn fx(&self, i: usize, j: usize) -> f64 { self.face_x[j * (self.nx + 1) + i] }
    fn fz(&self, i: usize, j: usize) -> f64 { self.face_z[j * self.nx + i] }

    /// The bed at cell (i, j)'s centre.
    pub fn bed(&self, i: usize, j: usize) -> f64 { self.centre[j * self.nx + i] }

    /// The bed at corner (i, j).
    pub fn corner(&self, i: usize, j: usize) -> f64 { self.corners[j * (self.nx + 1) + i] }

    /// Cell (i, j)'s depth.
    pub fn depth(&self, i: usize, j: usize) -> f64 { (self.state[j * self.nx + i][0] - self.bed(i, j)).max(0.) }

    /// Cell (i, j)'s velocity (along x, along z).
    pub fn velocity(&self, i: usize, j: usize) -> (f64, f64) {
        let s = self.state[j * self.nx + i];
        let h = self.depth(i, j);
        (speed(h, s[1]), speed(h, s[2]))
    }

    /// Fill every cell to the level `level` where it is below it (water at rest).
    pub fn fill(&mut self, level: f64) {
        for (s, &b) in self.state.iter_mut().zip(&self.centre) { *s = [level.max(b), 0., 0.]; }
    }

    /// Start from near steady flow of `q` m²/s down x over the cells where `channel` is true:
    /// every hollow filled to where it spills (Priority-Flood, draining across the downstream
    /// edge), and in the channel the depth that discharge flows at uniformly on `slope` over
    /// that, moving downstream; so a run settles in a few crossings rather than filling every pool from dry.
    pub fn start_near_steady(&mut self, q: f64, slope: f64, channel: impl Fn(usize, usize) -> bool) {
        use std::cmp::Reverse;
        use std::collections::BinaryHeap;
        let (nx, nz) = (self.nx, self.nz);
        // Levels as integers of micrometres, for the heap's order.
        let key = |h: f64| (h * 1e6).round() as i64;
        let mut filled = vec![f64::NAN; nx * nz];
        let mut heap = BinaryHeap::new();
        for j in 0..nz {
            let k = j * nx + nx - 1;
            filled[k] = self.centre[k];
            heap.push(Reverse((key(filled[k]), k)));
        }
        while let Some(Reverse((_, k))) = heap.pop() {
            let (i, j) = (k % nx, k / nx);
            for (a, b) in [(i.wrapping_sub(1), j), (i + 1, j), (i, j.wrapping_sub(1)), (i, j + 1)] {
                if a >= nx || b >= nz { continue; }
                let n = b * nx + a;
                if !filled[n].is_nan() { continue; }
                filled[n] = self.centre[n].max(filled[k]);
                heap.push(Reverse((key(filled[n]), n)));
            }
        }
        let depth = (q * self.manning / slope.max(1e-3).sqrt()).powf(0.6);
        for j in 0..nz {
            for i in 0..nx {
                let k = j * nx + i;
                if !channel(i, j) {
                    self.state[k] = [filled[k], 0., 0.];
                    continue;
                }
                let w = filled[k] + depth;
                let h = w - self.centre[k];
                self.state[k] = [w, q * (h / depth).min(1.), 0.];
            }
        }
    }

    /// The water's volume, m³.
    pub fn volume(&self) -> f64 {
        self.state.iter().zip(&self.centre).map(|(s, b)| s[0] - b).sum::<f64>() * self.cell * self.cell
    }

    /// The discharge across column `i`'s west face, m³/s (by the cells either side's mean
    /// momentum).
    pub fn discharge(&self, i: usize) -> f64 {
        (0..self.nz).map(|j| self.state[j * self.nx + i.min(self.nx - 1)][1]).sum::<f64>() * self.cell
    }

    /// The faces' one-sided values for every cell, by the limited linear reconstruction, kept
    /// above the bed.
    fn reconstruct(&self, u: &[State]) -> Vec<Faces> {
        let (nx, nz) = (self.nx, self.nz);
        (0..nz).into_par_iter().flat_map_iter(|j| (0..nx).map(move |i| (i, j))).map(|(i, j)| {
            let k = j * nx + i;
            let mut f = Faces::default();
            // A dry neighbour standing above this cell's water is a wall at its level: its
            // surface (its bed) is no slope of the water's (else still water against a stone
            // would be pushed at it).
            // The surface, and the velocities (not the momenta: a face whose depth is clamped
            // to almost nothing kept its momentum, and their quotient ran at tens of metres a
            // second; a velocity limited between its neighbours' can't).
            let primitive = |n: usize| {
                let o = u[n];
                let h = (o[0] - self.centre[n]).max(0.);
                [o[0], speed(h, o[1]), speed(h, o[2])]
            };
            let q = primitive(k);
            let level = |n: usize| {
                let o = primitive(n);
                if q[0] - self.centre[k] >= DRY && u[n][0] - self.centre[n] < DRY && o[0] > q[0] { q } else { o }
            };
            for v in 0..3 {
                let sx = if i == 0 || i == nx - 1 { 0. } else {
                    let (a, b) = (level(k - 1)[v], level(k + 1)[v]);
                    minmod(THETA * (q[v] - a), 0.5 * (b - a), THETA * (b - q[v]))
                };
                let sz = if j == 0 || j == nz - 1 { 0. } else {
                    let (a, b) = (level(k - nx)[v], level(k + nx)[v]);
                    minmod(THETA * (q[v] - a), 0.5 * (b - a), THETA * (b - q[v]))
                };
                f.w[0][v] = q[v] - 0.5 * sx;
                f.w[1][v] = q[v] + 0.5 * sx;
                f.w[2][v] = q[v] - 0.5 * sz;
                f.w[3][v] = q[v] + 0.5 * sz;
            }
            // Kept above the bed at each face (Kurganov and Petrova's (2.13)–(2.14)): where one
            // side dips below, the slope is cut so it meets the bed there, the other side
            // rising to keep the mean.
            // A face whose bed stands above the cell's water is dry: its value is the water's
            // level, and no water crosses it (`rates` takes the bed there as the level).
            // (A dry cell's faces are kept at its bed's by the mean, as the scheme has it.)
            let wet = q[0] - self.centre[k] >= DRY;
            let fix = |lo: &mut f64, hi: &mut f64, b_lo: f64, b_hi: f64| {
                if *lo < b_lo {
                    if wet && q[0] < b_lo { *lo = q[0]; } else { *lo = b_lo; *hi = 2. * q[0] - b_lo; }
                } else if *hi < b_hi {
                    if wet && q[0] < b_hi { *hi = q[0]; } else { *hi = b_hi; *lo = 2. * q[0] - b_hi; }
                }
            };
            let (mut w0, mut w1) = (f.w[0][0], f.w[1][0]);
            fix(&mut w0, &mut w1, self.fx(i, j), self.fx(i + 1, j));
            f.w[0][0] = w0; f.w[1][0] = w1;
            let (mut w2, mut w3) = (f.w[2][0], f.w[3][0]);
            fix(&mut w2, &mut w3, self.fz(i, j), self.fz(i, j + 1));
            f.w[2][0] = w2; f.w[3][0] = w3;
            // Each face's momenta its depth times its velocities.
            let beds = [self.fx(i, j), self.fx(i + 1, j), self.fz(i, j), self.fz(i, j + 1)];
            for (face, b) in f.w.iter_mut().zip(beds) {
                let h = (face[0] - b).max(0.);
                face[1] *= h;
                face[2] *= h;
            }
            f
        }).collect()
    }

    /// The central-upwind flux across a face with bed `b`, from the state `l` on its low side
    /// and `r` on its high side, along the axis whose momentum is component `n` (1 for x, 2 for
    /// z); and the larger of the face's wave speeds.
    fn flux(l: State, r: State, b: f64, n: usize) -> (State, f64) {
        let t = 3 - n;
        let (hl, hr) = ((l[0] - b).max(0.), (r[0] - b).max(0.));
        let (ul, ur) = (speed(hl, l[n]), speed(hr, r[n]));
        let (vl, vr) = (speed(hl, l[t]), speed(hr, r[t]));
        let (cl, cr) = ((G * hl).sqrt(), (G * hr).sqrt());
        let ap = (ur + cr).max(ul + cl).max(0.);
        let am = (ur - cr).min(ul - cl).min(0.);
        if ap - am < 1e-12 { return ([0.; 3], 0.); }
        // The momenta recomputed from the desingularised velocities, for consistency.
        let (ml, mr) = (hl * ul, hr * ur);
        let flux_of = |h: f64, m: f64, u: f64, v: f64| {
            let mut f = [0.; 3];
            f[0] = m;
            f[n] = m * u + 0.5 * G * h * h;
            f[t] = m * v;
            f
        };
        let (fl, fr) = (flux_of(hl, ml, ul, vl), flux_of(hr, mr, ur, vr));
        let (sl, sr) = {
            let mut a = [l[0], 0., 0.];
            a[n] = ml;
            a[t] = hl * vl;
            let mut c = [r[0], 0., 0.];
            c[n] = mr;
            c[t] = hr * vr;
            (a, c)
        };
        let mut h = [0.; 3];
        for v in 0..3 {
            h[v] = (ap * fl[v] - am * fr[v] + ap * am * (sr[v] - sl[v])) / (ap - am);
        }
        (h, ap.max(-am))
    }

    /// The state just outside the upstream edge at row j: the inflow at its uniform depth.
    fn inflow_state(&self, j: usize, inside: State) -> State {
        let q = self.inflow[j];
        let b = self.fx(0, j);
        if q <= 0. { return [inside[0], -inside[1], inside[2]]; }
        // Uniform flow by Manning on the bed's slope down the first few cells.
        let n = 4.min(self.nx - 1);
        let slope = self.inflow_slope.unwrap_or_else(|| (self.bed(0, j) - self.bed(n, j)) / (n as f64 * self.cell)).max(1e-3);
        let h = (q * self.manning / slope.sqrt()).powf(0.6);
        [b + h, q, 0.]
    }

    /// The states either side of the face between cells `a` (low side) and `c` (high side),
    /// reconstructed as `l` and `r`, along the axis of momentum `n`: a dry cell standing above
    /// the other's water is a wall to it (the other's state reflected), until the water rises
    /// past it. (A cell whose centre stands above the water counts as dry though its lower part
    /// may be under it; without the wall, water flowed into such cells from still water.)
    fn across(&self, u: &[State], a: usize, c: usize, l: State, r: State, n: usize) -> (State, State) {
        let dry = |k: usize| u[k][0] - self.centre[k] < DRY;
        let reflect = |s: State| { let mut o = s; o[n] = -o[n]; o };
        if dry(c) && !dry(a) && u[c][0] >= l[0] { (l, reflect(l)) }
        else if dry(a) && !dry(c) && u[a][0] >= r[0] { (reflect(r), r) }
        else { (l, r) }
    }

    /// The rate of change of every cell's state, and the largest wave speed.
    fn rates(&self, u: &[State]) -> (Vec<State>, f64) {
        let (nx, nz, dx) = (self.nx, self.nz, self.cell);
        let faces = self.reconstruct(u);
        // Fluxes across x faces (nx + 1 by nz) and z faces (nx by nz + 1).
        let fx: Vec<(State, f64)> = (0..nz).into_par_iter().flat_map_iter(|j| (0..=nx).map(move |i| (i, j))).map(|(i, j)| {
            let b = self.fx(i, j);
            if i == 0 {
                let inside = faces[j * nx].w[0];
                let (mut f, a) = ShallowWater::flux(self.inflow_state(j, inside), inside, b, 1);
                // Exactly the discharge given (the scheme's flux from the inflow's state into a
                // deep pool carried a fifth less).
                if self.inflow[j] > 0. { f[0] = self.inflow[j]; }
                (f, a)
            } else if i == nx {
                // Leaving freely: the outside as the inside.
                let inside = faces[j * nx + nx - 1].w[1];
                ShallowWater::flux(inside, inside, b, 1)
            } else {
                let (l, r) = self.across(u, j * nx + i - 1, j * nx + i, faces[j * nx + i - 1].w[1], faces[j * nx + i].w[0], 1);
                ShallowWater::flux(l, r, b, 1)
            }
        }).collect();
        let fz: Vec<(State, f64)> = (0..=nz).into_par_iter().flat_map_iter(|j| (0..nx).map(move |i| (i, j))).map(|(i, j)| {
            let b = self.fz(i, j);
            if j == 0 || j == nz {
                // Walls: the outside the inside reflected.
                let inside = if j == 0 { faces[i].w[2] } else { faces[(nz - 1) * nx + i].w[3] };
                let outside = [inside[0], inside[1], -inside[2]];
                if j == 0 { ShallowWater::flux(outside, inside, b, 2) } else { ShallowWater::flux(inside, outside, b, 2) }
            } else {
                let (l, r) = self.across(u, (j - 1) * nx + i, j * nx + i, faces[(j - 1) * nx + i].w[3], faces[j * nx + i].w[2], 2);
                ShallowWater::flux(l, r, b, 2)
            }
        }).collect();
        let most = fx.par_iter().chain(fz.par_iter()).map(|f| f.1).reduce(|| 0., f64::max);
        let rates = (0..nz * nx).into_par_iter().map(|k| {
            let (i, j) = (k % nx, k / nx);
            let (w, e) = (fx[j * (nx + 1) + i].0, fx[j * (nx + 1) + i + 1].0);
            let (s, n) = (fz[j * nx + i].0, fz[(j + 1) * nx + i].0);
            let f = faces[k].w;
            // The bed's slope against the pressure, by the faces' depths (well balanced).
            // At a dry face, the bed only up to the water's level, where the water ends.
            let (bw, be) = (self.fx(i, j).min(f[0][0]), self.fx(i + 1, j).min(f[1][0]));
            let (bs, bn) = (self.fz(i, j).min(f[2][0]), self.fz(i, j + 1).min(f[3][0]));
            let hx = 0.5 * ((f[0][0] - bw) + (f[1][0] - be));
            let hz = 0.5 * ((f[2][0] - bs) + (f[3][0] - bn));
            [
                -(e[0] - w[0]) / dx - (n[0] - s[0]) / dx,
                -(e[1] - w[1]) / dx - (n[1] - s[1]) / dx - G * hx * (be - bw) / dx,
                -(e[2] - w[2]) / dx - (n[2] - s[2]) / dx - G * hz * (bn - bs) / dx,
            ]
        }).collect();
        (rates, most)
    }

    /// Keep every cell's surface at or above its bed, and dry cells still.
    fn clamp(&self, u: &mut [State]) {
        u.par_iter_mut().zip(self.centre.par_iter()).for_each(|(s, &b)| {
            if s[0] < b + DRY {
                if s[0] < b { s[0] = b; }
                s[1] = 0.;
                s[2] = 0.;
            }
        });
    }

    /// Advance by one step, at most `most` seconds; returns the step taken.
    pub fn step(&mut self, most: f64) -> f64 {
        let (k1, a) = self.rates(&self.state);
        let dt = if a > 0. { (CFL * self.cell / a).min(most) } else { most };
        let mut u1: Vec<State> = self.state.iter().zip(&k1).map(|(s, r)| [s[0] + dt * r[0], s[1] + dt * r[1], s[2] + dt * r[2]]).collect();
        self.clamp(&mut u1);
        let (k2, _) = self.rates(&u1);
        let mut u2: Vec<State> = self.state.iter().zip(u1.iter().zip(&k2))
            .map(|(s, (v, r))| {
                let mut o = [0.; 3];
                for c in 0..3 { o[c] = 0.5 * s[c] + 0.5 * (v[c] + dt * r[c]); }
                o
            }).collect();
        self.clamp(&mut u2);
        // Friction, implicitly: each momentum divided by 1 + dt g n² |u| / h^(4/3).
        let n2 = self.manning * self.manning;
        u2.par_iter_mut().zip(self.centre.par_iter()).for_each(|(s, &b)| {
            let h = s[0] - b;
            if h > DRY {
                let (u, v) = (speed(h, s[1]), speed(h, s[2]));
                let f = 1. + dt * G * n2 * (u * u + v * v).sqrt() / h.powf(4. / 3.);
                s[1] /= f;
                s[2] /= f;
            }
        });
        self.state = u2;
        self.time += dt;
        dt
    }

    /// Advance to time `until`.
    pub fn run(&mut self, until: f64) {
        while self.time < until {
            self.step(until - self.time);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bumpy bed, some of it standing above `level`.
    fn bumpy(n: usize) -> Vec<f64> {
        (0..(n + 1) * (n + 1)).map(|k| {
            let (i, j) = ((k % (n + 1)) as f64, (k / (n + 1)) as f64);
            0.3 * (i * 0.7).sin() * (j * 0.4).cos() + 0.2 * ((i + 2. * j) * 0.3).sin() + if (i - 10.).abs() < 3. && (j - 12.).abs() < 3. { 0.8 } else { 0. }
        }).collect()
    }

    #[test]
    fn test_a_lake_at_rest_stays_at_rest_over_a_rough_bed() {
        let n = 32;
        let mut sw = ShallowWater::new(bumpy(n), n, n, 0.1, 0.03);
        sw.fill(0.2);
        // Stones stand out of it.
        assert!((0..n).any(|i| sw.depth(i, 12) == 0.));
        let v0 = sw.volume();
        sw.run(2.);
        for j in 0..n {
            for i in 0..n {
                let s = sw.state[j * n + i];
                if sw.depth(i, j) > 0. { assert!((s[0] - 0.2).abs() < 1e-9, "{} {} {}", i, j, s[0]); }
                assert!(s[1].abs() < 1e-9 && s[2].abs() < 1e-9);
            }
        }
        assert!((sw.volume() - v0).abs() < 1e-9);
    }

    #[test]
    fn test_a_dam_break_keeps_its_water_positive_and_moves_at_ritters_speed() {
        // Water 1 m deep behind a dam at x = 5 m, dry beyond, flat bed: Ritter's front runs at
        // 2 √(g h0), slower in the scheme's numerical diffusion over the thin tip.
        let (nx, nz, dx) = (200, 2, 0.1);
        let mut sw = ShallowWater::new(vec![0.; (nx + 1) * (nz + 1)], nx, nz, dx, 0.);
        for j in 0..nz { for i in 0..50 { sw.state[j * nx + i][0] = 1.; } }
        let v0 = sw.volume();
        sw.run(1.);
        assert!(sw.state.iter().all(|s| s[0] >= 0.));
        assert!((sw.volume() - v0).abs() < 1e-9 * v0.max(1.));
        let front = (0..nx).rev().find(|&i| sw.depth(i, 0) > 1e-3).unwrap() as f64 * dx + 0.5 * dx;
        let ritter = 5. + 2. * (G * 1.).sqrt() * 1.;
        assert!(front > 5. + 0.8 * (ritter - 5.) && front < ritter + 0.2, "{} {}", front, ritter);
        // At the dam, Ritter's depth (4/9 h0) and speed (2/3 √(g h0)).
        let (h, (u, _)) = (sw.depth(50, 0), sw.velocity(50, 0));
        assert!((h - 4. / 9.).abs() < 0.03, "{}", h);
        assert!((u - 2. / 3. * G.sqrt()).abs() < 0.1, "{}", u);
    }

    #[test]
    fn test_flow_down_a_plane_reaches_mannings_normal_depth() {
        let (nx, nz, dx, s, n, q) = (120, 4, 0.1, 0.05, 0.03, 0.2);
        let corners = (0..(nx + 1) * (nz + 1)).map(|k| -s * (k % (nx + 1)) as f64 * dx).collect();
        let mut sw = ShallowWater::new(corners, nx, nz, dx, n);
        sw.inflow = vec![q; nz];
        sw.run(30.);
        let normal = (q * n / s.sqrt()).powf(0.6);
        let h = sw.depth(nx / 2, 1);
        assert!((h / normal - 1.).abs() < 0.02, "{} {}", h, normal);
        // Steady: as much leaves as enters (measured within the edges, whose cells' flat
        // reconstruction reads their momentum a little low).
        assert!((sw.discharge(nx - 5) / (q * nz as f64 * dx) - 1.).abs() < 0.01, "{}", sw.discharge(nx - 5) / (q * nz as f64 * dx));
    }

    #[test]
    fn test_a_jump_has_belangers_sequent_depths() {
        // Rapid flow down a steep chute onto a flat apron, the apron's end held deep by a
        // sill: the jump between keeps to Bélanger's d2/d1 = ½(√(1 + 8 Fr1²) - 1).
        let (nx, nz, dx) = (300, 2, 0.05);
        let bed = |x: f64| if x < 4. { 0.075 * (4. - x) } else if x > 13. { 0.08 } else { 0. };
        let corners = (0..(nx + 1) * (nz + 1)).map(|k| bed((k % (nx + 1)) as f64 * dx)).collect();
        let mut sw = ShallowWater::new(corners, nx, nz, dx, 0.02);
        sw.inflow = vec![0.3; nz];
        sw.run(40.);
        // Upstream of the jump, the rapid flow; downstream, the slow.
        let profile: Vec<(f64, f64)> = (80..260).map(|i| { let h = sw.depth(i, 0); (h, sw.velocity(i, 0).0 / (G * h).sqrt()) }).collect();
        let jump = profile.windows(2).position(|w| w[0].1 > 1. && w[1].1 <= 1.).expect("a jump");
        let (h1, f1) = profile[jump.saturating_sub(8)];
        let (h2, _) = profile[(jump + 20).min(profile.len() - 1)];
        let belanger = 0.5 * ((1. + 8. * f1 * f1).sqrt() - 1.);
        assert!(f1 > 1.5, "{}", f1);
        assert!((h2 / h1 / belanger - 1.).abs() < 0.1, "{} {} {}", h2 / h1, belanger, f1);
    }
}

