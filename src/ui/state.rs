//! UI-side mirror of the device, folded from worker `Event`s.

use crate::codec::block_params::DecodedBlock;
use crate::codec::body::PresetBody;
use crate::device::driver::PRESET_COUNT;
use crate::device::link::Dir;
use crate::device::worker::Event;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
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
    /// Output block levels in dB, `Event::Meters`: (effect id, left, right).
    pub meters: Vec<(u16, f32, f32)>,
    /// A NAM transfer is on its way to the unit.
    pub nam_sending: bool,
    /// The last NAM transfer: the unit's frames meanwhile (hex), or `Err` when it stopped.
    pub nam_sent: Option<Result<Vec<String>, ()>>,
    /// The selected NAM block's values (`Event::NamBlock`), and the block last asked for:
    /// `None` again after a re-read of the preset, so they are read anew.
    pub nam_block: Option<(u16, Vec<(u16, String)>)>,
    pub nam_asked: Option<u16>,
    /// The tuner window is open (and the unit's tuner page asked for).
    pub tuner_on: bool,
    /// Blocks whose params are stale until the next `Event::Grid` (a type change was sent).
    pub stale: BTreeSet<u16>,
    /// Selected block's effect id.
    pub selected: Option<u16>,
    /// Selected grid cell `(row, col)`, empty or not; the grid edit bar acts on it.
    pub selected_cell: Option<(u8, u8)>,
    /// Route mode: the plug a cable starts from (`grid::click_plug`).
    pub route: Option<super::grid::Plug>,
    /// The block palette replaces the block panel (a right click on the grid opens it).
    pub palette: bool,
    /// Foot controller mode and the layouts read for it.
    pub fc: super::fc::FcState,
    /// This app changed the edit buffer since the preset was loaded or saved.
    pub edited: bool,
    /// The save dialog, while open.
    pub save: Option<super::save::SaveDialog>,
    pub frames: VecDeque<(Dir, Instant, Vec<u8>)>,
    pub last_error: Option<String>,
    /// Raw per (eid, channel, pid) as last read from the device; only `Event::Grid` fills it.
    pub last_read: BTreeMap<(u16, Option<u8>, u16), u16>,
    /// `(blocks done, block count)` while the unit's definitions are being read.
    pub walk: Option<(usize, usize)>,
    /// An earlier walk of this firmware failed with this error, so none ran on this connect.
    pub walk_blocked: Option<String>,
    /// Stored preset names (index = preset number), once loaded on this connection.
    pub preset_names: Option<Vec<String>>,
    /// Names read so far while the name load runs.
    pub names_loading: Option<u16>,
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
            meters: Vec::new(),
            nam_sending: false,
            nam_sent: None,
            nam_block: None,
            nam_asked: None,
            tuner_on: false,
            stale: BTreeSet::new(),
            selected: None,
            selected_cell: None,
            route: None,
            palette: false,
            fc: Default::default(),
            edited: false,
            save: None,
            frames: VecDeque::new(),
            last_error: None,
            last_read: BTreeMap::new(),
            walk: None,
            walk_blocked: None,
            preset_names: None,
            names_loading: None,
        }
    }
}

impl AppState {
    /// Select a grid cell and the block in it, if any.
    pub fn select_cell(&mut self, row: u8, col: u8) {
        self.selected_cell = Some((row, col));
        self.selected = self.body.as_ref().and_then(|b| {
            b.grid
                .iter()
                .find(|g| (g.row, g.col) == (row, col) && !g.is_shunt)
                .map(|g| g.effect_id)
        });
    }

    /// Select a block and the cell it sits in.
    pub fn select_block(&mut self, eid: u16) {
        self.selected = Some(eid);
        self.selected_cell = self.body.as_ref().and_then(|b| {
            b.grid
                .iter()
                .find(|g| g.effect_id == eid)
                .map(|g| (g.row, g.col))
        });
    }

    /// Writes are only sent, and echoed locally, while connected.
    pub fn is_connected(&self) -> bool {
        matches!(self.connection, ConnState::Connected { .. })
    }

    /// Write controls are live only while connected and no definition walk runs: a write
    /// sent during the walk would only queue behind it and fire when it ends.
    pub fn can_write(&self) -> bool {
        self.is_connected() && self.walk.is_none()
    }

    /// Preset slots: the directory size from the name load, else `PRESET_COUNT`.
    pub fn preset_count(&self) -> u16 {
        match &self.preset_names {
            Some(n) if !n.is_empty() => u16::try_from(n.len()).unwrap_or(PRESET_COUNT),
            _ => PRESET_COUNT,
        }
    }

    /// Status-bar notice when no walk ran because an earlier one failed on this firmware.
    pub fn walk_blocked_notice(&self) -> Option<String> {
        let e = self.walk_blocked.as_ref()?;
        Some(format!(
            "Reading effect definitions failed earlier on this firmware: {e}"
        ))
    }

    /// The banner shown while the definition walk runs.
    pub fn walk_banner(&self) -> Option<String> {
        let (done, n) = self.walk?;
        let ConnState::Connected { firmware, .. } = &self.connection else {
            return None;
        };
        Some(format!(
            "Reading effect definitions from the unit (firmware {}.{:02}), block {}/{n} …",
            firmware.0,
            firmware.1,
            (done + 1).min(n)
        ))
    }

    /// A type change was sent: the block's params mean nothing until the re-read.
    pub fn type_sent(&mut self, eid: u16) {
        self.stale.insert(eid);
    }

    /// A preset switch was sent: every decoded block belongs to the old preset.
    pub fn preset_switch_sent(&mut self) {
        self.blocks.clear();
    }

    /// The tuner window closed: forget the last reading.
    pub fn tuner_closed(&mut self) {
        self.tuner_on = false;
        self.tuner_hz = None;
    }

    /// Optimistic local echo of a param write, so the knob does not snap back before a re-read.
    pub fn set_param_local(
        &mut self,
        eid: u16,
        ch: Option<u8>,
        pid: u16,
        raw: u16,
        value: Option<f64>,
    ) {
        if !self.is_connected() {
            return; // nothing was sent
        }
        if let Some(p) = self
            .blocks
            .iter_mut()
            .filter(|b| b.effect_id == eid && b.channel == ch)
            .flat_map(|b| b.params.iter_mut())
            .find(|p| p.param_id == pid)
        {
            p.raw = raw;
            if value.is_some() {
                p.value = value;
            }
        }
    }

    /// Double-click reset target: the raw last read from the device.
    pub fn reset_target(&self, eid: u16, ch: Option<u8>, pid: u16) -> Option<u16> {
        self.last_read.get(&(eid, ch, pid)).copied()
    }

    /// The bypass state a toggle of `eid` asks for in the current scene (a double-click on
    /// the grid, or Space); `None` when the block is unknown or nothing may be written.
    pub fn toggled_bypass(&self, eid: u16) -> Option<bool> {
        let b = self.body.as_ref()?.blocks.iter();
        let now = b
            .filter(|b| b.effect_id == eid)
            .find_map(|b| b.scene_bypass.get(usize::from(self.scene)).copied())?;
        self.can_write().then_some(!now)
    }

    pub fn set_bypass_local(&mut self, eid: u16, bypassed: bool) {
        if !self.is_connected() {
            return;
        }
        let scene = usize::from(self.scene);
        if let Some(v) = self.scene_field(eid, |b| &mut b.scene_bypass, scene) {
            *v = bypassed;
        }
    }

    pub fn set_channel_local(&mut self, eid: u16, ch: u8) {
        if !self.is_connected() {
            return;
        }
        let scene = usize::from(self.scene);
        if let Some(v) = self.scene_field(eid, |b| &mut b.scene_channels, scene) {
            *v = (b'A' + ch) as char;
        }
    }

    fn scene_field<T>(
        &mut self,
        eid: u16,
        f: fn(&mut crate::codec::body::Block) -> &mut Vec<T>,
        scene: usize,
    ) -> Option<&mut T> {
        let b = self
            .body
            .as_mut()?
            .blocks
            .iter_mut()
            .find(|b| b.effect_id == eid)?;
        f(b).get_mut(scene)
    }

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
                self.walk = None;
                self.walk_blocked = None;
                self.preset_names = None; // another unit, maybe: reloaded after the grid
                self.names_loading = None;
            }
            // The last grid stays on screen so the layout survives a cable pull.
            Event::Disconnected(why) => {
                self.meters.clear();
                self.nam_sending = false;
                self.nam_block = None;
                self.nam_asked = None;
                self.connection = ConnState::Disconnected(why);
                self.tuner_closed(); // the worker dropped it
                self.walk = None;
                self.walk_blocked = None;
                self.names_loading = None;
                self.fc.loading = false;
                self.edited = false;
            }
            Event::Edited(e) => self.edited = e,
            Event::FcShown(shown) => {
                if let Some(c) = self.fc.config.as_mut() {
                    c.shown = shown;
                }
            }
            Event::Fc(cfg) => {
                self.fc.loading = false;
                if let Some(c) = cfg {
                    // The first read opens on the layout the FC shows.
                    if self.fc.config.is_none()
                        && let Some(sh) = &c.shown
                    {
                        self.fc.layout = sh.layout;
                    }
                    self.fc.config = Some(*c);
                }
            }
            Event::Preset { number, name } => self.preset = Some((number, name)),
            Event::Grid { body, blocks } => {
                self.nam_asked = None; // the preset may now hold another model
                // Outputs gone from the grid stop being metered.
                self.meters
                    .retain(|m| body.grid.iter().any(|c| c.effect_id == m.0));
                self.last_read = blocks
                    .iter()
                    .flat_map(|b| {
                        b.params
                            .iter()
                            .map(|p| ((b.effect_id, b.channel, p.param_id), p.raw))
                    })
                    .collect();
                self.body = Some(body);
                self.blocks = blocks;
                self.stale.clear();
            }
            Event::Scene(s) => self.scene = s,
            Event::Tempo(t) => self.tempo = t,
            Event::TunerHz(hz) => self.tuner_hz = Some(hz),
            Event::Meters(m) => self.meters = m,
            Event::NamBlock { eid, texts } => self.nam_block = Some((eid, texts)),
            Event::NamSent(r) => {
                self.nam_asked = None; // an audition or install may change what it holds
                self.nam_sending = false;
                self.nam_sent = Some(r);
            }
            Event::ParamAck { .. } => {}
            Event::Error(e) => {
                // The load runs alone on the worker, so an error during it is its failure.
                self.names_loading = None;
                self.last_error = Some(e);
            }
            Event::PresetNamesProgress(n) => self.names_loading = Some(n),
            Event::PresetNames(names) => {
                self.names_loading = None;
                self.preset_names = Some(names);
            }
            Event::WalkProgress { index, count, .. } => {
                self.walk = Some((index, count));
                self.walk_blocked = None;
            }
            Event::WalkBlocked(e) => self.walk_blocked = Some(e),
            Event::CatalogReady { walked, .. } => {
                // The shown blocks were decoded with the old catalog: a drag would map an old
                // value through a new range. Read-only until the re-read's Grid lands.
                self.stale.extend(self.blocks.iter().map(|b| b.effect_id));
                if walked {
                    self.walk = None;
                }
            }
            Event::WalkFailed(e) => {
                self.walk = None;
                self.last_error = Some(e);
            }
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

    fn connected() -> AppState {
        let mut s = AppState::default();
        s.apply(Event::Connected {
            port: "p".into(),
            model: 0x10,
            firmware: (33, 1),
        });
        s
    }

    fn amp_body() -> PresetBody {
        let mut b = body();
        b.blocks.push(crate::codec::body::Block {
            block: "Amp".into(),
            effect_id: 58,
            type_id: None,
            type_name: None,
            scene_channels: vec!['A'; 8],
            scene_bypass: vec![false; 8],
        });
        b
    }

    #[test]
    fn no_local_echo_while_disconnected() {
        let mut s = AppState {
            body: Some(amp_body()),
            ..Default::default()
        };
        s.set_bypass_local(58, true);
        s.set_channel_local(58, 3);
        let b = &s.body.as_ref().unwrap().blocks[0];
        assert!(!b.scene_bypass[0]);
        assert_eq!(b.scene_channels[0], 'A');
    }

    #[test]
    fn type_change_is_stale_until_the_next_grid() {
        let mut s = connected();
        s.type_sent(66);
        assert!(s.stale.contains(&66));
        s.apply(Event::Grid {
            body: body(),
            blocks: vec![],
        });
        assert!(s.stale.is_empty());
    }

    #[test]
    fn disconnect_closes_the_tuner() {
        let mut s = connected();
        s.tuner_on = true;
        s.apply(Event::TunerHz(440.0));
        s.apply(Event::Disconnected("gone".into()));
        assert!(!s.tuner_on);
        assert_eq!(s.tuner_hz, None);
    }

    #[test]
    fn a_bypass_toggle_flips_the_current_scene_only_when_it_can_be_written() {
        let mut s = connected();
        s.body = Some(amp_body());
        s.scene = 2;
        assert_eq!(s.toggled_bypass(58), Some(true));
        s.set_bypass_local(58, true);
        assert_eq!(s.toggled_bypass(58), Some(false));
        s.scene = 0; // the other scenes keep their own state
        assert_eq!(s.toggled_bypass(58), Some(true));
        assert_eq!(s.toggled_bypass(62), None); // not in the preset
        s.walk = Some((1, 10));
        assert_eq!(s.toggled_bypass(58), None); // nothing is written during a walk
        let offline = AppState {
            body: Some(amp_body()),
            ..Default::default()
        };
        assert_eq!(offline.toggled_bypass(58), None);
    }

    #[test]
    fn local_echo_updates_bypass_and_channel_for_current_scene() {
        let mut s = connected();
        s.body = Some(amp_body());
        s.scene = 2;
        s.set_bypass_local(58, true);
        s.set_channel_local(58, 3);
        let b = &s.body.as_ref().unwrap().blocks[0];
        assert_eq!(
            b.scene_bypass,
            [false, false, true, false, false, false, false, false]
        );
        assert_eq!(b.scene_channels[2], 'D');
        assert_eq!(b.scene_channels[1], 'A');
    }

    #[test]
    fn reset_target_survives_local_edits() {
        use crate::codec::block_params::{DecodedBlock, DecodedParam};
        let blk = |raw| DecodedBlock {
            effect_id: 58,
            family: "DISTORT".into(),
            slug: "amp".into(),
            instance: 1,
            channel: Some(0),
            type_name: None,
            params: vec![DecodedParam {
                param_id: 3,
                name: "X".into(),
                label: "X".into(),
                kind: None,
                raw,
                value: None,
                unit: None,
                enum_label: None,
            }],
        };
        let mut s = connected();
        s.apply(Event::Grid {
            body: body(),
            blocks: vec![blk(1000)],
        });
        s.set_param_local(58, Some(0), 3, 5000, None);
        assert_eq!(s.blocks[0].params[0].raw, 5000);
        assert_eq!(s.reset_target(58, Some(0), 3), Some(1000));
        s.apply(Event::Grid {
            body: body(),
            blocks: vec![blk(2000)],
        });
        assert_eq!(s.reset_target(58, Some(0), 3), Some(2000));
        assert_eq!(s.reset_target(58, Some(0), 4), None);
    }

    #[test]
    fn catalog_swap_holds_blocks_read_only_until_the_grid() {
        use crate::codec::block_params::DecodedBlock;
        let blk = DecodedBlock {
            effect_id: 66,
            family: "REVERB".into(),
            slug: "reverb".into(),
            instance: 1,
            channel: None,
            type_name: None,
            params: vec![],
        };
        for walked in [false, true] {
            let mut s = connected();
            s.apply(Event::Grid {
                body: body(),
                blocks: vec![blk.clone()],
            });
            s.apply(Event::CatalogReady {
                firmware: (33, 1),
                walked,
            });
            assert!(s.stale.contains(&66), "walked: {walked}");
            s.apply(Event::Grid {
                body: body(),
                blocks: vec![blk.clone()],
            });
            assert!(s.stale.is_empty());
        }
    }

    #[test]
    fn writes_are_gated_on_connection_and_walk() {
        let mut s = AppState::default();
        assert!(!s.can_write(), "disconnected");
        s = connected();
        assert!(s.can_write());
        s.apply(Event::WalkProgress {
            index: 0,
            count: 166,
            records: 0,
        });
        assert!(!s.can_write(), "walking");
        s.apply(Event::CatalogReady {
            firmware: (33, 1),
            walked: true,
        });
        assert!(s.can_write());
    }

    #[test]
    fn walk_blocked_until_a_retry_starts() {
        let mut s = connected();
        s.apply(Event::WalkBlocked("no reply at block 58 param 3".into()));
        assert_eq!(
            s.walk_blocked_notice().as_deref(),
            Some(
                "Reading effect definitions failed earlier on this firmware: no reply at block 58 param 3"
            )
        );
        s.apply(Event::WalkProgress {
            index: 0,
            count: 166,
            records: 0,
        });
        assert_eq!(s.walk_blocked_notice(), None);
        s.apply(Event::WalkBlocked("x".into()));
        s.apply(Event::Disconnected("gone".into()));
        assert_eq!(s.walk_blocked_notice(), None);
    }

    #[test]
    fn walk_banner_tracks_progress() {
        let mut s = AppState::default();
        s.apply(Event::Connected {
            port: "p".into(),
            model: 0x10,
            firmware: (33, 2),
        });
        assert_eq!(s.walk_banner(), None);
        s.apply(Event::WalkProgress {
            index: 0,
            count: 166,
            records: 0,
        });
        assert_eq!(
            s.walk_banner().unwrap(),
            "Reading effect definitions from the unit (firmware 33.02), block 1/166 …"
        );
        s.apply(Event::WalkProgress {
            index: 166,
            count: 166,
            records: 3000,
        });
        assert!(s.walk_banner().unwrap().ends_with("block 166/166 …"));
        s.apply(Event::CatalogReady {
            firmware: (33, 2),
            walked: false,
        });
        assert!(
            s.walk.is_some(),
            "the fallback notice does not end the walk"
        );
        s.apply(Event::WalkFailed("unit stopped answering".into()));
        assert_eq!(s.walk_banner(), None);
        assert_eq!(s.last_error.as_deref(), Some("unit stopped answering"));
        s.apply(Event::WalkProgress {
            index: 3,
            count: 166,
            records: 9,
        });
        s.apply(Event::CatalogReady {
            firmware: (33, 2),
            walked: true,
        });
        assert_eq!(s.walk, None);
    }

    #[test]
    fn preset_count_follows_the_directory() {
        let mut s = connected();
        assert_eq!(s.preset_count(), PRESET_COUNT);
        s.apply(Event::PresetNamesProgress(0));
        assert_eq!(s.names_loading, Some(0));
        s.apply(Event::PresetNames(vec!["A".into(); 512]));
        assert_eq!((s.preset_count(), s.names_loading), (512, None));
        s.apply(Event::PresetNamesProgress(64));
        s.apply(Event::Error("no reply to preset name query".into()));
        assert_eq!(s.names_loading, None);
        assert_eq!(s.preset_count(), 512, "a failed reload keeps the last list");
        s.apply(Event::Connected {
            port: "p".into(),
            model: 0x10,
            firmware: (33, 2),
        });
        assert_eq!(s.preset_count(), PRESET_COUNT);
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
