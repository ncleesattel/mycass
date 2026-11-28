# mycass

mycass is a native Linux program for designing a two-mirror Cassegrain and seeing what a star looks like when the mirrors are out of line. It runs offline. Lengths are millimetres.

It is a new implementation of the published two-mirror formulas. The report follows the quantities in Heiner Otterstedt’s myCassegrain, which draws on Texereau, Remaklus and Tomas Maruska.

## Designs

- Classical Cassegrain: parabolic primary, hyperbolic secondary
- Ritchey-Chrétien: both mirrors hyperbolic, coma corrected
- Dall-Kirkham: elliptical primary, spherical secondary
- Pressman-Camichel: spherical primary, oblate secondary

Each design cancels third-order spherical aberration. The Ritchey-Chrétien also cancels third-order coma.

The window opens on the published 200 mm f/4 classical Cassegrain: 3000 mm system focal length, 200 mm back focus, 0.6° full field.

## What the window shows

The left side is the prescription. Primary diameter, primary focal length, back focus and full field are typed directly. System focal length and secondary magnification describe the same choice: edit either one and the other follows. A combination that cannot be built (magnification of 1 or less, secondary behind the primary, secondary larger than the primary) shows an error and clears the numbers.

**Prescription** is the live report and a side view. Diameters and spacings are to scale. The mirror curves are bowed so the concave and convex faces read; the real sagitta is much smaller, and the report gives that geometric depth. The report includes radii, conic constants, obstruction, mirror spacing, third-order coma, astigmatism, Petzval and median field curvature, the blur at the edge of the field, light grasp against a 7 mm pupil, and the Sparrow, Rayleigh (550 nm) and Dawes limits.

**Collimation** draws the intra-focal star, the star at best focus, and the extra-focal star. The secondary can be decentered, despaced and tilted, and the primary can be tilted. The camera stays on the tube axis. The star is re-pointed so its image lands where the aligned telescope would put it. Geometric images are ray traces. Diffraction images are an FFT of the pupil.

**Spot diagram** puts stars at the centre, edges and corners of the field on one flat sensor, with the Airy disk drawn at the chosen wavelength. Focus can sit on the centre star or on the best average over the field. The collimation errors can be applied here too.

## Files

**Save** writes the inputs as JSON. **Open** reads that JSON back, or an OSLO `.len` file in the two-mirror layout mycass and myCassegrain write. A file can also be dropped on the window, or named on the command line:

```sh
mycass design.len
mycass design.json
```

A lens file supplies the entrance beam, the semi-field (`ANG` is half the full field), the mirror radii and conics, the separation, and the back focus. mycass then chooses the design whose conics are closest and recomputes the prescription, so a constant that was rounded to four decimals is replaced by the exact figure. Names stored in ISO-8859-1, such as `Ritchey-Chrétien` in an older myCassegrain file, are read as well.

**Export OSLO lens** writes a `.len` file with the same surface order: entrance, obscuration, primary, secondary, image. The description is `mycass`. **Copy report** puts the text prescription on the clipboard.

A saved design looks like this:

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

`kind` is `classical`, `ritchey_chretien`, `dall_kirkham` or `pressman_camichel`. `driver` is `system_focal_length` or `magnification`, and that field wins if the two disagree.

## Build

A recent Rust toolchain that supports edition 2024 is required, and a graphical session (X11 or Wayland).

```sh
cargo run
cargo test
cargo build --release
```

The release binary is `target/release/mycass`. `assets/mycass.desktop` and `assets/mycass.png` are the menu entry and the icon.

## Limits

The lens import understands this two-mirror layout only. The third-order report is the Seidel picture used for these designs. The star test and the spot diagram trace real rays through the two conics, and the diffraction view is a pupil FFT, not a model of tubes, baffles or seeing.
