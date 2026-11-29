//! Scene buttons (a rename button edits the name), tempo, tap and the tuner overlay.

use super::state::AppState;
use super::theme::ACCENT;
use super::topbar::{NameEdit, name_edit_outcome};
use crate::device::worker::Command;
use eguidev::{ButtonOptions, DevUiExt};
use std::sync::mpsc::Sender;

#[derive(Default)]
pub struct TransportUi {
    /// Scene being renamed and its edit buffer.
    editing: Option<(u8, String, bool)>,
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
    // disabled while disconnected, since nothing would be sent.
    let connected = st.is_connected();
    ui.add_enabled_ui(connected, |ui| {
        ui.horizontal_wrapped(|ui| {
            for i in 0..8u8 {
                scene_button(ui, st, t, i, tx);
            }
            ui.separator();
            let mut tempo = i32::from(st.tempo.clamp(24, 250));
            if ui
                .dev_drag_value_i32_range("transport.tempo", &mut tempo, 24..=250)
                .changed()
            {
                st.tempo = tempo as u16; // 24..=250 by the range above
                let _ = tx.send(Command::SetTempo(st.tempo));
            }
            ui.label("BPM");
            if ui.dev_button("transport.tap", "Tap").clicked() {
                let _ = tx.send(Command::TapTempo);
            }
            if ui
                .dev_toggle_value("transport.tuner", &mut st.tuner_on, "Tuner")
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
                ui.dev_label(
                    "tuner.note",
                    egui::RichText::new(note).size(48.0).color(ACCENT),
                );
                ui.dev_label("tuner.cents", format!("{cents:+.0} cents"));
                ui.dev_label(
                    "tuner.hz",
                    hz.map_or("-- Hz".into(), |h| format!("{h:.1} Hz")),
                );
                close = ui.dev_button("transport.tuner_close", "Close").clicked();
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

fn scene_button(
    ui: &mut egui::Ui,
    st: &mut AppState,
    t: &mut TransportUi,
    i: u8,
    tx: &Sender<Command>,
) {
    let id = format!("scene.{i}");
    let name = st
        .body
        .as_ref()
        .and_then(|b| b.scene_names.get(usize::from(i)))
        .filter(|n| !n.is_empty())
        .cloned()
        .unwrap_or_else(|| format!("Scene {}", i + 1));
    if let Some((_, buf, asked)) = t.editing.as_mut().filter(|(e, ..)| *e == i) {
        let r = ui.dev_text_edit(id, buf);
        if !*asked {
            r.request_focus(); // once, so clicking elsewhere can still commit
            *asked = true;
        }
        let (enter, escape) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::Escape),
            )
        });
        let changed = *buf != name;
        match name_edit_outcome(r.lost_focus(), enter, escape, changed) {
            Some(NameEdit::Commit) => {
                let _ = tx.send(Command::SetSceneName(i, buf.clone()));
                if let Some(n) = st
                    .body
                    .as_mut()
                    .and_then(|b| b.scene_names.get_mut(usize::from(i)))
                {
                    n.clone_from(buf);
                }
                t.editing = None;
            }
            Some(NameEdit::Cancel) => t.editing = None,
            None if r.lost_focus() => t.editing = None,
            None => {}
        }
        return;
    }
    let r = ui.dev_button_with(
        id,
        &name,
        ButtonOptions {
            selected: st.scene == i,
        },
    );
    if r.clicked() {
        st.scene = i;
        let _ = tx.send(Command::SetScene(i));
    }
    // Rename is its own gesture so renaming never switches the unit's scene.
    if ui.dev_button(format!("scene.rename.{i}"), "ren").clicked() {
        t.editing = Some((i, name, false));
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
