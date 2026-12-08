use crate::na::{Vector3};
use crate::ray::Ray;
use crate::material::model::{MaterialModel, ScatteredRay, LightSampling};
use crate::material::bsdf::{BSDF, power_heuristic};
use crate::sceneobject::SceneObject;
use crate::geometry::{random_point_on_unit_sphere};
use crate::intersection::Intersection;
use crate::color::Color;
use crate::geometry::{rand};
use crate::light::Light;
use crate::scene::Scene;

pub fn refract(v: Vector3<f64>, n: Vector3<f64>, ni_over_nt:f64) -> Option<Vector3<f64>> {
    let uv = v.normalize();
    let dt = uv.dot(&n);
    let discriminant = 1.0 - ni_over_nt * ni_over_nt * (1.0 - dt*dt);
    if discriminant > 0.0 {
        return Some( (uv - n * dt) * ni_over_nt - n * discriminant.sqrt())
    }
    None
}

/// Schlick approximation of Fresnel
pub fn schlick(cosine:f64, ref_idx:f64) -> f64 {
    let r0 = ((1.0 - ref_idx) / (1.0 + ref_idx)).powi(2);
    r0 + (1.0-r0) * (1.0 - cosine).powi(5)
}

pub fn reflect(v: Vector3<f64>, normal: Vector3<f64>) -> Vector3<f64> {
    v - normal * 2.0 * normal.dot(&v)
}

/// A direction for diffuse reflection: the normal plus a point uniformly distributed on the
/// unit sphere, normalised, which is distributed in proportion to the cosine of the angle from
/// the normal.
fn lambertian_direction(normal: Vector3<f64>, on_sphere: Vector3<f64>) -> Vector3<f64> {
    let d = normal + on_sphere;
    // The sample can (rarely) cancel the normal exactly.
    if d.norm() < 1e-9 { normal } else { d.normalize() }
}

/// Implement Lambertian reflection (purely diffuse) for ambient incoming light (light at a random
/// incoming angle.)
/// Practically, we reflect in a random direction about the normal, chosen by
/// `lambertian_direction`. This will be very noisy if we don't subsample a lot.
pub fn scatter_lambertian(albedo: Color, intersection: &Intersection) -> ScatteredRay {
    let refl = Ray {
        ro: intersection.point,
        // Normal plus a point on the unit sphere gives a cosine-weighted direction.
        rd: lambertian_direction(intersection.normal, random_point_on_unit_sphere()),
    };
    ScatteredRay{ light_sampling: LightSampling::None, emit: Color::black(), attenuate:albedo, ray: Some(refl) }
}

/// How far to move a scattered ray's origin off the surface, onto the side it travels into:
/// twice the bias the trace already pushed the hit outward by (the scene's `shadow_bias` or the
/// hit's error bound, `Intersection::spawn_offset`), so a ray going in starts as far inside as
/// it would otherwise have started outside.
pub fn surface_offset(intersection: &Intersection, s: &Scene) -> f64 {
    2. * s.render.shadow_bias.max(intersection.spawn_offset())
}

/// Probability that light is reflected rather than transmitted at a dielectric boundary.
/// Returns 1 for total internal reflection.
pub fn fresnel_reflectance(cos_i: f64, ni_over_nt: f64, refractive_index: f64) -> f64 {
    let sin2_t = ni_over_nt * ni_over_nt * (1.0 - cos_i * cos_i);
    if sin2_t >= 1.0 {
        return 1.0;
    }
    let cos_t = (1.0 - sin2_t).sqrt();
    // Schlick needs the cosine on the less dense side, ie. the larger angle.
    schlick(cos_i.min(cos_t), refractive_index)
}

pub fn scatter_dielectric(
    refractive_index: f64,
    albedo: Color,
    r: &Ray,
    intersection: &Intersection,
    offset: f64,
) -> ScatteredRay {

    let drn = r.rd.dot(&intersection.normal);
    let exiting = drn > 0.0;
    
    // Normal on the side the ray arrives from. When the ray shoots through the object back
    // into vacuum, the surface normal has to be inverted.
    let outward_normal = if exiting { -intersection.normal } else { intersection.normal };
    
    let ni_over_nt = if exiting {
        refractive_index // Assumes it comes from air - TODO
    } else {
        1.0 / refractive_index
    };

    let cos_i = drn.abs() / r.rd.norm();
    let reflect_prob = fresnel_reflectance(cos_i, ni_over_nt, refractive_index);

    if let Some(refracted) = refract(r.rd, outward_normal, ni_over_nt) {
        if rand() >= reflect_prob {
            return ScatteredRay{ light_sampling: LightSampling::None, emit: Color::black(),
                attenuate: albedo,
                ray: Some( Ray {
                    ro: intersection.point - outward_normal * offset,
                    rd: refracted
                }),
            };
        }
    }

    // Fresnel or total internal reflection: the ray stays on the side it arrived from.
    let reflected = reflect(r.rd, intersection.normal);
    ScatteredRay { light_sampling: LightSampling::None, emit: Color::black(),
        attenuate: Color::white(),
        ray: Some(Ray {
            ro: intersection.point + outward_normal * offset,
            rd: reflected
        }) 
    }
}


/// A shadow ray to the sun or the sky kept rather than traced (`deferring`): the ray, whether it is
/// along the sun's direction exactly, and the light it would bring unshadowed.
#[derive(Clone, Copy, Debug)]
pub struct Deferred {
    pub ray: Ray,
    pub distance: f64,
    pub sun: bool,
    pub light: Color,
}

/// The most shadow rays a vertex keeps (`deferring`): what a path's next round traces for it
/// (`pathtrace::find_all`'s second and third jobs).
pub const DEFERRED_MOST: usize = 2;

thread_local! {
    static DEFERRED: std::cell::RefCell<Option<Vec<Deferred>>> = const { std::cell::RefCell::new(None) };
}

/// Run `f` (a vertex's shading), with `keep`, keeping the shadow rays of the sun, the sky and
/// point lights it would trace, rather than trace them, up to `DEFERRED_MOST` (more are
/// traced): for a vertex whose shadow rays the device traces (`kernels::host::shade`). Only for
/// a material whose `emit` is the light these functions return, unscaled
/// (`MaterialModel::direct_emit`): what a kept ray returns is its light unshadowed, to be taken
/// back if the ray is blocked. What `f` returns, and the rays kept (none without `keep`).
pub fn deferring<R>(keep: bool, f: impl FnOnce() -> R) -> (R, Vec<Deferred>) {
    let was = DEFERRED.with(|d| d.replace(keep.then(|| Vec::with_capacity(DEFERRED_MOST))));
    let r = f();
    let kept = DEFERRED.with(|d| d.replace(was)).unwrap_or_default();
    (r, kept)
}

/// The light from a light along `ray` (a unit direction), up to `distance`: `light` of what
/// gets through. Kept rather than traced (`deferring`) if keeping, as `light` unshadowed.
fn through_to(ray: &Ray, distance: f64, sun: bool, s: &Scene, light: impl Fn(Color) -> Color) -> Color {
    {
        let kept = DEFERRED.with(|d| match d.borrow_mut().as_mut() {
            Some(v) if v.len() < DEFERRED_MOST => {
                let unshadowed = light(Color::white());
                if unshadowed.rgb.max() > 0. {
                    v.push(Deferred { ray: *ray, distance, sun, light: unshadowed });
                }
                Some(unshadowed)
            }
            _ => None,
        });
        if let Some(unshadowed) = kept {
            return unshadowed;
        }
    }
    let transmitted = s.objects.transmittance(ray, distance, f64::MIN_POSITIVE);
    if transmitted.rgb.max() > 0. { light(transmitted) } else { Color::black() }
}

/// Diffuse light arriving directly from the scene's lights (next-event estimation): every point
/// light that isn't in shadow, and one sample of the area lights. Point lights can't be hit by
/// scattered rays at all, and small area lights rarely are, so diffuse materials sample them
/// explicitly. Materials that call this set `LightSampling::Exclusive`, so the trace ignores
/// emission from area lights hit by their continuation ray, which would count them twice.
pub fn direct_lighting(albedo: Color, intersection: &Intersection, s: &Scene) -> Color {
    // Only materials that scatter call this (`ggx::regularised`).
    crate::material::ggx::scattered();
    let mut direct = Color::black();
    // With a light BVH, point lights are sampled with the area lights below.
    for light in s.lights.iter().filter(|_| s.sums_point_lights()) {
        let light_vec = light.position - intersection.point;
        let shadow_ray = Ray {ro: intersection.point, rd: light_vec.normalize()};
        direct = direct + through_to(&shadow_ray, light_vec.norm(), false, s, |transmitted| diffuse(albedo, intersection, &light_vec, light) * transmitted);
    }
    for sun in s.directional_lights() {
        let cos = sun.direction.dot(&intersection.normal);
        if cos > 0. {
            let ray = Ray { ro: intersection.point, rd: sun.direction };
            direct = direct + through_to(&ray, sun.shadow_distance, true, s,
                |transmitted| albedo * sun.irradiance_at(&intersection.point) * transmitted * (cos / std::f64::consts::PI));
        }
    }
    direct + sample_area_light(albedo, intersection, s)
}

/// One sample of the light reflected from the area lights, following Peter Shirley, Changyaw
/// Wang and Kurt Zimmerman, "Monte Carlo Techniques for Direct Lighting Calculations", ACM
/// Transactions on Graphics 15(1), 1996, doi:10.1145/226150.226151.
///
/// Rather than integrating incoming light over directions, integrate over the lights' surfaces.
/// For a point y on a light, with normal n_y, at distance d along the unit direction w from the
/// shaded point x with normal n_x, a patch dA subtends solid angle cos(theta_y) dA / d^2, so
///
/// ```text
/// L_direct(x) = integral over lights of (albedo / pi) L_e(y, -w) cos(theta_x) cos(theta_y) / d^2 V(x, y) dA
/// ```
///
/// where V is 1 if nothing blocks the segment from x to y. Choosing a light with probability
/// P (in proportion to its power: `Scene::area_light_choice`), then a point on it uniformly by
/// area, gives density p(y) = P / area, and the estimate is the integrand divided by p(y). This
/// is light sampling alone; `direct_lighting_mis` combines it with sampling the BSDF.
fn sample_area_light(albedo: Color, intersection: &Intersection, s: &Scene) -> Color {
    let normal = intersection.normal;
    sample_lights_with(&intersection.point, s, |w, _| {
        let cos_x = w.dot(&normal);
        if cos_x <= 0. { Color::black() } else { albedo * (cos_x / std::f64::consts::PI) }
    })
}

/// One sample of the light arriving at `point` from the area lights, as `sample_area_light`,
/// with what happens to it there left to `response`: for a unit direction w towards the light,
/// the fraction of radiance arriving from w that leaves towards the viewer, per steradian (the
/// BSDF times the cosine at a surface, the phase function times the albedo in a medium). The
/// estimate is L_e(y, -w) response(w) cos(theta_y) / d^2 / p(y), with a shadow ray only when
/// that is non-zero. `response` is also given the density of having picked w, per steradian
/// (`area_light_pdf`), for weighting the sample by multiple importance sampling.
pub fn sample_area_light_with(point: &Vector3<f64>, s: &Scene, response: impl Fn(&Vector3<f64>, f64) -> Color) -> Color {
    let n = s.area_lights.len();
    if n == 0 {
        return Color::black();
    }
    let (_, _, i) = s.area_light_choice.sample(rand());
    let chosen = s.area_light_choice.probability(i);
    sample_area_light_from(point, s, i, chosen, response, &|r: &Ray, d: f64| s.objects.transmittance(r, d, f64::MIN_POSITIVE))
}

/// One sample of light from the sampled lights at `point`, `response` as for
/// `sample_area_light_with`: with a light BVH (`light_bvh`), one light, point or area, chosen
/// by its importance there (the point lights aren't then summed separately); otherwise one
/// area light chosen by power, if `sample_lights` is on.
pub fn sample_lights_with(point: &Vector3<f64>, s: &Scene, response: impl Fn(&Vector3<f64>, f64) -> Color) -> Color {
    sample_lights_through(point, s, response, &|r: &Ray, d: f64| s.objects.transmittance(r, d, f64::MIN_POSITIVE))
}

/// As `sample_lights_with`, with what reaches `point` from a light along a ray (towards it,
/// unit direction) over a distance left to `transmit`: the scene's transmittance, or an
/// approximation of light diffused through a cloud (`volume`'s `diffusion`).
pub fn sample_lights_through(point: &Vector3<f64>, s: &Scene, response: impl Fn(&Vector3<f64>, f64) -> Color,
                             transmit: &dyn Fn(&Ray, f64) -> Color) -> Color {
    sample_lights_towards(point, s, None, response, transmit)
}

/// As `sample_lights_through`, the light BVH choosing for a receiver in a medium that scatters
/// by `lobe` (`LightBvh::sample_towards`).
pub fn sample_lights_towards(point: &Vector3<f64>, s: &Scene, lobe: Option<&crate::light_bvh::Lobe>,
                             response: impl Fn(&Vector3<f64>, f64) -> Color, transmit: &dyn Fn(&Ray, f64) -> Color) -> Color {
    let bvh = match s.light_bvh() {
        None => {
            if !s.render.sample_lights || s.area_lights.is_empty() {
                return Color::black();
            }
            let (_, _, i) = s.area_light_choice.sample(rand());
            return sample_area_light_from(point, s, i, s.area_light_choice.probability(i), response, transmit);
        },
        Some(b) => b,
    };
    let (i, chosen) = match bvh.sample_towards(point, lobe, rand()) {
        Some(x) => x,
        None => return Color::black(),
    };
    let areas = s.bvh_area_lights();
    if i < areas {
        return sample_area_light_from(point, s, i, chosen, response, transmit);
    }
    // A point light: a delta in direction, so no MIS (an infinite density).
    let light = &s.lights[i - areas];
    let to_light = light.position - point;
    let d2 = to_light.norm_squared();
    let w = to_light / d2.sqrt();
    let r = response(&w, f64::INFINITY);
    if r == Color::black() {
        return r;
    }
    let intensity = light.radiant_intensity(&-w);
    if intensity == Color::black() {
        return intensity;
    }
    let transmitted = transmit(&Ray { ro: *point, rd: w }, d2.sqrt());
    r * intensity * transmitted / (d2 * chosen)
}

/// One sample of area light `i`, chosen with probability `chosen`.
pub(crate) fn sample_area_light_from(point: &Vector3<f64>, s: &Scene, i: usize, chosen: f64, response: impl Fn(&Vector3<f64>, f64) -> Color,
                          transmit: &dyn Fn(&Ray, f64) -> Color) -> Color {
    let light = &s.area_lights[i];
    // A point on the light, with its density per solid angle (`Geometry::sample_from`: by area
    // for most shapes, by the subtended cone for spheres).
    let (y, n_y, pdf) = match light.geometry.sample_from(point, [rand(), rand(), rand()]) {
        Some(sample) => sample,
        None => return Color::black(),
    };
    let to_light = y - point;
    let d = to_light.norm();
    let w = to_light / d;
    let pdf = pdf * chosen;
    let response = response(&w, pdf);
    if response == Color::black() {
        return Color::black();
    }
    // Texture coordinates of the sampled point, for textured emitters; a shape of many parts
    // (a mesh) doesn't say which part was sampled, so it takes the texture's mean.
    let uv = if light.geometry.primitives() == 1 { light.geometry.uv(&y, 0) } else { None };
    let at = crate::graph::Context::lifted(y, n_y).with_fields(light.medium.fields());
    let emitted = light.medium.material_at(y).emitted_in(&at, &-w, uv);
    if emitted == Color::black() {
        return Color::black();
    }
    // Stop the shadow ray just short of the light, which would otherwise block itself.
    let shadow_ray = Ray { ro: *point, rd: w };
    let transmitted = transmit(&shadow_ray, d * (1. - 1e-6));
    if transmitted.rgb.max() <= 0. {
        return Color::black();
    }
    response * emitted * (transmitted / pdf)
}

/// The density per steradian with which `sample_area_light_with`, from `point`, picks the
/// point `y` with normal `n_y` on the area light `light`: the chance of choosing that light
/// (`Scene::area_light_choice`), times the shape's own density per solid angle
/// (`Geometry::pdf_from`).
pub fn area_light_pdf(point: &Vector3<f64>, y: &Vector3<f64>, n_y: &Vector3<f64>, light: &SceneObject, s: &Scene) -> f64 {
    let chosen = s.area_light_index(light).map_or(0., |i| match s.light_bvh() {
        Some(bvh) => bvh.pmf(point, i),
        None => s.area_light_choice.probability(i),
    });
    if chosen == 0. {
        return 0.;
    }
    light.geometry.pdf_from(point, y, n_y) * chosen
}

/// Light arriving directly from the scene's lights at `point`, and reflected towards unit `wo`
/// by `bsdf` (next-event estimation), weighted for multiple importance sampling with the BSDF
/// sampling of the material's scattered ray (see `material::bsdf`). The material marks that
/// ray `LightSampling::MIS` with its density, so the trace weights the lights it hits alike.
///
/// - Point lights can't be hit by a scattered ray, so are sampled alone: f cos I / d².
/// - The sun (`sun_light_mis`): as a point for BSDFs that can't resolve its disc, and
///   otherwise one direction on the disc, weighted against the BSDF's density for it; a
///   polished surface's lobe can be narrower than the disc, and BSDF sampling takes over.
/// - The area lights: one sample (`sample_area_light_with`), weighted alike.
/// - The sky, if sampled (`sky_light_mis`): one direction, weighted alike.
pub fn direct_lighting_mis(bsdf: &dyn BSDF, point: &Vector3<f64>, wo: &Vector3<f64>, s: &Scene) -> Color {
    let mut direct = Color::black();
    for light in s.lights.iter().filter(|_| s.sums_point_lights()) {
        let light_vec = light.position - point;
        let d2 = light_vec.norm_squared();
        let wi = light_vec / d2.sqrt();
        let f = bsdf.eval(wo, &wi);
        if f == Color::black() {
            continue;
        }
        let shadow_ray = Ray { ro: *point, rd: wi };
        direct = direct + through_to(&shadow_ray, d2.sqrt(), false, s, |transmitted| f * light.radiant_intensity(&-wi) * (transmitted / d2));
    }
    for sun in s.directional_lights() {
        direct = direct + sun_light_mis(sun, bsdf, point, wo, s);
    }
    if let Some(env) = &s.environment {
        direct = direct + sky_light_mis(env, bsdf, point, wo, s);
    }
    direct + sample_lights_with(point, s, |wi, pdf| {
        let f = bsdf.eval(wo, wi);
        if f == Color::black() { f } else { f * power_heuristic(pdf, bsdf.pdf(wo, wi)) }
    })
}

/// The sky's light reflected towards `wo` by `bsdf` at `point`, for `direct_lighting_mis`: one
/// direction sampled in proportion to the sky's tabulated brightness (`environment`), with a
/// shadow ray to the sky, weighted by the power heuristic against the BSDF's density.
fn sky_light_mis(env: &crate::environment::Environment, bsdf: &dyn BSDF, point: &Vector3<f64>, wo: &Vector3<f64>, s: &Scene) -> Color {
    let (wi, pdf) = env.sample([rand(), rand()]);
    if pdf <= 0. {
        return Color::black();
    }
    let f = bsdf.eval(wo, &wi);
    if f == Color::black() {
        return f;
    }
    let ray = Ray { ro: *point, rd: wi };
    through_to(&ray, crate::light::SUN_SHADOW_DISTANCE, false, s,
        |transmitted| f * env.radiance(&ray, s) * transmitted * (power_heuristic(pdf, bsdf.pdf(wo, &wi)) / pdf))
}

/// Below this, the BSDF's density towards the sun times the disc's solid angle, the BSDF can't
/// resolve the disc: the sun is treated as a point (`sun_light_mis`).
pub const POINT_SUN: f64 = 1e-3;

/// The sun's light reflected towards `wo` by `bsdf` at `point`, for `direct_lighting_mis`.
///
/// For most BSDFs the disc, 0.27° in radius, is a point: the BSDF hardly varies across it, and
/// its density for a direction there, q, is tiny beside the disc's own, about 1 / Ω for solid
/// angle Ω = 6.8e-5 sr. Then the power heuristic gives light sampling a weight of
/// 1 / (1 + (q Ω)²), within 1e-6 of one, and the light is f E cos θ for irradiance E, from the
/// centre, as without MIS: no sampling of the disc, which costs as much as the rest of shading
/// a diffuse surface. BSDF-sampled rays that see the disc still take their power heuristic
/// weight, (q Ω)² at most 1e-6, which this counts twice: a negligible bias.
///
/// A glossy lobe narrow enough to resolve the disc (q Ω ≥ `POINT_SUN`) samples it properly:
/// one direction distributed nearly as the disc's radiance (`Sun::sample_disc_at`), weighted by
/// the power heuristic against the BSDF's density there.
fn sun_light_mis(sun: &crate::light::Sun, bsdf: &dyn BSDF, point: &Vector3<f64>, wo: &Vector3<f64>, s: &Scene) -> Color {
    if bsdf.pdf(wo, &sun.direction) * sun.solid_angle() < POINT_SUN {
        let f = bsdf.eval(wo, &sun.direction);
        if f == Color::black() {
            return f;
        }
        let ray = Ray { ro: *point, rd: sun.direction };
        return through_to(&ray, sun.shadow_distance, true, s, |transmitted| f * sun.irradiance_at(point) * transmitted);
    }
    let (wi, radiance, pdf) = sun.sample_disc_at(point, [rand(), rand()]);
    let f = bsdf.eval(wo, &wi);
    if f == Color::black() {
        return f;
    }
    let ray = Ray { ro: *point, rd: wi };
    through_to(&ray, sun.shadow_distance, false, s, |transmitted| f * radiance * (transmitted * power_heuristic(pdf, bsdf.pdf(wo, &wi)) / pdf))
}

/// Scatter by `bsdf`: light from the lights sampled directly (`direct_lighting_mis`) as
/// emission, and a ray continuing in a direction sampled from the BSDF, carrying its density so
/// the lights it hits are weighted to match.
pub fn scatter_bsdf(bsdf: &dyn BSDF, r: &Ray, point: &Vector3<f64>, s: &Scene) -> ScatteredRay {
    let wo = -r.rd.normalize();
    let emit = direct_lighting_mis(bsdf, point, &wo, s);
    // The path scatters here (`ggx::regularised`).
    crate::material::ggx::scattered();
    match bsdf.sample(&wo, [rand(), rand(), rand()]) {
        Some(sample) => ScatteredRay {
            emit,
            attenuate: sample.weight,
            ray: Some(Ray { ro: *point, rd: sample.wi }),
            light_sampling: LightSampling::MIS { bsdf_pdf: sample.pdf },
        },
        None => ScatteredRay { emit, attenuate: Color::black(), ray: None, light_sampling: LightSampling::MIS { bsdf_pdf: 0. } },
    }
}

/// Light reflected by a Lambertian surface from a point light, pbrt's convention: `intensity` is
/// radiant intensity, so irradiance falls off with the square of distance, and the BRDF is
/// albedo / pi.
pub fn diffuse (pigment: Color, i: &Intersection, light_vec: &Vector3<f64>, light: &Light) -> Color {
    let cos = light_vec.normalize().dot(&i.normal);
    if cos.is_sign_positive() {
        light.radiant_intensity(&-light_vec.normalize()) * pigment * (cos / (std::f64::consts::PI * light_vec.norm_squared()))
    } else {
        Color::black()
    }
}

pub fn phong (phong: f64, r: &Ray, intersection: &Intersection, light_vec: &Vector3<f64>) -> Color {
    if phong < f64::MIN_POSITIVE {
        return Color::black();
    }
    let ln = light_vec.normalize();
    let refl = ln - (intersection.normal * (2.0 * intersection.normal.dot(&ln) ) ); 
    let dp = refl.dot(&r.rd);

    if dp > 0f64 {
        let spec_scale = dp.powf(phong);
        return Color::white() * spec_scale;
    }

    Color::black()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sceneobject::SceneObject;
    use crate::shapes::sphere::Sphere;
    use crate::material::texture::Solid;
    use crate::material::legacy::FlatColor;
    use std::sync::Arc;

    #[test]
    fn test_shadow_rays_are_kept_only_within_deferring() {
        let s = crate::scenefile::SceneFile::from_string(r#"{
            "background": [0, 0, 0],
            "sun": { "direction": [0.3, 1, 0.2], "intensity": 1 },
            "camera": { "location": [0, 3, 0], "lookat": [0, 0, 0], "up": [0, 0, 1], "angle": 0.5 },
            "objects": [ { "type": "plane", "y": 0, "material": { "type": "lambertian", "albedo": [0.5, 0.5, 0.5] } } ]
        }"#.to_string());
        let r = Ray { ro: Vector3::new(0., 3., 0.), rd: Vector3::new(0., -1., 0.) };
        let hit = s.objects.nearest_intersection(&r, f64::INFINITY, 0.).unwrap();
        let light = || direct_lighting(Color::new(0.5, 0.5, 0.5), &hit, &s);
        // Kept: the sun's ray, its light unshadowed returned in its place.
        let (kept_light, kept) = deferring(true, light);
        assert_eq!(kept.len(), 1);
        assert!(kept[0].sun && kept_light.rgb.max() > 0.);
        // Not asked to keep, or after: traced, and nothing kept.
        assert!(deferring(false, light).1.is_empty());
        let (inner, outer) = deferring(true, || deferring(false, light).1.len());
        assert_eq!((inner, outer.len()), (0, 0));
        assert_eq!(light(), kept_light);
    }

    #[test]
    fn test_lambertian_is_cosine_weighted() {
        // For a cosine-weighted hemisphere, E[cos theta] = 2/3.
        let n = Vector3::new(0., 1., 0.);
        let samples = 100_000;
        let mean: f64 = (0..samples)
            .map(|_| lambertian_direction(n, random_point_on_unit_sphere()).dot(&n))
            .sum::<f64>() / samples as f64;
        assert!((mean - 2. / 3.).abs() < 0.01, "mean cosine {}", mean);
    }

    #[test]
    fn test_fresnel_continuous_at_critical_angle() {
        // Exiting glass, just inside the critical angle (cos ~0.745), reflectance should be
        // approaching 1 rather than jumping from ~0.04.
        let ri: f64 = 1.5;
        let critical = (1.0 - 1.0 / (ri * ri)).sqrt();
        assert!(fresnel_reflectance(critical + 1e-4, ri, ri) > 0.8);
        assert_eq!(fresnel_reflectance(critical - 1e-4, ri, ri), 1.0);
        // Entering at normal incidence is just r0.
        assert!((fresnel_reflectance(1.0, 1.0 / ri, ri) - 0.04).abs() < 1e-9);
    }

    #[test]
    fn test_internal_reflection_stays_inside() {
        // A ray inside a unit sphere grazing the top: total internal reflection. The hit point
        // has been biased outward along the normal, as trace does.
        let i = Intersection { face: 0, part: 0,
            dist: 1.,
            point: Vector3::new(0., 1.0001, 0.),
            normal: Vector3::new(0., 1., 0.),
            object: &(SceneObject {
                geometry: Box::new(Sphere::new(Vector3::new(0., 0., 0.), 1.)),
                medium: Box::new(Solid { m: Box::new(FlatColor { pigment: Color::white() }) }),
            }),
        };
        let r = Ray { ro: Vector3::new(-1., 0.8, 0.), rd: Vector3::new(1., 0.2, 0.).normalize() };
        let out = scatter_dielectric(1.5, Color::white(), &r, &i, 0.001).ray.unwrap();
        assert!(out.ro.norm() < 1., "reflected ray starts outside: {}", out.ro);
        assert!(out.rd.y < 0.);
    }
}
