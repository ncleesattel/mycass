<p align="center">
  <img src="assets/mycass.png" width="128" alt="mycass icon">
</p>

<h1 align="center">mycass</h1>

<p align="center">
  Design a two-mirror Cassegrain telescope, then see what a star looks like when the mirrors are out of line.
</p>

---

mycass is a native desktop program written in Rust with [egui](https://github.com/emilk/egui). It computes the prescription of a Classical, Ritchey-Chrétien, Dall-Kirkham or Pressman-Camichel telescope, then traces real rays through the mirrors, the spider, an optional flattener and the sag of the primary cell. From that it shows:

- intra- and extra-focal star images (the collimation "donuts"), as a geometric ray trace or as a diffraction image;
- spot diagrams across the design field, a full-frame sensor or an APS-C sensor;
- the effect of an automatically optimised two-lens field flattener;
- the primary's gravitational sag, from the plop plate model, drawn as a map and added to the ray trace when you ask for it;
- a PDF report of the prescription and of each of those cases.

The heavy traces run on background threads, so the window stays usable while a diffraction image or a report is being built. Changing the setup cancels the trace already in flight. It runs offline. All lengths are in millimetres.

<p align="center">
  <img src="docs/screenshots/collimation.png" width="880" alt="Collimation tab: intra-focal, best-focus and extra-focal star images of a 250 mm f/8 Ritchey-Chrétien with a 4 arcmin secondary tilt">
</p>

*All screenshots show a 250 mm f/8 Ritchey-Chrétien (750 mm primary focal length, 300 mm back focus), similar to a GSO RC10.*

## Features

### Prescription
- Four two-mirror designs, each corrected for third-order spherical aberration. The Ritchey-Chrétien is also free of coma:

  | Design | Primary | Secondary |
  |---|---|---|
  | Classical Cassegrain | parabola | hyperbola |
  | Ritchey-Chrétien | hyperbola | hyperbola |
  | Dall-Kirkham | ellipse | sphere |
  | Pressman-Camichel | sphere | oblate ellipsoid |

- You enter the primary diameter, primary focal length, back focus, and either the system focal length or the secondary magnification. Change one of a linked pair and the other follows. Full field and secondary diameter are linked the same way: give the secondary's diameter and the field is the angle that secondary can cover.
- A live report covering:
  - radii, conic constants and sagitta
  - mirror spacing, secondary size and obstruction
  - third-order coma, astigmatism, Petzval and median field curvature, and the blur at the field edge
  - light grasp, and the Sparrow, Rayleigh and Dawes limits
- A to-scale side view of the light path, including the flattener lenses when one is active.

<img src="docs/screenshots/prescription.png" width="880" alt="Prescription tab with the report and the layout, including the flattener in front of the sensor">

### Collimation simulator
- Misalign the optics the way real collimation adjustments do:
  - secondary decenter x / y (spider vanes)
  - secondary tilt x / y about its vertex (collimation screws)
  - primary tilt x / y about its vertex (primary cell screws)
  - mirror spacing Δz
- Three views side by side: intra-focal, best focus and extra-focal, with a crosshair at the sensor centre and a µm scale bar.
- **Geometric** mode, from an exact ray trace through the conic mirrors, or **Diffraction** mode, from an FFT of the traced wavefront that shows Fresnel rings and the Airy pattern.
- Four spider vanes, each 0.5 to 2.5 mm thick, sit on the diagonals so the horizontal and vertical lines stay clear. Diffraction then shows the spikes along those diagonals.
- Readouts: focus shift, pointing shift, how far the secondary's shadow is off-centre in the donut, and RMS spot size. Warnings appear when light misses the secondary.
- An off-axis star position shows the field astigmatism of an RC.

The screenshot at the top shows the geometric view with the secondary tilted 4′ about x and the focuser moved ±1 mm. The secondary's shadow sits off-centre in both donuts, and the best-focus star has a coma flare. The same error in Diffraction mode at ±0.6 mm:

<img src="docs/screenshots/collimation-diffraction.png" width="880" alt="Collimation tab in Diffraction mode with the same 4 arcmin secondary tilt">

### Spot diagram
- Nine stars at the centre, edges and corners, across the design field circle, a full-frame 36 × 24 mm sensor, or an APS-C 23.6 × 15.6 mm sensor.
- RMS and GEO radius for each spot, drawn against the Airy disk.
- Focus on the centre star or on the best average over the field, plus a focus offset.
- Optionally applies the collimation errors from the Collimation tab.

Over the design field of this Ritchey-Chrétien the centre star is essentially an Airy disk (0.07 µm RMS) and the edge stars are about 13.5 µm RMS of astigmatism:

<img src="docs/screenshots/spots-design.png" width="880" alt="Spot diagram over the design field circle, showing the astigmatism of the Ritchey-Chrétien">

### Primary cell

The left-hand panel describes the primary blank and its flotation cell. Diameter and conic depth come from the prescription. The plop plate model then solves the gravitational sag of that blank. **Cell sag**, also on the toolbar, adds that sag to the ideal primary for the collimation images, the diffraction point-spread function and the spot diagrams. Switch it off to see the perfect conic again. Best focus removes the cell's change of curvature; what remains is the figure the cell did not correct.

The **plop** tab draws that residual: piston, tilt and defocus are taken out, amber is high, blue is low, and the circles are the support pads. The default cell is three points at the zenith. For this 250 mm blank the map is about ±116 nm, and about 51 nm RMS remains after refocus.

<img src="docs/screenshots/plop.png" width="880" alt="plop tab: residual sag of the primary after piston, tilt and defocus are removed, with the three support pads">

### Field flattener (TSRCFlat3-like)
- One click optimises a 1.0× two-lens, air-spaced flattener for the current design. It searches every pair from a catalogue of 8 Schott glasses using damped least squares over F, d and C light.
- It is constrained to realistic edge thicknesses, a 26 mm clear radius and the last-lens-to-sensor distance you enter (80 mm by default).
- It shows the prescription and the RMS spot sizes with and without the flattener at the centre, 0.7 field and corner.
- A shared **Flattener on** switch makes every view trace through the lenses. **Last lens to sensor** is the distance the optimiser designs for. Changing it afterwards moves the lenses and refocuses the sensor.

> The real TSRCFlat3 prescription is not published. The flattener in mycass is a plausible design of the same kind, not a copy of the commercial product.

The full-frame sensor without and with the optimised flattener. The corner stars shrink from 36.3 µm to 2.5 µm RMS. Note the different scale bars (50 µm and 10 µm):

| Without flattener | With flattener |
|---|---|
| <img src="docs/screenshots/spots-fullframe.png" alt="Full-frame spot diagram without the flattener"> | <img src="docs/screenshots/spots-flattener.png" alt="Full-frame spot diagram with the flattener"> |

### Files
- **Save / Open**: the whole session as JSON: the telescope, collimation, spot settings, flattener, primary cell and spider. Older files that contain only the telescope still open.
- **Open OSLO `.len`**: reads two-mirror lens files as written by mycass and by Heiner Otterstedt's myCassegrain. ISO-8859-1 files and Windows line endings are accepted.
- **Export OSLO lens**: writes a `.len` file, including the flattener lenses with their glass names when the flattener is on.
- **Export PDF**: writes a Typst report. The opening pages hold the prescription and the session (collimation, spots, flattener distance, cell) in the same aligned rows. Each later page is one case that actually exists for this setup: ideal mirrors, then the flattener, cell sag, or both. A page keeps its title, the numbers, the geometric star images, the diffraction images and the spot diagram together, scaled to fit. The `typst` command has to be on `PATH` (`TYPST` can name a different binary).
- **Copy report**: puts the text prescription on the clipboard.

## Installation

### AppImage (Linux)

Download `mycass-x86_64.AppImage` from the [Releases](../../releases) page, make it executable and run it:

```sh
chmod +x mycass-x86_64.AppImage
./mycass-x86_64.AppImage
```

The AppImage needs glibc 2.39 or newer (Ubuntu 24.04, Linux Mint 22, Fedora 40 or later) and FUSE 2 (`libfuse2` / `libfuse2t64`). It is one binary and already includes the primary-cell model. Exporting a PDF also needs the [`typst`](https://github.com/typst/typst) command installed on the machine.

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

mycass opens on a 200 mm f/4 classical Cassegrain. Use **Open** to load a saved `.json` design or an OSLO `.len` file.

A typical collimation session:

1. Load or enter your telescope's design.
2. On the **Collimation** tab, set a small error, such as a secondary tilt of a few arcminutes, and a focuser travel of about ±0.5 mm.
3. Compare the simulated donuts with your own star test images. Where the shadow sits and which side of the ring is brighter tell decenter, tilt and spacing errors apart.
4. Switch to **Diffraction** to compare with images taken close to focus.

### JSON format

**Save** writes a session, version 1. The telescope sits under `design`. Beside it the file keeps `collimation`, `spots`, `flattener` and `flattener_on`, `spacing_offset_mm`, `sensor_distance_mm`, `cell` and `cell_on`, `spider_on`, `spider_thickness_mm`, `field_driver` (`full_field` or `secondary_diameter`) and `secondary_diameter_mm`.

A file saved by an older mycass is only the telescope, and still opens:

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
| `src/cell.rs`, `src/figure.rs` | primary cell sag from plop, fitted as Zernike polynomials |
| `src/trace.rs` | exact ray trace through misaligned conic mirrors, with optical path length |
| `src/lens.rs`, `src/glass.rs` | spherical refracting surfaces, Snell's law, Sellmeier glass catalogue |
| `src/flattener.rs` | flattener model and Levenberg–Marquardt optimiser |
| `src/star.rs` | best-focus search, re-pointing, geometric images and FFT diffraction PSF |
| `src/spot.rs` | spot diagrams over the field |
| `src/oslo.rs`, `src/report.rs` | `.len` import / export and the text report |
| `src/setup.rs` | save and load of a full session, including older design-only files |
| `src/pdf.rs` | the Typst report: one page per comparison case |
| `src/app.rs` | the egui user interface |

Run the test suite with:

```sh
cargo test --release
```

## Limits

- The `.len` import only understands the two-mirror layout. Files that contain lenses can't be imported. Export writes the flattener lenses when the flattener is on. A session JSON file keeps the flattener, the cell and the collimation.
- **Export PDF** shells out to `typst`. Without that command on `PATH`, the rest of the program still runs.
- The simulations don't model seeing, tube currents or camera tilt. The spider is four straight vanes on the diagonals. The only mirror figure is the primary cell sag, and only while Cell sag is on.
- The design report uses third-order theory. The images and spot diagrams come from real ray traces.

## License

mycass is released under the [MIT License](LICENSE).

## Acknowledgements

mycass is a new implementation of the published two-mirror formulas. The report follows the quantities in Heiner Otterstedt's myCassegrain, which draws on Texereau, Remaklus and Tomas Maruska.
