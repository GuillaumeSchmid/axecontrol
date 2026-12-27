//! Save dialog: choose the slot to store the preset in; replacing a preset asks first.

use super::presets;
use super::state::AppState;
use super::test_id::TestId;
use super::theme::AMBER;
use crate::codec::axe3::is_empty_slot;
use crate::device::worker::Command;
use std::sync::mpsc::Sender;

pub struct SaveDialog {
    /// The preset being saved; the dialog closes when the unit leaves it.
    from: u16,
    slot: u16,
    search: String,
    /// Asking whether to replace the preset in `slot`.
    confirm: bool,
    /// First frame: scroll the list to `slot`.
    opening: bool,
}

impl SaveDialog {
    /// Proposes the slot the preset was loaded from.
    pub fn new(from: u16) -> Self {
        SaveDialog {
            from,
            slot: from,
            search: String::new(),
            confirm: false,
            opening: true,
        }
    }
}

pub fn show(ctx: &egui::Context, st: &mut AppState, tx: &Sender<Command>) {
    let Some(mut d) = st.save.take() else { return };
    // The edit buffer must still be the preset the user asked to save.
    if !st.can_write() || st.preset.as_ref().map(|p| p.0) != Some(d.from) {
        return;
    }
    // Without names every slot counts as used, so every save asks.
    let unknown;
    let names = match &st.preset_names {
        Some(n) if presets::has_names(Some(n)) => n,
        _ => {
            unknown = vec!["(name not loaded)".to_string(); usize::from(st.preset_count())];
            &unknown
        }
    };
    let name = names.get(usize::from(d.slot)).map_or("", String::as_str);
    let empty = is_empty_slot(name);
    let mut close = false;
    let mut save = false;
    let modal = egui::Modal::new(egui::Id::unique("save_dialog")).show(ctx, |ui| {
        ui.set_width(340.0);
        if d.confirm {
            ui.heading("Overwrite preset?");
            ui.label(egui::RichText::new(format!("{:03} {name}", d.slot)).monospace())
                .test_id("save.target");
            ui.label(
                egui::RichText::new("The preset stored in this slot will be replaced.")
                    .color(AMBER),
            );
            ui.horizontal(|ui| {
                save = ui.button("Overwrite").test_id("save.overwrite").clicked();
                if ui.button("Back").test_id("save.back").clicked() {
                    d.confirm = false;
                    d.opening = true;
                }
            });
            return;
        }
        ui.heading("Save preset to");
        ui.text_edit_singleline(&mut d.search)
            .on_hover_text("Filter slots by number or name")
            .test_id("save.search");
        let scroll_to = (d.opening && d.search.is_empty()).then_some(d.slot);
        d.opening = false;
        let picked = ui
            .allocate_ui(egui::vec2(340.0, 320.0), |ui| {
                presets::rows(ui, names, &d.search, Some(d.slot), "save.row", scroll_to)
            })
            .inner;
        ui.separator();
        ui.label(egui::RichText::new(format!("{:03} {name}", d.slot)).monospace())
            .test_id("save.target");
        ui.horizontal(|ui| {
            if ui.button("Save").test_id("save.ok").clicked() {
                save = empty;
                d.confirm = !empty;
            }
            close = ui.button("Cancel").test_id("save.cancel").clicked();
        });
        if let Some(n) = picked {
            d.slot = n;
        }
    });
    if save {
        let _ = tx.send(Command::SavePreset {
            from: d.from,
            slot: d.slot,
            overwrite: d.confirm,
        });
    } else if !(close || modal.should_close()) {
        st.save = Some(d);
    }
}
