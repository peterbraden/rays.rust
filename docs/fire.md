# Fire

Flames that move and light what is around them: a procedural flame field of time
(`src/procedural/fire.rs`), drawn as a glowing medium (`src/volume/emission.rs`) that is
sampled as a light (`src/volume/light.rs`). The plan and reading are in `plan.md`, section 30.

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
it; vorticity confinement keeps the eddies the grid would lose.

The fuel leaves the wood at a measured flux: burning wood gives off about 10 g of volatiles a
square metre a second (Babrauskas, "Ignition Handbook"), about 3 cm/s of hot vapour; `blowing`
is that, 3 cm/s, over the patches flaming at once. That releases about 60 kW (30 kW at half
the flux, with flames 10% shorter), Heskestad's power for flames somewhat taller than these (his 0.235 Q^0.4 - 1.02 D gives 22 kW for 0.3 m over a 0.5 m
bed; flame heights here are where 90% of the light lies below, not his intermittency). An
earlier version blew in fuel at a fixed rate into each cell, about 80 l/s, twenty times a
campfire's, and needed sub-grid entrainment, weakened buoyancy and its reaction's light taken
at a fifth to look right; none of that is left.

Energy is accounted for (`energy_budget`, an ignored test: heat released, brought in with the
fuel, radiated, removed by the sponge, and what the advection gains, with the heat carried up
through levels of the plume). It found the plume carrying several times the heat released,
growing with height above the flames: temperature interpolated by volume weighs light hot gas
as much as dense cold, so the advection's smoothing made heat. Gas mixing at constant pressure
keeps its volume and enthalpy, and the quantity that mixes by volume is the density deficit
1 - T_a/T (ρ c_p ΔT per volume is ρ_a c_p T_a times it), so the heat is advected as that.
Now the budget closes: about 100 kW rises through the plume, the 45 kW the flames release plus
40 kW from the bed (the vapour leaves the wood at the embers' temperature and the embers heat
the air over them, as burning char does; char holds about a third of wood's heat) and 30 kW the
advection still gains near the bed, less 15 kW radiated. The soot, no longer cooled by mixing
that made heat, glows about five times brighter; its formation is left as it was (it is not a
measured rate) and the scene's exposure takes the brighter fire: cutting the soot instead left
the reaction's blue five times stronger beside it, a haze over the logs.

The gases have the same trouble: fuel, oxygen and soot carried as shares by volume are mixed by
volume too, and equal volumes of vapour at 1000 K and air at 290 K mixed to 450 K and half fuel,
2.2 times the fuel they held. So each is carried as its share times the gas's density, 1 - q
(q the heat's density deficit), and divided by the carried density after: mass mixed by
volume, which is what mixing at constant pressure keeps. Little changed for the campfire on
2 cm cells (58 kW released then, 51 kW now, its light a tenth less and its flames a centimetre
taller), but about a burning shape on fine cells the vapour leaving the wall meets cold air at
every step, and a ball on 6 mm cells had released nearly four times its fuel's heat.

The gas rises as fast as in measured fire plumes: McCaffrey's centreline speeds for a fire of
about 30 kW are 2.6, 3.7 and 3.8 m/s at 0.15, 0.3 and 0.5 m, and the simulation's fastest tenth
of its hot gas rises at 2.8, 4.7 and 6.3 m/s on 2 cm cells (`flame_height` prints them). Its eddies are about
as strong as the rise (rms of the velocity in the flames about 1 m/s), with a spectrum near
Kolmogorov's -5/3 down to eddies about 4 cells across (`turbulence_statistics`, an ignored
test, measures a saved state). Buoyancy is the hot gas's full lift, with no drag: an
earlier 0.4 with drag everywhere halved the rise near the logs, so that the tongues churned in
place instead of being stretched up. The domain is periodic across the ground, so the air the
plume lifts would have to come down again inside it, down the fire's axis (`flow_structure`
found 2 m/s downdrafts there, which spread the flames over the ground once the rise was
faster); instead its sides give off air at each height as fast as the plume's upward flux grows
there (`Combustion::far_field`), as a real fire draws its air from far off.

It is simulated on a 1.28 m cube of 1 cm cells for a campfire (`resolution` 256, twice the
cells across): coarser grids smear the tongues into a haze. On four cores that is about 18
minutes per simulated second: 20 minutes to settle (the fire burns 2 s before its time 0), then
about 45 s per frame at 24 frames a second. With `"cache"`, each frame's state is kept and the
next frame continues from it, so render an animation's frames in order. The simulation is
deterministic: the same parameters give the same flames on any machine.

A coarser grid is a quick draft: `"resolution": 128` (2 cm cells) settles in about a minute
and takes a few seconds a frame. Its flames are as bright as at 1 cm (`flame_height`, an
ignored test, measures the height below which 90% of the light lies, averaged over a second:
0.23 m at 1 cm and 0.25 m at 2 cm), but it draws them as a smooth wall of flame, without 1 cm's
separate tongues and dark gaps between them.

The soot glows, forms and burns at the temperature of the pockets of gas it is in, not its cell's
mean (`Combustion::soot_temperatures`, `CombustionParams::subgrid_temperature`): a cell at the
flame's edge holds hot burning pockets beside cool air. Each cell's mixture fraction Z, the share of
its gas that came from the fuel, (s f - o + 1) / (s + 1), has a presumed β distribution whose
variance is the larger of the resolved gradient's across the cell, Δ²|∇Z|²/12, and what unburned
fuel and oxygen side by side say of the mixing; each pocket is at its Burke-Schumann temperature,
scaled so their mean is the cell's, and the soot lies in the rich pockets hot enough to form it
(Peters, "Turbulent Combustion", ch. 3). On the campfire's 2 cm cells the glowing soot is at about
1,850 K in cells averaging about 860 K; at the cells' mean it glowed at about 1,400 K, dim and red,
under a dark haze. The drawn soot fades out below 700 to 1,000 K by the same temperature.

The soot radiates its heat: each fuel's soot has a volume fraction for the simulation's relative 1
(`Burns::soot_volume`, `"soot_volume"` in a `"fuel_type"`), and at it the soot's thermal emission
(4 κ_P σ T⁴, the Planck mean of soot's c f_v / λ being 3.83 c f_v T / C₂, Modest ch. 11;
`soot_emission`) is taken from its cell's heat each step, so the share of the heat radiated is the
simulation's own (`Combustion::radiated_share`, printed by `profile_of_a_scene`), as are the
flames' temperatures. Wood's 5 × 10⁻⁸ makes the campfire radiate 0.33 of its heat on 2 cm cells and
0.27 on 4 cm (measured fires this size give off 0.2 to 0.4, Tewarson in the SFPE Handbook): about
the same on either grid, as the radiation cools the pockets that form soot. Before the soot drew its
heat from the gas, its formation alone set its light, which changed ninefold for cells twice as
coarse, so the renderer scaled it to radiate a set share. Its peaks are about 0.1 ppm, below the
1 ppm measured in wood's flames: at that the grid's soot, smeared over cells far larger than the
sheets it forms in, radiated the gas down to 1,000 K in a twentieth of a second and put the fire
out. Counted as if thin; the campfire's flames are, an optical depth of about 0.3 across.

`"detail"` draws the flames that many times finer than the simulation's cells, synthesising the
turbulence between (`Combustion::detailed_grids`, after Kim, Thürey, James and Gross's wavelet
turbulence): each fine cell reads the soot and temperature from a point displaced by noise in
octaves below the cell's size, each by its own size, where the gas churns below the grid
(Smagorinsky's eddy viscosity). The noise is read at texture coordinates the simulation carries
with the gas, renewed in turn every 0.12 s, so the detail rises with the flames. It frays the
flames' edges; it can't make tongues a coarse grid never had.

The grids are interpolated by quadratic B-splines (`Grid::smooth`), not trilinearly: a hot
cell's light is steep in its temperature, and trilinear interpolation's level sets about a
lone peak are drawn out along the axes, so at high resolution each hot cell glinted as a cross
and the flames' edges followed the cells. The spline is round and smooth, softening the flames
by about a cell; `"detail": 2` gives them back structure finer than the cells. Its finer grids
read the simulation by the same spline (`Field::sample_smooth`): read trilinearly they kept its
creases along every cell's faces, and close up the flames were blocks a cell across with soft
insides, like a JPEG's. What is left close up is the simulation's own resolution: at 1600
pixels across, a 1 cm cell is 16 of them. `"detail": 4` (eddies displacing the flames by twice their size,
`DETAIL_STRENGTH`) breaks their edges into wisps finer than that, at about a minute's build
and 2.3 GB. `"warp"` (in cells) reads the grids where noise
displaces each point, drawn out upwards and rising with the gas, for wisps below the cells,
at about 2.5 times the render time.

`RAYS_FIRE_LOOK=out.png cargo test --release look_at_the_simulation -- --ignored` draws the
simulation from the front at several times, without rendering (`RAYS_FIRE_PARAMS` overrides
its parameters, as `{"blowing": 0.02}`).

#### Any shape as the fuel

`"fuel"` makes any closed shape the fuel instead of the logs, a geometry's name or one
written inline (`{"type": "fire", "fuel": "ball"}`, the ball drawn as an object of its own
in char): the fire fits itself over it, its grid tall enough to hold it with the flames
above. Its surface is found from the share of each cell inside it (by 4³ points), whose
gradient gives each cell beside it the surface's area there and its normal, so a curved
surface burns smoothly rather than in rings where it crosses the cells' layers
(`Fuel::sources`).

The shape is a wall to the gas, as wood is: the projection keeps the flow out of it by
conjugate gradients, the open grid's FFT solve as its preconditioner, converging in a few
iterations (`Combustion::project_walled`). Its surface gives off vapour as far as it is lit
(`flame_driven`): a fifth of wood's rate before, and lit by the heat reaching it, staying
lit for two seconds after the flame has gone, as its char glows and the heat soaks into the
wood (a burning surface's mass loss is the heat reaching it over the heat to gasify it,
Drysdale ch. 5; on a large fuel its own radiation keeps it burning where cold air sweeps the
flame off). That heat is convection at 20 W/m²K and radiation from a thin flame of emissivity
0.1 from the mean temperature of the gas within 3 cm of the surface (or two cells, if they are
larger), averaged by its density deficit as the gas is mixed; wood burns fully at 18 kW/m²
(10 g/m²s at 1.8 MJ/kg, Tewarson in the SFPE Handbook) (`wall_flux`, `flame_layer`). Lit by
whether flame is in the nearest cell, as it was, the ball released 15, 22 and 33 kW on cells of
2.5, 1.2 and 0.6 cm, the share of its surface lit 5, 20 and 58%; lit by the layer's flux, 15,
20 and 21 kW, the finer two agreeing (8, 15 and 25% lit), and the heat released still the fuel's
worth on each grid. The surface's own temperature was taken as the vapour's, 1000 K, so that a
thin flame over the ball's upper flanks (its layer about 740 K, its hottest gas 1,250 K) passed
it no heat and only the top caught; a burning wood surface stays near its ignition temperature,
about 620 K (Drysdale ch. 6 and 7), the heat reaching it going into gasifying the wood below
(`Burns::wood`). Now the ball releases 23 kW on 2.5 cm cells and 24 kW on 1.2 cm, 27 and 29% of
its surface lit: a cap of flame on its top. Started alight all over, it goes out on its sides
within a few seconds and settles to the same cap, as it should: a lone piece of wood doesn't
keep flaming on its sides, its own flames giving back too little heat for the cold air drawn up
past them (Drysdale; wood burns steadily where pieces heat each other, as a campfire's logs do).
Given off everywhere at once regardless, the vapour had wrapped the ball in a fuel-rich shroud
that burnt to black smoke.

What the shape is made of is `"fuel_type"` (`Burns`): how fast it gives off fuel flaming in full,
the heat that gasifies it, the heat its fuel releases, its surface's temperature as it burns and
its smoke yield. `"wood"` is the default; `"paraffin"` is a surface soaked in paraffin
(kerosene), burning as a pool its size does (Babrauskas's 0.039 kg/(m² s) (1 - e^(-3.5 D)),
0.67 MJ/kg to gasify, 43.2 MJ/kg released; boiling at about 450 K; 0.042 of it smoke): each
watt reaching it gasifies 2.7 times the fuel wood's does, releasing 3.5 times the heat, so its
flames keep its sides burning, and a 40 cm ball burns over its whole upper half, 155 kW on 2.5 cm
cells, flames two metres tall. The vapour given off is wood's scaled by the heat released, and the
domain is made tall enough for Heskestad's flame height for the shape's upper half burning; or
give the numbers (`{"burning_rate", "heat_of_gasification", "heat_of_combustion",
"surface_temperature", "smoke_yield"}`, wood's where not given).

Walls were hard on advection's bookkeeping. The cells inside the fuel were a false edge to
interpolation, and MacCormack's sharper flow made fuel beside them, a ball releasing twice the
heat its fuel held; carrying the velocities plainly kept the fuel to a tenth or so, but smoothed
the flow so much that a ball's plume rose as a laminar jet, hardly mixing with the air: 1,500 K
two metres up, at 12 m/s, where Heskestad's plume is about 200 K and 4 m/s. So the gas is now
carried as finite volumes (`Combustion::transport`): each cell's density and species change only
by what crosses its faces, the faces into the fuel and the ground closed, so nothing is made or
lost however sharp the flow, and a uniform mixture stays uniform. The gas's density goes by its
mass flux and each species by that flux times its share at the face (MUSCL faces with van Leer's
limiter, over Heun's steps of at most 0.8 of a cell); the reaction has already heated the gas in
place, which set the flow's divergence, so each cell's expansion is taken back out of it, the
mass the heat pushed out being in the fluxes to its neighbours. The projection turns the wind
aside at the fuel's faces too, so it doesn't pile into them. With the scalars conserved, the
velocities are carried by MacCormack's method away from the walls, and the plume moves.

Eddies finer than the grid mix too (`Combustion::mix`), as a large-eddy simulation models them:
momentum diffused by Smagorinsky's eddy viscosity, (0.17 Δ)² |S| from the resolved strain, and
heat and the species by it over a turbulent Schmidt number of 0.5, each face's flux weighted by
the gas's density so they too are kept (at constant pressure ρT is constant, so heat is kept as
ρT's flux), the heat's change expanding the gas as the reaction's does. It changes little: a
campfire at 2 cm burns 51 kW either way with its light's 90% below 0.34 m rather than 0.31 m and
the same rise (4.1 m/s at 0.5 m against McCaffrey's 4.2), and a paraffin ball's plume at 2.5 cm
is cooler only near the domain's top (600 K above ambient at 2.4 m, from 970 K, fluctuating
more), still 1,100 K and at 12 m/s below 2 m. The grid already resolves most of the mixing
(D*/Δ is about 19 there); what keeps that plume hot is its flame running about twice
Heskestad's height. `CombustionParams::subgrid` scales it (0 for none).

That was the projection. It took the gas's density as uniform, solving ∇²φ = ∇·u, so the
pressure that draws air in towards a fire's base pushed the heavy cold air no harder than the
flames' own gas, four to six times lighter. The low-Mach equations a fire obeys are Du/Dt =
-∇p/ρ + g (ρ_a - ρ)/ρ, whose buoyancy the simulation already had; their projection is ∇·(∇φ/ρ) =
∇·u - S, then u -= ∇φ/ρ, each face's 1/ρ from the mean density either side
(`Combustion::face_weights`). It is solved by conjugate gradients, the solid fuel's faces closed
in the same operator, preconditioned by a multigrid V-cycle for the uniform box with the solid in
it (`fluid::pressure::Poisson`, after McAdams, Sifakis and Teran 2010; `CombustionParams::
multigrid`), or by the uniform open box's exact solve without the solid (Fourier modes and
columns, `poisson`); either takes about a dozen iterations to a thousandth of the residual on the
campfire, whose logs aren't solid to the gas, where the multigrid's projection is a fifth quicker.
But the projection is only a fifth of a step: 0.3 s of the campfire on its 2 cm grid took 184 s,
100 of them carrying the velocities and the species (`measure_projection`). On the paraffin
ball at 2.5 cm, half a second of each:

| | uniform density | density varying |
|---|---|---|
| heat released | 172 kW, steady (rms 8) | 189 kW, puffing (rms 36) |
| unburned fuel leaving the domain | 10 l/s | 0.4 l/s |
| plume's rms radius at 1 m, 2 m | 0.12, 0.15 m | 0.19, 0.20 m |
| centreline excess at 1.4 m, 2.1 m | 1,080, 980 K | 880, 570 K |
| centreline rise at 1.7 m | 10 m/s, at the 12 m/s cap | 7.6 m/s, under it |

The plume now draws air in, burns its fuel within the flames and puffs; at 2 m it is still
warmer and faster than Heskestad's (about 200 K and 4 to 5 m/s), at this coarse grid. The
campfire, whose flames are short, keeps its height and rise (3.7 m/s at 0.5 m, against 3.8)
and burns the same 51 kW, with about a third less soot glowing. `CombustionParams::
variable_density` switches it.

The flames were still half as tall as they should be: on the 2 cm grid all of the campfire's
heat was released within 0.3 m of the ground (90% below 0.21 m) and 90% of its glow lay below
0.27 m, where Heskestad's mean flame height for its 51 kW over a 0.5 m bed is 0.6 m.
Carrying a cached state on with one setting changed showed it wasn't the resolved mixing
(without vorticity confinement or the sub-grid mixing the heat was released as low) but the
reaction: fuel and air sharing a cell burned at 60 per second, as if mixed through it, where
in a real flame a 2 cm cell's fuel and air are pockets that burn only as eddies stir them
together. So the reaction is now limited by that mixing, as FDS's eddy dissipation concept
has it (`Combustion::mixing_rates`, `CombustionParams::mixing_limited`; McGrattan et al.,
the FDS Technical Reference Guide, ch. 5): a cell reacts 1/τ_mix of its limiting reactant a
second, τ_mix the shorter of the sub-grid eddies' turnover, 0.4 Δ²/ν_t from the Smagorinsky
viscosity, and buoyancy's stirring of a cell, √(2Δ/g), 0.064 s at 2 cm; at most the
chemistry's `burn_rate`. Finer cells react faster, as less of the mixing is left below them.
The campfire, averaged over 0.3 s (`profile_of_a_scene`):

| | burning where fuel meets air | limited by mixing |
|---|---|---|
| heat released | 51.7 kW | 51.7 kW |
| 90% of it released below | 0.21 m | 0.43 m |
| 90% of the glow below | 0.27 m | 0.43 m |
| hottest gas in the flames | about 1,880 K | 1,450 to 1,650 K |

Its flames now reach about half a metre, nearer Heskestad's, and are cooler, nearer the
1,200 to 1,400 K a fire's flames average.

The soot the simulation forms burns out at the flames' tips, as most of a flame's does, but a
wood fire lets about 1.5% of the fuel it burns escape as smoke (red oak's soot yield, Tewarson in
the SFPE Handbook). So the simulation carries the smoke as a field of its own (`Combustion::smoke`,
g per m³ of gas at ambient temperature, carried by mass as the gases are), made as the fuel
burns, by the heat released over wood's effective heat of combustion, 12.4 MJ/kg, times the
yield (`Burns::smoke_yield`), and never burned: it rises with the plume and thins as air mixes in. It is
drawn as a medium of its own that scatters, by its fuel's optics (`Burns::smoke_extinction`,
`smoke_albedo`): a wood fire's 4.5 m² of extinction per gram with an albedo of about 0.75,
falling towards the blue (fresh biomass smoke as Reid et al. reviewed it, 2005: mostly organic
aerosol from the wood's pyrolysis, greyed by its soot), paraffin's 8.7 m²/g and 0.3 (Mulholland
and Croarkin's for flaming fires' soot), and Henyey-Greenstein's g of 0.6, only where the gas has cooled below 900 K (faded out from 600 K): within the flames the
soot it will leave as is already drawn by the soot's glowing field, and drawn there too it
scattered the flames' light in speckles. Lab flames' soot (8.7 m²/g and 0.3, which the
campfire's smoke first took) drew it as dark smoke once the transport stopped losing it: 2.1
optical depths across the plume at 0.5 m on the 2 cm grid, about twice what Heskestad's
entrainment gives a 50 kW fire there, since the plume still mixes in too little air at that
grid, and black. With wood's own it is 1.1 across, pale grey.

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

### The reaction's own light

Where fuel meets air and burns before soot forms, at the flames' base and about the wood, a
flame is blue: chemiluminescence, light from molecules the reaction leaves excited (CH* at
431 nm, C₂*'s Swan bands at 474, 516 and 564 nm, CO₂*'s continuum through the blue; Gaydon,
"The Spectroscopy of Flames"), in proportion to the heat it releases. A simulated fire draws it
from its heat release (`Combustion::heat_release`, read from the fuel, oxygen and temperature,
so cached states need nothing new), a share `CHEMILUMINESCENCE` of it (5·10⁻⁵: a laminar flame
sheet a blue of a few hundred cd/m², an estimate, as measurements give the emitters'
concentrations but not this share) in the bands' spectrum (`flame_bands`). The light is emitted by gas that hardly
absorbs; the medium's emission is σ_a L_e, so the reaction's light is given a small absorption of
its own beside the soot's and the matching radiance (`VolumeEmission::flame`: each part's light
by its share of the absorption, so σ_a L_e is the sum of the parts'). It is dim beside the soot,
so at a campfire's exposure it tints only the base; `"chemiluminescence"` scales it (0 for none).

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
- What a path sees of the medium by its own direction is counted along its whole ray, not at
  the rare collision: ∫ T σ_a L_e w dt up to the surface the ray reaches, from four points
  stratified along it by the cells' brightness (a tenth uniform), each attenuated by the scene's
  transmittance (`VolumeLight::along`, `light::emission_along`; Simon, Hanika, Zirr and
  Dachsbacher, "Line Integration for Rendering Heterogeneous Emissive Volumes", EGSR 2017, in
  its simplest form). Each point is weighted by the power heuristic against the light's density
  there (`collision_weight`), the counterpart of the light sample's weight, so the two count the
  emission once; collisions in a medium so integrated add none
  (`test_a_glowing_medium_lights_as_its_collisions_do`: the wavefront, the path tracer and the
  medium unsampled, counted at collisions, agree; `test_emission_along_a_ray_is_its_integral`).
  On the campfire at night this cut the grain four times for twice the time.

## The fuel bed

A campfire brings its logs (`"logs": false` leaves them out; a candle has none): the logs the
simulation's fuel rises from (`combustion::campfire_logs`), each a cylinder of a burnt wood's
material (`src/procedural/fuel_bed.rs`). How much of the fire's heat reaches a point decides
everything there: most low in the bed's middle and on the faces turned down or in, least out at
the logs' ends, wandering by noise. Where it is enough the wood is charred, cracked into
alligator blocks (Worley's cells, longer along the grain), its cracks hottest (up to about
1,470 K, as charcoal in a bed's heart) and its faces cooler by patches, glowing as blackbodies
of emissivity 0.9 on the flames' scale; grey ash drifts on the hot char's upper faces and dulls
its glow. Beyond the flames' reach it is bark.

## Not yet

- The GPU: glowing media and lights that sample themselves are the CPU's.
- Motion blur within a frame (bake the shutter's two ends and interpolate), sparks, heat
  shimmer; smoke beyond the simulation's box (it ends at the box's top, 1.28 m up a campfire's).
- The logs' glow isn't sampled as a light, only met (fine beside the flames, which outshine it),
  and their cracks are colour only, not relief.
- A glowing medium filling a `shape` isn't sampled as a light.
