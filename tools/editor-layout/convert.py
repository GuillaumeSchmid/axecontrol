#!/usr/bin/env python3
"""Turn Axe-Edit III's block-editor layout config into the page tables the app embeds.

usage: convert.py [<firmware, default 33.02>]
  reads   assets/extracts/axe-edit/__block_layout.xml and __amp_layout*.xml
          assets/axe3/block_param_model.json (parameter name -> family and id)
  writes  assets/axe3/layouts.json

The editor lays a block out as pages (its tabs); a page holds rows of controls and a mixer
strip. Rules, after upstream forgefx-midi v0.7.0 scripts/gen-editor-layouts.ts:
  - A variant, page or control with `version_gtet` / `version_lt` applies to some firmwares
    only. The gates are resolved here for one firmware, so the output carries none.
  - A page may name a selector parameter and the values that show it (`parameterName`,
    `value`). An empty `value` is the catch-all of its tab position: it shows for every value
    that no other page at that position names. A typed variant (`EffectVariant value=`) gates
    all its pages on the block's type; the config does not name that parameter, see
    VARIANT_SELECTOR.
  - A control is kept when its parameter belongs to the page's own family and is a real
    parameter (id below 0xFF00). Labels, spacers, graphs and meters are dropped; a section
    label starts a titled group of the controls that follow it in its row.

Output, per family, the pages in editor order:
  {"name", "num"?, "when": [[pid, [values]]], "unless": [[pid, [values]]],
   "rows": [[{"title"?, "controls": [{"p": pid, "l": label, "w"?: [pid, [values]]}]}]],
   "mixer": [control]}
The app shows a page when every `when` holds and no `unless` does, keeps the first page of
each (num, name), and shows a control only while its `w` holds (src/layout.rs).
"""
import json
import re
import sys
import xml.etree.ElementTree as ET
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "assets/extracts/axe-edit"
fw_arg = sys.argv[1] if len(sys.argv) > 1 else "33.02"
FW = tuple(int(x) for x in fw_arg.split("."))

# The parameter a typed variant's value list refers to. Found by matching the variant names
# to each family's enum labels (e.g. PLEX "Plex Verb" = 3 is PLEX_BASETYPE label 3).
VARIANT_SELECTOR = {
    "COMP": "COMP_TYPE", "GEQ": "GEQ_TYPE", "MULTITAP": "MULTITAP_BASETYPE",
    "PLEX": "PLEX_BASETYPE", "CHORUS": "CHORUS_TYPE", "PITCH": "PITCH_TYPE",
    "ENHANCER": "ENHANCER_TYPE", "TENTAP": "TENTAP_TYPE", "RESONATOR": "RESONATOR_MODE",
    "VOLUME": "VOLUME_TYPE",
}
TITLE_TYPES = ("sectionLabel", "labelBold")
# btnBypass: the block panel's own Bypass toggle already does it, per scene.
NOT_A_CONTROL = ("label", "sectionLabel", "spacer", "graph", "meter", "dynaCab", "btnBypass")

tables = json.loads((ROOT / "assets/axe3/block_param_model.json").read_text())["tables"]
PARAM = {p["name"]: (fam, p["paramId"]) for fam, ps in tables["paramsByFamily"].items() for p in ps}


def gate(text):
    """'28,09' -> (28, 9); '17' -> (17, 0)."""
    parts = [int(x) for x in re.split(r"[,.]", text) if x.strip()]
    return (parts[0], parts[1] if len(parts) > 1 else 0)


def holds(e):
    lo, hi = e.get("version_gtet"), e.get("version_lt")
    return (lo is None or FW >= gate(lo)) and (hi is None or FW < gate(hi))


def values(text):
    return sorted({int(t) for t in text.split(",") if t.strip().isdigit()})


def own(name, family):
    """Id of a real parameter of `family`, else None."""
    fam, pid = PARAM.get(name, (None, None))
    return pid if fam == family and pid < 0xFF00 else None


def label(e):
    return " ".join((e.get("name") or "").split())


def control(e, family):
    kind = e.get("type") or ""
    if kind.startswith(NOT_A_CONTROL) or e.get("effectName") or not holds(e):
        return None
    pid = own(e.get("parameterName"), family)
    if pid is None:
        return None
    c = {"p": pid, "l": label(e)}
    by = own(e.get("controllingParamName"), family)
    if by is not None and values(e.get("controllingParamValue") or ""):
        c["w"] = [by, values(e.get("controllingParamValue"))]
    return c


def groups(row, family):
    """A row's controls, split at each section title."""
    out = [{"controls": []}]
    for e in row:
        if e.tag != "EditorControl":
            continue
        if (e.get("type") or "").startswith(TITLE_TYPES) and label(e) and holds(e):
            out.append({"title": label(e), "controls": []})
        elif c := control(e, family):
            out[-1]["controls"].append(c)
    return [g for g in out if g["controls"]]


def tab(p):
    """The tab position pages compete for."""
    return p.get("pageNum") or "@" + (p.get("name") or "")


def family_of(node):
    seen = Counter(
        PARAM[c.get("parameterName")][0]
        for c in node.iter("EditorControl")
        if c.get("parameterName") in PARAM and not c.get("effectName")
    )
    return seen.most_common(1)[0][0] if seen else None


def pages_of(variant, family, base):
    pages = [p for p in variant.findall("Page") if holds(p)]
    out = []
    for p in pages:
        when, unless = list(base), []
        sel = own(p.get("parameterName"), family)
        if sel is not None and p.get("value") is not None:
            vals = values(p.get("value"))
            if vals:
                when.append([sel, vals])
            else:  # catch-all: yields to the pages that name a value at its tab position
                taken = set()
                for q in pages:
                    if q is not p and tab(q) == tab(p) and q.get("parameterName") == p.get("parameterName"):
                        taken.update(values(q.get("value") or ""))
                if taken:
                    unless.append([sel, sorted(taken)])
        rows = [g for row in [p, *p.findall("Parameters/Row")] if (g := groups(row, family))]  # p: page-wide controls
        mixer = [c for row in p.findall("Mixer/Row") for g in groups(row, family) for c in g["controls"]]
        if not rows and not mixer:
            continue
        page = {"name": label(p) or "Page", "when": when, "unless": unless, "rows": rows, "mixer": mixer}
        if p.get("pageNum"):
            page["num"] = int(p.get("pageNum"))
        out.append(page)
    return out


def convert(path, layouts):
    for ec in ET.parse(path).getroot().iterfind("EffectLayouts/EditorControls"):
        family = family_of(ec)
        if family is None or family in layouts:
            continue  # no catalog family (NAM Player), or a second layout of one (Input 2-5)
        pages = []
        for v in ec.iterfind("EffectVariants/EffectVariant"):
            if not holds(v):
                continue
            typed, base = values(v.get("value") or ""), []
            if typed:
                sel = own(VARIANT_SELECTOR.get(family), family)
                if sel is not None:
                    base = [[sel, typed]]
                elif 0 not in typed:
                    continue  # no selector known: keep the first variant only
            pages += pages_of(v, family, base)
        if pages:
            layouts[family] = pages


layouts = {}
convert(SRC / "__block_layout.xml", layouts)
for amp in sorted(SRC.glob("__amp_layout*.xml")):
    convert(amp, layouts)  # each file holds one firmware-gated variant; one holds for FW

# self-check: every id is a parameter of its family, and the known shapes are there
for fam, pages in layouts.items():
    ids = {p["paramId"] for p in tables["paramsByFamily"][fam]}
    for page in pages:
        cs = [c for row in page["rows"] for g in row for c in g["controls"]] + page["mixer"]
        assert cs and all(c["p"] in ids and c.get("w", [c["p"]])[0] in ids for c in cs), (fam, page["name"])
        assert all(pid in ids for pid, _ in page["when"] + page["unless"]), (fam, page["name"])
assert [p["name"] for p in layouts["REVERB"][:4]] == ["Basic", "Advanced", "Ducker", "EQ"]
assert {p["name"] for p in layouts["DISTORT"]} >= {"Authentic", "Ideal", "Preamp", "Speaker"}

editor = ET.parse(ROOT / "assets/extracts/index.xml").getroot().find("source").get("fileVersion")
out = {"editor": editor, "firmware": fw_arg, "families": layouts}
(ROOT / "assets/axe3/layouts.json").write_text(json.dumps(out, separators=(",", ":"), sort_keys=True) + "\n")
n = sum(len(g["controls"]) for ps in layouts.values() for p in ps for row in p["rows"] for g in row)
print(f"{len(layouts)} families, {sum(map(len, layouts.values()))} pages, {n} controls -> assets/axe3/layouts.json")
