//! A waterfall as its water falls: a sheet while the jet holds together, then drops.
//!
//! A jet leaving a lip (`terrain::hydraulics::Jet`) is a coherent sheet of water, glassy at
//! first and whitening as its surfaces' disturbance grows into it, until it breaks up into
//! ropes, clumps and drops some metres down (Castillo's break-up length). The sheet is a
//! surface (`terrain::river_water::Curtain`, lit by `FallOptics`), down to where each of its
//! ropes breaks up (`FallOptics::breaks_at`). Below that its water is a cloud of drops
//! (`Drops`): a medium about the jet's ballistic path, spreading as it falls, its water the
//! discharge over the lip at every height, gathered into the same ropes, and scattering by
//! the drops' cross sections, 1.5 C / r for water of volume fraction C in drops of radius r.
//! About it, a veil of mist, the fine drops torn from it, and at its foot the spray its
//! landing throws up.
//!
//! The same builder draws a landscape's falls (`terrain::object::waterfalls`) and a scene's
//! own (`"type": "waterfall"`, `SceneFile::parse_waterfall`).

use crate::na::Vector3;
use crate::sceneobject::SceneObject;
use crate::terrain::hydraulics::{Jet, G};
use crate::terrain::river_water::{FallOptics, PACKET_CONTRAST};
use crate::math::smoothstep;
use std::sync::Arc;

/// The broken jet's drops' mean radius, metres (a millimetre: the drops a broken jet falls as,
/// as raindrops; Castillo and others' measurements of falling jets).
pub const DROP: f64 = 1e-3;
/// What the jet's water is in as it breaks up: ligaments and clumps, aerated, scattering as
/// drops of about this radius would, metres, breaking into drops (`DROP`) over three break-up
/// lengths more (`Drops::radius`). (At 2.5 mm, the cloud was a dozen optical depths through its
/// middle, which by its forward scattering (g 0.85) is a couple of transport depths: it
/// reflected half the light and showed the rock through, grey where photographs of falls show
/// them white; it is translucent only where its water is thinnest, between its strands.)
pub const CLUMP: f64 = 1.5e-3;
/// The splash a jet's landing throws up (`Waterfall::spray`): its drops' radius, metres (as
/// the broken jet's, `DROP`); the share of the jet's speed they leave the pool at, and the
/// share of its discharge thrown up (model choices: drops splashed from a plunging jet leave
/// at a fraction of its speed, and a few percent of its water).
pub const SPLASH_DROP: f64 = DROP;
pub const SPLASH_LAUNCH: f64 = 0.5;
pub const SPLASHED: f64 = 0.02;
/// The mist's drops' radius, metres (a tenth of a millimetre: the spray torn from the drops).
pub const MIST_DROP: f64 = 1.5e-4;
/// The share of the broken jet's water torn off as mist about it (a model choice).
pub const MIST: f64 = 0.001;
/// How fast the broken jet's cloud of drops widens as it falls, metres a metre (the drops'
/// spread of speeds across it, some degrees: a model choice of Ervine and Falvey's order).
pub const DROPS_SPREAD: f64 = 0.05;
/// How far the ropes stand out of the cloud of drops, as a share of its width, the strongest
/// furthest forward (a model choice: without it the cloud's face was smooth, lit evenly as a
/// screen is).
const LUMPS: f64 = 1.2;
/// How much of the mean water the strands, packets and billows together gather at most, and
/// the mean of their product so capped (`gathered`; the product's distribution's, for uniform
/// shares, by sampling: `test_gathered_water_keeps_its_mean`). Uncapped the most was nine
/// times the mean, met where three maxima coincide, and the walk through the drops took nine
/// times the steps it needed; capped at three, a twentieth of the water is moved.
const GATHERED: f64 = 3.;
const GATHERED_MEAN: f64 = 0.949;

/// The share of the mean water at a point, from the strands', packets' and billows' factors'
/// product `f`: capped, and scaled so its mean stays one.
fn gathered(f: f64) -> f64 { f.min(GATHERED) / GATHERED_MEAN }

/// The billows' size, metres, and how much of the water they gather into their middles (a
/// factor 1 - c to 1 + c across them; model choices).
const BILLOW: f64 = 0.6;
const BILLOW_CONTRAST: f64 = 0.6;
/// How far forward of their tails the packets' heads stand, as a share of the cloud's width (a
/// model choice).
const HEADS: f64 = 1.5;
/// The most water a cloud of drops holds, as a volume fraction.
const MOST_WATER: f64 = 0.6;
/// The most a lobe's water leaves the lip at, as a share of the jet's mean speed (`throw`):
/// three or four times the mean water, which the deepest notches of an uneven crest take.
pub const THROW_MOST: f64 = 1.6;

/// A waterfall in the scene: its lip's middle and frame, its height and its jet.
#[derive(Clone)]
pub struct Waterfall {
    pub lip: Vector3<f64>,
    /// Horizontal, the way the water leaves the lip; across it; and up.
    pub along: Vector3<f64>,
    pub across: Vector3<f64>,
    pub up: Vector3<f64>,
    /// How far it falls to its pool, metres.
    pub height: f64,
    pub jet: Jet,
    pub optics: FallOptics,
}

impl Waterfall {
    /// A fall from `lip` (scene), leaving `along` (made horizontal to `up`), falling `height`
    /// metres, its jet `jet`, its height above the planet as `frame` measures it, its water's
    /// own optics `water` (`FallOptics::of_water`).
    pub fn new(lip: Vector3<f64>, along: Vector3<f64>, up: Vector3<f64>, height: f64, jet: Jet, frame: &crate::terrain::scenery::Frame, water: ([f64; 3], f64, f64), seed: u64) -> Waterfall {
        let up = up.normalize();
        let along = (along - up * along.dot(&up)).normalize();
        let across = up.cross(&along).normalize();
        let top = frame.on_planet(&lip).1;
        let optics = FallOptics {
            frame: frame.clone(), top, jet, noise: crate::noise::PerlinNoise::shuffled(seed.wrapping_add(0xfa11)),
            lip, across, half: jet.width / 2., absorption: water.0, scattering: water.1, backscattering: water.2,
            crest: crate::terrain::river_water::Crest::flat(),
        };
        let crest = crate::terrain::river_water::Crest::new(crate::terrain::river_water::LIP_RELIEF, crate::terrain::river_water::LIP_SCALE, &optics.noise, jet.width / 2., jet.critical_depth);
        let optics = FallOptics { crest, ..optics };
        Waterfall { lip, along, across, up, height, jet, optics }
    }

    /// The middle of the jet `z` metres below the lip.
    pub fn centre(&self, z: f64) -> Vector3<f64> {
        let (x, _, _, _) = self.jet.at(self.jet.time_to(z));
        self.lip + self.along * x - self.up * z
    }

    /// How fast the water `y` across, `z` below the lip, left it, as a share of the jet's mean
    /// speed there: each part of an uneven lip (`Crest`) passes its own share of the water,
    /// flowing critically over the brink, so its brink depth goes as its discharge per unit
    /// width to the 2/3 and its speed, q / h, as q to the 1/3. The lobes are thrown further
    /// out than the thin water beside them, which barely leaves the rock, so a fall seen from
    /// the side is the fan of its lobes' paths, metres deep at its foot, not one sheet.
    pub fn throw(&self, y: f64, z: f64) -> f64 { self.optics.lip(y, z).max(0.).cbrt().min(THROW_MOST) }

    /// Where the water `y` across the fall is `z` below the lip: on its own path (`throw`).
    pub fn path(&self, y: f64, z: f64) -> Vector3<f64> {
        let x = self.jet.speed * self.throw(y, z) * self.jet.time_to(z);
        self.lip + self.along * x - self.up * z + self.across * y
    }

    /// The way out of the jet's path `y` across, `z` below the lip: across its direction of fall.
    fn out_of(&self, y: f64, z: f64) -> Vector3<f64> {
        let speed = (self.jet.speed * self.throw(y, z)).max(1e-3);
        (self.along * G * self.jet.time_to(z) + self.up * speed).normalize()
    }

    /// The jet's half width `z` below the lip.
    fn half(&self, z: f64) -> f64 { self.jet.width / 2. + crate::terrain::rivers::SPREAD * z }

    /// How far across the fall its water reaches `z` below the lip: its half width, and its
    /// edges' water spread out beyond it (`FallOptics::lateral`, three deviations).
    fn reach_across(&self, z: f64) -> f64 { self.half(z) + 3. * self.optics.lateral(z) }

    /// The sheet as a mesh, from the lip to below where its last rope breaks up: rows down its
    /// path, finer near the lip where it bends most, widening as it falls, its surface
    /// disturbed by the jet's turbulence (`heave`).
    pub fn sheet(&self, rows: usize, columns: usize, seed: u64) -> crate::shapes::mesh::SmoothMesh {
        use crate::shapes::mesh::{IndexedMesh, SmoothMesh};
        let end = (1.25 * self.jet.breakup).min(self.height);
        let relief = Relief::new(seed);
        let mut positions = vec![];
        for r in 0..=rows {
            let z = end * (r as f64 / rows as f64).powf(1.5);
            let half = self.half(z);
            let heave = self.heave(z);
            for c in 0..=columns {
                let u = 2. * c as f64 / columns as f64 - 1.;
                let y = half * u;
                // The disturbance where the water now at (u, t) was when it left the lip: its
                // place across the lip, and how far down its path it is at the lip's speed, so
                // the jet's acceleration draws it out downwards (`heave`).
                let size = self.eddy();
                let shape = relief.at(u * self.jet.width / 2. / size, self.jet.speed * self.jet.time_to(z) / size);
                // The edges, where the sheet ends, held to its plane.
                let edge = smoothstep(1., 0.9, u.abs());
                // Each part on its own path (`throw`), facing out of it.
                positions.push(self.path(y, z) + self.out_of(y, z) * (heave * shape * edge));
            }
        }
        let w = columns + 1;
        let mut triangles = vec![];
        for r in 0..rows {
            for c in 0..columns {
                let (a, b) = (r * w + c, (r + 1) * w + c);
                triangles.push([a, b, a + 1]);
                triangles.push([a + 1, b, b + 1]);
            }
        }
        SmoothMesh::from_indexed(&[IndexedMesh { positions, normals: vec![], triangles, texcoords: vec![] }])
    }

    /// The size of the eddies the jet leaves the lip with: its thickness there.
    fn eddy(&self) -> f64 { self.jet.brink_depth.max(0.02) }

    /// How far the sheet's surface is heaved out of its plane `z` metres below the lip, its
    /// deviation (m): its disturbance grows by 0.38 u'/V of the path fallen (Ervine and
    /// Falvey's spread of a turbulent jet's surface, the same that lets air into it,
    /// `Jet::aerated`), until it is as large as its eddies can hold together, slopes of about
    /// one (the stream's `Flow::heave`): its peaks, three deviations, within a third of their
    /// size. Each eddy left the lip with the water and is carried down with it, its length down
    /// the jet drawn out as the water accelerates, by V / V₀, so the disturbances stretch into
    /// streaks down the sheet as it falls.
    fn heave(&self, z: f64) -> f64 {
        let (x, z, _, _) = self.jet.at(self.jet.time_to(z));
        (0.38 * self.jet.turbulence * x.hypot(z)).min(self.eddy() / 9.)
    }

    /// The fall's objects: its sheet, its drops and mist, and the spray at its foot.
    pub fn objects(&self, seed: u64) -> Vec<SceneObject> {
        let material = crate::terrain::river_water::FallingWater { optics: self.optics.clone() };
        let curtain = crate::terrain::river_water::Curtain { mesh: self.sheet(256, (self.jet.width / (self.eddy() / 3.)).clamp(24., 400.) as usize, seed), optics: self.optics.clone() };
        let mut out = vec![SceneObject { geometry: Box::new(curtain), medium: Box::new(crate::material::texture::Solid { m: Box::new(material) }) }];
        if self.height > 0.8 * self.jet.breakup {
            let drops = Drops::new(self.clone());
            let bounds = drops.bounds();
            let volume = crate::volume::Volume::new(bounds, Arc::new(drops));
            // Tens of optical depths thick, its white is light scattered many times: by the
            // similarity relations past the first scattering, and sunlight diffused through it
            // as a slab at a path's first vertex in it, so it is white at any depth of path. (A
            // walk scattered there scores of times; cut at a landscape's half dozen bounces, or
            // a dozen, the fall was grey, and at sixty-four, slow.)
            let scattering = crate::scenefile::SceneFile::parse_scattering(&serde_json::json!({"g": 0.85, "similarity_after": 1, "diffusion": {"steps": 16}, "albedo": self.drops_albedo()}), 0.85);
            out.push(crate::volume::create_medium(volume, scattering));
        }
        out.push(self.spray(seed));
        out
    }

    /// The splash at its foot (`spray`): its scattering per metre at its heart, the half width
    /// of its wall (the jet's where it lands), how far out from it the drops fly, and how high
    /// they rise, metres.
    pub fn splash(&self) -> (f64, f64, f64, f64) {
        let u = SPLASH_LAUNCH * self.jet.impact_speed();
        let (rise, reach) = ((u * u / (2. * G)).max(0.1), (u * u / G).max(0.2));
        let half = self.half(self.height);
        let aloft = SPLASHED * self.jet.q * self.jet.width * 2. * u / G;
        let volume = 2. * (half + reach) * 2. * reach * rise;
        ((1.5 * aloft / volume / SPLASH_DROP).min(20.), half, reach, rise)
    }

    /// The drops' single-scattering albedo in each channel: what a drop doesn't absorb of the
    /// light it meets. A drop millimetres across is a weak absorber, taking about 0.84 a D of
    /// the light on its cross-section (geometric optics: its mean chord, two thirds of D, drawn
    /// out by refraction, n²(1 - (1 - 1/n²)^(3/2)), 1.26 for water), against its extinction
    /// efficiency of 2, for the water's absorption `a` per metre (its silt and stain, the
    /// river's own: `FallOptics::of_water`). Light leaving the broken jet has scattered tens of
    /// times, so a muddy river's fall is tan, as its glassy sheet above is (white drops of
    /// clear water under a sheet the colour of the river, the break was a line across the
    /// fall).
    fn drops_albedo(&self) -> [f64; 3] {
        self.optics.absorption.map(|a| (1. - 0.42 * a * 2. * DROP).clamp(0., 1.))
    }

    /// The spray its landing throws up, in two parts.
    ///
    /// The splash: the jet striking the pool throws up drops (`SPLASH_DROP`) at a share of its
    /// speed (`SPLASH_LAUNCH`), which fly ballistically, rising u² / 2g and landing u² / g
    /// out, so they hang in a low wall over the landing as wide as the jet, as dense as the
    /// water aloft makes it: a share `SPLASHED` of the discharge, each drop up for its flight
    /// 2u / g, in the layer's volume (its width, twice its reach and its height), scattering
    /// 1.5 C / r for volume fraction C in drops of radius r. Metres of it are optically thick:
    /// the white at a fall's foot.
    ///
    /// And the veil: a cloud of finer drops about where it lands, carried up by the air the
    /// fall drags down and thinning out from it (a model choice in its extent: about a twelfth
    /// of the fall's height and a third of its width across, a seventh of its height up,
    /// billowed by noise), as dense as the water landing and the speed it lands at make it
    /// (scattering 0.02 per metre at its heart for 10 m³/s landing at 10 m/s, with the square
    /// roots of both: more, an 18 m fall stood in a cloud twice its width). Both white and
    /// forward scattering, as drops are.
    fn spray(&self, seed: u64) -> SceneObject {
        let at = self.centre(self.height);
        let h = self.height.max(1.);
        let (across, up) = (0.08 * h + 0.3 * self.jet.width + 1., 0.15 * h + 1.5);
        let discharge = self.jet.q * self.jet.width;
        let veil = (0.02 * (discharge / 10.).sqrt() * (self.jet.impact_speed() / 10.).sqrt()).clamp(0.002, 0.3);
        let (splash, half, reach, rise) = self.splash();
        let (a, c) = (self.along, self.across);
        let wide = (half + reach).max(across);
        let o = serde_json::json!({
            "type": "volume",
            "min": [at.x - 2. * wide, at.y - 1., at.z - 2. * wide],
            "max": [at.x + 2. * wide, at.y + 2. * up.max(4. * rise), at.z + 2. * wide],
            "density": {"node": "expr",
                "expr": format!(
                    "max(0, {veil} * exp(-((x - {x})^2 + (z - {z})^2) / {r2}) * exp(-max(y - {y}, 0) / {up}) * (0.4 + 1.2 * n) \
                     + {splash} * exp(-(sqr(max(abs((x - {x}) * {cx} + (z - {z}) * {cz}) - {half}, 0)) + sqr((x - {x}) * {ax} + (z - {z}) * {az})) / {reach2}) * exp(-max(y - {y}, 0) / {rise}) * (0.6 + 0.8 * n))",
                    x = at.x, z = at.z, y = at.y, r2 = across * across, up = up, ax = a.x, az = a.z, cx = c.x, cz = c.z, reach2 = reach * reach),
                "inputs": {"n": {"node": "fractal", "scale": across / 3., "seed": seed % 997}},
                "range": [0, 1.6 * veil + 1.4 * splash]},
            "sigma_a": [0, 0, 0],
            "sigma_s": [1, 1, 1],
            "g": 0.8,
        });
        crate::scenefile::SceneFile::parse_volume_over(&o, &crate::scenefile::GeometryLibrary::new(serde_json::Map::new()), None)
    }
}

/// The shape of a jet's surface disturbance, of unit deviation: three octaves of its eddies
/// (as the stream's surface, `stream::StreamWater::relief`).
struct Relief {
    noise: crate::noise::SeededNoise,
    deviation: f64,
}

/// The octaves of eddies that disturb the sheet.
const RELIEF_OCTAVES: u32 = 3;

impl Relief {
    fn new(seed: u64) -> Relief {
        let noise = crate::noise::SeededNoise::new(seed ^ 0x5ee7);
        let mut rng = crate::geometry::Pcg32::new(seed, 0x5ee7);
        let samples: Vec<f64> = (0..4096).map(|_| noise.fbm(Vector3::new(rng.next_f64(), rng.next_f64(), rng.next_f64()) * 100., RELIEF_OCTAVES)).collect();
        let mean = samples.iter().sum::<f64>() / samples.len() as f64;
        let deviation = (samples.iter().map(|f| (f - mean).powi(2)).sum::<f64>() / samples.len() as f64).sqrt().max(1e-6);
        Relief { noise, deviation }
    }

    /// At (u, v) eddies across and down.
    fn at(&self, u: f64, v: f64) -> f64 { self.noise.fbm(Vector3::new(u, v, 0.5), RELIEF_OCTAVES) / self.deviation }
}

/// A broken jet's drops, and the mist about them: their scattering per metre.
pub struct Drops {
    fall: Waterfall,
    /// Where the ropes and packets put the cloud's middle (`Centres`).
    centres: Centres,
}

/// The range of the cloud's middle's offset from the jet's path, in its widths, over cells
/// across and down the fall: the ropes' and the packets' heads' push on it (`Drops::shift`),
/// which depend on where across and how far down only. Sampled, three by three in each cell,
/// and widened by `CENTRE_MARGIN`: the bound near the path (`majorant_from`) took the cloud's
/// middle anywhere they could push it, a band several times as wide as the cloud, and a walk
/// through it tested the density two hundred times a ray. Filled a band of `BAND` rows at a
/// time, where a walk first asks (`Drops::band`): a landscape has scores of falls, some
/// hundreds of metres high, and filling every row of them up front took hours, for falls most
/// of which a render sees a few pixels of, if any. Until a band is filled, nothing asks it:
/// what it bounds is only how fast a walk is, not what it finds.
struct Centres {
    y0: f64,
    dy: f64,
    ny: usize,
    z0: f64,
    dz: f64,
    nz: usize,
    bands: Vec<std::sync::OnceLock<Band>>,
}

/// A band of `Centres`' rows: each cell's range of the middle's offset, and the most water it
/// holds, as a share of the jet's thickness spread across its path (`Drops::amount`, the
/// billows at their most), sampled likewise and raised by `AMOUNT_MARGIN`: in the bound, the
/// strongest rope's everywhere, a walk's tentative collisions were sixty times its real ones
/// even in the cloud's middle.
struct Band {
    range: Vec<(f32, f32)>,
    most: Vec<f32>,
}

/// How many rows of `Centres` are filled together.
const BAND: usize = 16;

/// How much more than its samples' most water a cell's bound takes.
const AMOUNT_MARGIN: f64 = 1.25;

/// How far apart across the band the billows are sampled for a cell, metres, and how much
/// beyond their samples' range (0 to 1) their share is taken: their noise's logistic is
/// steep, so a sample 2 cm on can differ by a few hundredths.
const BILLOW_SAMPLE: f64 = 0.02;
const BILLOW_MARGIN: f64 = 0.1;

/// How far beyond its samples a cell's range of the middle's offset is taken, in the cloud's
/// widths.
const CENTRE_MARGIN: f64 = 0.15;

impl Drops {
    pub fn new(fall: Waterfall) -> Drops {
        let z0 = 0.6 * fall.jet.breakup - 0.1;
        let (dz, dy) = (0.05, crate::terrain::river_water::STRAND_WIDTH / 4.);
        let nz = ((fall.height + 0.6 - z0) / dz).ceil().max(1.) as usize;
        let y0 = -fall.reach_across(fall.height + 0.6) - 0.1;
        let ny = ((-2. * y0) / dy).ceil().max(1.) as usize;
        let bands = (0..nz.div_ceil(BAND)).map(|_| std::sync::OnceLock::new()).collect();
        Drops { fall, centres: Centres { y0, dy, ny, z0, dz, nz, bands } }
    }

    /// Band `b` of the `Centres`, filled the first time it is asked for: on the asking thread
    /// alone, since a thread filling it in parallel could take up another walk that asks for it.
    fn band(&self, b: usize) -> &Band {
        self.centres.bands[b].get_or_init(|| {
            let c = &self.centres;
            let rows = b * BAND..((b + 1) * BAND).min(c.nz);
            let (y0, z0, dy, dz, ny) = (c.y0, c.z0, c.dy, c.dz, c.ny);
            let drops = self;
            let cells: Vec<((f32, f32), f32)> = (rows.start * ny..rows.end * ny).map(|k| {
                let (i, j) = (k % ny, k / ny);
                let (mut lo, mut hi, mut most) = (f64::INFINITY, f64::NEG_INFINITY, 0f64);
                for a in 0..3 {
                    for b in 0..3 {
                        let (y, z) = (y0 + (i as f64 + a as f64 / 2.) * dy, z0 + (j as f64 + b as f64 / 2.) * dz);
                        let c = drops.shift(y, z);
                        // The billows across the band the cloud's middle can be pushed over.
                        let (w, pushed) = (drops.width(z.max(0.)), drops.billows(z.max(0.)));
                        let reach = pushed + 5. * w;
                        let n = ((2. * reach / BILLOW_SAMPLE).ceil() as usize).clamp(2, 64);
                        let (mut least, mut greatest) = (1f64, 0f64);
                        for k in 0..=n {
                            let v = drops.billow(y, z, -reach + 2. * reach * k as f64 / n as f64);
                            least = least.min(v);
                            greatest = greatest.max(v);
                        }
                        let (least, greatest) = ((least - BILLOW_MARGIN).max(0.), (greatest + BILLOW_MARGIN).min(1.));
                        lo = lo.min(c + pushed * (2. * least - 1.) / w);
                        hi = hi.max(c + pushed * (2. * greatest - 1.) / w);
                        most = most.max(drops.amount(y, z, 1. - BILLOW_CONTRAST + 2. * BILLOW_CONTRAST * greatest));
                    }
                }
                (((lo - CENTRE_MARGIN) as f32, (hi + CENTRE_MARGIN) as f32), (AMOUNT_MARGIN * most) as f32)
            }).collect();
            Band { range: cells.iter().map(|c| c.0).collect(), most: cells.iter().map(|c| c.1).collect() }
        })
    }

    /// How far the ropes and the packets' heads push the cloud's middle out from the jet's
    /// path at `y` across and `z` below the lip, in its widths (as `density` does).
    fn shift(&self, y: f64, z: f64) -> f64 {
        let f = &self.fall;
        let rope = f.optics.rope(y, z);
        let (_, head) = f.optics.packets(y, z, 0., rope);
        LUMPS * (2. * rope - 1.) + HEADS * (head - 1. / (PACKET_CONTRAST + 1.))
    }

    /// The most water at `y` across and `z` below the lip, as a share of the jet's thickness
    /// spread across its path (as `density` has it, the billows gathering it by `clumped`): where
    /// the sheet has broken, its ropes' share, its strands gathered.
    fn amount(&self, y: f64, z: f64, clumped: f64) -> f64 {
        let f = &self.fall;
        if z < 0.6 * f.jet.breakup { return 0.; }
        let broken = if z >= 1.2 * f.jet.breakup { 1. } else { smoothstep(-0.15 * f.jet.breakup, 0., z - f.optics.breaks_at(y)) };
        if broken <= 0. { return 0.; }
        let p = self.fall.centre(z) + f.across * y;
        let rope = f.optics.rope(y, z);
        let share = f.optics.share_in(&p, z, || rope);
        let (strands, _) = f.optics.packets(y, z, 0., rope);
        broken * share * gathered(strands * clumped)
    }

    /// The range of the cloud's middle's offset, the ropes', packets' and billows' push, over
    /// `y` and `z` give or take `reach`, in widths (`Centres`),
    /// and the most water there; the widest and the most anywhere outside them.
    fn shifts_near(&self, y: f64, z: f64, reach: f64) -> (f64, f64, f64) {
        let c = &self.centres;
        let cells = |v: f64, v0: f64, d: f64, n: usize| {
            let a = ((v - reach - v0) / d).floor();
            let b = ((v + reach - v0) / d).floor();
            (a >= 0. && b < n as f64).then_some((a as usize, b as usize))
        };
        let (Some((i0, i1)), Some((j0, j1))) = (cells(y, c.y0, c.dy, c.ny), cells(z, c.z0, c.dz, c.nz)) else {
            return (-(LUMPS + HEADS), LUMPS + HEADS, f64::INFINITY);
        };
        let (mut lo, mut hi, mut most) = (f32::INFINITY, f32::NEG_INFINITY, 0f32);
        for j in j0..=j1 {
            let band = self.band(j / BAND);
            let row = (j % BAND) * c.ny;
            for k in row + i0..=row + i1 {
                lo = lo.min(band.range[k].0);
                hi = hi.max(band.range[k].1);
                most = most.max(band.most[k]);
            }
        }
        (lo as f64, hi as f64, most as f64)
    }

    /// The box they fill.
    fn bounds(&self) -> crate::shapes::bbox::BBox {
        let f = &self.fall;
        let reach = self.mist_width(f.height) * 4. + (LUMPS + HEADS) * self.width(f.height) + self.billows(f.height) + 0.5;
        let half = f.reach_across(f.height) + reach;
        // From water that barely leaves the lip to the lobes thrown furthest (`throw`).
        let reach = reach + 0.5;
        let ends = [0.6 * f.jet.breakup, f.height + 0.5].map(|z| {
            let x = f.jet.speed * f.jet.time_to(z);
            [f.lip - f.up * z, f.lip + f.along * (THROW_MOST * x) - f.up * z]
        });
        let mut min = ends[0][0];
        let mut max = ends[0][0];
        for c in ends.into_iter().flatten() {
            for s in [-1., 1.] {
                for o in [-1., 1.] {
                    let q = c + f.across * s * half + f.along * o * reach;
                    min = min.inf(&q);
                    max = max.sup(&q);
                }
            }
        }
        crate::shapes::bbox::BBox::new(min - Vector3::repeat(0.5), max + Vector3::repeat(0.5))
    }

    /// The half width (a standard deviation) of the cloud of drops across the jet's path `z`
    /// below the lip: the sheet's half thickness, then widening as the drops spread.
    fn width(&self, z: f64) -> f64 {
        let f = &self.fall;
        let (_, _, thickness, _) = f.jet.at(f.jet.time_to(z));
        0.5 * thickness + DROPS_SPREAD * (z - 0.8 * f.jet.breakup).max(0.)
    }

    /// The mist's half width: the drops' and a little (a model choice; at four times, a veil
    /// metres wide hung about an 18 m fall, and at half again, lit by diffusion, a glowing
    /// skirt to the frame's corners).
    fn mist_width(&self, z: f64) -> f64 { self.width(z) + 0.1 }

    /// Where `p` is: how far below the lip, across the fall, and out from the jet's path
    /// (across its direction of fall).
    fn place(&self, p: &Vector3<f64>) -> (f64, f64, f64) {
        let f = &self.fall;
        let z = f.optics.fallen(p);
        let rel = p - f.lip;
        let y = rel.dot(&f.across);
        // Its own path (`Waterfall::throw`).
        let (t, v) = (f.jet.time_to(z.max(0.)), f.jet.speed * f.throw(y, z.max(0.)));
        // Out from the path: the horizontal offset, as much as the path is steep.
        let steep = G * t / v.hypot(G * t).max(1e-6);
        (z, y, (rel.dot(&f.along) - v * t) * steep)
    }

    /// The most the drops and the mist scatter about `z` below the lip, per metre, on the jet's
    /// path (`density` keeps to their sum).
    fn peaks(&self, z: f64) -> (f64, f64) {
        let f = &self.fall;
        let (_, _, thickness, _) = f.jet.at(f.jet.time_to(z.max(0.)));
        let w = self.width(z);
        let peak = 1. / (w * (2. * std::f64::consts::PI).sqrt());
        let gathered = 1. / crate::terrain::river_water::rope_mean(1. - crate::terrain::river_water::curtain(z, f.jet.breakup));
        let most = GATHERED / GATHERED_MEAN;
        let water = (2. * most * thickness * gathered * peak).min(MOST_WATER);
        let mist = MIST * thickness * peak / 1.5;
        (1.5 * water / self.radius(z), 1.5 * mist / MIST_DROP)
    }

    /// The radius of what the water is in `z` below the lip: clumps as the jet breaks up,
    /// breaking into drops over the next three break-up lengths.
    fn radius(&self, z: f64) -> f64 {
        let b = self.fall.jet.breakup.max(0.5);
        let past = ((z - 0.8 * b) / (3. * b)).clamp(0., 1.);
        CLUMP * (DROP / CLUMP).powf(past)
    }

    /// The billows at `y` across, `z` below the lip and `out` from the cloud's middle: a noise
    /// about as tall as wide, its share 0 to 1 (`FallOptics::rope`'s mapping).
    fn billow(&self, y: f64, z: f64, out: f64) -> f64 {
        let n = self.fall.optics.noise.fbm(y / BILLOW + 21.7, z / (1.5 * BILLOW) + 8.3, out / BILLOW + 0.9, 2, 0.5, 2.);
        1. / (1. + (-1.7 * (n - 0.5) / 0.096).exp())
    }

    /// How far the billows push the cloud's face, metres, `z` below the lip: some decimetres
    /// from where it breaks, more as it thickens.
    fn billows(&self, z: f64) -> f64 { 0.6 * (0.15 + self.width(z)) }

    fn bound(&self, z: f64) -> f64 {
        let (water, mist) = self.peaks(z);
        water + mist
    }
}

impl crate::volume::DensityField for Drops {
    fn density(&self, p: &Vector3<f64>) -> f64 {
        let f = &self.fall;
        let (z, y, out) = self.place(p);
        if z < 0.6 * f.jet.breakup || z > f.height + 0.5 { return 0.; }
        let half = f.half(z);
        let (w, mw) = (self.width(z), self.mist_width(z));
        if out.abs() > 4. * mw + (LUMPS + HEADS) * w + self.billows(z) || y.abs() > f.reach_across(z) + 4. * mw { return 0. }
        // Drops only where the sheet has broken up, rope by rope.
        // (Every rope has broken by six fifths of the break-up length, `breaks_at`.)
        let broken = if z >= 1.2 * f.jet.breakup { 1. } else { smoothstep(-0.15 * f.jet.breakup, 0., z - f.optics.breaks_at(y)) };
        if broken <= 0. { return 0.; }
        let (_, _, thickness, _) = f.jet.at(f.jet.time_to(z));
        // Each rope stands out of the cloud by its strength, so its face is lumpy, lit on one
        // side and shaded on the other.
        let rope = f.optics.rope(y, z);
        let out = out - LUMPS * w * (2. * rope - 1.);
        let gauss = |d: f64, s: f64| (-0.5 * (d / s).powi(2)).exp() / (s * (2. * std::f64::consts::PI).sqrt());
        // The drops: the jet's water per unit width, gathered in its ropes (`FallOptics::share`,
        // which keeps the discharge), spread across its path.
        // (Nothing worth the noise past four deviations.)
        let water = if y.abs() < f.reach_across(z) && out.abs() < (4. + HEADS) * w {
            let share = f.optics.share_in(p, z, || rope);
            if share > 0. {
                // The strands run through the cloud, in front and behind; the packets' heads,
                // where their water piles up, stand forward of their tails, so each is a billow
                // lit on top and shaded under (as a sawtooth in the water alone, the heads were
                // streaks).
                let (strands, head) = f.optics.packets(y, z, 0., rope);
                let out = out - HEADS * w * (head - 1. / (PACKET_CONTRAST + 1.));
                // And billows: the water gathered into rounded clumps of many sizes, pushing the
                // cloud's face in and out, so it is fluffy, not only streaked (by streaks alone,
                // long down the fall, the cloud was combed fibres where a fall's white water is
                // heaped like cumulus).
                let b = self.billow(y, z, out);
                let out = out - self.billows(z) * (2. * b - 1.);
                let clumped = 1. - BILLOW_CONTRAST + 2. * BILLOW_CONTRAST * b;
                // (No more than its cell's sampled most, which the walks' bounds take.)
                let (_, _, most) = self.shifts_near(y, z, 0.);
                (thickness * share * gathered(strands * clumped) * gauss(out, w)).min(MOST_WATER).min(thickness * most / (w * (2. * std::f64::consts::PI).sqrt()))
            } else { 0. }
        } else { 0. };
        // The mist: a little of it, fine drops in a wider veil, over the whole width and past
        // its edges.
        let edge = 1. - smoothstep(half - mw, half + mw, y.abs());
        let mist = MIST * thickness * gauss(out, mw) * edge * smoothstep(0., f.jet.breakup, z - f.jet.breakup);
        (broken * (1.5 * water / self.radius(z) + 1.5 * mist / MIST_DROP)).min(self.bound(z))
    }
    fn majorant(&self) -> f64 { self.bound(0.6 * self.fall.jet.breakup) }

    /// A curtain: its column across the jet's path, out to as far as its mist and billows reach.
    /// (Measured straight up and down, as a cloud deck's, its column was the fall's whole
    /// height, lit from above its lip.)
    fn slab(&self, p: &Vector3<f64>) -> Option<(Vector3<f64>, f64, f64)> {
        let f = &self.fall;
        let z = f.optics.fallen(p).clamp(0., f.height);
        let t = f.jet.time_to(z);
        let normal = (f.along * G * t + f.up * f.jet.speed * f.throw(f.optics.sideways(p), z)).normalize();
        let reach = 4. * self.mist_width(z) + (LUMPS + HEADS) * self.width(z) + self.billows(z);
        Some((normal, reach, BILLOW))
    }

    /// Nothing far from the jet's path; near it, the most it holds at this height, for a step
    /// a part of its width.
    fn majorant_from(&self, p: &Vector3<f64>, _d: &Vector3<f64>) -> (f64, f64) {
        let f = &self.fall;
        let (z, y, out) = self.place(p);
        // Above where it breaks up, or below the pool: as far as the height between.
        let (from, to) = (0.6 * f.jet.breakup, f.height + 0.5);
        if z < from - 0.1 { return (0., 0.8 * (from - z)); }
        if z > to + 0.1 { return (0., 0.8 * (z - to)); }
        let mw = self.mist_width(z.max(0.));
        let gap = (out.abs() - 4. * mw - (LUMPS + HEADS) * self.width(z.max(0.)) - self.billows(z.max(0.))).max(y.abs() - f.reach_across(z.max(0.)) - 4. * mw);
        if gap > 0.05 { return (0., 0.8 * gap); }
        // Over a step, the most each could be: the drops' at the nearest the step comes to
        // the path (`out` changes by at most the step, and half as much again as the path's
        // own place moves with height), the mist's at its peak. (With the drops' peak
        // everywhere, a ray crossed the metres of mist in millimetre steps.)
        let w = self.width(z.max(0.));
        let step = (0.3 * w).max(0.2 * out.abs()).min(0.3 * mw);
        // The middle where the ropes, packets and billows about the step put it (`Centres`).
        let (lo, hi, most) = self.shifts_near(y, z, step);
        let off = if out < lo * w { lo * w - out } else if out > hi * w { out - hi * w } else { 0. };
        // (`out` moves with `y` too, as each part's path is its own, `Waterfall::throw`: by
        // about a step again.)
        let nearest = (off - 2.5 * step).max(0.);
        let (water, mist) = self.peaks(z);
        // The water no more than the cells about the step hold at their most.
        let (_, _, thickness, _) = f.jet.at(f.jet.time_to(z.max(0.)));
        let peak = 1. / (w * (2. * std::f64::consts::PI).sqrt());
        let water = water.min(1.5 * (thickness * most * peak).min(MOST_WATER) / self.radius(z));
        // And none past the fall's sides, where only the mist is. (The cells there kept the
        // water's most, and past the sides was where four in five of a walk's tentative
        // collisions found nothing.)
        let water = if y.abs() - 1.5 * step > f.half((z + 1.5 * step).max(0.)) { 0. } else { water };
        // The mist's veil is about the middle the ropes alone put it at, falling off as its
        // own width.
        let veil = (out.abs() - LUMPS * w - 1.5 * step).max(0.);
        // And only where `density` has it: from a break-up length below where the jet breaks
        // up, and within its edges. (Everywhere along the path, it was most of a walk's
        // tentative collisions, three in five finding nothing.)
        let reach = 1.5 * step;
        let mist = mist * smoothstep(0., f.jet.breakup, z + reach - f.jet.breakup)
            * { let (half, mw) = (f.half((z + reach).max(0.)), self.mist_width((z + reach).max(0.))); 1. - smoothstep(half - mw, half + mw, y.abs() - reach) };
        (water * (-0.5 * (nearest / w).powi(2)).exp() + mist * (-0.5 * (veil / mw).powi(2)).exp(), step)
    }
}

#[cfg(test)]
mod tests {
    use crate::volume::DensityField;

    #[test]
    fn test_a_falls_slab_faces_out_from_its_cliff() {
        // Diffused sunlight through a fall's drops is measured across the curtain: its normal
        // leans out from the cliff, more as the jet steepens, and reaches past its mist.
        let jet = crate::terrain::hydraulics::Jet::new(3.3, 6., 18.).with_turbulence(0.03, 0.);
        let frame = crate::terrain::scenery::Frame::new(0., 0., 6.371e6, 1.);
        let water = crate::terrain::river_water::FallOptics::of_water(10., 0.5);
        let fall = super::Waterfall::new(crate::na::Vector3::new(0., 18., 0.), crate::na::Vector3::z(), crate::na::Vector3::y(), 18., jet, &frame, water, 0);
        let drops = super::Drops::new(fall.clone());
        let (high, _, _) = drops.slab(&fall.centre(5.)).unwrap();
        let (low, reach, _) = drops.slab(&fall.centre(15.)).unwrap();
        assert!(high.z > 0. && low.z > high.z && low.z > 0.9, "{} {}", high, low);
        assert!(reach > drops.mist_width(15.), "{}", reach);
    }

    #[test]
    fn test_a_falls_lobes_are_thrown_out_by_their_water() {
        // Over an uneven lip, each part of the water leaves at its own speed, as its share of
        // the water to the third: the lobes are thrown further out than the thin water beside
        // them, so the fall's foot is a fan metres deep, not one sheet.
        let jet = crate::terrain::hydraulics::Jet::new(7., 19., 11.).with_turbulence(0.03, 0.);
        let frame = crate::terrain::scenery::Frame::new(0., 0., 6.371e6, 1.);
        let water = crate::terrain::river_water::FallOptics::of_water(10., 0.5);
        let fall = super::Waterfall::new(crate::na::Vector3::new(0., 11., 0.), crate::na::Vector3::z(), crate::na::Vector3::y(), 11., jet, &frame, water, 0);
        let outs: Vec<f64> = (0..200).map(|i| fall.path(9. * (2. * (i as f64 + 0.5) / 200. - 1.), 10.).z).collect();
        let (near, far) = outs.iter().fold((f64::MAX, f64::MIN), |(a, b), &x| (a.min(x), b.max(x)));
        let mean = fall.centre(10.).z;
        assert!(far - near > 1.5 && near < 0.8 * mean && far > 1.2 * mean, "{} {} {}", near, far, mean);
        // Each part's speed is its own share's cube root, at most `THROW_MOST`.
        for y in [-5., 0., 3.] {
            let share = fall.optics.lip(y, 0.);
            assert!((fall.throw(y, 0.) - share.cbrt().min(super::THROW_MOST)).abs() < 1e-12);
        }
        // A level lip throws it all as one.
        let level = super::Waterfall { optics: crate::terrain::river_water::FallOptics { crest: crate::terrain::river_water::Crest::flat(), ..fall.optics.clone() }, ..fall.clone() };
        assert!((level.path(4., 10.) - (level.centre(10.) + level.across * 4.)).norm() < 1e-9);
    }

    #[test]
    fn test_a_muddy_rivers_drops_are_tan() {
        // Clear water's drops scatter nearly all they meet; a muddy river's keep its colour,
        // absorbing blue the most, by a few parts in a thousand a scattering.
        let jet = crate::terrain::hydraulics::Jet::new(3.3, 6., 18.);
        let frame = crate::terrain::scenery::Frame::new(0., 0., 6.371e6, 1.);
        let fall = |c: f64| super::Waterfall::new(crate::na::Vector3::new(0., 18., 0.), crate::na::Vector3::z(), crate::na::Vector3::y(), 18., jet.clone(), &frame, crate::terrain::river_water::FallOptics::of_water(c, 0.), 0);
        let clear = fall(0.).drops_albedo();
        let muddy = fall(220.).drops_albedo();
        assert!(clear.iter().all(|a| *a > 0.999), "{:?}", clear);
        assert!(muddy[2] < muddy[1] && muddy[1] < muddy[0] && muddy[2] > 0.98 && muddy[2] < 0.997, "{:?}", muddy);
    }

    #[test]
    fn test_a_falls_splash_is_a_low_white_wall() {
        // An 18 m fall of 8.8 m³/s over 16 m: its splash drops leave at half its landing speed,
        // rising about a metre and flying twice that, a wall across the jet a few optical
        // depths a metre, opaque through its few metres; a trickle's far thinner.
        let frame = crate::terrain::scenery::Frame::new(0., 0., 6.371e6, 1.);
        let water = crate::terrain::river_water::FallOptics::of_water(0., 0.);
        let fall = |q: f64, w: f64| super::Waterfall::new(crate::na::Vector3::new(0., 18., 0.), crate::na::Vector3::z(), crate::na::Vector3::y(), 18., crate::terrain::hydraulics::Jet::new(q * w, w, 18.), &frame, water, 0);
        let f = fall(0.55, 16.);
        let (sigma, half, reach, rise) = f.splash();
        let u = super::SPLASH_LAUNCH * f.jet.impact_speed();
        assert!((rise - u * u / (2. * crate::terrain::hydraulics::G)).abs() < 1e-9 && (reach - 2. * rise).abs() < 1e-9);
        assert!(rise > 0.5 && rise < 2.5, "{}", rise);
        assert!(half >= 8. && sigma > 0.5 && sigma < 10., "{} {}", half, sigma);
        assert!(sigma * 2. * reach > 3., "{}", sigma * 2. * reach);
        assert!(fall(0.02, 2.).splash().0 < 0.2 * sigma);
    }

    #[test]
    fn test_gathered_water_keeps_its_mean() {
        // The strands', packets' and billows' factors, from their noises' uniform shares, capped:
        // the water's mean is kept, so the discharge is.
        let fall = falling();
        let (mut sum, n) = (0., 200_000);
        let mut rng = 7u64;
        let mut r = || { rng ^= rng << 13; rng ^= rng >> 7; rng ^= rng << 17; (rng >> 11) as f64 / (1u64 << 53) as f64 };
        let drops = super::Drops::new(fall.clone());
        for _ in 0..n {
            let (y, z) = (6. * r() - 3., 5. + 12. * r());
            let rope = fall.optics.rope(y, z);
            let (strands, _) = fall.optics.packets(y, z, 0., rope);
            let b = drops.billow(y, z, 2. * r() - 1.);
            sum += super::gathered(strands * (1. - super::BILLOW_CONTRAST + 2. * super::BILLOW_CONTRAST * b));
        }
        assert!((sum / n as f64 - 1.).abs() < 0.05, "{}", sum / n as f64);
    }

    fn falling() -> super::Waterfall {
        let jet = crate::terrain::hydraulics::Jet::new(3.3, 6., 18.).with_turbulence(0.03, 0.);
        let frame = crate::terrain::scenery::Frame::new(0., 0., 6.371e6, 1.);
        let water = crate::terrain::river_water::FallOptics::of_water(10., 0.5);
        super::Waterfall::new(crate::na::Vector3::new(0., 18., 0.), crate::na::Vector3::z(), crate::na::Vector3::y(), 18., jet, &frame, water, 0)
    }
}
