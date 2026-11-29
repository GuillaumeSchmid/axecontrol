//! Custom-painted widgets.

use super::theme::ACCENT;
use crate::catalog::RangeRow;
use crate::codec::block_params::{display_to_raw, raw_to_display};
use egui::{Color32, Sense, Stroke, Ui, Vec2};
use std::f32::consts::PI;

const DIAL: f32 = 46.0;
/// Normalised drag travel per pixel; shift divides by `FINE`.
const STEP: f64 = 1.0 / 160.0;
const FINE: f64 = 10.0;
const WIRE_MAX: f64 = 65534.0;
/// Largest pointer travel honoured per frame; a bigger jump is a teleport, not a drag.
const MAX_DY: f64 = 40.0;

/// One drag step in normalised raw space (`n = raw / 65534`), so log tapers stay usable.
/// `dy` is the pointer delta in pixels (up is negative), clamped to `MAX_DY`. On the
/// press frame (`started`) the delta is the pointer's jump to the knob and is ignored
/// (on hardware it once wrote Gain to max). Returns the new display value.
pub fn drag_value(row: &RangeRow, value: f64, dy: f64, fine: bool, started: bool) -> f64 {
    if started {
        return value;
    }
    let dy = dy.clamp(-MAX_DY, MAX_DY);
    let n = f64::from(display_to_raw(row, value)) / WIRE_MAX;
    let n = (n - dy * STEP / if fine { FINE } else { 1.0 }).clamp(0.0, 1.0);
    raw_to_display(row, (n * WIRE_MAX).round() as u16) // n is clamped to 0..=1
}

/// Vertical-drag knob. Marks the response changed only on real drag movement; the caller
/// decides what a double-click means. While dragging, the local value wins over `value`
/// so a re-read cannot move the knob mid-drag.
pub fn knob(
    ui: &mut Ui,
    id: &str,
    value: &mut f64,
    row: &RangeRow,
    unit: &str,
    enabled: bool,
) -> egui::Response {
    let (min, max) = (row.display_min, row.display_max);
    let mut resp = eguidev::id(ui, id, |ui| {
        ui.vertical_centered(|ui| {
            let sense = if enabled {
                Sense::click_and_drag()
            } else {
                Sense::hover()
            };
            let (rect, mut r) = ui.allocate_exact_size(Vec2::splat(DIAL), sense);
            let key = r.id.with("drag");
            if enabled && r.dragged() {
                let held = ui.data(|d| d.get_temp::<f64>(key));
                *value = held.unwrap_or(*value);
                let fine = ui.input(|i| i.modifiers.shift);
                let dy = f64::from(r.drag_delta().y);
                let nv = drag_value(row, *value, dy, fine, r.drag_started());
                if nv != *value {
                    *value = nv;
                    r.mark_changed();
                }
                ui.data_mut(|d| d.insert_temp(key, *value));
            } else {
                ui.data_mut(|d| d.remove_temp::<f64>(key));
            }
            let f = (f64::from(display_to_raw(row, *value)) / WIRE_MAX) as f32;
            let (c, rad) = (rect.center(), DIAL / 2.0 - 3.0);
            let (track, fill) = if enabled {
                (Color32::from_gray(50), ACCENT)
            } else {
                (Color32::from_gray(38), Color32::from_gray(80))
            };
            let a0 = PI * 0.75;
            let arc = |t0: f32, t1: f32, color: Color32| {
                let pts: Vec<_> = (0..=24)
                    .map(|i| {
                        let a = a0 + (t0 + (t1 - t0) * i as f32 / 24.0) * PI * 1.5;
                        c + Vec2::angled(a) * rad
                    })
                    .collect();
                ui.painter()
                    .add(egui::Shape::line(pts, Stroke::new(3.0, color)));
            };
            arc(0.0, 1.0, track);
            if f > 0.0 {
                arc(0.0, f, fill);
            }
            let a = a0 + f * PI * 1.5;
            ui.painter().line_segment(
                [c + Vec2::angled(a) * (rad - 9.0), c + Vec2::angled(a) * rad],
                Stroke::new(2.0, Color32::from_gray(230)),
            );
            let sep = if unit.is_empty() { "" } else { " " };
            ui.label(
                egui::RichText::new(format!("{}{sep}{unit}", fmt(*value, max - min)))
                    .monospace()
                    .size(11.0),
            );
            r
        })
        .inner
    });
    if !enabled {
        resp = resp.on_hover_text(crate::ui::block::UNVERIFIED);
    }
    resp
}

/// Enough digits to tell neighbouring drag steps apart.
fn fmt(v: f64, span: f64) -> String {
    if span >= 200.0 {
        format!("{v:.0}")
    } else if span >= 20.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(min: f64, max: f64, taper: &str) -> RangeRow {
        RangeRow {
            display_min: min,
            display_max: max,
            typecode: None,
            taper: Some(taper.into()),
            kind: Some("float".into()),
            enum_count: None,
            default_raw: None,
            scale: None,
            step: None,
            unit: None,
            taper_points: None,
        }
    }

    #[test]
    fn log_drag_near_minimum_is_fine_grained() {
        let r = row(400.0, 40000.0, "log");
        let v = drag_value(&r, 400.0, -1.0, false, false);
        assert!(v > 400.0 && v - 400.0 < 0.01 * (40000.0 - 400.0), "{v}");
        // and the top end moves further per pixel, as a log scale should
        let hi = drag_value(&r, 30000.0, -1.0, false, false) - 30000.0;
        assert!(hi > v - 400.0);
    }

    #[test]
    fn drag_clamps_and_fine_is_smaller() {
        let r = row(0.0, 10.0, "linear");
        assert_eq!(drag_value(&r, 10.0, -50.0, false, false), 10.0);
        assert_eq!(drag_value(&r, 0.0, 50.0, false, false), 0.0);
        assert!(drag_value(&r, 5.0, -1.0, true, false) < drag_value(&r, 5.0, -1.0, false, false));
    }

    #[test]
    fn press_frame_jump_is_ignored() {
        // Hardware B4: pointer teleported 54 px onto the knob and pressed in one frame.
        let r = row(0.0, 10.0, "linear");
        assert_eq!(drag_value(&r, 7.45, -54.0, false, true), 7.45);
    }

    #[test]
    fn per_frame_delta_is_clamped() {
        let r = row(0.0, 100.0, "linear");
        let big = drag_value(&r, 0.0, -1000.0, false, false);
        assert_eq!(big, drag_value(&r, 0.0, -40.0, false, false));
        assert!(big < 30.0, "{big}"); // 40 px of 160 is a quarter turn
    }
}
