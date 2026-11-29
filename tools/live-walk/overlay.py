#!/usr/bin/env python3
"""Turn a live definition walk into a catalog overlay for that firmware.

usage: overlay.py <defs-<fw>.json> <out overlay.json> <baseline label, e.g. 33.2> [<app walk cache .json>]

With the app's walk cache (~/.local/share/axecontrol/catalog/axe3-<fw>.json), a new id's scale
is the record's own `def` (the unit's display scale), as catalog.rs does; else the typecode rule.

Per family (first walked instance, params 0..127 only), relative to the embedded 32.6 tables:
  enums    pid -> device label list        (enum params whose labels changed, and new ones)
  ranges   pid -> range row                (new params, scaled by new_scale; changed float ranges except fixed
                                            0..10 knobs, typecode 82; changed enum counts)
  params   pid -> {name, unit}             (params the catalog does not know)
  retired  [pid]                           (the device answers a typecode-0 placeholder)
The app applies it at load (catalog::axe3); the untouched 32.6 tables stay the decode goldens' base.
"""
import json
import math
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
defs_path, out_path, baseline = sys.argv[1], Path(sys.argv[2]), sys.argv[3]
walk_def = {}
if len(sys.argv) > 4:
    for r in json.loads(Path(sys.argv[4]).read_text())["records"]:
        walk_def[(r["block"], r["id"])] = r["def"]
KNOB_TC = 82
WALK_MAX_PID = 127

base = json.loads((ROOT / "assets/axe3/block_param_model.json").read_text())["tables"]
defs = json.loads(Path(defs_path).read_text())["blocks"]


def close(a, b):
    return math.isclose(a, b, rel_tol=1e-4, abs_tol=1e-6)


def scales(rows, tc):
    return [r["scale"] for r in rows if r.get("typecode") == tc and r.get("scale")]


def new_scale(fam, tc):
    """Scale for a new float id (same rule as catalog.rs `new_scale`): the most common scale of
    the family's base rows with this typecode (ties: the smaller), else the one scale every
    family's rows with it share, else 1. The app takes a walk record's `def` (the unit's display
    scale) first; defs-<fw>.json has no `def`, so this script always uses the typecode rule."""
    own = scales(base["ranges"][fam].values(), tc)
    if own:
        return min(set(own), key=lambda s: (-own.count(s), s))
    every = set(scales((r for rows in base["ranges"].values() for r in rows.values()), tc))
    return every.pop() if len(every) == 1 else 1


overlay = {"firmware_baseline": baseline, "source": Path(defs_path).name, "families": {}}
done = set()
for block in sorted(defs, key=int):
    fam = defs[block]["family"]
    if not fam or fam in done or fam not in base["ranges"]:
        continue
    done.add(fam)
    ranges = base["ranges"][fam]
    enums = base["enumOverrides"].get(fam, {})
    known = {p["paramId"] for p in base["paramsByFamily"].get(fam, [])} | {int(k) for k in ranges}
    o = {"enums": {}, "ranges": {}, "params": {}, "retired": []}
    for p in defs[block]["params"]:
        pid = p["pid"]
        if pid > WALK_MAX_PID:
            continue
        row = ranges.get(str(pid))
        if p["typecode"] == 0 and "labels" not in p:
            if row is not None:
                o["retired"].append(pid)
            continue
        labels = p.get("labels")
        # no labels and nothing known about the id: a float, not an enum of 0 values
        if labels is not None and (labels or row is not None):
            if enums.get(str(pid)) != labels:
                o["enums"][str(pid)] = labels
            if row is None or row.get("enumCount") not in (None, len(labels)):
                o["ranges"][str(pid)] = {
                    "displayMin": 0, "displayMax": len(labels) - 1, "typecode": p["typecode"],
                    "kind": "enum", "enumCount": len(labels),
                }
        elif row is None:
            # defs min/max are raw for an id without a base row
            d = walk_def.get((int(block), pid))
            scale = d if isinstance(d, (int, float)) and math.isfinite(d) and d > 0 else new_scale(fam, p["typecode"])
            o["ranges"][str(pid)] = {
                "displayMin": p.get("min", 0) * scale, "displayMax": p.get("max", 0) * scale,
                "typecode": p["typecode"], "kind": "float", "scale": scale,
            }
        elif p["typecode"] != KNOB_TC and "displayMin" in row:
            if not (close(p["min"], row["displayMin"]) and close(p["max"], row["displayMax"])):
                o["ranges"][str(pid)] = {**row, "displayMin": p["min"], "displayMax": p["max"]}
        if pid not in known:
            o["params"][str(pid)] = {"name": f"{fam}_P{pid}", "unit": p.get("unit") or ""}
    o = {k: v for k, v in o.items() if v}
    if o:
        overlay["families"][fam] = o

out_path.write_text(json.dumps(overlay, indent=1, sort_keys=True) + "\n")
print({f: {k: len(v) for k, v in o.items()} for f, o in overlay["families"].items()})
