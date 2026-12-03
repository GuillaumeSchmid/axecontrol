//! SysEx capture side panel: record, filter, save, and mark watched params verified.

use super::state::AppState;
use super::test_id::TestId;
use super::theme::ACCENT;
use crate::calibration::Calibration;
use crate::catalog::Catalog;
use crate::codec::axe3::parse_get_param;
use crate::device::link::Dir;
use crate::device::worker::Command;
use std::collections::BTreeSet;
use std::sync::mpsc::Sender;

const MAX_WATCH: usize = 8;
const HEX_BYTES: usize = 24;

pub struct CaptureUi {
    pub open: bool,
    recording: bool,
    /// Fn bytes unticked in the filter.
    hidden: BTreeSet<u8>,
    path: String,
    status: String,
}

impl Default for CaptureUi {
    fn default() -> Self {
        let unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        CaptureUi {
            open: false,
            recording: false,
            hidden: BTreeSet::new(),
            path: format!("{home}/axecontrol-capture-{unix}.syx"),
            status: String::new(),
        }
    }
}

fn fn_byte(f: &[u8]) -> Option<u8> {
    f.get(5).copied()
}

/// Latest distinct `(eid, pid)` of RX set-param echoes, newest first.
fn watched(st: &AppState) -> Vec<(u16, u16)> {
    let mut out: Vec<(u16, u16)> = Vec::new();
    for (_, _, b) in st.frames.iter().rev().filter(|(d, ..)| *d == Dir::Rx) {
        if let Some((eid, pid, _)) = parse_get_param(b)
            && !out.contains(&(eid, pid))
        {
            out.push((eid, pid));
            if out.len() == MAX_WATCH {
                break;
            }
        }
    }
    out
}

pub fn show(
    ui: &mut egui::Ui,
    st: &mut AppState,
    c: &mut CaptureUi,
    cal: &mut Calibration,
    cat: &Catalog,
    tx: &Sender<Command>,
) {
    if !c.open {
        return;
    }
    egui::Panel::right("capture_panel")
        .default_size(420.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui
                    .toggle_value(&mut c.recording, "Record")
                    .test_id("capture.record")
                    .changed()
                {
                    let _ = tx.send(Command::Capture(c.recording));
                }
                ui.label(format!("{} frames", st.frames.len()));
            });
            watch(ui, st, c, cal, cat, tx);
            ui.separator();
            let fns: BTreeSet<u8> = st.frames.iter().filter_map(|(.., b)| fn_byte(b)).collect();
            ui.horizontal_wrapped(|ui| {
                for f in fns {
                    let mut on = !c.hidden.contains(&f);
                    if ui
                        .checkbox(&mut on, format!("{f:02X}"))
                        .test_id(format!("capture.fn.{f:02x}"))
                        .changed()
                    {
                        if on {
                            c.hidden.remove(&f);
                        } else {
                            c.hidden.insert(f);
                        }
                    }
                }
            });
            let shown: Vec<usize> = (0..st.frames.len())
                .filter(|&i| fn_byte(&st.frames[i].2).is_none_or(|f| !c.hidden.contains(&f)))
                .collect();
            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut c.path)
                    .on_hover_text("File the capture is saved to")
                    .test_id("capture.path");
                if ui.button("Save .syx").test_id("capture.save").clicked() {
                    let all: Vec<u8> = shown
                        .iter()
                        .flat_map(|&i| st.frames[i].2.iter().copied())
                        .collect();
                    c.status = match std::fs::write(&c.path, all) {
                        Ok(()) => format!("saved {} frames", shown.len()),
                        Err(e) => format!("save failed: {e}"),
                    };
                }
            });
            if !c.status.is_empty() {
                ui.label(&c.status).test_id("capture.status");
            }
            ui.separator();
            let t0 = st.frames.front().map(|f| f.1);
            // The ring holds 5000 frames: lay out only the visible rows.
            egui::ScrollArea::vertical()
                .stick_to_bottom(true)
                .auto_shrink(false)
                .show_rows(
                    ui,
                    ui.text_style_height(&egui::TextStyle::Monospace),
                    shown.len(),
                    |ui, range| {
                        for row in range {
                            let (dir, at, b) = &st.frames[shown[row]];
                            let secs = t0.map_or(0.0, |t| at.duration_since(t).as_secs_f32());
                            let dir = if *dir == Dir::Tx { "TX" } else { "RX" };
                            let f = fn_byte(b).map_or("--".into(), |f| format!("{f:02X}"));
                            let mut hex: String = b
                                .iter()
                                .take(HEX_BYTES)
                                .map(|x| format!("{x:02x}"))
                                .collect::<Vec<_>>()
                                .join(" ");
                            if b.len() > HEX_BYTES {
                                hex += &format!(" +{}", b.len() - HEX_BYTES);
                            }
                            ui.label(
                                egui::RichText::new(format!("{secs:8.3} {dir} {f} {hex}"))
                                    .monospace(),
                            )
                            .test_id(format!("capture.row.{row}"));
                        }
                    },
                );
        });
}

/// Recent set-param echoes with their catalog names; the only place calibration changes.
fn watch(
    ui: &mut egui::Ui,
    st: &mut AppState,
    c: &mut CaptureUi,
    cal: &mut Calibration,
    cat: &Catalog,
    tx: &Sender<Command>,
) {
    for (eid, pid) in watched(st) {
        let Some((fam, inst)) = cat.family_for_effect(eid) else {
            ui.label(format!("eid {eid} pid {pid}: unknown block"));
            continue;
        };
        let p = cat.params_for(&fam.family).find(|p| p.param_id == pid);
        let name = p.map_or("?".to_string(), |p| format!("{} ({})", p.label, p.key));
        ui.horizontal(|ui| {
            ui.label(format!("{} {inst} / {pid}: {name}", fam.family));
            if cat.is_writable(eid, pid, cal) {
                ui.colored_label(ACCENT, "writable");
            } else if ui
                .add_enabled_ui(st.walk.is_none(), |ui| {
                    ui.button("Mark verified")
                        .test_id(format!("capture.verify.{eid}.{pid}"))
                })
                .inner
                .clicked()
            {
                cal.verified.insert((fam.family.clone(), pid));
                if let Err(e) = cal.save() {
                    st.last_error = Some(format!("calibration not saved: {e}"));
                    c.status = format!("save failed: {e}");
                }
                // Applies for this session even if the file could not be written.
                let _ = tx.send(Command::SetCalibration(cal.clone()));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::axe3::build_set_param;
    use std::time::Instant;

    #[test]
    fn watched_lists_distinct_rx_echoes_newest_first() {
        let mut st = AppState::default();
        for (d, e, p) in [
            (Dir::Rx, 58, 1),
            (Dir::Tx, 70, 2),
            (Dir::Rx, 134, 3),
            (Dir::Rx, 58, 1),
        ] {
            st.frames
                .push_back((d, Instant::now(), build_set_param(e, p, 5)));
        }
        st.frames
            .push_back((Dir::Rx, Instant::now(), vec![0xf0, 0xf7]));
        assert_eq!(watched(&st), [(58, 1), (134, 3)]);
    }
}
