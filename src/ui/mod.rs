#[cfg(test)]
mod app_tests;
mod block;
mod capture;
mod fc;
mod grid;
mod meters;
mod palette;
mod presets;
mod save;
mod state;
mod test_id;
pub mod theme;
mod tone3000;
mod topbar;
mod transport;
mod widgets;

use crate::calibration::Calibration;
use crate::catalog;
use crate::device::fake::FakeLink;
use crate::device::link::{Link, LinkError, MidirLink};
use crate::device::worker::{self, Command, Event, MakeLink};
use state::{AppState, ConnState};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use test_id::TestId;

pub struct AxeApp {
    state: AppState,
    tx: Sender<Command>,
    rx: Receiver<Event>,
    name_buf: String,
    transport: transport::TransportUi,
    /// Empty means only verified families are writable.
    calibration: Calibration,
    capture: capture::CaptureUi,
    presets: presets::PresetsUi,
    t3k: tone3000::T3kUi,
}

/// `AXECONTROL_FAKE=<.syx>` runs against a fake unit; otherwise the first Fractal MIDI port.
fn make_link() -> MakeLink {
    let fake = std::env::var_os("AXECONTROL_FAKE");
    Box::new(move || -> Result<Box<dyn Link>, LinkError> {
        match &fake {
            Some(p) => FakeLink::from_preset_file(p)
                .map(|l| Box::new(l) as Box<dyn Link>)
                .map_err(|e| LinkError::Midi(e.to_string())),
            None => MidirLink::open_auto().map(|(l, _)| Box::new(l) as Box<dyn Link>),
        }
    })
}

impl AxeApp {
    pub fn new(ctx: &egui::Context) -> Self {
        // Fake mode never walks: FakeLink answers no definition queries (it does serve names).
        let store = if std::env::var_os("AXECONTROL_FAKE").is_some() {
            worker::Store::Off
        } else {
            worker::Store::Default
        };
        Self::with_link(ctx, make_link(), store, Calibration::load())
    }

    /// Starts the worker on `link` and connects (which only reads: identify, preset dump).
    fn with_link(
        ctx: &egui::Context,
        link: MakeLink,
        store: worker::Store,
        calibration: Calibration,
    ) -> Self {
        let repaint = {
            let ctx = ctx.clone();
            Arc::new(move || ctx.request_repaint())
        };
        let (tx, rx) = worker::spawn(link, repaint, store);
        let _ = tx.send(Command::Connect);
        let _ = tx.send(Command::SetCalibration(calibration.clone()));
        let state = AppState {
            connection: ConnState::Connecting,
            ..Default::default()
        };
        Self {
            state,
            tx,
            rx,
            name_buf: String::new(),
            transport: Default::default(),
            calibration,
            capture: Default::default(),
            presets: Default::default(),
            t3k: Default::default(),
        }
    }
}

impl eframe::App for AxeApp {
    /// Hang up so the worker closes an open tuner page; wait for it briefly (best effort).
    fn on_exit(&mut self) {
        self.tx = mpsc::channel().0; // the worker exits once its command sender is gone
        let end = Instant::now() + Duration::from_secs(1);
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            if let Err(RecvTimeoutError::Disconnected) = self.rx.recv_timeout(left) {
                break; // the worker thread has ended
            }
        }
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        while let Ok(ev) = self.rx.try_recv() {
            self.state.apply(ev);
        }
        self.shortcuts(ui);
        {
            // Bottom panel so an error can never be clipped by the scrolling block panel.
            let blocked = self.state.walk_blocked_notice();
            if self.state.last_error.is_some() || blocked.is_some() {
                egui::Panel::bottom("status_bar").show(ui, |ui| {
                    if let Some(text) = blocked {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(text).color(theme::AMBER))
                                .test_id("walk.blocked");
                            if ui
                                .button("Read definitions")
                                .test_id("walk.retry")
                                .clicked()
                            {
                                let _ = self.tx.send(Command::ReadDefinitions);
                            }
                        });
                    }
                    if let Some(e) = &self.state.last_error {
                        ui.label(egui::RichText::new(e).color(theme::CORAL))
                            .test_id("status.error");
                    }
                });
            }
            if let Some(text) = self.state.walk_banner() {
                egui::Panel::top("walk_banner").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(text).color(theme::AMBER))
                            .test_id("walk.banner");
                        if ui.button("Cancel").test_id("walk.cancel").clicked() {
                            let _ = self.tx.send(Command::CancelWalk);
                        }
                    });
                });
            }
            // Side panels first; everything else goes in the central panel, which takes
            // only the remaining rect and clips to it, so nothing draws or reacts under them.
            capture::show(
                ui,
                &mut self.state,
                &mut self.capture,
                &mut self.calibration,
                catalog::current(),
                &self.tx,
            );
            presets::show(ui, &mut self.state, &mut self.presets, &self.tx);
            egui::CentralPanel::default().show(ui, |ui| self.central(ui));
            save::show(ui.ctx(), &mut self.state, &self.tx);
        }
    }
}

impl AxeApp {
    /// Bypass or engage `eid` in the current scene: a double-click on the grid, or Space.
    fn toggle_bypass(&mut self, eid: u16) {
        if let Some(bypassed) = self.state.toggled_bypass(eid) {
            let _ = self.tx.send(Command::SetBypass { eid, bypassed });
            self.state.set_bypass_local(eid, bypassed);
        }
    }

    /// Axe-Edit's keyboard shortcuts for what this app can do: Space bypasses or engages the
    /// selected block, Ctrl+1..8 selects a scene, Ctrl+T opens the tuner, P the preset
    /// list, the arrows move the grid selection, Delete (or Backspace) removes the selected block; Escape leaves route mode and closes the block
    /// palette. Off while a text field has the keyboard or the save dialog is open.
    fn shortcuts(&mut self, ui: &egui::Ui) {
        use egui::Key;
        if self.state.save.is_some() || ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        const SCENES: [Key; 8] = [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
            Key::Num8,
        ];
        let (space, tuner, presets, scene, arrow, escape, delete) = ui.input(|i| {
            // The event's own modifiers: held keys are not in `i.modifiers` when a script
            // injects the key.
            let hit = |key: Key, command: bool| {
                i.events.iter().any(|e| match e {
                    egui::Event::Key {
                        key: k,
                        pressed: true,
                        repeat: false,
                        modifiers: m,
                        ..
                    } => {
                        *k == key
                            && if command {
                                m.command_only()
                            } else {
                                m.is_none()
                            }
                    }
                    _ => false,
                })
            };
            let arrows = [
                (Key::ArrowLeft, (-1, 0)),
                (Key::ArrowRight, (1, 0)),
                (Key::ArrowUp, (0, -1)),
                (Key::ArrowDown, (0, 1)),
            ];
            (
                hit(Key::Space, false),
                hit(Key::T, true),
                hit(Key::P, false),
                SCENES.iter().position(|k| hit(*k, true)),
                arrows.iter().find(|a| hit(a.0, false)).map(|a| a.1),
                hit(Key::Escape, false),
                hit(Key::Delete, false) || hit(Key::Backspace, false),
            )
        });
        if escape {
            self.state.route = None;
            self.state.palette = false;
        }
        if let (true, Some(eid)) = (space, self.state.selected) {
            self.toggle_bypass(eid);
        }
        if presets {
            self.presets.open = !self.presets.open;
        }
        if let Some((dx, dy)) = arrow
            && let Some(body) = &self.state.body
            && let Some(eid) = grid::neighbour(&body.grid, self.state.selected, dx, dy)
        {
            self.state.select_block(eid);
        }
        if !self.state.can_write() {
            return;
        }
        if delete
            && let Some((row, col)) = self.state.selected_cell
            && let Some(body) = &self.state.body
            && grid::cell_at(body, row, col).is_some()
        {
            let cell = col * grid::ROWS as u8 + row;
            let _ = self.tx.send(Command::GridEdit(vec![
                crate::device::driver::GridEdit::Remove { cell },
            ]));
            self.state.selected = None;
        }
        if let Some(i) = scene {
            self.state.scene = i as u8; // 0..8
            let _ = self.tx.send(Command::SetScene(self.state.scene));
        }
        if tuner {
            self.state.tuner_on = !self.state.tuner_on;
            let _ = self.tx.send(Command::Tuner(self.state.tuner_on));
            if !self.state.tuner_on {
                self.state.tuner_closed();
            }
        }
    }

    fn central(&mut self, ui: &mut egui::Ui) {
        if topbar::show(
            ui,
            &mut self.state,
            &mut self.name_buf,
            &mut self.presets.open,
            &self.tx,
        ) {
            self.state.connection = ConnState::Connecting;
        }
        ui.separator();
        if self.state.fc.open {
            fc::show(ui, &mut self.state, &self.tx);
            return;
        }
        transport::show(ui, &mut self.state, &mut self.transport, &self.tx);
        ui.separator();
        // The grid has a minimum cell width; scroll rather than overflow a narrow window.
        let picked = egui::ScrollArea::horizontal()
            .id_salt("grid_scroll")
            .show(ui, |ui| grid::show(ui, &self.state))
            .inner;
        match picked {
            Some(grid::Pick::Select(row, col)) => {
                self.state.route = None;
                self.state.select_cell(row, col);
            }
            Some(grid::Pick::Plug(p)) if self.state.can_write() => {
                if let Some(edits) = grid::click_plug(&mut self.state, p) {
                    let _ = self.tx.send(Command::GridEdit(edits));
                }
            }
            Some(grid::Pick::Plug(_)) => {}
            Some(grid::Pick::Drop(drag, row, col)) if self.state.can_write() => {
                let edits = self
                    .state
                    .body
                    .as_ref()
                    .and_then(|b| grid::drop_edits(b, drag, row, col));
                if let Some(edits) = edits {
                    let _ = self.tx.send(Command::GridEdit(edits));
                    // The moved block stays selected; the re-read shows it there.
                    if let grid::Drag::Block(..) = drag {
                        self.state.selected_cell = Some((row, col));
                    }
                }
            }
            Some(grid::Pick::Drop(..)) => {}
            Some(grid::Pick::Palette(row, col)) => {
                self.state.select_cell(row, col);
                self.state.palette = true;
            }
            Some(grid::Pick::Bypass(eid)) => {
                self.state.select_block(eid);
                self.toggle_bypass(eid);
            }
            None => {}
        }
        ui.add_enabled_ui(self.state.walk.is_none(), |ui| {
            grid::edit_bar(ui, &mut self.state, catalog::current(), &self.tx)
        });
        ui.horizontal(|ui| {
            ui.toggle_value(&mut self.capture.open, "Capture")
                .test_id("capture.toggle");
            ui.label(match self.state.selected {
                Some(eid) => format!("selected eid {eid}"),
                None => "nothing selected".into(),
            })
            .test_id("status.selected");
        });
        ui.separator();
        // Read-only while the walk runs: edits would only queue behind it.
        if self.state.palette {
            if palette::show(ui, &self.state, catalog::current()) {
                self.state.palette = false;
            }
            return;
        }
        ui.add_enabled_ui(self.state.walk.is_none(), |ui| {
            block::show(
                ui,
                &mut self.state,
                catalog::current(),
                &self.calibration,
                &self.tx,
            )
        });
        if let Some(eid) = self.state.selected {
            tone3000::show(ui, &mut self.t3k, eid, &mut self.state, &self.tx);
        }
    }
}
