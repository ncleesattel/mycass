//! Spot diagrams on a flat sensor for stars across the field.
//!
//! The sensor sits square to the tube axis, focused either on the centre star
//! or at the plane that gives the smallest RMS spot averaged over the field,
//! plus a chosen offset.

use rayon::prelude::*;

use crate::figure::PrimaryFigure;
use crate::flattener::Flattener;
use crate::optics::Design;
use crate::star::{STOPPED, spread};
use crate::trace::{Misalignment, Ray, Stop, System};

/// Rings of the hexapolar pupil pattern, with 6·k rays on ring k.
const RINGS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensorFocus {
    /// Smallest spot for the star on the tube axis.
    Centre,
    /// Smallest RMS spot averaged over all field points.
    Field,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldExtent {
    /// The field circle the secondary was sized for.
    Design,
    /// The centre, edges and corners of a 36 × 24 mm sensor.
    FullFrame,
    /// The centre, edges and corners of a 23.6 × 15.6 mm APS-C sensor.
    ApsC,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SpotSettings {
    pub focus: SensorFocus,
    pub field: FieldExtent,
    /// Sensor position relative to the chosen best focus. + is away from the primary.
    pub focus_offset_mm: f64,
    pub wavelength_nm: f64,
    /// Use the misalignment set on the Collimation tab.
    pub apply_misalignment: bool,
}

impl Default for SpotSettings {
    fn default() -> Self {
        Self {
            focus: SensorFocus::Centre,
            field: FieldExtent::Design,
            focus_offset_mm: 0.0,
            wavelength_nm: 550.0,
            apply_misalignment: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FieldSpot {
    /// Star position on the sky.
    pub field_arcmin: (f64, f64),
    /// Place in the 3×3 grid as seen on the sensor: column −1 is left, row −1 is the top.
    pub cell: (i32, i32),
    /// Centroid on the sensor relative to the tube axis.
    pub centroid_mm: (f64, f64),
    /// Ray hits relative to the centroid, +y up.
    pub points_um: Vec<(f32, f32)>,
    pub rms_um: f64,
    /// Largest distance of a ray from the centroid.
    pub geo_um: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpotDiagram {
    pub spots: Vec<FieldSpot>,
    /// Sensor plane relative to the nominal back focus. + is away from the primary.
    pub sensor_shift_mm: f64,
    pub airy_radius_um: f64,
    pub warning: Option<String>,
}

pub fn simulate(
    design: &Design,
    mis: &Misalignment,
    settings: &SpotSettings,
    flattener: Option<&Flattener>,
    figure: Option<&PrimaryFigure>,
    spider_mm: f64,
    stop: &Stop,
) -> Result<SpotDiagram, String> {
    if !settings.focus_offset_mm.is_finite() {
        return Err("The focus offset must be a number.".to_string());
    }
    if !settings.wavelength_nm.is_finite() || settings.wavelength_nm <= 0.0 {
        return Err("The wavelength must be positive.".to_string());
    }
    let mis = if settings.apply_misalignment {
        *mis
    } else {
        Misalignment::default()
    };
    let system = System::from_design(design, &mis);
    let system = match figure {
        Some(sag) => system.with_primary_figure(sag.clone()),
        None => system,
    };
    let system = if spider_mm > 0.0 {
        system.with_spider(spider_mm)
    } else {
        system
    };
    let system = match flattener {
        Some(f) => system.with_flattener(f, settings.wavelength_nm),
        None => system,
    };
    let z_ref = system.nominal_focus_z_mm;
    let pupil = hexapolar(system.aperture_radius_mm);
    let arcmin = std::f64::consts::PI / (180.0 * 60.0);

    let mut beams = Vec::new();
    let mut lost = Vec::new();
    let mut worst_loss: f64 = 0.0;
    let fields = match settings.field {
        FieldExtent::Design => field_points(design.input.full_field_deg),
        FieldExtent::FullFrame => sensor_points(design.system_focal_length_mm, 36.0, 24.0),
        FieldExtent::ApsC => sensor_points(design.system_focal_length_mm, 23.6, 15.6),
    };
    for field in fields {
        if stop.is_stopped() {
            return Err(STOPPED.to_string());
        }
        let angle = (field.0 * arcmin, field.1 * arcmin);
        let rays: Vec<Ray> = pupil
            .par_iter()
            .filter_map(|&(x, y)| {
                if stop.is_stopped() {
                    None
                } else {
                    system.trace_to_exit(x, y, angle)
                }
            })
            .collect();
        // Light the primary collects but the secondary or a lens then loses.
        let collected = pupil
            .iter()
            .filter(|&&(x, y)| system.reaches_primary(x, y, angle))
            .count()
            .max(1);
        worst_loss = worst_loss.max(1.0 - rays.len() as f64 / collected as f64);
        match spread(&rays, z_ref) {
            Some(spread) => beams.push((field, rays, spread)),
            None => lost.push(field),
        }
    }
    if beams.is_empty() {
        return Err("No light reaches the sensor. Reduce the misalignment.".to_string());
    }

    // The summed variance is still a quadratic in z, so its minimum is exact.
    let centre_only =
        settings.focus == SensorFocus::Centre && beams.iter().any(|beam| beam.0 == (0.0, 0.0));
    let (cov, var_u) = beams
        .iter()
        .filter(|beam| !centre_only || beam.0 == (0.0, 0.0))
        .fold((0.0, 0.0), |(c, u), beam| {
            (c + beam.2.cov, u + beam.2.var_u)
        });
    if var_u < 1e-18 {
        return Err("Could not find a best focus for the field.".to_string());
    }
    let z = z_ref - cov / var_u + settings.focus_offset_mm;

    let mut spots: Vec<FieldSpot> = beams
        .iter()
        .filter_map(|(field, rays, _)| spot_at(*field, rays, z))
        .collect();

    // Place each spot in the grid by where it lands on the sensor, so the
    // layout follows the image orientation rather than the sky.
    let flip = spots
        .iter()
        .map(|s| s.field_arcmin.0 * s.centroid_mm.0 + s.field_arcmin.1 * s.centroid_mm.1)
        .sum::<f64>()
        .signum();
    let flip = if flip == 0.0 { 1.0 } else { flip };
    for spot in &mut spots {
        let column = (spot.field_arcmin.0 * flip).signum_or_zero();
        let row = -(spot.field_arcmin.1 * flip).signum_or_zero();
        spot.cell = (column, row);
    }

    let warning = if !lost.is_empty() {
        Some(format!(
            "{} of {} field points miss the secondary entirely.",
            lost.len(),
            lost.len() + beams.len()
        ))
    } else {
        (worst_loss > 0.02).then(|| {
            format!(
                "Up to {:.0}% of a star's light misses the secondary or the flattener's clear aperture.",
                worst_loss * 100.0
            )
        })
    };
    Ok(SpotDiagram {
        spots,
        sensor_shift_mm: z - z_ref,
        airy_radius_um: 1.22 * settings.wavelength_nm * 1e-3 * design.system_focal_ratio,
        warning,
    })
}

/// The centre, edges and corners of the field circle, in arcmin.
fn field_points(full_field_deg: f64) -> Vec<(f64, f64)> {
    let half = full_field_deg * 60.0 / 2.0;
    if !half.is_finite() || half <= 0.0 {
        return vec![(0.0, 0.0)];
    }
    let mut points = Vec::with_capacity(9);
    for j in [1, 0, -1] {
        for i in [-1, 0, 1] {
            let scale = if i != 0 && j != 0 {
                std::f64::consts::FRAC_1_SQRT_2
            } else {
                1.0
            };
            points.push((i as f64 * half * scale, j as f64 * half * scale));
        }
    }
    points
}

/// The centre, edge midpoints and corners of a rectangular sensor, as sky angles in arcmin.
fn sensor_points(focal_mm: f64, width_mm: f64, height_mm: f64) -> Vec<(f64, f64)> {
    let to_arcmin = |mm: f64| (mm / focal_mm).atan() * 180.0 * 60.0 / std::f64::consts::PI;
    let mut points = Vec::with_capacity(9);
    for j in [1, 0, -1] {
        for i in [-1, 0, 1] {
            points.push((
                to_arcmin(width_mm / 2.0 * i as f64),
                to_arcmin(height_mm / 2.0 * j as f64),
            ));
        }
    }
    points
}

/// Rays on concentric rings, the classic spot-diagram pattern. The trace
/// drops the obstructed centre itself.
fn hexapolar(radius: f64) -> Vec<(f64, f64)> {
    let mut points = vec![(0.0, 0.0)];
    for ring in 1..=RINGS {
        let r = radius * ring as f64 / RINGS as f64 * (1.0 - 1e-9);
        let count = 6 * ring;
        for k in 0..count {
            let (s, c) = (k as f64 * std::f64::consts::TAU / count as f64).sin_cos();
            points.push((r * c, r * s));
        }
    }
    points
}

fn spot_at(field: (f64, f64), rays: &[Ray], z: f64) -> Option<FieldSpot> {
    let hits: Vec<(f64, f64)> = rays
        .iter()
        .filter_map(|ray| ray.at_z(z))
        .map(|ray| (ray.origin.x, ray.origin.y))
        .collect();
    if hits.is_empty() {
        return None;
    }
    let n = hits.len() as f64;
    let cx = hits.iter().map(|h| h.0).sum::<f64>() / n;
    let cy = hits.iter().map(|h| h.1).sum::<f64>() / n;
    let (mut sum2, mut geo): (f64, f64) = (0.0, 0.0);
    let points_um = hits
        .iter()
        .map(|&(x, y)| {
            let (dx, dy) = ((x - cx) * 1e3, (y - cy) * 1e3);
            let r2 = dx * dx + dy * dy;
            sum2 += r2;
            geo = geo.max(r2.sqrt());
            (dx as f32, dy as f32)
        })
        .collect();
    Some(FieldSpot {
        field_arcmin: field,
        cell: (0, 0),
        centroid_mm: (cx, cy),
        points_um,
        rms_um: (sum2 / n).sqrt(),
        geo_um: geo,
    })
}

trait SignumOrZero {
    fn signum_or_zero(self) -> i32;
}

impl SignumOrZero for f64 {
    fn signum_or_zero(self) -> i32 {
        if self > 1e-12 {
            1
        } else if self < -1e-12 {
            -1
        } else {
            0
        }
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

    fn simulate(
        design: &Design,
        mis: &Misalignment,
        settings: &SpotSettings,
    ) -> Result<SpotDiagram, String> {
        super::simulate(design, mis, settings, None, None, 0.0, &Stop::none())
    }

    fn at(diagram: &SpotDiagram, cell: (i32, i32)) -> &FieldSpot {
        diagram.spots.iter().find(|s| s.cell == cell).unwrap()
    }

    #[test]
    fn aligned_rc_has_nine_symmetric_spots() {
        let diagram =
            simulate(&rc10(), &Misalignment::default(), &SpotSettings::default()).unwrap();
        assert_eq!(diagram.spots.len(), 9);
        assert!(diagram.warning.is_none(), "{:?}", diagram.warning);
        let centre = at(&diagram, (0, 0));
        assert!(centre.rms_um < diagram.airy_radius_um, "{}", centre.rms_um);
        let edges = [(1, 0), (-1, 0), (0, 1), (0, -1)].map(|c| at(&diagram, c).rms_um);
        for rms in edges {
            assert!(((rms - edges[0]) / edges[0]).abs() < 0.01, "{edges:?}");
        }
        let corners = [(1, 1), (-1, 1), (1, -1), (-1, -1)].map(|c| at(&diagram, c).rms_um);
        for rms in corners {
            assert!(
                ((rms - edges[0]) / edges[0]).abs() < 0.01,
                "{corners:?} vs {edges:?}"
            );
        }
        // The RC field is curved, so a flat sensor shows growth toward the edge.
        assert!(edges[0] > centre.rms_um);
    }

    #[test]
    fn field_focus_trades_the_centre_for_the_edge() {
        let design = rc10();
        let centre = simulate(&design, &Misalignment::default(), &SpotSettings::default()).unwrap();
        let field = simulate(
            &design,
            &Misalignment::default(),
            &SpotSettings {
                focus: SensorFocus::Field,
                ..SpotSettings::default()
            },
        )
        .unwrap();
        let mean = |d: &SpotDiagram| {
            d.spots.iter().map(|s| s.rms_um * s.rms_um).sum::<f64>() / d.spots.len() as f64
        };
        assert!(mean(&field) < mean(&centre));
        assert!(at(&field, (0, 0)).rms_um > at(&centre, (0, 0)).rms_um);
        assert!(at(&field, (1, 0)).rms_um < at(&centre, (1, 0)).rms_um);
        assert!(field.sensor_shift_mm.abs() > centre.sensor_shift_mm.abs());
    }

    #[test]
    fn grid_follows_the_sensor_orientation() {
        let diagram =
            simulate(&rc10(), &Misalignment::default(), &SpotSettings::default()).unwrap();
        for spot in &diagram.spots {
            let (column, row) = spot.cell;
            assert!(column == 0 || spot.centroid_mm.0.signum() as i32 == column);
            assert!(row == 0 || spot.centroid_mm.1.signum() as i32 == -row);
        }
    }

    #[test]
    fn misalignment_grows_the_spots_only_when_applied() {
        let design = rc10();
        let mis = Misalignment {
            tilt_x_arcmin: 3.0,
            ..Misalignment::default()
        };
        let aligned = simulate(&design, &mis, &SpotSettings::default()).unwrap();
        let tilted = simulate(
            &design,
            &mis,
            &SpotSettings {
                apply_misalignment: true,
                ..SpotSettings::default()
            },
        )
        .unwrap();
        let before = at(&aligned, (0, 0)).rms_um;
        let after = at(&tilted, (0, 0)).rms_um;
        assert!(after > 2.0 * before.max(0.5), "{before} -> {after}");
    }

    #[test]
    fn focus_offset_moves_the_sensor_and_blurs_the_spot() {
        let design = rc10();
        let sharp = simulate(&design, &Misalignment::default(), &SpotSettings::default()).unwrap();
        let blurred = simulate(
            &design,
            &Misalignment::default(),
            &SpotSettings {
                focus_offset_mm: 0.5,
                ..SpotSettings::default()
            },
        )
        .unwrap();
        assert!((blurred.sensor_shift_mm - sharp.sensor_shift_mm - 0.5).abs() < 1e-9);
        assert!(at(&blurred, (0, 0)).rms_um > 10.0 * at(&sharp, (0, 0)).rms_um.max(0.5));
    }

    #[test]
    fn flattener_shrinks_the_full_frame_spots() {
        use crate::flattener::{FULL_FRAME_HALF_DIAGONAL_MM, TARGET_BACK_FOCUS_MM, optimise};
        let design = rc10();
        let flattener = optimise(&design, FULL_FRAME_HALF_DIAGONAL_MM, TARGET_BACK_FOCUS_MM)
            .unwrap()
            .flattener;
        let settings = SpotSettings {
            field: FieldExtent::FullFrame,
            focus: SensorFocus::Field,
            ..SpotSettings::default()
        };
        let bare = simulate(&design, &Misalignment::default(), &settings).unwrap();
        let flat = super::simulate(
            &design,
            &Misalignment::default(),
            &settings,
            Some(&flattener),
            None,
            0.0,
            &Stop::none(),
        )
        .unwrap();
        assert_eq!(flat.spots.len(), 9);
        // The RC10 secondary is sized for 0.75°, so the full-frame corners lose light.
        assert!(
            bare.warning
                .as_deref()
                .is_some_and(|w| w.contains("misses the secondary"))
        );
        for cell in [(1, 1), (-1, -1), (1, 0), (0, 1)] {
            let (before, after) = (at(&bare, cell).rms_um, at(&flat, cell).rms_um);
            assert!(after < 0.5 * before, "{cell:?}: {before} -> {after}");
        }
        // Corners land near (±18, ±12) mm on the sensor, edges on the axes.
        for spot in &flat.spots {
            let (column, row) = spot.cell;
            let (x, y) = spot.centroid_mm;
            assert!(
                column == 0 && x.abs() < 0.1 || (x.abs() - 18.0).abs() < 0.5,
                "{x}"
            );
            assert!(
                row == 0 && y.abs() < 0.1 || (y.abs() - 12.0).abs() < 0.5,
                "{y}"
            );
            assert!(column == 0 || x.signum() as i32 == column);
            assert!(row == 0 || y.signum() as i32 == -row);
        }
    }

    #[test]
    fn zero_field_gives_one_spot() {
        let design = compute(&DesignInput {
            full_field_deg: 0.0,
            ..DesignInput::default()
        })
        .unwrap();
        let diagram =
            simulate(&design, &Misalignment::default(), &SpotSettings::default()).unwrap();
        assert_eq!(diagram.spots.len(), 1);
        assert_eq!(diagram.spots[0].cell, (0, 0));
    }

    #[test]
    fn aps_c_is_the_smaller_rectangle() {
        let design = rc10();
        let reach = |field| {
            let diagram = simulate(
                &design,
                &Misalignment::default(),
                &SpotSettings {
                    field,
                    ..SpotSettings::default()
                },
            )
            .unwrap();
            diagram
                .spots
                .iter()
                .map(|s| s.field_arcmin.0.abs())
                .fold(0.0_f64, f64::max)
        };
        let aps = reach(FieldExtent::ApsC);
        let full = reach(FieldExtent::FullFrame);
        assert!((aps - full * 23.6 / 36.0).abs() < 0.05, "{aps} vs {full}");
        assert!(aps < full);
    }
}
