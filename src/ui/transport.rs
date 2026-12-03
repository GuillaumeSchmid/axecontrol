//! Scene selector (eight numbered buttons and the current scene's name field), tempo,
//! tap and the tuner overlay.

use super::state::AppState;
use super::test_id::TestId;
use super::theme::ACCENT;
use super::topbar::{NameEdit, name_field_outcome};
use crate::device::worker::Command;
use std::sync::mpsc::Sender;

#[derive(Default)]
pub struct TransportUi {
    /// Edit buffer of the scene-name field and the scene it was loaded from. The scene is
    /// kept so that clicking another scene button while editing commits to the edited one.
    name_buf: String,
    name_scene: u8,
}

/// Nearest note name and cents offset (A4 = 440 Hz).
fn note_cents(hz: f32) -> Option<(String, f32)> {
    if !(hz.is_finite() && hz > 0.0) {
        return None;
    }
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    let n = 69.0 + 12.0 * (hz / 440.0).log2();
    let r = n.round();
    let midi = r as i32; // hz is finite and positive; the range is a few hundred
    let name = format!(
        "{}{}",
        NAMES[midi.rem_euclid(12) as usize],
        midi.div_euclid(12) - 1
    );
    Some((name, (n - r) * 100.0))
}

pub fn show(ui: &mut egui::Ui, st: &mut AppState, t: &mut TransportUi, tx: &Sender<Command>) {
    // Wraps so tempo, tap and tuner stay on screen at 1280 px with long scene names;
    // disabled while disconnected or walking (`AppState::can_write`).
    ui.add_enabled_ui(st.can_write(), |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label("Scenes:");
            for i in 0..8u8 {
                let r = ui
                    .add(egui::Button::new((i + 1).to_string()).selected(st.scene == i))
                    .test_id(format!("scene.{i}"));
                if r.clicked() {
                    st.scene = i;
                    let _ = tx.send(Command::SetScene(i));
                }
            }
            scene_name_field(ui, st, t, tx);
            ui.separator();
            let mut tempo = i32::from(st.tempo.clamp(24, 250));
            if ui
                .add(egui::DragValue::new(&mut tempo).range(24..=250))
                .on_hover_text("Tempo (BPM)")
                .test_id("transport.tempo")
                .changed()
            {
                st.tempo = tempo as u16; // 24..=250 by the range above
                let _ = tx.send(Command::SetTempo(st.tempo));
            }
            ui.label("BPM");
            if ui.button("Tap").test_id("transport.tap").clicked() {
                let _ = tx.send(Command::TapTempo);
            }
            if ui
                .toggle_value(&mut st.tuner_on, "Tuner")
                .test_id("transport.tuner")
                .changed()
            {
                let _ = tx.send(Command::Tuner(st.tuner_on));
                if !st.tuner_on {
                    st.tuner_closed();
                }
            }
        })
    });
    if st.tuner_on {
        let mut close = false;
        egui::Window::new("Tuner")
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .collapsible(false)
            .resizable(false)
            .show(ui.ctx(), |ui| {
                let hz = st.tuner_hz.filter(|h| *h > 0.0); // 0: no signal
                let (note, cents) = hz.and_then(note_cents).unwrap_or(("--".into(), 0.0));
                ui.label(egui::RichText::new(note).size(48.0).color(ACCENT))
                    .test_id("tuner.note");
                ui.label(format!("{cents:+.0} cents"))
                    .test_id("tuner.cents");
                ui.label(hz.map_or("-- Hz".into(), |h| format!("{h:.1} Hz")))
                    .test_id("tuner.hz");
                close = ui
                    .button("Close")
                    .test_id("transport.tuner_close")
                    .clicked();
            });
        // Escape also cancels a focused rename; do not let it close the tuner too.
        close |=
            !ui.ctx().egui_wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::Escape));
        if close {
            st.tuner_closed();
            let _ = tx.send(Command::Tuner(false));
        }
    }
}

fn scene_name(st: &AppState, i: u8) -> String {
    st.body
        .as_ref()
        .and_then(|b| b.scene_names.get(usize::from(i)))
        .cloned()
        .unwrap_or_default()
}

/// The current scene's name. Never per keystroke: Enter or focus loss commits, Escape
/// cancels. While unfocused the field follows the current scene.
fn scene_name_field(
    ui: &mut egui::Ui,
    st: &mut AppState,
    t: &mut TransportUi,
    tx: &Sender<Command>,
) {
    let r = ui
        .text_edit_singleline(&mut t.name_buf)
        .on_hover_text("Scene name: Enter renames the scene, Escape cancels")
        .test_id("scene.name");
    let (enter, escape) = ui.input(|i| {
        (
            i.key_pressed(egui::Key::Enter),
            i.key_pressed(egui::Key::Escape),
        )
    });
    let i = t.name_scene;
    let name = scene_name(st, i);
    match name_field_outcome(
        r.lost_focus(),
        r.has_focus(),
        escape,
        enter,
        &t.name_buf,
        &name,
    ) {
        Some(NameEdit::Commit) => {
            let _ = tx.send(Command::SetSceneName(i, t.name_buf.clone()));
            // Optimistic: the worker does not re-read the preset after a rename.
            if let Some(n) = st
                .body
                .as_mut()
                .and_then(|b| b.scene_names.get_mut(usize::from(i)))
            {
                n.clone_from(&t.name_buf);
            }
        }
        Some(NameEdit::Cancel) => t.name_buf = name,
        None => {}
    }
    if !r.has_focus() {
        t.name_scene = st.scene;
        t.name_buf = scene_name(st, st.scene);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a440_is_a4_in_tune() {
        let (n, c) = note_cents(440.0).unwrap();
        assert_eq!(n, "A4");
        assert!(c.abs() < 0.01);
        let (n, c) = note_cents(82.41).unwrap(); // low E string
        assert_eq!(n, "E2");
        assert!(c.abs() < 1.0);
        assert!(note_cents(0.0).is_none());
    }
}
