//! Worker tests: a FakeLink-backed unit driven through the command channel.

use super::*;
use crate::codec::axe3;
use crate::device::fake::FakeLink;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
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
    /// Port open, unit silent: sends vanish, nothing is received (an unplug ALSA hides).
    mute: Arc<AtomicBool>,
    /// Drop only tuner polls (a unit busy with the tuner page, otherwise alive).
    mute_tuner: Arc<AtomicBool>,
    /// Definition-walk queries still answered (0: none, as FakeLink).
    walk_budget: Arc<AtomicUsize>,
    /// Each preset-name query takes 1 ms (so a command can land mid-load).
    slow_names: Arc<AtomicBool>,
}

impl TestLink {
    fn new() -> Self {
        TestLink {
            fake: FakeLink::from_preset_file("tests/fixtures/axe3/gift-of-tone.syx").unwrap(),
            inject: Default::default(),
            dead: Default::default(),
            broadcast_on_tempo: Default::default(),
            mute: Default::default(),
            mute_tuner: Default::default(),
            walk_budget: Default::default(),
            slow_names: Default::default(),
        }
    }

    /// A unit that also answers the definition walk: one float param per block.
    fn walking() -> Self {
        let l = Self::new();
        l.walk_budget.store(usize::MAX, Ordering::SeqCst);
        l
    }
}

/// A fn 0x01 self-describe query (definition, enum label, value view), never a write.
fn is_walk_query(f: &[u8]) -> bool {
    f.len() == 23 && f[5] == 0x01 && matches!(f[6], 0x1c | 0x1f | 0x00) && f[7] == 0
}

fn is_name_query(f: &[u8]) -> bool {
    f.len() == 23 && f[5] == 0x01 && f[6] == axe3::SUB_PRESET_NAME
}

fn is_def_query(f: &[u8]) -> bool {
    is_walk_query(f) && f[6] == 0x1c
}

fn walk_reply(f: &[u8]) -> Vec<u8> {
    use crate::codec::sysex::decode14;
    use crate::device::walk::tests::{def_raw, reply};
    let (view, block, param) = (f[6], decode14(f[8], f[9]), decode14(f[10], f[11]));
    match (view, param) {
        (0x1c, 0) => reply(
            0x1c,
            block,
            0,
            &def_raw(u32::from(block) + 1, 0.0, 10.0, true),
        ),
        (0x1c, _) => reply(0x1c, block, param, &[]),
        _ => reply(view, block, param, b"1.0 dB\0"),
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
        if is_walk_query(frame) {
            let left = self.walk_budget.load(Ordering::SeqCst);
            self.walk_budget
                .store(left.saturating_sub(1), Ordering::SeqCst);
            if left > 0 {
                self.inject.lock().unwrap().push_back(walk_reply(frame));
            }
            return self.fake.send(frame); // recorded; FakeLink answers it nothing
        }
        if is_name_query(frame) && self.slow_names.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        if self.mute.load(Ordering::SeqCst)
            || (self.mute_tuner.load(Ordering::SeqCst) && frame == axe3::build_tuner_poll())
        {
            return Ok(());
        }
        self.fake.send(frame)
    }
    fn recv(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, LinkError> {
        if self.dead.load(Ordering::SeqCst) {
            return Err(LinkError::Closed);
        }
        if self.mute.load(Ordering::SeqCst) {
            std::thread::sleep(timeout);
            return Ok(None);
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
        meters: Duration::from_secs(3600),
        slow: Duration::from_secs(3600),
        debounce: Duration::from_millis(40),
        max_wait: Duration::from_secs(3600),
        settle: Duration::from_millis(40),
        dead_after: 3,
        walk: WalkTiming {
            pace: Duration::ZERO,
            // a walk lasts a little (166 blocks): commands sent mid-walk land mid-walk
            block_pause: Duration::from_millis(3),
            timeout: Duration::from_millis(20),
        },
    }
}

fn start(link: &TestLink, timing: Timing) -> (Sender<Command>, Receiver<Event>) {
    start_store(link, timing, Store::Off)
}

fn start_store(
    link: &TestLink,
    timing: Timing,
    store: Store,
) -> (Sender<Command>, Receiver<Event>) {
    let l = link.clone();
    spawn_with(
        Box::new(move || Ok(Box::new(l.clone()))),
        Arc::new(|| {}),
        timing,
        store,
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
    assert_eq!(
        rx.recv_timeout(T).unwrap(),
        Event::CatalogReady {
            firmware: (33, 1),
            walked: false
        }
    );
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
    (
        tx,
        super::start(cmd_rx, make, Arc::new(|| {}), timing(), Store::Off),
    )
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
        Store::Off,
    );
    // not a timeout: timeouts in a row are a disconnect (see silent_unit_reads_as_disconnected)
    let fail = || Err::<u16, _>(DriverError::InvalidArgument("x"));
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
        Store::Off,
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

#[test]
fn coalesce_folds_consecutive_name_loads_only() {
    let out = coalesce(vec![
        Command::LoadPresetNames,
        Command::LoadPresetNames,
        Command::SelectPreset(1),
        Command::SelectPreset(1),
        Command::LoadPresetNames,
    ]);
    assert_eq!(
        out,
        vec![
            Command::LoadPresetNames,
            Command::SelectPreset(1),
            Command::SelectPreset(1),
            Command::LoadPresetNames
        ]
    );
}

/// Dump requests the unit received (one per grid re-read).
fn dumps(link: &TestLink) -> usize {
    let req = axe3::build_request_preset_dump(axe3::EDIT_BUFFER);
    link.fake.sent().iter().filter(|f| **f == req).count()
}

/// Connect, then wait for the post-connect grid.
fn connected(link: &TestLink, timing: Timing) -> (Sender<Command>, Receiver<Event>) {
    let (tx, rx) = start(link, timing);
    tx.send(Command::Connect).unwrap();
    wait(&rx, is_grid);
    (tx, rx)
}

#[test]
fn block_writes_are_confirmed_by_a_reread() {
    for cmd in [
        Command::SetBypass {
            eid: 46,
            bypassed: true,
        },
        Command::SetType { eid: 66, value: 3 },
        Command::SetChannel { eid: 58, ch: 1 },
        // The test link does not answer the select: the edit stops, the re-read still runs.
        Command::GridEdit(vec![GridEdit::Remove { cell: 14 }]),
    ] {
        let link = TestLink::new();
        let (tx, rx) = connected(&link, timing());
        assert_eq!(dumps(&link), 1);
        tx.send(cmd.clone()).unwrap();
        wait(&rx, is_grid);
        assert_eq!(dumps(&link), 2, "{cmd:?}");
    }
}

#[test]
fn param_run_is_confirmed_by_one_reread_after_it_ends() {
    let link = TestLink::new();
    let t = Timing {
        settle: Duration::from_millis(150),
        ..timing()
    };
    let (tx, rx) = connected(&link, t);
    // a drag: one write every 10 ms, never a 150 ms gap
    for v in 0..20 {
        tx.send(sp(66, 11, v)).unwrap();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(dumps(&link), 1, "re-read during the run");
    wait(&rx, is_grid);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(dumps(&link), 2);
    drop(tx);
    assert_eq!(rx.iter().filter(|e| is_grid(e).is_some()).count(), 0);
}

#[test]
fn preset_change_on_the_unit_rereads() {
    let link = TestLink::new();
    let (_tx, rx) = connected(
        &link,
        Timing {
            slow: Duration::from_millis(30),
            ..timing()
        },
    );
    // the unit changes preset on its own (its name query now answers "Other")
    link.fake
        .clone()
        .send(&axe3::build_set_preset_name("Other"))
        .unwrap();
    wait(&rx, |e| {
        matches!(e, Event::Preset { name, .. } if name == "Other").then_some(())
    });
    wait(&rx, is_grid);
}

#[test]
fn silent_unit_reads_as_disconnected() {
    let link = TestLink::new();
    let (_tx, rx) = connected(
        &link,
        Timing {
            slow: Duration::from_millis(30),
            ..timing()
        },
    );
    link.mute.store(true, Ordering::SeqCst);
    // three 1.2 s query timeouts
    let end = Instant::now() + Duration::from_secs(8);
    loop {
        match rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(Event::Disconnected(why)) => {
                assert_eq!(why, "device not responding");
                break;
            }
            Ok(_) => {}
            Err(e) => panic!("no disconnect: {e}"),
        }
    }
}

#[test]
fn missed_tuner_replies_do_not_disconnect() {
    let link = TestLink::new();
    let (tx, rx) = connected(&link, timing());
    tx.send(Command::Tuner(true)).unwrap();
    wait(&rx, |e| matches!(e, Event::TunerHz(_)).then_some(()));
    link.mute_tuner.store(true, Ordering::SeqCst);
    // well past 3 tuner timeouts (300 ms each)
    let end = Instant::now() + Duration::from_millis(1600);
    while let Ok(e) = rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
        assert!(
            !matches!(e, Event::Disconnected(_)),
            "tuner timeouts dropped the unit"
        );
    }
    link.mute_tuner.store(false, Ordering::SeqCst);
    wait(&rx, |e| matches!(e, Event::TunerHz(_)).then_some(()));
}

#[test]
fn worker_closes_the_tuner_on_shutdown() {
    let link = TestLink::new();
    let (tx, rx) = connected(&link, timing());
    tx.send(Command::Tuner(true)).unwrap();
    wait(&rx, |e| matches!(e, Event::TunerHz(_)).then_some(()));
    drop(tx);
    for _ in rx.iter() {} // until the thread ends
    assert_eq!(
        link.fake.sent().last(),
        Some(&axe3::build_tuner_page_close())
    );
}

// --- definition walk ---------------------------------------------------------------------

fn store_dir(name: &str) -> crate::catalog_store::tests::StoreDir {
    crate::catalog_store::tests::store_dir(&format!("walk-{name}"))
}

/// Next event matching `pick`, waiting long enough for a whole test walk.
fn wait_walk<R>(rx: &Receiver<Event>, mut pick: impl FnMut(&Event) -> Option<R>) -> R {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let left = end.saturating_duration_since(Instant::now());
        let e = rx.recv_timeout(left).expect("event expected");
        if let Some(r) = pick(&e) {
            return r;
        }
    }
}

fn grid_blocks(e: &Event) -> Option<Vec<crate::codec::block_params::DecodedBlock>> {
    match e {
        Event::Grid { blocks, .. } => Some(blocks.clone()),
        _ => None,
    }
}

fn walked(e: &Event) -> Option<()> {
    matches!(e, Event::CatalogReady { walked: true, .. }).then_some(())
}

fn walk_failed(e: &Event) -> Option<String> {
    match e {
        Event::CatalogReady { walked: true, .. } => panic!("the walk must not complete"),
        Event::WalkFailed(m) => Some(m.clone()),
        _ => None,
    }
}

fn started(e: &Event) -> Option<()> {
    matches!(e, Event::WalkProgress { index: 1.., .. }).then_some(())
}

#[test]
fn connect_walks_only_without_cache() {
    let tmp = store_dir("once");
    let dir = tmp.0.clone();
    let file = dir.join("axe3-33.01.json");
    let link = TestLink::walking();
    let (tx, rx) = start_store(&link, timing(), Store::Dir(dir.clone()));
    tx.send(Command::Connect).unwrap();
    wait(&rx, |e| {
        (*e == Event::CatalogReady {
            firmware: (33, 1),
            walked: false,
        })
        .then_some(())
    });
    let before = wait(&rx, grid_blocks);
    wait_walk(&rx, walked);
    assert!(file.exists(), "the walk is cached");
    let after = wait(&rx, grid_blocks); // re-read with the walked catalog
    // The test unit walks param 0 of every block as 0..10: PEQ 1 Frequency 1 (raw at mid-scale)
    // reads 5.0 only through the walked catalog, in the panel's grid as in the driver.
    let peq_freq = |g: &[crate::codec::block_params::DecodedBlock]| {
        let b = g.iter().find(|b| b.effect_id == 54).unwrap();
        b.params
            .iter()
            .find(|p| p.param_id == 0)
            .unwrap()
            .value
            .unwrap()
    };
    assert!((peq_freq(&before) - 200.0).abs() < 1e-6);
    assert!(
        (peq_freq(&after) - 5.0).abs() < 1e-3,
        "{}",
        peq_freq(&after)
    );
    assert!(link.fake.sent().iter().any(|f| is_def_query(f)));
    drop(tx);

    let again = TestLink::walking();
    let (tx, rx) = start_store(&again, timing(), Store::Dir(dir));
    tx.send(Command::Connect).unwrap();
    wait(&rx, is_grid);
    while let Ok(e) = rx.recv_timeout(Duration::from_millis(200)) {
        assert!(!matches!(e, Event::WalkProgress { .. }), "walked again");
    }
    assert!(
        !again.fake.sent().iter().any(|f| is_def_query(f)),
        "no definition query with a cache"
    );
}

#[test]
fn walk_aborts_on_timeout_and_writes_nothing() {
    let tmp = store_dir("timeout");
    let dir = tmp.0.clone();
    let link = TestLink::walking();
    link.walk_budget.store(100, Ordering::SeqCst);
    let (tx, rx) = start_store(&link, timing(), Store::Dir(dir.clone()));
    tx.send(Command::Connect).unwrap();
    assert_eq!(
        wait_walk(&rx, walk_failed),
        "unit stopped answering; power-cycle it if it stays unresponsive"
    );
    assert!(!dir.join("axe3-33.01.json").exists());
    let n = link.fake.sent().iter().filter(|f| is_walk_query(f)).count();
    assert_eq!(n, 101, "the walk stops at the first unanswered query");
    tx.send(Command::Refresh).unwrap(); // still usable on the fallback catalog
    wait(&rx, is_grid);
}

#[test]
fn commands_wait_during_walk() {
    let tmp = store_dir("wait");
    let dir = tmp.0.clone();
    let link = TestLink::walking();
    let (tx, rx) = start_store(&link, timing(), Store::Dir(dir));
    tx.send(Command::Connect).unwrap();
    wait_walk(&rx, started);
    tx.send(sp(66, 1, 1234)).unwrap();
    let mut progress_after = 0;
    wait_walk(&rx, |e| {
        if let Event::ParamAck { .. } = e {
            panic!("the write ran before the walk ended");
        }
        progress_after += usize::from(matches!(e, Event::WalkProgress { .. }));
        walked(e)
    });
    assert!(progress_after > 0, "the write was sent mid-walk");
    wait(&rx, |e| matches!(e, Event::ParamAck { .. }).then_some(()));
    let sent = link.fake.sent();
    let write = axe3::build_set_param(66, 1, 1234);
    let at = sent.iter().position(|f| *f == write).expect("write sent");
    let last_query = sent.iter().rposition(|f| is_walk_query(f)).unwrap();
    assert!(at > last_query, "a write was interleaved into the walk");
}

#[test]
fn cancel_walk_keeps_fallback() {
    let tmp = store_dir("cancel");
    let dir = tmp.0.clone();
    let link = TestLink::walking();
    let (tx, rx) = start_store(&link, timing(), Store::Dir(dir.clone()));
    tx.send(Command::Connect).unwrap();
    wait_walk(&rx, started);
    tx.send(Command::CancelWalk).unwrap();
    let m = wait_walk(&rx, walk_failed);
    assert!(m.contains("cancelled"), "{m}");
    assert!(!dir.join("axe3-33.01.json").exists());
    let n = link.fake.sent().iter().filter(|f| is_def_query(f)).count();
    // a full test walk sends 6219 definition queries (166 blocks); a cancel lands within a block
    assert!(n < 20 * 38, "the walk stopped early ({n} queries)");
    tx.send(Command::Refresh).unwrap();
    wait(&rx, is_grid);
}

#[test]
fn disconnect_during_walk_is_not_a_walk_failure() {
    let tmp = store_dir("disconnect");
    let link = TestLink::walking();
    let (tx, rx) = start_store(&link, timing(), Store::Dir(tmp.0.clone()));
    tx.send(Command::Connect).unwrap();
    wait_walk(&rx, started);
    tx.send(Command::Disconnect).unwrap();
    let why = wait_walk(&rx, |e| match e {
        Event::WalkFailed(m) => panic!("reported as a walk failure: {m}"),
        Event::Disconnected(why) => Some(why.clone()),
        _ => None,
    });
    assert_eq!(why, "disconnected");
    assert!(!tmp.0.join("axe3-33.01.json").exists());
}

fn blocked(e: &Event) -> Option<String> {
    match e {
        Event::WalkProgress { .. } => panic!("walked despite the failure marker"),
        Event::WalkBlocked(m) => Some(m.clone()),
        _ => None,
    }
}

#[test]
fn failed_walk_marks_and_does_not_rewalk() {
    let tmp = store_dir("marked");
    let dir = tmp.0.clone();
    let link = TestLink::walking();
    link.walk_budget.store(100, Ordering::SeqCst);
    let (tx, rx) = start_store(&link, timing(), Store::Dir(dir.clone()));
    tx.send(Command::Connect).unwrap();
    wait_walk(&rx, walk_failed);
    let marker = dir.join("axe3-33.01.failed");
    let v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&marker).expect("marker written")).unwrap();
    let error = v["error"].as_str().unwrap().to_string();
    assert!(error.starts_with("no reply at block"), "{error}");
    assert!(v["failed_at"].as_u64().unwrap() > 0);
    drop(tx);

    let again = TestLink::walking();
    let (tx, rx) = start_store(&again, timing(), Store::Dir(dir.clone()));
    tx.send(Command::Connect).unwrap();
    wait(&rx, is_grid); // usable on the fallback catalog
    assert_eq!(wait(&rx, blocked), error);
    while let Ok(e) = rx.recv_timeout(Duration::from_millis(200)) {
        assert!(!matches!(e, Event::WalkProgress { .. }), "walked again");
    }
    assert!(
        !again.fake.sent().iter().any(|f| is_def_query(f)),
        "no definition query after a failed walk"
    );
    assert!(marker.exists());
    drop(tx);
}

#[test]
fn read_definitions_retries() {
    let tmp = store_dir("retry");
    let dir = tmp.0.clone();
    let cache = dir.join("axe3-33.01.json");
    crate::catalog_store::mark_failed(&cache, "no reply at block 1 param 0").unwrap();
    let link = TestLink::walking();
    let (tx, rx) = start_store(&link, timing(), Store::Dir(dir.clone()));
    tx.send(Command::Connect).unwrap();
    wait(&rx, blocked);
    tx.send(Command::ReadDefinitions).unwrap();
    wait_walk(&rx, walked);
    assert!(!dir.join("axe3-33.01.failed").exists(), "marker removed");
    assert!(cache.exists(), "the retry is cached");
    assert!(link.fake.sent().iter().any(|f| is_def_query(f)));
}

fn names(e: &Event) -> Option<Vec<String>> {
    match e {
        Event::PresetNames(n) => Some(n.clone()),
        _ => None,
    }
}

fn name_queries(link: &TestLink) -> usize {
    link.fake.sent().iter().filter(|f| is_name_query(f)).count()
}

#[test]
fn names_load_once_after_the_first_grid() {
    let link = TestLink::new();
    let (tx, rx) = start(&link, timing());
    tx.send(Command::Connect).unwrap();
    let mut grid_first = false;
    let n = wait(&rx, |e| {
        grid_first |= is_grid(e).is_some();
        names(e)
    });
    assert!(grid_first, "names before the first grid");
    assert_eq!(n.len(), 512);
    assert_eq!(n[0], "Devs Gift Of Tone");
    assert_eq!(n[2], "Still Blue");
    assert_eq!(name_queries(&link), 512, "0..=511, capped at PRESET_COUNT");
    // A re-read (a broadcast-driven refresh) does not reload.
    tx.send(Command::Refresh).unwrap();
    wait(&rx, is_grid);
    assert_eq!(name_queries(&link), 512);
}

#[test]
fn load_preset_names_reloads() {
    let link = TestLink::new();
    let (tx, rx) = connected(&link, timing());
    wait(&rx, names);
    tx.send(Command::LoadPresetNames).unwrap();
    wait(&rx, |e| {
        matches!(e, Event::PresetNamesProgress(0)).then_some(())
    });
    assert_eq!(wait(&rx, names).len(), 512);
    assert_eq!(name_queries(&link), 2 * 512);
}

#[test]
fn rename_updates_the_current_slot() {
    let link = TestLink::new();
    let (tx, rx) = connected(&link, timing());
    wait(&rx, names);
    tx.send(Command::SetPresetName("Renamed".into())).unwrap();
    let n = wait(&rx, names);
    assert_eq!(
        (n.len(), n[0].as_str(), n[2].as_str()),
        (512, "Renamed", "Still Blue")
    );
}

#[test]
fn rename_applies_the_device_limits_locally() {
    let link = TestLink::new();
    let (tx, rx) = connected(&link, timing());
    wait(&rx, names);
    tx.send(Command::SetPresetName("Caf\u{e9}  ".into()))
        .unwrap();
    assert_eq!(wait(&rx, names)[0], "Caf");
    tx.send(Command::SetPresetName(format!(
        "{}  {}",
        "X".repeat(31),
        "Y"
    )))
    .unwrap();
    assert_eq!(wait(&rx, names)[0], "X".repeat(31));
}

#[test]
fn commands_wait_during_name_load() {
    let link = TestLink::new();
    link.slow_names.store(true, Ordering::SeqCst);
    let (tx, rx) = connected(&link, timing());
    wait(&rx, |e| {
        matches!(e, Event::PresetNamesProgress(64)).then_some(())
    });
    tx.send(sp(66, 1, 1234)).unwrap();
    tx.send(sp(66, 1, 1235)).unwrap();
    wait(&rx, |e| {
        assert!(
            !matches!(e, Event::ParamAck { .. }),
            "the write ran before the load ended"
        );
        names(e)
    });
    wait(&rx, |e| matches!(e, Event::ParamAck { .. }).then_some(()));
    let sent = link.fake.sent();
    let at = sent
        .iter()
        .position(|f| *f == axe3::build_set_param(66, 1, 1235))
        .expect("coalesced write sent");
    assert!(at > sent.iter().rposition(|f| is_name_query(f)).unwrap());
    assert!(
        !sent.contains(&axe3::build_set_param(66, 1, 1234)),
        "coalesced"
    );
}

#[test]
fn edits_mark_the_preset_edited_until_it_is_saved_in_place() {
    let link = TestLink::new();
    let (tx, rx) = connected(&link, timing());
    let edited = |e: &Event| match e {
        Event::Edited(b) => Some(*b),
        _ => None,
    };
    tx.send(Command::SetBypass {
        eid: 46,
        bypassed: true,
    })
    .unwrap();
    assert!(wait(&rx, edited));
    tx.send(Command::SavePreset {
        from: 0,
        slot: 0,
        overwrite: true,
    })
    .unwrap();
    assert!(!wait(&rx, edited));
    assert!(link.fake.sent().contains(&axe3::build_store_preset(0)));
    // a preset switch drops the edits too
    tx.send(Command::SetChannel { eid: 58, ch: 1 }).unwrap();
    assert!(wait(&rx, edited));
    tx.send(Command::SelectPreset(3)).unwrap();
    assert!(!wait(&rx, edited));
}

#[test]
fn a_save_to_another_slot_loads_it_and_never_overwrites_unasked() {
    let link = TestLink::new();
    let (tx, rx) = connected(&link, timing());
    let save = |from, slot, overwrite| {
        tx.send(Command::SavePreset {
            from,
            slot,
            overwrite,
        })
        .unwrap()
    };
    let error = |e: &Event| match e {
        Event::Error(e) => Some(e.clone()),
        _ => None,
    };
    save(0, 2, false); // the fake's slot 2 holds "Still Blue"
    assert!(wait(&rx, error).contains("not empty"));
    save(7, 300, true); // the unit is on preset 0
    assert!(wait(&rx, error).contains("changed preset"));
    let stores = |f: &Vec<u8>| f[5] == 0x01 && f[6] == axe3::SUB_STORE_PRESET;
    assert!(!link.fake.sent().iter().any(stores), "nothing stored");

    save(0, 300, false);
    let end = Instant::now() + Duration::from_secs(5);
    let select = axe3::build_switch_preset(300);
    while !link.fake.sent().contains(&select) {
        assert!(Instant::now() < end, "slot 300 not loaded");
        std::thread::sleep(Duration::from_millis(5));
    }
    let sent = link.fake.sent();
    let at = |f: &Vec<u8>| sent.iter().position(|s| s == f);
    assert!(at(&axe3::build_store_preset(300)).expect("stored") < at(&select).unwrap());
}

#[test]
fn nam_transfers_go_out_whole_or_not_at_all() {
    use crate::codec::nam;
    let link = TestLink::new();
    let (tx, rx) = connected(&link, timing());
    let image = vec![0x1234_5678; nam::IMAGE_WORDS];
    let frames = nam::transfer(&image, nam::Target::Slot(3), axe3::MODEL);
    // 130 frames paced by the driver's NAM gap: longer than `wait` allows.
    let nam_sent = |rx: &Receiver<Event>| loop {
        match rx.recv_timeout(Duration::from_secs(20)).expect("NamSent") {
            Event::NamSent(r) => break r,
            _ => continue,
        }
    };
    let sent_nam = |link: &TestLink| {
        link.fake
            .sent()
            .iter()
            .filter(|f| [nam::FN_HEADER, nam::FN_DATA, nam::FN_FOOTER].contains(&f[5]))
            .count()
    };
    // Broken (no footer): refused before anything is sent.
    tx.send(Command::SendNam(frames[..129].to_vec())).unwrap();
    let r = nam_sent(&rx);
    assert_eq!(r, Err(()));
    assert_eq!(sent_nam(&link), 0);
    tx.send(Command::SendNam(frames.clone())).unwrap();
    let r = nam_sent(&rx);
    assert_eq!(r, Ok(vec![])); // the fake unit answers nothing
    let out: Vec<_> = link
        .fake
        .sent()
        .into_iter()
        .filter(|f| [nam::FN_HEADER, nam::FN_DATA, nam::FN_FOOTER].contains(&f[5]))
        .collect();
    assert_eq!(out, frames);
}
