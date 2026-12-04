# Fire

Flames that move and light what is around them: a procedural flame field of time
(`src/procedural/fire.rs`), drawn as a glowing medium (`src/volume/emission.rs`) that is
sampled as a light (`src/volume/light.rs`). The plan and reading are in `plan.md`, section 28.

```json
{ "type": "fire", "position": [0, 0, 0], "style": "campfire", "time": 0.25 }
{ "type": "fire", "position": [0, 0.2, 0], "style": "candle" }
```

## The flames

A campfire is simulated (`"model": "simulated"`, the default; `src/procedural/combustion.rs`);
a candle, and any fire with `"model": "procedural"`, is shaped by noise (below).

### Simulated

Fuel vapour leaves the logs (two crossed, one across them, embers between, sized by `radius`)
from burning patches that wander over the wood, and reacts with the air where they meet: a fast
reaction, so the flame is a sheet about the fuel, as real diffusion flames are (Nguyen, Fedkiw
and Jensen, SIGGRAPH 2002). Soot forms in hot fuel and burns where hot air reaches it, so the
flames' tips end raggedly; what cools first leaves as smoke. The heat lifts the gas and expands
it; vorticity confinement keeps the eddies the grid would lose, and air too fine for the grid
mixes in (entrainment), so the flames end at a campfire's height.

It is simulated on a 1.28 m cube of 1 cm cells for a campfire (`resolution` 256, twice the
cells across): coarser grids smear the tongues into a haze. On four cores that is about 18
minutes per simulated second: 20 minutes to settle (the fire burns 2 s before its time 0), then
about 45 s per frame at 24 frames a second. With `"cache"`, each frame's state is kept and the
next frame continues from it, so render an animation's frames in order. The simulation is
deterministic: the same parameters give the same flames on any machine.

`RAYS_FIRE_LOOK=out.png cargo test --release look_at_the_simulation -- --ignored` draws the
simulation from the front at several times, without rendering (`RAYS_FIRE_PARAMS` overrides
its parameters, as `{"entrainment": 4}`).

### Procedural

After Lamorlette and Foster ("Structural Modeling of Flames for a Production Environment",
SIGGRAPH 2002): nothing is simulated, so a frame follows from its `time` alone. Animate by
stepping `time` (`scripts/animate.py` does), render frames in any order, on any machine.

- **Tongues** (a dozen for a campfire) rise from seeded points on the fuel bed (`radius`), each
  about a spine that leans with the `wind` (by the time the gas takes to rise) and wanders more
  higher up. Air drawn in at the base pushes them together, so they merge into a spire. A
  turbulent tongue is widest at its roots and drawn to a point; a candle's is a teardrop.
- **Flicker** is the puffing of buoyant flames, at Cetegen and Ahmed's f ≈ 1.5 / √D Hz for a bed
  D metres across: each tongue's height pulses at f, and necks and bulges travel up it at the
  gas's speed √(g H), so blobs break off its tip.
- **Turbulence**: large eddies, stretched upwards, sway and lick the flame sideways; small ones
  break its edge, more higher up, so the upper flame shreds into licks while the base stays
  whole. The noise rises with the gas, so the wrinkles climb the flame. Edges are sharp.
- **Soot and temperature**: no soot at the very base; more as the gas rises, burning out above.
  Hottest deep in the flames low down (yellow-white), cooler at the edges and up to the tips
  (orange to red).

To tune the procedural shape without rendering, `RAYS_FIRE_LOOK=out.png cargo test --release
look_at_the_flames -- --ignored` draws the baked flames at several times.

The renderer's default camera has a wide aperture (0.2 m); for a fire a metre or two away set
`"aperture"` to a few millimetres, or the flames are blurred.

The field is baked onto two grids over the fire's box (`resolution` voxels up it): soot volume
fraction and temperature, so the noise is paid for once a frame (a campfire at 128 voxels: a
fraction of a second on all cores).

## How bright

Soot absorbs as small particles do, σ_a ≈ 4.9 f_v / λ (Rayleigh's limit for soot's index
1.57 - 0.56i; `soot_absorption`), and by Kirchhoff's law emits σ_a B(λ, T): Planck's law itself,
not normalised, on the scale of the scene's sun like lightning and lava
(`VolumeEmission::absolute_soot`; `sun_intensity` is set from the scene's sun, 1.27·10⁵ lux per
unit). Its emission is tilted by 550 nm / λ to match the absorption, a little bluer than a
blackbody. With the defaults a candle's flame is about 10⁴ cd/m², as real ones are, and a scene
lit by fire alone needs a night exposure (`"output": {"exposure": 100}` or so).

Any volume can glow this way: `"emission": {"temperature": ..., "absolute": true}`.

## Lighting the scene

A flame is optically thin, so few rays through it collide there, and the medium's emission was
counted only at collisions: what it lit was lit by the rare path that wandered into it, as
fireflies. Now every glowing volume (unless `"light": false`) is also a light the integrators
sample, as production renderers do (Huang, Kutz, Li and Chiang, "Unbiased Emission and
Scattering Importance Sampling For Heterogeneous Volumes", SIGGRAPH 2021 talks):

- At build, its box is divided into about 32,000 cells and σ_a L_e integrated over each on a
  lattice: how much each emits. The cells that emit are lights in a light BVH (pbrt's,
  `src/light_bvh.rs`), so a point chooses among them by power over distance: from inside a
  thick glowing medium the bright cells beside it, not only the brightest far off. 2% of
  samples are uniform over the box, so a cell the lattice missed is still sampled. A point
  near a cell samples it by direction, then along the chord, so 1/d² has no spike.
- A sample is a point y in the volume with density p(y); its light at x is
  T σ_a L_e f / (p d²). That is an area light's estimate with σ_a L_e as the emission and p d² as
  the density per steradian, so the volume is a shape that samples itself
  (`Geometry::sample_from`) and every integrator samples it as it does lightning: the path
  tracer, the kernels on the CPU (`HostShapes::sample_light`).
- A path that reaches the medium by its own direction still counts its emission at a collision,
  weighted by the power heuristic against the light's density there (`light::set_weight`,
  `collision_weight`): the counterpart of the light sample's weight, so the two count the
  emission once (`test_a_glowing_medium_lights_as_its_collisions_do`: the wavefront, the path
  tracer and the medium unsampled agree).

## Not yet

- The flame as the camera sees it is still the collision estimator's: fine at a few dozen
  samples, but a line integral of the emission along each segment (Simon, Hanika, Zirr and
  Dachsbacher, EGSR 2017) would make thin flames smooth sooner.
- The GPU: glowing media and lights that sample themselves are the CPU's.
- Motion blur within a frame (bake the shutter's two ends and interpolate), smoke above the
  flames, the blue base's CH and C₂ bands, embers and sparks, heat shimmer.
- A glowing medium filling a `shape` isn't sampled as a light.
