//! The session report, set in Typst.
//!
//! Typst gets a UTF-8 source, so names such as Ritchey-Chrétien keep their
//! accents. Star images and spot cells are PNG files beside that source.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use flate2::Compression;
use flate2::write::ZlibEncoder;

use crate::spot::SpotDiagram;
use crate::star::StarImage;

pub struct Stars {
    pub intra: StarImage,
    pub focus: StarImage,
    pub extra: StarImage,
    pub travel_mm: f64,
    pub focus_shift_mm: f64,
    pub pointing_arcsec: f64,
    pub rms_um: f64,
}

pub struct Comparison {
    pub title: String,
    pub stars: Result<Stars, String>,
    pub spots: Result<SpotDiagram, String>,
}

pub fn write(
    path: &Path,
    prescription: &str,
    preamble: &str,
    views: &[Comparison],
) -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!(
        "mycass-report-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("Could not prepare the report: {error}"))?;
    let result = write_in(&dir, path, prescription, preamble, views);
    let _ = std::fs::remove_dir_all(&dir);
    result
}

fn write_in(
    dir: &Path,
    path: &Path,
    prescription: &str,
    preamble: &str,
    views: &[Comparison],
) -> Result<(), String> {
    std::fs::write(dir.join("prescription.txt"), prescription)
        .map_err(|error| format!("Could not prepare the report: {error}"))?;
    let mut typ = String::new();
    typ.push_str(TEMPLATE);
    typ.push_str(&prose(preamble));
    typ.push('\n');
    for (index, view) in views.iter().enumerate() {
        typ.push_str(&view_markup(dir, index, view)?);
    }
    let source = dir.join("report.typ");
    std::fs::write(&source, typ)
        .map_err(|error| format!("Could not prepare the report: {error}"))?;
    compile(&source, path)
}

const TEMPLATE: &str = r#"#set page(paper: "a4", margin: 16mm)
#set text(size: 10.5pt)
#set par(justify: false, leading: 0.65em)
#set heading(numbering: none)

#let frame(path, caption) = align(center)[
  #image(path, width: 100%)
  #v(3pt)
  #text(size: 8pt, fill: luma(70))[#caption]
]

#align(center)[
  #text(size: 20pt, weight: "bold")[mycass]
  #v(1pt)
  #text(size: 11pt, fill: luma(90))[Optical report]
]

#v(8pt)
= Prescription
#block(
  width: 100%,
  fill: luma(248),
  inset: 10pt,
  radius: 3pt,
  stroke: 0.4pt + luma(210),
)[
  #text(size: 8.5pt, font: "Libertinus Serif")[#raw(read("prescription.txt"), block: true)]
]

#v(4pt)
"#;

fn view_markup(dir: &Path, index: usize, view: &Comparison) -> Result<String, String> {
    let mut out = format!("== {}\n\n", escape(&view.title));
    match &view.stars {
        Ok(stars) => {
            out.push_str(&format!(
                "{}\n\n",
                prose(&format!(
                    "Best focus shift {:+.4} mm. Pointing correction {:.2} arcsec. RMS spot at best focus {:.2} µm.",
                    stars.focus_shift_mm, stars.pointing_arcsec, stars.rms_um
                ))
            ));
            let travel = stars.travel_mm.abs();
            let frames = [
                (
                    "intra",
                    &stars.intra,
                    format!("intra-focal  −{travel:.2} mm"),
                ),
                ("focus", &stars.focus, "best focus".to_string()),
                (
                    "extra",
                    &stars.extra,
                    format!("extra-focal  +{travel:.2} mm"),
                ),
            ];
            out.push_str("#grid(columns: (1fr, 1fr, 1fr), gutter: 8pt,\n");
            for (name, image, caption) in frames {
                let file = format!("star-{index}-{name}.png");
                std::fs::write(dir.join(&file), star_png(image)?)
                    .map_err(|error| format!("Could not prepare the report: {error}"))?;
                out.push_str(&format!("  frame(\"{file}\", [{}]),\n", escape(&caption)));
            }
            out.push_str(")\n\n");
        }
        Err(error) => {
            out.push_str(&format!(
                "#text(fill: rgb(\"#9a3412\"))[{}]\n\n",
                escape(error)
            ));
        }
    }
    out.push_str("=== Spot diagram\n\n");
    match &view.spots {
        Ok(diagram) => out.push_str(&spot_markup(dir, index, diagram)?),
        Err(error) => out.push_str(&format!(
            "#text(fill: rgb(\"#9a3412\"))[{}]\n\n",
            escape(error)
        )),
    }
    out.push_str("#v(6pt)\n");
    Ok(out)
}

fn spot_markup(dir: &Path, index: usize, diagram: &SpotDiagram) -> Result<String, String> {
    let columns = if diagram.spots.len() > 1 { 3 } else { 1 };
    let reach = diagram
        .spots
        .iter()
        .map(|spot| spot.geo_um)
        .fold(diagram.airy_radius_um * 1.5, f64::max)
        .max(1.0);
    let mut cells: Vec<_> = diagram.spots.iter().collect();
    cells.sort_by_key(|spot| (spot.cell.1, spot.cell.0));
    let mut out = format!("#grid(columns: {columns}, gutter: 6pt,\n");
    let mut scale_fraction = 0.2;
    let cell_mm = if columns == 1 { 160.0 } else { 52.0 };
    for (cell_index, spot) in cells.iter().enumerate() {
        let (png, fraction) = cell_png(
            spot.points_um.as_slice(),
            diagram.airy_radius_um,
            reach,
            cell_mm,
        )?;
        scale_fraction = fraction;
        let file = format!("spot-{index}-{cell_index}.png");
        std::fs::write(dir.join(&file), png)
            .map_err(|error| format!("Could not prepare the report: {error}"))?;
        let caption = format!(
            "{:+.1}′, {:+.1}′    RMS {:.2} µm    GEO {:.2} µm",
            spot.field_arcmin.0, spot.field_arcmin.1, spot.rms_um, spot.geo_um
        );
        out.push_str(&format!(
            "  align(center)[\n    #image(\"{file}\", width: 100%)\n    #v(2pt)\n    #text(size: 7.5pt)[{}]\n  ],\n",
            escape(&caption)
        ));
    }
    out.push_str(")\n");
    let bar_um = nice_length(reach * 0.7);
    let bar = (bar_um * scale_fraction).clamp(4.0, 40.0);
    out.push_str(&format!(
        "#v(2pt)\n#align(center)[\n  #line(length: {bar:.2}mm, stroke: 0.9pt)\n  #h(4pt)\n  #text(size: 8pt)[{}]\n]\n",
        escape(&format!("{bar_um:.0} µm"))
    ));
    if let Some(warning) = &diagram.warning {
        out.push_str(&format!("\n#text(size: 9pt)[{}]\n", escape(warning)));
    }
    Ok(out)
}

fn prose(text: &str) -> String {
    let mut out = String::from("#text(size: 9.5pt)[\n");
    for (i, line) in text.lines().enumerate() {
        if i > 0 {
            out.push_str(" \\\n");
        }
        out.push_str(&escape(line));
    }
    out.push_str("\n]\n");
    out
}

fn escape(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '\\' | '#' | '$' | '[' | ']' | '*' | '_' | '`' | '@' | '<' | '>' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn compile(source: &Path, pdf: &Path) -> Result<(), String> {
    let output = Command::new(typst_command())
        .arg("compile")
        .arg(source)
        .arg(pdf)
        .output()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "Export PDF needs Typst. Install it from https://typst.app and make sure the typst command is on PATH.".to_string()
            } else {
                format!("Could not run typst: {error}")
            }
        })?;
    if output.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&output.stderr);
        Err(format!("Typst could not build the report:\n{err}"))
    }
}

fn typst_command() -> PathBuf {
    if let Ok(path) = std::env::var("TYPST") {
        return PathBuf::from(path);
    }
    PathBuf::from("typst")
}

fn star_png(image: &StarImage) -> Result<Vec<u8>, String> {
    let mut rgb = Vec::with_capacity(image.intensity.len() * 3);
    for &value in &image.intensity {
        let stretched = value.clamp(0.0, 1.0).powf(1.0 / 2.2);
        let byte = (stretched * 255.0).round() as u8;
        rgb.extend_from_slice(&[byte, byte, byte]);
    }
    encode_png(image.size as u32, image.size as u32, &rgb)
}

/// One spot on a dark square. The second value is how many millimetres of the
/// displayed cell one micrometre occupies, so the scale bar matches the dots.
fn cell_png(
    points: &[(f32, f32)],
    airy_um: f64,
    reach_um: f64,
    cell_mm: f64,
) -> Result<(Vec<u8>, f64), String> {
    let size = 280u32;
    let mut rgb = vec![24u8; (size * size * 3) as usize];
    let um_to_px = (size as f64 * 0.36) / reach_um;
    let centre = size as f64 / 2.0;
    stroke_circle(
        &mut rgb,
        size,
        centre,
        centre,
        airy_um * um_to_px,
        [126, 178, 214],
    );
    for &(x, y) in points {
        fill_circle(
            &mut rgb,
            size,
            centre + x as f64 * um_to_px,
            centre - y as f64 * um_to_px,
            1.6,
            [224, 176, 96],
        );
    }
    let png = encode_png(size, size, &rgb)?;
    let mm_per_px = cell_mm / size as f64;
    Ok((png, um_to_px * mm_per_px))
}

fn stroke_circle(rgb: &mut [u8], size: u32, cx: f64, cy: f64, radius: f64, color: [u8; 3]) {
    if radius < 0.5 {
        return;
    }
    let (x0, x1) = bounds(cx, radius + 1.0, size);
    let (y0, y1) = bounds(cy, radius + 1.0, size);
    for y in y0..y1 {
        for x in x0..x1 {
            let r = ((x as f64 - cx).powi(2) + (y as f64 - cy).powi(2)).sqrt();
            if (r - radius).abs() < 0.9 {
                put(rgb, size, x, y, color);
            }
        }
    }
}

fn fill_circle(rgb: &mut [u8], size: u32, cx: f64, cy: f64, radius: f64, color: [u8; 3]) {
    let (x0, x1) = bounds(cx, radius, size);
    let (y0, y1) = bounds(cy, radius, size);
    for y in y0..y1 {
        for x in x0..x1 {
            let r2 = (x as f64 - cx).powi(2) + (y as f64 - cy).powi(2);
            if r2 <= radius * radius {
                put(rgb, size, x, y, color);
            }
        }
    }
}

fn bounds(centre: f64, radius: f64, size: u32) -> (i32, i32) {
    let lo = (centre - radius).floor().max(0.0) as i32;
    let hi = (centre + radius).ceil().min(size as f64) as i32;
    (lo, hi)
}

fn put(rgb: &mut [u8], size: u32, x: i32, y: i32, color: [u8; 3]) {
    if x < 0 || y < 0 || x >= size as i32 || y >= size as i32 {
        return;
    }
    let i = ((y as u32 * size + x as u32) * 3) as usize;
    rgb[i..i + 3].copy_from_slice(&color);
}

fn nice_length(length: f64) -> f64 {
    if !length.is_finite() || length <= 0.0 {
        return 1.0;
    }
    let power = 10f64.powf(length.log10().floor());
    let mantissa = length / power;
    let step = if mantissa < 1.5 {
        1.0
    } else if mantissa < 3.5 {
        2.0
    } else if mantissa < 7.5 {
        5.0
    } else {
        10.0
    };
    step * power
}

fn encode_png(width: u32, height: u32, rgb: &[u8]) -> Result<Vec<u8>, String> {
    let mut raw = Vec::with_capacity((height * (width * 3 + 1)) as usize);
    for row in 0..height {
        raw.push(0);
        let start = (row * width * 3) as usize;
        raw.extend_from_slice(&rgb[start..start + (width * 3) as usize]);
    }
    let compressed = deflate(&raw)?;
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut png = vec![137, 80, 78, 71, 13, 10, 26, 10];
    png.extend(chunk(b"IHDR", &ihdr));
    png.extend(chunk(b"IDAT", &compressed));
    png.extend(chunk(b"IEND", &[]));
    Ok(png)
}

fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut body = kind.to_vec();
    body.extend_from_slice(data);
    let crc = crc32(&body);
    let mut out = (data.len() as u32).to_be_bytes().to_vec();
    out.extend(body);
    out.extend_from_slice(&crc.to_be_bytes());
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn deflate(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder
        .write_all(data)
        .map_err(|error| format!("Could not compress an image: {error}"))?;
    encoder
        .finish()
        .map_err(|error| format!("Could not compress an image: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spot::{FieldSpot, SpotDiagram};

    #[test]
    fn a_report_keeps_the_ritchey_chretien_accent() {
        let image = StarImage {
            size: 2,
            pixel_um: 1.0,
            intensity: vec![0.0, 1.0, 0.25, 0.5],
        };
        let stars = Stars {
            intra: image.clone(),
            focus: image.clone(),
            extra: image,
            travel_mm: 1.0,
            focus_shift_mm: 0.1,
            pointing_arcsec: 2.0,
            rms_um: 3.0,
        };
        let spots = SpotDiagram {
            spots: vec![FieldSpot {
                field_arcmin: (0.0, 0.0),
                cell: (0, 0),
                centroid_mm: (0.0, 0.0),
                points_um: vec![(0.0, 0.0), (1.0, -1.0)],
                rms_um: 1.5,
                geo_um: 2.0,
            }],
            sensor_shift_mm: 0.0,
            airy_radius_um: 5.0,
            warning: None,
        };
        let dir = std::env::temp_dir().join(format!("mycass-pdf-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pdf = dir.join("report.pdf");
        let prescription = "Ritchey-Chrétien\nDiameter 250 mm\n";
        write_in(
            &dir,
            &pdf,
            prescription,
            "Collimation at 550 nm.",
            &[Comparison {
                title: "Ideal mirrors".to_string(),
                stars: Ok(stars),
                spots: Ok(spots),
            }],
        )
        .unwrap();
        let source = std::fs::read_to_string(dir.join("report.typ")).unwrap();
        let saved = std::fs::read_to_string(dir.join("prescription.txt")).unwrap();
        assert!(saved.contains("Ritchey-Chrétien"));
        assert!(source.contains("Ideal mirrors"));
        assert!(source.contains("frame("));
        let bytes = std::fs::read(&pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
