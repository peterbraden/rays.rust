# Plan

Eight workstreams. Each lists what we know (verified in the code or by measurement) separately
from what we are assuming, and the questions that need answering before work starts.

Status: a working document. Sections 1 to 8 are the original workstreams, several since
built (the wavefront integrator, flare, spectral rendering and more: `CLAUDE.md` lists what
exists); sections 12 onwards are current (the GPU path, the scheduler, the world from one
seed, one renderer on either device, render reports, and water in section 24), each saying
what is done, with measurements, and what is next; section 28 is a review of the codebase
(November 2026), its bugs and architecture, every item pending a decision.


## Process

This is a learning project. Each workstream begins with a literature review of the classic
papers on the technique:

1. Compile a reading list, verifying each reference (authors, title, venue, year, a working
   link) and that it says what we claim it says.
2. Implement, citing the papers in literate docstrings and in a "Reading for review" section of
   the PR. You read them while reviewing; work doesn't wait on the reading.

The code is literate: module and item docstrings discuss the papers alongside the
implementation. They explain the technique, give the key definitions and equations, map the
paper's symbols to the code's variables, note where the code simplifies or departs from the
paper, and keep open questions visible. `src/ocean.rs` (Tessendorf) is the model.

The reading lists below are candidates from memory and are unverified until step 1 checks
them.


## Decisions

- Point lights switch to physically based inverse-square falloff, as the only behaviour.
  Existing scenes with point lights need their intensities retuned (this includes demo scenes,
  so their PNGs need re-rendering afterwards).
- Reference images are downloaded from published sources, rather than rendered locally with
  another renderer. Prefer sources that publish the scene description with the image (eg.
  Bitterli's rendering resources), so parameters can be matched.
- Large assets (meshes, reference images) are fetched by a script, with each asset's source and
  licence recorded. Scene files and small references are committed.
- GPU: the goal is both an interactive preview and faster final renders, preview first.


## 1. Standard test scenes and reference comparisons

Goal: render well-known scenes from the graphics literature in our scene format, keep reference
images from established renderers alongside them, and diff our output against those references
to catch regressions.

### Source survey (full notes: survey written during planning, summarised here)

Verified:

- Bitterli's Rendering Resources: each Tungsten zip contains the full `scene.json`, a
  `LICENSE.txt`, a linear half-float EXR reference and a tone-mapped PNG. The PNGs use Tungsten's
  "filmic" curve, so only the EXRs are usable for diffs. Tungsten's `fov` is horizontal.
  - Cornell box: CC0, 1024x1024, 3.4 MB, EXR reference. Mitsuba 3 and pbrt-v4 conversions ship
    the same EXR.
  - Veach MIS: CC0, 1280x720 EXR; needs Beckmann microfacet copper, sphere emitters specified by
    power, and multiple importance sampling.
  - Other small scenes are CC0 but need features we lack (photon-mapped caustics, participating
    media, microfacet metals, environment maps, textures); the teapot environment map is
    non-commercial.
- Original Cornell data: measured geometry, spectral reflectance and light emission, camera data
  (vertical FOV about 39.3 degrees), photographs (TIFF, EXR). No licence beyond a copyright
  notice, so terms are unclear.
- pbrt-v4-scenes: publishes reference EXR and PNG renders (renderer not stated; presumably
  pbrt-v4). About 7 GB, per-scene licences.
- Haines' SPD: code CC0 (MIT fallback) on GitHub, with 512x512 POV-Ray PNGs; render settings
  are unpublished and NFF light intensity is undefined, so references are qualitative only.
- Stanford scans: PLY; bunny 69k triangles (4.9 MB), dragon 1.13M, Happy Buddha 1.09M. Research
  use or free redistribution with credit; commercial use needs permission. The dragon and Buddha
  must not be subjected to Boolean operations. No reference images.
- Ray Tracing in One Weekend: CC0. The final scene is not reproducible (unseeded `rand()`, JPEG
  reference, gamma 2 output). The earlier "view-distant" image (`img-1.20`, 400x225 PNG) is
  deterministic.
- Furnace test: pbrt-v4's `src/pbrt/cpu/integrators_test.cpp` (Apache-2.0) asserts that inside a
  unit sphere of diffuse reflectance 0.5, with a point light of intensity pi at its centre,
  radiance averages 1: (pi / r^2 x 0.5 / pi) direct, divided by (1 - 0.5) for interreflection.
  This relies on inverse-square point lights (#62).
- NVIDIA FLIP: BSD-3-Clause; a command-line tool reading EXR and PNG, and a Python package
  (`flip-evaluator`). The Rust crate `nv-flip` (MIT/Apache-2.0/Zlib) accepts only 8-bit images,
  so it handles LDR comparisons only.

### First three scenes (recommended by the survey)

1. Furnace tests from pbrt-v4: closed-form answers, nothing to download or license. Needs a
   float framebuffer readout (radiance 1.0 sits at the 8-bit clipping point), and correct
   shading of surfaces seen from inside (to verify: `scatter_lambertian` and `diffuse` use the
   outward normal, so the inside of a sphere may currently render black).
2. Bitterli Cornell box (CC0, linear EXR): buildable now by baking its quads and cubes into an
   OBJ, with the light as a diffuse-light quad. Needs Tungsten's horizontal FOV, an EXR reader in
   the harness, and ideally area-light sampling (the light is small, so convergence is slow).
   The reference's sample count is unknown, so compare with tolerance.
3. Ray Tracing in One Weekend "view-distant": spheres with Lambertian, fuzzy metal and
   dielectric. Needs a gradient sky background, a gamma-2 output transfer, an index of
   refraction below 1 (or nested media) for the air bubble, and the book's vertical FOV
   convention.

Later: Veach MIS (microfacet BRDFs, MIS), pbrt-v4 `killeroo-simple` (translate/scale, coated
material, area light), Stanford meshes (performance), SPD (qualitative).

### Comparison approach

- Diff images with a perceptual metric (NVIDIA FLIP) and plain RMSE, with tolerances, as Monte
  Carlo noise means output never matches exactly.
- Analytic tests (furnace, a single Lambertian plane under a light) can run in `cargo test`;
  scene and reference comparisons are slower, so they run as a separate harness or in CI.

### Known

- Point lights have no inverse-square falloff (`material/functions.rs`, `diffuse`). Every
  physically based reference renderer has falloff, so lit scenes cannot match references without
  changing this, or adding falloff as an option.
- There are no area lights or quad primitives. The Cornell box needs a rectangular emitter
  (emissive geometry works for this, but converges slowly without light sampling).
- Our material models differ from other renderers' in detail (eg. Plastic is a Fresnel coat with
  probabilistic selection; metal fuzz follows Ray Tracing in One Weekend, not a microfacet model).
  Only Lambertian, perfect mirrors and dielectrics are likely to match closely.
- Output is now linear with sRGB encoding (#59), which is the convention the references use.

### Assumptions to verify

- That published references come with enough detail (camera, exposure, tone mapping, sample
  count) to reproduce them. Where exposure is unknown, the diff fits a single exposure scale
  before comparing; where tone mapping is unknown, the scene is unsuitable.
- That each asset's licence permits redistribution from our fetch script, or at least linking
  to the original. Stanford models permit research use; Bitterli's scenes carry individual CC
  licences.
- That published references are converged (low noise); if not, tolerances must allow for noise
  in both images.

### Steps

1. Inverse-square falloff for point lights; retune existing scenes.
2. Analytic tests in `cargo test`: furnace test, single plane under a light. Done: the
   furnace test (#68); the plane under a light is covered by the falloff test (#62).
3. Survey sources and licences; pick the first three scenes (likely Cornell box, a Stanford
   mesh, an SPD scene) where published references come with their parameters.
4. Fetch script (`scripts/fetch-assets`), recording source and licence per asset.
5. Comparison harness: render, fit exposure, compute FLIP and RMSE, write a diff image, fail
   above a tolerance. References are linear EXR, so the harness needs either our own EXR output
   (an `ImageWriter` for `.exr`, which the output stage from #59 allows) or must sRGB-encode the
   reference before an 8-bit comparison. HDR FLIP needs the command-line tool or Python package.
6. Primitives the chosen scenes need (quad and area lights for the Cornell box; see 4).

Status: steps 1-5 done for the furnace (#68) and the Cornell box (#69-#72). Against Tungsten's
Cornell box our exposure fit is 0.9914 (absolute brightness within 1%), with the remaining
error mostly noise; the systematic part (about 0.017 RMSE) sits at the light's edges, likely
reconstruction-filter differences. Area-light sampling (#73) cut mean FLIP from 0.078 to 0.018
at 1024 spp; the light-edge residual is now essentially all that remains. Next: the Ray
Tracing in One Weekend scene; a tent reconstruction filter, to test the light-edge
explanation; multiple importance sampling (Veach and Guibas 1995) once glossy materials are
compared.

### Reading (candidates, unverified)

- Goral, Torrance, Greenberg, Battaile, "Modeling the Interaction of Light Between Diffuse
  Surfaces", SIGGRAPH 1984 (origin of the Cornell box).
- Kajiya, "The Rendering Equation", SIGGRAPH 1986.
- Haines, "A Proposal for Standard Graphics Environments", IEEE CG&A 1987 (SPD).
- Andersson et al., "FLIP: A Difference Evaluator for Alternating Images", HPG 2020.
- Pharr, Jakob, Humphreys, "Physically Based Rendering", 4th ed. (point lights, furnace tests).


## 2. Performance review

Goal: find low-cost speed-ups. A profiling pass should come first, as the renders currently
running in the background would distort any measurement now.

### Candidates from the code reviews (before measuring)

- Sky: every ray that escapes integrates atmospheric scattering numerically (16 view samples x 8
  light samples, `skysphere.rs`). The sky depends only on direction, so it could be precomputed
  into a lookup table or environment map.
- Octree traversal (`octree.rs`): collects candidates from every leaf along the whole ray,
  including beyond the nearest hit and beyond `max`; clones a `Vec` per leaf; recomputes
  `1/rd` at every node; then sorts and deduplicates. Front-to-back traversal with early exit
  would cut most intersection tests.
- Octree versus BVH: items spanning octants are duplicated into every child; a BVH built with
  the surface area heuristic is the standard choice and usually much faster for meshes.
- Scene graph octree depth is hard-coded to 2 (`scenefile.rs`).
- `Intersection` holds an `Arc<SceneObject>`, so every hit clones an `Arc` (an atomic increment).
- Triangle intersection calls `panic_if_nan` on vectors in the hot path.
- `rand()` calls `thread_rng()` each time; ocean `randn` builds a `Normal` per call.
- Fireworks intersect their particle octree twice per hit (`FireworkMaterial::scatter`).
- Lambertian light sampling (#60) adds one shadow ray per light per diffuse hit, which made the
  smoke test about 25% slower.
- Everything is `f64`. `f32` halves memory traffic but risks precision problems in large scenes
  such as the ocean and sky, which use planet-scale coordinates.

### Measured (Instruments Time Profiler, Apple M2, release build with symbols, at #64)

Benchmarks are scaled-down copies of demo scenes; render time excludes scene loading.

| Scene | Size, samples | Render | Rays/s |
|---|---|---|---|
| smoke (mesh, box terrain, sky, lights) | 400x200, 8 | 3.2 s | 0.8M |
| spheres | 320x240, 36 | 1.28 s | 7.7M |
| sky | 400x166, 50 | 1.45 s | 7.2M |
| ocean (`fourier_size` 256) | 240x100, 16 | 3.0-4.1 s | 0.22-0.29M |
| fireworks | 200x200, 16 | 1.8-2.1 s | 3.2-3.8M |

Where the time goes:

- Octree candidate collection (`OctreeNode::naive_intersection`) is 85% of the smoke test and
  79% of the ocean, inclusive. It allocates, clones and flattens a `Vec` per node, collects
  every leaf along the whole ray, then sorts and deduplicates; allocation and copying alone are
  20-25% of samples. The triangle tests themselves are about 1%.
- In the sky scene, `exp` is 63% of samples: the atmospheric integral (16 x 8 samples per
  escaped ray).
- Direct-lighting shadow rays are 36% of the smoke test; they use the full nearest-hit search,
  where an any-hit occlusion query would do.
- Ocean scene loading is about 8% of its run (the tile build, including four unused FFTs);
  `Arc` clone and drop per hit is about 6% of the sky scene.

### Candidate changes, by measured payoff (each needs its reading first)

1. Octree traversal without allocation, front to back, stopping at the nearest hit; or a BVH
   (reading: Glassner 1984; Revelles et al., "An Efficient Parametric Algorithm for Octree
   Traversal", 2000, which `octree.rs` has a broken, commented-out attempt at; Goldsmith and
   Salmon 1987; MacDonald and Booth 1990).
2. Sky lookup table (reading: Nishita et al. 1993; Bruneton and Neyret, "Precomputed
   Atmospheric Scattering", 2008; Hillaire, "A Scalable and Production Ready Sky and Atmosphere
   Rendering Technique", 2020).
3. Any-hit occlusion queries for shadow rays.
4. Skip the unused slope FFTs in the ocean build; avoid the `Arc` clone per hit.

### Status

Done: candidates 1-3. A bounding volume hierarchy built with the surface area heuristic
(`bvh.rs`) replaced the octree everywhere (scene, meshes, ocean, CSG unions, box terrain,
fireworks), with any-hit queries for shadow rays and ray ranges passed through `Geometry`; the
sky is a lookup table. (CSG unions in fact kept their parts in an octree until November 2026,
when they moved to a `GeometrySet` and `octree.rs` was removed; it is in the history.) The
octree (`octree.rs`) was kept, unused, with its own improvements
(Revelles et al. traversal, a limit on items copied by a split, triangle leaves tested four at
a time with vector instructions) for comparison. Rendering on 4 cores, against the octree as it
was: ocean-boat about 16 times faster, the cornell box and demo 6 times, spheres-on-water 5
times. Batched
(SIMD) triangle tests gave nothing with the BVH's small leaves; `-C target-cpu=native` gave
nothing measurable either.

### Reading (candidates, unverified)

- Glassner, "Space Subdivision for Fast Ray Tracing", IEEE CG&A 1984 (octrees).
- Goldsmith and Salmon, "Automatic Creation of Object Hierarchies for Ray Tracing", IEEE CG&A
  1987, and MacDonald and Booth, "Heuristics for Ray Tracing Using Space Subdivision", 1990
  (bounding volume hierarchies, the surface area heuristic).
- Wald, Boulos, Shirley, "Ray Tracing Deformable Scenes Using Dynamic Bounding Volume
  Hierarchies", ACM TOG 2007 (binned SAH construction).
- Arvo and Kirk, "Particle Transport and Image Synthesis", SIGGRAPH 1990 (Russian roulette).


## 3. GPU acceleration (brainstorm; superseded by 12)

### Known constraints in the current architecture

- Polymorphism is via `Box<dyn Geometry>` and `Box<dyn MaterialModel>`; GPUs cannot run trait
  objects or virtual dispatch.
- `trace` is recursive; shaders need an iterative loop that carries path throughput.
- Acceleration structures are pointer-based (`Box` children, `Arc` items), and must be flattened
  into arrays.
- Several objects are procedural and run complex code per ray: the sky's scattering integral,
  the ocean's repeating tiles, CSG, fireworks.
- The development machine is a Mac, so CUDA is not available locally.

### Options

- wgpu compute shaders (WGSL): Rust-native and portable (Metal, Vulkan, DX12). Write a separate
  GPU path tracer kernel over a flattened scene (triangles, spheres, BVH nodes, a material
  table). This is the most realistic route.
- rust-gpu: write the kernels in Rust compiled to SPIR-V, so some maths can be shared with the
  CPU code. Still no trait objects or allocation; the project's maturity needs checking.
- Hardware ray tracing (Metal ray tracing on Apple silicon, Vulkan ray query): fastest
  intersection, but platform-specific. wgpu's ray query support is experimental and, as far as I
  know, not yet available on Metal; this needs checking.
- Hybrid wavefront: batch rays on the CPU, intersect on the GPU, shade on the CPU. Keeps
  existing materials, but transfer overhead often cancels the gain.

### Prerequisites that would also help the CPU

- A data-oriented scene representation: flat geometry arrays, a BVH, materials as an enum or
  parameter table rather than trait objects.
- An iterative path loop with explicit throughput (it would also make Russian roulette use the
  whole path's throughput rather than one bounce's weight).
- Sky as a precomputed environment map; ocean tessellated to a finite triangle patch or tiled
  via instancing.

### Direction (preview first, then final quality)

- Start with a wgpu compute preview that supports only what flattens easily: triangles,
  spheres, planes, Lambertian, metal, dielectric, emissive, a sky lookup table. Unsupported
  objects are skipped or drawn flat, which a preview tolerates.
- Grow towards final quality by moving the CPU renderer onto the same flattened scene
  representation, so both paths share scene data and can be diffed against each other with the
  harness from workstream 1.

### Open questions

- Is keeping both a CPU and a GPU path acceptable long term, or should the GPU path eventually
  replace the CPU one?
- What should the preview window be (winit window, or progressive PNG written to disk)?

### Reading (candidates, unverified)

- Purcell, Buck, Mark, Hanrahan, "Ray Tracing on Programmable Graphics Hardware", SIGGRAPH 2002.
- Aila and Laine, "Understanding the Efficiency of Ray Traversal on GPUs", HPG 2009.
- Laine, Karras, Aila, "Megakernels Considered Harmful: Wavefront Path Tracing on GPUs", HPG
  2013.


## 4. Missing primitives

### Known: what exists

Sphere; plane (horizontal only, `Plane { y }`); triangle; mesh and smooth mesh (OBJ); box
(axis-aligned only); CSG union and difference; rotation transform; repeating mesh (ocean);
procedural box terrain, ocean, fireworks; skysphere; homogeneous fog; point lights;
emissive surfaces via `diffuse-light`.

### Gaps, roughly by usefulness

- ~~Transforms: translate and scale, and instancing.~~ Done: `transform` and named
  `geometries`.
- Arbitrary-orientation plane, disc, quad/rectangle.
- Area lights: quad, disc and sphere emitters with light sampling. Needed for the Cornell box and
  soft shadows. Directional (sun) light and spot light.
- Cylinder, cone, torus, capsule.
- CSG intersection.
- Environment lighting from an HDR image.
- Texture coordinates: `RawIntersection` has no UV, so image textures and normal maps are
  impossible today. Adding UV is a prerequisite for many of the above.
- Heightfields, implicit/SDF surfaces (ray marched), Bezier patches (the original Utah teapot
  format), curves/hair, subdivision surfaces, displacement.

### Reading (candidates, unverified)

- Roth, "Ray Casting for Modeling Solids", Computer Graphics and Image Processing 1982 (CSG).
- Hart, "Sphere Tracing: A Geometric Method for the Antialiased Ray Tracing of Implicit
  Surfaces", The Visual Computer 1996.
- Shirley and Wang, "Distribution Ray Tracing: Theory and Practice", 1992, and PBR's chapters on
  shapes and light sampling (area lights).


## 5. Animation

Goal: render sequences of frames at times t, eg. ocean waves evolving.

### Known

- The ocean takes a `time` parameter, applied to the wave phase (#45), but builds its mesh once
  at load, so each frame needs the mesh rebuilt (currently several seconds at `fourier_size`
  1024; the initial spectrum `h0` could be kept and only the time step recomputed).
- Fireworks take a `time` parameter.
- `ray.rs` defines an unused `RayX` with a `time` field.
- The scene is parsed once into immutable objects; nothing is a function of time.

### Plan

- Scene-level time: a frame range and rate (`"animation": { "frames": N, "fps": F }` or CLI
  `--frames`, `--time`), with `t` passed to time-dependent objects at build time.
- Output naming `<scene>.0001.png` etc.; optionally assemble with ffmpeg.
- Per-frame rebuild of time-dependent objects only, keeping static geometry (and its
  acceleration structures) between frames.
- Later: keyframed object and camera properties; motion blur via a shutter interval and a
  per-ray time (`RayX`).

### Questions

- How should time-varying properties be expressed: only built-in (ocean, fireworks) to begin
  with, or general keyframes on any numeric property?

### Reading (candidates, unverified)

- Cook, Porter, Carpenter, "Distributed Ray Tracing", SIGGRAPH 1984 (motion blur via ray time).
- Tessendorf, "Simulating Ocean Water", SIGGRAPH course notes 2001 (time evolution of the
  spectrum).


## 6. Volumetrics: ground fog and bounded fog volumes

### Known

- Fog and haze now come from the boundary layer's sounding (`weather::boundary_layer`,
  `procedural::fog`, `"boundary_layer"`; docs/weather.md): surface and capping inversions,
  moisture and aerosol, with fog where the air is chilled below its dew point, pooling in
  valleys and maturing into a saturated layer, and the weather's cumulus decided by a thermal's
  ascent through the same sounding. `"fog"` (`HomogenousFog`) and `"valley_fog"` remain as
  shapes given by hand. Open: fog's own radiative cooling and its burning off through a
  morning in time (done: `Weather::surface_budget`); advection fog carried by the wind; the
  skysphere's aerosol (done: it takes the boundary layer's, `share_haze_with_sky`).

- The earlier `volumetrics` branch is fully merged. The only unmerged volumetric work is
  `feature-sky-clouds` (see 7).
- `HomogenousFog` is an infinite medium, now sampled with Beer-Lambert (#43). It is implemented
  as a geometry that returns a random hit distance, rather than as a medium the ray travels
  through.
- `LowAltitudeFog` exists as a stub (`scatter` is a TODO).
- `scene.air_medium` is parsed but never used.
- There is no notion of the medium a ray is currently in, so refraction into or out of a
  volume, or a ray starting inside a fog volume, is not tracked.

### Plan

- Bounded volumes: a medium attached to a closed geometry (box, sphere, mesh); on entering,
  sample a free-flight distance against the exit distance.
- Height fog: density varying with altitude (exponential falloff), sampled by delta tracking
  (Woodcock) or by analytic integration for the exponential profile.
- Phase function: Henyey-Greenstein (the clouds branch has one).
- Light sampling inside media (shadow rays with transmittance), otherwise fog lit only by
  bounced paths converges slowly.

### Reading (candidates, unverified)

- Henyey and Greenstein, "Diffuse Radiation in the Galaxy", Astrophysical Journal 1941.
- Woodcock et al., delta tracking, 1965 (reactor physics; usually cited via Novak et al.).
- Novak et al., "Monte Carlo Methods for Volumetric Light Transport Simulation", Eurographics
  STAR 2018.


## 7. Clouds

### Known

- `feature-sky-clouds` (3 commits, also on `origin`, 17 behind `master`) adds a `CloudLayer`
  participating medium (ray-marched, noise-driven density, Henyey-Greenstein phase), sky
  integration, two demo scenes and `docs/cloud_implementation.md`. Its noise module has since
  reached `master` via the noise PR, so rebasing will conflict there.
- `combined_noise::density_field` on `master` is a cloud density function (fBm minus Worley,
  with distance falloff).

### Plan

- Rebase `feature-sky-clouds` onto the current stack, keeping master's noise module, then review
  its marching and lighting against the volumetrics work in 6, so clouds become one kind of
  bounded or layered medium rather than a separate mechanism.
- Cloud lighting: sun transmittance through the cloud (shadow marching), multiple scattering
  approximation, and the sky as ambient light.

### Reading (candidates, unverified)

- Nishita et al., "Display of the Earth Taking into Account Atmospheric Scattering", SIGGRAPH
  1993 (the sky model we use).
- Schneider, "The Real-time Volumetric Cloudscapes of Horizon Zero Dawn", SIGGRAPH Advances in
  Real-Time Rendering course 2015.
- Worley, "A Cellular Texture Basis Function", SIGGRAPH 1996; Perlin, "An Image Synthesizer",
  SIGGRAPH 1985.


## 8. Literate documentation of existing techniques

Goal: bring code written before this convention up to the literate standard, after you have
read the relevant papers. Each module gets a docstring pass, not code changes.

### Known: techniques already implemented without sources

Schlick's Fresnel approximation and refraction (`material/functions.rs`); the Moller-Trumbore
ray-triangle test (`shapes/triangle.rs`); Tessendorf ocean waves (`ocean.rs`; its open question
about the units of A was resolved by #53); the Nishita sky (`skysphere.rs`); Perlin and Worley
noise (`noise.rs`); Russian roulette (#58); cosine-weighted hemisphere sampling (#40);
Beer-Lambert free-flight sampling for fog (#43); sRGB encoding and Reinhard tone mapping (#59);
point-light falloff and next-event estimation (#60, #62); octree acceleration (`octree.rs`).

### Plan

- Verified reading list per module (as in Process), you read, then a docstring pass module by
  module.
- Done: `ocean.rs` (#63), against Tessendorf's 2004 notes, which you had already read.


## 9. Procedural terrain: noise, rivers and glaciers

Goal: terrain that scales to a whole planet, starting from seeded noise and shaped by real
geomorphic processes (river valley erosion, glaciation), as a function of seed and time so the
processes can be animated.

### Done (`src/terrain/`, literate docstrings in each module)

- Grid (`domain.rs`): a graph of cells covering a whole planet (equiangular cubed sphere) or a
  square patch of one. Processes are written once against the graph.
- Planet (`planet.rs`): continents, mountain belts and an uplift field from seeded noise, as
  functions of direction, so a patch is a window onto the same planet at higher resolution.
- Flow routing (`flow.rs`): Priority-Flood+epsilon, steepest descent, drainage area.
- Rivers and hillslopes (`fluvial.rs`): implicit stream power, linear diffusion. Tested against
  the steady-state slope-area relation.
- Glaciers (`glacier.rs`): ELA by latitude with ~100 kyr cycles, capped linear mass balance,
  semi-implicit shallow ice flow (incomplete-Cholesky conjugate gradients, Picard iteration,
  adaptive steps bounded by stiffness, speed capped at 1 km/yr) with a conservative flux
  limiter; tested against Halfar's dome and a plateau ice cap reaching steady state. Erosion
  proportional to sliding speed taken from the ice fluxes.
- Geology (`planet.rs`, `simulation.rs`): the ground is bedrock (folded strata of alternating
  hardness, regional variation) under volcanic rock under sediment, each with its own
  erodibility for rivers and glaciers.
- Sediment (`fluvial.rs`): erosion-deposition after Yuan et al. 2019 (G = 1), lakes trap
  sediment to their spill level, glacial erosion feeds meltwater sediment into the rivers, so
  alluvial valley floors, filled lake basins and outwash form.
- Volcanoes (`volcano.rs`): vents from a seeded planet-wide lattice (random spacing, as de
  Bremond d'Arcs et al. 1995 found), cones, and DOWNFLOW-style lava flows (Favalli et al.
  2005); eruption rates after White et al. 2006.
- Deltas (`marine.rs`): river sediment reaching the sea is laid at the mouth and spread by
  depth-dependent diffusion (Kaufman et al. 1991; Rivenæs 1992) that moves only sediment; sea
  cells built above sea level become land, so deltas prograde.
- Meanders (`channel.rs`): a sub-grid centreline model on low-gradient reaches of large rivers
  (Ikeda et al. 1981; Howard and Knutson 1984), confined to the valley floor, with neck
  cutoffs leaving ox-bow lakes that fill over centuries. Rivers on patches are drawn as lines
  at their hydraulic-geometry widths (Leopold and Maddock 1953) rather than as whole cells.
- Time (`simulation.rs`): operator splitting, deterministic and resumable; morphological
  acceleration (MORFAC) for glacial erosion.
- Scene object `"type": "landscape"` (`object.rs`), maps (`map.rs`), demo
  `demo/scenes/terrain-alpine.json`.

### Measured

- A 96 x 96 patch of 500 m cells (48 km) through one 100 kyr glacial cycle: about 6 minutes on
  one core, nearly all of it ice flow around the glacial maximum. Ice covers almost the whole
  range at the maximum (about 1.4 km at its thickest, in basins), and at 100 kyr the valleys are
  broad troughs with cirque glaciers left on the peaks.
- The whole planet at 64 x 64 x 6 cells (about 170 km each): 20 kyr in under 4 seconds.

### Known limitations and open questions

- No moraines (glacial debris goes straight to the rivers). Lakes fill flat (no lake deltas:
  filling from the inlet built kilometre-high sediment cliffs on 500 m cells). Marine
  diffusivity constants are typical values, not fitted.
- Meanders don't change the grid (no lateral erosion of valley walls or reworking of the
  floodplain), are only on patches, and are reset when a reach's downstream end moves (reaches
  are re-found every 1000 years). Howard and Knutson's nonlinear R0(r/w) is simplified to the
  linear form; no chute cutoffs, avulsion or braiding. The sediment-to-bedrock erodibility ratio (3) and lava's (0.3) are
  model choices; no source found for typical values.
- Volcanoes: no craters, calderas, explosive (tephra) deposits or lahars; cones are linear in
  profile; vents don't respond to tectonics or to loading.
- No isostasy (ice loading, erosional unloading), no sea-level change with the ice ages.
- Ice: temperate everywhere; SIA is poor on steep, narrow valleys (Cordonnier et al. 2023 use
  higher-order flow); the flux limiter is cruder than Jarosch et al.'s MUSCL scheme.
- Mass balance constants (β, ṁ_max, ELA range and glacial depression), Glen's A, and our
  sliding coefficient need checking against sources (Cuffey and Paterson; IGM's defaults).
  Sliding ignores water pressure; with A_s ten times larger, basins were dug kilometres deep.
- The ice solver's regularisations (speed cap, stiffness-bounded steps, MORFAC = 10) are
  pragmatic; a multigrid solver or a higher-order flow emulator (as Cordonnier et al. 2023)
  would be the principled routes to speed and accuracy.
- Planet scale: the whole planet runs at coarse resolution (eg. 64 x 64 x 6 cells is about 170
  km each) and a patch at fine resolution, independently. Multi-resolution coupling (a patch
  taking its boundary from the evolved planet) is the next step to "scales to a planet".
- Uplift is constant in time; plate motion would move belts.
- Rendering uses the octree over a triangle mesh; a heightfield intersector would be faster.
- Animation: a `Terrain` advances incrementally, but the renderer rebuilds the scene per run.
  With workstream 5, frames could advance one `Terrain`. With MORFAC > 1, ice responds too
  slowly relative to the climate to be animated faithfully.

### Reading (verified bibliographic details; claims checked from abstracts unless noted)

- Braun and Willett, "A very efficient O(n), implicit and parallel method to solve the stream
  power equation governing fluvial incision and landscape evolution", Geomorphology 180-181,
  2013, doi:10.1016/j.geomorph.2012.10.008.
- Cordonnier, Braun, Cani, Benes, Galin, Peytavie, Guérin, "Large Scale Terrain Generation from
  Tectonic Uplift and Fluvial Erosion", Computer Graphics Forum 35(2), 2016,
  doi:10.1111/cgf.12820.
- Cordonnier et al., "Forming Terrains by Glacial Erosion", ACM TOG 42(4), 2023,
  doi:10.1145/3592422 (ice flow by a CNN emulator of higher-order flow, not SIA).
- Barnes, Lehman, Mulla, "Priority-Flood", Computers & Geosciences 62, 2014,
  doi:10.1016/j.cageo.2013.04.024.
- Whipple and Tucker, JGR 104(B8), 1999, doi:10.1029/1999JB900120; Howard, WRR 30(7), 1994,
  doi:10.1029/94WR00757.
- Culling, J. Geology 68(3), 1960, doi:10.1086/626663; Fernandes and Dietrich, WRR 33(6), 1997,
  doi:10.1029/97WR00534; Roering, Kirchner, Dietrich, WRR 35(3), 1999,
  doi:10.1029/1998WR900090.
- Hutter, "Theoretical Glaciology", 1983; Glen, Proc. R. Soc. A 228, 1955,
  doi:10.1098/rspa.1955.0066; Mahaffy, JGR 81(6), 1976, doi:10.1029/JC081i006p01059; Jarosch,
  Schoof, Anslow, The Cryosphere 7, 2013, doi:10.5194/tc-7-229-2013; Weertman, J. Glaciology
  3(21), 1957, doi:10.3189/S0022143000024709; Cuffey and Paterson, "The Physics of Glaciers",
  4th ed., 2010.
- Hallet, J. Glaciology 23(89), 1979, doi:10.3189/S0022143000029725; Humphrey and Raymond,
  J. Glaciology 40(136), 1994, doi:10.3189/S0022143000012429; Herman et al., Science 350, 2015,
  doi:10.1126/science.aab2386.
- Braun, Zwartz, Tomkin, Annals of Glaciology 28, 1999, doi:10.3189/172756499781821797; Herman
  and Braun, JGR Earth Surface 113, 2008, doi:10.1029/2007JF000807.
- Hays, Imbrie, Shackleton, Science 194, 1976, doi:10.1126/science.194.4270.1121.
- Roelvink, Coastal Engineering 53, 2006, doi:10.1016/j.coastaleng.2005.10.015 (MORFAC).
- Perlin, "Improving Noise", SIGGRAPH 2002, doi:10.1145/566654.566636; Ebert et al.,
  "Texturing and Modeling", 3rd ed., 2003 (Musgrave's chapters).
- Sadourny, Monthly Weather Review 100(2), 1972; Ronchi, Iacono, Paolucci, J. Comput. Phys.
  124, 1996, doi:10.1006/jcph.1996.0047.
- Reviews: Tucker and Hancock, ESPL 35(1), 2010, doi:10.1002/esp.1952; Galin et al., "A Review
  of Digital Terrain Modeling", Computer Graphics Forum 38(2), 2019, doi:10.1111/cgf.13657.
- Sediment: Yuan, Braun, Guerit, Rouby, Cordonnier, JGR Earth Surface 124(6), 2019,
  doi:10.1029/2018JF004867; Davy and Lague, JGR Earth Surface 114, 2009,
  doi:10.1029/2008JF001146; Guerit et al., Geology 47(9), 2019, doi:10.1130/G46356.1 (G values);
  Hallet, Hunter, Bogen, Global and Planetary Change 12, 1996 (glacial sediment yields).
- Lithology: Forte, Yanites, Whipple, ESPL 41(12), 2016, doi:10.1002/esp.3947; Perne et al.,
  Earth Surface Dynamics 5, 2017, doi:10.5194/esurf-5-85-2017.
- Volcanoes: Favalli, Pareschi, Neri, Isola, GRL 32(3), 2005, doi:10.1029/2004GL021718; White,
  Crisp, Spera, G-cubed 7, 2006, doi:10.1029/2005GC001002; de Bremond d'Arcs, Jaupart, Sparks,
  JGR 100(B10), 1995, doi:10.1029/95JB02153.
- Meanders: Ikeda, Parker, Sawai, J. Fluid Mech. 112, 1981, doi:10.1017/S0022112081000451;
  Howard and Knutson, WRR 20(11), 1984, doi:10.1029/WR020i011p01659; Camporeale et al., Rev.
  Geophys. 45, 2007, doi:10.1029/2005RG000185; Leopold and Maddock, USGS PP 252, 1953,
  doi:10.3133/pp252; Constantine and Dunne, Geology 36(1), 2008, doi:10.1130/G24130A.1;
  Constantine et al., Sedimentology 57(2), 2010; Constantine et al., Nature Geoscience 7, 2014,
  doi:10.1038/ngeo2282; Langston and Tucker, ESurf 6, 2018, doi:10.5194/esurf-6-1-2018.
- Marine: Kaufman, Grotzinger, McCormick, Kansas Geol. Survey Bull. 233, 1991; Rivenæs, Basin
  Research 4, 1992, doi:10.1111/j.1365-2117.1992.tb00136.x; Yuan et al., EPSL 524, 2019,
  doi:10.1016/j.epsl.2019.115728.
- Unchecked: Halfar's solution as given by Bueler et al., J. Glaciology 51(173), 2005 (used by
  `test_halfar_dome`, which passing within 3% supports).



## 10. Variance reduction

Goal: less noise for the same render time. Renders are visibly grainy: even grain on sky-lit
matte surfaces (`spheres`), fireflies on glossy surfaces under the sun (`glossy-sun`), and
speckle in clouds (`orbit`).

### Known (from the code, at the start)

- Diffuse materials (Lambertian, leaf, grass, rock, terrain, ocean's water body) sample point
  lights, the sun and one area light directly (`direct_lighting`), and their scattered ray then
  ignores those lights (`ScatteredRay::sampled_lights`): light sampling alone, no MIS.
- The sun is treated as a direction (irradiance times the cosine) by diffuse surfaces, and as a
  disc of 6.8e-5 sr (`Sun::disc_radiance`) by everything else. Glossy materials (`metal`,
  plastic's coat) find the sun and area lights only by chance: fireflies.
- Rough reflection is the mirror direction plus a random point in a ball scaled by roughness.
  It has no closed-form density, so it can't take part in MIS.
- The sky is reached only by scattered rays: cosine-weighted for diffuse surfaces, regardless
  of where the sky is bright. Since the sky-view LUT, sky radiance is cheap to evaluate.
- Only the pixel position is stratified (an n x n jittered grid per pass, n usually 2). Every
  other dimension draws independent PCG numbers.
- Area lights are chosen uniformly, not by power.
- Volumes already use delta tracking, ratio-tracked shadows, and the similarity and Oz
  approximations.

### Measured baseline (`scripts/variance.sh`, 4 renders, Apple M2)

Efficiency is 1 / (relMSE x seconds); compare ratios on the same scene, not across scenes.

| Scene | Size, samples | Seconds | relMSE (mean) | relMSE (median) | Efficiency |
| --- | --- | --- | --- | --- | --- |
| cornell-box | 256 x 256, 64 | 1.34 | 0.00294 | 0.00086 | 254 |
| spheres | 320 x 240, 64 | 0.33 | 0.00418 | 0.00076 | 716 |
| glossy-sun | 480 x 240, 64 | 0.67 | 40.6 | 0.00057 | 0.037 |
| forest | 400 x 200, 8 | 5.92 | 0.02684 | 0.00792 | 6.3 |
| orbit | 160 x 80, 4 | 46.9 | 1.0e6 | 0 | 0 |

Each pixel's variance is divided by its median across the renders squared (`variance.rs`
explains why not the mean). Fireflies then dominate the mean, as they dominate what a viewer
sees, and make it noisy in turn: a single firefly in a black pixel (orbit's space) adds 10⁶.
Compare means only between runs with large differences, and read the median alongside: it is
the noise of a typical pixel. Orbit's median is zero because most of the image is black space.

### Assumptions to test

- That MIS with a microfacet BRDF removes most fireflies on glossy surfaces under the sun.
- That sampling the sky in proportion to its brightness helps sky-lit diffuse surfaces enough
  to pay for the extra shadow ray. Under an overcast or even sky it may not.
- That a low-discrepancy sampler gains at 16-64 samples per pixel, mostly in direct lighting.
- The source of the speckle in `orbit` is unknown. Candidates: deep multiple scattering in
  high-albedo cloud, the variance of transmittance estimates, sky light reaching deep vertices.
  Measure before choosing a remedy.

### Steps (each a stacked PR, each measured with `scripts/variance.sh`)

1. Measurement: `--variance <runs>`, `--samples`, `scripts/variance.sh`, the `glossy-sun` scene.
2. Materials expose their BSDF (value times cosine, and the density of sampling a direction);
   MIS (power heuristic) between light sampling and BSDF sampling, for area lights and the sun
   (sampled over its disc where a BSDF can resolve it). Lambertian and terrain first.
3. GGX microfacet reflection for `metal` and plastic's coat, sampled by visible normals, which
   brings them into MIS.
4. Sky importance sampling: a tabulated distribution over directions, MIS with the BSDF.
5. Low-discrepancy sampling: Owen-scrambled Sobol' across every dimension.
6. Choosing lights by power.
7. Investigate the speckle in `orbit`.
8. (After review) Perceptual roughness, α = r², and path regularisation for light reaching
   glossy surfaces after another scattering.

Status: steps 1-8 done (see Results). Candidates next: multiple-scattering compensation for
GGX; shrinking the regularisation with the sample count, for consistency; the orbit
traversal costs.

### Results (`scripts/variance.sh`, 4 renders, after each step)

| Step | cornell-box | spheres | glossy-sun | forest |
| --- | --- | --- | --- | --- |
| Baseline | 0.00086 / 254 | 0.00076 / 716 | 0.00057 / 0.037 | 0.00792 / 6.3 |
| 2. MIS | 0.00086 / 262 | 0.00076 / 686 | 0.00057 / 0.042 | 0.00787 / 6.2 |
| 3. GGX | 0.00086 / 264 | 0.00105 / 658 | 0.00081 / 57 | 0.00787 / 5.5 |
| 4. Sky sampling | 0.00086 / 270 | 0.00058 / 802 | 0.00033 / 41 | 0.00647 / 5.4 |
| 5. Sobol' | 0.00044 / 468 | 0.00019 / 1521 | 0.00008 / 41 | 0.00616 / 6.3 |
| 6. Lights by power | 0.00044 / 459 | 0.00015 / 1512 | 0.00007 / 215 | 0.00616 / 5.7 |
| 8. α = r², regularisation | 0.00044 / 480 | 0.00015 / 1431 | 0.00007 / 548 | 0.00616 / 5.8 |

Each entry is median relMSE / efficiency (from the mean relMSE). Step 6 (lights chosen by
power) leaves these scenes alone, having one light or none; on `lamps`, five lamps of unequal
power, it raises efficiency from 13 to 72 and lowers the median relMSE tenfold. Glossy-sun's
mean relMSE, dominated by fireflies: 40.6 at the baseline, 0.022 with GGX, 0.0014 at the end.
Timings later in the table ran with the machine under other load (forest 5.9 s at the
baseline, 7.3 s at the end, for unchanged work per sample in the later steps): compare
medians there.

Findings:

- MIS on its own changed nothing measurable: diffuse surfaces already took nearly all their
  direct light from light sampling. Its value came with glossy BSDFs.
- GGX with MIS removed the glossy-sun fireflies (mean relMSE 33 to 0.02), but in review the
  GGX step looked more speckled. Two causes, separated by experiment:
  - Roughness as α made reflections blurrier than the fuzzed mirror's, and 40% noisier per
    pixel at the same samples (spheres median 0.00069 to 0.00099). With α = roughness² (step
    8), both the look and the noise return to the old ones (0.00072).
  - Light reaching a polished surface after another scattering (caustics on the ground; a
    neighbour's highlight seen in the brushed sphere) became reachable, and sparkled; the
    fuzzed mirror almost never found it. Path regularisation (step 8) floors every glossy
    vertex after a path's first at α 0.2: glossy-sun's mean relMSE 5.7 to 0.0014, for softer
    caustics and frosted reflections of reflections.
- Measuring variance across renders by dividing by the pixel's mean understated fireflies,
  capping each near k: BSDF sampling alone measured half as noisy as MIS, against a reference
  error 90 times larger. The median denominator fixes this (`variance.rs`).
- Sky sampling costs a shadow ray per vertex (7-50% more time) and helps most under skies of
  uneven brightness; `"sample_sky": false` turns it off.
- Sobol' sampling first doubled render times: shuffled indices are full 32-bit numbers, and
  computing a coordinate bit by bit dominated the profile. Byte tables brought the overhead
  to about 10%.

### The speckle in `orbit` (step 7)

- It is not deep multiple scattering: with the planet filling the view at 4 samples, the
  median relMSE is 0.033 with one bounce, 0.042 with two and 0.047 with four. It is the noise
  of the first scattering in the clouds (where the free path ends, the sun's transmittance
  from there), at a sample count too low for it.
- The sample count is low because samples are dear: about 2 ms each. The profile is dominated
  by `GlobalNubis::majorant_from` and the cube-sphere mapping (`tan`, `atan`,
  `CubeSphere::locate`: about 60% of samples), not by the clouds' density (4%): delta tracking
  steps across the weather map one texel at a time, and each step converts to and from
  texel coordinates by trigonometry.
- The bright dot in black space, which dominates orbit's mean relMSE, is the sun's disc,
  smaller than a pixel: real aliasing of a tiny, intense source, not a rendering error.
- Recommended, as performance work: tabulate the tangents of texel edges (`CubeSphere::boundary`
  takes the tangent of an integer edge index each time), and skip runs of texels with a
  coarser map of their maxima, as a mipmap. Faster samples are the cure for this speckle.

### Cloud grain in the weather scenes (sun probes)

Measured on `weather-trade-cumulus` at 96 x 48, 4 samples, 4 renders (`--variance`; mean /
median relMSE, seconds a render); a converged reference at 256 samples for bias (`--compare`:
exposure fit and mean FLIP; two independent references differ by 1.3% and FLIP 0.065).

- Unlike `orbit`, the noise is multiple scattering: low cloud only, the median grows with the
  depth (1: 0.0035, 2: 0.0063, 3: 0.0081, 5: 0.011, 8: 0.014, 16: 0.018), and the mean (the
  fireflies) far faster.
- The fireflies are sunlight: without the sun the mean drops from 1.24 to 0.038; at g = 0.5
  rather than 0.85, to 0.21. A vertex gathers the sun through the phase function at the angle
  between its incoming direction and the sun's, whose forward peak at g = 0.85 is 80 times its
  mean, met only by rare paths.
- Not the transmittance estimator: averaging four shadow estimates moved it from 0.38 to 0.33.
- The approximations are biased here: Oz octaves (depth 2) 0.034 mean but 18% darker, FLIP
  0.26; similarity from the first scattering 15% off, FLIP 0.19.
- Guiding the path's own direction towards the sun (a defensive mixture of the phase function
  about the incoming direction and about the sun) made it far worse (mean 1.24 to 2.3, 6.3 and
  105 at shares 0.1, 0.25, 0.5): every unguided bounce weighs 1 / (1 - share), compounding over
  the dozens of bounces in a thick cloud.
- Sun probes (`VolumeMaterial::sun_probe`): the next vertex's sunlight by two techniques with
  MIS, the continuation and a probe drawn about the sun; the path keeps its weight. Unbiased
  (exposure 0.993, FLIP 0.054 against the reference). Low cloud: mean 1.24 to 0.46, median
  0.036 to 0.040, 1.37 to 2.03 s, efficiency 1.8x. The whole scene: 0.266 / 0.053 in 8.0 s to
  0.114 / 0.050 in 7.9 s, efficiency 2.4x. `nubis-clouds`: 0.27 to 0.10, efficiency 2.2x. On by
  default (`"sun_probes": false` to turn off).
- Time: rays leaving a weather family upwards stepped through empty texels to the far side of
  its planet-sized bounds; they now stop above its highest cloud (8.0 to 7.0 s). The maps took
  13 s to build, most of it an annual insolation mean computed and discarded per texel: 4 s.
- ZSobol' (blue-noise error) measured the same here (0.111 / 0.048) and looked much the same:
  the error is per-path variance, not clumping between samples.
- After merging delta-M truncation (#135: the forward peak truncated after the first
  scattering, g' = g / (1 + g), so deep vertices' phase peaks are about 5 rather than 80 times
  the mean), sun probes still pay, but less: trade cumulus efficiency 1.45 off, 1.61 on
  (0.124 to 0.096 mean); `nubis-clouds` 8.2 to 9.1. Kept on. Against the start (no probes, no
  delta-M, the old ratio tracking), the trade-cumulus scene is 3.4 times as efficient.
- Glitter probes (`VolumeMaterial::glitter_probe`). On a lone cumulus over the sea, seen from
  below (`cumulus` object, 160 x 107, 8 samples, 4 renders), the ocean made most of the
  speckle: mean relMSE 0.052 with it, 0.020 without, and 0.015 against 0.004 even with a
  single scattering. It is the sun's glitter lighting the cloud's base, found only by
  continuations that happen to hit the bright patch. A second probe draws its direction from
  the sea's slopes (`ocean::Sea::sample_glitter`, a Beckmann facet reflecting into the sun),
  combined with the continuation by the balance heuristic as the sun probes are: 0.052 to
  0.020 (no worse than without the sea), efficiency 3.4 to 8.4; brightness within 0.5% of a
  256-sample render without it. No change on `weather-trade-cumulus`, where the glitter is
  not in view of the clouds that matter.
- Render time (4 cores, 96 x 48, 4 samples). Trade cumulus took 58 s, almost all of it in the
  low cloud's heaps, and as long with one bounce as with 64. Callgrind: a third of it grew
  whole cauliflower trees (some 20000 spheres) for lookups that visit a few dozen, as a low
  sun's shadow rays touch thousands of clouds a few times each; a cache of whole trees, shared
  or per thread, couldn't keep up (38000 grown in one small render), and searching each cloud
  as generated was slower still. Trees now grow lazily (`cauliflower::Grown`: turrets made when
  first reached, kept behind a `OnceLock`, shared through `TreeCache`): 58 s to 16.6 s,
  pixel-identical, 777 to 541 MiB. Sun depths from the table in the sky's own integral saved
  only setup time, so it stays exact. In `weather-tropical-storms` the families together cost
  more than apart (more scattering in a cloudier sky), and the sun and glitter probes are 45%
  of the time (48 s to 27 s without).
- What remains is the grain of deep multiple scattering. Unbiased remedies are larger: learned
  volume path guiding (Herholz et al. 2019), or a denoiser.

### Reading (verified; details in each PR)

- Veach and Guibas, "Optimally Combining Sampling Techniques for Monte Carlo Rendering",
  SIGGRAPH 1995, doi:10.1145/218380.218498; Veach, PhD thesis, Stanford 1997, ch. 9.
- Walter, Marschner, Li, Torrance, "Microfacet Models for Refraction through Rough Surfaces",
  EGSR 2007; Heitz, "Understanding the Masking-Shadowing Function in Microfacet-Based BRDFs",
  JCGT 3(2), 2014; Heitz, "Sampling the GGX Distribution of Visible Normals", JCGT 7(4), 2018.
- Pharr, Jakob, Humphreys, "Physically Based Rendering", 4th ed.: §2.1.4 (efficiency), §2.2.3
  (MIS), §A.5.4 (cone sampling), §A.5.5 (2D distributions), §12.5.2 (image infinite lights),
  §12.6.2 (power light sampler), §8.7 (Sobol' sampling), §13.4 (path tracer).
- Joe and Kuo, "Constructing Sobol sequences with better two-dimensional projections", SIAM J.
  Sci. Comput. 30(5), 2008; Burley, "Practical Hash-based Owen Scrambling", JCGT 9(4), 2020.


## 11. Coverage of PBRT (4th edition), chapter by chapter

Goal: close the gaps between this renderer and what Pharr, Jakob and Humphreys, "Physically
Based Rendering", 4th ed. (<https://pbr-book.org/4ed/>) covers, one chapter at a time, in a
single PR, pausing for review after each chapter. The survey of gaps (from the code, at the
start) by chapter:

- 4, Radiometry, spectra and colour: spectral rendering, RGB-to-spectrum upsampling, blackbody
  emitters, colour spaces and a sensor model.
- 5, Cameras and film: orthographic, spherical and realistic (lens system) cameras; motion blur
  (`Ray::time` exists but is unused); Gaussian, Mitchell, Lanczos filters; film sensor, white
  balance.
- 6, Shapes (done): curves, bilinear patches, Loop subdivision; texture coordinates on
  intersections; floating-point error bounds for spawning rays.
- 8, Sampling (done): Halton, stratified, blue-noise Z-Sobol'; PMJ02 deferred; ray
  differentials moved to chapter 10.
- 9, Reflection models (done): conductors with complex η, k; rough dielectrics; thin
  dielectric; mix; anisotropic roughness; hair.
- 10, Textures (done): image textures, MIP maps and filtering (EWA); normal maps.
- 11, Volume scattering (done): grid media, chromatic media with spectral MIS, emissive media;
  media bounded by shapes.
- 12, Lights (done): spot, goniometric, projection, textured area lights; light BVH.
- 13-14, Light transport (done, but light tracing): layered BSDFs, subsurface scattering.
- Online chapters: BDPT, MLT, SPPM. 15-16 (done on the CPU): the wavefront integrator; the GPU
  is deferred (see workstream 3).

### Chapter 4: done

- `src/spectrum.rs`: CIE 1931 matching functions and D65 (`src/spectrum/cie.rs`, from
  colour-science's tables, every 5 nm); visible-wavelength importance sampling and three hero
  wavelengths per path; the film's XYZ estimate and linear sRGB; Planck's law and luminance-
  normalised blackbody emission; refractive indices by Cauchy or Sellmeier, with BK7, fused
  silica, SF11 and diamond; termination of secondary wavelengths at dispersive interfaces.
- `src/spectrum/rgb2spec.rs`: Jakob and Hanika's sigmoid-polynomial upsampling, the table
  solved by Gauss-Newton in CIELAB on first use (32³ per largest component).
- `"spectral": true` turns it on; RGB mode is unchanged. Materials, lights, the sun, the sky,
  the background and the media convert their RGB at the point of use (`Color::as_reflectance`,
  `as_illuminant`, `as_unbounded`).
- The sky is spectral too (`skysphere`'s "Spectral skies"): its coefficients at the sample's
  wavelengths (Rayleigh by a log-log fit through the preset's three, ozone from Serdyuchenko et
  al.'s cross-section), the sun's spectrum above the air from ASTM G-173 (both from Bruneton
  2017's data), and its multiple scattering and sky-view tables at 15 wavelengths, interpolated.
  The tables take about 6 s to build (4 cores), on the first spectral sample; a sky sample then
  costs about twice an RGB one. At the limb at sunset, three wavelengths overstated the red
  band: the eye barely sees 680 nm, which long paths spare, and 600 nm suffers ozone's peak.
- Known limitations: halos, rainbows and diffraction stay per RGB channel and are upsampled;
  only sRGB output; three wavelengths, not pbrt's four. White balance and the sensor model
  belong with the film, in chapter 5.

### Deferred from chapter 4

Tracked here rather than done, each for a stated reason:

- Halos, rainbows and diffraction at the sample's wavelengths. They trace several wavelengths
  per RGB band already, so hue and angles are right; native spectra would mostly add
  saturation that sRGB output clips. Revisit with wide-gamut output (chapter 5's film).
- Faster spectral sky: the spectral tables take about 6 s to build (4 cores) and a sky sample
  costs about twice an RGB one. Candidates: f32 tables, caching a sample's `Channels` (the
  Rayleigh fit takes logarithms on every call), building only the bins a render samples.
- Four wavelengths per path, as pbrt-v4: needs a spectral type wider than `Color`.
- Faster spectral materials: constant RGB parameters are upsampled per lookup; their sigmoid
  coefficients could be computed once, when the scene is parsed.
- Measured camera sensitivities (pbrt's `PixelSensor` with a camera's RGB curves): needs the
  published curves.
- A check against Tungsten's Cornell box reference: its download was refused (403) from the
  development environment; spectral was compared with our own RGB render instead.

### Chapter 5: cameras and film (done)

Plan, in commits:

1. Reconstruction filters: Gaussian, Mitchell-Netravali, Lanczos (windowed sinc), sampled by
   tabulated importance with signed weights (PBR 8.8).
2. Cameras: orthographic; spherical (equirectangular and equal-area); a camera trait that
   carries the sample's time.
3. Motion blur: a shutter interval; transforms (and the camera) that move between two poses,
   interpolated (translation linearly, rotation by slerp); bounds that cover the motion. Each
   sample's time is per-path state, like its wavelengths, rather than a field on every `Ray`
   (there are 262 constructions of one), which pbrt's spawned rays inherit anyway.
4. Film and sensor: exposure from ISO, shutter time and f-number; white balance (von Kries in
   Bradford's cone space, to a colour temperature or named illuminant); output colour spaces
   (sRGB, Display P3, Rec. 2020, ACES2065-1) for EXR.
5. Realistic camera: lens systems traced element by element (Kolb, Mitchell and Hanrahan 1995;
   PBR 5.3), with PBR's lenses built in (double Gauss 50 mm, wide 22 mm, telephoto 250 mm,
   fisheye 10 mm), focusing by moving the film, exit pupil bounds for sampling, and vignetting.
6. Astigmatism: a lens system's own (Seidel) aberrations appear in the realistic camera; in
   addition the thin-lens camera gets a parametric astigmatism, both the field-dependent
   aberration of a lens (tangential and sagittal foci apart in proportion to the field angle
   squared) and an eye's (a cylindrical error of given power and axis, across the whole field).
7. Lens flare: ghosts from pairs of reflections between a lens system's surfaces, traced
   forward from each bright light through the lens with anti-reflection coated (wavelength
   dependent) Fresnel reflectance (Hullin, Eisemann, Seidel and Lee, "Physically-Based Real-Time
   Lens Flare Rendering", SIGGRAPH 2011), plus the aperture's diffraction starburst, added to
   the existing glare.

(Correction to the survey: `Ray` has no `time` field; the unused one is on `RayX`.)

Done as planned, in seven commits, each with tests and a demo scene. Measured or checked:

- Filters: weighted samples of each tabulated filter estimate its moments to 2e-3.
- Realistic camera: each built-in lens's focal length within 12% of its name; a focused point
  images to under 30 µm; f/4 against wide open passes a quarter of the light, as (N_open / N)².
- Astigmatism: the cylinder's two focal lines where paraxial optics puts them; Seidel streaks
  four times as long at twice the field.
- Lens flare: a quarter-wave coating's reflectance at its design wavelength matches
  ((n0 n2 - n1²) / (n0 n2 + n1²))²; the sun's ghosts, unexaggerated, peak at about a fifth of
  the sky's brightness in `lens-flare` (subtle, as with modern coatings).

### Deferred from chapter 5

- Chromatic aberration in the realistic camera (spectral mode): lens prescriptions give only
  n_d. The flare estimates dispersion from the glass map's trend; the camera could too, or take
  Abbe numbers as a fifth column.
- The flare treats each bright region as a point light at its centre, and maps image positions
  to directions by a pinhole, not the realistic camera's distortion; extended lights (a large
  window) should be integrated over.
- Moving objects aren't sampled as area lights (a moving emitter is found only by BSDF rays),
  and deforming meshes need per-vertex motion.
- Measured sensor curves, and wide-gamut PNG output with an ICC tag.
- The starburst's tail only; the Airy core and the spikes' fine structure are left to the
  glare.

### Chapter 6: shapes (done)

In six commits, each with tests:

1. Texture coordinates, computed on demand (`Geometry::uv`): spheres, planes, discs,
   cylinders and cones, triangles, meshes (OBJ and Tungsten coordinates), through transforms;
   `uv` and `checker` materials to see them.
2. Sphere lights sampled by the cone they subtend (`Geometry::sample_from`/`pdf_from`): on
   `lamps` at 16 spp, RMSE against a 1024 spp reference from 0.185 to 0.129.
3. Bilinear patches (Reshetov's intersection; area sampling exact for saddles).
4. Curves: cubic Bézier hair, flat, cylinder and ribbon, in a BVH; `fur`.
5. Loop subdivision surfaces: on a regular mesh the angle between neighbouring faces halves
   per level, as it should.
6. Ray offsets scaled to the scene (`Intersection::spawn_offset`), replacing the fixed 0.001.

### Deferred from chapter 6

- Spherical triangle and rectangle sampling for triangle and quad lights (PBR 6.5.4, 6.6.3);
  they're sampled by area.
- pbrt's exact error bounds: ours are conservative (1e-7 relative), not a few ulps, since our
  shapes' solvers aren't analysed.
- Curves: v across the strand isn't recovered from the point alone (it's 0.5), and they trace
  at about a sixth of the rate of triangles; a hair BSDF belongs to chapter 9.
- Subdivision: normals from the refined mesh, not the limit surface's tangents; no creases.
- No texture coordinates yet for boxes, tori, CSG results, blobs and the other POV-Ray shapes.

### Chapter 8: sampling (done)

`src/sampler.rs`: Halton (Owen-scrambled digit by digit with Kensler's permutations),
stratified (jittered, permuted per dimension; the pixel on a grid for square counts) and
ZSobol' (Ahmed and Wonka's Morton-ordered Sobol', blue-noise error), beside the existing Sobol'
and independent samplers; `"sampler"` picks one. Filters were done with chapter 5. Ray
differentials go with texture filtering (PBR 10.1), in chapter 10.

Measured (relMSE of one 16 spp render, six seeds; and spectra of 1 spp error images):

| scene | independent | Sobol' | ZSobol' | Halton | stratified |
|---|---|---|---|---|---|
| cornell-box | 0.0130 | 0.0083 | 0.0088 | 0.0099 | 0.0093 |
| lamps | 0.0187 | 0.0148 | 0.0147 | 0.0160 | 0.0159 |
| glossy-sun | 0.0106 | 0.0075 | 0.0073 | 0.0080 | 0.0078 |

ZSobol' matches Sobol' in MSE, and moves the error to high frequencies: on a soft shadow at
1 spp, 1.6% of its energy lies below a quarter of the Nyquist frequency, against 5.2% for
Sobol' (white noise: 4.9%); on scenes dominated by deep indirect light (Cornell box), the
effect is small, since only the first dimensions are ordered.

### Deferred from chapter 8

- PMJ02: its defining property, a (0, 2)-sequence in the first two dimensions, is already the
  Sobol' sampler's; the blue-noise variant (pmj02bn) needs pbrt's precomputed tables.
- Halton costs about three times as much per sample as Sobol' here (Owen scrambling every digit
  in 64 prime bases); pbrt's digit-permutation tables would be cheaper.
- ZSobol' needs the sample count in advance: samples added beyond it (resuming with more) fall
  back to per-pixel Sobol'. Indices are 32-bit, so images of 2^32 samples or more wrap.
- Aligning dimensions to sampling decisions (pbrt's Get1D/Get2D/GetPixel2D), which would keep
  later bounces stratified across branching paths.

### Chapter 9: reflection models (done)

1. `conductor`: complex-index Fresnel; pbrt's measured silver, aluminium, gold, copper and brass
   (`src/spectrum/metals.rs`), spectral in spectral mode; η/k or a reflectance colour otherwise.
   Normal-incidence reflectances as published (gold 0.93, 0.77, 0.39).
2. Anisotropic GGX (roughness along and across a tangent).
3. `rough_dielectric` (Walter et al.) and `thin_dielectric`.
4. `mix` (from pbrt's chapter 10, but it's a material).
5. `hair`: pbrt's hair BSDF, from melanin concentrations or a colour; passes pbrt's white furnace
   and sampling tests.

Demo: `pbrt-materials.json`; `fur.json` with the hair BSDF.

### Deferred from chapter 9

- Multiple scattering between microfacets: rough glass keeps 98% of the light seen from outside
  at α = 0.3, but 82% from inside (single scattering); rough metals likewise darken.
- Measured BSDFs (pbrt's `MeasuredBxDF`, RGL data) and layered BSDFs (coated diffuse and
  conductor; pbrt's chapter 14); our `plastic` is a simpler coat.
- Anisotropy's tangent is a fixed world direction projected onto the surface, not the surface's
  own ∂p/∂u, so brushed metal can't follow a mesh's parameterisation yet.
- Hair: shadow rays leave from the near side, so direct light from behind isn't transmitted (TT)
  in light sampling, only by sampled rays; the colour inversion assumes many bounces, so fur
  needs a deep `max_depth`; hair renders slowly (curves themselves are slow).

### Chapter 10: textures (done)

`src/textures.rs`: image textures (PNG, JPEG, EXR; 8-bit decoded from sRGB) as MIP pyramids,
filtered by pbrt's camera approximation of ray differentials (`Camera::Approximate_dp_dxy`)
mapped through each shape's texture coordinates: point, bilinear, trilinear, or EWA (the
default; Heckbert's elliptically weighted average, as pbrt's). Any colour of `lambertian` and
`plastic`, and a `mix`'s amount, can be an image; tangent-space normal maps (`"normal": {"map":
..}`) through a new `Medium::normal_at_hit`. Demo `textures.json`, with generated textures
(`scripts/make-demo-textures.py`).

On a checkerboard receding to the horizon at 4 spp, against 1024 spp point sampling: point RMSE
0.096 (FLIP 0.054), trilinear 0.097 (0.082; aliasing gone but over-blurred, as isotropic
filtering is at grazing angles), EWA 0.050 (0.044).

### Deferred from chapter 10

- True ray differentials, propagated through specular bounces (pbrt-v4 too uses the camera
  approximation everywhere); after a mirror or a lens, the footprint is the camera's, not the
  reflection's.
- Textures for every parameter (roughness, conductors' reflectance, emission), and procedural
  textures in texture space (ours are in world space: `noise`, `checker` by position).
- Displacement and alpha (cut-out) textures; texture coordinates for more shapes (boxes, tori,
  CSG); pbrt's resampling of non-power-of-two images (ours box-filter odd sizes).

### Chapter 11: volume scattering (done)

Volumes already had delta tracking with local majorants, residual ratio tracking for shadows,
Henyey-Greenstein and Mie phase functions, and much beyond pbrt (diffraction, halos, rainbows,
the similarity and Oz approximations). Added, in four commits with tests:

1. Grid media (`src/volume/grid.rs`, pbrt's `GridMedium`/`SampledGrid`): densities on a voxel
   grid, trilinear, inline or from Mitsuba `.vol` files (float32 or uint8), with pbrt's 16³
   majorant grid walked by a DDA. On the demo plume, density lookups per ray fall from 16.6 to
   1.6 against a single global majorant. Demo grids from `scripts/make-demo-volumes.py`.
2. Media bounded by any closed shape (`Volume::shape`, from the shape's crossings): pbrt's
   medium interface for an interior, so a dielectric and a volume of the same shape make
   coloured glass or a glass of liquid.
3. Emissive media (`src/volume/emission.rs`): σ_a L_e, estimated as (1 - α) L_e at each
   collision; a colour or blackbody radiation at a temperature, constant or from a grid,
   following Planck's law in brightness (unlike pbrt, which normalises each temperature's
   spectrum): 1800 K is about 840 times as luminous as 1200 K.
4. Chromatic media with spectral MIS (`src/volume/chromatic.rs`; PBR 14.1.2-3, Miller et al.
   2019): `"sigma_a"`, `"sigma_s"` per channel; each path tracks with a random hero channel
   against the largest channel's majorant and weights what it gathers by r_c / mean(r).
   Because media here are objects found by intersection, not the space between surfaces, a
   walk records its tentative collisions and the trace applies those before the nearest hit
   (`chromatic::settle`). Shadow rays ratio-track every channel at once, so scene
   transmittance is now a `Color`. Tests: Beer-Lambert per channel through a chromatic
   absorber, and a chromatic furnace that averages to one in every channel with no estimate
   above three.

Demo `media.json`: a smoke plume and its fire, a glass ball of red liquid, and a ball that
scatters blue most, casting an orange shadow.

### Deferred from chapter 11

- Emissive media aren't sampled as lights (nor are they in pbrt-v4): surfaces near a fire see
  it only when a BSDF ray hits it, which is noisy. Light sampling of the emission (or a light
  BVH over voxels, chapter 12) would fix it.
- NanoVDB/OpenVDB grids (pbrt's `NanoVDBMedium`), and pbrt's RGB grid medium (σ_a, σ_s and
  L_e per voxel as colours); ours are a scalar grid times per-channel coefficients.
- Shadow rays through dielectrics stay blocked, so a scattering medium inside glass is lit only
  by paths, not by the sun or point lights (pbrt the same).
- Chromatic media under a scaling `transform` (walk distances are local, the hit's world); the
  multiple-scattering approximations use the mean albedo in chromatic media.
- pbrt's `CloudMedium` and `"uniform"` medium are covered by `nubis_clouds` and constant
  volumes.

### Chapter 12: light sources (done)

Point lights, the sun (with its disc), area lights sampled by power, and the sky as an
importance-sampled environment were there. Added, in three commits with tests:

1. Point lights with directional profiles (`light::Profile`, PBR 12.1-12.2): spots with
   pbrt's smoothstep falloff, goniometric lights from an equirectangular image, projectors
   (the image's frame matches the camera's, so a slide reads correctly from behind), and
   `"power"` in place of intensity.
2. Textured diffuse area lights (PBR 12.5.1): `MaterialModel::emitted_at` looks the image up
   at the hit's, or the sampled point's, texture coordinates.
3. The light BVH (PBR 12.6.3, Conty Estevez and Kulla 2018), `"light_sampler": "bvh"`: bounds,
   power and emission cones per node, importance without the receiver's normal (so the trace
   can evaluate the pmf for MIS), median splits. Beams weigh in at 4π times their intensity, as
   in pbrt; up to 16 point lights are still summed at every vertex, which beat choosing one on
   `lights.json`. On 900 lamps at 16 spp (`lamp-field.json`), mean FLIP against a 512 spp
   reference falls from 0.50 (power) to 0.15; on `lights.json`, with 80 bulbs near the wall,
   RMSE 0.357 to 0.352.

### Deferred from chapter 12

- The receiver's normal in the BVH's importance (pbrt uses it): needs the previous vertex's
  normal where the trace weights a light it hits. And pbrt's SAH-style split cost over the
  emission cones; ours split at the median.
- Spherical triangle and rectangle sampling (PBR 6.5.4, 6.6.3, from chapter 6), and
  emissive media in the BVH (chapter 11).
- Textured emission on meshes is exact only when hit; light sampling takes the image's mean,
  not knowing which triangle it sampled.
- IES photometric files for goniometric lights (pbrt converts them to images offline).
- `"light_sampler": "bvh"` is not the default, to keep existing renders.

### Chapters 13-14: light transport (done)

Path tracing with MIS and Russian roulette, volumetric path tracing (delta and ratio tracking)
and, from chapter 11, spectral MIS were there. Added, in two commits with tests:

1. Layered BSDFs (PBR 14.3, Guo et al. 2018), `coated_diffuse` and `coated_conductor`: pbrt's
   dielectric, diffuse and conductor BxDFs in a local frame (reflection/transmission flags,
   radiance vs importance), and `LayeredBxDF`'s stochastic `f`, `Sample_f` and `PDF`. One
   change from pbrt: a walk vertex's connection through the exit interface is weighted against
   next-event estimation's density for the same interior direction (`pdf(ω_i, -w)`, not
   `pdf(-w, ω_i)`, which differs for refraction); with pbrt's, `f` integrated to 0.90 where
   sampling delivers 0.854 under a rough coat. Checked: a smooth clear coat over white loses
   nothing; light sampling agrees with BSDF sampling within 4-6%; pbrt's `PDF` estimate
   integrates to up to two (it is only for MIS weights). pbrt's defaults lose light: 7% of a
   white base's to the 10-bounce walk, more to the coat's unit extinction at 0.01 thickness.
2. Random-walk subsurface scattering (`subsurface`; Chiang, Kutz and Burley 2016, Wrenninge et
   al. 2017, Cycles), in place of pbrt-v3's tabulated BSSRDF: a Fresnel sheen, diffuse
   transmission in, a walk bounded by the object's own geometry with the flight's channel
   chosen by throughput and balance-heuristic weights, and a diffuse exit with next-event
   estimation (so the sun lights the inside). Checked: without absorption it conserves energy
   in every channel; Chiang's fits make a thick slab look its albedo within 0.1. Refracting in
   and reflecting back by Fresnel at the exit (first tried) made albedo 0.3 look 0.16, since
   the fit assumes an index-matched boundary. `radius` is a distance in scene units: with
   albedos near one, light diffuses several radii, so objects not much bigger than that leak
   it out of their far sides and look darker and less red than the albedo (as in Cycles).

Demo `light-transport.json`.

### Deferred from chapters 13-14

- Light tracing (pbrt's `LightPathIntegrator`) and the online chapters' BDPT, MLT and SPPM:
  they splat to arbitrary pixels, which needs a shared film and the camera's importance
  function; caustics through glass (from point lights and the sun) stay out of reach.
- Rough or coated boundaries on subsurface objects (the sheen is a mirror), and textured
  subsurface albedo; walks are capped at 1024 steps, losing the rare deep ones in large, barely
  absorbing objects.
- Layered BSDFs that transmit (pbrt's thin layered dielectrics), textured coat roughness and
  thickness; pbrt's `PDF` estimate is used as is.

### Chapters 15-16: wavefront rendering (done, on the CPU)

Chapter 15 is pbrt-v4's wavefront renderer for GPUs, chapter 16 a retrospective. Option 1 of
the three discussed (CPU wavefront, then GPU with wgpu, or a hybrid): in three commits,

1. A flat scene (`src/wavefront/flat.rs`): `Geometry::flatten` (spheres, triangles, meshes,
   boxes, planar quads, planes, transforms of them) and `MaterialModel::flat` (untextured
   lambertian, plastic, metal, dielectric, isotropic conductor, diffuse-light, checkerboards)
   into primitive arrays, the existing array BVH and a `FlatMaterial` enum. The skysphere stays
   an object, evaluated for escaping rays; aerial perspective is applied as in `trace`.
2. The wavefront integrator (`src/wavefront/integrator.rs`): per pass, queues of paths through
   generate, intersect, escape/emission (MIS), shade (sorted by material; next-event
   estimation queues shadow rays) and shadow stages, each path carrying its own Sobol'
   `SampleState` instead of thread-local state. `"integrator": "wavefront"`, `--wavefront`;
   unflattenable scenes fall back with the reason (15 of 68 demo scenes flatten).
3. Matching the path tracer: sky sampling, sphere lights by cone, the sun's disc for narrow
   lobes, the light BVH, regularisation after the first non-delta bounce.

Measured at 320x180, 64 spp, against a 512 spp path-traced reference (mean FLIP, time on 4
cores): spheres 0.0154 / 1.22 s path, 0.0209 / 1.66 s wavefront; instances 0.0205 / 3.07 s,
0.0223 / 3.77 s; lamp-field 0.0803 / 1.58 s, 0.0848 / 1.82 s; demo 0.0023 / 1.72 s, 0.0025 /
2.00 s. At 512 spp on demo.json the wavefront image fits the reference to 0.998, mean FLIP
0.0016 (path seed-to-seed 0.0012). Findings: one queue for the whole image was memory-bound,
twice the path tracer's time; batches of 4096 paths per thread brought it to 1.15-1.4 times.
Sorting by material costs little on the CPU. A 4.5% gap on demo.json was the path tracer's
regularisation, which the wavefront integrator lacked.

### The GPU (stacked PR)

`src/gpu/`, behind the cargo feature `gpu` (wgpu 30, pollster, bytemuck), `--gpu`: the flat
scene uploaded (primitives with planes after them, the BVH's nodes via `Bvh::export`, materials
with checkerboards' squares appended, point and spot lights, and one table of f32 for the
emitters' distribution, the baked sky and the aerial perspective table), and a WGSL compute
shader porting the wavefront integrator's shading in f32: Lambert, rough and smooth plastic,
metal and conductor (complex Fresnel), glass, emitters with MIS, sun (point, or its disc for
narrow lobes), one area light by power, the sky by importance (marginal and conditional CDFs of
a 1024 x 512 map, looked up bilinearly), regularisation and Russian roulette. Camera rays are
generated on the CPU each pass and uploaded, so every camera works. Developed and tested on
Mesa's lavapipe (llvmpipe, Vulkan 1.4) in the container.

At 320 x 180, 512 spp against a 512 spp path-traced reference: demo exposure 0.998, FLIP
0.0017; instances 1.001, 0.016; spheres 1.000, 0.017 (the CPU wavefront integrator 0.013). Two
fixes on the way: aerial perspective, first omitted for scenes under 100 units (but planes are
unbounded), is baked into a table along rays from the camera (azimuth from the sun, elevation,
log distance); and that table's frame must be the sky's sun, not the scene's `sun`, which
scenes with a skysphere may not have. On lavapipe (4 cores) at 640 x 360, 64 spp: spheres 3.6
s (path tracer 4.7 s), instances 16.1 s (12.4 s), demo 6.1 s (7.1 s). Timings on a real GPU
are still to be measured.

The shader then moved from WGSL to Rust, compiled by rust-gpu (spirv-builder 0.11): a
separate workspace `shaders/` pinned to its nightly (`nightly-2026-08-15`; its README said
2026-04-11, its toolchain check disagreed), built by `scripts/build-shaders.sh` into the
committed `src/gpu/pathtrace.spv`, so the renderer stays on stable. The same crate builds for
the CPU on stable: the host uses its structs as the buffer layouts, and tests check its
Fresnel, conductor, GGX and sphere-light functions against the renderer's, and its whole
`radiance` on the CPU against the GPU's image (within 1%). Images are identical to the WGSL
version's (same FLIP figures); on lavapipe it runs 5-25% slower, after removing bounds checks
on the scene's buffers (`at`), which had cost a third. What rust-gpu or naga refused:
`(a..=b).contains(&x)` (a pointer in `Bound`), `f32::is_finite` (an infinite literal), and
slices of local arrays.

### Deferred from chapters 15-16

- Sharing the shading with the CPU wavefront integrator itself: it is f64 and nalgebra, the
  shader f32 and glam; for now the tests hold them together.

- Measuring on real GPUs (the Mac's Metal), and tuning: workgroup size, f16 storage, stack
  depth. The shader is a megakernel (one path per invocation); pbrt's GPU renderer queues
  paths between kernels per stage, which helps divergent materials on real GPUs.
- On the GPU: the light BVH (area lights are chosen by power), Sobol' samples (a hash per
  pixel, pass and dimension instead), goniometric and projection lights, aerial perspective
  from each ray's own origin (the table assumes the camera's), the sun's irradiance by altitude.
- Coverage: textures, coated and rough-dielectric materials, cylinders and other analytic
  shapes, media, spectral and motion-blurred renders; the scene's other samplers.
- pbrt's structure-of-arrays queues; ours are arrays of path structs.

### Reading (chapter 4)

- PBR 4th ed., chapter 4 (§4.4.1 blackbody, §4.5 spectral distributions, §4.6 colour, §4.6.6
  RGB to spectrum), §5.4.2 (`SampleVisibleWavelengths`).
- Wilkie, Nawaz, Droske, Weidlich, Hanika, "Hero Wavelength Spectral Sampling", Computer Graphics
  Forum 33(4) (EGSR 2014), doi:10.1111/cgf.12419.
- Jakob and Hanika, "A Low-Dimensional Function Space for Efficient Spectral Upsampling",
  Computer Graphics Forum 38(2) (Eurographics 2019), doi:10.1111/cgf.13626.
- CIE 015:2018, "Colorimetry", 4th ed. (matching functions, D65, CIELAB).
- Bruneton, "Precomputed Atmospheric Scattering: a New Implementation", 2017
  (<https://ebruneton.github.io/precomputed_atmospheric_scattering/>), including its evaluation
  of RGB against spectral rendering of the sky; ASTM G-173 (solar spectrum); Serdyuchenko et al.,
  "High spectral resolution ozone absorption cross-sections - Part 2", AMT 7, 2014,
  doi:10.5194/amt-7-625-2014.
- Malitson, "Interspecimen Comparison of the Refractive Index of Fused Silica", JOSA 55(10), 1965,
  doi:10.1364/JOSA.55.001205.

## 12. GPU and WebGPU roadmap: one set of kernels, per-area fallback

Goals (from review, November 2026):

- WebGPU in the browser is a target, not an afterthought: anything that runs on the GPU must
  survive translation to WGSL and WebGPU's limits, and the host must work without threads,
  blocking waits or a filesystem.
- The GPU's coverage grows one area at a time (a material, a shape, a kind of light), and
  whatever an area doesn't yet cover falls back to the CPU for that area only, not for the
  whole scene as now.
- One source of truth for shading: the kernel crate (`shaders/pathtrace`, f32, rust-gpu),
  run on the GPU and, for fallback and tests, on the CPU. The recursive tracer (`trace`, f64)
  stays the reference every other path is measured against.

### Review findings (code review of the wavefront and GPU paths)

Verified bugs, to fix first:

1. Mirroring transforms flip flattened triangles' normals: `Prim::transformed` keeps the
   winding when det < 0 (`flat.rs`), so one-sided emitters light the wrong side and
   dielectrics swap entering and exiting. Swap two vertices (and their normals) when det < 0.
2. Emissive (and dielectric) planes are one-sided in the flat scene and the shader, two-sided
   in `trace` (`Plane::intersects` faces the ray). Match it, or refuse to flatten them.
3. The shader's sphere-light cone, 1 - √(1 - r²/d²), cancels in f32: about twice too wide at
   r/d = 2.5e-4, and an infinite density (the light vanishes) below 1.7e-4. Use x / (1 +
   √(1 - x)), as the CPU's series does.
4. The shader samples the sky at texel centres only (no jitter within the texel), a slight
   MIS bias and aliased sky shadows. Keep the remainder of the uniform numbers, as
   `Distribution1D::sample`.

Risks: scenes past the GPU's buffer limits panic in wgpu rather than falling back (check sizes
against the adapter's limits and return Err); a full BVH stack in the shader drops nodes
silently (tie its size to `bvh.rs`'s depth bound); the shader's box test can make NaN for a
ray starting on a slab, which `TraversalRay::enters` handles; resuming a render saved by
another integrator mixes sample sequences (put the integrator in the state's key).

Maintainability: constants and table layouts are still duplicated between host and shader
(flags, material kinds, aerial table sizes, `MIN_ALPHA`, `POINT_SUN`, `LIMB_DARKENING`): make
them the kernel crate's `pub const`s. Smooth emitters take their side from the winding, not
the interpolated normal as `trace` does, and `SmoothMesh::flatten` drops all normals when one
is missing. Shading exists three times (`trace`, `wavefront::integrator`, the shader), and
the agreement tests compare image totals within 3% on scenes without transforms, plane
lights or small lights: compare regions (FLIP per tile), and add those cases.

Infrastructure:

- CI (`rust.yml`) never builds `--features gpu`, never runs the GPU tests, and can't notice a
  stale `pathtrace.spv` after the shader's source changes. Each run takes 35-40 minutes
  (debug-mode tests, every demo scene).
- `.github/workflows/dependabot.yml` is Dependabot's config in the workflows directory, so it
  fails as a workflow on every push; it belongs at `.github/dependabot.yml`, with ecosystem
  `cargo`, not `rust`.
- rust-gpu inlines the whole kernel into one function (the struct of buffer references needs
  inlining to legalise): 330 KB of SPIR-V becomes 1 MB of WGSL, a risk for browsers'
  compile times.
- PR #123 is 148 files and 31,000 lines, too large to review as one; review it by chapter
  (its commits are per chapter).

WebGPU feasibility, checked: naga translates `pathtrace.spv` to WGSL, which re-parses and
validates with WebGPU's baseline capabilities. The renderer itself doesn't build for
`wasm32-unknown-unknown`: `nv-flip-sys` (C++) and `getrandom` stop it first, and the terminal
UI, file IO and rayon's threads would follow.

### Architecture to reach

- Crates: `rays-core` (scene parsing, flat scene, CPU integrators; no terminal UI, no C
  dependencies; rayon behind a `threads` feature), `rays-kernels` (today's
  `shaders/pathtrace`: `no_std`, f32, run by the GPU and by the CPU fallback), the `rays` CLI
  (indicatif, nv-flip, EXR, saved states), and `rays-web` (wasm-bindgen: a canvas, scenes and
  assets by fetch, async readback).
- The GPU renderer becomes a wavefront in GPU buffers, as pbrt-v4's: path state as structures
  of arrays, and a kernel per stage (camera rays, intersect, classify, shade per material
  kind, shadow rays, accumulate), with queues between them.
- Per-area fallback through those queues. Each area has a status: GPU, CPU fallback or
  unsupported (the scene then renders with `trace`, as now). Classification after
  intersection puts each path in a GPU queue or a CPU queue; the CPU queue is read back,
  processed by the kernel crate's CPU build or the renderer's own code, and written back for
  the next stage. Intersection falls back the same way: objects the GPU can't intersect
  (procedural shapes, CSG) are intersected on the CPU for the rays whose segments reach their
  bounds, and the nearer hit kept.
- Shaders shipped as WGSL generated from the SPIR-V at build time (naga), so the web build
  needs neither naga nor SPIR-V at run time, and the native build can keep SPIR-V.

### Phases

0. Hardening: done. The four bugs and the risks above are fixed (buffer sizes and BVH depth
   checked against the device and the shader's stack; a NaN-safe box test; resumed renders
   catch up); shared constants live in the shader crate; a hard-case scene is checked tile by
   tile against `trace` and the GPU against the wavefront integrator (it caught f32 losing a
   small, distant sphere light, now sampled by pbrt's cone method). CI builds and lints
   `--features gpu`, runs the GPU tests on lavapipe, checks `pathtrace.spv` against the hashes
   of its sources (`scripts/shader-sources.sh --check`), runs tests in release, and Dependabot's
   config is in `.github/dependabot.yml`.
1. Web spike: done, in Chrome (headless, WebGPU on SwiftShader); Safari not yet tried. What
   was built, and how it differs from the plan:
   - The renderer is a library (`src/lib.rs`) and a CLI behind a default `cli` feature, rather
     than separate crates: the same dependency split (no C, no getrandom, no terminal in the
     library) with less churn while PR #123 is open. The library builds for wasm32 (rustfft
     2 -> 6, tobj without ahash, web-time's Instant, `build_apart` inline, `assets` for files).
   - `web/` (rays-web, wasm-bindgen): parses a scene, flattens it, renders a pass per animation
     frame and reads back every 8, finishing the image as the CLI does. `web/test.mjs` renders
     in headless Chromium; CI's `web` job compares that with the native GPU's image by FLIP.
   - The kernel shrank instead of losing its struct of references: one call site each for
     the traversal, shadow rays and lobe evaluation (WGSL 1.1 MB -> 390 KB; 2.4x faster on
     lavapipe). One more copy remains (the path's and the shadow rays' traversals, 50 KB).
   - WGSL is generated at build time and validated for WebGPU (`shaders/builder`).
   - Measured, 320x180, SwiftShader: shader compile and first pass 3-4 s; 250-540 ms a pass
     (software); scene setup 10.5 s, mostly baking the sky map single-threaded; camera rays
     17.7 ms a pass on the CPU, which would bound a real GPU's rate at larger sizes.
   - Found: a shadow ray re-hit its own sphere where sqrt is a few ULP out (WebGPU allows it),
     darkening spheres; fixed by the sphere test's early out. Browser vs native GPU, mean FLIP:
     0.0033 on `spheres` at 256 spp (CPU seed to seed: 0.012), 0.0003 on `demo.json`.
   - Found on the Mac's Metal (the first run on a real GPU): images 12% dark wherever the sky
     was sampled, and the GPU tests failing (they pass on lavapipe). naga's MSL and HLSL
     writers write a loop's continuing block before its body, so the body's values it uses
     (and its `break if`) are re-evaluated after the block's own stores: rust-gpu's
     `while lo + 1 < hi` left one iteration early (the sky's binary search, BVH traversal),
     and a count kept across iterations came out a quarter of the right one. The builder now
     folds continuing blocks into loop bodies (`fold_continuing_blocks`), Metal and DX12
     take the WGSL, and a test checks the WGSL's loops without a GPU. Demo, 20 spp, mean FLIP
     against `trace`: 0.1425 -> 0.0295 (the CPU wavefront integrator: 0.026). Not yet
     reported upstream (gfx-rs/wgpu).
   - Next for the web: camera rays on the GPU (pinhole and thin lens), the sky baked on the GPU
     or smaller, a scene picker and progressive display on the GPU, timings on real GPUs
     (the Mac, phones), Safari.
   - Benchmark of the megakernel on the M2 (Metal; 8 CPU threads), after the fixes in #128,
     #140-#143 (`scripts/benchmark-gpu.sh 640 360 8 64 256`): the 17 demo scenes the GPU
     renders, cost of a sample from the difference between 8 and 64 spp, FLIP at 64 spp
     against `trace` at 256. ms a sample, trace / wavefront / GPU, and FLIP, wavefront / GPU:

     | Scene            | trace | wavefront |  GPU | GPU setup | FLIP wf | FLIP GPU |
     |------------------|------:|----------:|-----:|----------:|--------:|---------:|
     | demo             |  46.2 |      41.3 | 19.0 |    1.2 s  |  0.0167 |   0.0197 |
     | astigmatism      |   6.1 |       7.9 |  4.7 |    0.3 s  |  0.0062 |   0.0062 |
     | glossy-sun       |  43.6 |      40.7 | 15.2 |    1.2 s  |  0.0178 |   0.0214 |
     | instances        |  83.3 |      89.0 | 38.2 |    1.2 s  |  0.0164 |   0.0208 |
     | lamp-field       |  55.5 |      53.3 |  7.5 |    0.3 s  |  0.0702 |   0.3736 |
     | lamps            |  45.7 |      33.8 | 21.9 |    0.3 s  |  0.0272 |   0.0298 |
     | lens-flare       |   7.1 |      48.0 |  5.7 |    4.0 s  |  0.0049 |   0.0109 |
     | limb-sunset      | 278.2 |     285.9 |  4.7 |    2.4 s  |  0.0011 |   0.0885 |
     | night-orbit      | 400.5 |     406.0 |  6.2 |    0.7 s  |  0.0044 |   0.0562 |
     | panorama         |  30.5 |      24.3 | 13.3 |    0.3 s  |  0.0118 |   0.0146 |
     | realistic-camera |  65.5 |      59.1 | 25.9 |    0.4 s  |  0.0566 |   0.0594 |
     | sky-custom       |  47.9 |      47.7 |  5.6 |    1.1 s  |  0.0094 |   0.0200 |
     | sky-presets      |  52.7 |      52.7 |  5.2 |    1.2 s  |  0.0113 |   0.0207 |
     | sky-sunset       |  56.0 |      48.6 |  7.1 |    1.1 s  |  0.0107 |   0.0179 |
     | spheres          |  66.4 |      41.8 |  7.5 |    1.1 s  |  0.0164 |   0.0201 |
     | stratosphere     | 336.0 |     356.0 |  4.0 |    3.4 s  |  0.0037 |   0.1780 |
     | deep-space       | 145.3 |     152.7 |  4.1 |    0.5 s  |  0.0007 |   0.0414 |

     What it shows:
     - Geometric mean, a sample: 7.2x the wavefront integrator, 6.8x `trace`; at 64 spp with
       setup, 2.9x the wavefront integrator. Not a like-for-like comparison where the sky
       dominates: there the CPU evaluates the atmosphere for every ray and the GPU looks it up
       in a baked map (35-90x faster), which is also why the GPU is worse there (the map's
       0.35 degrees a texel bands a narrow view of the limb, and smears stars).
     - On scenes of geometry and materials (demo, glossy-sun, instances, lamps, panorama,
       realistic-camera, astigmatism) the GPU is 1.5-2.7x the 8-thread CPU. On the demo a pass
       takes 18.6 ms, 2.8 ms of it the CPU's camera rays: the shader is the bound, the case for
       the queued stage kernels below. With `realistic-camera` the reverse: tracing camera rays
       through the lens on the CPU (28.7 ms a pass) is the whole cost; camera rays on the GPU
       would remove it.
     - At equal samples the GPU is noisier everywhere (demo 0.0197 against 0.0167): its hashed
       random numbers against the CPU's Sobol' points.
     - `lamp-field` asks for the light BVH, which the GPU ignores silently, choosing among 900
       lamps by power: unbiased (same exposure) but 5x the error. It should at least say so.
     - Not the GPU: on `lens-flare` the CPU wavefront integrator takes 48 ms a sample against
       `trace`'s 7.1.
     - 16 of 72 demo scenes reach the GPU (plus `deep-space` after #142); the rest stop at
       flattening (media, procedural shapes, textures, spectral rendering): phase 3's fallback.
   - Sky and space on the GPU (done): the GPU's own sky, not an
     approximation of it. Goal: as little difference from the CPU as f32 allows.

     Result: ray by ray, the shader's air is within 3e-5 of the renderer's (sky, aerial
     perspective, sunlight; ground to orbit, below the horizon, moonlit) and its space within
     4e-4 (`test_air_matches_the_renderer`, `test_space_matches_the_renderer`). Images, 640 x
     360, 64 spp, mean FLIP against `trace` (GPU, then wavefront): limb-sunset 0.0011 / 0.0011
     (0.0885 with the map), stratosphere 0.0020 / 0.0017 (0.178), night-orbit 0.0039 / 0.0043
     (0.056), sky-sunset 0.0117 / 0.0107, sky-custom 0.0105 / 0.0094, glossy-sun 0.0200 /
     0.0175. The sun's disc needed its angle from the chord and its solid angle as
     4π sin²(r/2): from f32 cosines its edge was ragged (cos θ within rounding of 1).

     Found, not yet solved: the kernel's size. rust-gpu inlines everything into one kernel;
     the air and space took the WGSL from 396 KB to 834 KB (after folding the sky's two call
     sites into one, and space's seven of fbm into three). A demo sample went from 19 ms to
     48 ms (the CPU's: 41), though the demo has no space: code that never runs still costs
     registers and occupancy. In a browser the shader's compile went from 2.7 s to 11.8 s.
     The remedy is the queues of phase 2 below: sky and space in their own kernel, fed the
     escaping rays, the sky's light samples and aerial perspective's in-scattering (the
     transmittance, which the path needs at once, is a short march of depths alone).

     Done: a wavefront by bounce, on #124. Per sample on the M2 at 640 x 360 (baked map /
     exact in one kernel / exact, split; the CPU wavefront integrator's): demo 19 / 48 / 13.9
     ms (41), spheres 7.4 / - / 11.8 (42), sky-sunset 7.1 / - / 11.4 (49); limb-sunset 46,
     night-orbit 58, stratosphere 23 ms (the CPU's 286, 406, 356). Images unchanged (the same
     random numbers). In Chromium (WebGPU on the M2): compile and first pass 7.4 s (2.7 s with
     the map, 11.8 s in one kernel); spheres at 160 x 90 35.5 ms a pass (16.4 ms with the
     map), where a pass's `max_depth` + 2 rounds of dispatches cost more than the pixels.
     Browser against native: FLIP 0.0025 (spheres), 0.0002 (night-orbit).

     Design: a wavefront by bounce. A compact queue of sky queries would need
     several of a pixel's results summed, and WebGPU has no float atomics; one bounce at a time
     bounds each pixel's queries at three, in fixed slots. Two entry points: `bounce` advances
     each path one vertex (its state in a buffer between dispatches; the camera rays' buffer
     becomes it, which keeps to WebGPU's 8 storage buffers) and fills its pixel's slots
     (escaping ray, sky light sample, aerial in-scattering: origin, direction, weight, and a
     distance for the last); `sky` evaluates a pixel's slots at one call of `background` and
     adds them to its sum. A pass is `max_depth` + 1 pairs of dispatches. Known: images must
     not change (the same random numbers, in the same order; tests compare the shader's CPU
     build and the GPU). Assumed, to measure: each kernel's code is small enough to recover the
     megakernel's speed, and the extra dispatches cost less than they save.

     Known (from the code): the CPU's escaping rays take `LUTSky::air_radiance`, a lookup in
     `SkyViewLUT` (8 altitudes, 1-200 m, 256 x 128, Rayleigh, Mie and multiple scattering
     before the phase functions, which are applied exactly) above the horizon and below 200 m,
     and otherwise `Air::scattering`, an exact march (32 view steps by `span_samples`, 16 towards
     the sun at each, `MultipleScattering`'s 32 x 32 table); plus a moonlit copy of the sky
     (`LUTSky::moonlit`) and `space_seen` (space's radiance times `transmittance_to_space`,
     skipped below `threshold` of the sky's light). Hits are hazed by `Air::segment` from each
     ray's origin (a 32-step march with the sun's depth table). Sunlight at a shading point is
     `Sun::irradiance_at` (the sun's depth table there); the sun's disc is from the ray's
     origin. The GPU instead bakes a 1024 x 512 map and an aerial table from the camera, and
     uses one sunlight colour: all three approximations.

     Plan:
     1. Air: upload the atmosphere's parameters, the sun's depth table, the multiple
        scattering table and the sky-view tables (about 9.4 MB a sky; WebGPU allows 128 MB a
        binding); port `air_radiance` (table and exact march), the moonlit sky, `segment`,
        `sun_transmittance` and the disc to the shader. Escaping rays, hits, sunlight and the
        disc then evaluate per ray, as on the CPU. Test: the shader's CPU build against
        `LUTSky` and `SkyMaterial` ray by ray (on the ground, at 200 m either side of the top
        table, from orbit, below the horizon, at the terminator), then images against the
        wavefront integrator by FLIP.
     2. Space: stars from a catalogue built on the CPU (`Stars::each`, sorted by cell, with
        each cell's offset: the shader can't run `Pcg32`, which needs 64-bit integers WebGPU
        lacks), evaluated as `Stars::radiance` over the same neighbourhood; the Milky Way,
        nebulae and galaxies from their parameters and `SeededNoise`'s permutation tables,
        ported (Perlin, fBm, warped fBm, reddening); `bound` and `threshold` as the CPU.
     3. The baked map stays only as the distribution sky samples are drawn from (MIS keeps
        that unbiased); its radiance is no longer used.

     Assumptions, to check: f32 is close enough given altitudes computed without
     cancellation (h = (|p|^2 + 2 R p_y) / (|p - c| + R) about a planet centred below the
     origin, not |p - c| - R, which loses 0.5 m at Earth's radius); the exact march (512 exps
     a ray) is affordable for the escaping rays of orbital scenes; the WGSL stays within what
     browsers compile (rust-gpu inlines everything: few call sites for the march and noise).
     Spectral skies stay on the CPU (the GPU doesn't render spectrally).
2. GPU wavefront with queues: replace the megakernel with stage kernels and queues, with
   identical images (FLIP against the megakernel), then measure on real GPUs (the Mac; the
   browser) against the megakernel to decide which to keep for which device.

   Started: a wavefront by bounce (`bounce_paths`, `answer_sky`; above).

   Done, on #114: queues of active paths. A round's dispatch covers the paths still alive,
   not every pixel.
   - One buffer holds two queues of pixel indices and a four-word header each: the dispatch
     that covers the queue, as `dispatchWorkgroupsIndirect` reads it, and its count.
     `bounce_paths` takes its paths from one side and appends those still alive to the other
     with `atomicAdd`, extending that side's dispatch as it fills (a group in x for the first
     item of each 64, a row in y for each 65,535 groups); `answer_sky` runs over the same
     queue; the next round swaps sides (`Params::seed.z`, so two parameter buffers and bind
     groups). Between rounds the host copies the filled side's header to the buffer the next
     dispatch reads (a buffer bound for writing can't also be a dispatch's arguments) and an
     empty header over the side just read: two buffer copies, no kernel.
   - Within WebGPU's 8 storage buffers a kernel: the image left the rounds' bind group for a
     kernel of its own, `add_paths`, once a pass; the queues took its place.
   - The spike's answers: rust-gpu's `atomic_i_add`/`atomic_load`/`atomic_store` on a
     `&mut [u32]` work (scope `QueueFamily`: `Device` needs a capability under Vulkan's memory
     model); naga 30 reads them and makes the buffer `array<atomic<u32>>` (so every access
     to it is atomic), and the WGSL validates for WebGPU. Runs on Vulkan from the SPIR-V and
     from the WGSL (lavapipe), and in Chromium (WebGPU on SwiftShader). A separate spike on
     the M2 (an atomic append, indirect arguments written by a one-thread kernel in a bind
     group of its own, then `dispatch_workgroups_indirect`) ran correctly on Metal from the
     WGSL; these queues themselves are still to run there, and on DX12.
   - Images unchanged: pixel-identical at 320 x 180, 8 spp on instances, demo, glossy-sun and
     night-orbit; the ten GPU tests pass; browser against native FLIP 0.0025 on spheres.
   - What it saves, counted on the kernel's CPU build (`measure_traversal`): of a pass's
     pixel-rounds, the share with a live path is 21% on demo (max depth 9), 29% on glossy-sun
     (6), 57% on instances (3) and spheres (2). Dispatches a pass: 2 (d + 1) + 1, from
     2 (d + 2) - 1, plus two small copies a round.
   - Timed on llvmpipe only (320 x 180, a sample, median of 3): demo 48.8 -> 35.9 ms,
     glossy-sun 52.9 -> 41.3, instances 95.9 -> 90.2 (inside its spread). A dead path's
     invocation was already cheap (one load and a branch), so the gain is less than the live
     share suggests; on a real GPU, where it is cheaper still, expect less, and measure
     (`scripts/benchmark-gpu.sh`, and `web/test.mjs` for the browser's time a pass).

   Done, on #114: the first stage split, and the test's own record.
   - A bounce is `intersect` then `shade`; on the GPU a kernel each (`intersect_paths`,
     `bounce_paths`), run in turn over the round's queue, the hit kept in the path
     (`PathState::hit`, the primitive in `state.z`; 96 bytes a path from 80). The closest-hit
     traversal is a kernel of 5 buffers; the shading kernel keeps one copy of the traversal,
     for its shadow rays, not two. A round is three dispatches from two.
   - The primitive buffer is packed (`pack_prims`): each primitive's test record first (48
     bytes: a vertex and two edges, or a centre and radius, with the kind), then each one's
     shading record (80 bytes). A test read 112 bytes. Shading rebuilds the primitive from
     both, with the original vertices, so every result is the same bits.
   - Images unchanged again (pixel-identical on instances, demo, glossy-sun, night-orbit,
     lamps); GPU tests pass from the SPIR-V and the WGSL; browser against native FLIP 0.0025.
   - On llvmpipe neither shows: a sample's time is the same within its spread (about 25%).
     They are for a real GPU's registers and memory traffic: measure there.
   - How the work divides (`measure_traversal`, the kernel's CPU build on one thread, the
     share of `radiance`'s time inside the traversal, closest hits and shadow rays together):
     demo 31%, instances 41%, glossy-sun 23%, spheres 16%, lamps 47%, night-orbit 1%. So on
     these scenes most of the time is shading and the sky, not intersection; a scene of
     more geometry than `instances` (126,401 triangles) isn't among those the GPU renders.

   Still to come:
   - Shadow rays as a stage (an any-hit kernel), which would leave the shading kernel with
     no traversal at all. The difficulty, known: a vertex casts one shadow ray for every
     point light and three more (sun, an area light, the sky), and adds what they find in
     that order. Kept exact, that is one invocation a path walking that path's rays in
     order, from a record each (direction, distance, the light to add: 32 bytes), so
     pixels x (lights + 3) records: 60 MB at 640 x 360 with 5 lights, but 6.7 GB with
     `lamp-field`'s 900, past any buffer. Options: rounds over part of the queue at a time
     (a slice sized to the buffer); or point lights chosen one a vertex (which changes the
     estimator, so the images, and wants the light BVH on the GPU first: phase 4). To
     decide once the M2 says whether the shading kernel's size still costs.
   - Shading by material kind: hits sorted into a queue each (escaped, emitter, each
     kind), a kernel each; the random numbers drawn in the same order, so images and the
     GPU-against-CPU-build tests hold. The queue buffer has room for more sides.
   - The traversal's stack: 64 entries and as many entry distances, 512 bytes a thread.

   Mesh intersection, the other large speedup. Known (the shader's `trace`, `bvh.rs`): a
   binary SAH BVH, leaves of up to 8; a per-thread stack of 100 in a local array (likely
   spilled); a node's box tested when it is popped, children pushed in a fixed order, so
   neither nearer-first nor skipped when missed; each test loads a whole 112-byte `Prim`,
   normals included; instances flattened into world triangles (no instancing on the GPU).
   In order:
   1. Measure: box and triangle tests per ray (counted as rays are), and a pass's time with
      shading off, on demo, instances and glossy-sun.
   2. Ordered traversal (Aila and Laine, "Understanding the Efficiency of Ray Traversal on
      GPUs", HPG 2009): both children's boxes in the parent, tested together, the nearer
      visited first, the farther pushed only if hit.
   3. A compact buffer for the test (a vertex and two edges), normals and materials fetched
      for the hit alone.
   4. The stack sized by the tree's depth (`bvh_depth`), not 100.
   5. Intersection as its own stage (above), with an any-hit kernel for shadow rays, and rays
      sorted for coherence once they are queued.
   6. A wide BVH (4 or 8 children; compressed, after Ylitie, Karras and Laine, "Efficient
      Incoherent Ray Traversal on GPUs Through Compressed Wide BVHs", HPG 2017).
   7. Two levels: a tree of instances over a tree per mesh, so instanced scenes (forests)
      don't multiply their triangles.
   8. Perhaps, natively only: hardware ray queries (wgpu's are experimental; WebGPU has
      none; the M2 has no ray tracing hardware, the M3 does).
   1-4 apply to the current kernels, and come first.

   Measured first on the M2, before the queues and this work (`bench_passes`, since dropped
   for `measure_traversal`; GPU time a pass at 640 x 360, the fastest of three): demo 22.8 ms,
   instances 39.6, glossy-sun 18.9, spheres 7.7. The demo's first round (bounce and sky) took
   8.5 ms and its nine later rounds 14 ms, though its paths average two vertices: about 0.8 ms
   a dispatch of a large kernel over every pixel, idle or not (reading only an ended path's
   flags changed nothing, so not memory traffic). That cost is what the queues remove;
   instances' first round, 20 ms, was traversal-bound.

   Done, on #114: 1, 2 and 4. Measured on the kernel's CPU build (`pathtrace::stats`,
   `gpu::tests::measure_traversal`; the GPU runs the same code, so does the same work), box
   tests and primitive tests a ray at 160 x 90, before and after:

   | Scene      | primitives | tree depth | boxes before | after | primitives before | after |
   |------------|-----------:|-----------:|-------------:|------:|------------------:|------:|
   | demo       |        993 |         14 |          3.3 |   4.1 |               1.3 |   1.3 |
   | instances  |    126,401 |         24 |         21.3 |  20.3 |               2.3 |   2.1 |
   | glossy-sun |          5 |          3 |          3.3 |   3.2 |               1.7 |   1.7 |
   | spheres    |          4 |          3 |          2.3 |   2.6 |               1.4 |   1.4 |

   - Ordered traversal: the node buffer holds interior nodes only, each with its two
     children's boxes (64 bytes; leaves have no node). A ray tests both at one visit, descends
     into the nearer, and stacks the farther, with the distance at which it enters it, only if
     it does; a stacked child is dropped unvisited if something nearer was hit meanwhile.
   - What it bought is not fewer box tests, which stay about the same (the old traversal
     already skipped boxes beyond the best hit, when it popped them), but half as many node
     fetches and loop iterations (two boxes a fetch), and a few fewer primitive tests where
     there is depth to order. A child that isn't there (a tree of one leaf) is `NO_CHILD`: no
     box says "nothing", since the slab test lets every ray into an inverted one, which made
     the first version loop forever on such trees (found on the CPU build;
     `test_traversal_matches_brute_force` now covers trees of none, one leaf and many).
   - The stack is 64 entries (one a level of interior nodes) and as many entry distances, from
     100 entries: 512 bytes a thread from 400. So not smaller, as step 4 meant it to be. To
     do: pack the distance's ordering into the entry, or re-test instead of storing it.
   - Images are unchanged: pixel-identical at 320 x 180, 8 spp on instances, demo and
     glossy-sun (old kernel against new, the same random numbers).
   - Timed only on llvmpipe (software Vulkan, 4 cores; no GPU in the container): a sample at
     320 x 180, median of 3, instances 94.8 -> 84.9 ms, demo 48.6 -> 40.9 ms, with run-to-run
     spread as large as the difference. The WGSL grew from 772 KB to 816 KB. To measure on the
     M2 and in a browser on a real GPU before building on it (`scripts/benchmark-gpu.sh`).
   - Still to do of 1: a pass's time with shading off.

   Measured on the M2 (Metal), #114's GPU at 63032db (November 2026):
   - Correct there: the 13 GPU tests pass on Metal, the queues, the intersection kernel and
     the host queue included; images as before (FLIP against `trace` unchanged on all 17
     scenes); browser against native FLIP 0.0025.
   - A one-sample pass's GPU time (`gpu.run`, 640 x 360, fastest of 3), before the queues ->
     now: demo 22.8 -> 17.4 ms, instances 39.6 -> 23.6, glossy-sun 18.9 -> 15.1, spheres
     7.7 -> 10.2 (two rounds to save, and a third dispatch and the queue's copies a round).
   - Through `render` (blocks of 5 lanes at 640 x 360), a sample's cost, from 8 and 64 spp
     (`scripts/benchmark-gpu.sh`; the CPU wavefront integrator's in brackets): demo 10.6 ms
     (43.2), instances 34.6 (89.4), glossy-sun 24.4 (41.2), spheres 23.2 (43.9), sky-sunset
     20.5 (47.1), deep-space 21.5 (138.8), limb-sunset 58.8 (278.5), stratosphere 30.1
     (322.4); geometric mean 2.7x the CPU's. The light scenes cost twice what a one-sample
     pass does, because:
   - The host, not the GPU, is half of a light scene's time. Per 64 spp (13 blocks) on
     spheres: planning 15 ms, `begin_pass` 705 ms, the GPU and readback 832 ms, merging 21
     ms; sky-sunset 621 and 781; demo 607 and 1189. `begin_pass` builds a block's paths one
     pixel at a time (`PathState::start`, 1.15 million a block, one thread), filters the live
     ones on one thread, and uploads 110 MB of path states; and none of it overlaps the GPU,
     which waits for the block before it to be read back.
   - In Chromium on the M2: spheres 35.5 -> 23.8 ms a pass, night-orbit 131 -> 64.8 (160 x
     90, 32 spp); compile and first pass 7.8 s (7.4 s before).
   Next, by these: the host's part of a block (paths built in parallel; uploaded as camera
   rays, 32 bytes, with the paths started by a kernel, not 96; then the next block built
   while the GPU runs this one).
   Done, the three, a commit each. A 64 spp render at 640 x 360 on the M2, before -> after
   each: spheres 2.03 -> 1.72 -> 1.47 -> 1.30 s, sky-sunset 1.90 -> 1.66 -> 1.38 -> 1.24, demo
   2.29 -> 2.05 -> 1.86 -> 1.72 (a block's preparation, spheres: 705 -> 479 -> 257 ms, then
   overlapped). The paths are started by `start_paths` from the rays (whose d.w carries the
   sample's number), which no longer renormalises them (unit already, from the host's f64), so
   images differ only in rays' last bits: FLIP against trace unchanged to four places. The
   rays' buffer counts in the budget: 4 lanes at 640 x 360, not 5. The next block's rays are
   made on a guess (every pixel carried on) and kept only if the scheduler's plan matches,
   which it did for every block here; adaptive sampling's plans fall back. Shadow rays as a stage, and shading by material, wait: the
   traversal is 16-46% of the CPU build's time on these scenes, and the host is the larger
   cost on the light ones.
   Against master's benchmark (`scripts/benchmark.py`, `demo/benchmarks/teapot-sky.json`,
   320 x 240) on the M2, after merging master (November 2026): the path tracer is unchanged by
   this branch (image identical, 0.387 -> 0.384 s at 16 spp). Render time at 16 / 64 / 256 spp:
   path tracer 0.39 / 1.57 / 6.24 s, CPU wavefront 0.43 / 1.70 / 6.75 s, GPU 0.63 / 1.09 /
   2.71 s. A sample after the 64th: 24.3, 26.3 and 8.4 ms. The GPU starts about 0.5 s behind.
   The start, timed (`GpuRenderer::setup`, printed with the adapter; four cores and llvmpipe,
   teapot-sky): 1.43 s, of which the scene's buffers 1.10 s, the device 0.05, the shader's
   module 0.01, the kernels' pipelines 0.27. The buffers were the sky map: 1024 x 512 texels,
   each the sky's scattering integrated (in parallel already), though with a skysphere's air
   or space the shader evaluates the sky for each ray and the map only chooses directions to
   sample. Baked there at the CPU's sampling resolution (128 x 64, a visibility ray a
   texel): the buffers 0.055 s, FLIP against trace unchanged (teapot-sky 0.0253, demo
   0.0210, night-orbit 0.0044 -> 0.0038). The pipelines are made on threads: 0.27 -> about
   0.18 s here; on Metal, where each compiles its kernel, to be measured. Set-up 1.43 ->
   0.30 s.
   Time by kernel: each kernel now runs in a compute pass of its own with the device's
   timestamps at its ends, where it has them (`gpu::Timers`; Vulkan and Metal natively), and
   the report's stage table has the GPU's seconds. On llvmpipe (a CPU, so shares of work, not
   of a GPU's time), 320 x 240, 64 spp: teapot-sky intersect 1.55 s, shade 1.70, sky 0.89;
   spheres 0.22, 0.67, 0.58; night-orbit 0.14, 0.62, 13.5 (the sky and space for every
   escaping ray and sky sample). The M2's table is what should pick the next kernel to work
   on.
   Next, in order: the start on the M2 with these and the readback (every block reads back the whole
   image's sums and squares: keep the image on the GPU, read it for progressive output and at
   the end); then phase 3, since few scenes reach the GPU yet.
   What keeps the demo scenes off the GPU, surveyed (November 2026; 63 scenes, 14 too slow
   to build for the survey): 13 render there. Of the rest, by what is in the way: the ocean
   and a cloud volume together 14 (the cloud atlas), the ocean alone 6, rings 3, an ocean and
   volume with crepuscular rays 2, grass and terrain 2, and one each of block terrain,
   terrain with a volume, terrain with a volume and a forest, displaced terrain with a
   forest, fireworks, grass with terrain and forest, a volume alone (orbit), a volume with
   crepuscular rays (overcast), and the stress test (everything). So: the ocean first, then
   media; nothing else moves more than three scenes.
   Done towards it: a refusal names the objects in the way (`Geometry::kind`), and a shape
   that isn't primitives is kept whole in the flat scene and intersected by its own code
   (`FlatScene::shapes`), so the CPU's wavefront integrator renders oceans, terrain, rings,
   tori, CSG and the rest (FLIP against trace at 160 x 90, 32 spp: ocean-1 0.0245, ocean-boat
   0.0145, block-terrain 0.0157, saturn 0.0004); the GPU needs a kernel for each kind, and
   says which it lacks.
   The sea's shape, on the GPU (`pathtrace::ocean_hit`, a port of `Ocean::intersects`: the
   planet's sphere in `excess`'s form, or a plane; a march over the three wave tiles, in
   `tables`, where they displace it; the waves' slopes in the normal everywhere), tested
   with the planes for nearest hits and shadow rays alike; its material is still the
   host's. Verified on lavapipe (SPIR-V and WGSL): `test_intersects_the_sea` (a plane and a
   planet, against the wavefront integrator, 6% a tile), and FLIP against trace at 160 x 90,
   32 spp: ocean-1 0.0252, ocean-boat 0.0121, ocean-2 0.0166, moon-glade 0.0185, each as the
   CPU integrator's. Known: far from the origin f32 resolves the smallest tile's texels
   coarsely (normals only: a tenth of a texel at 100 km); the march stops after 1,024
   steps; pebble-beach's primitives (859 MB) exceed lavapipe's largest buffer; transparent
   water is still refused.
   The sea's water, on the GPU (`MAT_WATER`, after `PhysicalOcean::scatter`: the water body
   as a diffuse surface under what the surface lets in, lit by sampling the lights alone;
   the sun's glitter through Beckmann ripples; one reflection from a sampled ripple by
   Fresnel's equations), where the water is opaque and no moon lights it; it stays a host
   material to the CPU's integrator (`MaterialModel::water` says the kernels have it). So
   ocean scenes need no host, and render in a browser (ocean-2 in Chromium: FLIP 0.0001
   against native). ocean-1 at 160 x 90, 32 spp on llvmpipe: 5.1 s with the host's water,
   2.3 s with the kernel's.
   Two things found on the way, worth knowing again. Host shading had hidden the kernel's
   own hits and normals (the host finds the hit again on the CPU), so they are now tested
   ray by ray (`test_the_sea_matches_the_renderer`: distances to 4e-7, normals to 3e-4). And
   the kernel's water was first about 1% too bright on ocean-1, level with the path tracer
   only to FLIP 0.0156 at 1,024 spp where the host's water reached 0.0073: its reflected ray
   left from `above`, a centimetre off the surface there, where the renderer's leaves a
   millimetre up, and rays that skim the waves met the next one less often. From the
   renderer's place: 0.0078.
   Clouds, begun (November 2026). Not by porting: the shader is Rust, and what stops it
   compiling the renderer's own functions is their f64, their heap tables, their `dyn` and
   std, not the language. So a function both need is written once, in a crate of its own
   (`shaders/shared`), generic over the float (`Real`), its tables behind a trait (`Tables`),
   its constants ratios of integers so that f64 gets the double a literal would have been.
   The experiment, which held: Perlin's noise and the Nubis clouds' density moved there;
   the renderer calls them at f64 and its images are the same to the byte (benard-altocumulus,
   altostratus, desert-butte, crepuscular-rays; desert-noon differs between two runs of the
   old binary, so can't say) and as fast (altostratus, 240 x 135, 16 spp: 3.5 s for 3.6);
   rust-gpu compiles them at f32 and naga takes the WGSL; over 4,096 points through a
   layer the f32 density is within 8.5e-7 of the renderer's, and the kernel that calls it on
   the device (`probe_clouds`, lavapipe, SPIR-V and WGSL) within 1.8e-7 of that.
   Since: the walks through a medium (`shared::media`: delta tracking, residual ratio
   tracking, over a `Medium` and a `Random`), which `volume::Volume` now takes; and the rest
   of a flat Nubis layer (`shared::clouds::NubisField`: the weather map, the density, the
   bound on it within a weather texel). Images still the same to the byte, a little faster
   (altostratus 4.4 s for 4.8). On the GPU, `nubis_transmittance` is that walk at f32 through
   the layer's box: over 256 rays up and down through a layer, 64 estimates each, its mean is
   0.5578 against 0.5577 for the renderer's `Volume::transmittance` (the worst ray 0.013
   apart, within their noise), and the kernel on the device is within 3e-4 of the shader's
   function run on the CPU (lavapipe, SPIR-V and WGSL).
   Since: media in a render. The phase functions, the planet's curve of a medium and
   delta-M truncation's rules moved to `shared` (byte-identical), and the kernels track
   paths through media: `intersect` walks a path's ray through each medium before its
   surface hit (`pathtrace::media_collision`, `delta_track`), a collision is a vertex
   (`MEDIUM_HIT`, shaded in `shade` after `VolumeMaterial::scatter`: the phase function,
   truncation and the similarity relations, sun, lamps and an area light sampled alone, the
   sky left to the next ray), and every shadow ray is dimmed by the media it crosses
   (`media_transmittance`, `ratio_track`). The path's state (`volume`'s thread-locals on the
   CPU) is sixteen bits of its flags: the medium it last scattered in and how many times it
   has. The flat scene carries media as data (`Volume::flat`, `FlatScene::media`): a grey
   medium filling its box, constant or a Nubis layer, flat or round the planet. The CPU's
   wavefront stages have none, so such a scene is the GPU's or the path tracer's
   (`FlatScene::needs_kernels`). No sun or glitter probes: they change the noise, not the mean.
   Measured (lavapipe): fog in a box within 0.5% of the path tracer, plain, untruncated,
   with similarity and thick; `nubis-clouds` within 1% in the clouds in linear light
   (`gpu::tests::measure_clouds`). That comparison found a bias in the path tracer: a sun
   probe's vertex gathered the sun through densities scaled for the vertex that sent it,
   2 to 3% dark where the similarity relations begin (fixed in `volume_sunlight`). It also
   shows the sea's horizon 5% brighter on the GPU with no cloud at all: still to be found.
   Of the 13 Nubis demo scenes, altostratus, nubis-clouds, stratocumulus and stratus now
   render on the GPU; the rest wait on the Oz approximation (7 scenes use it), crepuscular
   rays, terrain shapes, or the global mapping (`orbit`).
   On CI: lavapipe on one kind of runner (AMD EPYC 9V45, Zen 5; Mesa 26.0.8, LLVM 21)
   renders the kernels a few percent too bright as rust-gpu's SPIR-V at its native 256-bit
   vectors (three tests: 3% on the materials scene, 20% in a tile of the hard cases). The
   same every run, alone or with other tests; right through the WGSL, right at 128-bit
   vectors, right on other runners, right on an Intel AVX-512 machine with that Mesa in a
   chroot, and unchanged by the driver poisoning its memory. So not a race and not memory
   nobody wrote: the code the driver's compiler makes for that CPU from one shape of our
   SPIR-V. Whether the driver or something undefined in the SPIR-V is at fault isn't known.
   CI runs lavapipe at 128 bits (`LP_NATIVE_VECTOR_WIDTH`), and a diagnostic step at the
   native width compares the device with the shader run on the CPU, sample for sample, for
   the failing scenes less one ingredient at a time
   (`gpu::tests::measure_device_against_shader`); a small scene of a floor, a ball and a
   sphere light differed there by 0.1%, only with the sphere light.
   Since (late November 2026), surveyed again first, the 79 demo scenes and the two in
   `demo/`, each tried at one sample: 9 reached the GPU, and none with a sea. The rough seas
   merged since (choppy crests and foam, both on by default) had taken every ocean scene off
   it: the kernel marched a plain height field, and its water had no foam. What was named as
   in the way of the rest (a scene may have several): the sea 13 (6 of them landscapes), a
   cloud's density 25 (altocumulus 4; the weather's fields 5; the others one or two each),
   terrain, grass and forests 12, crepuscular rays 10, diffusion 7, rainbows, halos and
   diffraction 5, the rings 4; and 8 were too slow to say.
   Done, in that order of what was cheapest for the scenes it moved:
   - Oz in the kernels' media (`MEDIUM_OZ`): at a path's first scattering the sun is the
     octaves' sum, one walk of `media_transmittance` each at the thinned density, and later
     vertices leave the sun out. A tile test against the path tracer. By itself it moves no
     demo scene: each of the seven that use it wants something more (crepuscular rays,
     terrain, another cloud).
   - Altocumulus (`benard_altocumulus`), moved to `shared::altocumulus` and not ported: the
     renderer's density is the same bits at 900,000 points (old function against new, with
     waves and turrets; renders themselves differ run to run, so a checksum of a picture
     can't say), the shader's f32 within 4e-5 of it and the device within 5e-6 of that. A
     third kind of medium (`MEDIUM_BENARD`), curved round the planet by the code the Nubis
     layers use (`KernelLayer`).
   - The sea's choppy crests in its kernel (`wave_source`: the map inverted by three rounds
     of fixed-point iteration, then the slopes through its Jacobian), from the displacement's
     tiles (five numbers a texel). Ray by ray against the renderer, 4,000 rays, a plane and
     the planet: none disagree on hitting, distances to 3e-7, normals to 3e-4.
   - Foam in the kernel's water (`sea_foam`): the tiles of fresh and residual foam at the
     point's source, broken up by `shared::sea` (the lace and the torn crests, moved there
     with the same bits at 600,000 points), a diffuse surface where it covers the point,
     bubbles paling the water where it doesn't. Tile tests against the CPU's integrator with
     foam over a third of the sea.
   Now on the GPU again: ocean-1, ocean-2, ocean-boat, moon-glade, nubis-clouds and
   stratocumulus; and new, altocumulus-castellanus, altocumulus-undulatus, benard-altocumulus
   and cirrocumulus: 19 of the 81. In linear light at 512 spp (`measure_clouds`, 32 x 18, bands
   of rows): benard-altocumulus within 0.8% of the path tracer in every band; nubis-clouds
   within 0.8% but for the sea's horizon band, 4.5% bright as before (still to be found).
   ocean-1 at 160 x 100, 32 spp: FLIP 0.028 against the path tracer at 64.
   Known:
   - Noise, not mean: with no sun probes a sunlit altocumulus is far noisier at equal
     samples (at 32 spp the comparison's exposure fit read 0.89, a least-squares fit pulled
     down by fireflies; at 512, 0.993, the path tracer's own). Probes in the kernels are the
     remedy.
   - The shader has grown: the WGSL from 2.4 MB to 4.4 MB (altocumulus's five noise calls and
     the choppy map, each inlined at every call of a density or of the sea). To measure on
     Metal and in a browser, where the compile was already seconds; if it costs, the
     altocumulus's noise calls fold into a loop, and the march needs only one copy of the
     height.
   - Far from the origin f32 resolves the foam's noise coarsely (its filaments are 0.6 m
     across: blocky beyond some tens of kilometres, where a pixel holds many).
   - The landscapes (landscape, landscape-orbit, terrain-alpine, -coast, -volcanic,
     moonlit-alpine) now flatten and are refused only for size: 130 to 386 MB of primitives
     against lavapipe's 128 MB buffer. A real device may take them as they are (untried);
     otherwise the primitives want more than one buffer, or 16-bit normals.
   Next: crepuscular rays (crepuscular-rays is ready but for them), then the other cloud
   kinds, moved one by one (cumulus, mammatus, lenticular and cirrus a scene each; the
   weather's fields five), sun probes, and the global mapping. The ocean's shape and water,
   ported earlier, should move to `shared` too, so that their second copies go.
3. The fallback framework: per-area status, classification, CPU queues for materials first,
   then intersection. Exit: every flattenable demo scene plus at least one with a
   procedural shape and one with an unported material renders through the GPU path with CPU
   fallback, matching `trace`.
4. Port areas to the GPU by use, each with a kernel, a test of its CPU build against the
   renderer, and a FLIP test of the GPU against `trace`. Order, by how often the demo scenes
   use them: image textures (albedo; textures as arrays within WebGPU's limits), cylinders,
   cones and discs, the light BVH, Sobol' samples, `coated_*` and `rough_dielectric`,
   per-ray aerial perspective, grid media, then the rest. Spectral rendering and motion blur
   stay CPU until the queues carry wavelengths and times.
5. Convergence: the CPU wavefront integrator runs the kernel crate's code for the areas it
   covers, removing the second copy of the shading (the decision needed: whether f32 is
   acceptable there, or the kernels become generic over the float type).

Each phase ends with the GPU and web paths measured against `trace` by FLIP on the demo scenes
they can render, and timings on the Mac's GPU and in a browser, not only on lavapipe.

### Open decisions

- Whether to split PR #123 into per-chapter PRs for review.
- f32 for the CPU wavefront integrator when it shares the kernels, or generic kernels.
- WGSL generated at build time (recommended) or translated by naga in the browser.

## 13. A scheduler: one owner for queues, pixel completion and CPU work

Status: step 1 done (#114). The design, and the reading behind it, live with the code, in
`src/scheduler.rs`'s module documentation: keep them there as the steps land, and this
section to what is planned and what was measured.

Goal: one component that decides what work runs next, where, and in what order, in place of
the four loops that each decide for themselves today. It starts as a small piece of host code
and grows into what keeps batches coherent in the data they touch.

### Known: who schedules what today

- `rendercontext::render` (the recursive tracer): regions by passes; `next_pass` decides each
  region's pixels from their noise (`adaptive::active`). The only place pixel completion
  exists.
- `wavefront::integrator`: batches of 4,096 paths a thread, each through every stage; a
  queue a stage, shading sorted by material kind.
- `gpu`: a pass is sample k of every pixel; rounds over the queue of live paths, sized on the
  GPU by the queue's own count (section 12). It has no pixel completion: every pixel takes
  every pass (it reports made-up sums of squares, `squares_at_least`), so `"adaptive"` does
  nothing there. A scene it can't flatten falls back whole.
- The scene builder (`web/app.js`): layers shared between workers, render servers and the GPU
  worker by layer number.

What makes a scheduler possible is already true everywhere: sample k of pixel p has its own
random stream, so an image doesn't depend on when or where a sample is traced. Every step
below must keep that, and test it: the same pixels from any two policies.

### The model

- Work item: a path (pixel, sample index, state), as `PathState` is.
- Queue: paths waiting for one stage on one resource. Stages: generate, intersect, shade (by
  material kind), shadow, sky, accumulate. Resource: what the batch must have at hand (a
  mesh or instance's tree, a texture, a medium's grid, a kernel).
- Executor: something that drains a queue: a GPU kernel, CPU code (the kernel crate's CPU
  build, or the renderer's own for what isn't ported: section 12's phase 3), later a render
  server. Each has a capacity and a cost to reach (a readback, a network hop).
- Policy: which queue next, how much of it, on which executor, in what order within it.
- Film: per pixel its sum, sum of squares and count; a pixel is complete when its noise is
  low enough or it has its samples. Generation draws only from pixels that aren't.

Two rates, which the design has to respect: decisions within a pass (which paths are in
which queue) are made on the GPU, from data, as the queue counts already are, since the host
can't see a count without a readback, which in a browser is a frame late. Decisions between
passes (which pixels, which samples, what goes to the CPU or a server, what is loaded) are
the host's.

### Steps, small to large

1. Pixel completion on the GPU. Done: `scheduler::plan` decides which pixels take samples
   next and how many, for the recursive tracer (`RenderContext::next_pass`, unchanged in what
   it decides) and now the GPU (`GpuRenderer::render`), a region at a time from the film
   alone. `add_paths` accumulates each pixel's sum of squares beside its sum; a pass's first
   queue holds only the pixels the plan names, each with its own next sample
   (`dispatch_samples`), so `"adaptive"` works on the GPU, and `main` no longer sends such
   scenes to the path tracer.
   - Verified: `test_samples_adaptively` (quiet pixels stop, the picture is the fully
     sampled one's within 3%, a render stopped at 16 samples and resumed equals an
     uninterrupted one pixel for pixel); without adaptive sampling images are pixel-identical
     to before, and 8 samples resumed to 16 equal a fresh 16.
   - Measured on demo.json, 320 x 180, a target of 64 samples and a threshold of 0.03: 24.2
     samples a pixel on average (16 to 64), 7.7M rays against 19.2M, mean FLIP 0.017 against
     the full render.
   - Known limits: the plan is made once for 8 passes (`PASSES_PER_READ`), as each needs
     the film read back, so a pixel may take up to 7 samples more than it needed; the
     browser's renderer (`web/src/lib.rs`) still gives every pixel every pass.
2. One vocabulary. Done: `scheduler::Stage` names the stages the CPU's wavefront integrator
   and the GPU's kernels share, and `scheduler::Stats` counts each stage's batches, paths and
   (where it can be told) time, and the paths alive at each round; both renderers record into
   it and a render prints it at the end. On the GPU the rounds' counts are the queues' headers,
   copied aside between rounds (no kernel changed), and time is the whole device's, as
   splitting it by kernel needs timestamp queries. There is no `Queue` or `Batch` type yet: a
   batch is a count, and the types can come with the first policy that moves one (step 3).
   Images are unchanged (GPU: 5 scenes pixel for pixel). First readings, demo.json at 320 x 180,
   16 spp: the two renderers agree that 21% of path-rounds have a live path (100, 100, 4, 2,
   1, 1, 0... % by round), instances.json 57%; on the CPU, of 1.67 s across threads, shading
   takes 52%, emission (the sky) 20%, shadow rays 10%, intersection 9%, camera rays 10%; a
   batch of 4096 paths is 1159 on average by intersection and 603 by shading, so the
   by-material sort is already working on small batches.
3. The CPU queue (section 12, phase 3). After intersection a path whose material or shape
   the GPU lacks goes to a queue the host reads back, runs on the CPU and writes back for
   the next stage. The scheduler sets how often (latency against batch size) and may hold
   such paths over to a later pass rather than stall the GPU's.
   - Done, the CPU's side: a material that isn't data no longer stops a scene flattening.
     It is `FlatMaterial::Host`, and the wavefront integrator's shading stage hands its
     paths, sorted last, to the scene's own material (`integrator::host_bounce`, following
     `trace::trace_sample`; the path lends the thread its sampler and regularisation state),
     counted as `Stage::Host`. Emitters must still be data (the stages' light sampling has to
     know them), and shapes must still flatten. 12 more demo scenes flatten (51 of 93;
     bumps, textures, pbrt-materials, rocks, the noise media, the moons and worlds).
     Verified: `test_host_materials_agree_with_the_path_tracer` (layered, rough glass and a
     texture among ported materials, under a sun, a point light, an area light and a sky,
     within 5% a tile), and at 160 x 90, 64 spp against the path tracer: mean FLIP 0.013 to
     0.030 on bumps, textures, pbrt-materials, rocks and noise-simple-demo, and moon.json
     and worlds.json pixel for pixel (one deterministic vertex, the same Sobol' points).
     The host's share of the time is now a number: textures.json 6.6 s of host shading for
     1.3M vertices, 5 us each.
   - Done, the GPU's side (natively; `gpu::host` has the design): `shade` stops a path at a
     `MAT_HOST` material (`PATH_HOST`, keeping its hit) and `bounce_paths` appends it to a
     third queue in the queue buffer (`HOST_QUEUE`; no new binding). After a pass's rounds
     the host reads the queue and the paths back (`GpuRenderer::block_with_host`), shades
     each vertex in parallel with `integrator::host_vertex` (the hit refound in f64 on the
     kernel's primitive; a Sobol' point keyed by pixel, sample and depth), writes the paths
     back, and runs the rounds again over those that go on, until none waits. A new flag,
     `PATH_LIGHTS_COUNTED`, carries `LightSampling::Exclusive` to the next vertex.
     Verified on lavapipe: `test_host_shades_what_the_kernels_cant` (the wavefront
     integrator's picture within 5% a tile; also through the WGSL), scenes without host
     materials pixel for pixel as before (5 scenes) and in a browser (FLIP 0.0025 against
     native), and at 160 x 90, 64 spp against the path tracer: mean FLIP 0.0135 rocks, 0.030
     bumps, 0.029 pbrt-materials, 0.023 textures, each the same as the wavefront
     integrator's.
   - Measured (llvmpipe, so the device's times mean little): textures.json, 64 passes: 384
     reads of the host's queue (6 a pass), 1.31M host vertices in 1.0 s of wall time,
     against 2.07M path-rounds on the device in 1.2 s.
   - Not yet: in a browser (a pass there is queued without waiting on the device; the host
     loop needs the page's pass to be asynchronous, and the scene's files and the scene
     itself in the GPU worker, which it has); shapes the kernels lack (intersection on the
     host: a queue before `intersect_paths`, and a host that can trace); reading back only
     the waiting paths (the whole paths buffer is copied each time: 96 bytes a pixel);
     any policy (every pass drains after its rounds, and the device idles meanwhile).
4. Regeneration and width. A path's sample index moves from the pass's parameters into the
   path, so a slot freed by a finished path takes a new sample at once and the wavefront
   stays full (van Antwerpen; Laine et al.), within a memory budget for the wavefront.
   - Regeneration: built, measured, set aside (`scheduler`'s "the wavefront's width" has
     the argument). A kernel at the end of each round added finished paths to the image and
     started their pixels' next samples from camera rays the host had laid out, the host
     asking the device between runs of rounds whether any path was left. Pixel for pixel
     the same images; but with one path a pixel a block waits for its slowest pixel, so
     demo.json (320 x 180, 64 spp) took 652 rounds against 640, and 4.66 s against 3.95 s;
     instances.json 8.6 s against 7.0 s; and a host material's pixel still needs a read of
     the device for every sample. Saving the rounds needs slow pixels to run on into the next
     block, so a film that is never whole, which adaptive sampling and resuming rest on.
   - Width: done. A pass carries up to 8 samples of every pixel at once, each in a lane
     (`pathtrace::slots`: slot `lane * pixels + pixel` of the paths, the sky queries and the
     queues; `add_paths` adds a pixel's lanes in order, so the sums are those of single
     passes), as many as `WAVEFRONT_BUDGET` (256 MB at 204 bytes a slot) has room for: 8 up
     to about 400 x 400, 1 from 1280 x 720. `scheduler::lanes` decides. Verified: the GPU's
     tests; images pixel for pixel as before (5 scenes at 8 spp, 4 at 64). Measured
     (llvmpipe, 320 x 180, 64 spp, against one lane): 80 rounds for 640; the device's time
     2.06 s for 2.33 s on demo.json, 1.88 for 2.21 on glossy-sun.json, 4.01 for 5.23 on
     instances.json.
   - Scenes with host materials: at first kept to one lane, as with 8 textures.json read
     the device 48 times for 384 but took 8.5 s for 7.0 s, each read copying every lane's
     paths to reach those waiting. Done since: the waiting paths are gathered by a kernel
     and the shaded ones scattered back by another (`gather_host`, `scatter_host`,
     dispatched over the host's queue, whose header now keeps its dispatch's size as the
     sides' do), so a read is the size of the work, and these scenes take every lane too.
     Pixel for pixel as before; 320 x 180, 64 spp on llvmpipe, against one lane and whole
     reads: rocks.json 9.4 s for 11.7 s, bumps.json 8.1 for 10.5, pbrt-materials.json 7.0
     for 9.8, textures.json 7.5 for 7.3 (every path's first vertex is the host's there).
   - In a browser: the scene builder's GPU worker queues a frame's samples in one pass
     (`Renderer::advance`), where the wavefront has the lanes. Checked in headless Chromium
     (the page's GPU, an edit, an orbit, a pick, a refused scene); not timed there.
   - Not yet: the budget from the device's memory rather than a constant; host materials
     in a browser. The second needs a decision first: there the host's shading would run on
     the GPU worker's one thread, while the page's CPU workers, which can shade those
     vertices in parallel, sit idle or render the whole picture themselves. That is two
     executors for one queue, which is what the scheduler's model is for, and the page's
     side of it (`web/app.js`) has to be part of the design.
5. Order within and between queues. Shading queues by material kind, and a sort key inside
   a queue (kind, then texture, then mesh and face, as Eisenacher et al.; or a ray's origin
   and direction). To measure before adopting: Meister et al. find reordering makes tracing
   1.3 to 2 times faster on recent GPUs, but that its own cost is hard to win back.
6. Resources. Queues keyed by what they need, and a resident set with a budget (textures
   and meshes on the GPU, files fetched in a browser, assets a render server has): run the
   queues whose data is at hand, load for the fullest of the rest (Pharr et al.; Navrátil
   et al.; Budge et al.). This is where instancing on the GPU (a tree a mesh under a tree
   of instances, section 12) and textures as loadable units come in, and where servers are
   chosen by the assets they hold, not by layer number.

### Open questions

- Does the CPU wavefront integrator move onto the same scheduler (section 12's phase 5), or
  only share its vocabulary?
- The wavefront's memory budget, and who sets it (the device's limits, the scene, the user).
- Whether a pass remains a unit at all once paths regenerate (resumable renders save per
  pixel counts, which survive it; the GPU's pass-indexed random numbers would need the
  index per path).

### Reading (verified to exist as cited; contents from their abstracts only)

- Laine, Karras, Aila, "Megakernels Considered Harmful: Wavefront Path Tracing on GPUs", HPG
  2013, doi:10.1145/2492045.2492060. Stage kernels and queues; the case for sorting work.
- van Antwerpen, "Improving SIMD Efficiency for Parallel Monte Carlo Light Transport on the
  GPU", HPG 2011, doi:10.1145/2018323.2018330. Stream compaction with sample regeneration.
- Pharr, Kolb, Gershbein, Hanrahan, "Rendering Complex Scenes with Memory-Coherent Ray
  Tracing", SIGGRAPH 1997, doi:10.1145/258734.258791. Reordering the work by what is in
  the cache; geometry and textures created lazily.
- Navrátil, Fussell, Lin, Mark, "Dynamic Ray Scheduling to Improve Ray Coherence and
  Bandwidth Utilization", IEEE Symposium on Interactive Ray Tracing 2007,
  doi:10.1109/RT.2007.4342596. Traversal as a scheduling problem; memory-to-cache bandwidth.
- Budge, Bernardin, Stuart, Sengupta, Joy, Owens, "Out-of-core Data Management for Path
  Tracing on Hybrid Resources", Computer Graphics Forum 28(2) (Eurographics 2009),
  doi:10.1111/j.1467-8659.2009.01378.x. A scheduling and data-management layer under a path
  tracer, over CPUs and GPUs together.
- Eisenacher, Nichols, Selle, Burley, "Sorted Deferred Shading for Production Path
  Tracing", Computer Graphics Forum 32(4) (EGSR 2013), doi:10.1111/cgf.12158. Large sorted
  ray batches, shading deferred until hits are sorted, for coherent texture access.
- Lee, Green, Xie, Tabellion, "Vectorized Production Path Tracing", HPG 2017. Queues that
  keep vector lanes full and data coherent, on the CPU.
- Meister, Bokšanský, Guthe, Bittner, "On Ray Reordering Techniques for Faster GPU Ray
  Tracing", I3D 2020, doi:10.1145/3384382.3384534. What reordering gains and costs.
- Pharr, Jakob, Humphreys, "Physically Based Rendering", 4th ed., chapter 15 (already the
  basis of `wavefront` and `gpu`).

## 14. From one seed: a world, a view, a picture

Status: piece 1 is built natively (November 2026: `src/world.rs`, see "Done" under it); the
rest is a plan. Goal: from a single seed the renderer builds a
world and renders an interesting picture of it, with nothing chosen by hand; everything it
chose is then an ordinary scene file, to be tweaked (the scene builder is the editor).

### Known: what stands between a seed and a picture today

- A full-scale `landscape` builds its planet (tectonics, the planet's simulation, climate) and
  its nested patches inside scene parsing (`terrain::object::full_scale_landscape`), printing
  as it goes. Each patch's evolution is cached by a hash of its parameters and domain
  (`Terrain::run_cached`: a snapshot a file, by years), so it resumes in time; the planet and
  the climate aren't cached, and nothing lists what a world is made of or how far it has got.
  (So it was; piece 1 below is now built.)
- Weather takes a seed and chooses its own (`weather::scene::choose_seeds`, `expand`): the
  one part that already goes from a seed to scene objects before the scene is keyed.
- Ground cover, forests, ecosystems and scatters are placed by rules on the landscape
  (docs/ecosystems.md), but a scene has to say which, and where.
- The camera is placed by hand in every scene. The landscape's site can be found
  (`"near": "mountains"`), the camera can't.
- The desert scenes' relief (`procedural::heightmap`'s `mesas`: caprock scarps, talus by a
  distance transform, joints, ledges, washes, laminae) is a heightmap type of its own, laid
  out by noise and by hand, apart from the simulated landscapes. The simulation's rock has an
  erodibility a cell, but no layers: nothing in it makes a cliff.
- `rays serve` renders layers of a scene it was sent whole, and builds it itself.

### The pieces

1. A world as a staged build with a state. Stages: the planet (plates, relief, climate), the
   site, the patches nested about it, the ground (cover, rock, snow and ice), what grows and
   lies on it, the weather, the time of day, the viewpoint. Each stage is keyed by the seed,
   its own parameters and the keys of the stages it reads, and writes its result under that
   key in a world directory beside a manifest (the stages, their keys, how far each has got,
   how long it took, a small picture of it: the planet and climate maps exist already). So a
   build stops and resumes at any stage, a tweak rebuilds from the stage it touches, and two
   scenes of one world share it. Sub-seeds are hashes of the seed and the stage's name, so
   changing one stage doesn't reshuffle the others.
   - The library gets `world::build(seed or description, on_progress)`, apart from scene
     parsing; the scene's `landscape` then reads a built world. Progress is events (stage,
     fraction, picture), which the command line prints and `rays serve` streams.
   - A World tab in the scene builder: the stages as they run, with their maps. In a browser
     the build runs in a worker (state in the origin's private file system) or on a server;
     the long stages are minutes natively, so a server is the likely home.
   Done (native): `src/world.rs`, whose module documentation has the design.
   - Stages `plates`, `climate`, `site`, `planet` (the whole planet's erosion) and a
     `patch <spacing> m` a level, each keyed by an FNV-1a hash of its parameters and the keys
     of the stages it reads, kept as `<stage>-<key>[-<years>].json` in the landscape's
     `"cache"` directory beside a manifest, `world-<key>.json` (stages, keys, what each reads,
     status, fraction, seconds, file, a 512-pixel map of each). The plates and the climate are
     now kept too. A long stage checkpoints every 30 s (`.part.json`), so a killed build
     resumes within a stage; `world::build(description, directory, on_progress)` reports
     `Progress` events (stage, fraction, message, picture) and stops when the callback says
     so. `full_scale_landscape` builds through it and reports through `world::report`, which
     prints unless a host installs a reporter; the weather reads the planet through
     `world::survey`.
   - Measured (4 cores): `demo/scenes/landscape.json`'s world takes 178 s fresh (181 s before
     the change) and 11.0 s reused (15.6 s before, when the plates and climate were simulated
     again: 4.6 s; the rest is the mesh), in 11 MB (5.9 MB before). The image at 96 x 54, 2
     samples, is the same to the byte before and after, fresh and reused; a small world
     killed (SIGKILL) part-way through its finest patch and run again gave the same image as
     one built in memory.
   - Not done: the stages after the patches (ground, what grows, weather, time of day,
     viewpoint: they are still scene parsing); sub-seeds hashed from the seed and the stage's
     name (every stage still draws from the landscape's one seed, as changing that changes
     every existing landscape: for piece 4's `world` object); streaming the events from
     `rays serve` and the World tab; a browser's private file system as the directory (on
     wasm the build runs in memory). Caches written before this (`landscape-<hash>-<years>.json`)
     aren't read: a world is rebuilt once into the new names.
   - Found on the way: a scene with `weather` and a full-scale `landscape` isn't the same
     between two runs of one binary (before this change too), so only the landscape's own
     images could be compared; and the weather takes the landscape's planet at the default
     radius (6371 km) while the landscape is drawn on the scene's (6360 km), so it simulates
     a second crust and puts the site elsewhere (-37.73°, 327.65° against -30.727°, 44.807°
     in the test scene).
2. The desert's relief from the terrain generation. Two levels, as the mesas work has both:
   - Process: rock in layers of differing resistance in the simulation (a caprock over
     shales), so stream power and hillslope retreat leave scarps, benches and buttes where
     the climate is dry and the strata flat; talus under them (`src/talus.rs`).
   - Detail below the cells: the mesas' devices (joints, ledges, laminae, gullies, washes,
     rounded shoulders) as relief conditioned on the simulation's fields (which layer
     outcrops, slope, flow, biome), through the displacement graphs, not laid out by noise.
   What `mesas` does that a simulation can't reach stays as a heightmap type; the test is
   whether `desert-mesas.json` can be a `landscape` at a desert site.
3. A viewpoint chosen by the renderer, seeded. Candidates from the terrain (shoulders of
   ridges, valley sides, shores, river bends, a little above the ground), scored on cheap
   views of each (the depth image and `trace::draft` exist): how the depth is spread between
   near, middle and far; where the horizon falls; how much relief, water, snow and cover are
   in view and how varied; the sun's angle on what is seen (the time of day is chosen with
   it); nothing blocking the lens. One of the best few, by the seed. Reading to do first, and
   to verify before citing: viewpoint entropy and terrain viewpoint selection.
   Begun (November 2026): `src/terrain/features.rs` finds the candidates' subjects (peaks and
   volcanoes by prominence, their key cols as passes, cliffs, glaciers, terminal lakes,
   confluences, gorges, headlands) on the simulations' cells, tries cameras on a ring about
   each (12 directions, three distances about the one framing it for the lens, 2 m and 30 m
   up), and measures them by rays marched over the large-scale ground: visibility of five
   points on the feature, clearance, skyline, pitch, framing, and for the four most promising a
   12 x 7 depth image (sky, near, middle, far, their spread, what blocks the lens). A `Judge`
   scores those terms (`Heuristic`, rules of thumb); `"features"` on a landscape reports them,
   `"feature"` on a camera takes one. Not done: the sun's angle on what is seen and the time
   of day; rendered drafts (`trace::draft`) instead of the marched depth image; the seeded
   choice among the best few; the reading above; candidates from shoulders and shores rather
   than rings; features of the close level and of the ground's own detail.
4. One seed to a scene file: `{"world": {"seed": n}}` expands, as `weather` does, into the
   landscape, weather, sun, camera and output it chose; `--dump-scene` writes that, and it is
   what the editor opens.
5. A render farm. The scheduler's model (section 13) with servers as executors:
   - Work is samples of pixels, and sample k of pixel p has its own random stream, so any
     split gives the same picture. A lease is a tile and a range of samples; results are sums
     and sums of squares, merged in sample order so the film doesn't depend on who finished
     first. The coordinator owns the film and `scheduler::plan` (adaptive sampling included).
   - Sharing the scene: a scene is its file, its assets and its built world, each named by
     its content's hash; a server fetches what it lacks. The world is built once and shipped,
     not rebuilt on every node: builds aren't yet the same to the bit between runs
     (desert-noon differs between two runs of one binary), which is worth fixing for its own
     sake but shouldn't be what a farm rests on.
   - Load: leases sized by each server's measured rate, re-issued when one goes quiet.
   - Locality: a server's caches are by region of the view (displacement diced lazily,
     textures, trees' levels of detail), so its leases are neighbouring tiles along a
     space-filling curve, and stay with it: the scheduler's "resources" (step 6) with a
     server's memory as the resident set. GPU nodes take the scenes that flatten.
   - `rays serve` has no authentication and is local by default: a farm needs at least a
     shared token before it listens anywhere else.

### Order

1 first (a world with a state, and progress), as 3, 4 and 5 read it. Then 3 and 4, which make
the one-seed picture. 2 alongside, as it is the terrain's own work. 5 after 1, when there is a
world to ship.

## 15. One renderer: the wavefront, on whichever device there is

The direction (November 2026): one integrator, the wavefront, whose kernels run on the GPU
when there is one and on the CPU when there isn't; code written and tested only on the CPU is
ready for the GPU; and less code to keep. Old scenes go on rendering as they do.

Where we are. Three copies of light transport: `trace` (recursive, f64, `dyn` materials and
shapes, thread-local path state; renders everything, 1,231 lines and all of `material/`), the
CPU wavefront integrator's own stages (`wavefront::integrator`, f64, 878 lines; no media),
and the kernels (`shaders/pathtrace`, f32, 3,700 lines; the GPU runs them, and the tests run
them on the CPU through `radiance`). Section 12's step 5 was to remove the second; this
section is that, taken to its end.

### The shape of it

- One driver of queues (the scheduler's), two backends for a kernel: wgpu, or the same crate
  compiled natively and run over the queue with rayon. The kernels are already both.
- What the kernels have no code for goes through host queues, by area, as the GPU's
  materials do today (`HOST_QUEUE`, `gpu::host`): a material shaded by the scene's own
  `MaterialModel::scatter`; and, to add, a shape intersected by its own code, and a medium
  walked by its own. On the CPU backend a host queue costs nothing extra (the paths are in
  memory); on the GPU it is a round trip, which is what makes porting an area worth doing.
- `trace` then has no loop of its own: what remains of it is what the host queues call. The
  CPU wavefront integrator's stages go first (they duplicate the kernels and nothing else
  calls them); `trace` goes when every demo scene renders through the wavefront at parity.

### Steps, each ending with pictures compared

1. A CPU backend for the kernels: `render_pass` calls `pathtrace::intersect`, `shade` and the
   sky's functions over its queues in place of its own stages, the host queue as now. Gate:
   the flattenable scenes against `trace` by FLIP, and against the GPU sample for sample
   (the same f32 code and random numbers: differences are the device's sin and exp, last
   bits). Then delete the stages. Known cost: f32 on the CPU, which is step 2's to make
   harmless; where a scene shows it first, that scene is step 2's test.
2. The local frame (below).
3. Host queues for shapes and for media on both backends, so no scene is refused: the
   refusals in `FlatScene::build` and `Buffers::build` become classifications. The hard
   part, known: host code reads the path's state from thread-locals that `trace` sets
   (`volume`'s scatterings and density scale, `NEXT_SUN_WEIGHT`, the sample's wavelengths
   and time: 12 `thread_local!`s). Each becomes a field of the path that the host stage
   sets before it calls and reads back after; spectral rendering and motion blur need the
   path to carry wavelengths and a time, which the kernels then honour or hand to the host.
4. Adaptive sampling, the time map and resumable accumulation on the wavefront's passes
   (the GPU's already has the first and last).
5. `trace`'s loop removed; `--wavefront` and `"integrator"` become no-ops kept for old scene
   files. From here an area moves from host to kernel by use, as now.

Done, step 1 (November 2026). `kernels` holds the scene as the kernels read it, apart from
the device; `wavefront::integrator` runs `pathtrace::intersect_surface`, `intersect_media`,
`shade` and `sky_light` over its batches, and its own stages are deleted with what in
`flat` only they used (the f64 traversal, the light choice): 880 lines of second copy for
150 of rounds. Part of step 3 came with it, since the stages had rendered shapes their own
code intersects and that was not to be lost: `PRIM_HOST`, a shape the host intersects between
the kernels' two halves of the intersection and answers shadow rays for (`HostShapes`, a
call from within a kernel: so the CPU's only, and the GPU leaves such scenes to it), its
vertices the host's. Media render on the CPU for the first time outside `trace`.
Against `trace` at 160 x 100, 32 spp against 64 (FLIP): demo 0.024, ocean-1 0.028,
block-terrain 0.015 (a host shape), benard-altocumulus 0.065 (as the GPU: noise, no sun
probes), saturn 0.0025 (the path tracer's own at 32 spp). The tests against the path tracer
(hard cases, host materials, host shapes, the furnace's mean) pass unchanged but for one
bound on a pixel's noise.
- Found: saturn was first 0.031, all of it in the rings. A host vertex's next ray started
  where f64 put it, a hair off the surface; narrowed to f32 at 1.5 million km a point moves
  64 m, so half the rays through the rings started on the wrong side of them. The host's
  rays now start 4e-6 of their distance from the origin further off, on the side they leave
  by. This is the precision problem of step 2 met on the CPU, as hoped, and its kind: not
  where things are seen (directions are fine) but where a ray starts again.
- Given up until the kernels have them: Sobol' points for the kernels' vertices (a pixel of
  the furnace at 64 spp strays 19% where it strayed under 15%), and the light BVH
  (lamp-field's 900 lamps are chosen by power on the CPU too now).
- `trace` is still the default, and what renders a scene the kernels refuse.
Done, of step 4: the CPU's wavefront takes its samples in the scheduler's blocks
(`Kernels::block`, `scheduler::plan`), as the GPU's, so it samples adaptively and resumes; a
block's sums are its passes' to the bit. Testing that found why renders didn't repeat run
to run: the sky's tables are built from the camera's position, read off a camera ray, whose
origin is a random point of the lens. Seeded (`environment::viewpoint`), a scene set up
twice is laid out the same to the bit, and a resumed render is the uninterrupted one.
Then the CPU's two render loops became one: `rendercontext::render`, the path tracer's
driver (regions, passes lowest layer first, adaptive sampling, saved states, progress, the
time map), renders each chunk with the kernels where the scene is laid out for them
(`Kernels::samples`) and a path at a time by the scene's own code where it isn't
(`render_pixel`, `trace`). So step 4 is done on the CPU (a time map under the kernels
shares a batch's time among its paths by their rays), and of step 5, the loop: `trace` is
now a way to render a chunk, not a renderer. demo.json, 320 x 200, 64 spp, four cores: the
recursive tracer 5.8 s, the kernels 2.9 s; two runs of the kernels the same file.

Done, step 2's frame (November 2026). The kernels' frame is about the camera
(`kernels::origin`: the viewpoint to the nearest whole number a float holds; in
`pathtrace::Params::origin`), and the host lays the scene out in it in f64: primitives,
planes, the tree's boxes, lights, media's boxes, camera rays, the air's centres with their
|c|² - r² (which `excess` already took), and the sea's (its planet's centre and excess in
its record, where it had assumed the world's origin). Host vertices and host shapes go to
and from the world's frame at the queue. What is tabulated by where it is in the world adds
the origin back in f32 (the waves' tiles, the foam's noise, the clouds' densities): no
worse than before, and no better; the phase from the host, as planned, is still to do, and
is what the far sea's foam needs.
- The test the frame is for: a scene of primitives, a plane, lights, an emitter, plastic
  and glass renders the same 7,000 km from the world's origin as at it, every pixel within
  a thousandth (`test_a_scene_far_from_the_origin_is_the_scene_at_it`); laid out about the
  world's origin its triangles are on a half-metre grid there.
- What it showed of the host's code, which computes in the world's frame in f64: a torus
  (its quartic) and rough glass (ray offsets that grow with the distance from the world's
  origin) each changed a tenth of that picture's pixels out there. `trace` has the same
  flaws; nothing renders there today. Each goes when its shape or material is a kernel's.
- The sea ray by ray in the frame (camera off the origin): as before, none of 4,000 rays
  disagree. demo, ocean-1, block-terrain, benard-altocumulus, saturn: FLIP unchanged.
- Not done: a far body in a frame of its own (the two-float subtraction): Saturn and the
  Moon are the host's shapes, in f64, and what f32 cost there was where rays start again
  (above). The planet as a sphere primitive still rounds half a metre at its centre's
  distance; `excess`'s form would mend it, as for the sea.

Where that leaves the scenes (surveyed through `--wavefront` on the CPU, the 81, each at one
sample with five minutes to build): 40 render through the kernels (9 reached them before
this section, on the GPU alone), 31 are refused and rendered by `trace` as before, and 10
took longer than the survey allowed. Of the 31, 30 are media the kernels have no code for
(a cloud's density, diffusion, rainbows, halos; 9 of them with crepuscular rays too), and
the other is the stress test (spectral, motion blur).
Not done, and why:
- (Done since: the default. A scene renders with the first that can of a hardware GPU (a
  build with `gpu`), the kernels on the CPU and `trace`, which says why it was needed;
  `scene::Integrator`, `"integrator": "auto"`. `--gpu` takes a software adapter too,
  `--wavefront` keeps to the CPU, `--path-tracer` is `trace`. A saved state is keyed by
  the integrator that rendered it.) What the kernels still lack that a picture shows, now
  that they are what most scenes get: the scene's `sampler` choice, sun and glitter probes
  (sunlit clouds are noisier: benard-altocumulus FLIP 0.065 against 0.037 at 32 spp) and
  the light BVH.
- (Done since: Sobol' points. `pathtrace::decide`: a vertex's decisions, the next direction,
  an area light's point, the sky's direction and the sun's disc, each take a group of four
  Owen-scrambled Sobol' dimensions seeded by pixel, depth and decision (Burley's padding,
  stateless: nothing to carry but the sample's number, in `state.w`), for a path's first six
  vertices. Against a converged reference at 64 spp, 200 x 125, mean FLIP: demo 0.0189 ->
  0.0158 (the path tracer with Sobol' points 0.0157, with independent numbers 0.0189),
  teapot-sky 0.0242 -> 0.0162 (0.0159, 0.0242): the kernels' noise was the path tracer's
  without its sampler, and is now the path tracer's. For about 4% of teapot-sky's time.
  That measurement also found the kernels' checkerboards laid out about the camera.)
- (Done since: cirrus. Hogan and Kew's density moved to `shared::cirrus`, the same bits in
  the renderer at 120,000 points over three genera before the old copy went; the generating
  field's two realisations mixed for the layer's time into one table of 1024 x 1024 floats.
  hogan-kew-cirrus and sunset render through the kernels. Global cirrus (orbit, the
  weather's) has a density of its own, a 3D field sampled on the sphere, and is still the
  path tracer's; so are halos and diffraction, which ask each point's crystal size.)
- (Done since: media beside the host's vertices. A material or shape of the scene's own
  code traces its shadow rays through the scene's media by that code, which keeps a path's
  state in thread-locals; the host now sets it from the path's flags (`volume::resume_path`).
  desert-noon, desert-butte, desert-mesas, desert-overlook and forest-sunlit, Nubis clouds
  over terrain, render through the kernels.)
- (Done since: precipitation, in `shared::rain`, the same bits in the renderer for rain,
  snow melting to rain, and hail. No scene is the kernels' for it alone: each that rains
  also has crepuscular rays, a rainbow, the diffusion approximation or a cumulonimbus.)
- (Done since: crepuscular rays, at the camera's vertex in `shade`: every piece of the
  air's single scattering was in the bounce kernel already, for the haze's transmittance and
  the sun's. crepuscular-rays and snow-showers render through the kernels (crepuscular-rays
  at 16 spp against a 64 spp reference: FLIP 0.0547, the path tracer's own 0.0492). Comparing
  them found `trace` clamping each sample at nothing after taking the shadowed air from it,
  which left shadowed tiles 5% too bright; the clamp is gone. The cost: `occluded` and
  `media_transmittance` are called from a second place, and rust-gpu inlines both, so the
  WGSL grew from 4.7 to 6.4 MB. One call site again would mean the shadow sample waiting
  for the vertex's light loop, which a ray that escapes never reaches.)
- (Done since: mammatus, in `shared::mammatus`, the same bits in the renderer. Each kind of
  cloud is compiled into a kernel wherever it walks media, and there are four such places
  (the collision, the shadow rays of a vertex and of the crepuscular sample, the probe), so
  the WGSL is 7.8 MB with six kinds: the walks want one call site a kernel.)
- (Done since: cumulonimbus, in `shared::cumulonimbus`, the same bits in the renderer at
  300,000 points. The WGSL is 9.5 MB.)
- (Done since: the crepuscular samples' shadow rays moved from `shade` to `intersect`,
  where they are two more turns of the loop that traces the path's own ray: one traversal
  and one walk a kernel again. Measured first: of the 9.5 MB of WGSL the sample's own walk
  through media was 2.1 MB and its any-hit traversal 0.4 MB. Now 7.2 MB; the GPU's picture of
  crepuscular-rays is the CPU kernels', region by region to three places, and its noise is
  as before (FLIP 0.0548 at 16 spp). What a kind of cloud costs is still its code at each
  of the walks: the collision's, the shadow rays', the probe's.)
- (Done since: sun probes. A medium's vertex sends one (`pathtrace::send_probe`) with the
  path: it waits in the path's `hit`, and the next round's `intersect` traces it and the
  shadow ray from the collision it meets as two more turns of its loop (`find_all`, which
  the CPU runs with a finder that knows the host's shapes), so no kernel gained a traversal
  or a walk: 7.5 MB of WGSL. benard-altocumulus at 32 spp against a 256 spp reference: FLIP
  0.0618 without, 0.0581 with, the path tracer 0.0479; the mean unchanged (the kernels are
  0.6% brighter than the path tracer there with or without, which is something else, not
  found). The gain is less than the probes' share of the gap was taken to be. mammatus,
  which looked the same case (0.0957 against 0.0690 at 16 spp), isn't: it has the Oz
  approximation, whose sun no probe finds. Both scenes have a sea, and the kernels send no
  glitter probes: the next suspect.)
- (Done since: glitter probes, which were the cause: without their sea the two scenes'
  noise is the path tracer's on the kernels (benard 0.0463 against 0.0458, mammatus 0.0338
  against 0.0346). With them: mammatus at 16 spp FLIP 0.0957 -> 0.0721 (the path tracer
  0.0690), benard-altocumulus at 32 spp 0.0581 -> 0.0509 (0.0479). mammatus then read 5%
  redder on the kernels than by `trace`. Twelve seeds each didn't settle it (the means are
  a few pixels' fireflies); the mean without each render's three brightest pixels did, to
  half a percent a seed: probes on or off changed the kernels' by 4% and the path tracer's
  by nothing. Counting what each tracer's probes found: sent and reaching the sea alike,
  lit 4.4% of the kernels' and 3.4% of the path tracer's, whose probe took the glint at the
  hit as found, on the surface, where an ordinary vertex is moved off it first: under a low
  sun the shadow ray met the sea it left. `VolumeMaterial::glitter_probe` now offsets it,
  and the two agree to 0.3%. A lesson for these comparisons: when two unbiased estimators
  disagree, the newer one isn't the suspect by default.)
- The shader's size, measured (WGSL, by kernel; a render compiles only the kernels its
  scene needs, the `_media` ones only with media). Against 3dc74bb, before this section's
  clouds and probes: bounce_paths_media 1339K -> 2946K, intersect_paths_media 583K -> 2287K,
  intersect_paths 134K -> 463K, bounce_paths 636K -> 681K. Two changes: a kernel without
  media holds no probe code (`Finder::MEDIA`), and the layers' bounds have one call site
  (`shared::media::planet_ray`): intersect_paths 247K, the media kernels 2814K and 2176K,
  the module 7.8 -> 7.4 MB. What the rest is: each kind of cloud 150K (Nubis, rain) to 500K
  (cumulonimbus) a media kernel; Perlin's noise, inlined at each of some sixty call sites
  in the densities, 1.1 MB of each; Worley's 0.1 MB. Taking the cube's eight corners in a
  loop made each copy larger, not smaller. What would shrink it is fewer call sites: a
  density's noise funnelled through one call in a loop over what it asks for; not done,
  since what it buys isn't known: lavapipe here (Mesa 25.2.8, LLVM 20) compiles the plain
  kernels in 0.4 s and the media kernels in 1.2-1.5 s at 128, 256 and 512 bits alike, before
  and after. The hang on CI (Mesa 26.0.8, LLVM 21, a Xeon Platinum 8573C, lavapipe at its
  native width) was in tests whose scenes have no media, whose kernels hardly grew; it is
  not reproduced here, and its cause is unknown.
- A perf pass (CPU kernels, 160 x 100, 8 spp unless said; stage seconds summed over four
  threads). Where the time is, by kind of scene:
  - Plain geometry and sky (demo, teapot-sky): 0.2 s, shading most of it. Nothing large.
  - The sea (ocean-1): the wave march, 1.4 of 1.8 stage-seconds.
  - Clouds (benard-altocumulus, callgrind inside the batches): the density 82%, Perlin's
    noise half of all of it, Worley's 6%; the shadow rays' walks (`media_transmittance`)
    32% and the collisions the rest; bounds 7%. The cost is the number of densities asked
    for, so tighter bounds (fewer null collisions) or fewer noise lookups a density are what
    would move it. mammatus also spends 18% in the sky stage: the aerial haze before every
    vertex, a 32-step integration each, the path tracer's too.
  - Host-heavy (grass-meadow): 98% in the grass's own intersection, by three callers: the
    intersection stage (40%), its material's shadow rays (33%) and `FlatScene::refine`
    (24%), which repeated the search that had found the hit, the whole grid walk since the
    grass took the trait's default ranged search. Fixed: a ranged search that walks only the
    stretch asked for; 21-24 -> 15.7 s on the kernels, 13.7 -> 13.1 by `trace`, the same
    picture. The kernels are still a fifth slower than `trace` there.
  - Building: forest-dense took 821 s to build for a 2.6 s render, all of it the forests'
    dart throwing (single-threaded, tens of millions of darts, each tested against the
    trees about it by an index and `hypot`). Fixed: the cells hold the trees' positions,
    the dart's own cell first, the distance squared with `hypot` only where they could
    disagree; the same trees (`print_placement_fingerprints`): 85 s.
  - On the GPU: shading was half as slow again from the Sobol' points' table (fixed,
    9bdc7d9); the shader module's creation grew 0.7 -> 2 s with the WGSL (a module per
    kernel would load only what a render compiles); the probes nearly double a cloud
    scene's intersection, a loss at equal time on benard-altocumulus (FLIP 0.0488 at 64 spp
    without, 0.0507 at 32 with, the same time) and a large gain on mammatus (0.0726 at 16
    with, 0.0862 at 32 without).
- Majorant grids for the clouds (the perf pass's next step: the cost is the densities a walk
  asks for, 95-100% of them in clear air). Each cloud's box gets a grid of up to two million
  cells, 8 times wider than high, each the most density found at two lattices (the cells'
  corners and the points between) within two cells, times 1.5, at least a quarter of the
  medium's bound, and 1/64 of it where nothing is in reach. Sampled, not proven, so the
  walks are made correct where it fails: weighted delta tracking (Kutz et al. 2017), signed
  ratio-tracking estimates, and a path that meets an overshoot walks by the layers' proven
  bounds from there on (unbiased: a walk may choose its majorant at each event from what came
  before), so a miss is one weight of at most 8 on one path. What it took to get there, on
  altocumulus-castellanus: one lattice spread a cell missed whole turrets (density 0.15 in a
  cell bounded at 0.003), and weights renewed at each walk multiplied bounce by bounce inside
  them, pixels of thousands. Kept by kind and checked: altocumulus's cells are finer than a
  grid's lattice (its grids found cloud in empty cells at random points: 5-37 in two
  million), so it has none and keeps `Benard::tops`; cirrus's own bounds are close (the grid
  saved a tenth of the densities and took six times the steps: a third slower); a grid that
  misses at a million random points isn't kept. Inside the grid the cell's bound alone is
  used (taking the least with the layer's cost more than it saved). At 160 x 100, CPU
  kernels: cumulonimbus 676 -> 10 densities a camera ray, about 30 -> 17 s at 32 spp;
  mammatus about 30 -> 23 s; stratocumulus 16 -> 12 s; snow-showers' walks a tenth quicker,
  its two grids' build (3 s) more than that at this size. Pictures within noise of
  renders without (RMSE against an independent render without, the same as two without).
- Media through the host in the wavefront's rounds (the rest of step 3), and with them the
  thread-locals. Judged not worth doing as such: a scene with a medium the kernels lack is
  rendered a path at a time by the scene's own code under the same driver now, and the
  pictures would be the same; what changes them, and removes code, is the density moving
  to `shared` (altocumulus was a day's pattern: 400 lines moved, none duplicated). So the
  next cloud kinds go there one by one, and the host's media never get a queue.
- Spectral rendering and motion blur in the kernels (wavelengths and a time on the path).

### SIMD on the CPU's wavefront: measured (November 2026)

The question: now that the CPU runs the kernels over batches, do vector instructions pay?
What was measured, on four cores with AVX-512 available, 320 x 200:
- Where the time is (`--wavefront`'s stage table): demo and teapot-sky are shading and the
  sky, traversal under a third; ocean-1 is the wave march; the cloud scenes are the walks
  through the medium.
- Building for the machine's own CPU (`-C target-cpu=native`): 8 to 10% on the heavy scenes,
  15% on teapot-sky, nothing on demo. The compiler vectorises little of this by itself.
- Perlin's noise in lanes (`kernels::measure::measure_lanes`: 4, 8 and 16 points at once,
  each lane the scalar's operations in order, so the same bits): 1.1x. Its cost is the chain
  of table reads, eleven a point, which lanes leave as they are; only gathers would move
  them, and those are AVX2's, which a baseline build hasn't.
- A profile of a real render (callgrind, collecting inside `Kernels::batch`) said something
  else was wrong: on nubis-clouds 60% of the instructions were the walk asking for local
  bounds, a few percent the densities. Counted on the scene's own camera rays
  (`measure_camera_walks`), the f32 walk asked for 2,784 bounds a ray where f64 asks for
  183: it stalled at the weather map's edges (above, in the commit that fixed it). Fixed:
  8.1 s to 2.0 s, faster than the path tracer's 2.8 s. That was worth four times, on the
  GPU too, against lanes' tenth.
- Tried and dropped: noise's gradient without a branch (three times faster at scattered
  points, nothing in a render, where a ray's neighbouring points share their hashes; kept
  for the 15% it takes off the shader's size) and `floor` at f32 without the library's
  call (nothing).
So: not yet. A micro-benchmark at scattered points misled twice here; profile a render.
What would pay next, by the stage tables: the sea's march (12 us a ray: the choppy map's
three rounds of tile reads a step), the sky's fixed march (a quarter of the simple scenes,
branch-free: the one stage lanes fit as it stands), and a wide BVH when the GPU wants one.

### Profiling the CPU's wavefront: a second round (November 2026)

By callgrind inside `Kernels::batch` on real renders (96 x 60, 2 spp; `batch` is never
inlined, so `--toggle-collect=*Kernels*batch*` collects in it), then timed at 320 x 200,
16 spp on four cores. What was found, and what each was worth:
- The sea: over half its instructions were the choppy map's tile lookups, whose indices
  wrapped by six integer divisions each (eight in the renderer's own `bilinear`). Masks, a
  tile being a power of two across: ocean-1 6.9 -> 5.1 s by the kernels, 8.1 -> 6.5 s by
  the path tracer, the same image.
- A mesh's traversal: f32's `min` and `max` in the box test (a quarter of teapot-sky's
  instructions, allowing for a NaN already ruled out), and the tests' thread-local counters
  at every box and primitive, running in every render since the kernels became the CPU's
  stages (now pathtrace's `stats` feature). About a tenth of demo and teapot-sky.
- Clouds round the planet: `atan2f`, a sixth of nubis-clouds, for an angle of a sixtieth of
  a radian. A series at f32 (`Real::small_angle`): 6.9 -> 5.4 s.
- Not wins, though a profile said so: `floor` at f32 without the library's call (8% of
  altocumulus's instructions; timed, slower in noise and a wash in the sea), and the sky
  table's arcsine and arctangent found once for its two slices (the compiler had). An
  instruction count is not a time: divisions were undercounted, the library's floor
  overcounted. Time every change.
- Found on the way: cloud scenes didn't render the same twice (the sky table's visibility
  rays through the clouds drew unseeded numbers). Seeded.
- A build for x86-64-v3 (AVX2's generation; `RUSTFLAGS="-C target-cpu=x86-64-v3"`) gives the
  same images to the byte on all five scenes, on both CPU paths, and is faster where there
  is arithmetic to vectorise: ocean-1 3.7 -> 2.9 s by the kernels and 4.7 -> 3.4 s by the
  path tracer, teapot-sky and nubis-clouds a tenth, demo and altocumulus nothing. Switched
  on since (`.cargo/config.toml`): a binary needs a processor of 2013 or later (Haswell;
  AMD's Excavator, 2015), and `RUSTFLAGS="-C target-cpu=x86-64"` builds one for any.
What is left, by the profiles: altocumulus is half Perlin's noise, asked for at every
tentative collision in the layer's slab though 85% of the slab is clear air: it wants local
bounds as the Nubis layers have (a map of where a column can hold cloud), which would cut
the evaluations several times over, on the GPU too. The simple scenes have no hot spot
left (traversal 29%, the sky's tables 17%, shading 15%).

Done since: altocumulus's local bounds. The density was asked for at every tentative
collision in the layer's slab, and 2 to 11% of the slab is cloud (the cloudlets are domes
with gaps between, and the slab is as tall as the tallest turret). Now a map of how high
cloud can be over each texel, a quarter of a cell across (`Benard::tops`, in the layer's
record after its Worley texture; `majorant_from` as a Nubis layer's column tops), lets the
walk skip what is above it: 26% of a plain layer's slab, 54 to 80% of a waved, turreted or
sparse one's.
- The density split into a column's part and a height's (`Benard::column`), the same bits
  (a fingerprint of 1.6 million values, before and after).
- The map is sampled, not derived (no bound on a warped, lumpy outline comes cheaply): the
  highest a column's cloud can be (`column_top`: the dome at its noise's most, a turret's
  top) at 25 points a texel, for cloudlets taken no smaller than a quarter reach, each texel
  the highest of its own and its neighbours' and a tenth of a thickness over. Tested, not
  proved: at 9 points a texel and 0.15, a handful of two million points had cloud over a
  texel marked clear (a cloudlet 90 m across between samples 78 m apart); as it is, none in
  ten million across five kinds of layer (`test_the_map_of_tops_bounds_the_cloud`).
- It costs ten million samples for the default layer: 2 s on four cores, at f32 through the
  kernel's functions, built apart from the render's threads (which otherwise wait on it
  and leave it one). Skipped where a texel would be coarser than half a cell
  (cirrocumulus), where it would bound nothing.
- 240 x 150, 8 spp, kernels / path tracer: altocumulus-castellanus 46 -> 20 s / 60 -> 28 s,
  altocumulus-undulatus 12.0 -> 8.2 s / 16.9 -> 11.5 s, benard-altocumulus 8.9 -> 8.2 s /
  13.4 -> 12.2 s; against the path tracer as before (castellanus FLIP 0.036 for 0.0375).
  The GPU's kernels take the same bound from the same record.
- Then tightened: a dome's height varies across the layer, not up it, so a column's top
  takes the dome's own noise in place of its most. A plain layer's slab is 42% above the
  map for 26%, the test still finding no cloud over it; benard-altocumulus and
  altocumulus-undulatus another sixth faster.

And the sea's march: once a step crossed the surface the crossing was placed by twenty
halvings (twenty-four in the renderer's), each asking for the surface, which is the choppy
map inverted and eight tiles read: a fifth of a render of the sea. By false position with
the Illinois rule instead, four askings (six in the renderer's f64), the surface being
nearly straight across a step; and the kernel's march is one loop with one place the
surface is asked for, where it had three (the shader 5% smaller). Against the renderer ray
by ray as before (none of 4,000 disagree; distances to 8e-7 on average). ocean-1, 320 x
200, 16 spp: 4.4 -> 3.8 s by the kernels, 5.3 -> 4.7 s by the path tracer; ocean-boat 1.9
-> 1.1 s and 2.0 -> 1.2 s. What is left of the sea is the march's own steps, a hundred a
ray, each bounded by the steepest slope anywhere: a map of the tiles' highest waves by
area would let a ray skimming over them stride.

### The kernels on the device against the kernels on the CPU, bit for bit (November 2026)

`gpu::tests::measure_device_against_cpu` renders each pixel's first sample both ways and
counts the pixels whose bits differ (lavapipe here; another device will count otherwise).
What it found, on scenes of one ingredient each (96 x 60):
- An area light, a box and a plane under a black sky: 85% of pixels the same bits, the
  rest within 4 steps of a float. Traversal, the materials, light sampling and the random
  numbers are the same on both.
- The same under a plain sky: 20% the same, most of the rest 1e-5 to 1e-3 apart. The sky's
  sampling density took sin θ back through the arccosine of the direction, and a device's
  inverse trigonometry is its own (Mesa's a polynomial good to a part in 10^5). From the
  direction itself (`env_density`): 85 to 92% the same, the rest within 4 steps but for
  half a percent of pixels whose paths part.
- And the CPU added a vertex's two sky answers one after the other where `answer_sky` sums
  them first: now as the GPU's.
What is left, by kind:
1. The device's own functions where a value passes through them: exp, pow and log (the
   air's march, the media's walks), asin and atan2 as coordinates into the sky's tables,
   sin and cos in sampling. demo.json, under a skysphere, is 9% the same bits and 60%
   1e-5 to 1e-3 apart for these. Only our own functions, in `shared`, would close it.
2. Last bits where the device's compiler orders or fuses arithmetic its own way, or its
   sqrt is a step out: the '4 steps' above.
3. Paths that part: a comparison that falls the other side (a texel of the sky's table
   chosen by atan2 and acos, a Fresnel choice, Russian roulette, a traversal's tie) after
   1 or 2. Half a percent of pixels a sample on these scenes, more where a path is long
   (nubis-clouds 2%).
4. The host's sums: the GPU adds a block's samples in f32 on the device, the CPU each in
   f64; and adaptive sampling looks at the film at different sample counts on the two.
5. What the GPU doesn't render at all (host shapes), which is the CPU's either way.

### GPU-ready by construction

What a kernel can't hold is refused where the code is written, not when someone next builds
the shaders:
- `shaders/shared` is `no_std` with no allocator on the CPU too (done): `Box`, `Vec`,
  `String` aren't in scope.
- `shared_rules` (done; `cargo test`, stable): its source may not name `dyn`, the heap's
  types, f64 or f32 outside the floats' own implementations, a float literal (constants are
  `Real::ratio`), an inclusive range or `is_finite`; and every public function must be
  called by the shader or by another function there, since rust-gpu compiles a generic
  function only where something calls it. That last rule found three already
  (`phase::forward_peak` and the truncation's two): right on the CPU, never compiled for the
  GPU; listed as host-only by name.
- The proof stays rust-gpu and naga compiling it, in CI. To add there: the kernels built
  for the CPU with every shared function called at f32 against its f64 at random points (the
  pattern of `test_altocumulus_is_the_renderers_on_the_device`), as one table-driven test
  that a new function joins by a line.
- New light transport, shapes and media are written in `shared` first, and the renderer
  calls them. The rules could be clippy's (`disallowed_types`) but clippy can't see float
  literals or uncalled generics, and a test needs no configuration.
What this can't promise: that a function is small enough once rust-gpu has inlined it
(the WGSL is 4.4 MB), or that a device's compiler is right (lavapipe on Zen 5, section 12).

### f32 everywhere a render computes: the local frame

f64 is for where things are in the world; a render needs where they are from the camera.
f32 holds a direction to 6e-8, a fifteen-thousandth of a pixel's angle at 1,000 pixels across
a 60 degree view: so a point stored relative to the camera is placed to far less than a
pixel at any distance, and what fails today is only what is stored relative to something
else. The plan is to choose the frame on the host, in f64, once, and give the kernels
nothing but local numbers.
- The render's origin is the camera (snapped, so nearby cameras share buffers; a moving
  camera re-bases by a translation of the records, not a rebuild). `FlatScene` subtracts it
  in f64 before narrowing: primitives, boxes, lights, media.
- Things defined about a far centre keep that centre in a form that cancels exactly: the
  planet's `excess` (|p - c|² - r² from p·p + 2 r y, already how the air, the sea and
  `above_sphere` work), generalised to a record's centre given as the offset from the origin
  plus the precomputed constant; a moon or giant thousands of kilometres off is its own
  frame, the ray taken into it by one subtraction done in two floats (a double-single
  difference, 48 bits: the one place more than f32 is needed, and it is three operations).
- Fields evaluated at world positions (noise, tiles, weather maps, the foam) take the
  origin's phase from the host: for a lattice of period P (Perlin's 256, a tile's size), the
  origin is sent as its cell modulo P and its fraction, worked out in f64, and the kernel
  adds the local offset to the fraction. The far sea's foam and the smallest wave tile
  (blocky today beyond tens of kilometres) are this.
- Ray offsets scale with the hit's distance from the origin (`offset_for` does) and no
  longer with its world coordinates.
- Time and wavelength are already small numbers.
Then the CPU backend and the GPU compute the same thing, and `trace`'s f64 is a reference
for tests, not a second renderer. Assumed, to check on the scenes that stress it (orbit,
moon, landscape-orbit, the far sea): that nothing needs more than the two-float subtraction.
Known not to be covered: building the world (tectonics, the landscape's simulation, the
weather) stays f64 on the host; only what a path touches is narrowed.

### What it removes

`wavefront::integrator`'s stages (step 1); the ports in `pathtrace` that duplicate
`ocean.rs` and `skysphere.rs` once those move to `shared` (the sea's shape and water, the
air: some 900 lines of second copies); `trace`'s loop and the `Camera`/`RenderContext`
paths that only it uses (step 5). What stays, on purpose: `MaterialModel`, `Geometry` and
`Medium` as the host queues' interface, for everything not yet in a kernel.

### Open decisions

- Whether the CPU backend may be f32 before the local frame is in (step 1 before 2, as
  written: it shows the precision problems on the CPU, where they can be debugged), or the
  frame comes first.
- Whether `trace` is kept, frozen, as the tests' reference after step 5, or the references
  become stored images.


## 16. A render report: what was computed where, kept with the render

The motive (November 2026): finding why the GPU's ray queries lost to its BVH on
`pebble-beach` took a day of measurements made by hand, because what a render did is printed
and then lost. The stage table, the GPU's set-up laps, the integrator's reasons and the peak
memory go to the terminal; `scripts/render-all-stats.py` scrapes them back out of logs; memory
over time, paging, and which materials and shapes sent work to the host aren't recorded at
all. The answer, in the end, was memory: 1.3 GB held for the whole render and a 2.4 GB
transient while the acceleration structures were built, on an 8 GB machine, so the time went
to swap, not to tracing. A report written by every render would have shown it at once.

### Decisions (taken)

- Contents: all four kinds below (phases and memory; memory over time; where the work ran;
  decisions and context).
- Kept in the render's saved state (`<output>.accum`), not beside it: a render's report
  travels with its samples, and a resumed render adds its run to the report of the runs
  before, so the state says how every sample in it was made.
- Built on the BVH branch, so the acceleration structures are reported from the start.

### What we know

- The state is `RAYSACC3`: a 32-byte header (magic, key, width, height), then 56 bytes a
  pixel; `load_state` refuses any other length (`rendercontext.rs`). A report must come after
  the pixels, under a new magic, `RAYSACC4`.
- Collected now, but printed and dropped: `scheduler::Stats` (stages: batches, items,
  seconds; live paths by round; device seconds), `GpuRenderer::setup` (set-up laps),
  `gpu::Timers` (kernels by the device's clock), the integrator chosen and the reasons the
  others refused (`main.rs`), `peak_memory` (`getrusage`, after the build), each object's
  build time ("Built pebbles in 1.78 s"), and the world builder's progress events
  (`world::report`, `world::set_reporter`).
- The CLI alone may read process and system memory: the library must build for wasm32 with
  no C dependencies (`CLAUDE.md`). So the report's types and recording are the library's; the
  probes that read the operating system are `main.rs`'s, passed in.
- What a footprint is on macOS: `phys_footprint` counts the GPU's allocations
  (`IOAccelerator (graphics)`), as `footprint` showed (1.89 GB of 4.82 GB on
  `pebble-beach`), so one number covers both devices on unified memory.
- Run-to-run timing drifts by up to 14% on this M2 (thermal), and paging depends on what
  else is running; the report must carry the machine's state, or its numbers can't be compared.

### Assumptions (to check before relying on them)

- That `proc_pid_rusage` (`ri_phys_footprint`) is cheap enough to sample every 250 ms from a
  thread without disturbing the render: `footprint` itself took about half a second a call.
- That counting per material and per shape on the host costs nothing measurable: a counter
  in thread-local arrays, merged like `scheduler::Stats`. To be measured on `forest-dense`,
  whose host stage is the largest.
- That wgpu tells us the acceleration structures' sizes. It doesn't expose them directly
  (`Blas` has no size; `compact_blas` discards the compacted size internally); the backend's
  `size_info` may need a patch to the vendored wgpu, or the sizes estimated from footprints
  before and after the build.
- That a report of a few kilobytes a run is small beside the pixels (56 bytes each: 32 MB for
  a 960x600 render), so keeping every run's is fine.

### What it records

A run (one invocation that added samples), as JSON, appended to the state's list of runs:

1. Decisions and context: the renderer's commit and whether its sources were dirty
   (`build.rs` can embed them); the machine (CPU, cores, RAM, GPU adapter, ray queries or
   BVH, lanes); free memory and swap used at the start; the arguments and the samples
   before and after; the integrator chosen and each refusal's reason.
2. Phases: each part of set-up (each object's build, the BVH, flattening, the scene's
   buffers, the device, the shader, the kernels, the acceleration structures) and of the
   render, with wall and CPU seconds and the footprint before and after; the GPU's buffers by
   name and size, and the acceleration structures' sizes (see assumptions).
3. Memory over time: a sample every 250 ms of the footprint, the process's page faults, and
   the machine's free memory, swap-ins and swap-outs, with the phase it fell in. Kept as a
   series bounded in length (the full series for a short render, decimated for a long one).
4. Where the work ran: the stage table, now per device, and below it per material and per
   shape: vertices shaded and rays intersected by the kernels and by the host, with the
   host's seconds; per medium, collisions and walks. Names as the scene file gives them
   (`objects[3] (Stand)`, the material's name), so a report reads against the scene.

### Steps

Status (November 2026): steps 1 to 5 done, but for `render-all-stats.py`, which is on its
own branch (`render-all-stats`) and reads the report once the branches meet. Not yet: the
world builder's own stages, media's collisions and walks, the path tracer's materials, and
the acceleration structures' sizes beyond what the footprint shows.

1. The report's types and the state's new section (`RAYSACC4`; a `RAYSACC3` state loads,
   with no runs). Test: a state saved and loaded keeps its runs, and a resumed render appends
   one; an old state still resumes.
2. Context, decisions and phases, from what is collected already (`Stats`, `setup`, the
   integrator's reasons, each object's build). Printing reads from the report, so the
   terminal and the state agree.
3. The memory sampler (`main.rs`: macOS through `proc_pid_rusage` and `host_statistics64`,
   Linux through `/proc`), and the GPU's buffer sizes.
4. Per material and per shape counts on the host, and the cost measured.
5. `rays --report <output>` prints a state's runs; `scripts/render-all-stats.py` reads the
   report instead of the logs.

### Open questions

- Whether a report should also be written when a render isn't saved (a preview in the
  browser builder has no state file): the library could hand the report to the page instead.
- How much of a world build (`world::Progress`, already keyed and timed in its manifest) to
  copy into a render's report, or only reference by key.
- Whether to keep a per-pixel time map in the state too (`--time-map` computes one per run,
  and it is 8 bytes a pixel).


## 17. What the reports show: where the time and memory go (November 2026)

From the reports (section 16) of thirteen scenes rendered fresh on an 8 GB Apple M2 at 2 to 16
samples (`rays report`), cross-checked against the full-quality runs in
`demo/benchmarks/render-all.csv` (the `render-all-stats` branch), since few samples weigh set-up
heavily. Ranked by what fixing each would recover. Each item separates what was measured from
what is supposed.

### 1. Landscapes: rendered right only on the CPU's side

Measured, and a correction. On 22 November (render-all run B) `terrain-alpine` and `landscape`
rendered on the GPU in 8 s and 7 s at 64 samples, with no host stage; but as water. The
kernels took a host material for their water if it was water at the scene's origin
(`host_kernels`: `material_at(Vector3::zeros()).water()`), and a landscape's medium is water
where its origin is in a river or a lake, ground elsewhere: run B's `terrain-alpine` is a
dark, glinting sea between its mountains (`target/render-all/terrain-alpine-before-master.png`,
main checkout). Fixed: only a medium that is one material throughout (`Medium::uniform`,
`Solid`) can be the kernels' water. So those times were of the wrong picture, and the cost of
landscapes now is their real cost:

- `terrain-alpine`'s ground is a `Group`, the clipmap's mesh and the displaced patches about the
  camera (`terrain::object`, its own detail within 2 km of the ground); the kernels can't
  intersect it, so it renders with the wavefront on the CPU (13.4 s at 8 samples), its ground
  intersected (3.3 us a ray) and shaded (20 us a vertex) by the host. `alpine-layers`,
  `terrain-coast`, `terrain-volcanic` and `moonlit-alpine` likewise.
- `landscape` (no displacement: its camera is high) stays on the GPU, but 89% of its stages'
  time is the host shading the ground (`LandscapeMedium`: snow, ice and the library's natural
  materials on bare ground, `scenery::Bare`, at 15 us a vertex) while the device waits.

Supposed: the clipmap's mesh is triangles the kernels could take if a `Group` gave up its
flat parts (`Geometry::flatten` is all or nothing), leaving the displaced patches to the host
on the CPU; on the GPU those patches would have to become triangles too (diced for the
camera, as they are lazily now), since a kernel can't stop for the host mid shadow-ray. The
ground's shading would need a kernel of its own: the ground cover's choice of snow, ice or
bare ground is data, the library's materials are graphs.

### 2. The atmosphere on the CPU

Measured. Where landscapes render on the CPU, the sky stage costs 6.1 to 6.4 us a query (on the
GPU, 0.01 to 0.04), 36% of `terrain-alpine`'s stages. A profile of its render: `exp` and
`expf` 17,600 samples, `pathtrace::sky_light` 5,000, `skysphere` 5,000, `multiple_at` and
`span_sample` 2,200: about 40% of the busy time.

Supposed: transmittance tabulated rather than integrated per query would remove most of the
`exp`s. Worth it while item 1 keeps these scenes on the CPU.

### 3. Forests: the leaf cards

Measured. A forest's `Stand` costs 4.7 to 9.0 us a ray to intersect and 6 to 9 us a vertex to
shade (`forest-dense`: 111 s of intersection and 92 s of shading of 232 s of stages). A profile
(November): about 60% of that in `shapes::lod`'s cards (`CardSet::intersects_range` 26%,
`leaving_own` 12%, `occludes` 9%, `Card::crossing` 6%, `Clusters::choose` 6%), not the BVH. Each
render builds its forests afresh: 60 s of `forest-dense`'s, which no forest scene's `"cache"`
saves.

Supposed: `leaving_own` can skip, by bounds, the trees a ray doesn't start in; `Card::crossing`
converts each card to f64 on every test; `Clusters::choose` decodes each normal twice.

### 4. Media on the GPU: a long tail of rounds

Measured. `altocumulus-castellanus`: 65 rounds a pass, under 6% of the paths alive after the
tenth; intersection (the walks through cloud) 4.3 us a path-round, two thirds of the device's
time. `crepuscular-rays`: likewise, 1.1 us.

Supposed: what the rounds cost apart from their paths (dispatches, idle lanes) matters across
the tail; the report doesn't give each round's time yet.

### 5. Memory: the scene held more than once

Measured (`pebble-beach`, 7 million triangles): flattening adds 2.0 GB in 6.5 s; the GPU's
set-up 1.6 GB (its primitives buffer 0.9 GB); the acceleration structures 2.1 GB more while
built, 0.75 GB of it given back once compacted; a peak of 8.9 GB with 3.2 GB free at the start.
`forest-dense`'s build adds 2.9 GB. A run that swapped heavily (`forest-dense`, 483,476 pages)
took 286 s to exit against 113 s of run; with memory free, exiting takes about 1 s.

Supposed: the flat scene could be dropped, or share its geometry with the buffers, once
uploaded; the slow exit is the scene's teardown paging back what was swapped, which exiting
without dropping it would avoid.

### 6. Set-up outweighs rendering in short renders

Measured, at full quality: building is 31% of `forest-dense`, 43 to 52% of `landscape`,
`terrain-alpine` and `alpine-closeup`, 42% of `demo` (of 1.5 s, 0.4 s the skysphere's tables and
0.35 s the shader). A landscape's patches, built cold, took 408 s (`alpine-meadow`), against
seconds from the world's cache.

### What the reports don't show yet

- Each round's time on the device (for item 4).
- Time in each medium, and the path tracer's work by object: `cumulus`, `altostratus` and
  `alpine-closeup` render with the path tracer and have no breakdown.

### Next

Item 1, reframed: what the landscape scenes cost is their own (the host's intersection and
shading), not a regression; the first step is a `Group` giving its mesh to the kernels on the
CPU, measured on `terrain-alpine`.


## 18. The ground's shading in the kernels (November 2026)

Why: with a landscape's displaced patches flattened (section 17, item 1), `terrain-alpine` renders
on the GPU, and the host shading its ground is 5.3 s of its 6.3 s (8 samples); `landscape` and
`pebble-beach` likewise wait on the host. A host vertex costs 15 to 20 us on the CPU.

### What the ground's shading is (known, from `terrain::scenery`)

- `Ground::cover(p, normal)`: the simulation's class there (looked up half a cell off at random,
  so classes blend over samples), the climate's biome with its edges wandering (noise in
  temperature and rain), forest clearings, till, alluvium, playas (their crust and cracks), sand,
  beaches, bare rock on steep slopes coloured and textured by its lithology (`stone`: bands,
  streaks, joints, rust), scree, snow by the snowline and the slope, and on glaciers snow, white
  and blue ice, debris and crevasses: some 30 calls of 2 to 4 octave Perlin `fbm`, the layers'
  fields (`class_at`, `rock`, `playa`, `sand`), the climate's `local`.
- `Land::scatter`: one of snow (two ages, `material::snow`, Kokhanovsky and Breon's reflectance),
  glacier ice (white or blue, a Fresnel surface over diffused light) or bare ground, chosen by
  their shares; bare ground either the cover's colour (Lambertian) or one of 13 library
  materials by kind (`Bare`: scree, dune sand, river gravel, and a rock per lithology), which are
  procedural graphs (`patterns`, `graph`), many with bump.
- `LandscapeMedium`: rivers and lakes are `PhysicalOcean` water, terminal lakes brine.
- Each host vertex also traces its own shadow rays through the scene's own geometry (meshes and
  displaced patches on the CPU), and evaluates aerial perspective.

Profile (terrain-alpine on the CPU, after the sky's table fix): of the host's work, noise
(`perlin`) and the fields (`scenery::sample`) about a quarter, shadow rays through the meshes and
patches about a third, the rest the atmosphere and the BSDFs.

### Options

A. Port it all to `shaders/shared` and the kernels: the cover, the fields (as tables uploaded per
   layer), the climate, snow and ice BSDFs, and the graph evaluator for the library materials.
   Exact (but f32), and the only option that also serves a moving camera; weeks of work, and the
   graph evaluator is open-ended (every node a kernel must hold).

B. Shade at the vertices (REYES, Cook, Carpenter and Catmull 1987): the patches are diced about a
   pixel apart for the camera (`displaced`), and the clipmap's mesh is spaced by distance, so a
   vertex's cover is nearly a pixel's. At flattening, evaluate the cover and the library
   material's parameters at each vertex (albedo, roughness, the shares of snow and ice, the
   surface kind), store them per vertex, and let a kernel material interpolate them across the
   triangle and shade: Lambertian or rough (GGX) bare ground, snow and ice by kernel BSDFs.
   The host then has no part in the landscape: its shadow rays go to the hardware too.

C. Keep the cover on the host but only its colour: a texture of the cover per triangle baked at
   flattening, the BSDFs ported. Between A and B; no simpler than B in practice.

### Assumptions (unverified)

- That vertex spacing is near enough a pixel for the cover's detail: true of the patches by
  construction; the clipmap's rings are coarser further out (`scenery::Clipmap`), where pixels are
  wide too. To measure: the image against the host's shading by FLIP, near and far.
- That the cover's random jitter (classes blending over samples) can be replaced by averaging
  several jittered evaluations per vertex, or by the interpolation itself.
- That snow's angular behaviour (forward scattering, glints) can be had from a kernel BSDF of a
  few parameters; Kokhanovsky's model is closed-form, so likely.
- That bump in the library materials matters little at a pixel's scale from a vertex's normal
  (the dicing's normals already carry the displacement); fine bump would be lost.
- Memory: a few floats per vertex, on millions of vertices: tens of MB.

### Open questions

- Option B changes the pictures (bump, the jitter, interpolation between vertices): within what
  FLIP of the host's shading is acceptable?
- Whether to start with bare ground and the cover's colour (most pixels in most scenes) and leave
  snow, ice and the library materials on the host for now, as `FlatMaterial` can mix kernel and
  host materials by point?

### Decision and steps (option B, chosen)

The riskiest assumption is that shading at vertices reproduces the picture; so it is tested
first, on the CPU, before anything is ported:

1. `MaterialModel::bake(context)`: a material's parameters at a point, as a plastic's (albedo,
   refractive index, roughness; Lambertian as no coat), for `lambertian`, `plastic` and
   `surface_layers` (the library's ground presets use only these). `Ground::bake(p, normal)`:
   the cover averaged over several jittered evaluations (it picks the class and the kind of bare
   ground at random): the shares of snow, ice and water, the snow's age, the ice's blueness, and
   the bare ground's baked parameters.
2. Flattening keeps, for the triangles of an object whose medium bakes, its three vertices'
   values (a side table by primitive).
3. On the CPU, the host shades such a triangle from its vertices' values, interpolated, with the
   existing BSDFs: the picture against today's by FLIP, near and far, is the test of the
   assumption.
4. Then the kernels: a ground material reading the same values (`tables`), plastic as now, snow
   and ice ported to `shaders/shared`, water as `MAT_WATER`; the landscape leaves the host.


## 19. Blended renders: the GPU's stages and the CPU's together (November 2026)

The question: the GPU runs the stages it can, and the CPU the rest, rather than a scene the GPU
refuses rendering wholly on the CPU. Host materials do this already (`GpuRenderer::serve_host`);
what makes the GPU refuse a scene is a shape only its own code intersects (a kernel can't stop
mid shadow ray for the host) or a medium the kernels have no code for (then the path tracer).

### Measured: what a blend could gain

Its bound: the stages' time over the CPU-only part (the host's shading, its intersection of its
shapes, its shadow rays past them), taking the kernels' share as free on the GPU and perfectly
overlapped. From the reports (section 16) of renders on the CPU's wavefront:

| scene | stages, s | CPU-only | bound | what the CPU does |
|---|---|---|---|---|
| desert-noon | 27.3 | 34% | 2.9x | Terrain 8 s, Stand 1 s; the rest the kernels, mostly media |
| forest-sunlit | 55.0 | 80% | 1.25x | Stands 42 s |
| terrain-alpine (undiced) | 107.2 | 61% | 1.6x | Group 66 s (diced now: on the GPU, section 17) |
| alpine-meadow | 192.8 | 88% | 1.1x | Group 164 s |
| forest-aerial | 135.8 | 93% | 1.1x | Stand 108 s |
| forest-dense | 232.0 | 95% | 1.1x | Stand 203 s |
| displaced-terrain | 790.7 | 100% | 1.0x | DisplacedTerrain's intersection 752 s |
| overhangs | 926.8 | 100% | 1.0x | DisplacedTerrain's intersection 869 s |

And where media send a scene to the path tracer, a profile of the render: `cumulus` 95% the
cloud's density (`cauliflower` and Perlin noise), `altostratus` about 70% (`overcast`, Perlin and
Worley noise). A blend leaves the density, which is the walk's work, on the CPU: little gain.

So: a blend pays where the kernels' share is large, which is media they have code for beside
shapes they haven't (the desert scenes: `desert-butte`, 9,585 s in render-all, the slowest,
`desert-overlook`, `desert-mesas`, `desert-noon`). Elsewhere the CPU's own work is the render:
what pays there is porting it (the forests' `Stand`, the clouds' densities) or making it cheaper
(a displaced terrain's lazy dicing, 752 s of displaced-terrain's 791).

(Run B's reason for the desert scenes, "participating media beside objects whose materials the
renderer's own code shades", is gone: they render on the CPU's wavefront now, refused by the GPU
only for their shapes.)

### What a blend needs (not started)

1. The host's shapes as a stage between the GPU's rounds: a kernel marks the paths whose ray
   crosses a host shape's bounds; the host intersects those and writes back a nearer hit. On
   Apple's shared memory the buffers needn't be copied; the cost is the synchronisation.
2. Shadow rays out of the shading kernel, into a queue: traced by the GPU through its own, and by
   the host through its shapes for those crossing their bounds.
3. Overlap: the host works on one block of passes while the device runs the next (the lanes,
   double-buffered), so neither waits.

### Next

Measure `desert-butte` the same way (its memory makes it slow here: run it alone), then decide.
Independently: why a displaced terrain's intersection costs what it does (751 thread-seconds for
displaced-terrain at 1 sample).


## 20. Done since sections 17 to 19, and what is left (November 2026)

Measured on the 8 GB M2, each against the build before it:

- Displaced terrains keep their diced tiles in half the memory (f32 positions in the terrain's
  own frame, octahedral normals: 16 bytes a vertex rather than 36), and no longer allocate for
  each cell a ray meets (a third of the render was the allocator). displaced-terrain at 4
  samples: 145.8 s to 105.5 s, the same image; at 1 sample a peak of 5.54 GB to 2.74.
- Heightmap terrains walk only the stretch of the ray asked about (their range searches and
  shadow rays walked the whole grid): desert-noon 3.47 s to 3.08.
- Together, desert-butte at 1 sample: 519.6 s to 176.3 s, a peak of 13.45 GB to 6.96, its
  heightmap terrains 70 and 27 us a ray to 10.2 and 2.9 (mostly the swapping gone). The terrain
  pyramid of maximum heights (Tevs, Ihrke and Seidel 2008) is no longer worth it: the heightmaps
  are 56 of its 1,300 thread-seconds.
- The ground shaded at its vertices, on the CPU and in the kernels (section 18, steps 1 to 4):
  the same picture where triangles are within 2 pixels; but the patches are diced 4 to 16
  pixels apart, so only 5% of terrain-alpine's ground hits are. To 8 pixels: mean FLIP 0.0067,
  render 10.7 s to 6.9; to 16: 0.0153, 3.4 s.

Left, by what they would recover:

1. desert-butte's displaced terrain: 1,103 of its 1,300 thread-seconds at 1 sample, most of it
   dicing (about 600 thread-seconds once, at the 4-sample split of displaced-terrain); at 96
   samples its traversal, some 88 us a ray, would dominate. Where that goes is the next profile.
2. The ground's pixel limit (BAKE_PIXELS), or sharper edges: the cover's edge-defining parts
   (snowline and slope thresholds, their noise in `shared`) evaluated per hit in the kernel, the
   slow parts baked.
3. Blending (section 19) only for kernel media beside host shapes (desert-noon: 2.9x bound).

### Measured since (option B, larger triangles)

- Baking triangles up to 8 or 16 pixels: terrain-alpine at 16 samples on the GPU renders in
  6.9 or 3.4 s against 10.7 at 2 pixels, at a mean FLIP of 0.0067 or 0.0153 against shading every
  hit.
- Lattices of their own for triangles a cover's edge crosses (snow, ice, water, rock against
  soil): 3.26 million points, 28 s to bake, and the same 0.0151. So the blur isn't at the
  cover's edges but in its colour's fine detail: the grain (noise 7 m across), the rocks'
  textures and the library materials' patterns, finer than the vertices. Judging edges by colour
  too made a lattice of nearly every triangle: 46 million points, 18 GB. Reverted.
- Next measurement: how much of the 0.015 is the cover's grain, which a kernel could apply at
  each hit from `shared::noise` over the baked colour, and how much the library materials'
  patterns, which would need the graph evaluator in the kernels.
- Where the rest comes from (terrain-alpine, 16 samples, mean FLIP against shading every hit;
  baking up to 16 pixels): 0.0153 with everything; 0.0152 without the cover's grain; 0.0101
  without the library materials; 0.0096 without both, and without snow too. A change of seed is
  0.0080. With neither, by the baking limit: 0.0005 at 2 pixels, 0.0013 at 4, 0.0052 at 8. So it
  is the cover's own colour, finer than the vertices, not a fault in the kernels' shading.
- The whole scene by the limit: 0.0008 at 2 pixels, 0.0022 at 4, 0.0047 at 6; the host's
  vertices 4.20, 3.78 and 3.02 million of 4.40, the renders 10.7, 10.8 and 12.2 s (the timings
  noisy under memory pressure). Below 8 pixels too few triangles leave the host to show; at 8 to
  16 the error is a bias, which more samples don't remove. The limit stays at 2 pixels.
- Baked only where camera rays meet it (`flat::plan_bake`, `bake_seen`: 2 x 2 rays a pixel
  through the scene's tree once it is built, the triangles they meet and those sharing a corner;
  `RAYS_BAKE_ALL=1` for all in view): a full-scale landscape from 250 m (aerial, 480 x 270, 8
  samples) baked 0.95 of the 3.27 million vertices in its view, most of the rest hidden behind
  ridges or under nearer patches: flattening 110 s against 245 (the baking 62 against 197), a
  peak of 8.47 GB against 8.91, the render 8.1 s against 5.3, its paths' later vertices shaded at
  their hits (151 thousand host vertices against 60). Shading every hit (`RAYS_SHADE_AT_HITS=1`):
  flattening 42 s, the render 27.5 s.
- But there, baked ground is far from the same picture: against shading every hit, a block RMS
  of 11.9 levels and 6.1 brighter (baking where seen, 11.4 and 5.7, a little nearer, since its
  paths' later vertices are shaded at their hits). Not baking itself: the host shading the same
  covers (`LandscapeMedium::scatter_covered`) was 2.8 from shading every hit. The kernels'
  `ground_material` lacked what the host drew on bare rock at shading time: its weathering and
  lichen (darker by a fifth over most rock), its facets (`rough_rock`) and Oren and Nayar's
  roughness. Now the weathering, lichen and facets are baked into each vertex's cover
  (`Ground::bake`: a factor on the albedo, and the facets' tilt added to the material's), and the
  kernels' diffuse lobe takes a roughness (`pathtrace::Lobe::sigma`, the ground's
  `GROUND_DIFFUSE_SIGMA`; `test_the_kernels_oren_nayar_is_the_renderers`): baked 2.7 from every
  hit and 1.1 darker (where seen, 2.6 and 1.0), the rest what interpolating vertices 2 pixels
  apart smooths of the rock's texture.
- Baking where seen left the paths' later vertices on the ground no camera ray met to the host:
  the render half as long again. Now every other triangle of the ground is baked coarsely, for
  paths after a diffuse or glossy bounce only (`flat::COVER_COARSE` on its first corner; a sharp
  path, from the camera or through glass or water, shades it at its hit, `pathtrace::shade`,
  `FlatScene::covered_at`): one cover a cell of a grid `COARSE_CELL` (4) triangles' longest edges
  wide, from one evaluation of the cover (`Medium::bake_coarse_at`, `COARSE_BAKE_SAMPLES`). On the
  aerial landscape (same run, 480 x 270, 8 samples): 156 thousand coarse covers in 1.7 s (a cover
  a vertex was 4.1 million in 24 s, for the same render); host vertices 257 thousand to 24, the
  render 8.1 s to 3.5, flattening 70.6 s to 73.5, the peak 8.44 GB to 8.53; the picture the same
  (block RMS 0.20 between them; 2.66 from shading every hit). `RAYS_COARSE_BAKE=0` for none.
- So the ground leaves the host only with its colour evaluated at each hit: the cover's classes
  and the library materials' patterns in the kernels (the graph evaluator in `shared`).
- Where the memory goes (aerial landscape, 9.85 million primitives; sizes from the
  structures): the flat scene's f64 `Prim`s 1.58 GB, its tree 0.66, materials, faces, emitters
  and covers 0.58; the kernels' packed primitives 1.27, their records unpacked 1.10 (for the
  GPU's set-up; built by `collect` then grown, so reserved twice over, though the unwritten half
  was never resident) and their nodes 0.75. On the CPU the records and the flat tree are dropped
  once the buffers are built (`Layout::new`, `BinaryBvh::release` in `main.rs`), and the records
  are sized before they are filled: the render's footprint 8.22 GB to 6.42, the picture the
  same bit for bit. The peak (8.47 GB, while the buffers are built: the flat scene, the records
  and the packed copy at once) was unchanged, so the primitives are now packed as they are made
  (`pathtrace::pack_prim`, the sea's and bump maps' later changes made in the packed buffer) and
  the records are unpacked from them only for the GPU's set-up (`Buffers::records`,
  `pathtrace::unpack_prims`, exact: packing them again gives the buffer bit for bit): the
  buffers' phase 7.82 GB to 6.77, the peak 8.47 to 7.83, the picture the same. Resident
  memory sampled twice a second then showed the peak to be two spikes: the flat tree's build,
  whose reordering of the primitives (184 bytes each, with their materials, faces and covers)
  collected them into a copy (`bvh::permuted`), 5.2 GB to 7.6 for a second; and the kernels'
  buffers, converting a copy of the flat tree. Items over 256 MB in all are now permuted in
  place, cycle by cycle (`permuted_in_place`; the tree's phase 4.1 s to 6.0, sequential and
  reading at random), the bounds and centroids freed first, and the kernels' nodes read from
  the tree node by node (`gpu_nodes_by`, `BinaryBvh::node`): the peak 7.83 GB to 6.78-6.90, the
  picture the same. The report's peak is the kernel's high-water mark (`VmHWM`), which caught
  what sampling every half second missed: following it every 50 ms put the rest at the end of
  flattening, where the primitives were unzipped from their tuples into a new `Vec` beside
  them; now they are collected in the tuples' own allocation (std's in-place collect) and it
  is shrunk. And glibc kept the dicing's freed memory, 0.6 GB, until `malloc_trim`, which the
  command line now calls after flattening and after the buffers (`release_free_memory`). The
  peak 6.88 GB to 6.37, the render's footprint 6.40 to 6.03; the peak is now the landscape's
  dicing and the buffers, about even. In all, 8.54 GB to 6.37.
- The f64 `Prim`s were the largest copy left (1.58 GB), read during the render only for the
  host's refinement of hits, covers and lights' densities. On the CPU they are now given up
  once the buffers are built (`FlatScene::share_prims`): the host reads triangles from the
  kernels' packed buffer, shared by an `Arc` (`Buffers::prims`), in single precision about the
  camera, as the kernels found them (`SharedPrims::prim`); the other primitives (spheres, bumped
  triangles, instances, analytic shapes, whose exact data isn't all there) are kept as they
  were, 986 of the landscape's 9.85 million. `FlatScene::prim` and `prim_count` read whichever
  is held. The render's footprint 6.03 GB to 4.43, the peak unchanged (it is before);
  `test_shared_primitives_render_the_same_picture` (a host-shaded terrain and box 3 km from
  the world's origin under an area light: 2e-4 of 23 thousand apart), and at 1 sample a pixel
  the landscape's picture differs in 8 of 130 thousand pixels; with every ground hit the
  host's (`RAYS_SHADE_AT_HITS=1`, 4 samples) a mean FLIP of 0.0005 (RMSE 0.00013) from the f64
  primitives'.

## 21. Host vertices' shadow rays traced on the device

Known (profiles of the GPU's host queue, 10 s samples): shadow rays are 32% of the host's
shading on pebble-beach, 17% on terrain-alpine, 22% on landscape. All the scene's shadow tests
go through `s.objects.transmittance`; the sun's and the sky's from `functions::direct_lighting`,
`sun_light_mis` and `sky_light_mis`, each multiplied into the vertex's `emit`, which the host
adds to the path's light times its throughput (`integrator::host_bounce`). The kernels already
trace two shadow rays after a path's own in the next round (`find_all`'s jobs 1 and 2, for
crepuscular rays, only for camera rays), on the model of light added unshadowed and taken back
if blocked (`shadowed`).

Design:
1. While a GPU host vertex is shaded, the sun's and sky's shadow rays (to infinity: not a moon's,
   whose rays stop short of it) are recorded, two at most, instead of traced: each returns its
   light unshadowed and keeps it (`functions::defer`). More, or other lights' rays, are traced.
2. Only for a material that declares its `emit` is the lighting functions' sum, unscaled
   (`MaterialModel::direct_emit`: Lambertian, plastic, dry rock, snow and ice's BSDFs; mix, bump
   and surface layers when all their materials are; the landscape's `Land`). Others scale or
   build their emit (noise, layered, leaf, subsurface); for them deferral would be wrong, so
   they trace as now.
3. The host multiplies each kept light by the throughput, packs it (RGB9E5) and adds to the
   path's light the packed value, so that what the kernel takes back cancels exactly; and puts
   the two rays in `hit` (a direction, octahedral, or the sun's exactly, and the light) under
   `PATH_DEFERRED`. A path that ends at the vertex traces its kept rays on the host.
4. `find_all` reads them in place of crepuscular samples (which a host path never has: it isn't
   a camera ray) and traces them as jobs 1 and 2, from the path's next origin.

Assumed, to measure: the device's extra traversal costs less than the host's; the picture
changes only by the packing (0.1% of a ray's brightest channel) and the kernels' f32.

Measured (instructions retired, the difference between 24 and 8 samples, so the render alone;
wall times too disturbed by other load on the machine): pebble-beach 283.5 G with the rays
deferred against 401.6 G without, 29% fewer; terrain-alpine 288.1 G against 338.4 G, 15% fewer
(11.6 million rays from 6.3 million vertices). Nearly all of pebble-beach's shadow rays are
deferred: a vertex keeps none mostly where it faces away from the light (half of every pebble),
and a path that ends at its vertex (1%) traces its own.

## 22. The GPU and the host at once: two halves of a block in flight

Known: a block with host materials alternates, the device running its rounds while the host
waits, then the host shading the waiting paths while the device idles (`block_with_host_rays`,
`serve_host`); pebble-beach at 24 samples: 16.6 s, of which the host's shading 9.2 s and the
device 6.7 s. Overlapping them could save up to the smaller of the two.

Design:
1. A block's pixels in two halves by row (even, odd: alike in their work), each with its own
   queues, dispatch, parameters and host buffers (`Half`); the paths, sky queries, camera rays
   and image shared, as their slots are disjoint. `start_paths` starts only its half's slots
   (`FLAG_ROWS_EVEN`, `FLAG_ROWS_ODD`; neither: all); `add_paths` runs once, after both, so the
   sums are as before.
2. The submissions ordered so that each half's readback of its host queue follows its own
   rounds but precedes the other half's: half 0's rounds and gather, half 1's rounds and
   gather; then while the device runs half 1's rounds the host shades half 0's paths, queues
   half 0's next rounds and gather, and shades half 1's while the device runs those.
3. A read waits for its own submission (`PollType::Wait` with its index), not for all.
4. Only where the scene has host materials (natively); `RAYS_GPU_HALVES=1` keeps one, to compare.

Assumed, to measure: the halves' rounds each cost about half (dispatches per round double, but
each is half the paths); the picture is the same pixel for pixel, the halves' paths being the
same paths in other queues.

## 23. The rock material in the kernels

Known (profiles of the GPU's host queue): on pebble-beach the procedural `rock` material is 39%
of the host's shading, finding a hit's pebble 10%; after sections 21 and 22 the host's shading
is what such a render waits on.

Steps:
1. `shared::rock`: the rock's noise (its seed's offset and octave rotation), cracks, pits,
   flutes, the fractal and crackle relief, the bump's gradient, and its albedo before and after
   the cross-bedding (layers and beds read from its tables), generic over the float. The
   renderer's `Rock` calls it; checked bit for bit against the code it replaces at many points
   before that is deleted. Cross-bedding stays the renderer's (`cross_beds` is the terrain's
   too), between the two halves of the albedo.
2. `Rock::flat`: a record for the kernels (`FlatMaterial::Rock`), for a rock without
   cross-bedding, wetness (a film reflecting as a mirror) or crackle (hashed by the sine of large
   arguments, which f32 can't follow): those stay the host's.
3. `pathtrace::MAT_ROCK`: at the hit, the rock's albedo and bumped normal (its fractal detail
   to the pixel's footprint, as the renderer's), shaded as Lambertian.
4. A medium of several rocks by place (`procedural::rock::Assorted`: the pebbles) flattened
   triangle by triangle, each its pebble's rock.

Assumed, to measure: the kernels' f32 noise matches the renderer's to well within what the eye
sees (the clouds' tests set the tolerance); pebble-beach leaves the host but for its wet
pebbles, if any.

## 24. Water: rivers, waterfalls and coasts from hydraulics

Status: steps 1 to 3 built, step 4 in part (November 2026: `src/terrain/hydraulics.rs`,
`rivers.rs`, `river_water.rs`; see "Done" below); the rest is a plan. Goal: water on a landscape whose look follows from its physics.
How much water a river carries, how deep and fast it runs, whether it is glassy or white, where
it falls and how the fall breaks into spray, how waves slow, turn, steepen and break on a
coast: each from the quantities that decide it in hydraulics and coastal engineering, computed
from what the landscape already knows (rain, drainage, slope, bed, rock, depth), and checked
against the closed forms and measurements those fields test their own models with.

### Known: what exists (from the code)

- The open sea (`src/ocean.rs`): Tessendorf's FFT waves for deep water (ω² = gk), Phillips,
  Pierson-Moskowitz or JONSWAP with fetch, choppy crests by the Lagrangian displacement,
  breaking where its Jacobian folds, foam calibrated to Monahan's coverage, Cox and Munk's
  slopes, transparent water with Pope and Fry's absorption and Lee's shallow-water colour. It
  is a sphere of the planet's radius or a plane, with no idea of the ground under it: waves
  have the same height and length a metre off a beach as in mid-ocean, and stop at the land
  where the land pokes through. The GPU has a kernel for it.
- Rivers on a landscape (`terrain::map::water_lines`, `channel::WaterLines`,
  `scenery::LandscapeMedium`): a mask. A point is wet within half a river's width of its
  centreline (width c√A, Leopold and Maddock's exponent, from drainage area A, not discharge),
  and wet points are shaded as a flat `PhysicalOcean` of fixed colour and roughness. No depth,
  no surface of its own (the water is the ground's surface, so a river runs uphill wherever the
  ground does), no speed, no difference between a lowland river and a mountain torrent. Lakes
  are the same mask; ox-bows too.
- What the landscape knows that the water needs: per cell, bed elevation, sediment and lava
  thickness, ice, drainage area and receiver (`Terrain`), rock erodibility, precipitation and
  temperature from the climate (`climate::Local`), sea cells and bathymetry below sea level
  (`Terrain::sea`, `bed < 0`), meander centrelines with widths (`channel.rs`). The glacier
  model carves troughs, so hanging valleys exist in the relief but nothing marks them.
- What the renderer has that falling water needs: Mie phase functions for droplets and the
  exact Mie series (`material/mie.rs`), rainbows by Airy's theory (`rainbow.rs`), media of
  constant or graph density, foam shading (`ocean::Foam`), refraction through `"transparent"`
  water to what is below, wet-looking materials only by hand.
- No waterfalls, rapids, whitewater, spray, coastline surf, beaches or wet sand.

### The physics, by regime

Water on land is one flow at three scales, joined by conservation of mass: rain becomes runoff,
runoff gathers into channels and flows down them steadily (gradually varied flow), steep or
abrupt reaches turn it rapid (supercritical flow, jumps, free jets), and it reaches a sea whose
waves were raised far away and are reshaped by the depth as they arrive. The renderer needs, at
any point of water: the surface's height and normal, its velocity, the spectrum of its small
waves, how much air is in it (foam and whitewater), its depth (for its colour over the bed),
and, where it has broken up, spray as a medium. The steps below compute those, in that order of
dependence.

**How much water.** Mean discharge Q = R·A, runoff R over the drainage area. Runoff is rain less
evaporation; the long-term split is Budyko's curve, the evaporative index E/P a function of the
aridity index PET/P (Fu's one-parameter form), with PET from the climate's temperature. A scene
chooses the flow it shows as a multiple of the mean (bankfull, a flood, a dry season), as
hydrologists describe a flow by its exceedance.

**How deep and fast.** For a channel of width w, bed slope S and roughness n, uniform flow
satisfies Manning's equation V = R_h^(2/3) S^(1/2) / n with Q = V·A_x. Solving it for depth
gives d and V from Q; n follows the bed's grain size by Strickler (n ≈ d₅₀^(1/6)/21.1), and the
grain size is coarse on steep, sediment-starved reaches and fine on alluvial ones. Leopold and
Maddock's at-a-station and downstream exponents (w ∝ Q^0.5, d ∝ Q^0.4, V ∝ Q^0.1) are what this
should reproduce, not inputs. The Froude number Fr = V/√(gd) divides tranquil flow (Fr < 1:
smooth, mirror-like, waves travel upstream) from rapid flow (Fr > 1: standing waves, a surface
that can't communicate upstream); where rapid flow meets tranquil it jumps (Bélanger: d₂/d₁ =
½(√(1 + 8Fr₁²) - 1)). Montgomery and Buffington's reach types (cascade, step-pool, plane-bed,
pool-riffle, dune-ripple) follow slope and sediment supply and are what a mountain stream looks
like at each gradient.

**The surface.** Along a reach the water surface follows the gradually varied flow equation
dd/dx = (S₀ - S_f)/(1 - Fr²), integrated upstream from a control (a lake, the sea, a fall's
critical section) by the standard step method; so a river backs up behind a constriction and
draws down towards a fall, and its surface is flat across and below its banks rather than
painted on the ground. Near the camera, where the flow's own detail shows (round boulders, in
bends, through jumps), the 2D shallow water equations, solved by a well-balanced,
positivity-preserving finite-volume scheme (Kurganov and Petrova), give the depth and velocity
field with jumps as shocks and dry banks handled exactly; their inflow is the discharge above.
The surface's small waves come from the turbulence (friction velocity u* = √(gR_hS)), carried
by the velocity field (advected textures, as Neyret; Yu et al. for rivers).

**Air.** Water turns white when turbulence at the surface overcomes surface tension and gravity
and entrains air: self-aerated flow on steep chutes and cascades, the roller of a hydraulic jump,
a plunging jet. Chanson's measurements give where aeration begins and how the air concentration
grows (his 1997 book on air entrainment, to verify; the 2004 text covers jumps and stepped
cascades); foam is then shaded as the sea's is (`ocean::Foam`'s albedo), and bubbles pale the water
beneath.

**Falls.** A river drops freely where its bed falls faster than it can follow: knickpoints in
the long profile, hard caprock over soft rock, and hanging valleys where a tributary's glacial
trough meets the main trough high above its floor (the glacier model makes these; they need
finding). At the lip the flow passes through critical depth y_c = (q²/g)^(1/3), q = Q/w, and the
brink is at about 0.715·y_c (Rouse). From there the jet is ballistic (x = Vt, y = ½gt²), thinning
by continuity as it accelerates; turbulence roughens and spreads it, and after a break-up length it
is drops (Ervine and Falvey measured how free jets spread; the break-up length's source is
still to find), which slow to their terminal velocity, so a tall fall arrives
as a column of spray rather than a sheet. Rendered as a sheet surface (aerated, so mostly white)
that hands over to a medium of droplets with the Mie phase function the renderer has, so the
spray carries rainbows and a glory in the right places; a plunge pool of foam, and mist that
rises and drifts downwind.

**Coasts.** Near shore the ground is part of the wave model. Linear theory's dispersion relation
becomes ω² = gk·tanh(kh): waves slow and shorten in shallow water, refract so their crests turn
parallel to the depth contours (Snell's law with the local phase speed), and grow by shoaling as
their energy flux, carried at the group velocity, is squeezed (H/H₀ = √(c_g0/c_g) on straight
contours). They break when too high for the depth (H/h ≈ 0.78, McCowan), spilling, plunging or
surging by the surf similarity (Iribarren) number ξ = tan β / √(H/L₀) (Battjes); random waves
across a surf zone lose energy as Battjes and Janssen's bore model or Thornton and Guza's
distribution describe, leaving bands of foam, a run-up and backwash over the beach face, and sand
dark where it is wet (water filling the pores cuts the light's escape: Twomey et al.; Lekner and
Dorf). Below the simulation's grid the nearshore needs its own relief: Dean's equilibrium
profile h = A·x^(2/3), A from grain size, for beaches; cliffs where the rock is hard and the
waves strong. The wave field over that ground is the wave action equation (as SWAN integrates
it), steady for a given offshore sea: on a nearshore grid, each cell's spectrum transported from
offshore with refraction and shoaling and depth-limited breaking, then synthesised locally as a
sum of waves at the local wavenumber (Gerstner's orbits flatten and tilt in shallow water, as
Fournier and Reeves drew them; Jeschke and Wojtan 2023 carry dispersive waves of any depth in
one height field over a shallow water simulation, and their 2018 water surface wavelets
transport amplitudes in position and wavevector, though for deep water).

### Decisions to make (recommendations given)

- Heightfields, jets and media, not a 3D fluid. A FLIP or SPH simulation would give plunging
  breakers and splashes, but its cost is per frame and per scene, its scale is metres, and its
  look depends on resolution more than on physics. Every quantity above is computed from the
  hydraulics that set it, at the scales the renderer draws (kilometres of river, a whole
  coast), and a heightfield with a ballistic jet and a spray medium covers what is seen from
  more than a few metres. Recommended; a local 3D simulation can come later for close-ups of
  breaking crests, seeded from this.
- Steady flow plus animated detail. A river's flow changes over hours, its surface over seconds:
  the hydraulics are solved once per scene (steady), and `time` moves waves, advected detail,
  foam and jets, as the ocean's `time` does. The sea's offshore spectrum stays Tessendorf's.
- Where the water lives. River hydraulics read the simulation, so they belong beside it
  (`src/terrain/hydraulics.rs`), as fields a world stage computes and caches; the surfaces,
  jets and wave transformation are renderable objects (`src/water/`), usable on a heightmap
  terrain too, with the landscape's version reading the stage.

### Steps (each a PR, tested against closed forms before it renders)

1. Done. River hydraulics: discharge from the climate's rain by Budyko's curve over the drainage
   area; depth and velocity by Manning with Strickler's roughness from a grain size by slope
   and sediment; Froude number, reach type (Montgomery and Buffington), stream power, per cell
   (`Hydraulics::new`), and as `graph::Field`s (`discharge`, `water_depth`, `flow_speed`,
   `froude`). Still to do: in the maps, and as a world stage.
   Tests: Manning's closed form for a wide channel, continuity, the downstream hydraulic-geometry
   exponents emerging near Leopold and Maddock's, Budyko's limits (energy- and water-limited).
2. Done (as below, without the standard step). River surfaces: the water's level along each
   reach, the channel's cross-section carved into the ground beneath it, and the water a
   surface of its own, transparent over its bed. Still to do: the gradually varied flow's
   backwater and drawdown near controls (by the standard step; tests against the M1 and M2
   profiles), which falls (step 4) need at their lips; displaced landscapes (the displacement
   graph still roughens the carved bed).
3. Done (as below). Surface character: the water's colour and clarity from its suspended
   sediment, roughness from the turbulence, whitewater where the flow is rapid or the bed's
   stones reach the surface. Still to do: ripples advected by the flow and animated with
   `time`; foam that is more than a threshold on noise (cascades are white sheets at 90%
   cover, with no boulders or dark water between); stones emerging where the water is
   shallower than its grains; a mountain-to-lowland demo.
4. In part (see Done). Waterfalls: knickpoints and hanging valleys found in the relief; brink
   hydraulics; the jet as sheet and spray medium (Mie droplets, rainbows); plunge pool and
   mist. Built: gradually varied flow (`Channel::profile`, M1/M2 by the direct step method),
   the jet (`hydraulics::Jet`: critical and brink depth, ballistic, continuity, Horeni's
   break-up length), falls at knickpoints and at confluences, their alcoves and curtains.
   Still to do: falls in the finest patches (below), spray as a medium (Mie droplets, so
   rainbows and the glory), mist over the pool, a textured curtain with ragged edges, the
   alcove's walls joined cleanly to the banks, and drawdown at the lip (centimetres, unseen).
5. A local shallow water solver about the camera (Kurganov-Petrova), its inflow from step 1,
   replacing step 3's one-dimensional velocity where it runs. Tests: the lake at rest stays at
   rest over uneven ground (well-balanced), Ritter's dam break, Bélanger's sequent depths for a
   jump, wet-dry fronts stay positive.
6. Nearshore relief and the beach: Dean profiles below the grid, beaches or cliffs by rock and
   exposure, a wet-sand and swash material. Tests: profile against Dean's A(d₅₀) table.
7. Waves over depth: first finite-depth dispersion in the ocean for a uniform depth (tanh; a
   few lines, testable against linear theory), then the steady wave action solve over the
   nearshore grid (refraction, shoaling, Battjes-Janssen breaking), the local synthesis, breaker
   type by Iribarren, surf foam and run-up. Tests: Snell refraction over straight parallel
   contours, shoaling against linear theory, the breaking index, setup against Longuet-Higgins
   and Stewart. A coast demo from `terrain-coast.json`'s world.
8. Lakes: still water with fetch-limited waves (the ocean's JONSWAP by the lake's fetch along
   the wind). Their extent and level are found in the drawn ground (`terrain::basins`, see
   Done).
9. Later: GPU kernels for the new water (until then, host materials and shapes, as the sea was
   before its kernel); waterfalls retreating and plunge pools deepening in the terrain
   simulation (Scheingross and Lamb); a local 3D simulation for close-up breakers.

### Done

- Step 1 (`terrain::hydraulics`): runoff by Thornthwaite and Budyko-Fu, discharge gathered down
  the receiver tree, the channel a parabola of the simulation's width whose bankfull depth
  carries `bankfull_ratio` (10, a model choice) times the mean flow, Manning-Strickler with a
  threshold-channel grain, Froude, reach types; fields `discharge`, `water_depth`, `flow_speed`,
  `froude`. The parabola gives Leopold and Maddock's at-a-station exponents (tested), where a
  rectangle had put the mean flow a few centimetres deep across the whole bankfull width.
- Step 2 (`terrain::rivers`, full-scale landscapes): courses between junctions, smoothed
  (Chaikin) and bent into meanders of 11 widths' wavelength (Leopold and Wolman) with a
  sinuosity falling with slope (a model choice), tapering to the junctions; levels that never
  rise downstream, below the banks by the freeboard and below the simulation's own bed (see
  below); channels carved where the mesh resolves them; a transparent surface of their own
  there (`WaterSurface`, which lets light up through it as the sea does); beds of wet sand or
  gravel by grain size (Ångström's wetting, after Lekner and Dorf); the mask as before far
  away and on lakes. `river_flow` sets the flow shown. The landscape reports the nearest river.
- Found on the way:
  - The drawn surface is a spline through cell corners, each the mean of the cells there, so
    in narrow valleys it stands tens to hundreds of metres above the simulation's bed, unevenly
    along the river. Levels follow the bed; channels are cut down to it with 1:1 banks.
  - The synthetic relief below the cells (`Relief::detail`) laid hills across valley floors;
    each octave now fades out within half its wavelength of the water (rivers clear their
    floors).
  - Rivers pass through basins (glacial overdeepenings): those stretches are lakes (filling
    to the spill level would stand over 5 m deep), drawn by the mask until step 8.
  - The sea's material sent rays into transparent water 1 mm under the hit, less than the
    trace's own offset far from the origin (1e-7 of the coordinates: over a millimetre at
    13 km), so they found the surface again and saw nothing beneath; now
    `functions::surface_offset`.
- Step 3 (`terrain::river_water`): suspended sediment from the simulation's sediment flux over
  the discharge; the water's reflectance 0.33 b_b / (a + b_b) and attenuation a + b from
  mineral particles' mass-specific coefficients (b*_bp = 0.012 m²/g, Neukermans et al. 2012;
  b*_p and a*_p from Babin et al., to check); roughness 0.004 + 1.5 S (a model choice);
  whitewater from the Froude number and relative submergence (a model choice), in streaks along
  the flow. `RiverWater` looks the flow up under each point (`Relief::river_at`); the surface
  lets light down by the same attenuation.
- Found in step 3: concentrations run from nothing (reaches the simulation deposits on: lake
  flats, whose outflow is rightly clear) to tens of g/L, as the young landscapes (30 kyr) still
  erode fast from their first relief; all the flux is taken as suspended. On steep ground,
  cutting channels down to the simulation's bed made slot gorges with sheer walls: now the
  drawn surface itself is blended to the simulation's bed within a cell of a river
  (`Relief::base`), so valleys keep their V, and the relief is cleared only over the
  floodplain (eight half widths and 30 m), not a kilometre.
- Step 4 so far (`rivers::falls`, `knickpoints`; `river_water::FallingWater`, `Curtain`):
  a run of river steeper than any alluvial channel holds (0.3, Montgomery and Buffington's
  cascades) drops the excess over that slope at its head, a fall, and runs on below as a
  cascade in a gorge that tapers out; a tributary arriving above the river it joins either runs
  down to it as rapids (under 5 m) or falls from a lip on the bank. A fall is an alcove cut
  below its lip to a pool, and a curtain along the jet's trajectory, white (aerated), whole to
  its break-up length and thinning below it (each ray passes between the drops with the
  chance it would; shadows likewise). The landscape reports its falls and finds a viewpoint
  for the tallest and the nearest by testing the line of sight over the relief.
- Found in step 4: confluence drops are absorbed before they arrive (both rivers' last points
  are the junction's cell, so the tributary's level is already clamped to the ground there:
  its step is spread over the last cell as a steep run); knickpoints catch them as runs.
  But the finest patches' rivers (500 m cells) are graded: in three worlds tried (warm, cold
  through a glacial cycle) none of their runs is steeper than 0.3, so their falls are only in
  the coarser patches, whose rivers aren't drawn where a finer patch covers them. Falls are a
  feature below the grid: caprock (hard strata over soft, which the planet's geology has),
  fractured rock (Lamb and Dietrich 2009) and hanging valleys' sharp lips; that is the next
  thing, so that falls appear where the rock makes them. Rendered with the threshold lowered
  by hand, a fall drops cleanly from its lip into the head of its gorge.
- Lakes in the drawn ground (`terrain::basins`): lakes found only along each river's course
  were drawn as slabs at the course's spill level, and the drawn surface (spline, detail,
  carving) didn't agree with them: water hung over gorges and rays passed under its edges.
  Now each patch's drawn ground is sampled on a grid an eighth of its cells, lowered along the
  rivers' cut channels and the simulation's flow paths (breaching before filling, after
  Lindsay 2016; unverified), and filled by Priority-Flood (Barnes et al. 2014), the patch's
  edge (where it blends into the next) and the sea its outlets; lakes are what stands over a
  metre deep in at least 16 samples, drawn flat over their samples and a ring about them, only
  where the patch is the finest drawn (a coarse patch's samples see a gorge as a basin). Rivers
  through lakes take the lake's level. First versions flooded a third of the patch: the wall
  where a patch blends into the next held water, hence the outlets along its edge.
- Worked in small steps from here, each checked on a fixed shot (a river's camera pinned 3 m
  over the river point nearest an anchor, so changes to the ground don't move it):
  - Lakes' waves (`ocean::WaveField::lake`): Tessendorf's, as the sea's, a young sea's by the
    lake's fetch along the wind (`Basins::length`): JONSWAP's peak (`jonswap_peak`) and
    height, slopes at most Cox and Munk's (JONSWAP's fits are for kilometres of fetch; over
    a few hundred metres they give slopes steeper than the open sea's, a model choice to cap
    them). They only tilt the normals (centimetres high). The sun's glitter on lakes became
    sparkles instead of a smooth smear. The landscape's `wind`. Depth's effect on the waves'
    speed was left out: in a still picture it changes nothing, and it matters only within
    half a metre of the shore.
  - Rivers leave lakes no higher than the lake (`levels`: a lake sets the running level; a
    river into a lake is backed up to it): they had started 2-3 m above it, drawn in the air.
  - Width from discharge: Parker et al.'s quasi-universal relation for single-thread gravel
    rivers, B̃ = 4.63 Q̂^0.0667 (`hydraulics::parker_width`, `alluvial`; coefficients checked
    in secondary sources, the paper unread), the bankfull width from the bankfull flow and
    the grain, iterated. The test river went from 34 m and 12 cm to 9 m and 29 cm.
  - The channel as the hydraulics have it: the parabola as wide as the river in flood, its
    rim at the bankfull level, a floodplain flat there for three widths of the water (a
    model choice), the valley's side rising 1 in 2 beyond (a model choice); the 1:1 bank,
    which made a trench where the drawn floor stood above the river, is gone. The bed beside
    the water is shaded as the material library's river gravel or sand (`RiverAt::Bar`).
  - Fields: `river` measured along the drawn courses (`Carve::edge`; the skeleton's 50 m
    segments cut across bends, so banks read as in the water and stayed bare of detail),
    `grain` (the bed's median grain) and `channel` (beyond the channel's rim, for keeping
    plants off the bars).
  - Rivers' surfaces: the waves standing on the current, λ from tanh(kd) = kU²/g
    (`river_water::stationary_wavelength`), crests across the flow, laid along and across the
    river (`Carve::water_at`'s station) so they follow its bends, as rough as the Froude
    number makes them; and the wind's waves summed with them, the fetch along a river five
    of its widths (half a meander's wavelength, a model choice).
  - The nearest lake's report searched every lake cell's shore: 12 of 14 minutes of a load.
- Coasts (steps 6 and 7 begun, `ocean::Surf`, `terrain::scenery::shoreface`), each checked on
  shots of `terrain-coast.json`'s world with its `focus` pinned (the patches follow the camera
  otherwise, and the shore with them):
  - The sea over a landscape before it finds the depth under each point by a ray cast down
    onto the ground, and its waves break there: Battjes and Janssen's fraction of random waves
    breaking, McCowan's γ = 0.78.
  - The shoreface takes Dean's equilibrium profile, A y^(2/3), A = 0.21 D^0.48 (0.3 mm sand;
    closure at 8 m, a model choice for Hallermeier's).
  - Waves shoal (linear theory's energy flux) and refract (Snell's law, the refraction
    coefficient on their height); in the surf zone the crests are laid out by phase across
    Dean's profile, following the depth contours, each wave's height varying along its crest
    and from wave to wave; a wave breaks where it reaches 0.78 of the depth, white on its front
    and behind with the foam it leaves, fading with the whitecaps' 3.5 s (so the inner surf
    zone is about half white, (τ/T)(1 - e^(-T/τ))).
  - Trains: the wind's sea and an ocean's `"swell"`; waves heading out to sea make no surf.
  - The swash: ground by the sea washed up to Stockdon et al.'s run-up (2006) on a 1:12 beach
    face (a model choice), wet above it as far as water wicks; the swell on the sea's surface
    too, a dozen long-crested waves from a narrow band (`WaveField::with_swell`).
  - Found: from offshore the surf is a thin line, as it should be for a metre of waves on a
    1:16 shore (a 30-40 m surf zone); a long swell's is wider. The swash is a wet sand without
    a water film's sheen; the kernels
    (GPU) know neither the surf nor the swell, so such a sea is the CPU's. A black speckle at
    the shore was the sea's rays leaving from under it (its hit uncertain by centimetres, a
    sphere the planet's size), now offset by the hit's error.
  - Breakers in relief (`Surf::height`, `breaker`): within the sea's displaced region
    (`detail_center`, `detail_distance`) the surf's state is found once on a 1 m grid
    (`Surf::with_grid`, `"surf_grid"`; a ray cast down per point, 5 s for 600 m square), and the
    surface there is the trains' waves in place of the open sea's below the closure depth: a
    peaked crest over flat troughs as they shoal, the front steepening near breaking, and once
    broken a bore (a front 3% of the wavelength, the back falling away), its height γ d at
    most, the mean level kept. Seen from the beach the breakers stand as lines of dark faces
    under white crests. Not yet: an overhanging lip (a height field can't), the faces'
    translucence, the waves moving with `time`. Put `detail_center` over the surf zone.
  - The shallows: from the waterline the foreground was the inner surf, not the swash, drawn
    as a grey sheet because its foam (one bore's, fading over 11 s) was a coin flip against
    its strength at every sample. The foam left behind a bore is now lace (`Surf::lace`, the
    whitecaps' pattern at a third the size, edges sharpened), the roller on its front solid.
    The swash: each uprush reaches between the setup (`ocean::setup`) and the run-up, in
    tongues along the shore; below its edge a film of water over sand (pbrt's coated diffuse,
    whose coat darkens the sand as being wet does), a ragged line of lace at the edge and
    streaks behind; above it wet sand (`scenery::Swash`). Seen from 2 m the lace behind the
    edge is too many round blobs.
- Found after merging master (closed basins, geology): on the alpine test site (30°N, in the
  subtropical dry belt) the closed basins cut nearly all of a patch's drainage (its largest
  catchment fell from 1500 to 37 km²), so it has no rivers; with `"evaporation": 0` they come
  back. That is right: the climate gives the site 92 mm of rain a year (hyper-arid, a cold
  desert with glaciers), so the land's Budyko runoff is 4-8 mm a year against lakes losing
  0.5-1.1 m, and nearly every lake is closed. The 2.5 m³/s river the earlier steps were tuned
  on existed only because every lake spilled. River tests moved to wet mountains (a search of
  the planet's orogeny and climate for strong relief with over 900 mm of rain).

### Order

1 first: everything else reads its discharge and depths. 2 and 3 make rivers look right; 4
needs 2's surface for the lip. 5 refines 3 near the camera and can wait. 6 and 7 are the coast,
independent of rivers after 1 (they need only the bed). 8 is small and can go any time after 2.

### Reading

Bibliographic details checked by search, from abstracts or secondary sources unless noted;
"unverified" marks what couldn't be checked.

- Meanders: Leopold and Wolman, "River meanders", GSA Bulletin 71, 1960 (λ ≈ 10.9 w^1.01;
  unverified); Langbein and Leopold, USGS PP 422-H, 1966 (sine-generated curves; unverified);
  Schumm, GSA Bulletin 74, 1963 (sinuosity and bank silt-clay; unverified).
- Depressions: Barnes, Lehman and Mulla, "Priority-Flood", Computers & Geosciences 62, 2014,
  doi:10.1016/j.cageo.2013.04.024; Lindsay, "Efficient hybrid breaching-filling sink removal
  methods for flow path enforcement in digital elevation models", Hydrological Processes 30,
  2016 (unverified).
- Rivers and runoff: Budyko, "Climate and Life", Academic Press, 1974; Fu, Scientia
  Atmospherica Sinica 5(1), 1981 (in Chinese); Zhang et al., WRR 40, W02502, 2004,
  doi:10.1029/2003WR002710 (w = 2.6 reproduces Budyko's curve: a default, not a fit);
  Thornthwaite, Geographical Review 38(1), 1948, doi:10.2307/210739 (DOI unverified);
  Manning, Trans. ICE Ireland 20, 1891; Chow, "Open-Channel Hydraulics", 1959; Strickler 1923
  (unverified; quoted forms of its constant differ by 15%); Parker et al., JGR 112, F04005,
  2007, doi:10.1029/2006JF000549; Parker, J. Fluid Mech. 89, 1978,
  doi:10.1017/S0022112078002499; Li et al., J. Hydraulic Research 53(1), 2015,
  doi:10.1080/00221686.2014.939113; Leopold and Maddock, USGS PP 252, 1953,
  doi:10.3133/pp252 (downstream b = 0.5, f = 0.4, m = 0.1); Montgomery and Buffington, GSA
  Bulletin 109(5), 1997, doi:10.1130/0016-7606(1997)109<0596:CRMIMD>2.3.CO;2 (Table 1's slope
  ranges unverified; Wohl and Merritt 2005 quote 0.065 / 0.03 / 0.015).
- Shallow water and rivers in graphics: Kurganov and Petrova, Commun. Math. Sci. 5(1), 2007,
  doi:10.4310/CMS.2007.v5.n1.a6; Bates, Horritt, Fewtrell, J. Hydrology 387, 2010,
  doi:10.1016/j.jhydrol.2010.03.027 (local inertial flood routing); Kass and Miller, SIGGRAPH
  1990, doi:10.1145/97880.97884; O'Brien and Hodgins, Computer Animation 1995,
  doi:10.1109/CA.1995.393532; Mei, Decaudin, Hu, Pacific Graphics 2007,
  doi:10.1109/PG.2007.15; Chentanez and Müller, SCA 2010, doi:10.2312/SCA/SCA10/197-206
  (content unverified); Yu, Neyret, Bruneton, Holzschuch, CGF 28(2), 2009,
  doi:10.1111/j.1467-8659.2009.01363.x; Peytavie et al., "Procedural Riverscapes", CGF 38(7),
  2019, doi:10.1111/cgf.13814; Thürey et al., Pacific Graphics 2007, doi:10.1109/PG.2007.33
  (breaking waves on shallow water).
- Falls and whitewater: Horeni 1956 (jet break-up length L_b ≈ 6 q^0.32, as cited in the
  plunge-pool literature; unverified); Rouse, Civil Engineering 6(4), 1936 (0.715 y_c, via Rajaratnam
  1968); Ervine and Falvey, Proc. ICE 83(1), 1987, doi:10.1680/iicep.1987.353 (jet spread;
  break-up length unconfirmed); Chanson, "The Hydraulics of Open Channel Flow: An
  Introduction", 2nd ed., 2004; Scheingross and Lamb, JGR Earth Surface 122, 2017,
  doi:10.1002/2017JF004195; Lamb and Dietrich, GSA Bulletin 121(7-8), 2009,
  doi:10.1130/B26482.1; Whipple, Hancock, Anderson, GSA Bulletin 112(3), 2000 (DOI
  unverified).
- Coasts: Fournier and Reeves, SIGGRAPH 1986, doi:10.1145/15886.15894; Peachey, SIGGRAPH
  1986, doi:10.1145/15886.15893; Jeschke et al., "Water Surface Wavelets", TOG 37(4), 2018,
  doi:10.1145/3197517.3201336; Jeschke and Wojtan, "Water Wave Packets", TOG 36(4), 2017,
  doi:10.1145/3072959.3073678, and "Generalizing Shallow Water Simulations with Dispersive
  Surface Waves", TOG 42(4), 2023, doi:10.1145/3592098; Darles et al., CGF 30(1), 2011,
  doi:10.1111/j.1467-8659.2010.01828.x; McCowan, Phil. Mag. 38, 1894 (H/h ≈ 0.78; DOI
  unverified); Battjes, ICCE 14, 1974, doi:10.9753/icce.v14.26; Battjes and Janssen, ICCE 16,
  1978, doi:10.9753/icce.v16.32; Thornton and Guza, JGR 88(C10), 1983,
  doi:10.1029/JC088iC10p05925; Booij, Ris, Holthuijsen, JGR 104(C4), 1999,
  doi:10.1029/98JC02622 (SWAN); Holthuijsen, "Waves in Oceanic and Coastal Waters", CUP, 2007,
  doi:10.1017/CBO9780511618536; Longuet-Higgins and Stewart, Deep-Sea Research 11(4), 1964
  (DOI unverified); Dean, J. Coastal Research 7(1), 1991; Komar and Inman, JGR 75(30), 1970,
  doi:10.1029/JC075i030p05914; Wright and Short, Marine Geology 56, 1984,
  doi:10.1016/0025-3227(84)90008-2.
- River water's optics: Gordon, Brown, Jacobs, Applied Optics 14(2), 1975; Morel and Prieur,
  Limnol. Oceanogr. 22(4), 1977; Neukermans et al., Limnol. Oceanogr. 57(1), 2012 (b*_bp of
  mineral particles 0.012 m²/g, by search); Babin et al., Limnol. Oceanogr. 48(2), 2003; Babin
  and Stramski, Limnol. Oceanogr. 49(3), 2004 (details from memory; to verify). Width from
  discharge: Moody and Troutman, ESPL 27, 2002, doi:10.1002/esp.403 (found; its coefficients
  not yet read).
- Optics: Twomey, Bohren, Mergenthaler, Applied Optics 25(3), 1986, doi:10.1364/AO.25.000431;
  Lekner and Dorf, Applied Optics 27(7), 1988, doi:10.1364/AO.27.001278; Frouin, Schwindling,
  Deschamps, JGR 101(C6), 1996, doi:10.1029/96JC00629 (sea foam's reflectance).

## 25. One benchmarking tool

Five scripts measured performance, each with its own output and idea of a machine:
`render-all.sh` and `render-all-stats.py` (every demo scene, a row each in
`demo/benchmarks/render-all.csv`), `benchmark.py` and `plot-benchmark.py` (old master commits
built in a worktree, timing `teapot-sky`; `demo/benchmarks/history.csv`), `benchmark-gpu.sh`
(the path tracer, the wavefront integrator and the GPU against a reference, CSV to stdout) and
`variance.sh` (noise efficiency, a table to stdout). They become `scripts/benchmark.py`, with
subcommands, and a package `scripts/benchmarking/` behind it.

Known:
- Speed rows from `run` and `history` share a schema: run, commit, machine, scene, scene hash,
  integrator, times, rays, memory. `history.csv`'s 12 rows (an Intel Xeon, 4 threads) map onto
  it; teapot-sky.json has not changed since it was added, so its hash today is theirs.
- Machines compare through work both measured (same scene file, renderer trees, integrator);
  `history` builds old commits, so it is how a new machine catches up on old renderers.
- Integrator comparisons and variance have other shapes (spp, FLIP; relMSE, efficiency).

Decisions:
- Routine measurement is a suite of key scenes (`demo/benchmarks/suite.json`: nine, a few of
  each kind of work, quickened by size and sample overrides), each rendered several times (3 by
  default) for a mean and standard deviation; the plot draws ±1 s.d. as error bars. Rendering
  every scene (`all`) is for refreshing the demo images, not for each commit.
- Old renderers are backfilled by building commits in a worktree and rendering the same suite
  files from this checkout; a commit renders only the scenes this machine hasn't measured its
  renderer on (failures count), so gaps fill without re-rendering.
- Each suite picture is diffed against the nearest earlier commit's kept picture of the same
  scene file, so commits measured out of order still compare with their predecessor.
- The plot draws a line per scene file as rendered (superseded files faded), fills each marker
  by its integrator, and marks with a dotted line each version where scenes moved between
  integrators.
- The history starts at c636f27e (September 2022): from there teapot-sky and demo render the
  pictures they do now. Before it they don't: 3e8f94e7 (November 2019) panics on
  `checkeredplane`, 1de7f42a (January 2019) draws the teapot black in teapot-sky and leaves it
  out of demo, 0d274c48 (December 2018) writes noise. Their times would measure other work.
- One results file for speed, `demo/benchmarks/results.csv`, with a `kind` column (`suite` or
  `all`). `history.csv`'s rows become suite rows of teapot-sky. Logs of `all` runs move to
  `demo/benchmarks/logs/<run>/`.
- `compare` and `variance` append to their own CSVs (`demo/benchmarks/integrators.csv`,
  `variance.csv`) with the same who-measured columns, and print their tables.
- Subcommands: `suite`, `all` (was render-all.sh), `compare` (benchmark-gpu.sh), `variance`
  (variance.sh), `report`, `machines`, `plot`. The old scripts are removed.

Assumed:
- Nothing outside the scripts reads the old CSVs' names (checked: only CLAUDE.md, plan.md and
  the scripts mention them).
- Python's subprocess can stand in for the shell's process handling: a render in its own
  session, killed with its group when the run is stopped.
- The suite's scenes parse far enough back to be useful; those that don't are recorded as
  failed for those commits. Checked: teapot-sky and demo to 2022, the clouds, terrain and
  forest only from November 2026.
- Build times of old commits (the shader crate on its nightly) are minutes each, so a backfill
  of 20 commits with the suite at 3 runs is several hours.

## 26. The GPU's time on ocean-boat: 16 s at 104c401, 24 s now

Measured (Apple M1 Pro, ocean-boat at 1200x1200, 128 samples; the device's stage timers):

| | intersect | shade | sky | device |
|---|---|---|---|---|
| 104c401 (2026-11-22) | | | | 16.2 s |
| a636f59, 2b75647 (BVH) | 10.5 s | 7.2 s | 1.7 s | 20.4 s |
| 956779d, ray queries | 15.7 s | 2.9 s | 1.7 s | 23.6 s |
| 956779d, `RAYS_GPU_BVH=1` | 16.7 s | 2.9 s | 1.7 s | 25.6 s |

Known: the same rays and paths alive by round throughout (321 M intersections, 100/57/13/4%);
#188 is where the device time rose; shade fell by 4.3 s and intersect rose by 5.2-6.2 s, so work
moved between kernels as well as grew; ray queries save 1 s of intersect, not more.

Assumed, to check: the move is #188's shadow rays traced by the next round's `intersect`
(ba060a5a) rather than in `shade`; intersect's extra second beyond the move is the four-wide BVH
(4b81a0ba) or a larger kernel's register pressure; 104c401 to a636f59 (16.2 to 20.4 s) is the
media and probes' code in the kernels (b1eb4a9's merge, less 9bdc7d9's fix).

Bisected (600x600, 32 samples, `RAYS_GPU_BVH=1` for one traversal throughout; seconds on the
device):

| commit | intersect | shade | device |
|---|---|---|---|
| 785d08b, before #188 | 0.70 | 0.47 | 1.35 |
| 4b81a0b, four-wide BVH | 0.69 | 0.46 | 1.32 |
| ba060a5, host vertices' shadow rays deferred | 0.85 | 0.47 | 1.49 |
| 53fb484, a round for shadow rays alone | 1.07 | 0.50 | 1.75 |
| 1740785, #188 merged | 1.06 | 0.53 | 1.76 |
| 956779d, after #190 | 1.21 | 0.20 | 1.86 |

Known: #188's cost is two commits that add nothing ocean-boat executes (it has no host
vertices): ba060a5 adds the deferred rays' state to `find_all`'s loop, live across every
traversal, and 53fb484 wraps the traversal in a branch for shadows-only paths. So the kernel's
shape, not its work: register pressure or the translators' handling of a branch about an inlined
traversal. #190 moved 0.33 s out of shade and added 0.16 s to intersect.

Done (gpu-intersect-shape): the traversal outside any branch, and the deferred rays' state read
from the path where used. The suite against its base (3ecaaa4, master with #193), pictures the
same to the bit:

| scene | before | after |
|---|---|---|
| ocean-boat, 1200x1200 at 128 | 29.5 s | 24.0 s |
| lamps | 1.53 s | 1.14 s |
| demo | 1.50 s | 1.20 s |
| teapot-sky, glossy-sun | 0.27, 0.35 s | 0.21, 0.27 s |
| block-terrain (the kernels on the CPU) | 3.88 s | 3.61 s |
| cirrocumulus, cumulus, forest-aerial | | within 2% |

Left: #193 (instancing, forests' cards) made every GPU scene 7 to 20% slower than 956779d without
changing what they execute, as #188 had; and 104c401's 16 s for ocean-boat against 24 s now.

#193, bisected with ray queries (the GPU's own traversal here): only its leaf cards (55aa5a3)
cost, 0.21 s of intersect at 600x600; instancing nothing. Looking a candidate's primitive up only
when it is nearer made no difference (the compiler already does so). The sea is most of what is
left: with the sea alone intersect is 0.89 s, the boat alone 0.35 s; each step of its march reads
about 150 texels. A march no longer reads the tiles that only tilt normals: 2% of intersect.

The "device" total is the time from a block's submission to its read, less the host's: idle gaps
included, 15 to 40% of it at 600x600 (stages 1.4 s, total 1.6 to 2.3 s), 9% at full size.
Compare kernels by their stage timers, and binaries by alternating runs.

Next, to decide: a map of the sea's greatest slope by region, for longer steps where it is calm
(as the clouds' majorant grids); and the GPU's idle gaps, which short renders feel most.

Steps: bisect #188's branch by the stage table at a reduced size (600x600, 32 samples), then
104c401..a636f59; for each step found, read what the kernel does that it didn't, and recover it
for scenes that don't need it (as `5e6be966` left probe code out of scenes without media).

## 27. The sea near the camera as triangles

Why: the sea's march is most of ocean-boat's GPU time (section 26: intersect 0.89 s with the sea
alone, 0.35 s with the boat alone, at 600x600). Each step inverts the choppy map (three rounds,
two tiles, four texels of five values) and reads the heights: about 150 texels a step. Until
2026-11-13 the sea was a mesh (one FFT tile, 131072 triangles, tiled by `RepeatingMesh`; 3cc19a3
made it 1.3 s on 4 cores). The march came with the curved sea (4faa3a1: the planet's surface,
waves standing against the horizon, two incommensurate tiles, wind-calibrated heights), and the
mesh went when the two oceans became one (b2d0d31), for one sea's physics, not for speed. The
backfill shows the cost: the CPU's ocean-boat 16.6 s at 9ea7d2f, 59 s at 9938bfd.

Known:
- The displaced surface is {P : altitude(P) = a(P) h(source(P))}: `a` fades the waves out from
  half `detail_distance` to it, `source` inverts the choppy map p + λD(p) (three rounds),
  `h` sums the displaced tiles (two: 487 m at 256 texels, 1.9 m apart, and 61.3 m at 128,
  0.48 m apart). Beyond `detail_distance` the sea is smooth, its normals the waves' slopes.
- A mesh needs no inversion: a vertex of the undisplaced grid at p is at p + λD(p), height h(p).
- Shading reads only the hit point (`Ocean::normal_at`, `pathtrace::ocean_normal`): a mesh
  can keep the march's normals, foam and glitter by shading where it is hit.
- The kernels already trace triangles by the hardware (ray queries) and by the BVH; flattened
  triangles go to both. The sea is one `PRIM_OCEAN`, outside the tree.
- Displaced terrain already dices a surface to triangles about the camera
  (`shapes::displaced`), and `scenery::Clipmap` nests grids: patterns to follow, not to share.

Assumed, to check:
- Vertices half the finest displaced texel apart near the centre (0.24 m), doubling with each
  ring outwards (clipmap rings, square, the finer ring's edge vertices moved onto the coarser
  ring's edges so there are no cracks), keep the silhouette within what the march resolves,
  and come to several hundred thousand triangles within 300 m. Measure: hit distance against
  the march over many camera rays, FLIP of renders.
- The hardware traces those triangles much faster than the march: measure intersect.
- Building them (one tile evaluation a vertex, no inversion, and a BVH) takes well under a
  second.

Decisions:
- One sea, on both renderers: `Ocean` holds the mesh, which `intersects` uses within the
  detail region (the CPU's path tracer), and the kernels take its triangles as primitives
  marked to take the sea's normal (`PRIM_OCEAN` keeps the smooth sea beyond). Pictures change
  by the mesh against the march; the CPU and the kernels still agree with each other.
- The march stays where there is no mesh: swell or surf (which the kernels don't take), so
  the CPU's shorebreak and swell scenes are unchanged.
- The mesh is about `detail_center`, fixed by the scene: a camera moved far needs it moved.

Done (sea-mesh): rings about the camera's place, not the detail centre (ocean-boat's camera is
220 m from it, where rings about the centre were 2 m apart and grazing reflections caught the next
facet: 19 near-black pixels against the march's 1). 367k triangles, built in 0.07 s. Measured:
- The mesh against the marched surface, by ring: median gaps 0.1, 0.3, 1.0 and 1.6 cm at 0.25,
  0.5, 1 and 2 m apart, 99% within 0.8 to 9 cm (waves' standard deviation 30 cm); from
  ocean-boat's camera, within a pixel's angle.
- ocean-boat, the path tracer at 400x400: 0.99 s against 1.35 s; 8x8-block difference 0.08 levels.
- The GPU at 600x600: intersect 0.981 to 0.589 s, difference 0.06 levels. At full size the
  render 24.1 to 20.4 s, intersect 13.2 to 9.1 s. What intersect is left is the boat and the
  smooth sea's own kernel: next to look at.

The boat wasn't the rest of intersect: with nothing in the scene but the sky the kernel took
0.366 s at 600x600, the boat alone 0.351 s; the trivial `start_paths`, which also reads and
writes each path and appends it to a queue, takes a sixth of that. Halving the traversal's stack
saved 3%. Leaving code out of the kernel did it: without the march, boat alone 0.300 s; without
crepuscular rays' sampling as well, 0.101 s, though neither ran. Now the kernels take only a
meshed sea and have no march, and crepuscular sampling is in its own intersection kernels
(`pathtrace::Crepuscular`) for scenes that have it. ocean-boat at full size: 20.4 to 15.0 s,
intersect 9.1 to 3.4 s.

Known: on Metal, a kernel's code costs every path through it whether it runs or not (registers
or occupancy, by the pattern; no profiler here to say which). Assumed: the same holds of the
shading kernels and of each primitive's intersection code in `intersect_prim`.

Steps:
1. `ocean::SeaMesh`: rings of triangles about the centre, on the sphere or plane, faded as the
   march is, crack-free; `Ocean::intersects` by it within the detail region. Tests: no cracks
   (rays down through every ring's seams hit), the mesh within a tolerance of the march.
2. The kernels: its triangles flattened with the sea's material, `normals` taking the sea's
   normal for them (`info.w` 2), `ocean_hit` the smooth sea alone where there is a mesh.
3. Measure (suite, ocean-boat stages), update the module's documentation (it still describes
   the old tiled mesh), CLAUDE.md, and the stale imports.


## 28. Codebase review (November 2026)

Status: **pending a decision, every item.** Nothing here is agreed or scheduled; each item
waits for a decision to fix it, defer it or drop it. Found by reading the code (three
reviewers over the render pipeline, scene input and the server, and the wavefront/GPU, plus
`cargo clippy`), not by running anything; items marked *checked* were re-read against the
code after the review. Line numbers are as of commit `c9f5369`.

Since the review (master merged 30 November, at `3c2ae5d`; rechecked by reading, each item
still pending a decision): the wavefront now renders everything and `trace`/`render_pixel`
are the tests' reference only (section 15), so:
- Bugs 3 and 5 no longer reach a render: the scene's `sampler` is ignored (the kernels always
  use their Sobol' points); they apply only to `render_pixel` in tests. Whether to fix or
  delete that code is the decision.
- Bug 2 still applies: the kernels' batches reach `set_pixel` as sums, still NaN-zeroed there
  with their full count.
- Bugs 1, 4, 7, 8, 9, 10 and the smaller items read as before. `KEPT_OBJECTS` is now a
  thread-local, but is still `take()`n and put back only at the end.
- Architecture 6 is mostly settled: `trace` is now the reference the kernels are tested
  against, not a second renderer.
- Architecture 7 is mostly done: CI now runs the GPU tests on lavapipe and checks the library
  for `wasm32-unknown-unknown`; clippy is still `-D errors`.
- Architecture 1 to 3 have grown: 18 `thread_local!`s (item 1 since taken up), `Geometry` 34 methods,
  `MaterialModel` 15, `scenefile.rs` 6,145 lines.

### Bugs

Each: what is known, the failure, and a suggested fix. All pending a decision.

1. **The `serve` server builds any web page's scene** (pending a decision; *checked*).
   `Handler::respond` (`src/server.rs`) only decides whether CORS headers are added; the
   request is handled whatever its `Origin`. A page on any site can send a "simple"
   `text/plain` POST to `127.0.0.1:8787/api/scene` without a preflight, and building a scene
   writes files (`"map"`, `"planet_map"`, `"climate_map"` write PNGs to any path; `"cache"`
   creates directories and JSON anywhere) and reads any file (meshes, textures). No `Host`
   check, so DNS rebinding makes such a page same-origin. The body has no size limit, and a
   scene's `width` × `height` is allocated unchecked (an abort `catch_unwind` can't stop);
   variables referring to variables (`substitute_variables`) expand exponentially.
   Suggested: refuse API requests whose `Origin` isn't allowed, require `application/json`,
   check `Host`, cap the body and the image size; and see architecture item 8.
2. **One NaN sample discards a whole pass, and infinities are kept** (pending a decision;
   *checked*). `RenderContext::set_pixel` zeroes a NaN channel of a pass's summed samples
   (`Color::ignore_nan`) yet adds the full count: with 4 samples a pass, one NaN throws away
   3 good ones, biasing pixels dark and shifting their colour; the sum of squares likewise, so
   adaptive sampling stops early on those pixels. An infinite sample makes the pixel infinite
   for good, saved into `.accum`. Suggested: filter each sample in `render_pixel` before
   summing, and count only those kept.
3. **Resuming with the Stratified or ZSobol' sampler changes the picture** (pending a
   decision; *checked*). Both lay out their samples from `supersamples`
   (`Stratified::new(.., supersamples)`, ZSobol's `planned`), which `render_key` leaves out:
   `--samples 8` then `--samples 64` mixes two layouts, neither stratified nor what an
   uninterrupted render gives. Suggested: lay out by a fixed count (or one recorded in the
   `.accum`), or key the state on `supersamples` for these samplers.
4. **`lookat` equal to `location` renders black silently** (pending a decision; *checked*).
   `Frame::look_at` normalises a zero vector; the guard replaces only `camx`, so every ray is
   NaN (and item 2 turns them black). Suggested: refuse it when the scene is read.
5. **ZSobol' indices are cut to 32 bits** (pending a decision). `src/sampler.rs` casts the
   sample index to `u32`; 1080p at 2048 spp or 4K at 512 spp need 33 bits, so pixels share
   points (correlated error, not blue noise). pbrt uses 64-bit indices.
6. **Resumes aren't bit-identical at counts that aren't whole passes** (pending a decision).
   A pass's samples are summed before adding to the pixel, so stopping at 5 and going on to
   32 groups the additions differently (and with adaptive sampling, the counts can differ).
   `test_resumed_render_is_identical` uses `samples_per_chunk: 1`, which hides it.
7. **The scaled landscape's terrain cache** (pending a decision; *checked*).
   `Simulation::run_cached` (`src/terrain/simulation.rs`): no format version in the key (old
   terrain reused after the erosion code changes); `DefaultHasher`, not stable across Rust
   releases; written straight to its final name (a killed run leaves a truncated file, which
   is recomputed); and any snapshot with `years <= time.round()` is restored, so a cached
   t=3000 serves `"time": 2999.6`. `world.rs` handles all of these; suggested: use it.
8. **`Store::write_json` can rename a truncated file into place** (pending a decision).
   `src/world.rs`: the `BufWriter`'s flush happens on drop, which ignores errors; on a full
   disk the truncated temp file is renamed over the real one and recorded as done.
   Suggested: `into_inner()`/`flush()` and check before the rename.
9. **`build.rs` doesn't rerun when the generated shader files are deleted** (pending a
   decision; *checked*). The `rerun-if-changed` list omits `src/gpu/pathtrace.{spv,wgsl,
   spv.sources}`, so after `git clean -fdx` a `--features gpu` build fails until a file
   under `shaders/` changes. Also `scripts/shader-sources.sh` hashes only `*.rs` and
   `Cargo.toml`.
10. **Hashes that change between Rust versions** (pending a decision). The `.accum` key
    (`render_key`) and item 7's cache key use `DefaultHasher`; a toolchain update silently
    starts saved renders afresh.
11. **Smaller** (each pending a decision):
    - NFF: `p 1e10` reserves that capacity before reading a vertex, and aborts
      (`src/nff.rs`, `count()`); bound it by the tokens left.
    - A panic while building a scene drops every kept object (`KEPT_OBJECTS` is `take()`n in
      `parse_objects_indexed` and put back only at the end), so each typo in the editor
      forces a full rebuild.
    - World pictures are drawn only `if !path.exists()`, straight to the final name, so one
      interrupted mid-write is never redrawn (`world.rs`, `Builder::picture`).
    - The GPU encodes `max_depth + 1` rounds per block whatever is alive; a large `max_depth`
      makes the rounds and readback buffers exceed WebGPU's limits, unchecked before
      `create_buffer`. No demo scene is affected.
    - `--width 0` / `--height 0` reach NaN progress messages and a failed PNG write.
    - `sample_area_light_with` (`material/functions.rs`) ignores the light BVH; dead now, but
      wrong MIS weights for a future caller. Remove it or route it through
      `sample_lights_with`.
    - `src/gpu/mod.rs`'s module doc still says the GPU uses independent random numbers, not
      Sobol' points.
    - 57 clippy warnings, all style.

Checked and sound: MIS weights, the light BVH's pmf against its sampling, the sun disc's
pdf, Russian roulette and its agreement between `trace` and the kernels, the host/shader
struct layouts, the GPU queues' capacity and 32-bit slot indexing, the static file handler's
path traversal, the `.accum` write (temp file and rename), the `world.rs` stage keys, and
`schema.json` against the parser's defaults.

### Architecture

Each: what is known, why it matters, and a suggestion. All pending a decision.

1. **Path state in thread-locals** (taken up; step 1 done). About 12 `thread_local!`s carry a
   path's state (`volume::PATH`, `VERTICES`, `DIFFUSED`, `NEXT_SUN_WEIGHT`,
   `NEXT_GLINT_WEIGHT`, `chromatic::PENDING`, the sampler's state, wavelengths, time).
   `NEXT_SUN_WEIGHT` passes a weight to the next vertex by matching the continuation ray
   exactly, so code that rebuilds or nudges that ray loses it silently. It is what section
   15's step 3 has to undo. They are four kinds: a path's state; hand-offs from one vertex to
   the next; settings scoped to a call; caches and statistics. Only the first two are the
   problem. On the GPU the kernels' record (`PathState`, 96 bytes) is the truth for what it
   holds, since a path takes bounces on the device between the host's visits, so the host
   rebuilds its state from that record at each visit rather than keeping a copy; what only
   the host has (wavelengths, chromatic state) occurs only in scenes the GPU refuses. Steps,
   each leaving the pictures the same bits:
   1. *Done (#191).* `src/path.rs`: a path's state named whole (`path::State`, `save`,
      `restore`, `begin`), what the host keeps beside the record (`path::HostOnly`), the
      host's restores in one place (`Kernels::lend`), and a test that classifies every
      `thread_local!` in `src/` (path state, hand-off, or neither), so none is added unnoticed.
   2. The host's state decoded from the kernels' record in one function and encoded back in
      another, tested by the round trip (flags in, flags out); `kernels::host::volume_state`,
      `resume_path` and `host_bounce_deferring`'s restore through them.
   3. The hand-offs (`path::HANDOFFS`) returned by a vertex's shading as values the
      integrator carries, as the kernels' record already carries them (`PATH_SUN_SHARED`,
      `pack_shares`, `PATH_DEFERRED`). *Probes' shares done (#195):* `NEXT_SUN_WEIGHT` and
      `NEXT_GLINT_WEIGHT` are gone; a probing vertex returns `LightSampling::Probed`, and the
      integrator lends its shares to the next vertex's shading (`path::arriving`). Left:
      `leaving::FROM`, `DEFERRED`, `LIGHTS_SAMPLED` (read outside the shading call, by the
      lava's glow); then whether scenes whose media the host walks can keep their sun and
      glitter probes (`volume::without_probes`), which needs the shares in the record.
   4. Settings scoped to a call (`ROUGHLY`, `WITHOUT_LIGHT_BVH`, `NO_PROBES`) as arguments.
   5. An explicit context only where code moves into `shaders/shared`, which can't hold
      thread-locals anyway.
   Checked (#201): whether anything a vertex calls waits on rayon (a thread stealing another
   path's work would overwrite this one's state). One did: river and lake waves, built when
   first shaded, measuring their slopes in parallel; now built apart (`geometry::build_apart`).
   `path::Batch` now panics if a thread takes up paths while tracing others.
2. **The core traits grow a getter per feature** (pending a decision). `Geometry` has 28
   methods, many asking what kind of thing it is (`flatten`, `ocean`, `medium`,
   `faces_are_primitives`, `kind`, `transmits`, `undisplaced`, `tangent`); `MaterialModel`
   has 12 (`water`, `air`, `is_sky`, `flat`, `sun_glint`, `volume_sunlight`). Each feature
   the kernels gain adds another `Option<&Concrete>` to a trait every shape or material
   implements. Suggested: a lean core trait each, and one export trait returning an enum
   (`Prims`, `Ocean`, `Medium`, `Host`), so the flattener's choice is one `match`.
3. **`scenefile.rs` is the bottleneck** (pending a decision). 5,468 lines: every object
   type, materials, media, variables, object reuse (`KEPT_OBJECTS`, a static), the sky
   following the sun. Most features touch it, and errors are panics (the server reports them
   through `catch_unwind`). Suggested: each type's parser beside its implementation behind a
   registry, as `scenefile_shapes.rs` began; object reuse as a cache the preview and server
   own; `Result` errors naming the JSON path.
4. **`Scene` mixes description with derived data** (pending a decision). Objects, camera
   and lights sit beside `area_light_choice`, `light_bvh`, `area_light_indices` (keyed by an
   `Arc`'s address), `environment`, `sea` and the render options. Suggested: the scene apart
   from a light-sampling set-up derived from it, with indices given when it is built.
5. **Global caches keyed by strings** (pending a decision). The ocean, weather, climate,
   tectonics, sky LUT and sky tables each keep a `static` map keyed by a formatted string:
   never evicted (in `serve` and the browser, long-lived processes), keys built by hand
   (bug 7). Suggested: one cache owned by the render context, keyed by a stable hash of the
   parameter structs with a format version, bounded in size; `world.rs`'s store is most of it.
6. **Two copies of light transport must agree** (pending a decision). Until section 15's
   step 5, `trace` and the kernels must match on MIS, roulette and the sun disc; they do
   today, kept by care and spot tests. Suggested: a standing test rendering the demo scenes
   the kernels can lay out both ways at low spp and comparing them by FLIP.
7. **CI gaps** (pending a decision). `cargo clippy -- -D errors` doesn't fail on warnings
   (hence item 11's 57); the library is checked without `cli` but not for
   `wasm32-unknown-unknown`; the GPU tests (`cargo test --release --features gpu gpu::` on
   lavapipe) don't run. Suggested: `-D warnings` after a clean-up, the wasm target, and the
   lavapipe tests.
8. **No boundary on what building a scene may do** (pending a decision). Building a scene
   can write files and read any path, and the server and the browser build scenes from
   untrusted text. Suggested: a parse context with a restricted mode (no writes, no absolute
   or parent paths) that `serve` and the page use; the root of bug 1.
9. **Smaller** (each pending a decision): `material/legacy.rs` (Whitted) survives for tests'
   `FlatColor` (move `FlatColor` out, or keep it as test support); `participatingmedia.rs`
   (`Scene::air_medium`) and `volume.rs`/`volume/` look like two abstractions for media.

### Suggested order, if taken up

1. CI (architecture 7, 6): cheap, and guards the rest.
2. The server and the parse boundary (bug 1, architecture 8), and sample filtering (bug 2).
3. The remaining bugs, smallest first.
4. `PathContext` (architecture 1), the precondition for section 15's step 3.
5. The traits and the scene-file registry (architecture 2, 3), as files are touched.

### Open decisions

- Which of the above to take up, defer or drop.
- Whether `serve` stays local-only (and is fixed as bug 1 says) or is meant to be reachable
  from the deployed page, which needs the allowed origins decided.
- Whether a resumed render must be bit-identical (bugs 3, 6) or only statistically the same;
  the documentation promises the first.

## 29. Fluids: one solver for smoke, fog and water (December 2026)

Status: steps 1 to 3 built (`src/fluid/`, `procedural::smoke`) and step 5 begun; the rest is a
plan. Goal: whatever in a scene moves
as a fluid (smoke from a stack, fog draining down a valley, water in a channel) simulated by
one incompressible solver, fast enough to run at render time, its results handed to the
renderer as media or surfaces.

### Known: what exists

- The cumulus (`procedural::harris_cumulus`): Stam's stable fluids, Boussinesq, on a periodic
  MAC grid, with MacCormack advection, vorticity confinement, Smagorinsky diffusion and an
  exact FFT and tridiagonal projection. It was the only Navier-Stokes solver, written into the
  cloud's thermodynamics.
- Everything else that flows is drawn, not simulated: the cottage's smoke is an `expr` plume,
  lava lakes' plumes follow Briggs' plume rise, valley fog fills to a level, rivers follow
  hydraulics' closed forms, and the breaker is two-dimensional potential flow by boundary
  elements.
- The renderer takes a voxel grid of density as a medium (`volume::grid`: delta tracking with
  a majorant grid), which is how a simulation's smoke or fog will reach a picture.

### Done

1. **The flow, pulled out** (`src/fluid/`: `Field`, `Flow`, `pressure`): the grid, advection,
   confinement, eddy viscosity, forces and projection, shared; `CloudSimulation` keeps its
   thermodynamics and drives a `Flow`. Its state is unchanged bit for bit (the ignored
   `write_reference_state` writes a short simulation's state to compare across changes).
2. **Walls, open sides and solid cells** (`flow::Sides`, `Flow::set_solid`), and the
   projection around them by multigrid-preconditioned conjugate gradients
   (`pressure::Poisson`, after McAdams, Sifakis and Teran 2010): 7 to 12 iterations whatever
   the grid's size, 64³ in 0.06 s and 128³ in 0.35 s on four cores (`measure_projection`);
   deterministic whatever the threads.
3. **Smoke** (`"smoke"`, `procedural::smoke`): a source of heat and soot in a box of open air
   over the scene's solids, buoyancy from temperature, a wind kept at the sides; simulated to
   the scene's `time` and cached by key as the cumulus is; its soot handed to the renderer as a
   voxel-grid medium, its temperature as blackbody emission for fire. The grid alone leaves the
   plume laminar (spreading 0.03 a metre up); a Prandtl mixing length growing with the distance
   from the source makes it spread as Papanicolaou and List measured (0.11).

### Begun

5. **Speed**, first round: the multigrid's sweeps in place and fused with the restriction, two
   a level (half the iterations), scratch kept across a solve, small grids on one thread (128³
   projected 3.7 times faster); the paths traced through the flow shared by the fields stored
   at the same points, and by each point's two traces (the cumulus unchanged bit for bit); the
   smoke's steps two cells long (`courant`). A 20 s chimney on 64 x 80 x 32 cells: 77 s to
   21 s. Fields can be stored as f32 (`grid::Value`; the smoke's are, the cumulus keeps f64,
   whose θ of 300 K moves by 1e-5 K a step): half the memory and cache, but no faster on the
   CPU, whose arithmetic is f64 and isn't held up by memory at these sizes. Still to do: the
   first stage of each trace from the grid's own values rather than interpolated.
6. **The smoke on the GPU** (`fluid::gpu`, kernels in `shaders/fluid`): the whole step as
   compute kernels in f32 over buffers that stay on the device, the projection the CPU's
   multigrid-preconditioned conjugate gradients for a fixed six iterations, their dot products
   summed on the device in a fixed order, so only the fastest speed is read back each step.
   One step agrees with the CPU's to 2e-5 of the velocities, and the plumes stay together for
   seconds (`test_the_gpus_smoke_is_the_cpus`, `measure_gpu_against_cpu`); plain V-cycles as
   the solver, tried first, left the potential 1% off, which drained the wind out of the box.
   `"device"` chooses (`auto`: a hardware GPU if there is one). Measured so far only on
   lavapipe, a software Vulkan on four cores: 200 ms a step on 64 x 80 x 32 cells against the
   CPU's 99 ms; a real GPU still to be measured (550 kernels a step, most of them the
   V-cycles' sweeps of small grids, so launches may cost more there than the arithmetic). The cumulus (periodic across, f64) stays on the CPU.

### Next

4. **Fog that drains**: cold air over the landscape's ground (solid below the surface),
   heavier than the air above, flowing downhill and pooling, its saturation and droplets as
   `boundary_layer`'s; the `valley_fog` object's pools then found by simulation rather than
   filled to a level.
5. **Speed**, the rest: the GPU's step measured on real GPUs, and the bar, a 128³ step in
   well under a second, checked there; the cumulus's periodic box on the GPU (an FFT, or the
   same conjugate gradients with wrapped links).
6. **Water**: a free surface, a level set or FLIP particles (Zhu and Bridson 2005) with the
   cells above the surface open, for water in channels, over weirs and down falls where the
   heightfields of section 24 can't go. A narrow band of FLIP about the surface keeps it
   affordable (Ferstl et al. 2016).

### Open questions

- Smoke simulates on the GPU when there is one, at scene load, cached; fog likely the same.
- Saved simulations resume identically only if they keep the projection's potential
  (`Flow::potential`), which iterative solves start from.


## 30. Fire: flames that move and light the scene (December 2026)

Goal: fire (a candle, a campfire, a hearth, burning brush) that is animation ready (any frame
from its time alone, flicker coherent between frames, motion blur from the shutter), casts
realistic light on what is around it (flickering, soft, physically bright on the sun's scale as
lightning and lava are), and is cheap enough to sit in a scene that is mostly something else.

### Known (what there is)

- Emitting media (`volume::emission`): a colour or blackbody radiation at a temperature, from a
  constant or a grid (`"emission": {"temperature": "fire.vol"}`), Planck's law in brightness as
  well as colour, but normalised to a given luminance at the hottest (`scale`).
- Emission is counted only where delta tracking makes a real collision, as (1 - α) L_e
  (`VolumeMaterial::scatter`). A flame is optically thin (σ_t of order 1/m or less), so almost no
  ray through it collides: the flame is speckled, and a surface beside it is lit only by
  BSDF-sampled rays that happen to collide in it. Nothing samples the fire as a light. This is
  the main gap.
- Grid media with a majorant grid and DDA (`volume::grid`), chromatic media (`"sigma_a"` per
  channel, `volume::chromatic`), the light BVH (`light_bvh`, pbrt's), point lights with a cosine
  profile standing in for a glowing area (the eruption's lakes, `ActiveLava::lights`), equi-angular
  sampling with MIS against collisions (`volume::mis_weights`), a stable-fluids solver with
  buoyancy (`harris_cumulus`), per-sample time for motion blur (`motion::time`), `"time"` on
  animated objects and `scripts/animate.py`.
- The kernels and GPU don't carry grid media or emitting media; such a scene is the host's.

### Reading

Modelling flames:
- D. Q. Nguyen, R. Fedkiw, H. W. Jensen, "Physically Based Modeling and Animation of Fire",
  SIGGRAPH 2002: a level set for the blue reaction zone (the thin core, from the excited radicals'
  lines), hot products advected and cooled, soot as a blackbody; the reference model of a flame's
  structure and colour.
- A. Lamorlette, N. Foster, "Structural Modeling of Flames for a Production Environment",
  SIGGRAPH 2002 (Shrek): procedural flames for animation. Each flame a B-spline spine whose
  control points are carried by a wind field and buoyancy and resampled; a profile swept about
  it into a volume; stochastic flicker and buoyant diffusion; Kolmogorov-spectrum noise for detail;
  procedures for spread, separation and merging. Directable and needs no simulation state.
- K. Perlin, F. Neyret, "Flow Noise", SIGGRAPH 2001 sketch, and F. Neyret, "Advected Textures",
  SCA 2003: noise that swirls and is carried with a flow without stretching without bound (two
  phases regenerated in turn, as `harris_cumulus`'s wavelet turbulence already does).
- A. R. Fuller et al., "Real-time Procedural Volumetric Fire", I3D 2007 (unverified): spine
  curves plus noise, the same idea at interactive rates.
- C. Horvath, W. Geiger, "Directable, High-Resolution Simulation of Fire on the GPU", SIGGRAPH
  2009 (unverified): coarse 3D simulation, detail by 2D slices; the production compromise.

Rendering flames:
- V. Pegoraro, S. G. Parker, "Physically-Based Realistic Fire Rendering", Eurographics Workshop
  on Natural Phenomena 2006: spectral emission and absorption of soot and of species with line
  spectra, refraction in the hot air, and tone mapping for the eye's adaptation.
- Soot is a small-particle absorber, κ_λ ≈ C f_v / λ (Hottel and Broughton; C about 7, f_v the
  soot volume fraction, 1e-7 to 1e-6 in a wood or candle flame), so a flame's emission
  κ_λ B_λ(T) is absolute: no `scale` needed, and its colour is a little bluer than the
  blackbody's at the same temperature. Scattering by soot is negligible; smoke above scatters.

Sampling the emission (the light along camera rays, and the fire as a light):
- F. Simon, J. Hanika, T. Zirr, C. Dachsbacher, "Line Integration for Rendering Heterogeneous
  Emissive Volumes", EGSR 2017: emission gathered along whole segments rather than at vertices,
  for both continuing paths and next-event estimation, and forward NEE (segment lengths sampled
  by transmittance). Much lower variance in thin media; worse in dense ones.
- W.-F. W. Huang, P. Kutz, Y. K. Li, M. J.-Y. Chiang, "Unbiased Emission and Scattering
  Importance Sampling For Heterogeneous Volumes", SIGGRAPH 2021 talk (Disney): distances along a
  ray sampled in proportion to emission (and to scattering) with tabulated bounds, kept unbiased;
  fire is their motivating case. Also gives the pdf of an NEE sample of an emitting volume, which
  MIS needs.
- A. Conty Estevez, C. Kulla, "Importance Sampling of Many Lights with Adaptive Tree Splitting",
  HPG 2018: the light BVH (ours already), into which an emitting volume's cells go as lights.
- Disney's cache points (SIGGRAPH 2024) and RenderMan's emissive-volume lights do the same in
  production: the volume's emission is a light the light sampler chooses among the others.

### Design

Three parts, each useful alone, in the order that gets light onto the scene soonest.

1. **The fire as a light (next-event estimation).** When an emitting medium is built (for a
   frame's time), tabulate its emitted power over coarse cells, the majorant grid's 16³ or finer:
   Φ = 4π ∫ σ_a L_e dV per cell (its luminance for choosing; spectral weight at evaluation). The
   non-empty cells are lights in the light BVH (`LightBounds` with a cell's box and power), so a
   vertex chooses the fire among other lights by importance as it does now, and nearer cells of a
   big fire more often. A chosen cell gives a point by the finer grid's emission within it (or
   uniformly, then weight by σ_a L_e / its bound), whose shadow ray carries the transmittance
   through the fire's own soot and smoke and everything else (ratio tracking, already there).
   The sample's pdf in volume measure is P(cell) p(x | cell); for MIS with a path that reaches
   the fire by its own direction, the path's emission along its segment is weighted point by
   point against that pdf converted to the segment's measure (Huang et al.), as
   `volume::mis_weights` weighs equi-angular samples against collisions. Flicker follows from the
   power table being rebuilt each frame from the field at its time.

   Cheaper, biased fallback (for previews and far fires, and the kernels before they have volume
   lights): collapse the cells into a handful of point lights by k-means on power (the eruption's
   approach), with the flame's soft shadows lost.

2. **The flame seen (emission along rays).** Replace the collision estimator with the line
   integral along each segment through the medium (Simon et al.): ratio-tracking steps under the
   majorant, accumulating σ_a L_e T, so a flame seen by the camera is smooth at a few samples;
   or sample distances by emission (Huang et al.) where the flame is thick. Keep the collision
   estimator for dense media, which emit through their surface.

3. **The flame itself.** `"fire"`: a procedural flame field of time, after Lamorlette and Foster:
   sources (points, lines, a mesh's faces: wick, logs, a burning edge), spines rising from them
   carried by buoyancy, a `wind` and a curl-noise turbulence of Kolmogorov's spectrum, their
   flicker the standing pulsation of buoyant flames (about 1.5/√D Hz for a fire D metres across;
   Cetegen and Ahmed); about each spine a profile of temperature (reaction zone at the base, the
   hottest soot above, cooling to smoke at the tip) and soot volume fraction, broken up by flow
   noise advected along the spine (Neyret's two phases, so any time can be evaluated directly).
   At build it is baked for the frame's time onto a grid (temperature, soot, smoke), the same
   grid code as `.vol` files, so its evaluation cost is paid once per frame and tracking uses the
   majorant grid; motion blur by baking the shutter's two ends and interpolating per sample's
   time. Emission κ_λ B_λ(T) from soot (absolute, on the sun's scale like lightning), the blue
   base by the CH and C₂ band heads (431 and 516 nm) in spectral mode, smoke scattering above.

   Later and optional: a combustion simulation on `harris_cumulus`'s solver (fuel, temperature,
   soot; burn rate, heat release, buoyancy, as Nguyen et al. and production pyro solvers), cached
   frame by frame, rendered by the same grid. Heat shimmer (Pegoraro and Parker's refraction) is a
   separate, costly effect: leave until asked.

Performance: a baked grid of 64×128×64 at a campfire is a few million evaluations, tens of
milliseconds on all cores; a few hundred to a few thousand cell lights in the BVH; shadow rays
through the flame's thin soot cost a few majorant steps. Most of the cost is what any light adds.

The kernels and the GPU: grid media and volume-cell lights in the kernels are their own step
(a cell light is a box with an emission table, sampled as an area light is), after the CPU's is
right; until then a fire scene is the host's, or uses the point-light fallback.

### Steps

1. Emission's absolute form: `"soot"` with κ_λ = C f_v / λ and Planck's law unnormalised,
   lit on the sun's scale; test a uniform slab's radiance against κ B L for a thin slab and B
   for a thick one.
2. Volume-cell lights in the light BVH, NEE from surfaces and from media, MIS with the path's own
   emission; tests: a uniform glowing box lights a plane as the analytic integral, and the
   estimate's variance falls by orders against BSDF sampling alone.
3. Line-integrated emission along camera and path segments; test against the collision
   estimator's mean.
4. `"fire"`: spines, profiles, noise, bake per time, motion blur; a campfire on logs in
   `demo/scenes/stress-test.json`, and a candle; an animation through `scripts/animate.py`
   checked for frame-to-frame coherence.
5. The point-light fallback; then the kernels.

### Questions

- Procedural flames first (any frame alone, directable), or a combustion simulation first (more
  physical, needs frames simulated in order and cached)? The plan assumes procedural.
- Which fires matter most: a candle or hearth lighting a room, a campfire at night, a burning
  hillside? The last wants many sources and the point-light fallback far off.

### Done (December 2026)

- Step 1: `VolumeEmission::absolute` and `absolute_soot` (Planck's law unnormalised, on the sun's
  scale; soot's 1/λ tilt), `"emission": {"absolute": true}`; σ_a ≈ 4.9 f_v / λ
  (`fire::soot_absorption`, Dalzell and Sarofim's index).
- Step 2: `volume::light::VolumeLight`, every glowing volume a light unless `"light": false`;
  collisions weighted by the power heuristic against it. Tested: the wavefront, the path tracer
  and the medium unsampled agree tile by tile, and doubling the collisions' emission fails the
  test. On a campfire scene at 16 samples, the ground and stones are lit smoothly where the
  collisions alone gave fireflies (1.6 s against 1.1 s at 480×320). Cells are chosen by a
  light BVH over them (power over distance): chosen by power alone, a point inside a thick
  scattering glow rarely took the bright cells beside it and weighed them heavily when it did,
  so estimates there were heavy-tailed (±4% between seeds at 2M samples, now within 2%).
- Step 4: `"fire"`, styles campfire and candle; a campfire in `stress-test.json` beside the
  grid plume, which is now a light too. A 24-frame second at 320×214, 24 samples: 1.4 s a frame,
  the bake included.

Left: step 3 (line-integrated emission for what the camera sees), motion blur within a frame,
smoke, the blue base, the kernels and GPU, lights for media filling shapes.

### The simulated flame (December 2026)

Measured against a photograph of a wood fire, the procedural flames were far off: real flames
are thin curved sheets (hollow, holed, bright at their edges seen edge-on) whose tips curl, rising
from the wood itself, against embers. Read since: Nguyen, Fedkiw and Jensen 2002 (the reaction
surface, expansion across it); Hong, Shinar and Fedkiw 2007 (wrinkled fronts); Horvath and Geiger
2009 (coarse simulation refined on camera-facing slices, ILM); Nielsen, Bojsen-Hansen, Stamatelos
and Bridson 2022 and Nielsen and Bridson 2025 (soot formed and oxidised; ragged tips as erosion);
Hasinoff and Kutulakos 2007 (fires reconstructed from photos are best fit by density sheets);
Jamriška et al. 2015 (appearance transfer, 2D); Pirk et al. 2017 and FlameForge 2024 (wood burning).

Done: `procedural::combustion`, fuel from burning patches on the logs reacting with oxygen (fast,
so in a sheet), soot formed in hot fuel and burned in hot oxygen, expansion as (1/T) DT/Dt imposed
by the projection, buoyancy, vorticity confinement, drag and sub-grid entrainment, a sponge at the
sides and top; periodic Fourier projection open at the top. A campfire's `"model"` is now
`"simulated"`. Found on the way: without entrainment the fuel never burns out and the column fills
the domain; without drag the plume runs away (20 m/s; McCaffrey's ~5 m/s at the flames' tips);
at 2 cm cells the tongues are a cell or two across and render as haze, at 1 cm they lick and break
(18 minutes a simulated second on four cores).

Then (December 2026): step 3, the emission's line integral (`VolumeLight::along`), which took
the grain from the campfire (high-frequency noise four times less for twice the time); and the
fuel bed (`procedural::fuel_bed`): the simulation's logs drawn, charred where the fire reaches,
cracked into glowing alligator blocks, ash on top, bark beyond.

Then sub-grid detail (Kim et al.'s wavelet turbulence on texture coordinates carried with the
gas, `"detail"`), and the coarse grid calibrated to the fine one (`flame_height`: entrainment and
soot formation as powers of the cell's size, so 2 cm flames are 1 cm's height and brightness).
Found: 2 cm with detail is still a smooth wall of flame; the tongues and gaps between them are
1 cm's own, which detail at the grid's scale doesn't make. So 2 cm is a draft, 1 cm the frame.

Then the flow against measurements (`turbulence_statistics`): its eddies were as strong as the
rise and its spectrum near -5/3 down to 4 cells, but the gas rose at half McCaffrey's speeds near
the logs (0.8 against 2.6 m/s at 0.15 m), held back by buoyancy at 0.4 and drag everywhere. Now
buoyancy 0.7 and no drag (2.9, 4.2, 5.3 m/s at 0.15, 0.3, 0.5 m, against 2.6, 3.7, 3.8), soot
formation 33 for the same light (light is linear in it: the soot doesn't move the gas). Found
on the way (`flow_structure`): in the periodic domain, what the plume lifts came down its axis
at 2 m/s and, with the faster rise, spread the flames over the ground; so the domain's sides now
give off the air the plume draws in at each height (`Combustion::far_field`).

Then the reaction's own light: chemiluminescence (CH*, C₂*, CO₂*) from the simulation's heat
release (`Combustion::heat_release`, `flame_bands`, `VolumeEmission::flame`), the blue at the
flames' base; its absolute share an estimate, and the simulation's heat release found to be about
five times a real campfire's (`SIMULATED_HEAT`).

Then the energy (`energy_budget`): the five times was the fuel, blown in at about 80 l/s, twenty
times a campfire's, which sub-grid entrainment, buoyancy at 0.7 and `SIMULATED_HEAT` had been
hiding. Now the wood gives off vapour at a flux (`blowing`, 1.5 cm/s, Babrauskas' ~10 g/m²s),
with full buoyancy and no entrainment: 33 kW released, McCaffrey's rise; then 3 cm/s, wood's
full flux, ~60 kW, for fuller flames. The budget then showed
the plume carrying several times what was released, gained above the flames: temperature
interpolated by volume makes heat where hot and cold mix; heat is now advected as the density
deficit 1 - T_a/T, which mixes by volume at constant pressure. Left: ~40 kW from the bed's hot
cells (as glowing char's, plausibly) and ~30 kW still gained by advection near the bed. The
soot glows five times brighter; scenes lower their exposure rather than cutting its formation,
which left the blue as a haze.

Next: the 1 cm simulation faster (18 minutes a simulated second on four cores; f32 fields, fused
traces, fewer projections); the logs' glow sampled as a light and their cracks in relief; tuning
against photographs; an animation.
