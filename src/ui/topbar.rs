//! Top bar: connection, firmware / catalog badge, preset number, name, prev/next.

use super::state::{AppState, ConnState};
use super::test_id::TestId;
use super::theme::AMBER;
use crate::catalog;
use crate::device::worker::Command;
use std::sync::mpsc::Sender;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum NameEdit {
    Commit,
    Cancel,
}

/// Enter or focus moving elsewhere commits; Escape cancels; an unchanged name does nothing.
pub(super) fn name_edit_outcome(
    lost_focus: bool,
    enter: bool,
    escape: bool,
    changed: bool,
) -> Option<NameEdit> {
    if escape {
        return Some(NameEdit::Cancel);
    }
    (lost_focus || enter)
        .then_some(())
        .filter(|_| changed)
        .map(|_| NameEdit::Commit)
}

/// The raw per-frame inputs of a name field (preset or scene) to its outcome; Enter and Escape
/// only count while the field has (or just lost) focus.
pub(super) fn name_field_outcome(
    lost_focus: bool,
    has_focus: bool,
    escape: bool,
    enter: bool,
    buf: &str,
    name: &str,
) -> Option<NameEdit> {
    let focused = has_focus || lost_focus;
    name_edit_outcome(lost_focus, enter && focused, escape && focused, buf != name)
}

/// `count` slots (`AppState::preset_count`); wraps both ways.
fn prev_preset(n: u16, count: u16) -> u16 {
    (n % count + count - 1) % count
}

fn next_preset(n: u16, count: u16) -> u16 {
    (n % count + 1) % count
}

/// Baseline like "32.6" as (major, minor).
fn parse_baseline(s: &str) -> Option<(u8, u8)> {
    let (a, b) = s.split_once('.')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

fn shows_catalog_badge(firmware: (u8, u8), baseline: &str) -> bool {
    parse_baseline(baseline) != Some(firmware)
}

/// `name_buf` is the preset-name edit buffer (owned by the app); `presets_open` toggles
/// the preset browser.
/// Returns true when Connect was pressed (the app shows "Connecting").
pub fn show(
    ui: &mut egui::Ui,
    st: &mut AppState,
    name_buf: &mut String,
    presets_open: &mut bool,
    tx: &Sender<Command>,
) -> bool {
    let mut connect = false;
    let mut committed = None;
    let mut switched = false;
    let writable = st.can_write();
    let count = st.preset_count();
    ui.horizontal_wrapped(|ui| {
        let (label, status) = match &st.connection {
            ConnState::Connected { .. } => ("Reconnect", "Connected".to_string()),
            ConnState::Connecting => ("Connect", "Connecting...".to_string()),
            ConnState::Disconnected(why) => ("Connect", format!("Disconnected: {why}")),
        };
        if ui.button(label).test_id("topbar.connect").clicked() {
            connect = true;
            let _ = tx.send(Command::Connect);
        }
        ui.label(status).test_id("status.connection");
        if let ConnState::Connected { port, firmware, .. } = &st.connection {
            ui.label(port.as_str()).test_id("topbar.port");
            let fw = format!("{}.{:02}", firmware.0, firmware.1);
            ui.label(format!("fw {fw}")).test_id("topbar.firmware");
            let base = &catalog::current().firmware_baseline;
            if shows_catalog_badge(*firmware, base) {
                ui.label(egui::RichText::new(format!("catalog {base}")).color(AMBER))
                    .test_id("topbar.catalog_badge");
            }
        }
        ui.separator();
        ui.toggle_value(presets_open, "Presets")
            .test_id("topbar.presets");
        if let Some((n, name)) = &st.preset {
            // Disabled while disconnected or walking (`AppState::can_write`).
            ui.add_enabled_ui(writable, |ui| {
                let mut select = None;
                if ui.button("<").test_id("topbar.preset_prev").clicked() {
                    select = Some(prev_preset(*n, count));
                }
                ui.label(format!("{n:03}")).test_id("topbar.preset_number");
                if ui.button(">").test_id("topbar.preset_next").clicked() {
                    select = Some(next_preset(*n, count));
                }
                if let Some(p) = select {
                    let _ = tx.send(Command::SelectPreset(p));
                    switched = true;
                }
                let r = ui
                    .text_edit_singleline(name_buf)
                    .on_hover_text("Preset name: Enter renames the preset, Escape cancels")
                    .test_id("topbar.preset_name");
                // Never per keystroke: Enter or focus loss commits, Escape cancels.
                let (enter, escape) = ui.input(|i| {
                    (
                        i.key_pressed(egui::Key::Enter),
                        i.key_pressed(egui::Key::Escape),
                    )
                });
                match name_field_outcome(
                    r.lost_focus(),
                    r.has_focus(),
                    escape,
                    enter,
                    name_buf,
                    name,
                ) {
                    Some(NameEdit::Commit) => {
                        let _ = tx.send(Command::SetPresetName(name_buf.clone()));
                        committed = Some(name_buf.clone());
                    }
                    Some(NameEdit::Cancel) => name_buf.clone_from(name),
                    None if !(r.has_focus() || r.lost_focus()) => name_buf.clone_from(name),
                    None => {}
                }
            });
        }
    });
    if switched {
        st.preset_switch_sent();
    }
    // Optimistic, so the field does not flash back before `Event::Preset` arrives.
    if let (Some(name), Some((_, cur))) = (committed, st.preset.as_mut()) {
        *cur = name;
    }
    connect
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_field_escape_with_lost_focus_and_edit_cancels() {
        assert_eq!(
            name_field_outcome(true, false, true, false, "Foo!", "Foo"),
            Some(NameEdit::Cancel)
        );
    }

    #[test]
    fn escape_cancels() {
        assert_eq!(
            name_edit_outcome(true, false, true, true),
            Some(NameEdit::Cancel)
        );
    }

    #[test]
    fn enter_commits() {
        assert_eq!(
            name_edit_outcome(true, true, false, true),
            Some(NameEdit::Commit)
        );
        assert_eq!(
            name_edit_outcome(false, true, false, true),
            Some(NameEdit::Commit)
        );
    }

    #[test]
    fn focus_loss_commits_and_unchanged_does_nothing() {
        assert_eq!(
            name_edit_outcome(true, false, false, true),
            Some(NameEdit::Commit)
        );
        assert_eq!(name_edit_outcome(true, true, false, false), None);
        assert_eq!(name_edit_outcome(false, false, false, true), None);
    }

    #[test]
    fn prev_on_zero_wraps_to_last_slot() {
        assert_eq!(prev_preset(0, 512), 511);
        assert_eq!(prev_preset(5, 512), 4);
        // the directory size learned from the name load (512 on the owner's unit)
        assert_eq!(prev_preset(0, 512), 511);
        assert_eq!(next_preset(511, 512), 0);
        assert_eq!(next_preset(3, 512), 4);
        assert_eq!(
            next_preset(700, 512),
            189,
            "a number past the directory stays in it"
        );
    }

    #[test]
    fn badge_compares_numerically() {
        assert!(!shows_catalog_badge((32, 6), "32.6"));
        assert!(shows_catalog_badge((33, 1), "32.6"));
    }
}
