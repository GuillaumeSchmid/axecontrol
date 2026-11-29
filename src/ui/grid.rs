//! Routing grid: 6 rows x 14 columns, cables from `from_rows` sources, click selects.

use super::state::AppState;
use super::theme::{ACCENT, CORAL};
use crate::codec::body::GridCell;
use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Ui, Vec2};

const ROWS: usize = 6;
const COLS: usize = 14;
const GAP_X: f32 = 26.0; // room for cables
const GAP_Y: f32 = 10.0;
const CELL_BG: Color32 = Color32::from_rgb(0x1c, 0x21, 0x28);
const CABLE: Color32 = Color32::from_rgb(0x7f, 0x95, 0xa8);
const EDGE: Color32 = Color32::from_rgb(0x4a, 0x55, 0x64);

/// Draw the grid; returns the effect id of a clicked block.
pub fn show(ui: &mut Ui, st: &AppState) -> Option<u16> {
    let Some(body) = &st.body else {
        ui.label("No preset loaded");
        return None;
    };
    let avail = ui.available_width();
    // Below 64 px the block names overflow their cells; the caller scrolls instead.
    let cw = ((avail - GAP_X * (COLS as f32 - 1.0)) / COLS as f32).clamp(64.0, 110.0);
    let ch = (cw * 0.62).clamp(30.0, 64.0);
    let size = Vec2::new(
        cw * COLS as f32 + GAP_X * (COLS as f32 - 1.0),
        ch * ROWS as f32 + GAP_Y * (ROWS as f32 - 1.0),
    );
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    let rect_of = |row: usize, col: usize| {
        Rect::from_min_size(
            area.min + Vec2::new(col as f32 * (cw + GAP_X), row as f32 * (ch + GAP_Y)),
            Vec2::new(cw, ch),
        )
    };
    let painter = ui.painter().clone();
    let cable = Stroke::new(2.0, CABLE);

    // Cables first, so cells draw over the line ends.
    for c in &body.grid {
        let (row, col) = (usize::from(c.row), usize::from(c.col));
        let to = rect_of(row, col).left_center();
        for &fr in &c.from_rows {
            if col == 0 {
                continue;
            }
            let from = rect_of(usize::from(fr), col - 1).right_center();
            let mid = (from.x + to.x) / 2.0;
            painter.line_segment([from, Pos2::new(mid, from.y)], cable);
            painter.line_segment([Pos2::new(mid, from.y), Pos2::new(mid, to.y)], cable);
            painter.line_segment([Pos2::new(mid, to.y), to], cable);
        }
    }

    let mut clicked = None;
    for c in &body.grid {
        let r = rect_of(usize::from(c.row), usize::from(c.col));
        if c.is_shunt {
            painter.line_segment([r.left_center(), r.right_center()], cable);
        }
        let id = format!("grid.cell.{}.{}", c.row, c.col);
        let resp = eguidev::id(ui, id, |ui| {
            ui.interact(r, ui.id().with((c.row, c.col)), Sense::click())
        });
        if !c.is_shunt {
            paint_block(&painter, r, c, st, resp.hovered());
            if resp.clicked() {
                clicked = Some(c.effect_id);
            }
        }
    }
    clicked
}

fn paint_block(p: &egui::Painter, r: Rect, c: &GridCell, st: &AppState, hovered: bool) {
    let blk = st
        .body
        .as_ref()
        .and_then(|b| b.blocks.iter().find(|b| b.effect_id == c.effect_id));
    let scene = usize::from(st.scene);
    let bypassed = blk.is_some_and(|b| b.scene_bypass.get(scene).copied().unwrap_or(false));
    let fill = if bypassed {
        CORAL.linear_multiply(0.25)
    } else {
        CELL_BG
    };
    let selected = st.selected == Some(c.effect_id);
    let edge = if selected {
        Stroke::new(2.0, ACCENT)
    } else if hovered {
        Stroke::new(1.0, ACCENT.linear_multiply(0.5))
    } else {
        Stroke::new(1.0, EDGE)
    };
    p.rect(r, 6.0, fill, edge, egui::StrokeKind::Inside);
    let text = if bypassed {
        Color32::from_gray(150)
    } else {
        Color32::from_gray(225)
    };
    p.text(
        r.center(),
        Align2::CENTER_CENTER,
        &c.name,
        FontId::proportional(12.0),
        text,
    );
    if let Some(&ch) = blk.and_then(|b| b.scene_channels.get(scene)) {
        let badge = Rect::from_min_size(r.right_top() + Vec2::new(-16.0, 3.0), Vec2::splat(13.0));
        p.rect_filled(badge, 3.0, ACCENT.linear_multiply(0.3));
        p.text(
            badge.center(),
            Align2::CENTER_CENTER,
            ch,
            FontId::monospace(9.0),
            ACCENT,
        );
    }
}
