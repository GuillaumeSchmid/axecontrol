//! Block palette: a box per block instance the unit has, dragged onto the grid to place or
//! replace a block (`grid::drop_edits`). Opened by a right click on the grid. Instances
//! the preset already uses are dimmed and do not drag.

use super::grid::{self, Drag};
use super::state::AppState;
use super::test_id::TestId;
use super::theme::ACCENT;
use crate::catalog::Catalog;
use crate::codec::axe3::BLOCK_TYPES;
use egui::{Align2, Color32, FontId, Rect, Sense, Stroke, Ui, Vec2};

/// `(block type id, short name, instances)`, in the order and with the instance counts of
/// Axe-Edit III's Quick Build panel (owner's screenshot, fw 33.02, 2026-12-05). Inputs and
/// outputs have one type per instance, so their name carries the number. Left out: Dynamic
/// Distortion (type 59): the catalog has no family for it.
const ENTRIES: &[(u8, &str, u8)] = &[
    (41, "In 1", 1),
    (42, "In 2", 1),
    (43, "In 3", 1),
    (44, "In 4", 1),
    (45, "In USB", 1),
    (46, "Out 1", 1),
    (47, "Out 2", 1),
    (48, "Out 3", 1),
    (49, "Out 4", 1),
    (10, "Amp", 2),
    (11, "Cab", 2),
    (16, "Chorus", 2),
    (7, "Comp", 4),
    (34, "X-Over", 2),
    (13, "Delay", 4),
    (25, "Drive", 4),
    (26, "Enhance", 2),
    (30, "Return", 2),
    (29, "Send", 2),
    (24, "Filter", 4),
    (17, "Flange", 2),
    (21, "Formnt", 2),
    (35, "Gate", 4),
    (8, "GEQ", 4),
    (55, "IR Play", 2),
    (50, "Looper", 1),
    (53, "MIDI", 1),
    (33, "Mega", 2),
    (28, "Mixer", 4),
    (37, "M-Comp", 2),
    (54, "M-Plex", 2),
    (14, "MultDly", 2),
    (9, "PEQ", 4),
    (19, "Phaser", 2),
    (23, "Pitch", 2),
    (15, "PlexDly", 2),
    (52, "RTA", 1),
    (39, "Reso", 2),
    (12, "Reverb", 2),
    (36, "RngMod", 1),
    (18, "Rotary", 2),
    (31, "Synth", 2),
    (38, "TenTap", 2),
    (51, "TMA", 1),
    (22, "PanTrm", 2),
    (32, "Vocodr", 1),
    (40, "VolPan", 4),
    (20, "Wah", 2),
    (60, "NAM", 2),
];

const BOX: Vec2 = Vec2::new(62.0, 40.0);

/// One box: `(effect id, type id, short name, instance number to show)`.
fn boxes() -> impl Iterator<Item = (u16, u8, &'static str, Option<u8>)> {
    ENTRIES.iter().flat_map(|&(type_id, name, count)| {
        let first = BLOCK_TYPES
            .iter()
            .find(|t| t.0 == type_id)
            .map_or(0, |t| t.1);
        (0..count).map(move |i| {
            let number = (!(41..=49).contains(&type_id)).then_some(i + 1);
            (first + u16::from(i), type_id, name, number)
        })
    })
}

/// Draws the palette; returns true when the user closes it.
pub fn show(ui: &mut Ui, st: &AppState, cat: &Catalog) -> bool {
    let mut close = false;
    ui.horizontal(|ui| {
        ui.strong("Blocks");
        ui.weak(
            "Drag onto the grid: an empty cell or a shunt takes the block; a block is \
             replaced and keeps its cables.",
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            close = ui.button("Close").test_id("palette.close").clicked();
        });
    });
    let used = |eid: u16| {
        st.body
            .as_ref()
            .is_some_and(|b| b.grid.iter().any(|g| g.effect_id == eid))
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(6.0);
        for (eid, type_id, name, number) in boxes() {
            let in_use = used(eid);
            let sense = if in_use || !st.can_write() {
                Sense::hover()
            } else {
                Sense::drag()
            };
            let (r, resp) = ui.allocate_exact_size(BOX, sense);
            let resp = resp
                .on_hover_text(if in_use {
                    "In the preset"
                } else {
                    "Drag onto the grid"
                })
                .test_id(format!("palette.{eid}"));
            resp.dnd_set_drag_payload(Drag::New { eid, type_id });
            paint_box(ui, r, cat, eid, name, number, in_use, resp.hovered());
        }
    });
    close
}

#[allow(clippy::too_many_arguments)]
fn paint_box(
    ui: &Ui,
    r: Rect,
    cat: &Catalog,
    eid: u16,
    name: &str,
    number: Option<u8>,
    in_use: bool,
    hovered: bool,
) {
    let p = ui.painter();
    let tint = cat
        .family_for_effect(eid)
        .map_or(Color32::GRAY, |(f, _)| grid::tint(&f.family));
    let (fill, text) = if in_use {
        (Color32::from_gray(34), Color32::from_gray(105))
    } else {
        (tint.gamma_multiply(0.45), Color32::from_gray(235))
    };
    let edge = if hovered && !in_use {
        Stroke::new(1.5, ACCENT)
    } else {
        Stroke::new(1.0, Color32::from_gray(70))
    };
    p.rect(r, 4.0, fill, edge, egui::StrokeKind::Inside);
    if let Some(n) = number {
        p.text(
            r.center_top() + Vec2::new(0.0, 4.0),
            Align2::CENTER_TOP,
            n.to_string(),
            FontId::proportional(13.0),
            text,
        );
    }
    let at = if number.is_some() {
        r.center_bottom() - Vec2::new(0.0, 4.0)
    } else {
        r.center() + Vec2::new(0.0, 6.0)
    };
    let align = if number.is_some() {
        Align2::CENTER_BOTTOM
    } else {
        Align2::CENTER_CENTER
    };
    p.text(at, align, name, FontId::proportional(11.5), text);
}

#[cfg(test)]
mod tests {
    use super::boxes;
    use crate::catalog;

    #[test]
    fn every_box_is_an_instance_of_its_type() {
        let cat = catalog::axe3();
        let all: Vec<_> = boxes().collect();
        assert_eq!(all.len(), 9 + 92);
        for (eid, type_id, name, _) in all {
            if type_id == crate::codec::axe3::BLOCK_TYPE_NAM {
                assert!(crate::codec::axe3::NAM_EIDS.contains(&eid), "{name} {eid}");
                continue;
            }
            let first = crate::codec::axe3::BLOCK_TYPES
                .iter()
                .find(|t| t.0 == type_id)
                .unwrap()
                .1;
            let fam = |e| cat.family_for_effect(e).map(|(f, _)| f.family.clone());
            assert!(fam(eid).is_some() && fam(eid) == fam(first), "{name} {eid}");
        }
        let amp: Vec<_> = boxes()
            .filter(|b| b.2 == "Amp")
            .map(|b| (b.0, b.3))
            .collect();
        assert_eq!(amp, vec![(58, Some(1)), (59, Some(2))]);
        assert_eq!(
            boxes().find(|b| b.2 == "In USB").map(|b| (b.0, b.3)),
            Some((41, None))
        );
    }
}
