//! Routing grid: 6 rows x 14 columns, cables from `from_rows` sources. As in Axe-Edit, a
//! click selects a block and a double-click bypasses or engages it; engaged blocks carry
//! their kind's colour, bypassed ones go grey.

use super::state::AppState;
use super::test_id::TestId;
use super::theme::{ACCENT, AMBER, CORAL};
use crate::catalog;
use crate::codec::body::GridCell;
use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Ui, Vec2};

const ROWS: usize = 6;
const COLS: usize = 14;
const GAP_X: f32 = 26.0; // room for cables
const GAP_Y: f32 = 10.0;
const CELL_BG: Color32 = Color32::from_rgb(0x1c, 0x21, 0x28);
const CABLE: Color32 = Color32::from_rgb(0x7f, 0x95, 0xa8);
const EDGE: Color32 = Color32::from_rgb(0x4a, 0x55, 0x64);

/// What the user did to a block of the grid.
#[derive(Debug, PartialEq, Eq)]
pub enum Pick {
    Select(u16),
    /// Bypass or engage it (and select it).
    Bypass(u16),
}

/// Stripe colour by the kind of effect, so the chain reads at a glance.
fn tint(family: &str) -> Color32 {
    let rgb = |r, g, b| Color32::from_rgb(r, g, b);
    match family {
        "DISTORT" | "FUZZ" | "DYNDIST" => AMBER,
        "CABINET" | "IRPLAYER" | "TONEMATCH" => rgb(0x2e, 0xb8, 0x9a),
        "DELAY" | "MULTITAP" | "PLEX" | "TENTAP" | "MEGATAP" | "REVERB" => rgb(0x9d, 0x7c, 0xf5),
        "CHORUS" | "FLANGER" | "PHASER" | "ROTARY" | "TREMOLO" | "PITCH" | "RINGMOD" | "SYNTH"
        | "VOCODER" | "FORMANT" => rgb(0x6c, 0xc6, 0x5a),
        "COMP" | "MULTICOMP" | "GATE" | "VOLUME" => rgb(0x4d, 0x9f, 0xf0),
        "GEQ" | "PEQ" | "FILTER" | "WAH" | "ENHANCER" | "CROSSOVER" | "RESONATOR" => {
            rgb(0xe6, 0xd0, 0x4a)
        }
        _ => EDGE, // inputs, outputs, mixers, loopers: plumbing
    }
}

/// The block an arrow key moves the selection to: the nearest one further along `(dx, dy)`
/// (columns, rows), preferring the same row or column. With nothing selected, the first block.
pub fn neighbour(cells: &[GridCell], from: Option<u16>, dx: i8, dy: i8) -> Option<u16> {
    let blocks = || cells.iter().filter(|c| !c.is_shunt);
    let Some(at) = from.and_then(|eid| blocks().find(|c| c.effect_id == eid)) else {
        return blocks().min_by_key(|c| (c.col, c.row)).map(|c| c.effect_id);
    };
    let ahead = |c: &&GridCell| {
        let (dc, dr) = (
            i16::from(c.col) - i16::from(at.col),
            i16::from(c.row) - i16::from(at.row),
        );
        (dc * i16::from(dx) > 0 || dr * i16::from(dy) > 0).then_some((dc.abs(), dr.abs()))
    };
    // Along the direction of travel first, then across it.
    let key = |(dc, dr): (i16, i16)| if dx != 0 { (dc, dr) } else { (dr, dc) };
    blocks()
        .filter_map(|c| ahead(&c).map(|d| (key(d), c.effect_id)))
        .min()
        .map(|(_, eid)| eid)
}

/// Draw the grid; returns what the user did to a block.
pub fn show(ui: &mut Ui, st: &AppState) -> Option<Pick> {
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
        let resp = ui
            .interact(r, ui.scope_id().with((c.row, c.col)), Sense::click())
            .test_id(id);
        if !c.is_shunt {
            paint_block(&painter, r, c, st, resp.hovered());
            if resp.double_clicked() {
                clicked = Some(Pick::Bypass(c.effect_id));
            } else if resp.clicked() {
                clicked = Some(Pick::Select(c.effect_id));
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
    let family = catalog::current().family_for_effect(c.effect_id);
    let stripe = family.map_or(EDGE, |(f, _)| tint(&f.family));
    let stripe = if bypassed {
        stripe.linear_multiply(0.25)
    } else {
        stripe
    };
    let bar = Rect::from_min_max(
        Pos2::new(r.left() + 6.0, r.bottom() - 5.0),
        Pos2::new(r.right() - 6.0, r.bottom() - 2.5),
    );
    p.rect_filled(bar, 1.0, stripe);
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

#[cfg(test)]
mod tests {
    use super::neighbour;
    use crate::codec::body::GridCell;

    fn cell(effect_id: u16, row: u8, col: u8) -> GridCell {
        GridCell {
            effect_id,
            row,
            col,
            route_flag: 0,
            name: String::new(),
            from_rows: vec![],
            is_shunt: effect_id >= 1024,
        }
    }

    #[test]
    fn arrows_walk_the_chain_and_its_branches() {
        // input(0) - amp 1 / amp 2 in parallel (col 1) - shunt - cab (col 3)
        let g = [
            cell(37, 1, 0),
            cell(58, 1, 1),
            cell(59, 2, 1),
            cell(1025, 1, 2),
            cell(62, 1, 3),
        ];
        assert_eq!(neighbour(&g, None, 1, 0), Some(37)); // nothing selected: the first block
        assert_eq!(neighbour(&g, Some(37), 1, 0), Some(58)); // same row wins over the branch
        assert_eq!(neighbour(&g, Some(58), 1, 0), Some(62)); // shunts are skipped
        assert_eq!(neighbour(&g, Some(62), -1, 0), Some(58));
        assert_eq!(neighbour(&g, Some(58), 0, 1), Some(59));
        assert_eq!(neighbour(&g, Some(59), 0, -1), Some(58));
        assert_eq!(neighbour(&g, Some(62), 1, 0), None); // the end of the chain
        assert_eq!(neighbour(&g, Some(58), 0, -1), None);
    }
}
