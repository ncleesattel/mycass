//! Gravitational sag of the primary, from the plop plate model.
//!
//! The optical design supplies the diameter and the conic sagitta. plop turns
//! that blank, on the chosen cell, into a surface error. Piston and tilt are
//! removed. The curvature is kept, so the focuser in the ray trace can show
//! the focus shift and then the figure that remains.

use plop::fem::Plate;
use plop::model::{Cell, CellKind, Glass, LateralSupport, Mirror};

use crate::figure::PrimaryFigure;
use crate::optics::Design;

/// Rings in the plate mesh. Eight is plop's working default: the bending of a
/// cell is smooth, and a finer mesh only slows the factorisation.
pub const MESH_RINGS: usize = 8;

/// What the user sets on top of the optical prescription.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CellSetup {
    pub edge_thickness_mm: f64,
    pub glass: Glass,
    pub flat_back: bool,
    /// Open the blank to the axial secondary diameter.
    pub perforated: bool,
    /// Tube elevation. 90° is the zenith, where the axial load is the weight.
    pub altitude_deg: f64,
    pub lateral: LateralSupport,
    pub cell: Cell,
}

impl Default for CellSetup {
    fn default() -> Self {
        let mut cell = Cell::default();
        cell.kind = CellKind::Three;
        cell.apply_kind_defaults();
        Self {
            edge_thickness_mm: 8.0,
            glass: Glass::Borosilicate,
            flat_back: true,
            perforated: true,
            altitude_deg: 90.0,
            lateral: LateralSupport::Sling,
            cell,
        }
    }
}

/// Blank geometry. Rebuilding the stiffness matrix is the slow step, so the
/// app keeps the factored plate while only the pads move.
#[derive(Clone, Debug, PartialEq)]
pub struct PlateKey {
    pub diameter_mm: f64,
    pub sagitta_mm: f64,
    pub edge_thickness_mm: f64,
    pub glass: Glass,
    pub flat_back: bool,
    pub hole_mm: f64,
}

/// Everything the sag depends on.
#[derive(Clone, Debug, PartialEq)]
pub struct FigureKey {
    pub plate: PlateKey,
    pub altitude_deg: f64,
    pub lateral: LateralSupport,
    pub cell: Cell,
}

/// Identifies an optimisation so a late result is not applied to a blank the
/// user has already changed.
#[derive(Clone, Debug, PartialEq)]
pub struct OptStamp {
    pub mirror: Mirror,
    pub altitude_deg: f64,
    pub lateral: LateralSupport,
    pub kind: CellKind,
    pub rotation_deg: f64,
}

pub fn figure_key(design: &Design, setup: &CellSetup) -> FigureKey {
    FigureKey {
        plate: PlateKey {
            diameter_mm: design.input.primary_diameter_mm,
            sagitta_mm: design.primary_sagitta_mm,
            edge_thickness_mm: setup.edge_thickness_mm,
            glass: setup.glass,
            flat_back: setup.flat_back,
            hole_mm: hole_mm(design, setup),
        },
        altitude_deg: setup.altitude_deg,
        lateral: setup.lateral,
        cell: setup.cell.clone(),
    }
}

fn hole_mm(design: &Design, setup: &CellSetup) -> f64 {
    if setup.perforated {
        design.secondary_min_diameter_mm.max(0.0)
    } else {
        0.0
    }
}

/// The blank plop solves: the primary's diameter, and a focal ratio whose
/// paraxial sagitta equals the figured conic.
pub fn blank(design: &Design, setup: &CellSetup) -> Result<Mirror, String> {
    let mut mirror = Mirror::default();
    mirror.diameter_m = design.input.primary_diameter_mm * 1e-3;
    mirror.edge_thickness_m = setup.edge_thickness_mm * 1e-3;
    mirror.flat_back = setup.flat_back;
    mirror.apply_glass(setup.glass);
    mirror.hole_diameter_m = hole_mm(design, setup) * 1e-3;
    let sag = design.primary_sagitta_mm * 1e-3;
    if !(sag > 0.0) {
        return Err("The primary sagitta is not a positive depth.".into());
    }
    let radius = mirror.radius();
    let focal = radius * radius / (4.0 * sag);
    if !(mirror.diameter_m > 0.0) {
        return Err("The primary diameter is not positive.".into());
    }
    mirror.focal_ratio = focal / mirror.diameter_m;
    mirror.validate()?;
    Ok(mirror)
}

pub fn opt_stamp(design: &Design, setup: &CellSetup) -> Result<OptStamp, String> {
    Ok(OptStamp {
        mirror: blank(design, setup)?,
        altitude_deg: setup.altitude_deg,
        lateral: setup.lateral,
        kind: setup.cell.kind,
        rotation_deg: setup.cell.rotation_deg,
    })
}

pub fn build_plate(design: &Design, setup: &CellSetup) -> Result<Plate, String> {
    let mirror = blank(design, setup)?;
    Plate::build(&mirror, MESH_RINGS)
}

/// Sag of `plate` on `setup`'s cell, as a Zernike figure in the mycass frame.
///
/// plop's height is positive toward the sky. In mycass the sky is −z, so the
/// surface error added to the conic is the opposite of that height.
pub fn figure_from_plate(
    plate: &Plate,
    design: &Design,
    setup: &CellSetup,
) -> Result<PrimaryFigure, String> {
    let mirror = blank(design, setup)?;
    let mut cell = setup.cell.clone();
    cell.clamp_params();
    let supports = cell.positions(mirror.radius());
    let surface = plate.evaluate(&mirror, &supports, setup.altitude_deg, setup.lateral)?;
    let radius_mm = design.input.primary_diameter_mm / 2.0;
    let nodes_mm: Vec<[f64; 2]> = plate
        .nodes
        .iter()
        .map(|p| [p[0] * 1e3, p[1] * 1e3])
        .collect();
    // Positive plop displacement is toward the sky, which is −z here.
    let sag_mm: Vec<f64> = surface.plane.iter().map(|w| -w * 1e3).collect();
    PrimaryFigure::fit(
        radius_mm,
        &nodes_mm,
        &plate.nodal_area,
        &sag_mm,
        surface.rms_plane * 1e9,
        surface.pv_plane * 1e9,
        surface.rms_refocus * 1e9,
        surface.pv_refocus * 1e9,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::optics::{DesignInput, DesignKind, compute};
    use crate::trace::{Misalignment, System};

    fn classical() -> Design {
        compute(&DesignInput::default()).unwrap()
    }

    #[test]
    fn three_point_sag_is_fitted_and_steers_a_ray() {
        let design = classical();
        let mut setup = CellSetup::default();
        // A 200 mm blank at 20 mm is stiff. Eight millimetres leaves a sag the
        // Airy disk can show; the slider in the window starts there too.
        setup.edge_thickness_mm = 8.0;
        let plate = build_plate(&design, &setup).unwrap();
        let figure = figure_from_plate(&plate, &design, &setup).unwrap();
        assert!(
            figure.rms_refocus_nm > 20.0,
            "refocused RMS {} nm (fixed-focus {} nm) is too small to matter",
            figure.rms_refocus_nm,
            figure.rms_nm
        );
        assert!(
            figure.fit_residual_nm < figure.rms_nm * 0.35 + 1.0,
            "fit residual {} nm of surface RMS {} nm",
            figure.fit_residual_nm,
            figure.rms_nm
        );

        let ideal = System::from_design(&design, &Misalignment::default());
        let sagged = ideal.clone().with_primary_figure(figure);
        let height = design.input.primary_diameter_mm * 0.35;
        let plain = ideal.trace_to_exit(height, 0.0, (0.0, 0.0)).unwrap();
        let bent = sagged.trace_to_exit(height, 0.0, (0.0, 0.0)).unwrap();
        let turn = (plain.dir.x - bent.dir.x).hypot(plain.dir.y - bent.dir.y);
        assert!(turn > 1e-7, "exit ray turned by only {turn} rad");
        assert!((plain.path_mm - bent.path_mm).abs() > 1e-7);
    }

    #[test]
    fn the_blank_uses_the_conic_sagitta() {
        let design = compute(&DesignInput {
            kind: DesignKind::Classical,
            ..DesignInput::default()
        })
        .unwrap();
        let mirror = blank(&design, &CellSetup::default()).unwrap();
        let sag_mm = mirror.sagitta() * 1e3;
        assert!(
            (sag_mm - design.primary_sagitta_mm).abs() < 1e-9,
            "{sag_mm}"
        );
    }
}
