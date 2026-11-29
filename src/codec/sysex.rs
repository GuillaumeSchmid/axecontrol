//! SysEx envelope, checksum and septet packing for the Axe-Fx III.
//! Ported from forgefx-midi v0.7.0 (Apache-2.0): shared/{checksum,septet16,
//! packValue,identify,firmware}.ts and gen3/axe-fx-iii/setParam.ts.

const HEADER: [u8; 4] = [0xf0, 0x00, 0x01, 0x74];
const MODEL_BROADCAST: u8 = 0x7f;
const FN_IDENTIFY: u8 = 0x00;
const FN_FIRMWARE: u8 = 0x08;

/// XOR of every byte, masked to 7 bits.
pub fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |a, b| a ^ b) & 0x7f
}

/// `F0 00 01 74 <model> <fn> <payload> <cs> F7`.
pub fn build(model: u8, func: u8, payload: &[u8]) -> Vec<u8> {
    let mut v = HEADER.to_vec();
    v.extend([model, func]);
    v.extend(payload);
    v.push(checksum(&v));
    v.push(0xf7);
    v
}

#[derive(Debug, PartialEq, Eq)]
pub struct Frame<'a> {
    pub model: u8,
    pub func: u8,
    pub payload: &'a [u8],
}

/// `None` on a bad header, missing `F7`, or bad checksum.
pub fn parse(bytes: &[u8]) -> Option<Frame<'_>> {
    // header(4) + model + fn + cs + F7
    if bytes.len() < 8 || bytes[..4] != HEADER || *bytes.last()? != 0xf7 {
        return None;
    }
    let cs_at = bytes.len() - 2;
    if checksum(&bytes[..cs_at]) != bytes[cs_at] {
        return None;
    }
    Some(Frame {
        model: bytes[4],
        func: bytes[5],
        payload: &bytes[6..cs_at],
    })
}

/// Panics if `n > 0x3fff`; callers must range-check first.
pub fn encode14(n: u16) -> [u8; 2] {
    assert!(n <= 0x3fff, "encode14: {n} out of range");
    [(n & 0x7f) as u8, (n >> 7) as u8]
}

pub fn decode14(lo: u8, hi: u8) -> u16 {
    (lo & 0x7f) as u16 | ((hi & 0x7f) as u16) << 7
}

pub fn pack_value16(v: u16) -> [u8; 3] {
    [(v & 0x7f) as u8, ((v >> 7) & 0x7f) as u8, (v >> 14) as u8]
}

pub fn unpack_value16(b0: u8, b1: u8, b2: u8) -> u16 {
    (b0 & 0x7f) as u16 | ((b1 & 0x7f) as u16) << 7 | ((b2 & 0x03) as u16) << 14
}

/// Sliding-window 8-to-7 pack: N raw bytes become N+1 septets. Window is 7
/// bytes wide; use `pack_septets_chunked` for longer input.
/// Panics if `raw.len() > 7`; callers must range-check first.
pub fn pack_septets(raw: &[u8]) -> Vec<u8> {
    assert!(
        raw.len() <= 7,
        "pack_septets: use the chunked variant above 7 bytes"
    );
    let mut out = Vec::with_capacity(raw.len() + 1);
    let mut carry = 0u8;
    for (i, &b) in raw.iter().enumerate() {
        let k = i + 1;
        out.push(((b >> k) & 0x7f) | carry);
        carry = ((b & !(0x7fu8 << k)) << (7 - k)) & 0x7f;
    }
    out.push(carry);
    out
}

/// `None` unless `raw_len <= 7` and `wire` is exactly `raw_len + 1` septets.
pub fn unpack_septets(wire: &[u8], raw_len: usize) -> Option<Vec<u8>> {
    if raw_len > 7 || wire.len() != raw_len + 1 {
        return None;
    }
    let mut out = vec![0u8; raw_len];
    for (i, &w) in wire.iter().enumerate() {
        let k = i + 1;
        let b = w & 0x7f;
        if i > 0 {
            out[i - 1] |= ((!(0x7fu32 >> k) & b as u32) >> (8 - k)) as u8;
        }
        if i < raw_len {
            out[i] = b << k;
        }
    }
    Some(out)
}

/// Window restarts every 7 raw bytes (7 -> 8 septets).
pub fn pack_septets_chunked(raw: &[u8]) -> Vec<u8> {
    raw.chunks(7).flat_map(pack_septets).collect()
}

/// `None` unless `wire` is exactly the packed length for `raw_len` bytes.
pub fn unpack_septets_chunked(wire: &[u8], raw_len: usize) -> Option<Vec<u8>> {
    if raw_len.checked_add(raw_len.div_ceil(7))? != wire.len() {
        return None;
    }
    let mut out = Vec::with_capacity(raw_len);
    let mut left = raw_len;
    for w in wire.chunks(8) {
        let n = left.min(7);
        out.extend(unpack_septets(w, n)?);
        left -= n;
    }
    Some(out)
}

/// IEEE-754 f32 as 5 LSB-first septets (gen-3 `encode5SeptetFloat32`).
pub fn pack_f32(v: f32) -> [u8; 5] {
    let u = v.to_bits();
    std::array::from_fn(|i| ((u >> (7 * i)) & 0x7f) as u8)
}

pub fn unpack_f32(s: &[u8; 5]) -> f32 {
    f32::from_bits(
        s.iter()
            .enumerate()
            .fold(0u32, |a, (i, &b)| a | ((b & 0x7f) as u32) << (7 * i)),
    )
}

pub fn build_identify_broadcast() -> Vec<u8> {
    build(MODEL_BROADCAST, FN_IDENTIFY, &[])
}

/// Model byte of any Fractal-headed frame (header + at least a fn byte).
pub fn parse_identify(frame: &[u8]) -> Option<u8> {
    (frame.len() > 5 && frame[..4] == HEADER).then(|| frame[4])
}

/// Model byte of an identify reply: a fn 0x00 frame from a real model (not the 0x7F
/// wildcard, which is our own broadcast echoed). Stricter than upstream identify.ts
/// `parseIdentifyResponse` (any Fractal header), so a stray broadcast can't answer.
pub fn parse_identify_reply(frame: &[u8]) -> Option<u8> {
    let m = parse_identify(frame)?;
    (frame[5] == FN_IDENTIFY && m != MODEL_BROADCAST).then_some(m)
}

pub fn build_firmware_query(model: u8) -> Vec<u8> {
    build(model, FN_FIRMWARE, &[])
}

/// `(major, minor)` from a fn 0x08 reply.
pub fn parse_firmware(frame: &[u8]) -> Option<(u8, u8)> {
    parse_identify(frame)?;
    (frame[5] == FN_FIRMWARE && frame.len() >= 8).then(|| (frame[6], frame[7]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_and_parse_round_trip() {
        let f = build(0x10, 0x0c, &[0x7f]);
        assert_eq!(*f.last().unwrap(), 0xf7);
        assert_eq!(
            parse(&f),
            Some(Frame {
                model: 0x10,
                func: 0x0c,
                payload: &[0x7f]
            })
        );
    }

    #[test]
    fn parse_rejects_bad_checksum() {
        let mut f = build(0x10, 0x0c, &[0x7f]);
        let n = f.len();
        f[n - 2] ^= 1;
        assert!(parse(&f).is_none());
    }

    #[test]
    fn parse_rejects_bad_header_and_missing_f7() {
        let mut f = build(0x10, 0x0c, &[1]);
        f[1] = 1;
        assert!(parse(&f).is_none());
        let mut g = build(0x10, 0x0c, &[1]);
        g.pop();
        assert!(parse(&g).is_none());
    }

    #[test]
    fn encode14_bounds() {
        assert_eq!(encode14(0x3fff), [0x7f, 0x7f]);
        assert_eq!(encode14(475), [0x5b, 0x03]);
        assert_eq!(decode14(0x5b, 0x03), 475);
    }

    #[test]
    fn pack_value16_round_trip() {
        for v in [0, 1, 0x7f, 0x80, 0xffff] {
            let [a, b, c] = pack_value16(v);
            assert!(a < 0x80 && b < 0x80 && c < 0x80);
            assert_eq!(unpack_value16(a, b, c), v);
        }
    }

    #[test]
    fn septet_round_trip() {
        for n in 1..=20usize {
            let raw: Vec<u8> = (0..n)
                .map(|i| (i as u8).wrapping_mul(37).wrapping_add(0x81))
                .collect();
            let w = pack_septets_chunked(&raw);
            assert!(w.iter().all(|b| *b < 0x80));
            assert_eq!(unpack_septets_chunked(&w, n).unwrap(), raw);
            if n <= 7 {
                assert_eq!(pack_septets(&raw), w);
                assert_eq!(unpack_septets(&w, n).unwrap(), raw);
            }
        }
    }

    #[test]
    fn unpack_never_panics_on_bad_lengths() {
        let w = [0x55u8; 20];
        assert_eq!(unpack_septets(&w[..9], 8), None); // raw_len > 7
        assert_eq!(unpack_septets(&w, 4), None); // oversized wire
        assert_eq!(unpack_septets(&w[..3], 4), None); // short wire
        assert_eq!(unpack_septets_chunked(&w[..3], 20), None); // truncated
        assert_eq!(unpack_septets_chunked(&w, 4), None); // oversized
        assert_eq!(unpack_septets_chunked(&[], usize::MAX), None);
        assert_eq!(unpack_septets_chunked(&[], 0), Some(vec![]));
    }

    #[test]
    fn f32_round_trip() {
        for v in [120.0f32, -44.819] {
            assert_eq!(unpack_f32(&pack_f32(v)), v);
        }
        // upstream FM9 capture: reverb ordinal 16 -> float32 16.0
        assert_eq!(pack_f32(16.0), [0x00, 0x00, 0x00, 0x0c, 0x04]);
    }

    // packvalue.test.ts samples: AM4-style packValue of float32 LE bytes.
    #[test]
    fn pack_value_goldens() {
        let samples: [(f32, [u8; 5]); 10] = [
            (0.0, [0x00, 0x00, 0x00, 0x00, 0x00]),
            (0.25 * 0.1, [0x66, 0x73, 0x19, 0x43, 0x60]),
            (0.5 * 0.1, [0x66, 0x73, 0x09, 0x43, 0x68]),
            (1.0 * 0.1, [0x66, 0x73, 0x19, 0x43, 0x68]),
            (1.5 * 0.1, [0x4d, 0x26, 0x23, 0x13, 0x70]),
            (2.0 * 0.1, [0x66, 0x73, 0x09, 0x43, 0x70]),
            (2.5 * 0.1, [0x00, 0x00, 0x10, 0x03, 0x70]),
            (3.0 * 0.1, [0x4d, 0x26, 0x33, 0x13, 0x70]),
            (4.0 * 0.1, [0x66, 0x73, 0x19, 0x43, 0x70]),
            (-1.0 / 12.0, [0x55, 0x6a, 0x55, 0x2b, 0x68]),
        ];
        for (v, wire) in samples {
            let raw = v.to_le_bytes();
            assert_eq!(pack_septets(&raw), wire, "{v}");
            assert_eq!(unpack_septets(&wire, 4).unwrap(), raw, "{v}");
        }
        let raw = [1u8, 2, 3, 4];
        assert_eq!(unpack_septets(&pack_septets(&raw), 4).unwrap(), raw);
    }

    #[test]
    fn checksum_goldens() {
        assert_eq!(checksum(&[]), 0);
        assert_eq!(checksum(&[0xf0, 0x00, 0x01, 0x74, 0x15, 0x02]), 0x12);
        assert_eq!(checksum(&[0xf0, 0x00, 0x01, 0x74, 0x15, 0x08]), 0x18);
    }

    #[test]
    fn identify_broadcast_frame() {
        let cs = (0xf0 ^ 0x01 ^ 0x74 ^ 0x7f) & 0x7f;
        assert_eq!(
            build_identify_broadcast(),
            [0xf0, 0x00, 0x01, 0x74, 0x7f, 0x00, cs, 0xf7]
        );
    }

    #[test]
    fn identify_reply_parses_model() {
        assert_eq!(parse_identify(&build(0x10, 0x00, &[])), Some(0x10));
        assert_eq!(
            parse_identify(&[0xf0, 0x43, 0x00, 0x08, 0x11, 0x00, 0xf7]),
            None
        );
        assert_eq!(parse_identify(&[0xf0, 0x00, 0x01, 0x74, 0x11]), None);
        assert_eq!(parse_identify_reply(&build(0x10, 0x00, &[])), Some(0x10));
        assert_eq!(parse_identify_reply(&build(0x10, 0x74, &[1, 2])), None);
        assert_eq!(parse_identify_reply(&build_identify_broadcast()), None);
    }

    #[test]
    fn firmware_query_frames() {
        let cs = (0xf0 ^ 0x01 ^ 0x74 ^ 0x11 ^ 0x08) & 0x7f;
        assert_eq!(
            build_firmware_query(0x11),
            [0xf0, 0x00, 0x01, 0x74, 0x11, 0x08, cs, 0xf7]
        );
        let q = build_firmware_query(0x10);
        assert_eq!(parse(&q).unwrap().func, 0x08);
    }

    #[test]
    fn firmware_reply_parse() {
        let mut f = vec![0xf0, 0x00, 0x01, 0x74, 0x11, 0x08, 12, 0, 0, 0];
        f.extend(b"11/03/2025\0");
        f.push(0xf7);
        assert_eq!(parse_firmware(&f), Some((12, 0)));
        assert_eq!(
            parse_firmware(&[0xf0, 0x43, 0x00, 0x08, 0x11, 0x08, 1, 0, 0xf7]),
            None
        );
        assert_eq!(
            parse_firmware(&[0xf0, 0x00, 0x01, 0x74, 0x11, 0x00, 0x00, 0xf7]),
            None
        );
        assert_eq!(
            parse_firmware(&[0xf0, 0x00, 0x01, 0x74, 0x11, 0x08, 0x0c]),
            None
        );
    }
}
