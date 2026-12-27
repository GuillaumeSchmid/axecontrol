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
//!
//! Dragging a block onto another block or a shunt, at any distance, swaps the two; the
//! cables stay with the cells. Into an empty cell a block only moves up or down its column,
//! with the unit's one-row moves, which carry its cables along; a swap into an empty cell was
//! never seen. Row and column handles move a whole row or column, the ones between shifting
//! by one: rows by one-row moves (blocks of a column cannot pass each other), columns by
//! swaps (every row must pair two occupied or two empty cells). Palette blocks dropped on
//! the grid fill a cell or replace what is there (`palette.rs`).

use super::state::AppState;
use super::test_id::TestId;
use super::theme::{ACCENT, AMBER};
use crate::catalog::{self, Catalog};
use crate::codec::axe3;
use crate::codec::body::{GridCell, PresetBody};
use crate::device::worker::{Command, GridEdit};
use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use std::sync::mpsc::Sender;

pub(super) const ROWS: usize = 6;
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

/// What is being dragged (egui drag-and-drop payload).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drag {
    /// The block in `(row, col)`.
    Block(u8, u8),
    /// A whole row, by its handle.
    Row(u8),
    /// A whole column, by its handle.
    Col(u8),
    /// A block from the palette: instance `eid` of block type `type_id`.
    New { eid: u16, type_id: u8 },
}

const HANDLE_W: f32 = 18.0;

/// `(row, col)`.
type Cell = (u8, u8);

/// The one-row moves that take each block of `targets` (`(row, col)` to `(row, col)`) to its
/// target, only ever into an empty cell. `None` when a target is in another column, off the
/// grid, or out of reach (blocks of a column keep their order). Moves stay inside a column,
/// where the unit keeps the cables.
pub fn plan_moves(body: &PresetBody, targets: &[(Cell, Cell)]) -> Option<Vec<GridEdit>> {
    if targets
        .iter()
        .any(|&((_, c0), (r1, c1))| c0 != c1 || usize::from(r1) >= ROWS)
    {
        return None;
    }
    let mut taken: Vec<Cell> = body.grid.iter().map(|g| (g.row, g.col)).collect();
    let mut at: Vec<Cell> = targets.iter().map(|t| t.0).collect();
    let mut edits = Vec::new();
    loop {
        let mut moved = false;
        for (i, &(_, (row, _))) in targets.iter().enumerate() {
            let (r, c) = at[i];
            if r == row {
                continue;
            }
            let down = row > r;
            let next = (if down { r + 1 } else { r - 1 }, c);
            if taken.contains(&next) {
                continue;
            }
            edits.push(GridEdit::Move {
                cell: cell_index(r, c),
                down,
            });
            taken.retain(|&t| t != (r, c));
            taken.push(next);
            at[i] = next;
            moved = true;
        }
        if !moved {
            break;
        }
    }
    targets
        .iter()
        .zip(&at)
        .all(|(t, &a)| t.1 == a)
        .then_some(edits)
}

/// The moves for dropping `drag` on cell `(row, col)`, or `None` if it cannot land there or
/// would not move.
pub fn drop_edits(body: &PresetBody, drag: Drag, row: u8, col: u8) -> Option<Vec<GridEdit>> {
    let targets: Vec<_> = match drag {
        Drag::New { eid, type_id } => return place(body, eid, type_id, row, col),
        Drag::Col(from) => return column_edits(body, from, col).filter(|e| !e.is_empty()),
        // Onto a block or shunt: the two swap. Into an empty cell: down or up the column.
        Drag::Block(r, c) => match (cell_at(body, r, c), cell_at(body, row, col)) {
            (Some(a), Some(b)) if a != b => {
                return Some(vec![GridEdit::Swap {
                    eid: a.effect_id,
                    from: cell_index(r, c),
                    to: cell_index(row, col),
                }]);
            }
            (Some(a), None) if c != col => return slide(body, a, row, col),
            _ => vec![((r, c), (row, col))],
        },
        Drag::Row(from) => {
            let (lo, hi) = (from.min(row), from.max(row));
            body.grid
                .iter()
                .filter(|g| (lo..=hi).contains(&g.row))
                .map(|g| {
                    let to = if g.row == from {
                        row
                    } else if from < row {
                        g.row - 1
                    } else {
                        g.row + 1
                    };
                    ((g.row, g.col), (to, g.col))
                })
                .collect()
        }
    };
    plan_moves(body, &targets).filter(|e| !e.is_empty())
}

/// Block `a` dropped into the empty cell `(row, col)` of another column. Built from edits
/// seen on the unit (a 0x7A into an empty cell or a sideways 0x36 never were): a shunt is
/// placed in the target and swapped with the block, so the shunt left behind keeps the
/// block's cables. Strict left to right order: a block fed from the left cannot move left,
/// one feeding the right cannot move right, so one cabled on both sides stays in its
/// column. Moving right, the shunt left behind is routed to the block; moving left, the
/// block to the shunt (`route`, through empty cells or shunts only, else `None`). An
/// uncabled block leaves nothing behind.
fn slide(body: &PresetBody, a: &GridCell, row: u8, col: u8) -> Option<Vec<GridEdit>> {
    let (r, c) = (a.row, a.col);
    let fed = !a.from_rows.is_empty();
    let feeds = !cabled(
        body,
        Plug {
            row: r,
            col: c,
            out: true,
        },
    )
    .is_empty();
    if (fed && col < c) || (feeds && col > c) {
        return None;
    }
    let (old, new) = (cell_index(r, c), cell_index(row, col));
    let mut edits = vec![
        GridEdit::Insert {
            cell: new,
            type_id: axe3::BLOCK_TYPE_SHUNT,
            eid: None,
        },
        GridEdit::Swap {
            eid: a.effect_id,
            from: old,
            to: new,
        },
    ];
    if !fed && !feeds {
        edits.push(GridEdit::Remove { cell: old });
        return Some(edits);
    }
    // The grid after the swap: the block uncabled at its target, a shunt in its place.
    let mut after = body.clone();
    for g in &mut after.grid {
        if (g.row, g.col) == (r, c) {
            g.is_shunt = true;
        }
    }
    after.grid.push(GridCell {
        row,
        col,
        from_rows: vec![],
        is_shunt: false,
        ..a.clone()
    });
    let plug = |row, col, out| Plug { row, col, out };
    let (from, to) = if fed {
        (plug(r, c, true), plug(row, col, false))
    } else {
        (plug(row, col, true), plug(r, c, false))
    };
    edits.extend(route(&after, from, to)?);
    Some(edits)
}

/// The edit that puts instance `eid` in cell `(row, col)`. The cell may be empty or hold a
/// shunt or another block, which the new one replaces with its cables (as Axe-Edit III does,
/// assets/blocks.mon.pcapng). `None` if the preset already uses `eid`.
fn place(body: &PresetBody, eid: u16, type_id: u8, row: u8, col: u8) -> Option<Vec<GridEdit>> {
    if body.grid.iter().any(|g| g.effect_id == eid) {
        return None;
    }
    Some(vec![GridEdit::Insert {
        cell: cell_index(row, col),
        type_id,
        eid: Some(eid),
    }])
}

/// Column `from` moved to `to`, the columns between shifting by one: a run of neighbour
/// column swaps, each a swap per row. The cables stay with the cells, so the chain keeps
/// its shape and the blocks change places along it. `None` if a row pairs a block or shunt
/// with an empty cell: a swap into an empty cell was never seen.
fn column_edits(body: &PresetBody, from: u8, to: u8) -> Option<Vec<GridEdit>> {
    let mut eids: Vec<Option<u16>> = (0..ROWS * COLS).map(|_| None).collect();
    for g in &body.grid {
        eids[usize::from(cell_index(g.row, g.col))] = Some(g.effect_id);
    }
    let path: Vec<(u8, u8)> = if from < to {
        (from..to).map(|c| (c, c + 1)).collect()
    } else {
        (to..from).rev().map(|c| (c + 1, c)).collect()
    };
    let mut edits = Vec::new();
    for (a, b) in path {
        for row in 0..ROWS as u8 {
            let (ca, cb) = (cell_index(row, a), cell_index(row, b));
            match (eids[usize::from(ca)], eids[usize::from(cb)]) {
                (None, None) => {}
                (Some(eid), Some(_)) => {
                    edits.push(GridEdit::Swap {
                        eid,
                        from: ca,
                        to: cb,
                    });
                    eids.swap(usize::from(ca), usize::from(cb));
                }
                _ => return None,
            }
        }
    }
    Some(edits)
}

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
                eid: None,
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
    /// `drag` dropped on cell `(row, col)`.
    Drop(Drag, u8, u8),
    /// Right click on cell `(row, col)`: open the block palette.
    Palette(u8, u8),
}

/// Stripe colour by the kind of effect, so the chain reads at a glance.
pub fn tint(family: &str) -> Color32 {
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
    let cw = ((avail - HANDLE_W - GAP_X * (COLS as f32 - 1.0)) / COLS as f32).clamp(64.0, 110.0);
    let ch = (cw * 0.62).clamp(30.0, 64.0);
    let size = Vec2::new(
        HANDLE_W + cw * COLS as f32 + GAP_X * (COLS as f32 - 1.0),
        HANDLE_W + ch * ROWS as f32 + GAP_Y * (ROWS as f32 - 1.0),
    );
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    // row handles on the left, column handles on top
    let area = Rect::from_min_max(area.min + Vec2::splat(HANDLE_W), area.max);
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
    let mut hover = None;
    // Handles: drag sources, and drop targets for their own kind (rows on rows).
    let rows = (0..ROWS as u8).map(|row| {
        let r = rect_of(usize::from(row), 0);
        let at = Rect::from_min_size(
            Pos2::new(r.left() - HANDLE_W, r.top()),
            Vec2::new(HANDLE_W - 4.0, r.height()),
        );
        (
            Drag::Row(row),
            at,
            format!("grid.row.{row}"),
            "Drag to move the row",
        )
    });
    let cols = (0..COLS as u8).map(|col| {
        let r = rect_of(0, usize::from(col));
        let at = Rect::from_min_size(
            Pos2::new(r.left(), r.top() - HANDLE_W),
            Vec2::new(r.width(), HANDLE_W - 4.0),
        );
        (
            Drag::Col(col),
            at,
            format!("grid.col.{col}"),
            "Drag to move the column",
        )
    });
    for (drag, handle, id, tip) in rows.chain(cols) {
        let sense = if st.can_write() {
            Sense::drag()
        } else {
            Sense::hover()
        };
        let resp = ui
            .interact(handle, ui.scope_id().with(&id), sense)
            .on_hover_text(tip)
            .test_id(id);
        resp.dnd_set_drag_payload(drag);
        let (row, col) = match drag {
            Drag::Row(r) => (r, 0),
            Drag::Col(c) => (0, c),
            _ => unreachable!("handles carry rows and columns"),
        };
        let held = resp.dnd_hover_payload::<Drag>().as_deref().copied();
        if let Some(d @ (Drag::Row(_) | Drag::Col(_))) = held
            && std::mem::discriminant(&d) == std::mem::discriminant(&drag)
        {
            hover = Some((d, row, col));
            if resp.dnd_release_payload::<Drag>().is_some() {
                clicked = Some(Pick::Drop(d, row, col));
            }
        }
        let dots = if resp.hovered() || resp.dragged() {
            ACCENT
        } else {
            EDGE
        };
        let c = handle.center();
        for a in [-5.0, 0.0, 5.0] {
            for b in [-2.5, 2.5] {
                let (x, y) = if matches!(drag, Drag::Row(_)) {
                    (b, a)
                } else {
                    (a, b)
                };
                painter.circle_filled(Pos2::new(c.x + x, c.y + y), 1.5, dots);
            }
        }
    }
    for (row, col) in (0..ROWS as u8).flat_map(|r| (0..COLS as u8).map(move |c| (r, c))) {
        let r = rect_of(usize::from(row), usize::from(col));
        let cell = cell_at(body, row, col);
        // Occupied cells keep `grid.cell.*`, which the UI tests count as blocks.
        let id = match cell {
            Some(_) => format!("grid.cell.{row}.{col}"),
            None => format!("grid.empty.{row}.{col}"),
        };
        let sense = if cell.is_some() && st.can_write() {
            Sense::click_and_drag()
        } else {
            Sense::click()
        };
        let resp = ui
            .interact(r, ui.scope_id().with((row, col)), sense)
            .test_id(id);
        if cell.is_some() {
            resp.dnd_set_drag_payload(Drag::Block(row, col));
        }
        if let Some(d) = resp.dnd_hover_payload::<Drag>() {
            hover = Some((*d, row, col));
        }
        if let Some(d) = resp.dnd_release_payload::<Drag>() {
            clicked = Some(Pick::Drop(*d, row, col));
        }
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
            _ if resp.secondary_clicked() => clicked = Some(Pick::Palette(row, col)),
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
    // Where a drag would land: accent if it can, red if not.
    if let Some((d, row, col)) = hover {
        let ok = drop_edits(body, d, row, col).is_some();
        let target = match d {
            Drag::Block(..) | Drag::New { .. } => rect_of(usize::from(row), usize::from(col)),
            // the handle included
            Drag::Row(_) => rect_of(usize::from(row), 0)
                .union(rect_of(usize::from(row), COLS - 1))
                .with_min_x(area.min.x - HANDLE_W),
            Drag::Col(_) => rect_of(0, usize::from(col))
                .union(rect_of(ROWS - 1, usize::from(col)))
                .with_min_y(area.min.y - HANDLE_W),
        };
        let edge = if ok { ACCENT } else { UNPLUG };
        painter.rect_stroke(
            target.expand(3.0),
            8.0,
            Stroke::new(2.0, edge),
            egui::StrokeKind::Outside,
        );
    }
    // The dragged thing follows the pointer.
    if let (Some(d), Some(pos)) = (
        egui::DragAndDrop::payload::<Drag>(ui.ctx()),
        ui.ctx().pointer_latest_pos(),
    ) {
        let label = match *d {
            Drag::Block(r, c) => cell_at(body, r, c).map_or(String::new(), |g| g.name.clone()),
            Drag::Row(r) => format!("Row {}", r + 1),
            Drag::Col(c) => format!("Column {}", c + 1),
            Drag::New { eid, .. } => catalog::current()
                .family_for_effect(eid)
                .map_or(String::new(), |(f, i)| format!("{} {i}", f.name)),
        };
        let fg = ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            ui.scope_id().with("grid_drag"),
        ));
        let name = fg.layout_no_wrap(label, FontId::proportional(12.0), Color32::from_gray(225));
        let at = Rect::from_min_size(pos + Vec2::new(12.0, 8.0), name.size())
            .expand2(Vec2::new(6.0, 3.0));
        fg.rect(
            at,
            4.0,
            CELL_BG.gamma_multiply(0.9),
            Stroke::new(1.0, ACCENT),
            egui::StrokeKind::Inside,
        );
        fg.galley(at.min + Vec2::new(6.0, 3.0), name, Color32::from_gray(225));
    }
    clicked
}

pub(super) fn cell_at(body: &PresetBody, row: u8, col: u8) -> Option<&GridCell> {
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
                    edit = Some(GridEdit::Insert {
                        cell,
                        type_id,
                        eid: None,
                    });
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
    use super::{Drag, Plug, cabled, click_plug, drop_edits, neighbour, route};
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
                    type_id: BLOCK_TYPE_SHUNT,
                    eid: None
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

    #[test]
    fn blocks_slide_sideways_in_left_to_right_order() {
        let ix = |r: u8, c: u8| c * 6 + r;
        let shunt = |r, c| GridEdit::Insert {
            cell: ix(r, c),
            type_id: BLOCK_TYPE_SHUNT,
            eid: None,
        };
        let swap = |eid, from: (u8, u8), to: (u8, u8)| GridEdit::Swap {
            eid,
            from: ix(from.0, from.1),
            to: ix(to.0, to.1),
        };
        let b = body();
        // Amp (1,1), fed by the input: right is fine, the shunt left behind feeds it.
        assert_eq!(
            drop_edits(&b, Drag::Block(1, 1), 1, 2),
            Some(vec![
                shunt(1, 2),
                swap(58, (1, 1), (1, 2)),
                link((1, 1), (1, 2), true)
            ])
        );
        // Two columns on, another row: bridged with a shunt along the amp's row.
        assert_eq!(
            drop_edits(&b, Drag::Block(1, 1), 0, 3),
            Some(vec![
                shunt(0, 3),
                swap(58, (1, 1), (0, 3)),
                shunt(1, 2),
                link((1, 1), (1, 2), true),
                link((1, 2), (0, 3), true)
            ])
        );
        // Past the cab: (1,4) blocks the bridge along row 1.
        assert_eq!(drop_edits(&b, Drag::Block(1, 1), 1, 5), None);
        // Left would put it before its input.
        assert_eq!(drop_edits(&b, Drag::Block(1, 1), 0, 0), None);
        // The unwired drive goes anywhere empty and leaves nothing behind.
        assert_eq!(
            drop_edits(&b, Drag::Block(2, 2), 4, 0),
            Some(vec![
                shunt(4, 0),
                swap(50, (2, 2), (4, 0)),
                GridEdit::Remove { cell: ix(2, 2) }
            ])
        );
        // A block feeding the right moves left only.
        let mut fed = body();
        fed.grid[3].from_rows = vec![2]; // the comp (2,1) now feeds the drive (2,2)
        assert_eq!(drop_edits(&fed, Drag::Block(2, 1), 3, 2), None);
        assert_eq!(
            drop_edits(&fed, Drag::Block(2, 1), 3, 0),
            Some(vec![
                shunt(3, 0),
                swap(46, (2, 1), (3, 0)),
                link((3, 0), (2, 1), true)
            ])
        );
    }

    fn mv(row: u8, col: u8, down: bool) -> GridEdit {
        GridEdit::Move {
            cell: col * 6 + row,
            down,
        }
    }

    #[test]
    fn blocks_drag_up_and_down_their_column_through_empty_cells() {
        let b = body();
        let drop = |from, row, col| drop_edits(&b, Drag::Block(1, from), row, col);
        assert_eq!(drop(1, 0, 1), Some(vec![mv(1, 1, false)])); // amp up
        assert_eq!(drop(1, 3, 1), None); // past the comp below it
        assert_eq!(drop(1, 1, 1), None); // onto itself
        assert_eq!(
            drop_edits(&b, Drag::Block(2, 1), 5, 1),
            Some(vec![mv(2, 1, true), mv(3, 1, true), mv(4, 1, true)])
        );
    }

    #[test]
    fn rows_drag_to_another_row_when_no_block_passes_another() {
        let b = body();
        // row 2 (comp, drive) to row 4: rows 3 and 4 are empty
        assert_eq!(
            drop_edits(&b, Drag::Row(2), 4, 7),
            Some(vec![
                mv(2, 1, true),
                mv(2, 2, true),
                mv(3, 1, true),
                mv(3, 2, true)
            ])
        );
        // row 1 to row 0: row 0 shifts down, and it is empty
        assert_eq!(drop_edits(&b, Drag::Row(1), 0, 0).map(|e| e.len()), Some(4));
        // row 1 to row 2: the amp and the comp would have to cross
        assert_eq!(drop_edits(&b, Drag::Row(1), 2, 0), None);
        assert_eq!(drop_edits(&b, Drag::Row(3), 3, 0), None);
    }

    #[test]
    fn palette_blocks_fill_cells_and_replace_shunts_and_blocks() {
        let b = body();
        let delay = |row, col| {
            drop_edits(
                &b,
                Drag::New {
                    eid: 70,
                    type_id: 13,
                },
                row,
                col,
            )
        };
        let insert = |row: u8, col: u8| GridEdit::Insert {
            cell: col * 6 + row,
            type_id: 13,
            eid: Some(70),
        };
        assert_eq!(delay(1, 2), Some(vec![insert(1, 2)])); // empty
        // a shunt or a block: replaced, its cables kept by the unit
        assert_eq!(delay(1, 3), Some(vec![insert(1, 3)]));
        assert_eq!(delay(1, 1), Some(vec![insert(1, 1)]));
        // an instance the preset uses
        assert_eq!(
            drop_edits(
                &b,
                Drag::New {
                    eid: 58,
                    type_id: 10
                },
                0,
                5
            ),
            None
        );
    }

    fn swap(eid: u16, from: (u8, u8), to: (u8, u8)) -> GridEdit {
        let ix = |(r, c): (u8, u8)| c * 6 + r;
        GridEdit::Swap {
            eid,
            from: ix(from),
            to: ix(to),
        }
    }

    #[test]
    fn blocks_dropped_on_blocks_or_shunts_swap_at_any_distance() {
        let b = body();
        let drop = |row, col| drop_edits(&b, Drag::Block(1, 1), row, col);
        assert_eq!(drop(2, 1), Some(vec![swap(58, (1, 1), (2, 1))])); // the comp below
        assert_eq!(drop(1, 4), Some(vec![swap(58, (1, 1), (1, 4))])); // the cab, 3 columns on
        assert_eq!(drop(1, 3), Some(vec![swap(58, (1, 1), (1, 3))])); // a shunt
    }

    #[test]
    fn columns_move_by_swaps_when_every_row_pairs_like_with_like() {
        let b = body();
        let col = |from, to| drop_edits(&b, Drag::Col(from), 0, to);
        // shunt (col 3) and cab (col 4) share row 1; the other rows are empty in both
        assert_eq!(col(3, 4), Some(vec![swap(1025, (1, 3), (1, 4))]));
        assert_eq!(col(4, 3), Some(vec![swap(62, (1, 4), (1, 3))]));
        // the amp would swap with an empty cell
        assert_eq!(col(1, 2), None);
        assert_eq!(col(3, 3), None);
    }

    #[test]
    fn a_column_moved_far_shifts_the_ones_between() {
        // a full row 0: A B C D in columns 0..3
        let b = PresetBody {
            scene_names: vec![],
            grid: (0..4)
                .map(|c| wired(100 + u16::from(c), 0, c, &[]))
                .collect(),
            blocks: vec![],
        };
        let edits = drop_edits(&b, Drag::Col(0), 0, 3).unwrap();
        assert_eq!(
            edits,
            vec![
                swap(100, (0, 0), (0, 1)),
                swap(100, (0, 1), (0, 2)),
                swap(100, (0, 2), (0, 3))
            ]
        ); // B C D A
        let back = drop_edits(&b, Drag::Col(3), 0, 0).unwrap();
        assert_eq!(back[0], swap(103, (0, 3), (0, 2))); // D A B C
        assert_eq!(back.len(), 3);
    }
}
