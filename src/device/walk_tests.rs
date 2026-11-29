//! Walk tests: replays of a real 33.02 walk (tools/live-walk/walk.ts, upstream liveWalk) and
//! synthetic units for the ceilings, the timeout abort and cancellation.

use super::*;
use crate::catalog::axe3_base;
use crate::codec::sysex;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::Ordering;

fn hex(b: &[u8]) -> String {
    b.iter()
        .map(|x| format!("{x:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn unhex(s: &str) -> Vec<u8> {
    s.split(' ')
        .map(|h| u8::from_str_radix(h, 16).unwrap())
        .collect()
}

fn timing() -> WalkTiming {
    WalkTiming {
        pace: Duration::ZERO,
        block_pause: Duration::ZERO,
        timeout: Duration::from_millis(20),
    }
}

fn firmware_reply() -> Vec<u8> {
    sysex::build(MODEL, 0x08, &[33, 2])
}

/// Answers each tx of a fixture with its recorded rx, and panics on any tx that is not the
/// fixture's next one. A firmware alive check is answered once the fixture is used up.
struct ReplayLink {
    frames: Vec<(bool, Vec<u8>)>, // (is_tx, bytes)
    pos: usize,
    txs: usize,
    queue: VecDeque<Vec<u8>>,
    /// Stop answering after this many walk queries (the unit going silent).
    mute_after: Option<usize>,
    /// Raised on the walk query with this index (0-based).
    cancel_at: Option<(usize, Arc<AtomicBool>)>,
}

impl ReplayLink {
    fn new(name: &str) -> Self {
        let text = std::fs::read_to_string(format!("tests/fixtures/axe3/walk/{name}.frames.jsonl"))
            .unwrap();
        let frames = text
            .lines()
            .map(|l| {
                let v: serde_json::Value = serde_json::from_str(l).unwrap();
                (v["dir"] == "tx", unhex(v["hex"].as_str().unwrap()))
            })
            .collect();
        ReplayLink {
            frames,
            pos: 0,
            txs: 0,
            queue: VecDeque::new(),
            mute_after: None,
            cancel_at: None,
        }
    }

    fn assert_done(&self) {
        assert_eq!(
            self.pos,
            self.frames.len(),
            "walk ended early; expected next tx {}",
            self.next_tx()
        );
    }

    fn next_tx(&self) -> String {
        self.frames
            .get(self.pos)
            .map_or("<end of fixture>".into(), |f| hex(&f.1))
    }
}

impl Link for ReplayLink {
    fn send(&mut self, frame: &[u8]) -> Result<(), LinkError> {
        if frame.get(5) == Some(&0x08) {
            assert_eq!(
                self.pos,
                self.frames.len(),
                "alive check mid-block; expected tx {}",
                self.next_tx()
            );
            self.queue.push_back(firmware_reply());
            return Ok(());
        }
        if let Some((n, c)) = &self.cancel_at
            && self.txs == *n
        {
            c.store(true, Ordering::SeqCst);
        }
        self.txs += 1;
        if self.mute_after.is_some_and(|m| self.txs > m) {
            return Ok(());
        }
        let (is_tx, want) = self
            .frames
            .get(self.pos)
            .unwrap_or_else(|| panic!("walk sent {} past the end of the fixture", hex(frame)));
        assert!(*is_tx, "fixture out of step at frame {}", self.pos);
        assert_eq!(
            hex(frame),
            hex(want),
            "tx #{} diverges from upstream (frame {})",
            self.txs - 1,
            self.pos
        );
        self.pos += 1;
        while let Some((false, rx)) = self.frames.get(self.pos) {
            self.queue.push_back(rx.clone());
            self.pos += 1;
        }
        Ok(())
    }

    fn recv(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, LinkError> {
        Ok(self.queue.pop_front())
    }
}

fn fixture_records(name: &str) -> Vec<WalkRecord> {
    let text =
        std::fs::read_to_string(format!("tests/fixtures/axe3/walk/{name}.records.json")).unwrap();
    let v: Vec<serde_json::Value> = serde_json::from_str(&text).unwrap();
    v.iter()
        .map(|r| {
            let f = |k: &str| r[k].as_f64().unwrap() as f32;
            WalkRecord {
                block: r["block"].as_u64().unwrap() as u16,
                id: r["id"].as_u64().unwrap() as u16,
                tc: r["tc"].as_u64().unwrap() as u32,
                min: f("min"),
                max: f("max"),
                def: f("def"),
                step: f("step"),
                labels: (r["kind"] == "enum").then(|| {
                    r["values"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|s| s.as_str().unwrap().to_string())
                        .collect()
                }),
                unit: r["unit"].as_str().map(String::from),
            }
        })
        .collect()
}

fn plan(block: u16, bound: u16, known: Option<u16>) -> WalkPlan {
    WalkPlan {
        blocks: vec![block],
        bound: BTreeMap::from([(block, bound)]),
        known: known
            .map(|k| BTreeMap::from([(block, k)]))
            .unwrap_or_default(),
    }
}

fn replay(name: &str, p: WalkPlan) {
    let mut link = ReplayLink::new(name);
    let got = walk(
        &mut link,
        &p,
        &mut |_| {},
        &AtomicBool::new(false),
        timing(),
    )
    .unwrap();
    link.assert_done();
    assert_eq!(got, fixture_records(name));
}

#[test]
fn replay_input_37() {
    replay("input-37", plan(37, 127, None));
}

#[test]
fn replay_reverb_66() {
    replay("reverb-66", plan(66, 127, None));
}

#[test]
fn replay_controllers_2_extended() {
    replay("controllers-2-ext", plan(2, 209, Some(178)));
}

/// A self-describe reply frame (`inner` header + septet stream of `raw`).
pub(crate) fn reply(view: u8, block: u16, param: u16, raw: &[u8]) -> Vec<u8> {
    let cnt = raw.len() as u16;
    let mut inner = vec![
        view,
        0,
        (block & 0x7f) as u8,
        (block >> 7) as u8,
        (param & 0x7f) as u8,
        (param >> 7) as u8,
    ];
    inner.extend([0; 7]);
    inner.extend([(cnt & 0x7f) as u8, (cnt >> 7) as u8]);
    inner.extend(sysex::pack_septets_chunked(raw));
    sysex::build(MODEL, 0x01, &inner)
}

/// What a synthetic unit answers to a definition query.
enum Ans {
    /// A float record with this symbol id and `(min, max)`.
    Float(u32, f32, f32),
    /// The empty-slot definition (typecode 0, all-zero body) under this id.
    Empty(u32),
    /// A no-payload reply.
    End,
    /// An echo-matching but truncated reply.
    Truncated,
}

pub(crate) fn def_raw(id: u32, min: f32, max: f32, body: bool) -> Vec<u8> {
    let mut raw = Vec::new();
    raw.extend(id.to_le_bytes());
    raw.extend(if body { 0x20u32 } else { 0 }.to_le_bytes());
    let f = if body {
        [min, max, 1.0, 1.0, 0.5]
    } else {
        [0.0; 5]
    };
    for x in f {
        raw.extend(x.to_le_bytes());
    }
    raw.extend([0; 8]);
    raw
}

/// A unit whose definitions come from `defs`; values read "1.0 dB". Records every query.
struct SynthUnit {
    defs: fn(u16, u16) -> Ans,
    queue: VecDeque<Vec<u8>>,
    max_param: BTreeMap<u16, u16>,
    sent: usize,
}

impl SynthUnit {
    fn new(defs: fn(u16, u16) -> Ans) -> Self {
        SynthUnit {
            defs,
            queue: VecDeque::new(),
            max_param: BTreeMap::new(),
            sent: 0,
        }
    }
}

impl Link for SynthUnit {
    fn send(&mut self, f: &[u8]) -> Result<(), LinkError> {
        self.sent += 1;
        if f[5] == 0x08 {
            self.queue.push_back(firmware_reply());
            return Ok(());
        }
        let (view, block, param) = (
            f[6],
            sysex::decode14(f[8], f[9]),
            sysex::decode14(f[10], f[11]),
        );
        let m = self.max_param.entry(block).or_default();
        *m = (*m).max(param);
        let r = match (view, (self.defs)(block, param)) {
            (0x1c, Ans::Float(id, lo, hi)) => reply(0x1c, block, param, &def_raw(id, lo, hi, true)),
            (0x1c, Ans::Empty(id)) => reply(0x1c, block, param, &def_raw(id, 0.0, 0.0, false)),
            (0x1c, Ans::End) => reply(0x1c, block, param, &[]),
            (0x1c, Ans::Truncated) => {
                let mut r = reply(0x1c, block, param, &[]);
                r.drain(14..r.len() - 2);
                r
            }
            _ => reply(view, block, param, b"1.0 dB\0"),
        };
        self.queue.push_back(r);
        Ok(())
    }

    fn recv(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>, LinkError> {
        Ok(self.queue.pop_front())
    }
}

/// A distinct valid float record forever, except every 7th param (truncated reply).
fn endless(block: u16, param: u16) -> Ans {
    if param % 7 == 3 {
        Ans::Truncated
    } else {
        Ans::Float((u32::from(block) << 16) | (u32::from(param) + 1), 0.0, 10.0)
    }
}

#[test]
fn plan_never_exceeds_ceilings() {
    let p = axe3_plan(axe3_base());
    assert_eq!(p.bound[&1], 165);
    assert!(!p.known.contains_key(&1));
    assert_eq!((p.bound[&2], p.known[&2]), (209, 178));
    assert_eq!((p.bound[&58], p.known[&58]), (173, 142));
    assert_eq!(p.bound[&37], 127);
    assert!(!p.known.contains_key(&37));
    for b in [0, 170, 174, 190, 195, 199, 200] {
        assert!(!p.blocks.contains(&b), "block {b} must not be walked");
    }
    let want: Vec<u16> = (1..=160).chain([162, 166, 178, 182, 186, 191]).collect();
    assert_eq!(p.blocks, want);
    for b in &p.blocks {
        assert!(p.bound[b] <= 255);
    }

    let mut unit = SynthUnit::new(endless);
    let recs = walk(
        &mut unit,
        &p,
        &mut |_| {},
        &AtomicBool::new(false),
        timing(),
    )
    .unwrap();
    assert!(!recs.is_empty());
    for (b, m) in &unit.max_param {
        assert!(p.blocks.contains(b), "queried unplanned block {b}");
        assert_eq!(
            *m, p.bound[b],
            "block {b} walked to {m}, bound {}",
            p.bound[b]
        );
    }
    assert_eq!(unit.max_param.len(), p.blocks.len());
}

#[test]
fn walk_aborts_on_timeout() {
    let mut link = ReplayLink::new("input-37");
    link.mute_after = Some(5);
    let sixth = link.frames.iter().filter(|f| f.0).nth(5).unwrap().1.clone();
    let err = walk(
        &mut link,
        &plan(37, 127, None),
        &mut |_| {},
        &AtomicBool::new(false),
        timing(),
    )
    .unwrap_err();
    match err {
        WalkError::Timeout { block, param } => {
            assert_eq!((block, param), (37, sysex::decode14(sixth[10], sixth[11])));
        }
        e => panic!("expected a timeout, got {e:?}"),
    }
    assert_eq!(link.txs, 6, "no query after the timeout");
}

#[test]
fn cancel_stops_between_queries() {
    let cancel = Arc::new(AtomicBool::new(false));
    let mut link = ReplayLink::new("input-37");
    link.cancel_at = Some((3, cancel.clone()));
    let err = walk(
        &mut link,
        &plan(37, 127, None),
        &mut |_| {},
        &cancel,
        timing(),
    )
    .unwrap_err();
    assert!(matches!(err, WalkError::Cancelled), "{err:?}");
    assert_eq!(
        link.txs, 4,
        "the query in flight completes, no further one is sent"
    );
}

#[test]
fn not_alive_after_block_aborts() {
    struct Mute(ReplayLink);
    impl Link for Mute {
        fn send(&mut self, f: &[u8]) -> Result<(), LinkError> {
            if f[5] == 0x08 { Ok(()) } else { self.0.send(f) }
        }
        fn recv(&mut self, t: Duration) -> Result<Option<Vec<u8>>, LinkError> {
            self.0.recv(t)
        }
    }
    let mut link = Mute(ReplayLink::new("input-37"));
    let err = walk(
        &mut link,
        &plan(37, 127, None),
        &mut |_| {},
        &AtomicBool::new(false),
        timing(),
    )
    .unwrap_err();
    assert!(
        matches!(err, WalkError::NotAlive { after_block: 37 }),
        "{err:?}"
    );
}

#[test]
fn decode_never_panics() {
    let mut s = 0x1234_5678u32;
    let mut next = || {
        s = s.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (s >> 16) as u8
    };
    for len in 0..120 {
        for _ in 0..50 {
            let mut f: Vec<u8> = (0..len).map(|_| next() & 0x7f).collect();
            if len > 6 {
                f[..6].copy_from_slice(&[0xf0, 0, 1, 0x74, 0x10, 1]);
                f[6] = [0x1c, 0x1f, 0x00][usize::from(next()) % 3];
                *f.last_mut().unwrap() = 0xf7;
            }
            let _ = decode_reply(&f);
            let _ = is_no_payload(&f);
        }
    }
}

#[test]
fn implausible_past_127_aborts() {
    fn junk_at_130(_: u16, p: u16) -> Ans {
        match p {
            130 => Ans::Float(9999, 5.0, 1.0), // min > max
            _ => Ans::Float(u32::from(p) + 1, 0.0, 10.0),
        }
    }
    let mut unit = SynthUnit::new(junk_at_130);
    let err = walk(
        &mut unit,
        &plan(2, 209, Some(178)),
        &mut |_| {},
        &AtomicBool::new(false),
        timing(),
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            WalkError::Implausible {
                block: 2,
                param: 130
            }
        ),
        "{err:?}"
    );
    assert_eq!(unit.max_param[&2], 130, "no query above the junk reply");
}

#[test]
fn implausible_below_128_is_an_absent_slot() {
    fn junk_at_5(_: u16, p: u16) -> Ans {
        match p {
            5 => Ans::Float(9999, 5.0, 1.0),
            0..=9 => Ans::Float(u32::from(p) + 1, 0.0, 10.0),
            _ => Ans::End,
        }
    }
    let mut unit = SynthUnit::new(junk_at_5);
    let recs = walk(
        &mut unit,
        &plan(37, 127, None),
        &mut |_| {},
        &AtomicBool::new(false),
        timing(),
    )
    .unwrap();
    let ids: Vec<u16> = recs.iter().map(|r| r.id).collect();
    assert_eq!(ids, [0, 1, 2, 3, 4, 6, 7, 8, 9]);
}

#[test]
fn known_size_bridges_a_long_gap() {
    // Real 0..=9, 50 empty slots, real 60..=99, past the table only no-payload replies.
    fn sparse(_: u16, p: u16) -> Ans {
        match p {
            0..=9 | 60..=99 => Ans::Float(u32::from(p) + 1, 0.0, 10.0),
            10..=59 => Ans::Empty(0),
            _ => Ans::End,
        }
    }
    let mut unit = SynthUnit::new(sparse);
    let recs = walk(
        &mut unit,
        &plan(2, 160, Some(100)),
        &mut |_| {},
        &AtomicBool::new(false),
        timing(),
    )
    .unwrap();
    let ids: Vec<u16> = recs.iter().map(|r| r.id).collect();
    let want: Vec<u16> = (0..=9).chain(60..=99).collect();
    assert_eq!(
        ids, want,
        "the gap is not placeholders, the late rows are found"
    );
    assert_eq!(
        unit.max_param[&2], 131,
        "a fresh stop run of 32 past the known size"
    );

    // Without the known size the stop run ends the block inside the gap.
    let mut unit = SynthUnit::new(sparse);
    let recs = walk(
        &mut unit,
        &plan(2, 160, None),
        &mut |_| {},
        &AtomicBool::new(false),
        timing(),
    )
    .unwrap();
    assert_eq!(recs.len(), 10);
    assert_eq!(unit.max_param[&2], 41);
}

#[test]
fn ask_refuses_out_of_plan_queries() {
    let mut unit = SynthUnit::new(endless);
    let cancel = AtomicBool::new(false);
    let mut w = Walker {
        link: &mut unit,
        cancel: &cancel,
        timing: timing(),
        bound: 10,
    };
    assert!(w.ask(&query(VIEW_DEFINITION, 37, 10, 0), 37, 10).is_ok());
    for (b, p) in [(37, 11), (0, 0), (170, 0), (190, 0), (199, 1)] {
        let err = w.ask(&query(VIEW_DEFINITION, b, p, 0), b, p).unwrap_err();
        assert!(
            matches!(err, WalkError::OutOfBounds { block, param } if (block, param) == (b, p)),
            "{err:?}"
        );
    }
    assert_eq!(unit.sent, 1, "refused queries never reach the link");
}
