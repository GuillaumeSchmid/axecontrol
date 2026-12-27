//! Foot controller mode: the FC-6 or FC-12 layouts read from the unit (`device::fc`), drawn
//! as the pedalboard, after the Axe-Fx III's FC Controllers pages (assets/FC6+12-Owners-
//! Manual.pdf): a layout list (layout 9 is the Master Layout Menu), the switches of the
//! selected layout with their Tap and Hold functions, and the selected switch's details.
//! Switches flow as in the manual (p. 20): FC-12 1 – 6 bottom row, 7 – 12 top row; FC-6
//! 1 – 3 and 4 – 6, the first six of every layout. The switch panel follows Axe-Edit III's
//! (ring colour swatches, Tap and Hold columns); it writes what the unit was seen to accept
//! (`device::fc::FcEdit`), and every change applies at once, as on the unit's FC pages.

use super::state::AppState;
use super::test_id::TestId;
use super::theme::ACCENT;
use crate::device::fc::{Action, CATEGORIES, COLORS, FcConfig, FcEdit, LAYOUTS, NAME_MAX, Switch};
use crate::device::worker::Command;
use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use std::sync::mpsc::Sender;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Model {
    Fc6,
    #[default]
    Fc12,
}

impl Model {
    /// Switches per row.
    fn columns(self) -> usize {
        match self {
            Model::Fc6 => 3,
            Model::Fc12 => 6,
        }
    }
}

#[derive(Default)]
pub struct FcState {
    /// FC mode replaces the grid and block panels.
    pub open: bool,
    pub model: Model,
    pub config: Option<FcConfig>,
    pub loading: bool,
    /// Selected layout, from 0.
    pub layout: usize,
    /// Selected switch, from 0.
    pub switch: Option<usize>,
    /// The layout name being edited, and the layout it is for.
    pub name_buf: String,
    name_for: Option<usize>,
}

impl FcState {
    /// Asks the worker for the layouts unless they are loaded or loading.
    pub fn load(&mut self, tx: &Sender<Command>, force: bool) {
        if !self.loading && (force || self.config.is_none()) {
            self.loading = true;
            let _ = tx.send(Command::ReadFc);
        }
    }
}

/// The ring of a switch left at `Default`: its Tap category's colour. The manual (p. 2)
/// names presets green and banks yellow; effects show cyan in Axe-Edit III. ponytail: the
/// other categories' colours are not read from the unit yet (its Ring Colors page), so
/// they show grey; read them once that page is captured.
fn ring(category: &str) -> Color32 {
    let named = match category {
        "Preset" => "Green",
        "Bank" => "Yellow",
        "Effect" => "Cyan",
        "" | "Unassigned" => return Color32::from_gray(60),
        _ => return Color32::from_gray(150),
    };
    swatch(named).unwrap_or(Color32::GRAY)
}

/// Swatch colour for a ring colour name, after Axe-Edit III's colour selector; `None` for
/// Default and Off.
fn swatch(name: &str) -> Option<Color32> {
    let rgb = Color32::from_rgb;
    Some(match name {
        "Red" => rgb(0xd4, 0x00, 0x00),
        "Orange" => rgb(0xff, 0x95, 0x2b),
        "Yellow" => rgb(0xff, 0xf5, 0x00),
        "Green" => rgb(0x5f, 0xc8, 0x2e),
        "Blue" => rgb(0x00, 0x3c, 0xf5),
        "Cyan" => rgb(0x00, 0xc0, 0xf5),
        "Purple" => rgb(0x6a, 0x2e, 0xc8),
        "White" => rgb(0xfa, 0xfa, 0xfa),
        "Pink" => rgb(0xff, 0x9c, 0xd0),
        "Teal" => rgb(0x00, 0x9a, 0x96),
        "Yellow-Green" => rgb(0xc8, 0xf0, 0x28),
        _ => return None,
    })
}

/// A switch's ring: its own colour, else its Tap category's.
fn ring_of(sw: &Switch) -> Color32 {
    swatch(&sw.color).unwrap_or_else(|| ring(&sw.tap.category))
}

/// `Category: Function`, or `--` when unassigned.
fn describe(a: &Action) -> String {
    if a.is_assigned() {
        format!("{}: {}", a.category, a.function)
    } else {
        "--".into()
    }
}

pub fn show(ui: &mut Ui, st: &mut AppState, tx: &Sender<Command>) {
    let connected = st.is_connected();
    let writable = st.can_write();
    let fc = &mut st.fc;
    ui.horizontal(|ui| {
        ui.strong("Foot controller");
        ui.selectable_value(&mut fc.model, Model::Fc6, "FC-6")
            .test_id("fc.model.6");
        ui.selectable_value(&mut fc.model, Model::Fc12, "FC-12")
            .test_id("fc.model.12");
        ui.separator();
        let reload = ui
            .add_enabled(connected && !fc.loading, egui::Button::new("Reload"))
            .on_hover_text("Read the layouts from the unit again")
            .test_id("fc.reload");
        if reload.clicked() {
            fc.load(tx, true);
        }
        if fc.loading {
            ui.spinner();
            ui.label("Reading the layouts…").test_id("fc.status");
        }
        ui.weak("Changes apply to the unit at once, as on its FC pages.");
    });
    ui.separator();
    let Some(cfg) = &fc.config else {
        if !fc.loading {
            let why = if connected {
                "No layouts read. Reload to try again."
            } else {
                "Connect to the unit to read its layouts."
            };
            ui.label(why).test_id("fc.status");
        }
        return;
    };
    let mut picked_layout = None;
    let mut picked_switch = None;
    let mut edit = None;
    // Layout 9 is the Master Layout Menu: shown, not edited.
    let editable = writable && !fc.loading && fc.layout + 1 < LAYOUTS;
    if fc.name_for != Some(fc.layout) {
        fc.name_for = Some(fc.layout);
        fc.name_buf = cfg
            .layouts
            .get(fc.layout)
            .map_or(String::new(), |l| l.name.clone());
    }
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(170.0);
            ui.label("Layouts");
            for (i, l) in cfg.layouts.iter().enumerate().take(LAYOUTS) {
                let label = if i + 1 == LAYOUTS {
                    format!("{}  {} (menu)", i + 1, l.name)
                } else {
                    format!("{}  {}", i + 1, l.name)
                };
                if ui
                    .selectable_label(fc.layout == i, label)
                    .test_id(format!("fc.layout.{i}"))
                    .clicked()
                {
                    picked_layout = Some(i);
                }
            }
        });
        ui.separator();
        ui.vertical(|ui| {
            if let Some(layout) = cfg.layouts.get(fc.layout) {
                ui.horizontal(|ui| {
                    ui.label(format!("Layout {}", fc.layout + 1));
                    ui.add_enabled_ui(editable, |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut fc.name_buf)
                                .char_limit(NAME_MAX)
                                .desired_width(110.0),
                        )
                        .on_hover_text("Layout name, up to 10 characters")
                        .test_id("fc.name");
                        let valid = fc.name_buf.bytes().all(|b| (0x20..0x7f).contains(&b));
                        let changed = fc.name_buf != layout.name;
                        if ui
                            .add_enabled(valid && changed, egui::Button::new("Rename"))
                            .test_id("fc.rename")
                            .clicked()
                        {
                            edit = Some(FcEdit::Name {
                                layout: fc.layout,
                                name: fc.name_buf.clone(),
                            });
                        }
                    });
                    if fc.layout + 1 == LAYOUTS {
                        ui.weak("The Master Layout Menu is shown, not edited.");
                    }
                });
                let labels = cfg
                    .shown
                    .as_ref()
                    .filter(|sh| sh.layout == fc.layout)
                    .map(|sh| &sh.labels);
                picked_switch = pedalboard(ui, fc.model, layout, labels, fc.switch);
                ui.add_space(8.0);
                if let Some(sw) = fc
                    .switch
                    .and_then(|s| layout.switches.get(s).map(|w| (s, w)))
                {
                    if let Some(e) = details(ui, fc.layout, sw.0, sw.1, editable) {
                        edit = Some(e);
                    }
                } else {
                    ui.weak("Click a switch to see its functions.");
                }
            }
        });
    });
    if let Some(l) = picked_layout {
        fc.layout = l;
        // The FC follows, as with Axe-Edit III.
        if writable && edit.is_none() {
            edit = Some(FcEdit::ShowLayout { layout: l });
        }
    }
    if picked_switch.is_some() {
        fc.switch = picked_switch;
    }
    if let Some(e) = edit {
        fc.loading = e.changes_layouts(); // the worker reads the layouts back
        fc.name_for = None;
        let _ = tx.send(Command::FcEdit(e));
    }
    // A switch past the FC-6's six is not on the board.
    if fc.switch.is_some_and(|s| s >= 2 * fc.model.columns()) {
        fc.switch = None;
    }
}

/// The pedalboard: a mini display over each switch, its ring coloured by the Tap category.
/// Returns the clicked switch.
fn pedalboard(
    ui: &mut Ui,
    model: Model,
    layout: &crate::device::fc::Layout,
    labels: Option<&Vec<String>>,
    selected: Option<usize>,
) -> Option<usize> {
    let cols = model.columns();
    let (cell_w, cell_h) = (118.0, 112.0);
    let size = Vec2::new(cols as f32 * cell_w + 24.0, 2.0 * cell_h + 56.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter().clone();
    p.rect(
        rect,
        10.0,
        Color32::from_gray(28),
        Stroke::new(1.0, Color32::from_gray(70)),
        egui::StrokeKind::Inside,
    );
    // The main display shows the layout name.
    let lcd = Rect::from_center_size(
        Pos2::new(rect.center().x, rect.top() + 22.0),
        Vec2::new(220.0, 26.0),
    );
    p.rect_filled(lcd, 3.0, Color32::from_rgb(0x10, 0x18, 0x20));
    p.text(
        lcd.center(),
        Align2::CENTER_CENTER,
        &layout.name,
        FontId::monospace(13.0),
        ACCENT,
    );
    p.text(
        Pos2::new(rect.right() - 14.0, rect.top() + 22.0),
        Align2::RIGHT_CENTER,
        if model == Model::Fc6 { "FC-6" } else { "FC-12" },
        FontId::proportional(12.0),
        Color32::from_gray(150),
    );
    let mut clicked = None;
    for row in 0..2 {
        for col in 0..cols {
            // Top row first on screen: switches cols+1 .. 2*cols.
            let s = if row == 0 { cols + col } else { col };
            let Some(sw) = layout.switches.get(s) else {
                continue;
            };
            let cell = Rect::from_min_size(
                rect.min + Vec2::new(12.0 + col as f32 * cell_w, 44.0 + row as f32 * cell_h),
                Vec2::new(cell_w, cell_h),
            )
            .shrink(5.0);
            let resp = ui
                .interact(cell, ui.scope_id().with(("fc_switch", s)), Sense::click())
                .on_hover_text(format!("Hold: {}", describe(&sw.hold)))
                .test_id(format!("fc.switch.{}", s + 1));
            if resp.clicked() {
                clicked = Some(s);
            }
            let chosen = selected == Some(s);
            if chosen || resp.hovered() {
                let edge = if chosen {
                    ACCENT
                } else {
                    Color32::from_gray(90)
                };
                p.rect_stroke(cell, 6.0, Stroke::new(1.5, edge), egui::StrokeKind::Inside);
            }
            // mini display: the Tap function, the Hold one under it
            let mini = Rect::from_min_size(
                cell.min + Vec2::new(6.0, 6.0),
                Vec2::new(cell.width() - 12.0, 40.0),
            );
            p.rect_filled(mini, 3.0, Color32::from_rgb(0x10, 0x18, 0x20));
            let tap = &sw.tap;
            // The FC's own text when it shows this layout, else the Tap function.
            let (top, bottom) = match labels.and_then(|l| l.get(s)) {
                Some(label) if tap.is_assigned() => (label.as_str(), tap.category.as_str()),
                _ if tap.is_assigned() => (tap.category.as_str(), tap.function.as_str()),
                _ => ("--", ""),
            };
            let text = Color32::from_gray(225);
            p.text(
                mini.center_top() + Vec2::new(0.0, 4.0),
                Align2::CENTER_TOP,
                top,
                FontId::proportional(12.0),
                text,
            );
            p.text(
                mini.center_bottom() - Vec2::new(0.0, 4.0),
                Align2::CENTER_BOTTOM,
                bottom,
                FontId::proportional(10.5),
                Color32::from_gray(170),
            );
            // footswitch and its ring
            let c = Pos2::new(cell.center().x, cell.bottom() - 30.0);
            let colour = ring_of(sw);
            p.circle(c, 17.0, Color32::from_gray(45), Stroke::new(4.0, colour));
            p.circle_filled(c, 11.0, Color32::from_gray(140));
            p.text(
                Pos2::new(cell.left() + 4.0, cell.bottom() - 4.0),
                Align2::LEFT_BOTTOM,
                (s + 1).to_string(),
                FontId::proportional(11.0),
                Color32::from_gray(130),
            );
            if sw.hold.is_assigned() {
                p.text(
                    Pos2::new(cell.right() - 4.0, cell.bottom() - 4.0),
                    Align2::RIGHT_BOTTOM,
                    "H",
                    FontId::proportional(11.0),
                    ring(&sw.hold.category),
                );
            }
        }
    }
    clicked
}

/// The selected switch: ring colour swatches, then its Tap and Hold functions. Returns the
/// edit the user made. Hold functions and the values of a function are shown, not edited:
/// the unit was not seen taking them.
fn details(ui: &mut Ui, layout: usize, s: usize, sw: &Switch, editable: bool) -> Option<FcEdit> {
    let mut edit = None;
    ui.strong(format!("Switch {}", s + 1));
    ui.add_enabled_ui(editable, |ui| {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.weak("Colour");
                let mut pick = |i: usize| {
                    if sw.color != COLORS[i] {
                        edit = Some(FcEdit::Color {
                            layout,
                            switch: s,
                            index: i as u16,
                        });
                    }
                };
                egui::Grid::new("fc_colors")
                    .spacing([4.0, 4.0])
                    .show(ui, |ui| {
                        // As Axe-Edit's selector: colours 1 - 12 in two columns, Off last.
                        for (i, name) in COLORS.iter().enumerate().skip(1) {
                            let (r, resp) =
                                ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
                            let resp = resp
                                .on_hover_text(*name)
                                .test_id(format!("fc.edit.color.{i}"));
                            let p = ui.painter();
                            match swatch(name) {
                                Some(c) => {
                                    p.rect_filled(r, 2.0, c);
                                }
                                None => {
                                    p.circle_stroke(
                                        r.center(),
                                        7.0,
                                        Stroke::new(1.5, Color32::GRAY),
                                    );
                                    p.line_segment(
                                        [
                                            r.center() + Vec2::new(-5.0, 5.0),
                                            r.center() + Vec2::new(5.0, -5.0),
                                        ],
                                        Stroke::new(1.5, Color32::GRAY),
                                    );
                                }
                            }
                            if sw.color == *name {
                                p.circle_stroke(r.center(), 7.0, Stroke::new(2.0, Color32::BLACK));
                                p.rect_stroke(
                                    r.expand(2.0),
                                    3.0,
                                    Stroke::new(2.0, ACCENT),
                                    egui::StrokeKind::Outside,
                                );
                            }
                            if resp.clicked() {
                                pick(i);
                            }
                            if i % 2 == 0 {
                                ui.end_row();
                            }
                        }
                    });
                let default = ui
                    .selectable_label(sw.color == COLORS[0], "Default")
                    .on_hover_text("The category's colour")
                    .test_id("fc.edit.color.0");
                if default.clicked() {
                    pick(0);
                }
                ui.label(&sw.color).test_id("fc.detail.color");
            });
            ui.add_space(16.0);
            for (name, a, hold) in [("Tap", &sw.tap, false), ("Hold", &sw.hold, true)] {
                let id = name.to_lowercase();
                ui.vertical(|ui| {
                    ui.strong(name);
                    egui::Grid::new(format!("fc_{id}"))
                        .num_columns(2)
                        .spacing([10.0, 6.0])
                        .show(ui, |ui| {
                            ui.weak("Category");
                            let cat = if a.category.is_empty() {
                                "--"
                            } else {
                                a.category.as_str()
                            };
                            let current = CATEGORIES.iter().position(|c| *c == a.category);
                            let mut pick = current.unwrap_or(usize::MAX);
                            egui::ComboBox::from_id_salt(format!("fc_{id}_category"))
                                .selected_text(egui::RichText::new(cat).color(ring(&a.category)))
                                .show_index(ui, &mut pick, CATEGORIES.len(), |i| CATEGORIES[i])
                                .on_hover_text(format!("{name} category"))
                                .test_id(format!("fc.detail.{id}.category"));
                            if pick != current.unwrap_or(usize::MAX) && pick < CATEGORIES.len() {
                                edit = Some(FcEdit::Category {
                                    layout,
                                    switch: s,
                                    hold,
                                    index: pick as u16,
                                });
                            }
                            ui.end_row();
                            ui.weak("Function");
                            let function = if a.is_assigned() {
                                a.function.as_str()
                            } else {
                                "--"
                            };
                            ui.horizontal(|ui| {
                                let step = !hold && a.is_assigned();
                                if step
                                    && ui
                                        .small_button("<")
                                        .on_hover_text("Previous function")
                                        .test_id("fc.edit.tap.prev")
                                        .clicked()
                                {
                                    edit = Some(FcEdit::TapFunction {
                                        layout,
                                        switch: s,
                                        up: false,
                                    });
                                }
                                ui.label(function)
                                    .test_id(format!("fc.detail.{id}.function"));
                                if step
                                    && ui
                                        .small_button(">")
                                        .on_hover_text("Next function")
                                        .test_id("fc.edit.tap.next")
                                        .clicked()
                                {
                                    edit = Some(FcEdit::TapFunction {
                                        layout,
                                        switch: s,
                                        up: true,
                                    });
                                }
                            });
                            ui.end_row();
                        });
                });
                ui.add_space(16.0);
            }
        });
    });
    edit
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unassigned_actions_read_as_dashes() {
        let a = Action {
            category: "Unassigned".into(),
            function: "--".into(),
        };
        assert_eq!(describe(&a), "--");
        let b = Action {
            category: "Scene".into(),
            function: "Select".into(),
        };
        assert_eq!(describe(&b), "Scene: Select");
    }
}
