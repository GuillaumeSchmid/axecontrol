//! Preset browser side panel: the unit's stored preset names, searchable; a click switches.

use super::state::AppState;
use super::test_id::TestId;
use crate::device::worker::Command;
use std::sync::mpsc::Sender;

#[derive(Default)]
pub struct PresetsUi {
    pub open: bool,
    search: String,
}

/// Indexes of the names containing `query`, case-insensitively (all of them for "").
fn matching(names: &[String], query: &str) -> Vec<usize> {
    let q = query.to_lowercase();
    (0..names.len())
        .filter(|&i| names[i].to_lowercase().contains(&q))
        .collect()
}

/// A load that found nothing reads as no load.
fn has_names(names: Option<&Vec<String>>) -> bool {
    names.is_some_and(|n| !n.is_empty())
}

fn is_empty_slot(name: &str) -> bool {
    matches!(name.trim(), "" | "<EMPTY>")
}

/// A row click: a user write, so only while `AppState::can_write`. True if it was sent.
fn select(st: &mut AppState, n: u16, tx: &Sender<Command>) -> bool {
    if !st.can_write() {
        return false;
    }
    let _ = tx.send(Command::SelectPreset(n));
    st.preset_switch_sent();
    true
}

pub fn show(ui: &mut egui::Ui, st: &mut AppState, p: &mut PresetsUi, tx: &Sender<Command>) {
    if !p.open {
        return;
    }
    egui::Panel::left("presets_panel")
        .default_size(260.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut p.search)
                    .on_hover_text("Filter presets by name")
                    .test_id("presets.search");
                let idle = st.is_connected() && st.names_loading.is_none();
                if ui
                    .add_enabled_ui(idle, |ui| ui.button("Refresh").test_id("presets.refresh"))
                    .inner
                    .clicked()
                {
                    let _ = tx.send(Command::LoadPresetNames);
                }
            });
            if let Some(n) = st.names_loading {
                ui.label(format!("Loading names… {n}"))
                    .test_id("presets.loading");
            }
            let Some(names) = st.preset_names.as_ref().filter(|n| has_names(Some(n))) else {
                if st.names_loading.is_none() {
                    ui.label("No preset names loaded").test_id("presets.empty");
                }
                return;
            };
            let rows = matching(names, &p.search);
            let current = st.preset.as_ref().map(|(n, _)| usize::from(*n));
            let writable = st.can_write();
            // What a selectable row takes (a button: padded text, at least interact_size.y);
            // show_rows adds the item spacing itself.
            let height = ui.spacing().interact_size.y.max(
                ui.text_style_height(&egui::TextStyle::Monospace)
                    + 2.0 * ui.spacing().button_padding.y,
            );
            let mut clicked = None;
            // 512 names: lay out only the visible rows.
            egui::ScrollArea::vertical().auto_shrink(false).show_rows(
                ui,
                height,
                rows.len(),
                |ui, range| {
                    for &n in &rows[range] {
                        let name = &names[n];
                        let mut text = egui::RichText::new(format!("{n:03} {name}")).monospace();
                        if is_empty_slot(name) {
                            text = text.weak();
                        }
                        let mut cur = current;
                        let r = ui.add_enabled_ui(writable, |ui| {
                            ui.selectable_value(&mut cur, Some(n), text)
                                .test_id(format!("presets.row.{n}"))
                        });
                        if r.inner.clicked() {
                            clicked = Some(n);
                        }
                    }
                },
            );
            if let Some(n) = clicked.and_then(|n| u16::try_from(n).ok()) {
                select(st, n, tx);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::worker::Event;
    use std::sync::mpsc;

    #[test]
    fn search_is_a_case_insensitive_substring() {
        let names: Vec<String> = ["Bzerk Rythm", "Still Blue", "<EMPTY>", "BZERK Solo"]
            .map(String::from)
            .into();
        assert_eq!(matching(&names, ""), [0, 1, 2, 3]);
        assert_eq!(matching(&names, "bzerk"), [0, 3]);
        assert_eq!(matching(&names, "L B"), [1]);
        assert!(matching(&names, "nope").is_empty());
    }

    #[test]
    fn an_empty_load_is_no_load() {
        assert!(!has_names(None));
        assert!(!has_names(Some(&vec![])));
        assert!(has_names(Some(&vec!["A".into()])));
    }

    #[test]
    fn empty_slots_are_recognised() {
        assert!(is_empty_slot("<EMPTY>"));
        assert!(is_empty_slot("  "));
        assert!(!is_empty_slot("Still Blue"));
    }

    #[test]
    fn row_click_is_gated_by_can_write() {
        let (tx, rx) = mpsc::channel();
        let mut st = AppState::default();
        assert!(!select(&mut st, 3, &tx), "disconnected");
        st.apply(Event::Connected {
            port: "p".into(),
            model: 0x10,
            firmware: (33, 2),
        });
        st.apply(Event::WalkProgress {
            index: 0,
            count: 166,
            records: 0,
        });
        assert!(!select(&mut st, 3, &tx), "walking");
        assert!(rx.try_recv().is_err());
        st.walk = None;
        assert!(select(&mut st, 3, &tx));
        assert_eq!(rx.try_recv().unwrap(), Command::SelectPreset(3));
    }
}
