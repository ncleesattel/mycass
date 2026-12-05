mod app;
mod cell;
mod figure;
mod flattener;
mod glass;
mod lens;
mod optics;
mod oslo;
mod pdf;
mod report;
mod setup;
mod spot;
mod star;
mod trace;

fn main() -> eframe::Result {
    let native_options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 800.0])
            .with_min_inner_size([880.0, 600.0])
            .with_title("mycass")
            .with_app_id("mycass")
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../assets/mycass.png"))
                    .expect("embedded icon is a valid PNG"),
            ),
        ..Default::default()
    };
    eframe::run_native(
        "mycass",
        native_options,
        Box::new(|cc| Ok(Box::new(app::MyCass::new(cc)))),
    )
}
