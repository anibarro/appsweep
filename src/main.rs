mod theme;
mod ui;

fn main() -> eframe::Result<()> {
    let opts = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 740.0])
            .with_min_inner_size([860.0, 560.0])
            .with_drag_and_drop(true)
            .with_title(concat!("AppSweep v", env!("CARGO_PKG_VERSION_MAJOR"), ".", env!("CARGO_PKG_VERSION_MINOR"))),
        ..Default::default()
    };
    eframe::run_native(
        "AppSweep",
        opts,
        Box::new(|cc| Ok(Box::new(ui::SweepApp::new(cc)))),
    )
}
