//! A TSRCFlat3-like field flattener: two air-spaced spherical lenses with
//! about 1.0× magnification, optimised for the current design.
//!
//! TS publishes no lens data, so this is an assumed design. The optimiser
//! makes a flat full-frame sensor sharp at the F, d and C lines with damped
//! least squares, after trying every ordered pair from the glass catalogue.

use crate::glass::Glass;
use crate::lens::{LensGroup, Surface};
use crate::optics::Design;
use crate::trace::{Misalignment, Ray, System};

/// Half the diagonal of a 36 × 24 mm sensor.
pub const FULL_FRAME_HALF_DIAGONAL_MM: f64 = 21.633;
/// Fits a 3″ (M68/M69) body.
pub const CLEAR_RADIUS_MM: f64 = 26.0;
/// Last lens to sensor, about 89.5 mm from the M69 thread less 9.5 mm.
pub const TARGET_BACK_FOCUS_MM: f64 = 80.0;
/// F, d and C lines.
pub const WAVELENGTHS_NM: [f64; 3] = [486.13, 587.56, 656.27];
const D_LINE_NM: f64 = 587.56;
/// Sensor heights as fractions of the half diagonal.
const FIELDS: [f64; 4] = [0.0, 0.5, 0.7, 1.0];
const MIN_THICKNESS_MM: f64 = 3.0;
const MAX_THICKNESS_MM: f64 = 12.0;
const MIN_GAP_MM: f64 = 0.5;
const MIN_EDGE_MM: f64 = 1.5;
/// Transverse error charged for a ray that a lens clips, in µm.
const LOST_UM: f64 = 100.0;
/// Scale of the curvature variables, so all variables are of order one.
const CURVATURE_SCALE: f64 = 1e3;
/// Keeps every sphere wider than the clear aperture.
const MAX_CURVATURE: f64 = 0.95 / CLEAR_RADIUS_MM;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Flattener {
    /// Glass of the lens nearer the secondary, then the one nearer the sensor.
    pub glasses: [Glass; 2],
    /// Surface radii in the order the light meets them. Infinite is flat.
    pub radii_mm: [f64; 4],
    pub thickness_mm: [f64; 2],
    pub gap_mm: f64,
    /// First lens vertex, on the tube axis measured from the primary vertex.
    pub first_vertex_z_mm: f64,
    /// Last lens vertex to the sensor at the optimised focus.
    pub back_focus_mm: f64,
    /// Extra distance between the flattener and the sensor. The lenses move
    /// toward the secondary and the sensor is refocused.
    pub spacing_offset_mm: f64,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FlattenerReport {
    pub flattener: Flattener,
    pub magnification: f64,
    /// RMS spot radius at the centre, 0.7 and the corner of the full frame,
    /// polychromatic, each on its own best flat sensor plane.
    pub rms_um_before: [f64; 3],
    pub rms_um_after: [f64; 3],
}

impl Flattener {
    pub fn vertices_z_mm(&self) -> [f64; 4] {
        let z0 = self.first_vertex_z_mm - self.spacing_offset_mm;
        let z1 = z0 + self.thickness_mm[0];
        let z2 = z1 + self.gap_mm;
        [z0, z1, z2, z2 + self.thickness_mm[1]]
    }

    pub fn lens_group(&self) -> LensGroup {
        let z = self.vertices_z_mm();
        let glass_after = [Some(self.glasses[0]), None, Some(self.glasses[1]), None];
        LensGroup {
            surfaces: (0..4)
                .map(|k| Surface {
                    z_mm: z[k],
                    curvature: curvature(self.radii_mm[k]),
                    clear_radius_mm: CLEAR_RADIUS_MM,
                    glass_after: glass_after[k],
                })
                .collect(),
        }
    }

    /// Edge thickness of both lenses at the clear radius.
    pub fn edge_thickness_mm(&self) -> [f64; 2] {
        let c = self.radii_mm.map(curvature);
        [
            self.thickness_mm[0] + sag(c[1]) - sag(c[0]),
            self.thickness_mm[1] + sag(c[3]) - sag(c[2]),
        ]
    }

    /// Air space between the lenses at the clear radius.
    pub fn edge_gap_mm(&self) -> f64 {
        let c = self.radii_mm.map(curvature);
        self.gap_mm + sag(c[2]) - sag(c[1])
    }
}

fn curvature(radius: f64) -> f64 {
    if radius.is_finite() {
        1.0 / radius
    } else {
        0.0
    }
}

fn radius(curvature: f64) -> f64 {
    if curvature.abs() < 1e-12 {
        f64::INFINITY
    } else {
        1.0 / curvature
    }
}

/// Surface depth at the clear radius, `NaN` if the sphere is too small.
fn sag(c: f64) -> f64 {
    let h = CLEAR_RADIUS_MM;
    c * h * h / (1.0 + (1.0 - c * c * h * h).sqrt())
}

/// Variables: four curvatures (scaled), two thicknesses, the gap and the
/// first vertex, all in mm.
type Vars = [f64; 8];

fn to_flattener(glasses: [Glass; 2], x: &Vars, back_focus_mm: f64) -> Flattener {
    Flattener {
        glasses,
        radii_mm: [0, 1, 2, 3].map(|k| radius(x[k] / CURVATURE_SCALE)),
        thickness_mm: [x[4], x[5]],
        gap_mm: x[6],
        first_vertex_z_mm: x[7],
        back_focus_mm,
        spacing_offset_mm: 0.0,
    }
}

fn project(x: &mut Vars) {
    for c in &mut x[..4] {
        *c = c.clamp(
            -MAX_CURVATURE * CURVATURE_SCALE,
            MAX_CURVATURE * CURVATURE_SCALE,
        );
    }
    for t in &mut x[4..6] {
        *t = t.clamp(MIN_THICKNESS_MM, MAX_THICKNESS_MM);
    }
    x[6] = x[6].max(MIN_GAP_MM);
}

/// Rays leaving the aligned secondary, for each field point.
fn field_beams(
    design: &Design,
    half_diagonal_mm: f64,
    rings: usize,
    spokes: usize,
) -> Vec<Vec<Ray>> {
    let system = System::from_design(design, &Misalignment::default());
    let radius = system.aperture_radius_mm;
    let inner = design.linear_obstruction.clamp(0.0, 0.95);
    let mut pupil = Vec::new();
    for k in 0..rings {
        let r = radius
            * (inner * inner + (1.0 - inner * inner) * (k as f64 + 0.5) / rings as f64).sqrt();
        for j in 0..spokes {
            // The beams are symmetric about x = 0, so half the pupil is enough.
            let a = std::f64::consts::PI * ((j as f64 + 0.5) / spokes as f64 - 0.5);
            pupil.push((r * a.cos(), r * a.sin()));
        }
    }
    FIELDS
        .iter()
        .map(|&fraction| {
            let angle = (fraction * half_diagonal_mm / design.system_focal_length_mm).atan();
            pupil
                .iter()
                .filter_map(|&(x, y)| system.trace_to_exit(x, y, (0.0, angle)))
                .collect()
        })
        .collect()
}

struct Problem<'a> {
    beams: &'a [Vec<Ray>],
    glasses: [Glass; 2],
    /// Paraxial focus of the mirrors alone.
    mirror_focus_z: f64,
    /// Last lens vertex to the sensor.
    sensor_distance_mm: f64,
}

struct Evaluation {
    residuals: Vec<f64>,
    /// Last vertex to the best flat sensor plane.
    back_focus_mm: f64,
}

impl Problem<'_> {
    fn group(&self, x: &Vars) -> LensGroup {
        to_flattener(self.glasses, x, 0.0).lens_group()
    }

    fn evaluate(&self, x: &Vars) -> Evaluation {
        let group = self.group(x);
        let z_ref = group.surfaces[3].z_mm;
        // Each ray as a line (x, y, slope x, slope y) from the last vertex plane.
        let lines: Vec<Vec<Option<[f64; 4]>>> = self
            .beams
            .iter()
            .map(|rays| {
                WAVELENGTHS_NM
                    .iter()
                    .flat_map(|&wavelength| rays.iter().map(move |ray| (ray, wavelength)))
                    .map(|(ray, wavelength)| {
                        let out = group.trace(*ray, wavelength)?;
                        if out.dir.z <= 1e-9 {
                            return None;
                        }
                        let (ux, uy) = (out.dir.x / out.dir.z, out.dir.y / out.dir.z);
                        let dz = z_ref - out.origin.z;
                        Some([out.origin.x + ux * dz, out.origin.y + uy * dz, ux, uy])
                    })
                    .collect()
            })
            .collect();

        // Each field's centroid sits on x = 0 by symmetry; only y needs its mean.
        let means: Vec<[f64; 2]> = lines
            .iter()
            .map(|field| {
                let valid: Vec<&[f64; 4]> = field.iter().flatten().collect();
                let n = valid.len().max(1) as f64;
                [
                    valid.iter().map(|l| l[1]).sum::<f64>() / n,
                    valid.iter().map(|l| l[3]).sum::<f64>() / n,
                ]
            })
            .collect();
        let (mut cov, mut var_u) = (0.0, 0.0);
        for (field, mean) in lines.iter().zip(&means) {
            for line in field.iter().flatten() {
                let (ax, ay) = (line[0], line[1] - mean[0]);
                let (ux, uy) = (line[2], line[3] - mean[1]);
                cov += ax * ux + ay * uy;
                var_u += ux * ux + uy * uy;
            }
        }
        let t = if var_u > 1e-18 { -cov / var_u } else { 0.0 };

        let mut residuals = Vec::new();
        for (field, mean) in lines.iter().zip(&means) {
            for line in field {
                match line {
                    Some(l) => {
                        residuals.push((l[0] + l[2] * t) * 1e3);
                        residuals.push((l[1] - mean[0] + (l[3] - mean[1]) * t) * 1e3);
                    }
                    None => {
                        residuals.push(LOST_UM);
                        residuals.push(LOST_UM);
                    }
                }
            }
        }

        // Penalties in µm of RMS spot each.
        let weight = (residuals.len() as f64 / 2.0).sqrt();
        residuals.push(weight * (t - self.sensor_distance_mm) / 2.0);
        let magnification = group
            .paraxial_image(self.mirror_focus_z, D_LINE_NM)
            .map_or(10.0, |(_, m)| m);
        residuals.push(weight * (magnification - 1.0) / 0.005);
        let flattener = to_flattener(self.glasses, x, t);
        let edges = flattener.edge_thickness_mm();
        for (edge, minimum) in [
            (edges[0], MIN_EDGE_MM),
            (edges[1], MIN_EDGE_MM),
            (flattener.edge_gap_mm(), MIN_GAP_MM),
        ] {
            let short = if edge.is_finite() {
                (minimum - edge).max(0.0)
            } else {
                10.0
            };
            residuals.push(weight * 100.0 * short);
        }
        Evaluation {
            residuals,
            back_focus_mm: t,
        }
    }

    /// Damped least squares (Levenberg–Marquardt) with a forward-difference Jacobian.
    fn minimise(&self, start: Vars, iterations: usize) -> (Vars, f64) {
        let mut x = start;
        project(&mut x);
        let mut r = self.evaluate(&x).residuals;
        let mut cost = sum_squares(&r);
        let mut lambda = 1e-3;
        let steps = [1e-4, 1e-4, 1e-4, 1e-4, 1e-4, 1e-4, 1e-4, 1e-4];
        for _ in 0..iterations {
            let columns: Vec<Vec<f64>> = (0..8)
                .map(|k| {
                    let mut moved = x;
                    moved[k] += steps[k];
                    let rk = self.evaluate(&moved).residuals;
                    rk.iter().zip(&r).map(|(a, b)| (a - b) / steps[k]).collect()
                })
                .collect();
            let mut jtj = [[0.0; 8]; 8];
            let mut jtr = [0.0; 8];
            for a in 0..8 {
                jtr[a] = columns[a].iter().zip(&r).map(|(j, r)| j * r).sum();
                for b in a..8 {
                    let v: f64 = columns[a].iter().zip(&columns[b]).map(|(p, q)| p * q).sum();
                    jtj[a][b] = v;
                    jtj[b][a] = v;
                }
            }
            let mut improved = false;
            for _ in 0..10 {
                let mut system = jtj;
                for (k, row) in system.iter_mut().enumerate() {
                    row[k] += lambda * jtj[k][k] + 1e-12;
                }
                let Some(delta) = solve(system, jtr.map(|v| -v)) else {
                    lambda *= 4.0;
                    continue;
                };
                let mut candidate = x;
                for k in 0..8 {
                    candidate[k] += delta[k];
                }
                project(&mut candidate);
                let rc = self.evaluate(&candidate).residuals;
                let candidate_cost = sum_squares(&rc);
                if candidate_cost < cost {
                    let gain = (cost - candidate_cost) / cost;
                    x = candidate;
                    r = rc;
                    cost = candidate_cost;
                    lambda = (lambda / 3.0).max(1e-9);
                    improved = gain > 1e-7;
                    break;
                }
                lambda *= 4.0;
            }
            if !improved {
                break;
            }
        }
        (x, cost)
    }
}

fn sum_squares(r: &[f64]) -> f64 {
    r.iter().map(|v| v * v).sum()
}

/// Gaussian elimination with partial pivoting.
fn solve(mut a: [[f64; 8]; 8], mut b: [f64; 8]) -> Option<[f64; 8]> {
    for col in 0..8 {
        let pivot = (col..8).max_by(|&i, &j| a[i][col].abs().total_cmp(&a[j][col].abs()))?;
        if a[pivot][col].abs() < 1e-300 {
            return None;
        }
        a.swap(col, pivot);
        b.swap(col, pivot);
        for row in col + 1..8 {
            let f = a[row][col] / a[col][col];
            for k in col..8 {
                a[row][k] -= f * a[col][k];
            }
            b[row] -= f * b[col];
        }
    }
    let mut x = [0.0; 8];
    for row in (0..8).rev() {
        let s: f64 = (row + 1..8).map(|k| a[row][k] * x[k]).sum();
        x[row] = (b[row] - s) / a[row][row];
    }
    x.iter().all(|v| v.is_finite()).then_some(x)
}

/// Thin-lens start: a zero-power pair whose Petzval sum cancels the mirrors'.
fn starting_point(
    design: &Design,
    glasses: [Glass; 2],
    sign: f64,
    sensor_distance_mm: f64,
) -> Vars {
    let n = glasses.map(|g| g.index(D_LINE_NM));
    let petzval = design.petzval_radius_mm.map_or(0.0, |r| 1.0 / r.abs());
    let contrast = (1.0 / n[0] - 1.0 / n[1]).abs().max(1e-6);
    let power = (petzval / contrast).clamp(1.0 / 2000.0, 1.0 / 60.0);
    let powers = [sign * power, -sign * power];
    let mut x = [0.0; 8];
    for k in 0..2 {
        // Equiconvex or equiconcave.
        let c = (powers[k] / (2.0 * (n[k] - 1.0))).clamp(-MAX_CURVATURE, MAX_CURVATURE);
        x[2 * k] = c * CURVATURE_SCALE;
        x[2 * k + 1] = -c * CURVATURE_SCALE;
        x[4 + k] = if powers[k] > 0.0 {
            MIN_EDGE_MM + 2.0 * sag(c) + 1.0
        } else {
            4.0
        };
    }
    let flattener = to_flattener(glasses, &x, 0.0);
    x[6] = (MIN_GAP_MM + 1.0 + flattener.gap_mm - flattener.edge_gap_mm()).max(1.0);
    project(&mut x);
    x[7] = design.input.back_focal_mm - sensor_distance_mm - (x[4] + x[5] + x[6]);
    x
}

/// Map `f` over `items` on all cores, keeping the input order.
fn parallel_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(items.len().max(1));
    let chunk = items.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let handles: Vec<_> = items
            .chunks(chunk)
            .map(|part| scope.spawn(|| part.iter().map(&f).collect::<Vec<R>>()))
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("optimiser thread panicked"))
            .collect()
    })
}

pub fn optimise(
    design: &Design,
    half_diagonal_mm: f64,
    sensor_distance_mm: f64,
) -> Result<FlattenerReport, String> {
    if !half_diagonal_mm.is_finite() || half_diagonal_mm <= 0.0 {
        return Err("The sensor size must be positive.".to_string());
    }
    if !sensor_distance_mm.is_finite() || sensor_distance_mm < 15.0 {
        return Err("The last lens needs at least 15 mm in front of the sensor.".to_string());
    }
    if design.input.back_focal_mm < sensor_distance_mm + 30.0 {
        return Err(format!(
            "The back focus is too short for a flattener {sensor_distance_mm:.0} mm in front of the sensor."
        ));
    }
    let coarse = field_beams(design, half_diagonal_mm, 5, 11);
    if coarse.iter().any(|beam| beam.is_empty()) {
        return Err("The full-frame corners miss the secondary entirely.".to_string());
    }
    let fine = field_beams(design, half_diagonal_mm, 10, 21);
    let mirror_focus_z = design.input.back_focal_mm;

    let mut starts = Vec::new();
    for first in Glass::ALL {
        for second in Glass::ALL {
            if first != second {
                for sign in [1.0, -1.0] {
                    starts.push(([first, second], sign));
                }
            }
        }
    }
    let coarse_results = parallel_map(&starts, |&(glasses, sign)| {
        let problem = Problem {
            beams: &coarse,
            glasses,
            mirror_focus_z,
            sensor_distance_mm,
        };
        problem.minimise(
            starting_point(design, glasses, sign, sensor_distance_mm),
            40,
        )
    });
    let mut ranked: Vec<usize> = (0..starts.len())
        .filter(|&i| coarse_results[i].1.is_finite())
        .collect();
    ranked.sort_by(|&a, &b| {
        coarse_results[a]
            .1
            .total_cmp(&coarse_results[b].1)
            .then(a.cmp(&b))
    });
    ranked.truncate(3);
    if ranked.is_empty() {
        return Err("The flattener optimisation did not converge.".to_string());
    }

    let polished = parallel_map(&ranked, |&i| {
        let problem = Problem {
            beams: &fine,
            glasses: starts[i].0,
            mirror_focus_z,
            sensor_distance_mm,
        };
        let (x, cost) = problem.minimise(coarse_results[i].0, 150);
        let back = problem.evaluate(&x).back_focus_mm;
        (to_flattener(starts[i].0, &x, back), cost)
    });
    let (flattener, _) = polished
        .into_iter()
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .ok_or("The flattener optimisation did not converge.")?;

    let magnification = flattener
        .lens_group()
        .paraxial_image(mirror_focus_z, D_LINE_NM)
        .map_or(f64::NAN, |(_, m)| m);
    Ok(FlattenerReport {
        flattener,
        magnification,
        rms_um_before: field_rms(design, None, half_diagonal_mm),
        rms_um_after: field_rms(design, Some(&flattener), half_diagonal_mm),
    })
}

/// Polychromatic RMS spot radius at the centre, 0.7 and corner of the field,
/// on the one flat sensor plane that is best over the field.
pub fn field_rms(
    design: &Design,
    flattener: Option<&Flattener>,
    half_diagonal_mm: f64,
) -> [f64; 3] {
    let systems: Vec<System> = WAVELENGTHS_NM
        .iter()
        .map(|&wavelength| {
            let system = System::from_design(design, &Misalignment::default());
            match flattener {
                Some(f) => system.with_flattener(f, wavelength),
                None => system,
            }
        })
        .collect();
    let radius = systems[0].aperture_radius_mm;
    let n = 40;
    let mut pupil = Vec::new();
    for i in 0..n {
        for j in 0..n {
            let x = -radius + (i as f64 + 0.5) * 2.0 * radius / n as f64;
            let y = -radius + (j as f64 + 0.5) * 2.0 * radius / n as f64;
            if x * x + y * y <= radius * radius {
                pupil.push((x, y));
            }
        }
    }
    let z_ref = systems[1].nominal_focus_z_mm;
    let spreads: Vec<_> = FIELDS
        .iter()
        .map(|&fraction| {
            let angle = (fraction * half_diagonal_mm / design.system_focal_length_mm).atan();
            let rays: Vec<Ray> = systems
                .iter()
                .flat_map(|system| {
                    pupil
                        .iter()
                        .filter_map(move |&(x, y)| system.trace_to_exit(x, y, (0.0, angle)))
                })
                .collect();
            crate::star::spread(&rays, z_ref)
        })
        .collect();
    let (cov, var_u) = spreads
        .iter()
        .flatten()
        .fold((0.0, 0.0), |(c, u), s| (c + s.cov, u + s.var_u));
    let t = if var_u > 1e-18 { -cov / var_u } else { 0.0 };
    let rms = |k: usize| {
        spreads[k].as_ref().map_or(f64::NAN, |s| {
            (s.var_a + 2.0 * s.cov * t + s.var_u * t * t)
                .max(0.0)
                .sqrt()
                * 1e3
        })
    };
    [rms(0), rms(2), rms(3)]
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

    #[test]
    fn lens_group_follows_the_prescription() {
        let f = Flattener {
            glasses: [Glass::NSf6, Glass::NBk7],
            radii_mm: [100.0, f64::INFINITY, -80.0, 200.0],
            thickness_mm: [6.0, 4.0],
            gap_mm: 2.0,
            first_vertex_z_mm: 200.0,
            back_focus_mm: 80.0,
            spacing_offset_mm: 3.0,
        };
        let group = f.lens_group();
        let z: Vec<f64> = group.surfaces.iter().map(|s| s.z_mm).collect();
        assert_eq!(z, vec![197.0, 203.0, 205.0, 209.0]);
        assert_eq!(group.surfaces[1].curvature, 0.0);
        assert_eq!(group.surfaces[0].glass_after, Some(Glass::NSf6));
        assert_eq!(group.surfaces[3].glass_after, None);
        let edges = f.edge_thickness_mm();
        assert!(edges[0] < 6.0 && edges[1] > 4.0);
    }

    #[test]
    fn optimised_flattener_flattens_a_full_frame_on_rc10() {
        let design = rc10();
        let started = std::time::Instant::now();
        let report = optimise(&design, FULL_FRAME_HALF_DIAGONAL_MM, TARGET_BACK_FOCUS_MM).unwrap();
        eprintln!("optimised in {:?}: {report:#?}", started.elapsed());
        let f = report.flattener;
        assert!(
            (report.magnification - 1.0).abs() < 0.02,
            "{}",
            report.magnification
        );
        for t in f.thickness_mm {
            assert!((MIN_THICKNESS_MM..=MAX_THICKNESS_MM).contains(&t), "{t}");
        }
        assert!(f.gap_mm >= MIN_GAP_MM);
        for edge in f.edge_thickness_mm() {
            assert!(edge >= MIN_EDGE_MM - 0.01, "edge {edge}");
        }
        assert!(f.edge_gap_mm() >= MIN_GAP_MM - 0.01);
        assert!(
            (f.back_focus_mm - TARGET_BACK_FOCUS_MM).abs() < 5.0,
            "{}",
            f.back_focus_mm
        );
        assert!(
            report.rms_um_after[2] < 0.5 * report.rms_um_before[2],
            "corner {} vs {}",
            report.rms_um_after[2],
            report.rms_um_before[2]
        );
        let airy_um = 1.22 * 0.55 * design.system_focal_ratio;
        assert!(
            report.rms_um_after[0] < airy_um,
            "centre {}",
            report.rms_um_after[0]
        );

        let again = optimise(&design, FULL_FRAME_HALF_DIAGONAL_MM, TARGET_BACK_FOCUS_MM).unwrap();
        assert_eq!(again, report);
    }
}
