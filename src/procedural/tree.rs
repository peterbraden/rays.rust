/// Procedural trees, after Jason Weber and Joseph Penn, "Creation and Rendering of Realistic
/// Trees", SIGGRAPH '95 Proceedings, 119-128, 1995, doi:10.1145/218380.218427.
///
/// Weber and Penn describe a tree by a few dozen parameters that a botanist or artist can read
/// off a real tree - how many branches leave the trunk, at what angle, how long they are
/// relative to their parent, how they curve - rather than by rewriting rules, as L-systems do
/// (Przemyslaw Prusinkiewicz and Aristid Lindenmayer, "The Algorithmic Beauty of Plants",
/// Springer, 1990), or by competition for space, as in Adam Runions, Brendan Lane and
/// Przemyslaw Prusinkiewicz, "Modeling Trees with a Space Colonization Algorithm", Eurographics
/// Workshop on Natural Phenomena, 2007. That makes it the natural choice for generating many
/// species: a species is a parameter set (see `species`), and a seed picks one individual of it.
///
/// A tree is a hierarchy of stems: the trunk is level 0, its branches level 1 and so on, up to
/// `levels - 1`; leaves grow on the last level. Each stem is a chain of `curve_res` straight
/// segments, each turned from the last about the stem's local x axis by the curve angles. Every
/// parameter "x" with a companion "x_v" is varied uniformly in [x - x_v, x + x_v] per stem.
/// The numbered sections below refer to the paper.
///
/// Departures from the paper:
/// - The paper is z-up; here the world and each stem's local frame are y-up, the stem growing
///   along its local +y.
/// - Pruning (`PruneRatio`, shape 8, and `ZScale`) is not implemented, nor are helical stems
///   (negative `CurveV`, whose magnitude is used) or fanned leaves (negative `Leaves`).
/// - Attraction up (4.7) rotates each segment towards the vertical by
///   `attraction_up * declination / curve_res`, clamped so it doesn't pass the vertical; the
///   paper weights the same rotation about the stem's local x axis by the cosine of its
///   orientation.
/// - When a stem splits (4.3), each clone's radius is divided by sqrt(clones), so the clones'
///   cross-sections add up to the parent's: "Leonardo's rule", see Christophe Eloy,
///   "Leonardo's Rule, Self-Similarity, and Wind-Induced Stresses in Trees", Physical Review
///   Letters 107, 258101, 2011, doi:10.1103/PhysRevLett.107.258101. The paper keeps the radius.
/// - Negative `rotate` alternates children between two opposite sides (distichous, as in an
///   elm's twigs or a palm's leaflets), starting level with the ground so they make a flat
///   spray; its magnitude is unused. Their variations by `rotate_v` don't accumulate, as a
///   spiral's do, so the spray stays flat.
/// - Leaves are bent towards the sky by `leaf_bend` (0 to 1), after Wolfram Diestel's Arbaro,
///   a Java implementation of the paper (<https://sourceforge.net/projects/arbaro/>); the paper
///   (4.8) mentions orienting leaves towards the light without giving a rule.
///
/// Additions, for irregularity the paper's per-segment variation doesn't give:
/// - `wander`: stems meander between their segments' joints, displaced by smooth (Perlin) noise
///   in proportion to their length, so trunks aren't a few straight pieces. Ken Perlin, "An
///   Image Synthesizer", SIGGRAPH '85, 287-296, doi:10.1145/325334.325247.
/// - `roughness`: stems' cross-sections are irregular rather than circular, again from noise,
///   and the trunk's lobes are unevenly spaced.
/// - `lean`: the whole tree leans, as trees do towards light or away from the wind.
/// - `branch_loss`: the fraction of branches lost, as real trees shed shaded or broken limbs.
/// - `leaf_scale_v`: leaves vary in size.
/// - `leaf_shape` "needles": each leaf is a tuft of needles, for conifers.
///
/// And for the seasons and age (see `crate::material::leaf::Leaf` for the colours):
/// - `autumn`: how far through autumn the tree is. Each leaf turns, then dies, then falls, at
///   its own time: leaves on a shoot turn together, and leaves exposed at the top and outside of
///   the crown turn first (Lee et al. 2003, cited there, found leaves in the sun senesce and
///   redden first). A leaf's exposure, from its height in the crown and its distance out from
///   the trunk, also tints it towards the sunlit autumn colour.
/// - `dead_branches`: dead limbs, more of them low in the crown, where shading kills them first
///   as a tree grows ("self-pruning"). Their bark is a separate mesh, for a weathered material,
///   and they keep only `dead_leaves` of their leaves, dead.
///
/// The seasons draw their random numbers separately, so changing them doesn't change the
/// tree's shape.
use crate::na::{Vector3, UnitQuaternion, Unit};
use crate::geometry::Pcg32;
use crate::noise::PerlinNoise;
use crate::shapes::mesh::vertex_normals;
use crate::shapes::triangle::{Triangle, SmoothTriangle};
use crate::shapes::geometry::{Geometry, Tagged};
use crate::material::leaf::LeafState;
use crate::shapes::bbox::BBox;
use serde_json::Value;
use std::f64::consts::PI;
use std::sync::Arc;

/// The parameters of one level of stems (the paper's `nDownAngle`, `nRotate` etc. for level n).
/// Angles are in degrees.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct StemLevel {
    /// Angle between a child stem and its parent (4.4). With a negative `down_angle_v` it
    /// instead varies with position along the parent, from `down_angle + down_angle_v` at the
    /// base to `down_angle - down_angle_v` at the tip.
    pub down_angle: f64,
    pub down_angle_v: f64,
    /// Angle about the parent between one child and the next (4.4), varied by `rotate_v`.
    /// Any negative value alternates children between opposite sides instead, starting level
    /// with the ground, so they make a flat spray.
    pub rotate: f64,
    pub rotate_v: f64,
    /// Maximum number of child stems of this level on each parent (4.4). For leaves, unused.
    pub branches: f64,
    /// Length relative to the parent (for the trunk, to the tree's scale).
    pub length: f64,
    pub length_v: f64,
    /// 0 to 1: from a cylinder to a cone; 1 to 2: towards a rounded tip; 2 to 3: periodic,
    /// like a string of beads (4.2).
    pub taper: f64,
    /// Number of clones each segment splits into, on average (4.3).
    pub seg_splits: f64,
    pub split_angle: f64,
    pub split_angle_v: f64,
    /// Number of segments.
    pub curve_res: usize,
    /// Total curvature of the stem, or of its first half when `curve_back` is non-zero (4.2).
    pub curve: f64,
    /// Curvature of the second half, for S-shaped stems.
    pub curve_back: f64,
    pub curve_v: f64,
}

impl Default for StemLevel {
    fn default() -> StemLevel {
        StemLevel {
            down_angle: 45., down_angle_v: 10., rotate: 140., rotate_v: 0.,
            branches: 0., length: 0.5, length_v: 0., taper: 1.,
            seg_splits: 0., split_angle: 0., split_angle_v: 0.,
            curve_res: 3, curve: 0., curve_back: 0., curve_v: 0.,
        }
    }
}

/// The whole-tree parameters of the paper's Table 1, named in snake case. `stems[n]` holds the
/// paper's per-level parameters "nX"; the level after the last stems' gives the leaves' angles.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct TreeParams {
    /// Envelope of first-level branch lengths along the trunk, see `shape_ratio`.
    pub shape: u32,
    /// Fraction of the trunk, from the ground, without branches.
    pub base_size: f64,
    /// Height of the tree, in scene units.
    pub scale: f64,
    pub scale_v: f64,
    /// Levels of stems, including the trunk: 1 to 4.
    pub levels: usize,
    /// Trunk radius over trunk length.
    pub ratio: f64,
    /// How quickly radii fall with level: child radius = parent radius * (child length /
    /// parent length) ^ ratio_power.
    pub ratio_power: f64,
    /// Number of lobes around the trunk (as in an oak's buttressed trunk) and their depth.
    pub lobes: u32,
    pub lobe_depth: f64,
    /// Exponential widening of the trunk's base.
    pub flare: f64,
    /// Scale of the trunk's radius (the paper's `0Scale`).
    pub trunk_scale: f64,
    pub trunk_scale_v: f64,
    /// Number of clones the trunk splits into at its base (`0BaseSplits`).
    pub base_splits: usize,
    /// Leaves per stem of the last level.
    pub leaves: f64,
    /// Leaf length, in scene units, and its width as a fraction of that.
    pub leaf_scale: f64,
    pub leaf_scale_x: f64,
    /// Multiplies the number of leaves; the leaves shrink to keep their total area.
    pub leaf_quality: f64,
    /// Variation of each leaf's size, as a fraction of it.
    pub leaf_scale_v: f64,
    /// 0 to 1: how far leaves turn to face the sky.
    pub leaf_bend: f64,
    pub leaf_shape: LeafShape,
    /// Lobes of a `Palmate` or a side of a `Lobed` leaf, or leaflets a side of a `Pinnate`
    /// one; 0 for the shape's own number.
    pub leaf_lobes: u32,
    /// How far a leaf folds up along its midrib (as its sides rise per unit across) and curls
    /// along its length (its tip's rise over its length; negative, it droops): leaves are
    /// rarely flat. 0 for flat.
    pub leaf_fold: f64,
    pub leaf_curl: f64,
    /// Tendency of stems of level 2 and above to turn upwards (or, negative, to droop).
    pub attraction_up: f64,
    /// How far stems meander from their segments, as a fraction of their length.
    pub wander: f64,
    /// Irregularity of stems' cross-sections, as a fraction of their radius.
    pub roughness: f64,
    /// Lean of the whole tree from the vertical, in degrees.
    pub lean: f64,
    pub lean_v: f64,
    /// Fraction of branches (not leaves) lost.
    pub branch_loss: f64,
    /// How far through autumn the tree is: 0 in summer, all green; by 1, every leaf has turned,
    /// died and (see `leaf_fall`) fallen. Each leaf does so at its own time.
    pub autumn: f64,
    /// Spread of the times at which leaves start to turn, as a fraction of the season: 0 for
    /// all at once, up to 0.95.
    pub autumn_v: f64,
    /// Fraction of dead leaves that fall; less than 1 for species that keep their dead leaves
    /// through winter, as young oaks and beeches do.
    pub leaf_fall: f64,
    /// Fraction of branches that are dead, more of them low in the crown; with everything on
    /// them.
    pub dead_branches: f64,
    /// Fraction of a dead branch's leaves still hanging on it, dead.
    pub dead_leaves: f64,
    pub stems: Vec<StemLevel>,
    /// How the plant grows: by Weber and Penn's branching stems, or as one of the desert
    /// plants of `crate::procedural::succulent`, which read some of these fields differently.
    pub form: PlantForm,
}

/// How a plant is built.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum PlantForm {
    /// Branching stems, after Weber and Penn: trees and bushes.
    #[default]
    Branching,
    /// A ribbed column with upturned arms (`succulent`).
    Saguaro,
    /// A single squat, ribbed body.
    Barrel,
    /// Chains of flattened pads.
    PricklyPear,
    /// A rosette of thick, spined leaves.
    Agave,
    /// A fan of long, whip-like canes.
    Ocotillo,
    /// A dense, rounded mound of small leaves on a few twisted stems: sagebrush, rabbitbrush.
    Mound,
    /// A pseudostem of leaf sheaths crowned by huge, arching, wind-torn leaves: bananas
    /// (`musa`).
    Musa,
}

/// The shape of a leaf: its outline, `leaf_scale` long and `leaf_scale_x` of that wide (see
/// `leaf_template`, which draws them). Botanists' terms for leaf outlines, as in Michael G.
/// Simpson, "Plant Systematics", 3rd ed., Academic Press, 2019, ch. 9 (the Leaf Architecture
/// Working Group's "Manual of Leaf Architecture", 1999, has the same with drawings).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum LeafShape {
    /// A flat, pointed oval in four triangles: cheap, for leaves seen from afar.
    Oval,
    /// A tuft of five needles fanned about the leaf's direction, each `leaf_scale` long and
    /// `leaf_scale_x` of that wide at its base.
    Needles,
    /// Widest below the middle, tapering to a long point: willow, olive, oleander, bamboo.
    Lanceolate,
    /// Egg-shaped, widest below the middle, the tip drawn out (acuminate): beech, hornbeam,
    /// cherry, magnolia.
    Ovate,
    /// Widest at the middle, both ends alike: elliptic, as rhododendron, coffee, laurel.
    Elliptic,
    /// Widest beyond the middle, narrowing to the stalk: obovate, as hazel's and alder's.
    Obovate,
    /// Round: aspen, redbud, eucalyptus's young leaves.
    Orbicular,
    /// Heart-shaped, with rounded lobes either side of the stalk: lime, catalpa, redbud.
    Cordate,
    /// Triangular, its base straight across: poplars, birch.
    Deltoid,
    /// Palmately lobed, its lobes (`leaf_lobes`, 3 to 7, default 5) radiating from the stalk:
    /// maples, plane, sweetgum, fig.
    Palmate,
    /// Pinnately lobed, rounded lobes (`leaf_lobes` a side, default 5) along the midrib:
    /// oaks.
    Lobed,
    /// A fan, notched at its middle: ginkgo.
    Fan,
    /// Compound: leaflets (`leaf_lobes` pairs, default 4, and one at the tip) along a
    /// stalk, each `leaf_scale_x` as wide as it is long: ash, walnut, rowan, elder, sumac.
    Pinnate,
    /// Compound: leaflets (`leaf_lobes`, default 5) radiating from the stalk's end like a
    /// hand's fingers, the middle ones longest, each `leaf_scale_x` as wide as it is long:
    /// horse chestnut, kapok, baobab, schefflera.
    Digitate,
}

impl Default for TreeParams {
    fn default() -> TreeParams {
        TreeParams {
            shape: 0, base_size: 0.3, scale: 10., scale_v: 0., levels: 3,
            ratio: 0.015, ratio_power: 1.2, lobes: 0, lobe_depth: 0., flare: 0.5,
            trunk_scale: 1., trunk_scale_v: 0., base_splits: 0,
            leaves: 25., leaf_scale: 0.15, leaf_scale_x: 0.6, leaf_quality: 1., leaf_scale_v: 0.2,
            leaf_bend: 0.3, leaf_shape: LeafShape::Oval, leaf_lobes: 0, leaf_fold: 0., leaf_curl: 0., attraction_up: 0.5,
            wander: 0.035, roughness: 0.15, lean: 0., lean_v: 4., branch_loss: 0.08,
            autumn: 0., autumn_v: 0.5, leaf_fall: 1., dead_branches: 0., dead_leaves: 0.1,
            stems: vec![StemLevel::default(); 4], form: PlantForm::Branching,
        }
    }
}

impl TreeParams {
    /// The parameters for stems (or leaves) of `level`; levels past the last listed reuse it.
    pub fn level(&self, level: usize) -> &StemLevel {
        &self.stems[level.min(self.stems.len() - 1)]
    }
}

/// The paper's ShapeRatio (4.4): the length of a first-level branch, relative to the longest,
/// at `ratio` = (distance from the trunk's tip) / (length of the branched part of the trunk), so
/// 0 at the top of the tree and 1 at the lowest branch. The shapes are 0 conical, 1 spherical,
/// 2 hemispherical, 3 cylindrical, 4 tapered cylindrical, 5 flame, 6 inverse conical and 7 tend
/// flame. 8, the pruning envelope, isn't implemented and is treated as cylindrical.
pub fn shape_ratio(shape: u32, ratio: f64) -> f64 {
    let ratio = ratio.clamp(0., 1.);
    match shape {
        0 => 0.2 + 0.8 * ratio,
        1 => 0.2 + 0.8 * (PI * ratio).sin(),
        2 => 0.2 + 0.8 * (0.5 * PI * ratio).sin(),
        4 => 0.5 + 0.5 * ratio,
        5 => if ratio <= 0.7 { ratio / 0.7 } else { (1. - ratio) / 0.3 },
        6 => 1. - 0.8 * ratio,
        7 => if ratio <= 0.7 { 0.5 + 0.5 * ratio / 0.7 } else { 0.5 + 0.5 * (1. - ratio) / 0.3 },
        _ => 1.,
    }
}

/// The radius of a stem of base radius `radius`, length `length` and the given taper at
/// fraction `z` of the way along it (4.2).
pub fn taper_radius(taper: f64, radius: f64, length: f64, z: f64) -> f64 {
    let unit_taper = if taper <= 1. { taper } else if taper <= 2. { 2. - taper } else { 0. };
    let taper_z = radius * (1. - unit_taper * z);
    if taper < 1. {
        return taper_z;
    }
    if taper_z <= 0. {
        return 0.;
    }
    let z2 = (1. - z) * length;
    let depth = if taper < 2. || z2 < taper_z { 1. } else { taper - 2. };
    let z3 = if taper < 2. { z2 } else { (z2 - 2. * taper_z * (z2 / (2. * taper_z) + 0.5).floor()).abs() };
    if taper < 2. && z3 >= taper_z {
        taper_z
    } else {
        (1. - depth) * taper_z + depth * (taper_z * taper_z - (z3 - taper_z).powi(2)).max(0.).sqrt()
    }
}

/// The trunk's flare (4.2): its radius at fraction `z` up it is multiplied by this.
fn flare(flare: f64, z: f64) -> f64 {
    let y = (1. - 8. * z).max(0.);
    flare * (100f64.powf(y) - 1.) / 100. + 1.
}

fn rot_x(degrees: f64) -> UnitQuaternion<f64> {
    UnitQuaternion::from_axis_angle(&Vector3::x_axis(), degrees.to_radians())
}

fn rot_y(degrees: f64) -> UnitQuaternion<f64> {
    UnitQuaternion::from_axis_angle(&Vector3::y_axis(), degrees.to_radians())
}

/// Angle in degrees between the direction a frame grows along and the vertical.
fn declination(frame: &UnitQuaternion<f64>) -> f64 {
    (frame * Vector3::y()).y.clamp(-1., 1.).acos().to_degrees()
}

/// Turn `frame` by `degrees` towards the vertical (or away, if negative), about the horizontal
/// axis perpendicular to its direction, stopping at the vertical.
fn towards_vertical(frame: UnitQuaternion<f64>, degrees: f64) -> UnitQuaternion<f64> {
    let dir = frame * Vector3::y();
    let decl = declination(&frame);
    let degrees = degrees.clamp(-(180. - decl), decl);
    match Unit::try_new(dir.cross(&Vector3::y()), 1e-9) {
        Some(axis) => UnitQuaternion::from_axis_angle(&axis, degrees.to_radians()) * frame,
        None => frame,
    }
}

/// The triangles of a generated tree.
pub struct TreeMesh {
    pub bark: Vec<Arc<SmoothTriangle>>,
    /// The bark of dead branches.
    pub dead_bark: Vec<Arc<SmoothTriangle>>,
    /// Each leaf's triangles, consecutively, tagged with the leaf's number.
    pub leaves: Vec<Arc<Tagged<Triangle>>>,
    /// The number of triangles in each leaf.
    pub leaf_triangles: usize,
    /// Each leaf's state, by its number.
    pub leaf_states: Vec<LeafState>,
}

/// A leaf as grown, before the season is applied.
struct LeafInfo {
    centre: Vector3<f64>,
    /// When the shoot it grows on turns, -1 to 1: its leaves turn together.
    shoot: f64,
    dead: bool,
}

/// One stem being grown: what its children and its mesh need to know.
struct Stem {
    level: usize,
    length: f64,
    radius: f64,
    /// Length of the trunk without branches; 0 for other stems.
    base_length: f64,
    /// This stem's maximum length relative to its parent, as drawn for it.
    length_max: f64,
    /// Number of child stems or leaves along the whole stem (before splits share them out).
    children: f64,
    leaves: bool,
    /// Where in noise space this stem's irregularities come from, so each stem has its own.
    noise_at: Vector3<f64>,
    /// When this stem's leaves turn in autumn, -1 (early) to 1 (late).
    shoot: f64,
    dead: bool,
}

/// Where the next split, child or leaf falls: fractional parts carried along a stem, as error
/// diffusion (4.3) rather than rounding each segment's count independently.
#[derive(Clone, Copy)]
struct Carry {
    splits: f64,
    children: f64,
    rotate: f64,
}

struct Generator<'a> {
    p: &'a TreeParams,
    rng: Pcg32,
    /// For the seasons and age, so they don't change the tree's shape.
    season_rng: Pcg32,
    noise: PerlinNoise,
    bark: Vec<Arc<SmoothTriangle>>,
    dead_bark: Vec<Arc<SmoothTriangle>>,
    leaves: Vec<Triangle>,
    leaf_info: Vec<LeafInfo>,
    /// Every leaf's triangles, in its own frame (`leaf_template`).
    template: Vec<LeafTriangle>,
    /// Phase of the trunk's lobes.
    lobe_phase: f64,
}

impl Generator<'_> {
    fn uniform(&mut self) -> f64 {
        self.rng.next_f64()
    }

    /// `x` varied uniformly by up to `v` either way.
    fn vary(&mut self, x: f64, v: f64) -> f64 {
        x + (self.uniform() * 2. - 1.) * v
    }

    /// Two octaves of Perlin noise, about zero: mostly within +-0.5, at most +-1.
    fn signed_noise(&self, x: f64, y: f64, z: f64) -> f64 {
        2. * self.noise.fbm(x, y, z, 2, 0.5, 2.) - 1.
    }

    /// How far `s` meanders from its segments at fraction `z` along it. The displacement is a
    /// smooth noise field in world space, so a stem's clones, which share its field, stay joined
    /// where they split; it fades in over the stem's first quarter, so the stem stays attached
    /// to its parent (or the ground).
    fn wander(&self, s: &Stem, z: f64) -> Vector3<f64> {
        if self.p.wander == 0. {
            return Vector3::zeros();
        }
        // About three bends along every stem.
        let n = |o: f64| self.signed_noise(s.noise_at.x + o, s.noise_at.y + 3. * z, s.noise_at.z);
        let d = Vector3::new(n(0.), n(31.4), n(62.8));
        d * self.p.wander * s.length * (4. * z).min(1.)
    }

    /// Grow a stem of `level` from `origin` along `frame`'s +y, and everything on it.
    /// `parent` is the parent's length and this stem's offset along it, None for the trunk.
    #[allow(clippy::too_many_arguments)]
    fn stem(&mut self, level: usize, origin: Vector3<f64>, frame: UnitQuaternion<f64>,
            length: f64, radius: f64, length_max: f64, parent: Option<(f64, f64)>, dead: bool) {
        let p = self.p;
        let leaves = level + 1 >= p.levels;
        let children = if leaves {
            // 4.8: more leaves on branches that leave their parent further out.
            let r = parent.map_or(1., |(parent_length, offset)| offset / parent_length);
            p.leaves.abs() * shape_ratio(4, r) * p.leaf_quality
        } else if level == 0 {
            p.level(1).branches
        } else {
            // 4.4: longer stems carry more children.
            let parent_length = parent.unwrap().0;
            p.level(level + 1).branches * (0.2 + 0.8 * (length / parent_length) / length_max)
        };
        let noise_at = Vector3::new(self.uniform(), self.uniform(), self.uniform()) * 1000.;
        let s = Stem {
            level, length, radius, length_max, children, leaves, noise_at, dead,
            shoot: self.season_rng.next_f64() * 2. - 1.,
            base_length: if level == 0 { p.base_size * length } else { 0. },
        };
        // Alternating children start out level with the ground, so they make flat sprays, as a
        // fir's twigs or a palm's leaflets do; others start anywhere.
        let rotate = if p.level(level + 1).rotate < 0. {
            let (x, z) = (frame * Vector3::x(), frame * Vector3::z());
            (-z.y).atan2(x.y).to_degrees()
        } else {
            self.uniform() * 360.
        };
        let carry = Carry { splits: 0., children: self.uniform(), rotate };
        self.segments(&s, 0, origin, frame, 1., carry, 0., false);
    }

    /// Grow `s` from segment `first` on, as one tube: splitting off clones (which grow their own
    /// tubes) and adding children as it goes. `share` is the fraction of the stem's children
    /// and cross-section this clone carries.
    #[allow(clippy::too_many_arguments)]
    fn segments(&mut self, s: &Stem, first: usize, origin: Vector3<f64>, mut frame: UnitQuaternion<f64>,
                mut share: f64, mut carry: Carry, mut curve_correction: f64, mut split_done: bool) {
        let p = self.p;
        let lp = p.level(s.level);
        let n = lp.curve_res.max(1);
        let seg_length = s.length / n as f64;
        // Each segment's start, frame and share; then the end point.
        let mut segs: Vec<(Vector3<f64>, UnitQuaternion<f64>, f64)> = vec![];
        let mut pos = origin;

        for i in first .. n {
            // 4.3: splits, at the base of the trunk or along any stem.
            let clones = if split_done {
                split_done = false;
                0
            } else if i == 0 && s.level == 0 {
                p.base_splits
            } else if i > 0 {
                let want = lp.seg_splits + carry.splits;
                let k = want.round().max(0.);
                carry.splits = want - k;
                k as usize
            } else {
                0
            };
            if clones > 0 {
                let angle = (self.vary(lp.split_angle, lp.split_angle_v) - declination(&frame)).max(0.);
                let spread = 360. / (clones + 1) as f64;
                let jitter = self.uniform() * 360.;
                share /= (clones + 1) as f64;
                // The remaining segments turn back by the split angle, so the clones diverge but
                // keep the stem's overall direction, as the paper's trunk splits do.
                let back = angle / (n - i) as f64;
                for c in 1 ..= clones {
                    let f = frame * rot_y(jitter + spread * c as f64) * rot_x(angle);
                    let mut clone_carry = carry;
                    clone_carry.rotate = self.uniform() * 360.;
                    self.segments(s, i, pos, f, share, clone_carry, curve_correction - back, true);
                }
                frame = frame * rot_y(jitter) * rot_x(angle);
                curve_correction -= back;
            }

            let z0 = i as f64 / n as f64;
            let dir = frame * Vector3::y();
            self.children(s, &frame, pos, dir, z0, share, &mut carry);
            segs.push((pos, frame, share));
            pos += dir * seg_length;

            // 4.2: curvature for the next segment.
            let curve = if lp.curve_back == 0. {
                lp.curve / n as f64
            } else if i < n / 2 {
                lp.curve / (n as f64 / 2.)
            } else {
                lp.curve_back / (n as f64 / 2.)
            };
            let curve = self.vary(curve, lp.curve_v.abs() / n as f64) + curve_correction;
            frame *= rot_x(curve);
            if s.level >= 2 {
                // 4.7: attraction up.
                frame = towards_vertical(frame, p.attraction_up * declination(&frame) / n as f64);
            }
        }
        segs.push((pos, frame, share));
        self.tube(s, first, &segs);
    }

    /// Add the child stems or leaves growing from the segment of `s` starting at `pos`, `z0` of
    /// the way along it.
    #[allow(clippy::too_many_arguments)]
    fn children(&mut self, s: &Stem, frame: &UnitQuaternion<f64>, pos: Vector3<f64>, dir: Vector3<f64>,
                z0: f64, share: f64, carry: &mut Carry) {
        let p = self.p;
        if s.children <= 0. || (s.leaves && p.leaf_scale <= 0.) {
            return;
        }
        let n = p.level(s.level).curve_res.max(1) as f64;
        let z1 = z0 + 1. / n;
        // Children grow above the trunk's base, anywhere on other stems.
        let zmin = s.base_length / s.length;
        let (a, b) = (z0.max(zmin), z1);
        if b <= a {
            return;
        }
        let want = s.children * share * (b - a) / (1. - zmin) + carry.children;
        let count = want.floor();
        carry.children = want - count;
        let count = count as usize;
        let cp = p.level(s.level + 1);
        for k in 0 .. count {
            let z = a + (b - a) * (k as f64 + self.uniform()) / count as f64;
            let offset = z * s.length;
            let at = pos + dir * (z - z0) * s.length + self.wander(s, z);

            // 4.4: angles.
            let down = if cp.down_angle_v >= 0. {
                self.vary(cp.down_angle, cp.down_angle_v)
            } else {
                let r = (s.length - offset) / (s.length - s.base_length);
                cp.down_angle + cp.down_angle_v * (1. - 2. * shape_ratio(0, r))
            };
            // A spiral's variations accumulate, as in the paper; a spray's stay about its plane.
            let rotate = if cp.rotate >= 0. {
                carry.rotate += self.vary(cp.rotate, cp.rotate_v);
                carry.rotate
            } else {
                carry.rotate += 180.;
                self.vary(carry.rotate, cp.rotate_v)
            };
            let f = frame * rot_y(rotate) * rot_x(down);

            if s.leaves {
                self.leaf(at, f, s);
                continue;
            }

            if self.uniform() < p.branch_loss {
                continue;
            }

            // 4.4: lengths and radii.
            let length_max = self.vary(cp.length, cp.length_v);
            let length = if s.level == 0 {
                let r = (s.length - offset) / (s.length - s.base_length);
                s.length * length_max * shape_ratio(p.shape, r)
            } else {
                length_max * (s.length - 0.6 * offset)
            };
            if length <= 0. {
                continue;
            }
            let parent_radius = taper_radius(p.level(s.level).taper, s.radius, s.length, z) * share.sqrt();
            let radius = (s.radius * (length / s.length).powf(p.ratio_power)).min(parent_radius);
            if radius <= 0. {
                continue;
            }
            // Dead limbs: more low on the trunk, where the crown shades them.
            let p_dead = if s.level == 0 { p.dead_branches * 2. * (1. - z) } else { p.dead_branches };
            let dead = s.dead || (p.dead_branches > 0. && self.season_rng.next_f64() < p_dead);
            self.stem(s.level + 1, at, f, length, radius, length_max, Some((s.length, offset)), dead);
        }
    }

    /// A leaf with its stalk at `at`, in the plane of `frame`'s x and y axes, growing along y.
    fn leaf(&mut self, at: Vector3<f64>, frame: UnitQuaternion<f64>, s: &Stem) {
        let p = self.p;
        // Face the sky: first flip a leaf facing down over (leaves have no back), then turn it
        // `leaf_bend` of the way to face straight up.
        let frame = if (frame * Vector3::z()).y < 0. { frame * rot_y(180.) } else { frame };
        let frame = match UnitQuaternion::rotation_between(&(frame * Vector3::z()), &Vector3::y()) {
            Some(r) => UnitQuaternion::identity().slerp(&r, p.leaf_bend.clamp(0., 1.)) * frame,
            None => frame,
        };
        let length = p.leaf_scale / p.leaf_quality.max(1e-6).sqrt() * self.vary(1., p.leaf_scale_v).max(0.1);
        let half_width = 0.5 * length * p.leaf_scale_x;
        if p.leaf_shape == LeafShape::Needles {
            // Five needles splayed 30 degrees from the leaf's direction, evenly round it.
            let turn = self.uniform() * 72.;
            for k in 0 .. 5 {
                let f = frame * rot_y(turn + 72. * k as f64) * rot_x(30.);
                let pt = |x: f64, y: f64| at + f * Vector3::new(x * half_width, y * length, 0.);
                self.leaves.push(Triangle::new(pt(-1., 0.), pt(1., 0.), pt(0., 1.)));
            }
            self.leaf_info.push(LeafInfo { centre: at + frame * Vector3::y() * (0.5 * length), shoot: s.shoot, dead: s.dead });
            return;
        }
        // Its outline (`leaf_template`), folded and curled; each corner's place on the leaf
        // (or leaflet) its texture coordinates.
        let (fold, curl) = (p.leaf_fold, p.leaf_curl);
        let pt = |q: [f64; 2], uv: [f32; 2]| {
            let rise = fold * (uv[0] as f64).abs() + curl * q[1] * q[1];
            at + frame * (Vector3::new(q[0], q[1], rise) * length)
        };
        for t in &self.template {
            let [a, b, c] = [0, 1, 2].map(|k| pt(t.p[k], t.uv[k]));
            self.leaves.push(Triangle::new(a, b, c).with_uv(t.uv));
        }
        self.leaf_info.push(LeafInfo { centre: at + frame * Vector3::y() * (0.5 * length), shoot: s.shoot, dead: s.dead });
    }

    /// A tube along the segments of `s` from segment `first`: each a start point, frame and the
    /// share of the stem's cross-section this clone has, with the end point last.
    fn tube(&mut self, s: &Stem, first: usize, segs: &[(Vector3<f64>, UnitQuaternion<f64>, f64)]) {
        let p = self.p;
        let lp = p.level(s.level);
        let n = lp.curve_res.max(1);
        let sides = [20, 10, 6, 4][s.level.min(3)];
        // Rings: enough to follow the meander, and more for the trunk's flared base and for
        // rounded tips.
        let per_seg = if s.level == 0 { 4 } else if s.level == 1 && p.wander > 0. { 2 } else { 1 };
        let mut rings: Vec<(Vector3<f64>, UnitQuaternion<f64>, f64, f64)> = vec![];
        for (j, w) in segs.windows(2).enumerate() {
            let ((a, fa, share), (b, _, _)) = (w[0], w[1]);
            let z0 = (first + j) as f64 / n as f64;
            // At a joint, the ring lies halfway between the two segments' directions.
            let joint = if j == 0 { fa } else { segs[j - 1].1.slerp(&fa, 0.5) };
            let sub = if s.level == 0 && z0 < 0.125 { 8 } else if lp.taper > 1. { per_seg.max(3) } else { per_seg };
            for k in 0 .. sub {
                let t = k as f64 / sub as f64;
                rings.push((a + (b - a) * t, if k == 0 { joint } else { fa }, z0 + t / n as f64, share));
            }
        }
        let (end, end_frame, end_share) = segs[segs.len() - 1];
        rings.push((end, end_frame, 1., end_share));

        // Bumps: noise sampled on a cylinder, each about four rings long and a sixth of the way
        // round, so the surface is irregular without aliasing between rings.
        let along = (per_seg * n) as f64 / 4.;
        let mut positions = vec![];
        let mut outs = vec![];
        for (c, f, z, share) in &rings {
            let mut r = taper_radius(lp.taper, s.radius * share.sqrt(), s.length, *z);
            if s.level == 0 {
                r *= flare(p.flare, *z);
            }
            let centre = c + self.wander(s, *z);
            for i in 0 .. sides {
                let theta = 2. * PI * i as f64 / sides as f64;
                let (x, y, w) = (s.noise_at.x + theta.cos(), s.noise_at.y + z * along, s.noise_at.z + theta.sin());
                let bump = 1. + p.roughness * self.signed_noise(x, y, w);
                let lobed = if s.level == 0 && p.lobes > 0 {
                    // Lobes unevenly spaced round the trunk, by warping the angle with noise.
                    let warp = 1.5 * self.noise.noise(x + 7.7, 0.3 * y, w);
                    1. + p.lobe_depth * (p.lobes as f64 * theta + self.lobe_phase + warp).sin()
                } else { 1. };
                let out = f * Vector3::new(theta.cos(), 0., theta.sin());
                positions.push(centre + out * r * bump * lobed);
                outs.push(out);
            }
        }
        let mut triangles = vec![];
        for ring in 0 .. rings.len() - 1 {
            for i in 0 .. sides {
                let j = (i + 1) % sides;
                let (a, b, c, d) = (ring * sides + i, ring * sides + j, (ring + 1) * sides + j, (ring + 1) * sides + i);
                // Wound so the normals face out.
                triangles.push([a, c, b]);
                triangles.push([a, d, c]);
            }
        }
        // Normals from the surface itself, so the bumps are shaded; where it degenerates (a
        // tapered tip), the outward direction.
        let normals = vertex_normals(&positions, &triangles);
        let normal = |k: usize| if normals[k] == Vector3::zeros() { outs[k] } else { normals[k] };
        for [a, b, c] in triangles {
            let (x, y, z) = (positions[a], positions[b], positions[c]);
            if (y - x).cross(&(z - x)).norm() > 1e-14 {
                let t = Arc::new(SmoothTriangle::new(x, y, z, normal(a), normal(b), normal(c)));
                if s.dead { self.dead_bark.push(t) } else { self.bark.push(t) }
            }
        }
    }
}

/// A triangle of a leaf's outline, in the leaf's own frame in units of its length (its stalk
/// at the origin, its midrib up y to its tip at y = 1, facing +z), and where each corner is on
/// its leaf or leaflet: across its midrib (in units of its length, signed, + to the right) and
/// along it (0 at its stalk, 1 at its tip). These are the leaf texture's coordinates
/// (`crate::material::leaf::LeafTexture`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LeafTriangle {
    pub p: [[f64; 2]; 3],
    pub uv: [[f32; 2]; 3],
}

/// The triangles of a leaf of `shape`, `width` as wide as it is long (a leaflet's, for a
/// compound leaf), with `lobes` lobes (or leaflet pairs; 0 for the shape's own number).
///
/// Each outline is its right half, points from the stalk to the tip, each joined to a point
/// on the midrib (its anchor): a strip of triangles between the midrib and the edge, which
/// is a fan where the anchors are one point. The left half mirrors it.
pub fn leaf_template(shape: LeafShape, width: f64, lobes: u32) -> Vec<LeafTriangle> {
    use LeafShape::*;
    // A profile: half-widths (as fractions of the widest) at points along the midrib, the
    // ones between the stalk and the tip fanned from a point on the midrib `mid` of the way up
    // (four triangles a side: the leaf's outline in a few, as most leaves are seen).
    let profile = |f: &dyn Fn(f64) -> f64, ys: &[f64], mid: f64| -> Vec<[f64; 3]> {
        let last = ys.len() - 1;
        ys.iter().enumerate().map(|(i, &y)| [0.5 * f(y).max(0.), y, if i == 0 || i == last { y } else { mid }]).collect()
    };
    const ALONG: [f64; 5] = [0., 0.2, 0.5, 0.78, 1.];
    let outline: Vec<[f64; 3]> = match shape {
        Oval | Needles => {
            // The four triangles of the original oval: stalk, two pairs of edge points and tip.
            let w = 0.5 * width;
            let at = |x: f64, y: f64| [x * w, y];
            let f = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| LeafTriangle { p: [a, b, c], uv: [a, b, c].map(|q| [q[0] as f32, q[1] as f32]) };
            let (base, tip) = (at(0., 0.), at(0., 1.));
            let (l1, r1, l2, r2) = (at(-0.9, 0.3), at(0.9, 0.3), at(-0.75, 0.65), at(0.75, 0.65));
            return vec![f(base, r1, l1), f(l1, r1, r2), f(l1, r2, l2), f(l2, r2, tip)];
        },
        Lanceolate => profile(&|y| (PI * y.powf(0.75)).sin().powf(0.9), &[0., 0.15, 0.4, 0.7, 1.], 0.4),
        Ovate => profile(&|y| (PI * y.powf(0.62)).sin().powf(0.75), &[0., 0.15, 0.4, 0.72, 1.], 0.45),
        Elliptic => profile(&|y| (PI * y).sin().powf(0.7), &ALONG, 0.5),
        Obovate => profile(&|y| (PI * y.powf(1.5)).sin().powf(0.75), &[0., 0.3, 0.6, 0.85, 1.], 0.55),
        Orbicular => profile(&|y| (1. - (2. * y - 1.).powi(2)).max(0.).powf(0.45), &[0., 0.12, 0.45, 0.82, 1.], 0.5),
        Deltoid => profile(&|y| if y < 0.2 { (y / 0.2).powf(0.4) } else { (1. - (y - 0.2) / 0.8).powf(0.9) }, &[0., 0.06, 0.2, 0.55, 1.], 0.35),
        Cordate => {
            // Rounded lobes either side of the stalk's notch and the blade to the tip, fanned
            // from a point above the notch.
            let fan = 0.35;
            vec![[0., 0., 0.], [0.22, -0.06, fan], [0.47, 0.14, fan], [0.45, 0.48, fan],
                 [0.22, 0.8, fan], [0., 1., 1.]]
        },
        Palmate => {
            // Lobes radiating from a point just above the stalk, the middle one longest: each a
            // broad wedge, its sides parallel a little way then closing to a point, between
            // rounded sinuses reaching less than halfway in (Acer's). Points by angle from the
            // midrib, from the stalk round to the tip, fanned from that point.
            let n = if lobes == 0 { 5 } else { lobes.clamp(3, 9) } as usize;
            let spread = (40. + 16. * n as f64).min(150.).to_radians();
            let centre = 0.15;
            let half = (n as f64 - 1.) / 2.;
            let step = spread / half;
            let lobe = |k: usize| { let a = (k as f64 - half) / half; (a * spread, 1. - 0.45 * a * a) };
            let sinus = 0.42;
            let (outer, outer_r) = lobe(n - 1);
            let mut polar = vec![(PI, centre), ((outer + 0.75 * step).min(PI - 0.1), 0.3 * outer_r)];
            for k in (n / 2 .. n).rev() {
                let (a, r) = lobe(k);
                // Its outer shoulder, its tip, and (but for the middle lobe, which ends at its
                // tip) its inner shoulder and the sinus beyond.
                polar.push((a + 0.28 * step, 0.72 * r));
                polar.push((a, r));
                if (k as f64) > half {
                    polar.push((a - 0.28 * step, 0.72 * r));
                    polar.push((a - 0.5 * step, sinus * r.min(lobe(k - 1).1)));
                }
            }
            let mut pts: Vec<[f64; 2]> = polar.iter().map(|&(a, r)| [r * a.sin(), centre + r * a.cos()]).collect();
            // A leaf of an even number of lobes ends at the sinus between the middle two.
            if let Some(last) = pts.last_mut() { last[0] = 0.; }
            normalised(&pts, centre)
        },
        Lobed => {
            // Rounded lobes along the midrib, widest beyond its middle (Quercus robur's), each
            // a bulge of two points between sinuses reaching halfway in; fanned from three
            // points on the midrib, so the lobes take few triangles.
            let n = if lobes == 0 { 4 } else { lobes.clamp(2, 9) } as usize;
            let anchor = |y: f64| [0.25, 0.5, 0.75][((y * 3.) as usize).min(2)];
            let mut pts = vec![[0., 0., 0.], [0.1, 0.03, 0.25]];
            let (start, end) = (0.06, 0.9);
            let d = (end - start) / n as f64;
            for k in 0 .. n {
                let y0 = start + d * k as f64;
                let env = (PI * (0.08 + 0.84 * (y0 + 0.5 * d).powf(1.25))).sin().max(0.3);
                pts.push([0.46 * env, y0 + 0.3 * d, anchor(y0 + 0.5 * d)]);
                pts.push([0.48 * env, y0 + 0.75 * d, anchor(y0 + 0.5 * d)]);
                if k + 1 < n {
                    pts.push([0.22 * env, y0 + d, anchor(y0 + d)]);
                }
            }
            pts.push([0., 1., 1.]);
            pts
        },
        Fan => {
            // A narrow wedge from the stalk, spreading to a wavy outer edge notched at the
            // middle, fanned from a point a third of the way up.
            let pts = [[0., 0.], [0.05, 0.12], [0.2, 0.32], [0.42, 0.56], [0.5, 0.71], [0.45, 0.86],
                       [0.3, 0.96], [0.13, 1.], [0.04, 0.96], [0., 0.84]];
            normalised(&pts, 0.32)
        },
        Pinnate => {
            // Leaflets in opposite pairs along the stalk (its first fifth bare) and one at the
            // tip, each an oval leaflet of four triangles with its own place on it.
            let pairs = if lobes == 0 { 4 } else { lobes.clamp(1, 12) } as usize;
            let len = 1.6 / (pairs as f64 + 2.).sqrt() * 0.75;
            let leaflet = leaf_template(Oval, width, 0);
            let mut out = vec![];
            let mut place = |at: [f64; 2], angle: f64, size: f64| {
                let (c, s_) = (angle.cos(), angle.sin());
                for t in &leaflet {
                    let p = t.p.map(|q| [at[0] + size * (c * q[0] + s_ * q[1]), at[1] + size * (-s_ * q[0] + c * q[1])]);
                    out.push(LeafTriangle { p, uv: t.uv });
                }
            };
            for k in 0 .. pairs {
                let y = 0.2 + (1. - len - 0.2) * k as f64 / pairs.max(1) as f64;
                let size = len * (0.85 + 0.15 * k as f64 / pairs as f64);
                place([0., y], 1.1, size);
                place([0., y], -1.1, size);
            }
            place([0., 1. - len], 0., len);
            return out;
        },
        Digitate => {
            // Oval leaflets of four triangles fanned from the end of a stalk a fifth of the
            // leaf long.
            let n = if lobes == 0 { 5 } else { lobes.clamp(3, 9) } as usize;
            let spread = (20. + 14. * n as f64).min(130.).to_radians();
            let leaflet = leaf_template(Oval, width, 0);
            let half = (n as f64 - 1.) / 2.;
            let mut out = vec![];
            for k in 0 .. n {
                let a = (k as f64 - half) / half;
                let (angle, size) = (a * spread, 0.8 * (1. - 0.4 * a * a));
                let (c, s_) = (angle.cos(), angle.sin());
                for t in &leaflet {
                    let p = t.p.map(|q| [size * (c * q[0] + s_ * q[1]), 0.2 + size * (-s_ * q[0] + c * q[1])]);
                    out.push(LeafTriangle { p, uv: t.uv });
                }
            }
            return out;
        },
    };
    strip(&outline, width)
}

/// An outline's right half fanned from the point `centre` up its midrib, scaled to a leaf 1
/// long whose widest is 1 (half-widths 0.5).
fn normalised(pts: &[[f64; 2]], centre: f64) -> Vec<[f64; 3]> {
    let (low, high) = pts.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), q| (l.min(q[1]), h.max(q[1])));
    let long = high - low.min(0.);
    let wide = 2. * pts.iter().map(|q| q[0].abs()).fold(0., f64::max);
    pts.iter().map(|q| [q[0] / wide, q[1] / long, centre / long]).collect()
}

/// The triangles between a leaf's right half `outline` (points from stalk to tip, each with
/// its anchor's height on the midrib, as fractions of the widest) and its midrib, and their
/// mirror images, `width` as wide as long.
fn strip(outline: &[[f64; 3]], width: f64) -> Vec<LeafTriangle> {
    let point = |q: [f64; 2]| LeafTriangle { p: [q; 3], uv: [[q[0] as f32, q[1] as f32]; 3] };
    let tri = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| -> Option<LeafTriangle> {
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
        (area.abs() > 1e-9).then(|| LeafTriangle {
            p: [a, b, c],
            uv: [point(a).uv[0], point(b).uv[0], point(c).uv[0]],
        })
    };
    let mut right = vec![];
    for w in outline.windows(2) {
        let (p, q) = ([w[0][0] * width, w[0][1]], [w[1][0] * width, w[1][1]]);
        let (a, b) = ([0., w[0][2]], [0., w[1][2]]);
        right.extend(tri(a, p, q));
        right.extend(tri(a, q, b));
    }
    let mirror = |t: &LeafTriangle| LeafTriangle {
        p: [t.p[0], t.p[2], t.p[1]].map(|q| [-q[0], q[1]]),
        uv: [t.uv[0], t.uv[2], t.uv[1]].map(|q| [-q[0], q[1]]),
    };
    let left: Vec<LeafTriangle> = right.iter().map(mirror).collect();
    right.into_iter().chain(left).collect()
}

/// Generate the tree `p` describes, chosen by `seed`, with its base at `origin`.
pub fn generate(p: &TreeParams, seed: u64, origin: Vector3<f64>) -> TreeMesh {
    if p.form == PlantForm::Musa {
        return crate::procedural::musa::generate(p, seed, origin);
    }
    if p.form != PlantForm::Branching {
        return crate::procedural::succulent::generate(p, seed, origin);
    }
    let mut g = Generator {
        p, rng: Pcg32::new(seed, 0x7ee), season_rng: Pcg32::new(seed, 0x5ea5), noise: PerlinNoise::new(),
        bark: vec![], dead_bark: vec![], leaves: vec![], leaf_info: vec![],
        template: leaf_template(p.leaf_shape, p.leaf_scale_x, p.leaf_lobes), lobe_phase: 0.,
    };
    g.lobe_phase = g.uniform() * 2. * PI;
    let scale = g.vary(p.scale, p.scale_v).max(0.);
    let trunk = p.level(0);
    let length_max = g.vary(trunk.length, trunk.length_v);
    let length = length_max * scale;
    let radius = length * p.ratio * g.vary(p.trunk_scale, p.trunk_scale_v);
    let frame = rot_y(g.uniform() * 360.) * rot_x(g.vary(p.lean, p.lean_v));
    if length > 0. && radius > 0. {
        g.stem(0, origin, frame, length, radius, length_max, None, false);
    }
    g.finish(origin)
}

impl Generator<'_> {
    /// Apply the season to the leaves grown: each one's age and exposure, and whether it has
    /// fallen.
    fn finish(mut self, origin: Vector3<f64>) -> TreeMesh {
        let p = self.p;
        let per_leaf = if p.leaf_shape == LeafShape::Needles { 5 } else { self.template.len() };
        // The crown's extent, for each leaf's exposure.
        let (mut low, mut high, mut reach) = (f64::INFINITY, f64::NEG_INFINITY, 0f64);
        for l in &self.leaf_info {
            low = low.min(l.centre.y);
            high = high.max(l.centre.y);
            reach = reach.max((l.centre - origin).xz().norm());
        }
        let mut leaves = vec![];
        let mut states = vec![];
        let info = std::mem::take(&mut self.leaf_info);
        for (l, triangles) in info.iter().zip(self.leaves.chunks(per_leaf)) {
            let height = if high > low { (l.centre.y - low) / (high - low) } else { 1. };
            let out = if reach > 0. { (l.centre - origin).xz().norm() / reach } else { 1. };
            let exposure = (0.5 * height + 0.5 * out).clamp(0., 1.);
            // Draw every leaf's numbers, kept or not, so each keeps its own.
            let (own, falls, kept) = (self.season_rng.next_f64() * 2. - 1., self.season_rng.next_f64(), self.season_rng.next_f64());
            if l.dead {
                if kept >= p.dead_leaves {
                    continue;
                }
                let face = states.len() as u32;
                states.push(LeafState { age: 2., exposure: exposure as f32 });
                leaves.extend(triangles.iter().map(|t| Arc::new(Tagged { item: t.clone(), face })));
                continue;
            }
            // When this leaf starts to turn, 0 (early) to 1 (late) of `autumn_v` into the
            // season: mostly when its shoot does, earlier if it's exposed.
            let timing = (0.5 + 0.35 * l.shoot + 0.15 * own - 0.8 * (exposure - 0.5)).clamp(0., 1.);
            let start = p.autumn_v.clamp(0., 0.95) * timing;
            // Its own progress, 0 to 1 by the end of the season. Leaves turn quickly, hold their
            // colour for weeks, and mostly fall still coloured as they begin to brown; those
            // that don't fall die and brown fully.
            let u = (p.autumn - start).max(0.) / (1. - p.autumn_v.clamp(0., 0.95));
            if u > 0.9 && falls < p.leaf_fall {
                continue;
            }
            let age = if u < 0.3 { u / 0.3 } else if u < 0.8 { 1. } else { (1. + (u - 0.8) / 0.2).min(2.) };
            let face = states.len() as u32;
            states.push(LeafState { age: age as f32, exposure: exposure as f32 });
            leaves.extend(triangles.iter().map(|t| Arc::new(Tagged { item: t.clone(), face })));
        }
        TreeMesh {
            bark: self.bark, dead_bark: self.dead_bark, leaves,
            leaf_triangles: per_leaf, leaf_states: states,
        }
    }
}

/// Merge `overrides` into `base`: objects key by key, arrays element by element, anything else
/// replaced.
pub fn merge(base: &mut Value, overrides: &Value) {
    match (base, overrides) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                merge(b.entry(k.clone()).or_insert(Value::Null), v);
            }
        },
        (Value::Array(b), Value::Array(o)) => {
            for (i, v) in o.iter().enumerate() {
                if i < b.len() { merge(&mut b[i], v) } else { b.push(v.clone()) }
            }
        },
        (b, o) => *b = o.clone(),
    }
}

/// The parameters for a tree: a species' (see `species`, default "quaking-aspen") with
/// `overrides` merged in, as a JSON object of `TreeParams` fields (`stems` an array of per-level
/// objects, merged by position).
pub fn params(species_name: &str, overrides: &Value) -> TreeParams {
    let base = species(species_name)
        .unwrap_or_else(|| panic!("Unknown tree species {:?}; known species are {}", species_name, SPECIES.join(", ")));
    let mut v = serde_json::to_value(base).unwrap();
    if !overrides.is_null() {
        merge(&mut v, overrides);
    }
    let p: TreeParams = serde_json::from_value(v)
        .unwrap_or_else(|e| panic!("Bad tree parameters {}: {}", overrides, e));
    assert!(!p.stems.is_empty(), "A tree needs parameters for at least one level of stems");
    p
}

pub const SPECIES: &[&str] = &[
    "quaking-aspen", "black-tupelo", "california-black-oak", "weeping-willow", "lombardy-poplar",
    "balsam-fir", "palm", "shrub", "hazel", "hawthorn", "juniper", "scots-pine", "stone-pine",
    "norway-spruce", "italian-cypress", "cedar-of-lebanon", "creosote-bush", "sagebrush",
    "joshua-tree", "utah-juniper", "rabbitbrush", "saguaro", "barrel-cactus", "prickly-pear",
    "agave", "ocotillo", "silver-birch", "european-beech", "english-oak", "sugar-maple",
    "european-larch", "grey-alder", "mountain-pine", "dwarf-birch", "pinyon-pine", "ponderosa-pine",
    "olive", "mesquite", "acacia", "baobab", "eucalyptus", "kapok", "tree-fern", "thornbush",
    "dipterocarp", "rain-tree", "red-maple", "norway-maple", "sycamore-maple", "japanese-maple",
    "oriental-plane", "small-leaved-lime", "white-oak", "northern-red-oak", "cork-oak", "holm-oak",
    "sweet-chestnut", "common-ash", "rowan", "black-walnut", "american-elm", "hornbeam",
    "wild-cherry", "tulip-tree", "sweetgum", "ginkgo", "paper-birch", "white-willow",
    "eastern-cottonwood", "southern-magnolia", "northern-catalpa", "flowering-dogwood",
    "eastern-redbud", "douglas-fir", "giant-sequoia", "coast-redwood", "western-red-cedar",
    "eastern-white-pine", "european-yew", "monkey-puzzle", "deodar", "japanese-black-pine",
    "bald-cypress", "sitka-spruce", "coconut-palm", "date-palm", "banana", "moso-bamboo",
    "dragon-blood-tree", "grass-tree", "quiver-tree", "banyan", "mango", "jacaranda", "flame-tree",
    "teak", "pohutukawa", "kauri", "river-red-gum",
    "breadfruit", "pandanus", "ohia-lehua", "koa", "sea-hibiscus", "rhododendron", "holly", "box", "common-lilac",
    "elder", "gorse", "oleander", "bay-laurel", "manzanita", "smooth-sumac", "coffee",
    "king-protea",
];

/// A succulent's parameters (see `crate::procedural::succulent` for what each field means to
/// its form); `arms` is `stems[1].branches`.
#[allow(clippy::too_many_arguments)]
fn succulent(form: PlantForm, scale: f64, scale_v: f64, ratio: f64, arms: f64, leaves: f64,
             leaf_scale: f64, leaf_scale_x: f64) -> TreeParams {
    TreeParams {
        form, scale, scale_v, ratio, leaves, leaf_scale, leaf_scale_x,
        levels: 1, flare: 0., lean: 0., lean_v: 3., wander: 0.,
        stems: vec![level(0., 0., 0., 0., 0., 1., 0., 1., 1, 0., 0., 0.), StemLevel { branches: arms, ..StemLevel::default() }],
        ..TreeParams::default()
    }
}

/// A `StemLevel` without splits, its arguments in the order of the paper's Table 1.
#[allow(clippy::too_many_arguments)]
pub(crate) fn level(down_angle: f64, down_angle_v: f64, rotate: f64, rotate_v: f64, branches: f64,
         length: f64, length_v: f64, taper: f64, curve_res: usize, curve: f64, curve_back: f64,
         curve_v: f64) -> StemLevel {
    StemLevel {
        down_angle, down_angle_v, rotate, rotate_v, branches, length, length_v, taper,
        curve_res, curve, curve_back, curve_v, ..StemLevel::default()
    }
}

pub(crate) fn split(l: StemLevel, seg_splits: f64, split_angle: f64, split_angle_v: f64) -> StemLevel {
    StemLevel { seg_splits, split_angle, split_angle_v, ..l }
}

/// Parameters for a named species.
///
/// The first four are the species of the paper's figures, starting from its parameter tables
/// and tuned by eye in this renderer, partly for this implementation's departures (see the
/// module documentation): the willow carries its leaves on its hanging whips, with three levels
/// of stems rather than four, and the oak has fewer twigs. The others are written for this
/// renderer in the same terms, from the trees' published descriptions: the Lombardy poplar's
/// narrow columnar crown of steep, upturned branches; the balsam fir's conical whorls of
/// near-level branches with flat sprays of short needles; a palm's single unbranched trunk
/// crowned by arching fronds with leaflets in two opposite rows, spiralling at the golden angle
/// of 137.5 degrees (Prusinkiewicz and Lindenmayer, ch. 4); a generic multi-stemmed shrub, and
/// the bushes of a woodland's edge (hazel, hawthorn, juniper); and
/// the evergreens after them, each described where it is defined. Conifers' foliage uses
/// needle tufts larger than real needles, standing in for a shoot's many needles, which at a
/// distance read as a mass rather than individually.
pub fn species(name: &str) -> Option<TreeParams> {
    let d = TreeParams::default();
    let p = match name {
        "quaking-aspen" => TreeParams {
            shape: 7, base_size: 0.4, scale: 13., scale_v: 3., levels: 3,
            ratio: 0.015, ratio_power: 1.2, lobes: 5, lobe_depth: 0.07, flare: 0.6,
            leaves: 25., leaf_scale: 0.17, leaf_scale_x: 1., attraction_up: 0.5,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 6, 0., 0., 30.),
                level(60., -50., 140., 30., 50., 0.3, 0., 1., 5, -40., 0., 50.),
                level(45., 10., 140., 30., 30., 0.6, 0., 1., 3, -40., 0., 75.),
                level(45., 10., 77., 30., 10., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        "black-tupelo" => TreeParams {
            shape: 4, base_size: 0.2, scale: 23., scale_v: 5., levels: 4,
            ratio: 0.015, ratio_power: 1.3, lobes: 3, lobe_depth: 0.1, flare: 1.,
            leaves: 6., leaf_scale: 0.3, leaf_scale_x: 0.5, attraction_up: 0.5,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1.1, 10, 0., 0., 40.),
                level(60., -40., 140., 30., 50., 0.3, 0.05, 1., 10, 0., 0., 90.),
                level(30., 10., 140., 30., 25., 0.6, 0.1, 1., 10, -10., 0., 150.),
                level(45., 10., 140., 30., 12., 0.4, 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        "california-black-oak" => TreeParams {
            shape: 2, base_size: 0.05, scale: 13., scale_v: 3., levels: 3,
            ratio: 0.018, ratio_power: 1.3, lobes: 5, lobe_depth: 0.1, flare: 1.2,
            base_splits: 2, leaves: 40., leaf_scale: 0.14, leaf_scale_x: 0.66, attraction_up: 0.8,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 0.95, 8, 0., 0., 90.), 0.4, 35., 10.),
                split(level(30., -30., 80., 30., 40., 0.8, 0.1, 1., 10, 40., -70., 150.), 0.2, 10., 10.),
                split(level(45., 10., 140., 30., 50., 0.25, 0.05, 1., 3, 0., 0., 30.), 0.1, 10., 10.),
                level(45., 10., 140., 30., 0., 0.4, 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        "weeping-willow" => TreeParams {
            shape: 3, base_size: 0.05, scale: 15., scale_v: 5., levels: 3,
            ratio: 0.03, ratio_power: 2., lobes: 9, lobe_depth: 0.03, flare: 0.75,
            leaves: 250., leaf_scale: 0.25, leaf_scale_x: 0.3, leaf_bend: 0., attraction_up: -3.,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 0.8, 0., 1., 8, 0., 0., 20.), 0.1, 3., 0.),
                split(level(20., 10., -180., 30., 25., 0.5, 0.1, 1., 16, 40., 0., 90.), 0.2, 30., 10.),
                level(30., 10., -180., 30., 14., 1.1, 0.2, 1., 12, 0., 0., 0.),
                level(25., 10., 140., 20., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        "lombardy-poplar" => TreeParams {
            shape: 5, base_size: 0.08, scale: 22., scale_v: 3., levels: 3,
            ratio: 0.015, ratio_power: 1.2, lobes: 4, lobe_depth: 0.05, flare: 0.7,
            leaves: 35., leaf_scale: 0.1, leaf_scale_x: 1., attraction_up: 1.2,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 6, 0., 0., 15.),
                level(22., 8., 140., 30., 70., 0.25, 0.05, 1., 5, -25., 0., 20.),
                level(35., 10., 140., 30., 20., 0.45, 0.05, 1., 3, -10., 0., 40.),
                level(40., 10., 140., 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        "balsam-fir" => TreeParams {
            shape: 0, base_size: 0.12, scale: 14., scale_v: 2., levels: 3,
            ratio: 0.02, ratio_power: 1.5, lobes: 0, lobe_depth: 0., flare: 0.4,
            leaves: 50., leaf_scale: 0.2, leaf_scale_x: 0.35, leaf_bend: 0., attraction_up: 0.,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 6, 0., 0., 4.),
                level(80., 10., 137.5, 10., 90., 0.3, 0.03, 1., 4, 15., 0., 10.),
                level(60., 10., -180., 15., 20., 0.35, 0.1, 1., 2, 0., 0., 10.),
                level(55., 10., 137.5, 0., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        "palm" => TreeParams {
            shape: 4, base_size: 0.95, scale: 10., scale_v: 2., levels: 2,
            ratio: 0.025, ratio_power: 2., lobes: 0, lobe_depth: 0., flare: 0.3,
            leaves: 70., leaf_scale: 0.6, leaf_scale_x: 0.12, leaf_bend: 0.1, attraction_up: 0.,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 0.5, 10, 0., 0., 15.),
                level(60., -40., 137.5, 5., 24., 0.4, 0.05, 1., 10, 70., 0., 20.),
                level(70., 10., -180., 10., 0., 0., 0., 1., 1, 0., 0., 0.),
                level(70., 10., -180., 10., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        "shrub" => TreeParams {
            shape: 1, base_size: 0., scale: 2., scale_v: 0.5, levels: 3,
            ratio: 0.02, ratio_power: 1.3, lobes: 0, lobe_depth: 0., flare: 0.,
            base_splits: 4, leaves: 30., leaf_scale: 0.07, leaf_scale_x: 0.6, attraction_up: 0.6,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.1, 1., 5, 0., 0., 30.), 0.3, 25., 10.),
                level(50., 10., 140., 20., 25., 0.5, 0.1, 1., 4, -10., 0., 40.),
                level(45., 10., 140., 20., 12., 0.5, 0.1, 1., 2, 0., 0., 30.),
                level(45., 10., 140., 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Coppiced hazel: many straight stems fanning up from the base, with short side shoots
        // and broad, round leaves.
        "hazel" => TreeParams {
            shape: 3, base_size: 0.15, scale: 4.5, scale_v: 1., levels: 3,
            ratio: 0.012, ratio_power: 1.3, lobes: 0, lobe_depth: 0., flare: 0.2,
            base_splits: 7, leaves: 16., leaf_scale: 0.12, leaf_scale_x: 0.9, attraction_up: 0.4, wander: 0.04,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.1, 1., 6, 0., 0., 25.), 0.05, 18., 6.),
                level(45., 15., 140., 30., 40., 0.4, 0.1, 1., 4, -10., 0., 30.),
                level(40., 10., 140., 30., 16., 0.45, 0.1, 1., 2, 0., 0., 20.),
                level(45., 10., 140., 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Hawthorn: a small, gnarled tree with a short trunk and a dense, rounded, twiggy crown
        // of small leaves; the hedgerow and woodland-edge tree.
        "hawthorn" => TreeParams {
            shape: 1, base_size: 0.25, scale: 5., scale_v: 1.5, levels: 3,
            ratio: 0.025, ratio_power: 1.3, lobes: 3, lobe_depth: 0.05, flare: 0.4,
            base_splits: 2, leaves: 60., leaf_scale: 0.07, leaf_scale_x: 0.8, attraction_up: 0.3,
            wander: 0.08, branch_loss: 0.05,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 6, 0., 0., 40.), 0.3, 30., 10.),
                split(level(55., 15., 137.5, 40., 35., 0.6, 0.15, 1., 6, -15., 0., 80.), 0.15, 20., 10.),
                level(50., 15., 137.5, 30., 40., 0.45, 0.1, 1., 3, 0., 0., 50.),
                level(45., 15., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Common juniper: a dense, upright evergreen bush of a few stems, clothed to the ground
        // in short, prickly needles.
        "juniper" => TreeParams {
            shape: 5, base_size: 0.02, scale: 2.5, scale_v: 0.8, levels: 3,
            ratio: 0.025, ratio_power: 1.3, lobes: 0, lobe_depth: 0., flare: 0.3,
            base_splits: 3, leaves: 40., leaf_scale: 0.07, leaf_scale_x: 0.2, leaf_bend: 0., leaf_shape: LeafShape::Needles,
            attraction_up: 0.8, wander: 0.05, branch_loss: 0.05,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 6, 0., 0., 20.), 0.15, 15., 10.),
                level(25., 10., 137.5, 40., 60., 0.3, 0.08, 1., 3, -5., 0., 20.),
                level(35., 10., 137.5, 40., 14., 0.5, 0.15, 1., 2, 0., 0., 20.),
                level(30., 10., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Long bare trunk, sinuous with age; a high, irregular, flattish crown of upturned
        // limbs, often with gaps; needles in short tufts.
        "scots-pine" => TreeParams {
            shape: 2, base_size: 0.5, scale: 20., scale_v: 4., levels: 3,
            ratio: 0.018, ratio_power: 1.4, flare: 0.4, lobes: 0, lobe_depth: 0.,
            leaves: 80., leaf_scale: 0.22, leaf_scale_x: 0.15, leaf_bend: 0., leaf_shape: LeafShape::Needles,
            attraction_up: 0.6, wander: 0.05, branch_loss: 0.15,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 10, 0., 0., 35.),
                split(level(70., -30., 137.5, 40., 45., 0.5, 0.15, 1., 6, -35., 0., 60.), 0.15, 25., 10.),
                level(50., 15., 137.5, 30., 24., 0.45, 0.1, 1., 3, -15., 0., 40.),
                level(40., 15., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // The umbrella pine: a trunk that forks into a few long limbs, rising and then spreading
        // level under a broad, flat-topped canopy.
        "stone-pine" => TreeParams {
            shape: 2, base_size: 0.55, scale: 14., scale_v: 3., levels: 3,
            ratio: 0.025, ratio_power: 1.2, flare: 0.6, lobes: 0, lobe_depth: 0.,
            leaves: 80., leaf_scale: 0.22, leaf_scale_x: 0.15, leaf_bend: 0., leaf_shape: LeafShape::Needles,
            attraction_up: 1.5, wander: 0.05, branch_loss: 0.1,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 40.), 0.25, 30., 10.),
                split(level(50., 15., 137.5, 40., 14., 0.6, 0.1, 1., 8, 60., 0., 40.), 0.35, 25., 10.),
                level(40., 15., 137.5, 30., 60., 0.5, 0.1, 1., 3, -20., 0., 30.),
                level(30., 10., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // A tall, straight, narrow cone of near-level branches, their tips turned up and their
        // side shoots hanging in curtains.
        "norway-spruce" => TreeParams {
            shape: 0, base_size: 0.05, scale: 25., scale_v: 5., levels: 3,
            ratio: 0.016, ratio_power: 1.4, flare: 0.6, lobes: 0, lobe_depth: 0.,
            leaves: 45., leaf_scale: 0.22, leaf_scale_x: 0.15, leaf_bend: 0., leaf_shape: LeafShape::Needles,
            attraction_up: -0.8, wander: 0.01, branch_loss: 0.05,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 6.),
                level(85., 15., 137.5, 30., 110., 0.3, 0.05, 1., 5, -25., 0., 25.),
                level(75., 15., -180., 25., 25., 0.35, 0.1, 1., 3, 20., 0., 20.),
                level(50., 15., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // A dense, dark, narrow column: many short branches held close to the trunk.
        "italian-cypress" => TreeParams {
            shape: 5, base_size: 0.03, scale: 15., scale_v: 3., levels: 3,
            ratio: 0.02, ratio_power: 1.3, flare: 0.3, lobes: 0, lobe_depth: 0.,
            leaves: 40., leaf_scale: 0.12, leaf_scale_x: 0.25, leaf_bend: 0., leaf_shape: LeafShape::Needles,
            attraction_up: 1., wander: 0.02, branch_loss: 0.03,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 10.),
                level(18., 8., 137.5, 30., 160., 0.12, 0.03, 1., 3, -5., 0., 15.),
                level(30., 10., 137.5, 40., 14., 0.6, 0.15, 1., 2, 0., 0., 20.),
                level(30., 10., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // A massive, often forked trunk carrying long level limbs in broad, flat tiers of
        // foliage; needles in rosettes.
        "cedar-of-lebanon" => TreeParams {
            shape: 4, base_size: 0.12, scale: 20., scale_v: 4., levels: 3,
            ratio: 0.025, ratio_power: 1.3, flare: 0.8, lobes: 4, lobe_depth: 0.08,
            leaves: 80., leaf_scale: 0.2, leaf_scale_x: 0.15, leaf_bend: 0., leaf_shape: LeafShape::Needles,
            attraction_up: 0.3, wander: 0.04, branch_loss: 0.15,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 10, 0., 0., 25.), 0.12, 20., 10.),
                level(80., 10., 137.5, 50., 28., 0.55, 0.15, 1., 7, -10., 0., 30.),
                level(80., 15., -180., 30., 45., 0.4, 0.1, 1., 3, 0., 0., 20.),
                level(50., 15., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // The desert's bushes. Creosote bush (Larrea tridentata): an open, vase-shaped bush of
        // many slender, grey, upright stems from the base, sparse tiny dark olive leaves
        // clustered towards their tips.
        "creosote-bush" => TreeParams {
            shape: 3, base_size: 0.2, scale: 1.8, scale_v: 0.5, levels: 3,
            ratio: 0.012, ratio_power: 1.2, lobes: 0, lobe_depth: 0., flare: 0.,
            base_splits: 8, leaves: 30., leaf_scale: 0.035, leaf_scale_x: 0.5, leaf_bend: 0.2,
            attraction_up: 0.8, wander: 0.06, roughness: 0.2, branch_loss: 0.1,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.15, 1., 5, 0., 0., 20.), 0.05, 24., 8.),
                level(35., 10., 137.5, 40., 30., 0.4, 0.1, 1., 3, -5., 0., 20.),
                level(35., 10., 137.5, 40., 10., 0.45, 0.1, 1., 2, 0., 0., 20.),
                level(40., 15., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Big sagebrush (Artemisia tridentata): a low, rounded, silvery-grey bush on a short,
        // gnarled, shredding trunk; a dense mass of small wedge-shaped leaves, some of its
        // stems dead and bare.
        "sagebrush" => TreeParams {
            leaf_scale_v: 0.3, wander: 0.15, dead_branches: 0.15,
            ..succulent(PlantForm::Mound, 1.0, 0.35, 1.3, 7., 2200., 0.065, 0.45)
        },
        // Joshua tree (Yucca brevifolia): a stout trunk forking into a few thick, angular,
        // sparsely branched limbs, each ending in a dense ball of stiff, sword-shaped leaves.
        // The limbs carry leaves only on short shoots at their ends, as dead leaves fall from
        // (in reality, hang thatched on) the older wood.
        "joshua-tree" => TreeParams {
            shape: 3, base_size: 0.45, scale: 6., scale_v: 2., levels: 3,
            ratio: 0.06, ratio_power: 0.5, lobes: 0, lobe_depth: 0., flare: 0.6,
            leaves: 70., leaf_scale: 0.4, leaf_scale_x: 0.1, leaf_bend: 0., leaf_shape: LeafShape::Needles,
            attraction_up: 1.5, wander: 0.08, roughness: 0.25, branch_loss: 0.,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.1, 1., 4, 0., 0., 20.), 0.6, 35., 10.),
                split(level(55., 15., 137.5, 50., 6., 0.4, 0.15, 0.5, 4, 20., 0., 40.), 0.6, 30., 10.),
                level(30., 15., 137.5, 50., 3., 0.12, 0.03, 0.5, 1, 0., 0., 20.),
                level(60., 30., 137.5, 40., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Utah juniper (Juniperus osteosperma): the small tree of the Colorado Plateau's
        // slickrock and mesas, rarely over 6 m; a short, fluted trunk soon forking into
        // twisted, often partly dead limbs with grey shredding bark, and dense, rounded clumps
        // of scale-like foliage.
        "utah-juniper" => TreeParams {
            shape: 2, base_size: 0.06, scale: 4., scale_v: 1.5, levels: 3,
            ratio: 0.05, ratio_power: 1.1, lobes: 4, lobe_depth: 0.12, flare: 0.8,
            base_splits: 2, leaves: 120., leaf_scale: 0.2, leaf_scale_x: 0.35, leaf_bend: 0.,
            leaf_shape: LeafShape::Needles, attraction_up: 0.3, wander: 0.15, roughness: 0.3,
            lean: 8., lean_v: 8., branch_loss: 0.08, dead_branches: 0.1, dead_leaves: 0.,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.15, 1., 6, 0., 0., 50.), 0.35, 35., 12.),
                split(level(60., 20., 137.5, 50., 26., 0.65, 0.15, 1., 5, -10., 0., 70.), 0.2, 25., 10.),
                level(50., 20., 137.5, 40., 40., 0.45, 0.1, 1., 2, 0., 0., 40.),
                level(40., 20., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Rubber rabbitbrush (Ericameria nauseosa): a rounded bush of many slender, upright,
        // whitish-green stems from the base, densely leafy with narrow, yellow-green leaves.
        "rabbitbrush" => TreeParams {
            leaf_scale_v: 0.3, wander: 0.05,
            ..succulent(PlantForm::Mound, 1.0, 0.3, 1.0, 14., 1800., 0.07, 0.22)
        },
        // The succulents (`crate::procedural::succulent`).
        "saguaro" => TreeParams {
            lobes: 18, lobe_depth: 0.12, lean_v: 2., wander: 0.015,
            ..succulent(PlantForm::Saguaro, 9., 3.5, 0.032, 5., 14., 0.05, 0.06)
        },
        "barrel-cactus" => TreeParams {
            lobes: 21, lobe_depth: 0.22, lean: 12., lean_v: 6.,
            ..succulent(PlantForm::Barrel, 0.9, 0.4, 0.38, 0., 22., 0.07, 0.07)
        },
        "prickly-pear" => TreeParams {
            attraction_up: 0.4,
            ..succulent(PlantForm::PricklyPear, 0.28, 0.05, 0.72, 22., 14., 0.025, 0.08)
        },
        "agave" => succulent(PlantForm::Agave, 0.9, 0.2, 0.16, 36., 9., 0.025, 0.15),
        "ocotillo" => TreeParams {
            lean: 22., lean_v: 6., wander: 0.03,
            ..succulent(PlantForm::Ocotillo, 4.5, 1.2, 0.006, 22., 50., 0.035, 0.55)
        },

        // Silver birch: a slender white trunk, a narrow open crown, and fine twigs that hang
        // from ascending branches.
        "silver-birch" => TreeParams {
            shape: 7, base_size: 0.3, scale: 18., scale_v: 4., levels: 3,
            ratio: 0.013, ratio_power: 1.3, lobes: 0, lobe_depth: 0., flare: 0.5,
            leaves: 30., leaf_scale: 0.18, leaf_scale_x: 0.8, attraction_up: -0.4, wander: 0.03,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 20.),
                level(45., -15., 137.5, 30., 45., 0.35, 0.05, 1., 6, -25., 0., 40.),
                level(40., 10., 137.5, 30., 30., 0.6, 0.1, 1., 4, 50., 0., 60.),
                level(45., 10., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // European beech: tall, a smooth grey trunk, and a broad, dense dome of ascending limbs
        // holding their leaves in level sprays.
        "european-beech" => TreeParams {
            shape: 1, base_size: 0.25, scale: 28., scale_v: 5., levels: 3,
            ratio: 0.017, ratio_power: 1.3, lobes: 0, lobe_depth: 0., flare: 0.8,
            leaves: 45., leaf_scale: 0.33, leaf_scale_x: 0.6, attraction_up: 0.5, wander: 0.02,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 10, 0., 0., 20.),
                split(level(55., -25., 137.5, 30., 40., 0.45, 0.1, 1., 8, -20., 0., 60.), 0.1, 20., 10.),
                level(45., 10., 137.5, 30., 40., 0.5, 0.1, 1., 4, 0., 0., 40.),
                level(45., 10., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // English oak: a short, stout trunk forking low into massive, crooked limbs that spread
        // wide, under a broad, uneven crown.
        "english-oak" => TreeParams {
            shape: 1, base_size: 0.12, scale: 20., scale_v: 4., levels: 3,
            ratio: 0.024, ratio_power: 1.4, lobes: 5, lobe_depth: 0.12, flare: 1.2,
            base_splits: 2, leaves: 45., leaf_scale: 0.24, leaf_scale_x: 0.6, attraction_up: 0.4,
            wander: 0.08, branch_loss: 0.06,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 0.95, 8, 0., 0., 50.), 0.25, 30., 10.),
                split(level(55., -20., 137.5, 40., 35., 0.7, 0.15, 1., 10, 10., -20., 90.), 0.2, 20., 10.),
                split(level(45., 15., 137.5, 30., 45., 0.3, 0.1, 1., 4, 0., 0., 60.), 0.1, 15., 10.),
                level(45., 10., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Sugar maple: a dense, rounded oval crown on a straight trunk, its broad leaves in
        // close layers.
        "sugar-maple" => TreeParams {
            shape: 1, base_size: 0.25, scale: 22., scale_v: 4., levels: 3,
            ratio: 0.016, ratio_power: 1.3, lobes: 0, lobe_depth: 0., flare: 0.7,
            leaves: 30., leaf_scale: 0.27, leaf_scale_x: 0.9, attraction_up: 0.6,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 20.),
                split(level(50., -20., 137.5, 30., 35., 0.45, 0.08, 1., 6, -10., 0., 50.), 0.1, 20., 10.),
                level(40., 10., 137.5, 30., 35., 0.5, 0.1, 1., 4, 0., 0., 40.),
                level(45., 10., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // European larch: a deciduous conifer, a slender, open cone of level branches with
        // drooping branchlets of soft, pale needles.
        "european-larch" => TreeParams {
            shape: 0, base_size: 0.15, scale: 28., scale_v: 5., levels: 3,
            ratio: 0.015, ratio_power: 1.4, flare: 0.5, lobes: 0, lobe_depth: 0.,
            leaves: 40., leaf_scale: 0.3, leaf_scale_x: 0.2, leaf_bend: 0., leaf_shape: LeafShape::Needles,
            attraction_up: -0.5, wander: 0.02, branch_loss: 0.08,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 8.),
                level(80., 15., 137.5, 30., 70., 0.3, 0.05, 1., 5, -15., 0., 25.),
                level(70., 15., -180., 25., 20., 0.4, 0.1, 1., 3, 45., 0., 25.),
                level(50., 15., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Grey alder: a small tree of wet ground, often several stems, with a narrow, conical
        // crown of rounded leaves.
        "grey-alder" => TreeParams {
            shape: 5, base_size: 0.2, scale: 12., scale_v: 3., levels: 3,
            ratio: 0.015, ratio_power: 1.3, lobes: 0, lobe_depth: 0., flare: 0.5,
            base_splits: 2, leaves: 30., leaf_scale: 0.15, leaf_scale_x: 0.9, attraction_up: 0.5, wander: 0.04,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 6, 0., 0., 25.), 0.05, 15., 5.),
                level(50., -10., 137.5, 30., 35., 0.35, 0.05, 1., 5, -10., 0., 40.),
                level(45., 10., 137.5, 30., 25., 0.5, 0.1, 1., 3, 0., 0., 40.),
                level(45., 10., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Mountain pine (krummholz): a low, sprawling pine of many stems, bent up from the
        // ground, at the treeline.
        "mountain-pine" => TreeParams {
            shape: 2, base_size: 0., scale: 2.5, scale_v: 0.8, levels: 3,
            ratio: 0.03, ratio_power: 1.3, lobes: 0, lobe_depth: 0., flare: 0.2,
            base_splits: 5, leaves: 50., leaf_scale: 0.13, leaf_scale_x: 0.15, leaf_bend: 0., leaf_shape: LeafShape::Needles,
            attraction_up: 0.8, wander: 0.08, branch_loss: 0.05,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 6, 0., 0., 30.), 0.3, 50., 15.),
                level(45., 15., 137.5, 40., 25., 0.45, 0.1, 1., 4, -20., 0., 30.),
                level(40., 10., 137.5, 30., 14., 0.4, 0.15, 1., 2, 0., 0., 20.),
                level(40., 10., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Dwarf birch: a knee-high, tangled shrub of the tundra with small round leaves.
        "dwarf-birch" => TreeParams {
            shape: 2, base_size: 0., scale: 0.7, scale_v: 0.25, levels: 3,
            ratio: 0.02, ratio_power: 1.3, lobes: 0, lobe_depth: 0., flare: 0.,
            base_splits: 5, leaves: 30., leaf_scale: 0.025, leaf_scale_x: 1., attraction_up: 0.3, wander: 0.1,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.1, 1., 5, 0., 0., 50.), 0.3, 45., 15.),
                level(55., 15., 137.5, 30., 20., 0.5, 0.15, 1., 4, 0., 0., 50.),
                level(45., 15., 137.5, 30., 10., 0.5, 0.15, 1., 2, 0., 0., 40.),
                level(45., 10., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Pinyon pine: a small, bushy, round-topped pine of dry hills, often forked low.
        "pinyon-pine" => TreeParams {
            shape: 1, base_size: 0.12, scale: 8., scale_v: 2., levels: 3,
            ratio: 0.028, ratio_power: 1.3, lobes: 0, lobe_depth: 0., flare: 0.5,
            base_splits: 2, leaves: 80., leaf_scale: 0.15, leaf_scale_x: 0.15, leaf_bend: 0., leaf_shape: LeafShape::Needles,
            attraction_up: 0.5, wander: 0.06, branch_loss: 0.08,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 6, 0., 0., 40.), 0.2, 30., 10.),
                level(60., 10., 137.5, 40., 30., 0.5, 0.1, 1., 5, -20., 0., 50.),
                level(45., 15., 137.5, 30., 20., 0.45, 0.1, 1., 3, 0., 0., 40.),
                level(45., 10., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Ponderosa pine: tall and straight, an open, narrow crown high on a long bare trunk,
        // its branch ends turned up, with long needles in tufts.
        "ponderosa-pine" => TreeParams {
            shape: 3, base_size: 0.4, scale: 30., scale_v: 6., levels: 3,
            ratio: 0.02, ratio_power: 1.4, flare: 0.6, lobes: 0, lobe_depth: 0.,
            leaves: 60., leaf_scale: 0.33, leaf_scale_x: 0.12, leaf_bend: 0., leaf_shape: LeafShape::Needles,
            attraction_up: 0.5, wander: 0.02, branch_loss: 0.08,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 10, 0., 0., 15.),
                level(75., 10., 137.5, 30., 40., 0.3, 0.1, 1., 6, -40., 0., 40.),
                level(50., 15., 137.5, 30., 20., 0.45, 0.1, 1., 3, -10., 0., 30.),
                level(40., 15., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Olive: a short, thick, gnarled and fluted trunk under a rounded crown of small,
        // narrow, grey-green leaves.
        "olive" => TreeParams {
            shape: 1, base_size: 0.2, scale: 7., scale_v: 2., levels: 3,
            ratio: 0.04, ratio_power: 1.5, lobes: 6, lobe_depth: 0.15, flare: 0.8,
            base_splits: 2, leaves: 120., leaf_scale: 0.1, leaf_scale_x: 0.25, attraction_up: 0.3,
            wander: 0.12, branch_loss: 0.05,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 6, 0., 0., 60.), 0.3, 35., 10.),
                split(level(50., 15., 137.5, 40., 25., 0.6, 0.15, 1., 6, -10., 0., 80.), 0.2, 25., 10.),
                level(45., 15., 137.5, 30., 30., 0.5, 0.1, 1., 3, 0., 0., 50.),
                level(45., 10., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Mesquite: a small, spreading, many-stemmed tree of desert washes, its arching limbs
        // feathery with small leaflets.
        "mesquite" => TreeParams {
            shape: 2, base_size: 0.05, scale: 5., scale_v: 1.5, levels: 3,
            ratio: 0.02, ratio_power: 1.3, lobes: 0, lobe_depth: 0., flare: 0.3,
            base_splits: 3, leaves: 50., leaf_scale: 0.08, leaf_scale_x: 0.4, attraction_up: 0.2,
            wander: 0.1, branch_loss: 0.1,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 6, 0., 0., 50.), 0.2, 40., 15.),
                level(65., 15., 137.5, 40., 25., 0.6, 0.15, 1., 5, 20., 0., 60.),
                level(45., 15., 137.5, 30., 25., 0.4, 0.1, 1., 3, 0., 0., 40.),
                level(45., 10., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Umbrella thorn acacia: a trunk forking into a few limbs that rise and spread under a
        // wide, flat top of fine leaflets: the savanna's silhouette.
        "acacia" => TreeParams {
            shape: 2, base_size: 0.35, scale: 8., scale_v: 2., levels: 3,
            ratio: 0.022, ratio_power: 1.3, lobes: 0, lobe_depth: 0., flare: 0.5,
            leaves: 60., leaf_scale: 0.1, leaf_scale_x: 0.5, attraction_up: 2., wander: 0.06, branch_loss: 0.08,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 40.), 0.3, 35., 10.),
                split(level(55., 15., 137.5, 40., 16., 0.7, 0.1, 1., 8, 50., 0., 40.), 0.3, 25., 10.),
                level(70., 15., 137.5, 30., 40., 0.35, 0.1, 1., 3, -20., 0., 30.),
                level(45., 10., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Baobab: a massive, swollen trunk crowned by short, stubby, bare-looking branches.
        "baobab" => TreeParams {
            shape: 3, base_size: 0.72, scale: 18., scale_v: 3., levels: 3,
            ratio: 0.1, ratio_power: 2., lobes: 4, lobe_depth: 0.1, flare: 1.2,
            leaves: 15., leaf_scale: 0.25, leaf_scale_x: 0.6, attraction_up: 0.5, wander: 0.04,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 0.6, 8, 0., 0., 10.),
                level(50., 15., 137.5, 40., 7., 0.9, 0.1, 1., 4, -30., 0., 40.),
                level(40., 15., 137.5, 30., 8., 0.5, 0.1, 1., 3, 0., 0., 40.),
                level(45., 10., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Eucalyptus (a gum): tall, a smooth pale trunk, an open, irregular crown and narrow
        // leaves hanging edge-on.
        "eucalyptus" => TreeParams {
            shape: 7, base_size: 0.4, scale: 25., scale_v: 6., levels: 3,
            ratio: 0.015, ratio_power: 1.3, lobes: 0, lobe_depth: 0., flare: 0.7,
            leaves: 35., leaf_scale: 0.3, leaf_scale_x: 0.2, leaf_bend: 0., attraction_up: -0.3,
            wander: 0.05, branch_loss: 0.15,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 30.),
                split(level(45., 15., 137.5, 40., 25., 0.5, 0.15, 1., 6, -20., 0., 60.), 0.15, 25., 10.),
                level(45., 15., 137.5, 30., 25., 0.5, 0.1, 1., 4, 20., 0., 60.),
                level(45., 10., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Kapok: the rainforest's emergent, a tall, straight, buttressed trunk with a wide,
        // flat crown of level limbs high above the canopy.
        "kapok" => TreeParams {
            shape: 3, base_size: 0.7, scale: 40., scale_v: 6., levels: 4,
            ratio: 0.018, ratio_power: 1.3, lobes: 5, lobe_depth: 0.3, flare: 2.,
            leaves: 30., leaf_scale: 0.45, leaf_scale_x: 0.8, attraction_up: 0.5,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 10, 0., 0., 15.),
                level(80., 10., 137.5, 30., 20., 0.8, 0.1, 1., 6, -30., 0., 40.),
                level(45., 10., 137.5, 30., 25., 0.4, 0.1, 1., 4, 0., 0., 40.),
                level(45., 10., 137.5, 30., 10., 0.4, 0.1, 1., 2, 0., 0., 30.),
            ],
            ..d
        },
        // Tree fern: a slender, shaggy trunk a few metres tall under a crown of long fronds
        // arching out and down.
        "tree-fern" => TreeParams {
            shape: 4, base_size: 0.95, scale: 5., scale_v: 1.5, levels: 2,
            ratio: 0.025, ratio_power: 2., lobes: 0, lobe_depth: 0., flare: 0.3,
            leaves: 90., leaf_scale: 0.35, leaf_scale_x: 0.15, leaf_bend: 0.1, attraction_up: 0.,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 0.6, 10, 0., 0., 15.),
                level(50., -30., 137.5, 5., 24., 0.6, 0.05, 1., 10, 110., 0., 20.),
                level(70., 10., -180., 10., 0., 0., 0., 1., 1, 0., 0., 0.),
                level(70., 10., -180., 10., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Thornbush: a savanna shrub, many stems spreading into a flat-topped mound of small
        // leaves.
        "thornbush" => TreeParams {
            shape: 2, base_size: 0., scale: 2.5, scale_v: 0.8, levels: 3,
            ratio: 0.02, ratio_power: 1.3, lobes: 0, lobe_depth: 0., flare: 0.,
            base_splits: 5, leaves: 40., leaf_scale: 0.06, leaf_scale_x: 0.6, attraction_up: 1.5, wander: 0.08,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.1, 1., 5, 0., 0., 30.), 0.3, 35., 10.),
                level(60., 10., 140., 20., 25., 0.5, 0.1, 1., 4, -10., 0., 40.),
                level(45., 10., 140., 20., 12., 0.5, 0.1, 1., 2, 0., 0., 30.),
                level(45., 10., 140., 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Dipterocarp: the rainforest's tall emergent, a straight, buttressed bole bare for most
        // of its height, under a broad crown of rounded, cauliflower-like clumps.
        "dipterocarp" => TreeParams {
            shape: 2, base_size: 0.6, scale: 42., scale_v: 6., levels: 4,
            ratio: 0.017, ratio_power: 1.3, lobes: 4, lobe_depth: 0.25, flare: 1.8,
            leaves: 30., leaf_scale: 0.45, leaf_scale_x: 0.7, attraction_up: 0.8, wander: 0.03,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 10, 0., 0., 10.),
                split(level(45., 15., 137.5, 40., 12., 0.55, 0.1, 1., 6, -10., 0., 40.), 0.2, 25., 10.),
                level(40., 15., 137.5, 30., 30., 0.45, 0.1, 1., 4, 0., 0., 50.),
                level(45., 10., 137.5, 30., 10., 0.4, 0.1, 1., 2, 0., 0., 30.),
            ],
            ..d
        },
        // Rain tree: a short, stout trunk dividing into wide, arching limbs under a broad,
        // flat-topped umbrella of a crown, wider than it is tall.
        "rain-tree" => TreeParams {
            shape: 2, base_size: 0.25, scale: 22., scale_v: 4., levels: 4,
            ratio: 0.028, ratio_power: 1.4, lobes: 4, lobe_depth: 0.1, flare: 1.,
            base_splits: 2, leaves: 30., leaf_scale: 0.27, leaf_scale_x: 0.7, attraction_up: 1.5, wander: 0.05,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 40.), 0.25, 35., 10.),
                split(level(60., 15., 137.5, 40., 14., 0.9, 0.1, 1., 8, 40., 0., 40.), 0.25, 25., 10.),
                level(60., 15., 137.5, 30., 35., 0.4, 0.1, 1., 4, -20., 0., 40.),
                level(45., 10., 137.5, 30., 10., 0.4, 0.1, 1., 2, 0., 0., 30.),
            ],
            ..d
        },
        _ => return crate::procedural::catalogue::grown(name),
    };
    Some(crate::procedural::catalogue::outlined(name, p))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many triangles each outline takes (`cargo test --release measure_leaf_templates --
    /// --ignored --nocapture`).
    #[test]
    #[ignore]
    fn measure_leaf_templates() {
        use LeafShape::*;
        for (shape, lobes) in [(Oval, 0), (Lanceolate, 0), (Ovate, 0), (Elliptic, 0), (Obovate, 0), (Orbicular, 0), (Cordate, 0), (Deltoid, 0),
                               (Palmate, 3), (Palmate, 5), (Palmate, 7), (Lobed, 3), (Lobed, 5), (Fan, 0), (Pinnate, 4), (Pinnate, 8), (Digitate, 5), (Digitate, 7)] {
            println!("{:?} {}: {}", shape, lobes, leaf_template(shape, 0.6, lobes).len());
        }
    }

    #[test]
    fn test_every_species_grows() {
        for name in SPECIES {
            let m = generate(&params(name, &Value::Null), 1, Vector3::zeros());
            assert!(m.bark.len() > 100, "{} has {} bark triangles", name, m.bark.len());
            assert!(!m.leaves.is_empty(), "{} has no leaves", name);
            for t in &m.bark {
                assert!(t.v0.iter().chain(t.v1.iter()).chain(t.v2.iter()).all(|x| x.is_finite()), "{}", name);
            }
        }
    }

    #[test]
    fn test_seed_chooses_the_tree() {
        let p = params("quaking-aspen", &Value::Null);
        let (a, b, c) = (generate(&p, 3, Vector3::zeros()), generate(&p, 3, Vector3::zeros()), generate(&p, 4, Vector3::zeros()));
        assert_eq!(a.bark.len(), b.bark.len());
        assert_eq!(a.leaves[10].item.v0, b.leaves[10].item.v0);
        assert!(a.bark.len() != c.bark.len() || a.leaves[10].item.v0 != c.leaves[10].item.v0);
    }

    #[test]
    fn test_overrides_merge_into_species() {
        let p = params("quaking-aspen", &serde_json::json!({ "levels": 2, "stems": [{}, { "branches": 7 }] }));
        assert_eq!(p.levels, 2);
        assert_eq!(p.stems[1].branches, 7.);
        // Untouched fields keep the species' values.
        assert_eq!(p.stems[1].down_angle, 60.);
        assert_eq!(p.shape, 7);
    }

    #[test]
    fn test_trunk_only_tree_is_a_tapered_tube() {
        let mut p = params("quaking-aspen", &Value::Null);
        p.levels = 1;
        p.leaves = 0.;
        p.scale_v = 0.;
        p.flare = 0.;
        p.lobe_depth = 0.;
        p.stems[0].curve_v = 0.;
        p.wander = 0.;
        p.roughness = 0.;
        p.lean_v = 0.;
        let m = generate(&p, 0, Vector3::zeros());
        assert!(m.leaves.is_empty());
        let top = m.bark.iter().map(|t| t.v0.y.max(t.v1.y).max(t.v2.y)).fold(0., f64::max);
        assert!((top - 13.).abs() < 1e-9, "{}", top);
        let widest = m.bark.iter().map(|t| t.v0.xz().norm()).fold(0., f64::max);
        assert!((widest - 13. * 0.015).abs() < 1e-9, "{}", widest);
    }

    #[test]
    fn test_trunks_meander_and_are_irregular() {
        let mut p = params("quaking-aspen", &Value::Null);
        p.levels = 1;
        p.leaves = 0.;
        p.flare = 0.;
        p.lobe_depth = 0.;
        p.stems[0].curve_v = 0.;
        p.lean_v = 0.;
        let m = generate(&p, 0, Vector3::zeros());
        // The trunk's segments are straight and upright, so any horizontal drift of the rings'
        // centres, and any spread of the radii about them, comes from wander and roughness.
        let points: Vec<Vector3<f64>> = m.bark.iter().map(|t| t.v0).collect();
        // A ring's vertices share a height: take the ring nearest `y`.
        let at_height = |y: f64| -> Vec<Vector3<f64>> {
            let nearest = points.iter().map(|v| v.y).min_by(|a, b| (a - y).abs().total_cmp(&(b - y).abs())).unwrap();
            points.iter().filter(|v| (v.y - nearest).abs() < 1e-9).cloned().collect()
        };
        let ring = at_height(5.);
        let centre = ring.iter().sum::<Vector3<f64>>() / ring.len() as f64;
        assert!(centre.xz().norm() > 0.01, "trunk is straight: {}", centre);
        let radii: Vec<f64> = ring.iter().map(|v| (v - centre).xz().norm()).collect();
        let (lo, hi) = radii.iter().fold((f64::MAX, 0f64), |(lo, hi), &r| (lo.min(r), hi.max(r)));
        assert!(hi / lo > 1.05, "trunk is round: {} to {}", lo, hi);
        // The base stays put.
        let base = at_height(0.);
        let base_centre = base.iter().sum::<Vector3<f64>>() / base.len() as f64;
        assert!(base_centre.xz().norm() < 0.05, "{}", base_centre);
    }

    #[test]
    fn test_needles_are_tufts() {
        let p = params("quaking-aspen", &serde_json::json!({ "leaf_shape": "needles" }));
        let m = generate(&p, 1, Vector3::zeros());
        assert_eq!(m.leaves.len() % 5, 0);
        assert!(!m.leaves.is_empty());
    }

    fn aspen(overrides: Value) -> TreeMesh {
        generate(&params("quaking-aspen", &overrides), 4, Vector3::zeros())
    }

    #[test]
    fn test_summer_leaves_are_green_and_all_there() {
        let m = aspen(Value::Null);
        assert!(m.leaf_states.iter().all(|s| s.age == 0.));
        assert_eq!(m.leaves.len(), m.leaf_states.len() * m.leaf_triangles);
        // Each leaf's triangles carry its number.
        for (k, leaf) in m.leaves.chunks(m.leaf_triangles).enumerate() {
            assert!(leaf.iter().all(|t| t.face == k as u32));
        }
    }

    #[test]
    fn test_seasons_and_dead_branches_keep_the_shape() {
        let summer = aspen(Value::Null);
        let autumn = aspen(serde_json::json!({ "autumn": 0.6 }));
        let dying = aspen(serde_json::json!({ "dead_branches": 0.2 }));
        assert_eq!(summer.bark.len(), autumn.bark.len());
        assert_eq!(summer.bark[100].v0, autumn.bark[100].v0);
        // Dead branches' bark is split out, not changed.
        assert!(!dying.dead_bark.is_empty());
        assert_eq!(summer.bark.len(), dying.bark.len() + dying.dead_bark.len());
        // They keep few of their leaves, all dead.
        assert!(dying.leaf_states.len() < summer.leaf_states.len());
        assert!(dying.leaf_states.iter().any(|s| s.age == 2.));
    }

    #[test]
    fn test_leaves_turn_then_fall() {
        let count = |autumn: f64, fall: f64| aspen(serde_json::json!({ "autumn": autumn, "leaf_fall": fall })).leaf_states;
        let summer = count(0., 1.).len();
        let mid = count(0.5, 1.);
        let late = count(1., 1.);
        // Midway, some leaves are still green, some in full colour and some browning to fall,
        // and few have fallen.
        let (young, old) = mid.iter().fold((2f32, 0f32), |(lo, hi), s| (lo.min(s.age), hi.max(s.age)));
        assert!(young < 0.5 && old > 1.2, "{} to {}", young, old);
        assert!(mid.iter().filter(|s| s.age == 1.).count() > mid.len() / 4);
        assert!(mid.len() > summer * 9 / 10, "{} of {}", mid.len(), summer);
        // Late, most have fallen; unless the species keeps its dead leaves.
        assert!(late.len() < summer / 2, "{} of {}", late.len(), summer);
        let kept = count(1., 0.);
        assert_eq!(kept.len(), summer);
        assert!(kept.iter().all(|s| s.age <= 2.));
        assert!(kept.iter().filter(|s| s.age == 2.).count() > summer / 2);
    }

    #[test]
    fn test_exposed_leaves_turn_first() {
        let m = aspen(serde_json::json!({ "autumn": 0.3 }));
        let mean_age = |sunny: bool| {
            let ages: Vec<f32> = m.leaf_states.iter().filter(|s| (s.exposure > 0.6) == sunny).map(|s| s.age).collect();
            ages.iter().sum::<f32>() / ages.len() as f32
        };
        assert!(mean_age(true) > mean_age(false) * 1.1, "{} vs {}", mean_age(true), mean_age(false));
    }

    #[test]
    fn test_shape_ratios() {
        assert_eq!(shape_ratio(0, 0.), 0.2);
        assert_eq!(shape_ratio(0, 1.), 1.);
        assert_eq!(shape_ratio(3, 0.3), 1.);
        assert!((shape_ratio(5, 0.7) - 1.).abs() < 1e-12);
        assert!((shape_ratio(1, 0.5) - 1.).abs() < 1e-12);
    }

    #[test]
    fn test_taper() {
        assert_eq!(taper_radius(0., 1., 10., 0.5), 1.);
        assert_eq!(taper_radius(1., 1., 10., 0.5), 0.5);
        assert_eq!(taper_radius(1., 1., 10., 1.), 0.);
        // Between 1 and 2 the tip is rounded: full radius until near the end.
        assert_eq!(taper_radius(2., 1., 10., 0.5), 1.);
        assert!(taper_radius(2., 1., 10., 0.99) < 1.);
    }

    #[test]
    fn test_drooping_stems_turn_down() {
        let f = rot_x(60.);
        assert!((declination(&towards_vertical(f, 20.)) - 40.).abs() < 1e-9);
        assert!((declination(&towards_vertical(f, -20.)) - 80.).abs() < 1e-9);
        assert!(declination(&towards_vertical(f, 90.)).abs() < 1e-9);
    }
}
