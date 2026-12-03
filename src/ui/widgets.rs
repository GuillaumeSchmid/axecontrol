//! Custom-painted widgets.

use super::test_id::TestId;
use super::theme::ACCENT;
use crate::catalog::RangeRow;
use crate::codec::block_params::{display_to_raw, raw_to_display};
use egui::{Color32, Sense, Stroke, Ui, Vec2};
use std::f32::consts::PI;

const DIAL: f32 = 46.0;
/// The value field above the dial.
const FIELD: Vec2 = Vec2::new(72.0, 16.0);
/// Height a knob takes: field, gap, dial.
pub const KNOB_H: f32 = FIELD.y + 2.0 + DIAL;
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

/// A number typed into a knob's value field: the leading number of `text`, if it lies inside
/// the row's display range. Anything else is refused rather than clamped, so a typo cannot
/// write an extreme value to the unit.
pub fn typed_value(row: &RangeRow, text: &str) -> Option<f64> {
    let t = text.trim();
    let numeric = |(i, c): (usize, char)| {
        c.is_ascii_digit() || c == '.' || (i == 0 && matches!(c, '-' | '+'))
    };
    let end = t.char_indices().find(|&ic| !numeric(ic));
    let v: f64 = t[..end.map_or(t.len(), |(i, _)| i)].parse().ok()?;
    let (lo, hi) = (
        row.display_min.min(row.display_max),
        row.display_min.max(row.display_max),
    );
    (lo..=hi).contains(&v).then_some(v)
}

/// The value field above a knob (as in Axe-Edit). A click turns it into a text field: Enter
/// returns the typed value if `typed_value` accepts it; Escape or clicking away drops it.
fn value_field(
    ui: &mut Ui,
    id: &str,
    value: f64,
    row: &RangeRow,
    unit: &str,
    enabled: bool,
) -> Option<f64> {
    let key = egui::Id::unique((id, "typed"));
    let font = egui::FontId::monospace(11.0);
    let shown = fmt(value, row.display_max - row.display_min);
    let mut typed = None;
    let field = 'field: {
        if let Some(mut buf) = ui.data(|d| d.get_temp::<String>(key)) {
            let edit = egui::TextEdit::singleline(&mut buf)
                .font(font)
                .align(egui::Align2::CENTER_CENTER);
            let r = ui.add_sized(FIELD, edit);
            if r.lost_focus() {
                ui.data_mut(|d| d.remove_temp::<String>(key));
                if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    typed = typed_value(row, &buf);
                }
            } else {
                r.request_focus(); // the click that opened the field went to the readout
                ui.data_mut(|d| d.insert_temp(key, buf));
            }
            break 'field r;
        }
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, r) = ui.allocate_exact_size(FIELD, sense);
        let (bg, fg) = if r.hovered() && enabled {
            (ui.visuals().widgets.hovered.bg_fill, Color32::WHITE)
        } else {
            (ui.visuals().extreme_bg_color, Color32::from_gray(210))
        };
        ui.painter().rect_filled(rect, 3.0, bg);
        let sep = if unit.is_empty() { "" } else { " " };
        let text = format!("{shown}{sep}{unit}");
        let at = rect.center();
        ui.painter()
            .text(at, egui::Align2::CENTER_CENTER, text, font, fg);
        if r.clicked() {
            ui.data_mut(|d| d.insert_temp(key, shown));
        }
        r
    };
    field.test_id(format!("{id}.value"));
    typed
}

/// Vertical-drag knob under its value field. The response is marked changed on real drag
/// movement and on a typed value; the caller decides what a double-click means. While
/// dragging, the local value wins over `value` so a re-read cannot move the knob mid-drag.
pub fn knob(
    ui: &mut Ui,
    id: &str,
    value: &mut f64,
    row: &RangeRow,
    unit: &str,
    enabled: bool,
) -> egui::Response {
    let typed = value_field(ui, id, *value, row, unit, enabled);
    let mut resp = {
        let sense = if enabled {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        };
        let (rect, mut r) = ui.allocate_exact_size(Vec2::splat(DIAL), sense);
        let key = r.id.with("drag");
        if let Some(v) = typed {
            *value = v;
            r.mark_changed();
        }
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
        r
    }
    .test_id(id);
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
    fn a_typed_value_must_be_a_number_inside_the_range() {
        let r = row(0.0, 10.0, "linear");
        assert_eq!(typed_value(&r, "4.38"), Some(4.38));
        assert_eq!(typed_value(&r, " 7 dB "), Some(7.0)); // a pasted readout
        assert_eq!(typed_value(&r, "10"), Some(10.0));
        assert_eq!(typed_value(&r, "100"), None); // a slip must not write the maximum
        assert_eq!(typed_value(&r, "-1"), None);
        assert_eq!(typed_value(&r, ""), None);
        assert_eq!(typed_value(&r, "loud"), None);
        assert_eq!(
            typed_value(&row(-80.0, 20.0, "linear"), "-12.5"),
            Some(-12.5)
        );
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
