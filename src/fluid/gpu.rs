//! The smoke's simulation on the GPU: `procedural::smoke`'s step as compute kernels
//! (`shaders/fluid`, built by `scripts/build-shaders.sh` into `src/gpu/fluid.spv` and `.wgsl`)
//! over buffers that stay on the device, step after step; the state comes back to the CPU
//! (`GpuSmoke::download`) when the simulation is done.
//!
//! The same step as the CPU's, in f32. Its projection is the CPU's too (`pressure::Poisson`):
//! conjugate gradients from the last step's potential, preconditioned by a multigrid V-cycle
//! (red-black Gauss-Seidel in place, the residual fused into the restriction), but for a
//! fixed `ITERATIONS` rather than to a tolerance, so that nothing is read back: the dot
//! products are summed on the device in a fixed order (`fluid::cg_dot`, `cg_sum`), and the
//! step sizes read from there. (Plain V-cycles as the solver, with no Krylov steps, left the
//! potential 1% off, which drained the wind out of the box step by step.) The box must be open
//! somewhere (the smoke's is open but for the ground) and not periodic: the cumulus's is the
//! CPU's.
//!
//! Each step reads back only the fastest speed, for the next step's length.

use crate::fluid::flow::Boundary;
use crate::fluid::pressure::Poisson;
use crate::procedural::smoke::SmokeSimulation;
use fluid::glam::{UVec4, Vec4};
use fluid::{FluidParams, Pass, FLUID, LEVELS, MAX_GROUPS, SOLID, SOOT, SOURCE, TEMPERATURE, U, V, W, WORKGROUP};
use std::collections::HashMap;

/// Iterations of conjugate gradients a projection, from the last step's potential (the CPU's
/// take five or so to its tolerance).
pub const ITERATIONS: usize = 6;
/// Sweeps of Gauss-Seidel before and after each coarse correction, and each way on the
/// coarsest grid (as `pressure::Poisson`'s).
const SWEEPS: usize = 2;
const COARSEST_SWEEPS: usize = 10;
/// The heat sponge's rate at the sides (1/s), the CPU's.
const SPONGE_RATE: f32 = 1.;
/// Where each pass's uniform starts in its buffer (WebGPU's least uniform offset alignment).
const PASS_STRIDE: u64 = 256;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Buf {
    Params,
    U,
    V,
    W,
    U2,
    V2,
    W2,
    T,
    S,
    T2,
    S2,
    Fwd,
    Solid,
    Nu,
    Omega,
    Force,
    Mg,
    Links,
    Diag,
    Speed,
    Phi,
    P,
    Q,
    Partial,
    Scalars,
}

/// What a step does, in order: kernels and copies.
enum Plan {
    Dispatch { entry: &'static str, bindings: Vec<(u32, Buf)>, pass: Option<[u32; 4]>, items: u32 },
    Copy(Buf, Buf),
    Clear(Buf),
}

enum Op {
    Dispatch { pipeline: usize, group: wgpu::BindGroup, groups: (u32, u32) },
    Copy(Buf, Buf),
    Clear(Buf),
}

pub struct GpuSmoke {
    device: wgpu::Device,
    queue: wgpu::Queue,
    buffers: HashMap<Buf, wgpu::Buffer>,
    pipelines: Vec<wgpu::ComputePipeline>,
    ops: Vec<Op>,
    readback: wgpu::Buffer,
    params: FluidParams,
    /// The fastest speed after the last step (m/s), for the next step's length.
    speed: f64,
    /// The GPU's name.
    pub adapter: String,
}

/// Workgroups for `items`, two-dimensional past `MAX_GROUPS` (`fluid::item`).
fn groups(items: u32) -> (u32, u32) {
    let g = items.div_ceil(WORKGROUP).max(1);
    if g <= MAX_GROUPS { (g, 1) } else { (MAX_GROUPS, g.div_ceil(MAX_GROUPS)) }
}

impl GpuSmoke {
    /// The simulation `sim` uploaded to the GPU, or why it can't be: no adapter, or a box
    /// that is periodic or closed all round. A software device (lavapipe) only if `software`.
    pub fn new(sim: &SmokeSimulation, software: bool) -> Result<GpuSmoke, String> {
        pollster::block_on(Self::create(sim, software))
    }

    async fn create(sim: &SmokeSimulation, software: bool) -> Result<GpuSmoke, String> {
        let flow = &sim.flow;
        if flow.sides.iter().flatten().any(|s| *s == Boundary::Periodic) {
            return Err("its box is periodic, which the GPU's projection doesn't do".into());
        }
        if !flow.sides.iter().flatten().any(|s| *s == Boundary::Open) {
            return Err("its box is closed all round, which the GPU's projection doesn't do".into());
        }
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }).await.map_err(|e| format!("no GPU adapter ({})", e))?;
        let info = adapter.get_info();
        if info.device_type == wgpu::DeviceType::Cpu && !software {
            return Err(format!("{} is a software rasteriser", info.name));
        }
        let available = adapter.limits();
        let limits = wgpu::Limits {
            max_storage_buffer_binding_size: available.max_storage_buffer_binding_size,
            max_buffer_size: available.max_buffer_size,
            ..Default::default()
        };
        let (device, queue) = adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("fluid"),
            required_limits: limits,
            ..Default::default()
        }).await.map_err(|e| format!("can't open the GPU ({})", e))?;
        let source = if info.backend != wgpu::Backend::Vulkan || std::env::var_os("RAYS_GPU_WGSL").is_some() {
            wgpu::ShaderSource::Wgsl(include_str!("../gpu/fluid.wgsl").into())
        } else {
            wgpu::util::make_spirv(include_bytes!("../gpu/fluid.spv"))
        };
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("fluid"), source });

        // The parameters.
        let p = &sim.params;
        let (nx, ny, nz) = p.size;
        let mut open = [[false; 2]; 3];
        let mut open_bits = 0;
        for (a, sides) in flow.sides.iter().enumerate() {
            for (e, s) in sides.iter().enumerate() {
                if *s == Boundary::Open {
                    open[a][e] = true;
                    open_bits |= 1 << (2 * a + e);
                }
            }
        }
        let poisson = Poisson::new(p.size, [false; 3], open, flow.solid());
        let grids: Vec<_> = poisson.grids().take(LEVELS).collect();
        let mut params = FluidParams {
            size: UVec4::new(nx as u32, ny as u32, nz as u32, open_bits),
            step: Vec4::new(p.cell as f32, 0., p.wind.x as f32, p.wind.y as f32),
            smoke: Vec4::new(p.ambient as f32, p.soot_weight as f32, p.vorticity as f32, p.mixing as f32),
            mixing: Vec4::new(p.mixing_length as f32, 1., 1., SPONGE_RATE),
            source: Vec4::new(p.source.centre.x as f32, p.source.centre.y as f32, p.source.centre.z as f32, 0.),
            feed: Vec4::new(p.source.temperature as f32, p.source.soot as f32, p.source.speed as f32, p.source.flicker as f32),
            counts: UVec4::new(sim.steps as u32, p.seed as u32, grids.len() as u32, 0),
            levels: [UVec4::ZERO; LEVELS],
            level_at: [UVec4::ZERO; LEVELS],
        };
        // Each grid's cells in `links` and `diag`, and its potential and right-hand side in `mg`.
        let (mut links, mut diag) = (vec![], vec![]);
        let mut mg_len = 0u32;
        for (l, (n, d, link, fluid)) in grids.iter().enumerate() {
            let cells = (n[0] * n[1] * n[2]) as u32;
            params.levels[l] = UVec4::new(n[0] as u32, n[1] as u32, n[2] as u32, links.len() as u32);
            params.level_at[l] = UVec4::new(mg_len, mg_len + cells, 0, 0);
            mg_len += 2 * cells;
            links.extend(link.iter().zip(fluid.iter()).map(|(b, f)| *b as u32 | if *f { FLUID } else { 0 }));
            diag.extend(d.iter().map(|x| *x as f32));
        }
        let cells = nx * ny * nz;
        let solid: Vec<u32> = (0..cells).map(|n| {
            let s = flow.solid().is_some_and(|s| s[n]);
            (if s { SOLID } else { 0 }) | if sim.source_cells().contains(&n) { SOURCE } else { 0 }
        }).collect();
        let mg = vec![0f32; mg_len as usize];
        let phi: Vec<f32> = flow.potential.iter().map(|x| *x as f32).collect();

        // The buffers.
        use wgpu::util::DeviceExt;
        let usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST;
        let mut buffers = HashMap::new();
        let mut put = |b: Buf, bytes: &[u8]| {
            buffers.insert(b, device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(&format!("{:?}", b)), contents: bytes, usage }));
        };
        let floats = |n: usize| vec![0u8; 4 * n.max(1)];
        let (nu_len, nv_len, nw_len) = (flow.u.data.len(), flow.v.data.len(), flow.w.data.len());
        put(Buf::U, bytemuck::cast_slice(&flow.u.data));
        put(Buf::V, bytemuck::cast_slice(&flow.v.data));
        put(Buf::W, bytemuck::cast_slice(&flow.w.data));
        put(Buf::T, bytemuck::cast_slice(&sim.temperature.data));
        put(Buf::S, bytemuck::cast_slice(&sim.soot.data));
        put(Buf::U2, &floats(nu_len));
        put(Buf::V2, &floats(nv_len));
        put(Buf::W2, &floats(nw_len));
        put(Buf::T2, &floats(cells));
        put(Buf::S2, &floats(cells));
        put(Buf::Fwd, &floats(nu_len.max(nv_len).max(nw_len)));
        put(Buf::Solid, bytemuck::cast_slice(&solid));
        put(Buf::Nu, &floats(cells));
        put(Buf::Omega, &floats(4 * cells));
        put(Buf::Force, &floats(4 * cells));
        put(Buf::Mg, bytemuck::cast_slice(&mg));
        put(Buf::Links, bytemuck::cast_slice(&links));
        put(Buf::Diag, bytemuck::cast_slice(&diag));
        put(Buf::Speed, &floats(4));
        put(Buf::Phi, bytemuck::cast_slice(&phi));
        put(Buf::P, &floats(cells));
        put(Buf::Q, &floats(cells));
        put(Buf::Partial, &floats(fluid::PARTIALS as usize));
        put(Buf::Scalars, &floats(2 * ITERATIONS + 2));
        buffers.insert(Buf::Params, device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("params"), contents: bytemuck::bytes_of(&params), usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        }));
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("speed"), size: 16, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
        });

        // The step's plan, then its pipelines, passes and bind groups.
        let plan = Self::plan(&params, [nu_len, nv_len, nw_len], cells);
        let mut passes: Vec<[u32; 4]> = vec![];
        for step in &plan {
            if let Plan::Dispatch { pass: Some(x), .. } = step
                && !passes.contains(x)
            {
                passes.push(*x);
            }
        }
        let mut pass_bytes = vec![0u8; PASS_STRIDE as usize * passes.len().max(1)];
        for (k, x) in passes.iter().enumerate() {
            let pass = Pass { which: UVec4::from_array(*x) };
            pass_bytes[k * PASS_STRIDE as usize..][..16].copy_from_slice(bytemuck::bytes_of(&pass));
        }
        let pass_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("passes"), contents: &pass_bytes, usage: wgpu::BufferUsages::UNIFORM,
        });
        let mut entries: HashMap<&'static str, usize> = HashMap::new();
        let mut pipelines = vec![];
        let mut ops = vec![];
        for step in plan {
            match step {
                Plan::Copy(a, b) => ops.push(Op::Copy(a, b)),
                Plan::Clear(a) => ops.push(Op::Clear(a)),
                Plan::Dispatch { entry, bindings, pass, items } => {
                    let pipeline = *entries.entry(entry).or_insert_with(|| {
                        pipelines.push(device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                            label: Some(entry), layout: None, module: &module, entry_point: Some(entry),
                            compilation_options: Default::default(), cache: None,
                        }));
                        pipelines.len() - 1
                    });
                    // (The sum alone needs no parameters.)
                    let mut list = vec![];
                    if entry != "cg_sum" {
                        list.push(wgpu::BindGroupEntry { binding: 0, resource: buffers[&Buf::Params].as_entire_binding() });
                    }
                    if let Some(x) = pass {
                        let k = passes.iter().position(|y| *y == x).unwrap() as u64;
                        list.push(wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &pass_buffer, offset: k * PASS_STRIDE, size: wgpu::BufferSize::new(16),
                        }) });
                    }
                    for (binding, b) in &bindings {
                        list.push(wgpu::BindGroupEntry { binding: *binding, resource: buffers[b].as_entire_binding() });
                    }
                    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some(entry), layout: &pipelines[pipeline].get_bind_group_layout(0), entries: &list,
                    });
                    ops.push(Op::Dispatch { pipeline, group, groups: groups(items) });
                },
            }
        }
        let adapter_name = format!("{} ({:?})", info.name, info.backend);
        let speed = Self::fastest(sim);
        Ok(GpuSmoke { device, queue, buffers, pipelines, ops, readback, params, speed, adapter: adapter_name })
    }

    /// The fastest speed across a face of `sim`'s flow.
    fn fastest(sim: &SmokeSimulation) -> f64 {
        let flow = &sim.flow;
        [&flow.u.data, &flow.v.data, &flow.w.data].iter().flat_map(|d| d.iter()).fold(0f32, |m, x| m.max(x.abs())) as f64
    }

    /// The kernels and copies of a step.
    fn plan(params: &FluidParams, faces: [usize; 3], cells: usize) -> Vec<Plan> {
        let mut plan = vec![];
        let dispatch = |entry: &'static str, bindings: &[(u32, Buf)], pass: Option<[u32; 4]>, items: usize| Plan::Dispatch {
            entry, bindings: bindings.to_vec(), pass, items: items as u32,
        };
        let fields = [(U, Buf::U, Buf::U2, faces[0]), (V, Buf::V, Buf::V2, faces[1]), (W, Buf::W, Buf::W2, faces[2]),
                      (TEMPERATURE, Buf::T, Buf::T2, cells), (SOOT, Buf::S, Buf::S2, cells)];
        let copy_back = |plan: &mut Vec<Plan>, which: &[(u32, Buf, Buf, usize)]| {
            for (_, a, b, _) in which {
                plan.push(Plan::Copy(*b, *a));
            }
        };
        // The source.
        plan.push(dispatch("feed", &[(2, Buf::Solid), (3, Buf::T), (4, Buf::S), (5, Buf::V)], None, faces[1].max(cells)));
        // Everything carried along by the flow as it was.
        for (kind, src, dst, n) in fields {
            let pass = Some([kind, 0, 0, 0]);
            plan.push(dispatch("advect_forward_kernel", &[(2, Buf::U), (3, Buf::V), (4, Buf::W), (5, src), (6, Buf::Solid), (7, Buf::Fwd)], pass, n));
            plan.push(dispatch("advect_correct_kernel", &[(2, Buf::U), (3, Buf::V), (4, Buf::W), (5, src), (6, Buf::Solid), (7, Buf::Fwd), (8, dst)], pass, n));
        }
        copy_back(&mut plan, &fields);
        // Mixing, and the heat and soot decaying.
        plan.push(dispatch("eddy_viscosity_kernel", &[(2, Buf::U), (3, Buf::V), (4, Buf::W), (5, Buf::Nu)], None, cells));
        for (kind, src, dst, n) in fields {
            plan.push(dispatch("diffuse_kernel", &[(2, src), (3, Buf::Nu), (4, Buf::Solid), (5, dst)], Some([kind, 0, 0, 0]), n));
        }
        copy_back(&mut plan, &fields);
        // Forces, and the wind restored at the sides.
        plan.push(dispatch("vorticity_kernel", &[(2, Buf::U), (3, Buf::V), (4, Buf::W), (5, Buf::Omega)], None, cells));
        plan.push(dispatch("confinement_kernel", &[(2, Buf::Omega), (3, Buf::Force)], None, cells));
        for (kind, src, dst, n) in &fields[..3] {
            plan.push(dispatch("force_kernel", &[(2, *src), (3, Buf::T), (4, Buf::S), (5, Buf::Force), (6, Buf::Solid), (7, *dst)], Some([*kind, 0, 0, 0]), *n));
        }
        copy_back(&mut plan, &fields[..3]);
        // The projection: b (in Q) from the divergence, then conjugate gradients.
        plan.push(dispatch("divergence_kernel", &[(2, Buf::U), (3, Buf::V), (4, Buf::W), (5, Buf::Solid), (6, Buf::Q)], None, cells));
        plan.push(dispatch("cg_residual", &[(2, Buf::Links), (3, Buf::Diag), (4, Buf::Q), (5, Buf::Phi), (6, Buf::Mg)], None, cells));
        let partials = fluid::PARTIALS as usize;
        // r·z for iteration k in slot 2k, p·q in 2k + 1.
        let dot = |plan: &mut Vec<Plan>, which: u32, slot: usize| {
            plan.push(dispatch("cg_dot", &[(2, Buf::Mg), (3, Buf::P), (4, Buf::Q), (5, Buf::Partial)], Some([which, 0, 0, 0]), partials));
            plan.push(dispatch("cg_sum", &[(2, Buf::Partial), (3, Buf::Scalars)], Some([slot as u32, 0, 0, 0]), 1));
        };
        Self::vcycle(&mut plan, params);
        dot(&mut plan, fluid::DOT_RZ, 0);
        plan.push(dispatch("cg_direction", &[(2, Buf::Scalars), (3, Buf::Mg), (4, Buf::P)], Some([0, 0, 1, 0]), cells));
        for k in 0..ITERATIONS {
            plan.push(dispatch("cg_apply", &[(2, Buf::Links), (3, Buf::Diag), (4, Buf::P), (5, Buf::Q)], None, cells));
            dot(&mut plan, fluid::DOT_PQ, 2 * k + 1);
            plan.push(dispatch("cg_update", &[(2, Buf::Scalars), (3, Buf::P), (4, Buf::Q), (5, Buf::Phi), (6, Buf::Mg)],
                Some([2 * k as u32, 2 * k as u32 + 1, 0, 0]), cells));
            if k + 1 < ITERATIONS {
                Self::vcycle(&mut plan, params);
                dot(&mut plan, fluid::DOT_RZ, 2 * k + 2);
                plan.push(dispatch("cg_direction", &[(2, Buf::Scalars), (3, Buf::Mg), (4, Buf::P)],
                    Some([2 * k as u32 + 2, 2 * k as u32, 0, 0]), cells));
            }
        }
        for (kind, src, _, n) in &fields[..3] {
            plan.push(dispatch("subtract_kernel", &[(2, Buf::Phi), (3, Buf::Solid), (4, *src)], Some([*kind, 0, 0, 0]), *n));
        }
        // The fastest speed, for the next step.
        plan.push(Plan::Clear(Buf::Speed));
        for (kind, src, _, n) in &fields[..3] {
            plan.push(dispatch("speed_kernel", &[(2, *src), (3, Buf::Speed)], Some([*kind, 0, 0, 0]), *n));
        }
        plan
    }

    /// A V-cycle on the finest grid's right-hand side (r) from zero, into its potential (z):
    /// the preconditioner, as `pressure::Poisson::cycle`.
    fn vcycle(plan: &mut Vec<Plan>, params: &FluidParams) {
        let levels = params.counts.z as usize;
        let size = |l: usize| params.levels[l].x * params.levels[l].y * params.levels[l].z;
        let grid = |entry: &'static str, bindings: &[(u32, Buf)], l: usize, colour: u32, items: u32| Plan::Dispatch {
            entry, bindings: bindings.to_vec(), pass: Some([0, l as u32, colour, 0]), items,
        };
        let relax = |plan: &mut Vec<Plan>, l: usize, colour: u32| plan.push(grid("relax_kernel",
            &[(2, Buf::Links), (3, Buf::Diag), (4, Buf::Mg)], l, colour, size(l)));
        for l in 0..levels - 1 {
            for _ in 0..SWEEPS {
                relax(plan, l, 0);
                relax(plan, l, 1);
            }
            plan.push(grid("restrict_kernel", &[(2, Buf::Links), (3, Buf::Diag), (4, Buf::Mg)], l, 0, size(l + 1)));
        }
        for colours in [[0, 1], [1, 0]] {
            for _ in 0..COARSEST_SWEEPS {
                relax(plan, levels - 1, colours[0]);
                relax(plan, levels - 1, colours[1]);
            }
        }
        for l in (0..levels - 1).rev() {
            plan.push(grid("prolong_kernel", &[(2, Buf::Links), (3, Buf::Mg)], l, 0, size(l)));
            for _ in 0..SWEEPS {
                relax(plan, l, 1);
                relax(plan, l, 0);
            }
        }
    }

    /// Kernels launched a step.
    pub fn kernels(&self) -> usize {
        self.ops.iter().filter(|op| matches!(op, Op::Dispatch { .. })).count()
    }

    /// A step in which nothing crosses more than `courant` cells (as `SmokeSimulation::stable_step`).
    pub fn stable_step(&self, sim: &SmokeSimulation) -> f64 {
        sim.params.max_step.min(sim.params.courant * sim.params.cell / self.speed.max(1e-9))
    }

    /// One step of `dt` (s), the `steps`th.
    pub fn step(&mut self, sim: &SmokeSimulation, dt: f64, steps: u64) -> Result<(), String> {
        let p = &sim.params;
        self.params.step.y = dt as f32;
        self.params.mixing.y = (-p.cooling * dt).exp() as f32;
        self.params.mixing.z = (-p.dissipation * dt).exp() as f32;
        self.params.counts.x = steps as u32;
        self.queue.write_buffer(&self.buffers[&Buf::Params], 0, bytemuck::bytes_of(&self.params));
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let mut k = 0;
        while k < self.ops.len() {
            match &self.ops[k] {
                Op::Copy(a, b) => {
                    encoder.copy_buffer_to_buffer(&self.buffers[a], 0, &self.buffers[b], 0, None);
                    k += 1;
                },
                Op::Clear(a) => {
                    encoder.clear_buffer(&self.buffers[a], 0, None);
                    k += 1;
                },
                Op::Dispatch { .. } => {
                    // Kernels one after another in a pass (wgpu orders them by what they
                    // read and write).
                    let mut pass = encoder.begin_compute_pass(&Default::default());
                    while let Some(Op::Dispatch { pipeline, group, groups }) = self.ops.get(k) {
                        pass.set_pipeline(&self.pipelines[*pipeline]);
                        pass.set_bind_group(0, group, &[]);
                        pass.dispatch_workgroups(groups.0, groups.1, 1);
                        k += 1;
                    }
                },
            }
        }
        encoder.copy_buffer_to_buffer(&self.buffers[&Buf::Speed], 0, &self.readback, 0, None);
        let index = self.queue.submit(Some(encoder.finish()));
        self.readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("mapping the fluid's speed"));
        self.device.poll(wgpu::PollType::Wait { submission_index: Some(index), timeout: None }).map_err(|e| format!("GPU device lost ({})", e))?;
        let speeds: Vec<u32> = bytemuck::pod_collect_to_vec(&self.readback.get_mapped_range(..).unwrap());
        self.readback.unmap();
        self.speed = speeds[..3].iter().map(|b| f32::from_bits(*b)).fold(0f32, f32::max) as f64;
        Ok(())
    }

    /// Runs `sim` to `time` (s) on the GPU, reporting every simulated second as
    /// `SmokeSimulation::advance_to` does, and brings its state back.
    pub fn advance_to(&mut self, sim: &mut SmokeSimulation, time: f64, mut progress: impl FnMut(&SmokeSimulation)) -> Result<(), String> {
        let mut reported = sim.time.floor();
        while sim.time < time - 1e-9 {
            let dt = self.stable_step(sim).min(time - sim.time);
            self.step(sim, dt, sim.steps)?;
            sim.time += dt;
            sim.steps += 1;
            // (Reported as the CPU's iterations are.)
            sim.flow.iterations = ITERATIONS;
            if sim.time.floor() > reported {
                reported = sim.time.floor();
                progress(sim);
            }
        }
        self.download(sim)
    }

    /// Reads a buffer's first `out.len()` floats into `out`.
    fn read(&self, b: Buf, out: &mut [f32]) -> Result<(), String> {
        let bytes = 4 * out.len() as u64;
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("download"), size: bytes, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&self.buffers[&b], 0, &staging, 0, Some(bytes));
        let index = self.queue.submit(Some(encoder.finish()));
        staging.map_async(wgpu::MapMode::Read, .., |r| r.expect("mapping the fluid's fields"));
        self.device.poll(wgpu::PollType::Wait { submission_index: Some(index), timeout: None }).map_err(|e| format!("GPU device lost ({})", e))?;
        out.copy_from_slice(bytemuck::cast_slice(&staging.get_mapped_range(..).unwrap()));
        Ok(())
    }

    /// The state on the GPU into `sim`'s fields (its time and steps are kept by `advance_to`).
    pub fn download(&self, sim: &mut SmokeSimulation) -> Result<(), String> {
        self.read(Buf::U, &mut sim.flow.u.data)?;
        self.read(Buf::V, &mut sim.flow.v.data)?;
        self.read(Buf::W, &mut sim.flow.w.data)?;
        self.read(Buf::T, &mut sim.temperature.data)?;
        self.read(Buf::S, &mut sim.soot.data)?;
        let mut phi = vec![0f32; sim.flow.potential.len()];
        self.read(Buf::Phi, &mut phi)?;
        sim.flow.potential.iter_mut().zip(phi).for_each(|(x, y)| *x = y as f64);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::na::{Vector2, Vector3};
    use crate::procedural::smoke::{SmokeParams, Source};

    /// A small chimney in a breeze, beside a solid block.
    fn chimney() -> SmokeParams {
        SmokeParams {
            size: (32, 48, 24),
            cell: 0.125,
            source: Source { centre: Vector3::new(1., 0.4, 1.5), radius: 0.2, temperature: 150., soot: 1., speed: 1.5, flicker: 0.3 },
            solids: vec![(Vector3::new(2.2, 0., 1.), Vector3::new(2.6, 1.5, 2.))],
            wind: Vector2::new(0.5, 0.),
            ..SmokeParams::default()
        }
    }

    /// The soot's spread about its centroid (m), along each axis.
    fn spread(sim: &SmokeSimulation) -> Vector3<f64> {
        let c = sim.centroid().unwrap();
        let total: f64 = sim.soot.data.iter().map(|x| *x as f64).sum();
        let v: Vector3<f64> = (0..sim.soot.data.len()).map(|n| (sim.soot.position(n) - c).map(|x| x * x) * sim.soot.data[n] as f64).sum();
        (v / total).map(f64::sqrt)
    }

    /// The GPU's smoke against the CPU's, from the same start: its plume where the CPU's is
    /// and as wide (they part as chaotic flows do, so by their statistics), and its velocity
    /// left as divergence-free.
    #[test]
    fn test_the_gpus_smoke_is_the_cpus() {
        let time = 2.;
        let mut cpu = SmokeSimulation::new(chimney());
        let mut gpu_sim = SmokeSimulation::new(chimney());
        let mut gpu = match GpuSmoke::new(&gpu_sim, true) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("skipped: {}", e);
                return;
            },
        };
        println!("on {}", gpu.adapter);
        cpu.advance_to(time, |_| {});
        gpu.advance_to(&mut gpu_sim, time, |_| {}).unwrap();
        let (a, b) = (cpu.centroid().unwrap(), gpu_sim.centroid().unwrap());
        let (sa, sb) = (spread(&cpu), spread(&gpu_sim));
        let total = |s: &SmokeSimulation| s.soot.data.iter().map(|x| *x as f64).sum::<f64>();
        println!("steps {} and {}; centroids {:.3?} and {:.3?}; spreads {:.3?} and {:.3?}; soot {:.1} and {:.1}",
            cpu.steps, gpu_sim.steps, a.as_slice(), b.as_slice(), sa.as_slice(), sb.as_slice(), total(&cpu), total(&gpu_sim));
        assert!((a - b).norm() < 0.1, "the plumes' centroids are {:.3} m apart", (a - b).norm());
        assert!(((sa - sb).norm() / sa.norm()) < 0.1, "the plumes' spreads differ: {:?} and {:?}", sa, sb);
        assert!((total(&cpu) / total(&gpu_sim) - 1.).abs() < 0.05);
        // The divergence left after the GPU's projection, against the velocity's scale.
        let worst = gpu_sim.flow.divergence().iter().fold(0f64, |m, d| m.max(d.abs()));
        let scale = gpu.speed / gpu_sim.params.cell;
        println!("divergence left: {:.2e} of {:.2e}", worst, scale);
        assert!(worst < 0.01 * scale, "divergence {} left by the GPU's projection", worst);
    }

    /// The GPU's plume against the CPU's second by second, on the chimney of
    /// `RAYS_SMOKE_SIZE`'s grid in a breeze (`--ignored --nocapture`).
    #[test]
    #[ignore]
    fn measure_gpu_against_cpu() {
        let mut p = chimney();
        p.wind = Vector2::new(1.2, 0.);
        if let Ok(s) = std::env::var("RAYS_SMOKE_SIZE") {
            let v: Vec<f64> = s.split(',').map(|x| x.parse().unwrap()).collect();
            p.size = (v[0] as usize, v[1] as usize, v[2] as usize);
            p.cell = v[3];
            p.source.centre = Vector3::new(0.75 * v[0], 6., 0.5 * v[2]) * v[3];
            p.solids = vec![(p.source.centre - Vector3::new(0.4, 10., 0.4), p.source.centre + Vector3::new(0.4, -0.3, 0.4))];
        }
        let mut cpu = SmokeSimulation::new(p.clone());
        let mut gpu_sim = SmokeSimulation::new(p);
        let Ok(mut gpu) = GpuSmoke::new(&gpu_sim, true) else { return };
        for t in 1..=8 {
            cpu.advance_to(t as f64, |_| {});
            gpu.advance_to(&mut gpu_sim, t as f64, |_| {}).unwrap();
            let mean = |s: &SmokeSimulation| s.flow.u.data.iter().map(|x| *x as f64).sum::<f64>() / s.flow.u.data.len() as f64;
            println!("{} s: steps {} {}; centroids {:.2?} {:.2?}; mean u {:.3} {:.3}", t, cpu.steps, gpu_sim.steps,
                cpu.centroid().unwrap().as_slice(), gpu_sim.centroid().unwrap().as_slice(), mean(&cpu), mean(&gpu_sim));
        }
    }

    /// One step of the GPU's against the CPU's from the same state: where they differ most.
    #[test]
    #[ignore]
    fn measure_one_step() {
        let mut p = chimney();
        p.wind = Vector2::new(1.2, 0.);
        let mut cpu = SmokeSimulation::new(p);
        cpu.advance_to(3., |_| {});
        let mut gpu_sim = cpu_copy(&cpu);
        let Ok(mut gpu) = GpuSmoke::new(&gpu_sim, true) else { return };
        let dt = cpu.stable_step();
        let steps = cpu.steps;
        cpu.step(dt);
        gpu.step(&gpu_sim, dt, steps).unwrap();
        gpu.download(&mut gpu_sim).unwrap();
        let worst = |a: &crate::fluid::Field<f32>, b: &crate::fluid::Field<f32>, name: &str| {
            let (mut m, mut at) = (0f32, 0);
            for n in 0..a.data.len() {
                let d = (a.data[n] - b.data[n]).abs();
                if d > m { m = d; at = n; }
            }
            let scale = a.data.iter().fold(0f32, |m, x| m.max(x.abs()));
            println!("{}: worst {:.3e} of {:.3e} at {:?} ({} vs {})", name, m, scale, a.ijk(at), a.data[at], b.data[at]);
        };
        worst(&cpu.flow.u, &gpu_sim.flow.u, "u");
        worst(&cpu.flow.v, &gpu_sim.flow.v, "v");
        worst(&cpu.flow.w, &gpu_sim.flow.w, "w");
        worst(&cpu.temperature, &gpu_sim.temperature, "temperature");
        worst(&cpu.soot, &gpu_sim.soot, "soot");
        let phi = cpu.flow.potential.iter().zip(&gpu_sim.flow.potential).fold(0f64, |m, (a, b)| m.max((a - b).abs()));
        println!("potential: worst {:.3e} of {:.3e}", phi, cpu.flow.potential.iter().fold(0f64, |m, x| m.max(x.abs())));
    }

    fn cpu_copy(sim: &SmokeSimulation) -> SmokeSimulation {
        let mut c = SmokeSimulation::new(sim.params.clone());
        c.flow.u.data = sim.flow.u.data.clone();
        c.flow.v.data = sim.flow.v.data.clone();
        c.flow.w.data = sim.flow.w.data.clone();
        c.flow.potential = sim.flow.potential.clone();
        c.temperature.data = sim.temperature.data.clone();
        c.soot.data = sim.soot.data.clone();
        c.time = sim.time;
        c.steps = sim.steps;
        c
    }

    /// The GPU's step against the CPU's on the default chimney's grid
    /// (`cargo test --release --features gpu measure_gpu_smoke -- --ignored --nocapture`;
    /// `RAYS_SMOKE_SIZE="nx,ny,nz,cell,steps"` for another).
    #[test]
    #[ignore]
    fn measure_gpu_smoke() {
        let mut p = SmokeParams::default();
        let mut steps = 40;
        if let Ok(s) = std::env::var("RAYS_SMOKE_SIZE") {
            let v: Vec<f64> = s.split(',').map(|x| x.parse().unwrap()).collect();
            p.size = (v[0] as usize, v[1] as usize, v[2] as usize);
            p.cell = v[3];
            steps = v[4] as usize;
            p.source.centre = Vector3::new(0.25 * v[0], 4., 0.5 * v[2]) * v[3];
        }
        let mut sim = SmokeSimulation::new(p);
        let mut gpu = match GpuSmoke::new(&sim, true) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("skipped: {}", e);
                return;
            },
        };
        println!("on {}", gpu.adapter);
        // The first steps compile and warm up.
        gpu.step(&sim, 0.01, 0).unwrap();
        let start = web_time::Instant::now();
        for k in 0..steps {
            let dt = gpu.stable_step(&sim);
            gpu.step(&sim, dt, k as u64 + 1).unwrap();
            sim.time += dt;
        }
        let s = start.elapsed().as_secs_f64();
        println!("{} steps in {:.2} s, {:.1} ms a step ({} kernels), {:.2} s simulated", steps, s, 1000. * s / steps as f64, gpu.kernels(), sim.time);
    }
}
