mod ui;

fn main() -> eframe::Result<()> {
    let opts = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1000.0, 680.0])
            .with_min_inner_size([760.0, 480.0])
            .with_drag_and_drop(true)
            .with_title("AppSweep"),
        ..Default::default()
    };
    eframe::run_native(
        "AppSweep",
        opts,
        Box::new(|cc| Ok(Box::new(ui::SweepApp::new(cc)))),
    )
}
