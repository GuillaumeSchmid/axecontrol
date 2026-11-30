mod block;
mod capture;
mod grid;
mod presets;
mod state;
pub mod theme;
mod topbar;
mod transport;
mod widgets;

use crate::calibration::Calibration;
use crate::catalog;
use crate::device::fake::FakeLink;
use crate::device::link::{Link, LinkError, MidirLink};
use crate::device::worker::{self, Command, Event, MakeLink};
use eguidev::{DevMcp, DevUiExt};
use state::{AppState, ConnState};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

pub struct AxeApp {
    devmcp: DevMcp,
    state: AppState,
    tx: Sender<Command>,
    rx: Receiver<Event>,
    name_buf: String,
    transport: transport::TransportUi,
    /// Empty means only verified families are writable.
    calibration: Calibration,
    capture: capture::CaptureUi,
    presets: presets::PresetsUi,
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
    pub fn new(devmcp: DevMcp, ctx: &egui::Context) -> Self {
        let repaint = {
            let ctx = ctx.clone();
            Arc::new(move || ctx.request_repaint())
        };
        // Fake mode never walks: FakeLink answers no definition queries (it does serve names).
        let store = if std::env::var_os("AXECONTROL_FAKE").is_some() {
            worker::Store::Off
        } else {
            worker::Store::Default
        };
        let (tx, rx) = worker::spawn(make_link(), repaint, store);
        // Connecting only reads (identify, preset dump).
        let _ = tx.send(Command::Connect);
        let calibration = Calibration::load();
        let _ = tx.send(Command::SetCalibration(calibration.clone()));
        let state = AppState {
            connection: ConnState::Connecting,
            ..Default::default()
        };
        Self {
            devmcp,
            state,
            tx,
            rx,
            name_buf: String::new(),
            transport: Default::default(),
            calibration,
            capture: Default::default(),
            presets: Default::default(),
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
        let devmcp = self.devmcp.clone();
        eguidev::frame_scope(&devmcp, ui, "root", |ui| {
            // Bottom panel so an error can never be clipped by the scrolling block panel.
            let blocked = self.state.walk_blocked_notice();
            if self.state.last_error.is_some() || blocked.is_some() {
                egui::Panel::bottom("status_bar").show(ui, |ui| {
                    if let Some(text) = blocked {
                        ui.horizontal(|ui| {
                            ui.dev_label(
                                "walk.blocked",
                                egui::RichText::new(text).color(theme::AMBER),
                            );
                            if ui.dev_button("walk.retry", "Read definitions").clicked() {
                                let _ = self.tx.send(Command::ReadDefinitions);
                            }
                        });
                    }
                    if let Some(e) = &self.state.last_error {
                        ui.dev_label("status.error", egui::RichText::new(e).color(theme::CORAL));
                    }
                });
            }
            if let Some(text) = self.state.walk_banner() {
                egui::Panel::top("walk_banner").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.dev_label("walk.banner", egui::RichText::new(text).color(theme::AMBER));
                        if ui.dev_button("walk.cancel", "Cancel").clicked() {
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
        });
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
    /// list, the arrows move the grid selection. Off while a text field has the keyboard.
    fn shortcuts(&mut self, ui: &egui::Ui) {
        use egui::Key;
        if ui.ctx().egui_wants_keyboard_input() {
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
        let (space, tuner, presets, scene, arrow) = ui.input(|i| {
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
            )
        });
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
            self.state.selected = Some(eid);
        }
        if !self.state.can_write() {
            return;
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
        transport::show(ui, &mut self.state, &mut self.transport, &self.tx);
        ui.separator();
        // The grid has a minimum cell width; scroll rather than overflow a narrow window.
        let picked = egui::ScrollArea::horizontal()
            .id_salt("grid_scroll")
            .show(ui, |ui| grid::show(ui, &self.state))
            .inner;
        match picked {
            Some(grid::Pick::Select(eid)) => self.state.selected = Some(eid),
            Some(grid::Pick::Bypass(eid)) => {
                self.state.selected = Some(eid);
                self.toggle_bypass(eid);
            }
            None => {}
        }
        ui.horizontal(|ui| {
            ui.dev_toggle_value("capture.toggle", &mut self.capture.open, "Capture");
            ui.dev_label(
                "status.selected",
                match self.state.selected {
                    Some(eid) => format!("selected eid {eid}"),
                    None => "nothing selected".into(),
                },
            );
        });
        ui.separator();
        // Read-only while the walk runs: edits would only queue behind it.
        ui.add_enabled_ui(self.state.walk.is_none(), |ui| {
            block::show(
                ui,
                &mut self.state,
                catalog::current(),
                &self.calibration,
                &self.tx,
            )
        });
    }
}
