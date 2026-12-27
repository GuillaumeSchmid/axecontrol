//! Axe-Fx III driver over a `Link`.
//! Ported from ForgeFX v0.9.0-beta server/src/drivers/gen3.ts (`presetRef`, `#dumpFrames`,
//! `grid`, `setParam`, `setType`, `setBypass`, `setChannel`, tempo, scene, preset ops)
//! and drivers/registryCore.ts (identify, firmware, tuner poll timings).

use super::link::{Dir, Link, LinkError, Request, request};
use super::walk::{self, WalkError, WalkPlan, WalkProgress, WalkRecord, WalkTiming};
use crate::calibration::Calibration;
use crate::catalog::Catalog;
use crate::codec::block_params::{DecodedBlock, read_block_params, type_param_for};
use crate::codec::body::{PresetBody, decode_body};
use crate::codec::{DecodeError, axe3, preset, sysex};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// USB link timings (gen3.ts / registryCore.ts).
const IDENTIFY_TIMEOUT: Duration = Duration::from_millis(1500);
const IDENTIFY_QUIET: Duration = Duration::from_millis(60);
const FIRMWARE_TIMEOUT: Duration = Duration::from_millis(800);
const QUERY_TIMEOUT: Duration = Duration::from_millis(1200);
/// A save took 0.6 s on the owner's unit; leave room for a slower flash write.
const STORE_TIMEOUT: Duration = Duration::from_secs(3);
const TUNER_TIMEOUT: Duration = Duration::from_millis(300);
const DUMP_TIMEOUT: Duration = Duration::from_millis(5000);
const DUMP_QUIET: Duration = Duration::from_millis(180);
const DUMP_ATTEMPTS: usize = 3;
/// Between the frames of a NAM transfer, listening for whatever the unit answers.
/// ponytail: guessed. Axe-Edit hands the 130 frames to its MIDI layer, which paces them
/// (`SysExMultiMsgTimer`, interval unknown); tune once a capture shows the real gap.
const NAM_GAP: Duration = Duration::from_millis(30);
const NAM_TAIL: Duration = Duration::from_secs(1);

/// Preset slots. Upstream gen3.ts says 1024, but on the owner's Axe-Fx III (fw 33.02) the preset
/// directory (fn 0x01 sub 0x2A) answers indexes 0..=511 and status 0x05 from 512 on, and Axe-Edit III
/// reads 512 names: 512 is what this unit has. The name load reads at most this many (a
/// smaller directory ends it early on its first non-zero status).
pub const PRESET_COUNT: u16 = 512;
const SCENES: u8 = 8;
/// axe-fx-iii/ranges.generated.ts CONTROLLERS_TEMPO displayMin/displayMax.
const TEMPO_BPM: std::ops::RangeInclusive<u16> = 24..=250;
/// gen3.ts `EDIT_BUFFER_HEADERS`: header numbers naming the edit buffer (0x3FFF, and `7F 00`).
const EDIT_BUFFER_HEADERS: [u16; 2] = [axe3::EDIT_BUFFER, 0x3f80];

const FN_PRESET_HEADER: u8 = 0x77;
const FN_PRESET_CHUNK: u8 = 0x78;
const FN_PRESET_FOOTER: u8 = 0x79;

#[derive(Debug, thiserror::Error)]
pub enum DriverError {
    #[error(transparent)]
    Link(#[from] LinkError),
    #[error("no reply to {0}")]
    Timeout(&'static str),
    #[error("preset dump incomplete after {DUMP_ATTEMPTS} attempts")]
    IncompleteDump,
    #[error("the edit buffer holds an empty patch")]
    EmptyPatch,
    #[error("decode: {0}")]
    Decode(#[from] DecodeError),
    #[error("param {pid} of effect {eid} is not writable")]
    NotWritable { eid: u16, pid: u16 },
    #[error("not an Axe-Fx III (model {0:#04x})")]
    WrongDevice(u8),
    #[error("invalid argument: {0}")]
    InvalidArgument(&'static str),
    #[error("grid edit stopped: {0}")]
    GridRefused(&'static str),
    #[error("preset not saved: {0}")]
    SaveRefused(&'static str),
}

pub type Result<T> = std::result::Result<T, DriverError>;

fn is_frame_of(f: &[u8], func: u8) -> bool {
    f.len() > 6 && f[..4] == [0xf0, 0x00, 0x01, 0x74] && f[4] == axe3::MODEL && f[5] == func
}

/// Preset number a 0x77 header names (bytes 6-7, MSB-first septets); `None` if too short.
fn header_number(f: &[u8]) -> Option<u16> {
    let (hi, lo) = (f.get(6)?, f.get(7)?);
    Some((u16::from(hi & 0x7f) << 7) | u16::from(lo & 0x7f))
}

/// gen3.ts `wholeDumps`: each wanted 0x77 header through the next 0x79, dump frames only.
fn whole_dumps(frames: &[Vec<u8>], want: impl Fn(&[u8]) -> bool) -> Vec<Vec<Vec<u8>>> {
    let is_dump = |f: &[u8]| (FN_PRESET_HEADER..=FN_PRESET_FOOTER).any(|func| is_frame_of(f, func));
    let mut out = Vec::new();
    let mut start = None;
    for (i, f) in frames.iter().enumerate() {
        if is_frame_of(f, FN_PRESET_HEADER) {
            start = want(f).then_some(i);
        } else if let (Some(s), true) = (start, is_frame_of(f, FN_PRESET_FOOTER)) {
            out.push(
                frames[s..=i]
                    .iter()
                    .filter(|f| is_dump(f))
                    .cloned()
                    .collect(),
            );
            start = None;
        }
    }
    out
}

fn names_edit_buffer(h: &[u8]) -> bool {
    header_number(h).is_some_and(|n| EDIT_BUFFER_HEADERS.contains(&n))
}

/// Grid cells holding a real block (not a shunt).
fn placed(body: &PresetBody) -> BTreeSet<u16> {
    body.grid
        .iter()
        .filter(|c| !c.is_shunt && c.effect_id > 0)
        .map(|c| c.effect_id)
        .collect()
}

fn check(ok: bool, what: &'static str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(DriverError::InvalidArgument(what))
    }
}

const GRID_ROWS: u8 = 6;
const GRID_CELLS: u8 = 6 * 14;

/// One grid edit on the edit buffer, sent only for a user action. A cell is col * 6 + row,
/// the order of the preset body and of the unit's layout blob.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridEdit {
    /// Move the block in `cell` one row up or down; the unit keeps its cables.
    Move { cell: u8, down: bool },
    /// Cable into `to` from `from`, a cell of the previous column.
    Link { from: u8, to: u8, connect: bool },
    /// Place a block of `type_id` (`axe3::BLOCK_TYPES`, or `BLOCK_TYPE_SHUNT`) in `cell`:
    /// instance `eid` (the caller checks that the preset does not use it), else the unit's
    /// first free one. Axe-Edit III asks for the free one first either way.
    Insert {
        cell: u8,
        type_id: u8,
        eid: Option<u16>,
    },
    /// Clear `cell` and its cables.
    Remove { cell: u8 },
    /// Swap the contents of cells `from` (holding effect `eid`) and `to`, which must not be
    /// empty: a swap into an empty cell was never seen. The cables stay with the cells.
    Swap { eid: u16, from: u8, to: u8 },
}

/// Sees every TX and RX frame (capture).
pub type Tap = Box<dyn FnMut(Dir, &[u8]) + Send>;

pub struct Axe3Driver {
    link: Box<dyn Link>,
    cat: &'static Catalog,
    calibration: Calibration,
    tap: Option<Tap>,
    /// Set when any received frame (stale, collected, or idle) was a state broadcast.
    saw_broadcast: bool,
}

impl Axe3Driver {
    pub fn new(link: Box<dyn Link>, cat: &'static Catalog, calibration: Calibration) -> Self {
        Axe3Driver {
            link,
            cat,
            calibration,
            tap: None,
            saw_broadcast: false,
        }
    }

    /// Decode with `cat` from now on (the catalog walked from, or cached for, this firmware).
    pub fn set_catalog(&mut self, cat: &'static Catalog) {
        self.cat = cat;
    }

    /// Run the definition walk over this link. The tap sees every frame; `before_send` runs
    /// before each query goes out (the worker reads its commands there, so a cancel lands
    /// between queries).
    pub fn walk_definitions(
        &mut self,
        plan: &WalkPlan,
        progress: &mut dyn FnMut(&WalkProgress),
        cancel: &AtomicBool,
        timing: WalkTiming,
        before_send: &mut (dyn FnMut() + Send),
    ) -> std::result::Result<Vec<WalkRecord>, WalkError> {
        struct Tapped<'a> {
            link: &'a mut dyn Link,
            tap: Option<&'a mut Tap>,
            before_send: &'a mut (dyn FnMut() + Send),
            saw_broadcast: bool,
        }
        impl Link for Tapped<'_> {
            fn send(&mut self, frame: &[u8]) -> std::result::Result<(), LinkError> {
                (self.before_send)();
                if let Some(t) = self.tap.as_mut() {
                    t(Dir::Tx, frame);
                }
                self.link.send(frame)
            }
            fn recv(
                &mut self,
                timeout: Duration,
            ) -> std::result::Result<Option<Vec<u8>>, LinkError> {
                let f = self.link.recv(timeout)?;
                if let Some(f) = f.as_ref() {
                    self.saw_broadcast |= axe3::is_state_broadcast(f);
                    if let Some(t) = self.tap.as_mut() {
                        t(Dir::Rx, f);
                    }
                }
                Ok(f)
            }
        }
        let mut link = Tapped {
            link: self.link.as_mut(),
            tap: self.tap.as_mut(),
            before_send,
            saw_broadcast: false,
        };
        let out = walk::walk(&mut link, plan, progress, cancel, timing);
        self.saw_broadcast |= link.saw_broadcast;
        out
    }

    pub fn set_calibration(&mut self, calibration: Calibration) {
        self.calibration = calibration;
    }

    /// True once if a state broadcast was received since the last call, even one a request
    /// dropped or collected.
    pub fn take_broadcast(&mut self) -> bool {
        std::mem::take(&mut self.saw_broadcast)
    }

    /// Install (or remove) the capture hook; it sees every frame sent and received.
    pub fn set_tap(&mut self, tap: Option<Tap>) {
        self.tap = tap;
    }

    /// Read one unsolicited frame while no request is running (state broadcasts, link death).
    /// The tap sees it as Rx.
    pub fn recv_idle(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>> {
        let f = self.link.recv(timeout)?;
        self.saw_broadcast |= f.as_deref().is_some_and(axe3::is_state_broadcast);
        if let (Some(t), Some(f)) = (self.tap.as_mut(), f.as_ref()) {
            t(Dir::Rx, f);
        }
        Ok(f)
    }

    fn ask(
        &mut self,
        frame: &[u8],
        timeout: Duration,
        quiet: Option<Duration>,
        done: &dyn Fn(&[Vec<u8>]) -> bool,
    ) -> Result<Vec<Vec<u8>>> {
        let r = Request {
            frame,
            timeout,
            quiet,
            done,
        };
        let mut seen = false;
        let mut user = self.tap.as_mut();
        let mut tap = |d: Dir, f: &[u8]| {
            seen |= d == Dir::Rx && axe3::is_state_broadcast(f);
            if let Some(t) = user.as_mut() {
                t(d, f)
            }
        };
        let out = request(self.link.as_mut(), r, &mut tap);
        self.saw_broadcast |= seen;
        Ok(out?)
    }

    /// A single-frame query: the first reply `parse` accepts.
    fn query<T>(
        &mut self,
        frame: &[u8],
        timeout: Duration,
        what: &'static str,
        parse: impl Fn(&[u8]) -> Option<T>,
    ) -> Result<T> {
        let frames = self.ask(frame, timeout, None, &|fs| {
            fs.last().is_some_and(|f| parse(f).is_some())
        })?;
        frames
            .iter()
            .find_map(|f| parse(f))
            .ok_or(DriverError::Timeout(what))
    }

    /// Fire-and-forget: the device answers an accepted write with silence.
    // ponytail: refusals (0x64) are not watched (upstream `#write`); add when the UI must report them.
    fn send(&mut self, frame: &[u8]) -> Result<()> {
        if let Some(t) = self.tap.as_mut() {
            t(Dir::Tx, frame);
        }
        Ok(self.link.send(frame)?)
    }

    /// Sends a NAM model transfer (`codec::nam::transfer`: 'T', 128 'U', 'V'), paced by
    /// `NAM_GAP`, and returns every frame the unit sent meanwhile. The frames are checked
    /// first (checksums, 16,384 words, footer XOR): a broken transfer is never sent.
    pub fn send_nam(&mut self, frames: &[Vec<u8>]) -> Result<Vec<Vec<u8>>> {
        let refs: Vec<&[u8]> = frames.iter().map(Vec::as_slice).collect();
        if crate::codec::nam::parse_transfer(&refs).is_none() {
            return Err(DriverError::InvalidArgument("not a whole NAM transfer"));
        }
        let mut replies = Vec::new();
        for f in frames {
            self.send(f)?;
            self.listen(NAM_GAP, &mut replies)?;
        }
        self.listen(NAM_TAIL, &mut replies)?;
        Ok(replies)
    }

    /// Every frame received until `gap` passes without one.
    fn listen(&mut self, gap: Duration, out: &mut Vec<Vec<u8>>) -> Result<()> {
        while let Some(f) = self.link.recv(gap)? {
            if let Some(t) = self.tap.as_mut() {
                t(Dir::Rx, &f);
            }
            self.saw_broadcast |= axe3::is_state_broadcast(&f);
            out.push(f);
        }
        Ok(())
    }

    /// `(model, (major, minor))`. Falls back to the firmware reply's model byte when the
    /// unit ignores the identify broadcast (registryCore.ts notes USB III units may).
    pub fn identify(&mut self) -> Result<(u8, (u8, u8))> {
        let id = self.ask(
            &sysex::build_identify_broadcast(),
            IDENTIFY_TIMEOUT,
            Some(IDENTIFY_QUIET),
            &|fs| fs.iter().any(|f| sysex::parse_identify_reply(f).is_some()),
        )?;
        let model = id.iter().find_map(|f| sysex::parse_identify_reply(f));
        if let Some(m) = model.filter(|&m| m != axe3::MODEL) {
            return Err(DriverError::WrongDevice(m));
        }
        let fw = self.query(
            &sysex::build_firmware_query(axe3::MODEL),
            FIRMWARE_TIMEOUT,
            "firmware query",
            |f| {
                (sysex::parse_identify(f) == Some(axe3::MODEL))
                    .then(|| sysex::parse_firmware(f))
                    .flatten()
                    .filter(|&(major, _)| major > 0) // major 0 is no real version
            },
        )?;
        Ok((axe3::MODEL, fw))
    }

    /// Current preset number and name.
    pub fn preset_ref(&mut self) -> Result<(u16, String)> {
        self.query(
            &axe3::build_query_patch_name(),
            QUERY_TIMEOUT,
            "patch name query",
            axe3::parse_patch_name,
        )
    }

    /// gen3.ts `#dumpFrames(EDIT_BUFFER)`: one whole 0x77..0x79 dump of the edit buffer,
    /// re-read up to 3 times when it arrives incomplete. Header policy for 0x10 edit-buffer
    /// reads is 'prefer': a dump naming the edit buffer completes at once; otherwise the
    /// last whole dump is used after the quiet gap. Returns the frames and the raw patch body.
    /// After the last attempt: `IncompleteDump` (no whole dump, or CRC failed), or
    /// `Decode(e)` when that attempt's dump failed to decode. An all-zero patch is
    /// `EmptyPatch`, returned at once (re-reading won't change it).
    // ponytail: upstream's per-connection learning (named current slot, 'prefer' turning
    // 'strict') is skipped; it only shortens the wait. Add with a session struct if needed.
    pub fn dump(&mut self) -> Result<(Vec<Vec<u8>>, Vec<u8>)> {
        let req = axe3::build_request_preset_dump(axe3::EDIT_BUFFER);
        let mut last_err = DriverError::IncompleteDump;
        for _ in 0..DUMP_ATTEMPTS {
            let frames = self.ask(&req, DUMP_TIMEOUT, Some(DUMP_QUIET), &|fs| {
                !whole_dumps(fs, names_edit_buffer).is_empty()
            })?;
            let whole = whole_dumps(&frames, names_edit_buffer)
                .into_iter()
                .next()
                .or_else(|| whole_dumps(&frames, |_| true).pop());
            let Some(whole) = whole.filter(|w| w.iter().any(|f| f[5] == FN_PRESET_CHUNK)) else {
                last_err = DriverError::IncompleteDump;
                continue;
            };
            let raw = preset::parse_preset_dump(&whole.concat(), axe3::MODEL)
                .and_then(|d| preset::decode_raw_patch(&d.chunks));
            match raw {
                Ok(p) if p.crc_valid => return Ok((whole, p.body)),
                Ok(p) if p.empty => return Err(DriverError::EmptyPatch),
                Ok(_) => last_err = DriverError::IncompleteDump, // CRC failed: a dropped chunk
                Err(e) => last_err = DriverError::Decode(e),
            }
        }
        Err(last_err)
    }

    /// Edit-buffer grid and its blocks' current values (selectors included).
    pub fn grid(&mut self) -> Result<(PresetBody, Vec<DecodedBlock>)> {
        let (_, raw) = self.dump()?;
        let body = decode_body(&raw, self.cat)?;
        let blocks = read_block_params(&raw, &placed(&body), self.cat);
        Ok((body, blocks))
    }

    pub fn set_param(&mut self, eid: u16, pid: u16, value: u16) -> Result<()> {
        if !self.cat.is_writable(eid, pid, &self.calibration) {
            return Err(DriverError::NotWritable { eid, pid });
        }
        self.send(&axe3::build_set_param(eid, pid, value))
    }

    /// Block model/type: a discrete write to the family's type selector.
    pub fn set_type(&mut self, eid: u16, value: u16) -> Result<()> {
        let (fam, _) = self
            .cat
            .family_for_effect(eid)
            .ok_or(DriverError::InvalidArgument("unknown effect id"))?;
        let pid = type_param_for(&self.cat.block_param_model.tables, &fam.family)
            .ok_or(DriverError::InvalidArgument("family has no type selector"))?;
        self.set_param(eid, pid, value)
    }

    /// NAM blocks have no catalog family but take the same bypass message as every block.
    pub fn set_bypass(&mut self, eid: u16, bypassed: bool) -> Result<()> {
        check(
            self.cat.family_for_effect(eid).is_some() || axe3::NAM_EIDS.contains(&eid),
            "unknown effect id",
        )?;
        self.send(&axe3::build_set_bypass(eid, bypassed))
    }

    /// `ch` 0..=3 = A..D.
    pub fn set_channel(&mut self, eid: u16, ch: u8) -> Result<()> {
        check(
            self.cat.family_for_effect(eid).is_some(),
            "unknown effect id",
        )?;
        check(ch < 4, "channel out of range 0..=3")?;
        self.send(&axe3::build_set_channel(eid, ch))
    }

    pub fn get_scene(&mut self) -> Result<u8> {
        self.query(
            &axe3::build_get_scene(),
            QUERY_TIMEOUT,
            "scene query",
            axe3::parse_scene,
        )
    }

    pub fn set_scene(&mut self, idx: u8) -> Result<()> {
        check(idx < SCENES, "scene out of range 0..=7")?;
        self.send(&axe3::build_set_scene(idx))
    }

    pub fn set_scene_name(&mut self, idx: u8, name: &str) -> Result<()> {
        check(idx < SCENES, "scene out of range 0..=7")?;
        self.send(&axe3::build_set_scene_name(idx, name))
    }

    pub fn select_preset(&mut self, n: u16) -> Result<()> {
        check(n < PRESET_COUNT, "preset out of range 0..=511")?;
        self.send(&axe3::build_switch_preset(n))
    }

    /// Stored preset names from index 0 until the first non-zero status (past the end of the
    /// directory) or `max`. Read-only: only directory queries go out. `progress` gets the
    /// count read so far before each query. The first unanswered query aborts the load.
    pub fn preset_names(&mut self, max: u16, progress: &mut dyn FnMut(u16)) -> Result<Vec<String>> {
        let mut names = Vec::new();
        for i in 0..max {
            progress(i);
            // ponytail: fw 33.02 echoes c=0, so a reply is paired with its request by order
            // only; the check below catches a shifted list at one slot, not every shift.
            match self.query(
                &axe3::build_query_preset_name(i),
                QUERY_TIMEOUT,
                "preset name query",
                axe3::parse_preset_name,
            )? {
                Ok((_, name)) => names.push(name),
                Err(_) => break,
            }
        }
        // A shifted list shows the patch name at a neighbour of the current slot. A name
        // matching no slot is an unsaved rename in the edit buffer: accepted.
        let (n, patch) = self.preset_ref()?;
        let n = usize::from(n);
        if names.get(n).is_some_and(|d| *d != patch)
            && [n.checked_sub(1), n.checked_add(1)]
                .into_iter()
                .flatten()
                .any(|i| names.get(i) == Some(&patch))
        {
            return Err(DriverError::InvalidArgument("preset names out of step"));
        }
        Ok(names)
    }

    pub fn set_preset_name(&mut self, name: &str) -> Result<()> {
        self.send(&axe3::build_set_preset_name(name))
    }

    pub fn get_tempo(&mut self) -> Result<u16> {
        self.query(
            &axe3::build_get_tempo(),
            QUERY_TIMEOUT,
            "tempo query",
            axe3::parse_tempo,
        )
    }

    pub fn set_tempo(&mut self, bpm: u16) -> Result<()> {
        check(TEMPO_BPM.contains(&bpm), "tempo out of range 24..=250")?;
        self.send(&axe3::build_set_tempo(bpm))
    }

    pub fn tap_tempo(&mut self) -> Result<()> {
        self.send(&axe3::build_tempo_tap())
    }

    /// One grid request and its reply `c`. Public for `examples/grid_check.rs`, which probes
    /// frames the app does not send yet.
    pub fn grid_ask(&mut self, frame: &[u8], sub: u8, what: &'static str) -> Result<u32> {
        self.query(frame, QUERY_TIMEOUT, what, |f| {
            axe3::parse_grid_reply(f, sub)
        })
    }

    /// Does effect `eid` belong to block type `type_id`?
    fn is_of_type(&self, eid: u16, type_id: u8) -> bool {
        if type_id == axe3::BLOCK_TYPE_SHUNT {
            return eid >= axe3::FIRST_SHUNT_ID;
        }
        if type_id == axe3::BLOCK_TYPE_NAM {
            return axe3::NAM_EIDS.contains(&eid);
        }
        let family = |e| self.cat.family_for_effect(e).map(|(f, _)| f.family.clone());
        axe3::BLOCK_TYPES
            .iter()
            .find(|&&(t, _)| t == type_id)
            .is_some_and(|&(_, first)| {
                eid >= first && family(eid).is_some_and(|f| Some(f) == family(first))
            })
    }

    /// Axe-Edit III's sequence (assets/grid.mon.pcap): select the cell, wait for the echo,
    /// then the action. Each step waits for its reply and the first missing or wrong reply
    /// stops the edit. A cable carries both cells, so it is sent without a select.
    pub fn grid_edit(&mut self, e: GridEdit) -> Result<()> {
        let cell = match e {
            GridEdit::Move { cell, .. }
            | GridEdit::Insert { cell, .. }
            | GridEdit::Remove { cell } => cell,
            GridEdit::Link { to, .. } | GridEdit::Swap { to, .. } => to,
        };
        check(cell < GRID_CELLS, "cell out of range 0..84")?;
        match e {
            GridEdit::Move { down, .. } => {
                let row = cell % GRID_ROWS;
                check(
                    if down { row + 1 < GRID_ROWS } else { row > 0 },
                    "move off the grid",
                )?
            }
            GridEdit::Link { from, to, .. } => check(
                to >= GRID_ROWS && from / GRID_ROWS + 1 == to / GRID_ROWS,
                "a cable joins neighbouring columns",
            )?,
            GridEdit::Insert { type_id, .. } => check(
                type_id == axe3::BLOCK_TYPE_SHUNT
                    || axe3::BLOCK_TYPES.iter().any(|&(t, _)| t == type_id),
                "unknown block type",
            )?,
            GridEdit::Remove { .. } => {}
            GridEdit::Swap { from, to, .. } => {
                check(from < GRID_CELLS && from != to, "swap needs two cells")?
            }
        }
        if let GridEdit::Swap { eid, from, to } = e {
            self.grid_ask(
                &axe3::build_grid_swap(eid, from, to),
                axe3::SUB_GRID_SWAP,
                "block swap",
            )?;
            return Ok(());
        }
        if let GridEdit::Link { from, to, connect } = e {
            self.grid_ask(
                &axe3::build_grid_link(from, to, connect),
                axe3::SUB_GRID_LINK,
                "cable edit",
            )?;
            return Ok(());
        }
        let sel = self.grid_ask(
            &axe3::build_grid_select(cell),
            axe3::SUB_GRID_SELECT,
            "cell select",
        )?;
        if sel != u32::from(cell) {
            return Err(DriverError::GridRefused("the unit selected another cell"));
        }
        match e {
            GridEdit::Move { down, .. } => {
                let dir = if down {
                    axe3::GRID_MOVE_DOWN
                } else {
                    axe3::GRID_MOVE_UP
                };
                self.grid_ask(
                    &axe3::build_grid_move(dir),
                    axe3::SUB_GRID_MOVE,
                    "block move",
                )?;
            }
            GridEdit::Remove { .. } => {
                self.grid_ask(
                    &axe3::build_grid_remove(cell),
                    axe3::SUB_GRID_REMOVE,
                    "block remove",
                )?;
            }
            GridEdit::Insert { type_id, eid, .. } => {
                let free = self.grid_ask(
                    &axe3::build_grid_free_id(type_id),
                    axe3::SUB_GRID_FREE_ID,
                    "free block query",
                )?;
                let eid = eid
                    .or(u16::try_from(free).ok())
                    .filter(|&id| self.is_of_type(id, type_id))
                    .ok_or(DriverError::GridRefused("no free block of that type"))?;
                self.grid_ask(
                    &axe3::build_grid_insert(eid, type_id),
                    axe3::SUB_GRID_INSERT,
                    "block insert",
                )?;
            }
            GridEdit::Link { .. } | GridEdit::Swap { .. } => unreachable!("sent above"),
        }
        Ok(())
    }

    pub fn tuner_on(&mut self, on: bool) -> Result<()> {
        self.send(&if on {
            axe3::build_tuner_page_open()
        } else {
            axe3::build_tuner_page_close()
        })
    }

    /// Store the edit buffer to preset `n`, overwriting it in the unit's memory. The unit
    /// answers once the preset is written (0.6 s on fw 33.02, assets/save.mon.pcapng); no
    /// answer is an error, and the preset may or may not be stored.
    pub fn store_preset(&mut self, n: u16) -> Result<()> {
        check(n < PRESET_COUNT, "preset out of range")?;
        self.query(
            &axe3::build_store_preset(n),
            STORE_TIMEOUT,
            "preset save",
            |f| axe3::parse_grid_reply(f, axe3::SUB_STORE_PRESET),
        )?;
        Ok(())
    }

    /// Name of the preset stored in slot `n`. Read-only.
    pub fn stored_name(&mut self, n: u16) -> Result<String> {
        self.query(
            &axe3::build_query_preset_name(n),
            QUERY_TIMEOUT,
            "preset name query",
            axe3::parse_preset_name,
        )?
        .map(|(_, name)| name)
        .map_err(|_| DriverError::InvalidArgument("no such preset slot"))
    }

    /// Store the edit buffer to `slot` and return its name. Nothing is stored when the unit
    /// has left preset `from` (its edit buffer is another preset's), or when `slot` holds a
    /// preset and `overwrite` is false.
    pub fn save_preset(&mut self, from: u16, slot: u16, overwrite: bool) -> Result<String> {
        let (n, name) = self.preset_ref()?;
        if n != from {
            return Err(DriverError::SaveRefused("the unit changed preset"));
        }
        if !overwrite && !axe3::is_empty_slot(&self.stored_name(slot)?) {
            return Err(DriverError::SaveRefused("the slot is not empty"));
        }
        self.store_preset(slot)?;
        Ok(name)
    }

    /// A parameter's raw value (sub 0x1B): the option index for a list. Read-only.
    pub fn raw_value(&mut self, block: u16, pid: u16) -> Result<u32> {
        self.query(
            &axe3::build_raw_value(block, pid),
            QUERY_TIMEOUT,
            "raw value",
            |f| axe3::parse_raw_value(f, block, pid),
        )
    }

    /// Set foot controller parameter `pid` to `value` (an option index, or a character code
    /// of a name). Only the parameters `fc::is_writable` names, the ones seen written by
    /// Axe-Edit III. Returns the unit's echo: the new value's position 0..1 and its text.
    pub fn fc_set(&mut self, pid: u16, value: u16) -> Result<(f32, String)> {
        if !super::fc::is_writable(pid) {
            return Err(DriverError::NotWritable {
                eid: super::fc::BLOCK,
                pid,
            });
        }
        let block = super::fc::BLOCK;
        let (c, text) = self.query(
            &axe3::build_set_param(block, pid, value),
            QUERY_TIMEOUT,
            "foot controller write",
            |f| axe3::parse_text_reply(f, 0x09, block, pid),
        )?;
        Ok((f32::from_bits(c), text))
    }

    /// A parameter's value as display text (sub 0x1A). Read-only.
    pub fn value_text(&mut self, block: u16, pid: u16) -> Result<String> {
        Ok(self.value(block, pid)?.1)
    }

    /// A parameter's position 0..1 in its range and its display text (sub 0x1A). Read-only.
    pub fn value(&mut self, block: u16, pid: u16) -> Result<(f32, String)> {
        let (c, text) = self.query(
            &axe3::build_value_text(block, pid),
            QUERY_TIMEOUT,
            "value text",
            |f| axe3::parse_text_reply(f, axe3::SUB_VALUE_TEXT, block, pid),
        )?;
        Ok((f32::from_bits(c), text))
    }

    /// A block's live meter reading (sub 0x19). Read-only.
    pub fn meter(&mut self, block: u16, pid: u16) -> Result<f32> {
        self.query(
            &axe3::build_meter(block, pid),
            TUNER_TIMEOUT,
            "meter poll",
            |f| axe3::parse_meter(f, block, pid),
        )
    }

    pub fn tuner_hz(&mut self) -> Result<f32> {
        self.query(
            &axe3::build_tuner_poll(),
            TUNER_TIMEOUT,
            "tuner poll",
            |f| axe3::is_tuner_response(f).then(|| axe3::parse_tuner_hz(f)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;
    use crate::codec::{body::decode_body, sysex};
    use crate::device::fake::{FakeLink, split_frames};
    use std::time::Instant;

    const SYX: &[u8] = include_bytes!("../../tests/fixtures/axe3/gift-of-tone.syx");

    fn driver(fake: &FakeLink) -> Axe3Driver {
        Axe3Driver::new(
            Box::new(fake.clone()),
            catalog::axe3(),
            Calibration::default(),
        )
    }

    fn dump_req() -> Vec<u8> {
        axe3::build_request_preset_dump(axe3::EDIT_BUFFER)
    }

    fn golden(syx: &[u8]) -> (PresetBody, Vec<DecodedBlock>) {
        let d = preset::parse_preset_dump(syx, axe3::MODEL).unwrap();
        let raw = preset::decode_raw_patch(&d.chunks).unwrap();
        let body = decode_body(&raw.body, catalog::axe3()).unwrap();
        let blocks = read_block_params(&raw.body, &placed(&body), catalog::axe3());
        (body, blocks)
    }

    /// The fixture's dump without its 0x78 chunks.
    fn chunkless() -> Vec<Vec<u8>> {
        split_frames(SYX)
            .into_iter()
            .filter(|f| f[5] != 0x78)
            .collect()
    }

    #[test]
    fn short_header_is_not_named() {
        let short = [0xf0, 0x00, 0x01, 0x74, 0x10, 0x77, 0x7f];
        assert!(!names_edit_buffer(&short));
        assert!(names_edit_buffer(&split_frames(SYX)[0]));
    }

    #[test]
    fn identify_reads_model_and_firmware() {
        let fake = FakeLink::scripted(vec![
            (
                sysex::build_identify_broadcast(),
                vec![sysex::build(0x10, 0x00, &[])],
            ),
            (
                sysex::build_firmware_query(0x10),
                vec![sysex::build(0x10, 0x08, &[33, 1])],
            ),
        ]);
        assert_eq!(driver(&fake).identify().unwrap(), (0x10, (33, 1)));
    }

    #[test]
    fn identify_falls_back_when_unit_answers_fn_0x64() {
        // Real Axe-Fx III (fw 33.01): the broadcast reply is fn 0x64, not 0x00.
        let reply = vec![0xf0, 0x00, 0x01, 0x74, 0x10, 0x64, 0x00, 0x00, 0x71, 0xf7];
        let fake = FakeLink::scripted(vec![
            (sysex::build_identify_broadcast(), vec![reply]),
            (
                sysex::build_firmware_query(0x10),
                vec![sysex::build(0x10, 0x08, &[33, 1])],
            ),
        ]);
        assert_eq!(driver(&fake).identify().unwrap(), (0x10, (33, 1)));
    }

    #[test]
    fn identify_skips_unrelated_broadcast() {
        let fake = FakeLink::scripted(vec![
            (
                sysex::build_identify_broadcast(),
                vec![
                    sysex::build(0x11, 0x74, &[1, 2, 3]), // another unit's state broadcast
                    sysex::build(0x10, 0x00, &[]),
                ],
            ),
            (
                sysex::build_firmware_query(0x10),
                vec![sysex::build(0x10, 0x08, &[33, 1])],
            ),
        ]);
        assert_eq!(driver(&fake).identify().unwrap(), (0x10, (33, 1)));
    }

    #[test]
    fn tap_sees_tx_and_rx() {
        use std::sync::{Arc, Mutex};
        let reply = sysex::build(0x10, 0x14, &[120, 0]);
        let fake = FakeLink::scripted(vec![(axe3::build_get_tempo(), vec![reply.clone()])]);
        let mut d = driver(&fake);
        let log = Arc::new(Mutex::new(Vec::new()));
        let l = log.clone();
        d.set_tap(Some(Box::new(move |dir, f: &[u8]| {
            l.lock().unwrap().push((dir, f.to_vec()))
        })));
        assert_eq!(d.get_tempo().unwrap(), 120);
        d.tap_tempo().unwrap();
        assert_eq!(
            *log.lock().unwrap(),
            vec![
                (Dir::Tx, axe3::build_get_tempo()),
                (Dir::Rx, reply),
                (Dir::Tx, axe3::build_tempo_tap()),
            ]
        );
    }

    #[test]
    fn walk_frames_reach_the_tap() {
        use std::sync::{Arc, Mutex};
        let fake = FakeLink::scripted(vec![]); // answers nothing: the first query times out
        let mut d = driver(&fake);
        let log = Arc::new(Mutex::new(Vec::new()));
        let l = log.clone();
        d.set_tap(Some(Box::new(move |dir, f: &[u8]| {
            l.lock().unwrap().push((dir, f.to_vec()))
        })));
        let mut hooks = 0;
        let timing = WalkTiming {
            pace: Duration::ZERO,
            block_pause: Duration::ZERO,
            timeout: Duration::from_millis(5),
        };
        let r = d.walk_definitions(
            &walk::axe3_plan(catalog::axe3_base()),
            &mut |_| {},
            &AtomicBool::new(false),
            timing,
            &mut || hooks += 1,
        );
        assert!(
            matches!(r, Err(WalkError::Timeout { block: 1, param: 0 })),
            "{r:?}"
        );
        assert_eq!(hooks, 1);
        assert_eq!(
            *log.lock().unwrap(),
            vec![(Dir::Tx, fake.sent()[0].clone())]
        );
    }

    #[test]
    fn recv_idle_reads_taps_and_maps_errors() {
        use std::sync::{Arc, Mutex};
        let fake = FakeLink::scripted(vec![(
            axe3::build_get_tempo(),
            vec![sysex::build(0x10, 0x74, &[1, 2, 3])],
        )]);
        let mut d = driver(&fake);
        assert_eq!(d.recv_idle(Duration::ZERO).unwrap(), None);
        // a request leaves the broadcast queued behind a non-matching reply: send raw to queue it
        let mut raw = fake.clone();
        raw.send(&axe3::build_get_tempo()).unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let l = log.clone();
        d.set_tap(Some(Box::new(move |dir, f: &[u8]| {
            l.lock().unwrap().push((dir, f.to_vec()))
        })));
        let got = d.recv_idle(Duration::ZERO).unwrap().unwrap();
        assert_eq!(*log.lock().unwrap(), vec![(Dir::Rx, got)]);

        struct Dead;
        impl Link for Dead {
            fn send(&mut self, _: &[u8]) -> std::result::Result<(), LinkError> {
                Ok(())
            }
            fn recv(&mut self, _: Duration) -> std::result::Result<Option<Vec<u8>>, LinkError> {
                Err(LinkError::Closed)
            }
        }
        let mut d = Axe3Driver::new(Box::new(Dead), catalog::axe3(), Calibration::default());
        assert!(matches!(
            d.recv_idle(Duration::ZERO),
            Err(DriverError::Link(LinkError::Closed))
        ));
    }

    #[test]
    fn broadcast_inside_a_request_is_remembered() {
        let b = sysex::build(0x10, 0x74, &[1, 2, 3]);
        let fake = FakeLink::scripted(vec![(
            axe3::build_get_tempo(),
            vec![b, sysex::build(0x10, 0x14, &[120, 0])],
        )]);
        let mut d = driver(&fake);
        assert!(!d.take_broadcast());
        assert_eq!(d.get_tempo().unwrap(), 120);
        assert!(d.take_broadcast());
        assert!(!d.take_broadcast());
    }

    #[test]
    fn empty_patch_is_reported() {
        // a whole dump whose chunks are all zero septets
        let mut frames = split_frames(SYX);
        for f in frames.iter_mut().filter(|f| f[5] == 0x78) {
            let n = f.len();
            f[8..n - 2].fill(0); // keep the 2-byte discriminator
            f[n - 2] = sysex::checksum(&f[..n - 2]);
        }
        let fake = FakeLink::scripted(vec![(dump_req(), frames)]);
        assert!(matches!(driver(&fake).grid(), Err(DriverError::EmptyPatch)));
        assert_eq!(fake.sent().len(), 1);
    }

    #[test]
    fn identify_rejects_other_models() {
        let fake = FakeLink::scripted(vec![(
            sysex::build_identify_broadcast(),
            vec![sysex::build(0x11, 0x00, &[])],
        )]);
        assert!(matches!(
            driver(&fake).identify(),
            Err(DriverError::WrongDevice(0x11))
        ));
    }

    #[test]
    fn grid_decodes_fixture() {
        let fake = FakeLink::scripted(vec![(dump_req(), split_frames(SYX))]);
        let (body, blocks) = driver(&fake).grid().unwrap();
        let (gb, gblocks) = golden(SYX);
        assert_eq!(body, gb);
        assert_eq!(blocks, gblocks);
        assert!(!blocks.is_empty());
        assert_eq!(fake.sent(), vec![dump_req()]);
    }

    #[test]
    fn grid_retries_incomplete_dump_then_errors() {
        let script = (0..3).map(|_| (dump_req(), chunkless())).collect();
        let fake = FakeLink::scripted(script);
        assert!(matches!(
            driver(&fake).grid(),
            Err(DriverError::IncompleteDump)
        ));
        assert_eq!(fake.sent(), vec![dump_req(); 3]);
    }

    #[test]
    fn grid_retry_succeeds_second_time() {
        let fake = FakeLink::scripted(vec![
            (dump_req(), chunkless()),
            (dump_req(), split_frames(SYX)),
        ]);
        let (body, _) = driver(&fake).grid().unwrap();
        assert_eq!(body, golden(SYX).0);
        assert_eq!(fake.sent().len(), 2);
    }

    #[test]
    fn grid_retries_crc_failure() {
        // drop a padding chunk: the body still decodes but the CRC fails (preset.rs dropped_chunk_errors)
        let mut frames = split_frames(SYX);
        frames.remove(10);
        let script = (0..3).map(|_| (dump_req(), frames.clone())).collect();
        let fake = FakeLink::scripted(script);
        assert!(matches!(
            driver(&fake).grid(),
            Err(DriverError::IncompleteDump)
        ));
        assert_eq!(fake.sent().len(), 3);
    }

    #[test]
    fn set_param_refuses_unwritable() {
        let fake = FakeLink::scripted(vec![]);
        let mut d = driver(&fake);
        // VOCODER 1 (eid 134) is a roster family
        assert!(matches!(
            d.set_param(134, 3, 1),
            Err(DriverError::NotWritable { eid: 134, pid: 3 })
        ));
        assert!(fake.sent().is_empty());
    }

    #[test]
    fn set_param_sends_writable() {
        let fake = FakeLink::scripted(vec![]);
        driver(&fake).set_param(66, 11, 32767).unwrap();
        assert_eq!(fake.sent(), vec![axe3::build_set_param(66, 11, 32767)]);
    }

    #[test]
    fn set_type_uses_catalog_type_pid() {
        let fake = FakeLink::scripted(vec![]);
        let mut d = driver(&fake);
        d.set_type(66, 38).unwrap(); // REVERB_TYPE = pid 0
        d.set_type(46, 2).unwrap(); // COMP_TYPE = pid 12
        d.set_type(70, 5).unwrap(); // DELAY_MODEL (pid 0) wins over DELAY_TYPE (pid 1)
        assert_eq!(
            fake.sent(),
            vec![
                axe3::build_set_param(66, 0, 38),
                axe3::build_set_param(46, 12, 2),
                axe3::build_set_param(70, 0, 5),
            ]
        );
        // CABINET has no type selector; VOCODER is roster-only
        assert!(matches!(
            d.set_type(62, 1),
            Err(DriverError::InvalidArgument(_))
        ));
        assert!(matches!(
            d.set_type(134, 1),
            Err(DriverError::InvalidArgument("family has no type selector"))
        ));
        assert_eq!(fake.sent().len(), 3);
    }

    #[test]
    fn set_bypass_sends_expected_frame() {
        let fake = FakeLink::scripted(vec![]);
        driver(&fake).set_bypass(46, true).unwrap();
        assert_eq!(fake.sent(), vec![axe3::build_set_bypass(46, true)]);
        driver(&fake).set_bypass(206, true).unwrap(); // NAM 1: no catalog family
        assert_eq!(fake.sent()[1], axe3::build_set_bypass(206, true));
    }

    #[test]
    fn out_of_range_sends_nothing() {
        let fake = FakeLink::scripted(vec![]);
        let mut d = driver(&fake);
        let bad = |r: Result<()>| matches!(r, Err(DriverError::InvalidArgument(_)));
        assert!(bad(d.set_scene(8)));
        assert!(bad(d.set_scene_name(8, "x")));
        assert!(bad(d.set_tempo(23)));
        assert!(bad(d.set_tempo(251)));
        assert!(bad(d.select_preset(512)));
        assert!(bad(d.set_channel(46, 4)));
        assert!(bad(d.set_bypass(0xffff, true)));
        assert!(fake.sent().is_empty());
        d.set_scene(7).unwrap();
        d.set_tempo(250).unwrap();
        d.select_preset(511).unwrap();
        assert_eq!(fake.sent().len(), 3);
    }

    fn name_reply(name: &str) -> Vec<u8> {
        let mut raw = [0x20u8; 32];
        raw[..name.len()].copy_from_slice(name.as_bytes());
        raw[31] = 0;
        let mut p = vec![
            axe3::SUB_PRESET_NAME,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            32,
            0,
        ];
        p.extend(sysex::pack_septets_chunked(&raw));
        sysex::build(0x10, 0x01, &p)
    }

    fn end_reply() -> Vec<u8> {
        let mut p = vec![
            axe3::SUB_PRESET_NAME,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            5,
            0,
            32,
            0,
        ];
        p.extend(sysex::pack_septets_chunked(&[0x20; 32]));
        sysex::build(0x10, 0x01, &p)
    }

    /// The unit's answer to the patch name query: preset 0 called `name`.
    fn patch_reply(name: &str) -> (Vec<u8>, Vec<Vec<u8>>) {
        let mut p = vec![0, 0];
        p.extend(name.bytes().chain(std::iter::repeat(0x20)).take(32));
        (
            axe3::build_query_patch_name(),
            vec![sysex::build(0x10, axe3::FN_QUERY_PATCH_NAME, &p)],
        )
    }

    #[test]
    fn preset_names_fail_when_shifted_by_one() {
        let q = axe3::build_query_preset_name;
        // The unit is on "A" at preset 0, but every reply arrived one late.
        let fake = FakeLink::scripted(vec![
            (q(0), vec![name_reply("Z")]),
            (q(1), vec![name_reply("A")]),
            patch_reply("A"),
        ]);
        let r = driver(&fake).preset_names(2, &mut |_| {});
        assert!(
            matches!(
                r,
                Err(DriverError::InvalidArgument("preset names out of step"))
            ),
            "{r:?}"
        );
    }

    #[test]
    fn preset_names_accept_an_unsaved_rename() {
        let q = axe3::build_query_preset_name;
        let fake = FakeLink::scripted(vec![
            (q(0), vec![name_reply("A")]),
            (q(1), vec![name_reply("B")]),
            patch_reply("Edited, not stored"),
        ]);
        assert_eq!(
            driver(&fake).preset_names(2, &mut |_| {}).unwrap(),
            ["A", "B"]
        );
    }

    #[test]
    fn preset_names_stop_at_first_nonzero_status() {
        let q = axe3::build_query_preset_name;
        let fake = FakeLink::scripted(vec![
            patch_reply("A"),
            (q(0), vec![name_reply("A")]),
            (q(1), vec![name_reply("<EMPTY>")]),
            (q(2), vec![end_reply()]),
            (q(3), vec![name_reply("never asked")]),
        ]);
        let mut seen = vec![];
        let names = driver(&fake)
            .preset_names(10, &mut |i| seen.push(i))
            .unwrap();
        assert_eq!(names, ["A", "<EMPTY>"]);
        assert_eq!(seen, [0, 1, 2]);
        assert_eq!(
            fake.sent(),
            vec![q(0), q(1), q(2), axe3::build_query_patch_name()],
            "only queries, in order"
        );
    }

    #[test]
    fn preset_names_stop_at_max() {
        let q = axe3::build_query_preset_name;
        let fake = FakeLink::scripted(vec![(q(0), vec![name_reply("A")]), patch_reply("A")]);
        assert_eq!(driver(&fake).preset_names(1, &mut |_| {}).unwrap(), ["A"]);
        assert_eq!(fake.sent(), vec![q(0), axe3::build_query_patch_name()]);
    }

    #[test]
    fn preset_names_abort_on_timeout() {
        let q = axe3::build_query_preset_name;
        let fake = FakeLink::scripted(vec![(q(0), vec![name_reply("A")])]);
        let r = driver(&fake).preset_names(10, &mut |_| {});
        assert!(matches!(r, Err(DriverError::Timeout(_))), "{r:?}");
        assert_eq!(
            fake.sent(),
            vec![q(0), q(1)],
            "nothing after the silent query"
        );
    }

    #[test]
    fn request_times_out() {
        let fake = FakeLink::scripted(vec![]);
        let mut d = driver(&fake);
        let t = Instant::now();
        assert!(matches!(d.get_tempo(), Err(DriverError::Timeout(_))));
        let took = t.elapsed();
        assert!(
            took >= QUERY_TIMEOUT && took < QUERY_TIMEOUT + Duration::from_millis(50),
            "{took:?}"
        );
    }

    #[test]
    fn fake_preset_file_answers_reads() {
        let fake = FakeLink::from_preset_file("tests/fixtures/axe3/gift-of-tone.syx").unwrap();
        let mut d = driver(&fake);
        assert_eq!(d.identify().unwrap(), (0x10, (33, 1)));
        let (n, name) = d.preset_ref().unwrap();
        let want = preset::preset_name(&preset::parse_preset_dump(SYX, 0x10).unwrap());
        assert_eq!((n, name), (0, want));
        assert_eq!(d.get_scene().unwrap(), 0);
        assert_eq!(d.get_tempo().unwrap(), 120);
        assert_eq!(d.grid().unwrap().0, golden(SYX).0);
        d.set_bypass(46, false).unwrap();
    }

    #[test]
    fn live_fixture_decodes() {
        let live = std::fs::read("tests/fixtures/axe3/live-editbuffer.syx").unwrap();
        let d = preset::parse_preset_dump(&live, axe3::MODEL).unwrap();
        let raw = preset::decode_raw_patch(&d.chunks).unwrap();
        assert!(raw.crc_valid && !raw.empty);
        let (body, _) = golden(&live);
        assert!(body.grid.iter().any(|c| !c.is_shunt && c.effect_id > 0));
        assert_eq!(preset::preset_name(&d), "Petrucci Rig");
        let amp = body.blocks.iter().find(|b| b.effect_id == 58).unwrap();
        assert_eq!(amp.type_name.as_deref(), Some("USA MK IIC+ Deep Bright"));
    }

    /// A unit's reply to a grid sub-action: no data, `c` = its answer.
    fn grid_reply(sub: u8, block: u16, c: u16) -> Vec<u8> {
        let [b0, b1] = [(block & 0x7f) as u8, (block >> 7) as u8];
        let p = [
            sub,
            0,
            b0,
            b1,
            0,
            0,
            (c & 0x7f) as u8,
            (c >> 7) as u8,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ];
        sysex::build(axe3::MODEL, axe3::FN_PARAMETER_SETGET, &p)
    }

    #[test]
    fn grid_move_selects_then_moves() {
        let fake = FakeLink::scripted(vec![
            (axe3::build_grid_select(8), vec![grid_reply(0x30, 0, 8)]),
            (
                axe3::build_grid_move(axe3::GRID_MOVE_DOWN),
                vec![grid_reply(0x36, 0, 46)],
            ),
        ]);
        driver(&fake)
            .grid_edit(GridEdit::Move {
                cell: 8,
                down: true,
            })
            .unwrap();
        assert_eq!(fake.sent().len(), 2);
    }

    #[test]
    fn grid_insert_places_the_offered_block() {
        let fake = FakeLink::scripted(vec![
            (axe3::build_grid_select(14), vec![grid_reply(0x30, 0, 14)]),
            (axe3::build_grid_free_id(13), vec![grid_reply(0x38, 0, 71)]),
            (
                axe3::build_grid_insert(71, 13),
                vec![grid_reply(0x32, 71, 1027)],
            ),
        ]);
        driver(&fake)
            .grid_edit(GridEdit::Insert {
                cell: 14,
                type_id: 13,
                eid: None,
            })
            .unwrap();
        assert_eq!(fake.sent().last(), Some(&axe3::build_grid_insert(71, 13)));
    }

    #[test]
    fn grid_insert_places_the_chosen_instance() {
        // As Axe-Edit III did: the unit offers Delay 2, Delay 3 is placed.
        let fake = FakeLink::scripted(vec![
            (axe3::build_grid_select(14), vec![grid_reply(0x30, 0, 14)]),
            (axe3::build_grid_free_id(13), vec![grid_reply(0x38, 0, 71)]),
            (
                axe3::build_grid_insert(72, 13),
                vec![grid_reply(0x32, 72, 0)],
            ),
        ]);
        driver(&fake)
            .grid_edit(GridEdit::Insert {
                cell: 14,
                type_id: 13,
                eid: Some(72),
            })
            .unwrap();
        assert_eq!(fake.sent().last(), Some(&axe3::build_grid_insert(72, 13)));
        // An instance of another type is refused after the free query.
        let fake = FakeLink::scripted(vec![
            (axe3::build_grid_select(14), vec![grid_reply(0x30, 0, 14)]),
            (axe3::build_grid_free_id(13), vec![grid_reply(0x38, 0, 71)]),
        ]);
        let r = driver(&fake).grid_edit(GridEdit::Insert {
            cell: 14,
            type_id: 13,
            eid: Some(58),
        });
        assert!(matches!(r, Err(DriverError::GridRefused(_))));
    }

    #[test]
    fn grid_insert_refuses_a_block_of_another_type() {
        // Delay asked, Amp 1 offered: nothing is placed.
        let fake = FakeLink::scripted(vec![
            (axe3::build_grid_select(14), vec![grid_reply(0x30, 0, 14)]),
            (axe3::build_grid_free_id(13), vec![grid_reply(0x38, 0, 58)]),
        ]);
        let r = driver(&fake).grid_edit(GridEdit::Insert {
            cell: 14,
            type_id: 13,
            eid: None,
        });
        assert!(matches!(r, Err(DriverError::GridRefused(_))));
        assert_eq!(fake.sent().len(), 2);
    }

    #[test]
    fn grid_edit_stops_when_select_is_not_echoed() {
        let fake = FakeLink::scripted(vec![(
            axe3::build_grid_select(14),
            vec![grid_reply(0x30, 0, 15)],
        )]);
        let r = driver(&fake).grid_edit(GridEdit::Remove { cell: 14 });
        assert!(matches!(r, Err(DriverError::GridRefused(_))));
        assert_eq!(fake.sent().len(), 1);
    }

    #[test]
    fn a_save_waits_for_the_units_answer() {
        // assets/save.mon.pcapng: preset 121 saved, answered with c = 59
        let reply = crate::codec::sysex::build(
            axe3::MODEL,
            0x01,
            &[0x26, 0, 0, 0, 0, 0, 0x3b, 0, 0, 0, 0, 0, 0, 0, 0],
        );
        let fake = FakeLink::scripted(vec![(axe3::build_store_preset(121), vec![reply])]);
        driver(&fake).store_preset(121).unwrap();
        let silent = FakeLink::scripted(vec![]);
        assert!(matches!(
            driver(&silent).store_preset(121),
            Err(DriverError::Timeout("preset save"))
        ));
    }

    #[test]
    fn grid_swap_needs_no_select() {
        let fake = FakeLink::scripted(vec![(
            axe3::build_grid_swap(66, 56, 62),
            vec![grid_reply(0x7a, 66, 1027)],
        )]);
        driver(&fake)
            .grid_edit(GridEdit::Swap {
                eid: 66,
                from: 56,
                to: 62,
            })
            .unwrap();
        assert_eq!(fake.sent(), vec![axe3::build_grid_swap(66, 56, 62)]);
        let r = driver(&fake).grid_edit(GridEdit::Swap {
            eid: 66,
            from: 56,
            to: 56,
        });
        assert!(matches!(r, Err(DriverError::InvalidArgument(_))));
    }

    #[test]
    fn grid_link_needs_no_select() {
        let fake = FakeLink::scripted(vec![(
            axe3::build_grid_link(8, 14, true),
            vec![grid_reply(0x35, 0, 46)],
        )]);
        driver(&fake)
            .grid_edit(GridEdit::Link {
                from: 8,
                to: 14,
                connect: true,
            })
            .unwrap();
        assert_eq!(fake.sent(), vec![axe3::build_grid_link(8, 14, true)]);
    }

    #[test]
    fn grid_edit_checks_geometry_before_sending() {
        let fake = FakeLink::scripted(vec![]);
        let mut d = driver(&fake);
        for e in [
            GridEdit::Move {
                cell: 5,
                down: true,
            },
            GridEdit::Move {
                cell: 6,
                down: false,
            },
            GridEdit::Link {
                from: 2,
                to: 14,
                connect: true,
            },
            GridEdit::Link {
                from: 0,
                to: 1,
                connect: true,
            },
            GridEdit::Remove { cell: 84 },
            GridEdit::Insert {
                cell: 14,
                type_id: 99,
                eid: None,
            },
        ] {
            assert!(
                matches!(d.grid_edit(e), Err(DriverError::InvalidArgument(_))),
                "{e:?}"
            );
        }
        assert!(fake.sent().is_empty());
    }
}
