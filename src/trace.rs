//! Real rays through a two-mirror Cassegrain whose secondary can be misaligned.
//!
//! Coordinates match the layout sketch: z is the optical axis, light from the
//! sky travels in +z, the primary vertex is at z = 0, the secondary vertex at
//! z = −d and the nominal focus at z = +b. Lengths are millimetres.
//!
//! Each mirror in its own frame is `x² + y² − 2Rz + (1+K)z² = 0`. Both radii
//! are negative, the same sign as the OSLO export.

use std::ops::{Add, Mul, Neg, Sub};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// A flag the interface sets when a newer simulation should replace this one.
#[derive(Clone, Debug, Default)]
pub struct Stop(Option<Arc<AtomicBool>>);

impl Stop {
    pub fn none() -> Self {
        Self(None)
    }

    /// The flag is shared. Setting it asks the running trace to return early.
    pub fn flag() -> (Self, Arc<AtomicBool>) {
        let flag = Arc::new(AtomicBool::new(false));
        (Self(Some(Arc::clone(&flag))), flag)
    }

    pub fn is_stopped(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    /// Ask the trace that holds a clone of this flag to return early.
    pub fn cancel(&self) {
        if let Some(flag) = &self.0 {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

use crate::figure::PrimaryFigure;
use crate::flattener::Flattener;
use crate::lens::LensGroup;
use crate::optics::Design;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vec3 {
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }

    pub fn dot(self, other: Vec3) -> f64 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }

    pub fn length(self) -> f64 {
        self.dot(self).sqrt()
    }

    pub fn normalized(self) -> Vec3 {
        self * (1.0 / self.length())
    }
}

impl Add for Vec3 {
    type Output = Vec3;
    fn add(self, other: Vec3) -> Vec3 {
        Vec3::new(self.x + other.x, self.y + other.y, self.z + other.z)
    }
}

impl Sub for Vec3 {
    type Output = Vec3;
    fn sub(self, other: Vec3) -> Vec3 {
        Vec3::new(self.x - other.x, self.y - other.y, self.z - other.z)
    }
}

impl Mul<f64> for Vec3 {
    type Output = Vec3;
    fn mul(self, scale: f64) -> Vec3 {
        Vec3::new(self.x * scale, self.y * scale, self.z * scale)
    }
}

impl Neg for Vec3 {
    type Output = Vec3;
    fn neg(self) -> Vec3 {
        Vec3::new(-self.x, -self.y, -self.z)
    }
}

/// A ray with a unit direction. `path_mm` is the optical path from the
/// entrance wavefront, which is a plane square to the incoming beam.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    pub origin: Vec3,
    pub dir: Vec3,
    pub path_mm: f64,
}

impl Ray {
    /// The same ray carried on to the plane at `z`.
    pub fn at_z(&self, z: f64) -> Option<Ray> {
        if self.dir.z.abs() < 1e-12 {
            return None;
        }
        let t = (z - self.origin.z) / self.dir.z;
        Some(Ray {
            origin: self.origin + self.dir * t,
            dir: self.dir,
            path_mm: self.path_mm + t,
        })
    }
}

/// How the mirrors sit relative to the tube axis, which the camera follows.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Misalignment {
    pub decenter_x_mm: f64,
    pub decenter_y_mm: f64,
    /// Positive moves the secondary away from the primary.
    pub despace_mm: f64,
    /// Rotation about the x axis through the secondary vertex.
    pub tilt_x_arcmin: f64,
    /// Rotation about the y axis through the secondary vertex.
    pub tilt_y_arcmin: f64,
    /// Rotation about the x axis through the primary vertex.
    pub primary_tilt_x_arcmin: f64,
    /// Rotation about the y axis through the primary vertex.
    pub primary_tilt_y_arcmin: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Mat3([[f64; 3]; 3]);

impl Mat3 {
    #[cfg(test)]
    const IDENTITY: Mat3 = Mat3([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);

    fn rot_x(angle: f64) -> Mat3 {
        let (s, c) = angle.sin_cos();
        Mat3([[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]])
    }

    fn rot_y(angle: f64) -> Mat3 {
        let (s, c) = angle.sin_cos();
        Mat3([[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]])
    }

    fn then(self, other: Mat3) -> Mat3 {
        let mut out = [[0.0; 3]; 3];
        for (i, row) in out.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                *cell = (0..3).map(|k| self.0[i][k] * other.0[k][j]).sum();
            }
        }
        Mat3(out)
    }

    fn apply(&self, v: Vec3) -> Vec3 {
        let m = &self.0;
        Vec3::new(
            m[0][0] * v.x + m[0][1] * v.y + m[0][2] * v.z,
            m[1][0] * v.x + m[1][1] * v.y + m[1][2] * v.z,
            m[2][0] * v.x + m[2][1] * v.y + m[2][2] * v.z,
        )
    }

    fn apply_transposed(&self, v: Vec3) -> Vec3 {
        let m = &self.0;
        Vec3::new(
            m[0][0] * v.x + m[1][0] * v.y + m[2][0] * v.z,
            m[0][1] * v.x + m[1][1] * v.y + m[2][1] * v.z,
            m[0][2] * v.x + m[1][2] * v.y + m[2][2] * v.z,
        )
    }
}

#[derive(Clone, Debug)]
struct Mirror {
    /// Signed vertex radius, negative for both Cassegrain mirrors.
    radius: f64,
    conic: f64,
    clear_radius: f64,
    vertex: Vec3,
    rotation: Mat3,
    /// Extra height on the conic, from the primary cell. The secondary stays
    /// an ideal conic.
    figure: Option<PrimaryFigure>,
}

impl Mirror {
    fn to_local(&self, point: Vec3) -> Vec3 {
        self.rotation.apply_transposed(point - self.vertex)
    }

    /// Distance along a local ray to the conic, on the branch through the vertex.
    fn intersect(&self, p: Vec3, d: Vec3) -> Option<f64> {
        let k1 = 1.0 + self.conic;
        let r = self.radius;
        let a = d.x * d.x + d.y * d.y + k1 * d.z * d.z;
        let b = 2.0 * (p.x * d.x + p.y * d.y + k1 * p.z * d.z - r * d.z);
        let c = p.x * p.x + p.y * p.y + k1 * p.z * p.z - 2.0 * r * p.z;
        let roots = if a.abs() < 1e-12 {
            if b.abs() < 1e-300 {
                return None;
            }
            [-c / b, f64::NAN]
        } else {
            let disc = b * b - 4.0 * a * c;
            if disc < 0.0 {
                return None;
            }
            let q = -0.5 * (b + disc.sqrt().copysign(b));
            [q / a, if q != 0.0 { c / q } else { f64::NAN }]
        };
        roots
            .into_iter()
            .filter(|t| t.is_finite() && *t > 1e-9)
            .filter(|t| {
                // On the vertex branch (1+K)z − R keeps the sign it has at the vertex.
                let z = p.z + d.z * t;
                (k1 * z - r) * -r >= 0.0
            })
            .min_by(f64::total_cmp)
    }

    /// Geometric sag of the conic at a radial height `h² = x² + y²`.
    fn conic_sag(&self, h2: f64) -> Option<f64> {
        let c = 1.0 / self.radius;
        let inside = 1.0 - (1.0 + self.conic) * c * c * h2;
        (inside >= 0.0).then(|| c * h2 / (1.0 + inside.sqrt()))
    }

    /// Hit on the conic plus the cell sag. `t0` is the ideal-conic intersection.
    fn intersect_figured(
        &self,
        p: Vec3,
        d: Vec3,
        t0: f64,
        figure: &PrimaryFigure,
    ) -> Option<(f64, Vec3, Vec3)> {
        let mut t = t0;
        let mut hit = p + d * t;
        for _ in 0..6 {
            let h2 = hit.x * hit.x + hit.y * hit.y;
            let zc = self.conic_sag(h2)?;
            let (sag, dzdx, dzdy) = figure.sample(hit.x, hit.y);
            let gap = hit.z - zc - sag;
            let denom = (1.0 + self.conic) * zc - self.radius;
            if denom.abs() < 1e-12 {
                return None;
            }
            let dzc_dx = -hit.x / denom;
            let dzc_dy = -hit.y / denom;
            let dg = d.z - dzc_dx * d.x - dzc_dy * d.y - dzdx * d.x - dzdy * d.y;
            if dg.abs() < 1e-14 {
                return None;
            }
            t -= gap / dg;
            if !t.is_finite() || t <= 1e-9 {
                return None;
            }
            hit = p + d * t;
            if gap.abs() < 1e-9 {
                break;
            }
        }
        let h2 = hit.x * hit.x + hit.y * hit.y;
        let zc = self.conic_sag(h2)?;
        let (sag, dzdx, dzdy) = figure.sample(hit.x, hit.y);
        if (hit.z - zc - sag).abs() > 1e-4 {
            return None;
        }
        let denom = (1.0 + self.conic) * zc - self.radius;
        let normal = Vec3::new(hit.x - dzdx * denom, hit.y - dzdy * denom, denom).normalized();
        Some((t, hit, normal))
    }

    /// Reflect `ray`, or drop it if it misses the clear aperture.
    fn reflect(&self, ray: &Ray) -> Option<Ray> {
        let p = self.to_local(ray.origin);
        let d = self.rotation.apply_transposed(ray.dir);
        let t0 = self.intersect(p, d)?;
        let (t, hit, normal) = if let Some(figure) = &self.figure {
            self.intersect_figured(p, d, t0, figure)?
        } else {
            let hit = p + d * t0;
            let normal =
                Vec3::new(hit.x, hit.y, (1.0 + self.conic) * hit.z - self.radius).normalized();
            (t0, hit, normal)
        };
        if hit.x * hit.x + hit.y * hit.y > self.clear_radius * self.clear_radius {
            return None;
        }
        let out = d - normal * (2.0 * d.dot(normal));
        Some(Ray {
            origin: self.rotation.apply(hit) + self.vertex,
            dir: self.rotation.apply(out).normalized(),
            path_mm: ray.path_mm + t,
        })
    }

    /// Whether the back of the mirror shades an incoming ray.
    fn blocks(&self, ray: &Ray) -> bool {
        let p = self.to_local(ray.origin);
        let d = self.rotation.apply_transposed(ray.dir);
        if d.z.abs() < 1e-12 {
            return false;
        }
        let t = -p.z / d.z;
        if t <= 0.0 {
            return false;
        }
        let hit = p + d * t;
        hit.x * hit.x + hit.y * hit.y <= self.clear_radius * self.clear_radius
    }
}

/// The primary, the posed secondary and the entrance wavefront.
#[derive(Clone, Debug)]
pub struct System {
    primary: Mirror,
    secondary: Mirror,
    entrance_z: f64,
    /// Refracting group behind the secondary, with the wavelength it is traced at.
    lenses: Option<(LensGroup, f64)>,
    pub aperture_radius_mm: f64,
    /// Paraxial focus of the aligned telescope, behind the lens group if any.
    pub nominal_focus_z_mm: f64,
    /// Width of each of the four spider vanes. Zero leaves the pupil clear.
    spider_mm: f64,
}

impl System {
    pub fn from_design(design: &Design, mis: &Misalignment) -> System {
        let separation = design.mirror_separation_mm;
        let arcmin = std::f64::consts::PI / (180.0 * 60.0);
        let rotation =
            Mat3::rot_x(mis.tilt_x_arcmin * arcmin).then(Mat3::rot_y(mis.tilt_y_arcmin * arcmin));
        let primary_rotation = Mat3::rot_x(mis.primary_tilt_x_arcmin * arcmin)
            .then(Mat3::rot_y(mis.primary_tilt_y_arcmin * arcmin));
        let aperture = design.input.primary_diameter_mm / 2.0;
        let obstruction = design.secondary_diameter_mm / 2.0;
        System {
            primary: Mirror {
                radius: -design.primary_radius_mm,
                conic: design.primary_conic,
                clear_radius: aperture,
                vertex: Vec3::default(),
                rotation: primary_rotation,
                figure: None,
            },
            secondary: Mirror {
                radius: -design.secondary_radius_mm,
                conic: design.secondary_conic,
                clear_radius: obstruction,
                vertex: Vec3::new(
                    mis.decenter_x_mm,
                    mis.decenter_y_mm,
                    -separation - mis.despace_mm,
                ),
                rotation,
                figure: None,
            },
            entrance_z: -2.0 * separation - mis.despace_mm.abs() - aperture - 10.0,
            lenses: None,
            aperture_radius_mm: aperture,
            nominal_focus_z_mm: design.input.back_focal_mm,
            spider_mm: 0.0,
        }
    }

    /// Four vanes in a diagonal cross, centred on the secondary.
    ///
    /// They sit in the incoming beam and remove any ray that meets a vane.
    /// The cross is at 45° to the tube axes, so the horizontal and vertical
    /// lines stay clear. It moves with the secondary's decenter, since the
    /// vanes hold it.
    pub fn with_spider(mut self, thickness_mm: f64) -> System {
        self.spider_mm = thickness_mm.max(0.0);
        self
    }

    pub(crate) fn spider_mm(&self) -> f64 {
        self.spider_mm
    }

    /// Pupil point whose incoming ray crosses the spider at the vane crossing.
    /// `None` when the spider is off. The diffraction grid uses it so a thin
    /// vane is not missed between samples.
    pub(crate) fn spider_pupil_anchor(&self, field: (f64, f64)) -> Option<(f64, f64)> {
        if self.spider_mm <= 0.0 {
            return None;
        }
        let z = self.secondary.vertex.z;
        Some((
            self.secondary.vertex.x - field.0.tan() * z,
            self.secondary.vertex.y - field.1.tan() * z,
        ))
    }

    /// Whether this incoming ray meets a vane before the primary.
    fn hits_spider(&self, ray: &Ray) -> bool {
        let half = self.spider_mm * 0.5;
        if half <= 0.0 || ray.dir.z.abs() < 1e-12 {
            return false;
        }
        let z = self.secondary.vertex.z;
        let t = (z - ray.origin.z) / ray.dir.z;
        if t <= 0.0 {
            return false;
        }
        let x = ray.origin.x + ray.dir.x * t;
        let y = ray.origin.y + ray.dir.y * t;
        let dx = x - self.secondary.vertex.x;
        let dy = y - self.secondary.vertex.y;
        // Distance to the diagonals y = x and y = −x through the secondary.
        let to_diagonal = (dx - dy).abs() * std::f64::consts::FRAC_1_SQRT_2;
        let to_other = (dx + dy).abs() * std::f64::consts::FRAC_1_SQRT_2;
        to_diagonal <= half || to_other <= half
    }

    /// Put `lenses` in the converging beam behind the secondary. The lenses
    /// stay on the tube axis however the mirrors are misaligned.
    pub fn with_lenses(mut self, lenses: LensGroup, wavelength_nm: f64) -> System {
        if let Some((z, _)) = lenses.paraxial_image(self.nominal_focus_z_mm, wavelength_nm) {
            self.nominal_focus_z_mm = z;
        }
        self.lenses = (!lenses.surfaces.is_empty()).then_some((lenses, wavelength_nm));
        self
    }

    pub fn with_flattener(self, flattener: &Flattener, wavelength_nm: f64) -> System {
        self.with_lenses(flattener.lens_group(), wavelength_nm)
    }

    /// Add the primary cell's sag to the ideal conic. The secondary is unchanged.
    pub fn with_primary_figure(mut self, figure: PrimaryFigure) -> System {
        self.primary.figure = Some(figure);
        self
    }

    /// The incoming ray through the entrance pupil point, reflected by the
    /// primary, or `None` if the secondary shades it or it misses the primary.
    fn trace_to_primary(&self, pupil_x: f64, pupil_y: f64, field: (f64, f64)) -> Option<Ray> {
        let dir = Vec3::new(field.0.tan(), field.1.tan(), 1.0).normalized();
        let pupil = Vec3::new(pupil_x, pupil_y, 0.0);
        let centre = Vec3::new(0.0, 0.0, self.entrance_z);
        let origin = pupil - dir * dir.dot(pupil - centre);
        let ray = Ray {
            origin,
            dir,
            path_mm: 0.0,
        };
        if self.hits_spider(&ray) || self.secondary.blocks(&ray) {
            return None;
        }
        self.primary.reflect(&ray)
    }

    /// Whether the primary reflects this ray, so losing it later is vignetting.
    pub fn reaches_primary(&self, pupil_x: f64, pupil_y: f64, field: (f64, f64)) -> bool {
        self.trace_to_primary(pupil_x, pupil_y, field).is_some()
    }

    /// A ray through the entrance pupil point (`pupil_x`, `pupil_y`) on the
    /// primary vertex plane, from a star at `field` radians, after the secondary.
    pub fn trace_to_exit(&self, pupil_x: f64, pupil_y: f64, field: (f64, f64)) -> Option<Ray> {
        let ray = self.trace_to_primary(pupil_x, pupil_y, field)?;
        let ray = self.secondary.reflect(&ray)?;
        if ray.dir.z <= 0.0 {
            return None;
        }
        match &self.lenses {
            Some((lenses, wavelength_nm)) => lenses.trace(ray, *wavelength_nm),
            None => Some(ray),
        }
    }

    /// The same ray ending on the image plane at `image_z`.
    pub fn trace(
        &self,
        pupil_x: f64,
        pupil_y: f64,
        field: (f64, f64),
        image_z: f64,
    ) -> Option<Ray> {
        self.trace_to_exit(pupil_x, pupil_y, field)?.at_z(image_z)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::optics::{DesignInput, DesignKind, FocalDriver, compute};

    fn rc10() -> Design {
        compute(&DesignInput {
            kind: DesignKind::RitcheyChretien,
            primary_diameter_mm: 250.0,
            primary_focal_length_mm: 750.0,
            system_focal_length_mm: 2000.0,
            magnification: 2000.0 / 750.0,
            driver: FocalDriver::SystemFocalLength,
            back_focal_mm: 300.0,
            full_field_deg: 0.75,
        })
        .unwrap()
    }

    fn design(kind: DesignKind) -> Design {
        compute(&DesignInput {
            kind,
            ..DesignInput::default()
        })
        .unwrap()
    }

    /// Where a meridional on-axis ray crosses the axis.
    fn axis_crossing(system: &System, height: f64) -> f64 {
        let ray = system.trace_to_exit(height, 0.0, (0.0, 0.0)).unwrap();
        ray.origin.z - ray.origin.x * ray.dir.z / ray.dir.x
    }

    #[test]
    fn aligned_rays_focus_at_the_back_focus() {
        // The classical pair is exactly stigmatic. The RC conics cancel only
        // third-order spherical, so a few microns of fifth order are left at
        // the edge, far inside the diffraction depth of focus.
        for (design, tolerance) in [(design(DesignKind::Classical), 1e-6), (rc10(), 6e-3)] {
            let system = System::from_design(&design, &Misalignment::default());
            let radius = system.aperture_radius_mm;
            for zone in [0.45, 0.7, 0.85, 0.999] {
                let z = axis_crossing(&system, zone * radius);
                assert!(
                    (z - design.input.back_focal_mm).abs() < tolerance,
                    "{:?} zone {zone}: focus at {z}",
                    design.input.kind
                );
            }
        }
    }

    #[test]
    fn classical_is_stigmatic_in_path_length() {
        let design = design(DesignKind::Classical);
        let system = System::from_design(&design, &Misalignment::default());
        let focus = Vec3::new(0.0, 0.0, design.input.back_focal_mm);
        let paths: Vec<f64> = [(40.0, 0.0), (0.0, 70.0), (-60.0, 60.0), (99.0, 0.0)]
            .into_iter()
            .map(|(x, y)| {
                let ray = system.trace_to_exit(x, y, (0.0, 0.0)).unwrap();
                ray.path_mm + (focus - ray.origin).length()
            })
            .collect();
        for path in &paths {
            assert!((path - paths[0]).abs() < 1e-6, "{paths:?}");
        }
    }

    #[test]
    fn despace_moves_focus_by_m_squared_plus_one() {
        let design = design(DesignKind::Classical);
        let m = design.magnification;
        let despace = 0.1;
        let system = System::from_design(
            &design,
            &Misalignment {
                despace_mm: despace,
                ..Misalignment::default()
            },
        );
        // A zone just outside the obstruction is close to paraxial here.
        let shift =
            axis_crossing(&system, 0.35 * system.aperture_radius_mm) - design.input.back_focal_mm;
        let expected = -(m * m + 1.0) * despace;
        assert!(
            ((shift - expected) / expected).abs() < 0.02,
            "shift {shift}, expected {expected}"
        );
    }

    #[test]
    fn central_rays_are_blocked_and_outer_rays_vignetted() {
        let system = System::from_design(&design(DesignKind::Classical), &Misalignment::default());
        assert!(system.trace_to_exit(5.0, 0.0, (0.0, 0.0)).is_none());
        assert!(system.trace_to_exit(101.0, 0.0, (0.0, 0.0)).is_none());
        let far = System::from_design(
            &design(DesignKind::Classical),
            &Misalignment {
                decenter_x_mm: 200.0,
                ..Misalignment::default()
            },
        );
        assert!(far.trace_to_exit(60.0, 0.0, (0.0, 0.0)).is_none());
    }

    #[test]
    fn intersection_takes_the_vertex_branch_for_every_conic() {
        let radius = -500.0;
        let c = 1.0 / radius;
        for conic in [-4.0, -1.0, -0.5, 0.0, 0.8, 5.0] {
            let mirror = Mirror {
                radius,
                conic,
                clear_radius: 100.0,
                vertex: Vec3::default(),
                rotation: Mat3::IDENTITY,
                figure: None,
            };
            for (start, dir) in [(-300.0, 1.0), (300.0, -1.0)] {
                for height in [0.0, 30.0, 80.0] {
                    let p = Vec3::new(height, 0.0, start);
                    let d = Vec3::new(0.0, 0.0, dir);
                    let t = mirror.intersect(p, d).unwrap();
                    let z = start + dir * t;
                    let h2 = height * height;
                    let sag = c * h2 / (1.0 + (1.0 - (1.0 + conic) * c * c * h2).sqrt());
                    assert!((z - sag).abs() < 1e-9, "K {conic} h {height}: {z} vs {sag}");
                }
            }
        }
    }

    #[test]
    fn every_design_focuses_near_the_back_focus() {
        for kind in DesignKind::ALL {
            let design = design(kind);
            let system = System::from_design(&design, &Misalignment::default());
            let z = axis_crossing(&system, 0.7 * system.aperture_radius_mm);
            assert!(
                (z - design.input.back_focal_mm).abs() < 0.05,
                "{kind:?}: focus at {z}"
            );
        }
    }

    #[test]
    fn tilted_secondary_moves_the_image() {
        let design = design(DesignKind::Classical);
        let tilted = System::from_design(
            &design,
            &Misalignment {
                tilt_y_arcmin: 2.0,
                ..Misalignment::default()
            },
        );
        let z = design.input.back_focal_mm;
        let a = tilted.trace(60.0, 0.0, (0.0, 0.0), z).unwrap();
        let b = tilted.trace(-60.0, 0.0, (0.0, 0.0), z).unwrap();
        let centre = (a.origin.x + b.origin.x) / 2.0;
        assert!(centre.abs() > 0.1, "image moved only {centre} mm");
    }

    #[test]
    fn glass_plate_behind_the_secondary_moves_focus_back() {
        use crate::glass::Glass;
        use crate::lens::Surface;
        let design = rc10();
        let t = 6.0;
        let plate = |z_mm, glass_after| Surface {
            z_mm,
            curvature: 0.0,
            clear_radius_mm: 30.0,
            glass_after,
        };
        let lenses = LensGroup {
            surfaces: vec![plate(200.0, Some(Glass::NBk7)), plate(200.0 + t, None)],
        };
        let system =
            System::from_design(&design, &Misalignment::default()).with_lenses(lenses, 550.0);
        let n = Glass::NBk7.index(550.0);
        let expected = design.input.back_focal_mm + t * (1.0 - 1.0 / n);
        assert!((system.nominal_focus_z_mm - expected).abs() < 1e-9);
        let z = axis_crossing(&system, 0.7 * system.aperture_radius_mm);
        assert!(
            (z - expected).abs() < 0.01,
            "focus at {z}, expected {expected}"
        );
        assert!(
            system
                .trace_to_exit(0.7 * system.aperture_radius_mm, 0.0, (0.0, 0.0))
                .unwrap()
                .origin
                .z
                > 200.0
        );
    }

    #[test]
    fn a_zero_figure_leaves_the_focus_and_defocus_moves_it() {
        let design = design(DesignKind::Classical);
        let ideal = System::from_design(&design, &Misalignment::default());
        let radius = design.input.primary_diameter_mm / 2.0;
        let flat = ideal
            .clone()
            .with_primary_figure(PrimaryFigure::from_coefficients(radius, vec![0.0]));
        let height = radius * 0.5;
        assert!((axis_crossing(&ideal, height) - axis_crossing(&flat, height)).abs() < 1e-6);

        let mut coeff = vec![0.0; crate::figure::NTERMS];
        coeff[4] = 0.01;
        let bent = ideal.with_primary_figure(PrimaryFigure::from_coefficients(radius, coeff));
        let shift = (axis_crossing(&bent, height) - axis_crossing(&flat, height)).abs();
        assert!(shift > 0.05, "focus moved only {shift} mm");
    }

    #[test]
    fn spider_vanes_block_the_diagonals_and_move_with_the_secondary() {
        let design = design(DesignKind::Classical);
        let open = System::from_design(&design, &Misalignment::default());
        let spider = open.clone().with_spider(1.0);
        let height = design.input.primary_diameter_mm * 0.35;
        assert!(open.trace_to_exit(height, 0.0, (0.0, 0.0)).is_some());
        // The horizontal and vertical lines stay open.
        assert!(spider.trace_to_exit(height, 0.0, (0.0, 0.0)).is_some());
        assert!(spider.trace_to_exit(0.0, height, (0.0, 0.0)).is_some());
        assert!(spider.trace_to_exit(height, height, (0.0, 0.0)).is_none());
        // 0.6 mm off the diagonal, past a 1 mm vane.
        let offset = 0.6 * std::f64::consts::FRAC_1_SQRT_2;
        assert!(
            spider
                .trace_to_exit(height + offset, height - offset, (0.0, 0.0))
                .is_some()
        );

        let shifted = System::from_design(
            &design,
            &Misalignment {
                decenter_x_mm: 4.0,
                ..Misalignment::default()
            },
        )
        .with_spider(1.0);
        assert!(
            shifted
                .trace_to_exit(4.0 + 20.0, 20.0, (0.0, 0.0))
                .is_none()
        );
        assert!(shifted.trace_to_exit(0.0, height, (0.0, 0.0)).is_some());
    }
}
