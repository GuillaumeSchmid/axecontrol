//! Top bar: connection, firmware / catalog badge, preset number, name, prev/next.

use super::state::{AppState, ConnState};
use super::theme::AMBER;
use crate::catalog;
use crate::device::worker::Command;
use eguidev::DevUiExt;
use std::sync::mpsc::Sender;

const PRESETS: u16 = 512;

/// `name_buf` is the preset-name edit buffer (owned by the app).
/// Returns true when Connect was pressed (the app shows "Connecting").
pub fn show(ui: &mut egui::Ui, st: &AppState, name_buf: &mut String, tx: &Sender<Command>) -> bool {
    let mut connect = false;
    ui.horizontal(|ui| {
        let (label, status) = match &st.connection {
            ConnState::Connected { .. } => ("Reconnect", "Connected".to_string()),
            ConnState::Connecting => ("Connect", "Connecting...".to_string()),
            ConnState::Disconnected(why) => ("Connect", format!("Disconnected: {why}")),
        };
        if ui.dev_button("topbar.connect", label).clicked() {
            connect = true;
            let _ = tx.send(Command::Connect);
        }
        ui.dev_label("status.connection", status);
        if let ConnState::Connected { port, firmware, .. } = &st.connection {
            ui.dev_label("topbar.port", port.as_str());
            let fw = format!("{}.{:02}", firmware.0, firmware.1);
            ui.dev_label("topbar.firmware", format!("fw {fw}"));
            let base = &catalog::axe3().firmware_baseline;
            if &fw != base {
                ui.dev_label(
                    "topbar.catalog_badge",
                    egui::RichText::new(format!("catalog {base}")).color(AMBER),
                );
            }
        }
        ui.separator();
        if let Some((n, name)) = &st.preset {
            if ui.dev_button("topbar.preset_prev", "<").clicked() {
                let _ = tx.send(Command::SelectPreset((n + PRESETS - 1) % PRESETS));
            }
            ui.dev_label("topbar.preset_number", format!("{n:03}"));
            if ui.dev_button("topbar.preset_next", ">").clicked() {
                let _ = tx.send(Command::SelectPreset((n + 1) % PRESETS));
            }
            let r = ui.dev_text_edit("topbar.preset_name", name_buf);
            // Enter or focus loss only, never per keystroke.
            if r.lost_focus() && name_buf != name {
                let _ = tx.send(Command::SetPresetName(name_buf.clone()));
            }
            if !r.has_focus() && !r.lost_focus() {
                name_buf.clone_from(name);
            }
        }
    });
    connect
}
