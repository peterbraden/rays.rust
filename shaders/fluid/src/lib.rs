//! The fluid solver's kernels for the GPU, in Rust, compiled to SPIR-V by rust-gpu: a smoke
//! simulation's step (the renderer's `procedural::smoke` on `fluid::Flow`) as compute kernels
//! over buffers that stay on the device, step after step (`fluid::gpu` in the renderer runs
//! them).
//!
//! Each kernel is a function of one cell or face (`advect_forward`, `relax`, ...) returning
//! what is written there, and an entry point that writes it: so the CPU can run the same
//! functions, and the renderer's tests compare them with `Flow`'s.
//!
//! The grid is the renderer's: cells `size` across, each `step.x` metres; values at cells'
//! centres, or on their faces (u across x on `nx + 1` faces, v up on `ny + 1`, w across z on
//! `nz + 1`), indexed `i + sx (k + sz j)` (x fastest, then z, then y, so a level is
//! contiguous). Each side of the box is a wall or open (`OPEN` bits); periodic sides are the
//! CPU's alone. Solid cells (`solid`, one u32 each) hold their faces still.
#![cfg_attr(target_arch = "spirv", no_std)]
#![allow(clippy::too_many_arguments)]

#[allow(unused_imports)]
use spirv_std::glam::{UVec3, UVec4, Vec3, Vec4, Vec4Swizzles};
#[allow(unused_imports)]
use spirv_std::num_traits::Float;
#[allow(unused_imports)]
use spirv_std::spirv;

pub use spirv_std::glam;

/// Invocations a workgroup, and workgroups along x at most: a dispatch of more is two-dimensional,
/// and an invocation's item is `gid.x + gid.y * MAX_GROUPS * WORKGROUP` (`item`).
pub const WORKGROUP: u32 = 64;
pub const MAX_GROUPS: u32 = 65535;
/// Grids the multigrid may have.
pub const LEVELS: usize = 8;

/// What a dispatch works on (`Pass::which.x`).
pub const U: u32 = 0;
pub const V: u32 = 1;
pub const W: u32 = 2;
pub const TEMPERATURE: u32 = 3;
pub const SOOT: u32 = 4;

/// In `links`: a cell is fluid.
pub const FLUID: u32 = 64;
/// In `solid`, a word a cell: it is solid; it is the source's.
pub const SOLID: u32 = 1;
pub const SOURCE: u32 = 2;

/// The simulation's parameters, the same for every dispatch of a step.
#[derive(Copy, Clone)]
#[cfg_attr(not(target_arch = "spirv"), derive(bytemuck::Pod, bytemuck::Zeroable, Debug))]
#[repr(C)]
pub struct FluidParams {
    /// Cells along x, y and z; and the open sides, bit 2a + e for the low (e 0) or high (e 1)
    /// end along axis a (the others are walls).
    pub size: UVec4,
    /// The cells' size (m), the step (s), and the steady wind along x and z (m/s), which the
    /// sponge restores near the open sides (the grid's velocity is the whole wind).
    pub step: Vec4,
    /// The ambient temperature (K), the soot's weight in the buoyancy (m/s² per unit),
    /// vorticity confinement's strength, and the scalars' eddy diffusivity over the eddy
    /// viscosity.
    pub smoke: Vec4,
    /// The mixing length per metre from the source, what the temperature's excess and the
    /// soot keep over the step other than by mixing (exp(-rate dt)), and the sponge's rate at
    /// the open sides (1/s).
    pub mixing: Vec4,
    /// The source's centre (m).
    pub source: Vec4,
    /// The source's temperature excess (K), soot, speed (m/s) and flicker.
    pub feed: Vec4,
    /// The step's number, the seed, and the multigrid's levels.
    pub counts: UVec4,
    /// Each multigrid level's cells along x, y and z, and where its cells start in `links`
    /// and `diag`.
    pub levels: [UVec4; LEVELS],
    /// Where each level's potential and right-hand side start in `mg`.
    pub level_at: [UVec4; LEVELS],
}

/// What one dispatch works on: the field (`U`..`SOOT`) or level, and a colour.
#[derive(Copy, Clone)]
#[cfg_attr(not(target_arch = "spirv"), derive(bytemuck::Pod, bytemuck::Zeroable, Debug))]
#[repr(C)]
pub struct Pass {
    pub which: UVec4,
}

const SMAGORINSKY: f32 = 0.17;
const GRAVITY: f32 = 9.81;
const SPONGE_CELLS: u32 = 4;

/// The item an invocation is to work on.
#[inline]
pub fn item(gid: UVec3) -> u32 {
    gid.x + gid.y * (MAX_GROUPS * WORKGROUP)
}

/// How a field is laid out: values along x, y and z, and the first one's place in cells.
#[derive(Copy, Clone)]
pub struct Layout {
    pub n: UVec3,
    pub offset: Vec3,
}

pub fn layout(p: &FluidParams, kind: u32) -> Layout {
    let (nx, ny, nz) = (p.size.x, p.size.y, p.size.z);
    if kind == U {
        Layout { n: UVec3::new(nx + 1, ny, nz), offset: Vec3::new(0., 0.5, 0.5) }
    } else if kind == V {
        Layout { n: UVec3::new(nx, ny + 1, nz), offset: Vec3::new(0.5, 0., 0.5) }
    } else if kind == W {
        Layout { n: UVec3::new(nx, ny, nz + 1), offset: Vec3::new(0.5, 0.5, 0.) }
    } else {
        Layout { n: UVec3::new(nx, ny, nz), offset: Vec3::new(0.5, 0.5, 0.5) }
    }
}

impl Layout {
    #[inline]
    pub fn len(&self) -> u32 {
        self.n.x * self.n.y * self.n.z
    }

    #[inline]
    pub fn index(&self, i: u32, j: u32, k: u32) -> u32 {
        i + self.n.x * (k + self.n.z * j)
    }

    #[inline]
    pub fn coords(&self, n: u32) -> UVec3 {
        UVec3::new(n % self.n.x, n / (self.n.x * self.n.z), (n / self.n.x) % self.n.z)
    }

    /// Where value `n` is (m).
    #[inline]
    pub fn position(&self, n: u32, h: f32) -> Vec3 {
        let c = self.coords(n);
        (Vec3::new(c.x as f32, c.y as f32, c.z as f32) + self.offset) * h
    }
}

#[inline]
fn axis(v: UVec3, a: u32) -> u32 {
    if a == 0 { v.x } else if a == 1 { v.y } else { v.z }
}

#[inline]
fn with_axis(v: UVec3, a: u32, x: u32) -> UVec3 {
    if a == 0 { UVec3::new(x, v.y, v.z) } else if a == 1 { UVec3::new(v.x, x, v.z) } else { UVec3::new(v.x, v.y, x) }
}

#[inline]
fn axisf(v: Vec3, a: u32) -> f32 {
    if a == 0 { v.x } else if a == 1 { v.y } else { v.z }
}

#[inline]
fn cell(p: &FluidParams, c: UVec3) -> u32 {
    c.x + p.size.x * (c.z + p.size.z * c.y)
}

#[inline]
fn cells(p: &FluidParams) -> UVec3 {
    UVec3::new(p.size.x, p.size.y, p.size.z)
}

#[inline]
fn open(p: &FluidParams, a: u32, end: u32) -> bool {
    p.size.w & (1 << (2 * a + end)) != 0
}

#[inline]
fn is_solid(solid: &[u32], c: u32) -> bool {
    solid[c as usize] & SOLID != 0
}

/// Whether the velocity across face `c` of component `a` is held at zero: on a wall, or
/// beside a solid cell (`Flow::held`).
pub fn held(p: &FluidParams, solid: &[u32], a: u32, c: UVec3) -> bool {
    let f = axis(c, a);
    let n = axis(cells(p), a);
    let low = if f == 0 { !open(p, a, 0) } else { is_solid(solid, cell(p, with_axis(c, a, f - 1))) };
    let high = if f == n { !open(p, a, 1) } else { is_solid(solid, cell(p, with_axis(c, a, f))) };
    low || high
}

/// Trilinear interpolation of `f` (laid out as `l`) at `q` (m), with the least and the most of
/// the eight values used: `Field::sample_bounded`, clamped at every side.
pub fn sample(f: &[f32], l: Layout, q: Vec3, h: f32) -> Vec3 {
    let g = q / h - l.offset;
    let gx = g.x.clamp(0., (l.n.x - 1) as f32);
    let gy = g.y.clamp(0., (l.n.y - 1) as f32);
    let gz = g.z.clamp(0., (l.n.z - 1) as f32);
    let x0 = (gx.floor() as u32).min(l.n.x - 2);
    let y0 = (gy.floor() as u32).min(l.n.y - 2);
    let z0 = (gz.floor() as u32).min(l.n.z - 2);
    let (fx, fy, fz) = (gx - x0 as f32, gy - y0 as f32, gz - z0 as f32);
    let b = l.index(x0, y0, z0) as usize;
    let (sx, slab) = (l.n.x as usize, (l.n.x * l.n.z) as usize);
    let v0 = f[b];
    let v1 = f[b + 1];
    let v2 = f[b + slab];
    let v3 = f[b + slab + 1];
    let v4 = f[b + sx];
    let v5 = f[b + sx + 1];
    let v6 = f[b + slab + sx];
    let v7 = f[b + slab + sx + 1];
    let a = v0 + (v1 - v0) * fx;
    let bb = v2 + (v3 - v2) * fx;
    let c = v4 + (v5 - v4) * fx;
    let d = v6 + (v7 - v6) * fx;
    let near = a + (bb - a) * fy;
    let far = c + (d - c) * fy;
    let lo = v0.min(v1).min(v2.min(v3)).min(v4.min(v5).min(v6.min(v7)));
    let hi = v0.max(v1).max(v2.max(v3)).max(v4.max(v5).max(v6.max(v7)));
    Vec3::new(near + (far - near) * fz, lo, hi)
}

/// The velocity at `q` (the wind is in the grid).
pub fn velocity(p: &FluidParams, u: &[f32], v: &[f32], w: &[f32], q: Vec3) -> Vec3 {
    let h = p.step.x;
    Vec3::new(sample(u, layout(p, U), q, h).x, sample(v, layout(p, V), q, h).x, sample(w, layout(p, W), q, h).x)
}

/// Where the fluid at `q` was `dt` ago (second-order Runge-Kutta), given the velocity there.
fn trace(p: &FluidParams, u: &[f32], v: &[f32], w: &[f32], q: Vec3, here: Vec3, dt: f32) -> Vec3 {
    q - velocity(p, u, v, w, q - here * (0.5 * dt)) * dt
}

/// Whether value `n` of field `kind` is held at zero (a velocity across a wall or beside a
/// solid), or doesn't change (a scalar in a solid cell).
fn fixed(p: &FluidParams, solid: &[u32], kind: u32, n: u32) -> bool {
    let l = layout(p, kind);
    if kind <= W {
        held(p, solid, kind, l.coords(n))
    } else {
        false
    }
}

/// MacCormack's forward step for value `n` of `src` (of field `kind`): the semi-Lagrangian
/// value, from where its fluid was `dt` ago.
pub fn advect_forward(p: &FluidParams, kind: u32, n: u32, u: &[f32], v: &[f32], w: &[f32], src: &[f32], solid: &[u32]) -> f32 {
    if fixed(p, solid, kind, n) {
        return 0.;
    }
    let l = layout(p, kind);
    let h = p.step.x;
    let q = l.position(n, h);
    let here = velocity(p, u, v, w, q);
    sample(src, l, trace(p, u, v, w, q, here, p.step.y), h).x
}

/// MacCormack's correction: the forward step `fwd` traced back, half the round trip's error
/// taken off, clamped to the values the forward step interpolated between.
pub fn advect_correct(p: &FluidParams, kind: u32, n: u32, u: &[f32], v: &[f32], w: &[f32], src: &[f32], fwd: &[f32], solid: &[u32]) -> f32 {
    if fixed(p, solid, kind, n) {
        return 0.;
    }
    let l = layout(p, kind);
    let h = p.step.x;
    let q = l.position(n, h);
    let here = velocity(p, u, v, w, q);
    let bounds = sample(src, l, trace(p, u, v, w, q, here, p.step.y), h);
    let back = sample(fwd, l, trace(p, u, v, w, q, here, -p.step.y), h).x;
    (fwd[n as usize] + 0.5 * (src[n as usize] - back)).clamp(bounds.y, bounds.z)
}

/// The cells either side of cell `x` along an axis of `n` cells, and how many cells apart
/// they are (the cell itself at the ends).
#[inline]
fn around(x: u32, n: u32) -> UVec3 {
    let lo = if x > 0 { x - 1 } else { 0 };
    let hi = (x + 1).min(n - 1);
    UVec3::new(lo, hi, hi - lo)
}

/// The velocity at the centre of cell `c`.
fn centred(p: &FluidParams, u: &[f32], v: &[f32], w: &[f32], c: UVec3) -> Vec3 {
    let (lu, lv, lw) = (layout(p, U), layout(p, V), layout(p, W));
    Vec3::new(
        0.5 * (u[lu.index(c.x, c.y, c.z) as usize] + u[lu.index(c.x + 1, c.y, c.z) as usize]),
        0.5 * (v[lv.index(c.x, c.y, c.z) as usize] + v[lv.index(c.x, c.y + 1, c.z) as usize]),
        0.5 * (w[lw.index(c.x, c.y, c.z) as usize] + w[lw.index(c.x, c.y, c.z + 1) as usize]),
    )
}

/// The centred velocity's derivative along axis `a` at cell `c`.
fn derivative(p: &FluidParams, u: &[f32], v: &[f32], w: &[f32], c: UVec3, a: u32) -> Vec3 {
    let r = around(axis(c, a), axis(cells(p), a));
    let d = centred(p, u, v, w, with_axis(c, a, r.y)) - centred(p, u, v, w, with_axis(c, a, r.x));
    d / (r.z as f32 * p.step.x)
}

/// The eddy viscosity (m²/s) at cell `n`: ν = ℓ² |S|, ℓ the larger of Smagorinsky's length
/// and the plume's mixing length, capped where explicit diffusion would be unstable
/// (`SmokeSimulation::eddy_viscosity`).
pub fn eddy_viscosity(p: &FluidParams, n: u32, u: &[f32], v: &[f32], w: &[f32]) -> f32 {
    let l = layout(p, TEMPERATURE);
    let c = l.coords(n);
    let g0 = derivative(p, u, v, w, c, 0);
    let g1 = derivative(p, u, v, w, c, 1);
    let g2 = derivative(p, u, v, w, c, 2);
    // 2 S_ij S_ij, g_a the derivatives along axis a of (u, v, w).
    let (sxx, syy, szz) = (g0.x, g1.y, g2.z);
    let sxy = 0.5 * (g0.y + g1.x);
    let sxz = 0.5 * (g0.z + g2.x);
    let syz = 0.5 * (g1.z + g2.y);
    let s2 = 2. * (sxx * sxx + syy * syy + szz * szz + 2. * (sxy * sxy + sxz * sxz + syz * syz));
    let h = p.step.x;
    let distance = (l.position(n, h) - p.source.xyz()).length();
    let length = (SMAGORINSKY * h).max(p.mixing.x * distance);
    let limit = h * h / (6. * p.smoke.w.max(1.) * p.step.y);
    (length * length * s2.sqrt()).min(limit)
}

/// One explicit step of diffusion of velocity `kind` at face `n` by the eddy viscosity `nu`
/// (averaged onto the face): free slip along walls (`Flow::diffuse_momentum`).
pub fn diffuse_face(p: &FluidParams, kind: u32, n: u32, src: &[f32], nu: &[f32], solid: &[u32]) -> f32 {
    let l = layout(p, kind);
    let c = l.coords(n);
    let x = src[n as usize];
    if held(p, solid, kind, c) {
        return x;
    }
    let (ip, im) = ((c.x + 1).min(l.n.x - 1), if c.x > 0 { c.x - 1 } else { 0 });
    let (jp, jm) = ((c.y + 1).min(l.n.y - 1), if c.y > 0 { c.y - 1 } else { 0 });
    let (kp, km) = ((c.z + 1).min(l.n.z - 1), if c.z > 0 { c.z - 1 } else { 0 });
    let lap = src[l.index(ip, c.y, c.z) as usize] + src[l.index(im, c.y, c.z) as usize]
        + src[l.index(c.x, c.y, kp) as usize] + src[l.index(c.x, c.y, km) as usize]
        + src[l.index(c.x, jp, c.z) as usize] + src[l.index(c.x, jm, c.z) as usize] - 6. * x;
    let f = axis(c, kind);
    let cn = axis(cells(p), kind);
    let nu_face = if f > 0 && f < cn {
        0.5 * (nu[cell(p, with_axis(c, kind, f - 1)) as usize] + nu[cell(p, with_axis(c, kind, f)) as usize])
    } else if f > 0 {
        nu[cell(p, with_axis(c, kind, f - 1)) as usize]
    } else {
        nu[cell(p, with_axis(c, kind, f)) as usize]
    };
    let h = p.step.x;
    x + p.step.y / (h * h) * nu_face * lap
}

/// One explicit step of diffusion of scalar `kind` at cell `n` (diffusivity the eddy
/// viscosity times `smoke.w`; no flux through the box's sides or into solids), then its
/// decay over the step (`Flow::diffuse`).
pub fn diffuse_cell(p: &FluidParams, kind: u32, n: u32, src: &[f32], nu: &[f32], solid: &[u32]) -> f32 {
    let here = src[n as usize];
    let keep = if kind == SOOT { p.mixing.z } else { p.mixing.y };
    if is_solid(solid, n) {
        let x = here * keep;
        return if kind == SOOT { x.max(0.) } else { x };
    }
    let l = layout(p, kind);
    let c = l.coords(n);
    let half = 0.5 * p.smoke.w;
    let mut change = 0.;
    let mut a = 0;
    while a < 3 {
        let x = axis(c, a);
        if x + 1 < axis(l.n, a) {
            let m = cell(p, with_axis(c, a, x + 1));
            if !is_solid(solid, m) {
                change += half * (nu[n as usize] + nu[m as usize]) * (src[m as usize] - here);
            }
        }
        if x > 0 {
            let m = cell(p, with_axis(c, a, x - 1));
            if !is_solid(solid, m) {
                change += half * (nu[n as usize] + nu[m as usize]) * (src[m as usize] - here);
            }
        }
        a += 1;
    }
    let h = p.step.x;
    let x = (here + p.step.y / (h * h) * change) * keep;
    if kind == SOOT { x.max(0.) } else { x }
}

/// The vorticity at cell `n`.
pub fn vorticity(p: &FluidParams, n: u32, u: &[f32], v: &[f32], w: &[f32]) -> Vec4 {
    let c = layout(p, TEMPERATURE).coords(n);
    let ddx = derivative(p, u, v, w, c, 0);
    let ddy = derivative(p, u, v, w, c, 1);
    let ddz = derivative(p, u, v, w, c, 2);
    Vec4::new(ddy.z - ddz.y, ddz.x - ddx.z, ddx.y - ddy.x, 0.)
}

/// Vorticity confinement's force at cell `n`: ε h (N x ω), N the direction in which the
/// vorticity's magnitude grows (`Flow::vorticity_confinement`).
pub fn confinement(p: &FluidParams, n: u32, omega: &[Vec4]) -> Vec4 {
    let eps = p.smoke.z;
    if eps <= 0. {
        return Vec4::ZERO;
    }
    let c = layout(p, TEMPERATURE).coords(n);
    let h = p.step.x;
    let mut grad = Vec3::ZERO;
    let mut a = 0;
    while a < 3 {
        let r = around(axis(c, a), axis(cells(p), a));
        let hi = omega[cell(p, with_axis(c, a, r.y)) as usize].xyz().length();
        let lo = omega[cell(p, with_axis(c, a, r.x)) as usize].xyz().length();
        let d = (hi - lo) / (r.z as f32 * h);
        grad += if a == 0 { Vec3::new(d, 0., 0.) } else if a == 1 { Vec3::new(0., d, 0.) } else { Vec3::new(0., 0., d) };
        a += 1;
    }
    let norm = grad.length();
    if norm < 1e-12 {
        return Vec4::ZERO;
    }
    ((grad / norm).cross(omega[n as usize].xyz()) * (eps * h)).extend(0.)
}

/// The buoyancy at cell `c` (m/s²).
#[inline]
fn buoyancy(p: &FluidParams, t: &[f32], s: &[f32], c: u32) -> f32 {
    GRAVITY * t[c as usize] / p.smoke.x - p.smoke.y * s[c as usize]
}

/// Velocity `kind` at face `n` accelerated for the step by the buoyancy and the confinement
/// averaged onto the face (`Flow::apply_forces`), then, across, relaxed towards the steady wind
/// near the open sides (`SmokeSimulation::restore_wind`).
pub fn force_face(p: &FluidParams, kind: u32, n: u32, vel: &[f32], t: &[f32], s: &[f32], force: &[Vec4], solid: &[u32]) -> f32 {
    let l = layout(p, kind);
    let c = l.coords(n);
    let x = vel[n as usize];
    if held(p, solid, kind, c) {
        return x;
    }
    let f = axis(c, kind);
    let cn = axis(cells(p), kind);
    let lo = cell(p, with_axis(c, kind, if f > 0 { f - 1 } else { f }));
    let hi = cell(p, with_axis(c, kind, if f < cn { f } else { f - 1 }));
    let dt = p.step.y;
    let push = if kind == V {
        buoyancy(p, t, s, lo) + buoyancy(p, t, s, hi) + force[lo as usize].y + force[hi as usize].y
    } else {
        axisf(force[lo as usize].xyz(), kind) + axisf(force[hi as usize].xyz(), kind)
    };
    let mut x = x + dt * 0.5 * push;
    if kind != V {
        // The sponge: the air across relaxed towards the steady wind near the sides.
        let weight = |x: u32, n: u32| {
            let d = x.min(n - x);
            if d >= SPONGE_CELLS { 0. } else { 1. - (-dt * p.mixing.w * (1. - d as f32 / SPONGE_CELLS as f32)).exp() }
        };
        let a = weight(c.x, l.n.x - 1).max(weight(c.z, l.n.z - 1));
        let target = if kind == U { p.step.z } else { p.step.w };
        x += (target - x) * a;
    }
    x
}

/// Velocity `a`'s value at face `c`, zero where it is held. (Functions rather than closures
/// over buffers, which rust-gpu passes as structs naga refuses.)
#[inline]
fn unheld(p: &FluidParams, solid: &[u32], f: &[f32], l: Layout, a: u32, c: UVec3) -> f32 {
    if held(p, solid, a, c) { 0. } else { f[l.index(c.x, c.y, c.z) as usize] }
}

/// The right-hand side of the projection's Poisson equation at cell `n`: -h² ∇·u, zero in
/// solid cells.
pub fn divergence(p: &FluidParams, n: u32, u: &[f32], v: &[f32], w: &[f32], solid: &[u32]) -> f32 {
    if is_solid(solid, n) {
        return 0.;
    }
    let c = layout(p, TEMPERATURE).coords(n);
    let (lu, lv, lw) = (layout(p, U), layout(p, V), layout(p, W));
    // Faces held still count as still (the CPU's `Flow::hold` before its projection): the
    // source may have pushed one beside a solid.
    let du = unheld(p, solid, u, lu, U, UVec3::new(c.x + 1, c.y, c.z)) - unheld(p, solid, u, lu, U, c);
    let dv = unheld(p, solid, v, lv, V, UVec3::new(c.x, c.y + 1, c.z)) - unheld(p, solid, v, lv, V, c);
    let dw = unheld(p, solid, w, lw, W, UVec3::new(c.x, c.y, c.z + 1)) - unheld(p, solid, w, lw, W, c);
    -p.step.x * (du + dv + dw)
}

/// Level `l`'s cell `c`: its coordinates.
#[inline]
fn level_coords(p: &FluidParams, l: usize, c: u32) -> UVec3 {
    let n = p.levels[l];
    UVec3::new(c % n.x, c / (n.x * n.z), (c / n.x) % n.z)
}

/// Σ x over level `l`'s cell `c`'s fluid neighbours (`links`), x starting at `at` in `mg`.
fn neighbour_sum(p: &FluidParams, l: usize, c: u32, links: u32, mg: &[f32], at: u32) -> f32 {
    let n = p.levels[l];
    let slab = n.x * n.z;
    let i = (at + c) as usize;
    let mut s = 0.;
    if links & 1 != 0 { s += mg[i - 1]; }
    if links & 2 != 0 { s += mg[i + 1]; }
    if links & 4 != 0 { s += mg[i - slab as usize]; }
    if links & 8 != 0 { s += mg[i + slab as usize]; }
    if links & 16 != 0 { s += mg[i - n.x as usize]; }
    if links & 32 != 0 { s += mg[i + n.x as usize]; }
    s
}

/// Whether level `l`'s cell `c` is of `colour` ((i + j + k) mod 2).
pub fn of_colour(p: &FluidParams, l: usize, colour: u32, c: u32) -> bool {
    let x = level_coords(p, l, c);
    (x.x + x.y + x.z) % 2 == colour
}

/// Gauss-Seidel at level `l`'s cell `c`: its potential from its neighbours'
/// (`pressure::Level::relax`).
pub fn relax(p: &FluidParams, l: usize, c: u32, mg: &[f32], links: &[u32], diag: &[f32]) -> f32 {
    let cell = p.levels[l].w + c;
    let d = diag[cell as usize];
    if d == 0. {
        return 0.;
    }
    let at = p.level_at[l];
    let s = neighbour_sum(p, l, c, links[cell as usize], mg, at.x);
    (mg[(at.y + c) as usize] + s) / d
}

/// The residual b - A x at level `l`'s cell `c`.
fn residual(p: &FluidParams, l: usize, c: u32, mg: &[f32], links: &[u32], diag: &[f32]) -> f32 {
    let cell = p.levels[l].w + c;
    let link = links[cell as usize];
    if link & FLUID == 0 {
        return 0.;
    }
    let at = p.level_at[l];
    mg[(at.y + c) as usize] - (diag[cell as usize] * mg[(at.x + c) as usize] - neighbour_sum(p, l, c, link, mg, at.x))
}

/// The right-hand side at level `l + 1`'s cell `c`: the residual of the eight cells of
/// level `l` under it, half their sum (four times their mean, as the coarse grid's cells are
/// twice as wide).
pub fn restrict(p: &FluidParams, l: usize, c: u32, mg: &[f32], links: &[u32], diag: &[f32]) -> f32 {
    let coarse = p.levels[l + 1];
    if links[(coarse.w + c) as usize] & FLUID == 0 {
        return 0.;
    }
    let x = level_coords(p, l + 1, c);
    let fine = p.levels[l];
    let mut sum = 0.;
    let mut j = 2 * x.y;
    while j < (2 * x.y + 2).min(fine.y) {
        let mut k = 2 * x.z;
        while k < (2 * x.z + 2).min(fine.z) {
            let mut i = 2 * x.x;
            while i < (2 * x.x + 2).min(fine.x) {
                sum += residual(p, l, i + fine.x * (k + fine.z * j), mg, links, diag);
                i += 1;
            }
            k += 1;
        }
        j += 1;
    }
    0.5 * sum
}

/// Level `l`'s cell `c`'s potential with level `l + 1`'s correction added, if it is fluid.
pub fn prolong(p: &FluidParams, l: usize, c: u32, mg: &[f32], links: &[u32]) -> f32 {
    let at = p.level_at[l];
    let x = mg[(at.x + c) as usize];
    if links[(p.levels[l].w + c) as usize] & FLUID == 0 {
        return x;
    }
    let y = level_coords(p, l, c);
    let coarse = p.levels[l + 1];
    let parent = y.x / 2 + coarse.x * (y.z / 2 + coarse.z * (y.y / 2));
    x + mg[(p.level_at[l + 1].x + parent) as usize]
}

/// (A x)_c on the finest grid, x a vector of its cells.
pub fn apply(p: &FluidParams, c: u32, x: &[f32], links: &[u32], diag: &[f32]) -> f32 {
    diag[c as usize] * x[c as usize] - neighbour_sum(p, 0, c, links[c as usize], x, 0)
}

/// Invocations a dot product is summed over (`cg_dot`), each a fixed share of the cells, so the
/// sum is the same however the device schedules them.
pub const PARTIALS: u32 = 1024;
/// Which dot product `cg_dot` takes (`Pass::which.x`): p·q, or r·z (r and z the finest grid's
/// right-hand side and potential in `mg`).
pub const DOT_PQ: u32 = 0;
pub const DOT_RZ: u32 = 1;

/// Invocation `i`'s share of a dot product over the finest grid's cells.
pub fn dot_part(p: &FluidParams, which: u32, i: u32, mg: &[f32], pv: &[f32], q: &[f32]) -> f32 {
    let cells = p.size.x * p.size.y * p.size.z;
    let at = p.level_at[0];
    let mut sum = 0.;
    let mut c = i;
    while c < cells {
        sum += if which == DOT_PQ { pv[c as usize] * q[c as usize] } else { mg[(at.y + c) as usize] * mg[(at.x + c) as usize] };
        c += PARTIALS;
    }
    sum
}

/// a / b, or zero where b is (a converged solve's residual).
#[inline]
pub fn ratio(a: f32, b: f32) -> f32 {
    if b != 0. && a == a && b == b { a / b } else { 0. }
}

/// Velocity `kind` at face `n` less the potential's gradient (`Flow::project`): zero
/// beyond open sides; faces held stay at zero.
pub fn subtract(p: &FluidParams, kind: u32, n: u32, vel: &[f32], mg: &[f32], solid: &[u32]) -> f32 {
    let l = layout(p, kind);
    let c = l.coords(n);
    if held(p, solid, kind, c) {
        return 0.;
    }
    let f = axis(c, kind);
    let cn = axis(cells(p), kind);
    let hi = if f < cn { mg[cell(p, with_axis(c, kind, f)) as usize] } else { 0. };
    let lo = if f > 0 { mg[cell(p, with_axis(c, kind, f - 1)) as usize] } else { 0. };
    vel[n as usize] - (hi - lo) / p.step.x
}

/// How much the source gives at cell `n` this step, relative to its full output: flickering
/// step by step and cell by cell (`SmokeSimulation::feed`).
pub fn flicker(p: &FluidParams, n: u32) -> f32 {
    let f = p.feed.w;
    let step = 1. + f * (2. * shared::noise::cell_hash::<f32>(p.counts.x, 7, 11, p.counts.y) - 1.);
    let local = 1. + f * (2. * shared::noise::cell_hash::<f32>(n, p.counts.x, 3, p.counts.y) - 1.);
    (step * local).max(0.)
}

/// The upward speed the source sets at v face `n`, if a source cell is beside it: the faster
/// of its cells' (the bottom face, on the ground, is left); otherwise -1. (Not an `Option`,
/// whose flag naga won't keep in a struct.)
pub fn feed_face(p: &FluidParams, n: u32, solid: &[u32]) -> f32 {
    let c = layout(p, V).coords(n);
    if c.y == 0 {
        return -1.;
    }
    let below = cell(p, UVec3::new(c.x, c.y - 1, c.z));
    let from_below = solid[below as usize] & SOURCE != 0;
    let from_above = c.y < p.size.y && solid[cell(p, c) as usize] & SOURCE != 0;
    if !from_below && !from_above {
        return -1.;
    }
    let mut fastest = 0.;
    if from_below {
        fastest = p.feed.z * flicker(p, below);
    }
    if from_above {
        fastest = (p.feed.z * flicker(p, cell(p, c))).max(fastest);
    }
    fastest
}

// The entry points: each writes its function's value at its item.

/// Feeds the source: its cells at least as hot and sooty as it, and the faces beside them
/// rising at least as fast; over the cells and the v faces both, each item writing its own.
#[spirv(compute(threads(64)))]
pub fn feed(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] p: &FluidParams,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] solid: &[u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] t: &mut [f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] s: &mut [f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] v: &mut [f32],
) {
    let n = item(gid);
    if n < layout(p, TEMPERATURE).len() && solid[n as usize] & SOURCE != 0 {
        let f = flicker(p, n);
        t[n as usize] = t[n as usize].max(p.feed.x * f);
        s[n as usize] = s[n as usize].max(p.feed.y * f);
    }
    if n < layout(p, V).len() {
        let x = feed_face(p, n, solid);
        if x >= 0. {
            v[n as usize] = v[n as usize].max(x);
        }
    }
}

#[spirv(compute(threads(64)))]
pub fn advect_forward_kernel(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] p: &FluidParams,
    #[spirv(uniform, descriptor_set = 0, binding = 1)] pass: &Pass,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] u: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] v: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] w: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] src: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 6)] solid: &[u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 7)] out: &mut [f32],
) {
    let n = item(gid);
    let kind = pass.which.x;
    if n >= layout(p, kind).len() {
        return;
    }
    out[n as usize] = advect_forward(p, kind, n, u, v, w, src, solid);
}

#[spirv(compute(threads(64)))]
pub fn advect_correct_kernel(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] p: &FluidParams,
    #[spirv(uniform, descriptor_set = 0, binding = 1)] pass: &Pass,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] u: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] v: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] w: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] src: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 6)] solid: &[u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 7)] fwd: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 8)] out: &mut [f32],
) {
    let n = item(gid);
    let kind = pass.which.x;
    if n >= layout(p, kind).len() {
        return;
    }
    out[n as usize] = advect_correct(p, kind, n, u, v, w, src, fwd, solid);
}

#[spirv(compute(threads(64)))]
pub fn eddy_viscosity_kernel(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] p: &FluidParams,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] u: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] v: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] w: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] nu: &mut [f32],
) {
    let n = item(gid);
    if n >= layout(p, TEMPERATURE).len() {
        return;
    }
    nu[n as usize] = eddy_viscosity(p, n, u, v, w);
}

#[spirv(compute(threads(64)))]
pub fn diffuse_kernel(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] p: &FluidParams,
    #[spirv(uniform, descriptor_set = 0, binding = 1)] pass: &Pass,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] src: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] nu: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] solid: &[u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] out: &mut [f32],
) {
    let n = item(gid);
    let kind = pass.which.x;
    if n >= layout(p, kind).len() {
        return;
    }
    out[n as usize] = if kind <= W { diffuse_face(p, kind, n, src, nu, solid) } else { diffuse_cell(p, kind, n, src, nu, solid) };
}

#[spirv(compute(threads(64)))]
pub fn vorticity_kernel(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] p: &FluidParams,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] u: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] v: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] w: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] omega: &mut [Vec4],
) {
    let n = item(gid);
    if n >= layout(p, TEMPERATURE).len() {
        return;
    }
    omega[n as usize] = vorticity(p, n, u, v, w);
}

#[spirv(compute(threads(64)))]
pub fn confinement_kernel(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] p: &FluidParams,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] omega: &[Vec4],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] force: &mut [Vec4],
) {
    let n = item(gid);
    if n >= layout(p, TEMPERATURE).len() {
        return;
    }
    force[n as usize] = confinement(p, n, omega);
}

#[spirv(compute(threads(64)))]
pub fn force_kernel(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] p: &FluidParams,
    #[spirv(uniform, descriptor_set = 0, binding = 1)] pass: &Pass,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] src: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] t: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] s: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] force: &[Vec4],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 6)] solid: &[u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 7)] out: &mut [f32],
) {
    let n = item(gid);
    let kind = pass.which.x;
    if n >= layout(p, kind).len() {
        return;
    }
    out[n as usize] = force_face(p, kind, n, src, t, s, force, solid);
}

#[spirv(compute(threads(64)))]
pub fn divergence_kernel(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] p: &FluidParams,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] u: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] v: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] w: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] solid: &[u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 6)] out: &mut [f32],
) {
    let n = item(gid);
    if n >= layout(p, TEMPERATURE).len() {
        return;
    }
    out[n as usize] = divergence(p, n, u, v, w, solid);
}

#[spirv(compute(threads(64)))]
pub fn relax_kernel(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] p: &FluidParams,
    #[spirv(uniform, descriptor_set = 0, binding = 1)] pass: &Pass,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] links: &[u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] diag: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] mg: &mut [f32],
) {
    let c = item(gid);
    let l = pass.which.y as usize;
    let n = p.levels[l];
    if c >= n.x * n.y * n.z {
        return;
    }
    // In place: the cells of this colour are written, each from neighbours of the other.
    if of_colour(p, l, pass.which.z, c) {
        mg[(p.level_at[l].x + c) as usize] = relax(p, l, c, mg, links, diag);
    }
}

#[spirv(compute(threads(64)))]
pub fn restrict_kernel(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] p: &FluidParams,
    #[spirv(uniform, descriptor_set = 0, binding = 1)] pass: &Pass,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] links: &[u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] diag: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] mg: &mut [f32],
) {
    let c = item(gid);
    let l = pass.which.y as usize;
    let n = p.levels[l + 1];
    if c >= n.x * n.y * n.z {
        return;
    }
    // The coarse level's right-hand side, and its potential zero to start from.
    let b = restrict(p, l, c, mg, links, diag);
    mg[(p.level_at[l + 1].y + c) as usize] = b;
    mg[(p.level_at[l + 1].x + c) as usize] = 0.;
}

#[spirv(compute(threads(64)))]
pub fn prolong_kernel(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] p: &FluidParams,
    #[spirv(uniform, descriptor_set = 0, binding = 1)] pass: &Pass,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] links: &[u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] mg: &mut [f32],
) {
    let c = item(gid);
    let l = pass.which.y as usize;
    let n = p.levels[l];
    if c >= n.x * n.y * n.z {
        return;
    }
    mg[(p.level_at[l].x + c) as usize] = prolong(p, l, c, mg, links);
}

#[spirv(compute(threads(64)))]
pub fn subtract_kernel(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] p: &FluidParams,
    #[spirv(uniform, descriptor_set = 0, binding = 1)] pass: &Pass,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] mg: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] solid: &[u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] vel: &mut [f32],
) {
    let n = item(gid);
    let kind = pass.which.x;
    if n >= layout(p, kind).len() {
        return;
    }
    vel[n as usize] = subtract(p, kind, n, vel, mg, solid);
}

// The projection's conjugate gradients, preconditioned by a V-cycle (`pressure::Poisson::solve`):
// the potential φ and the search direction p and A p (q) in buffers of their own, the residual
// r and its preconditioned z as the finest grid's right-hand side and potential in `mg`, and the
// dot products in `scalars`, never read back.

/// r = b - A φ into the finest grid's right-hand side, and its potential (z) zero for the
/// V-cycle.
#[spirv(compute(threads(64)))]
pub fn cg_residual(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] p: &FluidParams,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] links: &[u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] diag: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] b: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] phi: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 6)] mg: &mut [f32],
) {
    let c = item(gid);
    if c >= layout(p, TEMPERATURE).len() {
        return;
    }
    let at = p.level_at[0];
    mg[(at.y + c) as usize] = if links[c as usize] & FLUID != 0 { b[c as usize] - apply(p, c, phi, links, diag) } else { 0. };
    mg[(at.x + c) as usize] = 0.;
}

/// q = A p.
#[spirv(compute(threads(64)))]
pub fn cg_apply(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] p: &FluidParams,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] links: &[u32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] diag: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] pv: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] q: &mut [f32],
) {
    let c = item(gid);
    if c >= layout(p, TEMPERATURE).len() {
        return;
    }
    q[c as usize] = apply(p, c, pv, links, diag);
}

/// Each of `PARTIALS` invocations' share of a dot product (`DOT_PQ` or `DOT_RZ`).
#[spirv(compute(threads(64)))]
pub fn cg_dot(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] p: &FluidParams,
    #[spirv(uniform, descriptor_set = 0, binding = 1)] pass: &Pass,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] mg: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] pv: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] q: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] partial: &mut [f32],
) {
    let i = item(gid);
    if i >= PARTIALS {
        return;
    }
    partial[i as usize] = dot_part(p, pass.which.x, i, mg, pv, q);
}

/// The shares summed in order into `scalars[pass.which.x]`, by one invocation.
#[spirv(compute(threads(64)))]
pub fn cg_sum(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 1)] pass: &Pass,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] partial: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] scalars: &mut [f32],
) {
    if item(gid) != 0 {
        return;
    }
    let mut sum = 0.;
    let mut i = 0;
    while i < PARTIALS {
        sum += partial[i as usize];
        i += 1;
    }
    scalars[pass.which.x as usize] = sum;
}

/// φ += α p and r -= α q, α = r·z / p·q (`scalars` at `pass.which.x` and `.y`); z zero again
/// for the next V-cycle.
#[spirv(compute(threads(64)))]
pub fn cg_update(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] p: &FluidParams,
    #[spirv(uniform, descriptor_set = 0, binding = 1)] pass: &Pass,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] scalars: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] pv: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] q: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 5)] phi: &mut [f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 6)] mg: &mut [f32],
) {
    let c = item(gid);
    if c >= layout(p, TEMPERATURE).len() {
        return;
    }
    let pq = scalars[pass.which.y as usize];
    let alpha = if pq > 0. { ratio(scalars[pass.which.x as usize], pq) } else { 0. };
    let at = p.level_at[0];
    phi[c as usize] += alpha * pv[c as usize];
    mg[(at.y + c) as usize] -= alpha * q[c as usize];
    mg[(at.x + c) as usize] = 0.;
}

/// p = z + β p, β = r·z / the last r·z (`scalars` at `pass.which.x` and `.y`), or p = z
/// for the first direction (`pass.which.z` 1).
#[spirv(compute(threads(64)))]
pub fn cg_direction(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] p: &FluidParams,
    #[spirv(uniform, descriptor_set = 0, binding = 1)] pass: &Pass,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] scalars: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] mg: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 4)] pv: &mut [f32],
) {
    let c = item(gid);
    if c >= layout(p, TEMPERATURE).len() {
        return;
    }
    let z = mg[(p.level_at[0].x + c) as usize];
    pv[c as usize] = if pass.which.z == 1 {
        z
    } else {
        z + ratio(scalars[pass.which.x as usize], scalars[pass.which.y as usize]) * pv[c as usize]
    };
}

/// The fastest speed across the faces of `vel`, as the bits of a positive float, into
/// `speed[kind]` (`max`ed: the host clears it each step).
#[cfg(target_arch = "spirv")]
#[spirv(compute(threads(64)))]
pub fn speed_kernel(
    #[spirv(global_invocation_id)] gid: UVec3,
    #[spirv(uniform, descriptor_set = 0, binding = 0)] p: &FluidParams,
    #[spirv(uniform, descriptor_set = 0, binding = 1)] pass: &Pass,
    #[spirv(storage_buffer, descriptor_set = 0, binding = 2)] vel: &[f32],
    #[spirv(storage_buffer, descriptor_set = 0, binding = 3)] speed: &mut [u32],
) {
    use spirv_std::arch::atomic_u_max;
    use spirv_std::memory::{Scope, Semantics};
    const SCOPE: u32 = Scope::QueueFamily as u32;
    const SEMANTICS: u32 = Semantics::NONE.bits();
    let n = item(gid);
    let kind = pass.which.x;
    if n >= layout(p, kind).len() {
        return;
    }
    let x = vel[n as usize].abs().to_bits();
    unsafe {
        atomic_u_max::<u32, SCOPE, SEMANTICS>(speed.get_unchecked_mut(kind as usize), x);
    }
}
