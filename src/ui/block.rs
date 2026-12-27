//! Block panel for the selected effect: bypass, channel, type, then its parameters on the
//! editor's pages (`crate::layout`), one tab per page.

use super::state::AppState;
use super::test_id::TestId;
use super::theme::{ACCENT, AMBER, CORAL};
use super::widgets::{KNOB_H, knob};
use crate::calibration::Calibration;
use crate::catalog::{Catalog, RangeRow};
use crate::codec::block_params::{
    DecodedBlock, DecodedParam, display_to_raw, enum_choices, raw_to_display, type_param_for,
};
use crate::device::worker::Command;
use crate::layout::{self, Control, Page};
use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::mpsc::Sender;

pub const UNVERIFIED: &str = "unverified on Axe-Fx III: calibrate in Capture";
const CHANNELS: [char; 4] = ['A', 'B', 'C', 'D'];
/// One parameter: its control, then its label (Axe-Edit's order).
const CELL: egui::Vec2 = egui::vec2(92.0, KNOB_H + 2.0 + LABEL_H);
/// Room for a two-line label.
const LABEL_H: f32 = 28.0;
/// Left column: the block's name, channels, bypass and type, then its page buttons.
const IDENTITY_W: f32 = 196.0;
/// Card inner margin.
const PAD: i8 = 8;
/// Space between cells and between cards.
const GAP: f32 = 8.0;
/// Narrower than this, the mixer strip goes under the page instead of beside it.
const SIDE_MIN: f32 = 520.0;
/// Cells per line of the mixer strip when it stands beside the page.
const MIXER_COLS: usize = 2;
/// Tab for the parameters the editor puts on no page (it has pages of its own named "More").
const OTHER: &str = "Other";
const LABEL: egui::Color32 = egui::Color32::from_rgb(0xae, 0xb6, 0xc2);
const DIM: egui::Color32 = egui::Color32::from_rgb(0x7a, 0x84, 0x91);

/// One user edit, applied to state after rendering (the block list is borrowed meanwhile).
enum Edit {
    Param {
        pid: u16,
        raw: u16,
        value: Option<f64>,
    },
    Type(u16),
}

/// A parameter to draw and the label to draw it under.
struct Cell<'a> {
    p: &'a DecodedParam,
    label: String,
}

/// A titled run of cells, drawn as one framed card.
struct Card<'a> {
    title: Option<&'a str>,
    cells: Vec<Cell<'a>>,
}

/// What drawing a cell needs besides the cell.
struct Cx<'a> {
    db: &'a DecodedBlock,
    cat: &'a Catalog,
    cal: &'a Calibration,
    st: &'a AppState,
    edits: &'a mut Vec<Edit>,
}

pub fn show(
    ui: &mut egui::Ui,
    st: &mut AppState,
    cat: &Catalog,
    cal: &Calibration,
    tx: &Sender<Command>,
) {
    let Some(eid) = st.selected else { return };
    let scene = usize::from(st.scene);
    let blk = st
        .body
        .as_ref()
        .and_then(|b| b.blocks.iter().find(|b| b.effect_id == eid));
    let ch_now = blk.and_then(|b| b.scene_channels.get(scene).copied());
    let mut bypassed = blk.is_some_and(|b| b.scene_bypass.get(scene).copied().unwrap_or(false));
    // Amps decode one block per channel; show the active one. Other blocks decode once.
    let ch_idx = ch_now
        .and_then(|c| CHANNELS.iter().position(|&x| x == c))
        .map(|i| i as u8);
    let Some(db) = st
        .blocks
        .iter()
        .find(|b| b.effect_id == eid && (b.channel.is_none() || b.channel == ch_idx.or(Some(0))))
        .cloned()
    else {
        // A sent preset switch clears every block until the re-read lands.
        // Bypass still works: the unit takes it for any block in the preset (NAM included).
        let toggle = st.toggled_bypass(eid);
        let mut set = None;
        ui.horizontal_top(|ui| {
            if let Some(next) = toggle {
                let mut on = !next;
                let text = egui::RichText::new("Bypass");
                let text = if on { text.color(CORAL) } else { text };
                if ui
                    .toggle_value(&mut on, text)
                    .test_id("block.bypass")
                    .changed()
                {
                    set = Some(on);
                }
            }
            ui.label(if st.blocks.is_empty() && st.body.is_some() {
                "Loading parameters..."
            } else {
                "No parameters decoded for this block"
            });
            super::meters::show(ui, st, eid);
        });
        if let Some(b) = set {
            let _ = tx.send(Command::SetBypass { eid, bypassed: b });
            st.set_bypass_local(eid, b);
        }
        return;
    };
    let connected = st.is_connected();
    let note = read_only_note(&db, ch_idx, st.stale.contains(&eid));

    let was_bypassed = bypassed;
    let (mut set_bypass, mut set_ch) = (None, None);
    let mut edits = Vec::new();
    let tpid = type_pid(&db, cat);
    let shows = |p: &DecodedParam| shows(cat, &db, tpid, p);
    let pages = layout::axe3().pages(&db.family, |pid| param(&db, pid).map(|p| p.raw));
    let rest = unplaced(&pages, &db, &shows);
    let mut names: Vec<&str> = pages.iter().map(|p| p.name.as_str()).collect();
    let other = !pages.is_empty() && !rest.is_empty();
    if other {
        names.push(OTHER);
    }

    // Axe-Edit's editor, left to right: the block and its pages, the page's parameters, the
    // mixer.
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        let mut tab = 0;
        ui.vertical(|ui| {
            ui.set_width(IDENTITY_W);
            // Nothing is sent while disconnected, so nothing may look edited either. Pages only
            // navigate, so they stay live.
            ui.add_enabled_ui(connected, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(IDENTITY_W);
                    ui.spacing_mut().item_spacing.y = 6.0;
                    let name = format!("{} {}", cat_name(cat, &db), db.instance);
                    ui.label(egui::RichText::new(name).heading().strong());
                    ui.horizontal(|ui| {
                        for (i, c) in CHANNELS.iter().enumerate() {
                            let mut on = ch_now == Some(*c);
                            let id = format!("block.channel.{c}");
                            if ui
                                .toggle_value(&mut on, c.to_string())
                                .test_id(id)
                                .clicked()
                            {
                                set_ch = Some(i as u8);
                            }
                        }
                        ui.add_space(6.0);
                        let text = egui::RichText::new("Bypass");
                        let text = if was_bypassed {
                            text.color(CORAL)
                        } else {
                            text
                        };
                        if ui
                            .toggle_value(&mut bypassed, text)
                            .test_id("block.bypass")
                            .changed()
                        {
                            set_bypass = Some(bypassed);
                        }
                    });
                    ui.add_enabled_ui(note.is_none(), |ui| {
                        type_combo(ui, &db, cat, cal, &mut edits)
                    });
                    if let Some(n) = &note {
                        ui.label(egui::RichText::new(n).color(AMBER))
                            .test_id("block.read_only");
                    }
                });
            });
            tab = if names.len() > 1 {
                page_list(ui, eid, &names, other)
            } else {
                0
            };
        });
        let mut cx = Cx {
            db: &db,
            cat,
            cal,
            st,
            edits: &mut edits,
        };
        ui.add_enabled_ui(connected && note.is_none(), |ui| {
            // One scroll position per page.
            let mut scroll = egui::ScrollArea::vertical().id_salt(("block.page", eid, tab));
            if crate::codec::axe3::OUTPUT_EIDS.contains(&eid) {
                // Room on the right for the output meters.
                scroll = scroll.max_width(ui.available_width() - super::meters::WIDTH - GAP);
            }
            scroll.show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::splat(GAP);
                match pages.get(tab) {
                    Some(page) => {
                        let (rows, mixer) = page_cards(page, &db, &shows);
                        page_body(ui, &rows, &mixer, &mut cx);
                    }
                    // The "Other" page, or a family the editor has no layout for.
                    None => {
                        let all = Card {
                            title: None,
                            cells: rest,
                        };
                        card(ui, &all, cols_for(ui.available_width()), false, &mut cx);
                    }
                }
            });
        });
        super::meters::show(ui, st, eid);
    });

    if let Some(b) = set_bypass {
        let _ = tx.send(Command::SetBypass { eid, bypassed: b });
        st.set_bypass_local(eid, b);
    }
    if let Some(c) = set_ch {
        let _ = tx.send(Command::SetChannel { eid, ch: c });
        st.set_channel_local(eid, c);
    }
    for e in edits {
        match e {
            Edit::Param { pid, raw, value } => {
                let _ = tx.send(Command::SetParam {
                    eid,
                    pid,
                    value: raw,
                });
                st.set_param_local(eid, db.channel, pid, raw, value);
            }
            Edit::Type(v) => {
                let _ = tx.send(Command::SetType { eid, value: v });
                st.type_sent(eid);
            }
        }
    }
}

fn param(db: &DecodedBlock, pid: u16) -> Option<&DecodedParam> {
    db.params.iter().find(|p| p.param_id == pid)
}

/// Whether `p` gets a cell: it has a range row, is an enum or has a display range, and is
/// not the type selector (that one is the header combo).
fn shows(cat: &Catalog, db: &DecodedBlock, type_pid: Option<u16>, p: &DecodedParam) -> bool {
    type_pid != Some(p.param_id)
        && range(cat, db, p.param_id).is_some_and(|r| {
            r.kind.as_deref() == Some("enum")
                || (p.value.is_some() && r.display_max != r.display_min)
        })
}

fn cell<'a>(db: &'a DecodedBlock, p: &'a DecodedParam, label: &str) -> Cell<'a> {
    let label = match label {
        "" => param_label(p, &db.family),
        l => l.to_string(),
    };
    Cell { p, label }
}

/// `page` as cards, row by row, and its mixer strip: the controls that apply to this block
/// and that `shows` accepts, each parameter once.
fn page_cards<'a>(
    page: &'a Page,
    db: &'a DecodedBlock,
    shows: &impl Fn(&DecodedParam) -> bool,
) -> (Vec<Vec<Card<'a>>>, Card<'a>) {
    let raw = |pid| param(db, pid).map(|p| p.raw);
    let mut seen = BTreeSet::new();
    let mut cells = |controls: &'a [Control]| -> Vec<Cell<'a>> {
        let mut out = Vec::new();
        for c in controls.iter().filter(|c| c.shown(&raw)) {
            if let Some(p) = param(db, c.pid).filter(|p| shows(p))
                && seen.insert(c.pid)
            {
                out.push(cell(db, p, &c.label));
            }
        }
        out
    };
    let mut rows = Vec::new();
    for row in &page.rows {
        let mut cards = Vec::new();
        for g in row {
            let cells = cells(&g.controls);
            if !cells.is_empty() {
                cards.push(Card {
                    title: g.title.as_deref(),
                    cells,
                });
            }
        }
        if !cards.is_empty() {
            rows.push(cards);
        }
    }
    let mixer = Card {
        title: Some("MIXER"),
        cells: cells(&page.mixer),
    };
    (rows, mixer)
}

/// The block's parameters that `shows` accepts and that no page of `pages` places.
fn unplaced<'a>(
    pages: &[&Page],
    db: &'a DecodedBlock,
    shows: &impl Fn(&DecodedParam) -> bool,
) -> Vec<Cell<'a>> {
    let placed: BTreeSet<u16> = pages
        .iter()
        .flat_map(|p| p.controls())
        .map(|c| c.pid)
        .collect();
    db.params
        .iter()
        .filter(|p| !placed.contains(&p.param_id) && shows(p))
        .map(|p| cell(db, p, ""))
        .collect()
}

/// Index of the tab to show: the one last chosen for this block, if it is still there.
fn pick(names: &[&str], wanted: Option<&str>) -> usize {
    wanted
        .and_then(|w| names.iter().position(|n| *n == w))
        .unwrap_or(0)
}

/// A small-caps heading, as over Axe-Edit's PAGES and MIXER sections.
fn caption(text: &str) -> egui::RichText {
    let t = egui::RichText::new(text).size(10.0).color(DIM);
    t.extra_letter_spacing(1.2)
}

/// The column of page buttons; returns the selected index. The choice is remembered per
/// block by name, so it survives a type change that reshuffles the pages. `other`: the last
/// entry is the catch-all, drawn dimmer.
fn page_list(ui: &mut egui::Ui, eid: u16, names: &[&str], other: bool) -> usize {
    let key = egui::Id::unique(("block.tab", eid));
    let wanted = ui.data(|d| d.get_temp::<String>(key));
    let mut sel = pick(names, wanted.as_deref());
    ui.vertical(|ui| {
        ui.add_space(4.0);
        ui.label(caption("PAGES"));
        let column = egui::ScrollArea::vertical().id_salt(("block.pages", eid));
        column.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                for (i, name) in names.iter().enumerate() {
                    let text = egui::RichText::new(*name).size(13.0);
                    let text = if other && i + 1 == names.len() {
                        text.color(DIM)
                    } else {
                        text
                    };
                    let r = ui
                        .selectable_value(&mut sel, i, text)
                        .test_id(format!("block.tab.{i}"));
                    if sel == i {
                        let x = r.rect.left() + 1.0;
                        ui.painter()
                            .vline(x, r.rect.y_range(), egui::Stroke::new(2.0, ACCENT));
                    }
                }
            });
        });
    });
    ui.data_mut(|d| d.insert_temp(key, names[sel].to_string()));
    sel
}

/// Cells per line in a card that may be `avail` wide.
fn cols_for(avail: f32) -> usize {
    (((avail - 2.0 * f32::from(PAD) + GAP) / (CELL.x + GAP)) as usize).max(1)
}

/// Outer width of a card with `n` cells per line.
fn card_width(n: usize) -> f32 {
    n as f32 * CELL.x + n.saturating_sub(1) as f32 * GAP + 2.0 * f32::from(PAD) + 2.0
}

/// Greedy lines: each item joins the current line while the line stays within `avail`.
fn pack(widths: &[f32], avail: f32, gap: f32) -> Vec<Range<usize>> {
    let (mut out, mut start, mut used) = (Vec::new(), 0, 0.0);
    for (i, w) in widths.iter().enumerate() {
        if i > start && used + gap + w > avail {
            out.push(start..i);
            (start, used) = (i, 0.0);
        }
        used += if i > start { gap + w } else { *w };
    }
    if start < widths.len() {
        out.push(start..widths.len());
    }
    out
}

/// A page: its rows of cards, with the mixer strip beside them when there is room.
fn page_body(ui: &mut egui::Ui, rows: &[Vec<Card>], mixer: &Card, cx: &mut Cx) {
    let avail = ui.available_width();
    let side = !mixer.cells.is_empty() && avail >= SIDE_MIN;
    let mixer_cols = if side {
        mixer.cells.len().min(MIXER_COLS)
    } else {
        cols_for(avail)
    };
    let left = if side {
        avail - card_width(mixer_cols) - GAP
    } else {
        avail
    };
    let cols = cols_for(left);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(left);
            for row in rows {
                let widths: Vec<f32> = row
                    .iter()
                    .map(|c| card_width(c.cells.len().min(cols)))
                    .collect();
                for line in pack(&widths, left, GAP) {
                    let line = &row[line];
                    // One title line for the whole line, so its cards align.
                    let titled = line.iter().any(|c| c.title.is_some());
                    ui.horizontal_top(|ui| {
                        for c in line {
                            card(ui, c, cols, titled, cx);
                        }
                    });
                }
            }
            if !side && !mixer.cells.is_empty() {
                card(ui, mixer, mixer_cols, true, cx);
            }
        });
        if side {
            card(ui, mixer, mixer_cols, true, cx);
        }
    });
}

/// One framed card: its title (a blank line when only a neighbour has one), then its cells
/// in lines of `cols`.
fn card(ui: &mut egui::Ui, card: &Card, cols: usize, titled: bool, cx: &mut Cx) {
    egui::Frame::new()
        .fill(ui.visuals().window_fill)
        .stroke(egui::Stroke::new(1.0, ui.visuals().widgets.hovered.bg_fill))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::same(PAD))
        .show(ui, |ui| {
            ui.vertical(|ui| {
                if titled {
                    ui.label(caption(card.title.unwrap_or(" ")));
                }
                for line in card.cells.chunks(cols) {
                    ui.horizontal_top(|ui| {
                        for c in line {
                            param_cell(ui, c, cx);
                        }
                    });
                }
            });
        });
}

/// Why the selected block's params are read-only, if they are. Non-amp blocks decode
/// channel A only, so another active channel's values are unknown; after a type change
/// the values belong to the old type until the re-read.
fn read_only_note(db: &DecodedBlock, active: Option<u8>, stale: bool) -> Option<String> {
    if stale {
        return Some("loading...".into());
    }
    match active {
        Some(ch) if db.channel.is_none() && ch != 0 => Some(format!(
            "channel {} values not decoded",
            CHANNELS[usize::from(ch)]
        )),
        _ => None,
    }
}

/// Params share the empty label, so key the box on the stable test id, not its label.
fn combo(ui: &mut egui::Ui, id: &str, width: f32, sel: &mut usize, names: &[&str]) {
    egui::ComboBox::from_id_salt(id)
        .width(width)
        .truncate()
        .selected_text(names.get(*sel).copied().unwrap_or(""))
        .show_index(ui, sel, names.len(), |i| names[i])
        .test_id(id);
}

/// Catalog label, or for a bare param name strip the family prefix and title-case it
/// (`DISTORT_XFLEAKAGE` becomes "Xfleakage").
fn pretty_label(label: &str, name: &str, family: &str) -> String {
    if !label.is_empty() && label != name {
        return label.to_string();
    }
    let base = name.strip_prefix(&format!("{family}_")).unwrap_or(name);
    base.split('_')
        .map(|w| {
            let mut c = w.chars();
            c.next().map_or(String::new(), |f| {
                f.to_uppercase()
                    .chain(c.flat_map(char::to_lowercase))
                    .collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn param_label(p: &DecodedParam, family: &str) -> String {
    pretty_label(&p.label, &p.name, family)
}

fn cat_name(cat: &Catalog, db: &DecodedBlock) -> String {
    cat.family_for_effect(db.effect_id)
        .map_or_else(|| db.family.clone(), |(f, _)| f.name.clone())
}

fn type_pid(db: &DecodedBlock, cat: &Catalog) -> Option<u16> {
    type_param_for(&cat.block_param_model.tables, &db.family)
}

fn range<'a>(cat: &'a Catalog, db: &DecodedBlock, pid: u16) -> Option<&'a RangeRow> {
    cat.block_param_model
        .tables
        .ranges
        .get(&db.family)?
        .get(&pid)
}

fn choices(cat: &Catalog, db: &DecodedBlock, p: &DecodedParam, r: &RangeRow) -> Vec<(u16, String)> {
    let is_type = type_pid(db, cat) == Some(p.param_id);
    enum_choices(
        &cat.block_param_model.tables,
        &db.family,
        &db.slug,
        p.param_id,
        is_type,
        r.enum_count.unwrap_or(0),
    )
}

/// The type selector with its previous / next steppers (Axe-Edit's arrows beside EFFECT TYPE).
fn type_combo(
    ui: &mut egui::Ui,
    db: &DecodedBlock,
    cat: &Catalog,
    cal: &Calibration,
    edits: &mut Vec<Edit>,
) {
    let Some(p) = type_pid(db, cat).and_then(|pid| db.params.iter().find(|p| p.param_id == pid))
    else {
        return;
    };
    let Some(r) = range(cat, db, p.param_id) else {
        return;
    };
    let ch = choices(cat, db, p, r);
    let mut sel = ch.iter().position(|c| c.0 == p.raw).unwrap_or(0);
    let before = sel;
    let en = cat.is_writable(db.effect_id, p.param_id, cal);
    let resp = ui
        .add_enabled_ui(en, |ui| {
            let names: Vec<_> = ch.iter().map(|c| c.1.as_str()).collect();
            ui.label(caption("EFFECT TYPE"));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if ui.button("<").test_id("block.type.prev").clicked() {
                    sel = step(sel, names.len(), false);
                }
                combo(ui, "block.type", IDENTITY_W - 62.0, &mut sel, &names);
                if ui.button(">").test_id("block.type.next").clicked() {
                    sel = step(sel, names.len(), true);
                }
            });
        })
        .response;
    if !en {
        resp.on_hover_text(UNVERIFIED);
    }
    if en && sel != before && ch.get(sel).is_some() {
        edits.push(Edit::Type(ch[sel].0));
    }
}

/// The neighbour of entry `sel` in a list of `len`; the ends do not wrap.
fn step(sel: usize, len: usize, forward: bool) -> usize {
    if forward {
        (sel + 1).min(len.saturating_sub(1))
    } else {
        sel.saturating_sub(1)
    }
}

fn param_cell(ui: &mut egui::Ui, cell: &Cell, cx: &mut Cx) {
    let (db, p) = (cx.db, cell.p);
    let Some(r) = range(cx.cat, db, p.param_id) else {
        return;
    };
    let en = cx.cat.is_writable(db.effect_id, p.param_id, cx.cal);
    let id = format!("block.param.{}.{}", db.effect_id, p.param_id);
    let column = egui::Layout::top_down(egui::Align::Center);
    let resp = ui
        .add_enabled_ui(en, |ui| {
            ui.allocate_ui_with_layout(CELL, column, |ui| {
                ui.set_min_size(CELL);
                ui.spacing_mut().item_spacing.y = 2.0;
                if r.kind.as_deref() == Some("enum") {
                    // A dropdown or switch sits where the knob's dial would.
                    ui.allocate_ui_with_layout(egui::vec2(CELL.x, KNOB_H), column, |ui| {
                        ui.set_min_height(KNOB_H);
                        ui.add_space((KNOB_H - ui.spacing().interact_size.y) / 2.0);
                        enum_cell(ui, &id, db, p, cx.cat, r, cx.edits);
                    });
                } else {
                    let reset = cx.st.reset_target(db.effect_id, db.channel, p.param_id);
                    float_cell(ui, &id, p, r, en, reset, cx.edits);
                }
                let color = if en {
                    LABEL
                } else {
                    AMBER.linear_multiply(0.6)
                };
                let text = egui::RichText::new(&cell.label).size(11.0).color(color);
                ui.add(egui::Label::new(text).wrap().halign(egui::Align::Center));
            });
        })
        .response;
    if !en {
        resp.on_hover_text(UNVERIFIED);
    }
}

fn float_cell(
    ui: &mut egui::Ui,
    id: &str,
    p: &DecodedParam,
    r: &RangeRow,
    en: bool,
    reset: Option<u16>,
    edits: &mut Vec<Edit>,
) {
    let Some(mut v) = p.value else { return };
    let unit = r.unit.as_deref().filter(|u| *u != "numeric").unwrap_or("");
    if r.display_max == r.display_min {
        return; // raw-only param: nothing to scale
    }
    let resp = knob(ui, id, &mut v, r, unit, en);
    if resp.changed() {
        edits.push(Edit::Param {
            pid: p.param_id,
            raw: display_to_raw(r, v),
            value: Some(v),
        });
    } else if en
        && resp.double_clicked()
        && let Some(raw) = reset
    {
        edits.push(Edit::Param {
            pid: p.param_id,
            raw,
            value: Some(raw_to_display(r, raw)),
        });
    }
}

fn enum_cell(
    ui: &mut egui::Ui,
    id: &str,
    db: &DecodedBlock,
    p: &DecodedParam,
    cat: &Catalog,
    r: &RangeRow,
    edits: &mut Vec<Edit>,
) {
    let ch = choices(cat, db, p, r);
    let mut sel = ch.iter().position(|c| c.0 == p.raw).unwrap_or(0);
    let before = sel;
    if ch.len() == 2 {
        // A switch: shows its current state, lit while on the second one.
        let on = egui::Button::new(ch[sel].1.as_str()).selected(sel == 1);
        if ui.add(on).test_id(id).clicked() {
            sel = 1 - sel;
        }
    } else {
        let names: Vec<_> = ch.iter().map(|c| c.1.as_str()).collect();
        combo(ui, id, CELL.x - 8.0, &mut sel, &names);
    }
    if sel != before
        && let Some(c) = ch.get(sel)
    {
        edits.push(Edit::Param {
            pid: p.param_id,
            raw: c.0,
            value: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{CHANNELS, pack, page_cards, pick, pretty_label, read_only_note, step, unplaced};
    use crate::catalog;
    use crate::codec::block_params::{DecodedBlock, DecodedParam};
    use crate::layout;
    use std::collections::BTreeSet;

    /// A reverb block holding every catalog param at raw 0, except those in `raw`.
    fn reverb(raw: &[(&str, u16)]) -> DecodedBlock {
        let t = &catalog::axe3_base().block_param_model.tables;
        let params = t.params_by_family["REVERB"].iter().map(|p| DecodedParam {
            param_id: p.param_id,
            name: p.name.clone(),
            label: p.name.clone(),
            kind: None,
            raw: raw.iter().find(|r| r.0 == p.name).map_or(0, |r| r.1),
            value: Some(0.0),
            unit: None,
            enum_label: None,
        });
        DecodedBlock {
            effect_id: 66,
            family: "REVERB".into(),
            slug: "reverb".into(),
            instance: 1,
            channel: None,
            type_name: None,
            params: params.collect(),
        }
    }

    fn pages(db: &DecodedBlock) -> Vec<&'static layout::Page> {
        layout::axe3().pages(&db.family, |pid| super::param(db, pid).map(|p| p.raw))
    }

    #[test]
    fn a_page_shows_its_controls_once_under_the_editors_labels() {
        let db = reverb(&[]); // base type 0: a spring reverb
        let (rows, mixer) = page_cards(pages(&db)[0], &db, &|_| true);
        let cells = || rows.iter().flatten().chain([&mixer]).flat_map(|c| &c.cells);
        let labels: Vec<&str> = cells().map(|c| c.label.as_str()).collect();
        assert!(labels.starts_with(&["Time", "Size", "Stack/Hold", "Pre-Delay"]));
        assert!(!labels.contains(&"Scattering")); // only for the parallel tank type
        assert_eq!(rows[1][0].title, Some("SPRINGS"));
        assert_eq!(mixer.title, Some("MIXER"));
        assert!(mixer.cells.iter().any(|c| c.label == "Mix"));
        assert!(mixer.cells.iter().all(|c| c.p.name != "REVERB_BYPASS")); // the header's job
        let ids: BTreeSet<u16> = cells().map(|c| c.p.param_id).collect();
        assert_eq!(ids.len(), cells().count());

        let parallel = reverb(&[("REVERB_SPRINGTYPE", 1)]);
        let (rows, _) = page_cards(pages(&parallel)[0], &parallel, &|_| true);
        assert!(rows[1][0].cells.iter().any(|c| c.label == "Scattering"));
    }

    #[test]
    fn a_page_drops_what_the_panel_cannot_show() {
        let db = reverb(&[]);
        let (rows, mixer) = page_cards(pages(&db)[0], &db, &|p| p.name == "REVERB_TIME");
        assert_eq!(
            (rows.len(), rows[0].len(), rows[0][0].cells.len()),
            (1, 1, 1)
        );
        assert!(mixer.cells.is_empty());
    }

    #[test]
    fn the_other_tab_holds_what_no_page_places() {
        let db = reverb(&[]);
        let pages = pages(&db);
        let rest = unplaced(&pages, &db, &|_| true);
        let placed: BTreeSet<u16> = pages
            .iter()
            .flat_map(|p| p.controls())
            .map(|c| c.pid)
            .collect();
        assert!(!rest.is_empty() && rest.iter().all(|c| !placed.contains(&c.p.param_id)));
        assert_eq!(rest.len() + placed.len(), db.params.len());
        assert!(rest.iter().any(|c| c.p.name == "REVERB_BYPASS"));
        assert!(unplaced(&pages, &db, &|_| false).is_empty());
    }

    #[test]
    fn type_steppers_stop_at_the_ends() {
        assert_eq!(
            (step(0, 3, true), step(1, 3, true), step(2, 3, true)),
            (1, 2, 2)
        );
        assert_eq!((step(2, 3, false), step(0, 3, false)), (1, 0));
        assert_eq!(step(0, 0, true), 0);
    }

    #[test]
    fn the_chosen_tab_is_kept_while_it_exists() {
        let names = ["Basic", "Advanced", "EQ"];
        assert_eq!(pick(&names, Some("EQ")), 2);
        assert_eq!(pick(&names, Some("Ducker")), 0); // gone after a type change
        assert_eq!(pick(&names, None), 0);
    }

    #[test]
    fn cards_wrap_at_the_available_width() {
        assert_eq!(pack(&[100.0, 100.0, 100.0], 210.0, 10.0), [0..2, 2..3]);
        assert_eq!(pack(&[100.0, 100.0], 210.0, 10.0).len(), 1); // exactly fits
        assert_eq!(pack(&[300.0, 50.0], 200.0, 10.0), [0..1, 1..2]); // too wide: alone
        assert!(pack(&[], 200.0, 10.0).is_empty());
    }

    fn blk(channel: Option<u8>) -> DecodedBlock {
        DecodedBlock {
            effect_id: 46,
            family: "COMP".into(),
            slug: "comp".into(),
            instance: 1,
            channel,
            type_name: None,
            params: vec![],
        }
    }

    #[test]
    fn non_amp_block_is_read_only_off_channel_a() {
        assert_eq!(read_only_note(&blk(None), Some(0), false), None);
        assert_eq!(read_only_note(&blk(None), None, false), None);
        for ch in 1..4u8 {
            assert_eq!(
                read_only_note(&blk(None), Some(ch), false),
                Some(format!(
                    "channel {} values not decoded",
                    CHANNELS[usize::from(ch)]
                ))
            );
        }
        // amps decode every channel
        assert_eq!(read_only_note(&blk(Some(2)), Some(2), false), None);
        // a sent type change waits for the re-read
        assert!(read_only_note(&blk(Some(0)), Some(0), true).is_some());
    }

    #[test]
    fn label_fallback_strips_family_and_title_cases() {
        assert_eq!(
            pretty_label("DISTORT_XFLEAKAGE", "DISTORT_XFLEAKAGE", "DISTORT"),
            "Xfleakage"
        );
        assert_eq!(
            pretty_label("", "DISTORT_OFFSET_TWO", "DISTORT"),
            "Offset Two"
        );
        assert_eq!(pretty_label("Gain", "DISTORT_GAIN", "DISTORT"), "Gain");
    }
}
