pub mod theme;

use eguidev::{DevMcp, DevUiExt};

pub struct AxeApp {
    devmcp: DevMcp,
}

impl AxeApp {
    pub fn new(devmcp: DevMcp) -> Self {
        Self { devmcp }
    }
}

impl eframe::App for AxeApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        eguidev::frame_scope(&self.devmcp, ui, "root", |ui| {
            ui.dev_label("status.connection", "Disconnected");
        });
    }
}
