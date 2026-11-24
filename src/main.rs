mod app;
mod optics;
mod oslo;
mod report;
mod star;
mod trace;

fn main() -> eframe::Result {
    let native_options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 800.0])
            .with_min_inner_size([880.0, 600.0])
            .with_title("mycass"),
        ..Default::default()
    };
    eframe::run_native(
        "mycass",
        native_options,
        Box::new(|cc| Ok(Box::new(app::MyCass::new(cc)))),
    )
}
