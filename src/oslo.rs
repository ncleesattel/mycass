//! Reading OSLO `.len` files back into design inputs.
//!
//! Only two-mirror Cassegrains in the layout that mycass and myCassegrain
//! write are understood: an entrance surface, a reflecting primary, a
//! reflecting secondary, and air out to the image.

use crate::optics::{self, DesignInput, DesignKind, FocalDriver};

/// OSLO files are often ISO-8859-1. Fall back to that when the bytes are not UTF-8.
pub fn decode(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

#[derive(Default, Debug)]
struct Surface {
    reflect: bool,
    radius: Option<f64>,
    thickness: Option<f64>,
    conic: f64,
}

pub fn parse_len(text: &str) -> Result<DesignInput, String> {
    let mut efl = None;
    let mut beam = None;
    let mut semi_field = None;
    let mut surfaces = vec![Surface::default()];

    for raw in text.lines() {
        let line = match raw.find("//") {
            Some(at) => &raw[..at],
            None => raw,
        };
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some(&key) = words.first() else {
            continue;
        };
        let number = |index: usize| words.get(index).and_then(|w| w.parse::<f64>().ok());
        let current = surfaces.last_mut().unwrap();
        match key.to_ascii_uppercase().as_str() {
            "LEN" => {
                // LEN NEW "name with spaces" efl surfaces
                if let Some(end) = line.rfind('"') {
                    efl = line[end + 1..]
                        .split_whitespace()
                        .next()
                        .and_then(|w| w.parse().ok());
                }
            }
            "EBR" => beam = number(1),
            "ANG" => semi_field = number(1),
            "NXT" => surfaces.push(Surface::default()),
            "RFH" | "RFL" => current.reflect = true,
            "RD" => current.radius = number(1),
            "CV" => current.radius = number(1).filter(|c| *c != 0.0).map(|c| 1.0 / c),
            "TH" => current.thickness = number(1),
            "CC" => current.conic = number(1).unwrap_or(0.0),
            "END" => break,
            _ => {}
        }
    }

    let mirrors: Vec<usize> = (0..surfaces.len())
        .filter(|&i| surfaces[i].reflect)
        .collect();
    if mirrors.len() != 2 {
        return Err(format!(
            "Expected two mirrors in the lens file, found {}.",
            mirrors.len()
        ));
    }
    let (p, s) = (mirrors[0], mirrors[1]);
    let primary = &surfaces[p];
    let secondary = &surfaces[s];

    let beam = beam.ok_or("The lens file has no entrance beam radius (EBR).")?;
    let primary_radius = primary
        .radius
        .map(f64::abs)
        .ok_or("The primary has no radius.")?;
    let separation = primary
        .thickness
        .or_else(|| p.checked_sub(1).and_then(|i| surfaces[i].thickness))
        .map(f64::abs)
        .ok_or("The lens file has no mirror separation.")?;
    // Everything after the secondary up to the image, measured from the primary vertex.
    let back: f64 = surfaces[s + 1..surfaces.len().saturating_sub(1)]
        .iter()
        .filter_map(|surface| surface.thickness)
        .sum();

    let f1 = primary_radius / 2.0;
    let to_prime = f1 - separation;
    let magnification = if to_prime > 0.0 {
        (separation + back) / to_prime
    } else {
        f64::NAN
    };
    let system_fl = if magnification.is_finite() && magnification > 1.0 {
        magnification * f1
    } else {
        efl.map(f64::abs)
            .ok_or("Could not work out the system focal length.")?
    };

    let mut input = DesignInput {
        kind: DesignKind::Classical,
        primary_diameter_mm: 2.0 * beam,
        primary_focal_length_mm: f1,
        system_focal_length_mm: system_fl,
        magnification: system_fl / f1,
        driver: FocalDriver::SystemFocalLength,
        back_focal_mm: back,
        full_field_deg: 2.0 * semi_field.unwrap_or(0.0).abs(),
    };
    input.kind = closest_kind(&input, primary.conic, secondary.conic);
    optics::sync_driver(&mut input);
    Ok(input)
}

/// The design whose conics best match the file.
fn closest_kind(input: &DesignInput, primary_conic: f64, secondary_conic: f64) -> DesignKind {
    DesignKind::ALL
        .into_iter()
        .filter_map(|kind| {
            let design = optics::compute(&DesignInput {
                kind,
                ..input.clone()
            })
            .ok()?;
            let miss = (design.primary_conic - primary_conic).abs()
                + (design.secondary_conic - secondary_conic).abs();
            Some((kind, miss))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(kind, _)| kind)
        .unwrap_or(DesignKind::Classical)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::optics::compute;
    use crate::report::oslo_len;

    const RC10: &[u8] = b"// OSLO 6.3\r\n\
LEN NEW \"250.0mm Ritchey-Chr\xe9tien\" 2000.0 5\r\n\
EBR    125.0000\r\n\
ANG  0.3750\r\n\
DES  \"Otterstedt\"\r\n\
UNI  1.0\r\n\
SNO1 \"Ritchey-Chr\xe9tien\"\r\n\
// SRF 0\r\n\
AIR \r\n\
TH   2.032e+20\r\n\
AP  1.4186266635e+18\r\n\
NXT  // SRF 1\r\n\
AIR \r\n\
TH   463.6364\r\n\
APN  1\r\n\
AY1 A -50.7618\r\n\
NXT  // SRF 2\r\n\
RFH \r\n\
TCE  0.0\r\n\
RD   -1500.0000\r\n\
TH   -463.6364\r\n\
AST \r\n\
CC   -1.1737\r\n\
NXT  // SRF 3\r\n\
RFH \r\n\
RD   -916.3636\r\n\
PK THM  -1 0.0\r\n\
CC   -6.7035\r\n\
NXT  // SRF 4\r\n\
AIR \r\n\
TH   300.0000\r\n\
PY   0.0\r\n\
NXT  // SRF 5\r\n\
AIR \r\n\
TH   0\r\n\
WV 0.58756 0.48613 0.65627\r\n\
END  5\r\n\
DLRS 3\r\n";

    fn close(actual: f64, expected: f64, tol: f64) {
        assert!(
            (actual - expected).abs() <= tol,
            "{actual} differs from {expected}"
        );
    }

    #[test]
    fn reads_a_mycassegrain_file() {
        let input = parse_len(&decode(RC10)).unwrap();
        assert_eq!(input.kind, DesignKind::RitcheyChretien);
        close(input.primary_diameter_mm, 250.0, 1e-9);
        close(input.primary_focal_length_mm, 750.0, 1e-9);
        close(input.system_focal_length_mm, 2000.0, 1e-3);
        close(input.back_focal_mm, 300.0, 1e-9);
        close(input.full_field_deg, 0.75, 1e-9);
        let design = compute(&input).unwrap();
        close(design.primary_conic, -1.1737, 1e-3);
        close(design.secondary_conic, -6.7035, 1e-3);
        close(design.secondary_radius_mm, 916.3636, 1e-3);
    }

    #[test]
    fn round_trips_every_export() {
        for kind in DesignKind::ALL {
            let original = compute(&DesignInput {
                kind,
                ..DesignInput::default()
            })
            .unwrap();
            let input = parse_len(&oslo_len(&original, None)).unwrap();
            assert_eq!(input.kind, kind);
            close(input.primary_diameter_mm, 200.0, 1e-9);
            close(input.primary_focal_length_mm, 800.0, 1e-9);
            close(input.system_focal_length_mm, 3000.0, 0.05);
            close(input.back_focal_mm, 200.0, 1e-9);
            close(input.full_field_deg, 0.6, 1e-9);
        }
    }
}
