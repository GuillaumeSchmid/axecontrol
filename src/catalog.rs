//! Axe-Fx III tables exported from upstream by `tools/export-catalog/export.ts`.

use crate::calibration::Calibration;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;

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

#[derive(Debug)]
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

/// The catalog the app uses: the 32.6 tables updated by the live walk of firmware 33.02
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

/// The untouched 32.6 tables upstream's decode goldens were made with.
#[allow(dead_code)] // used in Task 2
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
        t.enum_overrides.entry(fam.clone()).or_default().extend(f.enums);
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
        assert!(t.params_by_family["FILTER"].iter().any(|p| p.param_id == 41));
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
}
