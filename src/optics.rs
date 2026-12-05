//! Two-mirror Cassegrain prescriptions.
//!
//! Lengths are millimetres. The four designs share one geometry and differ
//! only in the conic constants that cancel third-order spherical aberration,
//! and, for the Ritchey-Chrétien, coma as well.
//!
//! The Schwarzschild coefficients follow the normalisation used by Texereau's
//! Cassegrain report: coma is 1/2 for every classical Cassegrain and 0 for a
//! Ritchey-Chrétien. In Seidel coefficients `B` and `C` from the usual
//! two-mirror formulas, that is `B m² / 4` and `C m / 4`.

use serde::{Deserialize, Serialize};

/// Which pair of conics to figure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesignKind {
    Classical,
    RitcheyChretien,
    DallKirkham,
    PressmanCamichel,
}

impl DesignKind {
    pub const ALL: [DesignKind; 4] = [
        DesignKind::Classical,
        DesignKind::RitcheyChretien,
        DesignKind::DallKirkham,
        DesignKind::PressmanCamichel,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DesignKind::Classical => "Classical Cassegrain",
            DesignKind::RitcheyChretien => "Ritchey-Chrétien",
            DesignKind::DallKirkham => "Dall-Kirkham",
            DesignKind::PressmanCamichel => "Pressman-Camichel",
        }
    }
}

/// Which of the two linked inputs the user last edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FocalDriver {
    SystemFocalLength,
    Magnification,
}

/// Full field and secondary diameter describe the same choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldDriver {
    #[default]
    FullField,
    SecondaryDiameter,
}

/// The numbers the user types. System focal length and magnification describe
/// the same choice: [`FocalDriver`] says which one wins when they disagree.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DesignInput {
    pub kind: DesignKind,
    pub primary_diameter_mm: f64,
    pub primary_focal_length_mm: f64,
    pub system_focal_length_mm: f64,
    pub magnification: f64,
    pub driver: FocalDriver,
    pub back_focal_mm: f64,
    /// Full angular field, in degrees, used for the illuminated secondary
    /// and for the off-axis blur.
    pub full_field_deg: f64,
}

impl Default for DesignInput {
    fn default() -> Self {
        Self {
            kind: DesignKind::Classical,
            primary_diameter_mm: 200.0,
            primary_focal_length_mm: 800.0,
            system_focal_length_mm: 3000.0,
            magnification: 3.75,
            driver: FocalDriver::SystemFocalLength,
            back_focal_mm: 200.0,
            full_field_deg: 0.6,
        }
    }
}

/// Keep system focal length and magnification in step.
pub fn sync_driver(input: &mut DesignInput) {
    if !input.primary_focal_length_mm.is_finite() || input.primary_focal_length_mm == 0.0 {
        return;
    }
    match input.driver {
        FocalDriver::SystemFocalLength => {
            input.magnification = input.system_focal_length_mm / input.primary_focal_length_mm;
        }
        FocalDriver::Magnification => {
            input.system_focal_length_mm = input.magnification * input.primary_focal_length_mm;
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum DesignError {
    PrimaryDiameter,
    PrimaryFocalLength,
    FieldAngle,
    Magnification,
    BackFocusInFront,
    BackFocusTooLong,
    SecondaryTooLarge { secondary_mm: f64, primary_mm: f64 },
    SecondaryTooSmall { secondary_mm: f64, beam_mm: f64 },
    Figure,
}

impl std::fmt::Display for DesignError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DesignError::PrimaryDiameter => write!(f, "Primary diameter must be positive."),
            DesignError::PrimaryFocalLength => {
                write!(f, "Primary focal length must be positive.")
            }
            DesignError::FieldAngle => write!(f, "Field angle must be from 0° to 60°."),
            DesignError::Magnification => write!(
                f,
                "Magnification must be greater than 1, so the system focal length is longer than the primary."
            ),
            DesignError::BackFocusInFront => write!(
                f,
                "Back focus is too far in front of the primary for the secondary to form a real image."
            ),
            DesignError::BackFocusTooLong => write!(
                f,
                "Back focus has to be shorter than the system focal length, or the secondary sits behind the primary."
            ),
            DesignError::SecondaryTooLarge {
                secondary_mm,
                primary_mm,
            } => write!(
                f,
                "The secondary needed for this field is {secondary_mm:.1} mm across, which is larger than the {primary_mm:.1} mm primary."
            ),
            DesignError::SecondaryTooSmall {
                secondary_mm,
                beam_mm,
            } => write!(
                f,
                "A {secondary_mm:.1} mm secondary is smaller than the {beam_mm:.1} mm axial beam."
            ),
            DesignError::Figure => {
                write!(
                    f,
                    "This diameter does not meet the conic as a real surface."
                )
            }
        }
    }
}

/// A finished prescription. Radii and sagittae are positive magnitudes.
#[derive(Clone, Debug)]
pub struct Design {
    pub input: DesignInput,
    pub primary_radius_mm: f64,
    pub primary_conic: f64,
    pub primary_sagitta_mm: f64,
    pub secondary_min_diameter_mm: f64,
    pub secondary_diameter_mm: f64,
    pub secondary_radius_mm: f64,
    pub secondary_conic: f64,
    pub secondary_sagitta_mm: f64,
    pub magnification: f64,
    pub system_focal_length_mm: f64,
    pub system_focal_ratio: f64,
    pub primary_focal_ratio: f64,
    /// Fraction of the primary diameter hidden by the secondary.
    pub linear_obstruction: f64,
    /// Fraction of the primary area hidden by the secondary.
    pub area_obstruction: f64,
    pub secondary_to_focus_mm: f64,
    pub secondary_to_prime_focus_mm: f64,
    pub mirror_separation_mm: f64,
    pub image_diameter_mm: f64,
    pub semi_field_deg: f64,
    /// Texereau normalisation. Classical designs are 0.5, Ritchey-Chrétien is 0.
    pub schwarzschild_coma: f64,
    pub schwarzschild_astigmatism: f64,
    pub schwarzschild_petzval: f64,
    /// Median focal surface, same normalisation as the other coefficients.
    pub field_curvature: f64,
    /// Radius of the median focal surface. Negative curves toward the sky.
    pub field_radius_mm: Option<f64>,
    pub petzval_radius_mm: Option<f64>,
    pub coma_blur_arcsec: f64,
    pub astigmatism_blur_arcsec: f64,
    pub light_grasp: f64,
    pub sparrow_arcsec: f64,
    pub rayleigh_arcsec: f64,
    pub dawes_arcsec: f64,
    pub min_magnification: f64,
    pub min_eyepiece_mm: f64,
    pub max_magnification: f64,
    pub max_eyepiece_mm: f64,
}

impl Design {
    pub fn primary_conic_name(&self) -> &'static str {
        conic_name(self.primary_conic)
    }

    pub fn secondary_conic_name(&self) -> &'static str {
        conic_name(self.secondary_conic)
    }
}

pub fn conic_name(k: f64) -> &'static str {
    const EPS: f64 = 1e-3;
    if k.abs() < EPS {
        "sphere"
    } else if (k + 1.0).abs() < EPS {
        "paraboloid"
    } else if k < -1.0 {
        "hyperboloid"
    } else if k < 0.0 {
        "prolate ellipsoid"
    } else {
        "oblate ellipsoid"
    }
}

/// Geometric depth of a conic at `height` from the axis.
///
/// `radius` is the positive vertex radius. This is the real sagitta,
/// `c h² / (1 + √(1 − (1+K) c² h²))`, not the paraxial shortcut.
fn sagitta(radius: f64, conic: f64, height: f64) -> Option<f64> {
    if !radius.is_finite() || radius.abs() < 1e-9 || !height.is_finite() {
        return None;
    }
    let c = 1.0 / radius;
    let inside = 1.0 - (1.0 + conic) * c * c * height * height;
    if inside < 0.0 {
        return None;
    }
    Some(c * height * height / (1.0 + inside.sqrt()))
}

/// Mirror spacing and the axial secondary, before the field is applied.
struct Beam {
    diameter: f64,
    f1: f64,
    magnification: f64,
    system_fl: f64,
    eta: f64,
    separation_ratio: f64,
    prime_focus_ratio: f64,
    separation: f64,
    secondary_min: f64,
}

fn beam(input: &DesignInput) -> Result<Beam, DesignError> {
    let diameter = input.primary_diameter_mm;
    let f1 = input.primary_focal_length_mm;
    let back = input.back_focal_mm;

    if !diameter.is_finite() || diameter <= 0.0 {
        return Err(DesignError::PrimaryDiameter);
    }
    if !f1.is_finite() || f1 <= 0.0 {
        return Err(DesignError::PrimaryFocalLength);
    }
    if !back.is_finite() {
        return Err(DesignError::BackFocusTooLong);
    }

    let magnification = match input.driver {
        FocalDriver::SystemFocalLength => {
            if !input.system_focal_length_mm.is_finite() {
                return Err(DesignError::Magnification);
            }
            input.system_focal_length_mm / f1
        }
        FocalDriver::Magnification => {
            if !input.magnification.is_finite() {
                return Err(DesignError::Magnification);
            }
            input.magnification
        }
    };
    if magnification <= 1.0 {
        return Err(DesignError::Magnification);
    }

    let system_fl = magnification * f1;
    let eta = back / f1;
    // Separation in units of the primary focal length. Positive when the
    // secondary sits between the primary and its prime focus.
    let separation_ratio = (magnification - eta) / (magnification + 1.0);
    let prime_focus_ratio = 1.0 - separation_ratio;
    if prime_focus_ratio <= 0.0 {
        return Err(DesignError::BackFocusInFront);
    }
    if separation_ratio <= 0.0 {
        return Err(DesignError::BackFocusTooLong);
    }

    let to_prime = prime_focus_ratio * f1;
    let separation = separation_ratio * f1;
    Ok(Beam {
        diameter,
        f1,
        magnification,
        system_fl,
        eta,
        separation_ratio,
        prime_focus_ratio,
        separation,
        secondary_min: diameter * to_prime / f1,
    })
}

fn illuminated_secondary(beam: &Beam, full_field_deg: f64) -> Result<f64, DesignError> {
    if !full_field_deg.is_finite() || !(0.0..=60.0).contains(&full_field_deg) {
        return Err(DesignError::FieldAngle);
    }
    let image = 2.0 * beam.system_fl * (full_field_deg / 2.0).to_radians().tan();
    let secondary = beam.secondary_min + beam.separation * image / beam.system_fl;
    if !secondary.is_finite() || secondary <= 0.0 {
        return Err(DesignError::Figure);
    }
    if secondary >= beam.diameter {
        return Err(DesignError::SecondaryTooLarge {
            secondary_mm: secondary,
            primary_mm: beam.diameter,
        });
    }
    Ok(secondary)
}

/// Secondary diameter that fully illuminates `input.full_field_deg`.
pub fn secondary_for_field(input: &DesignInput) -> Result<f64, DesignError> {
    illuminated_secondary(&beam(input)?, input.full_field_deg)
}

/// Full field, in degrees, that a secondary of this diameter can cover.
pub fn field_for_secondary(input: &DesignInput, secondary_mm: f64) -> Result<f64, DesignError> {
    let beam = beam(input)?;
    if !secondary_mm.is_finite() || secondary_mm <= 0.0 {
        return Err(DesignError::Figure);
    }
    if secondary_mm >= beam.diameter {
        return Err(DesignError::SecondaryTooLarge {
            secondary_mm,
            primary_mm: beam.diameter,
        });
    }
    if secondary_mm + 1e-4 < beam.secondary_min {
        return Err(DesignError::SecondaryTooSmall {
            secondary_mm,
            beam_mm: beam.secondary_min,
        });
    }
    let image = (secondary_mm - beam.secondary_min).max(0.0) * beam.system_fl / beam.separation;
    let field = 2.0 * (image / (2.0 * beam.system_fl)).atan().to_degrees();
    if field > 60.0 {
        return Err(DesignError::FieldAngle);
    }
    Ok(field)
}

pub fn compute(input: &DesignInput) -> Result<Design, DesignError> {
    let beam = beam(input)?;
    let field = input.full_field_deg;
    let secondary_diameter = illuminated_secondary(&beam, field)?;
    let Beam {
        diameter,
        f1,
        magnification,
        system_fl,
        eta,
        separation_ratio,
        prime_focus_ratio,
        separation: _,
        secondary_min,
    } = beam;

    let (primary_conic, secondary_conic) = conics(input.kind, magnification, eta)?;
    let alpha = ((magnification + 1.0) / (magnification - 1.0)).powi(2);
    let (coma, astigmatism) = schwarzschild(
        magnification,
        separation_ratio,
        prime_focus_ratio,
        alpha,
        secondary_conic,
    );

    let to_prime = prime_focus_ratio * f1;
    let separation = separation_ratio * f1;
    let to_focus = to_prime * magnification;
    let primary_radius = 2.0 * f1;
    let secondary_radius = 2.0 * to_prime * magnification / (magnification - 1.0);

    let semi_rad = (field / 2.0).to_radians();
    let image_diameter = 2.0 * system_fl * semi_rad.tan();

    let primary_sagitta =
        sagitta(primary_radius, primary_conic, diameter / 2.0).ok_or(DesignError::Figure)?;
    let secondary_sagitta = sagitta(secondary_radius, secondary_conic, secondary_diameter / 2.0)
        .ok_or(DesignError::Figure)?;

    let linear = secondary_diameter / diameter;
    let petzval = 2.0 * system_fl * (1.0 / primary_radius - 1.0 / secondary_radius);
    let field_curvature = petzval - 2.0 * astigmatism;
    let field_radius = finite_ratio(system_fl, field_curvature);
    let petzval_radius = finite_ratio(system_fl, petzval);

    let focal_ratio = system_fl / diameter;
    let arcsec = 180.0 / std::f64::consts::PI * 3600.0;
    // Tangential coma length of a paraboloid is 3 θ / (16 N²). The coefficient
    // scales that length: 0.5 is the classical value.
    let coma_blur = (coma / 0.5) * 3.0 * semi_rad / (16.0 * focal_ratio * focal_ratio) * arcsec;
    let astigmatism_blur = astigmatism.abs() * semi_rad * semi_rad / (2.0 * focal_ratio) * arcsec;

    let min_magnification = diameter / 7.0;
    let max_magnification = diameter / 0.5;

    let mut stored = input.clone();
    stored.magnification = magnification;
    stored.system_focal_length_mm = system_fl;

    Ok(Design {
        input: stored,
        primary_radius_mm: primary_radius,
        primary_conic,
        primary_sagitta_mm: primary_sagitta,
        secondary_min_diameter_mm: secondary_min,
        secondary_diameter_mm: secondary_diameter,
        secondary_radius_mm: secondary_radius,
        secondary_conic,
        secondary_sagitta_mm: secondary_sagitta,
        magnification,
        system_focal_length_mm: system_fl,
        system_focal_ratio: focal_ratio,
        primary_focal_ratio: f1 / diameter,
        linear_obstruction: linear,
        area_obstruction: linear * linear,
        secondary_to_focus_mm: to_focus,
        secondary_to_prime_focus_mm: to_prime,
        mirror_separation_mm: separation,
        image_diameter_mm: image_diameter,
        semi_field_deg: field / 2.0,
        schwarzschild_coma: coma,
        schwarzschild_astigmatism: astigmatism,
        schwarzschild_petzval: petzval,
        field_curvature,
        field_radius_mm: field_radius,
        petzval_radius_mm: petzval_radius,
        coma_blur_arcsec: coma_blur,
        astigmatism_blur_arcsec: astigmatism_blur,
        light_grasp: (diameter / 7.0).powi(2),
        sparrow_arcsec: 114.0 / diameter,
        rayleigh_arcsec: 1.22 * 550e-9 / (diameter * 1e-3) * arcsec,
        dawes_arcsec: 116.0 / diameter,
        min_magnification,
        min_eyepiece_mm: system_fl / min_magnification,
        max_magnification,
        max_eyepiece_mm: system_fl / max_magnification,
    })
}

fn finite_ratio(numerator: f64, denominator: f64) -> Option<f64> {
    if denominator.abs() < 1e-9 {
        None
    } else {
        let value = numerator / denominator;
        value.is_finite().then_some(value)
    }
}

/// Conics that leave third-order spherical aberration at zero.
fn conics(kind: DesignKind, magnification: f64, eta: f64) -> Result<(f64, f64), DesignError> {
    let separation_ratio = (magnification - eta) / (magnification + 1.0);
    let prime_focus_ratio = 1.0 - separation_ratio;
    let alpha = ((magnification + 1.0) / (magnification - 1.0)).powi(2);
    let m3 = magnification.powi(3);
    let beta = (magnification - 1.0).powi(3) * prime_focus_ratio / m3;
    let gamma = (magnification - 1.0).powi(3) * separation_ratio / m3;
    if beta.abs() < 1e-15 || gamma.abs() < 1e-15 {
        return Err(DesignError::Figure);
    }
    let delta = 2.0 / (magnification * magnification);
    let pair = match kind {
        DesignKind::Classical => (-1.0, -alpha),
        DesignKind::RitcheyChretien => (-(1.0 + beta * delta / gamma), -(alpha + delta / gamma)),
        DesignKind::DallKirkham => (alpha * beta - 1.0, 0.0),
        DesignKind::PressmanCamichel => (0.0, 1.0 / beta - alpha),
    };
    if !pair.0.is_finite() || !pair.1.is_finite() {
        return Err(DesignError::Figure);
    }
    Ok(pair)
}

fn schwarzschild(
    magnification: f64,
    separation_ratio: f64,
    prime_focus_ratio: f64,
    alpha: f64,
    secondary_conic: f64,
) -> (f64, f64) {
    let extra = secondary_conic + alpha;
    let m2 = magnification * magnification;
    let m3 = magnification * m2;
    let b_cass = 2.0 / m2 + extra * (magnification - 1.0).powi(3) * separation_ratio / m3;
    let c_cass = 4.0 * (magnification - separation_ratio) / (m2 * prime_focus_ratio)
        - extra * (magnification - 1.0).powi(3) * separation_ratio * separation_ratio
            / (m3 * prime_focus_ratio);
    (b_cass * m2 / 4.0, c_cass * magnification / 4.0)
}

/// Third-order spherical aberration in the same Seidel normalisation.
/// Zero for every design this module builds.
#[cfg(test)]
fn spherical_aberration(magnification: f64, eta: f64, primary: f64, secondary: f64) -> f64 {
    let separation_ratio = (magnification - eta) / (magnification + 1.0);
    let prime_focus_ratio = 1.0 - separation_ratio;
    let alpha = ((magnification + 1.0) / (magnification - 1.0)).powi(2);
    let beta = (magnification - 1.0).powi(3) * prime_focus_ratio / magnification.powi(3);
    1.0 + primary - (secondary + alpha) * beta
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(actual: f64, expected: f64, tol: f64) {
        let delta = (actual - expected).abs();
        assert!(
            delta <= tol,
            "{actual} differs from {expected} by {delta}, tolerance {tol}"
        );
    }

    fn classical(f1: f64, system: f64, back: f64, full_field: f64, diameter: f64) -> Design {
        compute(&DesignInput {
            kind: DesignKind::Classical,
            primary_diameter_mm: diameter,
            primary_focal_length_mm: f1,
            system_focal_length_mm: system,
            magnification: system / f1,
            driver: FocalDriver::SystemFocalLength,
            back_focal_mm: back,
            full_field_deg: full_field,
        })
        .unwrap()
    }

    #[test]
    fn published_classical_f4() {
        // 200 mm f/4, 3000 mm system, 200 mm back focus, 0.6° full field.
        let design = classical(800.0, 3000.0, 200.0, 0.6, 200.0);
        close(design.primary_conic, -1.0, 1e-12);
        close(design.primary_sagitta_mm, 3.125, 1e-9);
        close(design.secondary_min_diameter_mm, 52.6316, 5e-4);
        close(design.secondary_diameter_mm, 58.8045, 5e-4);
        close(design.secondary_radius_mm, 574.1627, 5e-4);
        close(design.secondary_conic, -2.9835, 5e-4);
        close(design.magnification, 3.75, 1e-12);
        close(design.system_focal_length_mm, 3000.0, 1e-9);
        close(design.linear_obstruction * 100.0, 29.4023, 5e-4);
        close(design.area_obstruction * 100.0, 8.6449, 5e-4);
        close(design.secondary_to_focus_mm, 789.4737, 5e-4);
        close(design.secondary_to_prime_focus_mm, 210.5263, 5e-4);
        close(design.mirror_separation_mm, 589.4737, 5e-4);
        close(design.schwarzschild_coma, 0.5, 1e-12);
        close(design.schwarzschild_astigmatism, 3.0533, 5e-4);
        close(design.schwarzschild_petzval, -6.7, 5e-4);
        close(design.field_curvature, -12.8067, 5e-4);
        close(design.coma_blur_arcsec, 0.9, 5e-4);
        close(design.astigmatism_blur_arcsec, 0.5755, 5e-4);
        close(design.field_radius_mm.unwrap(), -234.2530, 5e-4);
        close(design.light_grasp, 816.3, 0.05);
        close(design.sparrow_arcsec, 0.57, 0.005);
        close(design.rayleigh_arcsec, 0.69, 0.005);
        close(design.dawes_arcsec, 0.58, 0.005);
        close(design.min_magnification, 28.6, 0.05);
        close(design.min_eyepiece_mm, 105.0, 0.05);
        close(design.max_magnification, 400.0, 1e-9);
        close(design.max_eyepiece_mm, 7.5, 1e-9);
        // The older program printed half of this depth.
        assert!(design.secondary_sagitta_mm > 0.74 && design.secondary_sagitta_mm < 0.76);

        let secondary = secondary_for_field(&design.input).unwrap();
        close(secondary, design.secondary_diameter_mm, 1e-9);
        let field = field_for_secondary(&design.input, secondary).unwrap();
        close(field, design.input.full_field_deg, 1e-9);
    }

    #[test]
    fn published_classical_f4_8() {
        let design = classical(960.0, 2400.0, 200.0, 0.27, 200.0);
        close(design.primary_sagitta_mm, 2.6042, 5e-4);
        close(design.secondary_min_diameter_mm, 69.0476, 5e-4);
        close(design.secondary_diameter_mm, 72.0097, 5e-4);
        close(design.secondary_radius_mm, 1104.7619, 5e-4);
        close(design.secondary_conic, -5.4444, 5e-4);
        close(design.magnification, 2.5, 1e-12);
        close(design.linear_obstruction * 100.0, 36.0048, 5e-4);
        close(design.area_obstruction * 100.0, 12.9635, 5e-4);
        close(design.secondary_to_focus_mm, 828.5714, 5e-4);
        close(design.secondary_to_prime_focus_mm, 331.4286, 5e-4);
        close(design.mirror_separation_mm, 628.5714, 5e-4);
        close(design.schwarzschild_coma, 0.5, 1e-12);
        close(design.schwarzschild_astigmatism, 2.1379, 5e-4);
        close(design.schwarzschild_petzval, -1.8448, 5e-4);
        close(design.field_curvature, -6.1207, 5e-4);
        close(design.coma_blur_arcsec, 0.6328, 5e-4);
        close(design.astigmatism_blur_arcsec, 0.1020, 5e-4);
        close(design.field_radius_mm.unwrap(), -392.1127, 5e-4);
    }

    #[test]
    fn published_ritchey_chretien() {
        let design = compute(&DesignInput {
            kind: DesignKind::RitcheyChretien,
            primary_diameter_mm: 400.0,
            primary_focal_length_mm: 1000.0,
            system_focal_length_mm: 3200.0,
            magnification: 3.2,
            driver: FocalDriver::SystemFocalLength,
            back_focal_mm: 254.0,
            full_field_deg: 0.25,
        })
        .unwrap();
        close(design.primary_conic, -1.0831, 5e-4);
        close(design.primary_sagitta_mm, 10.0, 0.01);
        close(design.secondary_min_diameter_mm, 119.4286, 5e-4);
        close(design.secondary_diameter_mm, 122.4891, 5e-4);
        close(design.secondary_radius_mm, 868.5714, 5e-4);
        close(design.secondary_conic, -4.5015, 5e-4);
        close(design.linear_obstruction * 100.0, 30.6223, 5e-4);
        close(design.area_obstruction * 100.0, 9.3772, 5e-4);
        close(design.secondary_to_focus_mm, 955.4286, 5e-4);
        close(design.secondary_to_prime_focus_mm, 298.5714, 5e-4);
        close(design.mirror_separation_mm, 701.4286, 5e-4);
        close(design.schwarzschild_coma, 0.0, 1e-9);
        close(design.schwarzschild_astigmatism, 2.9822, 5e-4);
        close(design.schwarzschild_petzval, -4.1684, 5e-4);
        close(design.field_curvature, -10.1328, 5e-4);
        close(design.coma_blur_arcsec, 0.0, 1e-9);
        close(design.astigmatism_blur_arcsec, 0.1830, 5e-4);
        close(design.field_radius_mm.unwrap(), -315.8050, 5e-4);
        close(design.sparrow_arcsec, 0.285, 0.001);
        close(design.dawes_arcsec, 0.29, 0.001);
    }

    #[test]
    fn every_design_is_corrected_for_spherical_aberration() {
        let eta = 200.0 / 800.0;
        let magnification = 3.75;
        for kind in DesignKind::ALL {
            let (primary, secondary) = conics(kind, magnification, eta).unwrap();
            let spherical = spherical_aberration(magnification, eta, primary, secondary);
            close(spherical, 0.0, 1e-9);
            let design = compute(&DesignInput {
                kind,
                ..DesignInput::default()
            })
            .unwrap();
            match kind {
                DesignKind::Classical => {
                    close(design.primary_conic, -1.0, 1e-12);
                    assert!(design.secondary_conic < -1.0);
                    close(design.schwarzschild_coma, 0.5, 1e-12);
                }
                DesignKind::RitcheyChretien => {
                    assert!(design.primary_conic < -1.0);
                    close(design.schwarzschild_coma, 0.0, 1e-9);
                }
                DesignKind::DallKirkham => {
                    close(design.secondary_conic, 0.0, 1e-12);
                    assert!(design.primary_conic > -1.0 && design.primary_conic < 0.0);
                    assert!(design.schwarzschild_coma > 0.5);
                }
                DesignKind::PressmanCamichel => {
                    close(design.primary_conic, 0.0, 1e-12);
                    assert!(design.secondary_conic > 0.0);
                    assert!(design.schwarzschild_coma > 0.5);
                }
            }
        }
    }

    #[test]
    fn zero_field_uses_the_minimum_secondary() {
        let design = classical(800.0, 3000.0, 200.0, 0.0, 200.0);
        close(
            design.secondary_diameter_mm,
            design.secondary_min_diameter_mm,
            1e-9,
        );
        close(design.coma_blur_arcsec, 0.0, 1e-12);
        close(design.astigmatism_blur_arcsec, 0.0, 1e-12);
    }

    #[test]
    fn magnification_driver_matches_focal_length_driver() {
        let by_length = classical(800.0, 3000.0, 200.0, 0.6, 200.0);
        let by_power = compute(&DesignInput {
            driver: FocalDriver::Magnification,
            magnification: 3.75,
            system_focal_length_mm: 1.0,
            ..DesignInput::default()
        })
        .unwrap();
        close(
            by_power.system_focal_length_mm,
            by_length.system_focal_length_mm,
            1e-9,
        );
        close(by_power.secondary_conic, by_length.secondary_conic, 1e-12);
        close(
            by_power.mirror_separation_mm,
            by_length.mirror_separation_mm,
            1e-9,
        );
    }

    #[test]
    fn rejects_impossible_geometry() {
        let mut input = DesignInput::default();
        input.system_focal_length_mm = 700.0;
        assert!(matches!(compute(&input), Err(DesignError::Magnification)));

        input = DesignInput::default();
        input.back_focal_mm = 4000.0;
        assert!(matches!(
            compute(&input),
            Err(DesignError::BackFocusTooLong)
        ));

        input = DesignInput::default();
        input.full_field_deg = 40.0;
        assert!(matches!(
            compute(&input),
            Err(DesignError::SecondaryTooLarge { .. })
        ));
    }
}
