//! Generic per-block parameter extraction from a decompressed gen-3 body.
//! Ported from forgefx-midi v0.7.0 (Apache-2.0): gen3/blockParams.ts
//! (`readBlockParams`) and gen3/taper.ts (`gen3RawToDisplay`), driven by the
//! Axe-Fx III tables exported into the catalog.

use super::u16_at;
use crate::catalog::{BlockParamTables, Catalog, RangeRow};
use std::collections::BTreeSet;

/// Top of the wire scale (taper.ts `GEN3_WIRE_MAX`).
const WIRE_MAX: f64 = 65534.0;
/// A family reserves eid..eid+3 in the grid id space.
const INSTANCE_SPAN: u16 = 4;

#[derive(Debug, Clone, PartialEq)]
pub struct DecodedParam {
    pub param_id: u16,
    pub name: String,
    pub label: String,
    pub kind: Option<String>,
    pub raw: u16,
    /// Display value for numeric params; `None` for enums.
    pub value: Option<f64>,
    pub unit: Option<String>,
    pub enum_label: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DecodedBlock {
    pub effect_id: u16,
    pub family: String,
    pub slug: String,
    pub instance: u8,
    /// Amp only: 0-3 (A-D).
    pub channel: Option<u8>,
    pub type_name: Option<String>,
    pub params: Vec<DecodedParam>,
}

/// taper.ts `gen3TaperIsLog`: explicit taper wins, else typecode nibble 4.
fn taper_is_log(r: &RangeRow) -> bool {
    if r.display_min <= 0.0 {
        return false;
    }
    match &r.taper {
        Some(t) => t == "log",
        None => (r.typecode.unwrap_or(0) >> 4) & 0xf == 4,
    }
}

/// Display value -> raw wire value (inverse of `raw_to_display`), clamped to the wire range.
pub fn display_to_raw(r: &RangeRow, display: f64) -> u16 {
    if r.display_max == r.display_min {
        return display.round().clamp(0.0, WIRE_MAX) as u16;
    }
    let f = if taper_is_log(r) && r.display_max > 0.0 {
        (display.max(r.display_min) / r.display_min).ln() / (r.display_max / r.display_min).ln()
    } else {
        (display - r.display_min) / (r.display_max - r.display_min)
    };
    (f * WIRE_MAX).round().clamp(0.0, WIRE_MAX) as u16 // clamped to the u16 wire range
}

/// taper.ts `gen3RawToDisplay`.
pub fn raw_to_display(r: &RangeRow, raw: u16) -> f64 {
    let f = f64::from(raw) / WIRE_MAX;
    if taper_is_log(r) && r.display_max > 0.0 {
        r.display_min * (r.display_max / r.display_min).powf(f)
    } else {
        r.display_min + f * (r.display_max - r.display_min)
    }
}

/// effectId u16 LE + >=8 zero bytes, at/after `floor`.
fn find_header(body: &[u8], eid: u16, floor: usize) -> Option<usize> {
    let want = eid.to_le_bytes();
    (floor..body.len().saturating_sub(10))
        .find(|&i| body[i..i + 2] == want && body[i + 2..i + 10].iter().all(|&b| b == 0))
}

/// `<FAMILY>_MODEL` where it exists, else `<FAMILY>_TYPE`.
pub fn type_param_for(t: &BlockParamTables, family: &str) -> Option<u16> {
    let params = t.params_by_family.get(family)?;
    let find = |suffix: &str| {
        let want = format!("{family}_{suffix}");
        params.iter().find(|p| p.name == want).map(|p| p.param_id)
    };
    find("MODEL").or_else(|| find("TYPE"))
}

fn enum_label(
    t: &BlockParamTables,
    family: &str,
    slug: &str,
    pid: u16,
    is_type: bool,
    ord: u16,
) -> String {
    let from_override = t
        .enum_overrides
        .get(family)
        .and_then(|m| m.get(&pid.to_string()))
        .and_then(|l| l.get(usize::from(ord)))
        .filter(|s| !s.is_empty());
    if let Some(s) = from_override {
        return s.clone();
    }
    if is_type
        && let Some(hit) = t
            .rosters
            .get(slug)
            .and_then(|r| r.iter().find(|e| e.value == u32::from(ord)))
    {
        return hit.name.clone();
    }
    format!("#{ord}")
}

/// Selectable `(raw value, label)` pairs for an enum param: the override list, else the
/// roster for a TYPE param, else `#n` placeholders.
pub fn enum_choices(
    t: &BlockParamTables,
    family: &str,
    slug: &str,
    pid: u16,
    is_type: bool,
    count: u32,
) -> Vec<(u16, String)> {
    let over = t
        .enum_overrides
        .get(family)
        .and_then(|m| m.get(&pid.to_string()));
    if let Some(l) = over {
        let v: Vec<_> = l
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.is_empty())
            .map(|(i, s)| (i as u16, s.clone())) // lists are short, well under u16
            .collect();
        if !v.is_empty() {
            return v;
        }
    }
    if is_type && let Some(r) = t.rosters.get(slug) {
        return r
            .iter()
            .filter_map(|e| Some((u16::try_from(e.value).ok()?, e.name.clone())))
            .collect();
    }
    (0..count.min(u32::from(u16::MAX)) as u16) // clamped
        .map(|i| (i, format!("#{i}")))
        .collect()
}

struct Ctx<'a> {
    body: &'a [u8],
    cat: &'a Catalog,
}

impl Ctx<'_> {
    fn decode_one(
        &self,
        eid: u16,
        family: &str,
        header: usize,
        instance: u8,
        channel: Option<u8>,
    ) -> DecodedBlock {
        let m = &self.cat.block_param_model;
        let (t, layout) = (&m.tables, &m.layout);
        let slug = t
            .family_to_slug
            .as_ref()
            .and_then(|s| s.get(family).cloned())
            .unwrap_or_else(|| family.to_lowercase());
        let type_pid = type_param_for(t, family);
        let ch_off = channel.map_or(0, |c| usize::from(c) * layout.amp_channel_stride as usize);
        let base = header + layout.param_array_base as usize + ch_off;
        let ranges = t.ranges.get(family);
        let mut type_name = None;
        let params = t
            .params_by_family
            .get(family)
            .into_iter()
            .flatten()
            .map(|p| {
                let r = ranges.and_then(|m| m.get(&p.param_id));
                let raw = u16_at(self.body, base + 2 * usize::from(p.param_id));
                let is_type = type_pid == Some(p.param_id);
                let (mut value, mut e_label) = (None, None);
                match r {
                    Some(r) if r.kind.as_deref() == Some("enum") => {
                        e_label = Some(enum_label(t, family, &slug, p.param_id, is_type, raw));
                    }
                    Some(r) if r.display_max != r.display_min => {
                        value = Some(raw_to_display(r, raw))
                    }
                    _ => value = Some(f64::from(raw)),
                }
                if is_type && e_label.is_some() {
                    type_name = e_label.clone();
                }
                DecodedParam {
                    param_id: p.param_id,
                    name: p.name.clone(),
                    label: p.display_label.clone().unwrap_or_else(|| p.name.clone()),
                    kind: r.and_then(|r| r.kind.clone()),
                    raw,
                    value,
                    unit: Some(p.unit.clone()),
                    enum_label: e_label,
                }
            });
        let params: Vec<_> = params.collect();
        DecodedBlock {
            effect_id: eid,
            family: family.to_string(),
            slug,
            instance,
            channel,
            type_name,
            params,
        }
    }
}

/// `readBlockParams` for the Axe-Fx III model in `cat`. `placed` gates which
/// instances are read (avoids phantom headers). Blocks whose header is not
/// found are skipped.
pub fn read_block_params(body: &[u8], placed: &BTreeSet<u16>, cat: &Catalog) -> Vec<DecodedBlock> {
    let m = &cat.block_param_model;
    let (t, layout) = (&m.tables, &m.layout);
    let ctx = Ctx { body, cat };
    let mut out = Vec::new();
    for &eid in placed {
        let Some(family) = t.family_by_effect_id.get(&eid.to_string()) else {
            continue;
        };
        if !t.params_by_family.contains_key(family) {
            continue;
        }
        let Some(header) = find_header(body, eid, layout.param_region_floor as usize) else {
            continue;
        };
        let instance = 1
            + (1..=INSTANCE_SPAN)
                .filter_map(|k| eid.checked_sub(k))
                .filter(|e| {
                    placed.contains(e) && t.family_by_effect_id.get(&e.to_string()) == Some(family)
                })
                .count() as u8; // at most INSTANCE_SPAN (4)
        if *family == layout.amp_family {
            for ch in 0..layout.amp_channels.min(255) as u8
            /* clamped */
            {
                out.push(ctx.decode_one(eid, family, header, instance, Some(ch)));
            }
        } else {
            out.push(ctx.decode_one(eid, family, header, instance, None));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;
    use crate::codec::{body::decode_body, preset};
    use serde_json::Value;

    const SYX: &[u8] = include_bytes!("../../tests/fixtures/axe3/gift-of-tone.syx");
    const GOLDEN: &str = include_str!("../../tests/fixtures/axe3/gift-of-tone.params.json");

    fn decoded() -> Vec<DecodedBlock> {
        let d = preset::parse_preset_dump(SYX, 0x10).unwrap();
        let raw = preset::decode_raw_patch(&d.chunks).unwrap();
        let cat = catalog::axe3_base();
        let b = decode_body(&raw.body, cat).unwrap();
        let placed = b
            .grid
            .iter()
            .filter(|c| !c.is_shunt && c.effect_id > 0)
            .map(|c| c.effect_id)
            .collect();
        read_block_params(&raw.body, &placed, cat)
    }

    fn close(a: f64, b: f64) -> bool {
        a == b || (a - b).abs() <= 1e-12 * a.abs().max(b.abs())
    }

    fn s(v: &Value) -> Option<String> {
        v.as_str().map(String::from)
    }

    #[test]
    fn gift_of_tone_params_match_golden() {
        let golden: Value = serde_json::from_str(GOLDEN).unwrap();
        let gb = golden["blocks"].as_array().unwrap();
        let got = decoded();
        assert_eq!(got.len(), gb.len());
        for (b, g) in got.iter().zip(gb) {
            let tag = format!("{} ch{:?}", b.family, b.channel);
            assert_eq!(
                u64::from(b.effect_id),
                g["effectId"].as_u64().unwrap(),
                "{tag}"
            );
            assert_eq!(b.family, g["family"].as_str().unwrap(), "{tag}");
            assert_eq!(b.slug, g["slug"].as_str().unwrap(), "{tag}");
            assert_eq!(
                u64::from(b.instance),
                g["instance"].as_u64().unwrap(),
                "{tag}"
            );
            assert_eq!(b.channel.map(u64::from), g["channel"].as_u64(), "{tag}");
            assert_eq!(b.type_name, s(&g["typeName"]), "{tag}");
            let gp = g["params"].as_array().unwrap();
            assert_eq!(b.params.len(), gp.len(), "{tag}");
            for (p, q) in b.params.iter().zip(gp) {
                let t = format!("{tag} {}", p.name);
                assert_eq!(u64::from(p.param_id), q["paramId"].as_u64().unwrap(), "{t}");
                assert_eq!(p.name, q["name"].as_str().unwrap(), "{t}");
                assert_eq!(p.label, q["label"].as_str().unwrap(), "{t}");
                assert_eq!(p.kind, s(&q["kind"]), "{t}");
                assert_eq!(p.unit, s(&q["unit"]), "{t}");
                assert_eq!(u64::from(p.raw), q["raw"].as_u64().unwrap(), "{t}");
                assert_eq!(p.enum_label, s(&q["enumLabel"]), "{t}");
                match (p.value, q["value"].as_f64()) {
                    (Some(a), Some(e)) => assert!(close(a, e), "{t}: {a} vs {e}"),
                    (a, e) => assert_eq!(a, e, "{t}"),
                }
            }
        }
    }

    #[test]
    fn taper_round_trip_gift_of_tone_params() {
        let cat = catalog::axe3_base();
        let (mut n, mut worst) = (0, 0i32);
        for b in decoded() {
            for p in &b.params {
                let Some(v) = p.value else { continue };
                let Some(r) = cat.block_param_model.tables.ranges[&b.family].get(&p.param_id)
                else {
                    continue;
                };
                if r.kind.as_deref() != Some("float") || r.display_max == r.display_min {
                    continue;
                }
                assert!(close(raw_to_display(r, p.raw), v), "{} fwd", p.name);
                let back = display_to_raw(r, v);
                let err = (i32::from(back) - i32::from(p.raw)).abs();
                assert!(err <= 1, "{} raw {} back {back}", p.name, p.raw);
                (n, worst) = (n + 1, worst.max(err));
            }
        }
        assert!(n > 100, "only {n} params");
        println!("taper round trip: {n} params, max raw error {worst}");
    }

    #[test]
    fn gift_of_tone_models() {
        let got = decoded();
        let name = |fam: &str| {
            got.iter()
                .find(|b| b.family == fam)
                .and_then(|b| b.type_name.clone())
        };
        assert_eq!(name("DISTORT").as_deref(), Some("Herbie CH3"));
        assert_eq!(name("FUZZ").as_deref(), Some("T808 OD"));
        assert_eq!(name("DELAY").as_deref(), Some("Stereo BBD"));
    }

    #[test]
    fn hostile_bodies_do_not_panic() {
        let cat = catalog::axe3_base();
        let placed: BTreeSet<u16> = (0..300).collect();
        for body in [&[][..], &[0u8; 7], &[0u8; 6000], &[0xffu8; 9000]] {
            read_block_params(body, &placed, cat);
        }
    }
}
