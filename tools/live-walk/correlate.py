#!/usr/bin/env python3
"""Correlate a live definition walk (tools/live-walk/walk.ts) with the embedded 32.6 catalog.

usage: correlate.py <firmware e.g. 33.02> <out-dir> <records.json>...

Writes:
  <out-dir>/defs-<fw>.json    every walked block's params: device range/typecode/unit/labels,
                              plus the catalog key/label where the catalog knows the param
  <out-dir>/report-<fw>.md    per family: params new on the device, gone from it, and changed
                              (typecode, display range, enum labels) versus the catalog
Only the first walked instance of each family is compared (instances share one table).
"""
import json
import math
import sys
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
fw, out_dir, record_files = sys.argv[1], Path(sys.argv[2]), sys.argv[3:]
# Facts that keep the diff honest:
WALK_MAX_PID = 127  # the read-only walk queries params 0..127 only
SPECIAL_PID = 0xFF00  # cab/IR banks, name tables: not param-addressable, never walked
KNOB_TC = 82  # 0x52 knobs display 0..10 whatever the raw range: no range comparison
out_dir.mkdir(parents=True, exist_ok=True)

catalog = json.loads((ROOT / "assets/axe3/catalog.json").read_text())
model = json.loads((ROOT / "assets/axe3/block_param_model.json").read_text())["tables"]
fam_by_eid = {}
for f in catalog["families"]:
    if f["first_id"] is not None:
        for i in range(f["instances"]):
            fam_by_eid[f["first_id"] + i] = f["family"]
for eid in range(3, 35):  # blocks 3..34 are the 32 modifier tables (MOD)
    fam_by_eid[eid] = "MOD"
ranges = model["ranges"]
enums = model["enumOverrides"]
names = defaultdict(dict)  # family -> pid -> (key, label)
for p in catalog["params"]:
    names[p["family"]][p["param_id"]] = (p["key"], p["label"])

by_block = defaultdict(list)
for path in record_files:
    for r in json.loads(Path(path).read_text()):
        by_block[r["block"]].append(r)


def close(a, b):
    return math.isclose(a, b, rel_tol=1e-4, abs_tol=1e-6)


def device_view(r, scale):
    v = {"pid": r["id"], "typecode": r["tc"]}
    if r["kind"] == "enum":
        v["labels"] = r["values"]
    else:
        v["min"], v["max"] = r["min"] * scale, r["max"] * scale
    if r.get("unit"):
        v["unit"] = r["unit"]
    return v


defs, report = {}, []
seen_family = set()
unknown_blocks = []
for block in sorted(by_block):
    fam = fam_by_eid.get(block)
    recs = sorted(by_block[block], key=lambda r: r["id"])
    rng = ranges.get(fam, {}) if fam else {}
    entry = {"family": fam, "params": []}
    for r in recs:
        row = rng.get(str(r["id"]), {})
        v = device_view(r, row.get("scale", 1) or 1)
        if fam and r["id"] in names[fam]:
            v["key"], v["label"] = names[fam][r["id"]]
        entry["params"].append(v)
    defs[str(block)] = entry
    if not fam:
        unknown_blocks.append((block, len(recs)))
        continue
    if fam in seen_family:
        continue
    seen_family.add(fam)

    dev_ids = {r["id"] for r in recs}
    cat_ids = {int(k) for k in rng} | set(names[fam])
    new = sorted(dev_ids - cat_ids)
    gone = sorted(i for i in cat_ids - dev_ids if i <= WALK_MAX_PID)
    unwalked = sum(1 for i in cat_ids if i > WALK_MAX_PID)
    changed = []
    for r in recs:
        row = rng.get(str(r["id"]))
        if row is None:
            continue
        key = names[fam].get(r["id"], (f"#{r['id']}", ""))[0]
        diffs = []
        if row.get("typecode") is not None and row["typecode"] != r["tc"]:
            diffs.append(f"typecode {row['typecode']} -> {r['tc']}")
        if r["kind"] == "enum":
            cat_labels = enums.get(fam, {}).get(str(r["id"]))
            if cat_labels is not None and cat_labels != r["values"]:
                added = [x for x in r["values"] if x not in cat_labels]
                removed = [x for x in cat_labels if x not in r["values"]]
                diffs.append(
                    f"labels {len(cat_labels)} -> {len(r['values'])}"
                    + (f"; added {added[:8]}{'...' if len(added) > 8 else ''}" if added else "")
                    + (f"; removed {removed[:8]}{'...' if len(removed) > 8 else ''}" if removed else "")
                    + ("; reordered" if not added and not removed else "")
                )
        elif r["tc"] != KNOB_TC:
            s = row.get("scale", 1) or 1
            lo, hi = r["min"] * s, r["max"] * s
            if "displayMin" in row and not (close(lo, row["displayMin"]) and close(hi, row["displayMax"])):
                diffs.append(f"range {row['displayMin']}..{row['displayMax']} -> {lo:g}..{hi:g}")
        if diffs:
            changed.append((r["id"], key, diffs))
    report.append((fam, block, len(recs), new, gone, changed, unwalked))

(out_dir / f"defs-{fw}.json").write_text(json.dumps({"firmware": fw, "blocks": defs}, separators=(",", ":")))

lines = [f"# Axe-Fx III live definitions ({fw}) vs catalog ({catalog['firmware_baseline']})", ""]
tot_new = sum(len(x[3]) for x in report)
tot_gone = sum(len(x[4]) for x in report)
tot_chg = sum(len(x[5]) for x in report)
lines += [
    f"Families compared: {len(report)}. Params new on device: {tot_new}. "
    f"Gone from device: {tot_gone}. Changed: {tot_chg}.",
    "",
]
missing = sorted({f for f in fam_by_eid.values()} - seen_family)
if missing:
    lines += [f"Catalog families not walked (no records in blocks walked): {', '.join(missing)}", ""]
if unknown_blocks:
    lines += ["Walked blocks with no catalog family: "
              + ", ".join(f"{b} ({n} params)" for b, n in unknown_blocks), ""]
lines += [
    "Not compared: catalog ids above 127 (the read-only walk stops there) and special table ids "
    f"(>= 0xFF00, not param-addressable): {sum(x[6] for x in report)} ids. "
    "Typecode-82 knobs (fixed 0..10 display) are not range-compared.",
    "",
    "| Family | block | device params | new | gone | changed |",
    "|---|---|---|---|---|---|",
]
lines += [f"| {f} | {b} | {n} | {len(nw)} | {len(g)} | {len(c)} |" for f, b, n, nw, g, c, _ in sorted(report)]
lines.append("")
for fam, block, n, new, gone, changed, _ in sorted(report):
    if not (new or gone or changed):
        continue
    lines.append(f"## {fam} (block {block}, {n} params on device)")
    for pid in new:
        r = next(r for r in by_block[block] if r["id"] == pid)
        what = f"enum {r['values'][:6]}" if r["kind"] == "enum" else f"{r['min']:g}..{r['max']:g} {r.get('unit') or ''}"
        lines.append(f"- new #{pid}: tc {r['tc']}, {what}")
    for pid in gone:
        lines.append(f"- gone #{pid} {names[fam].get(pid, ('?', ''))[0]}")
    for pid, key, diffs in changed:
        lines.append(f"- changed #{pid} {key}: " + "; ".join(diffs))
    lines.append("")
(out_dir / f"report-{fw}.md").write_text("\n".join(lines))
print(f"{len(report)} families, new {tot_new}, gone {tot_gone}, changed {tot_chg}; unknown blocks {len(unknown_blocks)}")
