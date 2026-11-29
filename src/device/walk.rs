//! Read-only live definition walk of the Axe-Fx III: asks the unit to describe its own params.
//! Ported from forgefx-midi v0.7.0 (Apache-2.0) cache/liveWalk.ts (read-only path of
//! `liveWalkDetailed`, its codec and pseudo-definition rules), cache/gen3WalkModel.ts (label
//! typecode classes) and ForgeFX server/services/deviceCache.ts (`walkBlockLimits`,
//! `extensionWalkLimits`, `lastLowContiguousId`) for the per-block ceilings.
//!
//! Only queries go out: fn 0x01 views 0x1c (definition), 0x1f (enum label), 0x00 (formatted
//! value) and fn 0x08 (firmware, the alive check after each block). Nothing is written.
//! Departure from upstream: the first unanswered query aborts the walk (no retry, no liveness
//! re-read), so a unit that may be freezing gets no further traffic.
#![cfg_attr(not(test), allow(dead_code))] // wired into the connect flow by the cache task

use super::link::{Link, LinkError, Request, request};
use crate::catalog::Catalog;
use crate::codec::axe3::MODEL;
use crate::codec::sysex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const FN_SELFDESCRIBE: u8 = 0x01;
const VIEW_DEFINITION: u8 = 0x1c;
const VIEW_ENUM_LABEL: u8 = 0x1f;
const VIEW_VALUE: u8 = 0x00;

/// liveWalk.ts defaults: read-only ceiling, stop run (= placeholder run limit), probe depth, label cap.
const READ_ONLY_MAX_PARAM_ID: u16 = 127;
const EXTENDED_MAX_PARAM_ID: u16 = 255;
const ABSENT_RUN_LIMIT: u16 = 32;
const PLACEHOLDER_RUN_LIMIT: i32 = 32;
const BLOCK_PROBE_DEPTH: u16 = 4;
const ENUM_COUNT_CAP: f64 = 1024.0;
/// deviceCache.ts `WALK_BOUND_MARGIN`.
const BOUND_MARGIN: u16 = 32;
/// System selector, Scene MIDI, foot controller, action and roster blocks: never queried,
/// whatever the plan says.
const NEVER_WALKED: [u16; 7] = [0, 170, 174, 190, 195, 199, 200];
/// ForgeFX production `abortOnImplausibleFrom` (deviceCache.ts, `WALK_MAX_PARAM_ID + 1`): junk
/// past the validated envelope aborts the walk instead of being skipped.
const ABORT_IMPLAUSIBLE_FROM: u16 = 128;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WalkRecord {
    pub block: u16,
    pub id: u16,
    pub tc: u32,
    pub min: f32,
    pub max: f32,
    pub def: f32,
    pub step: f32,
    /// `Some` for an enum record (possibly empty), `None` for a float one.
    pub labels: Option<Vec<String>>,
    pub unit: Option<String>,
}

/// Blocks to walk, each one's highest param id (inclusive) and, for a table walked without the
/// stop run, its known size.
#[derive(Debug, Clone, PartialEq)]
pub struct WalkPlan {
    pub blocks: Vec<u16>,
    pub bound: BTreeMap<u16, u16>,
    pub known: BTreeMap<u16, u16>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WalkProgress {
    pub block: u16,
    /// Blocks done so far.
    pub index: usize,
    pub count: usize,
    pub records: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct WalkTiming {
    /// Before every query.
    pub pace: Duration,
    /// After every block.
    pub block_pause: Duration,
    /// Per query.
    pub timeout: Duration,
}

impl Default for WalkTiming {
    /// ForgeFX production pacing.
    fn default() -> Self {
        WalkTiming {
            pace: Duration::from_millis(3),
            block_pause: Duration::from_millis(150),
            timeout: Duration::from_millis(1000),
        }
    }
}

#[derive(thiserror::Error, Debug)]
pub enum WalkError {
    #[error(transparent)]
    Link(#[from] LinkError),
    #[error("no reply at block {block} param {param}")]
    Timeout { block: u16, param: u16 },
    #[error("the unit stopped answering after block {after_block}; it may need a power cycle")]
    NotAlive { after_block: u16 },
    #[error("walk cancelled")]
    Cancelled,
    #[error("implausible definition reply at block {block} param {param}; walk aborted")]
    Implausible { block: u16, param: u16 },
    #[error("refused a query outside the walk plan: block {block} param {param}")]
    OutOfBounds { block: u16, param: u16 },
}

// ---------------------------------------------------------------------------------------------
// Plan (deviceCache.ts walkBlockLimits / extensionWalkLimits, read-only)
// ---------------------------------------------------------------------------------------------

/// 1..=160 plus the first instances above 160 the editor carries; 170/174/195 (action and
/// roster blocks) and 190/199/200 left out. Ceilings from the base catalog's ids per family.
pub fn axe3_plan(base: &Catalog) -> WalkPlan {
    let blocks: Vec<u16> = (1..=160).chain([162, 166, 178, 182, 186, 191]).collect();
    let mut plan = WalkPlan {
        blocks,
        bound: BTreeMap::new(),
        known: BTreeMap::new(),
    };
    for &b in &plan.blocks {
        let mut ids: Vec<u16> = base
            .family_for_effect(b)
            .map(|(f, _)| {
                base.params_for(&f.family)
                    .map(|p| p.param_id)
                    .filter(|&i| i < 0xff00)
                    .collect()
            })
            .unwrap_or_default();
        ids.sort_unstable();
        ids.dedup();
        let (bound, known) = table_limits(&ids);
        plan.bound.insert(b, bound);
        if let Some(k) = known {
            plan.known.insert(b, k);
        }
    }
    plan
}

/// `(ceiling, known size)` of a table from its sorted ids.
fn table_limits(ids: &[u16]) -> (u16, Option<u16>) {
    let (Some(&first), Some(&max)) = (ids.first(), ids.last()) else {
        return (READ_ONLY_MAX_PARAM_ID, None);
    };
    // lastLowContiguousId: the id before the first gap wider than the margin.
    let mut low = first;
    for &id in ids {
        if id - low > BOUND_MARGIN {
            break;
        }
        low = id;
    }
    if low != max {
        return ((low + BOUND_MARGIN).min(EXTENDED_MAX_PARAM_ID), None);
    }
    let size = max + 1;
    if size > READ_ONLY_MAX_PARAM_ID + 1 {
        (
            (size - 1 + BOUND_MARGIN).min(EXTENDED_MAX_PARAM_ID),
            Some(size),
        )
    } else {
        (READ_ONLY_MAX_PARAM_ID, None)
    }
}

// ---------------------------------------------------------------------------------------------
// Codec (buildQuery, decodeReply, isNoPayloadReply)
// ---------------------------------------------------------------------------------------------

/// Header `u16 view | u16 block | u16 param | u32 sub | u16 | u16 n`, each a septet pair.
fn query(view: u8, block: u16, param: u16, sub: u32) -> Vec<u8> {
    let mut body = [0u8; 15];
    body[0] = view & 0x7f;
    body[2] = (block & 0x7f) as u8;
    body[3] = ((block >> 7) & 0x7f) as u8;
    body[4] = (param & 0x7f) as u8;
    body[5] = ((param >> 7) & 0x7f) as u8;
    body[6] = (sub & 0x7f) as u8;
    body[7] = ((sub >> 7) & 0x7f) as u8;
    sysex::build(MODEL, FN_SELFDESCRIBE, &body)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Enum,
    Int,
    Float,
}

/// A decoded view-0x1c record: `u32 id, u32 tc, f32 min, max, scale, def, step, u32 label table, u32 flags`.
#[derive(Debug, Clone)]
struct Def {
    id: u32,
    tc: u32,
    min: f32,
    max: f32,
    /// Reads like the param's default raw value; not stored.
    scale: f32,
    def: f32,
    step: f32,
    label_table: u32,
    kind: Kind,
}

#[derive(Debug)]
enum Reply {
    Def(Def),
    Label(String),
    Value(String),
    Text,
}

fn integral(x: f32) -> bool {
    x.is_finite() && x == x.round()
}

fn classify_kind(min: f32, max: f32, scale: f32, step: f32) -> Kind {
    if step == 0.0 && scale == 0.0 && integral(min) && integral(max) {
        Kind::Enum
    } else if step != 0.0 && integral(step) && step >= 1.0 {
        Kind::Int
    } else {
        Kind::Float
    }
}

/// The self-describe inner bytes (`frame[6..n-2]`) of a func-0x01 frame, unchecked checksum (as upstream).
fn inner(f: &[u8]) -> Option<&[u8]> {
    let n = f.len();
    let ok = n >= 10
        && f[..4] == [0xf0, 0x00, 0x01, 0x74]
        && f[5] == FN_SELFDESCRIBE
        && f[n - 1] == 0xf7;
    ok.then(|| &f[6..n - 2])
}

/// Count-driven decode of one reply; `None` for no payload or anything unrecognised.
fn decode_reply(f: &[u8]) -> Option<Reply> {
    let inner = inner(f)?;
    if inner.len() < 15 {
        return None;
    }
    let view = inner[0];
    let cnt = usize::from(inner[13]) | usize::from(inner[14]) << 7;
    if cnt < 1 {
        return None;
    }
    let septets = (cnt * 8).div_ceil(7);
    let raw = sysex::unpack_septets_chunked(inner.get(15..15 + septets)?, cnt)?;
    if view == VIEW_DEFINITION && cnt == 36 {
        let u = |o: usize| u32::from_le_bytes([raw[o], raw[o + 1], raw[o + 2], raw[o + 3]]);
        let fl = |o: usize| f32::from_bits(u(o));
        let (min, max, scale, def, step) = (fl(8), fl(12), fl(16), fl(20), fl(24));
        if [min, max, scale, def, step].iter().all(|x| x.is_finite()) {
            return Some(Reply::Def(Def {
                id: u(0),
                tc: u(4),
                min,
                max,
                scale,
                def,
                step,
                label_table: u(28),
                kind: classify_kind(min, max, scale, step),
            }));
        }
    }
    // A NUL-terminated printable string; only the value view may carry more fields after the NUL.
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    let clean = end > 0 && (view == VIEW_VALUE || raw[end..].iter().all(|&b| b == 0));
    if !clean || !raw[..end].iter().all(|&c| (0x20..0x7f).contains(&c)) {
        return None;
    }
    let s = String::from_utf8_lossy(&raw[..end]).into_owned();
    Some(match view {
        VIEW_ENUM_LABEL => Reply::Label(s),
        VIEW_VALUE => Reply::Value(s),
        _ => Reply::Text,
    })
}

/// A definition reply with payload count 0: how a table answers past its end. (The `inner[6]`
/// 1/3 guard is upstream's legacy sentinel check, kept for parity.)
fn is_no_payload(f: &[u8]) -> bool {
    inner(f).is_some_and(|i| {
        i.len() >= 15
            && i[0] == VIEW_DEFINITION
            && !matches!(i[6], 1 | 3)
            && (u16::from(i[13]) | u16::from(i[14]) << 7) == 0
    })
}

// ---------------------------------------------------------------------------------------------
// Pseudo definitions (judgeDefinition) and label gating (couldBeEnum)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
enum Verdict {
    Real,
    Empty,
    EndMarker,
    Duplicate,
    /// Junk floats / typecode or `min > max` (upstream's `implausible` count).
    Implausible,
}

/// Non-zero symbol ids seen in a block: the bodies of real definitions carrying each, `None` once
/// an end marker carried it.
type SeenIds = HashMap<u32, Option<Vec<Def>>>;

fn same_body(a: &Def, b: &Def) -> bool {
    a.tc == b.tc
        && a.min == b.min
        && a.max == b.max
        && a.scale == b.scale
        && a.def == b.def
        && a.step == b.step
}

fn is_filler(d: &Def) -> bool {
    d.tc == 0 && d.min == 0.0 && d.max == 0.0 && d.def == 0.0 && d.step == 0.0
}

/// isGarbageDefinition: implausible typecode or near-zero junk floats.
fn is_garbage(d: &Def) -> bool {
    let junk = |x: f32| !x.is_finite() || (x != 0.0 && f64::from(x).abs() < 1e-9);
    d.tc > 0x3fff || [d.min, d.max, d.def, d.step, d.scale].into_iter().any(junk)
}

fn judge(d: &Def, seen: &SeenIds, continues_known_table: bool) -> Verdict {
    if is_filler(d) {
        return if d.id == 0 {
            Verdict::Empty
        } else {
            Verdict::EndMarker
        };
    }
    if is_garbage(d) {
        return Verdict::Implausible;
    }
    if d.id != 0
        && let Some(bodies) = seen.get(&d.id)
        && (!continues_known_table
            || bodies
                .as_ref()
                .is_none_or(|bs| bs.iter().any(|b| same_body(b, d))))
    {
        return Verdict::Duplicate;
    }
    if d.min > d.max {
        return Verdict::Implausible;
    }
    Verdict::Real
}

/// The device's own label-list signal: typecode class {1,10,11,12} and a non-zero label-table word.
fn label_signal(d: &Def) -> bool {
    d.label_table != 0 && matches!((d.tc >> 4) & 0x0f, 1 | 10 | 11 | 12)
}

/// Value count `max - min + 1` as upstream computes it (in f64).
fn span(d: &Def) -> f64 {
    (f64::from(d.max) - f64::from(d.min) + 1.0).round()
}

fn could_be_enum(d: &Def) -> bool {
    let fits = || integral(d.min) && integral(d.max) && (1.0..=ENUM_COUNT_CAP).contains(&span(d));
    if label_signal(d) {
        return fits();
    }
    d.kind == Kind::Enum || (d.scale == 0.0 && fits())
}

/// The unit token of a formatted value: `'440.0 Hz'` -> `Hz`, `'ACTIVE'` -> none (upstream `parseUnit`).
fn parse_unit(display: &str) -> Option<String> {
    let s = display.trim();
    let b = s.as_bytes();
    let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    let mut i = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    if !digit(i) {
        return None;
    }
    i += 1;
    while digit(i) || b.get(i) == Some(&b'.') {
        i += 1;
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1 + usize::from(matches!(b.get(i + 1), Some(b'+' | b'-')));
        let first = j;
        while digit(j) {
            j += 1;
        }
        if j > first {
            i = j;
        }
    }
    let tail = s.get(i..)?.trim();
    let unit = (1..=8).contains(&tail.len())
        && tail
            .bytes()
            .all(|c| c.is_ascii_alphabetic() || c == b'%' || c == b'/');
    unit.then(|| tail.to_string())
}

fn placeholder(block: u16, id: u16) -> WalkRecord {
    WalkRecord {
        block,
        id,
        tc: 0,
        min: 0.0,
        max: 0.0,
        def: 0.0,
        step: 0.0,
        labels: None,
        unit: None,
    }
}

// ---------------------------------------------------------------------------------------------
// Driver (liveWalkDetailed, read-only)
// ---------------------------------------------------------------------------------------------

struct Walker<'a> {
    link: &'a mut dyn Link,
    cancel: &'a AtomicBool,
    timing: WalkTiming,
    /// The current block's ceiling: `ask` refuses anything above it.
    bound: u16,
}

fn pause(d: Duration) {
    if !d.is_zero() {
        std::thread::sleep(d);
    }
}

impl Walker<'_> {
    /// One paced query; the reply echoing its view and param low byte (walk.ts matching), or a timeout.
    fn ask(&mut self, q: &[u8], block: u16, param: u16) -> Result<Vec<u8>, WalkError> {
        if self.cancel.load(Ordering::SeqCst) {
            return Err(WalkError::Cancelled);
        }
        // Defense in depth: the loops never get here out of bounds.
        if param > self.bound || NEVER_WALKED.contains(&block) {
            return Err(WalkError::OutOfBounds { block, param });
        }
        pause(self.timing.pace);
        let echo = |f: &[u8]| f.len() > 10 && f[5] == q[5] && f[6] == q[6] && f[10] == q[10];
        let done = |fs: &[Vec<u8>]| fs.last().is_some_and(|f| echo(f));
        let r = Request {
            frame: q,
            timeout: self.timing.timeout,
            quiet: None,
            done: &done,
        };
        let frames = request(self.link, r, &mut |_, _| {})?;
        frames
            .into_iter()
            .find(|f| echo(f))
            .ok_or(WalkError::Timeout { block, param })
    }

    fn alive(&mut self) -> Result<bool, WalkError> {
        let done = |fs: &[Vec<u8>]| fs.iter().any(|f| sysex::parse_firmware(f).is_some());
        let q = sysex::build_firmware_query(MODEL);
        let r = Request {
            frame: &q,
            timeout: self.timing.timeout,
            quiet: None,
            done: &done,
        };
        Ok(done(&request(self.link, r, &mut |_, _| {})?))
    }

    fn block(
        &mut self,
        block: u16,
        known: u16,
        out: &mut Vec<WalkRecord>,
    ) -> Result<(), WalkError> {
        let bound = self.bound;
        let mut absent_run = 0u16;
        let mut found = 0usize;
        // Empty slots since the last real definition; still placeholder-shaped; all symbol id 0.
        let mut pending: Vec<u16> = Vec::new();
        let mut pending_intact = true;
        let mut pending_id0 = true;
        // The table's unused tail: pending empty slots a no-payload reply ended.
        let mut tail: Option<Vec<u16>> = None;
        let mut last_real: i32 = -1;
        let mut seen = SeenIds::new();
        for param in 0..=bound {
            if param == known {
                absent_run = 0;
            }
            let reply = self.ask(&query(VIEW_DEFINITION, block, param, 0), block, param)?;
            let def = match decode_reply(&reply) {
                Some(Reply::Def(d)) => Some(d),
                _ => None,
            };
            let continues = param < known && i32::from(param) == last_real + 1;
            let verdict = def.as_ref().map(|d| judge(d, &seen, continues));
            let def = match (def, verdict) {
                (Some(d), Some(Verdict::Real)) => d,
                (d, v) => {
                    match v {
                        Some(Verdict::Empty) => pending.push(param),
                        Some(Verdict::EndMarker) => {
                            pending.push(param);
                            pending_id0 = false;
                            // A later definition reusing an end marker's id is a copy.
                            seen.insert(d.map_or(0, |d| d.id), None);
                        }
                        Some(Verdict::Implausible) if param >= ABORT_IMPLAUSIBLE_FROM => {
                            return Err(WalkError::Implausible { block, param });
                        }
                        _ => {
                            if pending_intact
                                && pending_id0
                                && last_real >= 0
                                && is_no_payload(&reply)
                            {
                                tail = Some(pending.clone());
                            }
                            pending_intact = false;
                        }
                    }
                    absent_run += 1;
                    if found == 0 && param + 1 >= BLOCK_PROBE_DEPTH {
                        break;
                    }
                    if absent_run >= ABSENT_RUN_LIMIT && param >= known {
                        break;
                    }
                    continue;
                }
            };
            absent_run = 0;
            found += 1;
            if def.id != 0 {
                match seen.get_mut(&def.id) {
                    Some(Some(bodies)) => bodies.push(def.clone()),
                    _ => {
                        seen.insert(def.id, Some(vec![def.clone()]));
                    }
                }
            }
            // A real definition proves the empty slots before it are inner.
            if pending_intact && i32::from(param) - last_real - 1 <= PLACEHOLDER_RUN_LIMIT {
                out.extend(pending.iter().map(|&p| placeholder(block, p)));
            }
            pending.clear();
            pending_intact = true;
            pending_id0 = true;
            tail = None;
            last_real = i32::from(param);

            let (labels, empty_list) = self.labels(block, param, &def)?;
            let mut unit = None;
            if labels.is_empty() {
                let r = self.ask(&query(VIEW_VALUE, block, param, 0), block, param)?;
                if let Some(Reply::Value(v)) = decode_reply(&r) {
                    unit = parse_unit(&v);
                }
            }
            let is_enum =
                !labels.is_empty() || (def.kind == Kind::Enum && unit.is_none() && !empty_list);
            out.push(WalkRecord {
                block,
                id: param,
                tc: def.tc,
                min: def.min,
                max: def.max,
                def: def.def,
                step: def.step,
                labels: is_enum.then_some(labels),
                unit,
            });
        }
        if let Some(t) = tail.filter(|t| !t.is_empty() && t.len() as i32 <= PLACEHOLDER_RUN_LIMIT) {
            out.extend(t.iter().map(|&p| placeholder(block, p)));
        }
        Ok(())
    }

    /// The 0x1f label walk: ordinals min..=max (the raw values), ending at the first non-label.
    /// Returns the labels and whether the first query answered "no list".
    fn labels(
        &mut self,
        block: u16,
        param: u16,
        d: &Def,
    ) -> Result<(Vec<String>, bool), WalkError> {
        let lo = f64::from(d.min).round();
        let speculative = d.kind != Kind::Enum && !label_signal(d);
        let mut labels = Vec::new();
        if !(lo >= 0.0 && (!speculative || lo <= 127.0) && could_be_enum(d)) {
            return Ok((labels, false));
        }
        let s = span(d);
        let n = (if s >= 1.0 {
            s.min(ENUM_COUNT_CAP)
        } else {
            ENUM_COUNT_CAP
        })
        .max(1.0) as u32;
        for i in 0..n {
            // JS `sub & 0x7f` on the f64 ordinal: ToUint32 (wraps modulo 2^32).
            let sub = (lo + f64::from(i)).rem_euclid(4_294_967_296.0) as u32;
            let r = self.ask(&query(VIEW_ENUM_LABEL, block, param, sub), block, param)?;
            match decode_reply(&r) {
                Some(Reply::Label(l)) => labels.push(l),
                _ => return Ok((labels, i == 0)),
            }
        }
        Ok((labels, false))
    }
}

/// Walk every block of `plan`, checking the unit is alive after each one. Any unanswered query
/// aborts the walk; nothing partial is returned.
pub fn walk(
    link: &mut dyn Link,
    plan: &WalkPlan,
    progress: &mut dyn FnMut(&WalkProgress),
    cancel: &AtomicBool,
    timing: WalkTiming,
) -> Result<Vec<WalkRecord>, WalkError> {
    let mut w = Walker {
        link,
        cancel,
        timing,
        bound: 0,
    };
    let mut out = Vec::new();
    let count = plan.blocks.len();
    for (i, &block) in plan.blocks.iter().enumerate() {
        if NEVER_WALKED.contains(&block) {
            continue;
        }
        w.bound = plan
            .bound
            .get(&block)
            .copied()
            .unwrap_or(READ_ONLY_MAX_PARAM_ID)
            .min(EXTENDED_MAX_PARAM_ID);
        let known = plan.known.get(&block).copied().unwrap_or(0);
        w.block(block, known, &mut out)?;
        pause(timing.block_pause);
        if cancel.load(Ordering::SeqCst) {
            return Err(WalkError::Cancelled);
        }
        if !w.alive()? {
            return Err(WalkError::NotAlive { after_block: block });
        }
        progress(&WalkProgress {
            block,
            index: i + 1,
            count,
            records: out.len(),
        });
    }
    Ok(out)
}

#[cfg(test)]
#[path = "walk_tests.rs"]
pub(crate) mod tests;
