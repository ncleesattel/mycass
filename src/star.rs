//! Intra- and extra-focal star images for a misaligned Cassegrain.
//!
//! The camera sits on the primary's axis, square to it. Best focus is the
//! plane of smallest RMS spot, and the star is re-pointed so its image lands
//! where the aligned telescope would put it, the way you re-centre a star
//! before judging the donut.

use rayon::prelude::*;
use rustfft::FftPlanner;
use rustfft::num_complex::Complex;

use crate::figure::PrimaryFigure;
use crate::flattener::Flattener;
use crate::optics::Design;
use crate::trace::{Misalignment, Ray, Stop, System, Vec3};

pub const STOPPED: &str = "stopped";

const ARCSEC: f64 = 180.0 / std::f64::consts::PI * 3600.0;
/// Pupil samples across the diameter for the images.
const GRID: usize = 360;
/// Pupil samples across the diameter for the aligned reference.
const COARSE_GRID: usize = 120;
const IMAGE_SIZE: usize = 200;
/// Field step used to measure the plate scale, in radians.
const NUDGE: f64 = 1e-4;
const MISS: &str = "The beam misses the secondary. Reduce the decenter, despace or tilt.";
const NO_FOCUS: &str = "Could not find a best focus for this misalignment.";
/// Pupil grid used to measure the wavefront slope before choosing the real grid.
const PROBE_GRID: usize = 64;
const MIN_DIFFRACTION_GRID: usize = 128;
const MAX_DIFFRACTION_GRID: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageModel {
    Geometric,
    Diffraction,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StarSettings {
    pub mis: Misalignment,
    /// Focuser travel either side of best focus.
    pub defocus_mm: f64,
    pub field_arcmin: (f64, f64),
    pub wavelength_nm: f64,
    pub model: ImageModel,
}

impl Default for StarSettings {
    fn default() -> Self {
        Self {
            mis: Misalignment::default(),
            defocus_mm: 1.0,
            field_arcmin: (0.0, 0.0),
            wavelength_nm: 550.0,
            model: ImageModel::Geometric,
        }
    }
}

/// A square image centred on the sensor centre. Row 0 is +y.
#[derive(Clone, Debug, PartialEq)]
pub struct StarImage {
    pub size: usize,
    pub pixel_um: f64,
    /// Linear intensity, peak 1.
    pub intensity: Vec<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StarResult {
    pub intra: StarImage,
    /// Best focus, on its own finer frame.
    pub focus: StarImage,
    pub extra: StarImage,
    /// Best focus relative to the aligned telescope. Negative is toward the secondary.
    pub focus_shift_mm: f64,
    /// How far the star had to be re-pointed to bring it back to the sensor centre.
    pub pointing_shift_arcsec: f64,
    /// Centre of the secondary's shadow relative to the outer edge, extra-focal.
    pub shadow_offset_um: (f64, f64),
    pub rms_spot_um: f64,
    pub warning: Option<String>,
}

pub fn simulate(
    design: &Design,
    settings: &StarSettings,
    flattener: Option<&Flattener>,
    figure: Option<&PrimaryFigure>,
    spider_mm: f64,
    stop: &Stop,
) -> Result<StarResult, String> {
    if !settings.defocus_mm.is_finite() {
        return Err("The focuser travel must be a number.".to_string());
    }
    if !settings.wavelength_nm.is_finite() || settings.wavelength_nm <= 0.0 {
        return Err("The wavelength must be positive.".to_string());
    }
    let arcmin = std::f64::consts::PI / (180.0 * 60.0);
    let field0 = (
        settings.field_arcmin.0 * arcmin,
        settings.field_arcmin.1 * arcmin,
    );

    let build = |mis: &Misalignment| {
        let system = System::from_design(design, mis);
        let system = match figure {
            Some(sag) => system.with_primary_figure(sag.clone()),
            None => system,
        };
        let system = if spider_mm > 0.0 {
            system.with_spider(spider_mm)
        } else {
            system
        };
        match flattener {
            Some(f) => system.with_flattener(f, settings.wavelength_nm),
            None => system,
        }
    };
    let aligned = build(&Misalignment::default());
    let z_ref = aligned.nominal_focus_z_mm;
    let coarse = pupil_samples(aligned.aperture_radius_mm, COARSE_GRID, 2);
    if stop.is_stopped() {
        return Err(STOPPED.to_string());
    }
    let reference = trace_beam(&aligned, &coarse, field0, stop);
    let reference_focus =
        best_focus(&reference, z_ref).ok_or("The aligned design does not focus this star.")?;
    let target = reference_focus.centroid;
    let nudged = trace_beam(&aligned, &coarse, (field0.0 + NUDGE, field0.1), stop);
    let plate = centroid_at(&nudged, reference_focus.z)
        .map(|c| (c.0 - target.0) / NUDGE)
        .filter(|scale| scale.abs() > 1e-6)
        .ok_or("Could not measure the plate scale.")?;

    let system = build(&settings.mis);
    let pupil = pupil_samples(system.aperture_radius_mm, GRID, 1);
    let first = trace_beam(&system, &pupil, field0, stop);
    if first.is_empty() {
        return Err(MISS.to_string());
    }
    let first_focus = best_focus(&first, z_ref).ok_or(NO_FOCUS)?;
    let miss = (
        first_focus.centroid.0 - target.0,
        first_focus.centroid.1 - target.1,
    );
    let field = (field0.0 - miss.0 / plate, field0.1 - miss.1 / plate);
    let pointing_shift_arcsec = miss.0.hypot(miss.1) / plate.abs() * ARCSEC;

    if stop.is_stopped() {
        return Err(STOPPED.to_string());
    }
    let rays = trace_beam(&system, &pupil, field, stop);
    if rays.is_empty() {
        return Err(MISS.to_string());
    }
    let focus = best_focus(&rays, z_ref).ok_or(NO_FOCUS)?;
    let travel = settings.defocus_mm.abs();
    let intra_z = focus.z - travel;
    let extra_z = focus.z + travel;

    let wavelength_mm = settings.wavelength_nm * 1e-6;
    let floor = 4.0 * wavelength_mm * design.system_focal_ratio;
    let half = image_half_width(&rays, &[intra_z, extra_z], target).max(floor);
    let focus_half = image_half_width(&rays, &[focus.z], target).max(floor);
    let planes = [(intra_z, half), (focus.z, focus_half), (extra_z, half)];
    let ([intra, focus_image, extra], sampling_note) = match settings.model {
        ImageModel::Geometric => (planes.map(|(z, half)| bin(&rays, z, target, half)), None),
        ImageModel::Diffraction => diffraction(
            &system,
            field,
            target,
            planes,
            wavelength_mm,
            design.system_focal_length_mm,
            stop,
        ),
    };

    let shadow_offset_um = match (
        edge_centre(&system, field, extra_z, true),
        edge_centre(&system, field, extra_z, false),
    ) {
        (Some(inner), Some(outer)) => ((inner.0 - outer.0) * 1e3, (inner.1 - outer.1) * 1e3),
        _ => (0.0, 0.0),
    };

    let aligned_fraction = reference.len() as f64 / coarse.len() as f64;
    let fraction = rays.len() as f64 / pupil.len() as f64;
    let lost = 1.0 - fraction / aligned_fraction;
    let vignetting = (lost > 0.02).then(|| {
        format!(
            "{:.0}% of the light misses the secondary, so the donut is cut off.",
            lost * 100.0
        )
    });
    let notes: Vec<String> = [vignetting, sampling_note].into_iter().flatten().collect();
    let warning = (!notes.is_empty()).then(|| notes.join(" "));

    Ok(StarResult {
        intra,
        focus: focus_image,
        extra,
        focus_shift_mm: focus.z - reference_focus.z,
        pointing_shift_arcsec,
        shadow_offset_um,
        rms_spot_um: focus.rms * 1e3,
        warning,
    })
}

/// A jittered square grid over the full aperture. The trace drops the
/// obstructed centre itself, so a decentered shadow lands in the right place.
fn pupil_samples(radius: f64, n: usize, seed: u64) -> Vec<(f64, f64)> {
    let cell = 2.0 * radius / n as f64;
    let mut points = Vec::with_capacity(n * n);
    for i in 0..n {
        for j in 0..n {
            let index = (seed << 40) ^ ((i as u64) << 20) ^ j as u64;
            let x = -radius + (i as f64 + 0.5 + jitter(2 * index)) * cell;
            let y = -radius + (j as f64 + 0.5 + jitter(2 * index + 1)) * cell;
            if x * x + y * y <= radius * radius {
                points.push((x, y));
            }
        }
    }
    points
}

/// A repeatable number in [-0.5, 0.5).
fn jitter(index: u64) -> f64 {
    let mut z = index.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 53) as f64 - 0.5
}

fn trace_beam(system: &System, pupil: &[(f64, f64)], field: (f64, f64), stop: &Stop) -> Vec<Ray> {
    pupil
        .par_iter()
        .filter_map(|&(x, y)| {
            if stop.is_stopped() {
                None
            } else {
                system.trace_to_exit(x, y, field)
            }
        })
        .collect()
}

struct Focus {
    z: f64,
    centroid: (f64, f64),
    rms: f64,
}

/// The spot variance about its centroid as a quadratic in t = z − z_ref:
/// `var_a + 2·cov·t + var_u·t²`. Each ray's position is linear in z.
pub(crate) struct Spread {
    /// Mean height (x, y) at z_ref and mean slope (x, y).
    pub mean: [f64; 4],
    pub var_a: f64,
    pub cov: f64,
    pub var_u: f64,
}

pub(crate) fn spread(rays: &[Ray], z_ref: f64) -> Option<Spread> {
    if rays.len() < 3 {
        return None;
    }
    let n = rays.len() as f64;
    let lines: Vec<[f64; 4]> = rays
        .iter()
        .map(|ray| {
            let ux = ray.dir.x / ray.dir.z;
            let uy = ray.dir.y / ray.dir.z;
            let dz = z_ref - ray.origin.z;
            [ray.origin.x + ux * dz, ray.origin.y + uy * dz, ux, uy]
        })
        .collect();
    let mut mean = [0.0; 4];
    for line in &lines {
        for k in 0..4 {
            mean[k] += line[k] / n;
        }
    }
    let (mut var_a, mut var_u, mut cov) = (0.0, 0.0, 0.0);
    for line in &lines {
        let d: Vec<f64> = (0..4).map(|k| line[k] - mean[k]).collect();
        var_a += (d[0] * d[0] + d[1] * d[1]) / n;
        var_u += (d[2] * d[2] + d[3] * d[3]) / n;
        cov += (d[0] * d[2] + d[1] * d[3]) / n;
    }
    Some(Spread {
        mean,
        var_a,
        cov,
        var_u,
    })
}

/// The plane of smallest RMS spot, exact because the variance is quadratic in z.
fn best_focus(rays: &[Ray], z_ref: f64) -> Option<Focus> {
    let Spread {
        mean,
        var_a,
        cov,
        var_u,
    } = spread(rays, z_ref)?;
    if var_u < 1e-18 {
        return None;
    }
    let t = -cov / var_u;
    let rms = (var_a + 2.0 * cov * t + var_u * t * t).max(0.0).sqrt();
    let z = z_ref + t;
    z.is_finite().then(|| Focus {
        z,
        centroid: (mean[0] + mean[2] * t, mean[1] + mean[3] * t),
        rms,
    })
}

fn centroid_at(rays: &[Ray], z: f64) -> Option<(f64, f64)> {
    let hits: Vec<Ray> = rays.iter().filter_map(|ray| ray.at_z(z)).collect();
    if hits.is_empty() {
        return None;
    }
    let n = hits.len() as f64;
    Some((
        hits.iter().map(|r| r.origin.x).sum::<f64>() / n,
        hits.iter().map(|r| r.origin.y).sum::<f64>() / n,
    ))
}

fn image_half_width(rays: &[Ray], planes: &[f64], target: (f64, f64)) -> f64 {
    let mut reach: f64 = 0.0;
    for &z in planes {
        for hit in rays.iter().filter_map(|ray| ray.at_z(z)) {
            reach = reach
                .max((hit.origin.x - target.0).abs())
                .max((hit.origin.y - target.1).abs());
        }
    }
    reach * 1.08
}

/// Spread each ray over its four nearest pixels so the donut stays smooth.
fn bin(rays: &[Ray], z: f64, target: (f64, f64), half_mm: f64) -> StarImage {
    let size = IMAGE_SIZE;
    let pixel = 2.0 * half_mm / size as f64;
    let mut sum = vec![0.0_f64; size * size];
    for hit in rays.iter().filter_map(|ray| ray.at_z(z)) {
        let fx = (hit.origin.x - target.0 + half_mm) / pixel - 0.5;
        let fy = (half_mm - (hit.origin.y - target.1)) / pixel - 0.5;
        let (i0, j0) = (fx.floor(), fy.floor());
        let (wx, wy) = (fx - i0, fy - j0);
        for (di, weight_x) in [(0, 1.0 - wx), (1, wx)] {
            for (dj, weight_y) in [(0, 1.0 - wy), (1, wy)] {
                let (i, j) = (i0 as i64 + di, j0 as i64 + dj);
                if i >= 0 && j >= 0 && (i as usize) < size && (j as usize) < size {
                    sum[j as usize * size + i as usize] += weight_x * weight_y;
                }
            }
        }
    }
    let peak = sum.iter().cloned().fold(0.0, f64::max);
    let scale = if peak > 0.0 { 1.0 / peak } else { 0.0 };
    StarImage {
        size,
        pixel_um: pixel * 1e3,
        intensity: sum.iter().map(|&v| (v * scale) as f32).collect(),
    }
}

/// Diffraction images at each `(z, half width)` plane, on the same frames as
/// the geometric ones, plus a note when the pupil grid had to be capped.
fn diffraction<const N: usize>(
    system: &System,
    field: (f64, f64),
    target: (f64, f64),
    planes: [(f64, f64); N],
    wavelength_mm: f64,
    focal_mm: f64,
    stop: &Stop,
) -> ([StarImage; N], Option<String>) {
    let radius = system.aperture_radius_mm;
    let points = planes.map(|(z, _)| Vec3::new(target.0, target.1, z));
    let half_mm = planes.iter().map(|&(_, half)| half).fold(0.0, f64::max);

    // Keep the phase step between neighbouring samples well under π.
    let (probe_spacing, probe) = pupil_grid(system, field, PROBE_GRID, stop);
    let mut slope: f64 = 0.0;
    for point in points {
        let opd = opd_map(&probe, point);
        for j in 0..PROBE_GRID {
            for i in 0..PROBE_GRID {
                let here = opd[j * PROBE_GRID + i];
                let right = (i + 1 < PROBE_GRID)
                    .then(|| opd[j * PROBE_GRID + i + 1])
                    .flatten();
                let below = (j + 1 < PROBE_GRID)
                    .then(|| opd[(j + 1) * PROBE_GRID + i])
                    .flatten();
                if let Some(here) = here {
                    for other in [right, below].into_iter().flatten() {
                        slope = slope.max((other - here).abs() / probe_spacing);
                    }
                }
            }
        }
    }
    let for_phase = (1.5 * 4.0 * radius * slope / wavelength_mm).ceil() as usize;
    // The FFT field of view, λF/Δ, has to cover the geometric frame.
    let for_frame = (2.2 * half_mm * 2.0 * radius / (wavelength_mm * focal_mm)).ceil() as usize;
    // Two samples across each vane, so a 0.5 mm spider still casts spikes.
    let for_spider = if system.spider_mm() > 0.0 {
        (4.0 * radius / system.spider_mm()).ceil() as usize
    } else {
        0
    };
    let mut n = MIN_DIFFRACTION_GRID
        .max(for_phase)
        .max(for_frame)
        .max(for_spider);
    n += n % 2;
    let note = (n > MAX_DIFFRACTION_GRID).then(|| {
        n = MAX_DIFFRACTION_GRID;
        "The diffraction image is undersampled at this focuser travel. Use a smaller travel or the geometric view."
            .to_string()
    });

    let (spacing, rays) = pupil_grid(system, field, n, stop);
    let n_pad = (2 * n).next_power_of_two();
    let images = planes.map(|(z, half)| {
        let point = Vec3::new(target.0, target.1, z);
        let psf = psf(&rays, n, spacing, point, wavelength_mm, focal_mm, n_pad);
        resample(&psf, half)
    });
    (images, note)
}

/// Exit rays on a regular pupil grid, row-major with y increasing by row.
fn pupil_grid(
    system: &System,
    field: (f64, f64),
    n: usize,
    stop: &Stop,
) -> (f64, Vec<Option<Ray>>) {
    let radius = system.aperture_radius_mm;
    let spacing = 2.0 * radius / n as f64;
    let (shift_x, shift_y) = spider_grid_shift(system, field, radius, spacing);
    let rays = (0..n * n)
        .into_par_iter()
        .map(|k| {
            if stop.is_stopped() {
                return None;
            }
            let (j, i) = (k / n, k % n);
            let y = -radius + (j as f64 + 0.5) * spacing + shift_y;
            let x = -radius + (i as f64 + 0.5) * spacing + shift_x;
            if x * x + y * y <= radius * radius {
                system.trace_to_exit(x, y, field)
            } else {
                None
            }
        })
        .collect();
    (spacing, rays)
}

/// Shift so one sample sits on each vane. At most half a sample, so the
/// aperture coverage barely changes.
fn spider_grid_shift(system: &System, field: (f64, f64), radius: f64, spacing: f64) -> (f64, f64) {
    let Some((x, y)) = system.spider_pupil_anchor(field) else {
        return (0.0, 0.0);
    };
    (
        snap_to_sample(x, radius, spacing),
        snap_to_sample(y, radius, spacing),
    )
}

fn snap_to_sample(target: f64, radius: f64, spacing: f64) -> f64 {
    let first = -radius + 0.5 * spacing;
    let mut delta = (target - first).rem_euclid(spacing);
    if delta > spacing * 0.5 {
        delta -= spacing;
    }
    delta
}

/// Optical path difference of each ray against a reference sphere centred on
/// `point`, with the mean removed.
fn opd_map(rays: &[Option<Ray>], point: Vec3) -> Vec<Option<f64>> {
    let sphere = rays
        .iter()
        .flatten()
        .map(|ray| (point - ray.origin).length())
        .fold(f64::INFINITY, f64::min)
        - 1.0;
    let mut paths: Vec<Option<f64>> = rays
        .iter()
        .map(|ray| {
            let ray = ray.as_ref()?;
            let w = ray.origin - point;
            let b = ray.dir.dot(w);
            let disc = b * b - (w.dot(w) - sphere * sphere);
            (disc >= 0.0).then(|| ray.path_mm - b - disc.sqrt())
        })
        .collect();
    let valid: Vec<f64> = paths.iter().flatten().copied().collect();
    if !valid.is_empty() {
        let mean = valid.iter().sum::<f64>() / valid.len() as f64;
        for path in paths.iter_mut().flatten() {
            *path -= mean;
        }
    }
    paths
}

/// Intensity on a square grid centred on the reference point, row-major
/// with y increasing by row.
struct Psf {
    size: usize,
    pixel_mm: f64,
    data: Vec<f64>,
    /// Lit pupil samples, which the energy check compares against.
    #[cfg_attr(not(test), allow(dead_code))]
    transmitted: usize,
}

fn psf(
    rays: &[Option<Ray>],
    n: usize,
    spacing: f64,
    point: Vec3,
    wavelength_mm: f64,
    focal_mm: f64,
    n_pad: usize,
) -> Psf {
    let opd = opd_map(rays, point);
    let offset = (n_pad - n) / 2;
    let mut field = vec![Complex::new(0.0, 0.0); n_pad * n_pad];
    let mut transmitted = 0;
    for j in 0..n {
        for i in 0..n {
            if let Some(w) = opd[j * n + i] {
                let phase = std::f64::consts::TAU * w / wavelength_mm;
                field[(j + offset) * n_pad + i + offset] = Complex::from_polar(1.0, phase);
                transmitted += 1;
            }
        }
    }
    fft2(&mut field, n_pad);
    let half = n_pad / 2;
    let mut data = vec![0.0; n_pad * n_pad];
    for r in 0..n_pad {
        for c in 0..n_pad {
            data[r * n_pad + c] =
                field[((r + half) % n_pad) * n_pad + (c + half) % n_pad].norm_sqr();
        }
    }
    Psf {
        size: n_pad,
        pixel_mm: wavelength_mm * focal_mm / (n_pad as f64 * spacing),
        data,
        transmitted,
    }
}

/// Forward 2D FFT of a square row-major grid: rows, then columns.
fn fft2(data: &mut [Complex<f64>], n: usize) {
    let fft = FftPlanner::new().plan_fft_forward(n);
    fft.process(data);
    let mut turned = vec![Complex::new(0.0, 0.0); n * n];
    transpose(data, &mut turned, n);
    fft.process(&mut turned);
    transpose(&turned, data, n);
}

fn transpose(from: &[Complex<f64>], to: &mut [Complex<f64>], n: usize) {
    for r in 0..n {
        for c in 0..n {
            to[c * n + r] = from[r * n + c];
        }
    }
}

/// Put a PSF on the geometric frame, averaging when output pixels are coarser.
fn resample(psf: &Psf, half_mm: f64) -> StarImage {
    let size = IMAGE_SIZE;
    let pixel = 2.0 * half_mm / size as f64;
    let sub = ((pixel / psf.pixel_mm).ceil() as usize).clamp(1, 8);
    let centre = (psf.size / 2) as f64;
    let n = psf.size;
    let sample = |x: f64, y: f64| -> f64 {
        let fx = x / psf.pixel_mm + centre;
        let fy = y / psf.pixel_mm + centre;
        let (c0, r0) = (fx.floor(), fy.floor());
        if c0 < 0.0 || r0 < 0.0 || c0 as usize + 1 >= n || r0 as usize + 1 >= n {
            return 0.0;
        }
        let (wx, wy) = (fx - c0, fy - r0);
        let (c0, r0) = (c0 as usize, r0 as usize);
        let at = |r: usize, c: usize| psf.data[r * n + c];
        (1.0 - wy) * ((1.0 - wx) * at(r0, c0) + wx * at(r0, c0 + 1))
            + wy * ((1.0 - wx) * at(r0 + 1, c0) + wx * at(r0 + 1, c0 + 1))
    };
    let mut out = vec![0.0_f64; size * size];
    for j in 0..size {
        for i in 0..size {
            let mut total = 0.0;
            for sj in 0..sub {
                for si in 0..sub {
                    let x = -half_mm + (i as f64 + (si as f64 + 0.5) / sub as f64) * pixel;
                    let y = half_mm - (j as f64 + (sj as f64 + 0.5) / sub as f64) * pixel;
                    total += sample(x, y);
                }
            }
            out[j * size + i] = total;
        }
    }
    let peak = out.iter().cloned().fold(0.0, f64::max);
    let scale = if peak > 0.0 { 1.0 / peak } else { 0.0 };
    StarImage {
        size,
        pixel_um: pixel * 1e3,
        intensity: out.iter().map(|&v| (v * scale) as f32).collect(),
    }
}

/// Mean image position of the inner (shadow) or outer edge of the beam at `z`.
fn edge_centre(system: &System, field: (f64, f64), z: f64, inner: bool) -> Option<(f64, f64)> {
    let outer = system.aperture_radius_mm * (1.0 - 1e-6);
    let mut sum = (0.0, 0.0);
    let mut count = 0;
    for k in 0..72 {
        let (s, c) = (k as f64 * std::f64::consts::TAU / 72.0).sin_cos();
        let reaches = |r: f64| system.trace(r * c, r * s, field, z);
        if reaches(outer).is_none() {
            continue;
        }
        let radius = if inner {
            if reaches(0.0).is_some() {
                continue;
            }
            let (mut lo, mut hi) = (0.0, outer);
            for _ in 0..40 {
                let mid = 0.5 * (lo + hi);
                if reaches(mid).is_some() {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            hi
        } else {
            outer
        };
        if let Some(hit) = reaches(radius) {
            sum.0 += hit.origin.x;
            sum.1 += hit.origin.y;
            count += 1;
        }
    }
    (count > 0).then(|| (sum.0 / count as f64, sum.1 / count as f64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::optics::{DesignInput, compute};

    fn classical() -> Design {
        compute(&DesignInput::default()).unwrap()
    }

    fn run(mis: Misalignment, defocus_mm: f64) -> StarResult {
        simulate(
            &classical(),
            &StarSettings {
                mis,
                defocus_mm,
                ..StarSettings::default()
            },
            None,
            None,
            0.0,
            &Stop::none(),
        )
        .unwrap()
    }

    /// Centroid offset from the image centre and RMS radius, in pixels.
    fn moments(image: &StarImage) -> (f64, f64, f64) {
        let n = image.size;
        let centre = n as f64 / 2.0 - 0.5;
        let (mut w, mut x, mut y) = (0.0, 0.0, 0.0);
        for j in 0..n {
            for i in 0..n {
                let v = image.intensity[j * n + i] as f64;
                w += v;
                x += v * (i as f64 - centre);
                y += v * (j as f64 - centre);
            }
        }
        let (cx, cy) = (x / w, y / w);
        let mut r2 = 0.0;
        for j in 0..n {
            for i in 0..n {
                let v = image.intensity[j * n + i] as f64;
                r2 += v * ((i as f64 - centre - cx).powi(2) + (j as f64 - centre - cy).powi(2));
            }
        }
        (cx, cy, (r2 / w).sqrt())
    }

    #[test]
    fn aligned_donuts_are_concentric_and_equal() {
        let result = run(Misalignment::default(), 1.0);
        assert!(result.warning.is_none());
        assert!(result.rms_spot_um < 0.1, "{}", result.rms_spot_um);
        assert!(result.focus_shift_mm.abs() < 1e-4);
        assert!(result.pointing_shift_arcsec < 0.01);
        let (ix, iy, ir) = moments(&result.intra);
        let (ex, ey, er) = moments(&result.extra);
        for offset in [ix, iy, ex, ey] {
            assert!(offset.abs() < 0.5, "centroid off by {offset} px");
        }
        assert!(((ir - er) / er).abs() < 0.02, "radii {ir} and {er}");
        let shadow = result.shadow_offset_um;
        assert!(shadow.0.hypot(shadow.1) < 0.5, "{shadow:?}");
    }

    #[test]
    fn decenter_moves_the_shadow_along_its_axis() {
        let plus = run(
            Misalignment {
                decenter_x_mm: 1.0,
                ..Misalignment::default()
            },
            2.0,
        );
        let minus = run(
            Misalignment {
                decenter_x_mm: -1.0,
                ..Misalignment::default()
            },
            2.0,
        );
        let (px, py) = plus.shadow_offset_um;
        let (mx, my) = minus.shadow_offset_um;
        assert!(px.abs() > 1.0, "shadow moved {px} µm");
        assert!(py.abs() < 0.05 * px.abs() && my.abs() < 0.05 * px.abs());
        assert!(px * mx < 0.0);
        assert!(((px + mx) / px).abs() < 0.1, "{px} vs {mx}");
        assert!(plus.rms_spot_um > 1.0, "coma {}", plus.rms_spot_um);
    }

    #[test]
    fn vertex_tilt_adds_coma_and_moves_the_star() {
        let result = run(
            Misalignment {
                tilt_x_arcmin: 3.0,
                ..Misalignment::default()
            },
            1.0,
        );
        assert!(
            result.pointing_shift_arcsec > 1.0,
            "{}",
            result.pointing_shift_arcsec
        );
        assert!(result.rms_spot_um > 1.0, "{}", result.rms_spot_um);
        // Re-pointing puts the best-focus image back on the sensor centre.
        let (_, cy, _) = moments(&result.intra);
        let (_, ey, _) = moments(&result.extra);
        assert!(cy * ey <= 0.0 || (cy - ey).abs() < 2.0);
    }

    #[test]
    fn primary_tilt_adds_coma_and_moves_the_star() {
        let tilt = |arcmin| {
            run(
                Misalignment {
                    primary_tilt_y_arcmin: arcmin,
                    ..Misalignment::default()
                },
                1.0,
            )
        };
        let plus = tilt(3.0);
        let minus = tilt(-3.0);
        assert!(plus.warning.is_none(), "{:?}", plus.warning);
        assert!(
            plus.pointing_shift_arcsec > 1.0,
            "{}",
            plus.pointing_shift_arcsec
        );
        assert!(plus.rms_spot_um > 1.0, "{}", plus.rms_spot_um);
        // Flipping the tilt mirrors the pattern about the y axis.
        assert!(
            ((plus.pointing_shift_arcsec - minus.pointing_shift_arcsec)
                / plus.pointing_shift_arcsec)
                .abs()
                < 0.01
        );
        assert!(((plus.rms_spot_um - minus.rms_spot_um) / plus.rms_spot_um).abs() < 0.05);
        let (px, py, _) = moments(&plus.extra);
        let (mx, my, _) = moments(&minus.extra);
        assert!(
            (px + mx).abs() < 0.5 && (py - my).abs() < 0.5,
            "{px},{py} vs {mx},{my}"
        );
    }

    #[test]
    fn despace_shifts_best_focus() {
        let design = classical();
        let m = design.magnification;
        let result = run(
            Misalignment {
                despace_mm: 0.2,
                ..Misalignment::default()
            },
            1.0,
        );
        let expected = -(m * m + 1.0) * 0.2;
        assert!(
            ((result.focus_shift_mm - expected) / expected).abs() < 0.05,
            "{} vs {expected}",
            result.focus_shift_mm
        );
    }

    #[test]
    fn missing_the_secondary_is_an_error_not_a_panic() {
        let result = simulate(
            &classical(),
            &StarSettings {
                mis: Misalignment {
                    decenter_x_mm: 500.0,
                    ..Misalignment::default()
                },
                ..StarSettings::default()
            },
            None,
            None,
            0.0,
            &Stop::none(),
        );
        assert!(result.is_err());
        let partial = run(
            Misalignment {
                decenter_x_mm: 10.0,
                ..Misalignment::default()
            },
            1.0,
        );
        assert!(partial.warning.is_some());
    }

    fn diffraction_run(mis: Misalignment, defocus_mm: f64) -> StarResult {
        simulate(
            &classical(),
            &StarSettings {
                mis,
                defocus_mm,
                model: ImageModel::Diffraction,
                ..StarSettings::default()
            },
            None,
            None,
            0.0,
            &Stop::none(),
        )
        .unwrap()
    }

    fn focused_psf() -> (Design, Psf) {
        let design = classical();
        let system = System::from_design(&design, &Misalignment::default());
        let (spacing, rays) = pupil_grid(&system, (0.0, 0.0), 64, &Stop::none());
        let point = Vec3::new(0.0, 0.0, design.input.back_focal_mm);
        let psf = psf(
            &rays,
            64,
            spacing,
            point,
            550e-6,
            design.system_focal_length_mm,
            1024,
        );
        (design, psf)
    }

    #[test]
    fn focused_psf_has_its_first_dark_ring_near_1_22_lambda_n() {
        let (design, psf) = focused_psf();
        let n = psf.size;
        let c = n / 2;
        let row = &psf.data[c * n..(c + 1) * n];
        let peak = psf.data.iter().cloned().fold(0.0, f64::max);
        assert_eq!(row[c], peak);
        let k = (c + 1..n - 1)
            .find(|&k| row[k] <= row[k - 1] && row[k] <= row[k + 1])
            .unwrap()
            - c;
        let ratio = k as f64 * psf.pixel_mm / (550e-6 * design.system_focal_ratio);
        // The obstruction pulls the ring slightly inside 1.22.
        assert!(ratio > 1.0 && ratio < 1.3, "first dark ring at {ratio} λN");
    }

    #[test]
    fn psf_conserves_energy() {
        let (_, psf) = focused_psf();
        let total: f64 = psf.data.iter().sum();
        let expected = (psf.size * psf.size * psf.transmitted) as f64;
        assert!(((total - expected) / expected).abs() < 1e-9);
    }

    #[test]
    fn diffraction_in_focus_is_a_central_peak() {
        let result = diffraction_run(Misalignment::default(), 0.0);
        let n = result.intra.size;
        let peak = (0..n * n)
            .max_by(|&a, &b| result.intra.intensity[a].total_cmp(&result.intra.intensity[b]))
            .unwrap();
        let (row, col) = ((peak / n) as f64, (peak % n) as f64);
        let centre = n as f64 / 2.0 - 0.5;
        assert!((row - centre).abs() <= 1.0 && (col - centre).abs() <= 1.0);
    }

    #[test]
    fn defocused_diffraction_matches_the_geometric_donut() {
        let aligned = diffraction_run(Misalignment::default(), 3.0);
        let geometric = run(Misalignment::default(), 3.0);
        let (_, _, dr) = moments(&aligned.intra);
        let (_, _, gr) = moments(&geometric.intra);
        let (_, _, er) = moments(&aligned.extra);
        assert!(((dr - gr) / gr).abs() < 0.1, "radius {dr} vs {gr}");
        assert!(((dr - er) / er).abs() < 0.05, "intra {dr} vs extra {er}");
    }

    #[test]
    fn diffraction_centroid_follows_the_rays() {
        // A decentered secondary walks the defocused donut off the sensor
        // centre. The intensity centroid of the PSF must follow the rays.
        let design = classical();
        let system = System::from_design(
            &design,
            &Misalignment {
                decenter_y_mm: 2.0,
                ..Misalignment::default()
            },
        );
        let z_ref = design.input.back_focal_mm;
        let pupil = pupil_samples(system.aperture_radius_mm, GRID, 1);
        let stop = Stop::none();
        let first = best_focus(&trace_beam(&system, &pupil, (0.0, 0.0), &stop), z_ref).unwrap();
        let field = (0.0, -first.centroid.1 / design.system_focal_length_mm);
        let rays = trace_beam(&system, &pupil, field, &stop);
        let z = best_focus(&rays, z_ref).unwrap().z - 3.0;
        let expected = centroid_at(&rays, z).unwrap().1;

        let (spacing, grid) = pupil_grid(&system, field, 128, &stop);
        let point = Vec3::new(0.0, 0.0, z);
        let psf = psf(
            &grid,
            128,
            spacing,
            point,
            550e-6,
            design.system_focal_length_mm,
            512,
        );
        let n = psf.size;
        let (mut weight, mut y) = (0.0, 0.0);
        for r in 0..n {
            for c in 0..n {
                let v = psf.data[r * n + c];
                weight += v;
                y += v * (r as f64 - (n / 2) as f64) * psf.pixel_mm;
            }
        }
        let actual = y / weight;
        assert!(expected.abs() > 1e-3, "rays moved only {expected} mm");
        assert!(
            ((actual - expected) / expected).abs() < 0.1,
            "{actual} vs {expected} mm"
        );
    }

    #[test]
    fn focus_view_is_a_centred_point_on_a_finer_frame() {
        let geometric = run(Misalignment::default(), 3.0);
        let (cx, cy, radius) = moments(&geometric.focus);
        assert!(cx.abs() < 1.0 && cy.abs() < 1.0, "{cx},{cy}");
        assert!(radius < 3.0, "{radius} px");
        assert!(
            geometric.focus.pixel_um < 0.5 * geometric.intra.pixel_um,
            "{} vs {}",
            geometric.focus.pixel_um,
            geometric.intra.pixel_um
        );

        let diffraction = diffraction_run(Misalignment::default(), 1.0);
        let image = &diffraction.focus;
        let n = image.size;
        let peak = (0..n * n)
            .max_by(|&a, &b| image.intensity[a].total_cmp(&image.intensity[b]))
            .unwrap();
        let (row, col) = ((peak / n) as f64, (peak % n) as f64);
        let centre = n as f64 / 2.0 - 0.5;
        assert!((row - centre).abs() <= 1.0 && (col - centre).abs() <= 1.0);
        // The frame spans a few Airy rings, not just the core.
        let design = classical();
        let airy_um = 1.22 * 0.55 * design.system_focal_ratio;
        assert!(image.pixel_um * n as f64 > 4.0 * airy_um);
    }

    #[test]
    fn aligned_donuts_with_the_flattener_stay_concentric_and_equal() {
        use crate::flattener::{FULL_FRAME_HALF_DIAGONAL_MM, TARGET_BACK_FOCUS_MM, optimise};
        use crate::optics::{DesignKind, FocalDriver};
        let design = compute(&DesignInput {
            kind: DesignKind::RitcheyChretien,
            primary_diameter_mm: 250.0,
            primary_focal_length_mm: 750.0,
            system_focal_length_mm: 2000.0,
            magnification: 2000.0 / 750.0,
            driver: FocalDriver::SystemFocalLength,
            back_focal_mm: 300.0,
            full_field_deg: 0.75,
        })
        .unwrap();
        let flattener = optimise(&design, FULL_FRAME_HALF_DIAGONAL_MM, TARGET_BACK_FOCUS_MM)
            .unwrap()
            .flattener;
        let settings = StarSettings {
            defocus_mm: 1.0,
            ..StarSettings::default()
        };
        let result = simulate(
            &design,
            &settings,
            Some(&flattener),
            None,
            0.0,
            &Stop::none(),
        )
        .unwrap();
        assert!(result.warning.is_none(), "{:?}", result.warning);
        assert!(result.focus_shift_mm.abs() < 1e-4 && result.pointing_shift_arcsec < 0.01);
        let (ix, iy, ir) = moments(&result.intra);
        let (ex, ey, er) = moments(&result.extra);
        for offset in [ix, iy, ex, ey] {
            assert!(offset.abs() < 0.5, "centroid off by {offset} px");
        }
        assert!(((ir - er) / er).abs() < 0.03, "radii {ir} and {er}");
    }

    #[test]
    fn zero_defocus_gives_a_point() {
        let result = run(Misalignment::default(), 0.0);
        let (_, _, radius) = moments(&result.intra);
        assert!(radius < 3.0, "{radius} px");
    }
}
