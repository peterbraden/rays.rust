# Weather

`{"type": "weather"}` generates a whole planet's weather and renders the clouds it makes,
each kind where the weather puts it (`src/weather/`). Its seed is random unless one is given:
the render prints the one it chose, so a sky worth keeping can be pinned with `"seed"`.

```json
{ "type": "planet", "material": "GROUND" },
{ "type": "skysphere", "sun_direction": [0.5, 0.6, -1] },
{ "type": "weather", "map": "weather-map.png" }
```

## How it works

The weather is built in two parts, in a geographic frame:

1. **The climate's background.** This varies by latitude and season:
   - the ITCZ, which follows the sun, with clusters of cumulonimbus;
   - the sinking, drying air of the subtropical highs;
   - the storm tracks;
   - the cold, stable poles.

   The surface temperature sets the tropopause and how unstable the air is. It comes from the
   landscape's climate if the scene has a full-scale `landscape`, or else North's energy
   balance by latitude. Daytime heating stirs up convection over land: it follows the sun's
   direction and peaks `convection_lag` hours after noon.
2. **Weather systems** (`src/weather/systems.rs`), placed at random or where the scene asks:
   - **Extratropical cyclones**, after the Norwegian cyclone model:
     - a warm front, ahead of which the cloud's base rises along the frontal surface (1 in
       150): cirrus about 1000 km ahead, then cirrostratus, altostratus, and nimbostratus with
       rain in the last 300 km;
     - a cold front lined with cumulonimbus, with the warm conveyor belt's long band of cloud
       ahead of it and a band of rain behind;
     - then a clear dry slot, and showery open cells in the cold air beyond;
     - a warm sector of stratus and stratocumulus;
     - a comma head wrapped round the low as it occludes (`stage` 0 to 1).
   - **Anticyclones**: clear skies under a low inversion. Over the sea, stratocumulus sheets
     lie on their eastern flanks and trade cumulus on their western.
   - **Tropical cyclones**: a clear eye, a cumulonimbus eyewall, spiral rain bands, and the
     central dense overcast.

The two parts together give each point a column of air: its humidity, ascent, instability,
inversion, condensation level and tropopause. From the column come its clouds, in the WMO's
families:

| Family | Clouds | Rendered by |
| --- | --- | --- |
| `low` | stratus, stratocumulus, cumulus humilis, based at the condensation level | `fields::Stratiform`: noise (Nubis recipe) for sheets; cumulus as cauliflower heaps (`fields::Heaps`, `procedural::cauliflower`: trees of spheres, domes on domes, crisp edges, flat bases) |
| `mid` | altostratus, nimbostratus, altocumulus | `fields::Stratiform` |
| `convective` | cumulus congestus and cumulonimbus towers, anvils spread downwind, overshooting tops, anvil shields over clusters | `fields::Convective`: towers as clusters of columns of thermals (`cauliflower::tower`), their tops freezing smooth; anvils and shields of thinner ice |
| `high` | cirrus along the jets and ahead of warm fronts, thickening to cirrostratus | Hogan and Kew's `GlobalCirrus`, its coverage from the weather |
| `rain` | rain and snow from nimbostratus, shafts beneath cumulonimbus, virga in dry air | `fields::Rain` (new; Marshall-Palmer extinction) |

All the families come from one set of cube-sphere maps of the planet. That keeps them
consistent: the rain falls from the cloud above it, the anvils spread from the storms beneath
them, and the cirrus thickens ahead of the front that brings the rain. The map `"map":
"file.png"` shows a satellite's view of the weather, with fronts (warm red, cold blue,
occluded purple), lows (red), highs (blue), tropical cyclones (orange) and the scene's origin
(yellow).

## The boundary layer: fog, haze and cumulus

Each column of the weather also has a sounding of its lowest kilometre or two
(`weather::boundary_layer`), and fog, haze and whether cumulus can form all come from it
rather than being separate cases:

- **The time of day.** Over land the air warms by day and cools by night about the day's mean
  temperature, more in dry air (3 to 10 K either way), following the sun `convection_lag` hours
  behind. The **surface inversion** comes from a heat budget over the last day and a half
  (`Weather::surface_budget`). On clear, calm nights the ground loses 12 to 27 W/m² net by
  radiation, more in dry air and over snow, and that cold gathers in the inversion, which
  deepens through the night. In the morning half of the sunlight the ground absorbs (less what
  snow and fog reflect, or cloud stops) heats the air. That heat mixes the layer from the ground
  up (`mixed_below`), so fog's base lifts from the ground and the fog thins as the night's cold
  is spent, until it is gone. An autumn fog at 47°N clears by mid-morning. Over snow (a mean
  below freezing) the low sun can't spend the cold, so in winter the inversion lasts all day. Near a high's centre the wind dies away, so its nights are calm. Over the sea, humid
  air over cooler water makes a shallow inversion of its own (advection fog).
- **The cap.** The mixed layer is capped by an inversion as strong as the subsidence makes it,
  with dry air above. Over the sea it is low over cool water, under the stratocumulus, and
  higher over warm water, over the trade cumulus.
- **Cumulus, or not.** A thermal lifted from the ground, a little warmer than the air and
  mixing with it as it rises, saturates at its condensation level (the cloud's base) and
  rises until its buoyancy runs out. Cumulus form only where it condenses before the cap stops
  it, and they rise as far as it does. A surface inversion stops thermals at the ground, so
  there is none at night or over a winter's snow. A cap below the condensation level stops
  them short, so there is none under a strong high; in humid air they spread out under it as
  stratocumulus. Deep convection needs thermals that break through the cap.
- **Fog** is the surface layer's own condensation. Air chilled below its dew point
  condenses, and the fog then matures: it deepens into a saturated layer as deep as the
  surface layer's cold allows, with the inversion over its top. Its water is shared among
  droplets grown on the aerosol, so polluted air makes a denser fog from the same water. The
  droplets scatter by Mie's phase function for their size and the haze more broadly, each by
  its share of the scattering at the point (`DensityField::phase_at`), so looking into the
  sun the fog shows a bright aureole close about it over a fainter glow.
- **Haze** is the aerosol (the sea's, the land's, or desert dust), swollen in humid air
  into mist and trapped under a strong surface inversion. The skysphere draws most of it
  (`procedural::fog::share_haze_with_sky`): a sky without its own `mie_coefficient` and
  `mie_thickness` takes them from the scene's `boundary_layer` (`BoundaryLayer::sky_haze`:
  the same column, as tall as the mixed layer, swollen as the humidity rises through it). The
  sky draws that smoothly, without noise, and hazes distant ground with it. The medium draws
  only what is beyond it near the ground. `"sky": false` on the boundary layer keeps the two
  apart. The haze has a colour. Each aerosol type has an Ångström exponent (sea salt
  and dust near 0, continental haze 1.3, smog 1.5: how much more it scatters blue than red)
  and an albedo per colour (soot absorbs everywhere, dust in the blue). Humid air greys and
  brightens it as the particles swell. The sky takes both (its `mie_angstrom` and
  `mie_albedo`), so urban smog browns the horizon and dust turns the sky milky yellow.

The overhead report gives the sounding, for example "a surface inversion of 11.4 K over 416 m
holding fog 12 m deep; a cap of 4.4 K at 516 m; thermals stop at 50 m, short of condensing".

Where the weather makes fog at the scene's origin, it adds a **`boundary_layer`** object with
its sounding there. That object draws the fog and haze over the scene's own ground, found by
casting rays down, as `valley_fog` finds it. The surface inversion's chill hangs from the
floor the cold air drains to (the lowest ground within `pool_size`), and deep valleys pool
more of it, so the fog lies level across each valley and fills the lowlands to a common level,
with the hills standing out above it. Its top billows as the air heaves (`heave`,
`billow_size`) and frays where the temperature is stirred (`turbulence`). `"fog"` on the
weather is `"auto"` (the default), `true`, `false`, or an object of the `boundary_layer`'s
settings. Without a landscape the weather's planet is all sea; `"land": 1` makes it land, for
scenes on other ground.

A `boundary_layer` can also be used on its own, given a sounding:

```json
{ "type": "boundary_layer", "temperature": -1, "dew_point": -1.5, "surface_inversion": 6,
  "aerosol": "continental", "center": [0, 0], "extent": 16000 }
```

`demo/scenes/winter-inversion.json` shows a winter high at dawn: the lowlands under fog and the
hills above it.

## Animation

`"time"` (seconds, default 0) runs the weather on, so `scripts/animate.py` can render it:

```sh
scripts/animate.py demo/scenes/weather-orbit.json --start 0 --end 172800 --frames 96
```

The animation script steps every object that has a `"time"`, so give the weather one. Every
part of the weather changes continuously with time:

- **Systems move and live their lives.**
  - Cyclones travel east along the storm tracks (`cyclone_velocity`, [12, 1.5] m/s eastward
    and poleward). They occlude over their `cyclone_lifetime` (4 days), then fill.
  - Highs creep east (`anticyclone_velocity`, `anticyclone_lifetime`).
  - Tropical cyclones drift west and poleward (`tropical_velocity`, `tropical_lifetime`).
    They weaken over land.
  - The random systems live in slots: each is born, grows, matures and dies, then is born
    again elsewhere. Its strength is zero at birth and death, so nothing pops in or out.
  - The scene's own `systems` start as given, and move and age the same way. Each also takes
    a `velocity`.
- **The background changes.** It drifts east (`drift`, 8 m/s), and its synoptic and
  mesoscale patterns change shape over `synoptic_period` (3 days) and `mesoscale_period`
  (12 hours). Each pattern blends two independent noise fields, a cos ωt + b sin ωt, so its
  statistics stay the same at every time. Without a sun, the season advances by one day per
  day.
- **Shapes move and evolve within the moving cover.**
  - Low and mid cloud drift round the planet's axis at their `wind` (8 and 15 m/s). They boil
    as the noise rises through them at `rise` (0.3 and 0.1 m/s).
  - Cumulus heaps live for `lifetime` (2400 s) each: born as low, translucent wisps at the
    condensation level, they rise and fill out into crisp heaps by a third of their life, then
    fray and thin from 70% and are gone, and another is born elsewhere in the cell. So a sky
    of cumulus always holds clouds at every stage (`cauliflower::Surface::condensed`).
  - Convective cells drift at the convective `wind` (10 m/s). Each lives for `lifetime`
    (5400 s):
    - its tower rises through the first 40% of its life, forming as wisps over the first
      fifth; its thermals are laid out for its full height and only its heads rise, so it
      grows smoothly;
    - a storm that reaches the tropopause freezes over the upper third of its column
      (calvus: the turrets smooth over, the edges soften);
    - a storm that reaches the tropopause then spreads its anvil and rains;
    - the column rains out, fraying and thinning, then the anvil fades;
    - a new storm starts somewhere else in the cell.
  - The cirrus runs on Hogan and Kew's own clock (`time`, `evolution_period`).
  - Rain streaks fall at `fall_speed` (6 m/s).

The sun is the skysphere's, so the afternoon convection follows wherever the scene puts it.
To animate a day, move the skysphere's `sun_direction` too.

## Parameters

Every parameter is optional.

- **Seed and time:** `seed` is random if absent or `"random"`. `time` is in seconds (see
  Animation), along with the motion parameters listed there.
- **Place and time:**
  - `site` is `{"lat", "lon"}`: by default the landscape's, else 45°N 0°.
  - `sun_direction` defaults to the skysphere's. Its declination sets the season, clamped to
    the axial tilt.
  - `day_of_year` sets the season when there is no sun; it is random by default.
  - `convection_lag` (hours) and `earth_radius`.
- **The air:**
  - `humidity` and `instability` are scales, default 1.
  - `tropopause` is `[equator, pole]` in metres.
  - `synoptic_size` and `mesoscale_size` (m) set the scale of the variations.
  - `itcz` and `storm_track` are latitudes in degrees.
  - `climate` overrides `tilt`, `solar`, `hadley` and `warming` when there is no landscape.
    With one, the landscape's land, mountains and climate are used. Set `"landscape": false`
    to ignore it.
- **Systems:**
  - `cyclones` and `anticyclones` are counts per hemisphere, and `tropical_cyclones` a count
    in all. All three are random by default.
  - `cyclone_size` (m), `warm_front_slope` and `cold_front_slope`.
  - `systems` is a list of systems to add, each `{"type": "cyclone" | "anticyclone" |
    "tropical_cyclone", "lat", "lon"}`. Use `"offset": [east, north]` (metres from the
    scene's origin) in place of `lat` and `lon`. Each also takes `radius`, `intensity`,
    `stage`, `tilt` (degrees) and `eye` (m).
- **Families:** each of `low`, `mid`, `convective`, `high` and `rain` is `false` (leave it
  out) or an object. Every family takes:
  - `amount`, which scales its cover;
  - its look: `density` (extinction per metre), `shape_size`, `detail_size`, `erosion`;
  - how it scatters, as any volume: `albedo`, `g` or `droplet_diameter`, `similarity_after`,
    `diffraction`, `halos`, `rainbow`.

  Some families take more:
  - `low`: `heaps`, `false` for noise alone, or an object of the cauliflower cumulus's
    settings: `cell` (m between clouds), `lifetime` (s), `edge` (m), `lift` (how high the body's spheres stand
    above the flat base, as a fraction of their radius), `lean` (downwind per metre of height),
    `skew` (of the clouds' depths: many small, few large), `billows` (scales the pyroclastic
    displacement), `wisps` and `wisp_size` (m: fraying by vector noise), and the sphere tree's
    `levels`, `ratio`, `children`, `embed` and `rise`.
  - `convective`: `cell_size` (m between storms), `overshoot` and `anvil_depth`.
  - `high`: Hogan and Kew's cirrus parameters (see `hogan_kew_cirrus`).
  - `rain`: `shower_rate` (mm/h), `streakiness` and `streak_size`.
- **Maps:** `map_size` is the number of texels per cube face (512: about 20 km each). `map`
  and `map_width` write the satellite view described above.

Sunlit clouds' fireflies are tamed by sun probes, on for every volume (`"sun_probes"`; see
`VolumeMaterial::sun_probe` and plan.md's variance section), with glitter probes for the sun's
glitter on the sea lighting the clouds' bases (`VolumeMaterial::glitter_probe`) and delta-M truncation of the
phase function's forward peak after the first scattering (`"delta_m"`): together about 3.4 times
the efficiency on the trade-cumulus scene. The planet-wide maps take about 4 s to build at the default size. Renders are as costly as
any thick, multiply scattering cloud; `similarity_after` (eg. 2) speeds them up.
