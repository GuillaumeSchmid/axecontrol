//! Custom-painted widgets.

use super::theme::ACCENT;
use egui::{Color32, Sense, Stroke, Ui, Vec2};
use std::f32::consts::PI;

const DIAL: f32 = 46.0;
/// Display units per full range per pixel of drag is range / PX_FULL; shift divides by FINE.
const PX_FULL: f64 = 160.0;
const FINE: f64 = 10.0;

/// Vertical-drag knob. Marks the response changed only on real drag movement; the caller
/// decides what a double-click means (reset to the device default).
// ponytail: drag is linear in display units, so log-tapered params feel coarse at the low end.
pub fn knob(
    ui: &mut Ui,
    id: &str,
    value: &mut f64,
    min: f64,
    max: f64,
    unit: &str,
    enabled: bool,
) -> egui::Response {
    let mut resp = eguidev::id(ui, id, |ui| {
        ui.vertical_centered(|ui| {
            let sense = if enabled {
                Sense::click_and_drag()
            } else {
                Sense::hover()
            };
            let (rect, mut r) = ui.allocate_exact_size(Vec2::splat(DIAL), sense);
            if enabled && r.dragged() {
                let fine = ui.input(|i| i.modifiers.shift);
                let dy = f64::from(r.drag_delta().y);
                if dy != 0.0 {
                    let step = (max - min) / PX_FULL / if fine { FINE } else { 1.0 };
                    let nv = (*value - dy * step).clamp(min, max);
                    if nv != *value {
                        *value = nv;
                        r.mark_changed();
                    }
                }
            }
            let f = if max > min {
                ((*value - min) / (max - min)).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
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
