//! Device worker thread: owns the driver, takes `Command`s from the UI, emits `Event`s.
//! Behaviour per the Task 8 brief and controller rulings (coalescing, broadcast refresh,
//! polling, capture, Link error = device gone).

pub use super::driver::GridEdit;
use super::driver::{Axe3Driver, DriverError, PRESET_COUNT};
use super::link::{Dir, Link, LinkError};
use super::walk::{self, WalkError, WalkRecord, WalkTiming};
use crate::calibration::Calibration;
use crate::catalog::{self, Catalog};
use crate::catalog_store;
use crate::codec::axe3;
use crate::codec::block_params::DecodedBlock;
use crate::codec::body::PresetBody;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Connect,
    #[allow(dead_code)] // no caller in M1 (Connect/Reconnect only); only worker tests send it
    Disconnect,
    #[allow(dead_code)] // no caller in M1; only worker tests send it
    Refresh,
    SetParam {
        eid: u16,
        pid: u16,
        value: u16,
    },
    SetType {
        eid: u16,
        value: u16,
    },
    /// Wire 1 means bypassed.
    SetBypass {
        eid: u16,
        bypassed: bool,
    },
    SetChannel {
        eid: u16,
        ch: u8,
    },
    SetScene(u8),
    /// Move, cable, place or remove blocks, in order, stopping at the first edit that fails
    /// (a cable routed through new shunts is several); the preset is re-read afterwards.
    GridEdit(Vec<GridEdit>),
    SetSceneName(u8, String),
    /// Store the edit buffer of preset `from` to `slot`, which the unit then has loaded.
    /// `overwrite`: the user confirmed replacing the preset in `slot`.
    SavePreset {
        from: u16,
        slot: u16,
        overwrite: bool,
    },
    /// Read the foot controller layouts; answered by `Event::Fc`.
    ReadFc,
    /// Change a foot controller setting, then read the layouts again (`Event::Fc`).
    FcEdit(super::fc::FcEdit),
    SelectPreset(u16),
    SetPresetName(String),
    SetTempo(u16),
    TapTempo,
    Tuner(bool),
    Capture(bool),
    /// Replace the writable-override set; applied now and after every reconnect.
    SetCalibration(Calibration),
    /// Stop a running definition walk (between queries); nothing is written.
    CancelWalk,
    /// Walk the unit's definitions again after a failed walk (clears the failure marker).
    ReadDefinitions,
    /// Re-read the stored preset names (also done once per connection).
    LoadPresetNames,
    /// Send a NAM model transfer (`codec::nam::transfer`); answered by `Event::NamSent`.
    SendNam(Vec<Vec<u8>>),
    /// Read a NAM block's values as text (sub 0x1A, read-only); answered by `Event::NamBlock`.
    ReadNam(u16),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Connected {
        port: String,
        model: u8,
        firmware: (u8, u8),
    },
    Disconnected(String),
    Preset {
        number: u16,
        name: String,
    },
    Grid {
        body: PresetBody,
        blocks: Vec<DecodedBlock>,
    },
    Scene(u8),
    Tempo(u16),
    TunerHz(f32),
    /// Levels in dB of the preset's output blocks: (effect id, left, right).
    Meters(Vec<(u16, f32, f32)>),
    /// The write was sent; the device does not acknowledge writes, so this is not a
    /// device acknowledgement.
    ParamAck {
        eid: u16,
        pid: u16,
        value: u16,
    },
    Error(String),
    /// The edit buffer was changed by this app since the preset was loaded or saved.
    Edited(bool),
    /// The foot controller layouts, or `None` when the read stopped (an `Error` says why).
    Fc(Option<Box<super::fc::FcConfig>>),
    /// What the foot controller shows, read after it was told to show a layout.
    FcShown(Option<super::fc::Shown>),
    /// The definition walk finished block `index` of `count` (0: it is starting).
    WalkProgress {
        index: usize,
        count: usize,
        records: usize,
    },
    /// The catalog for `firmware` is in place: from the cache or the fallback (`walked: false`),
    /// or just walked from the unit.
    CatalogReady {
        firmware: (u8, u8),
        walked: bool,
    },
    /// The walk was cancelled or failed; the fallback catalog stays, nothing was written.
    WalkFailed(String),
    /// No cache, and an earlier walk of this firmware failed with this error: not walked
    /// again until `Command::ReadDefinitions`.
    WalkBlocked(String),
    /// The preset-name load is running; this many names are read.
    PresetNamesProgress(u16),
    /// The unit's preset directory, index = preset number (its length is the slot count).
    PresetNames(Vec<String>),
    Frame {
        dir: Dir,
        at: Instant,
        bytes: Vec<u8>,
    },
    /// A NAM transfer went out (`Ok`: the frames the unit sent meanwhile, as hex) or was
    /// stopped (`Err`, after the `Error` that says why).
    NamSent(Result<Vec<String>, ()>),
    /// A NAM block's values as the unit shows them: `(param id, text)`, the params it
    /// answered. Param 0 is the model in its slot (`<EMPTY>` for none).
    NamBlock {
        eid: u16,
        texts: Vec<(u16, String)>,
    },
}

/// Called after every emitted event, from the worker thread and the capture tap.
pub type Repaint = Arc<dyn Fn() + Send + Sync>;

pub type MakeLink = Box<dyn Fn() -> Result<Box<dyn Link>, LinkError> + Send>;

/// The NAM block params Axe-Edit III's editor reads (nam.mon.pcapng): 0 – 7 and 10 – 15.
const NAM_PARAMS: std::ops::RangeInclusive<u16> = 0..=15;

/// Loop intervals; tests shrink them.
#[derive(Clone, Copy)]
pub(crate) struct Timing {
    /// Longest wait on the link per loop turn (bounds command latency).
    pub idle: Duration,
    pub tuner: Duration,
    /// Output meters, while the preset has outputs.
    pub meters: Duration,
    /// Tempo and scene polls.
    pub slow: Duration,
    /// Refresh this long after the last broadcast seen.
    pub debounce: Duration,
    /// A steady broadcast stream cannot delay the refresh past this, measured from the first.
    pub max_wait: Duration,
    /// Re-read this long after the last param write of a run (a knob drag).
    pub settle: Duration,
    /// This many poll timeouts in a row mean the unit is gone (ALSA may keep a dead port open).
    pub dead_after: u8,
    pub walk: WalkTiming,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            idle: Duration::from_millis(20),
            tuner: Duration::from_millis(50),
            meters: Duration::from_millis(100),
            slow: Duration::from_secs(1),
            debounce: Duration::from_millis(100),
            max_wait: Duration::from_millis(500),
            settle: Duration::from_millis(400),
            dead_after: 3,
            walk: WalkTiming::default(),
        }
    }
}

/// Where walked catalogs are cached.
#[derive(Clone)]
pub enum Store {
    /// Never load a cache nor walk (fake mode: FakeLink answers no walk queries).
    Off,
    /// `catalog_store::path_for`.
    Default,
    #[cfg(test)]
    Dir(std::path::PathBuf),
}

impl Store {
    /// The cache file for `fw`; `None`: no cache (store off, or no data directory).
    fn path(&self, fw: (u8, u8)) -> Option<std::path::PathBuf> {
        match self {
            Store::Off => None,
            Store::Default => {
                let p = catalog_store::path_for(fw);
                if p.is_none() {
                    eprintln!("catalog cache: neither XDG_DATA_HOME nor HOME is set; no cache");
                }
                p
            }
            #[cfg(test)]
            Store::Dir(d) => Some(d.join(catalog_store::file_name(fw))),
        }
    }

    fn load(&self, fw: (u8, u8)) -> Option<Vec<WalkRecord>> {
        catalog_store::load_from(&self.path(fw)?, fw)
    }

    /// Skipped when there is no cache path.
    fn save(&self, fw: (u8, u8), records: &[WalkRecord]) -> std::io::Result<()> {
        self.path(fw)
            .map_or(Ok(()), |p| catalog_store::save_to(&p, fw, records))
    }

    fn failed(&self, fw: (u8, u8)) -> Option<String> {
        catalog_store::failed(&self.path(fw)?)
    }

    /// Best effort: a marker that cannot be written only means the next connect walks again.
    fn mark_failed(&self, fw: (u8, u8), error: &str) {
        if let Some(p) = self.path(fw)
            && let Err(e) = catalog_store::mark_failed(&p, error)
        {
            eprintln!("catalog cache: could not write the failure marker: {e}");
        }
    }

    fn clear_failed(&self, fw: (u8, u8)) {
        if let Some(p) = self.path(fw)
            && let Err(e) = catalog_store::clear_failed(&p)
        {
            eprintln!("catalog cache: could not remove the failure marker: {e}");
        }
    }
}

pub fn spawn(
    make_link: MakeLink,
    repaint: Repaint,
    store: Store,
) -> (Sender<Command>, Receiver<Event>) {
    spawn_with(make_link, repaint, Timing::default(), store)
}

pub(crate) fn spawn_with(
    make_link: MakeLink,
    repaint: Repaint,
    timing: Timing,
    store: Store,
) -> (Sender<Command>, Receiver<Event>) {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    (cmd_tx, start(cmd_rx, make_link, repaint, timing, store))
}

/// Start the worker on an existing command channel (tests pre-fill it).
pub(crate) fn start(
    cmd_rx: Receiver<Command>,
    make_link: MakeLink,
    repaint: Repaint,
    timing: Timing,
    store: Store,
) -> Receiver<Event> {
    let (ev_tx, ev_rx) = mpsc::channel();
    let w = Worker::new(cmd_rx, ev_tx, make_link, repaint, timing, store);
    std::thread::spawn(move || w.run());
    ev_rx
}

/// What the user is told when the unit goes quiet mid-walk.
const WALK_SILENT: &str = "unit stopped answering; power-cycle it if it stays unresponsive";

struct Worker {
    cmd_rx: Receiver<Command>,
    ev_tx: Sender<Event>,
    repaint: Repaint,
    make_link: MakeLink,
    timing: Timing,
    store: Store,
    /// The catalog last built from walk records, by firmware (built and leaked once per run).
    built: Option<((u8, u8), &'static Catalog)>,
    /// Commands that arrived during a walk; they run once it ends.
    queued: Vec<Command>,
    drv: Option<Axe3Driver>,
    /// Firmware of the unit last connected.
    firmware: Option<(u8, u8)>,
    capture: bool,
    calibration: Calibration,
    tuner: bool,
    /// When to re-read the preset (debounced broadcasts, explicit requests).
    refresh_at: Option<Instant>,
    /// When the pending refresh was first requested (caps the debounce).
    refresh_first: Option<Instant>,
    /// One "not connected" error per drained batch.
    not_connected_reported: bool,
    /// See `Event::Edited`.
    edited: bool,
    /// Re-read once this passes; each param write pushes it out.
    settle_at: Option<Instant>,
    /// Consecutive failed polls: tuner, tempo, scene, preset, meters.
    poll_fails: [u8; 5],
    /// The output blocks of the preset last read, metered.
    outputs: Vec<u16>,
    next_meters: Instant,
    /// Consecutive poll timeouts, any kind.
    silent_polls: u8,
    /// False once the UI dropped the event receiver.
    alive: bool,
    last_tempo: Option<u16>,
    last_scene: Option<u8>,
    last_preset: Option<(u16, String)>,
    /// The directory from the last name load of this connection.
    preset_names: Option<Vec<String>>,
    next_tuner: Instant,
    next_slow: Instant,
}

/// Poll kind index of the 20 Hz tuner poll.
const TUNER_POLL: usize = 0;
const METER_POLL: usize = 4;
/// Fast polls: their timeouts never count as the unit gone.
fn is_fast(kind: usize) -> bool {
    kind == TUNER_POLL || kind == METER_POLL
}

/// Fold consecutive `SetParam`s for the same `(eid, pid)` (last value wins, first slot kept).
/// Any other command is a barrier: it may change what a later write means (channel, type).
fn coalesce(cmds: Vec<Command>) -> Vec<Command> {
    let mut out: Vec<Command> = Vec::with_capacity(cmds.len());
    let mut group = 0; // start of the current run of SetParams
    for c in cmds {
        if let Command::SetParam { eid, pid, value } = c {
            let prev = out[group..].iter_mut().find_map(|o| match o {
                Command::SetParam {
                    eid: e,
                    pid: p,
                    value: v,
                } if (*e, *p) == (eid, pid) => Some(v),
                _ => None,
            });
            if let Some(v) = prev {
                *v = value;
                continue;
            }
        } else {
            // A reload right after a reload is the same work.
            if c == Command::LoadPresetNames && out.last() == Some(&c) {
                continue;
            }
            group = out.len() + 1;
        }
        out.push(c);
    }
    out
}

impl Worker {
    fn new(
        cmd_rx: Receiver<Command>,
        ev_tx: Sender<Event>,
        make_link: MakeLink,
        repaint: Repaint,
        timing: Timing,
        store: Store,
    ) -> Self {
        let now = Instant::now();
        Worker {
            cmd_rx,
            ev_tx,
            repaint,
            make_link,
            timing,
            store,
            built: None,
            queued: Vec::new(),
            drv: None,
            firmware: None,
            capture: false,
            calibration: Calibration::default(),
            tuner: false,
            refresh_at: None,
            refresh_first: None,
            not_connected_reported: false,
            edited: false,
            settle_at: None,
            poll_fails: [0; 5],
            outputs: Vec::new(),
            next_meters: now,
            silent_polls: 0,
            alive: true,
            last_tempo: None,
            last_scene: None,
            last_preset: None,
            preset_names: None,
            next_tuner: now,
            next_slow: now,
        }
    }

    fn run(mut self) {
        self.serve();
        // Best effort: do not leave the unit on its tuner page.
        if self.tuner
            && let Some(d) = self.drv.as_mut()
        {
            let _ = d.tuner_on(false);
        }
    }

    fn serve(&mut self) {
        while self.alive {
            let mut batch = std::mem::take(&mut self.queued);
            if self.drv.is_none() && batch.is_empty() {
                match self.cmd_rx.recv() {
                    Ok(c) => batch.push(c),
                    Err(_) => return,
                }
            }
            loop {
                match self.cmd_rx.try_recv() {
                    Ok(c) => batch.push(c),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            self.not_connected_reported = false;
            let idle = if batch.is_empty() {
                self.timing.idle
            } else {
                Duration::ZERO
            };
            for c in coalesce(batch) {
                self.exec(c);
            }
            if self.drv.is_some() {
                self.listen(idle);
            }
            if self.settle_at.is_some_and(|t| Instant::now() >= t) {
                self.settle_at = None;
                self.request_refresh();
            }
            if self.drv.is_some() && self.refresh_at.is_some_and(|t| Instant::now() >= t) {
                self.refresh_at = None;
                self.refresh_first = None;
                self.reread(); // a broadcast during the dump re-arms refresh_at
            }
            if self.drv.is_some() {
                self.poll();
            }
        }
    }

    fn emit(&mut self, e: Event) {
        self.alive &= self.ev_tx.send(e).is_ok();
        (self.repaint)();
    }

    /// Link errors mean the device is gone; everything else is reported and we stay connected.
    fn set_edited(&mut self, edited: bool) {
        if self.edited != edited {
            self.edited = edited;
            self.emit(Event::Edited(edited));
        }
    }

    fn fail(&mut self, e: DriverError) {
        if matches!(e, DriverError::Link(_)) {
            self.drop_device(e.to_string());
        } else {
            self.emit(Event::Error(e.to_string()));
        }
    }

    fn drop_device(&mut self, why: String) {
        self.drv = None;
        self.tuner = false;
        self.settle_at = None;
        self.emit(Event::Disconnected(why));
    }

    fn with<T>(&mut self, f: impl FnOnce(&mut Axe3Driver) -> Result<T, DriverError>) -> Option<T> {
        let r = f(self.drv.as_mut()?);
        self.note_broadcast();
        match r {
            Ok(v) => {
                self.silent_polls = 0; // any answer proves the unit is alive
                Some(v)
            }
            Err(e) => {
                self.fail(e);
                None
            }
        }
    }

    /// Arm the debounced refresh if the driver saw a state broadcast (in any request or idle read).
    fn note_broadcast(&mut self) {
        if self.drv.as_mut().is_some_and(|d| d.take_broadcast()) {
            let now = Instant::now();
            let first = *self.refresh_first.get_or_insert(now);
            let d = (now + self.timing.debounce).min(first + self.timing.max_wait);
            // An explicit request (deadline == first) is never pushed out.
            self.refresh_at = Some(match self.refresh_at {
                Some(t) if t <= first => t,
                _ => d,
            });
        }
    }

    /// Re-read now; a later broadcast cannot delay it.
    fn request_refresh(&mut self) {
        let now = Instant::now();
        self.refresh_at = Some(now);
        self.refresh_first = Some(now);
    }

    fn apply_tap(&mut self) {
        let tap = self.capture.then(|| {
            let tx = self.ev_tx.clone();
            let repaint = self.repaint.clone();
            Box::new(move |dir, bytes: &[u8]| {
                let _ = tx.send(Event::Frame {
                    dir,
                    at: Instant::now(),
                    bytes: bytes.to_vec(),
                });
                repaint();
            }) as super::driver::Tap
        });
        if let Some(d) = self.drv.as_mut() {
            d.set_tap(tap);
        }
    }

    fn connect(&mut self) {
        self.drv = None;
        let link = match (self.make_link)() {
            Ok(l) => l,
            Err(e) => return self.emit(Event::Disconnected(e.to_string())),
        };
        self.drv = Some(Axe3Driver::new(
            link,
            catalog::current(),
            self.calibration.clone(),
        ));
        self.apply_tap();
        let Some((model, firmware)) = self.with(|d| d.identify()) else {
            if self.drv.take().is_some() {
                self.emit(Event::Disconnected("device did not identify".into()));
            }
            return;
        };
        self.firmware = Some(firmware);
        self.tuner = false;
        self.refresh_at = None;
        self.refresh_first = None;
        self.settle_at = None;
        self.poll_fails = [0; 5];
        self.silent_polls = 0;
        self.last_tempo = None;
        self.last_scene = None;
        self.last_preset = None;
        self.preset_names = None;
        let now = Instant::now();
        (self.next_tuner, self.next_slow) = (now, now);
        // ponytail: the link has no port name; add one to `Link` when the UI shows it.
        self.emit(Event::Connected {
            port: "Axe-Fx III".into(),
            model,
            firmware,
        });
        let cached = self.store.load(firmware);
        let cat = match &cached {
            Some(records) => self.build(firmware, records),
            None => catalog::fallback_for(firmware),
        };
        self.use_catalog(cat);
        self.emit(Event::CatalogReady {
            firmware,
            walked: false,
        });
        self.reread();
        self.load_names(); // before a walk: about 0.6 s against minutes
        if cached.is_none() && !matches!(self.store, Store::Off) && self.drv.is_some() {
            // A unit that froze on an earlier walk is not walked again unasked.
            match self.store.failed(firmware) {
                Some(e) => self.emit(Event::WalkBlocked(e)),
                None => self.walk(firmware),
            }
        }
    }

    fn build(&mut self, firmware: (u8, u8), records: &[WalkRecord]) -> &'static Catalog {
        match self.built {
            Some((fw, c)) if fw == firmware => c,
            _ => {
                // ponytail: leaked, once per firmware per run (a reconnect reuses it).
                let c: &'static Catalog = Box::leak(Box::new(catalog::catalog_from_walk(
                    catalog::axe3_base(),
                    firmware,
                    records,
                )));
                self.built = Some((firmware, c));
                c
            }
        }
    }

    fn use_catalog(&mut self, cat: &'static Catalog) {
        catalog::set_current(cat);
        if let Some(d) = self.drv.as_mut() {
            d.set_catalog(cat);
        }
    }

    /// Read the unit's definitions (no cache for this firmware yet). Polls pause; commands
    /// queue and run after it; `CancelWalk` stops it between queries.
    fn walk(&mut self, firmware: (u8, u8)) {
        let plan = walk::axe3_plan(catalog::axe3_base());
        let count = plan.blocks.len();
        self.emit(Event::WalkProgress {
            index: 0,
            count,
            records: 0,
        });
        let cancel_flag = AtomicBool::new(false);
        let cancel = &cancel_flag;
        // Only a CancelWalk is reported; a (re)connect, disconnect or shutdown says enough.
        let mut by_user = false;
        let user = &mut by_user;
        let mut queued = Vec::new();
        let q = &mut queued;
        let (ev_tx, repaint, timing) = (self.ev_tx.clone(), self.repaint.clone(), self.timing.walk);
        let rx = &mut self.cmd_rx;
        // `move`: holds `&mut Receiver`, which is Send (a shared `&Receiver` is not).
        let mut before_send = move || {
            loop {
                match rx.try_recv() {
                    Ok(Command::CancelWalk) => {
                        *user = true;
                        cancel.store(true, Ordering::SeqCst);
                    }
                    Ok(c) => {
                        // A (re)connect or disconnect supersedes the walk.
                        if matches!(c, Command::Connect | Command::Disconnect) {
                            cancel.store(true, Ordering::SeqCst);
                        }
                        q.push(c);
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        cancel.store(true, Ordering::SeqCst); // the app is closing
                        break;
                    }
                }
            }
        };
        let mut progress = |p: &walk::WalkProgress| {
            let e = Event::WalkProgress {
                index: p.index,
                count: p.count,
                records: p.records,
            };
            if ev_tx.send(e).is_err() {
                cancel.store(true, Ordering::SeqCst);
            }
            repaint();
        };
        let Some(d) = self.drv.as_mut() else { return };
        let r = d.walk_definitions(&plan, &mut progress, cancel, timing, &mut before_send);
        self.queued.extend(queued);
        self.note_broadcast();
        let records = match r {
            Ok(r) if !r.is_empty() => r,
            Ok(_) => return self.emit(Event::WalkFailed("the unit listed no definitions".into())),
            Err(WalkError::Link(e)) => return self.drop_device(e.to_string()),
            Err(WalkError::Cancelled) if !by_user => return,
            Err(
                e @ (WalkError::NotAlive { .. }
                | WalkError::Timeout { .. }
                | WalkError::Implausible { .. }),
            ) => {
                self.store.mark_failed(firmware, &e.to_string());
                return self.emit(Event::WalkFailed(match e {
                    WalkError::Implausible { .. } => format!("{e}; keeping the built-in catalog"),
                    _ => WALK_SILENT.into(),
                }));
            }
            Err(e) => {
                return self.emit(Event::WalkFailed(format!(
                    "{e}; keeping the built-in catalog"
                )));
            }
        };
        self.silent_polls = 0;
        if let Err(e) = self.store.save(firmware, &records) {
            // The walk is still good for this session; the next connect walks again.
            self.emit(Event::Error(format!(
                "could not save the catalog cache: {e}"
            )));
        }
        self.store.clear_failed(firmware);
        self.built = None; // fresh records (the cache may have been deleted to force this walk)
        let cat = self.build(firmware, &records);
        self.use_catalog(cat);
        self.emit(Event::CatalogReady {
            firmware,
            walked: true,
        });
        self.reread();
    }

    /// Read the preset directory. Polls pause; commands that arrive queue and run after it
    /// (as during the walk). The first unanswered query aborts it with an error.
    fn load_names(&mut self) {
        let mut queued = Vec::new();
        let (ev_tx, repaint, rx) = (&self.ev_tx, &self.repaint, &mut self.cmd_rx);
        let Some(d) = self.drv.as_mut() else { return };
        let mut progress = |i: u16| {
            if i.is_multiple_of(64) {
                let _ = ev_tx.send(Event::PresetNamesProgress(i));
                repaint();
            }
            while let Ok(c) = rx.try_recv() {
                queued.push(c);
            }
        };
        let r = d.preset_names(PRESET_COUNT, &mut progress);
        self.queued.extend(queued);
        self.note_broadcast();
        match r {
            Ok(names) => {
                self.silent_polls = 0;
                self.preset_names = Some(names.clone());
                self.emit(Event::PresetNames(names));
            }
            Err(e) => self.fail(e),
        }
    }

    /// Re-read preset name and grid.
    fn reread(&mut self) {
        if let Some((number, name)) = self.with(|d| d.preset_ref()) {
            self.last_preset = Some((number, name.clone()));
            self.emit(Event::Preset { number, name });
        }
        // ponytail: commands are not read during a dump (worst case 3 x 5 s, about 16 s);
        // check cmd_rx between retries if that hurts.
        if let Some((body, blocks)) = self.with(|d| d.grid()) {
            self.outputs = body
                .grid
                .iter()
                .map(|c| c.effect_id)
                .filter(|e| axe3::OUTPUT_EIDS.contains(e))
                .collect();
            self.outputs.sort_unstable();
            self.emit(Event::Grid { body, blocks });
        }
    }

    fn exec(&mut self, c: Command) {
        match c {
            Command::Connect => return self.connect(),
            Command::CancelWalk => return, // no walk running
            Command::Capture(on) => {
                self.capture = on;
                return self.apply_tap();
            }
            Command::SetCalibration(c) => {
                if let Some(d) = self.drv.as_mut() {
                    d.set_calibration(c.clone());
                }
                self.calibration = c;
                return;
            }
            Command::Disconnect => {
                if self.drv.is_some() {
                    self.drop_device("disconnected".into());
                }
                return;
            }
            _ if self.drv.is_none() => {
                if !self.not_connected_reported {
                    self.not_connected_reported = true;
                    self.emit(Event::Error("not connected".into()));
                }
                return;
            }
            _ => {}
        }
        // Edits to the edit buffer make it differ from the stored preset until a save or a
        // preset switch. Host writes only: edits on the unit's panel are not seen.
        let edits = matches!(
            c,
            Command::SetParam { .. }
                | Command::SetBypass { .. }
                | Command::SetChannel { .. }
                | Command::SetType { .. }
                | Command::GridEdit(_)
                | Command::SetSceneName(..)
                | Command::SetPresetName(_)
        );
        if edits || matches!(c, Command::SelectPreset(_)) {
            self.set_edited(edits);
        }
        match c {
            Command::SavePreset {
                from,
                slot,
                overwrite,
            } => {
                if let Some(name) = self.with(|d| d.save_preset(from, slot, overwrite)) {
                    self.set_edited(false);
                    let mut renamed = vec![(slot, name)];
                    if slot != from {
                        // Go on with the saved copy, so that later edits belong to it.
                        self.with(|d| match d.preset_ref()? {
                            (n, _) if n != slot => d.select_preset(slot),
                            _ => Ok(()),
                        });
                        // The list may show an unsaved rename at the slot left behind.
                        renamed.extend(self.with(|d| d.stored_name(from)).map(|n| (from, n)));
                    }
                    if let Some(names) = self.preset_names.as_mut() {
                        for (i, name) in renamed {
                            if let Some(old) = names.get_mut(usize::from(i)) {
                                *old = name;
                            }
                        }
                        let names = names.clone();
                        self.emit(Event::PresetNames(names));
                    }
                }
                self.request_refresh();
            }
            Command::ReadDefinitions => {
                if let Some(fw) = self.firmware
                    && !matches!(self.store, Store::Off)
                {
                    self.store.clear_failed(fw);
                    self.walk(fw);
                }
            }
            Command::Refresh => self.request_refresh(),
            Command::LoadPresetNames => self.load_names(),
            Command::ReadNam(eid) => {
                let texts = self.with(|d| {
                    Ok(NAM_PARAMS
                        .filter(|p| !(8..10).contains(p))
                        .filter_map(|p| d.value_text(eid, p).ok().map(|t| (p, t)))
                        .collect())
                });
                if let Some(texts) = texts {
                    self.emit(Event::NamBlock { eid, texts });
                }
            }
            Command::SendNam(frames) => {
                let sent = self.with(|d| d.send_nam(&frames)).ok_or(());
                let hex = |f: Vec<u8>| f.iter().map(|b| format!("{b:02x}")).collect();
                self.emit(Event::NamSent(
                    sent.map(|r| r.into_iter().map(hex).collect()),
                ));
            }
            Command::SetParam { eid, pid, value } => {
                if self.with(|d| d.set_param(eid, pid, value)).is_some() {
                    // The unit broadcasts nothing after host writes; confirm once the run ends.
                    self.settle_at = Some(Instant::now() + self.timing.settle);
                    self.emit(Event::ParamAck { eid, pid, value });
                }
            }
            Command::SetType { eid, value } => {
                // Re-read even on failure: the UI holds the block stale until the next grid.
                self.with(|d| d.set_type(eid, value));
                self.request_refresh();
            }
            Command::SetBypass { eid, bypassed } => {
                if self.with(|d| d.set_bypass(eid, bypassed)).is_some() {
                    self.request_refresh();
                }
            }
            Command::SetChannel { eid, ch } => {
                if self.with(|d| d.set_channel(eid, ch)).is_some() {
                    self.request_refresh();
                }
            }
            Command::SetScene(i) => {
                self.with(|d| d.set_scene(i));
            }
            Command::GridEdit(edits) => {
                // In order; the first failure stops the rest. Re-read even on failure: a
                // stopped edit may have done its first steps.
                for e in edits {
                    if self.with(|d| d.grid_edit(e)).is_none() {
                        break;
                    }
                }
                self.request_refresh();
            }
            Command::SetSceneName(i, n) => {
                self.with(|d| d.set_scene_name(i, &n));
            }
            Command::SelectPreset(n) => {
                // Re-read even on failure: the UI clears the panel until the next grid.
                self.with(|d| d.select_preset(n));
                self.request_refresh();
            }
            Command::SetPresetName(n) => {
                // The slot as known when the write is handled, before polls can move it.
                let slot = self.last_preset.as_ref().map(|p| usize::from(p.0));
                if self.with(|d| d.set_preset_name(&n)).is_some() {
                    let n = axe3::sent_name(&n); // what the unit now holds
                    if let (Some(names), Some(i)) = (self.preset_names.as_mut(), slot)
                        && let Some(old) = names.get_mut(i)
                    {
                        *old = n;
                        let names = names.clone();
                        self.emit(Event::PresetNames(names));
                    }
                    self.request_refresh();
                }
            }
            Command::SetTempo(b) => {
                self.with(|d| d.set_tempo(b));
            }
            Command::TapTempo => {
                self.with(|d| d.tap_tempo());
            }
            Command::FcEdit(e) => {
                // Read back even on failure: a stopped name may be half written.
                self.with(|d| super::fc::apply(d, &e));
                if e.changes_layouts() {
                    let cfg = self.with(super::fc::read).map(Box::new);
                    self.emit(Event::Fc(cfg));
                } else if let Some(shown) = self.with(super::fc::read_shown) {
                    self.emit(Event::FcShown(shown));
                }
            }
            Command::ReadFc => {
                let cfg = self.with(super::fc::read).map(Box::new);
                self.emit(Event::Fc(cfg));
            }
            Command::Tuner(on) => {
                if self.with(|d| d.tuner_on(on)).is_some() {
                    self.tuner = on;
                }
            }
            Command::Connect
            | Command::Disconnect
            | Command::Capture(_)
            | Command::SetCalibration(_)
            | Command::CancelWalk => unreachable!(),
        }
    }

    /// Wait up to `wait` for an unsolicited frame, then take whatever else is queued;
    /// the driver notes broadcasts (see `note_broadcast`).
    fn listen(&mut self, wait: Duration) {
        let mut wait = wait;
        while self.with(|d| d.recv_idle(wait)).flatten().is_some() {
            wait = Duration::ZERO;
        }
    }

    /// Tuner at 20 Hz while on; tempo, scene and preset every second, emitted when changed.
    /// A preset change (from the unit's footswitches) also re-reads the grid.
    /// A poll failure is reported once after 3 in a row; a dead link at once;
    /// `dead_after` slow-poll timeouts in a row as a disconnect (tuner misses don't count).
    fn poll(&mut self) {
        let now = Instant::now();
        if self.tuner && now >= self.next_tuner {
            self.next_tuner = now + self.timing.tuner;
            if let Some(hz) = self.poll_one(TUNER_POLL, "tuner", |d| d.tuner_hz()) {
                self.emit(Event::TunerHz(hz));
            }
        }
        if !self.outputs.is_empty() && now >= self.next_meters {
            self.next_meters = now + self.timing.meters;
            let mut levels = Vec::new();
            for eid in self.outputs.clone() {
                let read = |d: &mut Axe3Driver| {
                    Ok((
                        d.meter(eid, axe3::OUTPUT_VU_LEFT)?,
                        d.meter(eid, axe3::OUTPUT_VU_RIGHT)?,
                    ))
                };
                let Some((l, r)) = self.poll_one(METER_POLL, "meter", read) else {
                    break;
                };
                levels.push((eid, axe3::meter_db(l), axe3::meter_db(r)));
            }
            if !levels.is_empty() {
                self.emit(Event::Meters(levels));
            }
        }
        if self.drv.is_some() && now >= self.next_slow {
            self.next_slow = now + self.timing.slow;
            if let Some(t) = self.poll_one(1, "tempo", |d| d.get_tempo())
                && self.last_tempo.replace(t) != Some(t)
            {
                self.emit(Event::Tempo(t));
            }
            if let Some(s) = self.poll_one(2, "scene", |d| d.get_scene())
                && self.last_scene.replace(s) != Some(s)
            {
                self.emit(Event::Scene(s));
            }
            if let Some(p) = self.poll_one(3, "preset", |d| d.preset_ref())
                && self.last_preset.as_ref() != Some(&p)
            {
                self.last_preset = Some(p.clone());
                self.emit(Event::Preset {
                    number: p.0,
                    name: p.1,
                });
                self.request_refresh();
            }
        }
    }

    // ponytail: the tuner page can stall replies for a moment; only slow polls detect a dead unit.
    fn poll_one<T>(
        &mut self,
        kind: usize,
        what: &str,
        f: impl FnOnce(&mut Axe3Driver) -> Result<T, DriverError>,
    ) -> Option<T> {
        let r = f(self.drv.as_mut()?);
        self.note_broadcast();
        self.note_poll(kind, what, r)
    }

    fn note_poll<T>(&mut self, kind: usize, what: &str, r: Result<T, DriverError>) -> Option<T> {
        match r {
            Ok(v) => {
                self.poll_fails[kind] = 0;
                self.silent_polls = 0;
                Some(v)
            }
            Err(e @ DriverError::Link(_)) => {
                self.fail(e);
                None
            }
            Err(DriverError::Timeout(_))
                if !is_fast(kind) && self.silent_polls + 1 >= self.timing.dead_after =>
            {
                self.drop_device("device not responding".into());
                None
            }
            Err(e) => {
                if !is_fast(kind) && matches!(e, DriverError::Timeout(_)) {
                    self.silent_polls += 1;
                }
                self.poll_fails[kind] = self.poll_fails[kind].saturating_add(1);
                if self.poll_fails[kind] == 3 {
                    self.emit(Event::Error(format!("{what} poll failing: {e}")));
                }
                None
            }
        }
    }
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
