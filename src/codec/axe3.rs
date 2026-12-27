//! Axe-Fx III message builders and parsers (model byte 0x10).
//! Ported from forgefx-midi v0.7.0 (Apache-2.0): gen3/axe-fx-iii/{setParam,
//! telemetry}.ts. Only the 0x10 code path is kept. Parsers take untrusted
//! device bytes and return `None` on anything malformed; they never panic.
//!
//! Builders assume range-checked arguments (scene 0..=7, channel 0..=3, ...);
//! out-of-range values are masked to their wire width, never panicked on.

use super::sysex::{self, decode14, pack_f32, pack_septets_chunked, unpack_f32};

pub const MODEL: u8 = 0x10;

pub const FN_SET_GET_BYPASS: u8 = 0x0a;
pub const FN_SET_GET_CHANNEL: u8 = 0x0b;
pub const FN_SET_GET_SCENE: u8 = 0x0c;
pub const FN_QUERY_PATCH_NAME: u8 = 0x0d;
pub const FN_TEMPO_TAP: u8 = 0x10;
pub const FN_SET_GET_TEMPO: u8 = 0x14;
pub const FN_REQUEST_PRESET_DUMP: u8 = 0x03;
/// Preset-number sentinel for the edit buffer (gen3.ts `EDIT_BUFFER`).
pub const EDIT_BUFFER: u16 = 0x3fff;
pub const FN_PARAMETER_SETGET: u8 = 0x01;
pub const FN_DISPLAY_PAGE: u8 = 0x12;

pub const SUB_ACTION_SET_TYPED: [u8; 2] = [0x09, 0x00];
pub const SUB_ACTION_SWITCH_PRESET: [u8; 2] = [0x27, 0x00];
pub const SUB_ACTION_SET_PRESET_NAME: u8 = 0x28;
pub const SUB_ACTION_SET_SCENE_NAME: u8 = 0x2b;
/// Preset directory: one stored preset's name per query (read-only).
pub const SUB_PRESET_NAME: u8 = 0x2a;
pub const SUB_PAGE_TUNER_OPEN: u8 = 0x1e;
pub const SUB_PAGE_TUNER_CLOSE: u8 = 0x08;
pub const SUB_STATE_READ: u8 = 0x19;
pub const TUNER_FIELD_ADDR: u8 = 0x23;
pub const TUNER_FIELD_SUB: u8 = 0x02;

/// "Report current state" value byte.
pub const QUERY_SENTINEL: u8 = 0x7f;
const NAME_FIELD_BYTES: usize = 32;

/// Never panics (unlike `encode14`): masks to 14 bits.
fn e14(n: u16) -> [u8; 2] {
    [(n & 0x7f) as u8, ((n >> 7) & 0x7f) as u8]
}

fn frame(func: u8, payload: &[u8]) -> Vec<u8> {
    sysex::build(MODEL, func, payload)
}

/// Payload of a valid III frame with function `func`.
fn payload_of(bytes: &[u8], func: u8) -> Option<&[u8]> {
    let f = sysex::parse(bytes)?;
    (f.model == MODEL && f.func == func).then_some(f.payload)
}

/// Trailing NUL / space trimmed; each byte masked to 7 bits.
fn decode_name(b: &[u8]) -> String {
    let end = b
        .iter()
        .rposition(|&c| c != 0 && c != 0x20)
        .map_or(0, |i| i + 1);
    b[..end].iter().map(|&c| (c & 0x7f) as char).collect()
}

// ---- bypass / channel / scene ----

/// `bypassed`: dd=1 bypassed, dd=0 engaged.
pub fn build_set_bypass(eid: u16, bypassed: bool) -> Vec<u8> {
    let [a, b] = e14(eid);
    frame(FN_SET_GET_BYPASS, &[a, b, bypassed as u8])
}

/// `ch` 0..=3 = A..D.
pub fn build_set_channel(eid: u16, ch: u8) -> Vec<u8> {
    let [a, b] = e14(eid);
    frame(FN_SET_GET_CHANNEL, &[a, b, ch & 0x7f])
}

pub fn build_get_scene() -> Vec<u8> {
    frame(FN_SET_GET_SCENE, &[QUERY_SENTINEL])
}

/// `idx` 0..=7.
pub fn build_set_scene(idx: u8) -> Vec<u8> {
    frame(FN_SET_GET_SCENE, &[idx & 0x7f])
}

pub fn parse_scene(bytes: &[u8]) -> Option<u8> {
    payload_of(bytes, FN_SET_GET_SCENE)?.first().map(|s| s & 7)
}

/// The name a write actually carries: printable ASCII only, cut at 32, trailing spaces gone
/// (the field is space-padded, so the unit cannot tell them from padding).
pub fn sent_name(name: &str) -> String {
    let printable = name.chars().filter(|c| (' '..='~').contains(c));
    let s: String = printable.take(NAME_FIELD_BYTES).collect();
    s.trim_end_matches(' ').to_string()
}

/// fn 0x01 name write: 32-byte space-padded name, 8-to-7 packed.
/// Non-printable-ASCII chars are dropped and the name is cut at 32.
fn name_frame(sub: u8, pid: u16, name: &str) -> Vec<u8> {
    let mut raw = [0x20u8; NAME_FIELD_BYTES];
    for (slot, b) in raw.iter_mut().zip(sent_name(name).bytes()) {
        *slot = b;
    }
    let [p0, p1] = e14(pid);
    let [n0, n1] = e14(NAME_FIELD_BYTES as u16);
    let mut payload = vec![sub, 0, 0, 0, p0, p1, 0, 0, 0, 0, 0, 0, 0, n0, n1];
    payload.extend(pack_septets_chunked(&raw));
    frame(FN_PARAMETER_SETGET, &payload)
}

/// Scene `idx` 0..=7 (fn 0x01 sub 0x2b).
pub fn build_set_scene_name(idx: u8, name: &str) -> Vec<u8> {
    name_frame(SUB_ACTION_SET_SCENE_NAME, idx as u16, name)
}

/// Working-buffer preset rename (fn 0x01 sub 0x28; upstream `buildRenamePreset`).
pub fn build_set_preset_name(name: &str) -> Vec<u8> {
    name_frame(SUB_ACTION_SET_PRESET_NAME, 0, name)
}

/// Name carried by a `build_set_preset_name` payload (sub byte onward); used by the fake unit.
pub fn parse_set_preset_name(payload: &[u8]) -> Option<String> {
    let rest = match payload {
        [SUB_ACTION_SET_PRESET_NAME, rest @ ..] => rest.get(14..)?,
        _ => return None,
    };
    let raw = sysex::unpack_septets_chunked(rest, NAME_FIELD_BYTES)?;
    Some(decode_name(&raw))
}

/// The data bytes of a fn 0x01 body (`inner`, from the sub byte on): the u14 count at
/// `inner[13..15]`, then that many bytes 8-to-7 packed. `None` if short or truncated.
pub fn fn01_data(inner: &[u8]) -> Option<Vec<u8>> {
    let cnt = usize::from(decode14(*inner.get(13)?, *inner.get(14)?));
    let septets = (cnt * 8).div_ceil(7);
    sysex::unpack_septets_chunked(inner.get(15..15 + septets)?, cnt)
}

// ---- preset directory ----

/// Name of stored preset `index` (fn 0x01 sub 0x2a, index in the `c` field).
pub fn build_query_preset_name(index: u16) -> Vec<u8> {
    let [a, b] = e14(index);
    frame(
        FN_PARAMETER_SETGET,
        &[SUB_PRESET_NAME, 0, 0, 0, 0, 0, a, b, 0, 0, 0, 0, 0, 0, 0],
    )
}

/// `Ok((c, name))` for status 0, `Err(status)` past the end of the directory, `None` if
/// malformed. `c` is the reply's own index field; fw 33.02 leaves it 0, so callers pair
/// replies with their requests. The name stops at its NUL (stale bytes may follow).
pub fn parse_preset_name(bytes: &[u8]) -> Option<Result<(u16, String), u8>> {
    let p = payload_of(bytes, FN_PARAMETER_SETGET)?;
    if p.first() != Some(&SUB_PRESET_NAME) || p.len() < 15 {
        return None;
    }
    if p[11] != 0 {
        return Some(Err(p[11]));
    }
    let raw = fn01_data(p)?;
    if raw.len() != NAME_FIELD_BYTES {
        return None;
    }
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    Some(Ok((decode14(p[6], p[7]), decode_name(&raw[..end]))))
}

/// The directory name of a slot that holds no preset.
pub fn is_empty_slot(name: &str) -> bool {
    matches!(name.trim(), "" | "<EMPTY>")
}

// ---- patch ----

/// Query the current preset's number and name.
pub fn build_query_patch_name() -> Vec<u8> {
    frame(FN_QUERY_PATCH_NAME, &[QUERY_SENTINEL, QUERY_SENTINEL])
}

pub fn parse_patch_name(bytes: &[u8]) -> Option<(u16, String)> {
    match payload_of(bytes, FN_QUERY_PATCH_NAME)? {
        [a, b, name @ ..] => Some((decode14(*a, *b), decode_name(name))),
        _ => None,
    }
}

/// SysEx-native preset switch (fn 0x01 sub 0x27), 14-bit LE preset number.
pub fn build_switch_preset(n: u16) -> Vec<u8> {
    let [a, b] = e14(n);
    let mut p = SUB_ACTION_SWITCH_PRESET.to_vec();
    p.extend([0, 0, 0, 0, a, b, 0, 0, 0, 0, 0, 0, 0]);
    frame(FN_PARAMETER_SETGET, &p)
}

// ---- tempo ----

pub fn build_get_tempo() -> Vec<u8> {
    frame(FN_SET_GET_TEMPO, &[QUERY_SENTINEL, QUERY_SENTINEL])
}

pub fn build_set_tempo(bpm: u16) -> Vec<u8> {
    frame(FN_SET_GET_TEMPO, &e14(bpm))
}

pub fn build_tempo_tap() -> Vec<u8> {
    frame(FN_TEMPO_TAP, &[])
}

pub fn parse_tempo(bytes: &[u8]) -> Option<u16> {
    match payload_of(bytes, FN_SET_GET_TEMPO)? {
        [a, b, ..] => Some(decode14(*a, *b)),
        _ => None,
    }
}

// ---- tuner ----

pub fn build_tuner_page_open() -> Vec<u8> {
    frame(FN_DISPLAY_PAGE, &[SUB_PAGE_TUNER_OPEN])
}

pub fn build_tuner_page_close() -> Vec<u8> {
    frame(FN_DISPLAY_PAGE, &[SUB_PAGE_TUNER_CLOSE])
}

pub fn build_tuner_poll() -> Vec<u8> {
    let mut p = vec![SUB_STATE_READ, 0, TUNER_FIELD_ADDR, 0, TUNER_FIELD_SUB, 0];
    p.extend([0; 9]);
    frame(FN_PARAMETER_SETGET, &p)
}

/// A tuner state-read reply (any gen-3 model byte, as upstream).
pub fn is_tuner_response(bytes: &[u8]) -> bool {
    sysex::parse(bytes).is_some_and(|f| {
        f.func == FN_PARAMETER_SETGET
            && f.payload.first() == Some(&SUB_STATE_READ)
            && f.payload.get(4) == Some(&TUNER_FIELD_SUB)
    })
}

/// The value an Axe-Fx III (fw 33.01) reports with no string played: 23.4375 Hz, constant.
const TUNER_NO_SIGNAL: [u8; 5] = [0x00, 0x00, 0x6e, 0x0d, 0x04];

/// Detected fundamental in Hz; 0.0 when absent, no signal, malformed or non-finite.
pub fn parse_tuner_hz(bytes: &[u8]) -> f32 {
    let hz = sysex::parse(bytes)
        .and_then(|f| f.payload.get(6..11))
        .and_then(|s| <&[u8; 5]>::try_from(s).ok())
        .filter(|s| **s != TUNER_NO_SIGNAL)
        .map_or(0.0, unpack_f32);
    if hz.is_finite() { hz } else { 0.0 }
}

// ---- parameters ----

fn param_frame(sub: [u8; 2], eid: u16, pid: u16, value: [u8; 5]) -> Vec<u8> {
    let mut p = sub.to_vec();
    p.extend(e14(eid));
    p.extend(e14(pid));
    p.extend(value);
    p.extend([0; 4]);
    frame(FN_PARAMETER_SETGET, &p)
}

/// Discrete SET (sub 09 00): value is `float32(ordinal)`.
pub fn build_set_param(eid: u16, pid: u16, value: u16) -> Vec<u8> {
    param_frame(SUB_ACTION_SET_TYPED, eid, pid, pack_f32(value as f32))
}

/// `(eid, pid, value)` of a SET echo / GET reply (sub 09 00 or 52 00); the
/// float at payload 6..11 is rounded and saturated to u16. For a discrete
/// type selector the device's float is 0 (the name rides later in the frame).
pub fn parse_get_param(bytes: &[u8]) -> Option<(u16, u16, u16)> {
    let p = payload_of(bytes, FN_PARAMETER_SETGET)?;
    if p.len() < 11 || p[1] != 0 || !matches!(p[0], 0x09 | 0x52) {
        return None;
    }
    let v = unpack_f32(p[6..11].try_into().ok()?);
    v.is_finite()
        .then(|| (decode14(p[2], p[3]), decode14(p[4], p[5]), v.round() as u16))
}

// ---- value text ----
// Not upstream: read from Axe-Edit III sessions on fw 33.02 (protocol-analysis.md 4.6; the
// test frames are from assets/nam.mon.pcapng).

/// A parameter's value as display text: request block and param, everything else 0. The
/// reply echoes them and carries the text, NUL padded (32 bytes).
pub const SUB_VALUE_TEXT: u8 = 0x1a;

/// A parameter's raw value (sub 0x1B): the reply's `c` is the value as an integer, the
/// option's index for a list (protocol-analysis.md 4.7).
pub const SUB_RAW_VALUE: u8 = 0x1b;

fn read_frame(sub: u8, block: u16, pid: u16) -> Vec<u8> {
    let mut p = vec![sub, 0];
    p.extend(e14(block));
    p.extend(e14(pid));
    p.extend([0; 9]);
    frame(FN_PARAMETER_SETGET, &p)
}

pub fn build_value_text(block: u16, pid: u16) -> Vec<u8> {
    read_frame(SUB_VALUE_TEXT, block, pid)
}

pub fn build_raw_value(block: u16, pid: u16) -> Vec<u8> {
    read_frame(SUB_RAW_VALUE, block, pid)
}

/// Output block meters, upstream forgefx-midi v0.7.0 `gen3/axe-fx-iii/meters.ts`
/// (OUTPUT_VUL / OUTPUT_VUR). Output 1..4 are effect ids 42..45.
pub const OUTPUT_EIDS: std::ops::RangeInclusive<u16> = 42..=45;
pub const OUTPUT_VU_LEFT: u16 = 16;
pub const OUTPUT_VU_RIGHT: u16 = 17;

/// Read a block's live meter `pid` (sub 0x19, as the tuner poll). Axe-Edit polls the
/// compressor's this way on fw 33.02 (assets/grid.mon.pcap).
pub fn build_meter(block: u16, pid: u16) -> Vec<u8> {
    read_frame(SUB_STATE_READ, block, pid)
}

/// The f32 of a meter reply; `None` for another frame or a non-finite value.
pub fn parse_meter(bytes: &[u8], block: u16, pid: u16) -> Option<f32> {
    reply_for(bytes, SUB_STATE_READ, block, pid)
        .map(|r| f32::from_bits(r.1))
        .filter(|v| v.is_finite())
}

/// Output meter level in dB from its reading: upstream `telemetry.ts` `meterRmsToDb`
/// (10·log10 of the RMS energy, clamped to `METER_FLOOR_DB..=METER_CEIL_DB`).
// ponytail: upstream live-checked this scale on an FM3 only; recheck against Axe-Edit's
// output meter on the III.
pub fn meter_db(v: f32) -> f32 {
    if v > 1e-7 {
        (10.0 * v.log10()).clamp(METER_FLOOR_DB, METER_CEIL_DB)
    } else {
        METER_FLOOR_DB
    }
}
pub const METER_FLOOR_DB: f32 = -40.0;
pub const METER_CEIL_DB: f32 = 6.0;

/// The payload of a fn 0x01 reply of sub-action `sub` for `block`/`pid`, and its `c`.
fn reply_for(bytes: &[u8], sub: u8, block: u16, pid: u16) -> Option<(&[u8], u32)> {
    let p = payload_of(bytes, FN_PARAMETER_SETGET)?;
    if p.len() < 15
        || p[..2] != [sub, 0]
        || decode14(p[2], p[3]) != block
        || decode14(p[4], p[5]) != pid
    {
        return None;
    }
    let c = p[6..11].iter().enumerate().fold(0u32, |a, (i, &s)| {
        a | u32::from(s & 0x7f).wrapping_shl(7 * i as u32)
    });
    Some((p, c))
}

/// `(c, text)` of a reply of sub-action `sub` for `block`/`pid`: a value-text reply, or a
/// typed-set echo (sub 0x09), whose `c` is the new value's position 0..1 as f32 bits.
/// Untrusted bytes: anything else, a short frame or bad septets give `None`; non-ASCII
/// bytes become `?`.
pub fn parse_text_reply(bytes: &[u8], sub: u8, block: u16, pid: u16) -> Option<(u32, String)> {
    let (p, c) = reply_for(bytes, sub, block, pid)?;
    let n = usize::from(decode14(p[13], p[14]));
    let raw = sysex::unpack_septets_chunked(&p[15..], n)?;
    let text = raw.split(|&b| b == 0).next().unwrap_or(&[]);
    let text = text
        .iter()
        .map(|&b| {
            if (0x20..0x7f).contains(&b) {
                b as char
            } else {
                '?'
            }
        })
        .collect();
    Some((c, text))
}

/// The raw value of a sub 0x1B reply for `block`/`pid`.
pub fn parse_raw_value(bytes: &[u8], block: u16, pid: u16) -> Option<u32> {
    reply_for(bytes, SUB_RAW_VALUE, block, pid).map(|r| r.1)
}

// ---- grid edits ----
// Not upstream: read from an Axe-Edit III session on fw 33.02 (assets/grid.mon.pcap,
// protocol-analysis.md 4.20). Every request is answered by a fn 0x01 frame with the same sub.

/// Select the cell `c` = col * 6 + row; the reply echoes it. The next move, insert or
/// link acts on the selected cell, as on the unit's front panel.
pub const SUB_GRID_SELECT: u8 = 0x30;
/// Place effect `block` (type id in `c`) in the selected cell; replies the id it replaced.
pub const SUB_GRID_INSERT: u8 = 0x32;
/// Clear cell `c` and its cables; replies the removed effect id.
pub const SUB_GRID_REMOVE: u8 = 0x33;
/// Cable: `c` 1 = connect, 2 = disconnect; data = [from cell, to cell].
pub const SUB_GRID_LINK: u8 = 0x35;
/// Move the selected block one row: `c` 2 = up, 3 = down. The unit keeps its cables.
pub const SUB_GRID_MOVE: u8 = 0x36;
/// First free effect id of block type `c` (block descriptor byte 48).
pub const SUB_GRID_FREE_ID: u8 = 0x38;
/// Swap cells: block = the effect id in the first cell, data = [from cell, to cell, 0], any
/// distance apart. Input masks stay with the cells, so the cables stay where they are. Sent
/// without a select. The reply's `c` is the block of the previous grid edit, not of either
/// cell, so it confirms nothing.
pub const SUB_GRID_SWAP: u8 = 0x7A;

pub const GRID_MOVE_UP: u32 = 2;
pub const GRID_MOVE_DOWN: u32 = 3;
pub const BLOCK_TYPE_SHUNT: u8 = 6;
/// Shunt effect ids start here (descriptor replies 1024, 1025, 1027, 1028).
pub const FIRST_SHUNT_ID: u16 = 1024;

/// Block type id (descriptor byte 48) -> first effect id of that type. From the definitions
/// cache sections (protocol-analysis.md 5.6); only types that sit on the grid. Types 7, 8,
/// 10-13, 16, 25, 41, 46 and 50 were seen in descriptors, the others matched by typecodes;
/// 53 and 60 were placed by Axe-Edit III. Inputs and outputs have one type per instance.
/// Left out, because the catalog has no family for it: type 59, Dynamic Distortion (effect
/// 202, protocol-analysis.md 4.20). NAM has no family either; `NAM_EIDS` checks it instead.
pub const BLOCK_TYPES: &[(u8, u16)] = &[
    (7, 46),   // Compressor
    (8, 50),   // Graphic EQ
    (9, 54),   // Parametric EQ
    (10, 58),  // Amp
    (11, 62),  // Cabinet
    (12, 66),  // Reverb
    (13, 70),  // Delay
    (14, 74),  // Multitap Delay
    (15, 178), // Plex Delay
    (16, 78),  // Chorus
    (17, 82),  // Flanger
    (18, 86),  // Rotary
    (19, 90),  // Phaser
    (20, 94),  // Wah
    (21, 98),  // Formant
    (22, 106), // Tremolo
    (23, 110), // Pitch
    (24, 114), // Filter
    (25, 118), // Drive
    (26, 122), // Enhancer
    (28, 126), // Mixer
    (29, 182), // Send
    (30, 186), // Return
    (31, 130), // Synth
    (32, 134), // Vocoder
    (33, 138), // Megatap
    (34, 142), // Crossover
    (35, 146), // Gate
    (36, 150), // Ring Mod
    (37, 154), // Multiband Comp
    (38, 158), // Ten-Tap
    (39, 162), // Resonator
    (40, 102), // Volume/Pan
    (41, 37),  // Input 1 .. 5: types 41..45
    (42, 38),
    (43, 39),
    (44, 40),
    (45, 41),
    (46, 42), // Output 1 .. 4: types 46..49
    (47, 43),
    (48, 44),
    (49, 45),
    (50, 166), // Looper
    (53, 190), // Scene MIDI (assets/blocks.mon.pcapng)
    (51, 170), // Tone Match
    (52, 174), // RTA
    (54, 191), // Multiplexer
    (55, 195), // IR Player
    (60, 206), // NAM (assets/nam.mon.pcapng)
];

/// NAM block type and its effect ids. 206 is `NAM Player 1` (descriptor, nam.mon.pcapng);
/// ponytail: 207 for NAM Player 2 is inferred from the two Quick Build boxes, not seen.
pub const BLOCK_TYPE_NAM: u8 = 60;
pub const NAM_EIDS: std::ops::RangeInclusive<u16> = 206..=207;

/// 32-bit `c` field: five septets, low first.
fn c5(v: u32) -> [u8; 5] {
    std::array::from_fn(|i| ((v >> (7 * i)) & 0x7f) as u8)
}

fn grid_frame(sub: u8, block: u16, c: u32, data: &[u8]) -> Vec<u8> {
    let mut p = vec![sub, 0];
    p.extend(e14(block));
    p.extend([0, 0]);
    p.extend(c5(c));
    p.extend([0, 0]);
    p.extend(e14(data.len() as u16));
    p.extend(pack_septets_chunked(data));
    frame(FN_PARAMETER_SETGET, &p)
}

pub fn build_grid_select(cell: u8) -> Vec<u8> {
    grid_frame(SUB_GRID_SELECT, 0, cell.into(), &[])
}

pub fn build_grid_move(dir: u32) -> Vec<u8> {
    grid_frame(SUB_GRID_MOVE, 0, dir, &[])
}

pub fn build_grid_link(from: u8, to: u8, connect: bool) -> Vec<u8> {
    grid_frame(SUB_GRID_LINK, 0, if connect { 1 } else { 2 }, &[from, to])
}

pub fn build_grid_free_id(type_id: u8) -> Vec<u8> {
    grid_frame(SUB_GRID_FREE_ID, 0, type_id.into(), &[])
}

pub fn build_grid_insert(eid: u16, type_id: u8) -> Vec<u8> {
    grid_frame(SUB_GRID_INSERT, eid, type_id.into(), &[])
}

pub fn build_grid_remove(cell: u8) -> Vec<u8> {
    grid_frame(SUB_GRID_REMOVE, 0, cell.into(), &[])
}

/// Store the edit buffer to preset `n` (fn 0x01 sub 0x26, the preset number in `c`).
/// ForgeFX-midi v0.7.0 `buildStorePreset` (gen3/axe-fx-iii/setParam.ts), captured from
/// Axe-Edit III's own save.
pub const SUB_STORE_PRESET: u8 = 0x26;

pub fn build_store_preset(n: u16) -> Vec<u8> {
    grid_frame(SUB_STORE_PRESET, 0, n.into(), &[])
}

pub fn build_grid_swap(eid: u16, from: u8, to: u8) -> Vec<u8> {
    grid_frame(SUB_GRID_SWAP, eid, 0, &[from, to, 0])
}

/// The `c` field of a status-0 reply to grid sub-action `sub`.
pub fn parse_grid_reply(bytes: &[u8], sub: u8) -> Option<u32> {
    let p = payload_of(bytes, FN_PARAMETER_SETGET)?;
    if p.len() < 15 || p[..2] != [sub, 0] || p[11] != 0 {
        return None;
    }
    Some(
        p[6..11]
            .iter()
            .enumerate()
            .fold(0, |a, (i, &s)| a | u32::from(s & 0x7f) << (7 * i)),
    )
}

// ---- edit buffer / broadcast / errors ----

/// fn 0x03 `[hi7, lo7, 0]` (big-endian septets; setParam.ts `buildRequestPresetDump`).
/// Answered by a 0x77 header, 0x78 chunks and a 0x79 footer. `EDIT_BUFFER` reads the edit buffer.
pub fn build_request_preset_dump(n: u16) -> Vec<u8> {
    frame(
        FN_REQUEST_PRESET_DUMP,
        &[((n >> 7) & 0x7f) as u8, (n & 0x7f) as u8, 0],
    )
}

/// Header-only check, like upstream `isGen3BroadcastFrame`: fn 0x74 head,
/// 0x75 body or 0x76 end for this model. Checksum is not verified.
pub fn is_state_broadcast(bytes: &[u8]) -> bool {
    bytes.len() >= 7
        && bytes[..4] == [0xf0, 0x00, 0x01, 0x74]
        && bytes[4] == MODEL
        && (0x74..=0x76).contains(&bytes[5])
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysex::build;

    fn h(s: &str) -> Vec<u8> {
        let s: String = s.split_whitespace().collect();
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap())
            .collect()
    }

    /// Re-address an upstream capture (FM3/FM9 model byte) to the III: swap
    /// the model byte and recompute the checksum; the payload is untouched.
    fn as_iii(s: &str) -> Vec<u8> {
        let mut v = h(s);
        v[4] = MODEL;
        let n = v.len();
        v[n - 2] = sysex::checksum(&v[..n - 2]);
        v
    }

    // ---- setparam.test.ts `cases` (byte-exact goldens) ----
    #[test]
    fn set_bypass_frame_bytes() {
        assert_eq!(build_set_bypass(46, false), h("f0000174100a2e000031f7"));
        assert_eq!(build_set_bypass(46, true), h("f0000174100a2e000130f7"));
        assert_eq!(build_set_bypass(66, false), h("f0000174100a4200005df7"));
    }
    #[test]
    fn set_channel_frame_bytes() {
        assert_eq!(build_set_channel(46, 0), h("f0000174100b2e000030f7"));
        assert_eq!(build_set_channel(46, 1), h("f0000174100b2e000131f7"));
        assert_eq!(build_set_channel(46, 3), h("f0000174100b2e000333f7"));
    }
    #[test]
    fn set_scene_frame_bytes() {
        assert_eq!(build_set_scene(0), h("f0000174100c0019f7"));
        assert_eq!(build_set_scene(7), h("f0000174100c071ef7"));
    }
    #[test]
    fn get_scene_frame_bytes() {
        assert_eq!(build_get_scene(), h("f0000174100c7f66f7"));
    }
    #[test]
    fn switch_preset_sysex_frame_bytes() {
        // codec(0x10).buildSwitchPresetSysEx(475)
        assert_eq!(
            build_switch_preset(475),
            h("f000017410012700000000005b03000000000000006bf7")
        );
    }
    #[test]
    fn query_patch_name_current_frame_bytes() {
        assert_eq!(build_query_patch_name(), h("f0000174100d7f7f18f7"));
    }
    #[test]
    fn tempo_tap_frame_bytes() {
        assert_eq!(build_tempo_tap(), h("f00001741010 05f7"));
    }
    #[test]
    fn set_tempo_frame_bytes() {
        assert_eq!(build_set_tempo(120), h("f0000174101478 0079f7"));
    }
    #[test]
    fn get_tempo_frame_bytes() {
        assert_eq!(build_get_tempo(), h("f000017410147f 7f01f7"));
    }
    #[test]
    fn request_preset_dump_frame_bytes() {
        // setparam.test.ts: FM9 captures for presets 49 and 273, re-addressed to the III
        assert_eq!(
            build_request_preset_dump(49),
            as_iii("f0000174120300310025f7")
        );
        assert_eq!(
            build_request_preset_dump(273),
            as_iii("f0000174120302110007f7")
        );
        assert_eq!(
            build_request_preset_dump(EDIT_BUFFER),
            build(MODEL, 0x03, &[0x7f, 0x7f, 0])
        );
    }
    #[test]
    fn set_param_frame_bytes() {
        assert_eq!(
            build_set_param(66, 0, 0),
            h("f000017410010900420000000000000000000000005ff7")
        );
        assert_eq!(
            build_set_param(66, 0, 65534),
            h("f00001741001090042000000007c7f3b040000000063f7")
        );
        assert_eq!(
            build_set_param(66, 11, 32767),
            h("f00001741001090042000b00007c7f37040000000064f7")
        );
    }
    #[test]
    fn set_param_oracle_frames() {
        // BoodieTraps FM3 oracle (model 0x11) and the FM9 reverb-type capture (0x12), re-addressed to 0x10.
        assert_eq!(
            build_set_param(58, 6, 31),
            as_iii("f0000174110109003a0006000000600f04000000004bf7")
        );
        assert_eq!(
            build_set_param(66, 0, 38),
            as_iii("f000017411010900420000000000601004000000002af7")
        );
        assert_eq!(
            build_set_param(66, 10, 16),
            as_iii("f0000174120109004200 0a00 0000000c04 00000000 5ff7")
        );
    }
    // subactions.test.ts name writes
    #[test]
    fn set_preset_name_empty_frame_bytes() {
        let want = h(
            "f0 00 01 74 10 01 28 00 00 00 00 00 00 00 00 00 00 00 00 20 00
             1e 11 29 55 02 51 32 3e  10 08 04 02 01 00 40 20  10 08 04 02 01 00 40 20
             10 08 04 02 01 00 40 20  10 08 04 02 00  51 f7",
        );
        let got = build_set_preset_name("<EMPTY>");
        assert_eq!(got, want);
        assert_eq!(got.len(), 60);
    }
    #[test]
    fn set_scene_name_clear_frame_bytes() {
        let want = h(
            "f0 00 01 74 10 01 2b 00 00 00 00 00 00 00 00 00 00 00 00 20 00
             10 08 04 02 01 00 40 20  10 08 04 02 01 00 40 20  10 08 04 02 01 00 40 20
             10 08 04 02 01 00 40 20  10 08 04 02 00  01 f7",
        );
        assert_eq!(build_set_scene_name(0, ""), want);
    }
    #[test]
    fn set_scene_name_index_in_param_field() {
        let got = build_set_scene_name(5, "SOLO");
        assert_eq!((got[6], got[10], got.len()), (0x2b, 5, 60));
        assert!(got[1..got.len() - 1].iter().all(|b| b & 0x80 == 0));
    }
    #[test]
    fn set_preset_name_sanitises_and_truncates() {
        let long = "X".repeat(40);
        assert_eq!(
            build_set_preset_name(&long),
            build_set_preset_name(&"X".repeat(32))
        );
        assert_eq!(build_set_preset_name("A\tB"), build_set_preset_name("AB"));
    }

    // ---- parsers (setparam.test.ts parseCases, round trips) ----
    #[test]
    fn get_param_round_trip() {
        for eid in [46u16, 58, 66, 70] {
            for pid in [0u16, 1, 11, 40, 255, 1023] {
                for v in [
                    0u16, 1, 127, 128, 8191, 8192, 16383, 16384, 32767, 32768, 65534,
                ] {
                    assert_eq!(
                        parse_get_param(&build_set_param(eid, pid, v)),
                        Some((eid, pid, v))
                    );
                }
            }
        }
    }
    #[test]
    fn parse_get_param_fc12_amp_boost_capture() {
        let f = h("f0000174100152003a002800 0000007c03 00000000 2bf7");
        assert_eq!(parse_get_param(&f), Some((58, 40, 1)));
    }
    #[test]
    fn parse_get_param_forum_typed_delay_time() {
        let f = h("f0000174100109004600 0200 0000000804 00000000 55f7");
        assert_eq!(parse_get_param(&f), Some((70, 2, 8)));
    }
    #[test]
    fn parse_get_param_rejects_state_broadcast() {
        let f = h("f0000174100104013a000000 460100000000000000 6cf7");
        assert_eq!(parse_get_param(&f), None);
    }
    #[test]
    fn bypass_channel_scene_tempo_round_trip() {
        assert_eq!(parse_scene(&build_set_scene(7)), Some(7));
        assert_eq!(parse_tempo(&build_set_tempo(120)), Some(120));
        assert_eq!(parse_tempo(&build_set_tempo(16383)), Some(16383));
    }
    #[test]
    fn patch_name_parse() {
        let mut p = encode_pn(412);
        p.extend(b"Clean Rhythm".iter().chain([0x20u8; 20].iter()));
        assert_eq!(
            parse_patch_name(&frame(FN_QUERY_PATCH_NAME, &p)),
            Some((412, "Clean Rhythm".into()))
        );
    }
    fn encode_pn(n: u16) -> Vec<u8> {
        vec![(n & 0x7f) as u8, (n >> 7) as u8]
    }
    // ---- tuner (telemetry.test.ts + FM3 fixture telemetry.expected.json) ----
    #[test]
    fn tuner_frame_bytes() {
        assert_eq!(
            build_tuner_poll(),
            as_iii("f000017411011900230002000000000000000000002df7")
        );
        assert_eq!(build_tuner_page_open(), build(MODEL, 0x12, &[0x1e]));
        assert_eq!(build_tuner_page_close(), build(MODEL, 0x12, &[0x08]));
    }
    #[test]
    fn tuner_hz_parse() {
        let f = h("f000017411011900230002006e6d5c10040000000066f7");
        assert!(is_tuner_response(&f));
        assert_eq!(parse_tuner_hz(&f), 37.803_642);
    }
    #[test]
    fn tuner_no_signal_reads_as_zero() {
        // Captured on hardware with no string played (hw-report check 5).
        let f = [
            0xf0, 0x00, 0x01, 0x74, 0x10, 0x01, 0x19, 0x00, 0x23, 0x00, 0x02, 0x00, 0x00, 0x00,
            0x6e, 0x0d, 0x04, 0x00, 0x00, 0x00, 0x00, 0x4b, 0xf7,
        ];
        assert!(is_tuner_response(&f));
        assert_eq!(parse_tuner_hz(&f), 0.0);
    }
    #[test]
    fn tuner_response_rejects_other_frames() {
        assert!(!is_tuner_response(&build_get_scene()));
        assert!(!is_tuner_response(&build_tuner_poll()[..8]));
        assert_eq!(parse_tuner_hz(&[]), 0.0);
    }

    // ---- state broadcast (0x74 head from setparam.test.ts, re-addressed) ----
    #[test]
    fn state_broadcast_classifier() {
        assert!(is_state_broadcast(&h("f0000174 10 74 42 00 24 02 07 f7")));
        assert!(is_state_broadcast(&h("f0000174 10 76 00 f7")));
        assert!(!is_state_broadcast(&h("f0000174 12 74 42 00 24 02 07 f7")));
        assert!(!is_state_broadcast(&h("f0000174 10 77 42 00 24 02 07 f7")));
    }

    // ---- untrusted input: never panic, None on malformed ----
    #[test]
    fn parsers_reject_malformed_input() {
        let good = build_set_tempo(120);
        let mut bad_cs = good.clone();
        let n = bad_cs.len();
        bad_cs[n - 2] ^= 1;
        let wrong_fn = build_set_scene(1);
        assert_eq!(parse_tempo(&bad_cs), None);
        assert_eq!(parse_tempo(&wrong_fn), None);
        assert_eq!(parse_tempo(&frame(FN_SET_GET_TEMPO, &[1])), None); // payload too short
        assert_eq!(parse_tempo(&build(0x11, FN_SET_GET_TEMPO, &[120, 0])), None); // other model
        for n in 0..good.len() {
            assert_eq!(parse_tempo(&good[..n]), None);
        }
        let all: [fn(&[u8]) -> bool; 5] = [
            |b| parse_scene(b).is_some(),
            |b| parse_patch_name(b).is_some(),
            |b| parse_tempo(b).is_some(),
            |b| parse_get_param(b).is_some(),
            |b| is_tuner_response(b) || is_state_broadcast(b),
        ];
        for f in all {
            assert!(!f(&[]));
            assert!(!f(&[0xf0, 0xf7]));
        }
        // junk NaN float from the device must not leak out of the tuner
        assert_eq!(
            parse_tuner_hz(&build(
                0x11,
                1,
                &[0x19, 0, 0x23, 0, 2, 0, 0x7f, 0x7f, 0x7f, 0x7f, 0x7f, 0]
            )),
            0.0
        );
    }
    fn preset_name_fixture() -> Vec<serde_json::Value> {
        include_str!("../../tests/fixtures/axe3/preset-names.jsonl")
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn unhex(s: &serde_json::Value) -> Vec<u8> {
        s.as_str()
            .unwrap()
            .split(' ')
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect()
    }

    #[test]
    fn query_preset_name_frame_bytes() {
        assert_eq!(
            build_query_preset_name(1),
            h("f0 00 01 74 10 01 2a 00 00 00 00 00 01 00 00 00 00 00 00 00 00 3f f7")
        );
        for v in preset_name_fixture() {
            let c = v["c"].as_u64().unwrap() as u16;
            assert_eq!(build_query_preset_name(c), unhex(&v["tx"]), "c={c}");
        }
    }

    #[test]
    fn preset_name_parses_real_replies() {
        for v in preset_name_fixture() {
            let got = parse_preset_name(&unhex(&v["rx"]));
            let want = match v["name"].as_str() {
                // fw 33.02 leaves the reply's index field 0
                Some(n) => Ok((0, n.to_string())),
                None => Err(v["status"].as_u64().unwrap() as u8),
            };
            assert_eq!(got, Some(want), "c={}", v["c"]);
        }
    }

    #[test]
    fn preset_name_status_05_is_past_the_end() {
        let f = h(
            "F0 00 01 74 10 01 2A 00 00 00 00 00 00 00 00 00 00 05 00 20 00 1E 11 29 55 \
                   02 51 32 3E 00 18 2D 42 02 51 4A 73 3A 08 04 02 01 00 40 20 10 08 04 02 01 \
                   00 40 20 10 08 04 00 00 1C F7",
        );
        assert_eq!(parse_preset_name(&f), Some(Err(5)));
    }

    #[test]
    fn preset_name_rejects_malformed() {
        let ok = unhex(&preset_name_fixture()[0]["rx"]);
        for n in 0..ok.len() {
            assert_eq!(parse_preset_name(&ok[..n]), None, "truncated to {n}");
        }
        assert_eq!(parse_preset_name(&build_query_preset_name(0)), None);
        assert_eq!(parse_preset_name(&build_set_scene(1)), None);
        let mut bad = ok.clone();
        bad[30] ^= 1; // checksum now wrong
        assert_eq!(parse_preset_name(&bad), None);
        assert_eq!(parse_preset_name(&[0xff; 64]), None);
    }

    #[test]
    fn builders_never_panic_on_out_of_range() {
        let _ = build_set_bypass(u16::MAX, true);
        let _ = build_set_tempo(u16::MAX);
        let _ = build_switch_preset(u16::MAX);
        let _ = build_set_scene_name(u8::MAX, "x");
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn grid_frames_match_axe_edit_capture() {
        // assets/grid.mon.pcap, Axe-Edit III on fw 33.02.
        let cases = [
            (
                build_grid_select(8),
                "f000017410013000000000000800000000000000002cf7",
            ),
            (
                build_grid_move(GRID_MOVE_DOWN),
                "f0000174100136000000000003000000000000000021f7",
            ),
            (
                build_grid_move(GRID_MOVE_UP),
                "f0000174100136000000000002000000000000000020f7",
            ),
            (
                build_grid_link(8, 14, false),
                "f0000174100135000000000002000000000000020004034066f7",
            ),
            (
                build_grid_link(14, 20, true),
                "f0000174100135000000000001000000000000020007050020f7",
            ),
            (
                build_grid_free_id(13),
                "f000017410013800000000000d000000000000000021f7",
            ),
            (
                build_grid_insert(72, 13),
                "f000017410013200480000000d000000000000000063f7",
            ),
            (
                build_grid_insert(1024, 6),
                "f0000174100132000008000006000000000000000028f7",
            ),
            (
                build_grid_remove(14),
                "f000017410013300000000000e000000000000000029f7",
            ),
        ];
        for (got, want) in cases {
            assert_eq!(got, hex(want));
        }
    }

    #[test]
    fn value_text_matches_axe_edit_capture() {
        // assets/nam.mon.pcapng (2026-12-06): footcontroller (199) param 1944, a layout name.
        let q = build_value_text(199, 1944);
        assert_eq!(q, hex("f000017410011a004701180f0000000000000000005ff7"));
        let reply = hex(
            "f000017410011a004701180f00000000000000200028112a24323d244d100c200000000000000000\
             00000000000000000000000000000000000012f7",
        );
        assert_eq!(
            parse_text_reply(&reply, SUB_VALUE_TEXT, 199, 1944)
                .map(|r| r.1)
                .as_deref(),
            Some("PERFORM 1")
        );
        assert_eq!(parse_text_reply(&reply, SUB_VALUE_TEXT, 199, 1945), None);
        assert_eq!(
            parse_text_reply(&reply[..20], SUB_VALUE_TEXT, 199, 1944),
            None
        );
    }

    #[test]
    fn fc_reads_and_writes_match_axe_edit_captures() {
        // nam.mon.pcapng: raw value of FC param 0 (layout 1 switch 1 tap category) = 6, Layout
        assert_eq!(
            build_raw_value(199, 0),
            hex("f000017410011b004701000000000000000000000049f7")
        );
        let raw = hex("f000017410011b00470100000600000000000000004ff7");
        assert_eq!(parse_raw_value(&raw, 199, 0), Some(6));
        assert_eq!(parse_raw_value(&raw, 199, 1), None);
        // fcedit.mon.pcapng: layout 8 switch 7 tap category (param 90) set to 3; the echo
        // says Scene, at 3/13 of the list
        assert_eq!(
            build_set_param(199, 90, 3),
            hex("f00001741001090047015a0000000002040000000007f7")
        );
        let echo = hex(
            "f00001741001090047015a00441d3173030000200029586c56731400000000000000000000000000\
             00000000000000000000000000000000000015f7",
        );
        let (c, text) = parse_text_reply(&echo, 0x09, 199, 90).unwrap();
        assert_eq!(text, "Scene");
        assert!((f32::from_bits(c) - 3.0 / 13.0).abs() < 1e-6);
    }

    #[test]
    fn meter_frames_match_the_hardware_capture() {
        // assets/grid.mon.pcap: Axe-Edit polling Compressor 1's meters on fw 33.02.
        assert_eq!(
            build_meter(46, 25),
            hex("f0000174100119002e0019000000000000000000003af7")
        );
        let reply = hex("f0000174100119002e001900777f7f7b030000000035f7");
        assert_eq!(
            parse_meter(&reply, 46, 25),
            Some(f32::from_bits(0x3f7f_fff7))
        );
        assert_eq!(parse_meter(&reply, 46, 28), None, "another param's reply");
        assert_eq!(meter_db(1.0), 0.0);
        assert_eq!(meter_db(0.1), -10.0);
        assert_eq!(meter_db(0.0), METER_FLOOR_DB);
        assert_eq!(meter_db(100.0), METER_CEIL_DB);
    }

    #[test]
    fn store_frame_matches_the_hardware_capture() {
        // assets/save.mon.pcapng (2026-12-06, fw 33.02): preset 121 saved in place; the unit
        // answered 0.6 s later with the same sub-action, c = 59
        assert_eq!(
            build_store_preset(121),
            hex("f000017410012600000000007900000000000000004bf7")
        );
    }

    #[test]
    fn store_frame_matches_upstream() {
        // ForgeFX-midi buildStorePreset: 26 00 00 00 00 00 <pn lo> <pn hi> 00 x 7; 300 = 2 x 128 + 44
        let f = build_store_preset(300);
        assert_eq!(
            &f[5..21],
            &[1, 0x26, 0, 0, 0, 0, 0, 44, 2, 0, 0, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn grid_swap_matches_axe_edit_capture() {
        // assets/blocks.mon.pcapng (2026-12-05, fw 33.02): Reverb 1 in cell 56 swapped with
        // the shunt 1030 one column right (cell 62). The reply's 1027 is the shunt placed by
        // the edit before.
        let swap = build_grid_swap(66, 0x38, 0x3e);
        assert_eq!(
            swap,
            hex("f000017410017a00420000000000000000000003001c0f40007cf7")
        );
        let reply = hex("f000017410017a004200000003080000000000000027f7");
        assert_eq!(parse_grid_reply(&reply, SUB_GRID_SWAP), Some(1027));
    }

    #[test]
    fn grid_replies_parse_c() {
        let free = hex("f0000174100138000000000000080000000000000024f7");
        assert_eq!(parse_grid_reply(&free, SUB_GRID_FREE_ID), Some(1024));
        let ins = hex("f0000174100132004800000003080000000000000065f7");
        assert_eq!(parse_grid_reply(&ins, SUB_GRID_INSERT), Some(1027));
        assert_eq!(parse_grid_reply(&ins, SUB_GRID_REMOVE), None);
        assert_eq!(parse_grid_reply(&ins[..10], SUB_GRID_INSERT), None);
    }
}
