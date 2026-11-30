//! Block-editor pages: which parameters go on which tab, in what order and under what title.
//! The data comes from Axe-Edit III's own layout config, converted by
//! `tools/editor-layout/convert.py` into `assets/axe3/layouts.json`; the selection rules follow
//! forgefx-midi v0.7.0 (Apache-2.0) scripts/gen-editor-layouts.ts.

use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// `(param id, values)`: holds while that parameter's raw value is one of `values`.
type Cond = (u16, Vec<u16>);

#[derive(Debug, Deserialize)]
pub struct Control {
    #[serde(rename = "p")]
    pub pid: u16,
    /// The editor's label; empty means the catalog's.
    #[serde(rename = "l")]
    pub label: String,
    /// The control is shown only while this holds.
    #[serde(rename = "w")]
    when: Option<Cond>,
}

/// Controls the editor draws under one section title.
#[derive(Debug, Deserialize)]
pub struct Group {
    pub title: Option<String>,
    pub controls: Vec<Control>,
}

#[derive(Debug, Deserialize)]
pub struct Page {
    pub name: String,
    /// Tab position. Pages sharing `(num, name)` are alternatives.
    num: Option<u16>,
    when: Vec<Cond>,
    unless: Vec<Cond>,
    pub rows: Vec<Vec<Group>>,
    pub mixer: Vec<Control>,
}

/// The file also names the editor version and the firmware it was converted for.
#[derive(Debug, Deserialize)]
pub struct Layouts {
    families: BTreeMap<String, Vec<Page>>,
}

/// The embedded Axe-Fx III layouts.
// shortcut: gates are resolved for one firmware at conversion; carry them in the JSON and
// filter here if a unit on older firmware shows controls it lacks.
pub fn axe3() -> &'static Layouts {
    static LAYOUTS: OnceLock<Layouts> = OnceLock::new();
    LAYOUTS.get_or_init(|| {
        serde_json::from_slice(include_bytes!("../assets/axe3/layouts.json"))
            .expect("embedded layouts.json")
    })
}

fn holds(c: &Cond, raw: &impl Fn(u16) -> Option<u16>) -> bool {
    raw(c.0).is_some_and(|v| c.1.contains(&v))
}

impl Control {
    /// Whether the control shows for a block whose parameters read `raw(pid)`.
    pub fn shown(&self, raw: &impl Fn(u16) -> Option<u16>) -> bool {
        self.when.as_ref().is_none_or(|c| holds(c, raw))
    }
}

impl Page {
    /// Every control of the page: its rows, then its mixer strip.
    pub fn controls(&self) -> impl Iterator<Item = &Control> {
        let rows = self.rows.iter().flatten().flat_map(|g| &g.controls);
        rows.chain(&self.mixer)
    }
}

impl Layouts {
    /// The pages of `family` in tab order, for a block whose parameters read `raw(pid)`:
    /// those whose conditions hold, the first of each `(num, name)`. Empty for a family
    /// the editor has no layout for.
    pub fn pages(&self, family: &str, raw: impl Fn(u16) -> Option<u16>) -> Vec<&Page> {
        let mut out: Vec<&Page> = Vec::new();
        for p in self.families.get(family).into_iter().flatten() {
            let applies =
                p.when.iter().all(|c| holds(c, &raw)) && !p.unless.iter().any(|c| holds(c, &raw));
            if applies && !out.iter().any(|q| q.num == p.num && q.name == p.name) {
                out.push(p);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::axe3;
    use crate::catalog;
    use std::collections::BTreeSet;

    fn names(family: &str, raw: &[(u16, u16)]) -> Vec<&'static str> {
        let get = |pid| raw.iter().find(|r| r.0 == pid).map(|r| r.1);
        let pages = axe3().pages(family, get);
        pages.iter().map(|p| p.name.as_str()).collect()
    }

    fn pid(name: &str) -> u16 {
        let t = &catalog::axe3_base().block_param_model.tables;
        let all = t.params_by_family.values().flatten();
        all.clone().find(|p| p.name == name).expect(name).param_id
    }

    #[test]
    fn every_layout_id_is_a_param_of_its_family() {
        let l = axe3();
        let t = &catalog::axe3_base().block_param_model.tables;
        for (family, pages) in &l.families {
            let ids: BTreeSet<u16> = t.params_by_family[family]
                .iter()
                .map(|p| p.param_id)
                .collect();
            for page in pages {
                let conds = page.when.iter().chain(&page.unless).map(|c| c.0);
                let whens = page.controls().filter_map(|c| c.when.as_ref().map(|w| w.0));
                for id in page.controls().map(|c| c.pid).chain(conds).chain(whens) {
                    assert!(ids.contains(&id), "{family} {}: id {id}", page.name);
                }
            }
        }
    }

    #[test]
    fn reverb_pages_follow_its_base_type() {
        let base = pid("REVERB_BASETYPE");
        assert_eq!(
            names("REVERB", &[(base, 0)]),
            ["Basic", "Advanced", "Ducker", "EQ"]
        );
        // every other type gets the catch-all tab the spring types replace
        assert_eq!(
            names("REVERB", &[(base, 1)]),
            ["Basic", "Advanced", "Duck + Mod", "EQ", "Pitch Shift"]
        );
    }

    #[test]
    fn amp_pages_are_one_per_tab_whatever_the_model() {
        let (ty, eq) = (pid("DISTORT_TYPE"), pid("DISTORT_EQTYPE"));
        let want = [
            "Authentic",
            "Ideal",
            "Preamp",
            "Power Amp",
            "Pwr Tubes + CF",
            "Power Supply",
            "Speaker",
            "Input EQ",
            "Output EQ",
            "Dynamics",
        ];
        for model in [0, 29, 44, 300] {
            assert_eq!(names("DISTORT", &[(ty, model), (eq, 0)]), want, "{model}");
        }
    }

    #[test]
    fn typed_variant_pages_need_their_type() {
        let ty = pid("COMP_TYPE");
        assert_eq!(names("COMP", &[(ty, 0)]), ["Basic", "Sidechain"]);
        assert!(names("COMP", &[]).is_empty()); // type unknown: no page claims the block
        assert!(names("NO_SUCH_FAMILY", &[]).is_empty());
    }

    #[test]
    fn a_conditional_control_shows_only_while_its_condition_holds() {
        let (base, tank) = (pid("REVERB_BASETYPE"), pid("REVERB_SPRINGTYPE"));
        let pages = axe3().pages("REVERB", |p| (p == base).then_some(0));
        let scattering = pages[0]
            .controls()
            .find(|c| c.label == "Scattering")
            .expect("spring page has Scattering");
        assert!(scattering.shown(&|p| (p == tank).then_some(1)));
        assert!(!scattering.shown(&|p| (p == tank).then_some(0)));
        assert!(!scattering.shown(&|_| None));
    }
}
