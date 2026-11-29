//! Axe-Fx III tables exported from upstream by `tools/export-catalog/export.ts`.

use crate::calibration::Calibration;
use crate::device::walk::WalkRecord;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::{OnceLock, RwLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    Verified,
    Roster,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EffectFamily {
    pub family: String,
    /// `None` only for the virtual `PRESET` family.
    pub first_id: Option<u16>,
    pub instances: u8,
    pub name: String,
    pub confidence: Confidence,
}

#[allow(dead_code)] // catalog fields not yet read by the UI
#[derive(Debug, Clone, Deserialize)]
pub struct ParamDef {
    pub family: String,
    pub param_id: u16,
    pub key: String,
    pub label: String,
    pub unit: String,
    pub display_min: Option<f64>,
    pub display_max: Option<f64>,
    pub enum_labels: Option<Vec<String>>,
}

/// Upstream `Gen3BlockParamTables` param row (the `Pick` of `Param`).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableParam {
    pub param_id: u16,
    pub name: String,
    pub display_label: Option<String>,
    pub unit: String,
}

/// Upstream `Gen3TaperRow & { kind?, enumCount? }`, plus the device range extras.
#[derive(Debug, Clone, Default, Deserialize)]
#[allow(dead_code)] // scale/step/taper_points not yet read by the UI
#[serde(rename_all = "camelCase")]
pub struct RangeRow {
    pub display_min: f64,
    pub display_max: f64,
    pub typecode: Option<u32>,
    pub taper: Option<String>,
    pub kind: Option<String>,
    pub enum_count: Option<u32>,
    pub default_raw: Option<u32>,
    pub scale: Option<f64>,
    pub step: Option<f64>,
    pub unit: Option<String>,
    pub taper_points: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RosterEntry {
    pub value: u32,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockParamTables {
    pub params_by_family: BTreeMap<String, Vec<TableParam>>,
    pub ranges: BTreeMap<String, BTreeMap<u16, RangeRow>>,
    pub enum_overrides: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    pub rosters: BTreeMap<String, Vec<RosterEntry>>,
    pub family_by_effect_id: BTreeMap<String, String>,
    pub family_to_slug: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BodyLayout {
    pub param_region_floor: u32,
    pub param_array_base: u32,
    pub amp_family: String,
    pub amp_channel_stride: u32,
    pub amp_channels: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BlockParamModel {
    pub tables: BlockParamTables,
    pub layout: BodyLayout,
}

#[derive(Debug, Deserialize)]
struct CatalogFile {
    firmware_baseline: String,
    families: Vec<EffectFamily>,
    params: Vec<ParamDef>,
}

#[derive(Debug, Clone)]
pub struct Catalog {
    pub firmware_baseline: String,
    pub families: Vec<EffectFamily>,
    pub params: Vec<ParamDef>,
    pub block_param_model: BlockParamModel,
}

/// Per-family changes a live definition walk found (tools/live-walk/overlay.py).
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FamilyOverlay {
    enums: BTreeMap<String, Vec<String>>,
    ranges: BTreeMap<u16, RangeRow>,
    params: BTreeMap<u16, NewParam>,
    retired: Vec<u16>,
}

#[derive(Debug, Deserialize)]
struct NewParam {
    name: String,
    unit: String,
}

#[derive(Debug, Deserialize)]
struct Overlay {
    firmware_baseline: String,
    families: BTreeMap<String, FamilyOverlay>,
}

/// The 32.6 tables updated by the live walk of firmware 33.02
/// (assets/axe3/live/overlay-33.02.json): new and relabelled enums, new params, changed ranges;
/// params the unit answers as typecode-0 placeholders are dropped (never shown, never written).
pub fn axe3() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut c = load_base();
        let o: Overlay =
            serde_json::from_slice(include_bytes!("../assets/axe3/live/overlay-33.02.json"))
                .expect("embedded overlay-33.02.json");
        apply_overlay(&mut c, o);
        c
    })
}

/// Catalog the app reads: starts as `axe3()`; swapped once a walk cache is loaded.
pub fn current() -> &'static Catalog {
    *current_lock().read().unwrap()
}

pub fn set_current(c: &'static Catalog) {
    *current_lock().write().unwrap() = c;
}

fn current_lock() -> &'static RwLock<&'static Catalog> {
    static CURRENT: OnceLock<RwLock<&'static Catalog>> = OnceLock::new();
    CURRENT.get_or_init(|| RwLock::new(axe3()))
}

/// Catalog to use before (or without) a walk: the embedded 33.02 overlay only for firmware 33.02.
pub fn fallback_for(firmware: (u8, u8)) -> &'static Catalog {
    if firmware == (33, 2) {
        axe3()
    } else {
        axe3_base()
    }
}

/// The untouched 32.6 tables upstream's decode goldens were made with.
pub fn axe3_base() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(load_base)
}

fn apply_overlay(c: &mut Catalog, o: Overlay) {
    c.firmware_baseline = o.firmware_baseline;
    let t = &mut c.block_param_model.tables;
    for (fam, f) in o.families {
        let ranges = t.ranges.entry(fam.clone()).or_default();
        ranges.extend(f.ranges);
        t.enum_overrides
            .entry(fam.clone())
            .or_default()
            .extend(f.enums);
        let params = t.params_by_family.entry(fam.clone()).or_default();
        for (pid, p) in f.params {
            params.push(TableParam {
                param_id: pid,
                name: p.name.clone(),
                display_label: None,
                unit: p.unit.clone(),
            });
            c.params.push(ParamDef {
                family: fam.clone(),
                param_id: pid,
                key: p.name,
                label: String::new(),
                unit: p.unit,
                display_min: None,
                display_max: None,
                enum_labels: None,
            });
        }
        params.sort_by_key(|p| p.param_id);
        for pid in f.retired {
            ranges.remove(&pid);
            params.retain(|p| p.param_id != pid);
            c.params.retain(|p| !(p.family == fam && p.param_id == pid));
        }
    }
}

/// Catalog for `firmware` from a live walk: `tools/live-walk/overlay.py` applied directly (see its
/// header for the rules). Differs: every walked id counts, blocks 3..=34 are MOD.
/// ponytail: the result is leaked by callers (`Box::leak`), once per firmware per run.
pub fn catalog_from_walk(base: &Catalog, firmware: (u8, u8), records: &[WalkRecord]) -> Catalog {
    const KNOB_TC: u32 = 82;
    let close = |a: f64, b: f64| (a - b).abs() <= 1e-6 + 1e-4 * a.abs().max(b.abs());
    let t = &base.block_param_model.tables;
    let mut by_block: BTreeMap<u16, Vec<&WalkRecord>> = BTreeMap::new();
    for r in records {
        by_block.entry(r.block).or_default().push(r);
    }
    let mut done = std::collections::BTreeSet::new();
    let mut o = Overlay {
        firmware_baseline: format!("{}.{}", firmware.0, firmware.1),
        families: BTreeMap::new(),
    };
    for (block, mut recs) in by_block {
        let fam = if (3..=34).contains(&block) {
            Some("MOD".to_string())
        } else {
            base.family_for_effect(block).map(|(f, _)| f.family.clone())
        };
        let Some(fam) = fam else { continue };
        if !done.insert(fam.clone()) || !t.ranges.contains_key(&fam) {
            continue;
        }
        recs.sort_by_key(|r| r.id);
        let ranges = &t.ranges[&fam];
        let enums = t.enum_overrides.get(&fam);
        let known = |pid: u16| {
            ranges.contains_key(&pid)
                || t.params_by_family
                    .get(&fam)
                    .is_some_and(|v| v.iter().any(|p| p.param_id == pid))
        };
        let mut f = FamilyOverlay::default();
        for r in recs {
            let row = ranges.get(&r.id);
            if r.tc == 0 && r.labels.is_none() {
                if row.is_some() {
                    f.retired.push(r.id);
                }
                continue;
            }
            // device min/max are raw; the catalog stores them times the range row's scale
            let scale = row
                .and_then(|w| w.scale)
                .filter(|s| *s != 0.0)
                .unwrap_or(1.0);
            let (min, max) = (f64::from(r.min) * scale, f64::from(r.max) * scale);
            let base_labels = enums.and_then(|e| e.get(&r.id.to_string()));
            // No labels and nothing known about the id: not an enum of 0 values, a float.
            let labels = r.labels.as_ref().filter(|l| !l.is_empty() || row.is_some());
            if r.labels.as_ref().is_some_and(Vec::is_empty)
                && base_labels.is_some_and(|l| !l.is_empty())
            {
                // The unit lists no labels (e.g. GLOBAL 80-91, CC pick lists): keep the base's.
            } else if let Some(labels) = labels {
                if base_labels != Some(labels) {
                    f.enums.insert(r.id.to_string(), labels.clone());
                }
                if row.is_none_or(|w| w.enum_count.is_some_and(|n| n as usize != labels.len())) {
                    f.ranges.insert(
                        r.id,
                        RangeRow {
                            display_min: 0.0,
                            display_max: labels.len().saturating_sub(1) as f64,
                            typecode: Some(r.tc),
                            kind: Some("enum".into()),
                            enum_count: Some(labels.len() as u32),
                            ..Default::default()
                        },
                    );
                }
            } else if let Some(row) = row {
                if r.tc != KNOB_TC && !(close(min, row.display_min) && close(max, row.display_max))
                {
                    f.ranges.insert(
                        r.id,
                        RangeRow {
                            display_min: min,
                            display_max: max,
                            ..row.clone()
                        },
                    );
                }
            } else {
                // The record's `def` slot carries the unit's display scale (it equals the base
                // row's scale on 1868 of 1869 walked 33.02 floats); the typecode rule otherwise.
                let scale = if r.def.is_finite() && r.def > 0.0 {
                    f64::from(r.def)
                } else {
                    new_scale(t, &fam, r.tc)
                };
                f.ranges.insert(
                    r.id,
                    RangeRow {
                        display_min: f64::from(r.min) * scale,
                        display_max: f64::from(r.max) * scale,
                        typecode: Some(r.tc),
                        kind: Some("float".into()),
                        scale: Some(scale),
                        ..Default::default()
                    },
                );
            }
            if !known(r.id) {
                f.params.insert(
                    r.id,
                    NewParam {
                        name: format!("{fam}_P{}", r.id),
                        unit: r.unit.clone().unwrap_or_default(),
                    },
                );
            }
        }
        if !(f.enums.is_empty()
            && f.ranges.is_empty()
            && f.params.is_empty()
            && f.retired.is_empty())
        {
            o.families.insert(fam, f);
        }
    }
    let mut c = base.clone();
    apply_overlay(&mut c, o);
    c
}

/// Scale for a float id with no base row (same rule as overlay.py `new_scale`): the most common
/// scale of the family's base rows with typecode `tc` (ties: the smaller), else the one scale
/// every family's rows with `tc` share, else 1.
fn new_scale(t: &BlockParamTables, fam: &str, tc: u32) -> f64 {
    let scales = |rows: &BTreeMap<u16, RangeRow>| {
        rows.values()
            .filter(|r| r.typecode == Some(tc))
            .filter_map(|r| r.scale)
            .filter(|s| *s != 0.0)
            .collect::<Vec<_>>()
    };
    let own = t.ranges.get(fam).map(scales).unwrap_or_default();
    let count = |s: f64| own.iter().filter(|x| **x == s).count();
    if let Some(s) = own
        .iter()
        .copied()
        .max_by(|a, b| count(*a).cmp(&count(*b)).then(b.total_cmp(a)))
    {
        return s;
    }
    let every: Vec<f64> = t.ranges.values().flat_map(scales).collect();
    match every.first() {
        Some(&s) if every.iter().all(|x| *x == s) => s,
        _ => 1.0,
    }
}

fn load_base() -> Catalog {
    {
        let f: CatalogFile = serde_json::from_slice(include_bytes!("../assets/axe3/catalog.json"))
            .expect("embedded catalog.json");
        let block_param_model =
            serde_json::from_slice(include_bytes!("../assets/axe3/block_param_model.json"))
                .expect("embedded block_param_model.json");
        Catalog {
            firmware_baseline: f.firmware_baseline,
            families: f.families,
            params: f.params,
            block_param_model,
        }
    }
}

impl Catalog {
    /// Family owning `eid`, and its 1-based instance number.
    pub fn family_for_effect(&self, eid: u16) -> Option<(&EffectFamily, u8)> {
        self.families.iter().find_map(|f| {
            let first = f.first_id?;
            let off = eid.checked_sub(first)?;
            (off < u16::from(f.instances)).then(|| (f, off as u8 + 1))
        })
    }

    pub fn params_for<'a>(&'a self, family: &'a str) -> impl Iterator<Item = &'a ParamDef> {
        self.params.iter().filter(move |p| p.family == family)
    }

    /// Verified families are writable; roster families only where calibration marks the param.
    pub fn is_writable(&self, eid: u16, pid: u16, overrides: &Calibration) -> bool {
        self.family_for_effect(eid).is_some_and(|(f, _)| {
            f.confidence == Confidence::Verified
                || overrides.verified.contains(&(f.family.clone(), pid))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_loads() {
        let c = axe3_base();
        assert_eq!(c.firmware_baseline, "32.6");
        assert!(c.families.len() > 40);
        assert_eq!(c.params.len(), 2216);
        assert_eq!(c.block_param_model.layout.amp_family, "DISTORT");
    }

    #[test]
    fn overlay_brings_the_catalog_to_33_02() {
        let c = axe3();
        assert_eq!(c.firmware_baseline, "33.2");
        let t = &c.block_param_model.tables;
        let label = |fam: &str, pid: &str, i: usize| t.enum_overrides[fam][pid][i].clone();
        assert_eq!(label("REVERB", "0", 0), "Room: Small Room");
        assert!(t.enum_overrides["PHASER"]["0"].contains(&"FAS Vibe II".to_string()));
        assert_eq!(t.enum_overrides["CABINET"]["85"].len(), 58); // DynaCab
        // new Filter params decode and are known to the catalog
        assert!(t.ranges["FILTER"].contains_key(&41));
        assert!(
            t.params_by_family["FILTER"]
                .iter()
                .any(|p| p.param_id == 41)
        );
        // Amp high cut is a placeholder on 33.02: gone from ranges and params
        assert!(!t.ranges["DISTORT"].contains_key(&7));
        assert!(!c.params_for("DISTORT").any(|p| p.param_id == 7));
        // the base keeps it for the 32.6 goldens
        assert!(axe3_base().block_param_model.tables.ranges["DISTORT"].contains_key(&7));
    }

    #[test]
    fn family_for_effect_resolves_instances() {
        let c = axe3();
        let (f, i) = c.family_for_effect(37).unwrap();
        assert_eq!((f.family.as_str(), i), ("INPUT", 1));
        let (f, i) = c.family_for_effect(58).unwrap();
        assert_eq!((f.name.as_str(), i), ("Amp", 1));
        assert_eq!(c.family_for_effect(59).unwrap().1, 2);
    }

    #[test]
    fn unknown_effect_not_writable() {
        assert!(!axe3().is_writable(0xffff, 0, &Default::default()));
    }

    #[test]
    fn writability_follows_confidence_and_overrides() {
        let c = axe3();
        let none = Calibration::default();
        assert!(c.is_writable(37, 0, &none)); // INPUT, verified
        assert!(!c.is_writable(134, 3, &none)); // VOCODER, roster
        let mut cal = Calibration::default();
        cal.verified.insert(("VOCODER".into(), 3));
        assert!(c.is_writable(134, 3, &cal));
        assert!(!c.is_writable(134, 4, &cal));
    }

    fn records_from_defs() -> Vec<WalkRecord> {
        let v: serde_json::Value =
            serde_json::from_slice(include_bytes!("../assets/axe3/live/defs-33.02.json")).unwrap();
        let base = axe3_base();
        let mut out = vec![];
        for (block, b) in v["blocks"].as_object().unwrap() {
            let block: u16 = block.parse().unwrap();
            let fam = if (3..=34).contains(&block) {
                Some("MOD".to_string())
            } else {
                base.family_for_effect(block).map(|(f, _)| f.family.clone())
            };
            for p in b["params"].as_array().unwrap() {
                let id = p["pid"].as_u64().unwrap() as u16;
                // defs min/max are already times the base row's scale: undo it
                let scale = fam
                    .as_ref()
                    .and_then(|f| base.block_param_model.tables.ranges.get(f))
                    .and_then(|r| r.get(&id))
                    .and_then(|r| r.scale)
                    .filter(|s| *s != 0.0)
                    .unwrap_or(1.0);
                let f = |k: &str| p[k].as_f64().map_or(0.0, |x| (x / scale) as f32);
                out.push(WalkRecord {
                    block,
                    id,
                    tc: p["typecode"].as_u64().unwrap() as u32,
                    min: f("min"),
                    max: f("max"),
                    def: 0.0,
                    step: 0.0,
                    labels: p.get("labels").map(|l| {
                        l.as_array()
                            .unwrap()
                            .iter()
                            .map(|x| x.as_str().unwrap().into())
                            .collect()
                    }),
                    unit: p["unit"].as_str().map(Into::into),
                });
            }
        }
        // defs-33.02.json has no `def`; the overlay took it from the real walk cache, so give the
        // records the same values where the walk recorded them (PITCH 115: scale 1, not 100).
        let real: Vec<WalkRecord> = serde_json::from_str(include_str!(
            "../tests/fixtures/axe3/cache-33.02-pitch-110-115.json"
        ))
        .unwrap();
        for r in &mut out {
            if let Some(w) = real.iter().find(|w| (w.block, w.id) == (r.block, r.id)) {
                r.def = w.def;
            }
        }
        out
    }

    #[test]
    fn catalog_from_walk_matches_overlay_for_33_02() {
        let c = catalog_from_walk(axe3_base(), (33, 2), &records_from_defs());
        assert_eq!(c.firmware_baseline, "33.2");
        let t = &c.block_param_model.tables;
        assert_eq!(t.enum_overrides["REVERB"]["0"][0], "Room: Small Room");
        assert!(t.enum_overrides["PHASER"]["0"].contains(&"FAS Vibe II".to_string()));
        assert_eq!(t.enum_overrides["CABINET"]["85"].len(), 58);
        assert!(t.ranges["FILTER"].contains_key(&41));
        assert!(!t.ranges["DISTORT"].contains_key(&7));
        let o = fallback_for((33, 2));
        let ot = &o.block_param_model.tables;
        for (fam, e) in &t.enum_overrides {
            for (k, v) in e {
                assert_eq!(
                    Some(v),
                    ot.enum_overrides.get(fam).and_then(|x| x.get(k)),
                    "{fam}/{k}"
                );
            }
        }
        assert_eq!(
            t.enum_overrides.keys().collect::<Vec<_>>(),
            ot.enum_overrides.keys().collect::<Vec<_>>()
        );
        assert_eq!(
            t.ranges.keys().collect::<Vec<_>>(),
            ot.ranges.keys().collect::<Vec<_>>()
        );
        for (fam, r) in &t.ranges {
            assert_eq!(
                r.keys().collect::<Vec<_>>(),
                ot.ranges[fam].keys().collect::<Vec<_>>(),
                "{fam}"
            );
            for (pid, row) in r {
                let orow = &ot.ranges[fam][pid];
                assert!(
                    (row.display_min - orow.display_min).abs()
                        < 1e-3 * (1.0 + orow.display_min.abs()),
                    "{fam}/{pid}"
                );
                assert!(
                    (row.display_max - orow.display_max).abs()
                        < 1e-3 * (1.0 + orow.display_max.abs()),
                    "{fam}/{pid}"
                );
            }
        }
        assert_eq!(c.params.len(), o.params.len());
        assert_eq!(
            t.params_by_family.keys().collect::<Vec<_>>(),
            ot.params_by_family.keys().collect::<Vec<_>>()
        );
        let names = |v: &Vec<TableParam>| {
            v.iter()
                .map(|p| (p.param_id, p.name.clone(), p.unit.clone()))
                .collect::<Vec<_>>()
        };
        for (fam, v) in &t.params_by_family {
            assert_eq!(names(v), names(&ot.params_by_family[fam]), "{fam}");
        }
        for (fam, r) in &t.ranges {
            for (pid, row) in r {
                let orow = &ot.ranges[fam][pid];
                assert_eq!(
                    (row.typecode, &row.kind, row.enum_count),
                    (orow.typecode, &orow.kind, orow.enum_count),
                    "{fam}/{pid}"
                );
            }
        }
    }

    #[test]
    fn empty_walked_labels_keep_base_labels() {
        let (fam, _) = axe3_base().family_for_effect(1).unwrap();
        assert_eq!(fam.family, "GLOBAL");
        let r = WalkRecord {
            block: 1,
            id: 80,
            tc: 32,
            min: 1.0,
            max: 162.0,
            def: 0.0,
            step: 0.0,
            labels: Some(vec![]),
            unit: None,
        };
        let c = catalog_from_walk(axe3_base(), (40, 1), &[r]);
        let t = &c.block_param_model.tables;
        assert_eq!(t.enum_overrides["GLOBAL"]["80"].len(), 162);
        assert_eq!(t.ranges["GLOBAL"][&80].enum_count, Some(162));
    }

    #[test]
    fn extended_ids_become_params() {
        let r = WalkRecord {
            block: 2,
            id: 250,
            tc: 1329,
            min: 0.0,
            max: 10.0,
            def: 0.0,
            step: 0.0,
            labels: None,
            unit: Some("%".into()),
        };
        assert!(
            !axe3_base()
                .params_for("CONTROLLERS")
                .any(|p| p.param_id == 250)
        );
        let c = catalog_from_walk(axe3_base(), (40, 1), &[r]);
        assert_eq!(c.firmware_baseline, "40.1");
        let p = c
            .params_for("CONTROLLERS")
            .find(|p| p.param_id == 250)
            .unwrap();
        assert_eq!((p.key.as_str(), p.unit.as_str()), ("CONTROLLERS_P250", "%"));
        assert!(c.block_param_model.tables.ranges["CONTROLLERS"].contains_key(&250));
    }

    /// Real 33.02 Amp ids 129-139 (copied from the owner's walk cache): no base rows, so the
    /// scale comes from the family's rows with the same typecode.
    #[test]
    fn new_ids_take_the_typecode_scale() {
        let recs: Vec<WalkRecord> = serde_json::from_slice(include_bytes!(
            "../tests/fixtures/axe3/cache-33.02-distort-58-ext.json"
        ))
        .unwrap();
        let c = catalog_from_walk(axe3_base(), (33, 2), &recs);
        let r = &c.block_param_model.tables.ranges["DISTORT"];
        let got = |pid: u16| (r[&pid].scale, r[&pid].display_min, r[&pid].display_max);
        assert_eq!(got(129), (Some(100.0), 0.0, 200.0)); // tc 1329, raw 0..2 "%"
        assert_eq!(got(132), (Some(100.0), 0.0, 100.0));
        for pid in [131, 133, 137, 139] {
            assert_eq!(got(pid), (Some(10.0), 0.0, 10.0), "{pid}"); // tc 50, raw 0..1
        }
        assert!(!r.contains_key(&130)); // typecode-0 placeholder
        // no same-family row: the one scale every family's rows share, else 1
        let t = &axe3_base().block_param_model.tables;
        assert_eq!(new_scale(t, "DISTORT", 1075), 1000.0); // CABINET, COMP, FLANGER, ...
        assert_eq!(new_scale(t, "DISTORT", 0xdead), 1.0);
    }

    /// Real 33.02 Pitch 115 (raw -12..12, `def` 1): the typecode rule alone would say 100.
    #[test]
    fn new_id_scale_comes_from_the_record_def() {
        let recs: Vec<WalkRecord> = serde_json::from_slice(include_bytes!(
            "../tests/fixtures/axe3/cache-33.02-pitch-110-115.json"
        ))
        .unwrap();
        let t = &axe3_base().block_param_model.tables;
        assert_eq!(new_scale(t, "PITCH", 49), 100.0);
        let c = catalog_from_walk(axe3_base(), (33, 2), &recs);
        let row = &c.block_param_model.tables.ranges["PITCH"][&115];
        assert_eq!(
            (row.scale, row.display_min, row.display_max),
            (Some(1.0), -12.0, 12.0)
        );
        // no usable def: the typecode rule
        let mut r = recs[0].clone();
        r.def = 0.0;
        let c = catalog_from_walk(axe3_base(), (33, 2), &[r]);
        assert_eq!(
            c.block_param_model.tables.ranges["PITCH"][&115].scale,
            Some(100.0)
        );
    }

    #[test]
    fn new_id_with_empty_labels_is_not_an_empty_enum() {
        let r = WalkRecord {
            block: 58,
            id: 250,
            tc: 16,
            min: 0.0,
            max: 3.0,
            def: 1.0,
            step: 0.0,
            labels: Some(vec![]),
            unit: None,
        };
        let c = catalog_from_walk(axe3_base(), (40, 1), &[r]);
        let t = &c.block_param_model.tables;
        let row = &t.ranges["DISTORT"][&250];
        assert_eq!((row.kind.as_deref(), row.enum_count), (Some("float"), None));
        assert_eq!((row.display_min, row.display_max), (0.0, 3.0));
        assert!(!t.enum_overrides["DISTORT"].contains_key("250"));
    }

    #[test]
    fn fallback_only_overlays_33_02() {
        assert_eq!(fallback_for((33, 2)).firmware_baseline, "33.2");
        assert_eq!(fallback_for((34, 0)).firmware_baseline, "32.6");
    }
}
