//! Looking at a full-scale landscape's ground as maps, without rendering it (`rays map`).
//!
//! The drawn surface (`scenery::Relief`, as a render meets it with a mesh as fine as the
//! map's pixels) is sampled on a grid seen from straight above, north up, and drawn as:
//!
//! - `relief`: shaded relief (lit from the north-west, heights exaggerated `RELIEF` times)
//!   tinted by height over the map's own range, the sea, the rivers' water and lakes (lighter), and the outline of each patch
//!   (`scenery::Layer`) in its colour: where its share starts, so a coarser patch's outline
//!   inside a finer one marks the inner edge of the band where the two are blended;
//! - `steps`: where the surface breaks more sharply than the ground about it: its second
//!   difference across a pixel, metres, less the median of those within `AROUND` pixels
//!   (red over grey relief). Rough ground is as rough as its neighbours, so what is left is
//!   what a render shows as lines: banks, scarps, seams between patches and channels cut
//!   without water. The largest are listed with their scene coordinates, to render or to
//!   profile (`measure_river_seams`'s `RAYS_PROFILE`);
//! - `layers`: each patch's share of the surface (`scenery::shares`) as its colour, and the
//!   water of each patch's own rivers in that colour wherever it has a share, so where two
//!   patches' rivers run apart through the band where they are blended shows as two courses.
//!
//! Places are scene coordinates: x east and z south, as a camera's.

use crate::na::Vector3;
use crate::terrain::scenery::{self, Frame, Relief};
use rayon::prelude::*;

/// One of the maps.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View { Relief, Steps, Layers }

impl View {
    pub const ALL: [View; 3] = [View::Relief, View::Steps, View::Layers];

    pub fn name(self) -> &'static str {
        match self { View::Relief => "relief", View::Steps => "steps", View::Layers => "layers" }
    }

    pub fn parse(s: &str) -> Option<View> { View::ALL.into_iter().find(|v| v.name() == s) }
}

/// What to map: `size` metres square about the scene point (`centre`: x, z), `width` pixels
/// square; the surface as a mesh of spacing `local` draws it (the pixel's size if None); the
/// largest `list` steps printed.
#[derive(Clone, Debug)]
pub struct Options {
    pub centre: [f64; 2],
    pub size: f64,
    pub width: usize,
    pub local: Option<f64>,
    pub list: usize,
}

/// The most patches a map tells apart (more are drawn as the coarsest).
const LAYERS: usize = 6;

/// Each patch's colour, finest first.
const COLOURS: [[f64; 3]; LAYERS] = [
    [0.90, 0.20, 0.15], [0.95, 0.60, 0.10], [0.85, 0.85, 0.15], [0.25, 0.75, 0.30], [0.20, 0.50, 0.95], [0.65, 0.35, 0.85],
];

/// A step's colour ramp, metres: none below the first, full at the second.
const STEP_RANGE: (f64, f64) = (0.5, 8.);
/// How far about a pixel the steps it is compared with reach, pixels.
const AROUND: i64 = 4;
/// The shading's vertical exaggeration.
const RELIEF: f64 = 3.;

/// The surface at one point of the grid.
#[derive(Clone, Default)]
struct Sample {
    height: f64,
    /// On a river's water (as drawn: the patch counting most there).
    river: bool,
    /// Under a lake (`terrain::basins`, the patch counting most there).
    lake: bool,
    /// Each patch's share.
    shares: [f64; LAYERS],
    /// Which patches' own rivers have water here (a bit each).
    waters: u8,
}

/// The surface sampled over a map's area.
pub struct Survey {
    pub options: Options,
    /// Metres a pixel.
    pub pixel: f64,
    /// The patches' spacings, finest first.
    pub spacings: Vec<f64>,
    /// A one-pixel border about the map's pixels, row by row from the north.
    samples: Vec<Sample>,
    /// Each pixel's step (`step`) less the median of those about it, row by row.
    excess: Vec<f64>,
    /// The land's heights the relief's tint runs over (the 2nd and 98th percentiles above
    /// the sea), metres: a fixed scale was white over every mountain range.
    heights: (f64, f64),
}

impl Survey {
    /// Sample `relief` (drawn in `frame`) as `options` asks.
    pub fn new(relief: &Relief, frame: &Frame, options: Options) -> Survey {
        let n = options.width + 2;
        let pixel = options.size / options.width as f64;
        let local = options.local.unwrap_or(pixel);
        let layers = &relief.layers;
        let index = |l: &scenery::Layer| layers.iter().position(|m| std::ptr::eq(m, l)).unwrap_or(0).min(LAYERS - 1);
        let samples: Vec<Sample> = (0..n * n).into_par_iter().map(|k| {
            let [x, z] = Survey::scene_point(&options, pixel, (k % n) as f64 - 0.5, (k / n) as f64 - 0.5);
            // (The frame's tangent coordinates are east and north; the scene's z is south.)
            let d = frame.dir(x, -z);
            let slope = relief.slope(&d);
            let mut s = Sample { height: relief.height(&d, &slope, local), river: relief.river_at(&d).is_some(), ..Default::default() };
            s.lake = scenery::counting_most(layers, &d).and_then(|l| { let (q, _) = l.carve(&d)?; l.rivers.as_ref()?.basins.get()?.lake(q) })
                .is_some_and(|level| s.height < level + 0.05);
            for (w, l) in scenery::shares(layers, &d) {
                let i = index(l);
                s.shares[i] += w;
                if l.carve(&d).is_some_and(|(q, carve)| carve.water_at(q).is_some()) { s.waters |= 1 << i; }
            }
            s
        }).collect();
        let mut land: Vec<f64> = samples.iter().map(|s| s.height).filter(|&h| h >= 0.).collect();
        land.sort_by(f64::total_cmp);
        let at = |f: f64| land.get(((land.len() as f64 - 1.) * f) as usize).copied().unwrap_or(0.);
        let heights = (at(0.02), at(0.98).max(at(0.02) + 1.));
        let mut survey = Survey { spacings: layers.iter().map(|l| l.spacing).collect(), options, pixel, samples, excess: vec![], heights };
        survey.excess = survey.excesses();
        survey
    }

    /// Each pixel's step less the median of those within `AROUND` pixels (in the map).
    fn excesses(&self) -> Vec<f64> {
        let w = self.options.width as i64;
        let steps: Vec<f64> = (0..w * w).into_par_iter().map(|k| self.step(k % w, k / w)).collect();
        (0..w * w).into_par_iter().map(|k| {
            let (i, j) = (k % w, k / w);
            let mut around: Vec<f64> = (j - AROUND..=j + AROUND).filter(|y| (0..w).contains(y))
                .flat_map(|y| (i - AROUND..=i + AROUND).filter(|x| (0..w).contains(x)).map(move |x| (x, y)))
                .map(|(x, y)| steps[(y * w + x) as usize]).collect();
            let m = around.len() / 2;
            let median = *around.select_nth_unstable_by(m, |a, b| a.total_cmp(b)).1;
            steps[k as usize] - median
        }).collect()
    }

    /// Pixel (`i`, `j`)'s step less the median of those about it (`excesses`).
    fn excess(&self, i: i64, j: i64) -> f64 { self.excess[(j * self.options.width as i64 + i) as usize] }

    /// The scene point (x, z) at pixel (`i`, `j`), counted from the map's top left corner.
    fn scene_point(o: &Options, pixel: f64, i: f64, j: f64) -> [f64; 2] {
        [o.centre[0] - 0.5 * o.size + (i + 0.5) * pixel, o.centre[1] - 0.5 * o.size + (j + 0.5) * pixel]
    }

    /// The sample at pixel (`i`, `j`), either up to one beyond the map's edge.
    fn at(&self, i: i64, j: i64) -> &Sample {
        let n = self.options.width as i64 + 2;
        &self.samples[((j + 1) * n + i + 1) as usize]
    }

    /// The light on the surface at pixel (`i`, `j`) from the north-west, 45° up, relative to
    /// level ground's, its heights exaggerated `relief` times.
    fn shade(&self, i: i64, j: i64, relief: f64) -> f64 {
        let h = |a: i64, b: i64| self.at(i + a, j + b).height;
        let east = relief * (h(1, 0) - h(-1, 0)) / (2. * self.pixel);
        let north = relief * (h(0, -1) - h(0, 1)) / (2. * self.pixel);
        let normal = Vector3::new(-east, -north, 1.).normalize();
        let sun = Vector3::new(-0.5, 0.5, std::f64::consts::FRAC_1_SQRT_2);
        (normal.dot(&sun) / sun.z).max(0.)
    }

    /// How sharply the surface breaks at pixel (`i`, `j`): the largest second difference,
    /// metres, along the rows, the columns and the diagonals.
    pub fn step(&self, i: i64, j: i64) -> f64 {
        let h = |a: i64, b: i64| self.at(i + a, j + b).height;
        let c = h(0, 0);
        [(1, 0), (0, 1), (1, 1), (1, -1)].iter()
            .map(|&(a, b)| (h(a, b) - 2. * c + h(-a, -b)).abs() * if a != 0 && b != 0 { 0.5 } else { 1. })
            .fold(0., f64::max)
    }

    /// The patch with the largest share at pixel (`i`, `j`).
    fn most(&self, i: i64, j: i64) -> Option<usize> {
        let s = &self.at(i, j).shares;
        (0..LAYERS).filter(|&k| s[k] > 0.).max_by(|&a, &b| s[a].total_cmp(&s[b]))
    }

    /// Whether pixel (`i`, `j`) is on the outline of a patch: one has a share here and not at
    /// the pixel to the east or the south, or the other way about. The finest such.
    fn outline(&self, i: i64, j: i64) -> Option<usize> {
        let here = &self.at(i, j).shares;
        [(1, 0), (0, 1)].iter().filter_map(|&(a, b)| {
            let there = &self.at(i + a, j + b).shares;
            (0..LAYERS).find(|&k| (here[k] > 0.) != (there[k] > 0.))
        }).min()
    }

    /// The map `view` as an image, display-encoded.
    pub fn image(&self, view: View) -> image::RgbImage {
        let w = self.options.width;
        let pixels: Vec<[f64; 3]> = (0..w * w).into_par_iter().map(|k| {
            let (i, j) = ((k % w) as i64, (k / w) as i64);
            let s = self.at(i, j);
            let light = 0.25 + 0.75 * self.shade(i, j, RELIEF).min(1.5);
            let grey = [0.55 * light; 3];
            match view {
                View::Relief => {
                    if let Some(k) = self.outline(i, j) { return COLOURS[k].map(|c| 0.5 * c); }
                    if s.river { return [0.12, 0.32, 0.85]; }
                    if s.lake { return [0.3, 0.5, 0.9].map(|c| c * (0.8 + 0.2 * light)); }
                    if s.height < 0. {
                        let deep = (-s.height / 200.).clamp(0., 1.);
                        return mix([0.55, 0.72, 0.88], [0.12, 0.22, 0.48], deep).map(|c| c * (0.8 + 0.2 * light));
                    }
                    tint((s.height - self.heights.0) / (self.heights.1 - self.heights.0)).map(|c| c * light)
                },
                View::Steps => {
                    let step = self.excess(i, j);
                    let a = ((step.max(STEP_RANGE.0) / STEP_RANGE.0).ln() / (STEP_RANGE.1 / STEP_RANGE.0).ln()).clamp(0., 1.);
                    let hot = mix([1., 0.9, 0.2], [0.85, 0.05, 0.05], a);
                    // (Flatter than the other maps' relief, whose texture competed with the lines.)
                    let soft = 0.5 + 0.12 * (self.shade(i, j, 1.) - 1.).clamp(-1., 1.);
                    let base = if (s.height < 0. && !s.river) || s.lake { [0.3, 0.38, 0.5].map(|c| c * soft) } else { [soft; 3] };
                    mix(base, hot, if step > STEP_RANGE.0 { 0.35 + 0.65 * a } else { 0. })
                },
                View::Layers => {
                    if let Some(k) = self.outline(i, j) { return COLOURS[k].map(|c| 0.5 * c); }
                    // The finest patch's water on top.
                    if let Some(k) = (0..LAYERS).find(|&k| s.waters & (1 << k) != 0) { return COLOURS[k].map(|c| 0.55 * c); }
                    let mut tint = [0.; 3];
                    for (k, &share) in s.shares.iter().enumerate() {
                        for (t, c) in tint.iter_mut().zip(COLOURS[k]) { *t += share * c; }
                    }
                    mix(grey, tint.map(|c| c * light), 0.45)
                },
            }
        }).collect();
        let encode = |v: f64| (v.clamp(0., 1.).powf(1. / 2.2) * 255.) as u8;
        let mut img = image::RgbImage::new(w as u32, w as u32);
        for (k, c) in pixels.into_iter().enumerate() {
            img.put_pixel((k % w) as u32, (k / w) as u32, image::Rgb(c.map(encode)));
        }
        img
    }

    /// The largest steps (by their excess over the steps about them), each the largest
    /// within `apart` pixels: its scene point (x, z), the step and its excess (m), the height, each patch's share and whether any river's water is within
    /// two pixels.
    pub fn largest_steps(&self, count: usize, apart: i64) -> Vec<Step> {
        let w = self.options.width as i64;
        let mut all: Vec<(f64, i64, i64)> = (0..w * w).into_par_iter()
            .map(|k| (self.excess(k % w, k / w), k % w, k / w)).filter(|s| s.0 > STEP_RANGE.0).collect();
        all.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut kept: Vec<(f64, i64, i64)> = vec![];
        for s in all {
            if kept.len() >= count { break; }
            if kept.iter().any(|k| (k.1 - s.1).abs().max((k.2 - s.2).abs()) < apart) { continue; }
            kept.push(s);
        }
        kept.into_iter().map(|(excess, i, j)| {
            let s = self.at(i, j);
            let near_water = (-2..=2).any(|a| (-2..=2).any(|b| {
                let (x, y) = (i + a, j + b);
                (0..w).contains(&x) && (0..w).contains(&y) && (self.at(x, y).river || self.at(x, y).waters != 0)
            }));
            Step {
                at: Survey::scene_point(&self.options, self.pixel, i as f64, j as f64), step: self.step(i, j), excess, height: s.height,
                shares: s.shares.iter().enumerate().filter(|x| *x.1 > 0.)
                    .map(|(k, &w)| (self.spacings.get(k).copied().unwrap_or(f64::NAN), w)).collect(),
                near_water,
            }
        }).collect()
    }

    /// The map's area, and the share of its pixels each patch counts most in, as text.
    pub fn summary(&self) -> String {
        let w = self.options.width as i64;
        let (mut most, mut any) = ([0usize; LAYERS], [0usize; LAYERS]);
        for j in 0..w {
            for i in 0..w {
                if let Some(k) = self.most(i, j) { most[k] += 1; }
                for (k, &share) in self.at(i, j).shares.iter().enumerate() { if share > 0. { any[k] += 1; } }
            }
        }
        let mut out = format!("Map: {:.0} m square about [{:.0}, {:.0}], {:.2} m a pixel, the surface as a mesh of {:.2} m draws it\n",
            self.options.size, self.options.centre[0], self.options.centre[1], self.pixel, self.options.local.unwrap_or(self.pixel));
        for (k, spacing) in self.spacings.iter().enumerate().take(LAYERS) {
            if any[k] == 0 { continue; }
            let c = COLOURS[k].map(|c| (c * 255.) as u8);
            out += &format!("  the {:.0} m patch (#{:02x}{:02x}{:02x}): has a share in {:.0}% of the map, counts most in {:.0}%\n",
                spacing, c[0], c[1], c[2], 100. * any[k] as f64 / (w * w) as f64, 100. * most[k] as f64 / (w * w) as f64);
        }
        out
    }
}

/// One of the largest steps (`Survey::largest_steps`).
#[derive(Clone, Debug)]
pub struct Step {
    pub at: [f64; 2],
    pub step: f64,
    /// Over the median of the steps about it.
    pub excess: f64,
    pub height: f64,
    /// Each patch with a share there: its spacing and share.
    pub shares: Vec<(f64, f64)>,
    pub near_water: bool,
}

impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let shares: Vec<String> = self.shares.iter().map(|(s, w)| format!("{:.0} m {:.2}", s, w)).collect();
        write!(f, "[{:.0}, {:.0}]: {:.1} m step ({:.1} m over those about it), ground {:.1} m; {}{}", self.at[0], self.at[1], self.step, self.excess, self.height,
            shares.join(", "), if self.near_water { "; by water" } else { "" })
    }
}

fn mix(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] { [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * t) }

/// Land's colour by height, as a share of the map's range (`Survey::heights`): green at the
/// bottom, then tan, brown, and white at the top.
fn tint(h: f64) -> [f64; 3] {
    const STOPS: [(f64, [f64; 3]); 5] = [
        (0., [0.42, 0.58, 0.34]), (0.125, [0.62, 0.66, 0.42]), (0.375, [0.72, 0.62, 0.45]), (0.7, [0.58, 0.5, 0.44]), (1., [0.95, 0.95, 0.95]),
    ];
    let k = STOPS.iter().position(|s| s.0 > h).unwrap_or(STOPS.len());
    if k == 0 { return STOPS[0].1; }
    if k == STOPS.len() { return STOPS[k - 1].1; }
    let (a, b) = (STOPS[k - 1], STOPS[k]);
    mix(a.1, b.1, (h - a.0) / (b.0 - a.0))
}

/// Map the first landscape of the scene `doc` as `options` asks (centred on the camera and as
/// wide as the finest patch where they are None), writing each of `views` beside `path`
/// (`<stem>-<view>.png`), and print what it finds. Without a full-scale landscape, an error.
#[allow(clippy::too_many_arguments)]
pub fn map(doc: serde_json::Value, centre: Option<[f64; 2]>, size: Option<f64>, width: usize, local: Option<f64>,
    list: usize, views: &[View], path: &std::path::Path) -> Result<Vec<std::path::PathBuf>, String> {
    let o = crate::scenefile::SceneFile::landscape_as_built(doc)?.ok_or("the scene has no landscape")?;
    let (relief, frame, finest) = crate::terrain::object::drawn_surface(&o).ok_or("the landscape isn't drawn at full scale (it has a \"scale\")")?;
    let camera = crate::scenefile::SceneFile::parse_vec3_def(&o["camera"], "location", Vector3::zeros());
    // As wide as the finest patch: its cells, 128 unless the scene says.
    let finest_cells = relief.layers.first().map_or(128., |l| match l.domain.layout {
        crate::terrain::domain::Layout::Patch { n, .. } => n as f64,
        _ => 128.,
    });
    let options = Options {
        centre: centre.unwrap_or([camera.x, camera.z]),
        size: size.unwrap_or(finest * finest_cells),
        width, local, list,
    };
    let start = web_time::Instant::now();
    let survey = Survey::new(&relief, &frame, options);
    print!("{}", survey.summary());
    println!("  sampled in {:.1?}", start.elapsed());
    if list > 0 {
        println!("  the largest steps (scene x, z):");
        for s in survey.largest_steps(list, (width as i64 / 64).max(4)) { println!("    {}", s); }
    }
    let stem = path.with_extension("");
    let mut written = vec![];
    for &v in views {
        let out = std::path::PathBuf::from(format!("{}-{}.png", stem.display(), v.name()));
        survey.image(v).save(&out).map_err(|e| format!("can't write {}: {}", out.display(), e))?;
        written.push(out);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_views_parse_by_name() {
        for v in View::ALL { assert_eq!(View::parse(v.name()), Some(v)); }
        assert_eq!(View::parse("nothing"), None);
    }

    #[test]
    fn test_tint_is_continuous() {
        for h in [-0.1, 0., 0.1249, 0.1251, 0.3749, 0.3751, 1.5] {
            let (a, b) = (tint(h), tint(h + 0.0001));
            assert!((0..3).all(|k| (a[k] - b[k]).abs() < 0.01), "at {} m", h);
        }
    }
}
