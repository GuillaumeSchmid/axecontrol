//! Device worker thread: owns the driver, takes `Command`s from the UI, emits `Event`s.
//! Behaviour per the Task 8 brief and controller rulings (coalescing, broadcast refresh,
//! polling, capture, Link error = device gone).

use super::driver::{Axe3Driver, DriverError};
use super::link::{Dir, Link, LinkError};
use crate::calibration::Calibration;
use crate::catalog;
use crate::codec::block_params::DecodedBlock;
use crate::codec::body::PresetBody;
use std::sync::Arc;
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
    SetSceneName(u8, String),
    SelectPreset(u16),
    SetPresetName(String),
    SetTempo(u16),
    TapTempo,
    Tuner(bool),
    Capture(bool),
    /// Replace the writable-override set; applied now and after every reconnect.
    SetCalibration(Calibration),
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
    /// The write was sent; the device does not acknowledge writes, so this is not a
    /// device acknowledgement.
    ParamAck {
        eid: u16,
        pid: u16,
        value: u16,
    },
    Error(String),
    Frame {
        dir: Dir,
        at: Instant,
        bytes: Vec<u8>,
    },
}

/// Called after every emitted event, from the worker thread and the capture tap.
pub type Repaint = Arc<dyn Fn() + Send + Sync>;

pub type MakeLink = Box<dyn Fn() -> Result<Box<dyn Link>, LinkError> + Send>;

/// Loop intervals; tests shrink them.
#[derive(Clone, Copy)]
pub(crate) struct Timing {
    /// Longest wait on the link per loop turn (bounds command latency).
    pub idle: Duration,
    pub tuner: Duration,
    /// Tempo and scene polls.
    pub slow: Duration,
    /// Refresh this long after the last broadcast seen.
    pub debounce: Duration,
    /// A steady broadcast stream cannot delay the refresh past this, measured from the first.
    pub max_wait: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            idle: Duration::from_millis(20),
            tuner: Duration::from_millis(50),
            slow: Duration::from_secs(1),
            debounce: Duration::from_millis(100),
            max_wait: Duration::from_millis(500),
        }
    }
}

pub fn spawn(make_link: MakeLink, repaint: Repaint) -> (Sender<Command>, Receiver<Event>) {
    spawn_with(make_link, repaint, Timing::default())
}

pub(crate) fn spawn_with(
    make_link: MakeLink,
    repaint: Repaint,
    timing: Timing,
) -> (Sender<Command>, Receiver<Event>) {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    (cmd_tx, start(cmd_rx, make_link, repaint, timing))
}

/// Start the worker on an existing command channel (tests pre-fill it).
pub(crate) fn start(
    cmd_rx: Receiver<Command>,
    make_link: MakeLink,
    repaint: Repaint,
    timing: Timing,
) -> Receiver<Event> {
    let (ev_tx, ev_rx) = mpsc::channel();
    let w = Worker::new(cmd_rx, ev_tx, make_link, repaint, timing);
    std::thread::spawn(move || w.run());
    ev_rx
}

struct Worker {
    cmd_rx: Receiver<Command>,
    ev_tx: Sender<Event>,
    repaint: Repaint,
    make_link: MakeLink,
    timing: Timing,
    drv: Option<Axe3Driver>,
    capture: bool,
    calibration: Calibration,
    tuner: bool,
    /// When to re-read the preset (debounced broadcasts, explicit requests).
    refresh_at: Option<Instant>,
    /// When the pending refresh was first requested (caps the debounce).
    refresh_first: Option<Instant>,
    /// One "not connected" error per drained batch.
    not_connected_reported: bool,
    /// Consecutive failed polls: tuner, tempo, scene.
    poll_fails: [u8; 3],
    /// False once the UI dropped the event receiver.
    alive: bool,
    last_tempo: Option<u16>,
    last_scene: Option<u8>,
    next_tuner: Instant,
    next_slow: Instant,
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
    ) -> Self {
        let now = Instant::now();
        Worker {
            cmd_rx,
            ev_tx,
            repaint,
            make_link,
            timing,
            drv: None,
            capture: false,
            calibration: Calibration::default(),
            tuner: false,
            refresh_at: None,
            refresh_first: None,
            not_connected_reported: false,
            poll_fails: [0; 3],
            alive: true,
            last_tempo: None,
            last_scene: None,
            next_tuner: now,
            next_slow: now,
        }
    }

    fn run(mut self) {
        while self.alive {
            let mut batch = Vec::new();
            if self.drv.is_none() {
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
    fn fail(&mut self, e: DriverError) {
        if matches!(e, DriverError::Link(_)) {
            self.drv = None;
            self.tuner = false;
            self.emit(Event::Disconnected(e.to_string()));
        } else {
            self.emit(Event::Error(e.to_string()));
        }
    }

    fn with<T>(&mut self, f: impl FnOnce(&mut Axe3Driver) -> Result<T, DriverError>) -> Option<T> {
        let r = f(self.drv.as_mut()?);
        self.note_broadcast();
        match r {
            Ok(v) => Some(v),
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
            catalog::axe3(),
            self.calibration.clone(),
        ));
        self.apply_tap();
        let Some((model, firmware)) = self.with(|d| d.identify()) else {
            if self.drv.take().is_some() {
                self.emit(Event::Disconnected("device did not identify".into()));
            }
            return;
        };
        self.tuner = false;
        self.refresh_at = None;
        self.refresh_first = None;
        self.poll_fails = [0; 3];
        self.last_tempo = None;
        self.last_scene = None;
        let now = Instant::now();
        (self.next_tuner, self.next_slow) = (now, now);
        // ponytail: the link has no port name; add one to `Link` when the UI shows it.
        self.emit(Event::Connected {
            port: "Axe-Fx III".into(),
            model,
            firmware,
        });
        self.reread();
    }

    /// Re-read preset name and grid.
    fn reread(&mut self) {
        if let Some((number, name)) = self.with(|d| d.preset_ref()) {
            self.emit(Event::Preset { number, name });
        }
        // ponytail: commands are not read during a dump (worst case 3 x 5 s, about 16 s);
        // check cmd_rx between retries if that hurts.
        if let Some((body, blocks)) = self.with(|d| d.grid()) {
            self.emit(Event::Grid { body, blocks });
        }
    }

    fn exec(&mut self, c: Command) {
        match c {
            Command::Connect => return self.connect(),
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
                if self.drv.take().is_some() {
                    self.tuner = false;
                    self.emit(Event::Disconnected("disconnected".into()));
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
        match c {
            Command::Refresh => self.request_refresh(),
            Command::SetParam { eid, pid, value } => {
                if self.with(|d| d.set_param(eid, pid, value)).is_some() {
                    self.emit(Event::ParamAck { eid, pid, value });
                }
            }
            Command::SetType { eid, value } => {
                self.with(|d| d.set_type(eid, value));
            }
            Command::SetBypass { eid, bypassed } => {
                self.with(|d| d.set_bypass(eid, bypassed));
            }
            Command::SetChannel { eid, ch } => {
                self.with(|d| d.set_channel(eid, ch));
            }
            Command::SetScene(i) => {
                self.with(|d| d.set_scene(i));
            }
            Command::SetSceneName(i, n) => {
                self.with(|d| d.set_scene_name(i, &n));
            }
            Command::SelectPreset(n) => {
                if self.with(|d| d.select_preset(n)).is_some() {
                    self.request_refresh();
                }
            }
            Command::SetPresetName(n) => {
                if self.with(|d| d.set_preset_name(&n)).is_some() {
                    self.request_refresh();
                }
            }
            Command::SetTempo(b) => {
                self.with(|d| d.set_tempo(b));
            }
            Command::TapTempo => {
                self.with(|d| d.tap_tempo());
            }
            Command::Tuner(on) => {
                if self.with(|d| d.tuner_on(on)).is_some() {
                    self.tuner = on;
                }
            }
            Command::Connect
            | Command::Disconnect
            | Command::Capture(_)
            | Command::SetCalibration(_) => unreachable!(),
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

    /// Tuner at 20 Hz while on; tempo and scene every second, emitted when changed.
    /// A poll failure is reported once after 3 in a row; a dead link at once.
    fn poll(&mut self) {
        let now = Instant::now();
        if self.tuner && now >= self.next_tuner {
            self.next_tuner = now + self.timing.tuner;
            if let Some(hz) = self.poll_one(0, "tuner", |d| d.tuner_hz()) {
                self.emit(Event::TunerHz(hz));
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
        }
    }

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
                Some(v)
            }
            Err(e @ DriverError::Link(_)) => {
                self.fail(e);
                None
            }
            Err(e) => {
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
mod tests {
    use super::*;
    use crate::codec::axe3;
    use crate::device::fake::FakeLink;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    const T: Duration = Duration::from_secs(1);

    /// FakeLink plus injectable unsolicited frames and a kill switch.
    #[derive(Clone)]
    struct TestLink {
        fake: FakeLink,
        inject: Arc<Mutex<VecDeque<Vec<u8>>>>,
        dead: Arc<AtomicBool>,
        /// Queue a broadcast ahead of the reply to a tempo query.
        broadcast_on_tempo: Arc<AtomicBool>,
    }

    impl TestLink {
        fn new() -> Self {
            TestLink {
                fake: FakeLink::from_preset_file("tests/fixtures/axe3/gift-of-tone.syx").unwrap(),
                inject: Default::default(),
                dead: Default::default(),
                broadcast_on_tempo: Default::default(),
            }
        }
    }

    impl Link for TestLink {
        fn send(&mut self, frame: &[u8]) -> Result<(), LinkError> {
            if self.dead.load(Ordering::SeqCst) {
                return Err(LinkError::Closed);
            }
            if self.broadcast_on_tempo.load(Ordering::SeqCst) && frame == axe3::build_get_tempo() {
                self.inject.lock().unwrap().push_back(broadcast());
            }
            self.fake.send(frame)
        }
        fn recv(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, LinkError> {
            if self.dead.load(Ordering::SeqCst) {
                return Err(LinkError::Closed);
            }
            if let Some(f) = self.inject.lock().unwrap().pop_front() {
                return Ok(Some(f));
            }
            self.fake.recv(timeout)
        }
    }

    fn timing() -> Timing {
        Timing {
            idle: Duration::from_millis(20),
            tuner: Duration::from_millis(20),
            slow: Duration::from_secs(3600),
            debounce: Duration::from_millis(40),
            max_wait: Duration::from_secs(3600),
        }
    }

    fn start(link: &TestLink, timing: Timing) -> (Sender<Command>, Receiver<Event>) {
        let l = link.clone();
        spawn_with(
            Box::new(move || Ok(Box::new(l.clone()))),
            Arc::new(|| {}),
            timing,
        )
    }

    /// Next event matching `pick`, skipping others.
    fn wait<R>(rx: &Receiver<Event>, mut pick: impl FnMut(&Event) -> Option<R>) -> R {
        let end = Instant::now() + T;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let e = rx.recv_timeout(left).expect("event expected");
            if let Some(r) = pick(&e) {
                return r;
            }
        }
    }

    fn is_grid(e: &Event) -> Option<()> {
        matches!(e, Event::Grid { .. }).then_some(())
    }

    fn broadcast() -> Vec<u8> {
        crate::codec::sysex::build(axe3::MODEL, 0x74, &[0x42, 0, 0x24, 2, 7])
    }

    #[test]
    fn worker_connects_and_emits_grid() {
        let link = TestLink::new();
        let (tx, rx) = start(&link, timing());
        tx.send(Command::Connect).unwrap();
        assert!(matches!(
            rx.recv_timeout(T).unwrap(),
            Event::Connected {
                model: 0x10,
                firmware: (33, 1),
                ..
            }
        ));
        assert!(matches!(
            rx.recv_timeout(T).unwrap(),
            Event::Preset { number: 0, .. }
        ));
        assert!(matches!(rx.recv_timeout(T).unwrap(), Event::Grid { .. }));
    }

    /// Start a worker whose command queue already holds `cmds` (nothing races the drain).
    fn start_prefilled(link: &TestLink, cmds: Vec<Command>) -> (Sender<Command>, Receiver<Event>) {
        let (tx, cmd_rx) = mpsc::channel();
        for c in cmds {
            tx.send(c).unwrap();
        }
        let l = link.clone();
        let make: MakeLink = Box::new(move || Ok(Box::new(l.clone())));
        (tx, super::start(cmd_rx, make, Arc::new(|| {}), timing()))
    }

    fn sp(eid: u16, pid: u16, value: u16) -> Command {
        Command::SetParam { eid, pid, value }
    }

    /// Frames among `want` that reached the link, in order.
    fn sent_among(link: &TestLink, want: &[Vec<u8>]) -> Vec<Vec<u8>> {
        link.fake
            .sent()
            .into_iter()
            .filter(|f| want.contains(f))
            .collect()
    }

    #[test]
    fn worker_coalesces_param_sets() {
        let link = TestLink::new();
        let mut cmds = vec![Command::Connect, sp(66, 11, 0)];
        cmds.extend((1..50).map(|v| sp(66, 11, v)));
        let (_tx, rx) = start_prefilled(&link, cmds);
        wait(&rx, |e| matches!(e, Event::ParamAck { .. }).then_some(()));
        let all: Vec<_> = (0..50).map(|v| axe3::build_set_param(66, 11, v)).collect();
        assert_eq!(sent_among(&link, &all), [axe3::build_set_param(66, 11, 49)]);
    }

    #[test]
    fn worker_does_not_coalesce_across_a_channel_change() {
        let link = TestLink::new();
        let (_tx, rx) = start_prefilled(
            &link,
            vec![
                Command::Connect,
                sp(66, 11, 1),
                Command::SetChannel { eid: 66, ch: 1 },
                sp(66, 11, 2),
            ],
        );
        wait(&rx, |e| {
            matches!(e, Event::ParamAck { value: 2, .. }).then_some(())
        });
        let want = vec![
            axe3::build_set_param(66, 11, 1),
            axe3::build_set_channel(66, 1),
            axe3::build_set_param(66, 11, 2),
        ];
        assert_eq!(sent_among(&link, &want), want);
    }

    #[test]
    fn worker_reports_not_connected_once_per_batch() {
        let link = TestLink::new();
        let (tx, rx) = start_prefilled(
            &link,
            vec![
                Command::SetTempo(100),
                Command::SetScene(1),
                Command::TapTempo,
            ],
        );
        wait(&rx, |e| matches!(e, Event::Error(_)).then_some(()));
        drop(tx);
        assert!(rx.iter().all(|e| !matches!(e, Event::Error(_))));
    }

    #[test]
    fn worker_refreshes_after_broadcast_seen_inside_a_request() {
        let link = TestLink::new();
        link.broadcast_on_tempo.store(true, Ordering::SeqCst);
        let (tx, rx) = start(&link, timing());
        tx.send(Command::Connect).unwrap();
        wait(&rx, is_grid);
        // the post-connect tempo poll received the broadcast mid-request, not while idle
        wait(&rx, is_grid);
    }

    #[test]
    fn worker_debounces_spread_out_broadcasts() {
        let link = TestLink::new();
        let t = Timing {
            debounce: Duration::from_millis(150),
            ..timing()
        };
        let (tx, rx) = start(&link, t);
        tx.send(Command::Connect).unwrap();
        wait(&rx, is_grid);
        for _ in 0..3 {
            link.inject.lock().unwrap().push_back(broadcast());
            std::thread::sleep(Duration::from_millis(30));
        }
        std::thread::sleep(Duration::from_millis(300));
        drop(tx);
        let grids = rx
            .iter()
            .filter(|e| matches!(e, Event::Grid { .. }))
            .count();
        assert_eq!(grids, 1);
    }

    #[test]
    fn debounce_caps_wait_under_steady_broadcasts() {
        let link = TestLink::new();
        let t = Timing {
            debounce: Duration::from_millis(150),
            max_wait: Duration::from_millis(300),
            ..timing()
        };
        let (tx, rx) = start(&link, t);
        tx.send(Command::Connect).unwrap();
        wait(&rx, is_grid);
        // a broadcast every 30 ms never leaves a 150 ms gap; only the cap can fire the refresh
        let end = Instant::now() + Duration::from_millis(900);
        let mut grids = 0;
        while Instant::now() < end {
            link.inject.lock().unwrap().push_back(broadcast());
            std::thread::sleep(Duration::from_millis(30));
            grids += rx
                .try_iter()
                .filter(|e| matches!(e, Event::Grid { .. }))
                .count();
        }
        assert!(grids >= 1, "refresh starved by the broadcast stream");
        drop(tx);
    }

    #[test]
    fn worker_reports_poll_failures_after_three() {
        let (_tx, cmd_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        let mut w = Worker::new(
            cmd_rx,
            ev_tx,
            Box::new(|| Err(LinkError::Closed)),
            Arc::new(|| {}),
            timing(),
        );
        let fail = || Err::<u16, _>(DriverError::Timeout("x"));
        for _ in 0..2 {
            w.note_poll(1, "tempo", fail());
        }
        assert!(ev_rx.try_recv().is_err());
        w.note_poll(1, "tempo", Ok(1)); // success resets
        for _ in 0..3 {
            w.note_poll(1, "tempo", fail());
        }
        assert!(matches!(ev_rx.try_recv(), Ok(Event::Error(_))));
        assert!(ev_rx.try_recv().is_err());
    }

    #[test]
    fn worker_repaints_for_capture_frames() {
        use std::sync::atomic::AtomicUsize;
        let link = TestLink::new();
        let n = Arc::new(AtomicUsize::new(0));
        let n2 = n.clone();
        let (tx, cmd_rx) = mpsc::channel();
        let l = link.clone();
        let make: MakeLink = Box::new(move || Ok(Box::new(l.clone())));
        let rx = super::start(
            cmd_rx,
            make,
            Arc::new(move || {
                n2.fetch_add(1, Ordering::SeqCst);
            }),
            timing(),
        );
        tx.send(Command::Capture(true)).unwrap();
        tx.send(Command::Connect).unwrap();
        let mut events = 0;
        wait(&rx, |e| {
            events += 1;
            is_grid(e)
        });
        drop(tx);
        events += rx.iter().count();
        // every event, frames included, got one repaint (the thread has exited by now)
        assert!(events > 3);
        assert_eq!(n.load(Ordering::SeqCst), events);
    }

    #[test]
    fn worker_rereads_on_state_broadcast() {
        let link = TestLink::new();
        let (tx, rx) = start(&link, timing());
        tx.send(Command::Connect).unwrap();
        wait(&rx, is_grid);
        link.inject
            .lock()
            .unwrap()
            .extend((0..5).map(|_| broadcast()));
        wait(&rx, is_grid);
        // the burst was one refresh
        assert!(rx.recv_timeout(Duration::from_millis(150)).is_err());
    }

    #[test]
    fn worker_reports_disconnect_when_link_dies() {
        let link = TestLink::new();
        let (tx, rx) = start(&link, timing());
        tx.send(Command::Connect).unwrap();
        wait(&rx, is_grid);
        link.dead.store(true, Ordering::SeqCst);
        wait(&rx, |e| matches!(e, Event::Disconnected(_)).then_some(()));
        link.dead.store(false, Ordering::SeqCst);
        tx.send(Command::Connect).unwrap();
        wait(&rx, |e| matches!(e, Event::Connected { .. }).then_some(()));
        wait(&rx, is_grid);
    }

    #[test]
    fn worker_exits_when_command_sender_drops() {
        let link = TestLink::new();
        let (tx, rx) = start(&link, timing());
        tx.send(Command::Connect).unwrap();
        wait(&rx, is_grid);
        drop(tx);
        // the thread owns the event sender; it closes when the thread ends
        let end = Instant::now() + T;
        while Instant::now() < end {
            if let Err(mpsc::RecvTimeoutError::Disconnected) =
                rx.recv_timeout(Duration::from_millis(50))
            {
                return;
            }
        }
        panic!("worker still running");
    }

    #[test]
    fn worker_errors_stay_connected() {
        let link = TestLink::new();
        let (tx, rx) = start(&link, timing());
        tx.send(Command::Connect).unwrap();
        wait(&rx, is_grid);
        tx.send(Command::SetParam {
            eid: 134,
            pid: 3,
            value: 1,
        })
        .unwrap(); // roster-only
        wait(&rx, |e| matches!(e, Event::Error(_)).then_some(()));
        tx.send(Command::Refresh).unwrap();
        wait(&rx, is_grid);
    }

    #[test]
    fn worker_set_calibration_unlocks_roster_param() {
        let link = TestLink::new();
        let (tx, rx) = start(&link, timing());
        tx.send(Command::Connect).unwrap();
        wait(&rx, is_grid);
        let frame = axe3::build_set_param(134, 3, 1);
        tx.send(sp(134, 3, 1)).unwrap();
        wait(&rx, |e| matches!(e, Event::Error(_)).then_some(()));
        assert!(sent_among(&link, std::slice::from_ref(&frame)).is_empty());
        let mut cal = Calibration::default();
        cal.verified.insert(("VOCODER".into(), 3));
        tx.send(Command::SetCalibration(cal.clone())).unwrap();
        tx.send(sp(134, 3, 1)).unwrap();
        wait(&rx, |e| matches!(e, Event::ParamAck { .. }).then_some(()));
        assert_eq!(sent_among(&link, std::slice::from_ref(&frame)).len(), 1);
        // Survives a reconnect.
        tx.send(Command::Connect).unwrap();
        wait(&rx, is_grid);
        tx.send(sp(134, 3, 1)).unwrap();
        wait(&rx, |e| matches!(e, Event::ParamAck { .. }).then_some(()));
        assert_eq!(sent_among(&link, &[frame]).len(), 2);
    }

    #[test]
    fn worker_capture_survives_reconnect() {
        let link = TestLink::new();
        let (tx, rx) = start(&link, timing());
        tx.send(Command::Capture(true)).unwrap();
        tx.send(Command::Connect).unwrap();
        let first_tx = wait(&rx, |e| match e {
            Event::Frame {
                dir: Dir::Tx,
                bytes,
                ..
            } => Some(bytes.clone()),
            _ => None,
        });
        assert_eq!(first_tx, crate::codec::sysex::build_identify_broadcast());
        wait(&rx, is_grid);
        tx.send(Command::Capture(false)).unwrap();
        tx.send(Command::Refresh).unwrap();
        wait(&rx, is_grid); // refresh done; the tap was removed before it ran
        while rx.try_recv().is_ok() {}
        tx.send(Command::Refresh).unwrap();
        // events after this point: Preset and Grid only, no frames
        loop {
            match rx.recv_timeout(T).unwrap() {
                Event::Frame { .. } => panic!("capture still on"),
                Event::Grid { .. } => break,
                _ => {}
            }
        }
    }

    #[test]
    fn worker_polls_emit_only_on_change() {
        let link = TestLink::new();
        let (tx, rx) = start(
            &link,
            Timing {
                slow: Duration::from_millis(30),
                ..timing()
            },
        );
        tx.send(Command::Connect).unwrap();
        std::thread::sleep(Duration::from_millis(250));
        drop(tx);
        let evs: Vec<_> = rx.iter().collect();
        let n = |f: fn(&Event) -> bool| evs.iter().filter(|e| f(e)).count();
        assert_eq!(n(|e| matches!(e, Event::Tempo(120))), 1);
        assert_eq!(n(|e| matches!(e, Event::Scene(0))), 1);
    }

    #[test]
    fn tuner_command_opens_page() {
        let link = TestLink::new();
        let (tx, rx) = start(&link, timing());
        tx.send(Command::Connect).unwrap();
        wait(&rx, is_grid);
        tx.send(Command::Tuner(true)).unwrap();
        let open = axe3::build_tuner_page_open();
        let end = Instant::now() + T;
        while !link.fake.sent().contains(&open) {
            assert!(Instant::now() < end, "tuner page never opened");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn coalesce_folds_runs_and_stops_at_barriers() {
        let sp = |pid, value| Command::SetParam { eid: 1, pid, value };
        let out = coalesce(vec![
            sp(1, 0),
            sp(2, 0),
            sp(1, 5),
            sp(2, 6),
            Command::TapTempo,
            sp(1, 7),
            sp(1, 8),
        ]);
        assert_eq!(out, vec![sp(1, 5), sp(2, 6), Command::TapTempo, sp(1, 8)]);
    }
}
