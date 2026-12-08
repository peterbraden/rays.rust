use crate::material::texture::Medium;
use crate::shapes::geometry::Geometry;
use crate::intersection::{RawIntersection, Intersection};
use crate::na::Vector3;
use crate::ray::Ray;
use crate::shapes::bbox::BBox;
use std::sync::Arc;

pub struct SceneObject {
    pub geometry: Box<dyn Geometry + Sync + Send>,
    pub medium: Box<dyn Medium + Sync + Send>,
}
/*
impl SceneObject {
   pub fn intersects(&self, r: &Ray) -> Option<Intersection> { 
       match self.geometry.intersects(r) {
           Some(i) => {
               return Some(Intersection {
                  dist: i.dist, 
                  point: i.point,
                  normal: i.normal,
                  object: Arc::new(self),
               })
           },
           None => return None
       }
   }
}*/

impl Geometry for SceneObject {
   fn intersects(&self, r: &Ray) -> Option<RawIntersection> {
    self.geometry.intersects(r)
   }

    fn intersects_beyond(&self, r: &Ray, min: f64) -> Option<RawIntersection> {
        self.geometry.intersects_beyond(r, min)
    }

    fn intersects_range(&self, r: &Ray, min: f64, max: f64) -> Option<RawIntersection> {
        self.geometry.intersects_range(r, min, max)
    }

    fn occludes(&self, r: &Ray, min: f64, max: f64) -> bool {
        self.geometry.occludes(r, min, max)
    }

    fn fast_intersects(&self, r: &Ray) -> bool {
        self.geometry.fast_intersects(r)
    }

    fn primitives(&self) -> u64 {
        self.geometry.primitives()
    }

    fn inside(&self, p: &Vector3<f64>) -> bool {
        self.geometry.inside(p)
    }

    fn bounds(&self) -> BBox {
        self.geometry.bounds()
    }

    fn transformed_bounds(&self, t: &crate::na::geometry::Affine3<f64>) -> BBox {
        self.geometry.transformed_bounds(t)
    }

    fn is_stochastic(&self) -> bool {
        self.geometry.is_stochastic()
    }

    fn transmits(&self) -> bool {
        self.geometry.transmits()
    }

    fn transmittance(&self, r: &Ray, min: f64, max: f64) -> f64 {
        self.geometry.transmittance(r, min, max)
    }

    fn transmittance_color(&self, r: &Ray, min: f64, max: f64) -> crate::color::Color {
        self.geometry.transmittance_color(r, min, max)
    }

    fn flatten(&self) -> Option<Vec<crate::wavefront::flat::Prim>> {
        self.geometry.flatten()
    }

    fn level_of_detail(&self, r: &Ray, min: f64, max: f64) -> Option<usize> {
        self.geometry.level_of_detail(r, min, max)
    }

    fn kind(&self) -> &'static str {
        self.geometry.kind()
    }

    fn ocean(&self) -> Option<&crate::ocean::Ocean> {
        self.geometry.ocean()
    }

    fn faces_are_primitives(&self) -> bool {
        self.geometry.faces_are_primitives()
    }

    fn surface_area(&self) -> f64 {
        self.geometry.surface_area()
    }

    fn sample_surface(&self, u: [f64; 3]) -> Option<(Vector3<f64>, Vector3<f64>)> {
        self.geometry.sample_surface(u)
    }
}
