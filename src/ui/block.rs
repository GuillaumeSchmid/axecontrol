//! Block panel for the selected effect: bypass, channel, type, then the param grid.

use super::state::AppState;
use super::theme::{ACCENT, AMBER, CORAL};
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
        // A sent preset switch clears every block until the re-read lands.
        ui.label(if st.blocks.is_empty() && st.body.is_some() {
            "Loading parameters..."
        } else {
            "No parameters decoded for this block"
        });
        return;
    };
    let connected = st.is_connected();
    let note = read_only_note(&db, ch_idx, st.stale.contains(&eid));

    let was_bypassed = bypassed;
    let (mut set_bypass, mut set_ch) = (None, None);
    // Nothing is sent while disconnected, so nothing may look edited either.
    ui.add_enabled_ui(connected, |ui| {
        ui.horizontal(|ui| {
            ui.heading(format!("{} {}", cat_name(cat, &db), db.instance));
            if ui
                .dev_toggle_value(
                    "block.bypass",
                    &mut bypassed,
                    egui::RichText::new("Bypass").color(if was_bypassed {
                        CORAL
                    } else {
                        ui.visuals().text_color()
                    }),
                )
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
            if let Some(n) = &note {
                ui.dev_label("block.read_only", egui::RichText::new(n).color(AMBER));
            }
        })
    });
    let mut edits = Vec::new();
    let ro: &AppState = st;
    ui.add_enabled_ui(connected && note.is_none(), |ui| {
        type_combo(ui, &db, cat, cal, &mut edits);
        ui.separator();
        // Explicit rows: `horizontal_wrapped` does not wrap nested `add_enabled_ui` cells.
        let cols =
            ((ui.available_width() / (CELL_W + ui.spacing().item_spacing.x)) as usize).max(1);
        egui::ScrollArea::vertical().show(ui, |ui| {
            for row in db.params.chunks(cols) {
                ui.horizontal_top(|ui| {
                    for p in row {
                        param_cell(ui, &db, p, cat, cal, ro, &mut edits);
                    }
                });
            }
        });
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
    st: &AppState,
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
                    ui.label(
                        egui::RichText::new(param_label(p, &db.family))
                            .size(11.0)
                            .color(if en {
                                ACCENT
                            } else {
                                AMBER.linear_multiply(0.6)
                            }),
                    );
                    if r.kind.as_deref() == Some("enum") {
                        enum_cell(ui, &id, db, p, cat, r, edits);
                    } else {
                        let reset = st.reset_target(db.effect_id, db.channel, p.param_id);
                        float_cell(ui, &id, p, r, en, reset, edits);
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

#[cfg(test)]
mod tests {
    use super::{CHANNELS, pretty_label, read_only_note};
    use crate::codec::block_params::DecodedBlock;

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
