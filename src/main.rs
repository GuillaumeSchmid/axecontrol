mod calibration;
mod catalog;
mod catalog_store;
mod codec;
mod device;
mod layout;
mod ui;

fn main() -> eframe::Result {
    let devmcp = eguidev::DevMcp::new();
    #[cfg(feature = "devtools")]
    let devmcp = eguidev_runtime::attach(devmcp);

    eframe::run_native(
        "AxeControl",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([1280.0, 800.0]),
            ..Default::default()
        },
        Box::new(|cc| {
            ui::theme::apply(&cc.egui_ctx);
            Ok(Box::new(ui::AxeApp::new(devmcp, &cc.egui_ctx)))
        }),
    )
}
