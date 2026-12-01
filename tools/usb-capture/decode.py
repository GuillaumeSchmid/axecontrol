#!/usr/bin/env python3
"""Decode a usbmon capture of an editor talking to an Axe-Fx III into a readable YAML log.

usage: decode.py <capture.pcap> <out.yaml> [usb device number] [notes.yaml]

USB-MIDI class bulk endpoints carry 4-byte event packets; SysEx frames are reassembled per
direction, paired request -> reply, decoded with what the codec and upstream know, and grouped
into phases (runs of the same kind of request).
"""
import math
import struct
import sys
from collections import Counter
from pathlib import Path

import yaml

sys.path.insert(0, str(Path(__file__).parent))
import usbmidi  # noqa: E402

pcap, out_path = sys.argv[1], Path(sys.argv[2])
dev = int(sys.argv[3]) if len(sys.argv) > 3 else 6
notes = yaml.safe_load(Path(sys.argv[4]).read_text()) if len(sys.argv) > 4 else {}

FN = {
    0x00: "identify (broadcast model 0x7f)",
    0x01: "parameter / self-describe",
    0x03: "request preset dump",
    0x08: "firmware version",
    0x0A: "bypass", 0x0B: "channel", 0x0C: "scene", 0x0D: "patch name", 0x0E: "scene name",
    0x10: "tempo tap", 0x11: "tuner", 0x12: "display page", 0x13: "status dump", 0x14: "tempo",
    0x1F: "block bulk read",
    0x47: "editor handshake / capabilities (unnamed upstream)",
    0x64: "multipurpose response (ack/result code)",
    0x74: "state broadcast head", 0x75: "state broadcast body", 0x76: "state broadcast end",
    0x77: "preset dump head", 0x78: "preset dump chunk", 0x79: "preset dump end",
}
# fn 0x01 sub-actions: upstream liveWalk.ts / devices/gen3/simResponders.ts / setParam.ts
SUB = {
    0x00: "formatted value string",
    0x01: "block descriptor",
    0x09: "typed get / set",
    0x19: "state read",
    0x1A: "param info",
    0x1B: "raw value / param flags",
    0x1C: "definition record (self-describe)",
    0x1F: "enum label / type name",
    0x23: "graph curve",
    0x26: "store preset",
    0x2A: "preset directory (name list)",
    0x2E: "grid / layout map",
    0x30: "grid cell select", 0x32: "grid insert block", 0x33: "grid remove block", 0x35: "grid cable (c 1 connect, 2 disconnect)", 0x36: "grid move block (c 2 up, 3 down)", 0x38: "grid free effect id of type",
    0x37: "stream", 0x39: "unnamed upstream (23-byte reply)",
    0x4B: "global table",
    0x52: "continuous set",
    0x56: "enum list",
    0x58: "unnamed (editor read)", 0x5A: "unnamed (editor read)",
    0x7B: "placed flag",
    0x84: "unnamed (editor read)", 0x88: "unnamed (editor read)",
}


def u14(lo, hi):
    return (lo & 0x7F) | ((hi & 0x7F) << 7)


def septets_to_bytes(s, n):
    """MSB-first continuous 7-bit stream -> n raw bytes (upstream decodeSeptetStream)."""
    acc, bits, out = 0, 0, bytearray()
    for x in s:
        acc = (acc << 7) | (x & 0x7F)
        bits += 7
        while bits >= 8 and len(out) < n:
            bits -= 8
            out.append((acc >> bits) & 0xFF)
    return bytes(out)


def text_of(b):
    parts = [p.decode("ascii") for p in b.split(b"\0") if len(p) >= 3 and all(32 <= c < 127 for c in p)]
    return parts or None


def fn01(f):
    inner = f[6:-2]
    if len(inner) < 15:
        return {"short": f.hex(" ")}
    sub, a, b = u14(inner[0], inner[1]), u14(inner[2], inner[3]), u14(inner[4], inner[5])
    c = inner[6] | inner[7] << 7 | inner[8] << 14 | inner[9] << 21 | (inner[10] & 0x0F) << 28
    n = u14(inner[13], inner[14])
    d = {"sub": f"0x{sub:02x}", "what": SUB.get(sub, "unknown"), "block": a, "param": b}
    if c:
        d["c"] = c
    if n:
        raw = septets_to_bytes(inner[15:15 + math.ceil(n * 8 / 7)], n)
        d["payload_bytes"] = n
        d["payload"] = raw[:48].hex(" ") + (" ..." if n > 48 else "")
        t = text_of(raw)
        if t:
            d["text"] = t if len(t) > 1 else t[0]
        if sub == 0x1C and n == 36:
            idd, tc = struct.unpack_from("<II", raw)
            mn, mx, scale, df, step = struct.unpack_from("<5f", raw, 8)
            d["definition"] = {"symbol_id": idd, "typecode": tc, "min": round(mn, 6), "max": round(mx, 6),
                               "scale": round(scale, 6), "default": round(df, 6), "step": round(step, 6)}
    return d


def decode(f):
    if len(f) < 8 or f[1:4] != b"\x00\x01\x74":
        return {"raw": f.hex(" ")}
    model, fn = f[4], f[5]
    d = {"fn": f"0x{fn:02x}", "name": FN.get(fn, "unknown")}
    if model != 0x10:
        d["model"] = f"0x{model:02x}"
    if fn == 0x01:
        d.update(fn01(f))
    elif fn == 0x08 and len(f) > 10:
        d["firmware"] = f"{f[6]}.{f[7]:02d}"
        t = text_of(f[8:-2])
        if t:
            d["build"] = t[0]
    elif fn == 0x64 and len(f) >= 9:
        d["for_fn"] = f"0x{f[6]:02x}"
        d["code"] = f[7]
    elif fn in (0x77, 0x78, 0x79, 0x74, 0x75, 0x76):
        d["length"] = len(f)
        if fn in (0x74, 0x77) and len(f) >= 10:
            d["id"] = u14(f[6], f[7])
    else:
        body = f[6:-2]
        if body:
            d["body"] = body[:40].hex(" ") + (" ..." if len(body) > 40 else "")
            t = text_of(body)
            if t:
                d["text"] = t
    return d


def kind(f):
    if len(f) < 6:
        return ("?",)
    if f[5] == 0x01 and len(f) > 8:
        return (0x01, u14(f[6], f[7]))
    return (f[5],)


frames = list(usbmidi.sysex(pcap, dev))
t0 = frames[0][0] if frames else 0

# pair each host request with the unit's replies until the next host frame
exchanges = []
for t, d, f in frames:
    if d == "host":
        exchanges.append({"t": round(t - t0, 3), "request": f, "replies": []})
    elif exchanges:
        exchanges[-1]["replies"].append(f)
    else:
        exchanges.append({"t": round(t - t0, 3), "request": None, "replies": [f]})


def label(k):
    if k[0] == 0x01:
        return f"fn 0x01 sub 0x{k[1]:02x} {SUB.get(k[1], 'unknown')}"
    return f"fn 0x{k[0]:02x} {FN.get(k[0], 'unknown')}" if k[0] != "?" else "?"


phases = []
for e in exchanges:
    k = kind(e["request"]) if e["request"] else ("unsolicited",)
    if phases and phases[-1]["_k"] == k:
        p = phases[-1]
    else:
        p = {"_k": k, "kind": label(k) if k != ("unsolicited",) else "unsolicited from unit",
             "t_start": e["t"], "requests": 0, "replies": 0, "_blocks": Counter(), "_params": [], "_c": [],
             "example": None}
        phases.append(p)
    p["t_end"] = e["t"]
    p["requests"] += 1 if e["request"] else 0
    p["replies"] += len(e["replies"])
    if e["request"] and k[0] == 0x01:
        dq = fn01(e["request"])
        p["_blocks"][dq.get("block")] += 1
        p["_params"].append(dq.get("param"))
        p["_c"].append(dq.get("c", 0))
    if p["example"] is None and e["request"]:
        p["example"] = {"request": decode(e["request"]),
                        "reply": decode(e["replies"][0]) if e["replies"] else "none"}
for p in phases:
    if p["_blocks"]:
        p["blocks"] = dict(sorted(p["_blocks"].items(), key=lambda kv: (kv[0] is None, kv[0])))
        ps = [x for x in p["_params"] if x is not None]
        if ps:
            p["params"] = f"{min(ps)}..{max(ps)}"
        if any(p["_c"]):
            p["c"] = f"{min(p['_c'])}..{max(p['_c'])}"
    p["_sig"] = (p["kind"], tuple(p.get("blocks", {})))
    for k in ("_k", "_blocks", "_params", "_c"):
        p.pop(k)


def compress(ps):
    """Fold a cycle of phases that repeats back to back (the editor's poll loop) into one entry."""
    out, i = [], 0
    while i < len(ps):
        for per in range(1, 17):
            cyc = [q["_sig"] for q in ps[i:i + per]]
            n = 1
            while ps[i + n * per:i + (n + 1) * per] and [q["_sig"] for q in ps[i + n * per:i + (n + 1) * per]] == cyc:
                n += 1
            if n >= 3:
                out.append({"repeat": n, "t_start": ps[i]["t_start"], "t_end": ps[i + n * per - 1]["t_end"],
                            "every_s": round((ps[i + (n - 1) * per]["t_start"] - ps[i]["t_start"]) / (n - 1), 3),
                            "cycle": [{k: v for k, v in q.items() if k not in ("_sig", "t_start", "t_end")}
                                      for q in ps[i:i + per]]})
                i += n * per
                break
        else:
            out.append(ps[i])
            i += 1
    for q in out:
        q.pop("_sig", None)
    return out


phases = compress(phases)

host = sum(1 for _, d, _ in frames if d == "host")
fn_counts = Counter(label(kind(f)) for _, d, f in frames if d == "host")
fw = next((decode(f) for _, d, f in frames if d == "unit" and len(f) > 6 and f[5] == 0x08), {})

doc = {
    "capture": {
        "file": Path(pcap).name,
        "device": "Fractal Audio Axe-Fx III (USB 2466:8010), usbmon bus 5 device " + str(dev),
        "transport": "USB-MIDI class: bulk OUT 0x02 (editor -> unit), bulk IN 0x82 (unit -> editor), "
                     "4-byte event packets (CIN 0x4 SysEx start/continue, 0x5/0x6/0x7 SysEx end)",
        "editor": "Axe-Edit III",
        "duration_s": round(frames[-1][0] - t0, 3) if frames else 0,
        "sysex_frames": {"from_editor": host, "from_unit": len(frames) - host},
        "unit_firmware": fw.get("firmware"), "unit_build": fw.get("build"),
    },
    "protocol": {
        "envelope": "F0 00 01 74 <model 0x10> <fn> <payload...> <checksum> F7; "
                    "checksum = XOR of F0..last payload byte, & 0x7F",
        "fn_0x01_header": "u14 sub | u14 block | u14 param | c (4 septets + nibble) | 2 bytes | u14 n, "
                          "then ceil(n*8/7) septets = n raw bytes, MSB-first 7-bit stream; "
                          "a reply echoes the request's bytes 5..11",
        "model_byte": "0x10 Axe-Fx III; 0x7F = broadcast (identify only)",
    },
    **notes,
    "editor_requests_by_kind": dict(fn_counts.most_common()),
    "phases": phases,
    "exchanges": [
        {"t": e["t"],
         "request": decode(e["request"]) if e["request"] else None,
         "replies": [decode(r) for r in e["replies"]]}
        for e in exchanges
    ],
}


class Dumper(yaml.SafeDumper):
    pass


Dumper.add_representer(dict, lambda d, v: d.represent_mapping("tag:yaml.org,2002:map", v.items()))
out_path.write_text(
    "# Axe-Edit III <-> Axe-Fx III USB-MIDI exchange, decoded by tools/usb-capture/decode.py\n"
    + yaml.dump(doc, Dumper=Dumper, sort_keys=False, width=140, allow_unicode=True)
)
print(f"{len(frames)} frames, {len(exchanges)} exchanges, {len(phases)} phases -> {out_path}")
