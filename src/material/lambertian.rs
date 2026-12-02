use crate::color::Color;
use crate::ray::Ray;
use crate::intersection::Intersection;
use crate::scene::Scene;
use crate::material::model::{MaterialModel, ScatteredRay};
use crate::material::bsdf::LambertianBSDF;
use crate::material::functions::scatter_bsdf;

/// Ideal diffuse reflection, of an albedo that may come from a texture (`textures`).
pub struct Lambertian {
    pub albedo: crate::textures::ColorTexture,
}
impl MaterialModel for Lambertian {
    fn direct_emit(&self) -> bool { true }

    fn flat(&self) -> Option<crate::wavefront::flat::FlatMaterial> {
        match self.albedo {
            crate::textures::ColorTexture::Constant(albedo) => Some(crate::wavefront::flat::FlatMaterial::Diffuse { albedo }),
            _ => None,
        }
    }

    fn bake(&self, i: &Intersection, s: &Scene) -> Option<crate::material::model::Baked> {
        Some(crate::material::model::Baked::diffuse(self.albedo.eval(i, s)))
    }

    fn scatter(&self, r: &Ray, intersection: &Intersection, s: &Scene) -> ScatteredRay{
        // Shade whichever side the ray hit.
        let intersection = &intersection.facing(r);
        // Light sampled directly, and a cosine-weighted bounce, combined by MIS.
        let albedo = self.albedo.eval(intersection, s).as_reflectance();
        scatter_bsdf(&LambertianBSDF { albedo, normal: intersection.normal }, r, &intersection.point, s)
    }
}

/// Diffuse reflection from a rough surface: `lambertian` with a `roughness`, Oren and Nayar's
/// model (`bsdf::OrenNayarBSDF`), its facets' slopes spread `sigma` radians. (Not in the
/// kernels: the wavefront hands it to the host.)
pub struct RoughLambertian {
    pub albedo: crate::textures::ColorTexture,
    pub sigma: f64,
}

impl MaterialModel for RoughLambertian {
    /// Lambertian of its albedo there: Oren and Nayar's facets average out to about it.
    fn bake(&self, i: &Intersection, s: &Scene) -> Option<crate::material::model::Baked> {
        Some(crate::material::model::Baked::diffuse(self.albedo.eval(i, s)))
    }

    fn scatter(&self, r: &Ray, intersection: &Intersection, s: &Scene) -> ScatteredRay {
        let intersection = &intersection.facing(r);
        let albedo = self.albedo.eval(intersection, s).as_reflectance();
        scatter_bsdf(&crate::material::bsdf::OrenNayarBSDF { albedo, normal: intersection.normal, sigma: self.sigma }, r, &intersection.point, s)
    }
}
