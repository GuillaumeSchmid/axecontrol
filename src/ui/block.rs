//! Block panel for the selected effect: bypass, channel, type, then the param grid.

use super::state::AppState;
use super::theme::{ACCENT, AMBER};
use super::widgets::knob;
use crate::calibration::Calibration;
use crate::catalog::{Catalog, RangeRow};
use crate::codec::block_params::{
    DecodedBlock, DecodedParam, display_to_raw, enum_choices, raw_to_display, type_param_for,
};
use crate::device::worker::Command;
use eguidev::DevUiExt;
use std::sync::mpsc::Sender;

pub const UNVERIFIED: &str = "unverified on Axe-Fx III: calibrate in Capture";
const CHANNELS: [char; 4] = ['A', 'B', 'C', 'D'];
const CELL_W: f32 = 92.0;

/// One user edit, applied to state after rendering (the block list is borrowed meanwhile).
enum Edit {
    Param {
        pid: u16,
        raw: u16,
        value: Option<f64>,
    },
    Type(u16),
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
        ui.label("No parameters decoded for this block");
        return;
    };

    let (mut set_bypass, mut set_ch) = (None, None);
    ui.horizontal(|ui| {
        ui.heading(format!("{} {}", cat_name(cat, &db), db.instance));
        if ui
            .dev_toggle_value("block.bypass", &mut bypassed, "Bypass")
            .changed()
        {
            set_bypass = Some(bypassed);
        }
        for (i, c) in CHANNELS.iter().enumerate() {
            let mut on = ch_now == Some(*c);
            if ui
                .dev_toggle_value(format!("block.channel.{c}"), &mut on, c.to_string())
                .clicked()
            {
                set_ch = Some(i as u8);
            }
        }
    });
    let mut edits = Vec::new();
    type_combo(ui, &db, cat, cal, &mut edits);
    ui.separator();
    // Explicit rows: `horizontal_wrapped` does not wrap nested `add_enabled_ui` cells.
    let cols = ((ui.available_width() / (CELL_W + ui.spacing().item_spacing.x)) as usize).max(1);
    egui::ScrollArea::vertical().show(ui, |ui| {
        for row in db.params.chunks(cols) {
            ui.horizontal_top(|ui| {
                for p in row {
                    param_cell(ui, &db, p, cat, cal, &mut edits);
                }
            });
        }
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
            }
        }
    }
}

/// `dev_combo_box` derives the egui id from its label; params share the empty label, so
/// key the box on the stable dev id instead.
fn combo(ui: &mut egui::Ui, id: &str, sel: &mut usize, names: &[&str]) {
    eguidev::id_with_meta(
        ui,
        id,
        eguidev::WidgetRole::ComboBox,
        None,
        Some(eguidev::WidgetValue::Int(*sel as i64)),
        |ui| {
            egui::ComboBox::from_id_salt(id)
                .selected_text(names.get(*sel).copied().unwrap_or(""))
                .show_index(ui, sel, names.len(), |i| names[i])
        },
    );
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
            ui.horizontal(|ui| {
                ui.label("Type");
                combo(ui, "block.type", &mut sel, &names);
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

fn param_cell(
    ui: &mut egui::Ui,
    db: &DecodedBlock,
    p: &DecodedParam,
    cat: &Catalog,
    cal: &Calibration,
    edits: &mut Vec<Edit>,
) {
    if type_pid(db, cat) == Some(p.param_id) {
        return; // the header combo
    }
    let Some(r) = range(cat, db, p.param_id) else {
        return;
    };
    let en = cat.is_writable(db.effect_id, p.param_id, cal);
    let id = format!("block.param.{}.{}", db.effect_id, p.param_id);
    let resp = ui
        .add_enabled_ui(en, |ui| {
            ui.allocate_ui(egui::vec2(CELL_W, 90.0), |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new(&p.label).size(11.0).color(if en {
                        ACCENT
                    } else {
                        AMBER.linear_multiply(0.6)
                    }));
                    if r.kind.as_deref() == Some("enum") {
                        enum_cell(ui, &id, db, p, cat, r, edits);
                    } else {
                        float_cell(ui, &id, p, r, en, edits);
                    }
                });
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
    edits: &mut Vec<Edit>,
) {
    let Some(mut v) = p.value else { return };
    let unit = r.unit.as_deref().filter(|u| *u != "numeric").unwrap_or("");
    if r.display_max == r.display_min {
        return; // raw-only param: nothing to scale
    }
    let resp = knob(ui, id, &mut v, r.display_min, r.display_max, unit, en);
    if resp.changed() {
        edits.push(Edit::Param {
            pid: p.param_id,
            raw: display_to_raw(r, v),
            value: Some(v),
        });
    } else if en
        && resp.double_clicked()
        && let Some(d) = r.default_raw
    {
        let raw = d.min(65534) as u16; // clamped to the wire range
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
        let mut on = sel == 1;
        let t = ch[1].1.as_str();
        if ui.dev_toggle_value(id, &mut on, t).clicked() {
            sel = usize::from(on);
        }
    } else {
        let names: Vec<_> = ch.iter().map(|c| c.1.as_str()).collect();
        combo(ui, id, &mut sel, &names);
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
