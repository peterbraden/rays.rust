//! A leaf's texture (the renderer's `material::leaf::LeafTexture`, which has the account of it
//! and its sources): its veins, the mottling of its blade, and where on it autumn begins.
//!
//! A point is given by where it is on its leaf (or leaflet), as `procedural::tree` lays the
//! leaf out: `u` across the midrib in units of the leaf's length, signed, and `v` along it, 0
//! at the stalk and 1 at the tip.
//!
//! The veins are drawn as a botanist describes them (Leaf Architecture Working Group, "Manual of
//! Leaf Architecture", Smithsonian Institution, 1999; Simpson, "Plant Systematics", ch. 9):
//! - pinnate: a midrib, and secondary veins leaving it in pairs at an angle, curving towards
//!   the tip as they near the margin (most broad leaves: beech, oak, birch, cherry);
//! - palmate: primary veins radiating from the stalk, each with secondaries off it (maples,
//!   plane, lime's three);
//! - parallel: veins running the leaf's length, converging at its base and tip (grasses,
//!   palms, bamboo, lilies);
//! - penniparallel: a stout midrib and, off it, many fine parallel veins, nearly straight
//!   and nearly at right angles to it, every few a stronger one, and no net between them
//!   (bananas, heliconias, gingers, cannas: the order Zingiberales), so the blade tears
//!   along them;
//! and between them, on the broad leaves, a net of finer veins enclosing areoles (cells of a
//! Worley pattern: Steven Worley, "A Cellular Texture Basis Function", SIGGRAPH '96).

use crate::{smoothstep, Real};

/// Venation: none, pinnate, palmate or parallel.
pub const VEINS_NONE: u32 = 0;
pub const VEINS_PINNATE: u32 = 1;
pub const VEINS_PALMATE: u32 = 2;
pub const VEINS_PARALLEL: u32 = 3;
pub const VEINS_PENNIPARALLEL: u32 = 4;

/// What a leaf's texture is made of (`load` reads one from numbers, in this order).
#[derive(Clone, Copy)]
pub struct LeafPattern<F: Real> {
    /// `VEINS_*`.
    pub veins: u32,
    /// Pairs of secondary veins (pinnate), primary veins (palmate), veins across the leaf
    /// (parallel), or veins each side (penniparallel).
    pub count: F,
    /// The angle between a secondary vein and the midrib, or the spread of a palmate leaf's
    /// outermost primaries from it, radians.
    pub angle: F,
    /// The midrib's width at the stalk, as a fraction of the leaf's length.
    pub width: F,
    /// How much paler and yellower the veins are than the blade, 0 for not at all.
    pub contrast: F,
    /// How strongly the blade is mottled: its chlorophyll uneven, in patches.
    pub mottle: F,
    /// How finely the net of small veins between the large ones is drawn: 0 for none.
    pub net: F,
    /// The factor that keeps the texture's mean brightness the plain leaf's (`gain`).
    pub gain: F,
}

/// Number of numbers in a pattern's record (`load`).
pub const LEAF_PATTERN_SIZE: u32 = 8;

impl<F: Real> LeafPattern<F> {
    /// A pattern from its record's numbers, in the order of its fields.
    pub fn load(x: [F; 8]) -> LeafPattern<F> {
        LeafPattern {
            veins: x[0].to_i32() as u32, count: x[1], angle: x[2], width: x[3],
            contrast: x[4], mottle: x[5], net: x[6], gain: x[7],
        }
    }
}

/// What the texture says of a point: how much of it is vein (0 to 1), how far it is from the
/// veins (0 on one, 1 in the middle of the blade between them), the mottling there (about -1
/// to 1), and the leaf's own tone: how much darker or lighter (`tone`) and yellower or bluer
/// (`hue`) it is than its species' mean, each -1 to 1.
#[derive(Clone, Copy)]
pub struct LeafTexel<F: Real> {
    pub vein: F,
    pub between: F,
    pub mottle: F,
    pub tone: F,
    pub hue: F,
}

/// A hash of two integers and a seed, as 32 bits (after PCG's output permutation).
fn hash(x: i32, y: i32, seed: u32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841) ^ seed.wrapping_mul(0xcb1a_b31f);
    h = h.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let w = ((h >> ((h >> 28) + 4)) ^ h).wrapping_mul(277_803_737);
    (w >> 22) ^ w
}

/// A number in [0, 1) from a hash.
fn unit<F: Real>(h: u32) -> F {
    F::of((h >> 8) as i32) / F::of(1 << 24)
}

/// Smooth value noise in about [-1, 1].
fn value_noise<F: Real>(x: F, y: F, seed: u32) -> F {
    let (fx, fy) = (x.floor(), y.floor());
    let (ix, iy) = (fx.to_i32(), fy.to_i32());
    let (tx, ty) = (x - fx, y - fy);
    let (sx, sy) = (tx * tx * (F::of(3) - F::of(2) * tx), ty * ty * (F::of(3) - F::of(2) * ty));
    let c = |i: i32, j: i32| unit::<F>(hash(ix + i, iy + j, seed)) * F::of(2) - F::of(1);
    let a = c(0, 0) + (c(1, 0) - c(0, 0)) * sx;
    let b = c(0, 1) + (c(1, 1) - c(0, 1)) * sx;
    a + (b - a) * sy
}

/// A vein's share of a point `d` from its centre line, for a vein `w` wide: 1 within its
/// middle, falling smoothly to 0 by its edge.
fn line<F: Real>(d: F, w: F) -> F {
    if w <= F::of(0) {
        return F::of(0);
    }
    F::of(1) - smoothstep(F::ratio(35, 100) * w, w, d)
}

/// The distance from (`u`, `v`) to the nearest of a pinnate leaf's secondary veins on its
/// side, and how far that vein is out from the midrib (0 to 1 of the way to where it fades):
/// veins leaving the midrib `count` pairs, between a tenth and nine tenths of the way up, at
/// `angle`, bending towards the tip; each pair's place jittered by `seed`.
fn secondaries<F: Real>(u: F, v: F, count: F, angle: F, seed: u32) -> F {
    let zero = F::of(0);
    let a = u.abs();
    let (sin, cos) = (angle.sin(), angle.cos());
    let cot = cos / sin.max(F::ratio(1, 100));
    // Where along the midrib the vein through this point left it, bending up as it goes out.
    let bend = F::ratio(18, 10);
    let start = v - a * cot - bend * a * a;
    let (first, last) = (F::ratio(6, 100), F::ratio(88, 100));
    let n = count.max(F::of(1));
    let spacing = (last - first) / n;
    // The two sides' veins alternate a little.
    let side = if u < zero { F::ratio(3, 10) } else { zero };
    let k = (start - first) / spacing - side;
    let i = k.round();
    if i < zero || i > n {
        return F::far();
    }
    let jitter = (unit::<F>(hash(i.to_i32(), if u < zero { 1 } else { 0 }, seed)) - F::ratio(1, 2)) * F::ratio(3, 10);
    // The perpendicular distance from the vein: along the midrib, across its slope.
    let slope = cot + F::of(2) * bend * a;
    (k - i - jitter).abs() * spacing / (F::of(1) + slope * slope).sqrt()
}

/// Distance to the nearest edge between cells of a jittered grid `cell` wide (Worley's F2 -
/// F1, halved): the net of small veins enclosing areoles.
fn areoles<F: Real>(u: F, v: F, cell: F, seed: u32) -> F {
    let (x, y) = (u / cell, v / cell);
    let (fx, fy) = (x.floor(), y.floor());
    let (ix, iy) = (fx.to_i32(), fy.to_i32());
    let (mut f1, mut f2) = (F::far(), F::far());
    let mut j = -1;
    while j <= 1 {
        let mut i = -1;
        while i <= 1 {
            let h = hash(ix + i, iy + j, seed ^ 0x5eed);
            let px = F::of(i) + unit::<F>(h) - (x - fx);
            let py = F::of(j) + unit::<F>(hash(h as i32, 7, seed)) - (y - fy);
            let d = (px * px + py * py).sqrt();
            if d < f1 {
                f2 = f1;
                f1 = d;
            } else if d < f2 {
                f2 = d;
            }
            i += 1;
        }
        j += 1;
    }
    (f2 - f1) * F::ratio(1, 2) * cell
}

impl<F: Real> LeafPattern<F> {
    /// The texture at (`u`, `v`) on leaf number `seed`'s blade.
    pub fn at(&self, u: F, v: F, seed: u32) -> LeafTexel<F> {
        let (zero, one) = (F::of(0), F::of(1));
        let v = v.clamp(zero, one);
        let a = u.abs();
        // The midrib, tapering to the tip.
        let mid_w = self.width * (one - F::ratio(7, 10) * v);
        let mut vein = zero;
        // The distance to the nearest large vein, in units of the leaf's length.
        let mut near = F::far();
        if self.veins == VEINS_PINNATE || self.veins == VEINS_PALMATE {
            vein = line(a, mid_w);
            near = a;
            let d = secondaries(u, v, self.count, self.angle, seed);
            // Secondaries thin as they go out, and fade before the margin.
            let w = F::ratio(55, 100) * mid_w * (-a / F::ratio(22, 100)).exp();
            vein = vein.max(line(d, w));
            near = near.min(d);
        }
        if self.veins == VEINS_PALMATE {
            // Primaries radiating from the stalk, either side of the midrib out to `angle`.
            let r = (u * u + v * v).sqrt();
            let phi = a.atan2(v);
            let n = (self.count - one).max(F::of(2)) / F::of(2);
            let step = self.angle / n;
            let k = (phi / step).round().clamp(one, n);
            let d = r * (phi - k * step).sin().abs();
            let w = F::ratio(8, 10) * self.width * (one - F::ratio(8, 10) * r).max(F::ratio(15, 100));
            vein = vein.max(line(d, w));
            near = near.min(d);
        }
        if self.veins == VEINS_PARALLEL {
            // Veins along the leaf, drawn together at its base and tip.
            let taper = (F::of(4) * v * (one - v)).max(F::ratio(5, 100)).sqrt();
            let spacing = F::ratio(1, 2) / self.count.max(one);
            let x = a / (taper * spacing);
            let d = (x - x.round()).abs() * spacing * taper;
            let major = if (x.round().to_i32() & 3) == 0 { one } else { F::ratio(45, 100) };
            vein = line(a, mid_w).max(major * line(d, F::ratio(3, 10) * mid_w));
            near = near.min(d.min(a));
        }
        if self.veins == VEINS_PENNIPARALLEL {
            // Straight veins from the midrib at `angle`, `count` each side, every fifth
            // stronger, bending a little towards the tip near the margin.
            let cot = self.angle.cos() / self.angle.sin().max(F::ratio(1, 100));
            let spacing = one / self.count.max(one);
            let k = (v - a * cot - F::ratio(4, 10) * a * a) / spacing;
            let i = k.round();
            // Each vein a little off the even spacing, and of its own strength.
            let h = hash(i.to_i32(), if u < zero { 1 } else { 0 }, seed ^ 0x9a11);
            let jitter = (unit::<F>(h) - F::ratio(1, 2)) * F::ratio(3, 10);
            let d = (k - i - jitter).abs() * spacing * self.angle.sin();
            let major = if (i.to_i32() % 5) == 0 { one } else { F::ratio(2, 10) + F::ratio(25, 100) * unit::<F>(h >> 3) };
            vein = line(a, mid_w).max(major * line(d, F::ratio(7, 100) * self.width * (one + major)));
            near = a.min(d);
        }
        // The net of fine veins between the large ones, on the broad leaves.
        if self.net > zero && (self.veins == VEINS_PINNATE || self.veins == VEINS_PALMATE) {
            // Tertiary veins, faint, and the quaternaries' finer, fainter net within them: on
            // a leaf a hand's length, a few millimetres and one apart.
            let d = areoles(u, v, self.net, seed);
            let fine = areoles(u, v, self.net * F::ratio(35, 100), seed ^ 0xa5);
            let tertiary = F::ratio(32, 100) * line(d, F::ratio(12, 100) * self.width);
            let quaternary = F::ratio(14, 100) * line(fine, F::ratio(7, 100) * self.width);
            vein = vein.max(tertiary).max(quaternary);
        }
        let between = if near >= F::far() { one } else { smoothstep(zero, F::ratio(4, 100), near) };
        // Patches of uneven chlorophyll, about a tenth of the leaf across, and finer.
        let s = seed.wrapping_mul(0x9e37_79b9);
        let mottle = F::ratio(7, 10) * value_noise(u * F::of(9), v * F::of(9), s) + F::ratio(3, 10) * value_noise(u * F::of(23), v * F::of(23), s ^ 0x77);
        // Each leaf a little different: in sun or shade as it grew, young or old.
        let tone = unit::<F>(hash(seed as i32, 11, 0x70e)) * F::of(2) - one;
        let hue = unit::<F>(hash(seed as i32, 13, 0x70e)) * F::of(2) - one;
        LeafTexel { vein, between, mottle, tone, hue }
    }

    /// A leaf's colours, reflectance `r` and transmittance `t` (each per channel), at a point
    /// of `texel`, as seen from its upper side or, `under`, its lower: the veins paler and
    /// yellower, having less chlorophyll than the blade; the blade mottled; the underside paler
    /// and greyer, its hairs and wax scattering more, and its veins standing out. Kept to what
    /// the leaf can do: reflectance and transmittance together no more than all of the light.
    pub fn colours(&self, r: [F; 3], t: [F; 3], texel: &LeafTexel<F>, under: bool) -> ([F; 3], [F; 3]) {
        let one = F::of(1);
        let c = self.contrast * if under { F::ratio(16, 10) } else { one };
        let blade = self.gain * (one + self.mottle * F::ratio(12, 100) * texel.mottle) * (one + F::ratio(12, 100) * texel.tone);
        // Yellower leaves more red and less blue, bluer ones the other way.
        let shade = [one + F::ratio(14, 100) * texel.hue, one, one - F::ratio(14, 100) * texel.hue];
        // The veins: brighter, most in red, least in blue (towards yellow-green).
        let lift = [F::ratio(16, 10), one, F::ratio(3, 10)];
        let under_tint = [F::ratio(130, 100), F::ratio(118, 100), F::ratio(140, 100)];
        let mut ro = r;
        let mut to = t;
        let mut k = 0;
        while k < 3 {
            let vein = one + c * lift[k] * texel.vein;
            ro[k] = r[k] * blade * shade[k] * vein * if under { under_tint[k] } else { one };
            to[k] = t[k] * blade * shade[k] * (one + F::ratio(7, 10) * c * lift[k] * texel.vein);
            let total = ro[k] + to[k];
            let most = F::ratio(98, 100);
            if total > most {
                ro[k] = ro[k] * most / total;
                to[k] = to[k] * most / total;
            }
            k += 1;
        }
        (ro, to)
    }

    /// How much further into autumn a point is than its leaf as a whole: the blade between the
    /// veins yellows first and the veins stay green longest, in blotches, as leaves are seen to
    /// (Lee et al. 2003, cited by the renderer's `Leaf`).
    pub fn age_offset(&self, texel: &LeafTexel<F>) -> F {
        F::ratio(35, 100) * (texel.between - F::ratio(1, 2)) - F::ratio(3, 10) * texel.vein + F::ratio(25, 100) * texel.mottle
    }
}
