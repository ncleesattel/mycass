//! The desktop window: inputs, prescription, and a scale layout.

use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;
use plop::model::{CellKind, Glass, LateralSupport};

use crate::cell::{self, CellSetup};
use crate::figure::PrimaryFigure;
use crate::flattener::{
    self, CLEAR_RADIUS_MM, FULL_FRAME_HALF_DIAGONAL_MM, Flattener, FlattenerReport,
};
use crate::optics::{self, Design, DesignError, DesignInput, DesignKind, FieldDriver, FocalDriver};
use crate::oslo;
use crate::pdf;
use crate::report;
use crate::setup::{self, Setup};
use crate::spot::{self, FieldExtent, SensorFocus, SpotDiagram, SpotSettings};
use crate::star::{self, ImageModel, StarImage, StarResult, StarSettings};
use crate::trace::{Misalignment, Ray, Stop, Vec3};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Prescription,
    Collimation,
    Spots,
    Cell,
}

/// The last star simulation and the inputs it was made from.
struct StarCache {
    input: DesignInput,
    settings: StarSettings,
    flattener: Option<Flattener>,
    figure: Option<PrimaryFigure>,
    spider_mm: f64,
    result: Result<StarResult, String>,
    textures: Option<[egui::TextureHandle; 3]>,
}

/// The last spot diagram and the inputs it was made from.
struct SpotCache {
    input: DesignInput,
    settings: SpotSettings,
    flattener: Option<Flattener>,
    mis: Misalignment,
    figure: Option<PrimaryFigure>,
    spider_mm: f64,
    result: Result<SpotDiagram, String>,
}

struct CellOpt {
    stamp: cell::OptStamp,
    result: Result<plop::model::Cell, String>,
}

/// A star simulation running off the interface thread.
struct StarJob {
    input: DesignInput,
    settings: StarSettings,
    flattener: Option<Flattener>,
    figure: Option<PrimaryFigure>,
    spider_mm: f64,
    stop: Stop,
    rx: mpsc::Receiver<Result<StarResult, String>>,
}

/// A spot diagram running off the interface thread.
struct SpotJob {
    input: DesignInput,
    settings: SpotSettings,
    flattener: Option<Flattener>,
    mis: Misalignment,
    figure: Option<PrimaryFigure>,
    spider_mm: f64,
    stop: Stop,
    rx: mpsc::Receiver<Result<SpotDiagram, String>>,
}

/// A plate rebuild. Pad-only changes reuse the factored plate on the interface thread.
struct CellSolve {
    key: cell::FigureKey,
    rx: mpsc::Receiver<Result<(plop::fem::Plate, PrimaryFigure), String>>,
}

struct PdfJob {
    rx: mpsc::Receiver<Result<(), String>>,
}

pub struct MyCass {
    input: DesignInput,
    status: String,
    copied_at: Option<Instant>,
    tab: Tab,
    star: StarSettings,
    star_cache: Option<StarCache>,
    spot: SpotSettings,
    spot_cache: Option<SpotCache>,
    /// The optimised flattener and the telescope inputs it was made for.
    flattener: Option<(DesignInput, FlattenerReport)>,
    flattener_on: bool,
    flattener_job: Option<mpsc::Receiver<(DesignInput, f64, Result<FlattenerReport, String>)>>,
    flattener_error: Option<String>,
    spacing_offset_mm: f64,
    cell: CellSetup,
    cell_on: bool,
    /// Factored plate, kept while only the pads or the altitude change.
    plate: Option<(cell::PlateKey, plop::fem::Plate)>,
    cell_cache: Option<(cell::FigureKey, Result<PrimaryFigure, String>)>,
    cell_job: Option<mpsc::Receiver<CellOpt>>,
    cell_note: Option<String>,
    spider_on: bool,
    /// Width of each vane, millimetres, from 0.5 to 2.5.
    spider_thickness_mm: f64,
    field_driver: FieldDriver,
    /// Illuminated secondary. Drives the full field when that radio is selected.
    secondary_diameter_mm: f64,
    /// Last flattener lens to the sensor.
    sensor_distance_mm: f64,
    field_error: Option<String>,
    star_job: Option<StarJob>,
    spot_job: Option<SpotJob>,
    cell_solve: Option<CellSolve>,
    pdf_job: Option<PdfJob>,
    /// Residual sag picture for the current primary figure: figure, hole radius, texture, scale nm.
    sag_map: Option<(PrimaryFigure, f64, egui::TextureHandle, f64)>,
}

impl MyCass {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        let input = DesignInput::default();
        let secondary_diameter_mm = optics::secondary_for_field(&input).unwrap_or(60.0);
        Self {
            input,
            status: String::new(),
            copied_at: None,
            tab: Tab::Prescription,
            star: StarSettings::default(),
            star_cache: None,
            spot: SpotSettings::default(),
            spot_cache: None,
            flattener: None,
            flattener_on: false,
            flattener_job: None,
            flattener_error: None,
            spacing_offset_mm: 0.0,
            cell: CellSetup::default(),
            cell_on: false,
            plate: None,
            cell_cache: None,
            cell_job: None,
            cell_note: None,
            spider_on: true,
            spider_thickness_mm: 1.0,
            field_driver: FieldDriver::FullField,
            secondary_diameter_mm,
            sensor_distance_mm: flattener::TARGET_BACK_FOCUS_MM,
            field_error: None,
            star_job: None,
            spot_job: None,
            cell_solve: None,
            pdf_job: None,
            sag_map: None,
        }
    }

    fn cancel_traces(&mut self) {
        if let Some(job) = self.star_job.take() {
            job.stop.cancel();
        }
        if let Some(job) = self.spot_job.take() {
            job.stop.cancel();
        }
        self.cell_solve = None;
    }

    /// Vane width the ray trace should use. Zero leaves the pupil clear.
    fn spider_mm(&self) -> f64 {
        if self.spider_on {
            self.spider_thickness_mm.clamp(0.5, 2.5)
        } else {
            0.0
        }
    }

    /// Keep full field and secondary diameter on the same telescope.
    fn reconcile_field(&mut self) {
        self.field_error = None;
        match self.field_driver {
            FieldDriver::FullField => match optics::secondary_for_field(&self.input) {
                Ok(diameter) => self.secondary_diameter_mm = diameter,
                Err(error) => self.field_error = Some(error.to_string()),
            },
            FieldDriver::SecondaryDiameter => {
                match optics::field_for_secondary(&self.input, self.secondary_diameter_mm) {
                    Ok(field) => self.input.full_field_deg = field,
                    Err(error) => self.field_error = Some(error.to_string()),
                }
            }
        }
    }

    fn apply_sensor_spacing(&mut self) {
        if let Some((_, report)) = &self.flattener {
            self.spacing_offset_mm = self.sensor_distance_mm - report.flattener.back_focus_mm;
        }
    }

    /// The flattener at the requested sensor distance, whether or not the switch is on.
    fn report_flattener(&self) -> Option<Flattener> {
        self.flattener.as_ref().map(|(_, report)| Flattener {
            spacing_offset_mm: self.spacing_offset_mm,
            ..report.flattener
        })
    }

    fn solved_figure(&self) -> Option<PrimaryFigure> {
        self.cell_cache
            .as_ref()
            .and_then(|(_, result)| result.as_ref().ok())
            .cloned()
    }

    /// The primary figure the ray trace should add, when Cell sag is on and the solve succeeded.
    fn traced_figure(&self) -> Option<PrimaryFigure> {
        if !self.cell_on {
            return None;
        }
        self.cell_cache
            .as_ref()
            .and_then(|(_, result)| result.as_ref().ok())
            .cloned()
    }

    /// The flattener every view should trace through, if it is switched on.
    fn active_flattener(&self) -> Option<Flattener> {
        if !self.flattener_on {
            return None;
        }
        self.flattener.as_ref().map(|(_, report)| Flattener {
            spacing_offset_mm: self.spacing_offset_mm,
            ..report.flattener
        })
    }

    fn start_optimise(&mut self, ctx: &egui::Context, design: &Design) {
        let (sender, receiver) = mpsc::channel();
        let design = design.clone();
        let sensor_distance_mm = self.sensor_distance_mm;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result =
                flattener::optimise(&design, FULL_FRAME_HALF_DIAGONAL_MM, sensor_distance_mm);
            let _ = sender.send((design.input, sensor_distance_mm, result));
            ctx.request_repaint();
        });
        self.flattener_job = Some(receiver);
        self.flattener_error = None;
    }

    /// Pick up a finished optimisation and drop a flattener made for other inputs.
    fn poll_flattener(&mut self, ctx: &egui::Context) {
        if let Some(receiver) = &self.flattener_job {
            match receiver.try_recv() {
                Ok((input, sensor_distance_mm, result)) => {
                    self.flattener_job = None;
                    if input == self.input
                        && (sensor_distance_mm - self.sensor_distance_mm).abs() < 1e-6
                    {
                        match result {
                            Ok(report) => {
                                self.spacing_offset_mm =
                                    self.sensor_distance_mm - report.flattener.back_focus_mm;
                                self.flattener = Some((input, report));
                                self.flattener_on = true;
                            }
                            Err(error) => self.flattener_error = Some(error),
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(100))
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.flattener_job = None;
                    self.flattener_error = Some("The optimiser stopped unexpectedly.".to_string());
                }
            }
        }
        if self
            .flattener
            .as_ref()
            .is_some_and(|(input, _)| *input != self.input)
        {
            self.flattener = None;
            self.flattener_on = false;
            self.spacing_offset_mm = 0.0;
        }
    }

    fn poll_cell(&mut self, ctx: &egui::Context) {
        let Some(receiver) = &self.cell_job else {
            return;
        };
        match receiver.try_recv() {
            Ok(opt) => {
                self.cell_job = None;
                match opt.result {
                    Ok(cell) if self.opt_stamp().as_ref() == Some(&opt.stamp) => {
                        self.cell.cell = cell;
                        self.cell_note = Some(
                            "Support radii set for the smallest sag after refocus.".to_string(),
                        );
                    }
                    Ok(_) => {
                        self.cell_note = Some(
                            "That optimisation was for a different blank, so it was left unused."
                                .to_string(),
                        );
                    }
                    Err(error) => self.cell_note = Some(error),
                }
            }
            Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
            Err(mpsc::TryRecvError::Disconnected) => {
                self.cell_job = None;
                self.cell_note = Some("The cell optimisation stopped unexpectedly.".to_string());
            }
        }
    }

    fn opt_stamp(&self) -> Option<cell::OptStamp> {
        let design = optics::compute(&self.input).ok()?;
        cell::opt_stamp(&design, &self.cell).ok()
    }

    fn start_cell_optimise(&mut self, ctx: &egui::Context, design: &Design) {
        let stamp = match cell::opt_stamp(design, &self.cell) {
            Ok(stamp) => stamp,
            Err(error) => {
                self.cell_note = Some(error);
                return;
            }
        };
        let mirror = stamp.mirror.clone();
        let cell = self.cell.cell.clone();
        let altitude = self.cell.altitude_deg;
        let lateral = self.cell.lateral;
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = plop::optimize::minimize(
                &mirror,
                cell::MESH_RINGS,
                &cell,
                true,
                altitude,
                lateral,
                |_, _, _| {},
                &AtomicBool::new(false),
            )
            .map(|report| report.cell);
            let _ = sender.send(CellOpt { stamp, result });
            ctx.request_repaint();
        });
        self.cell_job = Some(receiver);
        self.cell_note = None;
    }

    /// Solve the plate when the blank or the cell changed.
    ///
    /// Rebuilding the stiffness matrix runs on a worker. Moving a pad only
    /// backsolves the cached plate, which stays on the interface thread.
    fn ensure_cell(&mut self, design: &Design, ctx: &egui::Context) {
        self.cell.cell.clamp_params();
        let key = cell::figure_key(design, &self.cell);
        if self
            .cell_cache
            .as_ref()
            .is_some_and(|(cached, _)| cached == &key)
        {
            return;
        }
        if self.cell_solve.as_ref().is_some_and(|job| job.key == key) {
            let message = self.cell_solve.as_ref().unwrap().rx.try_recv();
            match message {
                Ok(Ok((plate, figure))) => {
                    self.plate = Some((key.plate.clone(), plate));
                    self.cell_cache = Some((key, Ok(figure)));
                    self.cell_solve = None;
                }
                Ok(Err(error)) => {
                    self.plate = None;
                    self.cell_cache = Some((key, Err(error)));
                    self.cell_solve = None;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(40));
                }
                Err(mpsc::TryRecvError::Disconnected) => self.cell_solve = None,
            }
            return;
        }
        let plate_ready = self
            .plate
            .as_ref()
            .is_some_and(|(plate_key, _)| plate_key == &key.plate);
        if plate_ready {
            let result = match self.plate.as_ref() {
                Some((_, plate)) => cell::figure_from_plate(plate, design, &self.cell),
                None => Err("The plate model is missing.".to_string()),
            };
            self.cell_cache = Some((key, result));
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let design = design.clone();
        let setup = self.cell.clone();
        let repaint = ctx.clone();
        thread::spawn(move || {
            let result = (|| {
                let plate = cell::build_plate(&design, &setup)?;
                let figure = cell::figure_from_plate(&plate, &design, &setup)?;
                Ok((plate, figure))
            })();
            let _ = sender.send(result);
            repaint.request_repaint();
        });
        self.cell_solve = Some(CellSolve { key, rx: receiver });
        ctx.request_repaint_after(Duration::from_millis(40));
    }

    fn spider_section(&mut self, ui: &mut egui::Ui) {
        ui.add_space(12.0);
        ui.separator();
        ui.label(egui::RichText::new("Spider").strong());
        ui.label(
            egui::RichText::new(
                "Four vanes hold the secondary on the diagonals, clear of the horizontal and \
                 vertical. Each vane stops the light that hits it, which puts diagonal spikes \
                 on the diffraction image and removes those rays from the spots.",
            )
            .weak()
            .small(),
        );
        ui.checkbox(&mut self.spider_on, "Spider vanes");
        ui.add_enabled_ui(self.spider_on, |ui| {
            number_row(
                ui,
                "Vane thickness",
                &mut self.spider_thickness_mm,
                0.05,
                0.5,
                2.5,
                " mm",
            );
        });
    }

    fn cell_section(&mut self, ui: &mut egui::Ui, design: &Result<Design, DesignError>) {
        ui.add_space(12.0);
        ui.separator();
        ui.label(egui::RichText::new("Primary cell").strong());
        ui.label(
            egui::RichText::new(
                "The ideal conic is sent to plop. The sag it returns is added to that conic \
                 when Cell sag is on, in the Airy disk, the diffraction images and the spots.",
            )
            .weak()
            .small(),
        );
        ui.checkbox(&mut self.cell_on, "Cell sag").on_hover_text(
            "Trace the primary as the design conic plus the cell's gravitational sag.",
        );
        if let Ok(design) = design {
            ui.label(
                egui::RichText::new(format!(
                    "Ideal conic sagitta {:.3} mm",
                    design.primary_sagitta_mm
                ))
                .weak()
                .small(),
            );
        }

        number_row(
            ui,
            "Edge thickness",
            &mut self.cell.edge_thickness_mm,
            0.1,
            1.0,
            80.0,
            " mm",
        );
        ui.label(
            egui::RichText::new(
                "Bending follows the inverse cube of the edge thickness. The starting value is thin \
                 so the Airy disk changes when Cell sag is switched on; a finished mirror is often thicker.",
            )
            .weak()
            .small(),
        );
        ui.label("Glass");
        egui::ComboBox::from_id_salt("cell_glass")
            .selected_text(self.cell.glass.label())
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for glass in Glass::all() {
                    if glass == Glass::Custom {
                        continue;
                    }
                    ui.selectable_value(&mut self.cell.glass, glass, glass.label());
                }
            });
        ui.checkbox(&mut self.cell.flat_back, "Flat back");
        ui.checkbox(
            &mut self.cell.perforated,
            "Central hole (axial secondary size)",
        );
        number_row(
            ui,
            "Altitude",
            &mut self.cell.altitude_deg,
            0.5,
            0.0,
            90.0,
            " °",
        );
        ui.horizontal(|ui| {
            ui.radio_value(&mut self.cell.lateral, LateralSupport::Sling, "Sling");
            ui.radio_value(&mut self.cell.lateral, LateralSupport::Glued, "Glued pads");
        });

        ui.label("Cell");
        let kind_before = self.cell.cell.kind;
        egui::ComboBox::from_id_salt("cell_kind")
            .selected_text(self.cell.cell.kind.label())
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for kind in [
                    CellKind::Three,
                    CellKind::Six,
                    CellKind::Nine,
                    CellKind::Eighteen,
                    CellKind::TwentySeven,
                ] {
                    ui.selectable_value(&mut self.cell.cell.kind, kind, kind.label());
                }
            });
        if self.cell.cell.kind != kind_before {
            self.cell.cell.apply_kind_defaults();
        }
        let kind = self.cell.cell.kind;
        if matches!(
            kind,
            CellKind::Nine | CellKind::Eighteen | CellKind::TwentySeven
        ) {
            number_row(
                ui,
                "Inner radius",
                &mut self.cell.cell.r1,
                0.002,
                0.12,
                0.92,
                "",
            );
            number_row(
                ui,
                "Outer radius",
                &mut self.cell.cell.r2,
                0.002,
                0.12,
                0.92,
                "",
            );
        } else {
            number_row(
                ui,
                "Support radius",
                &mut self.cell.cell.r1,
                0.002,
                0.12,
                0.92,
                "",
            );
        }
        if !matches!(kind, CellKind::Three) {
            number_row(
                ui,
                "Pad spacing",
                &mut self.cell.cell.spacing_deg,
                0.1,
                6.0,
                80.0,
                " °",
            );
        }
        number_row(
            ui,
            "Rotation",
            &mut self.cell.cell.rotation_deg,
            0.5,
            -180.0,
            180.0,
            " °",
        );
        ui.label(
            egui::RichText::new(
                "Radii are fractions of the mirror radius. 90° altitude is the zenith.",
            )
            .weak()
            .small(),
        );

        let ctx = ui.ctx().clone();
        let running = self.cell_job.is_some();
        if ui
            .add_enabled(
                design.is_ok() && !running,
                egui::Button::new("Optimise cell"),
            )
            .on_hover_text("Move the support radii to minimise the sag that remains after refocus.")
            .clicked()
        {
            if let Ok(design) = design {
                self.start_cell_optimise(&ctx, design);
            }
        }
        if running {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Moving the support radii…");
            });
        }
        if let Some(note) = &self.cell_note {
            ui.label(egui::RichText::new(note).weak().small());
        }
        match self.cell_cache.as_ref().map(|(_, result)| result) {
            Some(Ok(figure)) => {
                ui.label(
                    egui::RichText::new(format!(
                        "Fixed focus   {:>7.1} nm RMS   {:>7.1} nm PV\n\
                         After refocus {:>7.1} nm RMS   {:>7.1} nm PV\n\
                         {:.3} λ surface at 550 nm after refocus\n\
                         Zernike fit residual {:.1} nm RMS",
                        figure.rms_nm,
                        figure.pv_nm,
                        figure.rms_refocus_nm,
                        figure.pv_refocus_nm,
                        figure.rms_refocus_nm / 550.0,
                        figure.fit_residual_nm,
                    ))
                    .monospace(),
                );
            }
            Some(Err(error)) => {
                ui.label(egui::RichText::new(error).color(ui.visuals().warn_fg_color));
            }
            None => {}
        }
    }

    fn flattener_section(&mut self, ui: &mut egui::Ui, design: &Design) {
        ui.add_space(10.0);
        ui.separator();
        ui.label(egui::RichText::new("Flattener").strong());
        ui.label(
            egui::RichText::new(
                "TSRCFlat3-like, assumed design. TS publishes no lens data, so this is two \
                 air-spaced lenses at about 1.0×, optimised to flatten a full-frame sensor \
                 (36 × 24 mm) on this telescope at the F, d and C lines.",
            )
            .weak()
            .small(),
        );
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            let running = self.flattener_job.is_some();
            if ui
                .add_enabled(!running, egui::Button::new("Optimise flattener"))
                .clicked()
            {
                self.start_optimise(&ctx, design);
            }
            if running {
                ui.spinner();
                ui.label("Trying every glass pair…");
            }
        });
        if let Some(error) = &self.flattener_error {
            ui.label(egui::RichText::new(error).color(ui.visuals().warn_fg_color));
        }
        if number_row(
            ui,
            "Last lens to sensor",
            &mut self.sensor_distance_mm,
            0.1,
            15.0,
            250.0,
            " mm",
        ) {
            self.apply_sensor_spacing();
        }
        ui.label(
            egui::RichText::new(
                "The optimiser places the sensor this far behind the last lens. \
                 Changing the distance moves the lenses and refocuses until you optimise again.",
            )
            .weak()
            .small(),
        );
        if let Some((_, report)) = &self.flattener {
            ui.label(
                egui::RichText::new(flattener_table(report, self.spacing_offset_mm)).monospace(),
            );
            if self.spacing_offset_mm.abs() > 0.05 {
                ui.label(
                    egui::RichText::new(format!(
                        "Last lens to sensor is {:+.2} mm from the optimised distance.",
                        self.spacing_offset_mm
                    ))
                    .weak()
                    .small(),
                );
            }
        }
    }

    fn input_panel(&mut self, ui: &mut egui::Ui, design: &Result<Design, DesignError>) {
        ui.heading("mycass");
        ui.label("Cassegrain designer");
        ui.add_space(8.0);

        ui.label("Design");
        egui::ComboBox::from_id_salt("design_kind")
            .selected_text(self.input.kind.label())
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for kind in DesignKind::ALL {
                    ui.selectable_value(&mut self.input.kind, kind, kind.label());
                }
            });

        ui.add_space(8.0);
        length_row(ui, "Primary diameter", &mut self.input.primary_diameter_mm);
        if length_row(
            ui,
            "Primary focal length",
            &mut self.input.primary_focal_length_mm,
        ) {
            optics::sync_driver(&mut self.input);
        }

        ui.add_space(8.0);
        ui.label("Edit either one. The other follows.");
        if ui
            .radio_value(
                &mut self.input.driver,
                FocalDriver::SystemFocalLength,
                "System focal length",
            )
            .changed()
        {
            optics::sync_driver(&mut self.input);
        }
        if length_row(ui, "", &mut self.input.system_focal_length_mm) {
            self.input.driver = FocalDriver::SystemFocalLength;
            optics::sync_driver(&mut self.input);
        }
        if ui
            .radio_value(
                &mut self.input.driver,
                FocalDriver::Magnification,
                "Secondary magnification",
            )
            .changed()
        {
            optics::sync_driver(&mut self.input);
        }
        if number_row(ui, "", &mut self.input.magnification, 0.01, 0.1, 80.0, "") {
            self.input.driver = FocalDriver::Magnification;
            optics::sync_driver(&mut self.input);
        }

        ui.add_space(8.0);
        length_row(ui, "Back focal length", &mut self.input.back_focal_mm);

        ui.add_space(8.0);
        ui.label("Edit either one. The other follows.");
        if ui
            .radio_value(&mut self.field_driver, FieldDriver::FullField, "Full field")
            .changed()
        {
            self.reconcile_field();
        }
        if number_row(
            ui,
            "",
            &mut self.input.full_field_deg,
            0.01,
            0.0,
            60.0,
            " °",
        ) {
            self.field_driver = FieldDriver::FullField;
            self.reconcile_field();
        }
        if ui
            .radio_value(
                &mut self.field_driver,
                FieldDriver::SecondaryDiameter,
                "Secondary diameter",
            )
            .changed()
        {
            self.reconcile_field();
        }
        if length_row(ui, "", &mut self.secondary_diameter_mm) {
            self.field_driver = FieldDriver::SecondaryDiameter;
            self.reconcile_field();
        }
        if let Some(error) = &self.field_error {
            ui.label(
                egui::RichText::new(error)
                    .color(ui.visuals().warn_fg_color)
                    .small(),
            );
        }
        if let Ok(design) = design {
            ui.label(
                egui::RichText::new(format!(
                    "Image diameter {:.2} mm. On axis the secondary is at least {:.2} mm.",
                    design.image_diameter_mm, design.secondary_min_diameter_mm
                ))
                .weak(),
            );
        }

        self.cell_section(ui, design);
        self.spider_section(ui);

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(design.is_ok(), egui::Button::new("Copy report"))
                .clicked()
            {
                if let Ok(design) = design {
                    ui.ctx().copy_text(report::report(design));
                    self.copied_at = Some(Instant::now());
                    self.status = "Copied the report.".to_string();
                }
            }
            if ui
                .add_enabled(design.is_ok(), egui::Button::new("Save"))
                .clicked()
            {
                self.save();
            }
            if ui.button("Open").clicked() {
                self.open();
            }
        });
        ui.horizontal(|ui| {
            if ui
                .add_enabled(design.is_ok(), egui::Button::new("Export OSLO lens"))
                .clicked()
            {
                if let Ok(design) = design {
                    self.export_oslo(design);
                }
            }
            if ui
                .add_enabled(
                    design.is_ok() && self.pdf_job.is_none(),
                    egui::Button::new("Export PDF"),
                )
                .clicked()
            {
                if let Ok(design) = design {
                    self.export_pdf(design);
                }
            }
        });

        if let Some(copied) = self.copied_at {
            if copied.elapsed() < Duration::from_secs(2) {
                ui.ctx().request_repaint_after(Duration::from_millis(200));
            }
        }
        if !self.status.is_empty() {
            ui.add_space(6.0);
            ui.label(egui::RichText::new(&self.status).weak());
        }

        ui.add_space(16.0);
        ui.separator();
        ui.label(
            egui::RichText::new(
                "Lengths are millimetres. Back focus is measured from the primary vertex. \
                 The field is the full angle on the sky. Sagitta is the true depth of the conic.",
            )
            .weak()
            .small(),
        );
    }

    fn result_panel(&mut self, ui: &mut egui::Ui, design: &Result<Design, DesignError>) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, Tab::Prescription, "Prescription");
            ui.selectable_value(&mut self.tab, Tab::Collimation, "Collimation");
            ui.selectable_value(&mut self.tab, Tab::Spots, "Spot diagram");
            ui.selectable_value(&mut self.tab, Tab::Cell, "plop");
            ui.separator();
            ui.add_enabled(
                self.flattener.is_some(),
                egui::Checkbox::new(&mut self.flattener_on, "Flattener on"),
            )
            .on_disabled_hover_text("Optimise a flattener on the Prescription tab first.");
            ui.checkbox(&mut self.cell_on, "Cell sag").on_hover_text(
                "Add plop's primary sag to the Airy disk, the diffraction images and the spots.",
            );
        });
        ui.separator();
        match (self.tab, design) {
            (Tab::Prescription, _) => self.prescription_panel(ui, design),
            (Tab::Collimation, Ok(design)) => self.collimation_panel(ui, design),
            (Tab::Spots, Ok(design)) => self.spot_panel(ui, design),
            (Tab::Cell, Ok(design)) => self.cell_panel(ui, design),
            (Tab::Collimation | Tab::Spots | Tab::Cell, Err(error)) => {
                ui.label(
                    egui::RichText::new(error.to_string())
                        .color(ui.visuals().warn_fg_color)
                        .size(16.0),
                );
            }
        }
    }

    fn collimation_panel(&mut self, ui: &mut egui::Ui, design: &Design) {
        let ctx = ui.ctx().clone();
        self.refresh_star(&ctx, design);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(220.0);
                egui::ScrollArea::vertical()
                    .id_salt("collimation_controls")
                    .show(ui, |ui| self.collimation_controls(ui));
            });
            ui.separator();
            ui.vertical(|ui| self.star_view(ui));
        });
    }

    fn collimation_controls(&mut self, ui: &mut egui::Ui) {
        let mis = &mut self.star.mis;
        ui.label(egui::RichText::new("Secondary").strong());
        number_row(
            ui,
            "Decenter x",
            &mut mis.decenter_x_mm,
            0.005,
            -50.0,
            50.0,
            " mm",
        );
        number_row(
            ui,
            "Decenter y",
            &mut mis.decenter_y_mm,
            0.005,
            -50.0,
            50.0,
            " mm",
        );
        number_row(
            ui,
            "Despace Δz",
            &mut mis.despace_mm,
            0.005,
            -50.0,
            50.0,
            " mm",
        );
        ui.label(
            egui::RichText::new("+ moves the secondary away from the primary.")
                .weak()
                .small(),
        );
        number_row(
            ui,
            "Tilt about x",
            &mut mis.tilt_x_arcmin,
            0.05,
            -120.0,
            120.0,
            " arcmin",
        );
        number_row(
            ui,
            "Tilt about y",
            &mut mis.tilt_y_arcmin,
            0.05,
            -120.0,
            120.0,
            " arcmin",
        );
        ui.label(
            egui::RichText::new("Tilt pivots on the secondary vertex.")
                .weak()
                .small(),
        );

        ui.add_space(8.0);
        ui.label(egui::RichText::new("Primary").strong());
        number_row(
            ui,
            "Tilt about x",
            &mut mis.primary_tilt_x_arcmin,
            0.05,
            -120.0,
            120.0,
            " arcmin",
        );
        number_row(
            ui,
            "Tilt about y",
            &mut mis.primary_tilt_y_arcmin,
            0.05,
            -120.0,
            120.0,
            " arcmin",
        );
        ui.label(
            egui::RichText::new(
                "Tilt pivots on the primary vertex. The camera stays on the tube axis.",
            )
            .weak()
            .small(),
        );

        ui.add_space(8.0);
        ui.label(egui::RichText::new("Star test").strong());
        number_row(
            ui,
            "Focuser travel ±δ",
            &mut self.star.defocus_mm,
            0.02,
            0.0,
            50.0,
            " mm",
        );
        number_row(
            ui,
            "Star field x",
            &mut self.star.field_arcmin.0,
            0.1,
            -600.0,
            600.0,
            " arcmin",
        );
        number_row(
            ui,
            "Star field y",
            &mut self.star.field_arcmin.1,
            0.1,
            -600.0,
            600.0,
            " arcmin",
        );
        number_row(
            ui,
            "Wavelength",
            &mut self.star.wavelength_nm,
            1.0,
            350.0,
            1100.0,
            " nm",
        );

        ui.add_space(8.0);
        ui.radio_value(
            &mut self.star.model,
            ImageModel::Geometric,
            "Geometric (ray trace)",
        );
        ui.radio_value(
            &mut self.star.model,
            ImageModel::Diffraction,
            "Diffraction (FFT)",
        );
        ui.add_space(8.0);
        if ui.button("Reset").clicked() {
            self.star = StarSettings::default();
        }
    }

    /// Re-run the simulation only when the design or the settings changed.
    ///
    /// The trace runs on a worker. A newer request cancels the one in flight,
    /// and the window keeps the previous image until the new one arrives.
    fn refresh_star(&mut self, ctx: &egui::Context, design: &Design) {
        let figure = self.traced_figure();
        let flattener = self.active_flattener();
        let spider_mm = self.spider_mm();
        let fresh = self.star_cache.as_ref().is_some_and(|cache| {
            cache.input == design.input
                && cache.settings == self.star
                && cache.flattener == flattener
                && cache.figure == figure
                && cache.spider_mm == spider_mm
        });
        if fresh {
            if let Some(job) = self.star_job.take() {
                job.stop.cancel();
            }
            return;
        }
        let same = self.star_job.as_ref().is_some_and(|job| {
            job.input == design.input
                && job.settings == self.star
                && job.flattener == flattener
                && job.figure == figure
                && job.spider_mm == spider_mm
        });
        if same {
            let message = self.star_job.as_ref().unwrap().rx.try_recv();
            match message {
                Ok(result) => {
                    let job = self.star_job.take().unwrap();
                    if result.as_ref().is_err_and(|error| error == star::STOPPED) {
                        return;
                    }
                    let textures = result.as_ref().ok().map(|result| {
                        [
                            star_texture(ctx, "intra", &result.intra),
                            star_texture(ctx, "focus", &result.focus),
                            star_texture(ctx, "extra", &result.extra),
                        ]
                    });
                    self.star_cache = Some(StarCache {
                        input: job.input,
                        settings: job.settings,
                        flattener: job.flattener,
                        figure: job.figure,
                        spider_mm: job.spider_mm,
                        result,
                        textures,
                    });
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(40));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.star_job = None;
                }
            }
            return;
        }
        if let Some(job) = self.star_job.take() {
            job.stop.cancel();
        }
        let (sender, receiver) = mpsc::channel();
        let stop = Stop::flag().0;
        let worker_stop = stop.clone();
        let input = design.input.clone();
        let design = design.clone();
        let settings = self.star;
        let flattener_job = flattener.clone();
        let figure_job = figure.clone();
        let repaint = ctx.clone();
        thread::spawn(move || {
            let result = star::simulate(
                &design,
                &settings,
                flattener_job.as_ref(),
                figure_job.as_ref(),
                spider_mm,
                &worker_stop,
            );
            let _ = sender.send(result);
            repaint.request_repaint();
        });
        self.star_job = Some(StarJob {
            input,
            settings: self.star,
            flattener,
            figure,
            spider_mm,
            stop,
            rx: receiver,
        });
        ctx.request_repaint_after(Duration::from_millis(40));
    }

    fn star_view(&self, ui: &mut egui::Ui) {
        if self.star_job.is_some() {
            ui.label(egui::RichText::new("Computing the star…").strong());
        }
        let Some(cache) = &self.star_cache else {
            return;
        };
        let warn = ui.visuals().warn_fg_color;
        let (result, textures) = match (&cache.result, &cache.textures) {
            (Ok(result), Some(textures)) => (result, textures),
            (Err(error), _) => {
                ui.label(egui::RichText::new(error).color(warn).size(16.0));
                return;
            }
            _ => return,
        };
        let travel = cache.settings.defocus_mm.abs();
        let side = ((ui.available_width() - 20.0) / 3.0)
            .min(ui.available_height() - 170.0)
            .clamp(120.0, 480.0);
        ui.horizontal(|ui| {
            draw_star(
                ui,
                &textures[0],
                &result.intra,
                side,
                &format!("intra-focal  −{travel:.2} mm"),
            );
            draw_star(ui, &textures[1], &result.focus, side, "best focus");
            draw_star(
                ui,
                &textures[2],
                &result.extra,
                side,
                &format!("extra-focal  +{travel:.2} mm"),
            );
        });

        ui.add_space(6.0);
        if let Some(warning) = &result.warning {
            ui.label(egui::RichText::new(warning).color(warn));
        }
        let lines = [
            format!(
                "{:<26} {:+.4} mm  (+ is away from the primary)",
                "Best focus shift", result.focus_shift_mm
            ),
            format!(
                "{:<26} {:.2} arcsec",
                "Pointing shift", result.pointing_shift_arcsec
            ),
            format!(
                "{:<26} x {:+.1} µm, y {:+.1} µm  (extra-focal)",
                "Shadow offset in donut", result.shadow_offset_um.0, result.shadow_offset_um.1
            ),
            format!(
                "{:<26} {:.2} µm",
                "RMS spot at best focus", result.rms_spot_um
            ),
        ];
        ui.label(egui::RichText::new(lines.join("\n")).monospace());
        self.cell_trace_note(ui);
        self.spider_note(ui, cache.spider_mm);
        ui.label(
            egui::RichText::new(
                "Seen looking along the light toward the camera, +y up and +x right. \
                 The star is re-pointed so it lands where the aligned telescope puts it; \
                 the crosshair marks that spot on the sensor. The best-focus view has its \
                 own, finer scale.",
            )
            .weak()
            .small(),
        );
    }

    fn spider_note(&self, ui: &mut egui::Ui, thickness_mm: f64) {
        if thickness_mm <= 0.0 {
            return;
        }
        ui.label(
            egui::RichText::new(format!(
                "Spider vanes are on, each {thickness_mm:.2} mm wide, on the diagonals."
            ))
            .weak()
            .small(),
        );
    }

    fn cell_trace_note(&self, ui: &mut egui::Ui) {
        if !self.cell_on {
            return;
        }
        match self.cell_cache.as_ref().map(|(_, result)| result) {
            Some(Ok(figure)) => {
                ui.label(
                    egui::RichText::new(format!(
                        "Primary cell sag is on: {:.1} nm RMS after refocus ({:.3} λ at 550 nm). \
                         Best focus has taken out the cell's change of curvature.",
                        figure.rms_refocus_nm,
                        figure.rms_refocus_nm / 550.0
                    ))
                    .weak()
                    .small(),
                );
            }
            Some(Err(error)) => {
                ui.label(
                    egui::RichText::new(format!(
                        "Cell sag failed ({error}). These images use the ideal primary."
                    ))
                    .color(ui.visuals().warn_fg_color),
                );
            }
            None => {
                if self.cell_solve.is_some() {
                    ui.label(
                        egui::RichText::new("Solving the primary cell…")
                            .weak()
                            .small(),
                    );
                }
            }
        }
    }

    fn spot_panel(&mut self, ui: &mut egui::Ui, design: &Design) {
        let ctx = ui.ctx().clone();
        self.refresh_spots(&ctx, design);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(220.0);
                self.spot_controls(ui);
            });
            ui.separator();
            ui.vertical(|ui| self.spot_view(ui));
        });
    }

    fn spot_controls(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new("Sensor").strong());
        ui.radio_value(
            &mut self.spot.focus,
            SensorFocus::Centre,
            "Focus on the centre star",
        );
        ui.radio_value(
            &mut self.spot.focus,
            SensorFocus::Field,
            "Best focus over the field",
        );
        ui.add_space(4.0);
        ui.label(egui::RichText::new("Field").strong());
        ui.radio_value(
            &mut self.spot.field,
            FieldExtent::Design,
            "Design field circle",
        );
        ui.radio_value(
            &mut self.spot.field,
            FieldExtent::FullFrame,
            "Full-frame sensor 36 × 24 mm",
        );
        ui.radio_value(
            &mut self.spot.field,
            FieldExtent::ApsC,
            "APS-C sensor 23.6 × 15.6 mm",
        );
        ui.add_space(4.0);
        number_row(
            ui,
            "Focus offset",
            &mut self.spot.focus_offset_mm,
            0.005,
            -20.0,
            20.0,
            " mm",
        );
        ui.label(
            egui::RichText::new("From the chosen best focus. + moves away from the primary.")
                .weak()
                .small(),
        );
        number_row(
            ui,
            "Wavelength",
            &mut self.spot.wavelength_nm,
            1.0,
            350.0,
            1100.0,
            " nm",
        );
        ui.label(
            egui::RichText::new("Sets the Airy disk and the flattener's glass index.")
                .weak()
                .small(),
        );
        ui.add_space(8.0);
        ui.checkbox(
            &mut self.spot.apply_misalignment,
            "Apply collimation errors",
        );
        ui.label(
            egui::RichText::new("Uses the decenter, despace and tilts from the Collimation tab.")
                .weak()
                .small(),
        );
        ui.add_space(8.0);
        if ui.button("Reset").clicked() {
            self.spot = SpotSettings::default();
        }
    }

    fn refresh_spots(&mut self, ctx: &egui::Context, design: &Design) {
        let figure = self.traced_figure();
        let flattener = self.active_flattener();
        let spider_mm = self.spider_mm();
        let fresh = self.spot_cache.as_ref().is_some_and(|cache| {
            cache.input == design.input
                && cache.settings == self.spot
                && cache.mis == self.star.mis
                && cache.flattener == flattener
                && cache.figure == figure
                && cache.spider_mm == spider_mm
        });
        if fresh {
            if let Some(job) = self.spot_job.take() {
                job.stop.cancel();
            }
            return;
        }
        let same = self.spot_job.as_ref().is_some_and(|job| {
            job.input == design.input
                && job.settings == self.spot
                && job.mis == self.star.mis
                && job.flattener == flattener
                && job.figure == figure
                && job.spider_mm == spider_mm
        });
        if same {
            let message = self.spot_job.as_ref().unwrap().rx.try_recv();
            match message {
                Ok(result) => {
                    let job = self.spot_job.take().unwrap();
                    if result.as_ref().is_err_and(|error| error == star::STOPPED) {
                        return;
                    }
                    self.spot_cache = Some(SpotCache {
                        input: job.input,
                        settings: job.settings,
                        flattener: job.flattener,
                        mis: job.mis,
                        figure: job.figure,
                        spider_mm: job.spider_mm,
                        result,
                    });
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(40));
                }
                Err(mpsc::TryRecvError::Disconnected) => self.spot_job = None,
            }
            return;
        }
        if let Some(job) = self.spot_job.take() {
            job.stop.cancel();
        }
        let (sender, receiver) = mpsc::channel();
        let stop = Stop::flag().0;
        let worker_stop = stop.clone();
        let input = design.input.clone();
        let design = design.clone();
        let settings = self.spot;
        let mis = self.star.mis;
        let flattener_job = flattener.clone();
        let figure_job = figure.clone();
        let repaint = ctx.clone();
        thread::spawn(move || {
            let result = spot::simulate(
                &design,
                &mis,
                &settings,
                flattener_job.as_ref(),
                figure_job.as_ref(),
                spider_mm,
                &worker_stop,
            );
            let _ = sender.send(result);
            repaint.request_repaint();
        });
        self.spot_job = Some(SpotJob {
            input,
            settings,
            flattener,
            mis,
            figure,
            spider_mm,
            stop,
            rx: receiver,
        });
        ctx.request_repaint_after(Duration::from_millis(40));
    }

    fn spot_view(&self, ui: &mut egui::Ui) {
        if self.spot_job.is_some() {
            ui.label(egui::RichText::new("Computing the spots…").strong());
        }
        let Some(cache) = &self.spot_cache else {
            return;
        };
        let warn = ui.visuals().warn_fg_color;
        let diagram = match &cache.result {
            Ok(diagram) => diagram,
            Err(error) => {
                ui.label(egui::RichText::new(error).color(warn).size(16.0));
                return;
            }
        };
        let cells = if diagram.spots.len() > 1 { 3.0 } else { 1.0 };
        let side = ((ui.available_width() - 4.0) / cells)
            .min((ui.available_height() - 130.0) / cells)
            .clamp(110.0, 420.0);
        draw_spots(ui, diagram, side, cells as i32);

        ui.add_space(6.0);
        if let Some(warning) = &diagram.warning {
            ui.label(egui::RichText::new(warning).color(warn));
        }
        let lines = [
            format!(
                "{:<26} {:+.4} mm  (+ is away from the primary)",
                "Sensor from back focus", diagram.sensor_shift_mm
            ),
            format!(
                "{:<26} {:.2} µm",
                "Airy disk radius", diagram.airy_radius_um
            ),
        ];
        ui.label(egui::RichText::new(lines.join("\n")).monospace());
        self.cell_trace_note(ui);
        self.spider_note(ui, cache.spider_mm);
        let field = match cache.settings.field {
            FieldExtent::Design => "the field circle",
            FieldExtent::FullFrame => "a 36 × 24 mm sensor",
            FieldExtent::ApsC => "a 23.6 × 15.6 mm APS-C sensor",
        };
        let lenses = if cache.flattener.is_some() {
            " through the flattener"
        } else {
            ""
        };
        ui.label(
            egui::RichText::new(format!(
                "Stars at the centre, edges and corners of {field} on one flat sensor{lenses}, \
                 arranged as they land on it (+y up, +x right). Each spot is centred on its \
                 centroid; all share the scale bar. The circle is the Airy disk."
            ))
            .weak()
            .small(),
        );
    }

    fn cell_panel(&mut self, ui: &mut egui::Ui, design: &Design) {
        ui.label(egui::RichText::new("Primary cell").strong());
        ui.label(
            egui::RichText::new(
                "plop's gravitational sag of this blank on the cell in the left-hand panel. \
                 The map is the surface after piston, tilt and defocus are removed.",
            )
            .weak()
            .small(),
        );
        if self.cell_solve.is_some() && self.cell_cache.is_none() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Solving the primary cell…");
            });
            return;
        }
        let figure = match self.cell_cache.as_ref().map(|(_, result)| result) {
            Some(Ok(figure)) => figure.clone(),
            Some(Err(error)) => {
                ui.label(
                    egui::RichText::new(error)
                        .color(ui.visuals().warn_fg_color)
                        .size(16.0),
                );
                return;
            }
            None => {
                ui.label("The cell sag is not ready yet.");
                return;
            }
        };
        ui.label(
            egui::RichText::new(format!(
                "{:<22} {:>8} {:>8}\n\
                 {:<22} {:>8.1} {:>8.1} nm\n\
                 {:<22} {:>8.1} {:>8.1} nm\n\
                 {:<22} {:>8.3} λ at 550 nm\n\
                 {:<22} {:>8.2} nm RMS",
                "",
                "RMS",
                "PV",
                "Fixed focus",
                figure.rms_nm,
                figure.pv_nm,
                "After refocus",
                figure.rms_refocus_nm,
                figure.pv_refocus_nm,
                "After refocus",
                figure.rms_refocus_nm / 550.0,
                "Zernike fit residual",
                figure.fit_residual_nm,
            ))
            .monospace(),
        );
        let hole_mm = if self.cell.perforated {
            design.secondary_min_diameter_mm / 2.0
        } else {
            0.0
        };
        let (texture, scale_nm) = self.sag_texture(ui.ctx(), &figure, hole_mm);
        let side = ui
            .available_width()
            .min(ui.available_height() - 80.0)
            .clamp(220.0, 520.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
        ui.painter().image(
            texture.id(),
            rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
        let radius_mm = design.input.primary_diameter_mm / 2.0;
        let layout = self.cell.cell.layout(radius_mm / 1000.0);
        let painter = ui.painter_at(rect);
        let pad = egui::Stroke::new(1.5, egui::Color32::from_rgb(236, 232, 220));
        for support in &layout.pads {
            let x_mm = support.pos[0] * 1000.0;
            let y_mm = support.pos[1] * 1000.0;
            let centre = rect.center()
                + egui::vec2(
                    (x_mm / radius_mm) as f32 * rect.width() * 0.5,
                    -(y_mm / radius_mm) as f32 * rect.height() * 0.5,
                );
            painter.circle_stroke(centre, 5.0, pad);
        }
        ui.label(
            egui::RichText::new(format!(
                "Amber is high, blue is low, scale ±{scale_nm:.1} nm. The circles are the support pads."
            ))
            .weak()
            .small(),
        );
    }

    fn sag_texture(
        &mut self,
        ctx: &egui::Context,
        figure: &PrimaryFigure,
        hole_mm: f64,
    ) -> (egui::TextureHandle, f64) {
        if let Some((cached, cached_hole, texture, scale_nm)) = &self.sag_map {
            if cached == figure && (cached_hole - hole_mm).abs() < 1e-6 {
                return (texture.clone(), *scale_nm);
            }
        }
        let (texture, scale_nm) = render_sag(ctx, figure, hole_mm);
        self.sag_map = Some((figure.clone(), hole_mm, texture.clone(), scale_nm));
        (texture, scale_nm)
    }

    fn prescription_panel(&mut self, ui: &mut egui::Ui, design: &Result<Design, DesignError>) {
        let diagram_height = 300.0;
        let report_height = (ui.available_height() - diagram_height - 8.0).max(120.0);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .max_height(report_height)
            .show(ui, |ui| match design {
                Ok(design) => {
                    ui.label(egui::RichText::new(report::report(design)).monospace());
                    self.flattener_section(ui, design);
                }
                Err(error) => {
                    ui.label(
                        egui::RichText::new(error.to_string())
                            .color(ui.visuals().warn_fg_color)
                            .size(16.0),
                    );
                }
            });
        ui.separator();
        match design {
            Ok(design) => draw_layout(
                ui,
                design,
                self.active_flattener().as_ref(),
                self.spider_mm(),
            ),
            Err(_) => {
                ui.label("The layout appears once the inputs describe a real Cassegrain.");
            }
        }
    }

    fn current_setup(&mut self) -> Setup {
        optics::sync_driver(&mut self.input);
        Setup {
            mycass_setup: setup::VERSION,
            design: self.input.clone(),
            collimation: self.star,
            spots: self.spot,
            flattener_on: self.flattener_on,
            spacing_offset_mm: self.spacing_offset_mm,
            flattener: self.flattener.as_ref().map(|(_, report)| report.clone()),
            cell_on: self.cell_on,
            cell: self.cell.clone(),
            spider_on: self.spider_on,
            spider_thickness_mm: self.spider_thickness_mm,
            field_driver: self.field_driver,
            secondary_diameter_mm: self.secondary_diameter_mm,
            sensor_distance_mm: self.sensor_distance_mm,
        }
    }

    fn save(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Save setup")
            .set_file_name("cassegrain.json")
            .add_filter("JSON", &["json"])
            .save_file()
        else {
            return;
        };
        let setup = self.current_setup();
        match setup::to_json(&setup) {
            Ok(text) => match std::fs::write(&path, text + "\n") {
                Ok(()) => self.status = format!("Saved {}", path.display()),
                Err(error) => self.status = format!("Could not save: {error}"),
            },
            Err(error) => self.status = error,
        }
    }

    fn open(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Open setup")
            .add_filter("Designs", &["json", "len"])
            .add_filter("JSON", &["json"])
            .add_filter("OSLO lens", &["len"])
            .pick_file()
        else {
            return;
        };
        let is_len = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("len"));
        let loaded = match std::fs::read(&path) {
            Ok(bytes) if is_len => {
                oslo::parse_len(&oslo::decode(&bytes)).map(setup::Loaded::Design)
            }
            Ok(bytes) => setup::parse(&bytes),
            Err(error) => {
                self.status = format!("Could not open the file: {error}");
                return;
            }
        };
        match loaded {
            Ok(setup::Loaded::Setup(setup)) => {
                self.apply_setup(setup);
                self.status = format!("Opened {}", path.display());
            }
            Ok(setup::Loaded::Design(input)) => {
                self.apply_design(input);
                self.status = format!("Opened {}", path.display());
            }
            Err(error) => self.status = error,
        }
    }

    fn apply_setup(&mut self, setup: Setup) {
        self.cancel_traces();
        self.input = setup.design;
        optics::sync_driver(&mut self.input);
        self.star = setup.collimation;
        self.spot = setup.spots;
        self.flattener_on = setup.flattener_on;
        self.spacing_offset_mm = setup.spacing_offset_mm;
        self.flattener = setup.flattener.map(|report| (self.input.clone(), report));
        self.cell_on = setup.cell_on;
        self.cell = setup.cell;
        self.spider_on = setup.spider_on;
        self.spider_thickness_mm = setup.spider_thickness_mm;
        self.field_driver = setup.field_driver;
        self.secondary_diameter_mm = setup.secondary_diameter_mm;
        self.sensor_distance_mm = setup.sensor_distance_mm;
        self.reconcile_field();
        self.star_cache = None;
        self.spot_cache = None;
        self.cell_cache = None;
        self.plate = None;
        self.flattener_error = None;
        self.cell_note = None;
    }

    fn apply_design(&mut self, mut input: DesignInput) {
        self.cancel_traces();
        optics::sync_driver(&mut input);
        self.input = input;
        self.field_driver = FieldDriver::FullField;
        self.reconcile_field();
        self.star_cache = None;
        self.spot_cache = None;
        self.cell_cache = None;
        self.plate = None;
    }

    fn cached_stars(
        &self,
        design: &Design,
        settings: StarSettings,
        flattener: Option<&Flattener>,
        figure: Option<&PrimaryFigure>,
    ) -> Option<StarResult> {
        let cache = self.star_cache.as_ref()?;
        let same = cache.input == design.input
            && cache.settings == settings
            && cache.flattener.as_ref() == flattener
            && cache.figure.as_ref() == figure
            && cache.spider_mm == self.spider_mm();
        same.then(|| cache.result.as_ref().ok().cloned()).flatten()
    }

    fn cached_spots(
        &self,
        design: &Design,
        flattener: Option<&Flattener>,
        figure: Option<&PrimaryFigure>,
    ) -> Option<SpotDiagram> {
        let cache = self.spot_cache.as_ref()?;
        let same = cache.input == design.input
            && cache.settings == self.spot
            && cache.mis == self.star.mis
            && cache.flattener.as_ref() == flattener
            && cache.figure.as_ref() == figure
            && cache.spider_mm == self.spider_mm();
        same.then(|| cache.result.as_ref().ok().cloned()).flatten()
    }

    fn session_text(&self) -> String {
        let mis = &self.star.mis;
        let field = match self.spot.field {
            FieldExtent::Design => "design field",
            FieldExtent::FullFrame => "full frame, 36 × 24 mm",
            FieldExtent::ApsC => "APS-C, 23.6 × 15.6 mm",
        };
        let focus = match self.spot.focus {
            SensorFocus::Centre => "centre star",
            SensorFocus::Field => "best over the field",
        };
        let mut lines = Vec::new();
        lines.push("Collimation".to_string());
        lines.push(session_row(
            "Secondary decenter x",
            format!("{:+.3} mm", mis.decenter_x_mm),
        ));
        lines.push(session_row(
            "Secondary decenter y",
            format!("{:+.3} mm", mis.decenter_y_mm),
        ));
        lines.push(session_row(
            "Secondary despace",
            format!("{:+.3} mm", mis.despace_mm),
        ));
        lines.push(session_row(
            "Secondary tilt x",
            format!("{:+.2} arcmin", mis.tilt_x_arcmin),
        ));
        lines.push(session_row(
            "Secondary tilt y",
            format!("{:+.2} arcmin", mis.tilt_y_arcmin),
        ));
        lines.push(session_row(
            "Primary tilt x",
            format!("{:+.2} arcmin", mis.primary_tilt_x_arcmin),
        ));
        lines.push(session_row(
            "Primary tilt y",
            format!("{:+.2} arcmin", mis.primary_tilt_y_arcmin),
        ));
        lines.push(String::new());
        lines.push("Star test".to_string());
        lines.push(session_row(
            "Field x",
            format!("{:+.2} arcmin", self.star.field_arcmin.0),
        ));
        lines.push(session_row(
            "Field y",
            format!("{:+.2} arcmin", self.star.field_arcmin.1),
        ));
        lines.push(session_row(
            "Focuser travel",
            format!("±{:.2} mm", self.star.defocus_mm.abs()),
        ));
        lines.push(session_row(
            "Wavelength",
            format!("{:.0} nm", self.star.wavelength_nm),
        ));
        lines.push(String::new());
        lines.push("Spider".to_string());
        if self.spider_on {
            lines.push(session_row(
                "Vanes",
                format!("{:.2} mm, on the diagonals", self.spider_mm()),
            ));
        } else {
            lines.push(session_row("Vanes", "off".to_string()));
        }
        lines.push(String::new());
        lines.push("Spot diagram".to_string());
        lines.push(session_row("Field", field.to_string()));
        lines.push(session_row("Sensor focus", focus.to_string()));
        lines.push(session_row(
            "Collimation errors",
            if self.spot.apply_misalignment {
                "applied"
            } else {
                "off"
            }
            .to_string(),
        ));
        lines.push(session_row(
            "Wavelength",
            format!("{:.0} nm", self.spot.wavelength_nm),
        ));
        lines.push(String::new());
        lines.push("Flattener".to_string());
        if let Some((_, report)) = &self.flattener {
            lines.push(session_row(
                "Last lens to sensor",
                format!("{:.2} mm", self.sensor_distance_mm),
            ));
            lines.push(session_row(
                "Optimised distance",
                format!("{:.2} mm", report.flattener.back_focus_mm),
            ));
        } else {
            lines.push(session_row("State", "not optimised".to_string()));
        }
        lines.push(String::new());
        lines.push("Cell sag".to_string());
        match self.cell_cache.as_ref().map(|(_, result)| result) {
            Some(Ok(figure)) => lines.push(session_row(
                "After refocus",
                format!("{:.1} nm RMS", figure.rms_refocus_nm),
            )),
            Some(Err(error)) => lines.push(session_row("State", error.clone())),
            None => lines.push(session_row("State", "not solved".to_string())),
        }
        lines.join("\n")
    }

    fn export_pdf(&mut self, design: &Design) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Export PDF report")
            .set_file_name("cassegrain.pdf")
            .add_filter("PDF", &["pdf"])
            .save_file()
        else {
            return;
        };
        struct Case {
            title: String,
            flattener: Option<Flattener>,
            figure: Option<PrimaryFigure>,
            geometric: Option<StarResult>,
            diffraction: Option<StarResult>,
            spots: Option<SpotDiagram>,
        }
        let mut geometric = self.star;
        geometric.model = ImageModel::Geometric;
        let mut diffraction = self.star;
        diffraction.model = ImageModel::Diffraction;
        let one = |title: &str, flattener: Option<Flattener>, figure: Option<PrimaryFigure>| Case {
            title: title.to_string(),
            geometric: self.cached_stars(design, geometric, flattener.as_ref(), figure.as_ref()),
            diffraction: self.cached_stars(
                design,
                diffraction,
                flattener.as_ref(),
                figure.as_ref(),
            ),
            spots: self.cached_spots(design, flattener.as_ref(), figure.as_ref()),
            flattener,
            figure,
        };
        let flat = self.report_flattener();
        let figure = self.solved_figure();
        let mut cases = vec![one("Ideal mirrors", None, None)];
        if flat.is_some() {
            cases.push(one("Flattener, ideal primary", flat.clone(), None));
        }
        if figure.is_some() {
            cases.push(one("Cell sag, no flattener", None, figure.clone()));
        }
        if flat.is_some() && figure.is_some() {
            cases.push(one("Flattener and cell sag", flat, figure));
        }
        let prescription = report::report(design);
        let session = self.session_text();
        let design = design.clone();
        let spot_settings = self.spot;
        let mis = self.star.mis;
        let spider_mm = self.spider_mm();
        let travel_mm = self.star.defocus_mm;
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let trace = |settings: StarSettings,
                         cached: Option<StarResult>,
                         flattener: &Option<Flattener>,
                         figure: &Option<PrimaryFigure>| {
                match cached {
                    Some(result) => Ok(stars_from(result)),
                    None => star::simulate(
                        &design,
                        &settings,
                        flattener.as_ref(),
                        figure.as_ref(),
                        spider_mm,
                        &Stop::none(),
                    )
                    .map(stars_from),
                }
            };
            let views: Vec<pdf::Comparison> = cases
                .into_iter()
                .map(|case| {
                    let geometric = trace(geometric, case.geometric, &case.flattener, &case.figure);
                    let diffraction =
                        trace(diffraction, case.diffraction, &case.flattener, &case.figure);
                    let spots = match case.spots {
                        Some(diagram) => Ok(diagram),
                        None => spot::simulate(
                            &design,
                            &mis,
                            &spot_settings,
                            case.flattener.as_ref(),
                            case.figure.as_ref(),
                            spider_mm,
                            &Stop::none(),
                        ),
                    };
                    pdf::Comparison {
                        title: case.title,
                        travel_mm,
                        geometric,
                        diffraction,
                        spots,
                    }
                })
                .collect();
            let _ = sender.send(pdf::write(&path, &prescription, &session, &views));
        });
        self.pdf_job = Some(PdfJob { rx: receiver });
        self.status = "Writing the report… tracing each comparison.".to_string();
    }

    fn poll_pdf(&mut self) {
        let Some(job) = &self.pdf_job else {
            return;
        };
        match job.rx.try_recv() {
            Ok(Ok(())) => {
                self.pdf_job = None;
                self.status = "Exported the PDF report.".to_string();
            }
            Ok(Err(error)) => {
                self.pdf_job = None;
                self.status = error;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.pdf_job = None;
                self.status = "The report stopped before the file was written.".to_string();
            }
        }
    }

    fn export_oslo(&mut self, design: &Design) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Export OSLO lens")
            .set_file_name("cassegrain.len")
            .add_filter("OSLO lens", &["len"])
            .save_file()
        else {
            return;
        };
        let flattener = self.active_flattener();
        match std::fs::write(&path, report::oslo_len(design, flattener.as_ref())) {
            Ok(()) => self.status = format!("Exported {}", path.display()),
            Err(error) => self.status = format!("Could not export: {error}"),
        }
    }
}

impl eframe::App for MyCass {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll_flattener(ui.ctx());
        self.poll_cell(ui.ctx());
        self.poll_pdf();
        if self.pdf_job.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(40));
        }
        self.reconcile_field();
        let design = optics::compute(&self.input);
        if let Ok(design) = &design {
            self.ensure_cell(design, ui.ctx());
        }
        egui::Panel::left("inputs")
            .default_size(300.0)
            .min_size(260.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    self.input_panel(ui, &design);
                });
            });
        egui::CentralPanel::default().show(ui, |ui| {
            self.result_panel(ui, &design);
        });
    }
}

fn stars_from(result: StarResult) -> pdf::StarSet {
    pdf::StarSet {
        intra: result.intra,
        focus: result.focus,
        extra: result.extra,
        focus_shift_mm: result.focus_shift_mm,
        pointing_arcsec: result.pointing_shift_arcsec,
        rms_um: result.rms_spot_um,
    }
}

fn session_row(label: &str, value: String) -> String {
    format!("{label:<28} {value}")
}

fn length_row(ui: &mut egui::Ui, label: &str, value: &mut f64) -> bool {
    number_row(ui, label, value, 1.0, -100_000.0, 100_000.0, " mm")
}

fn number_row(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f64,
    speed: f64,
    min: f64,
    max: f64,
    suffix: &str,
) -> bool {
    if !label.is_empty() {
        ui.label(label);
    }
    ui.add(
        egui::DragValue::new(value)
            .speed(speed)
            .range(min..=max)
            .suffix(suffix)
            .max_decimals(4)
            // Commit typed numbers on Enter, so a partial entry such as the
            // "2" of "2000" never reaches the linked magnification field.
            .update_while_editing(false),
    )
    .changed()
}

fn flattener_table(report: &FlattenerReport, spacing_offset_mm: f64) -> String {
    let f = &report.flattener;
    let radius = |r: f64| {
        if r.is_finite() {
            format!("{r:+9.2}")
        } else {
            format!("{:>9}", "flat")
        }
    };
    let edges = f.edge_thickness_mm();
    let rms = |values: &[f64; 3]| {
        format!(
            "{:>7.2} {:>7.2} {:>7.2} µm",
            values[0], values[1], values[2]
        )
    };
    let mut lines = Vec::new();
    for k in 0..2 {
        lines.push(format!(
            "Lens {}  {:<7} R {} / {} mm  centre {:.2} mm, edge {:.2} mm",
            k + 1,
            f.glasses[k].name(),
            radius(f.radii_mm[2 * k]),
            radius(f.radii_mm[2 * k + 1]),
            f.thickness_mm[k],
            edges[k],
        ));
        if k == 0 {
            lines.push(format!(
                "Air gap {:.2} mm, edge {:.2} mm",
                f.gap_mm,
                f.edge_gap_mm()
            ));
        }
    }
    lines.push(format!(
        "{:<26} {:.2} mm behind the primary vertex",
        "First lens vertex",
        f.first_vertex_z_mm - spacing_offset_mm
    ));
    lines.push(format!(
        "{:<26} {:.2} mm",
        "Last lens to sensor",
        f.back_focus_mm + spacing_offset_mm
    ));
    lines.push(format!(
        "{:<26} {:.4}×",
        "Magnification", report.magnification
    ));
    lines.push(String::new());
    lines.push(format!(
        "{:<26} {:>7} {:>7} {:>7}",
        "RMS spot, F/d/C, flat", "centre", "0.7", "corner"
    ));
    lines.push(format!(
        "{:<26} {}",
        "Without flattener",
        rms(&report.rms_um_before)
    ));
    lines.push(format!(
        "{:<26} {}",
        "With flattener",
        rms(&report.rms_um_after)
    ));
    lines.join("\n")
}

fn render_sag(
    ctx: &egui::Context,
    figure: &PrimaryFigure,
    hole_mm: f64,
) -> (egui::TextureHandle, f64) {
    let n = 181;
    let radius = figure.radius_mm.max(1.0);
    let mut height = vec![None; n * n];
    let mut scale = 1.0_f64;
    for row in 0..n {
        let y = radius * (1.0 - 2.0 * (row as f64 + 0.5) / n as f64);
        for col in 0..n {
            let x = radius * (-1.0 + 2.0 * (col as f64 + 0.5) / n as f64);
            let r = x.hypot(y);
            if r > radius || r < hole_mm {
                continue;
            }
            let nm = figure.residual_mm(x, y) * 1.0e6;
            scale = scale.max(nm.abs());
            height[row * n + col] = Some(nm);
        }
    }
    let pixels: Vec<egui::Color32> = height
        .into_iter()
        .map(|nm| match nm {
            Some(nm) => sag_color(nm / scale),
            None => egui::Color32::from_rgb(24, 24, 28),
        })
        .collect();
    let texture = ctx.load_texture(
        "cell-sag",
        egui::ColorImage {
            size: [n, n],
            source_size: egui::vec2(n as f32, n as f32),
            pixels,
        },
        egui::TextureOptions::LINEAR,
    );
    (texture, scale)
}

fn sag_color(t: f64) -> egui::Color32 {
    let t = t.clamp(-1.0, 1.0);
    if t >= 0.0 {
        let u = t as f32;
        egui::Color32::from_rgb(
            (46.0 + 190.0 * u) as u8,
            (48.0 + 100.0 * u) as u8,
            (54.0 * (1.0 - u)) as u8,
        )
    } else {
        let u = -t as f32;
        egui::Color32::from_rgb(
            (46.0 * (1.0 - u)) as u8,
            (48.0 + 90.0 * u) as u8,
            (54.0 + 160.0 * u) as u8,
        )
    }
}

fn star_texture(ctx: &egui::Context, name: &str, image: &StarImage) -> egui::TextureHandle {
    // A display gamma lifts the faint parts of the donut, like a stretched camera frame.
    let gray: Vec<u8> = image
        .intensity
        .iter()
        .map(|&v| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8)
        .collect();
    ctx.load_texture(
        name,
        egui::ColorImage::from_gray([image.size, image.size], &gray),
        egui::TextureOptions::LINEAR,
    )
}

fn draw_star(
    ui: &mut egui::Ui,
    texture: &egui::TextureHandle,
    image: &StarImage,
    side: f32,
    caption: &str,
) {
    let (response, painter) = ui.allocate_painter(egui::vec2(side, side), egui::Sense::hover());
    let rect = response.rect;
    painter.image(
        texture.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        egui::Color32::WHITE,
    );
    let faint = egui::Color32::from_rgb(130, 132, 138);
    let cross = egui::Stroke::new(
        1.0,
        egui::Color32::from_rgba_unmultiplied(224, 176, 96, 120),
    );
    let centre = rect.center();
    painter.line_segment(
        [
            egui::pos2(centre.x, rect.top()),
            egui::pos2(centre.x, rect.bottom()),
        ],
        cross,
    );
    painter.line_segment(
        [
            egui::pos2(rect.left(), centre.y),
            egui::pos2(rect.right(), centre.y),
        ],
        cross,
    );
    painter.rect_stroke(
        rect,
        0.0,
        egui::Stroke::new(1.0, faint),
        egui::StrokeKind::Inside,
    );

    let text = egui::Color32::from_rgb(220, 220, 216);
    painter.text(
        rect.left_top() + egui::vec2(8.0, 6.0),
        egui::Align2::LEFT_TOP,
        caption,
        egui::FontId::proportional(13.0),
        text,
    );

    let frame_um = image.pixel_um * image.size as f64;
    let bar_um = nice_length(frame_um / 4.0);
    let bar_px = (bar_um / frame_um) as f32 * side;
    let y = rect.bottom() - 12.0;
    let x0 = rect.left() + 10.0;
    let stroke = egui::Stroke::new(2.0, text);
    painter.line_segment([egui::pos2(x0, y), egui::pos2(x0 + bar_px, y)], stroke);
    for x in [x0, x0 + bar_px] {
        painter.line_segment([egui::pos2(x, y - 4.0), egui::pos2(x, y + 4.0)], stroke);
    }
    let label = if bar_um >= 1.0 {
        format!("{bar_um:.0} µm")
    } else {
        format!("{bar_um:.1} µm")
    };
    painter.text(
        egui::pos2(x0 + bar_px / 2.0, y - 6.0),
        egui::Align2::CENTER_BOTTOM,
        label,
        egui::FontId::proportional(12.0),
        text,
    );
}

fn draw_spots(ui: &mut egui::Ui, diagram: &SpotDiagram, side: f32, cells: i32) {
    let (response, painter) = ui.allocate_painter(
        egui::vec2(side * cells as f32, side * cells as f32),
        egui::Sense::hover(),
    );
    let rect = response.rect;
    let faint = egui::Color32::from_rgb(130, 132, 138);
    let text = egui::Color32::from_rgb(220, 220, 216);
    let dot = egui::Color32::from_rgb(224, 176, 96);
    let airy = egui::Stroke::new(1.0, egui::Color32::from_rgb(126, 178, 214));

    let reach = diagram
        .spots
        .iter()
        .map(|s| s.geo_um)
        .fold(diagram.airy_radius_um * 1.5, f64::max);
    // Leave room for the captions above and below each spot.
    let um_to_px = (side as f64 * 0.34) / reach;
    let offset = (cells - 1) / 2;

    for spot in &diagram.spots {
        let (column, row) = spot.cell;
        let min = rect.left_top()
            + egui::vec2(
                (column + offset) as f32 * side,
                (row + offset) as f32 * side,
            );
        let cell = egui::Rect::from_min_size(min, egui::vec2(side, side));
        painter.rect_stroke(
            cell,
            0.0,
            egui::Stroke::new(1.0, faint),
            egui::StrokeKind::Inside,
        );
        let centre = cell.center();
        painter.circle_stroke(centre, (diagram.airy_radius_um * um_to_px) as f32, airy);
        for &(x, y) in &spot.points_um {
            let at = centre + egui::vec2(x * um_to_px as f32, -y * um_to_px as f32);
            painter.circle_filled(at, 1.1, dot);
        }
        painter.text(
            cell.left_top() + egui::vec2(6.0, 4.0),
            egui::Align2::LEFT_TOP,
            format!("{:+.1}′, {:+.1}′", spot.field_arcmin.0, spot.field_arcmin.1),
            egui::FontId::proportional(12.0),
            text,
        );
        painter.text(
            cell.left_bottom() + egui::vec2(6.0, -4.0),
            egui::Align2::LEFT_BOTTOM,
            format!("RMS {:.2} µm  GEO {:.2} µm", spot.rms_um, spot.geo_um),
            egui::FontId::proportional(12.0),
            text,
        );
    }

    let bar_um = nice_length(reach);
    let bar_px = (bar_um * um_to_px) as f32;
    let (bar, _) = ui.allocate_exact_size(egui::vec2(rect.width(), 22.0), egui::Sense::hover());
    let painter = ui.painter_at(bar);
    let y = bar.center().y;
    let x0 = bar.left() + 10.0;
    let stroke = egui::Stroke::new(2.0, text);
    painter.line_segment([egui::pos2(x0, y), egui::pos2(x0 + bar_px, y)], stroke);
    for x in [x0, x0 + bar_px] {
        painter.line_segment([egui::pos2(x, y - 4.0), egui::pos2(x, y + 4.0)], stroke);
    }
    let label = if bar_um >= 1.0 {
        format!("{bar_um:.0} µm")
    } else {
        format!("{bar_um:.1} µm")
    };
    painter.text(
        egui::pos2(x0 + bar_px + 8.0, y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(12.0),
        text,
    );
}

/// 1, 2 or 5 times a power of ten, near `length`.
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

/// The d line, used to draw the rays through the flattener.
const LAYOUT_WAVELENGTH_NM: f64 = 587.56;

fn draw_layout(ui: &mut egui::Ui, design: &Design, flattener: Option<&Flattener>, spider_mm: f64) {
    ui.label(egui::RichText::new("Layout").strong());
    let width = ui.available_width();
    let (response, painter) = ui.allocate_painter(egui::vec2(width, 250.0), egui::Sense::hover());
    let rect = response.rect;

    let diameter = design.input.primary_diameter_mm;
    let radius = diameter / 2.0;
    let secondary_radius = design.secondary_diameter_mm / 2.0;
    let beam_radius = design.secondary_min_diameter_mm / 2.0;
    let separation = design.mirror_separation_mm;
    let back = design.input.back_focal_mm;
    let lenses = flattener.map(|f| f.lens_group());
    let last_lens_z = lenses
        .as_ref()
        .and_then(|l| l.surfaces.last())
        .map(|s| s.z_mm);
    // The sensor stays where the flattener was optimised to focus; a spacing
    // offset only moves the lenses.
    let sensor = match (flattener, last_lens_z) {
        (Some(f), Some(z)) => z + f.back_focus_mm + f.spacing_offset_mm,
        _ => back,
    };

    // Bow the mirrors enough to read which face is concave. Spacings and
    // diameters stay to scale; the real sagitta would be a hairline here.
    let primary_bow = radius * 0.18;
    let secondary_bow = (secondary_radius * 0.55).min(separation * 0.12);

    let y_limit = radius * 1.72;
    let x_min = -separation - secondary_bow - separation * 0.06;
    let x_max = back.max(sensor) + separation * 0.08;
    let plot = rect.shrink(10.0);
    let scale = (plot.width() as f64 / (x_max - x_min)).min(plot.height() as f64 / (2.0 * y_limit));
    let x_mid = (x_min + x_max) / 2.0;
    let to_screen = |x: f64, y: f64| -> egui::Pos2 {
        egui::pos2(
            plot.center().x + ((x - x_mid) * scale) as f32,
            plot.center().y - (y * scale) as f32,
        )
    };

    let faint = egui::Color32::from_rgb(130, 132, 138);
    let mirror = egui::Color32::from_rgb(236, 232, 220);
    let incoming = egui::Color32::from_rgb(126, 178, 214);
    let reflected = egui::Color32::from_rgb(132, 196, 168);
    let focused = egui::Color32::from_rgb(224, 176, 96);
    let glass = egui::Color32::from_rgb(150, 190, 236);

    dashed(
        &painter,
        to_screen(x_min, 0.0),
        to_screen(x_max, 0.0),
        faint,
    );

    let hole = (beam_radius * back / design.secondary_to_focus_mm * 1.8)
        .max(radius * 0.06)
        .min(radius * 0.45);
    stroke_mirror(
        &painter,
        &to_screen,
        0.0,
        radius,
        primary_bow,
        hole,
        radius,
        mirror,
    );
    stroke_mirror(
        &painter,
        &to_screen,
        -separation,
        secondary_radius,
        secondary_bow,
        0.0,
        secondary_radius,
        mirror,
    );
    if spider_mm > 0.0 {
        let vane = egui::Color32::from_rgb(176, 180, 188);
        let width = ((spider_mm * scale) as f32).max(1.5);
        let stroke = egui::Stroke::new(width, vane);
        let along = std::f64::consts::FRAC_1_SQRT_2;
        for sign in [-1.0, 1.0] {
            painter.line_segment(
                [
                    to_screen(-separation, sign * secondary_radius * along),
                    to_screen(-separation, sign * radius * along),
                ],
                stroke,
            );
        }
    }

    if let Some(lenses) = &lenses {
        for pair in lenses.surfaces.chunks(2) {
            if let [front, rear] = pair {
                stroke_lens(
                    &painter,
                    &to_screen,
                    front.z_mm,
                    front.curvature,
                    rear.z_mm,
                    rear.curvature,
                    glass,
                );
            }
        }
    }

    for sign in [-1.0, 1.0] {
        let y_primary = sign * radius;
        let y_secondary = sign * beam_radius;
        let primary_point = (primary_x(0.0, radius, primary_bow, y_primary), y_primary);
        let secondary_point = (
            primary_x(-separation, secondary_radius, secondary_bow, y_secondary),
            y_secondary,
        );
        let start = (x_min, y_primary);
        ray(&painter, &to_screen, start, primary_point, incoming);
        ray(
            &painter,
            &to_screen,
            primary_point,
            secondary_point,
            reflected,
        );
        let through_lenses = lenses.as_ref().and_then(|lenses| {
            let start = Ray {
                origin: Vec3::new(0.0, secondary_point.1, secondary_point.0),
                dir: Vec3::new(0.0, -secondary_point.1, back - secondary_point.0).normalized(),
                path_mm: 0.0,
            };
            let path = lenses.trace_path(start, LAYOUT_WAVELENGTH_NM)?;
            let end = path.last()?.at_z(sensor)?;
            let mut points = vec![secondary_point];
            points.extend(path.iter().chain([&end]).map(|r| (r.origin.z, r.origin.y)));
            Some(points)
        });
        match through_lenses {
            Some(points) => {
                for segment in points.windows(2) {
                    ray(&painter, &to_screen, segment[0], segment[1], focused);
                }
            }
            None => ray(&painter, &to_screen, secondary_point, (back, 0.0), focused),
        }
    }

    let focus = to_screen(sensor, 0.0);
    painter.circle_filled(focus, 3.5, focused);

    let dim_y = -radius * 1.32;
    dimension(
        &painter,
        &to_screen,
        -separation,
        0.0,
        dim_y,
        &format!("{:.1} mm", separation),
        faint,
    );
    dimension(
        &painter,
        &to_screen,
        0.0,
        sensor,
        dim_y,
        &format!("{:.1} mm", sensor),
        faint,
    );
    if let Some(last) = last_lens_z {
        dimension(
            &painter,
            &to_screen,
            last,
            sensor,
            -CLEAR_RADIUS_MM * 1.6,
            &format!("{:.1} mm", sensor - last),
            faint,
        );
        let first = lenses
            .as_ref()
            .and_then(|l| l.surfaces.first())
            .map_or(last, |s| s.z_mm);
        label(
            &painter,
            to_screen((first + last) / 2.0, CLEAR_RADIUS_MM),
            "flattener",
            -8.0,
        );
    }

    label(
        &painter,
        to_screen(-separation, secondary_radius),
        "secondary",
        -8.0,
    );
    label(&painter, to_screen(0.0, radius), "primary", -8.0);
    label(
        &painter,
        focus,
        if flattener.is_some() {
            "sensor"
        } else {
            "focus"
        },
        12.0,
    );

    ui.label(
        egui::RichText::new(
            if flattener.is_some() {
                "Diameters and spacings are to scale. The mirror curves are bowed so the concave and convex faces read; the real sagitta is much smaller. The flattener lenses are drawn true to shape, and the edge rays are refracted through them at 588 nm."
            } else {
                "Diameters and spacings are to scale. The mirror curves are bowed so the concave and convex faces read; the real sagitta is much smaller."
            },
        )
        .weak()
        .small(),
    );
}

fn primary_x(vertex: f64, half_diameter: f64, bow: f64, y: f64) -> f64 {
    let t = y / half_diameter;
    vertex - bow * t * t
}

fn stroke_mirror(
    painter: &egui::Painter,
    to_screen: &impl Fn(f64, f64) -> egui::Pos2,
    vertex: f64,
    half_diameter: f64,
    bow: f64,
    hole: f64,
    edge: f64,
    color: egui::Color32,
) {
    let stroke = egui::Stroke::new(2.4, color);
    for sign in [-1.0_f64, 1.0] {
        let y0 = sign * hole;
        let y1 = sign * edge;
        if (y1 - y0).abs() < 1e-6 {
            continue;
        }
        let mut points = Vec::with_capacity(24);
        for step in 0..24 {
            let t = step as f64 / 23.0;
            let y = y0 + (y1 - y0) * t;
            points.push(to_screen(primary_x(vertex, half_diameter, bow, y), y));
        }
        painter.add(egui::Shape::line(points, stroke));
    }
}

/// Sphere depth at height `y`, measured from the vertex plane.
fn lens_sag(curvature: f64, y: f64) -> f64 {
    curvature * y * y / (1.0 + (1.0 - (curvature * y).powi(2)).max(0.0).sqrt())
}

/// Outline of one lens between two spherical faces, to its clear radius.
fn stroke_lens(
    painter: &egui::Painter,
    to_screen: &impl Fn(f64, f64) -> egui::Pos2,
    front_z: f64,
    front_curvature: f64,
    rear_z: f64,
    rear_curvature: f64,
    color: egui::Color32,
) {
    let h = CLEAR_RADIUS_MM;
    let steps = 24;
    let mut points = Vec::with_capacity(2 * steps + 2);
    for k in 0..=steps {
        let y = -h + 2.0 * h * k as f64 / steps as f64;
        points.push(to_screen(front_z + lens_sag(front_curvature, y), y));
    }
    for k in 0..=steps {
        let y = h - 2.0 * h * k as f64 / steps as f64;
        points.push(to_screen(rear_z + lens_sag(rear_curvature, y), y));
    }
    painter.add(egui::Shape::closed_line(
        points,
        egui::Stroke::new(1.6, color),
    ));
}

fn ray(
    painter: &egui::Painter,
    to_screen: &impl Fn(f64, f64) -> egui::Pos2,
    from: (f64, f64),
    to: (f64, f64),
    color: egui::Color32,
) {
    painter.line_segment(
        [to_screen(from.0, from.1), to_screen(to.0, to.1)],
        egui::Stroke::new(1.3, color),
    );
}

fn dashed(painter: &egui::Painter, from: egui::Pos2, to: egui::Pos2, color: egui::Color32) {
    let delta = to - from;
    let length = delta.length();
    if length < 1.0 {
        return;
    }
    let step = 8.0;
    let direction = delta / length;
    let mut start = 0.0;
    while start < length {
        let end = (start + step * 0.55).min(length);
        painter.line_segment(
            [from + direction * start, from + direction * end],
            egui::Stroke::new(1.0, color),
        );
        start += step;
    }
}

fn dimension(
    painter: &egui::Painter,
    to_screen: &impl Fn(f64, f64) -> egui::Pos2,
    x0: f64,
    x1: f64,
    y: f64,
    text: &str,
    color: egui::Color32,
) {
    let stroke = egui::Stroke::new(1.0, color);
    let left = to_screen(x0, y);
    let right = to_screen(x1, y);
    painter.line_segment([left, right], stroke);
    let tick = 4.0;
    painter.line_segment(
        [left + egui::vec2(0.0, -tick), left + egui::vec2(0.0, tick)],
        stroke,
    );
    painter.line_segment(
        [
            right + egui::vec2(0.0, -tick),
            right + egui::vec2(0.0, tick),
        ],
        stroke,
    );
    painter.text(
        egui::pos2((left.x + right.x) / 2.0, left.y + 12.0),
        egui::Align2::CENTER_TOP,
        text,
        egui::FontId::proportional(12.0),
        color,
    );
}

fn label(painter: &egui::Painter, at: egui::Pos2, text: &str, dy: f32) {
    painter.text(
        at + egui::vec2(0.0, dy),
        if dy < 0.0 {
            egui::Align2::CENTER_BOTTOM
        } else {
            egui::Align2::LEFT_CENTER
        },
        text,
        egui::FontId::proportional(13.0),
        egui::Color32::from_rgb(220, 220, 216),
    );
}
