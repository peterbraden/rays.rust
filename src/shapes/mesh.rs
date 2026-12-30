/// Meshes
///
/// For simplicity, we'll limit the scope to triangular meshes (rather than including arbitrary
/// polygonal meshes) and limit that scope to meshes that are manifold.
///
/// In order to use a mesh in a ray-tracing context, we will need to use an acceleration structure
/// to performantly intersect with the appropriate triangle. Because of this, at render time, the
/// mesh will need the repetition of vertices necessary to store the triangles in a bounding
/// volume hierarchy (see `crate::bvh`), which holds each triangle once.
///
/// Most other Mesh datastructures are optimisations to reduce the memory requirements by removing
/// repetition of positional data using indexes of vertices. This makes a lot of sense when you
/// care about a lot of serialisation (for example streaming to a GPU) but in our context of
/// in-memory tracing, doesn't provide a lot of advantages.
///
/// ## References:
/// 1. Fundamentals of Computer Graphics (4th Ed.) - Marschner, Steve


use std::path::Path;
use tobj;
use std::f64;
use crate::shapes::geometry::Geometry;
use crate::na::{Matrix3, Matrix4, Vector3};
use crate::ray::Ray;
use crate::intersection::RawIntersection;
use crate::shapes::bbox::BBox;
use crate::shapes::triangle::{Triangle, IntersectionPoint, intersects_dist, intersects_t, interpolate_normal, triangle_bounds};
use std::vec::Vec;
use std::sync::Arc;
use crate::bvh::Bvh;
use crate::na::geometry::Affine3;

/// Whether p is inside a closed mesh: a ray from it crosses the surface an odd number of times.
/// The direction avoids the axes and diagonals, along which a ray is likeliest to run exactly
/// through an edge or vertex.
fn inside_closed(mesh: &dyn Geometry, p: &Vector3<f64>) -> bool {
    if !mesh.bounds().contains_point(p) {
        return false;
    }
    let rd = Vector3::new(0.5381, 0.6229, 0.5677);
    mesh.crossings(&Ray { ro: *p, rd }).len() % 2 == 1
}

/// A mesh as stored in a file: vertex positions, optionally a normal per vertex, and triangles
/// indexing them.
#[derive(Debug)]
pub struct IndexedMesh {
    pub positions: Vec<Vector3<f64>>,
    pub normals: Vec<Vector3<f64>>,
    pub triangles: Vec<[usize; 3]>,
    /// Texture coordinates per vertex, or empty.
    pub texcoords: Vec<crate::na::Vector2<f64>>,
    /// Pattern coordinates per vertex, or empty: where each is in the space solid textures are
    /// read in (`Geometry::pattern_frame`), in metres, so that pieces of one mesh can each have
    /// their own (the grain of a timber frame running along every beam).
    pub pattern: Vec<[f32; 3]>,
}

/// Load the models in an OBJ file as triangles, with positions and normals sharing one index.
/// Lines and points are dropped. A missing or broken material library is ignored, as the
/// materials are unused.
fn load_obj(pth: &str) -> Vec<IndexedMesh> {
    let options = tobj::LoadOptions {
        single_index: true,
        triangulate: true,
        ignore_points: true,
        ignore_lines: true,
    };
    // Through `assets`, so a browser can provide the file; material libraries aren't read.
    let bytes = crate::assets::read(pth).unwrap_or_else(|e| panic!("Failed to load mesh {}: {}", pth, e));
    let (models, _materials) = tobj::load_obj_buf(&mut std::io::BufReader::new(bytes.as_slice()), &options,
        |_| Err(tobj::LoadError::OpenFileFailed))
        .unwrap_or_else(|e| panic!("Failed to load mesh {}: {}", pth, e));
    models.iter().map(|m| {
        let positions = to_vectors(&m.mesh.positions);
        let mut normals = to_vectors(&m.mesh.normals);
        if normals.len() != positions.len() {
            if !normals.is_empty() {
                println!("!! [ Warning in OBJ parse ] {} lacks a normal for every vertex - computing them", m.name);
            }
            normals.clear();
        }
        let triangles = m.mesh.indices.chunks(3).map(|i| [i[0] as usize, i[1] as usize, i[2] as usize]).collect();
        let mut texcoords: Vec<crate::na::Vector2<f64>> = m.mesh.texcoords.chunks(2).map(|t| crate::na::Vector2::new(t[0] as f64, t[1] as f64)).collect();
        if texcoords.len() != positions.len() {
            texcoords.clear();
        }
        IndexedMesh { positions, normals, triangles, texcoords, pattern: vec![] }
    }).collect()
}

/// Load a mesh file: OBJ (`.obj`), PLY (`.ply`, see `crate::shapes::ply`) or Tungsten's `.wo3`
/// (see `crate::shapes::wo3`).
pub fn load(pth: &str) -> Vec<IndexedMesh> {
    let lower = pth.to_lowercase();
    if lower.ends_with(".ply") {
        vec![crate::shapes::ply::read(pth).unwrap_or_else(|e| panic!("Failed to load mesh {}", e))]
    } else if lower.ends_with(".wo3") {
        vec![crate::shapes::wo3::read(pth).unwrap_or_else(|e| panic!("Failed to load mesh {}", e))]
    } else {
        load_obj(pth)
    }
}

fn to_vectors(v: &[f32]) -> Vec<Vector3<f64>> {
    v.chunks(3).map(|i| Vector3::new(i[0] as f64, i[1] as f64, i[2] as f64)).collect()
}

/// Vertex positions, triangles as three indices into them, and texture and pattern coordinates
/// per vertex (or none).
type MeshPart = (Vec<Vector3<f64>>, Vec<[usize; 3]>, Vec<crate::na::Vector2<f64>>, Vec<[f32; 3]>);

/// Triangles as indices into a shared buffer of vertex positions. A vertex of a closed mesh is
/// shared by about six triangles, so storing each position once and each triangle as three
/// 32-bit indices takes 12 bytes per triangle plus 24 per vertex, against 72 bytes per triangle
/// (or 144 with vertex normals) for triangles holding their own vertices.
///
/// Intersection and shading are split: the BVH search finds the nearest hit using positions
/// alone, and only the triangle finally hit has its normal computed.
struct IndexedTriangles {
    bvh: Bvh,
    positions: Vec<Vector3<f64>>,
    /// In the BVH's leaf order.
    triangles: Vec<[u32; 3]>,
    /// Indexed as `positions`, or empty.
    texcoords: Vec<crate::na::Vector2<f64>>,
    /// Pattern coordinates (`IndexedMesh::pattern`), indexed as `positions`, or empty.
    pattern: Vec<[f32; 3]>,
}

impl IndexedTriangles {
    fn new(positions: Vec<Vector3<f64>>, triangles: Vec<[u32; 3]>, texcoords: Vec<crate::na::Vector2<f64>>, pattern: Vec<[f32; 3]>) -> IndexedTriangles {
        let (bvh, triangles) = Bvh::build(triangles, |&[a, b, c]| {
            triangle_bounds(positions[a as usize], positions[b as usize], positions[c as usize])
        });
        IndexedTriangles { bvh, positions, triangles, texcoords, pattern }
    }

    /// The map to pattern coordinates over triangle `i`: affine, its corners to theirs and its
    /// unit normal to theirs. None without them, or where either triangle is degenerate.
    fn pattern_frame(&self, i: usize) -> Option<Affine3<f64>> {
        if self.pattern.is_empty() {
            return None;
        }
        let corners = |[a, b, c]: [Vector3<f64>; 3]| {
            let (u, v) = (b - a, c - a);
            Some(Matrix3::from_columns(&[u, v, u.cross(&v).try_normalize(1e-300)?]))
        };
        let v = self.vertices(i);
        let q = self.triangles[i].map(|k| Vector3::from(self.pattern[k as usize].map(f64::from)));
        let linear = corners(q)? * corners(v)?.try_inverse()?;
        let mut m = Matrix4::identity();
        m.fixed_view_mut::<3, 3>(0, 0).copy_from(&linear);
        m.fixed_view_mut::<3, 1>(0, 3).copy_from(&(q[0] - linear * v[0]));
        m.iter().all(|x| x.is_finite()).then(|| Affine3::from_matrix_unchecked(m))
    }

    /// Texture coordinates at `p` on triangle `i` (`triangle::triangle_uv`).
    fn uv(&self, i: usize, p: &Vector3<f64>) -> crate::na::Vector2<f64> {
        let t = (!self.texcoords.is_empty()).then(|| self.triangles[i].map(|v| self.texcoords[v as usize]));
        crate::shapes::triangle::triangle_uv(self.vertices(i), t, p)
    }

    /// Concatenate meshes, each positions and triangles indexing them, into one vertex buffer,
    /// offsetting their indices.
    fn from_meshes(meshes: Vec<MeshPart>) -> IndexedTriangles {
        // Texture coordinates for all or none: parts without them get zeros, if others have them.
        let any_uv = meshes.iter().any(|(_, _, uv, _)| !uv.is_empty());
        // Pattern coordinates likewise, parts without them read at their positions.
        let any_pattern = meshes.iter().any(|(_, _, _, q)| !q.is_empty());
        let mut positions = Vec::new();
        let mut triangles = Vec::new();
        let mut texcoords = Vec::new();
        let mut pattern = Vec::new();
        for (p, t, uv, q) in meshes {
            let offset = positions.len();
            if any_pattern {
                pattern.extend(if q.len() == p.len() { q } else { p.iter().map(|v| [v.x as f32, v.y as f32, v.z as f32]).collect() });
            }
            if any_uv {
                texcoords.extend(if uv.len() == p.len() { uv } else { vec![crate::na::Vector2::zeros(); p.len()] });
            }
            positions.extend(p);
            triangles.extend(t.iter().map(|tri| tri.map(|i| u32::try_from(i + offset).expect("mesh has over 2^32 vertices"))));
        }
        IndexedTriangles::new(positions, triangles, texcoords, pattern)
    }

    fn vertices(&self, i: usize) -> [Vector3<f64>; 3] {
        self.triangles[i].map(|v| self.positions[v as usize])
    }

    /// The nearest hit in `[min, max)`: the triangle and where it is hit. A triangle is hit at
    /// most once, so its one hit is the nearest beyond any `min`.
    ///
    /// A leaf's triangles are tested for where along the ray they are hit alone; only the
    /// nearest has its point worked out (as `intersects_dist` would, to the bit).
    fn nearest(&self, r: &Ray, min: f64, max: f64) -> Option<(usize, IntersectionPoint)> {
        let len = r.rd.norm();
        let mut t_best = 0.;
        self.bvh.nearest_in_leaves(r, min, max, |items, best| {
            let mut found = None;
            let mut best = best;
            for i in items {
                let [v0, v1, v2] = self.vertices(i);
                if let Some(t) = intersects_t(v0, v1, v2, r) {
                    let dist = t * len;
                    if dist >= min && dist < best {
                        best = dist;
                        t_best = t;
                        found = Some(i);
                    }
                }
            }
            found.map(|i| (i, RawIntersection { part: 0, face: 0, dist: best, point: Vector3::zeros(), normal: Vector3::zeros() }))
        }).map(|(i, x)| (i, IntersectionPoint { dist: x.dist, point: r.ro + (r.rd * t_best) }))
    }

    fn occludes(&self, r: &Ray, min: f64, max: f64) -> bool {
        let len = r.rd.norm();
        self.bvh.any_hit(r, min, max, |i| {
            let [v0, v1, v2] = self.vertices(i);
            intersects_t(v0, v1, v2, r).is_some_and(|t| { let dist = t * len; dist >= min && dist < max })
        })
    }

    /// The geometric normal of triangle `i`, from its winding.
    fn face_normal(&self, i: usize) -> Vector3<f64> {
        let [v0, v1, v2] = self.vertices(i);
        (v1 - v0).cross(&(v2 - v0)).normalize()
    }
}

pub struct Mesh {
    triangles: IndexedTriangles,
    /// For sampling points on the surface: the running total of area up to and including each
    /// triangle.
    areas: Vec<f64>,
}

// A simple triangle collection mesh.
impl Mesh {
    /// Load an OBJ or PLY file, scaling it by `scale`.
    pub fn from_file(pth: String, scale: Vector3<f64>) -> Mesh {
        Mesh::from_triangles(IndexedTriangles::from_meshes(load(&pth).into_iter().map(|m| {
            (m.positions.iter().map(|p| p.component_mul(&scale)).collect(), m.triangles, m.texcoords, m.pattern)
        }).collect()))
    }

    /// A mesh of `triangles`, each three indices into `positions`.
    pub fn new(positions: Vec<Vector3<f64>>, triangles: Vec<[usize; 3]>) -> Mesh {
        Mesh::from_triangles(IndexedTriangles::from_meshes(vec![(positions, triangles, vec![], vec![])]))
    }

    fn from_triangles(triangles: IndexedTriangles) -> Mesh {
        let mut total = 0.;
        let areas = (0 .. triangles.triangles.len()).map(|i| {
            let [v0, v1, v2] = triangles.vertices(i);
            total += Triangle::new(v0, v1, v2).surface_area();
            total
        }).collect();
        Mesh { triangles, areas }
    }

    /// Triangle `i`, in the mesh's internal order.
    pub fn triangle(&self, i: usize) -> Triangle {
        let [v0, v1, v2] = self.triangles.vertices(i);
        Triangle::new(v0, v1, v2)
    }
}

impl Geometry for Mesh {
    fn flatten(&self) -> Option<Vec<crate::wavefront::flat::Prim>> {
        let p = &self.triangles.positions;
        Some(self.triangles.triangles.iter().map(|t| crate::wavefront::flat::Prim::Triangle {
            v: [p[t[0] as usize], p[t[1] as usize], p[t[2] as usize]], n: None,
        }).collect())
    }

    fn faces_are_primitives(&self) -> bool {
        true
    }

    fn pattern_frame(&self, _p: &Vector3<f64>, face: u32) -> Option<Affine3<f64>> {
        ((face as usize) < self.triangles.triangles.len()).then(|| self.triangles.pattern_frame(face as usize))?
    }

    fn uv(&self, p: &Vector3<f64>, face: u32) -> Option<crate::na::Vector2<f64>> {
        ((face as usize) < self.triangles.triangles.len()).then(|| self.triangles.uv(face as usize, p))
    }

    fn intersects(&self, r: &Ray) -> Option<RawIntersection> {
        self.intersects_range(r, 0., f64::INFINITY)
    }

    fn intersects_beyond(&self, r: &Ray, min: f64) -> Option<RawIntersection> {
        self.intersects_range(r, min, f64::INFINITY)
    }

    fn intersects_range(&self, r: &Ray, min: f64, max: f64) -> Option<RawIntersection> {
        self.triangles.nearest(r, min, max).map(|(i, x)| RawIntersection { part: 0,
            face: i as u32, dist: x.dist, point: x.point, normal: self.triangles.face_normal(i),
        })
    }

    fn occludes(&self, r: &Ray, min: f64, max: f64) -> bool {
        self.triangles.occludes(r, min, max)
    }

    fn transformed_bounds(&self, t: &Affine3<f64>) -> BBox {
        self.triangles.bvh.transformed_bounds(t)
    }

    fn surface_area(&self) -> f64 {
        self.areas.last().copied().unwrap_or(0.)
    }

    /// Choose a triangle with probability proportional to its area, by binary search on the
    /// running totals, then a uniform point on it (Osada et al. 2002, section 4.2; see
    /// `sample_triangle`).
    fn sample_surface(&self, u: [f64; 3]) -> Option<(Vector3<f64>, Vector3<f64>)> {
        let target = u[0] * self.surface_area();
        let i = self.areas.partition_point(|total| *total <= target).min(self.areas.len().checked_sub(1)?);
        self.triangle(i).sample_surface([u[1], u[2], 0.])
    }

    fn bounds(&self) -> BBox {
        self.triangles.bvh.bounds()
    }

    fn primitives(&self) -> u64 {
        self.triangles.triangles.len() as u64
    }

    /// Meaningful only for a closed mesh.
    fn inside(&self, p: &Vector3<f64>) -> bool {
        inside_closed(self, p)
    }
}


/// Normals for each vertex of a mesh that doesn't provide them, as the area-weighted average of
/// the normals of the triangles sharing the vertex.
///
/// Averaging facet normals at the vertices, then interpolating across each face, is Henri
/// Gouraud's, from "Continuous Shading of Curved Surfaces", IEEE Transactions on Computers
/// C-20(6), 623-629, 1971, doi:10.1109/T-C.1971.223313; Phong interpolates the normals rather
/// than the shading, as `SmoothTriangle` does. Weighting by area is the usual choice and the
/// cheapest: the cross product E1 x E2 of a triangle's edges is its normal scaled by twice its
/// area, so summing unnormalised cross products weights each face by its area for free. Small
/// slivers then barely tilt the result, which matters for scanned meshes with uneven
/// triangulation. Other weights are compared by Grit Thürrner and Charles A. Wüthrich, "Computing
/// Vertex Normals from Polygonal Facets", Journal of Graphics Tools 3(1), 43-46, 1998 (by the
/// angle each face makes at the vertex), and Nelson Max, "Weights for Computing Vertex Normals
/// from Facet Normals", Journal of Graphics Tools 4(2), 1-6, 1999,
/// doi:10.1080/10867651.1999.10487501, whose weights give exact normals for a polyhedron
/// inscribed in a sphere.
///
/// A vertex whose faces cancel out (or belong only to degenerate triangles) gets a zero vector;
/// callers fall back to the face normal there.
pub fn vertex_normals(positions: &[Vector3<f64>], triangles: &[[usize; 3]]) -> Vec<Vector3<f64>> {
    let mut sums = vec![Vector3::zeros(); positions.len()];
    for &[a, b, c] in triangles {
        let n = (positions[b] - positions[a]).cross(&(positions[c] - positions[a]));
        sums[a] += n;
        sums[b] += n;
        sums[c] += n;
    }
    sums.into_iter().map(|n| n.try_normalize(1e-300).unwrap_or_else(Vector3::zeros)).collect()
}

pub struct SmoothMesh {
    triangles: IndexedTriangles,
    /// A normal per vertex, indexed as the positions. Zero where none can be computed, in which
    /// case the face normal stands in.
    normals: Vec<Vector3<f64>>,
}

impl SmoothMesh {
    /// Load an OBJ or PLY file, scaling it by `scale`. Meshes without a normal for every vertex
    /// get them from `vertex_normals`.
    pub fn from_file(pth: String, scale: Vector3<f64>) -> SmoothMesh {
        let mut normals = Vec::new();
        let meshes = load(&pth).into_iter().map(|m| {
            let positions: Vec<Vector3<f64>> = m.positions.iter().map(|p| p.component_mul(&scale)).collect();
            normals.extend(if m.normals.is_empty() {
                // Computed from the scaled positions, so they need no further transform.
                vertex_normals(&positions, &m.triangles)
            } else {
                // Normals transform by the inverse of the scale.
                m.normals.iter().map(|n| n.component_div(&scale).normalize()).collect()
            });
            (positions, m.triangles, m.texcoords, m.pattern)
        }).collect();
        let triangles = IndexedTriangles::from_meshes(meshes);
        println!("# of triangles: {}", triangles.triangles.len());
        SmoothMesh { triangles, normals }
    }

    /// A mesh from triangles indexing vertices, eg. generated ones. Meshes with an empty
    /// `normals` get them from `vertex_normals`.
    pub fn from_indexed(meshes: &[IndexedMesh]) -> SmoothMesh {
        let mut normals = Vec::new();
        let parts = meshes.iter().map(|m| {
            normals.extend(if m.normals.is_empty() {
                vertex_normals(&m.positions, &m.triangles)
            } else {
                m.normals.clone()
            });
            (m.positions.clone(), m.triangles.clone(), m.texcoords.clone(), m.pattern.clone())
        }).collect();
        SmoothMesh { triangles: IndexedTriangles::from_meshes(parts), normals }
    }

    fn normal_at(&self, i: usize, point: Vector3<f64>) -> Vector3<f64> {
        let face = self.triangles.face_normal(i);
        let n = self.triangles.triangles[i].map(|v| {
            let n = self.normals[v as usize];
            if n == Vector3::zeros() { face } else { n }
        });
        interpolate_normal(self.triangles.vertices(i), n, point)
    }
}

impl Geometry for SmoothMesh {
    fn flatten(&self) -> Option<Vec<crate::wavefront::flat::Prim>> {
        let p = &self.triangles.positions;
        Some(self.triangles.triangles.iter().enumerate().map(|(i, t)| {
            // A vertex without a normal: the face's stands in, as in `normal_at`.
            let face = self.triangles.face_normal(i);
            let n = t.map(|v| { let n = self.normals[v as usize]; if n == Vector3::zeros() { face } else { n } });
            crate::wavefront::flat::Prim::Triangle { v: [p[t[0] as usize], p[t[1] as usize], p[t[2] as usize]], n: Some(n) }
        }).collect())
    }

    fn faces_are_primitives(&self) -> bool {
        true
    }

    fn pattern_frame(&self, _p: &Vector3<f64>, face: u32) -> Option<Affine3<f64>> {
        ((face as usize) < self.triangles.triangles.len()).then(|| self.triangles.pattern_frame(face as usize))?
    }

    fn uv(&self, p: &Vector3<f64>, face: u32) -> Option<crate::na::Vector2<f64>> {
        ((face as usize) < self.triangles.triangles.len()).then(|| self.triangles.uv(face as usize, p))
    }

    fn intersects(&self, r: &Ray) -> Option<RawIntersection> {
        self.intersects_range(r, 0., f64::INFINITY)
    }

    fn intersects_beyond(&self, r: &Ray, min: f64) -> Option<RawIntersection> {
        self.intersects_range(r, min, f64::INFINITY)
    }

    fn intersects_range(&self, r: &Ray, min: f64, max: f64) -> Option<RawIntersection> {
        self.triangles.nearest(r, min, max).map(|(i, x)| RawIntersection { part: 0,
            face: i as u32, dist: x.dist, point: x.point, normal: self.normal_at(i, x.point),
        })
    }

    fn occludes(&self, r: &Ray, min: f64, max: f64) -> bool {
        self.triangles.occludes(r, min, max)
    }

    fn transformed_bounds(&self, t: &Affine3<f64>) -> BBox {
        self.triangles.bvh.transformed_bounds(t)
    }

    fn bounds(&self) -> BBox {
        self.triangles.bvh.bounds()
    }

    fn primitives(&self) -> u64 {
        self.triangles.triangles.len() as u64
    }

    /// Meaningful only for a closed mesh.
    fn inside(&self, p: &Vector3<f64>) -> bool {
        inside_closed(self, p)
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write_obj(name: &str, contents: &str) -> String {
        let dir = std::env::temp_dir().join(format!("rays-mesh-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        fs::write(&p, contents).unwrap();
        p.to_str().unwrap().to_string()
    }

    const QUAD: &str = "v 0 0 0\nv 1 0 0\nv 0 1 0\nv 1 1 0\n";
    const ONE: Vector3<f64> = Vector3::new(1., 1., 1.);

    #[test]
    fn test_inside_closed_mesh() {
        // A tetrahedron.
        let p = write_obj("tet.obj", "v 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 0 1\nf 1 3 2\nf 1 2 4\nf 1 4 3\nf 2 3 4\n");
        let m = Mesh::from_file(p, ONE);
        assert!(m.inside(&Vector3::new(0.1, 0.1, 0.1)));
        assert!(!m.inside(&Vector3::new(0.5, 0.5, 0.5)));
        assert!(!m.inside(&Vector3::new(-0.1, 0.1, 0.1)));
        let c = m.crossings(&Ray { ro: Vector3::new(0.1, 0.1, -1.), rd: Vector3::new(0., 0., 1.) });
        assert_eq!(c.len(), 2);
        assert!((c[0].dist - 1.).abs() < 1e-9 && (c[1].dist - 1.8).abs() < 1e-9);
    }

    #[test]
    fn test_line_elements_are_ignored() {
        let p = write_obj("lines.obj", &format!("{}f 1 2 3\nl 1 4\nf 2 4 3\n", QUAD));
        assert_eq!(Mesh::from_file(p, ONE).primitives(), 2);
    }

    #[test]
    fn test_missing_material_library_is_ignored() {
        let p = write_obj("nomtl.obj", &format!("mtllib missing.mtl\n{}f 1 2 3\n", QUAD));
        assert_eq!(Mesh::from_file(p, ONE).primitives(), 1);
    }

    #[test]
    fn test_ply_files_load_by_extension() {
        let p = write_obj("quad.PLY", "ply\nformat ascii 1.0\nelement vertex 4\nproperty float x\n\
            property float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\n\
            end_header\n0 0 0\n1 0 0\n1 1 0\n0 1 0\n4 0 1 2 3\n");
        assert_eq!(Mesh::from_file(p.clone(), ONE).primitives(), 2);
        assert_eq!(SmoothMesh::from_file(p, ONE).primitives(), 2);
    }

    #[test]
    fn test_pattern_coordinates_make_each_pieces_frame() {
        // A beam along x and a post along y, the grain of both along the pattern's y.
        let p = write_obj("frame.ply", "ply\nformat ascii 1.0\nelement vertex 6\nproperty float x\n\
            property float y\nproperty float z\nproperty float px\nproperty float py\nproperty float pz\n\
            element face 2\nproperty list uchar int vertex_indices\nend_header\n\
            0 0 0 7 20 1\n2 0 0 7 22 1\n0 1 0 6 20 1\n5 0 0 3 40 2\n6 0 0 4 40 2\n5 2 0 3 42 2\n3 0 1 2\n3 3 4 5\n");
        for g in [Box::new(Mesh::from_file(p.clone(), ONE)) as Box<dyn Geometry>, Box::new(SmoothMesh::from_file(p, ONE))] {
            for (at, want, along) in [([1., 0.25, 0.], [6.75, 21., 1.], [1., 0., 0.]), ([5.25, 0.5, 0.], [3.25, 40.5, 2.], [0., 1., 0.])] {
                let at = Vector3::from(at);
                let hit = g.intersects(&Ray { ro: at - Vector3::z(), rd: Vector3::z() }).unwrap();
                let f = g.pattern_frame(&at, hit.face).unwrap();
                assert!((f.transform_point(&crate::na::Point3::from(at)).coords - Vector3::from(want)).norm() < 1e-9);
                assert!((f.transform_vector(&Vector3::from(along)) - Vector3::y()).norm() < 1e-9);
                assert!((f.transform_vector(&Vector3::z()).norm() - 1.).abs() < 1e-9);
            }
        }
        // A copy turned and moved takes its frames with it, exactly.
        let quad = write_obj("one.ply", "ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\n\
            property float y\nproperty float z\nproperty float px\nproperty float py\nproperty float pz\n\
            element face 1\nproperty list uchar int vertex_indices\nend_header\n\
            0 0 0 7 20 1\n2 0 0 7 22 1\n0 1 0 6 20 1\n3 0 1 2\n");
        let m = crate::na::Translation3::new(3., 4., 5.) * crate::na::Rotation3::from_axis_angle(&Vector3::y_axis(), 0.7);
        let m: Affine3<f64> = crate::na::convert(m);
        let t = crate::shapes::transform::Transform::new(Box::new(Mesh::from_file(quad, ONE)) as Box<dyn Geometry + Sync + Send>, m);
        let at = m.transform_point(&crate::na::Point3::new(1., 0.25, 0.)).coords;
        let q = t.pattern_frame(&at, 0).unwrap().transform_point(&crate::na::Point3::from(at)).coords;
        assert!((q - Vector3::new(6.75, 21., 1.)).norm() < 1e-9, "{}", q);
    }

    #[test]
    fn test_vertex_normals_are_area_weighted() {
        // An octahedron: by symmetry each vertex normal points away from the centre.
        let p: Vec<Vector3<f64>> = [[1., 0., 0.], [-1., 0., 0.], [0., 1., 0.], [0., -1., 0.], [0., 0., 1.], [0., 0., -1.]]
            .iter().map(|v| Vector3::new(v[0], v[1], v[2])).collect();
        let faces = [[0, 2, 4], [2, 1, 4], [1, 3, 4], [3, 0, 4], [2, 0, 5], [1, 2, 5], [3, 1, 5], [0, 3, 5]];
        for (n, v) in vertex_normals(&p, &faces).iter().zip(&p) {
            assert!((n - v).norm() < 1e-12, "{} at {}", n, v);
        }

        // A large triangle facing +z and a small one facing +x share vertex 0: the large one
        // dominates, in proportion to area (4 against 0.5).
        let p = vec![Vector3::zeros(), Vector3::new(2., 0., 0.), Vector3::new(0., 4., 0.), Vector3::new(0., 1., 0.), Vector3::new(0., 0., 1.)];
        let n = vertex_normals(&p, &[[0, 1, 2], [0, 3, 4]]);
        assert!((n[0] - Vector3::new(0.5, 0., 4.).normalize()).norm() < 1e-12, "{}", n[0]);
        // A vertex of only the large triangle takes its normal exactly.
        assert_eq!(n[1], Vector3::new(0., 0., 1.));
        // A vertex used by no triangle gets zero, for the face-normal fallback.
        assert_eq!(vertex_normals(&p, &[])[0], Vector3::zeros());
    }

    #[test]
    fn test_smooth_mesh_without_normals_is_smooth() {
        // Two faces folded 90 degrees along the x axis; a hit beside the shared edge gets a
        // normal between the two face normals, not either face's own.
        let p = write_obj("fold.obj", "v 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 0 1\nf 1 2 3\nf 1 4 2\n");
        let m = SmoothMesh::from_file(p, ONE);
        let r = Ray { ro: Vector3::new(0.3, 0.01, 5.), rd: Vector3::new(0., 0., -1.) };
        let n = m.intersects(&r).expect("hit").normal;
        assert!(n.y > 0.1 && n.z > 0.1, "{}", n);
    }

    #[test]
    fn test_smooth_mesh_with_partial_normals() {
        let p = write_obj("partial.obj", &format!("{}vn 0 0 1\nf 1//1 2//1 3//1\nf 2 4 3\n", QUAD));
        assert_eq!(SmoothMesh::from_file(p, ONE).primitives(), 2);
    }

    #[test]
    fn test_smooth_normals_follow_scale() {
        // A plane tilted 45 degrees about z, stretched 3x in y: its true normal is
        // (1, 1/3, 0) normalised.
        let p = write_obj("tilted.obj", "v 0 0 -1\nv 0 0 1\nv -1 1 0\nvn 1 1 0\nf 1//1 2//1 3//1\n");
        let m = SmoothMesh::from_file(p, Vector3::new(1., 3., 1.));
        let r = Ray { ro: Vector3::new(5., 1., 0.), rd: Vector3::new(-1., 0., 0.) };
        let n = m.intersects(&r).expect("hit").normal;
        assert!((n - Vector3::new(1., 1. / 3., 0.).normalize()).norm() < 1e-6, "{}", n);
    }

    #[test]
    fn test_rough_surface_matches_brute_force() {
        // A rough surface of small triangles, as the ocean is, with rays from above it and
        // grazing along it, limited by min and max: the mesh must find exactly the nearest
        // triangle hit in range.
        use rand::{RngExt, SeedableRng};
        use rand::rngs::StdRng;
        let mut rng = StdRng::seed_from_u64(6);
        let mut u = |a: f64, b: f64| rng.random_range(a..b);
        let n = 24;
        let mut positions = vec![];
        for z in 0 ..= n {
            for x in 0 ..= n {
                positions.push(Vector3::new(x as f64, u(-0.2, 0.2), z as f64));
            }
        }
        let at = |x: usize, z: usize| z * (n + 1) + x;
        let triangles: Vec<[usize; 3]> = (0 .. n).flat_map(|x| (0 .. n).map(move |z| (x, z)))
            .flat_map(|(x, z)| [[at(x, z), at(x + 1, z), at(x, z + 1)], [at(x + 1, z), at(x + 1, z + 1), at(x, z + 1)]])
            .collect();
        let mesh = Mesh::new(positions.clone(), triangles.clone());
        let mut hits = 0;
        for i in 0 .. 20000 {
            let ro = Vector3::new(u(-5., 29.), u(-0.3, 4.), u(-5., 29.));
            let rd = Vector3::new(u(-1., 1.), if i % 2 == 0 { u(-1., 0.2) } else { u(-0.02, 0.02) }, u(-1., 1.)) * u(0.5, 2.);
            let r = Ray { ro, rd };
            let (min, max) = match i % 3 { 0 => (0., f64::INFINITY), 1 => (0., u(1., 30.)), _ => (u(0., 5.), f64::INFINITY) };
            let expected = triangles.iter()
                .filter_map(|t| intersects_dist(positions[t[0]], positions[t[1]], positions[t[2]], &r))
                .map(|x| x.dist).filter(|d| *d >= min && *d < max)
                .min_by(f64::total_cmp);
            assert_eq!(mesh.intersects_range(&r, min, max).map(|x| x.dist), expected, "{} {} {}", r, min, max);
            assert_eq!(mesh.occludes(&r, min, max), expected.is_some(), "{} {} {}", r, min, max);
            if expected.is_some() { hits += 1 }
        }
        assert!(hits > 2000, "{}", hits);
    }

    /// A unit sphere as `n` x `2n` latitude-longitude quads.
    fn tessellated_sphere(n: usize) -> (Vec<Vector3<f64>>, Mesh) {
        let p = |i: usize, j: usize| {
            let (th, ph) = (std::f64::consts::PI * i as f64 / n as f64, std::f64::consts::PI * j as f64 / n as f64);
            Vector3::new(th.sin() * ph.cos(), th.cos(), th.sin() * ph.sin())
        };
        let verts: Vec<Vector3<f64>> = (0 ..= n).flat_map(|i| (0 .. 2 * n).map(move |j| p(i, j))).collect();
        let at = |i: usize, j: usize| i * 2 * n + j % (2 * n);
        let mut tris = vec![];
        for i in 0 .. n {
            for j in 0 .. 2 * n {
                tris.push([at(i, j), at(i + 1, j), at(i, j + 1)]);
                tris.push([at(i, j + 1), at(i + 1, j), at(i + 1, j + 1)]);
            }
        }
        (verts.clone(), Mesh::new(verts, tris))
    }

    #[test]
    fn test_transformed_bounds_are_tight_and_conservative() {
        use crate::na::geometry::Rotation3;
        let (verts, mesh) = tessellated_sphere(24);
        let t = Affine3::from_matrix_unchecked(Rotation3::from_euler_angles(0.6, 0.7, 0.8).to_homogeneous());
        let tight = mesh.transformed_bounds(&t);
        let corners = mesh.bounds().transform(&na::convert(t));
        // A rotated unit sphere still fits in [-1, 1]^3; the rotated box of corners doesn't.
        assert!(tight.size().max() < 2.5, "{}", tight);
        assert!(corners.size().max() > 2.8, "{}", corners);
        for v in verts {
            assert!(tight.contains_point(&t.transform_point(&v.into()).coords), "{} outside {}", v, tight);
        }
    }

    #[test]
    fn test_ranges_agree_with_brute_force() {
        use rand::{RngExt, SeedableRng};
        let (_, mesh) = tessellated_sphere(12);
        let mut rng = rand::rngs::StdRng::seed_from_u64(5);
        for _ in 0 .. 1000 {
            let r = Ray {
                ro: Vector3::new(rng.random_range(-3.0..3.), rng.random_range(-3.0..3.), rng.random_range(-3.0..3.)),
                rd: Vector3::new(rng.random_range(-1.0..1.), rng.random_range(-1.0..1.), rng.random_range(-1.0..1.)),
            };
            let (min, max) = (rng.random_range(0.0..2.), rng.random_range(2.0..6.));
            let expected = (0 .. mesh.primitives() as usize).filter_map(|i| mesh.triangle(i).intersects(&r))
                .map(|x| x.dist).filter(|&d| d >= min && d < max)
                .min_by(|a, b| a.total_cmp(b));
            assert_eq!(mesh.intersects_range(&r, min, max).map(|x| x.dist), expected);
            assert_eq!(mesh.occludes(&r, min, max), expected.is_some());
        }
    }

    #[test]
    fn test_vertices_are_shared() {
        let (verts, mesh) = tessellated_sphere(12);
        assert_eq!(mesh.triangles.positions.len(), verts.len());
        assert_eq!(mesh.primitives(), 2 * 12 * 24);
        // Normals are the faces', as with separate triangles.
        let r = Ray { ro: Vector3::new(0.01, 0.02, -5.), rd: Vector3::new(0., 0., 1.) };
        let x = mesh.intersects(&r).unwrap();
        assert!(x.normal.z.abs() > 0.95 && (x.normal.norm() - 1.).abs() < 1e-12, "{}", x.normal);
    }
}
