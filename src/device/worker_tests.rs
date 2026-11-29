//! Worker tests: a FakeLink-backed unit driven through the command channel.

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
    /// Port open, unit silent: sends vanish, nothing is received (an unplug ALSA hides).
    mute: Arc<AtomicBool>,
    /// Drop only tuner polls (a unit busy with the tuner page, otherwise alive).
    mute_tuner: Arc<AtomicBool>,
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
        slow: Duration::from_secs(3600),
        debounce: Duration::from_millis(40),
        max_wait: Duration::from_secs(3600),
        settle: Duration::from_millis(40),
        dead_after: 3,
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
        assert!(!matches!(e, Event::Disconnected(_)), "tuner timeouts dropped the unit");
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
