//! Routing grid: 6 rows x 14 columns, cables from `from_rows` sources. As in Axe-Edit, a
//! click selects a cell and a double-click bypasses or engages its block; engaged blocks
//! carry their kind's colour, bypassed ones go grey. The edit bar below moves, cables,
//! places and removes blocks.

use super::state::AppState;
use super::test_id::TestId;
use super::theme::{ACCENT, AMBER, CORAL};
use crate::catalog::{self, Catalog};
use crate::codec::axe3;
use crate::codec::body::{GridCell, PresetBody};
use crate::device::worker::{Command, GridEdit};
use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use std::sync::mpsc::Sender;

const ROWS: usize = 6;
const COLS: usize = 14;
const GAP_X: f32 = 26.0; // room for cables
const GAP_Y: f32 = 10.0;
const CELL_BG: Color32 = Color32::from_rgb(0x1c, 0x21, 0x28);
const CABLE: Color32 = Color32::from_rgb(0x7f, 0x95, 0xa8);
const EDGE: Color32 = Color32::from_rgb(0x4a, 0x55, 0x64);

/// What the user did to a cell of the grid.
#[derive(Debug, PartialEq, Eq)]
pub enum Pick {
    /// A cell, empty ones included: `(row, col)`.
    Select(u8, u8),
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

/// Draw the grid; returns what the user did to a cell.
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
    for (row, col) in (0..ROWS as u8).flat_map(|r| (0..COLS as u8).map(move |c| (r, c))) {
        let r = rect_of(usize::from(row), usize::from(col));
        let cell = cell_at(body, row, col);
        // Occupied cells keep `grid.cell.*`, which the UI tests count as blocks.
        let id = match cell {
            Some(_) => format!("grid.cell.{row}.{col}"),
            None => format!("grid.empty.{row}.{col}"),
        };
        let resp = ui
            .interact(r, ui.scope_id().with((row, col)), Sense::click())
            .test_id(id);
        let selected = st.selected_cell == Some((row, col));
        match cell {
            Some(c) if !c.is_shunt => paint_block(&painter, r, c, st, resp.hovered()),
            _ => {
                if cell.is_some() {
                    painter.line_segment([r.left_center(), r.right_center()], cable);
                }
                if selected || resp.hovered() {
                    let edge = if selected { ACCENT } else { EDGE };
                    painter.rect_stroke(r, 6.0, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
                }
            }
        }
        match cell {
            Some(c) if !c.is_shunt && resp.double_clicked() => {
                clicked = Some(Pick::Bypass(c.effect_id))
            }
            _ if resp.clicked() => clicked = Some(Pick::Select(row, col)),
            _ => {}
        }
    }
    clicked
}

fn cell_at(body: &PresetBody, row: u8, col: u8) -> Option<&GridCell> {
    body.grid.iter().find(|g| (g.row, g.col) == (row, col))
}

/// Block types the add menu offers: shunt first, then the catalog's name for each type.
fn block_types(cat: &Catalog) -> Vec<(u8, String)> {
    let mut out = vec![(axe3::BLOCK_TYPE_SHUNT, "Shunt".to_string())];
    out.extend(axe3::BLOCK_TYPES.iter().filter_map(|&(t, first)| {
        let (f, inst) = cat.family_for_effect(first)?;
        // Inputs and outputs have one type per instance.
        let name = if (41..=49).contains(&t) {
            format!("{} {inst}", f.name)
        } else {
            f.name.clone()
        };
        Some((t, name))
    }));
    out
}

/// Edits for the selected cell. Nothing is changed locally: the worker re-reads the preset
/// after each edit, since the unit rewires cables on its own.
pub fn edit_bar(ui: &mut Ui, st: &mut AppState, cat: &Catalog, tx: &Sender<Command>) {
    let (Some(body), Some((row, col))) = (&st.body, st.selected_cell) else {
        return;
    };
    let cell = col * ROWS as u8 + row;
    let here = cell_at(body, row, col);
    let free = |r: u8| cell_at(body, r, col).is_none();
    let mut edit = None;
    ui.add_enabled_ui(st.is_connected(), |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("Row {} col {}", row + 1, col + 1));
            if let Some(c) = here {
                let up = row > 0 && free(row - 1);
                if ui
                    .add_enabled(up, egui::Button::new("Up"))
                    .test_id("grid.edit.up")
                    .clicked()
                {
                    edit = Some(GridEdit::Move { cell, down: false });
                }
                let down = usize::from(row) + 1 < ROWS && free(row + 1);
                if ui
                    .add_enabled(down, egui::Button::new("Down"))
                    .test_id("grid.edit.down")
                    .clicked()
                {
                    edit = Some(GridEdit::Move { cell, down: true });
                }
                if ui.button("Remove").test_id("grid.edit.remove").clicked() {
                    edit = Some(GridEdit::Remove { cell });
                }
                if col > 0 {
                    ui.separator();
                    ui.label("Inputs:");
                    for r in (0..ROWS as u8).filter(|&r| cell_at(body, r, col - 1).is_some()) {
                        let mut on = c.from_rows.contains(&r);
                        let id = format!("grid.edit.in.{r}");
                        if ui
                            .toggle_value(&mut on, format!("row {}", r + 1))
                            .test_id(id)
                            .clicked()
                        {
                            let from = (col - 1) * ROWS as u8 + r;
                            edit = Some(GridEdit::Link {
                                from,
                                to: cell,
                                connect: on,
                            });
                        }
                    }
                }
            }
            if here.is_none_or(|c| c.is_shunt) {
                ui.separator();
                let types = block_types(cat);
                let mut pick = usize::MAX;
                egui::ComboBox::from_id_salt("grid.edit.add")
                    .selected_text("Add block")
                    .show_index(ui, &mut pick, types.len(), |i| {
                        types.get(i).map_or("", |t| t.1.as_str())
                    })
                    .test_id("grid.edit.add");
                if let Some(&(type_id, _)) = types.get(pick) {
                    edit = Some(GridEdit::Insert { cell, type_id });
                }
            }
        });
    });
    let Some(e) = edit else { return };
    let _ = tx.send(Command::GridEdit(e));
    match e {
        // Keep the moved block selected, so it can move again.
        GridEdit::Move { down, .. } => {
            st.selected_cell = Some((if down { row + 1 } else { row - 1 }, col))
        }
        GridEdit::Remove { .. } => st.selected = None,
        _ => {}
    }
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
    let selected = st.selected_cell == Some((c.row, c.col));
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
