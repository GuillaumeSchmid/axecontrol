mod calibration;
mod catalog;
mod catalog_store;
mod codec;
mod device;
mod layout;
mod tone3000;
mod ui;

fn main() -> eframe::Result {
    eframe::run_native(
        "AxeControl",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([1280.0, 800.0]),
            ..Default::default()
        },
        Box::new(|cc| {
            ui::theme::apply(&cc.egui_ctx);
            Ok(Box::new(ui::AxeApp::new(&cc.egui_ctx)))
        }),
    )
}
