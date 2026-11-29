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
pub const FN_QUERY_SCENE_NAME: u8 = 0x0e;
pub const FN_TEMPO_TAP: u8 = 0x10;
pub const FN_SET_GET_TEMPO: u8 = 0x14;
pub const FN_MULTIPURPOSE_RESPONSE: u8 = 0x64;
pub const FN_REQUEST_EDIT_BUFFER_DUMP: u8 = 0x43;
pub const FN_REQUEST_PRESET_DUMP: u8 = 0x03;
/// Preset-number sentinel for the edit buffer (gen3.ts `EDIT_BUFFER`).
pub const EDIT_BUFFER: u16 = 0x3fff;
pub const FN_PARAMETER_SETGET: u8 = 0x01;
pub const FN_DISPLAY_PAGE: u8 = 0x12;

pub const SUB_ACTION_SET_TYPED: [u8; 2] = [0x09, 0x00];
pub const SUB_ACTION_SET_CONTINUOUS: [u8; 2] = [0x52, 0x00];
pub const SUB_ACTION_SWITCH_PRESET: [u8; 2] = [0x27, 0x00];
pub const SUB_ACTION_SET_PRESET_NAME: u8 = 0x28;
pub const SUB_ACTION_SET_SCENE_NAME: u8 = 0x2b;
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

pub fn build_get_bypass(eid: u16) -> Vec<u8> {
    let [a, b] = e14(eid);
    frame(FN_SET_GET_BYPASS, &[a, b, QUERY_SENTINEL])
}

/// `(effect id, bypassed)`.
pub fn parse_bypass(bytes: &[u8]) -> Option<(u16, bool)> {
    match payload_of(bytes, FN_SET_GET_BYPASS)? {
        [a, b, dd, ..] => Some((decode14(*a, *b), dd & 1 != 0)),
        _ => None,
    }
}

/// `ch` 0..=3 = A..D.
pub fn build_set_channel(eid: u16, ch: u8) -> Vec<u8> {
    let [a, b] = e14(eid);
    frame(FN_SET_GET_CHANNEL, &[a, b, ch & 0x7f])
}

pub fn build_get_channel(eid: u16) -> Vec<u8> {
    let [a, b] = e14(eid);
    frame(FN_SET_GET_CHANNEL, &[a, b, QUERY_SENTINEL])
}

pub fn parse_channel(bytes: &[u8]) -> Option<(u16, u8)> {
    match payload_of(bytes, FN_SET_GET_CHANNEL)? {
        [a, b, dd, ..] => Some((decode14(*a, *b), dd & 7)),
        _ => None,
    }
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

/// `None` queries the current scene.
pub fn build_query_scene_name(idx: Option<u8>) -> Vec<u8> {
    frame(
        FN_QUERY_SCENE_NAME,
        &[idx.map_or(QUERY_SENTINEL, |i| i & 0x7f)],
    )
}

pub fn parse_scene_name(bytes: &[u8]) -> Option<(u8, String)> {
    let (idx, name) = payload_of(bytes, FN_QUERY_SCENE_NAME)?.split_first()?;
    Some((idx & 7, decode_name(name)))
}

/// fn 0x01 name write: 32-byte space-padded name, 8-to-7 packed.
/// Non-printable-ASCII chars are dropped and the name is cut at 32.
fn name_frame(sub: u8, pid: u16, name: &str) -> Vec<u8> {
    let mut raw = [0x20u8; NAME_FIELD_BYTES];
    let printable = name.bytes().filter(|b| (0x20..=0x7e).contains(b));
    for (slot, b) in raw.iter_mut().zip(printable) {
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

/// Detected fundamental in Hz; 0.0 when absent, malformed or non-finite.
pub fn parse_tuner_hz(bytes: &[u8]) -> f32 {
    let hz = sysex::parse(bytes)
        .and_then(|f| f.payload.get(6..11))
        .and_then(|s| <&[u8; 5]>::try_from(s).ok())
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

/// Continuous SET (sub 52 00): value is `float32(normalized 0..1)`.
pub fn build_set_param_continuous(eid: u16, pid: u16, value: f32) -> Vec<u8> {
    param_frame(SUB_ACTION_SET_CONTINUOUS, eid, pid, pack_f32(value))
}

pub fn build_get_param(eid: u16, pid: u16) -> Vec<u8> {
    param_frame(SUB_ACTION_SET_TYPED, eid, pid, [0; 5])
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

// ---- edit buffer / broadcast / errors ----

pub fn build_request_edit_buffer_dump() -> Vec<u8> {
    frame(FN_REQUEST_EDIT_BUFFER_DUMP, &[])
}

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

/// `(echoed fn, result code)` of a 0x64 reply.
pub fn parse_multipurpose(bytes: &[u8]) -> Option<(u8, u8)> {
    match payload_of(bytes, FN_MULTIPURPOSE_RESPONSE)? {
        [f, c, ..] => Some((f & 0x7f, c & 0x7f)),
        _ => None,
    }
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
    fn get_bypass_frame_bytes() {
        assert_eq!(build_get_bypass(46), h("f0000174100a2e007f4ef7"));
    }
    #[test]
    fn set_channel_frame_bytes() {
        assert_eq!(build_set_channel(46, 0), h("f0000174100b2e000030f7"));
        assert_eq!(build_set_channel(46, 1), h("f0000174100b2e000131f7"));
        assert_eq!(build_set_channel(46, 3), h("f0000174100b2e000333f7"));
    }
    #[test]
    fn get_channel_frame_bytes() {
        assert_eq!(build_get_channel(46), h("f0000174100b2e007f4ff7"));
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
    fn query_scene_name_frame_bytes() {
        assert_eq!(build_query_scene_name(Some(0)), h("f0000174100e001bf7"));
        assert_eq!(build_query_scene_name(Some(7)), h("f0000174100e071cf7"));
        assert_eq!(build_query_scene_name(None), h("f0000174100e7f64f7"));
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
    fn request_edit_buffer_dump_frame_bytes() {
        assert_eq!(build_request_edit_buffer_dump(), build(MODEL, 0x43, &[]));
        assert_eq!(build_request_edit_buffer_dump()[5], 0x43);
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
    #[test]
    fn set_param_continuous_oracle_frames() {
        assert_eq!(
            build_set_param_continuous(58, 7, 0.498_408_44),
            as_iii("f0000174110152003a000700645e7c77030000000048f7")
        );
        assert_eq!(
            build_set_param_continuous(58, 7, 0.722_816_77),
            as_iii("f0000174110152003a00070005156479030000000074f7")
        );
    }
    #[test]
    fn get_param_frame_bytes() {
        assert_eq!(
            build_get_param(66, 0),
            h("f000017410010900420000000000000000000000005ff7")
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
        assert_eq!(parse_bypass(&build_set_bypass(46, true)), Some((46, true)));
        assert_eq!(
            parse_bypass(&build_set_bypass(66, false)),
            Some((66, false))
        );
        assert_eq!(parse_channel(&build_set_channel(46, 3)), Some((46, 3)));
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
        sysex::encode14(n).to_vec()
    }
    #[test]
    fn scene_name_parse() {
        let mut p = vec![3u8];
        p.extend(b"SOLO".iter().chain([0x20u8; 28].iter()));
        assert_eq!(
            parse_scene_name(&frame(FN_QUERY_SCENE_NAME, &p)),
            Some((3, "SOLO".into()))
        );
    }
    #[test]
    fn multipurpose_parse() {
        assert_eq!(
            parse_multipurpose(&frame(0x64, &[0x0a, 0x05])),
            Some((0x0a, 0x05))
        );
        assert_eq!(parse_multipurpose(&frame(0x64, &[0x0a])), None);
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
        let good = build_set_bypass(46, true);
        let mut bad_cs = good.clone();
        let n = bad_cs.len();
        bad_cs[n - 2] ^= 1;
        let wrong_fn = build_set_channel(46, 1);
        assert_eq!(parse_bypass(&bad_cs), None);
        assert_eq!(parse_bypass(&wrong_fn), None);
        assert_eq!(parse_bypass(&frame(FN_SET_GET_BYPASS, &[46, 0])), None); // payload too short
        assert_eq!(
            parse_bypass(&build(0x11, FN_SET_GET_BYPASS, &[46, 0, 1])),
            None
        ); // other model
        for n in 0..good.len() {
            assert_eq!(parse_bypass(&good[..n]), None);
        }
        let all: [fn(&[u8]) -> bool; 8] = [
            |b| parse_channel(b).is_some(),
            |b| parse_scene(b).is_some(),
            |b| parse_scene_name(b).is_some(),
            |b| parse_patch_name(b).is_some(),
            |b| parse_tempo(b).is_some(),
            |b| parse_get_param(b).is_some(),
            |b| parse_multipurpose(b).is_some(),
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
    #[test]
    fn builders_never_panic_on_out_of_range() {
        let _ = build_set_bypass(u16::MAX, true);
        let _ = build_get_param(u16::MAX, u16::MAX);
        let _ = build_set_tempo(u16::MAX);
        let _ = build_switch_preset(u16::MAX);
        let _ = build_set_scene_name(u8::MAX, "x");
    }
}
