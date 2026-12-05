//! A small PDF writer for the session report.
//!
//! Text uses the built-in Helvetica font. Star images are gray bitmaps,
//! compressed, with the same display stretch as the window.

use std::path::Path;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use std::io::Write;

use crate::star::StarImage;

pub struct Picture {
    pub caption: String,
    pub image: StarImage,
}

pub fn write(path: &Path, title: &str, body: &str, pictures: &[Picture]) -> Result<(), String> {
    let bytes = document(title, body, pictures)?;
    std::fs::write(path, bytes).map_err(|error| format!("Could not write the PDF: {error}"))
}

fn document(title: &str, body: &str, pictures: &[Picture]) -> Result<Vec<u8>, String> {
    let mut pages: Vec<(String, Vec<(String, Vec<u8>, usize)>)> = Vec::new();
    let mut text = String::new();
    let mut y = 780.0;
    let push_page = |pages: &mut Vec<_>, text: &mut String| {
        if !text.is_empty() {
            pages.push((std::mem::take(text), Vec::new()));
        }
    };
    for line in wrapped(title, 70) {
        text.push_str(&draw_line(&line, 16.0, 48.0, y));
        y -= 22.0;
    }
    y -= 6.0;
    for raw in body.lines() {
        let rows = if raw.is_empty() {
            vec![String::new()]
        } else {
            wrapped(raw, 95)
        };
        for line in rows {
            if y < 56.0 {
                push_page(&mut pages, &mut text);
                y = 780.0;
            }
            text.push_str(&draw_line(&line, 9.0, 48.0, y));
            y -= 12.0;
        }
    }
    push_page(&mut pages, &mut text);

    if !pictures.is_empty() {
        let mut commands = String::new();
        let mut images = Vec::new();
        let slot = 150.0;
        for (i, picture) in pictures.iter().enumerate() {
            let x = 48.0 + i as f64 * (slot + 16.0);
            let name = format!("Im{i}");
            commands.push_str(&format!("q\n{slot} 0 0 {slot} {x} 560 cm\n/{name} Do\nQ\n"));
            commands.push_str(&draw_line(&picture.caption, 9.0, x, 540.0));
            images.push((name, gray(&picture.image)?, picture.image.size));
        }
        pages.push((commands, images));
    }
    if pages.is_empty() {
        pages.push((String::new(), Vec::new()));
    }

    let mut objects: Vec<Vec<u8>> = Vec::new();
    let reserve = |objects: &mut Vec<Vec<u8>>| {
        objects.push(Vec::new());
        objects.len()
    };
    let catalog_id = reserve(&mut objects);
    let pages_id = reserve(&mut objects);
    let font_id = reserve(&mut objects);
    objects[font_id - 1] = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec();

    let mut page_ids = Vec::new();
    for (commands, images) in &pages {
        let content_id = reserve(&mut objects);
        let stream = commands.as_bytes();
        objects[content_id - 1] = stream_object(stream, false)?;
        let mut image_ids = Vec::new();
        for (_, pixels, size) in images {
            let image_id = reserve(&mut objects);
            objects[image_id - 1] = image_object(*size, pixels)?;
            image_ids.push(image_id);
        }
        let page_id = reserve(&mut objects);
        let mut xobjects = String::new();
        for ((name, _, _), id) in images.iter().zip(&image_ids) {
            xobjects.push_str(&format!("/{name} {id} 0 R "));
        }
        let page = format!(
            "<< /Type /Page /Parent {pages_id} 0 R /MediaBox [0 0 595 842] \
             /Resources << /Font << /F1 {font_id} 0 R >> /XObject << {xobjects} >> >> \
             /Contents {content_id} 0 R >>"
        );
        objects[page_id - 1] = page.into_bytes();
        page_ids.push(page_id);
    }
    let kids: String = page_ids.iter().map(|id| format!("{id} 0 R ")).collect();
    objects[pages_id - 1] = format!(
        "<< /Type /Pages /Count {} /Kids [{kids}] >>",
        page_ids.len()
    )
    .into_bytes();
    objects[catalog_id - 1] = format!("<< /Type /Catalog /Pages {pages_id} 0 R >>").into_bytes();

    let mut out = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n");
    let mut offsets = vec![0];
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        let header = format!("{} 0 obj\n", i + 1);
        out.extend_from_slice(header.as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    let xref_text = format!("xref\n0 {}\n", objects.len() + 1);
    out.extend_from_slice(xref_text.as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for offset in offsets.iter().skip(1) {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    let trailer = format!(
        "trailer\n<< /Size {} /Root {catalog_id} 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        objects.len() + 1
    );
    out.extend_from_slice(trailer.as_bytes());
    Ok(out)
}

fn draw_line(text: &str, size: f64, x: f64, y: f64) -> String {
    format!(
        "BT /F1 {size} Tf {x} {y} Td {text} Tj ET\n",
        text = pdf_string(text)
    )
}

fn wrapped(text: &str, width: usize) -> Vec<String> {
    if text.chars().count() <= width {
        return vec![text.to_string()];
    }
    let mut lines = Vec::new();
    let mut rest = text;
    while rest.chars().count() > width {
        let mut end = width;
        let prefix: String = rest.chars().take(width).collect();
        if let Some(space) = prefix.rfind(' ') {
            if space > width / 2 {
                end = space;
            }
        }
        let (head, tail) = split_at_chars(rest, end);
        lines.push(head.trim_end().to_string());
        rest = tail.trim_start();
    }
    if !rest.is_empty() {
        lines.push(rest.to_string());
    }
    lines
}

fn split_at_chars(text: &str, count: usize) -> (String, &str) {
    let mut end = text.len();
    for (i, (byte, _)) in text.char_indices().enumerate() {
        if i == count {
            end = byte;
            break;
        }
    }
    let (head, tail) = text.split_at(end);
    (head.to_string(), tail)
}

/// A PDF literal string in WinAnsi, with characters Helvetica does not have
/// written out in ASCII.
fn pdf_string(text: &str) -> String {
    let mut out = String::from("(");
    for ch in text.chars() {
        match ch {
            '(' | ')' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            'µ' => out.push_str("\\265"),
            '°' => out.push_str("\\260"),
            '±' => out.push_str("\\261"),
            '×' => out.push_str("x"),
            '·' => out.push_str("\\267"),
            '–' | '—' => out.push('-'),
            'λ' => out.push_str("lambda"),
            '′' => out.push('\''),
            c if (c as u32) < 128 => out.push(c),
            _ => out.push('?'),
        }
    }
    out.push(')');
    out
}

fn gray(image: &StarImage) -> Result<Vec<u8>, String> {
    let mut pixels = Vec::with_capacity(image.intensity.len());
    for &value in &image.intensity {
        let stretched = value.clamp(0.0, 1.0).powf(1.0 / 2.2);
        pixels.push((stretched * 255.0).round() as u8);
    }
    deflate(&pixels)
}

fn image_object(size: usize, pixels: &[u8]) -> Result<Vec<u8>, String> {
    let mut object = format!(
        "<< /Type /XObject /Subtype /Image /Width {size} /Height {size} \
         /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
        pixels.len()
    )
    .into_bytes();
    object.extend_from_slice(pixels);
    object.extend_from_slice(b"\nendstream");
    Ok(object)
}

fn stream_object(data: &[u8], _compress: bool) -> Result<Vec<u8>, String> {
    let mut object = format!("<< /Length {} >>\nstream\n", data.len()).into_bytes();
    object.extend_from_slice(data);
    object.extend_from_slice(b"\nendstream");
    Ok(object)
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

    #[test]
    fn a_report_is_a_pdf_with_the_title_and_the_picture() {
        let image = StarImage {
            size: 2,
            pixel_um: 1.0,
            intensity: vec![0.0, 1.0, 0.25, 0.5],
        };
        let bytes = document(
            "mycass report",
            "Primary\nDiameter 200 mm",
            &[Picture {
                caption: "best focus".to_string(),
                image,
            }],
        )
        .unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.starts_with("%PDF-1.4"));
        assert!(text.contains("mycass report"));
        assert!(text.contains("/Subtype /Image"));
        assert!(text.contains("%%EOF"));
    }
}
