mod calibration;
mod catalog;
mod codec;
mod device;
mod ui;

fn main() -> eframe::Result {
    let devmcp = eguidev::DevMcp::new();
    #[cfg(feature = "devtools")]
    let devmcp = eguidev_runtime::attach(devmcp);

    eframe::run_native(
        "AxeControl",
        eframe::NativeOptions::default(),
        Box::new(|cc| {
            ui::theme::apply(&cc.egui_ctx);
            Ok(Box::new(ui::AxeApp::new(devmcp)))
        }),
    )
}
