//! NAM A2 models: the `.nam` file (JSON) to the 16,384-word image the unit stores, and that
//! image to the 'T'/'U'/'V' SysEx transfer.
//!
//! Not upstream: from a static analysis of Axe-Edit III 1.15.04 (its `.nam` parser
//! `sub_1403eacb0`, the image writer `sub_1403e8030` and the transfer encoder
//! `sub_1403ec8d0`), not yet checked against a capture. Only the A2 layout is accepted: a
//! `SlimmableContainer` whose smallest and largest sub-models have the two networks the
//! firmware runs (1,871 and 12,146 weights).

use super::sysex;
use serde_json::Value;

/// Weights of the small and large networks the firmware implements.
pub const SMALL_WEIGHTS: usize = 1871;
pub const LARGE_WEIGHTS: usize = 12146;
/// Words in the stored image.
pub const IMAGE_WORDS: usize = 0x4000;
/// Words per 'U' message.
const BLOCK_WORDS: usize = 128;

pub const FN_HEADER: u8 = 0x54;
pub const FN_DATA: u8 = 0x55;
pub const FN_FOOTER: u8 = 0x56;

/// The text fields, in image order.
pub const TEXT_FIELDS: [&str; 7] = [
    "name",
    "modeled_by",
    "gear_make",
    "gear_model",
    "gear_type",
    "tone_type",
    "trainer",
];
const LEVELS: [&str; 4] = ["loudness", "gain", "input_level_dbu", "output_level_dbu"];
const KNOBS: [&str; 10] = [
    "drive1", "drive2", "bass", "mid", "treble", "depth", "presence", "master", "bright", "sens",
];

#[derive(Debug, Clone, PartialEq)]
pub struct NamModel {
    /// `TEXT_FIELDS`, at most 31 ASCII characters each.
    pub text: [String; 7],
    /// The "nam-content-v1" SHA-256 of the whole model.
    pub hash: [u8; 32],
    /// loudness, gain (both required), input and output level in dBu (NaN when absent).
    pub levels: [f32; 4],
    pub small: Vec<f32>,
    pub large: Vec<f32>,
    /// The captured gear's knob settings (NaN when absent); shown, not used for the sound.
    pub knobs: [f32; 10],
}

impl NamModel {
    pub fn name(&self) -> &str {
        &self.text[0]
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum NamError {
    #[error("not a NAM A2 model (architecture {0}); only NAM A2 files are accepted")]
    NotA2(String),
    #[error("not a valid NAM A2 model: {0}")]
    Invalid(&'static str),
}

/// Text as the unit stores it: the first 31 characters, anything outside 1..=127 as `?`.
fn ascii31(s: &str) -> String {
    s.chars()
        .take(31)
        .map(|c| {
            if (1..=127).contains(&(c as u32)) {
                c
            } else {
                '?'
            }
        })
        .collect()
}

fn f32_or_nan(v: Option<&Value>) -> f32 {
    v.and_then(Value::as_f64).map_or(f32::NAN, |x| x as f32)
}

/// 64 hex digits after the last `:` (as in "nam-content-v1:<hex>").
fn parse_hash(s: &str) -> Option<[u8; 32]> {
    let hex = s.rsplit(':').next()?;
    if hex.len() != 64 || !hex.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// The weights of a leaf model as f32, `None` when missing or not finite.
fn weights(model: &Value) -> Option<Vec<f32>> {
    model
        .get("weights")?
        .as_array()?
        .iter()
        .map(|w| w.as_f64().map(|x| x as f32).filter(|x| x.is_finite()))
        .collect()
}

/// Axe-Edit's "nam-content-v1" serialization of a model tree, for its SHA-256.
// ponytail: the widths are a guess (the writer goes through indirect calls): u32 LE weight
// counts, f32 LE weights. Only used when neither the file's `weights_hash` nor TONE3000's
// `content_hash` is there; check against an Axe-Edit export of such a file.
fn content_bytes(model: &Value, out: &mut Vec<u8>) -> Option<()> {
    match model.get("architecture").and_then(Value::as_str) {
        Some("SlimmableContainer") => {
            let mut subs: Vec<(f64, &Value)> = model
                .pointer("/config/submodels")?
                .as_array()?
                .iter()
                .map(|s| Some((s.get("max_value")?.as_f64()?, s.get("model")?)))
                .collect::<Option<_>>()?;
            subs.sort_by(|a, b| a.0.total_cmp(&b.0));
            if subs.windows(2).any(|w| w[0].0 == w[1].0) {
                return None;
            }
            for (_, m) in subs {
                content_bytes(m, out)?;
            }
        }
        Some("Sequential") => {
            for m in model.pointer("/config/models")?.as_array()? {
                content_bytes(m, out)?;
            }
        }
        _ => {
            let w = weights(model)?;
            out.extend((w.len() as u32).to_le_bytes());
            for x in w {
                let x = if x == 0.0 { 0.0f32 } else { x }; // -0.0 counts as 0.0
                out.extend(x.to_le_bytes());
            }
        }
    }
    Some(())
}

fn computed_hash(root: &Value) -> Option<[u8; 32]> {
    use sha2::Digest;
    let mut buf = b"nam-content-v1\0".to_vec();
    content_bytes(root, &mut buf)?;
    Some(sha2::Sha256::digest(&buf).into())
}

/// Parse a `.nam` file. `fallback_name` names a model whose metadata has none (the file
/// name); `content_hash` is TONE3000's fingerprint of it, used when the file has no
/// `weights_hash`. Never panics on bad input.
pub fn parse_a2(
    json: &str,
    fallback_name: &str,
    content_hash: Option<&str>,
) -> Result<NamModel, NamError> {
    let root: Value = serde_json::from_str(json).map_err(|_| NamError::Invalid("not JSON"))?;
    match root.get("architecture").and_then(Value::as_str) {
        Some("SlimmableContainer") => {}
        Some(a) if !a.is_empty() => return Err(NamError::NotA2(a.to_string())),
        _ => return Err(NamError::Invalid("no architecture")),
    }
    let subs = root
        .pointer("/config/submodels")
        .and_then(Value::as_array)
        .ok_or(NamError::Invalid("no sub-models"))?;
    let ranked: Vec<(f64, &Value)> = subs
        .iter()
        .filter_map(|s| Some((s.get("max_value")?.as_f64()?, s.get("model")?)))
        .collect();
    let small = ranked.iter().min_by(|a, b| a.0.total_cmp(&b.0));
    let large = ranked.iter().max_by(|a, b| a.0.total_cmp(&b.0));
    let (Some(small), Some(large)) = (small, large) else {
        return Err(NamError::Invalid("no sub-models"));
    };
    let mut small = weights(small.1).ok_or(NamError::Invalid("bad weights"))?;
    let mut large = weights(large.1).ok_or(NamError::Invalid("bad weights"))?;
    if small.len() < SMALL_WEIGHTS || large.len() < LARGE_WEIGHTS {
        return Err(NamError::Invalid("networks smaller than A2"));
    }
    small.truncate(SMALL_WEIGHTS);
    large.truncate(LARGE_WEIGHTS);

    let meta = root
        .get("metadata")
        .ok_or(NamError::Invalid("no metadata"))?;
    let num = |k: &str| meta.get(k).filter(|v| !v.is_null());
    if num("loudness").is_none() || num("gain").is_none() {
        return Err(NamError::Invalid("no loudness or gain"));
    }
    let text: [String; 7] =
        TEXT_FIELDS.map(|k| ascii31(meta.get(k).and_then(Value::as_str).unwrap_or_default()));
    let mut text = text;
    if text[0].is_empty() {
        text[0] = ascii31(fallback_name);
    }
    let hash = meta
        .get("weights_hash")
        .and_then(Value::as_str)
        .and_then(parse_hash)
        .or_else(|| content_hash.and_then(parse_hash))
        .or_else(|| computed_hash(&root))
        .unwrap_or_default();
    Ok(NamModel {
        text,
        hash,
        levels: LEVELS.map(|k| f32_or_nan(num(k))),
        small,
        large,
        knobs: KNOBS.map(|k| f32_or_nan(num(k))),
    })
}

/// The 16,384-word image the unit stores.
pub fn image(m: &NamModel) -> Vec<u32> {
    let mut w = Vec::with_capacity(IMAGE_WORDS);
    for t in &m.text {
        let mut b = [0u8; 32];
        for (slot, c) in b.iter_mut().zip(t.bytes().take(31)) {
            *slot = c;
        }
        w.extend(
            b.chunks(4)
                .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])),
        );
    }
    // Axe-Edit marks the top byte of the name's last word (byte 31, always 0).
    w[7] |= 0x6000_0000;
    w.extend(
        m.hash
            .chunks(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])),
    );
    let floats = m
        .levels
        .iter()
        .chain(&m.small)
        .chain(&m.large)
        .chain(&m.knobs);
    w.extend(floats.map(|f| f.to_bits()));
    w.resize(IMAGE_WORDS, 0);
    w
}

/// A 32-bit word as 5 septets, least significant first.
fn septets(w: u32) -> [u8; 5] {
    [0, 7, 14, 21, 28].map(|s| ((w >> s) & 0x7f) as u8)
}

fn word(s: &[u8]) -> u32 {
    s.iter()
        .enumerate()
        .fold(0, |a, (i, &b)| a | u32::from(b & 0x7f) << (7 * i))
}

/// Where a transfer goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// The volatile NAM Scratch Pad (TEMP), to audition a model.
    ScratchPad,
    /// User slot, zero-based.
    Slot(u16),
}

/// The 130 frames of a transfer: 'T' header, 128 'U' blocks of 128 words, 'V' footer with
/// the XOR of all words. `model` is the unit's model byte.
pub fn transfer(image: &[u32], target: Target, model: u8) -> Vec<Vec<u8>> {
    let (to, slot) = match target {
        Target::ScratchPad => (0x7f, 0),
        Target::Slot(n) => (0, n),
    };
    let mut out = vec![sysex::build(
        model,
        FN_HEADER,
        &[to, (slot & 0x7f) as u8, ((slot >> 7) & 0x7f) as u8, 0, 0, 1],
    )];
    for block in image.chunks(BLOCK_WORDS) {
        let n = block.len() as u16;
        let mut p = vec![(n & 0x7f) as u8, (n >> 7) as u8];
        p.extend(block.iter().flat_map(|&w| septets(w)));
        out.push(sysex::build(model, FN_DATA, &p));
    }
    let xor = image.iter().fold(0, |a, w| a ^ w);
    out.push(sysex::build(model, FN_FOOTER, &septets(xor)));
    out
}

/// A transfer back to its target and image: every frame's checksum, 16,384 words and the
/// footer's XOR must hold. The driver checks every transfer with it before sending.
pub fn parse_transfer(frames: &[&[u8]]) -> Option<(Target, Vec<u32>)> {
    let mut target = None;
    let mut words = Vec::with_capacity(IMAGE_WORDS);
    let mut xor_ok = false;
    for f in frames {
        let body = f.get(..f.len().checked_sub(2)?)?;
        if f.last() != Some(&0xf7) || sysex::checksum(body) != f[f.len() - 2] {
            return None;
        }
        let fr = sysex::parse(f)?;
        match fr.func {
            FN_HEADER => {
                let p = fr.payload.get(..3)?;
                let slot = sysex::decode14(p[1], p[2]);
                target = Some(if p[0] == 0x7f {
                    Target::ScratchPad
                } else {
                    Target::Slot(slot)
                });
            }
            FN_DATA => {
                let p = fr.payload;
                let n = usize::from(sysex::decode14(*p.first()?, *p.get(1)?));
                let data = p.get(2..2 + 5 * n)?;
                words.extend(data.chunks(5).map(word));
            }
            FN_FOOTER => {
                let x = word(fr.payload.get(..5)?);
                xor_ok = x == words.iter().fold(0, |a, w| a ^ w);
            }
            _ => return None,
        }
    }
    (words.len() == IMAGE_WORDS && xor_ok).then_some((target?, words))
}

/// Split a `.syx` file into its frames.
#[allow(dead_code)] // with `parse_transfer`
pub fn split_syx(bytes: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            0xf0 => start = Some(i),
            0xf7 => {
                if let Some(s) = start.take() {
                    out.push(&bytes[s..=i]);
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    /// An A2 file shaped like TONE3000's: three sub-models, the middle one dropped.
    pub(crate) fn a2_json(name: Option<&str>) -> String {
        let leaf = |n: usize, k: f64| {
            json!({"architecture": "WaveNet", "config": {},
                   "weights": (0..n).map(|i| k + i as f64 * 1e-4).collect::<Vec<_>>()})
        };
        let mut meta = json!({"loudness": -18.5, "gain": 0.62, "modeled_by": "Tester",
                              "gear_make": "Fractal", "bass": 5.0});
        if let Some(n) = name {
            meta["name"] = json!(n);
        }
        json!({
            "version": "0.5.4",
            "architecture": "SlimmableContainer",
            "config": {"submodels": [
                {"max_value": 1.0, "model": leaf(LARGE_WEIGHTS + 3, 2.0)},
                {"max_value": 0.3, "model": leaf(SMALL_WEIGHTS, 1.0)},
                {"max_value": 0.6, "model": leaf(5000, 9.0)},
            ]},
            "metadata": meta,
            "sample_rate": 48000,
        })
        .to_string()
    }

    #[test]
    fn a2_keeps_the_smallest_and_largest_networks() {
        let m = parse_a2(&a2_json(Some("Plexi Crunch")), "file", None).unwrap();
        assert_eq!(m.name(), "Plexi Crunch");
        assert_eq!(m.text[1], "Tester");
        assert_eq!(
            (m.small.len(), m.large.len()),
            (SMALL_WEIGHTS, LARGE_WEIGHTS)
        );
        assert_eq!(m.small[0], 1.0);
        assert_eq!(m.large[0], 2.0, "the 1.0 sub-model, not the 0.6 one");
        assert_eq!(m.levels[0], -18.5);
        assert!(m.levels[2].is_nan(), "no input level");
        assert_eq!(m.knobs[2], 5.0);
        assert!(m.knobs[0].is_nan());
        assert_ne!(m.hash, [0; 32], "computed when there is no hash");
    }

    #[test]
    fn names_fall_back_and_are_cut_to_31_ascii_chars() {
        let m = parse_a2(&a2_json(None), "Clean Channel", None).unwrap();
        assert_eq!(m.name(), "Clean Channel");
        let m = parse_a2(&a2_json(Some(&"é".repeat(40))), "x", None).unwrap();
        assert_eq!(m.name(), "?".repeat(31));
    }

    #[test]
    fn a_hash_from_the_file_or_tone3000_wins() {
        let h = format!("nam-content-v1:{}", "ab".repeat(32));
        let m = parse_a2(&a2_json(Some("x")), "x", Some(&h)).unwrap();
        assert_eq!(m.hash, [0xab; 32]);
        let mut v: Value = serde_json::from_str(&a2_json(Some("x"))).unwrap();
        v["metadata"]["weights_hash"] = json!(format!("nam-content-v1:{}", "01".repeat(32)));
        let m = parse_a2(&v.to_string(), "x", Some(&h)).unwrap();
        assert_eq!(m.hash, [0x01; 32]);
    }

    #[test]
    fn rejects_what_axe_edit_rejects() {
        assert_eq!(parse_a2("{", "x", None), Err(NamError::Invalid("not JSON")));
        let wavenet = json!({"architecture": "WaveNet", "weights": [], "metadata": {}});
        assert!(matches!(
            parse_a2(&wavenet.to_string(), "x", None),
            Err(NamError::NotA2(a)) if a == "WaveNet"
        ));
        let mut v: Value = serde_json::from_str(&a2_json(Some("x"))).unwrap();
        v["metadata"]["gain"] = Value::Null;
        assert!(
            parse_a2(&v.to_string(), "x", None).is_err(),
            "gain required"
        );
        let mut v: Value = serde_json::from_str(&a2_json(Some("x"))).unwrap();
        v["config"]["submodels"][1]["model"]["weights"] = json!([1.0, 2.0]);
        assert!(
            parse_a2(&v.to_string(), "x", None).is_err(),
            "small network too small"
        );
        v["config"]["submodels"] = json!("nope");
        assert!(parse_a2(&v.to_string(), "x", None).is_err());
    }

    #[test]
    fn image_layout_follows_the_editor() {
        let m = parse_a2(&a2_json(Some("Plexi")), "x", None).unwrap();
        let w = image(&m);
        assert_eq!(w.len(), IMAGE_WORDS);
        assert_eq!(w[0], u32::from_le_bytes(*b"Plex"));
        assert_eq!(w[1], u32::from(b'i'));
        assert_eq!(w[7], 0x6000_0000, "the name block's marker");
        assert_eq!(w[64], (-18.5f32).to_bits());
        assert_eq!(w[68], 1.0f32.to_bits(), "small network first");
        assert_eq!(w[68 + SMALL_WEIGHTS], 2.0f32.to_bits());
        assert_eq!(w[14085 + 2], 5.0f32.to_bits(), "bass");
        assert!(w[14095..].iter().all(|&x| x == 0));
    }

    #[test]
    fn transfer_has_the_editors_shape_and_reads_back() {
        let m = parse_a2(&a2_json(Some("Plexi")), "x", None).unwrap();
        let img = image(&m);
        let frames = transfer(&img, Target::Slot(130), 0x10);
        assert_eq!(frames.len(), 130);
        assert_eq!(frames[0].len(), 14);
        assert_eq!(&frames[0][5..12], &[FN_HEADER, 0, 130 & 0x7f, 1, 0, 0, 1]);
        assert!(
            frames[1..129]
                .iter()
                .all(|f| f.len() == 650 && f[5] == FN_DATA)
        );
        assert_eq!(&frames[1][6..8], &[0x00, 0x01], "128 words");
        assert_eq!(frames[129].len(), 13);
        assert_eq!(frames.iter().map(Vec::len).sum::<usize>(), 83_227);
        let refs: Vec<&[u8]> = frames.iter().map(Vec::as_slice).collect();
        assert_eq!(
            parse_transfer(&refs),
            Some((Target::Slot(130), img.clone()))
        );
        let scratch = transfer(&img, Target::ScratchPad, 0x10);
        assert_eq!(scratch[0][6], 0x7f);
        // a flipped bit fails the checksum
        let mut bad = frames.clone();
        bad[5][100] ^= 1;
        let refs: Vec<&[u8]> = bad.iter().map(Vec::as_slice).collect();
        assert_eq!(parse_transfer(&refs), None);
        let file: Vec<u8> = frames.concat();
        assert_eq!(split_syx(&file).len(), 130);
    }

    #[test]
    fn one_weight_goes_out_as_in_the_report() {
        // Report 3, section 7: 0xBC4A4588 as 5 septets, least significant first.
        assert_eq!(septets(0xBC4A_4588), [0x08, 0x0B, 0x29, 0x62, 0x0B]);
        assert_eq!(word(&septets(0xBC4A_4588)), 0xBC4A_4588);
    }
}
