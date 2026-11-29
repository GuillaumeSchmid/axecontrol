//! Gen-3 preset dump framing (0x77/0x78/0x79) and raw-patch decode (3-to-16
//! septet unpack, dynamic Huffman, CRC-16/CCITT). Parse only.
//! Ported from forgefx-midi v0.7.0 (Apache-2.0): gen3/presetDump.ts, presetHuffman.ts.

use super::{DecodeError, sysex};

const FUNC_HEADER: u8 = 0x77;
const FUNC_CHUNK: u8 = 0x78;
const FUNC_FOOTER: u8 = 0x79;
pub const HEADER_LEN: usize = 13;
pub const CHUNK_LEN: usize = 3082;
pub const FOOTER_LEN: usize = 11;
pub const CHUNKS_PER_PRESET: usize = 16;

const CRC_OFFSET: usize = 0x04;
const DECOMP_SIZE_OFFSET: usize = 0x48;
const COMP_SIZE_OFFSET: usize = 0x4a;
const BODY_OFFSET: usize = 0x4c;
const CRC_INIT: u16 = 0xaa55;

#[derive(Debug, Clone)]
pub struct PresetDump {
    pub model: u8,
    pub header_payload: Vec<u8>,
    pub chunks: Vec<Vec<u8>>,
    pub footer_payload: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct RawPatch {
    pub crc_valid: bool,
    pub empty: bool,
    pub body: Vec<u8>,
}

/// Read one frame at `at`: returns (func, total length, payload).
/// Running out of bytes (no F7) means truncation, reported as `NoFooter`.
fn read_frame(bytes: &[u8], at: usize, model: u8) -> Result<(u8, usize, &[u8]), DecodeError> {
    let rest = bytes.get(at..).unwrap_or(&[]);
    if rest.len() < 6 {
        return Err(DecodeError::NoFooter);
    }
    if rest[4] != model {
        return Err(DecodeError::WrongModel(rest[4]));
    }
    let end = rest[6..].iter().position(|&b| b == 0xf7).map(|p| p + 6);
    let end = end.ok_or(DecodeError::NoFooter)?;
    let frame = &rest[..=end];
    let f = sysex::parse(frame).ok_or(DecodeError::BadFrame)?;
    Ok((f.func, frame.len(), f.payload))
}

fn expect(func: u8, want: u8, len: usize, want_len: usize) -> Result<(), DecodeError> {
    if func != want {
        return Err(DecodeError::BadFrame);
    }
    if len != want_len {
        return Err(DecodeError::BadLength(len));
    }
    Ok(())
}

/// `bytes` = concatenated frames of one dump; trailing bytes are ignored.
pub fn parse_preset_dump(bytes: &[u8], model: u8) -> Result<PresetDump, DecodeError> {
    if bytes.len() < HEADER_LEN {
        return Err(DecodeError::NoHeader);
    }
    let (func, len, hp) = read_frame(bytes, 0, model)?;
    expect(func, FUNC_HEADER, len, HEADER_LEN).map_err(|e| match e {
        DecodeError::BadFrame => DecodeError::NoHeader,
        e => e,
    })?;
    let header_payload = hp.to_vec();
    let mut cursor = len;
    let mut chunks = Vec::new();
    loop {
        // func byte sits at cursor+5; too few bytes left means truncation
        let Some(&func) = bytes.get(cursor + 5) else {
            return Err(DecodeError::NoFooter);
        };
        if func == FUNC_FOOTER {
            break;
        }
        let (func, len, payload) = read_frame(bytes, cursor, model)?;
        expect(func, FUNC_CHUNK, len, CHUNK_LEN)?;
        chunks.push(payload.to_vec());
        cursor += len;
    }
    if chunks.is_empty() {
        return Err(DecodeError::NoChunks);
    }
    let (func, len, fp) = read_frame(bytes, cursor, model)?;
    expect(func, FUNC_FOOTER, len, FOOTER_LEN)?;
    Ok(PresetDump {
        model,
        header_payload,
        chunks,
        footer_payload: fp.to_vec(),
    })
}

/// Name from chunk 0: ushort words after the 2-byte discriminator, magic 0xAA55
/// at word 1, ASCII from word 4 (2 chars/word, up to 16 words). "" if no magic.
pub fn preset_name(d: &PresetDump) -> String {
    let Some(c) = d.chunks.first() else {
        return String::new();
    };
    let word = |i: usize| -> u16 {
        let g = |k: usize| u32::from(c.get(2 + i * 3 + k).copied().unwrap_or(0));
        ((g(0) | (g(1) << 7) | (g(2) << 14)) & 0xffff) as u16
    };
    if word(1) != 0xaa55 {
        return String::new();
    }
    let mut name = String::new();
    for i in 0..16 {
        let w = word(4 + i);
        let lo = (w & 0xff) as u8;
        if lo == 0 {
            break;
        }
        name.push(char::from(lo));
        let hi = (w >> 8) as u8;
        if hi == 0 {
            break;
        }
        name.push(char::from(hi));
    }
    name.trim_end().to_string()
}

/// 3 septets per little-endian u16 word.
fn decode3to16(p: &[u8]) -> Vec<u8> {
    p.as_chunks::<3>()
        .0
        .iter()
        .flat_map(|t| {
            let v = (u32::from(t[0]) | (u32::from(t[1]) << 7) | (u32::from(t[2]) << 14)) & 0xffff;
            [(v & 0xff) as u8, (v >> 8) as u8]
        })
        .collect()
}

enum Node {
    Leaf(u8),
    Branch(Box<Node>, Box<Node>),
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bit: u8,
}

impl BitReader<'_> {
    fn exhausted(&self) -> bool {
        self.pos >= self.data.len()
    }
    /// Lenient: zero-fills past the end (used for the symbol stream).
    fn read_bit(&mut self) -> u8 {
        let b = self.data.get(self.pos).copied().unwrap_or(0);
        let out = (b >> (7 - self.bit)) & 1;
        self.bit += 1;
        if self.bit == 8 {
            self.bit = 0;
            self.pos += 1;
        }
        out
    }
    /// Strict: errors past the end (used while reading the tree).
    fn read_bit_strict(&mut self) -> Result<u8, DecodeError> {
        if self.exhausted() {
            return Err(DecodeError::Huffman("tree truncated".into()));
        }
        Ok(self.read_bit())
    }
}

/// A byte-symbol tree has at most 256 leaves, so at most 255 internal nodes.
const MAX_TREE_INTERNALS: usize = 255;

fn build_tree(r: &mut BitReader, internals: &mut usize) -> Result<Node, DecodeError> {
    if r.read_bit_strict()? == 1 {
        let mut v = 0u8;
        for _ in 0..8 {
            v = (v << 1) | r.read_bit_strict()?;
        }
        return Ok(Node::Leaf(v));
    }
    *internals += 1;
    if *internals > MAX_TREE_INTERNALS {
        return Err(DecodeError::Huffman(
            "tree malformed (more than 256 symbols)".into(),
        ));
    }
    let left = build_tree(r, internals)?;
    let right = build_tree(r, internals)?;
    Ok(Node::Branch(Box::new(left), Box::new(right)))
}

fn huffman_uncompress(data: &[u8], output_size: usize) -> Result<Vec<u8>, DecodeError> {
    let mut r = BitReader {
        data,
        pos: 0,
        bit: 0,
    };
    let root = build_tree(&mut r, &mut 0)?;
    let mut out = Vec::with_capacity(output_size);
    while out.len() < output_size {
        if r.exhausted() {
            break;
        }
        let mut node = &root;
        while let Node::Branch(l, rt) = node {
            node = if r.read_bit() == 1 { rt } else { l };
        }
        if let Node::Leaf(v) = node {
            out.push(*v);
        }
    }
    Ok(out)
}

/// CRC-16/CCITT (poly 0x1021, MSB-first).
fn crc16ccitt(data: &[u8], init: u16) -> u16 {
    data.iter().fold(init, |mut crc, &b| {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
        crc
    })
}

/// CRC over the whole raw patch with the stored CRC field treated as zero.
fn compute_raw_patch_crc(raw: &[u8]) -> u16 {
    let mut tmp = raw.to_vec();
    for b in tmp.iter_mut().skip(CRC_OFFSET).take(2) {
        *b = 0;
    }
    crc16ccitt(&tmp, CRC_INIT)
}

fn is_empty_raw_patch(raw: &[u8]) -> bool {
    !raw.is_empty() && raw.iter().all(|&b| b == 0)
}

fn u16le(b: &[u8], off: usize) -> usize {
    let g = |i: usize| usize::from(b.get(i).copied().unwrap_or(0));
    g(off) | (g(off + 1) << 8)
}

pub fn decode_raw_patch(chunks: &[Vec<u8>]) -> Result<RawPatch, DecodeError> {
    if chunks.is_empty() {
        return Err(DecodeError::NoChunks);
    }
    // strip the 2-byte chunk discriminator
    let packed: Vec<u8> = chunks
        .iter()
        .flat_map(|c| c.iter().skip(2).copied())
        .collect();
    let raw = decode3to16(&packed);
    if is_empty_raw_patch(&raw) {
        return Ok(RawPatch {
            crc_valid: false,
            empty: true,
            body: Vec::new(),
        });
    }
    let stored = u16le(&raw, CRC_OFFSET);
    let crc_valid = stored == usize::from(compute_raw_patch_crc(&raw));
    let decomp = u16le(&raw, DECOMP_SIZE_OFFSET);
    let comp = u16le(&raw, COMP_SIZE_OFFSET);
    let start = BODY_OFFSET.min(raw.len());
    let comp_data = &raw[start..(BODY_OFFSET + comp).min(raw.len())];
    let body = huffman_uncompress(comp_data, decomp)?;
    Ok(RawPatch {
        crc_valid,
        empty: false,
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::axe3::MODEL;

    const SYX: &[u8] = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/axe3/gift-of-tone.syx"
    ));
    const GOLD: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/axe3/gift-of-tone.body.json"
    ));

    fn gold() -> serde_json::Value {
        serde_json::from_str(GOLD).unwrap()
    }

    #[test]
    fn gift_of_tone_parses() {
        let d = parse_preset_dump(SYX, MODEL).unwrap();
        let frames = SYX
            .windows(6)
            .filter(|w| w[0] == 0xf0 && w[5] == 0x78)
            .count();
        assert_eq!(d.model, 0x10);
        assert_eq!(d.chunks.len(), frames);
        assert_eq!(d.chunks.len(), CHUNKS_PER_PRESET);
        assert_eq!(preset_name(&d), gold()["preset_name"].as_str().unwrap());
    }

    #[test]
    fn gift_of_tone_crc_valid() {
        let d = parse_preset_dump(SYX, MODEL).unwrap();
        let p = decode_raw_patch(&d.chunks).unwrap();
        assert!(p.crc_valid && !p.empty);
        let want: String = gold()["body_hex"].as_str().unwrap().to_string();
        let got: String = p.body.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(got, want.to_lowercase());
    }

    #[test]
    fn truncated_dump_errors() {
        assert_eq!(
            parse_preset_dump(&SYX[..SYX.len() / 2], MODEL).unwrap_err(),
            DecodeError::NoFooter
        );
    }

    #[test]
    fn empty_slot_is_empty() {
        let p = decode_raw_patch(&vec![vec![0u8; 3074]; 16]).unwrap();
        assert!(p.empty && p.body.is_empty() && !p.crc_valid);
    }

    #[test]
    fn hostile_input_never_panics() {
        for n in 0..40 {
            let _ = parse_preset_dump(&SYX[..n], MODEL);
        }
        assert_eq!(
            parse_preset_dump(SYX, 0x11).unwrap_err(),
            DecodeError::WrongModel(0x10)
        );
        let _ = decode_raw_patch(&[vec![], vec![1], vec![0x7f; 3074]]);
        let d = parse_preset_dump(SYX, MODEL).unwrap();
        let mut c = d.chunks.clone();
        c[0][2 + 3 * 0x25] = 0x7f; // corrupt a size field
        let _ = decode_raw_patch(&c);
    }
}
