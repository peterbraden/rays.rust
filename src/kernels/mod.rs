//! The scene as the kernels read it (`shaders/pathtrace`, the one copy of the wavefront's
//! intersection and shading, in f32): the flat scene (`wavefront::flat`) laid out as the
//! kernel crate's own records and tables (`Buffers::build`), the camera's rays, and the host's
//! side of the queue for what the kernels have no code for (`host`). Nothing here knows which
//! device runs the kernels: the GPU (`gpu`, through wgpu) uploads these buffers, and the CPU
//! (`wavefront::integrator`) calls the same crate's functions over them.

use crate::color::Color;
use crate::scene::{PathTermination, Scene};
use crate::wavefront::flat::{FlatMaterial, FlatScene, Prim};
use crate::light::Profile;
use crate::na::Vector3;
use crate::ray::Ray;
use bytemuck::Zeroable;
use rayon::prelude::*;

pub mod host;

pub use pathtrace::{CameraRay as GpuRay, Light as GpuLight, Material as GpuMaterial, Node as GpuNode, Params, PathState, Prim as GpuPrim, SkyQuery};
use pathtrace::glam::{UVec4, Vec4};

/// The baked sky's resolution where the shader looks its light up in the map (a plain
/// background), and how many texels a side a cell of its visibility
/// (`environment::visibility`) covers, so that the visibility is at the CPU's resolution.
const ENV_WIDTH: usize = 1024;
const ENV_HEIGHT: usize = 512;
const VISIBILITY_SCALE: usize = 8;
/// Its resolution where the shader evaluates the sky or space for each ray, and the map only
/// chooses directions to sample: the CPU's own (`environment`), a ray of visibility a texel.
/// Each texel there is the sky's scattering integrated, which at the full resolution was most
/// of setting the GPU up (1.1 s of 1.5 on four cores).
const SAMPLING_WIDTH: usize = 128;
const SAMPLING_HEIGHT: usize = 64;

/// A flat triangle's own texture coordinates (`Prim::Triangle`'s `uv`) in its shading
/// record's normals' place: each corner's in its normal's x and y, and n2.w 1 to say they are
/// there (`pathtrace::leaf_uv`), or 2 if its corners' normals are there too. (n1.w is its
/// face's.)
fn leaf_uv_slots(uv: &[[f32; 2]; 3], normals: Option<[[i16; 2]; 3]>) -> (Vec4, Vec4, Vec4) {
    // Its corners' normals, if it has them, octahedral, in n0.z, n1.z and n2.z, and n2.w 2
    // to say so (`pathtrace::normals`).
    let bits = |n: [i16; 2]| f32::from_bits(((n[0] as u16 as u32) << 16) | n[1] as u16 as u32);
    let (a, b, c, flag) = match normals {
        Some(n) => (bits(n[0]), bits(n[1]), bits(n[2]), 2.),
        None => (0., 0., 0., 1.),
    };
    (Vec4::new(uv[0][0], uv[0][1], a, 0.), Vec4::new(uv[1][0], uv[1][1], b, 0.), Vec4::new(uv[2][0], uv[2][1], c, flag))
}

pub(crate) fn v4(v: &Vector3<f64>, w: f32) -> Vec4 {
    Vec4::new(v.x as f32, v.y as f32, v.z as f32, w)
}

pub(crate) fn c4(c: &Color) -> Vec4 {
    Vec4::new(c.rgb.x as f32, c.rgb.y as f32, c.rgb.z as f32, 0.)
}

/// Flatten `m` into `out` (checkerboards' squares after it), returning its index.
fn push_material(m: &FlatMaterial, out: &mut Vec<GpuMaterial>, kernels: &[Option<GpuMaterial>]) -> u32 {
    let index = out.len() as u32;
    let blank = GpuMaterial::zeroed();
    out.push(blank);
    let g = match m {
        FlatMaterial::Diffuse { albedo } => GpuMaterial { kind: pathtrace::MAT_DIFFUSE, c0: c4(albedo), ..blank },
        FlatMaterial::Plastic { albedo, refractive_index, roughness } =>
            GpuMaterial { kind: pathtrace::MAT_PLASTIC, c0: c4(albedo), p: Vec4::new(*refractive_index as f32, *roughness as f32, 0., 0.), ..blank },
        FlatMaterial::Dielectric { refractive_index, tint } =>
            GpuMaterial { kind: pathtrace::MAT_DIELECTRIC, c0: c4(tint), p: Vec4::new(*refractive_index as f32, 0., 0., 0.), ..blank },
        FlatMaterial::Conductor { optics, roughness } => {
            let (eta, k) = optics.current();
            GpuMaterial { kind: pathtrace::MAT_CONDUCTOR, c0: c4(&eta), c1: c4(&k), p: Vec4::new(0., *roughness as f32, 0., 0.), ..blank }
        },
        FlatMaterial::Emitter { radiance, two_sided } => GpuMaterial { kind: pathtrace::MAT_EMITTER, a: *two_sided as u32, c0: c4(radiance), ..blank },
        FlatMaterial::Specular { albedo, roughness } => GpuMaterial { kind: pathtrace::MAT_METAL, c0: c4(albedo), p: Vec4::new(0., *roughness as f32, 0., 0.), ..blank },
        FlatMaterial::Checker { m1, m2, xsize, zsize } => {
            let a = push_material(m1, out, kernels);
            let b = push_material(m2, out, kernels);
            GpuMaterial { kind: pathtrace::MAT_CHECKER, a, b, p: Vec4::new(0., 0., *xsize as f32, *zsize as f32), ..blank }
        },
        // The kernels stop a path here for the host (`host`).
        // unless they have a kernel of this material after all (`host_kernels`).
        FlatMaterial::Host { object } => kernels[*object as usize].unwrap_or(GpuMaterial { kind: pathtrace::MAT_HOST, a: *object, ..blank }),
        // Its record's place set once there are tables (`Buffers::build`).
        FlatMaterial::Rock { .. } => GpuMaterial { kind: pathtrace::MAT_ROCK, ..blank },
        // (Its seasons' block's place set once there are tables, `Buffers::build`.)
        FlatMaterial::Leaf { reflectance, transmittance, refractive_index, roughness, .. } => GpuMaterial {
            kind: pathtrace::MAT_LEAF, c0: c4(reflectance), c1: c4(transmittance), p: Vec4::new(*refractive_index as f32, *roughness as f32, 0., 0.), ..blank },
    };
    out[index as usize] = g;
    index
}

/// A cumulative distribution over `f` (n + 1 values from 0 to 1), uniform if `f` sums to 0.
pub(crate) fn cdf(f: &[f64]) -> Vec<f32> {
    let total: f64 = f.iter().sum();
    let mut out = Vec::with_capacity(f.len() + 1);
    let mut acc = 0.;
    out.push(0.);
    for (i, v) in f.iter().enumerate() {
        acc += if total > 0. { v / total } else { 1. / f.len() as f64 };
        out.push(if i + 1 == f.len() { 1. } else { acc as f32 });
    }
    out
}

/// The direction through texel (x, y) of the baked sky's map, as the shader's `env_sample`.
pub(crate) fn env_direction(x: usize, y: usize, width: usize, height: usize) -> Vector3<f64> {
    use std::f64::consts::PI;
    let u = (x as f64 + 0.5) / width as f64;
    let v = (y as f64 + 0.5) / height as f64;
    let (phi, theta) = ((u - 0.5) * 2. * PI, v * PI);
    Vector3::new(theta.sin() * phi.cos(), theta.cos(), theta.sin() * phi.sin())
}

/// Append `air` (and its moonlit copy) to `tables` as the shader's record (`pathtrace::AIR_*`),
/// returning where it starts.
/// The media's records (`pathtrace::MEDIUM_SIZE` floats each, one after another), after the
/// cloud layers' own that they point to: where the first begins.
pub(crate) fn media_records(tables: &mut Vec<f32>, media: &[crate::volume::FlatMedium], origin: &Vector3<f64>) -> u32 {
    use crate::material::phase::PhaseFunction;
    use crate::volume::FieldExport;
    let fields: Vec<(u32, f32, f32)> = media.iter().map(|m| match &m.field {
        FieldExport::Constant(d) => (pathtrace::MEDIUM_CONSTANT, *d as f32, 0.),
        FieldExport::Nubis { record, radius } => {
            let at = tables.len() as u32;
            tables.extend(record);
            (pathtrace::MEDIUM_NUBIS, f32::from_bits(at), *radius as f32)
        },
        FieldExport::Benard { record, radius } => {
            let at = tables.len() as u32;
            tables.extend(record);
            (pathtrace::MEDIUM_BENARD, f32::from_bits(at), *radius as f32)
        },
        FieldExport::Cirrus { record, radius } => {
            let at = tables.len() as u32;
            tables.extend(record);
            (pathtrace::MEDIUM_CIRRUS, f32::from_bits(at), *radius as f32)
        },
        FieldExport::Rain { record, radius } => {
            let at = tables.len() as u32;
            tables.extend(record);
            (pathtrace::MEDIUM_RAIN, f32::from_bits(at), *radius as f32)
        },
        FieldExport::Mammatus { record, radius } => {
            let at = tables.len() as u32;
            tables.extend(record);
            (pathtrace::MEDIUM_MAMMATUS, f32::from_bits(at), *radius as f32)
        },
        FieldExport::Cumulonimbus { record, radius } => {
            let at = tables.len() as u32;
            tables.extend(record);
            (pathtrace::MEDIUM_CUMULONIMBUS, f32::from_bits(at), *radius as f32)
        },
    }).collect();
    let first = tables.len() as u32;
    for (k, (m, (kind, density, radius))) in media.iter().zip(fields).enumerate() {
        // (Its box in the render's frame; its density stays where it is in the world.)
        let (lo, hi) = (m.bounds.min.coords - origin, m.bounds.max.coords - origin);
        let phase = match m.phase {
            PhaseFunction::HenyeyGreenstein { g } => [pathtrace::PHASE_HENYEY_GREENSTEIN as f32, g as f32, 0., 0., 0.],
            PhaseFunction::HgDraine { g_hg, g_d, alpha, w_d } => [pathtrace::PHASE_DROPLETS as f32, g_hg as f32, g_d as f32, alpha as f32, w_d as f32],
        };
        tables.push(kind as f32);
        tables.extend([lo.x as f32, lo.y as f32, lo.z as f32, hi.x as f32, hi.y as f32, hi.z as f32]);
        tables.extend([density, radius, m.scale as f32, m.lower as f32]);
        tables.extend(phase);
        tables.extend([m.albedo.rgb.x as f32, m.albedo.rgb.y as f32, m.albedo.rgb.z as f32, m.peak as f32]);
        // (Never, without the similarity relations: a path counts 255 scatterings at most.)
        let (from, scale) = m.reduced.map_or((1e9, 1.), |(n, scale)| (n as f32, scale as f32));
        tables.extend([scale, from, m.mean_cosine.0 as f32, m.mean_cosine.1 as f32]);
        let oz = m.oz.map_or([0.; 4], |o| [o.octaves as f32, o.a as f32, o.b as f32, o.c as f32]);
        tables.extend(oz);
        tables.push(m.sun_probes as u32 as f32);
        // Its majorant grid's place, filled in below once the grids are laid out.
        tables.push(0.);
        debug_assert_eq!(tables.len() as u32, first + (k as u32 + 1) * pathtrace::MEDIUM_SIZE);
    }
    // (Every kind's loader reads from each record: `pathtrace::LAYER_HEADER_MOST`.)
    if !media.is_empty() {
        tables.extend(std::iter::repeat_n(0., pathtrace::LAYER_HEADER_MOST as usize));
    }
    // Each cloud's majorant grid, after them all (sampled from the records just laid out).
    if std::env::var("RAYS_NO_MAJORANT_GRID").is_err() {
        for (k, m) in media.iter().enumerate() {
            let base = first + k as u32 * pathtrace::MEDIUM_SIZE;
            // (Not for cirrus: its own bounds are close, and its grid, saving a tenth of the
            // densities a camera ray asked for and taking six times the steps, rendered a
            // third slower. Nor altocumulus, whose cells and turrets are finer than a grid's
            // lattice: its grids fail `majorant_grid`'s check; `Benard::tops` serves it.)
            if matches!(m.field, FieldExport::Constant(_) | FieldExport::Cirrus { .. } | FieldExport::Benard { .. }) {
                continue;
            }
            if let Some(grid) = majorant_grid(tables, base, &m.bounds) {
                let at = tables.len() as u32;
                tables.extend(grid);
                tables[(base + pathtrace::MEDIUM_GRID) as usize] = f32::from_bits(at);
            }
        }
    }
    first
}

/// Cells along a cloud's box's longest horizontal side, at most; cells are this many times
/// as wide as they are high, since clouds are layers; and the most cells a grid has.
const GRID_ACROSS: f64 = 256.;
const GRID_FLATNESS: f64 = 8.;
const GRID_MOST: f64 = 2e6;
/// Points a cell is sampled at along each axis (its corners and faces included); how many
/// cells each way a cell takes the most of; what the most found is multiplied by; and the
/// least a cell with any cloud in reach is given, as a share of the medium's bound.
const GRID_LATTICE: usize = 3;
const GRID_SPREAD: usize = 2;
const GRID_MARGIN: f32 = 1.5;
const GRID_FLOOR: f32 = 0.25;
/// And a cell with none, so that a cloud every sample missed is still found, if rarely, and
/// weighted (never skipped, which would bias the picture).
const GRID_EMPTY: f32 = 1. / 64.;
/// Random points a grid is checked at.
const GRID_CHECKS: usize = 1_000_000;

/// A majorant grid for the medium whose record is at `base` in `tables`, over its box `bounds`
/// (in the world, as the walks evaluate its density): a record as `pathtrace::GRID_*` lays it
/// out. On the clouds of the demo's scenes, 95-100% of the densities a walk asked for were in
/// clear air, the walks bounded by the whole layer's densest (`measure_cloud_walks`); a cell's
/// bound lets a walk step over the clear cells.
///
/// Each cell's is the most of the kernels' own density (f32, as they will walk it) at two
/// lattices, one through its corners and one between those points, over the cells within
/// `GRID_SPREAD` of it, times a margin. That is sampled, not proven: where the density exceeds
/// it, the walks reweight rather than err (`shared::media::delta_track_weighted`), and the
/// path walks by the medium's proven bounds from there on (`pathtrace::PATH_PROVEN`), so what
/// a miss costs is one weight on one path, at most about 2 / `GRID_FLOOR`, which the floor
/// keeps from being a firefly. A cell with nothing in reach has a small bound,
/// `GRID_EMPTY`, not none, so that a cloud every sample missed is found and weighted rather
/// than lost; but that weight is up to 2 / `GRID_EMPTY`, so a grid that misses clouds at
/// `GRID_CHECKS` random points is not kept (the altocumulus's cells and turrets are finer
/// than the lattice: of two million points in the castellanus's box, 37 had cloud where every
/// sample within two cells had none, `measure_majorant_grids`, and its pictures were the
/// noisier for its grid; its own bounds, `Benard::tops`, serve it). Before the grid was
/// spread two cells and floored, and before a path kept to proven bounds after a miss, the
/// castellanus's pictures had pixels of thousands. None where the box is no box, or the
/// grid isn't kept.
pub(crate) fn majorant_grid(tables: &[f32], base: u32, bounds: &crate::shapes::bbox::BBox) -> Option<Vec<f32>> {
    use shared::media::Medium;
    let (lo, ext, n, size, cells) = majorant_cells(tables, base, bounds)?;
    // Checked at random points: a cloud found where the grid saw none is finer than its
    // lattice (as the altocumulus's cells and turrets are), and the grid isn't kept.
    let medium = pathtrace::load_medium(tables, base);
    let empty = medium.bound() * GRID_EMPTY;
    let missed = (0..GRID_CHECKS).into_par_iter().any(|i| {
        let mut rng = crate::geometry::Pcg32::new(base as u64, i as u64);
        let p = lo + ext.component_mul(&Vector3::new(rng.next_f64(), rng.next_f64(), rng.next_f64()));
        let c = |a: usize| (((p[a] - lo[a]) / size[a]) as usize).min(n[a] - 1);
        let bound = cells[c(0) + n[0] * (c(1) + n[1] * c(2))];
        bound <= empty && medium.density(p.x as f32, p.y as f32, p.z as f32) > bound
    });
    if missed {
        return None;
    }
    let mut out = Vec::with_capacity(pathtrace::GRID_CELLS as usize + cells.len());
    out.extend([lo.x as f32, lo.y as f32, lo.z as f32, size.x as f32, size.y as f32, size.z as f32]);
    out.extend(n.iter().map(|&v| f32::from_bits(v as u32)));
    out.extend(cells);
    Some(out)
}

type GridCells = (Vector3<f64>, Vector3<f64>, [usize; 3], Vector3<f64>, Vec<f32>);

/// `majorant_grid`'s cells: the box's corner and size, the cells along each axis, a cell's
/// size, and the cells' bounds (x fastest, then y).
fn majorant_cells(tables: &[f32], base: u32, bounds: &crate::shapes::bbox::BBox) -> Option<GridCells> {
    use rayon::prelude::*;
    use shared::media::Medium;
    let medium = pathtrace::load_medium(tables, base);
    let (lo, hi) = (bounds.min.coords, bounds.max.coords);
    let ext = hi - lo;
    // (Not a box where a side is nothing, NaN or infinite.)
    if ext.min().partial_cmp(&0.) != Some(std::cmp::Ordering::Greater) || !ext.max().is_finite() {
        return None;
    }
    let mut across = ext.x.max(ext.z) / GRID_ACROSS;
    let mut up = across / GRID_FLATNESS;
    let count = |a: f64, u: f64| ((ext.x / a).ceil().max(1.), (ext.y / u).ceil().clamp(1., 96.), (ext.z / a).ceil().max(1.));
    let (mut nx, mut ny, mut nz) = count(across, up);
    if nx * ny * nz > GRID_MOST {
        let grow = (nx * ny * nz / GRID_MOST).cbrt();
        across *= grow;
        up *= grow;
        (nx, ny, nz) = count(across, up);
    }
    let n = [nx as usize, ny as usize, nz as usize];
    let size = Vector3::new(ext.x / nx, ext.y / ny, ext.z / nz);
    let bound = medium.bound();
    let cell = |c: usize| (c % n[0], (c / n[0]) % n[1], c / (n[0] * n[1]));
    // The density on a lattice `GRID_LATTICE - 1` points a cell across, the points on a cell's
    // faces shared with its neighbours (eight times fewer evaluations than each cell's own).
    let k = GRID_LATTICE - 1;
    let m = [n[0] * k + 1, n[1] * k + 1, n[2] * k + 1];
    let step = Vector3::new(size.x / k as f64, size.y / k as f64, size.z / k as f64);
    let density = |i: f64, j: f64, l: f64| {
        let p = lo + Vector3::new(i * step.x, j * step.y, l * step.z);
        medium.density(p.x as f32, p.y as f32, p.z as f32)
    };
    let samples: Vec<f32> = (0..m[0] * m[1] * m[2]).into_par_iter().map(|c| {
        let (i, j, l) = (c % m[0], (c / m[0]) % m[1], c / (m[0] * m[1]));
        density(i as f64, j as f64, l as f64)
    }).collect();
    // Each cell's most, of those and of the lattice between them.
    let most: Vec<f32> = (0..n[0] * n[1] * n[2]).into_par_iter().map(|c| {
        let (i, j, l) = cell(c);
        let mut most = 0f32;
        for a in 0..=k { for b in 0..=k { for e in 0..=k {
            most = most.max(samples[(i * k + a) + m[0] * ((j * k + b) + m[1] * (l * k + e))]);
            if a < k && b < k && e < k {
                most = most.max(density((i * k + a) as f64 + 0.5, (j * k + b) as f64 + 0.5, (l * k + e) as f64 + 0.5));
            }
        }}}
        most
    }).collect();
    // The most within reach of each cell, as its bound.
    let cells = (0..most.len()).into_par_iter().map(|c| {
        let (i, j, l) = cell(c);
        let mut near = 0f32;
        for a in i.saturating_sub(GRID_SPREAD)..(i + GRID_SPREAD + 1).min(n[0]) {
            for b in j.saturating_sub(GRID_SPREAD)..(j + GRID_SPREAD + 1).min(n[1]) {
                for e in l.saturating_sub(GRID_SPREAD)..(l + GRID_SPREAD + 1).min(n[2]) {
                    near = near.max(most[a + n[0] * (b + n[1] * e)]);
                }
            }
        }
        if near > 0. { (near * GRID_MARGIN).max(bound * GRID_FLOOR).min(bound) } else { bound * GRID_EMPTY }
    }).collect();
    Some((lo, ext, n, size, cells))
}

pub(crate) fn air_record(tables: &mut Vec<f32>, air: &crate::skysphere::AirExport, origin: &Vector3<f64>) -> u32 {
    use pathtrace::*;
    let base = tables.len();
    tables.resize(base + AIR_HEADER as usize, 0.);
    let put = |tables: &mut Vec<f32>, i: u32, v: f64| tables[base + i as usize] = v as f32;
    let put3 = |tables: &mut Vec<f32>, i: u32, v: &Vector3<f64>| (0..3).for_each(|k| tables[base + i as usize + k] = v[k] as f32);
    // (In the render's frame.)
    let c = air.earth_centre - origin;
    put3(tables, AIR_CENTRE, &c);
    put(tables, AIR_RADII, air.earth_radius);
    put(tables, AIR_RADII + 1, air.atmosphere_radius);
    // |c|² - r², in f64: the shader's `excess` adds the terms in p, which are small near the
    // ground, to these.
    put(tables, AIR_EXCESS, c.norm_squared() - air.earth_radius * air.earth_radius);
    put(tables, AIR_EXCESS + 1, c.norm_squared() - air.atmosphere_radius * air.atmosphere_radius);
    put3(tables, AIR_SUN, &air.sun_direction);
    put(tables, AIR_HEIGHTS, air.rayleigh_thickness);
    put(tables, AIR_HEIGHTS + 1, air.mie_thickness);
    put(tables, AIR_BRIGHTNESS, air.brightness);
    put3(tables, AIR_RAYLEIGH, &air.rayleigh);
    put(tables, AIR_MIE, air.mie.y);
    put(tables, AIR_MIE + 1, air.mie_anisotropy);
    put3(tables, AIR_MIE_RGB, &air.mie);
    put3(tables, AIR_MIE_EXTINCTION, &air.mie_extinction);
    put3(tables, AIR_OZONE, &air.ozone);
    for (i, h) in crate::skysphere::LUT_ALTITUDES.iter().enumerate() {
        put(tables, AIR_LUT_ALTITUDES + i as u32, *h);
    }
    let offset = |tables: &mut Vec<f32>, i: u32, values: Option<Vec<f32>>| {
        let at = match values {
            Some(v) => { let at = tables.len() as u32; tables.extend(v); at },
            None => NO_AIR,
        };
        tables[base + (AIR_TABLES + i) as usize] = f32::from_bits(at);
    };
    offset(tables, 0, Some(air.sun_table.iter().flat_map(|d| d.map(|x| x as f32)).collect()));
    offset(tables, 1, air.multiple.as_ref().map(|m| m.iter().flat_map(|v| [v.x as f32, v.y as f32, v.z as f32]).collect()));
    offset(tables, 2, air.lut.as_ref().map(|l| l.iter().flat_map(|(r, m, s)| [r, m, s]).flat_map(|v| [v.x as f32, v.y as f32, v.z as f32]).collect()));
    let moon = air.moon.as_ref().map_or(NO_AIR, |m| air_record(tables, m, origin));
    tables[base + (AIR_TABLES + 3) as usize] = f32::from_bits(moon);
    base as u32
}

/// Append `space` to `tables` as the shader's record (`pathtrace::SPACE_*`), returning where it
/// starts: the frame and settings, the noise's tables, and each part's parameters (the stars
/// as a catalogue, which the shader can't generate).
pub(crate) fn space_record(tables: &mut Vec<f32>, space: &crate::procedural::space::Space) -> u32 {
    use pathtrace::*;
    let base = tables.len();
    tables.resize(base + SPACE_HEADER as usize, 0.);
    let f = &space.frame;
    for (i, v) in [f.centre, f.pole, f.east].iter().flat_map(|v| v.iter()).enumerate() {
        tables[base + SPACE_FRAME as usize + i] = *v as f32;
    }
    tables[base + SPACE_BRIGHTNESS as usize] = space.brightness as f32;
    tables[base + SPACE_THRESHOLD as usize] = space.threshold as f32;
    // Every field's noise is Perlin's, with the same table and rotation; only its offset differs.
    let noise = crate::noise::SeededNoise::new(0);
    for (i, v) in noise.rotation_rows().iter().enumerate() {
        tables[base + SPACE_ROTATION as usize + i] = *v as f32;
    }
    let put = |tables: &mut Vec<f32>, i: u32, v: u32| tables[base + (SPACE_TABLES + i) as usize] = f32::from_bits(v);
    let at = tables.len() as u32;
    tables.extend(noise.permutation().iter().map(|p| *p as f32));
    put(tables, 0, at);
    let stars = match &space.stars {
        Some(stars) => {
            let (sigma, n, starts, list, flux) = stars.export(&space.frame);
            let at = tables.len();
            tables.resize(at + STARS_HEADER as usize, 0.);
            tables[at] = sigma as f32;
            tables[at + 1] = f32::from_bits(n as u32);
            let offset = |tables: &mut Vec<f32>, i: usize, values: Vec<f32>| {
                tables[at + i] = f32::from_bits(tables.len() as u32);
                tables.extend(values);
            };
            offset(tables, 2, starts.iter().map(|s| f32::from_bits(*s)).collect());
            offset(tables, 3, list.iter().flat_map(|s| s.map(|x| x as f32)).collect());
            offset(tables, 4, flux);
            at as u32
        },
        None => NO_AIR,
    };
    put(tables, 1, stars);
    let record = |tables: &mut Vec<f32>, values: Vec<f64>| { let at = tables.len() as u32; tables.extend(values.iter().map(|v| *v as f32)); at };
    let milky = space.milky_way.as_ref().map_or(NO_AIR, |m| record(tables, m.export()));
    put(tables, 2, milky);
    let nebulae = record(tables, space.nebulae.iter().flat_map(|n| n.export()).collect());
    put(tables, 3, nebulae);
    put(tables, 4, space.nebulae.len() as u32);
    let galaxies = record(tables, space.galaxies.iter().flat_map(|g| g.export()).collect());
    put(tables, 5, galaxies);
    put(tables, 6, space.galaxies.len() as u32);
    base as u32
}

/// The depth of an exported BVH (`Bvh::export`), leaves included: one for a lone leaf. The
/// shader's stack needs an entry for each level of interior nodes, which is one fewer.
pub(crate) fn bvh_depth(nodes: &[(crate::shapes::bbox::BBox, u32, u32)]) -> usize {
    bvh_depth_by(nodes.len(), |i| nodes[i])
}

/// As `bvh_depth`, over `len` nodes given by `node`.
fn bvh_depth_by(len: usize, node: impl Fn(usize) -> (crate::shapes::bbox::BBox, u32, u32)) -> usize {
    if len == 0 {
        return 0;
    }
    let mut deepest = 0;
    let mut stack = vec![(0usize, 1usize)];
    while let Some((i, d)) = stack.pop() {
        deepest = deepest.max(d);
        let (_, offset, count) = node(i);
        if count == 0 {
            stack.push((i + 1, d + 1));
            stack.push((offset as usize, d + 1));
        }
    }
    deepest
}

/// The BVH as the shader traverses it: its interior nodes alone, each with its two children's
/// boxes (`pathtrace::Node`), the root first. A tree that is a single leaf gets a root with
/// that leaf as its only child; no tree at all, a root no ray enters.
pub(crate) fn gpu_nodes(exported: &[(crate::shapes::bbox::BBox, u32, u32)]) -> Result<Vec<GpuNode>, String> {
    gpu_nodes_by(exported.len(), |i| exported[i])
}

/// As `gpu_nodes`, over `len` nodes given by `node`: a landscape's tree read where it is,
/// rather than copied first.
fn gpu_nodes_by(len: usize, node: impl Fn(usize) -> (crate::shapes::bbox::BBox, u32, u32)) -> Result<Vec<GpuNode>, String> {
    use pathtrace::glam::Vec3;
    // Children that aren't there.
    let none = pathtrace::NO_CHILD;
    let empty = GpuNode { amin: Vec3::ZERO, a: none, amax: Vec3::ZERO, a_count: 0, bmin: Vec3::ZERO, b: none, bmax: Vec3::ZERO, b_count: 0 };
    let corners = |b: &crate::shapes::bbox::BBox| (Vec3::new(b.min.x as f32, b.min.y as f32, b.min.z as f32), Vec3::new(b.max.x as f32, b.max.y as f32, b.max.z as f32));
    if len == 0 {
        return Ok(vec![empty]);
    }
    let (root_bounds, root_offset, root_count) = node(0);
    if root_count > 0 {
        let (amin, amax) = corners(&root_bounds);
        return Ok(vec![GpuNode { amin, amax, a: root_offset, a_count: root_count, ..empty }]);
    }
    // Each interior node's index among the interior nodes, in the same (depth-first) order.
    let mut index = vec![u32::MAX; len];
    let mut interior = 0;
    for (i, at) in index.iter_mut().enumerate() {
        if node(i).2 == 0 {
            *at = interior;
            interior += 1;
        }
    }
    // A child as a node holds it: (first item, count) for a leaf, (index, 0) otherwise.
    let child = |i: usize| -> Result<(Vec3, Vec3, u32, u32), String> {
        let (bounds, offset, count) = node(i);
        let (min, max) = corners(&bounds);
        if count > pathtrace::MAX_LEAF {
            return Err(format!("a BVH leaf of {} primitives (the shader's hold {})", count, pathtrace::MAX_LEAF));
        }
        Ok(if count > 0 { (min, max, offset, count) } else { (min, max, index[i], 0) })
    };
    let mut nodes = Vec::with_capacity(interior as usize);
    for i in 0 .. len {
        let (_, second, count) = node(i);
        if count == 0 {
            // An interior node's first child is the next node; its second, at `offset`.
            let (amin, amax, a, a_count) = child(i + 1)?;
            let (bmin, bmax, b, b_count) = child(second as usize)?;
            nodes.push(GpuNode { amin, a, amax, a_count, bmin, b, bmax, b_count });
        }
    }
    Ok(nodes)
}

/// The shader's inputs, built on the CPU (`Buffers::build`).
pub struct Buffers {
    pub params: Params,
    /// The primitives as the shader reads them (`pathtrace::pack_prims`); as records,
    /// `records`.
    pub prims: std::sync::Arc<Vec<pathtrace::glam::Vec4>>,
    pub nodes: Vec<GpuNode>,
    pub materials: Vec<GpuMaterial>,
    pub lights: Vec<GpuLight>,
    pub tables: Vec<f32>,
    /// Whether any vertex is the host's to shade (`host`).
    pub hosts: bool,
    /// The shapes (of `FlatScene::shapes`) the kernels have no test for, which the host
    /// intersects (`pathtrace::PRIM_HOST`), and their names, for a device that can't ask it.
    pub host_shapes: Vec<usize>,
    pub unported: Vec<String>,
    /// The render's origin in the world (`origin`), which every position here is relative to.
    pub origin: Vector3<f64>,
    /// The tree four children to a node, which the CPU traverses (`pathtrace::widen`): made
    /// the first time it renders, so a device's buffers don't pay for it.
    pub wide: std::sync::OnceLock<(Vec<pathtrace::Wide>, Vec<u32>)>,
}

/// The render's origin for a scene: at the camera, to the nearest whole number a float holds
/// exactly (so that adding it back in the kernels, for what is tabulated by where it is in the
/// world, rounds once and not twice; and so that cameras a step apart share a frame).
///
/// f64 is for where things are in the world; a render needs where they are from the camera.
/// A float holds a direction to 6e-8, far finer than a pixel, so a point kept relative to the
/// camera is placed to a small fraction of a pixel however far off it is, and to micrometres
/// near by, wherever in the world the camera stands. The frame is chosen here, on the host, in
/// f64, and the kernels are given nothing but numbers in it (plan.md section 15).
pub fn origin(s: &Scene) -> Vector3<f64> {
    crate::environment::viewpoint(s).map(|v| v.round() as f32 as f64)
}

impl Buffers {
    /// The primitives as records (`pathtrace::unpack_prims`), for the GPU's set-up: made when
    /// asked, as the CPU never needs them.
    pub fn records(&self) -> Vec<GpuPrim> {
        pathtrace::unpack_prims(&self.prims)
    }

    /// The tree four children to a node, which the CPU traverses (`pathtrace::widen`); none
    /// with `RAYS_BINARY_BVH`, which keeps to the binary tree the GPU traverses.
    fn wide(&self) -> &(Vec<pathtrace::Wide>, Vec<u32>) {
        self.wide.get_or_init(|| if std::env::var_os("RAYS_BINARY_BVH").is_some() { (vec![], vec![]) } else { pathtrace::widen(&self.nodes) })
    }

    /// The buffers as the kernels' functions take them, on the CPU; `host` answers shadow
    /// rays for the shapes the kernels can't test.
    pub fn scene<'a>(&'a self, host: Option<&'a dyn pathtrace::HostShapes>) -> pathtrace::Scene<'a> {
        pathtrace::Scene { params: &self.params, prims: &self.prims, nodes: &self.nodes, materials: &self.materials, lights: &self.lights, tables: &self.tables, host, analytic: true,
            wide: &self.wide().0, wide_index: &self.wide().1 }
    }
}

/// For each of the flat scene's host materials, the kernels' record of it if they have its
/// code after all: a material that isn't data to the CPU's integrator, but is one the shader
/// has been given. So far the sea's water (`pathtrace::MAT_WATER`), where no moon lights it
/// (the kernel's glitter is the sun's alone), and the kernels have the sea (`sea`), whose
/// tables their water reads (a landscape's lakes, with no sea, or a transparent sea, the
/// host's, read past the tables).
fn host_kernels(s: &Scene, flat: &FlatScene, sea: bool) -> Vec<Option<GpuMaterial>> {
    flat.hosts.iter().map(|o| host_kernel(s, &*o.medium).filter(|_| sea)).collect()
}

/// The kernels' record of a host material, as `host_kernels`: only of a medium that is the
/// material throughout (`Medium::uniform`). A landscape is water at some points and ground at
/// others; judged by its material at the scene's origin, a landscape whose origin was wet was
/// once rendered as water everywhere.
fn host_kernel(s: &Scene, medium: &(dyn crate::material::texture::Medium + Sync + Send)) -> Option<GpuMaterial> {
    let w = medium.uniform()?.water().filter(|_| s.moonlight.is_none())?;
    Some(water_material(&w))
}

/// The kernels' water (`pathtrace::MAT_WATER`).
fn water_material(w: &crate::material::model::Water) -> GpuMaterial {
    GpuMaterial { kind: pathtrace::MAT_WATER, c0: c4(&w.body), c1: c4(&w.bubbles), p: Vec4::new(w.radius as f32, w.roughness as f32, 0., 0.), ..GpuMaterial::zeroed() }
}

impl Buffers {
    /// The flattened scene as the shader's buffers, or why it can't be.
    pub fn build(s: &Scene, flat: &FlatScene) -> Result<Buffers, String> {
        Buffers::build_at(s, flat, &origin(s))
    }

    /// `build`, about `origin`: every position in the buffers is relative to it
    /// (`pathtrace::Params::origin`).
    pub fn build_at(s: &Scene, flat: &FlatScene, origin: &Vector3<f64>) -> Result<Buffers, String> {
        assert!(flat.shared.is_none(), "a flat scene's primitives were given up for buffers already built (`FlatScene::share_prims`)");
        // A shape its own code intersects needs a kernel of its kind: there is one for the
        // sea (`pathtrace::ocean_hit`), of which the kernels take one. The rest are the
        // host's (`pathtrace::PRIM_HOST`), where the device can ask it.
        // (Not a transparent one, which lets shadow rays through: the host's. Nor one not
        // meshed, `"mesh": false`: the kernels meet the displaced sea as its triangles, and
        // have no march, `pathtrace::ocean_hit`.)
        let sea = flat.shapes.iter().position(|(o, _)| o.geometry.ocean().is_some_and(|o| o.flattened.get().is_some()) && !o.geometry.transmits());
        let host_shapes: Vec<usize> = (0..flat.shapes.len()).filter(|k| Some(*k) != sea).collect();
        let unported: Vec<String> = host_shapes.iter().map(|&k| {
            let o = &flat.shapes[k].0;
            match s.source_index(o) {
                Some(i) => format!("objects[{}] ({})", i, o.geometry.kind()),
                None => o.geometry.kind().to_string(),
            }
        }).collect();
        let kernels = host_kernels(s, flat, sea.is_some());
        let hosts = kernels.iter().filter(|k| k.is_none()).count() + host_shapes.len();
        if !flat.media.is_empty() {
            // (The host's materials trace their own shadow rays through the media, by the
            // scene's own code, with the path's state there: `host::volume_state`.) A medium's
            // vertex has no kernel for moonlight.
            if s.moonlight.is_some() {
                return Err("participating media lit by a moon".into());
            }
            if flat.media.len() > pathtrace::MAX_MEDIA as usize {
                return Err(format!("{} media (the kernels count to {})", flat.media.len(), pathtrace::MAX_MEDIA));
            }
        }
        let mut lights = Vec::new();
        for l in &s.lights {
            let i = l.emission.srgb() * l.intensity;
            let (kind, axis, start, end) = match &l.profile {
                Profile::Isotropic => (0., Vector3::z(), 1., 1.),
                Profile::Spot { axis, cos_falloff_start, cos_total } => (1., *axis, *cos_falloff_start, *cos_total),
                Profile::Cosine { axis } => (2., *axis, 0., 0.),
                // (Where the host shades every vertex, it samples the lights: the kernels never do.)
                _ if flat.all_host => (0., Vector3::z(), 1., 1.),
                _ => return Err("goniometric and projection lights".into()),
            };
            lights.push(GpuLight { pos: v4(&(l.position - origin), kind), intensity: c4(&i), axis: v4(&axis, start as f32), extra: Vec4::new(end as f32, 0., 0., 0.) });
        }
        if lights.is_empty() {
            lights.push(GpuLight::zeroed());
        }

        // Primitives: the bounded ones in the BVH's order, then the planes.
        let mut materials = Vec::new();
        let material_index: Vec<u32> = flat.materials.iter().map(|m| push_material(m, &mut materials, &kernels)).collect();
        // A buffer may not be empty (wgpu refuses to bind it): a scene of sky alone has none.
        if materials.is_empty() {
            materials.push(GpuMaterial::zeroed());
        }
        // Grounds shaded at their vertices (`FlatScene::covers`, plan.md section 18): for each
        // object whose medium exports one, a material that reads its triangles' corners' covers
        // (`pathtrace::MAT_GROUND`; its table's place set below, once there are tables), and its
        // water. Not under a moon, which the kernels' water doesn't reflect.
        let grounds: Vec<Option<(u32, crate::material::model::GroundExport)>> = flat.hosts.iter().map(|o| {
            let g = o.medium.ground().filter(|_| !flat.covers.is_empty() && s.moonlight.is_none())?;
            let water = g.water.as_ref().map_or(pathtrace::NO_MATERIAL, |w| { materials.push(water_material(w)); materials.len() as u32 - 1 });
            materials.push(GpuMaterial { kind: pathtrace::MAT_GROUND, b: water, ..GpuMaterial::zeroed() });
            Some((materials.len() as u32 - 1, g))
        }).collect();
        // A primitive shaded at its vertices: its ground's material, and its corners' covers'
        // indices in its spare slots (a triangle's v0.w, n1.w and n2.w).
        let ground_of = |i: usize, m: u32| -> Option<(u32, [u32; 3])> {
            let corners = *flat.prim_cover.get(i).filter(|c| c[0] != crate::wavefront::flat::NO_COVER)?;
            let FlatMaterial::Host { object } = flat.materials[m as usize] else { return None };
            grounds[object as usize].as_ref().map(|(material, _)| (*material, corners))
        };
        // The tori and cones, in the order of their records (`pathtrace::SHAPE_SIZE`); and the
        // curves' segments, in theirs (`pathtrace::CURVE_SIZE`).
        let analytic: Vec<&Prim> = flat.prims.iter().filter(|p| matches!(p, Prim::Torus { .. } | Prim::Cone { .. })).collect();
        let curves: Vec<&Prim> = flat.prims.iter().filter(|p| matches!(p, Prim::Curve { .. })).collect();
        let curve_of: std::collections::HashMap<usize, u32> = curves.iter().enumerate().map(|(k, t)| (*t as *const Prim as usize, k as u32)).collect();
        let record_of: std::collections::HashMap<usize, u32> = analytic.iter().enumerate().map(|(k, t)| (*t as *const Prim as usize, k as u32)).collect();
        let to_gpu = |p: &Prim, m: u32, emitter: u32, ground: Option<(u32, [u32; 3])>, face: u32| -> GpuPrim {
            let mut g = GpuPrim::zeroed();
            g.info = UVec4::new(pathtrace::PRIM_TRIANGLE, ground.map_or(material_index[m as usize], |g| g.0), emitter, 0);
            match p {
                Prim::Triangle { v, n } => {
                    g.v0 = v4(&(v[0] - origin), 0.); g.v1 = v4(&(v[1] - origin), 0.); g.v2 = v4(&(v[2] - origin), 0.);
                    if let Some(n) = n.normals() {
                        g.n0 = v4(&n[0], 0.); g.n1 = v4(&n[1], 0.); g.n2 = v4(&n[2], 0.);
                        g.info.w = 1;
                    } else if let Some(uv) = n.uv() {
                        (g.n0, g.n1, g.n2) = leaf_uv_slots(&uv, n.leaf_normals());
                    }
                    if let Some((_, c)) = ground {
                        (g.v0.w, g.n1.w, g.n2.w) = (f32::from_bits(c[0]), f32::from_bits(c[1]), f32::from_bits(c[2]));
                    } else {
                        // Its face, for a leaf's state (`pathtrace::leaf_face`).
                        g.n1.w = f32::from_bits(face);
                    }
                },
                // A bumped triangle (`pathtrace::bump_normal`): where each vertex is on its face
                // in its normals' place, and its map (its place in `flat.bump_maps` until the
                // tables are laid out, then its record's) in n0.z.
                Prim::Bumped { v, uv, map, .. } => {
                    g.v0 = v4(&(v[0] - origin), 0.); g.v1 = v4(&(v[1] - origin), 0.); g.v2 = v4(&(v[2] - origin), 0.);
                    g.n0 = Vec4::new(uv[0][0], uv[0][1], f32::from_bits(*map), 0.);
                    g.n1 = Vec4::new(uv[1][0], uv[1][1], 0., 0.);
                    g.n2 = Vec4::new(uv[2][0], uv[2][1], 0., 0.);
                    g.info.w = pathtrace::SMOOTH_BUMPED;
                    if let Some((_, c)) = ground {
                        (g.v0.w, g.n1.w, g.n2.w) = (f32::from_bits(c[0]), f32::from_bits(c[1]), f32::from_bits(c[2]));
                    } else {
                        g.n1.w = f32::from_bits(face);
                    }
                },
                Prim::Sphere { center, radius } => { g.v0 = v4(&(center - origin), *radius as f32); g.info.x = pathtrace::PRIM_SPHERE; },
                Prim::Plane { y } => { g.v0 = Vec4::new((*y - origin.y) as f32, 0., 0., 0.); g.info.x = pathtrace::PRIM_PLANE; },
                Prim::Instance { index, .. } => { g.v0 = Vec4::new(f32::from_bits(*index), 0., 0., 0.); g.info.x = pathtrace::PRIM_INSTANCE; },
                // Its record among the shapes' (`pathtrace::shape_record`), by its place among
                // them; its box in the shading record's spare vertices, for the ray queries'
                // boxes (`gpu::rt`).
                Prim::Torus { .. } | Prim::Cone { .. } | Prim::Curve { .. } => {
                    let (k, kind) = match p {
                        Prim::Torus { .. } => (record_of[&(p as *const Prim as usize)], pathtrace::PRIM_TORUS),
                        Prim::Cone { .. } => (record_of[&(p as *const Prim as usize)], pathtrace::PRIM_CONE),
                        _ => (curve_of[&(p as *const Prim as usize)], pathtrace::PRIM_CURVE),
                    };
                    g.v0 = Vec4::new(f32::from_bits(k), 0., 0., 0.);
                    g.info.x = kind;
                    let b = p.bounds();
                    let (lo, hi) = (b.min.coords - origin, b.max.coords - origin);
                    g.v1 = Vec4::new((lo.x as f32).next_down(), (lo.y as f32).next_down(), (lo.z as f32).next_down(), g.v1.w);
                    g.v2 = Vec4::new((hi.x as f32).next_up(), (hi.y as f32).next_up(), (hi.z as f32).next_up(), g.v2.w);
                },
            }
            g
        };
        // Packed as they are made (`pathtrace::pack_prim`), never all held as records too: the
        // bounded primitives, the planes, the shapes, then the prototypes' triangles; a scene
        // with none has one, empty (a buffer may not be).
        let count = (flat.prims.len() + flat.planes.len() + flat.shapes.len() + flat.prototypes.iter().map(|p| p.prims.len()).sum::<usize>()).max(1);
        let (test_size, shading_size) = (pathtrace::PRIM_TEST as usize, pathtrace::PRIM_SHADING as usize);
        let mut packed = vec![Vec4::ZERO; count * (test_size + shading_size)];
        let (test, shading) = packed.split_at_mut(count * test_size);
        test.par_chunks_mut(test_size).zip(shading.par_chunks_mut(shading_size)).zip(flat.prims.par_iter().enumerate()).for_each(|((t, sh), (i, p))| {
            let mut g = to_gpu(p, flat.prim_material[i], flat.emitter_index[i].map_or(0, |e| e + 1), ground_of(i, flat.prim_material[i]), flat.face(i as u32));
            // The sea's triangles take their normal from the waves (`pathtrace::normals`).
            if flat.sea.is_some_and(|(_, m)| flat.prim_material[i] == m) && g.info.x == pathtrace::PRIM_TRIANGLE {
                g.info.w = 2;
            }
            pathtrace::pack_prim(&g, t, sh);
        });
        let mut next = flat.prims.len();
        let mut put = |g: &GpuPrim| {
            pathtrace::pack_prim(g, &mut test[next * test_size .. (next + 1) * test_size], &mut shading[next * shading_size .. (next + 1) * shading_size]);
            next += 1;
        };
        for (p, m) in &flat.planes {
            put(&to_gpu(p, *m, 0, None, 0));
        }
        // The shapes, after the planes and tested as they are, outside the tree: the sea by
        // its kernel, the others never (the host's, as their vertices are: `MAT_HOST`).
        let ocean = sea.map(|k| (flat.shapes[k].0.geometry.ocean().expect("the sea"), flat.shapes[k].1));
        let host_material = materials.len() as u32;
        if !host_shapes.is_empty() {
            materials.push(GpuMaterial { kind: pathtrace::MAT_HOST, ..GpuMaterial::zeroed() });
        }
        for (k, (_, m)) in flat.shapes.iter().enumerate() {
            let mut g = GpuPrim::zeroed();
            g.info = if Some(k) == sea {
                UVec4::new(pathtrace::PRIM_OCEAN, material_index[*m as usize], 0, 0)
            } else {
                UVec4::new(pathtrace::PRIM_HOST, host_material, 0, 0)
            };
            put(&g);
        }
        // The prototypes' triangles, in their own space (`pathtrace::PRIM_INSTANCE`).
        let mut prototype_prims = 0usize;
        for p in &flat.prototypes {
            for (local, (prim, &cluster)) in p.prims.iter().zip(&p.cluster).enumerate() {
                let Prim::Triangle { v, n } = prim else { unreachable!("a prototype is triangles") };
                let mut g = GpuPrim::zeroed();
                let m = material_index[p.materials.get(local).copied().unwrap_or(p.material) as usize];
                g.info = UVec4::new(pathtrace::PRIM_TRIANGLE, m, 0, 0);
                let at = |v: &Vector3<f64>| Vec4::new(v.x as f32, v.y as f32, v.z as f32, 0.);
                (g.v0, g.v1, g.v2) = (at(&v[0]), at(&v[1]), at(&v[2]));
                // A card: its cluster, plus one (`pathtrace::card_leaf`, `skipped`).
                if cluster != crate::wavefront::flat::NOT_CARD {
                    g.v0.w = (cluster + 1) as f32;
                }
                if let Some(n) = n.normals() {
                    (g.n0, g.n1, g.n2) = (at(&n[0]), at(&n[1]), at(&n[2]));
                    g.info.w = 1;
                } else if let Some(uv) = n.uv() {
                    (g.n0, g.n1, g.n2) = leaf_uv_slots(&uv, n.leaf_normals());
                }
                // Its face, for a leaf's state (`pathtrace::leaf_face`).
                g.n1.w = f32::from_bits(p.faces[local]);
                put(&g);
            }
            prototype_prims += p.prims.len();
        }
        // The shader's traversal stack holds at most one child per level of interior nodes.
        // (Read node by node, relative to the origin, rather than copied: `gpu_nodes_by`.)
        let tree = |i: usize| {
            let (b, x, y) = flat.bvh.node(i);
            (crate::shapes::bbox::BBox::new(b.min.coords - origin, b.max.coords - origin), x, y)
        };
        // (Into an instance, the traversal keeps two more entries, and goes as deep again as
        // its prototype's tree.)
        let prototype_depth = flat.prototypes.iter().map(|p| bvh_depth(&p.bvh.export()) + 2).max().unwrap_or(0);
        let depth = bvh_depth_by(flat.bvh.len(), tree) + prototype_depth;
        if depth > pathtrace::STACK {
            return Err(format!("a BVH {} levels deep (the shader's stack holds {})", depth, pathtrace::STACK));
        }
        if flat.clusters.len() >= pathtrace::MAX_PACKED_INDEX as usize {
            return Err(format!("{} clusters of cards (a card names its own in a float, exact to {})", flat.clusters.len(), pathtrace::MAX_PACKED_INDEX));
        }
        if flat.instances.len() >= pathtrace::MAX_PACKED_INDEX as usize {
            return Err(format!("{} instances (a hit names one in a float, exact to {})", flat.instances.len(), pathtrace::MAX_PACKED_INDEX));
        }
        if count > pathtrace::MAX_LEAF_ITEMS as usize {
            return Err(format!("{} primitives (the shader's traversal counts to {})", count, pathtrace::MAX_LEAF_ITEMS));
        }
        // The packed buffer keeps a primitive's material and emitter as floats.
        if count.max(flat.materials.len()) >= pathtrace::MAX_PACKED_INDEX as usize {
            return Err(format!("{} primitives or materials (the shader's buffers count to {})", count.max(flat.materials.len()), pathtrace::MAX_PACKED_INDEX));
        }
        let mut nodes = gpu_nodes_by(flat.bvh.len(), tree)?;
        // Each prototype's tree after the scene's, its interior nodes' indices and its leaves'
        // first triangles moved to where they are now; its root where its instances go in.
        let mut roots = Vec::with_capacity(flat.prototypes.len());
        for (p, start) in flat.prototypes.iter().zip(&flat.prototype_start) {
            let base = nodes.len() as u32;
            roots.push(base);
            for mut n in gpu_nodes(&p.bvh.export())? {
                let moved = |c: u32, count: u32| if c == pathtrace::NO_CHILD { c } else if count > 0 { c + start } else { c + base };
                (n.a, n.b) = (moved(n.a, n.a_count), moved(n.b, n.b_count));
                nodes.push(n);
            }
        }

        // Tables: emitters' primitives and their cumulative distribution, then the sky.
        let mut tables: Vec<f32> = Vec::new();
        // The Sobol' points' direction numbers (`pathtrace::decide`), as bits.
        let sobol_off = tables.len() as u32;
        tables.extend(pathtrace::sobol_directions().iter().flatten().map(|&v| f32::from_bits(v)));
        let emitter_off = tables.len() as u32;
        tables.extend(flat.emitters.iter().map(|&p| f32::from_bits(p)));
        // The grounds' covers, `pathtrace::COVER_SIZE` floats a vertex, and each ground's block
        // (`pathtrace::GROUND_*`): its snow, its ice, and where the covers are.
        if grounds.iter().any(Option::is_some) {
            let covers_at = tables.len() as u32;
            for c in &flat.covers {
                let b = &c.bare;
                tables.extend([b.albedo.rgb.x as f32, b.albedo.rgb.y as f32, b.albedo.rgb.z as f32, b.refractive_index as f32,
                               b.roughness as f32, b.coat as f32, c.snow as f32, c.snow_age as f32, c.ice as f32, c.blue as f32, c.water as f32,
                               c.tilt.x as f32, c.tilt.y as f32, c.tilt.z as f32]);
            }
            for (material, g) in grounds.iter().flatten() {
                let block = tables.len() as u32;
                let rgb = |c: &crate::color::Color| [c.rgb.x as f32, c.rgb.y as f32, c.rgb.z as f32];
                tables.extend(rgb(&g.snow[0])); tables.extend(rgb(&g.snow[1]));
                tables.extend(rgb(&g.ice[0])); tables.extend(rgb(&g.ice[1]));
                tables.extend([g.ice_index as f32, g.ice_roughness[0] as f32, g.ice_roughness[1] as f32, f32::from_bits(covers_at), g.diffuse_sigma as f32]);
                materials[*material as usize].a = block;
            }
        }
        // The rocks' records (`pathtrace::load_rock`), each after the camera's place in the
        // kernels' frame and how wide a pixel is at a unit's distance, times the square root of
        // the samples a pixel (`pathtrace::ROCK_FOOTPRINT`: the renderer's `Rock::scatter`
        // filters the relief to that), or 0 for no filtering.
        for (m, material) in flat.materials.iter().enumerate() {
            if let FlatMaterial::Rock { record } = material {
                let block = tables.len() as u32;
                let (location, spread) = s.footprint.as_ref().map_or((*origin, 0.), |f| (f.location, f.spread * (s.render.samples_per_pixel() as f64).sqrt()));
                tables.extend([(location.x - origin.x) as f32, (location.y - origin.y) as f32, (location.z - origin.z) as f32, spread as f32]);
                tables.extend(record);
                materials[material_index[m] as usize].a = block;
            }
        }
        // Leaves through the seasons (`pathtrace::leaf_colours`): the autumn colour of a shaded
        // leaf and a sunlit one and the dead one, each reflectance then transmittance, then
        // each leaf's age and exposure; the material's `a` the block, `b` how many leaves.
        for (m, material) in flat.materials.iter().enumerate() {
            if let FlatMaterial::Leaf { seasons: Some(seasons), .. } = material {
                let block = tables.len() as u32;
                for c in [&seasons.autumn, &seasons.autumn_sun, &seasons.dead] {
                    tables.extend([c.reflectance, c.transmittance].iter().flat_map(|x| [x.rgb.x as f32, x.rgb.y as f32, x.rgb.z as f32]));
                }
                tables.extend(seasons.states.iter().flat_map(|state| [state.age, state.exposure]));
                let g = &mut materials[material_index[m] as usize];
                g.a = block;
                g.b = seasons.states.len() as u32;
            }
        }
        // Leaves' textures (`pathtrace::leaf_textured`, `shared::leaf::LeafPattern::load`):
        // the record's place, plus one, in the material's `pad`.
        for (m, material) in flat.materials.iter().enumerate() {
            if let FlatMaterial::Leaf { texture: Some(texture), .. } = material {
                let block = tables.len() as u32;
                tables.extend(texture.record());
                materials[material_index[m] as usize].pad = block + 1;
            }
        }
        // The instances (`pathtrace::instance_record`): each one's map from the kernels' frame
        // into its prototype's space, and its prototype's root.
        let instances_off = tables.len() as u32;
        for i in &flat.instances {
            let into = i.to_world.try_inverse().ok_or("an instance that can't be undone")?
                * crate::na::Affine3::from_matrix_unchecked(crate::na::Matrix4::new_translation(origin));
            let m = into.matrix();
            for row in 0..3 {
                tables.extend((0..4).map(|c| m[(row, c)] as f32));
            }
            tables.push(f32::from_bits(roots[i.prototype as usize]));
            // (`pathtrace::INSTANCE_FIRST`.)
            tables.extend([f32::from_bits(flat.prototype_start[i.prototype as usize]), 0., 0.]);
        }
        // Each torus's and cone's map from the kernels' frame into its space (where it is the
        // unit torus, or the cone of height 1), three rows of four, and its own numbers: a
        // torus's minor radius; a cone's radii and whether it is open (`pathtrace::SHAPE_SIZE`).
        let tori_off = tables.len() as u32;
        for t in &analytic {
            let (to_world, own) = match t {
                Prim::Torus { to_world, minor } => (to_world, [*minor as f32, 0., 0., 0.]),
                Prim::Cone { to_world, base, cap, open } => (to_world, [*base as f32, *cap as f32, if *open { 1. } else { 0. }, 0.]),
                _ => unreachable!(),
            };
            let into = to_world.try_inverse().ok_or("a shape that can't be undone")?
                * crate::na::Affine3::from_matrix_unchecked(crate::na::Matrix4::new_translation(origin));
            let m = into.matrix();
            for row in 0..3 {
                tables.extend((0..4).map(|c| m[(row, c)] as f32));
            }
            tables.extend(own);
        }
        // The bump maps of bumped triangles (`pathtrace::bump_normal`): each its quads a side,
        // the matrix (row by row) that turns its normals into the scene's, then its texels,
        // folded onto the octahedron, 16 bits a coordinate; and each bumped triangle given its
        // map's record.
        let mut bump_records = Vec::with_capacity(flat.bump_maps.len());
        for b in &flat.bump_maps {
            bump_records.push(tables.len() as u32);
            tables.push(f32::from_bits(b.n as u32));
            for row in 0 .. 3 {
                tables.extend((0 .. 3).map(|c| b.to_world[(row, c)] as f32));
            }
            tables.extend(b.texels.iter().map(|t| f32::from_bits(((t[0] as u16 as u32) << 16) | t[1] as u16 as u32)));
        }
        if !bump_records.is_empty() {
            // (In the packed buffer: the kind in the test's second vector's w, n0 the shading's third.)
            let (test, shading) = packed.split_at_mut(count * test_size);
            for (t, sh) in test.chunks(test_size).zip(shading.chunks_mut(shading_size)) {
                if t[1].w as u32 == pathtrace::PRIM_TRIANGLE && sh[2].w as u32 == pathtrace::SMOOTH_BUMPED {
                    sh[2].z = f32::from_bits(bump_records[sh[2].z.to_bits() as usize]);
                }
            }
        }
        // The clusters of leaves cards stand for (`pathtrace::card_leaf`): each its first
        // constituent and how many, how much light its own leaves let through and whether a ray
        // leaving it passes its cards; then the constituents, each its normal (folded onto the
        // octahedron, 16 bits a coordinate), its area and its face.
        let clusters_off = tables.len() as u32;
        let items_off = clusters_off + flat.clusters.len() as u32 * pathtrace::CLUSTER_SIZE;
        let mut first = 0u32;
        for c in &flat.clusters {
            tables.extend([f32::from_bits(items_off + first * pathtrace::CONSTITUENT_SIZE), f32::from_bits(c.items.len() as u32), c.lit as f32, if c.own { 1. } else { 0. }]);
            first += c.items.len() as u32;
        }
        for c in &flat.clusters {
            for k in &c.items {
                let (normal, area) = k.encoded();
                tables.extend([f32::from_bits(((normal[0] as u16 as u32) << 16) | normal[1] as u16 as u32), area as f32, f32::from_bits(k.face)]);
            }
        }
        // Each curve segment's control points (in the kernels' frame), its curve's widths at
        // its start and end and its own range of u, how finely to split it and its kind, and a
        // ribbon's normals at the curve's start and end (`pathtrace::CURVE_SIZE`).
        let curves_off = tables.len() as u32;
        for c in &curves {
            let Prim::Curve { cp, width, u, eps, kind, normals } = c else { unreachable!() };
            for p in cp {
                tables.extend([(p.x - origin.x) as f32, (p.y - origin.y) as f32, (p.z - origin.z) as f32]);
            }
            tables.extend([width[0] as f32, width[1] as f32, u[0], u[1], *eps, *kind as f32, 0., 0.]);
            tables.extend([normals[0][0], normals[0][1], normals[0][2], 0., normals[1][0], normals[1][1], normals[1][2], 0.]);
        }
        let cdf_off = tables.len() as u32;
        let powers: Vec<f64> = (0..flat.emitters.len()).map(|e| flat.emitter_choice.probability(e)).collect();
        tables.extend(cdf(&powers));
        let env_off = tables.len() as u32;
        // The sky as seen from the camera, as the CPU integrators see it from each ray's
        // origin: exact for camera rays, near enough for paths that stay near the camera (from
        // the world's origin, an orbiting camera saw the night side's ground-level sky).
        let viewpoint = crate::environment::viewpoint(s);
        // The map's size: full where the shader reads the light from it, the CPU's where it
        // only chooses directions (`SAMPLING_WIDTH`).
        let per_ray = matches!(s.render.background, crate::scene::Background::Space(_))
            || flat.sky.as_ref().is_some_and(|sky| sky.medium.material_at(Vector3::zeros()).air().is_some());
        let (env_width, env_height, scale) = if per_ray { (SAMPLING_WIDTH, SAMPLING_HEIGHT, 1) } else { (ENV_WIDTH, ENV_HEIGHT, VISIBILITY_SCALE) };
        let texels: Vec<Color> = (0..env_width * env_height).into_par_iter().map(|i| {
            let d = env_direction(i % env_width, i / env_width, env_width, env_height);
            crate::wavefront::integrator::sky_radiance(&Ray { ro: viewpoint, rd: d }, s, flat)
        }).collect();
        for t in &texels {
            tables.extend([t.rgb.x as f32, t.rgb.y as f32, t.rgb.z as f32]);
        }
        // Rows by brightness times sin θ (a row's share of the sphere) times how much of the
        // sky the scene lets through from the camera, as the CPU's `Environment` (so no shadow
        // rays are spent on the ground), then within each row. The visibility is found on a
        // grid of `scale`² texels, the CPU's resolution, for a ray per cell.
        let (vw, vh) = (env_width / scale, env_height / scale);
        let visible: Vec<f64> = (0..vw * vh).into_par_iter().map(|i| {
            let (x, y) = ((i % vw) * scale + scale / 2, (i / vw) * scale + scale / 2);
            crate::environment::visibility(s, &viewpoint, &env_direction(x, y, env_width, env_height))
        }).collect();
        let weight = |x: usize, y: usize| {
            let theta = (y as f64 + 0.5) / env_height as f64 * std::f64::consts::PI;
            let v = visible[(y / scale) * vw + x / scale];
            crate::color::luminance(&texels[y * env_width + x]).max(0.) * theta.sin() * v + 1e-9
        };
        let rows: Vec<f64> = (0..env_height).map(|y| (0..env_width).map(|x| weight(x, y)).sum()).collect();
        let marginal_off = tables.len() as u32;
        tables.extend(cdf(&rows));
        let conditional_off = tables.len() as u32;
        for y in 0..env_height {
            let row: Vec<f64> = (0..env_width).map(|x| weight(x, y)).collect();
            tables.extend(cdf(&row));
        }

        // The sea's waves (`Ocean::export`); `dims.z` says where, plus one.
        // Then its foam (`Foam::export`), which the sea's record says the place of.
        let ocean_off = ocean.map_or(0, |(waves, _)| {
            let object = &flat.shapes[sea.unwrap()].0;
            let at = tables.len();
            tables.extend(waves.export());
            // In the render's frame: where its waves are displaced, and the planet's centre
            // with |c|² - r² (or for a plane, sea level in the centre's y).
            let radius = tables[at + pathtrace::OCEAN_RADIUS as usize] as f64;
            let centre = Vector3::new(0., -radius, 0.) - origin;
            tables[at + pathtrace::OCEAN_CENTRE as usize] -= origin.x as f32;
            tables[at + pathtrace::OCEAN_CENTRE as usize + 1] -= origin.z as f32;
            for k in 0..3 {
                tables[at + pathtrace::OCEAN_PLANET as usize + k] = centre[k] as f32;
            }
            tables[at + pathtrace::OCEAN_EXCESS as usize] = (centre.norm_squared() - radius * radius) as f32;
            if let Some(foam) = object.medium.material_at(Vector3::zeros()).water().and_then(|w| w.foam) {
                tables[at + pathtrace::OCEAN_FOAM as usize] = f32::from_bits((tables.len() - at) as u32);
                tables.extend(foam);
            }
            at as u32 + 1
        });
        let media = media_records(&mut tables, &flat.media, origin);
        // The air: the sky's (for escaping rays), the aerial perspective's, the sun's.
        let sky_air = flat.sky.as_ref().and_then(|sky| sky.medium.material_at(Vector3::zeros()).air());
        let sky_off = sky_air.map_or(pathtrace::NO_AIR, |a| air_record(&mut tables, &a, origin));
        let aerial_off = s.atmosphere.as_ref().map_or(pathtrace::NO_AIR, |a| air_record(&mut tables, &a.export(), origin));
        let sun_off = s.sun.as_ref().and_then(|sun| sun.atmosphere.as_ref()).map_or(pathtrace::NO_AIR, |a| air_record(&mut tables, &a.export(), origin));
        // Space, if it is the background.
        let space_off = match &s.render.background {
            crate::scene::Background::Space(space) => space_record(&mut tables, space),
            _ => pathtrace::NO_AIR,
        };

        let mut flags = 0u32;
        if aerial_off != pathtrace::NO_AIR { flags |= pathtrace::FLAG_AERIAL; }
        // Crepuscular rays: the sun's shadows in the air the camera looks through.
        if aerial_off != pathtrace::NO_AIR && s.sun.is_some() && s.atmosphere.as_ref().is_some_and(|a| a.crepuscular_rays) {
            flags |= pathtrace::FLAG_CREPUSCULAR;
        }
        if s.render.sample_lights { flags |= pathtrace::FLAG_SAMPLE_LIGHTS; }
        if s.environment.is_some() { flags |= pathtrace::FLAG_SAMPLE_ENV; }
        let (sun_dir, sun_irr) = match &s.sun {
            Some(sun) => {
                flags |= pathtrace::FLAG_SUN;
                // Above the air: the shader reddens it at each point (`sun_transmittance`).
                let e = sun.irradiance;
                (v4(&sun.direction, sun.angular_radius.cos() as f32), Vec4::new(e.rgb.x as f32, e.rgb.y as f32, e.rgb.z as f32, sun.angular_radius as f32))
            },
            None => (Vec4::new(0., 1., 0., 1.), Vec4::ZERO),
        };
        let (rr, rr_min) = match s.render.path_termination {
            PathTermination::RussianRoulette { min_depth } => (1, min_depth as f32),
            _ => (0, 0.),
        };
        let params = Params {
            dims: UVec4::new(s.image.width as u32, s.image.height as u32, ocean_off, s.render.max_depth as u32),
            // (The sea is tested with the planes.)
            counts: UVec4::new(flat.prims.len() as u32, (flat.planes.len() + flat.shapes.len()) as u32, flat.emitters.len() as u32, s.lights.len() as u32),
            offs: UVec4::new(emitter_off, cdf_off, env_off, marginal_off),
            offs2: UVec4::new(conditional_off, env_width as u32, env_height as u32, flags),
            misc: Vec4::new(s.render.regularise as f32, s.black_threshold as f32, s.render.shadow_bias as f32, rr_min),
            sun_dir,
            sun_irr,
            seed: UVec4::new(s.render.seed as u32, rr, 0, 1),
            air: UVec4::new(sky_off, aerial_off, sun_off, space_off),
            // (A glitter probe finds the sun's glitter on water the kernels shade: `host_kernels`.)
            media: UVec4::new(media, flat.media.len() as u32, match (&s.sea, sea, kernels.iter().any(|k| k.is_some())) {
                (Some(glitter), Some(_), true) => (glitter.roughness as f32).to_bits(),
                _ => 0,
            }, sobol_off),
            origin: v4(origin, 0.),
            // A vertex's shadow rays (`pathtrace::trace_shadows`): every point light, the sun's
            // octaves (the Oz approximation's in a medium that takes it), an area light, the sky.
            // (And the prototypes' triangles, which follow every other primitive, and where the
            // instances are in `tables`.)
            shadows: UVec4::new(s.lights.len() as u32 + flat.media.iter().filter_map(|m| m.oz.map(|o| o.octaves)).max().unwrap_or(1).max(1) + 2, prototype_prims as u32, instances_off, tori_off),
            cards: UVec4::new(clusters_off, flat.clusters.len() as u32, curves_off, 0),
        };
        Ok(Buffers { params, prims: std::sync::Arc::new(packed), nodes, materials, lights, tables, hosts: hosts > 0, host_shapes, unported, origin: *origin, wide: Default::default() })
    }
}

/// Camera rays for sample `k` of every pixel, in the frame about `origin`.
pub fn camera_rays(s: &Scene, k: usize, origin: &Vector3<f64>) -> Vec<GpuRay> {
    camera_rays_for(s, &vec![Some(k as u32); s.image.width * s.image.height], origin)
}

/// The image's pixel `index` (as the renderer numbers them, rows up from the bottom) by its
/// place in the whole frame, which numbers its rays and random streams (`camera_ray`).
pub fn frame_pixel(s: &Scene, index: usize) -> usize {
    s.image.in_frame(index % s.image.width, index / s.image.width).2
}

/// The camera ray of each pixel's sample `samples[pixel]`; a dead ray (as one the lens
/// stops) for a pixel that takes none.
pub fn camera_rays_for(s: &Scene, samples: &[Option<u32>], origin: &Vector3<f64>) -> Vec<GpuRay> {
    (0..s.image.width * s.image.height).into_par_iter().map(|index| match samples[index] {
        Some(k) => camera_ray(s, index, k as usize, origin),
        None => GpuRay::zeroed(),
    }).collect()
}

/// With motion blur, the time of pixel `index`'s sample `k` (`motion`): the third dimension of
/// its camera ray's Sobol' point, after the filter's two, so stratified over its samples. The
/// host sets it for whatever it does for the sample's path (`motion::begin_sample`): its
/// shapes' intersections, its vertices.
pub fn sample_time(s: &Scene, index: usize, k: usize) -> f64 {
    let mut sampler = crate::sobol::SampleState::new(crate::sobol::hash(s.render.seed, index as u64), k as u32);
    sampler.next();
    sampler.next();
    s.render.shutter.time(sampler.next())
}

/// In spectral mode, the wavelengths of pixel `index`'s sample `k` (`spectrum`): from the
/// fourth dimension of its camera ray's Sobol' point, after the filter's and the time's.
pub fn sample_wavelengths(s: &Scene, index: usize, k: usize) -> crate::spectrum::Wavelengths {
    let mut sampler = crate::sobol::SampleState::new(crate::sobol::hash(s.render.seed, index as u64), k as u32);
    for _ in 0..3 {
        sampler.next();
    }
    crate::spectrum::Wavelengths::sample_visible(sampler.next())
}

/// Pixel `index`'s camera ray for its sample `k` (zero if the lens stops it). `index` is the
/// pixel's place in the whole frame (`ImageOpts::in_frame`), which is the image's unless it is
/// cropped: a cropped pixel's rays and numbers are the frame's pixel's.
pub fn camera_ray(s: &Scene, index: usize, k: usize, origin: &Vector3<f64>) -> GpuRay {
    let (w, h) = (s.image.frame.width, s.image.frame.height);
    let (x, y) = (index % w, index / w);
    let stream = k as u64 * (w * h) as u64 + index as u64;
    crate::geometry::seed_rand(s.render.seed ^ 0x5bd1_e995, stream);
    let mut sampler = crate::sobol::SampleState::new(crate::sobol::hash(s.render.seed, index as u64), k as u32);
    let ((fx, wx), (fy, wy)) = (s.render.filter.sample_weighted(sampler.next()), s.render.filter.sample_weighted(sampler.next()));
    // (A moving camera, at the sample's time.)
    if s.render.motion {
        crate::motion::begin_sample(sample_time(s, index, k));
    }
    match s.camera.get_ray_weighted(x as f64 / w as f64, y as f64 / h as f64, (0.5 + fx) / w as f64, (0.5 + fy) / h as f64) {
        // d.w: the sample's number plus one, for `pathtrace::start_paths`.
        Some((ray, weight)) => GpuRay { o: v4(&(ray.ro - origin), (weight * wx * wy) as f32), d: v4(&ray.rd.normalize(), (k + 1) as f32) },
        None => GpuRay::zeroed(),
    }
}

#[cfg(test)]
mod measure {
    use std::cell::Cell;

    /// A medium that counts what a walk asks of it.
    struct Counting<'a, F: shared::Real, M: shared::media::Medium<F>> {
        medium: &'a M,
        densities: Cell<u64>,
        bounds: Cell<u64>,
        short: Cell<u64>,
        marker: std::marker::PhantomData<F>,
    }

    impl<F: shared::Real, M: shared::media::Medium<F>> shared::media::Medium<F> for Counting<'_, F, M> {
        fn density(&self, x: F, y: F, z: F) -> F {
            self.densities.set(self.densities.get() + 1);
            self.medium.density(x, y, z)
        }
        fn bound(&self) -> F { self.medium.bound() }
        fn majorant_from(&self, x: F, y: F, z: F, dx: F, dy: F, dz: F) -> (F, F) {
            self.bounds.set(self.bounds.get() + 1);
            let (m, l) = self.medium.majorant_from(x, y, z, dx, dy, dz);
            if l < F::of(1) { self.short.set(self.short.get() + 1); }
            (m, l)
        }
    }

    struct Tables64<'a>(&'a [f32]);
    impl shared::Tables<f64> for Tables64<'_> {
        fn value(&self, i: u32) -> f64 { self.0[i as usize] as f64 }
        fn index(&self, i: u32) -> u32 { self.0[i as usize] as u32 }
    }
    struct Rng(crate::geometry::Pcg32);
    impl shared::Random<f32> for Rng { fn next(&mut self) -> f32 { (self.0.next_f64() as f32).min(0.999_999_9) } }
    impl shared::Random<f64> for Rng { fn next(&mut self) -> f64 { self.0.next_f64() } }

    /// A medium that records, for each density asked of it, the bound it was asked under.
    struct Efficiency<'a, M: shared::media::Medium<f32>> {
        medium: &'a M,
        bound: Cell<f32>,
        densities: Cell<u64>,
        clear: Cell<u64>,
        ratio: Cell<f64>,
        bounds: Cell<u64>,
    }

    impl<M: shared::media::Medium<f32>> shared::media::Medium<f32> for Efficiency<'_, M> {
        fn density(&self, x: f32, y: f32, z: f32) -> f32 {
            let d = self.medium.density(x, y, z);
            self.densities.set(self.densities.get() + 1);
            if d <= 0. { self.clear.set(self.clear.get() + 1); }
            if self.bound.get() > 0. { self.ratio.set(self.ratio.get() + (d / self.bound.get()) as f64); }
            d
        }
        fn bound(&self) -> f32 { self.medium.bound() }
        fn majorant_from(&self, x: f32, y: f32, z: f32, dx: f32, dy: f32, dz: f32) -> (f32, f32) {
            self.majorant_along(x, y, z, dx, dy, dz, true)
        }
        fn majorant_along(&self, x: f32, y: f32, z: f32, dx: f32, dy: f32, dz: f32, sampled: bool) -> (f32, f32) {
            self.bounds.set(self.bounds.get() + 1);
            let (m, l) = self.medium.majorant_along(x, y, z, dx, dy, dz, sampled);
            self.bound.set(m);
            (m, l)
        }
    }

    /// A trial majorant grid over a medium's box: each cell the most density found at a
    /// lattice of points in it and about it, spread to its neighbours and times a margin (not
    /// a proof of a bound: `violations` counts where it isn't one).
    struct Gridded<'a, M: shared::media::Medium<f32>> {
        medium: &'a M,
        lo: pathtrace::glam::Vec3,
        cell: pathtrace::glam::Vec3,
        n: [usize; 3],
        cells: Vec<f32>,
        violations: Cell<u64>,
        last: Cell<f32>,
    }

    impl<'a, M: shared::media::Medium<f32> + Sync> Gridded<'a, M> {
        fn new(medium: &'a M, lo: pathtrace::glam::Vec3, hi: pathtrace::glam::Vec3, n: [usize; 3], lattice: usize, margin: f32) -> Gridded<'a, M> {
            let cell = (hi - lo) / pathtrace::glam::Vec3::new(n[0] as f32, n[1] as f32, n[2] as f32);
            use rayon::prelude::*;
            let sampled: Vec<f32> = (0..n[0] * n[1] * n[2]).into_par_iter().map(|c| {
                let (i, j, k) = (c % n[0], (c / n[0]) % n[1], c / (n[0] * n[1]));
                let mut m = 0f32;
                for a in 0..=lattice { for b in 0..=lattice { for e in 0..=lattice {
                    let f = pathtrace::glam::Vec3::new((i as f32 + a as f32 / lattice as f32), (j as f32 + b as f32 / lattice as f32), (k as f32 + e as f32 / lattice as f32));
                    let p = lo + f * cell;
                    m = m.max(medium.density(p.x, p.y, p.z));
                }}}
                m
            }).collect();
            let mut cells = vec![0f32; sampled.len()];
            for k in 0..n[2] { for j in 0..n[1] { for i in 0..n[0] {
                let mut m = 0f32;
                let spread = std::env::var("RAYS_GRID_SPREAD").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(1);
                for dk in -spread..=spread { for dj in -spread..=spread { for di in -spread..=spread {
                    let (a, b, c) = (i as i64 + di, j as i64 + dj, k as i64 + dk);
                    if a >= 0 && b >= 0 && c >= 0 && (a as usize) < n[0] && (b as usize) < n[1] && (c as usize) < n[2] {
                        m = m.max(sampled[(c as usize * n[1] + b as usize) * n[0] + a as usize]);
                    }
                }}}
                cells[(k * n[1] + j) * n[0] + i] = (m * margin).min(medium.bound());
            }}}
            Gridded { medium, lo, cell, n, cells, violations: Cell::new(0), last: Cell::new(0.) }
        }
    }

    impl<M: shared::media::Medium<f32>> shared::media::Medium<f32> for Gridded<'_, M> {
        fn density(&self, x: f32, y: f32, z: f32) -> f32 {
            let d = self.medium.density(x, y, z);
            if d > self.last.get() * 1.0001 { self.violations.set(self.violations.get() + 1); }
            d
        }
        fn bound(&self) -> f32 { self.medium.bound() }
        fn majorant_from(&self, x: f32, y: f32, z: f32, dx: f32, dy: f32, dz: f32) -> (f32, f32) {
            let (m0, l0) = self.medium.majorant_from(x, y, z, dx, dy, dz);
            let p = (pathtrace::glam::Vec3::new(x, y, z) - self.lo) / self.cell;
            let (i, j, k) = (p.x.floor() as i64, p.y.floor() as i64, p.z.floor() as i64);
            if i < 0 || j < 0 || k < 0 || i as usize >= self.n[0] || j as usize >= self.n[1] || k as usize >= self.n[2] {
                self.last.set(m0);
                return (m0, l0);
            }
            let m = self.cells[(k as usize * self.n[1] + j as usize) * self.n[0] + i as usize].min(m0);
            // To the cell's exit along the ray.
            let exit = |f: f32, d: f32, size: f32| if d > 0. { (f.floor() + 1. - f) * size / d } else if d < 0. { (f - f.floor()) * size / -d } else { f32::INFINITY };
            let l = exit(p.x, dx, self.cell.x).min(exit(p.y, dy, self.cell.y)).min(exit(p.z, dz, self.cell.z)).max(1e-3);
            self.last.set(m);
            (m, l.min(l0))
        }
    }

    /// Where the cloud scenes' walks spend their densities (`RAYS_SCENES`, comma-separated, or
    /// the cloud scenes in demo/scenes): each scene's media, laid out as the kernels have them,
    /// walked by the kernels' own walks along the scene's camera rays to a collision (delta
    /// tracking, as `intersect` does), and from each collision a ray to the sun (ratio tracking,
    /// as `shade`'s shadow rays): densities a ray, the share asked in clear air (density 0, a
    /// lookup that bought nothing), and the mean of density / bound where asked (delta
    /// tracking's efficiency: 1 if the bound were the density). Run with `--ignored
    /// --nocapture`.
    #[test]
    #[ignore]
    fn measure_cloud_walks() {
        use crate::scenefile::{Overrides, SceneFile};
        let names = std::env::var("RAYS_SCENES").unwrap_or("benard-altocumulus,altocumulus-castellanus,altocumulus-undulatus,cirrocumulus,mammatus,cumulonimbus,hogan-kew-cirrus,stratocumulus,snow-showers".into());
        println!("{:<26} {:>8} {:>10} {:>8} {:>8} {:>10} {:>8} {:>8}  {}", "scene: medium", "rays", "dens/ray", "clear", "d/bound", "shadow d/r", "clear", "d/bound", "kind");
        for name in names.split(',') {
            let s = SceneFile::from_file(&format!("demo/scenes/{}.json", name), &Overrides { width: Some(48), height: Some(30), seed: None });
            let Ok(flat) = crate::wavefront::flat::FlatScene::build(&s) else { println!("{}: not the kernels'", name); continue };
            let b = super::Buffers::build(&s, &flat).unwrap();
            let tables = &b.tables;
            let origin = pathtrace::glam::Vec3::new(b.params.origin.x, b.params.origin.y, b.params.origin.z);
            let sun = pathtrace::glam::Vec3::new(b.params.sun_dir.x, b.params.sun_dir.y, b.params.sun_dir.z);
            for m in 0..b.params.media.y {
                let base = b.params.media.x + m * pathtrace::MEDIUM_SIZE;
                let medium = pathtrace::load_medium(tables, base);
                let kind = ["constant", "nubis", "altocumulus", "cirrus", "rain", "mammatus", "cumulonimbus"].get(medium.kind as usize).copied().unwrap_or("?");
                let lo = pathtrace::glam::Vec3::new(tables[(base + 1) as usize], tables[(base + 2) as usize], tables[(base + 3) as usize]);
                let hi = pathtrace::glam::Vec3::new(tables[(base + 4) as usize], tables[(base + 5) as usize], tables[(base + 6) as usize]);
                let span = |o: pathtrace::glam::Vec3, d: pathtrace::glam::Vec3| {
                    let inv = pathtrace::glam::Vec3::ONE / d;
                    let (p, q) = ((lo - o) * inv, (hi - o) * inv);
                    let (near, far) = (p.min(q).max_element().max(0.), p.max(q).min_element());
                    (near, far.min(1e7))
                };
                let primary = Efficiency { medium: &medium, bound: Cell::new(0.), densities: Cell::new(0), clear: Cell::new(0), ratio: Cell::new(0.), bounds: Cell::new(0) };
                let shadow = Efficiency { medium: &medium, bound: Cell::new(0.), densities: Cell::new(0), clear: Cell::new(0), ratio: Cell::new(0.), bounds: Cell::new(0) };
                let (mut rays, mut shadows) = (0u64, 0u64);
                let (w, h) = (s.image.width, s.image.height);
                let start = std::time::Instant::now();
                for index in 0..w * h {
                    for k in 0..4 {
                        let ray = super::camera_ray(&s, index, k, &b.origin);
                        if ray.d.w < 0.5 { continue }
                        let (o, d) = (ray.o.truncate(), ray.d.truncate());
                        let (near, far) = span(o, d);
                        if near >= far { continue }
                        rays += 1;
                        let mut rng = Rng(crate::geometry::Pcg32::new(5, (index * 4 + k) as u64));
                        let wo = o + origin;
                        let Some(t) = shared::media::delta_track(&primary, (wo.x, wo.y, wo.z), (d.x, d.y, d.z), near, far, 1., &mut rng) else { continue };
                        // From the collision towards the sun, through the rest of the box.
                        let x = o + d * t;
                        let (_, out) = span(x, sun);
                        if out > 0. && b.params.offs2.w & pathtrace::FLAG_SUN != 0 {
                            shadows += 1;
                            let wx = x + origin;
                            shared::media::ratio_track(&shadow, (wx.x, wx.y, wx.z), (sun.x, sun.y, sun.z), 0., out, 0., 1., 1., &mut rng);
                        }
                    }
                }
                // The same rays through a trial majorant grid (`RAYS_GRID`: cells along the box's
                // longest side; 0 for none).
                let cells_long: usize = std::env::var("RAYS_GRID").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
                if cells_long > 0 {
                    let wlo = lo + origin;
                    let ext = hi - lo;
                    let unit = ext.max_element() / cells_long as f32;
                    let flat: f32 = std::env::var("RAYS_GRID_FLAT").ok().and_then(|v| v.parse().ok()).unwrap_or(1.);
                    let n = [((ext.x / unit).ceil() as usize).max(1), ((ext.y * flat / unit).ceil() as usize).clamp(1, 96), ((ext.z / unit).ceil() as usize).max(1)];
                    let built = std::time::Instant::now();
                    let margin: f32 = std::env::var("RAYS_GRID_MARGIN").ok().and_then(|v| v.parse().ok()).unwrap_or(2.);
                    let grid = Gridded::new(&medium, wlo, wlo + ext, n, 3, margin);
                    let build = built.elapsed().as_secs_f64();
                    let g = Efficiency { medium: &grid, bound: Cell::new(0.), densities: Cell::new(0), clear: Cell::new(0), ratio: Cell::new(0.), bounds: Cell::new(0) };
                    let mut grays = 0u64;
                    for index in 0..w * h {
                        for k in 0..4 {
                            let ray = super::camera_ray(&s, index, k, &b.origin);
                            if ray.d.w < 0.5 { continue }
                            let (o, d) = (ray.o.truncate(), ray.d.truncate());
                            let (near, far) = span(o, d);
                            if near >= far { continue }
                            grays += 1;
                            let mut rng = Rng(crate::geometry::Pcg32::new(5, (index * 4 + k) as u64));
                            let wo = o + origin;
                            shared::media::delta_track(&g, (wo.x, wo.y, wo.z), (d.x, d.y, d.z), near, far, 1., &mut rng);
                        }
                    }
                    println!("    grid {:?}: build {:.1} s, {:.1} densities a ray, {:.0}% clear, d/bound {:.3}; {} of {} densities above the grid's bound",
                        n, build, g.densities.get() as f64 / grays.max(1) as f64, 100. * g.clear.get() as f64 / g.densities.get().max(1) as f64,
                        if g.densities.get() > 0 { g.ratio.get() / g.densities.get() as f64 } else { 0. }, grid.violations.get(), g.densities.get());
                }
                let per = |v: u64, n: u64| if n > 0 { v as f64 / n as f64 } else { 0. };
                let share = |e: &Efficiency<_>| per(e.clear.get(), e.densities.get()) * 100.;
                let eff = |e: &Efficiency<_>| if e.densities.get() > 0 { e.ratio.get() / e.densities.get() as f64 } else { 0. };
                println!("{:<26} {:>8} {:>10.1} {:>7.0}% {:>8.3} {:>10.1} {:>7.0}% {:>8.3}  {} ({:.1} s; bounds a ray {:.1}, a shadow ray {:.1})", format!("{}: {}", name, m), rays,
                    per(primary.densities.get(), rays), share(&primary), eff(&primary),
                    per(shadow.densities.get(), shadows), share(&shadow), eff(&shadow), kind, start.elapsed().as_secs_f64(),
                    per(primary.bounds.get(), rays), per(shadow.bounds.get(), shadows));
            }
        }
    }

    /// How well each of the demo's clouds' majorant grids bounds its density
    /// (`super::majorant_grid`): at two million random points of its box, how many exceed
    /// their cell's bound, by how much at most, and how many are in a cell the grid holds
    /// empty (`GRID_EMPTY`; `RAYS_SCENES` names the scenes).
    #[test]
    #[ignore]
    fn measure_majorant_grids() {
        use crate::scenefile::{Overrides, SceneFile};
        use shared::media::Medium;
        let names = std::env::var("RAYS_SCENES").unwrap_or("benard-altocumulus,altocumulus-castellanus,altocumulus-undulatus,cirrocumulus,mammatus,cumulonimbus,hogan-kew-cirrus,stratocumulus,snow-showers".into());
        for name in names.split(',') {
            let s = SceneFile::from_file(&format!("demo/scenes/{}.json", name), &Overrides { width: Some(16), height: Some(10), seed: None });
            let Ok(flat) = crate::wavefront::flat::FlatScene::build(&s) else { println!("{}: not the kernels'", name); continue };
            let b = super::Buffers::build(&s, &flat).unwrap();
            for (k, m) in flat.media.iter().enumerate() {
                let base = b.params.media.x + k as u32 * pathtrace::MEDIUM_SIZE;
                let started = std::time::Instant::now();
                let Some((lo, ext, n, size, cells)) = super::majorant_cells(&b.tables, base, &m.bounds) else { continue };
                let built = started.elapsed().as_secs_f64();
                let medium = pathtrace::load_medium(&b.tables, base);
                let (mut over, mut worst, mut empty) = (0usize, 0f32, 0usize);
                let mut rng = crate::geometry::Pcg32::new(7, k as u64);
                let tries = 2_000_000;
                for _ in 0..tries {
                    let u = crate::na::Vector3::new(rng.next_f64(), rng.next_f64(), rng.next_f64());
                    let p = lo + ext.component_mul(&u);
                    let d = medium.density(p.x as f32, p.y as f32, p.z as f32);
                    let c = |a: usize| (((p[a] - lo[a]) / size[a]) as usize).min(n[a] - 1);
                    let bound = cells[c(0) + n[0] * (c(1) + n[1] * c(2))];
                    if d > bound {
                        over += 1;
                        worst = worst.max(d / bound);
                        if bound <= medium.bound() * super::GRID_EMPTY { empty += 1 }
                    }
                }
                let occupied = cells.iter().filter(|&&c| c > 0.).count();
                println!("{}: {}: {:?} cells of {:.0} x {:.0} x {:.0} m, {:.1}% occupied, built in {:.1} s: {} of {} points over their bound (by {:.2} at most), {} in empty cells",
                    name, k, n, size.x, size.y, size.z, 100. * occupied as f64 / cells.len() as f64, built, over, tries, worst, empty);
            }
        }
    }

    /// The walk to a first collision along a cloud scene's own camera rays (`RAYS_SCENE`), as
    /// the kernels walk it and as f64 would the same layer: what each asks of the medium.
    #[test]
    #[ignore]
    fn measure_camera_walks() {
        use crate::wavefront::flat::FlatScene;
        use shared::media::OnPlanet;
        let file = std::env::var("RAYS_SCENE").unwrap_or("demo/scenes/nubis-clouds.json".into());
        let s = crate::scenefile::SceneFile::from_file(&file, &crate::scenefile::Overrides { width: Some(80), height: Some(50), seed: None });
        let flat = FlatScene::build(&s).unwrap();
        let b = super::Buffers::build(&s, &flat).unwrap();
        let medium = &flat.media[0];
        let crate::volume::FieldExport::Nubis { record, radius } = &medium.field else { panic!("a Nubis layer") };
        let base = b.params.media.x;
        let kernel = pathtrace::load_medium(&b.tables, base);
        let f32s = pathtrace::load_nubis(record, 0);
        let (r, w) = (&f32s.recipe, &f32s.weather);
        let f64s = shared::clouds::NubisField::<f64> {
            recipe: shared::clouds::Nubis { base: r.base as f64, top: r.top as f64, coverage: r.coverage as f64, cloud_type: r.cloud_type as f64,
                shape_size: r.shape_size as f64, detail_size: r.detail_size as f64, erosion: r.erosion as f64, perm: r.perm, worley: r.worley },
            max_density: f32s.max_density as f64,
            weather: shared::clouds::WeatherGrid { x: w.x as f64, z: w.z as f64, texel: w.texel as f64, n: w.n, corners: w.corners, maxima: w.maxima },
        };
        let t64 = Tables64(record);
        let m64 = shared::clouds::NubisMedium(&f64s, &t64);
        let p64 = OnPlanet { radius: *radius, medium: &m64 };
        let c32 = Counting { medium: &kernel, densities: Cell::new(0), bounds: Cell::new(0), short: Cell::new(0), marker: std::marker::PhantomData };
        let c64 = Counting { medium: &p64, densities: Cell::new(0), bounds: Cell::new(0), short: Cell::new(0), marker: std::marker::PhantomData };
        let (mut n, mut hits32, mut hits64, mut length) = (0u64, 0u64, 0u64, 0f64);
        let (mut us32, mut us64) = (0f64, 0f64);
        let mut per_ray = Vec::new();
        for index in 0..s.image.width * s.image.height {
            let ray = super::camera_ray(&s, index, 0, &crate::na::Vector3::zeros());
            if ray.d.w < 0.5 { continue; }
            let (o, d) = (crate::na::Vector3::new(ray.o.x as f64, ray.o.y as f64, ray.o.z as f64), crate::na::Vector3::new(ray.d.x as f64, ray.d.y as f64, ray.d.z as f64));
            let inv = crate::na::Vector3::new(1. / d.x, 1. / d.y, 1. / d.z);
            let Some((near, far)) = medium.bounds.entry_exit(&o, &inv) else { continue };
            let near = near.max(0.);
            if near >= far { continue; }
            n += 1;
            length += far - near;
            if std::env::var("RAYS_TRACE_WALK").is_ok_and(|v| v.parse::<usize>() == Ok(index)) {
                use shared::media::Medium;
                let (o32, d32) = ((o.x as f32, o.y as f32, o.z as f32), (d.x as f32, d.y as f32, d.z as f32));
                let (mut t, mut shown) = (near as f32, 0);
                while t < far as f32 && shown < 40 {
                    let p = (o32.0 + d32.0 * t, o32.1 + d32.1 * t, o32.2 + d32.2 * t);
                    let (m, l) = kernel.majorant_from(p.0, p.1, p.2, d32.0, d32.1, d32.2);
                    let q = shared::media::planet_local(*radius as f32, p.0, p.1, p.2);
                    if l < 1. {
                        println!("t {:.4}: bound {} for {:e} m; local ({:.4}, {:.4}, {:.4}); texel coords ({:.5}, {:.5})", t, m, l, q.0, q.1, q.2, (q.0 - w.x) / w.texel, (q.2 - w.z) / w.texel);
                        shown += 1;
                    }
                    t = (t + l.max(t.abs().max(1.) * 1e-6)).min(far as f32);
                }
                println!("ray {}: from {:?} along {:?}, box {:.1} to {:.1}; layer {} to {}", index, o32, d32, near, far, r.base, r.top);
            }
            let (mut a, mut c) = (Rng(crate::geometry::Pcg32::new(7, index as u64)), Rng(crate::geometry::Pcg32::new(7, index as u64)));
            let start = std::time::Instant::now();
            hits32 += shared::media::delta_track(&c32, (o.x as f32, o.y as f32, o.z as f32), (d.x as f32, d.y as f32, d.z as f32), near as f32, far as f32, 1., &mut a).is_some() as u64;
            us32 += start.elapsed().as_secs_f64() * 1e6;
            let start = std::time::Instant::now();
            hits64 += shared::media::delta_track(&c64, (o.x, o.y, o.z), (d.x, d.y, d.z), near, far, 1., &mut c).is_some() as u64;
            us64 += start.elapsed().as_secs_f64() * 1e6;
            per_ray.push((c32.short.get(), index));
        }
        let mut last = 0;
        let mut by_ray: Vec<(u64, usize)> = per_ray.iter().map(|&(total, i)| { let d = total - last; last = total; (d, i) }).collect();
        by_ray.sort();
        // (`RAYS_TRACE_WALK=<ray>` prints such a ray's short steps: how a stall is found.)
        println!("most steps under a metre, and the ray: {:?}; {} rays with over 100", by_ray.iter().rev().take(5).collect::<Vec<_>>(), by_ray.iter().filter(|r| r.0 > 100).count());
        let per = |v: u64| v as f64 / n as f64;
        println!("{} rays through the box, {:.0} m of it each on average; radius {:e}", n, length / n as f64, radius);
        println!("f32 (the kernel's medium): {:.1} bounds ({:.1} under a metre), {:.1} densities, {:.0}% collide, {:.1} us a ray", per(c32.bounds.get()), per(c32.short.get()), per(c32.densities.get()), 100. * per(hits32), us32 / n as f64);
        println!("f64 (the same layer):      {:.1} bounds ({:.1} under a metre), {:.1} densities, {:.0}% collide, {:.1} us a ray", per(c64.bounds.get()), per(c64.short.get()), per(c64.densities.get()), 100. * per(hits64), us64 / n as f64);
    }

    /// How many steps a walk through a Nubis layer round the planet takes at f32, as the
    /// kernels walk it, against f64, as the renderer does: the same layer, the same rays.
    #[test]
    #[ignore]
    fn measure_walks() {
        use crate::procedural::nubis_clouds::NubisCloudLayer;
        use shared::media::{Medium, OnPlanet};
        let mut layer = NubisCloudLayer::new(1500., 3000., crate::na::Vector2::new(0., 0.), 80000., 4);
        (layer.coverage, layer.max_density) = (0.55, 0.03);
        let record = layer.export();
        let f32s = pathtrace::load_nubis(&record, 0);
        let (r, w) = (&f32s.recipe, &f32s.weather);
        let f64s = shared::clouds::NubisField::<f64> {
            recipe: shared::clouds::Nubis { base: r.base as f64, top: r.top as f64, coverage: r.coverage as f64, cloud_type: r.cloud_type as f64,
                shape_size: r.shape_size as f64, detail_size: r.detail_size as f64, erosion: r.erosion as f64, perm: r.perm, worley: r.worley },
            max_density: f32s.max_density as f64,
            weather: shared::clouds::WeatherGrid { x: w.x as f64, z: w.z as f64, texel: w.texel as f64, n: w.n, corners: w.corners, maxima: w.maxima },
        };
        let (t32, t64) = (pathtrace::FloatTables(&record), Tables64(&record));
        let (m32, m64) = (shared::clouds::NubisMedium(&f32s, &t32), shared::clouds::NubisMedium(&f64s, &t64));
        for radius in [0f64, 6.36e6] {
            let (p32, p64) = (OnPlanet { radius: radius as f32, medium: &m32 }, OnPlanet { radius, medium: &m64 });
            let c32 = Counting { medium: &p32, densities: Cell::new(0), bounds: Cell::new(0), short: Cell::new(0), marker: std::marker::PhantomData };
            let c64 = Counting { medium: &p64, densities: Cell::new(0), bounds: Cell::new(0), short: Cell::new(0), marker: std::marker::PhantomData };
            let f32flat = Counting { medium: &m32, densities: Cell::new(0), bounds: Cell::new(0), short: Cell::new(0), marker: std::marker::PhantomData };
            let f64flat = Counting { medium: &m64, densities: Cell::new(0), bounds: Cell::new(0), short: Cell::new(0), marker: std::marker::PhantomData };
            let mut rng = crate::geometry::Pcg32::new(3, 0);
            let n = 20_000;
            let (mut through32, mut through64) = (0f64, 0f64);
            for i in 0..n {
                // From the ground up through the layer, near and far, and along it.
                let o = (rng.next_f64() * 60000. - 30000., 2., rng.next_f64() * 60000. - 30000.);
                let d = crate::na::Vector3::new(rng.next_f64() - 0.5, 0.02 + rng.next_f64() * 0.6, rng.next_f64() - 0.5).normalize();
                let (mut a, mut b) = (Rng(crate::geometry::Pcg32::new(7, i)), Rng(crate::geometry::Pcg32::new(7, i)));
                let far = 3000. / d.y;
                if radius > 0. {
                    through32 += shared::media::ratio_track(&c32, (o.0 as f32, o.1 as f32, o.2 as f32), (d.x as f32, d.y as f32, d.z as f32), 0., far as f32, 0., 1., 1., &mut a).unwrap_or(0.) as f64;
                    through64 += shared::media::ratio_track(&c64, o, (d.x, d.y, d.z), 0., far, 0., 1., 1., &mut b).unwrap_or(0.);
                } else {
                    through32 += shared::media::ratio_track(&f32flat, (o.0 as f32, o.1 as f32, o.2 as f32), (d.x as f32, d.y as f32, d.z as f32), 0., far as f32, 0., 1., 1., &mut a).unwrap_or(0.) as f64;
                    through64 += shared::media::ratio_track(&f64flat, o, (d.x, d.y, d.z), 0., far, 0., 1., 1., &mut b).unwrap_or(0.);
                }
            }
            let (x, y) = if radius > 0. { ((c32.bounds.get(), c32.densities.get(), c32.short.get()), (c64.bounds.get(), c64.densities.get(), c64.short.get())) }
                else { ((f32flat.bounds.get(), f32flat.densities.get(), f32flat.short.get()), (f64flat.bounds.get(), f64flat.densities.get(), f64flat.short.get())) };
            // And the time of each, uncounted.
            let time = |f: &mut dyn FnMut(u64) -> f64| {
                let start = std::time::Instant::now();
                let sum: f64 = (0..2000).map(|i| f(i)).sum();
                (start.elapsed().as_secs_f64() * 1e6 / 2000., sum)
            };
            let ray = |i: u64| {
                let mut rng = crate::geometry::Pcg32::new(11, i);
                let o = (rng.next_f64() * 60000. - 30000., 2., rng.next_f64() * 60000. - 30000.);
                (o, crate::na::Vector3::new(rng.next_f64() - 0.5, 0.02 + rng.next_f64() * 0.6, rng.next_f64() - 0.5).normalize())
            };
            let (us32, _) = time(&mut |i| {
                let (o, d) = ray(i);
                let mut a = Rng(crate::geometry::Pcg32::new(7, i));
                let (o, d, far) = ((o.0 as f32, o.1 as f32, o.2 as f32), (d.x as f32, d.y as f32, d.z as f32), (3000. / d.y) as f32);
                (if radius > 0. { shared::media::ratio_track(&p32, o, d, 0., far, 0., 1., 1., &mut a) } else { shared::media::ratio_track(&m32, o, d, 0., far, 0., 1., 1., &mut a) }).unwrap_or(0.) as f64
            });
            let (us64, _) = time(&mut |i| {
                let (o, d) = ray(i);
                let mut b = Rng(crate::geometry::Pcg32::new(7, i));
                (if radius > 0. { shared::media::ratio_track(&p64, o, (d.x, d.y, d.z), 0., 3000. / d.y, 0., 1., 1., &mut b) } else { shared::media::ratio_track(&m64, o, (d.x, d.y, d.z), 0., 3000. / d.y, 0., 1., 1., &mut b) }).unwrap_or(0.)
            });
            println!("radius {:e}: {:.1} us a ray at f32, {:.1} at f64", radius, us32, us64);
            println!("radius {:e}: a ray, f32: {:.1} bounds ({:.1} under a metre), {:.1} densities, through {:.4}; f64: {:.1} bounds ({:.1} under a metre), {:.1} densities, through {:.4}",
                radius, x.0 as f64 / n as f64, x.2 as f64 / n as f64, x.1 as f64 / n as f64, through32 / n as f64, y.0 as f64 / n as f64, y.2 as f64 / n as f64, y.1 as f64 / n as f64, through64 / n as f64);
        }
    }

    /// Perlin's noise at `N` points at once, a lane each: `shared::noise::perlin`'s operations
    /// in its order, lane by lane (so each lane's result is the scalar one's to the bit), the
    /// table read a lane at a time and the arithmetic written as loops over the lanes for the
    /// compiler to turn into vector instructions. A prototype, to measure what lanes are worth.
    fn perlin_lanes<const N: usize>(tables: &[f32], perm: u32, x: [f32; N], y: [f32; N], z: [f32; N]) -> [f32; N] {
        let p = |i: u32| tables[(perm + i) as usize] as u32;
        let fade = |t: f32| t * t * t * (t * (t * 6. - 15.) + 10.);
        let (mut fx, mut fy, mut fz) = ([0f32; N], [0f32; N], [0f32; N]);
        let mut hash = [[0u32; N]; 8];
        for l in 0..N {
            let (x0, y0, z0) = (x[l].floor(), y[l].floor(), z[l].floor());
            let (xi, yi, zi) = ((x0 as i32 & 255) as u32, (y0 as i32 & 255) as u32, (z0 as i32 & 255) as u32);
            (fx[l], fy[l], fz[l]) = (x[l] - x0, y[l] - y0, z[l] - z0);
            let a = p(xi) + yi;
            let (aa, ab) = (p(a) + zi, p(a + 1) + zi);
            let b = p(xi + 1) + yi;
            let (ba, bb) = (p(b) + zi, p(b + 1) + zi);
            for (k, h) in [p(aa), p(ba), p(ab), p(bb), p(aa + 1), p(ba + 1), p(ab + 1), p(bb + 1)].into_iter().enumerate() {
                hash[k][l] = h % 12;
            }
        }
        // The eight corners' gradients, then the blend: all lanes at once.
        let mut out = [0f32; N];
        let mut g = [[0f32; N]; 8];
        for k in 0..8 {
            let (ox, oy, oz) = ((k & 1) as f32, ((k >> 1) & 1) as f32, ((k >> 2) & 1) as f32);
            for l in 0..N {
                let (x, y, z) = (fx[l] - ox, fy[l] - oy, fz[l] - oz);
                let h = hash[k][l];
                let first = if h < 8 { x } else { y };
                let second = if h < 4 { y } else { z };
                let first = if h & 1 == 0 { first } else { -first };
                let second = if h & 2 == 0 { second } else { -second };
                g[k][l] = first + second;
            }
        }
        for l in 0..N {
            let (u, v, w) = (fade(fx[l]), fade(fy[l]), fade(fz[l]));
            let mix = |a: f32, b: f32, t: f32| a + t * (b - a);
            let near = mix(mix(g[0][l], g[1][l], u), mix(g[2][l], g[3][l], u), v);
            let far = mix(mix(g[4][l], g[5][l], u), mix(g[6][l], g[7][l], u), v);
            out[l] = mix(near, far, w);
        }
        out
    }

    /// Noise in lanes against noise a point at a time: the same bits, and the time of each.
    #[test]
    #[ignore]
    fn measure_lanes() {
        use crate::procedural::benard_altocumulus::BenardAltocumulus;
        let record = BenardAltocumulus::new(4000., 200., 2).export();
        let tables = pathtrace::FloatTables(&record);
        let perm = pathtrace::load_benard(&record, 0).warp_perm;
        let mut rng = crate::geometry::Pcg32::new(5, 0);
        let n = 1 << 21;
        // Scattered points, and points along rays (as a walk meets them: neighbours alike).
        for (what, along) in [("scattered", false), ("along rays", true)] {
            let mut at = (0f32, 0f32, 0f32);
            let points: Vec<(f32, f32, f32)> = (0..n).map(|i| {
                if !along || i % 64 == 0 {
                    at = ((rng.next_f64() * 60. - 30.) as f32, (rng.next_f64() * 60.) as f32, (rng.next_f64() * 60. - 30.) as f32);
                } else {
                    at = (at.0 + 0.031, at.1 + 0.007, at.2 + 0.019);
                }
                at
            }).collect();
            let start = std::time::Instant::now();
            let one: Vec<f32> = points.iter().map(|p| shared::noise::perlin(&tables, perm, p.0, p.1, p.2)).collect();
            let scalar = start.elapsed().as_secs_f64() * 1e9 / n as f64;
            let mut line = format!("{:>10}: {:5.1} ns a point one at a time", what, scalar);
            for lanes in [4usize, 8, 16] {
                let start = std::time::Instant::now();
                let mut many = Vec::with_capacity(n);
                match lanes {
                    4 => for c in points.chunks_exact(4) { many.extend(perlin_lanes::<4>(&record, perm, std::array::from_fn(|l| c[l].0), std::array::from_fn(|l| c[l].1), std::array::from_fn(|l| c[l].2))); },
                    8 => for c in points.chunks_exact(8) { many.extend(perlin_lanes::<8>(&record, perm, std::array::from_fn(|l| c[l].0), std::array::from_fn(|l| c[l].1), std::array::from_fn(|l| c[l].2))); },
                    _ => for c in points.chunks_exact(16) { many.extend(perlin_lanes::<16>(&record, perm, std::array::from_fn(|l| c[l].0), std::array::from_fn(|l| c[l].1), std::array::from_fn(|l| c[l].2))); },
                }
                let t = start.elapsed().as_secs_f64() * 1e9 / n as f64;
                assert!(one.iter().zip(&many).all(|(a, b)| a.to_bits() == b.to_bits()), "{} lanes differ from one", lanes);
                line += &format!(", {:.1} in {} lanes ({:.2}x)", t, lanes, scalar / t);
            }
            println!("{}", line);
        }
    }

    /// What the clouds' density costs, part by part, at f32 as the kernels run it: for
    /// deciding what to compute several at a time. `--ignored --nocapture`.
    #[test]
    #[ignore]
    fn measure_density() {
        use crate::procedural::benard_altocumulus::BenardAltocumulus;
        use pathtrace::FloatTables;
        let layer = BenardAltocumulus::new(4000., 200., 2);
        let record = layer.export();
        let tables = FloatTables(&record);
        let b = pathtrace::load_benard(&record, 0);
        let mut rng = crate::geometry::Pcg32::new(5, 0);
        let n = 2_000_000;
        let points: Vec<(f32, f32, f32)> = (0..n).map(|_| ((rng.next_f64() * 16000. - 8000.) as f32, (b.bottom() + rng.next_f64() as f32 * (b.top() - b.bottom())), (rng.next_f64() * 16000. - 8000.) as f32)).collect();
        let time = |what: &str, f: &dyn Fn(&(f32, f32, f32)) -> f32| {
            let start = std::time::Instant::now();
            let sum: f32 = points.iter().map(f).sum();
            println!("{:>28}: {:6.1} ns a call (sum {})", what, start.elapsed().as_secs_f64() * 1e9 / n as f64, sum);
        };
        time("perlin", &|p| shared::noise::perlin(&tables, b.warp_perm, p.0 / 300., p.1 / 300., p.2 / 300.));
        time("fbm, 2 octaves", &|p| shared::noise::fbm(&tables, b.warp_perm, p.0 / 300., 0.25, p.2 / 300., 2, 0.5, 2.));
        time("fbm, 3 octaves", &|p| shared::noise::fbm(&tables, b.patch_perm, p.0 / 12000., 0.5, p.2 / 12000., 3, 0.5, 2.));
        time("worley_fbm", &|p| shared::clouds::worley_fbm(&tables, b.worley, p.0 / 80., p.1 / 80., p.2 / 80.));
        time("cell hash x 50", &|p| (0..50).map(|k| shared::noise::cell_hash::<f32>(p.0 as i32 as u32, k, 0, 7)).sum());
        time("altocumulus's fraction", &|p| b.fraction(&tables, p.0, p.1, p.2));
        let cloudy = points.iter().filter(|p| b.fraction(&tables, p.0, p.1, p.2) > 0.).count();
        println!("{} of {} points in cloud", cloudy, n);
    }
}

#[cfg(test)]
mod host_kernel_tests {
    use super::*;
    use crate::material::texture::{CheckeredYPlane, Medium, Solid};
    use crate::ocean::PhysicalOcean;

    fn scene() -> Scene {
        crate::scenefile::SceneFile::from_string(r#"{
            "width": 4, "height": 4, "background": [0.2, 0.25, 0.3],
            "camera": { "location": [0, 1, -5], "lookat": [0, 0, 0], "up": [0, 1, 0], "angle": 0.5 },
            "objects": [ { "type": "sphere", "location": [0, 0, 0], "radius": 1, "material": "m" } ],
            "materials": { "m": { "type": "lambertian", "albedo": [0.5, 0.5, 0.5] } }
        }"#.to_string())
    }

    /// Opaque water, which the kernels have a record of; or water they don't (transparent).
    fn water(opaque: bool) -> Box<PhysicalOcean> {
        Box::new(PhysicalOcean { water: crate::color::Color::new(0.01, 0.02, 0.02), roughness: 0.01, center: None,
            absorption: (!opaque).then(|| crate::color::Color::new(0.1, 0.1, 0.1)), foam: None, surf: None })
    }

    #[test]
    fn test_only_a_medium_of_water_throughout_is_the_kernels_water() {
        let s = scene();
        // The sea: water throughout.
        assert!(host_kernel(&s, &Solid { m: water(true) }).is_some_and(|k| k.kind == pathtrace::MAT_WATER));
        // Water at the scene's origin but not everywhere (as a landscape whose origin is in a
        // river): not the kernels' water, though its material there is.
        let varied = CheckeredYPlane::new(water(true), water(false), 1., 1.);
        let varied = if varied.material_at(Vector3::zeros()).water().is_some() { varied } else { CheckeredYPlane::new(water(false), water(true), 1., 1.) };
        assert!(varied.material_at(Vector3::zeros()).water().is_some());
        assert!(host_kernel(&s, &varied).is_none());
    }
}

#[cfg(test)]
mod ground_tests {
    use super::*;
    use bytemuck::Zeroable;
    use pathtrace::glam::Vec3;

    /// A triangle whose corners' covers are `covers`, its ground's block before them: snow
    /// albedos 0.8 and 0.7, ice 0.3 and 0.2 (grey), ice's index 1.31, roughness 0.1 and 0.2.
    fn resolve(covers: [[f32; 14]; 3], h: Vec4, seed: u32) -> GpuMaterial {
        resolve_tilted(covers, h, seed).0
    }

    /// As `resolve`, with the tilt of the shading normal there.
    fn resolve_tilted(covers: [[f32; 14]; 3], h: Vec4, seed: u32) -> (GpuMaterial, Vec3) {
        let mut tables: Vec<f32> = vec![0.8, 0.8, 0.8, 0.7, 0.7, 0.7, 0.3, 0.3, 0.3, 0.2, 0.2, 0.2, 1.31, 0.1, 0.2, f32::from_bits(17), 0.5];
        for c in covers { tables.extend(c); }
        let mut prim = GpuPrim::zeroed();
        prim.info = UVec4::new(pathtrace::PRIM_TRIANGLE, 0, 0, 0);
        (prim.v0.w, prim.n1.w, prim.n2.w) = (f32::from_bits(0), f32::from_bits(1), f32::from_bits(2));
        let prims = pathtrace::pack_prims(&[prim]);
        let water = GpuMaterial { kind: pathtrace::MAT_WATER, ..GpuMaterial::zeroed() };
        let materials = [GpuMaterial { kind: pathtrace::MAT_GROUND, a: 0, b: 1, ..GpuMaterial::zeroed() }, water];
        let mut params = pathtrace::Params::zeroed();
        params.counts.x = 1;
        let s = pathtrace::Scene { params: &params, prims: &prims, nodes: &[], materials: &materials, lights: &[], tables: &tables, host: None, analytic: true, wide: &[], wide_index: &[] };
        let mut rng = seed;
        pathtrace::ground_material(&s, &materials[0], 0, h, &mut rng)
    }

    /// A cover: bare ground of albedo `grey`, coated `coat` with index 1.5 and roughness `rough`,
    /// and shares of snow, ice and water.
    fn cover(grey: f32, coat: f32, rough: f32, snow: f32, ice: f32, water: f32) -> [f32; 14] {
        [grey, grey, grey, 1.5, rough, coat, snow, 0., ice, 0., water, 0., 0., 0.]
    }

    #[test]
    fn test_a_ground_resolves_to_what_covers_it_at_the_hit() {
        let middle = Vec4::new(1., 1. / 3., 1. / 3., 1.);
        // Bare and uncoated: Lambertian, its albedo the corners' interpolated.
        let bare = resolve([cover(0.1, 0., 1., 0., 0., 0.), cover(0.4, 0., 1., 0., 0., 0.), cover(0.7, 0., 1., 0., 0., 0.)], middle, 1);
        assert_eq!(bare.kind, pathtrace::MAT_DIFFUSE);
        assert!((bare.c0.x - 0.4).abs() < 1e-6, "{:?}", bare.c0);
        // Rough, by the ground's diffuse roughness (`GROUND_DIFFUSE_SIGMA`).
        assert_eq!(bare.p.z, 0.5);
        // At a corner, that corner's.
        let corner = resolve([cover(0.1, 0., 1., 0., 0., 0.), cover(0.4, 0., 1., 0., 0., 0.), cover(0.7, 0., 1., 0., 0., 0.)], Vec4::new(1., 1., 0., 1.), 1);
        assert!((corner.c0.x - 0.4).abs() < 1e-6);
        // Coated by two thirds here: where a hit draws the coat, a plastic, its roughness only the
        // coated corners'.
        let coated = (1..100).map(|k| resolve([cover(0.2, 1., 0.3, 0., 0., 0.), cover(0.2, 0., 0.9, 0., 0., 0.), cover(0.2, 1., 0.5, 0., 0., 0.)], middle, k))
            .find(|m| m.kind == pathtrace::MAT_PLASTIC).expect("some hit draws the coat");
        assert!((coated.p.y - 0.4).abs() < 1e-6 && (coated.p.x - 1.5).abs() < 1e-6, "{:?}", coated.p);
        // All snow: Lambertian of the snow's albedo (settled, its age 0); all ice: the plastic of
        // white ice; all water: the ground's water.
        let snow = resolve([cover(0.2, 0., 1., 1., 0., 0.); 3], middle, 1);
        assert!(snow.kind == pathtrace::MAT_DIFFUSE && (snow.c0.x - 0.8).abs() < 1e-6 && snow.p.z == 0.);
        let ice = resolve([cover(0.2, 0., 1., 0., 1., 0.); 3], middle, 1);
        assert!(ice.kind == pathtrace::MAT_PLASTIC && (ice.c0.x - 0.3).abs() < 1e-6 && (ice.p.x - 1.31).abs() < 1e-6 && (ice.p.y - 0.1).abs() < 1e-6);
        let water = resolve([cover(0.2, 0., 1., 0., 0., 1.); 3], middle, 1);
        assert_eq!(water.kind, pathtrace::MAT_WATER);
        // Half snow: about half the hits snow, over many.
        let snowy = (0..2000).filter(|&k| (resolve([cover(0.2, 0., 1., 0.5, 0., 0.); 3], middle, k * 7919 + 1).c0.x - 0.8).abs() < 1e-6).count();
        assert!((snowy as f64 / 2000. - 0.5).abs() < 0.05, "{} of 2000 snow", snowy);
        // Bare ground's relief tilts the normal by its corners' tilts interpolated; snow's
        // doesn't.
        let tilted = |t: f32| { let mut c = cover(0.2, 0., 1., 0., 0., 0.); c[pathtrace::COVER_TILT as usize] = t; c };
        let (_, tilt) = resolve_tilted([tilted(0.3), tilted(0.6), tilted(0.)], middle, 1);
        assert!((tilt.x - 0.3).abs() < 1e-6 && tilt.y == 0. && tilt.z == 0., "{:?}", tilt);
        let mut snowy = tilted(0.3);
        snowy[6] = 1.;
        assert_eq!(resolve_tilted([snowy; 3], middle, 1).1, Vec3::ZERO);
    }
}

#[cfg(test)]
mod analytic_tests {
    use crate::na::Vector3;
    use crate::ray::Ray;
    use crate::wavefront::flat::{FlatScene, Prim};
    use pathtrace::glam::Vec3;

    /// The CPU's tree four children to a node (`pathtrace::widen`) finds what the binary one
    /// the GPU traverses finds, ray by ray: the same primitive at the same distance, nearest or
    /// any, through forests of instances at full detail and as cards.
    /// The primitives are packed as they are made, and the records the GPU's set-up wants are
    /// unpacked from them: packing those again gives the same buffer bit for bit, through
    /// triangles, planes, instances, prototypes and cards.
    #[test]
    fn test_the_records_unpack_from_the_packed_primitives() {
        for lod in ["false", r#"{ "pixels": 16 }"#] {
            let s = crate::wavefront::integrator::tests::autumn_scene(lod);
            let flat = FlatScene::build(&s).unwrap();
            let b = crate::kernels::Buffers::build(&s, &flat).unwrap();
            let again = pathtrace::pack_prims(&b.records());
            assert_eq!(again.len(), b.prims.len());
            assert!(again.iter().zip(b.prims.iter()).all(|(a, p)| a.to_array().map(f32::to_bits) == p.to_array().map(f32::to_bits)));
        }
    }

    /// The flat scene's primitives read from the kernels' packed buffer, once shared, are its
    /// own to single precision about the origin: triangles (smooth or flat) rebuilt, the
    /// rest kept.
    #[test]
    fn test_shared_primitives_are_the_flat_scenes() {
        use crate::wavefront::flat::Prim;
        // (A terrain's smooth triangles, a mesh's flat ones and a sphere, away from the origin.)
        let s = crate::scenefile::SceneFile::from_string(r#"{
            "width": 64, "height": 64, "background": [0, 0, 0],
            "camera": { "location": [1000, 6, -6], "lookat": [1000, 0, 0], "up": [0, 1, 0], "angle": 0.6 },
            "materials": { "M": { "type": "lambertian", "albedo": [0.5, 0.5, 0.5] } },
            "objects": [{ "type": "terrain", "material": "M",
                "heightmap": { "type": "noise", "min": [996, -4], "max": [1004, 4], "cell_size": 0.25, "amplitude": 1, "scale": 4, "seed": 3 } },
                { "type": "box", "min": [999, 0, 0], "max": [1001, 1, 1], "material": "M" },
                { "type": "sphere", "location": [1000, 2, 0], "radius": 0.5, "material": "M" }]
        }"#.to_string());
        let mut flat = FlatScene::build(&s).unwrap();
        let b = crate::kernels::Buffers::build(&s, &flat).unwrap();
        let own = flat.prims.clone();
        flat.share_prims(b.prims.clone(), b.origin);
        assert!(flat.prims.is_empty() && flat.prim_count() == own.len());
        let near = |a: &Vector3<f64>, b: &Vector3<f64>, of: f64| (a - b).norm() <= 1e-6 * (of + 1.);
        let (mut triangles, mut smooth) = (0, 0);
        for (i, p) in own.iter().enumerate() {
            match (p, flat.prim(i as u32)) {
                (Prim::Triangle { v, n, .. }, Prim::Triangle { v: w, n: m, .. }) => {
                    for k in 0..3 {
                        assert!(near(&v[k], &w[k], (v[k] - b.origin).norm()), "{} {:?} {:?}", i, v, w);
                    }
                    assert_eq!(n.normals().is_some(), m.normals().is_some());
                    if let (Some(n), Some(m)) = (n.normals(), m.normals()) {
                        (0..3).for_each(|k| assert!(near(&n[k], &m[k], 0.)));
                        smooth += 1;
                    }
                    triangles += 1;
                },
                (Prim::Triangle { .. }, other) => panic!("{} a triangle became {:?}", i, other),
                (p, q) => assert_eq!(format!("{:?}", p), format!("{:?}", q)),
            }
        }
        assert!(triangles > 1000 && smooth > 0, "{} triangles, {} smooth", triangles, smooth);
    }

    #[test]
    fn test_the_wide_tree_finds_what_the_binary_one_does() {
        for lod in ["false", r#"{ "pixels": 16 }"#] {
            let s = crate::wavefront::integrator::tests::autumn_scene(lod);
            let flat = FlatScene::build(&s).unwrap();
            let b = crate::kernels::Buffers::build_at(&s, &flat, &Vector3::zeros()).unwrap();
            let wide = b.scene(None);
            assert!(!wide.wide.is_empty(), "no wide tree");
            let binary = pathtrace::Scene { wide: &[], wide_index: &[], ..b.scene(None) };
            let mut rng = crate::geometry::Pcg32::new(3, 7);
            let mut hits = 0;
            for _ in 0..20000 {
                let from = Vec3::new(rng.next_f64() as f32 * 20. - 10., rng.next_f64() as f32 * 6., rng.next_f64() as f32 * 16. - 6.);
                let d = crate::geometry::point_on_unit_sphere(rng.next_f64(), rng.next_f64());
                let d = Vec3::new(d.x as f32, d.y as f32, d.z as f32);
                for any in [false, true] {
                    let (t, prim) = pathtrace::nearest(&binary, from, d, 1e-4, 1e30, any);
                    let (tw, primw) = pathtrace::nearest(&wide, from, d, 1e-4, 1e30, any);
                    if any {
                        assert_eq!(prim != u32::MAX, primw != u32::MAX, "any hit from {:?} along {:?}", from, d);
                    } else {
                        assert_eq!((t, prim), (tw, primw), "nearest from {:?} along {:?}", from, d);
                        hits += (prim != u32::MAX) as usize;
                    }
                }
            }
            assert!(hits > 5000, "only {} hits", hits);
        }
    }

    /// The kernels' own analytic shapes in `objects` (as the scene file's) found as the
    /// renderer's own code (`Prim::intersect`, in f64) finds them, ray by ray: whether there is
    /// a hit, but for rays grazing within single precision; and where, to a ten-thousandth of
    /// the shape's size for all but a thousandth of the hits, and a thousandth for all (along
    /// such a graze); and a ray leaving one from as far off it as the kernels start rays finds
    /// no hit at its start.
    fn agrees_ray_by_ray(objects: &str, count: usize, least_hits: usize) {
        let s = crate::scenefile::SceneFile::from_string(format!(r#"{{
            "width": 4, "height": 4, "background": [0, 0, 0],
            "camera": {{ "location": [0, 1, -6], "lookat": [0, 0, 0], "up": [0, 1, 0], "angle": 0.5 }},
            "materials": {{ "M": {{ "type": "lambertian", "albedo": [0.5, 0.5, 0.5] }} }},
            "objects": [{objects}]
        }}"#, objects = objects));
        let flat = FlatScene::build(&s).unwrap();
        let shapes: Vec<Prim> = flat.prims.iter().filter(|p| p.is_analytic()).copied().collect();
        assert!(shapes.len() == count && flat.shapes.is_empty(), "{} of the kernels' shapes, {} of the host's", shapes.len(), flat.shapes.len());
        let b = crate::kernels::Buffers::build_at(&s, &flat, &Vector3::zeros()).unwrap();
        let shader = b.scene(None);
        let v = |v: Vector3<f64>| Vec3::new(v.x as f32, v.y as f32, v.z as f32);
        let mut rng = crate::geometry::Pcg32::new(5, 1);
        let (mut agree, mut hits, mut close, mut worst) = (0, 0, 0, 0f64);
        let n = 20000;
        for k in 0..n {
            // At a point in one shape's box, from all round it.
            let bounds = shapes[k % shapes.len()].bounds();
            let size = (bounds.max - bounds.min).norm();
            let target = bounds.min.coords + (bounds.max - bounds.min).component_mul(&Vector3::new(rng.next_f64(), rng.next_f64(), rng.next_f64()));
            let from = target + crate::geometry::point_on_unit_sphere(rng.next_f64(), rng.next_f64()) * size * 2.;
            let r = Ray { ro: from, rd: (target - from).normalize() };
            let (exact, normal) = flat.prims.iter().filter_map(|p| p.intersect(&r, 0., f64::INFINITY))
                .fold((f64::INFINITY, Vector3::zeros()), |best, h| if h.0 < best.0 { (h.0, h.1) } else { best });
            let (t, prim) = pathtrace::nearest(&shader, v(r.ro), v(r.rd), 0., f32::MAX, false);
            let found = prim != u32::MAX;
            if found == exact.is_finite() {
                agree += 1;
            }
            if found && exact.is_finite() {
                hits += 1;
                let error = (t as f64 - exact).abs() / size;
                worst = worst.max(error);
                if error < 1e-4 {
                    close += 1;
                }
                // Leaving it from as far off as the kernels start a ray, back the way it came,
                // on the side it came from (an open cylinder's inside too).
                let at = r.ro + r.rd * exact;
                let off = 2. * 2e-5 * (1. + at.amax());
                let side = if normal.dot(&r.rd) < 0. { normal } else { -normal };
                let back = Ray { ro: at + side * off, rd: -r.rd };
                let (t, _) = pathtrace::nearest(&shader, v(back.ro), v(back.rd), 0., f32::MAX, false);
                assert!(t as f64 > 10. * off, "a ray leaving a shape met it {} along", t);
            }
        }
        assert!(agree as f64 > 0.999 * n as f64, "{} of {} rays agree on whether they hit", agree, n);
        assert!(hits > least_hits && close as f64 > 0.999 * hits as f64 && worst < 1e-3,
                "{} of {} hits within a ten-thousandth of the shape's size, the worst {} out", close, hits, worst);
        eprintln!("{} of {} rays agree; {} of {} hits within 1e-4 of the size, the worst {:e}", agree, n, close, hits, worst);
    }

    /// Tori turned, stretched and moved, as the kernels' own primitives (`PRIM_TORUS`): the
    /// march finds what the renderer's quartic does.
    #[test]
    fn test_the_kernels_torus_is_the_renderers() {
        agrees_ray_by_ray(r#"
            { "type": "torus", "major": 1, "minor": 0.3, "material": "M" },
            { "type": "transform", "item": { "type": "torus", "major": 0.035, "minor": 0.009, "material": "M" },
              "rotate": { "roll": 90, "yaw": 35 }, "translate": [1.8, 0.4, 0.2] },
            { "type": "transform", "item": { "type": "torus", "major": 0.6, "minor": 0.25, "material": "M" },
              "scale": [1.5, 0.7, 1], "rotate": { "pitch": 40 }, "translate": [-1.5, -0.2, 0.5] }"#, 3, 5000);
    }

    /// Cones and cylinders, closed and open, upright, tilted and stretched, a small one and a
    /// long one, as the kernels' own primitives (`PRIM_CONE`): their quadratic, from where the
    /// ray enters the box, finds what the renderer's does in f64.
    #[test]
    fn test_the_kernels_cone_is_the_renderers() {
        agrees_ray_by_ray(r#"
            { "type": "cone", "base": [0, 0, 0], "cap": [0, 1.2, 0], "base_radius": 0.6, "cap_radius": 0, "material": "M" },
            { "type": "cone", "base": [1.5, -0.3, 0.2], "cap": [2.2, 0.9, -0.4], "base_radius": 0.2, "cap_radius": 0.45, "material": "M" },
            { "type": "cylinder", "base": [-1.6, 0, 0], "cap": [-1.2, 1, 0.3], "radius": 0.3, "material": "M" },
            { "type": "cylinder", "base": [0, -1, 1], "cap": [0.3, -1.1, 1.5], "radius": 0.2, "open": true, "material": "M" },
            { "type": "cylinder", "base": [0.4, 1.5, -0.5], "cap": [0.4, 1.53, -0.5], "radius": 0.012, "material": "M" },
            { "type": "cylinder", "base": [-3, -1.5, 2], "cap": [3, -1.4, 2], "radius": 0.05, "material": "M" },
            { "type": "transform", "item": { "type": "cylinder", "base": [0, 0, 0], "cap": [0, 1, 0], "radius": 0.3, "material": "M" },
              "scale": [1.6, 0.8, 0.7], "rotate": { "roll": 30 }, "translate": [-1, -1.2, -0.6] }"#, 7, 5000);
    }

    /// Curves, flat, round and ribbons, bent, tapering, and a ball of fur, their segments the
    /// kernels' own primitives (`PRIM_CURVE`): the kernels' split and test, in single precision,
    /// find what the curve's own code does (`curve::segment_hit`).
    #[test]
    fn test_the_kernels_curve_is_the_renderers() {
        let flat = r#"{ "type": "curves", "kind": "flat", "split": 2, "material": "M", "curves": [
            { "points": [[-1, 0, 0], [-0.5, 1, 0.2], [0.5, -1, -0.2], [1, 0.3, 0]], "width": [0.08, 0.02] },
            { "points": [[0, -1, 0.5], [0.3, -0.5, 0.4], [0.2, 0.5, 0.6], [0.6, 1, 0.5]], "width": 0.05 } ] }"#;
        let round = r#"{ "type": "curves", "kind": "cylinder", "split": 3, "material": "M", "curves": [
            { "points": [[-1, 0.5, 1], [0, 1.5, 1], [1, -0.5, 1], [1.5, 0.5, 1.2]], "width": 0.1 },
            { "points": [[1.4236, 0.429, 0.2862], [1.3874, 0.3998, 0.2545], [1.3511, 0.4071, 0.2229], [1.315, 0.4508, 0.1913]], "width": 0.004 } ] }"#;
        let ribbon = r#"{ "type": "curves", "kind": "ribbon", "split": 2, "material": "M", "curves": [
            { "points": [[-1, -1, -0.5], [-0.3, -0.6, -0.4], [0.3, -1.2, -0.6], [1, -0.8, -0.5]], "width": 0.12, "normals": [[0, 1, 0], [0, 0.5, 1]] } ] }"#;
        let fur = r#"{ "type": "fur", "center": [0, 1.2, -1], "radius": 0.1, "count": 30, "length": 0.15, "width": [0.01, 0.004], "droop": 0.15, "curl": 0.35, "kind": "flat", "seed": 0, "material": "M" }"#;
        agrees_ray_by_ray(&format!("{flat}, {round}, {ribbon}, {fur}"), 2 * 4 + 2 * 8 + 4 + 30 * 4, 2000);
    }

    /// A displaced terrain diced coarsely with its finer relief bumped flattens to triangles
    /// carrying its bump maps (`Prim::Bumped`), and the kernels' normal at each hit
    /// (`pathtrace::bump_normal`) is the host's (`FlatScene::bumped`, by `refine`).
    #[test]
    fn test_the_kernels_bump_maps_are_the_hosts() {
        // (A bumped triangle is no larger than a smooth one, so no scene's primitives grow.)
        assert!(std::mem::size_of::<Prim>() <= 160, "a primitive is {} bytes", std::mem::size_of::<Prim>());
        let s = crate::scenefile::SceneFile::from_string(r#"{
            "width": 64, "height": 64, "background": [0, 0, 0],
            "camera": { "location": [0, 6, -6], "lookat": [0, 0, 0], "up": [0, 1, 0], "angle": 0.6 },
            "materials": { "M": { "type": "lambertian", "albedo": [0.5, 0.5, 0.5] } },
            "objects": [{ "type": "terrain", "material": "M",
                "heightmap": { "type": "noise", "min": [-4, -4], "max": [4, 4], "cell_size": 1, "amplitude": 1, "scale": 4, "seed": 3 },
                "displacement": { "node": "fractal", "scale": 0.5, "smallest": 0.01, "amplitude": 0.1, "seed": 1 },
                "displacement_detail": { "pixels": 1, "max_level": 2, "bump": true } }]
        }"#.to_string());
        let flat = FlatScene::build(&s).unwrap();
        let bumped = flat.prims.iter().filter(|p| matches!(p, Prim::Bumped { .. })).count();
        assert!(bumped > 1000 && flat.shapes.is_empty() && !flat.bump_maps.is_empty(),
            "{} bumped triangles, {} maps, {} host shapes", bumped, flat.bump_maps.len(), flat.shapes.len());
        let b = crate::kernels::Buffers::build_at(&s, &flat, &Vector3::zeros()).unwrap();
        let shader = b.scene(None);
        let v = |v: Vector3<f64>| Vec3::new(v.x as f32, v.y as f32, v.z as f32);
        let mut rng = crate::geometry::Pcg32::new(7, 1);
        let (mut hits, mut bent, mut worst) = (0, 0, 0f64);
        for _ in 0 .. 4000 {
            let ro = Vector3::new(0., 6., -6.);
            let target = Vector3::new(rng.next_f64() * 6. - 3., 0., rng.next_f64() * 6. - 3.);
            let r = Ray { ro, rd: (target - ro).normalize() };
            let (t, prim) = pathtrace::nearest(&shader, v(r.ro), v(r.rd), 0., f32::MAX, false);
            if prim == u32::MAX { continue }
            let h = pathtrace::intersect_prim(&shader, prim, v(r.ro), v(r.rd), 0., f32::MAX);
            let (_, kernels) = pathtrace::normals(&shader, prim, v(r.ro), v(r.rd), h);
            let host = flat.refine(prim, &r, t as f64).unwrap();
            let k = Vector3::new(kernels.x as f64, kernels.y as f64, kernels.z as f64);
            worst = worst.max(k.dot(&host.shading).clamp(-1., 1.).acos());
            hits += 1;
            if host.shading.dot(&host.geometric) < 0.9999 {
                bent += 1;
            }
        }
        eprintln!("{} hits, {} bent by their maps, the kernels' normals at most {:e} rad from the host's", hits, bent, worst);
        assert!(hits > 3000 && bent as f64 > 0.9 * hits as f64, "{} of {} hits bent", bent, hits);
        assert!(worst < 2e-3, "the kernels' normal {} rad from the host's", worst);
    }
}


/// A textured leaf's place on its leaf, as the kernels find it (`pathtrace::leaf_uv`, from the
/// coordinates its triangle carries in its normals' place, `leaf_uv_slots`) is the host's
/// (`Geometry::uv`, through the tree's set to the leaf), for every hit on a tree of compound
/// leaves.
#[cfg(test)]
mod leaf_tests {
    use super::*;
    use crate::ray::Ray;
    use pathtrace::glam::Vec3;
    use crate::wavefront::flat::{FlatMaterial, FlatScene};

    #[test]
    fn test_the_kernels_leaf_coordinates_are_the_hosts() {
        let s = crate::scenefile::SceneFile::from_string(r#"{
            "width": 32, "height": 32, "background": [0, 0, 0],
            "camera": { "location": [0, 0.4, -1], "lookat": [0, 0.4, 0], "up": [0, 1, 0], "angle": 40 },
            "materials": { "B": { "type": "lambertian", "albedo": [0.3, 0.2, 0.1] },
                           "L": { "type": "leaf", "species": "kapok" } },
            "objects": [{ "type": "tree", "species": "kapok", "seed": 3, "bark": "B", "leaves": "L",
                          "params": { "scale": 0.7, "scale_v": 0, "levels": 1, "leaf_scale": 0.3, "leaves": 5,
                                      "leaf_shape": "digitate", "leaf_lobes": 7, "leaf_scale_x": 0.3 } }]
        }"#.to_string());
        let flat = FlatScene::build(&s).unwrap();
        assert!(flat.materials.iter().any(|m| matches!(m, FlatMaterial::Leaf { texture: Some(_), .. })));
        let b = crate::kernels::Buffers::build_at(&s, &flat, &Vector3::zeros()).unwrap();
        let shader = b.scene(None);
        let v = |v: Vector3<f64>| Vec3::new(v.x as f32, v.y as f32, v.z as f32);
        let mut rng = crate::geometry::Pcg32::new(5, 1);
        let (mut hits, mut worst) = (0, 0f64);
        for _ in 0 .. 4000 {
            let ro = Vector3::new(0., 0.4, -1.);
            let target = Vector3::new(rng.next_f64() * 0.8 - 0.4, rng.next_f64() * 0.8, 0.);
            let r = Ray { ro, rd: (target - ro).normalize() };
            let (t, prim) = pathtrace::nearest(&shader, v(r.ro), v(r.rd), 0., f32::MAX, false);
            if prim == u32::MAX { continue }
            let h = pathtrace::intersect_prim(&shader, prim, v(r.ro), v(r.rd), 0., f32::MAX);
            let Some(kernels) = pathtrace::leaf_uv(&shader, prim, h) else { continue };
            let hit = flat.refine(prim, &r, t as f64).unwrap();
            // (A tree is its bark's object and its leaves'; the face is the host's own hit's, as
            // the path tracer finds it, since a scene without host materials keeps none.)
            let host = s.objects.items.iter().find_map(|o| {
                let own = o.geometry.intersects(&r).filter(|x| (x.dist - hit.dist).abs() < 1e-6)?;
                o.geometry.uv(&own.point, own.face)
            }).expect("the host finds the leaf");
            worst = worst.max((host.x - kernels.x as f64).abs().max((host.y - kernels.y as f64).abs()));
            hits += 1;
        }
        eprintln!("{} leaf hits, the kernels' coordinates at most {:e} from the host's", hits, worst);
        assert!(hits > 300, "{} leaf hits", hits);
        assert!(worst < 1e-3, "the kernels' leaf coordinates {} from the host's", worst);
    }
}

#[cfg(test)]
mod noise_tests {
    /// The eight corners' gradients at once (`Real::corner_grads`, AVX2's lanes for f32) are
    /// `noise::grad`'s, to the bit, for every hash a permutation table gives and points
    /// anywhere in a cell, its faces and corners too.
    #[test]
    fn test_corner_grads_are_each_corners_grad() {
        use shared::Real;
        let mut rng = crate::geometry::Pcg32::new(11, 3);
        let edges = [0.0f32, 1.0, -0.0, 0.5, 1e-7, 0.999_999_9];
        for k in 0..200_000u32 {
            let hashes: [u32; 8] = core::array::from_fn(|i| (rng.next_u32() >> 23) ^ (k.wrapping_add(i as u32) % 512));
            let pick = |r: u32, f: f64| if r % 8 < 6 { edges[(r % 8) as usize] } else { f as f32 };
            let (x, y, z) = (pick(rng.next_u32(), rng.next_f64()), pick(rng.next_u32(), rng.next_f64()), pick(rng.next_u32(), rng.next_f64()));
            let got = <f32 as Real>::corner_grads(hashes, x, y, z);
            let corners = [(x, y, z), (x - 1., y, z), (x, y - 1., z), (x - 1., y - 1., z), (x, y, z - 1.), (x - 1., y, z - 1.), (x, y - 1., z - 1.), (x - 1., y - 1., z - 1.)];
            for (i, (cx, cy, cz)) in corners.into_iter().enumerate() {
                let want = shared::noise::grad(hashes[i], cx, cy, cz);
                assert_eq!(got[i].to_bits(), want.to_bits(), "corner {i}, hash {}, at ({x}, {y}, {z})", hashes[i]);
            }
        }
    }
}

#[cfg(test)]
mod sobol_tests {
    /// The kernels' Sobol' points on a CPU (`pathtrace::sobol4`, over the index's set bits)
    /// are the shader's (over all 32 of its bits), bit for bit, for indices of every kind.
    #[test]
    fn test_scrambled_points_in_reversed_bits_are_the_shaders() {
        let directions = pathtrace::sobol_directions();
        let tables: Vec<f32> = directions.iter().flat_map(|v| v.map(f32::from_bits)).collect();
        let mut rng = crate::geometry::Pcg32::new(5, 9);
        for k in 0..200_000u32 {
            let sample = if k % 2 == 0 { k / 2 } else { rng.next_u32() };
            let h = rng.next_u32();
            let x = pathtrace::sobol4(&tables, 0, pathtrace::owen_scramble(sample, h));
            let want = [x.x, x.y, x.z, x.w]
                .iter()
                .enumerate()
                .map(|(d, &x)| pathtrace::owen_scramble(x, pathtrace::pcg(h ^ (d as u32 + 1))))
                .collect::<Vec<_>>();
            let got = pathtrace::scrambled_point(&tables, 0, sample, h);
            assert_eq!([got.x, got.y, got.z, got.w].to_vec(), want, "sample {sample}, seed {h}");
        }
    }

    #[test]
    fn test_sobol_points_over_set_bits_are_over_all_bits() {
        let directions = pathtrace::sobol_directions();
        let tables: Vec<f32> = directions.iter().flat_map(|v| v.map(f32::from_bits)).collect();
        let mut rng = crate::geometry::Pcg32::new(3, 7);
        for k in 0..200_000u32 {
            let index = match k % 4 { 0 => k, 1 => u32::MAX - k, 2 => 1u32.rotate_left(k), _ => rng.next_u32() };
            let mut all = pathtrace::glam::UVec4::ZERO;
            for bit in 0..32 {
                if (index >> bit) & 1 != 0 {
                    all ^= pathtrace::glam::UVec4::from_array(directions[bit]);
                }
            }
            assert_eq!(pathtrace::sobol4(&tables, 0, index), all, "index {:#x}", index);
        }
    }
}
