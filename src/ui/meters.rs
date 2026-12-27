//! Output meters, after Axe-Edit III's Output block editor: a left and right
//! bar from -40 to +6 dB, its level in a box above it, the range over 0 dB in dark red.

use super::state::AppState;
use super::test_id::TestId;
use super::theme::ACCENT;
use crate::codec::axe3::{METER_CEIL_DB, METER_FLOOR_DB, OUTPUT_EIDS};
use egui::{Color32, Rect, Sense, Stroke, vec2};

const BAR: egui::Vec2 = vec2(14.0, 180.0);
const COLUMN: f32 = 62.0;
const OVER: Color32 = Color32::from_rgb(0x3a, 0x14, 0x14);

/// Bar height fraction of `db`.
fn fill(db: f32) -> f32 {
    ((db - METER_FLOOR_DB) / (METER_CEIL_DB - METER_FLOOR_DB)).clamp(0.0, 1.0)
}

/// Width `show` takes.
pub const WIDTH: f32 = 2.0 * COLUMN + 12.0;

/// The meters of output block `eid`, at the right of the row, or nothing for another block. No level yet reads as
/// the floor.
pub fn show(ui: &mut egui::Ui, st: &AppState, eid: u16) {
    if !OUTPUT_EIDS.contains(&eid) {
        return;
    }
    let (l, r) = st
        .meters
        .iter()
        .find(|m| m.0 == eid)
        .map_or((METER_FLOOR_DB, METER_FLOOR_DB), |m| (m.1, m.2));
    let n = eid - OUTPUT_EIDS.start() + 1;
    // At the right edge of what is left of the row.
    let size = vec2(ui.available_width(), BAR.y + 80.0);
    ui.allocate_ui_with_layout(size, egui::Layout::right_to_left(egui::Align::Min), |ui| {
        // Not `ui.vertical`, which would start at the left of the row.
        let top_down = egui::Layout::top_down(egui::Align::Min);
        ui.allocate_ui_with_layout(vec2(WIDTH, size.y), top_down, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new(format!("OUTPUT {n}")).weak());
            });
            ui.horizontal(|ui| {
                for (db, side) in [(l, "Left"), (r, "Right")] {
                    channel(ui, db, side, &format!("meters.{n}.{}", side.to_lowercase()));
                }
            });
        });
    });
}

fn channel(ui: &mut egui::Ui, db: f32, side: &str, id: &str) {
    ui.allocate_ui_with_layout(
        vec2(COLUMN, BAR.y + 60.0),
        egui::Layout::top_down(egui::Align::Center),
        |ui| {
            egui::Frame::new()
                .fill(Color32::BLACK)
                .inner_margin(vec2(4.0, 1.0))
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(format!("{db:.1} dB"))
                            .monospace()
                            .size(11.0)
                            .color(Color32::WHITE),
                    )
                    .test_id(id);
                });
            let (r, _) = ui.allocate_exact_size(BAR, Sense::hover());
            let p = ui.painter();
            p.rect_filled(r, 0.0, Color32::BLACK);
            let zero = r.bottom() - fill(0.0) * r.height();
            p.rect_filled(
                Rect::from_min_max(r.min, egui::pos2(r.right(), zero)),
                0.0,
                OVER,
            );
            let top = r.bottom() - fill(db) * r.height();
            p.rect_filled(
                Rect::from_min_max(egui::pos2(r.left(), top), r.max),
                0.0,
                ACCENT,
            );
            p.rect_stroke(
                r,
                0.0,
                Stroke::new(1.0, Color32::from_gray(40)),
                egui::StrokeKind::Outside,
            );
            ui.label(egui::RichText::new(side).weak());
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_spans_floor_to_ceiling() {
        assert_eq!(fill(METER_FLOOR_DB), 0.0);
        assert_eq!(fill(METER_CEIL_DB), 1.0);
        assert_eq!(fill(-80.0), 0.0);
        assert!((fill(-10.4) - 0.643).abs() < 0.001);
    }
}
