//! # Canopy: the ground under the trees
//!
//! A landscape's ground cover is drawn from its simulation and climate, which know nothing of
//! the trees an ecosystem plants on it. So an ecosystem on a landscape hands it the crowns it
//! placed (`Slot::add`): where each tree stands, how far its crown shades, and whether it
//! drops needles or leaves. The ground then draws forest floor under them (litter, and moss
//! where it is damp; `scenery::Ground::cover`) instead of the bare rock or soil the terrain
//! alone would show, and graphs read the same as a field, `canopy`: how much of the ground a
//! crown covers, 0 to 1.
//!
//! Beyond the trees planted about the camera the ground cover draws woods of its own, from the
//! flora's communities (`flora::Regions::woods`), as crowns in a canopy material; the slot
//! notes how far the planted trees reach (`planted`), so the two meet without a seam.
//!
//! The ground's relief (`terrain::detail`) reads it too, its rock's ledges and its scree's
//! stones softened under the trees: scaled towards zero, which the displaced cells' bounds,
//! found before the trees were planted, allow for (they all include zero).

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

/// A tree's crown, seen from above: its trunk at (`x`, `z`) in the scene, the `radius` its
/// litter falls within, whether it drops needles (a conifer) rather than leaves, and whether
/// it is a shrub (whose few leaves don't bury rock).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crown {
    pub x: f64,
    pub z: f64,
    pub radius: f64,
    pub needles: bool,
    pub shrub: bool,
}

/// Crowns in a grid of cells, for finding those over a point.
#[derive(Debug, Default)]
pub struct Canopy {
    cell: f64,
    cells: HashMap<(i64, i64), Vec<Crown>>,
}

impl Canopy {
    pub fn new(crowns: &[Crown]) -> Canopy {
        let cell = crowns.iter().map(|c| c.radius).fold(1., f64::max) * 2.;
        let mut cells: HashMap<(i64, i64), Vec<Crown>> = HashMap::new();
        for c in crowns {
            cells.entry(((c.x / cell).floor() as i64, (c.z / cell).floor() as i64)).or_default().push(*c);
        }
        Canopy { cell, cells }
    }

    /// How much of the ground at (`x`, `z`) is under a crown, 0 to 1 (1 within most of its
    /// radius, fading to 0 at its edge, as the litter thins under its outer twigs), and of
    /// that, how much under conifers, and how much under shrubs.
    pub fn under(&self, x: f64, z: f64) -> (f64, f64, f64) {
        let (i, j) = ((x / self.cell).floor() as i64, (z / self.cell).floor() as i64);
        let (mut cover, mut needles, mut shrub) = (0f64, 0f64, 0f64);
        for di in -1..=1 {
            for dj in -1..=1 {
                for c in self.cells.get(&(i + di, j + dj)).into_iter().flatten() {
                    let d = (c.x - x).hypot(c.z - z);
                    if d >= c.radius { continue; }
                    let t = ((c.radius - d) / (0.4 * c.radius)).min(1.);
                    let w = t * t * (3. - 2. * t);
                    if w > cover {
                        needles = if c.needles { 1. } else { 0. };
                        shrub = if c.shrub { 1. } else { 0. };
                    }
                    cover = cover.max(w);
                }
            }
        }
        (cover, needles, shrub)
    }
}

/// The crowns over a landscape, added to as ecosystems are placed on it, before the render
/// reads them.
#[derive(Debug, Default)]
pub struct Slot(RwLock<Option<Arc<Canopy>>>, RwLock<Vec<Crown>>, RwLock<Vec<(f64, f64, f64)>>, RwLock<Vec<(f64, f64, f64)>>);

impl Slot {
    /// Add `crowns`, rebuilding the grid.
    pub fn add(&self, crowns: &[Crown]) {
        if crowns.is_empty() { return; }
        let mut all = self.1.write().unwrap();
        all.extend_from_slice(crowns);
        *self.0.write().unwrap() = Some(Arc::new(Canopy::new(&all)));
    }

    /// Note that trees were planted about (`x`, `z`) out to `reach` metres, thinning out over
    /// the last third of it (as an ecosystem's forests about the camera do): there the ground
    /// cover draws no woods of its own (`planted`).
    pub fn planted_about(&self, x: f64, z: f64, reach: f64) {
        self.2.write().unwrap().push((x, z, reach));
    }

    /// How fully trees were planted at (`x`, `z`), 0 to 1: 1 well within an ecosystem's
    /// reach, fading to 0 as its trees thin out towards its edge.
    pub fn planted(&self, x: f64, z: f64) -> f64 {
        Slot::within(&self.2.read().unwrap(), x, z)
    }

    /// As `planted_about`, for shrubs (planted less far than trees: `flora`).
    pub fn shrubs_about(&self, x: f64, z: f64, reach: f64) {
        self.3.write().unwrap().push((x, z, reach));
    }

    /// As `planted`, for shrubs.
    pub fn shrubs_planted(&self, x: f64, z: f64) -> f64 {
        Slot::within(&self.3.read().unwrap(), x, z)
    }

    fn within(reaches: &[(f64, f64, f64)], x: f64, z: f64) -> f64 {
        reaches.iter().map(|&(cx, cz, r)| {
            let t = ((r - (x - cx).hypot(z - cz)) / (0.3 * r)).clamp(0., 1.);
            t * t * (3. - 2. * t)
        }).fold(0., f64::max)
    }

    /// As `Canopy::under`; (0, 0, 0) with no crowns.
    pub fn under(&self, x: f64, z: f64) -> (f64, f64, f64) {
        match &*self.0.read().unwrap() {
            Some(c) => c.under(x, z),
            None => (0., 0., 0.),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_the_ground_is_under_the_crowns_it_was_given() {
        let slot = Slot::default();
        assert_eq!(slot.under(0., 0.), (0., 0., 0.));
        slot.add(&[Crown { x: 0., z: 0., radius: 5., needles: true, shrub: false }]);
        slot.add(&[Crown { x: 20., z: 0., radius: 3., needles: false, shrub: true }]);
        assert_eq!(slot.under(1., 1.), (1., 1., 0.));
        assert_eq!(slot.under(20., 1.), (1., 0., 1.));
        // Fading at the edge, and nothing beyond.
        let (edge, _, _) = slot.under(4.5, 0.);
        assert!(edge > 0. && edge < 1., "{}", edge);
        assert_eq!(slot.under(10., 0.).0, 0.);
        assert_eq!(slot.under(-100., 50.).0, 0.);
        // Where trees were planted, fading out over the last third of the reach.
        assert_eq!(slot.planted(0., 0.), 0.);
        slot.planted_about(0., 0., 300.);
        assert_eq!(slot.planted(100., 100.), 1.);
        assert!(slot.planted(260., 0.) > 0. && slot.planted(260., 0.) < 1.);
        assert_eq!(slot.planted(301., 0.), 0.);
    }
}
