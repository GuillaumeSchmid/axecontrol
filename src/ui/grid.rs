//! Routing grid: 6 rows x 14 columns, cables from `from_rows` sources. As in Axe-Edit, a
//! click selects a cell and a double-click bypasses or engages its block; engaged blocks
//! carry their kind's colour, bypassed ones go grey. The edit bar below moves, cables,
//! places and removes blocks.
//!
//! Each occupied cell has a plug on its left (input) and right (output) side. Clicking one
//! starts route mode: a click on a plug of the other side, further along the chain, cables
//! the two; a click on a plug already cabled to it (drawn red) removes that cable. A cable
//! that skips columns is routed along the output's row through shunts placed in its empty
//! cells.

use super::state::AppState;
use super::test_id::TestId;
use super::theme::{ACCENT, AMBER};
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
/// Cables and plugs a click would remove.
const UNPLUG: Color32 = Color32::from_rgb(0xe5, 0x3e, 0x3e);
const PLUG_R: f32 = 4.0;
const BYPASSED_BG: Color32 = Color32::from_rgb(0x26, 0x28, 0x2b);

/// One side of an occupied cell: `out` is the right side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plug {
    pub row: u8,
    pub col: u8,
    pub out: bool,
}

fn cell_index(row: u8, col: u8) -> u8 {
    col * ROWS as u8 + row
}

/// The plugs cabled to `p`: sources in the previous column for an input, targets in the
/// next column for an output.
pub fn cabled(body: &PresetBody, p: Plug) -> Vec<Plug> {
    if p.out {
        body.grid
            .iter()
            .filter(|c| c.col == p.col + 1 && c.from_rows.contains(&p.row))
            .map(|c| Plug {
                row: c.row,
                col: c.col,
                out: false,
            })
            .collect()
    } else if p.col == 0 {
        vec![]
    } else {
        cell_at(body, p.row, p.col)
            .map(|c| {
                c.from_rows.iter().map(|&r| Plug {
                    row: r,
                    col: p.col - 1,
                    out: true,
                })
            })
            .into_iter()
            .flatten()
            .collect()
    }
}

/// The edits that cable plugs `a` and `b`, in either order: one output, one input in a later
/// column, both on occupied cells. Columns in between are bridged along the output's row:
/// empty cells get a shunt, shunts are reused, anything else refuses (`None`). Cables that
/// already exist are skipped, so the list may be empty.
pub fn route(body: &PresetBody, a: Plug, b: Plug) -> Option<Vec<GridEdit>> {
    let (from, to) = match (a.out, b.out) {
        (true, false) => (a, b),
        (false, true) => (b, a),
        _ => return None,
    };
    if from.col >= to.col
        || cell_at(body, from.row, from.col).is_none()
        || cell_at(body, to.row, to.col).is_none()
    {
        return None;
    }
    let mut edits = Vec::new();
    let mut prev = from.row;
    let mut link = |edits: &mut Vec<GridEdit>, col: u8, row: u8, cell: Option<&GridCell>| {
        if !cell.is_some_and(|c| c.from_rows.contains(&prev)) {
            edits.push(GridEdit::Link {
                from: cell_index(prev, col - 1),
                to: cell_index(row, col),
                connect: true,
            });
        }
        prev = row;
    };
    for col in from.col + 1..to.col {
        let cell = cell_at(body, from.row, col);
        match cell {
            None => edits.push(GridEdit::Insert {
                cell: cell_index(from.row, col),
                type_id: axe3::BLOCK_TYPE_SHUNT,
            }),
            Some(c) if c.is_shunt => {}
            Some(_) => return None,
        }
        link(&mut edits, col, from.row, cell);
    }
    link(&mut edits, to.col, to.row, cell_at(body, to.row, to.col));
    Some(edits)
}

/// A click on plug `p`: starts, restarts or ends route mode (`st.route`). Returns the edits
/// to send when it cables or uncables two plugs.
pub fn click_plug(st: &mut AppState, p: Plug) -> Option<Vec<GridEdit>> {
    let body = st.body.as_ref()?;
    let Some(start) = st.route.take() else {
        st.route = Some(p);
        return None;
    };
    if start == p {
        return None;
    }
    if cabled(body, start).contains(&p) {
        let (from, to) = if start.out { (start, p) } else { (p, start) };
        return Some(vec![GridEdit::Link {
            from: cell_index(from.row, from.col),
            to: cell_index(to.row, to.col),
            connect: false,
        }]);
    }
    match route(body, start, p) {
        Some(edits) if !edits.is_empty() => Some(edits),
        // Not a target: route from this plug instead.
        _ => {
            st.route = Some(p);
            None
        }
    }
}

/// What the user did to a cell of the grid.
#[derive(Debug, PartialEq, Eq)]
pub enum Pick {
    /// A cell, empty ones included: `(row, col)`.
    Select(u8, u8),
    /// Bypass or engage it (and select it).
    Bypass(u16),
    Plug(Plug),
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

    let unplug = st.route.map(|p| cabled(body, p)).unwrap_or_default();
    let removable = |fr: u8, row: u8, col: u8| {
        st.route.is_some_and(|p| {
            let (from, to) = (
                Plug {
                    row: fr,
                    col: col - 1,
                    out: true,
                },
                Plug {
                    row,
                    col,
                    out: false,
                },
            );
            (p == from && unplug.contains(&to)) || (p == to && unplug.contains(&from))
        })
    };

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
            let cable = if removable(fr, c.row, c.col) {
                Stroke::new(2.0, UNPLUG)
            } else {
                cable
            };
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
    // Plugs after the cells, so they take the click over the cell under them.
    for c in &body.grid {
        let r = rect_of(usize::from(c.row), usize::from(c.col));
        for out in [false, true] {
            if (out && usize::from(c.col) + 1 == COLS) || (!out && c.col == 0) {
                continue;
            }
            let p = Plug {
                row: c.row,
                col: c.col,
                out,
            };
            let at = if out {
                r.right_center()
            } else {
                r.left_center()
            };
            let side = if out { "out" } else { "in" };
            let resp = ui
                .interact(
                    Rect::from_center_size(at, Vec2::splat(PLUG_R * 3.5)),
                    ui.scope_id().with(("plug", p.row, p.col, out)),
                    Sense::click(),
                )
                .on_hover_text(if out { "Output" } else { "Input" })
                .test_id(format!("grid.plug.{side}.{}.{}", c.row, c.col));
            let (fill, edge) = match st.route {
                Some(s) if s == p => (ACCENT, ACCENT),
                Some(_) if unplug.contains(&p) => (UNPLUG, UNPLUG),
                Some(s) if route(body, s, p).is_some_and(|e| !e.is_empty()) => (CELL_BG, ACCENT),
                _ if resp.hovered() => (CELL_BG, ACCENT),
                _ => (CELL_BG, CABLE),
            };
            painter.circle(at, PLUG_R, fill, Stroke::new(1.5, edge));
            if resp.clicked() {
                clicked = Some(Pick::Plug(p));
            }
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
    let _ = tx.send(Command::GridEdit(vec![e]));
    match e {
        // Keep the moved block selected, so it can move again.
        GridEdit::Move { down, .. } => {
            st.selected_cell = Some((if down { row + 1 } else { row - 1 }, col))
        }
        GridEdit::Remove { .. } => st.selected = None,
        _ => {}
    }
}

/// A block: kind stripe, name and channel badge. The selected block has a halo. A bypassed
/// one goes grey, with the cable running through it under its name.
fn paint_block(p: &egui::Painter, r: Rect, c: &GridCell, st: &AppState, hovered: bool) {
    let blk = st
        .body
        .as_ref()
        .and_then(|b| b.blocks.iter().find(|b| b.effect_id == c.effect_id));
    let scene = usize::from(st.scene);
    let bypassed = blk.is_some_and(|b| b.scene_bypass.get(scene).copied().unwrap_or(false));
    let fill = if bypassed { BYPASSED_BG } else { CELL_BG };
    let selected = st.selected_cell == Some((c.row, c.col));
    if selected {
        let halo = egui::Shadow {
            offset: [0, 0],
            blur: 14,
            spread: 2,
            color: ACCENT.gamma_multiply(0.7),
        };
        p.add(halo.as_shape(r, 6.0));
    }
    let edge = if selected {
        Stroke::new(1.5, ACCENT)
    } else if hovered {
        Stroke::new(1.0, ACCENT.linear_multiply(0.5))
    } else {
        Stroke::new(1.0, EDGE)
    };
    p.rect(r, 6.0, fill, edge, egui::StrokeKind::Inside);
    if bypassed {
        p.line_segment([r.left_center(), r.right_center()], Stroke::new(2.0, CABLE));
    }
    let family = catalog::current().family_for_effect(c.effect_id);
    let stripe = family.map_or(EDGE, |(f, _)| tint(&f.family));
    let stripe = if bypassed { EDGE } else { stripe };
    let bar = Rect::from_min_max(
        Pos2::new(r.left() + 6.0, r.bottom() - 5.0),
        Pos2::new(r.right() - 6.0, r.bottom() - 2.5),
    );
    p.rect_filled(bar, 1.0, stripe);
    let text = if bypassed {
        Color32::from_gray(175)
    } else {
        Color32::from_gray(225)
    };
    let name = p.layout_no_wrap(c.name.clone(), FontId::proportional(12.0), text);
    let at = Align2::CENTER_CENTER.anchor_size(r.center(), name.size());
    if bypassed {
        // The name sits on a patch of the fill, so the cable does not cross it.
        p.rect_filled(at.expand2(Vec2::new(4.0, 1.0)), 3.0, fill);
    }
    p.galley(at.min, name, text);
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
    use super::{Plug, cabled, click_plug, neighbour, route};
    use crate::codec::axe3::BLOCK_TYPE_SHUNT;
    use crate::codec::body::{GridCell, PresetBody};
    use crate::device::worker::GridEdit;
    use crate::ui::state::AppState;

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

    fn wired(effect_id: u16, row: u8, col: u8, from_rows: &[u8]) -> GridCell {
        GridCell {
            from_rows: from_rows.to_vec(),
            ..cell(effect_id, row, col)
        }
    }

    fn plug(row: u8, col: u8, out: bool) -> Plug {
        Plug { row, col, out }
    }

    fn link(from: (u8, u8), to: (u8, u8), connect: bool) -> GridEdit {
        let ix = |(r, c): (u8, u8)| c * 6 + r;
        GridEdit::Link {
            from: ix(from),
            to: ix(to),
            connect,
        }
    }

    /// Input (1,0) cabled to amp (1,1); unwired: comp (2,1), drive (2,2), a shunt (1,3) and
    /// cab (1,4). (1,2) is empty.
    fn body() -> PresetBody {
        PresetBody {
            scene_names: vec![],
            grid: vec![
                wired(37, 1, 0, &[]),
                wired(58, 1, 1, &[1]),
                wired(46, 2, 1, &[]),
                wired(50, 2, 2, &[]),
                wired(1025, 1, 3, &[]),
                wired(62, 1, 4, &[]),
            ],
            blocks: vec![],
        }
    }

    #[test]
    fn cabled_plugs_on_both_sides() {
        let b = body();
        assert_eq!(cabled(&b, plug(1, 0, true)), vec![plug(1, 1, false)]);
        assert_eq!(cabled(&b, plug(1, 1, false)), vec![plug(1, 0, true)]);
        assert!(cabled(&b, plug(2, 1, false)).is_empty());
        assert!(cabled(&b, plug(1, 0, false)).is_empty());
    }

    #[test]
    fn route_only_runs_forward_from_an_output_to_an_input() {
        let b = body();
        // next column, either click order
        let one = Some(vec![link((1, 0), (2, 1), true)]);
        assert_eq!(route(&b, plug(1, 0, true), plug(2, 1, false)), one);
        assert_eq!(route(&b, plug(2, 1, false), plug(1, 0, true)), one);
        // same side, backwards, same column, empty cell: refused
        assert_eq!(route(&b, plug(1, 0, true), plug(1, 1, true)), None);
        assert_eq!(route(&b, plug(1, 1, false), plug(1, 0, false)), None);
        assert_eq!(route(&b, plug(1, 1, true), plug(1, 0, false)), None);
        assert_eq!(route(&b, plug(1, 1, true), plug(2, 1, false)), None);
        assert_eq!(route(&b, plug(1, 1, true), plug(0, 4, false)), None);
        // an existing cable: nothing to send
        assert_eq!(route(&b, plug(1, 0, true), plug(1, 1, false)), Some(vec![]));
    }

    #[test]
    fn far_routes_fill_the_output_row_with_shunts() {
        let b = body();
        // amp (1,1) to cab (1,4): a shunt in (1,2), the shunt in (1,3) reused
        assert_eq!(
            route(&b, plug(1, 1, true), plug(1, 4, false)),
            Some(vec![
                GridEdit::Insert {
                    cell: 2 * 6 + 1,
                    type_id: BLOCK_TYPE_SHUNT
                },
                link((1, 1), (1, 2), true),
                link((1, 2), (1, 3), true),
                link((1, 3), (1, 4), true),
            ])
        );
        // comp (2,1) to cab: the drive sits in row 2
        assert_eq!(route(&b, plug(2, 1, true), plug(1, 4, false)), None);
    }

    #[test]
    fn plug_clicks_cable_uncable_and_restart() {
        let mut st = AppState {
            body: Some(body()),
            ..AppState::default()
        };
        assert_eq!(click_plug(&mut st, plug(1, 0, true)), None);
        assert_eq!(st.route, Some(plug(1, 0, true)));
        // a cabled plug removes the cable and leaves route mode
        assert_eq!(
            click_plug(&mut st, plug(1, 1, false)),
            Some(vec![link((1, 0), (1, 1), false)])
        );
        assert_eq!(st.route, None);
        // n to n: the cabled output still links to another input
        click_plug(&mut st, plug(1, 0, true));
        assert_eq!(
            click_plug(&mut st, plug(2, 1, false)),
            Some(vec![link((1, 0), (2, 1), true)])
        );
        // not a target: route mode restarts from it; the same plug again leaves it
        click_plug(&mut st, plug(1, 0, true));
        assert_eq!(click_plug(&mut st, plug(1, 1, true)), None);
        assert_eq!(st.route, Some(plug(1, 1, true)));
        assert_eq!(click_plug(&mut st, plug(1, 1, true)), None);
        assert_eq!(st.route, None);
    }
}
