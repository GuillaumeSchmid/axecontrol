# Axe-Fx III protocol analysis: editor capture and definitions cache

Date: 2026-11-30. Unit: Axe-Fx III (model byte 0x10), firmware 33.02.

This document records what was learned from two files in this directory and how
AxeControl compares with it:

- `init.mon.pcap`: a usbmon capture of Axe-Edit III talking to the unit, followed by
  AxeControl's own traffic.
- `effectDefinitions_10_33p2.cache`: the file in which Axe-Edit III keeps the unit's effect
  definitions for firmware 33.02.

Each statement carries one of three levels of evidence:

- **Seen**: read directly from the bytes of the capture or the cache.
- **Checked**: confirmed against a second, independent source (for example the cache against
  the wire frames in `tests/fixtures/axe3/walk/`).
- **Inferred**: a guess that fits the data but was not confirmed.

The findings come from one unit, one firmware and one capture.

## 1. Main results

1. **The capture does not contain the download of the effect definitions.** It records a
   warm start: the editor already had its cache file and did not fetch the definitions
   again. There is no definition frame (fn 0x01 sub 0x1C) in the capture, and none of the
   static label lists of the cache (amp names, reverb types, CC lists, factory cab names)
   appears on the wire. (Seen)
2. **The capture does contain the user lists the editor reads at every start**, and they are
   stored in the same cache file: the 512 preset names equal the sub 0x2A replies in order,
   and the 1024 user cab names with their status equal the sub 0x4B replies. (Checked)
3. **The cache file format is fully decoded.** The layout in section 5 parses the file to its
   exact end (314,917 bytes).
4. **A cache record is the unit's definition record.** On 259 of 259 parameters for which the
   repository holds raw wire frames, the cache record equals the sub 0x1C reply field for
   field. (Checked)
5. **Cache sections are keyed by an effect type id that the unit reports** in its block
   descriptor (sub 0x01), together with the exact number of parameters of the block. (Checked)
6. **AxeControl decodes the definitions correctly.** Its embedded 33.02 catalog agrees with
   the cache on 2,057 parameters, differs on 7, and misses none. Section 7 lists the gaps.

How the editor fetches the static definitions can only be seen in a cold-start capture: move
the cache file aside, start usbmon, then start Axe-Edit III.

## 2. What the capture contains

File: 13,646,566 bytes, usbmon link type 220, bus 5 device 6 (USB 2466:8010), bulk OUT 0x02
(host to unit) and bulk IN 0x82 (unit to host). Span: 2,405 s. Times below are seconds from
the first SysEx frame.

| Time (s) | Who | Traffic |
|---|---|---|
| 0.0 | editor | identify broadcast (fn 0x00), answered by fn 0x64 |
| 0.1 | editor | firmware query (fn 0x08): 33.02, build `Nov 13 2026 15:16:43` |
| 0.2 | editor | fn 0x47, 10-byte reply |
| 0.3 – 0.4 | editor | two value reads (sub 0x1A) of Global ids 1334 and 14654 |
| 0.57 – 0.59 | editor | sub 0x4B, indexes 5120..5135 (16 requests) |
| 0.68 | editor | sub 0x2E layout blob (640 bytes) |
| 3.7 – 4.3 | editor | sub 0x2A preset names, indexes 0..511 (1.25 ms per request) |
| 7.4 – 8.7 | editor | sub 0x4B, indexes 2048..3071 then 5120..5135 (1040 requests) |
| 8.8 – 381 | editor | sub 0x88, pages 0..128, one request every 3 s |
| 384 – 515 | editor | poll loop every 3 s: sub 0x2E, and sub 0x01 descriptors of blocks 2, 199, 201 |
| 462 – 515 | editor | user activity: descriptors of the placed blocks, value reads (0x1A, 0x1B), sub 0x84 polls, sub 0x56, sub 0x58/0x5A/0x39, one fn 0x1F bulk read, one sub 0x09 |
| 1781 – 1785 | probe | four sub 0x2A requests: indexes 0, 511, 512, 1023 |
| 2373, 2379, 2393 | AxeControl | three connects: identify, firmware, patch name, edit-buffer dump, 512 preset names, tempo, scene |
| 2394.8, 2395.4 | AxeControl | two preset switches (sub 0x27), each followed by a patch-name query and a dump |

Editor session (0 – 515 s): 2,679 requests and 2,683 replies. Requests by kind: sub 0x4B 1056,
sub 0x2A 512, sub 0x1A 282, sub 0x1B 228, sub 0x01 163, sub 0x88 129, sub 0x84 125,
sub 0x2E 45, sub 0x56 37, sub 0x58 32, sub 0x5A 32, sub 0x39 32, and one each of fn 0x00,
fn 0x08, fn 0x47, sub 0x00, sub 0x09, fn 0x1F.

Notes on the file itself:

- `init.mon.yaml` decodes only the first 515 s.
- There is a 13-byte stub of a record at offset 13,295,881. The 3,706 records after it repeat
  the last 0.6 s of the capture. `tools/usb-capture/usbmidi.py` stops at the stub, which
  loses nothing. A parser that resynchronises reads the last 0.6 s twice.

## 3. Framing

### 3.1 Transport

USB-MIDI class, 4-byte event packets. Code index 0x4 carries three SysEx bytes (start or
continue); 0x5, 0x6 and 0x7 end a SysEx message with one, two or three bytes. (Seen)

### 3.2 SysEx envelope

```
F0 00 01 74 <model> <fn> <payload ...> <checksum> F7
```

| Field | Size | Meaning |
|---|---|---|
| `00 01 74` | 3 | Fractal Audio manufacturer id |
| model | 1 | 0x10 = Axe-Fx III; 0x7F = broadcast, used only by the identify request |
| fn | 1 | function code |
| payload | n | every byte below 0x80 |
| checksum | 1 | XOR of all bytes from `F0` to the last payload byte, masked with 0x7F |

(Checked: AxeControl builds frames this way and the unit answers them.)

### 3.3 Function 0x01 header

Most traffic is function 0x01. Its payload starts with a 15-byte header; offsets are from the
byte after `fn`. A 14-bit value is two septets, low septet first.

| Offset | Size | Field | Meaning |
|---|---|---|---|
| 0 | 2 | sub | sub-action (called "view" in the walk code) |
| 2 | 2 | block | effect id, 14 bits |
| 4 | 2 | param | parameter id, 14 bits |
| 6 | 5 | c | 32-bit value in five septets, low septet first (the fifth holds the top 4 bits). Its meaning depends on the sub-action: an index, an ordinal, a status, or the bits of a 32-bit float |
| 11 | 1 | status | 0 in requests and in good replies. Seen in replies: 3 = parameter beyond the block's table (sub 0x1C), 5 = index beyond the preset directory (sub 0x2A) |
| 12 | 1 | (zero) | 0 in every function 0x01 frame of the capture (4,218 in each direction) |
| 13 | 2 | n | number of data bytes that follow, 14 bits |
| 15 | ceil(8n/7) | data | n bytes as a 7-bit stream, most significant bit first |

A reply repeats sub, block and param of its request. It does not always repeat `c`: the unit
uses the field for its own answer. (Seen)

Text fields are fixed size and end at the first NUL. The bytes after the NUL are left over
from earlier contents (`<EMPTY>\0al Test ...`), so a reader must stop at the NUL. (Seen)

## 4. Objects transmitted

### 4.1 Identify and acknowledgement (fn 0x00, fn 0x64)

Request: `F0 00 01 74 7F 00 7A F7` (no payload, broadcast model). The unit does not answer
with fn 0x00 but with fn 0x64:

| Offset | Size | Field | Value seen |
|---|---|---|---|
| 0 | 1 | function being answered | 0x00 |
| 1 | 1 | result code | 0x00 |

The model byte of the fn 0x64 frame (0x10) is what identifies the unit. (Seen, 4 times)

### 4.2 Firmware version (fn 0x08)

Request: no payload. Reply payload, 39 bytes:

| Offset | Size | Field | Value seen |
|---|---|---|---|
| 0 | 1 | major | 0x21 = 33 |
| 1 | 1 | minor | 0x02 = 2 |
| 2 | 5 | unknown | `10 01 11 00 00` |
| 7 | 32 | build date, NUL padded | `Nov 13 2026 15:16:43` |

### 4.3 Editor handshake (fn 0x47)

Request: no payload. Reply payload, 10 bytes: `50 02 00 10 00 10 10 00 00 04`. Meaning unknown.
Sent once, by the editor only.

### 4.4 Definition record (fn 0x01 sub 0x1C)

Not in the capture. The layout comes from the wire frames in `tests/fixtures/axe3/walk/` and
is confirmed by the cache (section 6.1).

Request: block and param set, `c` = 0, no data. Reply data, 36 bytes, little-endian:

| Offset | Type | Field | Notes |
|---|---|---|---|
| 0 | u32 | symbol id | internal identifier, different for each parameter (5136, 5156, 3092, ...). Not stored by the editor |
| 4 | u32 | typecode | see 4.4.1 |
| 8 | f32 | min | raw minimum |
| 12 | f32 | max | raw maximum |
| 16 | f32 | default | default raw value (reverb time: 2.8). Not stored by the editor |
| 20 | f32 | display scale | multiply raw values by it for display (100 for percent, 1000 for ms, 57.2958 for degrees) |
| 24 | f32 | step | 0 when the parameter has no fixed step |
| 28 | u32 | label table | 0 when the parameter has no label table; otherwise an internal address (0x83D9E180) |
| 32 | u32 | flags | bits 0x01, 0x02 and 0x10 seen on the wire, 0x08 also in the cache; meaning unknown |

Beyond the end of a block's table the unit answers with status 3 and no data (reverb:
parameter 71 onward, for a table of 71). (Seen in fixtures)

A parameter slot that exists but is unused answers with a record whose typecode, min, max and
step are all 0. The editor stores these placeholders too.

#### 4.4.1 Typecode

| Bits | Field | Values seen |
|---|---|---|
| 8 and up | display unit | 0 none, 1 dB, 2 Hz, 3 sec, 4 ms, 5 %, 6 deg, 7 ct, 8 pF, 10 cm, 11 BPM, 12 m |
| 4 – 7 | class | 1: integer, a label list when the label table is set. 2: integer list (the CC pick lists). 3 – 9, 15: continuous values. 10, 11, 12: label lists. 13: switch (typecode 208, OFF/ON). 14: bypass switch (typecode 224, ENGAGED/BYPASSED) |
| 0 – 3 | unknown | 0 to 4 |

The unit column is Checked against the unit text of the formatted values read by the live
walk: 1,840 parameters with a unit field show that unit, 30 show no unit text, and 38
parameters with field 0 show one (SAMPLES, ms, Hz). The class column is Seen in the cache. Examples: 1329 = 0x531
is a percentage, 578 = 0x242 a frequency, 818 = 0x332 a time in seconds, 1585 = 0x631 an
angle.

### 4.5 Enum label (fn 0x01 sub 0x1F)

Not in the capture; from the fixtures.

Request: block, param, `c` = ordinal of the wanted label. Reply data: the label as a
NUL-terminated string, n = length + 1 (`Room: Small Room\0`, n = 17).

### 4.6 Formatted value (fn 0x01 sub 0x1A and sub 0x00)

Request: block, param, no data. Both sub-actions give the same reply (block 2 parameter 32
was read with both).

| Part | Field | Notes |
|---|---|---|
| `c` | f32 bits | position of the value between min and max, 0..1, along the parameter's taper. Tempo 120 BPM in 24..250 gives 0.4248 (linear). 3549.8 Hz in 200..20000 gives 0.624 (logarithmic) |
| data | 32 bytes | the value as shown on the unit, NUL-terminated: `120 BPM`, `1.10 sec`, `USA MK IV Rhythm 1` |

For a parameter with labels, the text equals the cache label at index
round(c x (max - min)): 6 of 6 cases. (Checked)

The two reads at start-up (Global 1334 and 14654) are of this kind and return an empty string
and `OFF`. Neither id is in the cache, so they are settings the editor knows by itself, not a
check of the cache.

### 4.7 Raw value (fn 0x01 sub 0x1B)

Request: block, param, no data. Reply: no data, `c` = the raw value as an integer. For a
parameter with labels it is the ordinal: it indexes the cache labels to the same text that
sub 0x1A returns, 4 of 4 cases. (Checked)

### 4.8 Block descriptor (fn 0x01 sub 0x01)

Request: block set, everything else 0. Reply data, 56 bytes, little-endian:

| Offset | Type | Field | Notes |
|---|---|---|---|
| 0 | u32 | effect id | same as the block field. Shunts are 1025, 1027, 1028, ... |
| 4 | u32 | parameter count | size of the block's parameter table |
| 8 | char[32] | name | `Amp 1`, `Cabinet 2`, `Footcontroller`, `Performance Mode`, `SHUNT` |
| 40 | char[8] | tag | `AMP`, `CAB`, `REV`, `DLY`, `DRV`, `CMP`, `GEQ`, `CHO`, `LPR`, `CTL`, `FCL`, `PRFM`, `IN 1`, `OUT1` |
| 48 | u8 | type id | key of the cache section (section 5.4) |
| 49 | u8 | instance | 0 for the first block of a type, 1 for the second (Amp 2, Drive 2, Cabinet 2) |
| 50 | u16 | unknown | 1 in every reply |
| 52 | u8 | unknown | 1 for Drive 1, Drive 2 and Delay 1, 0 otherwise |
| 53 | u8 | channel count | 4 for most blocks, 1 for Footcontroller, Performance Mode and Looper, 0 for shunts |
| 54 | u8 | unknown | 0xFF for Control, Footcontroller, Performance Mode, shunts, Looper, Output 1; 0 otherwise |
| 55 | u8 | unknown | 1 for Control, Footcontroller, Performance Mode, shunts; 0 otherwise |

Checked: the parameter count equals the number of records in the cache section for 16 of the
17 blocks seen. The exception is Footcontroller, which reports 6517 while the cache lists the
10 ids the editor uses. Shunts report type 6 and count 0, and the cache has no section 6.

Inferred: byte 52 is the bypass state. Sub 0x5A returns 1 for the same blocks (Drive 1,
Delay 1) and 0 for Amp 1 and Cabinet 1. Not compared with a known bypass state.

### 4.9 Layout blob (fn 0x01 sub 0x2E)

Request: all fields 0. Reply data, 640 bytes, little-endian:

| Offset | Type | Field | Notes |
|---|---|---|---|
| 0 | u32 | preset number | 1 while preset 1 was loaded |
| 4 | u32 | unknown | 1 |
| 8 | u32 | unknown | 0 |
| 12 | f32 | unknown | changes at every poll, 50.05 to 50.54. Inferred: a load meter |
| 16 | char[32] | preset name | `Bzerk Clean`, space padded, NUL at byte 31 |
| 48 | char[32] | unknown name | blank |
| 80 | char[32] | unknown name | `Delay` |
| 112 | 192 bytes | zero | |
| 304 | 84 x 4 bytes | grid | one cell per position |

Grid cell, 4 bytes:

| Offset | Type | Field | Notes |
|---|---|---|---|
| 0 | u16 | effect id | 0 = empty cell |
| 2 | u16 | input mask | bit r set = fed from row r of the previous column |

Cells are stored column by column: index = column x 6 + row, 14 columns of 6 rows. In the
captured preset the chain runs along row 2; Drive 2, Amp 2 and Cabinet 2 sit on row 3;
Reverb 1 has mask 0x000C, the merge of rows 2 and 3. (Seen; consistent over all 17 occupied
cells)

Only the float at offset 12 differs between the 45 blobs of the capture.

### 4.10 Preset name (fn 0x01 sub 0x2A)

Request: `c` = preset index, everything else 0.

| Part | Field | Notes |
|---|---|---|
| `c` | (zero) | the reply does not repeat the index |
| status | u8 | 0 for indexes 0..511, 5 for 512 and 1023 |
| data | 32 bytes | name, space padded to 31 characters, NUL-terminated; `<EMPTY>` for a free slot |

The editor reads exactly 512 names. AxeControl's requests are byte-identical to the editor's
for all 512 indexes. (Checked)

### 4.11 Name table entry (fn 0x01 sub 0x4B)

Request: `c` = table index, everything else 0.

| Part | Field | Notes |
|---|---|---|
| `c` | status | 1 = slot in use, 255 = empty |
| data | 32 bytes | name, NUL-terminated; `<EMPTY>` for an empty slot |

Index 2048 + i is user cab i, for i = 0..1023: names and status equal the cache table
(Cabinet section, id 65523) on 1024 of 1024 entries. (Checked) Indexes 5120..5135 are a second
table of 16 entries, all empty on this unit; its purpose is unknown.

### 4.12 Paged list (fn 0x01 sub 0x88)

Request: `c` = page, 0..128. Reply data: 272 bytes. Pages 0..127 hold `<EMPTY>` at offset 0
and zeros; page 128 is all zeros. The editor asks for one page every 3 s, so the read takes
six minutes. What the list holds, and where the editor stores it, is not identified.

### 4.13 Block change value (fn 0x01 sub 0x84)

Request: block set, no data. Reply: no data, `c` = a number that belongs to the block
(Amp 1: 4879, Amp 2: 1230, Global: 38519). The editor polls it for blocks 1, 2, 58, 59, 199,
200 and 201. It moved twice in the capture, by +5 (block 2) and by +1 (block 200).

Inferred: a checksum of the block's values, such as their sum, that the editor polls to
detect changes without reading every parameter.

### 4.14 Block bulk read (fn 0x1F, answered by fn 0x74, 0x75, 0x76)

Seen once, for block 2. Request payload: the block id, 14 bits (`02 00`).

| Frame | Payload | Notes |
|---|---|---|
| fn 0x74 head | block id (14 bits), value count (14 bits) | block 2, 712 values |
| fn 0x75 body | value count of this frame (14 bits), then 3 septets per 16-bit value, low septet first | 256, 256 and 200 values |
| fn 0x76 end | empty | |

712 = 178 parameters x 4 channels. Value 32 of each channel is 120, the tempo in BPM, so the
values are raw parameter values in parameter order. (Seen)

These are the same function codes as the unsolicited state broadcast.

### 4.15 Typed set (fn 0x01 sub 0x09)

Seen once (502.6 s): block 199, parameter 5602, `c` = 0, no data. The frame has the layout
AxeControl uses to write a value (`c` = the bits of a 32-bit float, here 0.0). The reply
repeats the header and carries 32 bytes of data: the new value as text (`0`).

Inferred: this is a write made by the user in the editor. If so, the capture is not strictly
read-only.

`nam.mon.pcapng` (2026-12-06) confirms it: 17 requests on the same parameter (161.2 – 200.8
s) while the owner clicked through a footcontroller setting. Request `c` = the new value as a
float (6.0, 5.0, 4.0, 1.0, 2.0, 3.0); reply `c` = the value normalised to 0..1 (6.0 gives
0.5454 = 6/11, 1.0 gives 0.0909 = 1/11, so 12 steps) and the text (`6`, `5`, ...). (Seen)

### 4.16 Preset switch (fn 0x01 sub 0x27)

Sent by AxeControl only. Request: `c` = preset number. The unit answers with a frame of the
same sub-action 183 ms and 324 ms later, with `c` = 0 and `c` = 62 in the two cases seen. The
meaning of the reply value is unknown. The patch-name query sent right after the switch is
answered only after this reply.

### 4.17 Patch name, scene, tempo (fn 0x0D, 0x0C, 0x14)

Sent by AxeControl only.

| Function | Request payload | Reply payload |
|---|---|---|
| 0x0D patch name | `7F 7F` | preset number (14 bits), then the name, 32 bytes space padded |
| 0x0C scene | `7F` | scene index, 1 byte |
| 0x14 tempo | `7F 7F` | BPM, 14 bits (`78 00` = 120) |

### 4.18 Preset dump (fn 0x03, answered by fn 0x77, 0x78, 0x79)

Sent by AxeControl only. Request payload `7F 7F 00` asks for the edit buffer. Reply: one
fn 0x77 header (13-byte frame), 16 fn 0x78 chunks (3,082-byte frames) and one fn 0x79 footer
(11-byte frame), 278 ms in total. The contents are decoded by `src/codec/preset.rs` and
`src/codec/body.rs`. The editor never asks for a dump in this capture.

### 4.19 Not decoded

| Sub-action | Request | Reply |
|---|---|---|
| 0x56 | block set, param = 16301, no data | 32 bytes of binary data, not text. All zero in 22 of 37 replies; small floats for blocks 2, 58, 59; small integers for block 3 |
| 0x58 | block set, 1 data byte (0) | no data, `c` = 0 |
| 0x5A | block set, 1 data byte (0) | no data, `c` = 1 for Drive 1 and Delay 1, 0 for Amp 1 and Cabinet 1 |
| 0x39 | block and one parameter: Amp 28, Cabinet 32, Drive 7, Delay 22 | no data, `c` = 0. Each of these parameters is the bypass switch (typecode 224) of its block |

The last three run in tight cycles (every 10 ms) while a block editor is open.

### 4.20 Grid edits (fn 0x01 sub 0x30 – 0x38)

From `grid.mon.pcap` (2026-12-01, 70 s, bus 5 device 2, pcapng: convert with
`editcap -F pcap` before `decode.py`): Axe-Edit III on fw 33.02 while the owner moved a
block, removed and restored a cable, placed a block, removed it and placed a shunt. A cell
is numbered col x 6 + row, as in the layout blob (4.9) and the preset body. Every request
gets one reply with the same sub-action, status 0 and no data. (Seen)

| Sub | Request | Reply `c` | Effect on the layout blob |
|---|---|---|---|
| 0x30 select | `c` = cell | the same cell | none |
| 0x36 move | `c` = 3 down, 2 up | effect id of the moved block | the block moves one row; the unit rewires its cables (next column's mask 0x4 became 0x8) |
| 0x35 cable | `c` = 1 connect, 2 disconnect; data, 2 bytes = from cell, to cell | effect id in the selected cell | bit (from row) of the to-cell's input mask set or cleared |
| 0x38 free id | `c` = block type id (descriptor byte 48) | an effect id of that type: 71 (Delay 2) for type 13, 1024 for type 6 (shunt) | none |
| 0x32 insert | block = effect id, `c` = type id | effect id the cell held before (1027, a shunt; 0 when empty) | the selected cell holds the block. A shunt it replaced keeps its cables; an empty cell gets none |
| 0x33 remove | `c` = cell | removed effect id | the cell and the cables out of it are cleared |

Sequence the editor uses: select, then the action. A cable edit was also sent without a
select before it (21.3 s). After placing a block in an empty cell the editor sent the two
cables itself (61.1 s). After 0x38 named Delay 2 the editor placed Delay 3 (72): the
user picked that instance in its menu. (Seen)

Checked on the unit (2026-12-01, `examples/grid_check.rs`, preset 1): AxeControl's frames for
move down and up, disconnect and connect, place Delay (0x38 offered 71, Delay 2), cable
into it, remove it, place a shunt and remove it each gave the expected grid, and the edit
buffer ended byte-identical to its start. For a shunt 0x38 offered 1026, the lowest id the
preset did not use (1024, 1025 and 1028 were placed). A preset switch (sub 0x27) to the
preset already loaded does not discard edit-buffer changes.

Inferred: 0x36 `c` = 0 and 1 move left and right; not seen, and Axe-Edit moves blocks
sideways with 0x7A instead (below), so AxeControl does not send them. Not seen: 0x38 when no
block of the type is free. AxeControl checks that the block it places belongs to the asked
type.

#### Swaps, replacing a block, more block types

From `blocks.mon.pcapng` (2026-12-05, 296 s, bus 5 device 2, preset 116, fw 33.02):
Axe-Edit III while the owner placed and removed Dynamic Distortion 1 and the MIDI block
(NAM 1 was greyed out in the Quick Build panel), placed a shunt, dragged Reverb 1 one and
two columns right and back, dropped a Delay from Quick Build on Reverb 1, placed Drive 3,
and dragged blocks onto blocks vertically and sideways. The layout blobs (sub 0x2E) the
editor polls show each edit's effect. (Seen)

| Sub | Request | Reply `c` | Effect on the layout blob |
|---|---|---|---|
| 0x7A swap | block = effect id in the first cell; data, 3 bytes = from cell, to cell, 0 | the block of the previous grid edit (1027 after a shunt insert, 71 after placing Delay 2, 70 after swapping Delay 1); not either cell's | the two cells trade effect ids; each cell keeps its input mask, so the cables stay where they were |

- Every drag was one 0x7A, with no select before it: Reverb 1 cell 56 to 62 (a shunt) and
  back, 56 to 68 (a shunt two columns on) and back, Amp 1 cell 32 to 33 (Amp 2 below it),
  Delay 1 cell 50 to 51 (Drive 3 below), Amp 2 cell 32 to 38 (Cab 1, next column) and back.
  Every target held a block or a shunt; a 0x7A into an empty cell was not seen.
- A Quick Build block dropped on a block is a plain place: select 56, 0x38 type 13 (offered
  71), 0x32 Delay 2 (71), reply 66 = Reverb 1, which leaves the grid. Cell 56 kept its mask
  and the next column its cable from it: the new block takes over the cables. No remove.
- Placing Drive 3: 0x38 type 25 offered 119 (Drive 2), the editor placed 120, as with Delay 3
  above. The cables into and out of it were drawn by hand afterwards.
- Placing a shunt into an empty cell, the editor cabled it right away: 8 to 14 and 14 to 20.
- Removing a block (0x33) cleared its cell and the next column's mask bit for its row.
- Block types: Dynamic Distortion is type 59, first free id 202 (the reply to 0x38 type 59,
  placed into a shunt cell: insert reply 1027). The MIDI block is type 53, id 190
  (`MIDIBLOCK` in the catalog). NAM: not seen here, see below.

#### NAM block

From `nam.mon.pcapng` (2026-12-06, 260 s, bus 5 device 2, preset "Edge of Breakup", fw
33.02): Axe-Edit III placing a NAM block, opening its editor, then the footcontroller pages.
(Seen)

- Placing NAM 1: select cell 56, 0x38 type 60 offered 206, 0x32 effect 206 type 60, reply
  1028 (the shunt it replaced). The cell kept its input mask 0x4.
- Descriptor of 206: `NAM Player 1`, tag `NAM`, type 60, instance 0, 27 parameters, channel
  count 4. Cache section 60 (5.6) has 27 records: it is NAM.
- Its editor read parameters 0 – 7 and 10 – 15 (sub 0x1A) and polled 1, 2, 4, 5, 10, 11, 12
  with sub 0x39 (1407 requests over 146 s). Parameter 0 reads `<EMPTY>`: the profile slot,
  empty all along, so no profile was loaded and no profile transfer is in this capture.
  Others: 1 `0.0 dB`, 3 `THRU`, 4 `ENGAGED`, 6 `NORMAL`, 7 `OFF`, 15 `470.0 pF`.
- AxeControl reads the same parameters (0 – 7, 10 – 15, sub 0x1A, read-only) when a NAM
  block is selected and after each preset re-read, and shows parameter 0 as the block's
  model. The parameter names are unknown: neither the unit nor Axe-Edit's layouts give them.
- No other grid edit. AxeControl's catalog has no family for type 60 (nor 59). It places
  NAM 1 and 2 (206, 207; 207 inferred) from the Quick Build palette, checked by id range.

AxeControl swaps a block dropped on a block or shunt, moves a block into an empty cell up
or down its column (0x36), and into an empty cell of another column with seen edits only:
a shunt placed in the target (0x32), swapped with the block (0x7A), the shunt left behind
routed to the block (or removed when the block had no cables). A block fed from the left
never moves left, one feeding the right never right. It moves columns by swaps where every row pairs two occupied or
two empty cells, and places Quick Build blocks with a plain 0x32 whatever the cell holds.
`examples/grid_check.rs` probes a 0x7A into an empty cell.

### 4.21 Foot controller layouts (block 199)

`footswitch-protocol.md` holds the full map of blocks 199 and 200, the functions with their
parameters, and the category colours, from the decompiled editor. It answers what is marked
"not mapped", "not found yet" and "not identified" below.

From `nam.mon.pcapng` (161 – 243 s): Axe-Edit III's FC pages read the Footcontroller block
(199) with sub 0x1A (4.6), 1207 requests on 371 ids, and sub 0x1B on 227. Parameter
`base + layout x 12 + switch` (layout 0 – 8, switch 0 – 11) holds one field of one switch;
switches number as in the FC manual (FC-12: 1 – 6 bottom row, 7 – 12 top row). (Seen)

| Base | Field | Examples |
|---|---|---|
| 0 | Tap category | `Preset`, `Bank`, `Scene`, `Effect`, `Looper`, `Utility`, `Layout`, `Per-Preset`, `Unassigned` |
| 108 | Tap function | `Select`, `Select in Bank`, `Inc / Dec` |
| 216 – 863 | Tap values | sparse ids at strides of 6 and 12; meaning not mapped |
| 972 | Hold category | `Utility`, `Unassigned` |
| 1080 | Hold function | `Tuner`, `Reveal Hold`, `--` |
| 1188 – 1835 | Hold values | sparse; not mapped |
| 1944 + 32 x layout | layout name | `PERFORM 1`, `SCENES`, ... `MstrLayout` (layout 9, the Master Layout Menu) |
| 5603 – 5614 | mini-display texts | `LOOPER`, `Scene 1`, `Bank -1`, preset names cut to 10 characters |

Layout 2 (`SCENES`) reads Scene x 4, Preset, Utility, Scene x 4, Preset, Utility: the FC-12
factory Scenes layout (manual p. 18) switch for switch, which fixes the order. The capture
read layouts 1 – 7 only (ids up to 83 and 1163); AxeControl reads the same table for all
nine. Block 199 stays out of the definition walk (`NEVER_WALKED`); these are value reads.

#### Writes

From `fcedit.mon.pcapng` (2026-12-06, 840 s, bus 5 device 2, fw 33.02): Axe-Edit III's FC
editor while the owner edited layout 8 switch 7 (index 90) and renamed layout 8. Every write
is the typed set of 4.15: `c` = the new value as a float (an option index, or a character
code), and the echo carries the value's position 0..1 in `c` and its text. (Seen)

| Param | Field | Writes, with the echo's text |
|---|---|---|
| 90 = 0 + 90 | Tap category | 3 `Scene` (3/13), 6 `Layout` |
| 198 = 108 + 90 | Tap function | 2 `Inc / Dec` (2/2: Layout has three functions), 0 `Select` |
| 1062 = 972 + 90 | Hold category | 5 `Utility`, 0 `Unassigned` |
| 306 = 216 + 90 | Tap mini-display label | 5 `Custom` (5/5), 1 `Destination #` |
| 864 | Inc / Dec step of that switch | 1 `+1`, 4 `+4` (4/4) |
| 4708 = 4618 + 90 | ring colour | 2 `Orange`, 1 `Red` (1/12: 13 colours) |
| 3231 – 3241 = 2241 + 90 x 11 + i | Tap custom label, 11 characters | `P`, `i`, `i`, `p`, `o`, then 0 |
| 2168 – 2199 = 1944 + 7 x 32 + i | layout 8 name, 32 characters | `t`, `e`, `s`, `t`, then 0 to the end |
| 5602 | the editor's current layout, 0 – 11 | 7, every 3 s while the editor is open |

A text field is written one character per parameter in one burst, about 0.2 ms apart; the
echo of each shows the whole field so far (`PMAIN>` after the first character over
`<MAIN>`). Reading the first parameter of the field (sub 0x1A) returns the whole text.

The category list is the same for Tap and Hold, read with sub 0x1F on params 0 and 972 in
the same session: `Unassigned`, `Bank`, `Preset`, `Scene`, `Effect`, `Utility`, `Layout`,
`Control Switch`, `Looper`, `Per-Preset`, `View`, `Setlist`, `Song`, `Song Section`.

During this session Axe-Edit rebuilt its definitions cache: sub 0x1C on every block,
Footcontroller (199) and per-preset footcontroller (200) included but only at the ids of
cache sections 56 and 57 (5.4), with no ill effect. AxeControl's walk still skips both.

`colors.mon.pcapng` (2026-12-06): the owner gave switches 7 – 12 then 1 – 6 of layout 8
each a colour, in the order of Axe-Edit's selector, then set the last back to Default. The
echoes name all 13 colours: 0 `Default`, 1 `Red`, 2 `Orange`, 3 `Yellow`, 4 `Green`, 5
`Blue`, 6 `Cyan`, 7 `Purple`, 8 `White`, 9 `Pink`, 10 `Teal`, 11 `Yellow-Green`, 12 `Off`.
A `Default` ring takes its Tap category's colour (manual p. 2: presets green, banks yellow);
where the unit keeps the category colours is not found yet. Global (block 1) parameter 7499
is the FC6/FC-12 compatibility mode, labels `Normal (Sw. 1-6)` and
`FC-12 Mode (Sw. 1-3/7-9)` (sub 0x1F); Global 6105 – 6111 and 14645 – 14647, polled with
sub 0x1B (raw 2, 4, 1, 6, 5, 3, 9 and 2, 4, 1), have no definition and are not identified.

Not seen: writes to Hold functions or to the values of other functions, and a per-preset
override (block 200 was only read). AxeControl writes the Tap and
Hold categories, the Tap function (a step to the next or previous index, never past the
position 1.0 the unit reports), the ring colour and layout names, and nothing else.

### 4.22 Live meters (sub 0x19)

Request: block, param, `c` = 0, no data, 23 bytes; the tuner poll is the same with block
0x23 param 2. The reply echoes block and param, with an f32 in `c`. (Seen: `grid.mon.pcap`,
Axe-Edit polling Compressor 1 params 25 and 28 about every 70 ms; param 25 read 1.0,
param 28 0.0307.)

AxeControl reads the output meters this way, from upstream forgefx-midi v0.7.0: Output 1..4
are blocks 42..45, params 16 (left) and 17 (right). Upstream reads the value as RMS energy,
dB = 10·log10(v), which it checked on an FM3 only. (Inferred for the III: no capture of
Axe-Edit's output meter yet.)

### 4.23 NAM model transfer (fn 0x54 / 0x55 / 0x56)

Inferred: static analysis of Axe-Edit III 1.15.04 (`Axe-Edit III.exe`, decompiled with kuna;
the reports `TONE3000-report-2-model-pipeline.md` and `-3-device-transfer.md` next to the
executable). Not yet seen on the wire. Since 2026-12-13 AxeControl sends them on the
owner's request, on an explicit click only (audition, or install after a confirmation): the
driver checks the whole transfer with `parse_transfer` first, sends the 130 frames 30 ms
apart (a guess; Axe-Edit hands them to a paced MIDI layer, `SysExMultiMsgTimer`), and
reports every frame the unit sends meanwhile. Audition only transfers to the Scratch Pad
(`A3DeviceManager::vfunc_13` sends nothing else); Axe-Edit's help says it sets NAM Player 1
to the Scratch Pad, so the unit presumably does that on its own.

- A NAM A2 `.nam` file (JSON, `architecture` = `SlimmableContainer`) becomes a 16,384-word
  image: 7 text fields of 8 words (name, modeled_by, gear_make, gear_model, gear_type,
  tone_type, trainer; 31 ASCII characters, name word 7 OR 0x60000000), the 32-byte content
  hash, loudness, gain, input and output level (f32), the 1,871 weights of the smallest
  sub-model, the 12,146 of the largest, 10 knob values, then zeros.
- Transfer: one 'T' frame (fn 0x54, payload `target, slot lo, slot hi, 0, 0, 1`; target
  0x7F = NAM Scratch Pad, 0x00 = user slot), 128 'U' frames (fn 0x55, `00 01` = 128 words,
  then 5 septets per word, least significant first), one 'V' frame (fn 0x56, the XOR of all
  words in 5 septets). Usual Fractal checksum. 83,227 bytes in all.
- Fn 0x1C with `bank, slot lo, slot hi` asks the unit for a stored model (Axe-Edit's NAM
  manager reads names back this way and treats `<EMPTY>` as a free slot).
- Requires firmware 33.00 or later. Open: the unit's answer to each frame, the pacing, the
  number of slots, how a NAM block selects a slot (its parameter 0 reads the slot's name).

## 5. Cache file format

`effectDefinitions_10_33p2.cache`: the name carries the model byte (10) and the firmware
(33p2). All values are little-endian. This layout parses the file to its exact end.

### 5.1 Header

| Offset | Type | Field | Value |
|---|---|---|---|
| 0 | u32 | firmware major | 33 |
| 4 | u32 | firmware minor | 2 |
| 8 | u32 | unknown | 4 |
| 12 | 30 bytes | zero | |
| 42 | u32 | section count | 58 |

### 5.2 Section

| Type | Field |
|---|---|
| u32 | effect type id (byte 48 of the block descriptor) |
| u32 | record count |
| records | |

### 5.3 Record

| Type | Field | Notes |
|---|---|---|
| u16 | parameter id | |
| u32 | typecode | as on the wire |
| f32 | min | as on the wire |
| f32 | max | as on the wire |
| f32 | display scale | as on the wire |
| f32 | step | as on the wire |
| u32 | label count | |
| per label | u32 length, then the characters | no terminator |
| u16 | flags | the low bits of the wire flags word; bit 15 is set when the wire label table is not 0 |
| u32 | extra count | 0 except for the cab name tables |
| per extra | u32 | one status per label |

A record without labels is 32 bytes. Totals: 2,896 records, of which 2,561 are real and 335
are placeholders (typecode 0, no labels); 14,639 label strings.

Flags values of the parameter records: 0x0000 (1,678 records), 0x0001 (392), 0x0002 (39), 0x0008 (4),
0x0010 (73), 0x0011 (16), and the same with bit 15: 0x8000 (601), 0x8001 (73), 0x8002 (2),
0x8008 (1), 0x8010 (8), 0x8011 (4).

Records with bit 15 and labels have typecode class 1, 2, 10, 11 or 12. Records with bit 15
and no labels have class 13 or 14 (71 of 73): the editor does not store the labels of
switches.

A minimal reader:

```python
import struct

def parse(path):
    d = open(path, "rb").read()
    major, minor, unknown = struct.unpack_from("<III", d, 0)
    o = 42
    (sections,) = struct.unpack_from("<I", d, o); o += 4
    out = {}
    for _ in range(sections):
        type_id, count = struct.unpack_from("<II", d, o); o += 8
        records = []
        for _ in range(count):
            pid, typecode, lo, hi, scale, step, nlabels = struct.unpack_from("<HI4fI", d, o); o += 26
            labels = []
            for _ in range(nlabels):
                (n,) = struct.unpack_from("<I", d, o); o += 4
                labels.append(d[o:o + n].decode("latin1")); o += n
            flags, nextra = struct.unpack_from("<HI", d, o); o += 6
            extra = struct.unpack_from(f"<{nextra}I", d, o); o += 4 * nextra
            records.append((pid, typecode, lo, hi, scale, step, labels, flags, extra))
        out[type_id] = records
    assert o == len(d)
    return (major, minor, unknown), out
```

### 5.4 Parameter ids

For a regular block the section holds ids 0 .. count - 1, where count is the parameter count
of the block descriptor. Three sections hold a sparse list instead, the ids the editor needs:

- Global (type 1): 1–64, 66–73, 80–95, 97, 99–100, 102–113, 115–129, 131–133, 3598–3618,
  5995, 6113, 6979, 6985–6986, 7010, 7107–7115, 7498–7500, 8367, 8370–8463, 8465–8469,
  14650–14652, 14655–14656.
- Footcontroller (type 56): 0, 972, 2237–2240, 5648–5651.
- Per-preset footcontroller (type 57): 0, 216, 1285–1332.

The unit has real definitions at Global ids the editor does not list (0, 65, 74–79, 96, 98,
101: found by the live walk). They are unlisted, not new in 33.02.

### 5.5 Tables stored as records

Ids from 0xFF00 up are not parameters. They hold name tables as label lists, with typecode 0:

| Section | Id | Entries | Content | Extra values |
|---|---|---|---|---|
| Global (1) | 65535 | 512 | preset names, as read with sub 0x2A | none |
| Cabinet (11) | 65520 | 1024 | cab names (`1x4 Pig 57`, ...) | 1 (1023 entries), 0 (1) |
| Cabinet (11) | 65521 | 1024 | cab names (`2x12 Double Verb 906 Cone`, ...) | 1 (all) |
| Cabinet (11) | 65522 | 199 | cab names (`1x6 OVAL`, ...) | 1 (109), 0 (80), 2 (10) |
| Cabinet (11) | 65523 | 1024 | user cab names, as read with sub 0x4B at index 2048 + i | the sub 0x4B status: 255 (1007), 1 (17) |

The preset names and the user cab table are the ones of this capture, so the editor rewrites
the file with user data after each start.

### 5.6 Sections

"Real" counts the records that are not placeholders. "Effect ids" are the blocks found to use
the section. "Walked" tells whether AxeControl's definition walk covers them.

| Type | Records | Real | Label lists | Block | Effect ids | Walked |
|---|---|---|---|---|---|---|
| 1 | 266 | 265 | 120 | GLOBAL | 1 | ids up to 165 only |
| 2 | 178 | 174 | 21 | CONTROLLERS | 2 | yes |
| 3 | 25 | 20 | 8 | MOD | 3–34 | yes |
| 4 | 7 | 0 | 0 | unidentified | ? | no |
| 5 | 3 | 2 | 1 | IRCAPTURE | 36 | yes |
| 7 | 37 | 33 | 10 | COMP | 46–49 | yes |
| 8 | 20 | 17 | 3 | GEQ | 50–53 | yes |
| 9 | 33 | 33 | 14 | PEQ | 54–57 | yes |
| 10 | 142 | 132 | 35 | DISTORT (amp) | 58–59 | yes |
| 11 | 110 | 107 | 42 | CABINET | 62–63 | yes |
| 12 | 71 | 71 | 13 | REVERB | 66–67 | yes |
| 13 | 89 | 89 | 26 | DELAY | 70–73 | yes |
| 14 | 121 | 121 | 19 | MULTITAP | 74–75 | yes |
| 15 | 96 | 95 | 18 | PLEX | 178 | yes |
| 16 | 32 | 32 | 9 | CHORUS | 78–79 | yes |
| 17 | 33 | 33 | 13 | FLANGER | 82–83 | yes |
| 18 | 21 | 21 | 4 | ROTARY | 86–87 | yes |
| 19 | 36 | 36 | 12 | PHASER | 90–91 | yes |
| 20 | 25 | 25 | 5 | WAH | 94–95 | yes |
| 21 | 12 | 12 | 5 | FORMANT | 98–99 | yes |
| 22 | 22 | 20 | 6 | TREMOLO | 106–107 | yes |
| 23 | 116 | 115 | 32 | PITCH | 110–111 | yes |
| 24 | 42 | 41 | 13 | FILTER | 114–117 | yes |
| 25 | 44 | 44 | 11 | FUZZ (drive) | 118–121 | yes |
| 26 | 12 | 12 | 3 | ENHANCER | 122–123 | yes |
| 28 | 23 | 23 | 2 | MIXER | 126–129 | yes |
| 29 | 2 | 2 | 0 | FDBKSEND | 182 | yes |
| 30 | 6 | 6 | 1 | FDBKRET | 186 | yes |
| 31 | 42 | 41 | 9 | SYNTH | 130–131 | yes |
| 32 | 67 | 67 | 4 | VOCODER | 134 | yes |
| 33 | 35 | 35 | 7 | MEGATAP | 138–139 | yes |
| 34 | 15 | 14 | 2 | CROSSOVER | 142–143 | yes |
| 35 | 19 | 17 | 6 | GATE | 146–149 | yes |
| 36 | 13 | 13 | 5 | RINGMOD | 150 | yes |
| 37 | 37 | 32 | 11 | MULTICOMP | 154–155 | yes |
| 38 | 48 | 46 | 9 | TENTAP | 158–159 | yes |
| 39 | 40 | 40 | 8 | RESONATOR | 162 | yes |
| 40 | 15 | 14 | 4 | VOLUME | 102–105 | yes |
| 41 – 45 | 10 each | 9 | 3 | INPUT 1 – 5 | 37 – 41 | yes |
| 46 – 49 | 26 each | 23 | 0 | OUTPUT 1 – 4 | 42 – 45 | yes |
| 50 | 24 | 23 | 5 | LOOPER | 166 | yes |
| 51 | 22 | 20 | 11 | TONEMATCH | 170–173 | no |
| 52 | 6 | 5 | 3 | RTA | 174–177 | no |
| 53 | 257 | 0 | 0 | MIDIBLOCK (inferred) | 190 | no |
| 54 | 7 | 7 | 4 | MULTIPLEXER | 191 | yes |
| 55 | 20 | 20 | 8 | IRPLAYER | 195–198 | no |
| 56 | 10 | 10 | 2 | Footcontroller | 199 | no |
| 57 | 50 | 50 | 50 | per-preset footcontroller | 200 | no |
| 58 | 350 | 350 | 0 | Performance Mode | 201 | no |
| 59 | 14 | 14 | 5 | DYNDIST | 202 | no |
| 60 | 27 | 25 | 7 | NAM | 206 | no |

Types 6 (shunt) and 27 have no section. The five Input sections are identical to each other,
and so are the four Output sections.

How each row was identified: types 2, 7, 8, 10, 11, 12, 13, 16, 25, 41, 46, 50, 56 and 58 by
a block descriptor in the capture; type 60 by the descriptor of block 206 (4.20); types 53 and
59 by Axe-Edit placing effect 190 and 202 (4.20); type 57 by value reads of block 200; types
51, 52, 55 and 59 by matching AxeControl's catalog for that family; the others by matching the live walk in
`axe3/live/defs-33.02.json`, with every typecode equal.

## 6. Cross-checks

### 6.1 Wire record against cache record

The three walk fixtures hold raw sub 0x1C replies: Reverb 1 (71 records), Input 1 (10) and
Controllers (178).

- Typecode, min, max, display scale and step: equal on 259 of 259.
- Flags: the cache value equals the wire flags, with bit 15 exactly when the wire label table
  is not 0, on 259 of 259.

### 6.2 Live walk against cache

`axe3/live/defs-33.02.json` is the walk of this unit that produced the embedded overlay. Over
its 124 blocks:

- typecode: no difference;
- value ranges: 2,945 of 2,947 equal (the two are Tremolo parameter 15 on blocks 106 and 107:
  the walk gives 0..360 degrees, the cache 0..180);
- label lists: 1,188 identical;
- 271 placeholders on both sides;
- 143 lists that the walk has and the cache does not: all switches (OFF/ON,
  ENGAGED/BYPASSED);
- 17 lists that the cache has and the walk does not: the Global CC pick lists (ids 80–92, 94,
  95, 115, 116).

### 6.3 AxeControl's embedded 33.02 catalog against cache

The catalog the app uses on 33.02 without a walk cache (`block_param_model.json` plus
`axe3/live/overlay-33.02.json`), over 48 families:

- 2,057 parameters agree on typecode, display range and labels;
- no parameter of the cache is missing from the app;
- 7 differ:

| Family | Id | App | Unit |
|---|---|---|---|
| DISTORT | 128 | 93 labels | 105 labels (12 added at the end) |
| GLOBAL | 8463 | 94 labels | 106 labels (12 added at the end) |
| MULTIPLEXER | 2 | typecode 385 | typecode 353 |
| TREMOLO | 15 | 0..360 | 0..180 |
| IRPLAYER | 0, 11 | 6 labels | 7 labels |
| TONEMATCH | 18 | 2 labels | 1 label |

- 61 parameters are in the app and not real in the cache. 34 are above id 127: CONTROLLERS
  171–174, DISTORT 130, Footcontroller and Global ids. 27 are at or below 127: 13 Global ids
  that the editor does not list (section 5.4) and 14 in families that are never walked.

The 17 CC pick lists that the walk cannot read are taken from the base catalog and equal the
cache on 17 of 17.

## 7. AxeControl implementation check

### 7.1 Confirmed

| Item | Where | Evidence |
|---|---|---|
| Decode of the definition record | `src/device/walk.rs` `decode_reply` | 6.1 |
| Record slot naming: the fourth float (`def`) is the display scale, the third (`scale`) the default | `src/device/walk.rs` `Def`, `src/catalog.rs` `catalog_from_walk` | the cache stores the fourth float as its scale |
| Placeholders are dropped | `src/catalog.rs` | the cache marks the same slots with typecode 0 |
| Preset directory: request layout, 512 slots, status 5 past the end, name cut at the NUL | `src/codec/axe3.rs`, `src/device/driver.rs` `PRESET_COUNT` | 4.10 |
| Pairing name replies by order | `src/device/driver.rs` `preset_names` | the reply's `c` is 0 |
| Identify falls back to the firmware query | `src/device/driver.rs` `identify` | 4.1: the editor gets the same fn 0x64 |
| One cache file per model and firmware, no walk on a warm start | `src/catalog_store.rs` | the editor does the same |
| Base labels kept where the walk finds none | `src/catalog.rs` | 6.3 |

### 7.2 Gaps and errors

1. **Walk bounds are estimated.** The plan derives each block's ceiling from catalog ids plus
   a margin of 32, capped at 127 or 255, and stops after 32 absent ids
   (`src/device/walk.rs` `table_limits`). The unit states the exact size in the block
   descriptor (4.8) and answers status 3 beyond the table (4.4). AxeControl never sends
   sub 0x01. With today's catalog the plan still reaches every real parameter of every walked
   family except Global, but it sends up to 32 queries past the end of each table, each
   answered with status 3.
2. **Global far ids are out of reach.** 144 real parameters at ids 3598–14656 lie above the
   cap of 255. The editor holds definitions for them and reads two far Global values at every
   start.
3. **Blocks never walked.** The editor holds definitions for Tone Match (170), RTA (174),
   MIDI (190), IR Player (195), Footcontroller (199), per-preset footcontroller (200) and
   Performance Mode (201). AxeControl excludes them (`NEVER_WALKED`, and 201 is not in the
   plan).
4. **Label lists of typecode class 2.** `label_signal` in `src/device/walk.rs` accepts classes
   1, 10, 11 and 12. The cache shows 21 parameters of class 2 with a label table and labels,
   all Global CC pick lists. The comment in `catalog_from_walk` says the unit lists no labels
   for them. Inferred, not checked on the wire: the unit has the labels and the walk does not
   ask. No visible effect on 33.02, since the base lists are identical.
5. **Embedded overlay is stale above id 127**, as the README says. Now quantified: the first
   two rows of the table in 6.3, and CONTROLLERS 171–174 and DISTORT 130, which are gone on
   the unit.
6. **Typecode changes are not carried by the overlay**: MULTIPLEXER 2 stays 385.
7. **Tremolo 15** differs between the walk and the cache (6.2). Cause unknown; a definition
   may depend on the block's current type.
8. **`report-33.02.md` lists Global ids 0, 65, 74–79, 98, 101 as new on the device.** They are
   absent from the editor's list for 33.02, so they are not evidence of a firmware change.
9. **Switch labels cost queries.** The walk reads the labels of 143 switch parameters that the
   editor does not store.
10. **`is_no_payload` tests the wrong byte.** It checks `inner[6]` for 1 or 3; the status is at
    `inner[11]`. Harmless, because `c` is 0 in these replies.
11. **A write is not always answered with silence.** The comment on `Axe3Driver::send` says
    so, but the unit answers sub 0x27 (4.16) and sub 0x09 (4.15).
12. **The editor reads the grid with one 640-byte request** (4.9) and one block's values with
    one bulk read (4.14). AxeControl reads a 16-chunk dump (278 ms) for both. This is a
    possible simplification, not an error.

### 7.3 Corrections to earlier notes

- `tools/usb-capture/notes-init.yaml`, "cache check": the two reads at 0.3 s are value reads of
  ids that are not in the cache (4.6).
- Same file, "writes: none": see 4.15.
- `tools/usb-capture/decode.py`: sub 0x1A is a formatted value, not "param info"; sub 0x56 is
  not an enum list; sub 0x4B is a name table entry.
- Same file, sub 0x2E: the blob holds the preset name and the grid, not block names.

## 8. Open questions

1. The messages the editor uses to fetch the static definitions. A cold-start capture answers
   this.
2. How the editor obtains the label lists of class 2 and the factory cab tables.
3. The third header value (4) of the cache, the 5 unknown bytes of the firmware reply, and
   the fn 0x47 reply.
4. Descriptor bytes 50–55, the flags bits 0x01, 0x02, 0x08, 0x10, and the low 4 bits of the
   typecode.
5. Sub-actions 0x56, 0x58, 0x5A, 0x39 and the content of the sub 0x88 list.
6. Sections 4, 53, 59 and 60 of the cache.
7. Whether status 3 always marks the end of a table, or also a hole inside a sparse one.

Nothing was sent to the unit for this analysis.
