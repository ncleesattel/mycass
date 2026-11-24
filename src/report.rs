//! Plain-text prescription and an OSLO lens file.

use std::fmt::Write as _;

use crate::optics::Design;

pub fn report(design: &Design) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{}", design.input.kind.label());
    let _ = writeln!(out);

    section(&mut out, "Primary");
    row(
        &mut out,
        "Diameter",
        format!("{:.4} mm", design.input.primary_diameter_mm),
    );
    row(
        &mut out,
        "Focal length",
        format!(
            "{:.4} mm (f/{:.2})",
            design.input.primary_focal_length_mm, design.primary_focal_ratio
        ),
    );
    row(
        &mut out,
        "Radius of curvature",
        format!("{:.4} mm", design.primary_radius_mm),
    );
    row(
        &mut out,
        "Conic constant",
        format!(
            "{:.4}  {}",
            design.primary_conic,
            design.primary_conic_name()
        ),
    );
    row(
        &mut out,
        "Sagitta",
        format!("{:.4} mm", design.primary_sagitta_mm),
    );

    section(&mut out, "Secondary");
    row(
        &mut out,
        "Minimum diameter",
        format!("{:.4} mm", design.secondary_min_diameter_mm),
    );
    row(
        &mut out,
        "Diameter",
        format!("{:.4} mm", design.secondary_diameter_mm),
    );
    row(
        &mut out,
        "Radius of curvature",
        format!("{:.4} mm", design.secondary_radius_mm),
    );
    row(
        &mut out,
        "Magnification",
        format!("{:.4}", design.magnification),
    );
    row(
        &mut out,
        "Conic constant",
        format!(
            "{:.4}  {}",
            design.secondary_conic,
            design.secondary_conic_name()
        ),
    );
    row(
        &mut out,
        "Sagitta",
        format!("{:.4} mm", design.secondary_sagitta_mm),
    );

    section(&mut out, "System");
    row(
        &mut out,
        "Focal length",
        format!(
            "{:.4} mm (f/{:.2})",
            design.system_focal_length_mm, design.system_focal_ratio
        ),
    );
    row(
        &mut out,
        "Back focal length",
        format!("{:.4} mm", design.input.back_focal_mm),
    );
    row(
        &mut out,
        "Linear obstruction",
        format!("{:.4} %", design.linear_obstruction * 100.0),
    );
    row(
        &mut out,
        "Obstructed area",
        format!("{:.4} %", design.area_obstruction * 100.0),
    );
    row(
        &mut out,
        "Image diameter",
        format!(
            "{:.4} mm ({:.3}° full field)",
            design.image_diameter_mm, design.input.full_field_deg
        ),
    );

    section(&mut out, "Spacing");
    row(
        &mut out,
        "Secondary to system focus",
        format!("{:.4} mm", design.secondary_to_focus_mm),
    );
    row(
        &mut out,
        "Secondary to prime focus",
        format!("{:.4} mm", design.secondary_to_prime_focus_mm),
    );
    row(
        &mut out,
        "Secondary to primary",
        format!("{:.4} mm", design.mirror_separation_mm),
    );

    section(&mut out, "Third order");
    row(
        &mut out,
        "Coma",
        format!("{:.4}", design.schwarzschild_coma),
    );
    row(
        &mut out,
        "Astigmatism",
        format!("{:.4}", design.schwarzschild_astigmatism),
    );
    row(
        &mut out,
        "Petzval",
        format!("{:.4}", design.schwarzschild_petzval),
    );
    row(
        &mut out,
        "Median field curvature",
        format!("{:.4}", design.field_curvature),
    );
    row(
        &mut out,
        "Coma blur at field edge",
        format!("{:.4} arcsec", design.coma_blur_arcsec),
    );
    row(
        &mut out,
        "Astigmatism blur at field edge",
        format!("{:.4} arcsec", design.astigmatism_blur_arcsec),
    );
    row(
        &mut out,
        "Median field radius",
        radius_line(design.field_radius_mm),
    );
    row(
        &mut out,
        "Petzval radius",
        radius_line(design.petzval_radius_mm),
    );

    section(&mut out, "Performance");
    row(
        &mut out,
        "Light grasp vs 7 mm pupil",
        format!("{:.1}x", design.light_grasp),
    );
    row(
        &mut out,
        "Sparrow limit",
        format!("{:.2} arcsec", design.sparrow_arcsec),
    );
    row(
        &mut out,
        "Rayleigh limit at 550 nm",
        format!("{:.2} arcsec", design.rayleigh_arcsec),
    );
    row(
        &mut out,
        "Dawes limit",
        format!("{:.2} arcsec", design.dawes_arcsec),
    );
    row(
        &mut out,
        "Lowest power, 7 mm pupil",
        format!(
            "{:.1}x ({:.1} mm eyepiece)",
            design.min_magnification, design.min_eyepiece_mm
        ),
    );
    row(
        &mut out,
        "Highest power, 0.5 mm pupil",
        format!(
            "{:.1}x ({:.1} mm eyepiece)",
            design.max_magnification, design.max_eyepiece_mm
        ),
    );

    if design.linear_obstruction > 0.40 {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "Note: the secondary blocks {:.1}% of the aperture diameter.",
            design.linear_obstruction * 100.0
        );
    }

    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "Sagitta is the geometric depth of the conic at the edge of the figured diameter."
    );
    out
}

fn radius_line(radius_mm: Option<f64>) -> String {
    match radius_mm {
        None => "flat".to_string(),
        Some(radius) if radius < 0.0 => format!("{radius:.4} mm (toward the sky)"),
        Some(radius) => format!("{radius:.4} mm (toward the primary)"),
    }
}

fn section(out: &mut String, title: &str) {
    let _ = writeln!(out);
    let _ = writeln!(out, "{title}");
}

fn row(out: &mut String, label: &str, value: String) {
    let _ = writeln!(out, "{label:<32} {value}");
}

/// OSLO `.len` text in the surface order used for a Cassegrain.
///
/// Lengths are millimetres. `ANG` is the semi-field in degrees. Radii are
/// negative, which is OSLO's sign for these concave-toward-the-sky mirrors
/// with the beam coming back on itself.
pub fn oslo_len(design: &Design) -> String {
    let name = format!(
        "{:.1}mm {}",
        design.input.primary_diameter_mm,
        design.input.kind.label()
    );
    let beam = design.input.primary_diameter_mm / 2.0;
    let obscuration = design.secondary_diameter_mm / 2.0;
    let separation = design.mirror_separation_mm;
    format!(
        "\
// OSLO lens file written by mycass
// Lengths are millimetres. ANG is the semi-field in degrees.
LEN NEW \"{name}\" {efl:.4} 5
EBR {beam:.4}
ANG {ang:.4}
DES \"mycass\"
UNI 1.0
SNO1 \"{kind}\"
SNO2 \"Created by mycass\"
SNO3 \"Two-mirror Cassegrain prescription\"
// SRF 0
AIR
TH 2.032e+20
AP 1.4186266635e+18
NXT // SRF 1
AIR
TH {separation:.4}
APN 1
AY1 A {obscure_neg:.4}
AY2 A {obscuration:.4}
AX1 A {obscure_neg:.4}
AX2 A {obscuration:.4}
ATP A 1
AAC A 2
NXT // SRF 2
RFH
TCE 0.0
RD {primary_radius:.4}
TH {separation_back:.4}
AST
CC {primary_conic:.4}
NXT // SRF 3
RFH
RD {secondary_radius:.4}
PK THM -1 0.0
CC {secondary_conic:.4}
NXT // SRF 4
AIR
TH {back:.4}
PY 0.0
NXT // SRF 5
AIR
WV 0.58756 0.48613 0.65627
WW 1.0 1.0 1.0
END 5
DLRS 3
",
        efl = design.system_focal_length_mm,
        ang = design.semi_field_deg,
        kind = design.input.kind.label(),
        obscure_neg = -obscuration,
        primary_radius = -design.primary_radius_mm,
        separation_back = -separation,
        primary_conic = design.primary_conic,
        secondary_radius = -design.secondary_radius_mm,
        secondary_conic = design.secondary_conic,
        back = design.input.back_focal_mm,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::optics::{compute, DesignInput};

    #[test]
    fn report_and_oslo_match_the_published_classical() {
        let design = compute(&DesignInput::default()).unwrap();
        let text = report(&design);
        assert!(text.contains("Classical Cassegrain"));
        assert!(text.contains("574.1627 mm"));
        assert!(text.contains("-2.9835  hyperboloid"));
        assert!(text.contains("-1.0000  paraboloid"));
        assert!(text.contains("3.1250 mm"));
        assert!(text.contains("816.3x"));
        assert!(text.contains("105.0 mm eyepiece"));
        assert!(text.contains("toward the sky"));

        let len = oslo_len(&design);
        assert!(len.contains("LEN NEW \"200.0mm Classical Cassegrain\" 3000.0000 5"));
        assert!(len.contains("EBR 100.0000"));
        assert!(len.contains("ANG 0.3000"));
        assert!(len.contains("RD -1600.0000"));
        assert!(len.contains("RD -574.1627"));
        assert!(len.contains("CC -1.0000"));
        assert!(len.contains("CC -2.9835"));
        assert!(len.contains("TH 589.4737"));
        assert!(len.contains("TH -589.4737"));
        assert!(len.contains("TH 200.0000"));
        assert!(len.contains("AY2 A 29.4023"));
    }
}
