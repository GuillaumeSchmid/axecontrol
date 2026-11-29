//! UI-side mirror of the device, folded from worker `Event`s.

use crate::codec::block_params::DecodedBlock;
use crate::codec::body::PresetBody;
use crate::device::link::Dir;
use crate::device::worker::Event;
use std::collections::VecDeque;
use std::time::Instant;

const FRAME_CAP: usize = 5000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnState {
    Disconnected(String),
    Connecting,
    Connected {
        port: String,
        model: u8,
        firmware: (u8, u8),
    },
}

pub struct AppState {
    pub connection: ConnState,
    pub preset: Option<(u16, String)>,
    pub body: Option<PresetBody>,
    pub blocks: Vec<DecodedBlock>,
    pub scene: u8,
    pub tempo: u16,
    pub tuner_hz: Option<f32>,
    /// Selected block's effect id.
    pub selected: Option<u16>,
    pub frames: VecDeque<(Dir, Instant, Vec<u8>)>,
    pub last_error: Option<String>,
}

impl Default for AppState {
    fn default() -> Self {
        AppState {
            connection: ConnState::Disconnected("not connected".into()),
            preset: None,
            body: None,
            blocks: Vec::new(),
            scene: 0,
            tempo: 0,
            tuner_hz: None,
            selected: None,
            frames: VecDeque::new(),
            last_error: None,
        }
    }
}

impl AppState {
    pub fn apply(&mut self, ev: Event) {
        match ev {
            Event::Connected {
                port,
                model,
                firmware,
            } => {
                self.connection = ConnState::Connected {
                    port,
                    model,
                    firmware,
                };
                self.last_error = None;
            }
            // The last grid stays on screen so the layout survives a cable pull.
            Event::Disconnected(why) => {
                self.connection = ConnState::Disconnected(why);
                self.tuner_hz = None;
            }
            Event::Preset { number, name } => self.preset = Some((number, name)),
            Event::Grid { body, blocks } => {
                self.body = Some(body);
                self.blocks = blocks;
            }
            Event::Scene(s) => self.scene = s,
            Event::Tempo(t) => self.tempo = t,
            Event::TunerHz(hz) => self.tuner_hz = Some(hz),
            Event::ParamAck { .. } => {}
            Event::Error(e) => self.last_error = Some(e),
            Event::Frame { dir, at, bytes } => {
                if self.frames.len() == FRAME_CAP {
                    self.frames.pop_front();
                }
                self.frames.push_back((dir, at, bytes));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body() -> PresetBody {
        PresetBody {
            scene_names: vec![],
            grid: vec![],
            blocks: vec![],
        }
    }

    #[test]
    fn apply_grid_event_sets_body() {
        let mut s = AppState::default();
        s.apply(Event::Grid {
            body: body(),
            blocks: vec![],
        });
        assert!(s.body.is_some());
    }

    #[test]
    fn apply_disconnect_clears_connection_but_keeps_last_grid() {
        let mut s = AppState::default();
        s.apply(Event::Connected {
            port: "p".into(),
            model: 0x10,
            firmware: (33, 1),
        });
        s.apply(Event::Grid {
            body: body(),
            blocks: vec![],
        });
        s.apply(Event::Disconnected("gone".into()));
        assert_eq!(s.connection, ConnState::Disconnected("gone".into()));
        assert!(s.body.is_some());
    }

    #[test]
    fn frames_ring_buffer_caps_at_5000() {
        let mut s = AppState::default();
        for i in 0..5003u32 {
            s.apply(Event::Frame {
                dir: Dir::Rx,
                at: Instant::now(),
                bytes: i.to_le_bytes().to_vec(),
            });
        }
        assert_eq!(s.frames.len(), 5000);
        assert_eq!(s.frames[0].2, 3u32.to_le_bytes());
    }
}
