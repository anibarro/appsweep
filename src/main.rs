mod theme;
mod ui;

fn main() -> eframe::Result<()> {
    let opts = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 740.0])
            .with_min_inner_size([860.0, 560.0])
            .with_drag_and_drop(true)
            .with_icon(std::sync::Arc::new(eframe::egui::IconData {
                rgba: include_bytes!("../assets/icon/icon-256.rgba").to_vec(),
                width: 256,
                height: 256,
            }))
            .with_title(format!("AppSweep v{}", { let v = env!("CARGO_PKG_VERSION"); v.strip_suffix(".0").unwrap_or(v) })),
        ..Default::default()
    };
    eframe::run_native(
        "AppSweep",
        opts,
        Box::new(|cc| Ok(Box::new(ui::SweepApp::new(cc)))),
    )
}
