//! Gen-3 decompressed patch body: scene names, routing grid and the placed-block
//! chain (Axe-Fx III profile only: 6 rows x 14 cols). Ported from forgefx-midi
//! v0.7.0 (Apache-2.0): gen3/presetBody.ts `decodeGen3Body`. Modifiers, scene
//! controllers and the amp1 convenience map are not ported (not needed yet).

use super::{DecodeError, u16_at};
use crate::catalog::Catalog;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

/// presetBody.ts:165-168 DEVICE_PROFILES[MODEL_AXE_FX_III].gridRows / gridCols.
const GRID_ROWS: usize = 6;
const GRID_COLS: usize = 14;
/// presetBody.ts:379 GRID_BASE.
const GRID_BASE: usize = 0x104;
/// presetBody.ts:50 BLOCK_HEADER_WORDS.
const BLOCK_HEADER_WORDS: usize = 23;
/// presetBody.ts:55 HEADER_SIGNATURE_GAP (bytes).
const HEADER_SIGNATURE_GAP: usize = 12;
/// presetBody.ts:375-376 SCENE_MIDI_EID / SCENE_MIDI_NAME.
const SCENE_MIDI_EID: u16 = 190;
const SCENE_MIDI_NAME: &str = "Scene MIDI";

/// presetBody.ts:236-244 EFFECT_BASES: grid effect id -> block family (instances 1..4 = base..base+3).
const EFFECT_BASES: &[(u16, &str)] = &[
    (37, "Input"),
    (42, "Output"),
    (46, "Comp"),
    (50, "GEQ"),
    (54, "PEQ"),
    (58, "Amp"),
    (62, "Cab"),
    (66, "Reverb"),
    (70, "Delay"),
    (74, "MultiTap"),
    (78, "Chorus"),
    (82, "Flanger"),
    (86, "Rotary"),
    (90, "Phaser"),
    (94, "Wah"),
    (98, "Formant"),
    (102, "Vol/Pan"),
    (106, "Tremolo"),
    (110, "Pitch"),
    (114, "Filter"),
    (118, "Drive"),
    (122, "Enhancer"),
    (126, "Mixer"),
    (130, "Synth"),
    (138, "Megatap"),
    (146, "Gate"),
    (150, "RingMod"),
    (154, "MultiComp"),
    (158, "Ten-Tap"),
    (162, "Resonator"),
    (166, "Looper"),
    (178, "Plex Delay"),
    (182, "Send"),
    (186, "Return"),
    (191, "Multiplexer"),
    (206, "NAM"), // not upstream: NAM Player 1 (assets/nam.mon.pcapng)
];

/// presetBody.ts:109-119 (SHARED_TYPE_LOCS) and :179 (III typeLocations: Amp/Delay/Reverb at
/// header word 17, Comp at param word 6). Blocks not listed have no type.
#[derive(Clone, Copy)]
enum TypeLoc {
    Header(usize),
    Param(usize),
}

fn type_loc(block: &str) -> Option<TypeLoc> {
    match block {
        "Chorus" | "Drive" | "Filter" | "Flanger" | "Phaser" | "Tremolo" | "Wah" | "Enhancer"
        | "Rotary" | "Amp" | "Delay" | "Reverb" => Some(TypeLoc::Header(17)),
        "Comp" => Some(TypeLoc::Param(6)),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridCell {
    pub effect_id: u16,
    pub row: u8,
    pub col: u8,
    pub route_flag: u16,
    pub name: String,
    pub from_rows: Vec<u8>,
    pub is_shunt: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub block: String,
    pub effect_id: u16,
    pub type_id: Option<u32>,
    pub type_name: Option<String>,
    /// Per scene (8): channel letter. Upstream's `ch_N` for N >= 4 is shown as '?'.
    pub scene_channels: Vec<char>,
    pub scene_bypass: Vec<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresetBody {
    pub scene_names: Vec<String>,
    pub grid: Vec<GridCell>,
    pub blocks: Vec<Block>,
}

fn effect_family(eid: u16) -> Option<&'static str> {
    EFFECT_BASES
        .iter()
        .find(|&&(b, _)| eid.checked_sub(b).is_some_and(|d| d <= 3))
        .map(|&(_, n)| n)
}

/// presetBody.ts `effectName`: "Amp 1", "Drive 2", ...
fn effect_name(eid: u16) -> Option<String> {
    let (base, name) = EFFECT_BASES
        .iter()
        .find(|&&(b, _)| eid.checked_sub(b).is_some_and(|d| d <= 3))?;
    Some(format!("{name} {}", eid - base + 1))
}

/// Per-block effect-type rosters (upstream gen3BodyTables TYPE_BINARY_IDS, minus Amp/DynaCab).
fn type_rosters() -> &'static BTreeMap<String, BTreeMap<String, String>> {
    static R: OnceLock<BTreeMap<String, BTreeMap<String, String>>> = OnceLock::new();
    R.get_or_init(|| {
        serde_json::from_slice(include_bytes!("../../assets/axe3/type_rosters.json"))
            .expect("embedded type_rosters.json")
    })
}

/// presetBody.ts `typeName` for the III: Amp via the catalog's DISTORT type enum, else the rosters.
fn type_name(block: &str, id: u16, cat: &Catalog) -> Option<String> {
    let name = if block == "Amp" {
        let t = &cat.block_param_model.tables;
        t.enum_overrides
            .get(&cat.block_param_model.layout.amp_family)?
            .get("0")?
            .get(usize::from(id))?
    } else {
        type_rosters().get(block)?.get(&id.to_string())?
    };
    (!name.is_empty()).then(|| name.clone())
}

fn ascii_name(d: &[u8], start: usize, len: usize) -> String {
    d.get(start..)
        .unwrap_or(&[])
        .iter()
        .take(len)
        .take_while(|&&b| b != 0)
        .map(|&b| char::from(b))
        .collect::<String>()
        .trim()
        .to_string()
}

fn parse_grid(d: &[u8]) -> Vec<GridCell> {
    let words_per_col = GRID_ROWS * 2;
    let mut out = Vec::new();
    for col in 0..GRID_COLS {
        for row in 0..GRID_ROWS {
            let idx = col * words_per_col + row * 2;
            let eid = u16_at(d, GRID_BASE + idx * 2);
            let flag = u16_at(d, GRID_BASE + (idx + 1) * 2);
            if eid == 0 {
                continue;
            }
            let is_shunt = eid > 1000;
            let name = if is_shunt {
                format!("Shunt {}", i32::from(eid) - 1023)
            } else if eid == SCENE_MIDI_EID {
                SCENE_MIDI_NAME.to_string()
            } else {
                effect_name(eid).unwrap_or_else(|| format!("eid_{eid}"))
            };
            out.push(GridCell {
                effect_id: eid,
                row: row as u8, // < GRID_ROWS (6)
                col: col as u8, // < GRID_COLS (14)
                route_flag: flag,
                name,
                from_rows: (0..GRID_ROWS as u8) // 6 fits
                    .filter(|r| flag & (1 << r) != 0)
                    .collect(),
                is_shunt,
            });
        }
    }
    out
}

/// First of two consecutive 25x1 modifier blocks (`findRecordWalkStart`).
fn find_record_walk_start(d: &[u8]) -> Option<usize> {
    let size = (BLOCK_HEADER_WORDS + 25) * 2;
    (0x200..d.len().saturating_sub(70)).step_by(2).find(|&off| {
        let next = off + size;
        u16_at(d, off + 30) == 25
            && u16_at(d, off + 32) == 1
            && next + 34 <= d.len()
            && u16_at(d, next + 30) == 25
            && u16_at(d, next + 32) == 1
    })
}

fn walk_blocks(d: &[u8], chain_start: usize, placed: &BTreeSet<u16>, cat: &Catalog) -> Vec<Block> {
    let mut out = Vec::new();
    let mut pos = chain_start;
    while pos + BLOCK_HEADER_WORDS * 2 + 2 <= d.len() {
        let cols = usize::from(u16_at(d, pos + 30));
        let rows = usize::from(u16_at(d, pos + 32));
        if cols == 0 || rows == 0 || cols > 500 || rows > 8 {
            break;
        }
        let size = (BLOCK_HEADER_WORDS + cols * rows) * 2;
        if pos + size > d.len() {
            break;
        }
        let step = pos + size;
        if cols == 25 && rows == 1 {
            pos = step;
            continue;
        }
        let sig = if pos >= HEADER_SIGNATURE_GAP {
            u16_at(d, pos - HEADER_SIGNATURE_GAP)
        } else {
            0
        };
        if !placed.contains(&sig) {
            pos = step;
            continue;
        }
        if sig == SCENE_MIDI_EID {
            if cols == 257 && rows == 1 {
                out.push(Block {
                    block: SCENE_MIDI_NAME.into(),
                    effect_id: sig,
                    type_id: None,
                    type_name: None,
                    scene_channels: vec![],
                    scene_bypass: vec![],
                });
            }
            pos = step;
            continue;
        }
        let Some(name) = effect_family(sig) else {
            pos = step;
            continue;
        };
        let params_start = pos + BLOCK_HEADER_WORDS * 2;
        let mut b = Block {
            block: name.into(),
            effect_id: sig,
            type_id: None,
            type_name: None,
            scene_channels: vec![],
            scene_bypass: vec![],
        };
        if pos >= 2 {
            // header words [-1,0..6] = channel, [7..14] = bypass
            let ch =
                std::iter::once(u16_at(d, pos - 2)).chain((0..7).map(|i| u16_at(d, pos + i * 2)));
            b.scene_channels = ch
                .map(|v| b"ABCD".get(usize::from(v)).map_or('?', |&c| char::from(c)))
                .collect();
            b.scene_bypass = (0..8).map(|i| u16_at(d, pos + (7 + i) * 2) != 0).collect();
        }
        // Cab has no block-level type; other blocks follow the type-location rule.
        let tid = match type_loc(name).filter(|_| name != "Cab") {
            Some(TypeLoc::Header(w)) => Some(u16_at(d, pos + w * 2)),
            // per-channel (rows >= 4) param-located types are not surfaced at block level
            Some(TypeLoc::Param(w)) if rows < 4 => Some(u16_at(d, params_start + w * 2)),
            _ => None,
        };
        if let Some(t) = tid {
            b.type_id = Some(u32::from(t));
            b.type_name = type_name(name, t, cat);
        }
        out.push(b);
        pos = step;
    }
    out
}

/// Decode scene names, grid and block chain. Mirrors upstream's partial results:
/// a body too short for a section yields that section empty. Errors only when the
/// body is too short for any section (< scene-name table).
pub fn decode_body(body: &[u8], cat: &Catalog) -> Result<PresetBody, DecodeError> {
    if body.len() < GRID_BASE {
        return Err(DecodeError::BadLength(body.len()));
    }
    let scene_names = (0..8).map(|i| ascii_name(body, 4 + i * 32, 32)).collect();
    let grid_end = GRID_BASE + GRID_ROWS * GRID_COLS * 4;
    let grid = if body.len() >= grid_end {
        parse_grid(body)
    } else {
        vec![]
    };
    let placed: BTreeSet<u16> = grid
        .iter()
        .filter(|c| !c.is_shunt)
        .map(|c| c.effect_id)
        .collect();
    let blocks = find_record_walk_start(body)
        .map(|walk| {
            // upstream skips the 32-entry x 96-byte pre-chain modifier table when present
            let base = walk + 30;
            let last = base + 31 * 96;
            let has_table = last + 24 <= body.len()
                && u16_at(body, last) == 25
                && u16_at(body, last + 2) == 1
                && (u16_at(body, base + 54) == 4 || u16_at(body, base + 96 + 54) == 5);
            let start = if has_table { walk + 32 * 96 } else { walk };
            walk_blocks(body, start, &placed, cat)
        })
        .unwrap_or_default();
    Ok(PresetBody {
        scene_names,
        grid,
        blocks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{catalog, codec::preset};
    use serde_json::Value;

    const SYX: &[u8] = include_bytes!("../../tests/fixtures/axe3/gift-of-tone.syx");
    const GOLDEN: &str = include_str!("../../tests/fixtures/axe3/gift-of-tone.body.json");

    fn decoded() -> PresetBody {
        let d = preset::parse_preset_dump(SYX, 0x10).unwrap();
        let raw = preset::decode_raw_patch(&d.chunks).unwrap();
        decode_body(&raw.body, catalog::axe3_base()).unwrap()
    }

    #[test]
    fn gift_of_tone_grid_matches_golden() {
        let g: Value = serde_json::from_str(GOLDEN).unwrap();
        let want = g["grid"].as_array().unwrap();
        let got = decoded().grid;
        assert_eq!(got.len(), want.len());
        for (c, w) in got.iter().zip(want) {
            let rows: Vec<u8> = w["from_rows"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|v| u8::try_from(v.as_u64().unwrap()).unwrap())
                        .collect()
                })
                .unwrap_or_default();
            assert_eq!(u64::from(c.effect_id), w["effect_id"].as_u64().unwrap());
            assert_eq!(u64::from(c.row), w["row"].as_u64().unwrap());
            assert_eq!(u64::from(c.col), w["col"].as_u64().unwrap());
            assert_eq!(u64::from(c.route_flag), w["route_flag"].as_u64().unwrap());
            assert_eq!(c.name, w["name"].as_str().unwrap());
            assert_eq!(c.from_rows, rows);
            assert_eq!(c.is_shunt, w["is_shunt"].as_bool().unwrap_or(false));
        }
    }

    #[test]
    fn gift_of_tone_scene_names_match_golden() {
        let g: Value = serde_json::from_str(GOLDEN).unwrap();
        let want: Vec<&str> = g["scene_names"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(decoded().scene_names, want);
    }

    #[test]
    fn gift_of_tone_blocks_match_golden() {
        let g: Value = serde_json::from_str(GOLDEN).unwrap();
        let want = g["blocks"].as_array().unwrap();
        let got = decoded().blocks;
        assert_eq!(got.len(), want.len());
        for (b, w) in got.iter().zip(want) {
            assert_eq!(b.block, w["block"].as_str().unwrap());
            assert_eq!(b.type_id.map(u64::from), w["type_id"].as_u64());
            assert_eq!(b.type_name.as_deref(), w["type"].as_str());
            let ch: Vec<char> = w["scene_channels"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().chars().next().unwrap())
                .collect();
            assert_eq!(b.scene_channels, ch);
            let by: Vec<bool> = w["scene_bypass"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_bool().unwrap())
                .collect();
            assert_eq!(b.scene_bypass, by);
        }
    }

    #[test]
    fn hostile_bodies_do_not_panic() {
        let cat = catalog::axe3_base();
        assert!(decode_body(&[], cat).is_err());
        for fill in [0u8, 0xff, 25, 1] {
            for len in [0x104usize, 0x300, 0x1c4, 0x254, 0x400, 9000] {
                let _ = decode_body(&vec![fill; len], cat);
            }
        }
        let d = preset::parse_preset_dump(SYX, 0x10).unwrap();
        let body = preset::decode_raw_patch(&d.chunks).unwrap().body;
        for n in (0..body.len()).step_by(61) {
            let _ = decode_body(&body[..n], cat);
        }
    }
}
