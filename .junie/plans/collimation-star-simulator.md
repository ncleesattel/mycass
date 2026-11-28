---
sessionId: session-261123-225833-wxud
---

# Requirements

### Overview & Goals
This adds a **Collimation** view to mycass. It shows how an intra-focal and an extra-focal star image (the "donut") look for the current design when the secondary is misaligned relative to the primary. Seeing these patterns helps you recognise and correct the same errors on your own telescope.

All three error types can be simulated. Each produces a typical pattern:
- **Lateral offset (x, y):** introduces coma on axis. The secondary's shadow moves off-centre inside the ring, and the ring is brighter on one side. Part of the beam can also miss the secondary.
- **Wrong spacing (z):** shifts the focus, about (m²+1)·Δz, and introduces spherical aberration. After refocusing, the intra- and extra-focal rings stop being mirror images: one has a bright outer edge and the other a bright inner edge.
- **Tilt (about the secondary vertex):** introduces coma and moves the image. The pattern looks like a lateral offset, which is exactly why collimating a Cassegrain is tricky.

The camera is assumed to be centred on the primary's axis and square to it.

### Scope
**In scope**
- Secondary misalignment relative to the primary:
  - decenter x and y (mm)
  - despace Δz (mm, positive means the mirrors are farther apart)
  - tilt about x and y, pivoting on the secondary vertex (arcmin)
- Focuser travel ± δ (mm) for the intra- and extra-focal positions, applied around the refocused best focus.
- An optional star position in the field (x and y, arcmin). Zero means on axis. This makes the RC field astigmatism visible.
- Two image models:
  - **Geometric**, from a dense ray trace.
  - **Diffraction**, an FFT image computed from the traced wavefront. Shows Fresnel rings and patterns close to focus.
- Wavelength input, 550 nm by default.
- Numeric readouts:
  - focus shift
  - pointing shift, meaning how far the image moves (the star is re-centred, just as you would re-point the telescope)
  - shadow offset inside the donut
  - RMS spot size at best focus

**Out of scope**
- Tilt or offset of the camera or focuser (as you specified).
- Spider vanes, seeing, tube currents, mirror figure errors, pinched optics.
- Saving the misalignment settings to JSON or `.len`.

### User Stories
- As a telescope owner, I want to set a decenter, despace or tilt and see the matching intra- and extra-focal donuts, so I can tell which error my real star test shows.
- As a user, I want a diffraction view so I can compare patterns close to focus with my camera images.

### Functional Requirements
- With all errors at zero, an on-axis star gives concentric, symmetric donuts. The intra- and extra-focal images have the same size because spherical aberration is corrected.
- The images update interactively when the sliders change (target under about 100 ms).
- Both images are drawn at the same scale, with a scale bar in µm and a crosshair at the sensor centre.
- The mode switch (Geometric or Diffraction) changes only how the image is rendered. The readouts stay the same.
- If the despace is so large that the beam misses the secondary, or best focus cannot be found, a clear warning appears instead of an image.

# Technical Design

### Current Implementation
- `src/optics.rs::compute` returns a paraxial `Design`. It provides the primary and secondary radii and conics, `mirror_separation_mm`, `back_focal_mm` (measured from the primary vertex) and `secondary_diameter_mm`.
- `src/app.rs`: the `MyCass` app uses a left input panel, and `result_panel` shows the report and the `draw_layout` sketch.
- No ray tracing exists yet. The dependencies are eframe/egui 0.37, rfd, serde and serde_json.

### Key Decisions
- **Two new pure modules.** `trace.rs` handles geometry and `star.rs` handles imaging. `app.rs` only draws the results. Both modules can be unit-tested without the GUI.
- **Exact real-ray trace on conic surfaces.** It uses an analytic quadratic intersection, not paraxial formulas, because misalignment effects are very small and need exact geometry.
- **Tilt pivots on the secondary vertex**, which is how collimation screws act.
- **Geometric and diffraction views both come from the same traced rays.** Diffraction uses the optical path difference (OPD) of the rays and an FFT from the new dependency `rustfft`.
- **The camera is fixed on the primary axis.** Best focus is found by searching along z. The star is re-pointed so its centroid lands at the sensor centre, and the pointing shift is reported.

### Proposed Changes
**Coordinates** (same as `draw_layout`): z is the optical axis, light travels in +z, the primary vertex is at z = 0, the secondary vertex at z = −d and the nominal focus at z = +b.

**Mirror surfaces:** each mirror in its own local frame is `x² + y² − 2Rz + (1+K)z² = 0`. Both mirrors have R < 0, the same sign as the OSLO export.

**Tracing a ray through a mirror:**
- Move the ray into the mirror's frame: p' = Rotᵀ(p − t), d' = Rotᵀ d.
- Solve for t from `a t² + b t + c = 0` and take the root on the branch next to the vertex.
- Normal: n ∝ (x, y, (1+K)z − R).
- Reflection: d − 2(d·n)n.
- Rays that land outside a mirror's clear radius are dropped, so vignetting shows up.

**Misalignment:** only the secondary moves. Its frame is translated by (dx, dy, −d − Δz) and rotated Rx(tx)·Ry(ty) about its vertex. The primary defines the axis.

**Order of operations on each ray:**
1. Start at the entrance plane, with a direction set by the star's field angle and pointing correction.
2. Block the ray if it hits the secondary's disk on the way in (central obstruction).
3. Reflect off the primary.
4. Reflect off the secondary.
5. Intersect with the image plane at z = z_img.

**Image building (`star.rs`):**
- **Pupil:** the annular pupil is sampled on a square grid with jitter.
- **Best focus:** golden-section search on z for the minimum RMS spot.
- **Pointing:** one Newton step on the field angle so the centroid sits at x = y = 0.
- **Intra/extra planes:** z_best ∓ δ.
- **Geometric image:** ray hits are binned into a histogram and gamma-mapped to grey.
- **Diffraction image:**
  - Each pupil sample stores its optical path length to a reference sphere centred on the centroid in the image plane. Subtracting the mean gives the OPD.
  - Pupil function: A·exp(i2π·OPD/λ), zero-padded and run through a 2D FFT built from row and column passes with `rustfft`, then |·|².
  - Pixel scale: λ·L/(N_pad·Δ), where L is the distance from the exit pupil to the image and Δ is the pupil sample spacing.
  - The pupil grid size is chosen from the peak OPD slope so that the phase step between samples stays below π. If that would need more than 1024 samples, the app shows a note suggesting a smaller δ or the geometric mode.

**Caching:** results are cached by their inputs and recomputed only when something changes.

### Data Models / Contracts
```rust
// trace.rs
pub struct Vec3 { pub x: f64, pub y: f64, pub z: f64 }
pub struct Ray { pub origin: Vec3, pub dir: Vec3, pub path_mm: f64 }
pub struct Misalignment { pub decenter_x_mm: f64, pub decenter_y_mm: f64,
    pub despace_mm: f64, pub tilt_x_arcmin: f64, pub tilt_y_arcmin: f64 }
pub struct System { /* primary + secondary mirrors, poses, apertures */ }
impl System {
    pub fn from_design(design: &Design, mis: &Misalignment) -> System;
    pub fn trace(&self, pupil_x: f64, pupil_y: f64, field: (f64, f64), image_z: f64) -> Option<Ray>;
}

// star.rs
pub enum ImageModel { Geometric, Diffraction }
pub struct StarSettings { pub mis: Misalignment, pub defocus_mm: f64,
    pub field_arcmin: (f64, f64), pub wavelength_nm: f64, pub model: ImageModel }
pub struct StarImage { pub size: usize, pub pixel_um: f64, pub intensity: Vec<f32> }
pub struct StarResult { pub intra: StarImage, pub extra: StarImage,
    pub focus_shift_mm: f64, pub pointing_shift_arcsec: f64,
    pub shadow_offset_um: (f64, f64), pub rms_spot_um: f64, pub warning: Option<String> }
pub fn simulate(design: &Design, settings: &StarSettings) -> Result<StarResult, String>;
```

### File Structure
- `src/trace.rs` (new): vectors, mirror poses, conic intersection, reflection, `System`.
- `src/star.rs` (new): pupil sampling, focus and pointing search, geometric binning, OPD and FFT PSF.
- `src/app.rs` (modified): Prescription and Collimation tabs, collimation controls, textures, readouts, result cache.
- `src/main.rs` (modified): `mod trace; mod star;`.
- `Cargo.toml` (modified): adds `rustfft`.

### Architecture Diagram
```mermaid
graph LR
A[app.rs Collimation tab] --> S[star.rs simulate]
S --> T[trace.rs System]
T --> O[optics.rs Design]
S --> F[rustfft]
A --> TX[egui textures]
```

### Risks
- **Choosing the right root:** the conic quadratic has two roots. The trace must always take the one on the vertex branch, and both mirror signs are covered by tests.
- **Diffraction aliasing at large defocus:** the pupil size adapts to the OPD slope and is capped, with a warning beyond the cap.
- **Tiny tolerances:** real errors are in µm and arcsec ranges. The sliders use fine steps and a log-like speed, and all calculations use f64.
- **The exit pupil is approximated by the entrance-pupil grid when sampling the OPD.** This is acceptable for slow Cassegrain beams (f/6 and slower).

# Testing

### Validation Approach
Unit tests in `trace.rs` and `star.rs` run with `cargo test`. The ray tracer is checked against the paraxial results from `optics.rs`, and the images against their expected symmetries. The existing 10 tests must keep passing.

### Key Scenarios
- **Aligned design focus:** the aligned default Classical and the RC10-style RC send marginal and zonal on-axis rays to z = back focus within 1 µm.
- **RC coma:** an RC traced at a field angle shows no third-order coma at small angles. The difference in centroid between the 0.7 and 1.0 pupil zones stays very small.
- **Despace focus shift:** a small Δz moves best focus by about (m²+1)·Δz, within 2%.
- **Decenter:** the secondary's shadow moves inside the donut along the decenter axis, and the sign flips when the decenter sign flips.
- **Tilt about the vertex:** produces a non-zero pointing shift and coma. Combining a tilt with a matching decenter cancels most of the coma (a known collimation degeneracy).
- **Aligned, on axis:** the intra- and extra-focal images have equal radii and are symmetric to within binning noise.
- **Diffraction in focus:** an aligned in-focus PSF has its first dark ring near 1.22λN, slightly smaller because of the obstruction, and its energy sums to the pupil's transmitted energy.

### Edge Cases
- A despace or decenter so large that rays miss the secondary: the image becomes partly vignetted, and a total miss returns a warning rather than a panic.
- δ = 0: the geometric view shows a point-like spot, and diffraction shows an Airy pattern.
- Large δ in diffraction mode: the pupil grid size is capped and a warning appears.

### Test Changes
- New tests in `src/trace.rs` and `src/star.rs`. Existing tests stay unchanged.

# AppImage Packaging

### Overview & Goals
Package mycass as a single portable `mycass-x86_64.AppImage` you can copy to another Linux PC and run without installing Rust. It gets a proper icon and desktop entry, so it shows up correctly in the menu and taskbar.

### Findings
- `cargo-appimage` 2.4.0 is already installed in `~/.cargo/bin`. It needs `appimagetool` on the PATH, which is missing.
- The release binary only links `libc`, `libm` and `libgcc_s`. eframe loads OpenGL, X11 and Wayland at runtime from the host, and rfd 0.18 talks to the desktop file-chooser portal over D-Bus, so no GTK is needed. No libraries need to be bundled (`auto_link` stays off).
- FUSE 2 (`libfuse2t64`) is present, so AppImages run directly on this machine.
- `main.rs` sets no app id or window icon, and the repo has no icon or `.desktop` file.

### Key Decisions
- **Use `cargo appimage`**, configured through `[package.metadata.appimage]` in `Cargo.toml`. It is already installed and handles the AppDir layout.
- **Build on this machine.** The AppImage then requires glibc 2.39 or newer (Linux Mint 22 / Ubuntu 24.04 and later). Building for older distros, for example with `cargo-zigbuild` targeting glibc 2.31, is out of scope.
- **Icon:** a 256×256 PNG of a defocused star donut with an off-centre shadow, generated once with Python/PIL and committed as `assets/mycass.png`. The same PNG is also embedded as the window icon.
- **App id `mycass`**, used in the desktop entry (`StartupWMClass`) and in eframe (`with_app_id`), so Wayland and X11 docks match the window to its icon.

### File Structure
- `assets/mycass.png` (new): app icon.
- `assets/mycass.desktop` (new): `Type=Application`, `Name=mycass`, `Comment=Cassegrain designer and collimation simulator`, `Exec=mycass`, `Icon=mycass`, `Categories=Science;Education;Astronomy;`, `StartupWMClass=mycass`.
- `Cargo.toml` (modified):
  - `[package.metadata.appimage]` with `icon = "assets/mycass.png"` and `desktop_entry = "assets/mycass.desktop"`.
  - `[profile.release]` with `strip = true` and `lto = "thin"` for a smaller binary.
- `src/main.rs` (modified): `.with_app_id("mycass")` and `.with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/mycass.png")))`.
- Outside the repo: `appimagetool-x86_64.AppImage` downloaded from the AppImage GitHub releases to `~/.local/bin/appimagetool` and made executable.

### Usage
`cargo appimage` builds the release binary and writes `target/appimage/mycass.AppImage`. Re-run it after code changes.

### Validation
- `cargo build` and `cargo test --release` still pass.
- `cargo appimage` succeeds. `file` reports an ELF AppImage, and `--appimage-extract` shows `mycass.desktop`, `mycass.png`, `AppRun` and `usr/bin/mycass`.
- Launch the AppImage with a short timeout and confirm it starts without missing-library errors.

# Flattener

### Overview & Goals
Add an automatically optimised **TSRCFlat3-like field flattener** (two air-spaced lenses, about 1.0×) to the optical path. It makes a **full-frame sensor** (36×24 mm, 21.6 mm half-diagonal) flat on the current design. The prescription is an assumption, because TS publishes no lens data, and the app labels it that way. When it's on, the Spot diagram, Collimation and best-focus views all include it, and it can be exported to `.len`.

### Scope
**In scope**
- Spherical refracting surfaces and Snell's law in the tracer.
- A Sellmeier catalogue of 8 common glasses.
- An optimiser that runs on a button press and searches all glass pairs.
- A full-frame field option for the Spot diagram.
- A control for the spacing to the sensor (±5 mm), to show how sensitive the correction is to back focus.
- `.len` export that includes the lenses.

**Out of scope**
- The real TSRCFlat3 prescription.
- Importing `.len` files that contain lenses.
- Reducers (0.75×), filters, sensor cover glass, aspheric lenses.
- Saving the flattener in JSON. It must be re-optimised after loading a design.

### Functional Requirements
- **Optimise flattener** (Prescription tab):
  - Starts the optimiser on a background thread. The UI stays responsive, a spinner shows, and the target is under about 10 s in release.
  - The result shows: both glasses, the radii, thicknesses and gap, the distance from the last surface to the sensor, the magnification, and RMS spot size at centre, 0.7 and corner, with and without the flattener.
- **Flattener on/off** checkbox, shared by all tabs. It is disabled until an optimisation exists, and the result is discarded when the telescope inputs change.
- **Spot diagram:**
  - A **Field** choice: design field (current behaviour) or full-frame sensor, where the corner star is 21.6 mm off axis on the sensor.
  - With the flattener on and full frame selected, the corner spots shrink a lot compared with flattener off.
- **Rays the secondary can't catch:** the RC10's secondary is sized for a 0.75° field, so the full-frame corners lose some light. The existing vignetting warning reports this.

### Key Decisions
- **Lens group inside `System`** (`src/trace.rs`): `trace_to_exit` refracts through the lens group after the secondary. `spot.rs` and `star.rs` keep treating the returned ray as a straight line to the sensor, so `spread`, `at_z` and the OPD work unchanged. `path_mm` adds n·length inside the glass.
- **New modules:**
  - `src/glass.rs`: the Sellmeier catalogue.
  - `src/lens.rs`: spherical surfaces, refraction and `LensGroup`.
  - `src/flattener.rs`: the prescription model and the optimiser.
- **Optimiser:** damped least squares (Levenberg–Marquardt) with a finite-difference Jacobian.
  - **Residuals:**
    - transverse ray errors on a flat sensor, at fields 0, 0.5, 0.7 and 1.0 of the full-frame half-diagonal
    - at the F, d and C lines (486, 588, 656 nm), all measured against one shared focus plane
    - a penalty that holds the magnification at 1.00 ± 0.02
  - **Variables:**
    - 4 radii
    - 2 centre thicknesses (3–12 mm)
    - the air gap (≥ 0.5 mm)
    - the group position
  - **Bounds:** edge thickness ≥ 1.5 mm, clear radius 26 mm (fits the 3″ body), last-surface-to-sensor distance held near 80 mm. That assumes about 9.5 mm from the M69 thread to the rear lens; the readout reports it.
  - **Starting point:** thin-lens Petzval solution, φ·(1/n₊ − 1/n₋) = −Σ(Petzval of the mirrors), with ±φ and both lens orders tried.
  - **Glass search:** every ordered pair from the 8 glasses is optimised with few rays, then the best 3 are polished with the full ray set. The run is deterministic.
- **Glasses** (Schott Sellmeier coefficients): N-BK7, N-K5, N-BAK2, N-SK16, N-LAK9, N-F2, N-SF2, N-SF6.
- **Wavelength:** each tab's wavelength drives refraction. The optimiser is polychromatic, the views are monochromatic at the chosen λ.

### Data Models / Contracts
```rust
// glass.rs
pub enum Glass { NBk7, NK5, NBak2, NSk16, NLak9, NF2, NSf2, NSf6 }
impl Glass { pub const ALL: [Glass; 8]; pub fn name(self) -> &'static str; pub fn index(self, wavelength_nm: f64) -> f64; }

// lens.rs
pub struct Surface { pub z_mm: f64, pub curvature: f64, pub clear_radius_mm: f64, pub glass_after: Option<Glass> }
pub struct LensGroup { pub surfaces: Vec<Surface> }
impl LensGroup { pub fn trace(&self, ray: Ray, wavelength_nm: f64) -> Option<Ray>; }

// flattener.rs
#[derive(Clone, Copy, PartialEq)]
pub struct Flattener { pub glasses: [Glass; 2], pub radii_mm: [f64; 4], pub thickness_mm: [f64; 2],
    pub gap_mm: f64, pub first_vertex_z_mm: f64, pub back_focus_mm: f64, pub spacing_offset_mm: f64 }
pub struct FlattenerReport { pub flattener: Flattener, pub magnification: f64,
    pub rms_um_before: [f64; 3], pub rms_um_after: [f64; 3] }
pub fn optimise(design: &Design, half_diagonal_mm: f64) -> Result<FlattenerReport, String>;
impl Flattener { pub fn lens_group(&self) -> LensGroup; }

// trace.rs
impl System { pub fn with_flattener(self, f: &Flattener, wavelength_nm: f64) -> System; }
// nominal_focus_z_mm becomes the paraxial focus behind the lens group.

// spot.rs / star.rs
pub enum FieldExtent { Design, FullFrame }   // new SpotSettings.field
pub fn simulate(design, mis, settings, flattener: Option<&Flattener>) -> ...
```

### File Structure
- `src/glass.rs`, `src/lens.rs`, `src/flattener.rs` (new). Registered in `src/main.rs`.
- `src/trace.rs`: optional lens group in `System`, `with_flattener`.
- `src/spot.rs`, `src/star.rs`: flattener parameter; `FieldExtent` in spot settings.
- `src/app.rs`: Flattener section, background optimise thread (`std::thread` + `mpsc`), shared on/off toggle, cache keys including the flattener.
- `src/report.rs`: `oslo_len` gains optional lens surfaces (glass names, `.len` `GLA` entries).

### Architecture Diagram
```mermaid
graph LR
A[app.rs] -->|button| F[flattener.rs optimise]
F --> T[trace.rs System]
T --> L[lens.rs LensGroup]
L --> G[glass.rs]
A --> SP[spot.rs]
A --> ST[star.rs]
SP --> T
ST --> T
A --> R[report.rs .len]
```

### Risks
- **Local minima and glass search time:** 56 pairs × 2 starts. Coarse rays (about 60 per field and colour) during the search, and the full set only for the top 3.
- **Total internal reflection or a ray missing a surface:** the ray is dropped; the optimiser gives a large residual.
- **Corners vignetted at the secondary:** that is the real behaviour of the design's secondary size, so it is reported, not hidden.
- **Not the real TSRCFlat3:** labelled as an assumption. The real prescription would replace it if one becomes available.

### Validation
- **Glass:** N-BK7 n_d = 1.5168 ± 1e-4, and N-SF6 n_d ≈ 1.8052.
- **Lens tracing:**
  - A flat glass plate shifts focus by t·(1 − 1/n) within 1 µm.
  - A single thin lens matches its paraxial focus.
  - With no flattener, all existing tests give unchanged results.
- **Optimiser on RC10, full frame:**
  - magnification within 1.00 ± 0.02
  - all bounds respected
  - corner RMS reduced to under 50% of the flattener-off value at the same sensor focus
  - centre RMS still inside the Airy disk
  - deterministic result
- **Integration:**
  - the spot diagram with the flattener and full frame shows the improvement
  - the collimation donuts with the flattener stay concentric when aligned
  - `.len` export contains 6 surfaces with glass names

# Delivery Steps

### ✓ Step 1: Build the misalignable two-mirror ray tracer (trace.rs)
Exact real rays can be traced through a design whose secondary is decentered, despaced or tilted.

- Add `src/trace.rs` with `Vec3`, `Ray`, `Misalignment` and `System::from_design`, then register it in `main.rs`.
- Implement the analytic conic intersection, choosing the root on the vertex branch.
- Implement the surface normal and reflection.
- Implement the secondary pose: translate by (dx, dy, −d − Δz), then rotate about the vertex.
- Apply apertures: incoming rays blocked by the secondary, and dropped if they miss either mirror.
- Track optical path length along each ray.
- Tests:
  - aligned on-axis rays focus at the back focus
  - focus shift from despace matches (m²+1)·Δz
  - both conic signs pick the correct root

### ✓ Step 2: Generate geometric intra- and extra-focal images (star.rs)
`star::simulate` returns geometric donut images and collimation readouts for any misalignment.

- Add `src/star.rs` with `StarSettings`, `StarImage`, `StarResult` and `ImageModel`.
- Sample the annular pupil on a jittered grid.
- Find best focus with a golden-section search on RMS spot size.
- Re-point the star so the centroid sits at the sensor centre.
- Bin rays into images at z_best ∓ δ.
- Compute the readouts: focus shift, pointing shift, shadow offset, RMS spot size.
- Return warnings for heavy vignetting or a total miss.
- Tests:
  - aligned images are symmetric with equal radii
  - the decenter's shadow offset has the right sign and direction
  - tilt about the vertex produces coma and a pointing shift

### ✓ Step 3: Add diffraction PSF from traced wavefront
In Diffraction mode, intra- and extra-focal images come from an FFT of the pupil with the traced OPD.

- Add the `rustfft` dependency to `Cargo.toml`.
- Compute the OPD per pupil sample against a reference sphere centred on the image-plane centroid.
- Build the pupil function A·exp(i2π·OPD/λ) and zero-pad it.
- Run a 2D FFT (row and column passes) and take |·|².
- Set the pixel scale from λ·L/(N_pad·Δ).
- Choose the grid size from the OPD slope, with a 1024 cap and a warning beyond it.
- Tests:
  - an aligned in-focus PSF has its first dark ring near 1.22λN
  - energy is conserved
  - δ = 0 gives an Airy-like peak

### ✓ Step 4: Add Collimation tab to the GUI (app.rs)
You can switch to a Collimation view, adjust the misalignment and see the intra- and extra-focal images side by side with readouts.

- Add a tab selector in `result_panel`: Prescription (the existing report and layout) and Collimation.
- Add controls:
  - decenter x and y (mm)
  - despace Δz (mm)
  - tilt x and y (arcmin)
  - defocus δ (mm)
  - field position (arcmin)
  - wavelength
  - Geometric/Diffraction switch
  - Reset button
- Turn `StarImage` into `egui::ColorImage` textures, showing a crosshair, a µm scale bar and "intra" and "extra" labels.
- Show the readouts and warnings below the images.
- Cache `StarResult` by its inputs so it is recomputed only when they change.
- Check that `cargo build` and `cargo test` pass.

### ✓ Step 5: Add primary tilt
The primary can also be tilted about x and y (collimation screws on the primary cell), pivoting on its vertex. The camera and tube axis stay fixed.

- Add `primary_tilt_x_arcmin` and `primary_tilt_y_arcmin` to `Misalignment` and rotate the primary's frame in `System::from_design`.
- Add a "Primary" group with the two tilts to the Collimation controls.
- Tests: primary tilt adds coma and a pointing shift, and flipping its sign mirrors the result.

### ✓ Step 6: Add app identity (icon, desktop entry, app id)
The app has an icon, a desktop entry and a matching app id, both in the window and for packaging.

- Generate `assets/mycass.png` (256×256 donut motif) with a one-off Python/PIL command.
- Add `assets/mycass.desktop` with `Exec=mycass`, `Icon=mycass`, `Categories=Science;Education;Astronomy;` and `StartupWMClass=mycass`.
- In `src/main.rs`, set `.with_app_id("mycass")` and the embedded window icon via `eframe::icon_data::from_png_bytes`.
- Check that `cargo build` and `cargo test --release` pass.

### ✓ Step 7: Configure and build the AppImage
`target/appimage/mycass.AppImage` is built with `cargo appimage` and starts on this machine.

- Download `appimagetool` (x86_64, from the AppImage GitHub releases) to `~/.local/bin/appimagetool` and make it executable.
- Add `[package.metadata.appimage]` (icon and desktop entry) and `[profile.release]` (`strip = true`, `lto = "thin"`) to `Cargo.toml`.
- Run `cargo appimage` and inspect the result with `file` and `--appimage-extract`.
- Launch it briefly to confirm there are no missing libraries.
- Report the glibc 2.39 minimum and the rebuild command.

### ✓ Step 8: Restore the in-focus view and Spot diagram tab
The best-focus middle view and the Spot diagram tab, lost when the Riccardi work was reverted, are back.

- Replay the original edits to `src/star.rs`, `src/spot.rs`, `src/app.rs` and `src/main.rs` from the session history.
- Check that `cargo build` and `cargo test --release` pass, then rebuild the AppImage.

### ✓ Step 9: Add glass catalogue and refracting lens surfaces to the tracer
`System` can carry an optional lens group after the secondary, and rays refract through it with wavelength-dependent indices.

- Add `src/glass.rs` with 8 Schott glasses and their Sellmeier `index(λ)`.
- Add `src/lens.rs`:
  - `Surface` and `LensGroup`
  - sphere intersection
  - vector Snell's law with total internal reflection handling
  - clear-aperture clipping
  - n·length added to `path_mm`
- Extend `System` in `src/trace.rs`:
  - an optional `LensGroup` and wavelength, traced in `trace_to_exit`
  - `nominal_focus_z_mm` updated to the paraxial focus behind the lens group
- Register the modules in `main.rs`.
- Tests:
  - catalogue indices
  - plate focus shift t·(1 − 1/n)
  - thin-lens focus
  - existing tests unchanged without a lens group

### ✓ Step 10: Implement the flattener model and automatic optimiser
`flattener::optimise` returns a full-frame flattener prescription for the current design, with before/after RMS figures.

- Add `src/flattener.rs`:
  - `Flattener` and `FlattenerReport`
  - conversion to a `LensGroup`
  - thin-lens Petzval starting point
- Residuals:
  - polychromatic (F, d, C) transverse ray errors at 4 full-frame field points on one flat sensor
  - a magnification penalty
  - a penalty for the last-surface-to-sensor distance
  - bound penalties: thickness, edge thickness, gap, clear radius
- Damped least squares with a finite-difference Jacobian.
- Glass search: coarse optimisation for every ordered pair, then the best 3 polished with the full ray set.
- Tests on RC10:
  - magnification within tolerance
  - bounds respected
  - corner RMS under 50% of the flattener-off value
  - centre RMS inside the Airy disk
  - deterministic

### ✓ Step 11: Route the flattener through the spot diagram and collimation views
The Spot diagram, Collimation and best-focus images include the flattener when one is given, and the spot diagram can cover a full-frame sensor.

- Add a `flattener: Option<&Flattener>` parameter to `spot::simulate` and `star::simulate`. Each builds its `System` via `with_flattener`, using the tab's wavelength.
- Add `FieldExtent { Design, FullFrame }` to `SpotSettings`. Full-frame field points come from the 21.6 mm half-diagonal (18 × 12 mm for the edge cells), converted to angles with the system focal length.
- Keep the vignetting warning for light that misses the secondary.
- Tests:
  - full-frame spots are smaller with the flattener than without
  - aligned donuts with the flattener stay concentric and equal in size
  - the full-frame grid matches the sensor orientation

### ✓ Step 12: Add flattener controls to the GUI and to .len export
You can optimise the flattener, see its prescription, switch it on for every tab and export it to `.len`.

- Prescription tab, Flattener section:
  - **Optimise flattener** button running on a `std::thread` with an `mpsc` result and a spinner
  - prescription table
  - before/after RMS readouts
  - a "TSRCFlat3-like, assumed design" note
  - spacing offset control (±5 mm)
- A shared **Flattener on** checkbox in `MyCass`, disabled without a result. The result is cleared when the telescope inputs change.
- **Field** choice (design or full frame) on the Spot diagram tab.
- The flattener is part of the `StarCache` and `SpotCache` keys.
- `report::oslo_len`: append the lens surfaces with `GLA` names when the flattener is on.
- Check that `cargo build` and `cargo test --release` pass, then rebuild the AppImage with `cargo appimage`.