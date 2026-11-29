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
        if let Some(eid) = picked {
            self.state.selected = Some(eid);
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
