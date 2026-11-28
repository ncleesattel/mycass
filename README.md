<p align="center">
  <img src="assets/mycass.png" width="128" alt="mycass icon">
</p>

<h1 align="center">mycass</h1>

<p align="center">
  Design a two-mirror Cassegrain telescope, then see what a star looks like when the mirrors are out of line.
</p>

---

mycass is a native desktop program written in Rust with [egui](https://github.com/emilk/egui). It computes the prescription of a Classical, Ritchey-Chrétien, Dall-Kirkham or Pressman-Camichel telescope. It then traces real rays through the mirrors to show:

- intra- and extra-focal star images (the collimation "donuts") for any misalignment of the primary and secondary;
- spot diagrams across the field on a flat sensor;
- the effect of an automatically optimised two-lens field flattener for a full-frame camera.

It runs offline. All lengths are in millimetres.

## Features

### Prescription
- Four two-mirror designs, each corrected for third-order spherical aberration. The Ritchey-Chrétien is also free of coma:

  | Design | Primary | Secondary |
  |---|---|---|
  | Classical Cassegrain | parabola | hyperbola |
  | Ritchey-Chrétien | hyperbola | hyperbola |
  | Dall-Kirkham | ellipse | sphere |
  | Pressman-Camichel | sphere | oblate ellipsoid |

- You enter the primary diameter, primary focal length, back focus, full field, and either the system focal length or the secondary magnification. Change one of the last two and the other follows.
- A live report covering:
  - radii, conic constants and sagitta
  - mirror spacing, secondary size and obstruction
  - third-order coma, astigmatism, Petzval and median field curvature, and the blur at the field edge
  - light grasp, and the Sparrow, Rayleigh and Dawes limits
- A to-scale side view of the light path, including the flattener lenses when one is active.

### Collimation simulator
- Misalign the optics the way real collimation adjustments do:
  - secondary decenter x / y (spider vanes)
  - secondary tilt x / y about its vertex (collimation screws)
  - primary tilt x / y about its vertex (primary cell screws)
  - mirror spacing Δz
- Three views side by side: intra-focal, best focus and extra-focal, with a crosshair at the sensor centre and a µm scale bar.
- **Geometric** mode, from an exact ray trace through the conic mirrors, or **Diffraction** mode, from an FFT of the traced wavefront that shows Fresnel rings and the Airy pattern.
- Readouts: focus shift, pointing shift, how far the secondary's shadow is off-centre in the donut, and RMS spot size. Warnings appear when light misses the secondary.
- An off-axis star position shows the field astigmatism of an RC.

### Spot diagram
- Nine stars at the centre, edges and corners, either across the design field circle or a full-frame 36 × 24 mm sensor.
- RMS and GEO radius for each spot, drawn against the Airy disk.
- Focus on the centre star or on the best average over the field, plus a focus offset.
- Optionally applies the collimation errors from the Collimation tab.

### Field flattener (TSRCFlat3-like)
- One click optimises a 1.0× two-lens, air-spaced flattener for the current design. It searches every pair from a catalogue of 8 Schott glasses using damped least squares over F, d and C light.
- It is constrained to realistic edge thicknesses, a 26 mm clear radius and about 80 mm from the rear lens to the sensor.
- It shows the prescription and the RMS spot sizes with and without the flattener at the centre, 0.7 field and corner.
- A shared **Flattener on** switch makes every view trace through the lenses. A ±5 mm spacing offset shows how sensitive the correction is to back focus.

> The real TSRCFlat3 prescription is not published. The flattener in mycass is a plausible design of the same kind, not a copy of the commercial product.

### Files
- **Save / Open**: the design inputs as JSON.
- **Open OSLO `.len`**: reads two-mirror lens files as written by mycass and by Heiner Otterstedt's myCassegrain. ISO-8859-1 files and Windows line endings are accepted.
- **Export OSLO lens**: writes a `.len` file, including the flattener lenses with their glass names when the flattener is on.
- **Copy report**: puts the text prescription on the clipboard.

## Installation

### AppImage (Linux)

Download `mycass-x86_64.AppImage` from the [Releases](../../releases) page, make it executable and run it:

```sh
chmod +x mycass-x86_64.AppImage
./mycass-x86_64.AppImage
```

The AppImage needs glibc 2.39 or newer (Ubuntu 24.04, Linux Mint 22, Fedora 40 or later) and FUSE 2 (`libfuse2` / `libfuse2t64`).

### From source

You need a Rust toolchain with edition 2024 support (Rust 1.85 or newer) and a graphical session (X11 or Wayland).

```sh
git clone <repository-url> mycass
cd mycass
cargo run --release
```

Use a release build. The ray tracing in the Collimation and Spot diagram tabs feels slow in a debug build.

The binary is `target/release/mycass`. `assets/mycass.desktop` and `assets/mycass.png` provide a menu entry and icon if you install it by hand.

### Building the AppImage

```sh
cargo install cargo-appimage
# appimagetool must be on the PATH, e.g. in ~/.local/bin:
curl -L -o ~/.local/bin/appimagetool \
  https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
chmod +x ~/.local/bin/appimagetool

cargo appimage
```

The result is written to `target/appimage/mycass.AppImage`.

## Usage

```sh
mycass                # opens on a 200 mm f/4 classical Cassegrain
mycass design.json    # open a saved design
mycass design.len     # open an OSLO lens file
```

You can also drop a file onto the window.

A typical collimation session:

1. Load or enter your telescope's design.
2. On the **Collimation** tab, set a small error, such as a secondary tilt of a few arcminutes, and a focuser travel of about ±0.5 mm.
3. Compare the simulated donuts with your own star test images. Where the shadow sits and which side of the ring is brighter tell decenter, tilt and spacing errors apart.
4. Switch to **Diffraction** to compare with images taken close to focus.

### JSON format

```json
{
  "kind": "ritchey_chretien",
  "primary_diameter_mm": 250.0,
  "primary_focal_length_mm": 750.0,
  "system_focal_length_mm": 2000.0,
  "magnification": 2.6666666666666665,
  "driver": "system_focal_length",
  "back_focal_mm": 300.0,
  "full_field_deg": 0.75
}
```

- `kind`: `classical`, `ritchey_chretien`, `dall_kirkham` or `pressman_camichel`.
- `driver`: `system_focal_length` or `magnification`. If the two values disagree, the field named here wins.

When a `.len` file is opened, mycass picks the design whose conics match best and recomputes the prescription exactly. Conics rounded to four decimals are replaced by the exact values.

## How it works

| Module | Purpose |
|---|---|
| `src/optics.rs` | paraxial two-mirror formulas and third-order (Seidel) report |
| `src/trace.rs` | exact ray trace through misaligned conic mirrors, with optical path length |
| `src/lens.rs`, `src/glass.rs` | spherical refracting surfaces, Snell's law, Sellmeier glass catalogue |
| `src/flattener.rs` | flattener model and Levenberg–Marquardt optimiser |
| `src/star.rs` | best-focus search, re-pointing, geometric images and FFT diffraction PSF |
| `src/spot.rs` | spot diagrams over the field |
| `src/oslo.rs`, `src/report.rs` | `.len` import / export and the text report |
| `src/app.rs` | the egui user interface |

Run the test suite with:

```sh
cargo test --release
```

## Limits

- The `.len` import only understands the two-mirror layout. Files that contain lenses can't be imported.
- The flattener isn't saved with the design. Optimise it again after opening a file.
- The simulations don't model spider vanes, seeing, tube currents, mirror figure errors or camera tilt.
- The design report uses third-order theory. The images and spot diagrams come from real ray traces.

## License

mycass is released under the [MIT License](LICENSE).

## Acknowledgements

mycass is a new implementation of the published two-mirror formulas. The report follows the quantities in Heiner Otterstedt's myCassegrain, which draws on Texereau, Remaklus and Tomas Maruska.
