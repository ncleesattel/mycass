//! Spherical refracting surfaces square to the tube axis.
//!
//! Each surface's vertex is on the axis at `z_mm`. In its own frame the
//! sphere is `c(x² + y² + z²) − 2z = 0`, so a flat surface has `c = 0`.

use crate::glass::Glass;
use crate::trace::{Ray, Vec3};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surface {
    pub z_mm: f64,
    /// 1 / radius. Positive when the centre of curvature lies at larger z.
    pub curvature: f64,
    pub clear_radius_mm: f64,
    /// The medium behind the surface, `None` for air.
    pub glass_after: Option<Glass>,
}

/// Surfaces in the order the light meets them. The last one exits into air.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LensGroup {
    pub surfaces: Vec<Surface>,
}

fn index_of(glass: Option<Glass>, wavelength_nm: f64) -> f64 {
    glass.map_or(1.0, |g| g.index(wavelength_nm))
}

impl Surface {
    /// Distance along the ray to the surface, on the cap through the vertex.
    fn intersect(&self, ray: &Ray) -> Option<f64> {
        let p = ray.origin - Vec3::new(0.0, 0.0, self.z_mm);
        let d = ray.dir;
        let c = self.curvature;
        let b = c * p.dot(d) - d.z;
        let q = c * p.dot(p) - 2.0 * p.z;
        let disc = b * b - c * q;
        if disc < 0.0 || d.z <= 0.0 {
            return None;
        }
        // The small root, stable for flat and strongly curved surfaces alike.
        let t = q / (-b + disc.sqrt());
        t.is_finite().then_some(t)
    }

    fn refract(&self, ray: &Ray, n1: f64, n2: f64) -> Option<Ray> {
        let t = self.intersect(ray)?;
        let hit = ray.origin + ray.dir * t;
        if hit.x * hit.x + hit.y * hit.y > self.clear_radius_mm * self.clear_radius_mm {
            return None;
        }
        let c = self.curvature;
        let mut normal =
            Vec3::new(c * hit.x, c * hit.y, c * (hit.z - self.z_mm) - 1.0).normalized();
        let mut cos_i = -normal.dot(ray.dir);
        if cos_i < 0.0 {
            normal = -normal;
            cos_i = -cos_i;
        }
        let mu = n1 / n2;
        let k = 1.0 - mu * mu * (1.0 - cos_i * cos_i);
        if k < 0.0 {
            return None;
        }
        let dir = (ray.dir * mu + normal * (mu * cos_i - k.sqrt())).normalized();
        Some(Ray {
            origin: hit,
            dir,
            path_mm: ray.path_mm + n1 * t,
        })
    }
}

impl LensGroup {
    /// Refract a ray in air through every surface, or drop it if it misses
    /// a clear aperture or is totally reflected.
    pub fn trace(&self, ray: Ray, wavelength_nm: f64) -> Option<Ray> {
        self.trace_path(ray, wavelength_nm)?
            .last()
            .copied()
            .or(Some(ray))
    }

    /// The ray as it leaves each surface, in order, for drawing the path.
    pub fn trace_path(&self, ray: Ray, wavelength_nm: f64) -> Option<Vec<Ray>> {
        let mut path = Vec::with_capacity(self.surfaces.len());
        let mut ray = ray;
        let mut n1 = 1.0;
        for surface in &self.surfaces {
            let n2 = index_of(surface.glass_after, wavelength_nm);
            ray = surface.refract(&ray, n1, n2)?;
            path.push(ray);
            n1 = n2;
        }
        Some(path)
    }

    /// Paraxial ray trace. Takes a height and slope at the first vertex
    /// plane and returns them at the last vertex plane.
    pub fn paraxial(&self, height: f64, slope: f64, wavelength_nm: f64) -> (f64, f64) {
        let (mut y, mut u) = (height, slope);
        let mut n1 = 1.0;
        for (k, surface) in self.surfaces.iter().enumerate() {
            if k > 0 {
                y += u * (surface.z_mm - self.surfaces[k - 1].z_mm);
            }
            let n2 = index_of(surface.glass_after, wavelength_nm);
            u = (n1 * u - y * surface.curvature * (n2 - n1)) / n2;
            n1 = n2;
        }
        (y, u)
    }

    /// Where a beam converging toward `object_z` focuses behind the group,
    /// and the group's lateral magnification of that focus.
    pub fn paraxial_image(&self, object_z: f64, wavelength_nm: f64) -> Option<(f64, f64)> {
        let first = self.surfaces.first()?.z_mm;
        let last = self.surfaces.last()?.z_mm;
        let slope = -1.0 / (object_z - first);
        let (y, u) = self.paraxial(1.0, slope, wavelength_nm);
        if u.abs() < 1e-15 {
            return None;
        }
        Some((last - y / u, slope / u))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ND: f64 = 587.5618;

    fn surface(z_mm: f64, curvature: f64, glass_after: Option<Glass>) -> Surface {
        Surface {
            z_mm,
            curvature,
            clear_radius_mm: 30.0,
            glass_after,
        }
    }

    /// A ray through (`height`, 0, `z0`) heading for the axis point `focus`.
    fn converging(height: f64, z0: f64, focus: f64) -> Ray {
        Ray {
            origin: Vec3::new(height, 0.0, z0),
            dir: Vec3::new(-height, 0.0, focus - z0).normalized(),
            path_mm: 0.0,
        }
    }

    fn crossing(ray: &Ray) -> f64 {
        ray.origin.z - ray.origin.x * ray.dir.z / ray.dir.x
    }

    #[test]
    fn flat_plate_shifts_focus_by_t_times_one_minus_inverse_n() {
        let t = 5.0;
        let plate = LensGroup {
            surfaces: vec![
                surface(250.0, 0.0, Some(Glass::NBk7)),
                surface(250.0 + t, 0.0, None),
            ],
        };
        let n = Glass::NBk7.index(ND);
        let expected = 300.0 + t * (1.0 - 1.0 / n);
        let out = plate.trace(converging(0.05, 200.0, 300.0), ND).unwrap();
        assert!(
            (crossing(&out) - expected).abs() < 1e-3,
            "{}",
            crossing(&out)
        );
        let (z, m) = plate.paraxial_image(300.0, ND).unwrap();
        assert!((z - expected).abs() < 1e-9 && (m - 1.0).abs() < 1e-12);
    }

    #[test]
    fn thick_lens_matches_its_paraxial_focus() {
        let (r1, r2, t) = (100.0, -100.0, 4.0);
        let lens = LensGroup {
            surfaces: vec![
                surface(0.0, 1.0 / r1, Some(Glass::NBk7)),
                surface(t, 1.0 / r2, None),
            ],
        };
        let n = Glass::NBk7.index(ND);
        let (c1, c2) = (1.0 / r1, 1.0 / r2);
        let power = (n - 1.0) * (c1 - c2 + (n - 1.0) * t * c1 * c2 / n);
        let back_focus = (1.0 - (n - 1.0) * t * c1 / n) / power;
        let (y, u) = lens.paraxial(1.0, 0.0, ND);
        assert!((t - y / u - (t + back_focus)).abs() < 1e-9);
        let ray = Ray {
            origin: Vec3::new(0.01, 0.0, -10.0),
            dir: Vec3::new(0.0, 0.0, 1.0),
            path_mm: 0.0,
        };
        let out = lens.trace(ray, ND).unwrap();
        assert!((crossing(&out) - (t + back_focus)).abs() < 1e-3);
    }

    #[test]
    fn optical_path_counts_the_glass_index() {
        let plate = LensGroup {
            surfaces: vec![
                surface(10.0, 0.0, Some(Glass::NSf6)),
                surface(15.0, 0.0, None),
            ],
        };
        let ray = Ray {
            origin: Vec3::new(0.0, 0.0, 0.0),
            dir: Vec3::new(0.0, 0.0, 1.0),
            path_mm: 0.0,
        };
        let out = plate.trace(ray, ND).unwrap();
        assert!((out.path_mm - (10.0 + 5.0 * Glass::NSf6.index(ND))).abs() < 1e-12);
        let path = plate.trace_path(ray, ND).unwrap();
        assert_eq!(path.len(), 2);
        assert_eq!(path[0].origin.z, 10.0);
        assert_eq!(path[1], out);
    }

    #[test]
    fn rays_outside_the_clear_aperture_or_totally_reflected_are_dropped() {
        let lens = LensGroup {
            surfaces: vec![
                surface(0.0, 0.0, Some(Glass::NSf6)),
                surface(5.0, 0.0, None),
            ],
        };
        let outside = Ray {
            origin: Vec3::new(31.0, 0.0, -1.0),
            dir: Vec3::new(0.0, 0.0, 1.0),
            path_mm: 0.0,
        };
        assert!(lens.trace(outside, ND).is_none());
        // Steeper than the critical angle when leaving N-SF6 into air.
        let n = Glass::NSf6.index(ND);
        let steep = Ray {
            origin: Vec3::new(0.0, 0.0, 1.0),
            dir: Vec3::new(0.9, 0.0, 0.3).normalized(),
            path_mm: 0.0,
        };
        assert!(lens.surfaces[1].refract(&steep, n, 1.0).is_none());
        assert!(lens.surfaces[1].refract(&steep, n, n).is_some());
    }
}
