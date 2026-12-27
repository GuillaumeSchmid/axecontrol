# Footswitch protocol: how Axe-Edit III edits the foot controllers

Date: 2026-12-27. Unit: Axe-Fx III (model byte 0x10), firmware 33.02.

This document describes the USB messages that read and write footswitches (FC-6, FC-12):
where each setting lives, which values it takes, and in which order the editor sends them.
It completes section 4.21 of `protocol-analysis.md`, which knew only what three captures
showed.

Sources:

- `Axe-Edit III.exe`, file version 1.15.03, 64-bit, SHA-256 `f0784573…38e458b`, decompiled
  with kuna. Function addresses below refer to it (image base 0x140000000).
- The page layout XML embedded in that executable, for parameter names.
- The captures `nam`, `fcedit` and `colors` (`*.mon.pcapng`, 2026-12-06).
- `effectDefinitions_10_33p2.cache`, for ranges and labels.

Each statement carries a level of evidence:

- **Checked**: found in the code and confirmed by a capture or the cache.
- **Code**: read in the decompiled editor only. It says what the editor sends or expects; no
  capture shows the unit accepting it.
- **Seen**: read in a capture.
- **Inferred**: fits the data, not confirmed.

Nothing was sent to the unit for this work.

## 1. Main results

1. **There is no footswitch message.** Every footswitch setting is a parameter of an
   ordinary block, read and written with function 0x01. (Checked)
2. Three blocks hold them: **199** the nine layouts, **200** the per-preset switches and
   overrides, **1** (Global) the devices, options, default colours and Control Switch MIDI.
   (Checked)
3. The parameter map of blocks 199 and 200 is known, except the ids in 3.4. The maps end at 6516
   and 1524; the unit's descriptors (sub 0x01) report 6517 and 1525 parameters. (Checked)
4. A switch half (Tap or Hold) is **category, function, label mode, six parameters and a
   custom text**. Section 5 lists every function with its parameters.
5. Copy, paste, swap, clear, import and export are loops of single parameter reads and
   writes done by the editor. The unit has no command for them. (Code)
6. Block 200 belongs to the preset and is saved with it: the editor reminds the user to "save
   the preset after making any changes" to an override. (Code) Blocks 199 and 1 have no save
   step in the editor, so the unit presumably keeps them on its own. (Inferred)

## 2. Frame

Function 0x01 frame, as in `protocol-analysis.md` section 3.3 (encoder `sub_140430620`,
decoder `sub_140430340`):

```
F0 00 01 74 10 01  ss ss  bb bb  pp pp  cc cc cc cc cc  st 00  nn nn  [data]  xx F7
                   sub    block  param  c (32 bits)     status n bytes        checksum
```

- 14-bit fields are two septets, low first. `c` is five septets, low first.
- The checksum is the XOR of all bytes from F0 to the last one before it, AND 0x7F.
- Requests carry no data; `n` is 0. A reply with a status other than 0 is an error.
- Read requests need no value in `c`. The editor leaves the previous one there, and the unit
  ignores it. (Seen, 10,594 requests)

Sub-actions used for footswitches:

| Sub | Use | Request `c` | Reply |
|---|---|---|---|
| 0x01 | block descriptor | 0 | name, type and number of parameters |
| 0x09 | write one parameter | new value, f32 | `c` = position 0..1 in the range (f32), 32 bytes: the value as text |
| 0x0F | reset one parameter to its default | 0 | same as 0x09 (Code) |
| 0x1A | read as text | – | `c` = position 0..1, 32 bytes of text |
| 0x1B | read as a number | – | `c` = the value, 16 bits, two's complement; no data |
| 0x1F | label of an option | option index | the label |
| 0x84 | change counter of the block | 0 | `c` = counter |

A write takes the value itself: an option index, a number as displayed, or a character code.
`3.0` in a category parameter means Scene; `-1.0` in a step parameter means -1 (Code). A read with
0x1B returns the same value as an integer, so -1 reads as 0xFFFF. (Checked)

Over 13,996 requests to blocks 199 and 200, half were answered within 0.9 ms, 99 % within
1.4 ms, and the slowest took 8.2 ms. (Seen) The editor waits up to 3 s for a reply. (Code)

Examples from `fcedit.mon.pcapng`, layout 8 switch 7:

```
write tap category = 3 (Scene), block 199 param 90
> F0 00 01 74 10 01 09 00 47 01 5A 00 00 00 00 02 04 00 00 00 00 07 F7
< F0 00 01 74 10 01 09 00 47 01 5A 00 44 1D 31 73 03 00 00 20 00 29 58 6C 56 73 14 ...
                                      c = 0.2308 (3/13)          "Scene"
write ring colour = 2 (Orange), block 199 param 4708
> F0 00 01 74 10 01 09 00 47 01 64 24 00 00 00 00 04 00 00 00 00 1F F7
```

And from `nam.mon.pcapng`, the raw read of the category of layout 3 switch 1 (`c` is what the
editor had left there, see above) and its reply, 4 = Effect:

```
> F0 00 01 74 10 01 1B 00 47 01 18 00 00 00 00 7C 03 00 00 00 00 2E F7
< F0 00 01 74 10 01 1B 00 47 01 18 00 04 00 00 00 00 00 00 00 00 55 F7
```

## 3. Block 199: layouts

Layouts are numbered 0 – 8 here (8 = the Master Layout Menu), switches 0 – 11 (FC-12: 0 – 5
bottom row, 6 – 11 top row). Below,

```
i = layout x 12 + switch        0 – 107
```

### 3.1 Settings of a switch

| Setting | Tap | Hold | Evidence |
|---|---|---|---|
| Category (section 5) | 0 + i | 972 + i | Checked |
| Function in the category | 108 + i | 1080 + i | Checked |
| Mini-display label mode | 216 + i | 1188 + i | Checked |
| Parameters p = 0 – 5 | 324 + 6i + p | 1296 + 6i + p | Checked |
| Custom text, 11 characters k | 2241 + 11i + k | 3429 + 11i + k | Tap checked, Hold code |
| Layout link for FC f = 0 – 3 | 4730 + 108f + i | 5162 + 108f + i | Code |
| View link for FC f = 0 – 3 | 5653 + 108f + i | 6085 + 108f + i | Code |
| Ring colour (one per switch) | 4618 + i | – | Checked |

- **Label mode** is an index into the label list of the function. The last entry is always
  `Custom` (if the function has a choice at all) and shows the custom text.
- **Custom text** and layout names are written one character per parameter, always the whole
  field, padded with 0. Reading the first parameter with 0x1A returns the whole text.
- **Layout link**: pressing the switch also changes the layout on FC f + 1. 0 = no link,
  1 – 9 = layout.
- **View link**: the same for the view. 0 = no link, then the view number. The editor asks for
  firmware 12.06 or later and does not send these parameters otherwise.
- **Ring colour**: 0 Default, 1 Red, 2 Orange, 3 Yellow, 4 Green, 5 Blue, 6 Cyan, 7 Purple,
  8 White, 9 Pink, 10 Teal, 11 Yellow-Green, 12 Off. (Checked)

Colour the editor draws, first match wins (`FcSwitchEditor::vfunc_5`, `sub_1402e8bf0`; Code):

1. the colour of the per-preset switch, if the switch is overridden or is a Per-Preset
   placeholder;
2. the switch's own colour, if not Default;
3. the default colour of its Tap category (section 6.2);
4. Off for an unassigned switch.

### 3.2 Layouts and devices

| Param | Meaning | Evidence |
|---|---|---|
| 1944 + 32 x layout + k | layout name, 32 characters | Checked |
| 2237 – 2240 | current layout of FC 1 – 4, 1 – 9 (`FC_PARAM_CUR_LAYOUT_FCn`) | Checked |
| 5648 – 5651 | current view of FC 1 – 4, from 1 (`FC_PARAM_CUR_WINDOW_FCn`) | Checked |
| 5594 – 5597 | FC 1 – 4 firmware (`FC_VERSION_FCn`): 0 = not connected; else major = bits 8 – 13, minor = bits 0 – 7, bit 14 = beta | Code |
| 4726 – 4729 | number of switches of FC 1 – 4: 3, 6, 9 or 12 | Code |
| 5602 | layout whose texts 5603 – 5614 return, 0 – 8 | Checked |
| 5603 – 5614 | texts on the mini displays of the 12 switches of that layout (read only) | Checked |

`Checked` for 2237 – 2240 and 5648 – 5651 refers to id, name and range (cache). The captured
unit had no change of layout on them.

**Mini-display texts.** Write the layout to 5602, then read 5603 + switch with 0x1A. The
32-byte reply holds two texts of 11 bytes, NUL included: the Tap text at offset 0, the Hold
text at offset 11. The unit resolves them, so they show real preset and effect names:

```
"LOOPER\0\0\0\0\0" "Tuner\0..."             layout 1 switch 1
"Comp 1\0\0\0\0\0" "CMP1\x82[A]B\0..."      layout 8 switch 1: Hold is a channel toggle
```

Byte 0x82 is a glyph of the FC font. A reader must stop at the NUL and accept bytes above
0x7F. Bytes 22 – 31 were 0. (Seen)

**Show edits on.** The editor's "Show Edits On" buttons make connected controllers follow the
layout being edited: on each change it writes layout + 1 to 2237 – 2240 and view + 1 to
5648 – 5651 for the chosen units (`sub_1402e57d0`; Code). This changes what the player sees on
the floor at that moment.

### 3.3 EZ Mode

In EZ Mode the player selects the switch to edit by pressing it. The editor's button writes
2232 = 1 (on) or 0 (off), and closing the page writes 0 (`sub_1402ee800`,
`FcSwitchEditor::vfunc_47`; Code). While it is on, the editor polls:

| Param | Meaning |
|---|---|
| 2232 | EZ Mode: 1 on, 0 off |
| 2233 | FC on which a switch was pressed, 0 – 3 |
| 2234 | switch pressed, 0 – 11; 12 = none |
| 2236 | number of FCs, shown as "(FC# n of m)" |
| 4617 | layout of that FC, 0 – 8; 9 = none |
| 5652 | view of that FC, 0 – 1; 2 = none |

All are Code, except that 2232 reads 0 with EZ Mode off (Seen). No capture has it on.

### 3.4 Ids left

2235, 5598 – 5601 and 5615 – 5647 belong to the block but no code of the editor that could be
found uses them.

## 4. Block 200: per-preset switches

Each preset has 24 switches of its own, PP# 1 – 24 (n = 0 – 23). They act in two ways:

- **placeholder**: a layout switch has category 9 (Per-Preset), and its parameter 0 names the
  PP# (1 – 24). It does whatever the current preset defines for that PP#.
- **override**: the preset replaces an ordinary layout switch with one of its PP switches.

| Setting | Tap | Hold | Evidence |
|---|---|---|---|
| Category | 0 + n | 216 + n | Checked |
| Function | 24 + n | 240 + n | Checked |
| Label mode | 48 + n | 264 + n | Code |
| Parameters p = 0 – 5 | 72 + 6n + p | 288 + 6n + p | Code |
| Custom text, 11 characters k | 432 + 11n + k | 696 + 11n + k | Code |
| Layout link for FC f = 0 – 3 | 1093 + 24f + n | 1189 + 24f + n | Code |
| View link for FC f = 0 – 3 | 1333 + 24f + n | 1429 + 24f + n | Code |
| Ring colour | 1069 + n | – | Checked |

| Param | Meaning | Evidence |
|---|---|---|
| 960 + layout x 12 + switch | override of that layout switch: PP# − 1 (0 – 23), or -1 for none | -1 checked, others code |
| 1285 + 8 x cs + scene | state of Control Switch cs (0 – 5) when scene (0 – 7) loads: 0 ON, 1 OFF, 2 LAST (`PRESET_FC_SCENEs_CSc_MODE`) | Checked (cache) |
| 1068 | not identified | |

"Code" ids of this table that are first of their row (48, 264, 432, 696) were read by the
editor in `nam.mon.pcapng`; the preset had no switch defined, so they were 0 or empty.

The names 65520 – 65522 (`PRESET_FC_SCENE_CS_RESET`, `_ALL_ON`, `_ALL_OFF`) are buttons of the
editor, not parameters of the unit.

Two placeholder facts that are easy to mix up: the placeholder's parameter counts from 1, the
override's value counts from 0. (Checked in `nam` for the placeholder: layout 6 switches 1 – 12
hold 1 – 12.)

These writes change the edit buffer. They are lost unless the preset is stored. Global 6113
switches all overrides off.

## 5. Functions

The table is built into the editor (0x1409d0100, 14 categories). Category names equal the
unit's own list (sub 0x1F on params 0 and 972). Functions and parameters were checked against
the captures where the layouts used them: Bank Inc/Dec, Preset Select in Bank, Scene Select,
Effect Bypass, Chan Select and Chan Toggle, Utility Tuner, Tap Tempo and Reveal Hold, Layout
Select and Inc/Dec, the Looper functions, Per-Preset. The rest is Code.

How to read it: functions are numbered from 0 in the order given. A parameter is written as
its range or its options; **options written as words count from 0**, unless a number is given.
A default is the one stored in the table.

Common parameters:

- `wrap`: 0 Wrap, 1 No Wrap.
- `load` (what loading a bank loads): 0 None, 1 Current, 2 First.
- `2nd press`: 0 Off, 1 On; a second press goes back to the previous one.
- `lower`, `upper`: limits of an Inc/Dec. The default is the whole range.
- `step`: a signed number, never 0. Default +1.

| Cat | Category | Fn | Function | p0 | p1 | p2 | p3 | p4 |
|---|---|---|---|---|---|---|---|---|
| 0 | Unassigned | 0 | `--` | | | | | |
| 1 | Bank | 0 | Select | bank 0 – 51 | load | 2nd press | | |
| | | 1 | Toggle | bank 0 – 51 | bank 0 – 51 | load | | |
| | | 2 | Inc / Dec | step -10 – +10 | wrap | lower 0 – 51 | upper 0 – 51 | load |
| 2 | Preset | 0 | Select by # | preset 0 – 511 | 2nd press | | | |
| | | 1 | Select in Bank | position 1 – 12 | 2nd press | | | |
| | | 2 | Toggle by # | preset 0 – 511 | preset 0 – 511 | | | |
| | | 3 | Toggle in Bank | position 1 – 12 | position 1 – 12 | | | |
| | | 4 | Inc / Dec | step -10 – +10 | wrap | lower 0 – 511 | upper 0 – 511 | |
| 3 | Scene | 0 | Select | scene 1 – 8 | 2nd press | | | |
| | | 1 | Toggle | scene 1 – 8 | scene 1 – 8 | | | |
| | | 2 | Inc / Dec | step -4 – +4 | wrap | lower 1 – 8 | upper 1 – 8 | |
| 4 | Effect | 0 | Bypass | effect | | | | |
| | | 1 | Chan Select | effect | channel | Off, Smart Bypass, Previous Channel | | |
| | | 2 | Chan Toggle | effect | channel | channel | | |
| | | 3 | Chan Inc / Dec | effect | step -2 – +2 | wrap | lower | upper, default 3 (D) |
| 5 | Utility | 0 | Tuner | | | | | |
| | | 1 | Tap Tempo | | | | | |
| | | 2 | Amp Level+Save | Amp 1, Amp 2, both | level | | | |
| | | 3 | Reveal Hold | Momentary, Toggle | Off, On | | | |
| | | 4 | Scene Level+Save | Out 1, 2, 3, 4, All | level | | | |
| 6 | Layout | 0 | Select | layout 1 – 9 | view 1 – 2 | | | |
| | | 1 | Master Layout | view 1 – 2 | | | | |
| | | 2 | Inc / Dec | step -4 – +4 | wrap | lower 1 – 9 | upper 1 – 9 | view 1 – 2 |
| 7 | Control Switch | 0 | Momentary | CS 1 – 6 as 0 – 5 | | | | |
| | | 1 | Latching | CS 1 – 6 as 0 – 5 | | | | |
| 8 | Looper | 0 – 5 | Record, Play/Stop, Reverse, Once, Undo/Erase, Half Speed | | | | | |
| 9 | Per-Preset | 0 | Placeholder | PP# 1 – 24 | | | | |
| 10 | View | 0 | Select | view 1 – 2 | | | | |
| | | 1 | Inc / Dec | step -1, +1 | wrap | lower 1 – 2 | upper 1 – 2 | |
| 11 | Setlist | 0 | Select | setlist 1 – 4 | None, First | | | |
| | | 1 | Toggle | setlist 1 – 4 | setlist 1 – 4 | None, First | | |
| | | 2 | Inc / Dec | step -1, +1 | wrap | lower 1 – 4 | upper 1 – 4 | None, First |
| 12 | Song | 0 | Select in Set | song 1 – 32 | | | | |
| | | 1 | Toggle in Set | song 1 – 32 | song 1 – 32 | | | |
| | | 2 | Inc / Dec in Set | step -10 – +10 | wrap | lower 1 – 32 | upper 1 – 32 | |
| 13 | Song Section | 0 | Select | section 1 – 6 | | | | |
| | | 1 | Toggle | section 1 – 6 | section 1 – 6 | | | |
| | | 2 | Inc / Dec | step -1, +1 | wrap | lower 1 – 6 | upper 1 – 6 | |

- `level`: 0 -2 dB, 1 -1 dB, 2 +1 dB, 3 +2 dB, 4 0 dB.
- `channel`: 0 A, 1 B, 2 C, 3 D (the table goes on to E and F). In Chan Inc/Dec, `lower` is
  offered as A – E and `upper` as B – D.
- p5 exists on the wire for every switch, but no function uses it.
- Banks and presets count from 0 here. The unit's display offset setting is not applied.
- The unit can show a function's position but does not report how many functions a category
  has; the count must come from this table.

### 5.1 Label modes

Index for the label mode parameter. One line per distinct list.

| Functions | 0 | 1 | 2 | 3 | 4 | 5 | 6 |
|---|---|---|---|---|---|---|---|
| Bank Select | Number | Custom | | | | | |
| Bank Toggle | Both | Destination | Current | Custom | | | |
| Bank Inc/Dec | Action | Destination | Current | Custom | | | |
| Preset Select by #; Scene, Setlist, Song, Song Section, Layout Select | Name | Number | Custom | | | | |
| Preset Select in Bank | Name | P# | Number | Custom | | | |
| Preset Toggle by #; Scene, Setlist, Song, Song Section Toggle | Destination Name | Both # | Destination # | Current Name | Current # | Custom | |
| Preset Toggle in Bank | Destination Name | Both P# | Both # | Destination # | Current Name | Current # | Custom |
| Preset, Scene, Setlist, Song, Song Section Inc/Dec | Destination Name | Action | Destination # | Current Name | Current # | Custom | |
| Effect Bypass | Long Name | Short Name | Long Name +Channel | Short Name +Channel | Custom | | |
| Chan Select | Short Name +Channel | Long Name +Channel | Custom | | | | |
| Chan Toggle | Both Channels | Destination Channel | Current Channel | Custom | | | |
| Chan Inc/Dec | Action | Destination Channel | Current Channel | Custom | | | |
| Tap Tempo | Function | BPM | Custom | | | | |
| other Utility, Master Layout, Control Switch, Looper | Function | Custom | | | | | |
| Layout Inc/Dec | Action | Destination # | Destination Name | Custom | | | |
| View Select | Destination | Custom | | | | | |
| View Inc/Dec | Action | Destination # | Custom | | | | |
| Unassigned, Per-Preset | `--` | | | | | | |

### 5.2 Effect numbers

The `effect` parameter is an index into a list, **not an effect id**. The list depends on the
firmware (`FcSwitchEditor`, three tables). For major version 33 and later, 104 entries at
0x14155d7c0, written `index = effect id`:

| Block | index = effect id | Block | index = effect id |
|---|---|---|---|
| Amp 1 – 2 | 0 = 58, 1 = 59 | IR Player 1 – 2 | 48 = 195, 49 = 196 |
| Cab 1 – 2 | 2 = 62, 3 = 63 | Looper | 50 = 166 |
| Chorus 1 – 2 | 4 = 78, 5 = 79 | Megatap Delay 1 – 2 | 51 = 138, 52 = 139 |
| Compressor 1 – 4 | 6 = 46 … 9 = 49 | Mixer 1 – 4 | 53 = 126 … 56 = 129 |
| Control | 10 = 2 | Multiband Comp 1 – 2 | 57 = 154, 58 = 155 |
| Delay 1 – 4 | 11 = 70 … 14 = 73 | Multitap Delay 1 – 2 | 59 = 74, 60 = 75 |
| Drive 1 – 4 | 15 = 118 … 18 = 121 | Multiplexer 1 – 2 | 61 = 191, 62 = 192 |
| Dyn Dist 1 – 2 | 19 = 202, 20 = 203 | NAM Player 1 – 2 | 63 = 206, 64 = 207 |
| Enhancer 1 – 2 | 21 = 122, 22 = 123 | Output 1 – 4 | 65 = 42 … 68 = 45 |
| Return 1 – 2 | 23 = 186, 24 = 187 | Parametric EQ 1 – 4 | 69 = 54 … 72 = 57 |
| Send 1 – 2 | 25 = 182, 26 = 183 | Phaser 1 – 2 | 73 = 90, 74 = 91 |
| Filter 1 – 4 | 27 = 114 … 30 = 117 | Pitch 1 – 2 | 75 = 110, 76 = 111 |
| Flanger 1 – 2 | 31 = 82, 32 = 83 | Plex Delay 1 – 2 | 77 = 178, 78 = 179 |
| Formant 1 – 2 | 33 = 98, 34 = 99 | Realtime Analyzer | 79 = 174 |
| Gate/Expander 1 – 4 | 35 = 146 … 38 = 149 | Resonator 1 – 2 | 80 = 162, 81 = 163 |
| Graphic EQ 1 – 4 | 39 = 50 … 42 = 53 | Reverb 1 – 2 | 82 = 66, 83 = 67 |
| Input 1 – 5 | 43 = 37 … 47 = 41 | Ring Modulator | 84 = 150 |

| Block | index = effect id | Block | index = effect id |
|---|---|---|---|
| Rotary 1 – 2 | 85 = 86, 86 = 87 | Tremolo/Panner 1 – 2 | 93 = 106, 94 = 107 |
| Scene MIDI | 87 = 190 | Vocoder | 95 = 134 |
| Synth 1 – 2 | 88 = 130, 89 = 131 | Volume/Pan 1 – 4 | 96 = 102 … 99 = 105 |
| Ten-Tap Delay 1 – 2 | 90 = 158, 91 = 159 | Wah 1 – 2 | 100 = 94, 101 = 95 |
| Tone Match | 92 = 170 | Crossover 1 – 2 | 102 = 142, 103 = 143 |

Checked for 0, 4, 6, 11, 15, 31, 73, 77, 82, 85 and 93: the unit's own display text names the
same block in the captures.

Firmware 20 to 32 has the same list without the NAM Player (102 entries, 0x1415602b0): indexes
from 63 on are 2 lower. Before 20 the Dyn Dist entries are missing too (100 entries,
0x14155d960). So the same layout means different effects under different firmwares, and an
index must be read with the table of the running one. (Code)

## 6. Block 1: Global settings

### 6.1 Options and devices

Names from the editor's page XML, ranges and labels from the cache. (Checked)

| Param | Name | Values |
|---|---|---|
| 66 | Hold Function Timeout | 0 – 7 = 0.25 – 2.00 s, steps of 0.25 |
| 67 | Bank Size | 1 – 12 |
| 108, 109 | Preset Num, Scene Num on the main display | 0 OFF, 1 ON |
| 110, 111 | Ring intensity Bright, Dim | 25 – 100, 1 – 50 |
| 3598 – 3601 | type of FC 1 – 4 (`GLOBAL_FC_TYPE_PFCn`) | 1 = 6 switches, 2 = 12 |
| 3602 – 3605 | Startup Layout of FC 1 – 4 | 1 – 9 |
| 3606 – 3609 | Mirror FC, for FC 1 – 4 | 0 none, 1 – 3 = the other three FCs in order |
| 3610 – 3618 | `GLOBAL_FC_LAYOUT_SWITCHCFG`, one per layout (inferred) | 0 `--`, 1 = 6, 2 = 12 |
| 5995 | MLM Switch Combo | 0 ENABLED, 1 DISABLED |
| 6113 | Per-Preset Overrides | 0 ENABLED, 1 DISABLED |
| 7115 | Main LCD Message Hold | 1 – 5 s |
| 7498 | Hold Function Mode | 0 TIMEOUT, 1 SWITCH UP |
| 7499 | FC6 Layout Mode | 0 Normal (Sw. 1-6), 1 FC-12 Mode (Sw. 1-3/7-9) |
| 8460 | Invert Mini Displays | 0 OFF, 1 ON |
| 8462 | Bank Switch Limits | 0 ENABLED, 1 DISABLED |
| 8465 – 8468 | Startup View of FC 1 – 4 | 1 – 2 |

Three of them read backwards: 0 means enabled for 5995, 6113 and 8462.

Mirroring skips the FC itself: for FC 2 the values are `--`, FC #1, FC #3, FC #4. The manual
warns against circular mirrors (p. 7).

### 6.2 Default ring colours

The colour of a category while a switch's own colour is Default (`sub_1402e8bf0`). Same
numbers as in section 3.1. This answers the open question of `protocol-analysis.md` 4.21.

| Param | Category | Value in the captures |
|---|---|---|
| 6105 | Bank | 2 Orange |
| 6106 | Preset | 4 Green |
| 6107 | Scene | 1 Red |
| 6108 | Effect | 6 Cyan |
| 6109 | Utility | 5 Blue |
| 6110 | Layout | 3 Yellow |
| 6111 | Control Switch | 9 Pink |
| 7502 | View | 0 |
| 14645 | Setlist | 2 Orange |
| 14646 | Song | 4 Green |
| 14647 | Song Section | 1 Red |

The unit has no definition for these ids; the reads work. The assignment to categories is
Code, the values are Seen. The Looper has no parameter: the editor draws fixed colours, Record
Red, Play/Stop Green, Reverse Orange, Once Blue, Undo/Erase Purple, Half Speed Pink. (Code)

### 6.3 Control Switch MIDI

Each Control Switch (cs = 0 – 5) can send four MIDI messages (m = 0 – 3). With
j = 4 x cs + m (`sub_1402d42d0`; the first id of each row checked against the names):

| Param | Meaning | Values |
|---|---|---|
| 6979 + cs | `GLOBAL_CS1_ENABLE` … | 0 YES, 1 NO |
| 6985 | Control Switch shown in the editor's dialog | 0 – 5 |
| 6986 + j | command | 0 none, 1 CC, 2 PC |
| 7010 + j | MIDI channel | 1 – 16 |
| 7034 + j | CC number (`GLOBAL_CS_CC_NUM_BEGIN`) | 0 – 127 |
| 7058 + j | value when ON | 0 – 127, or none |
| 7082 + j | value when OFF | 0 – 127, or none |
| 7107 + cs | Exclusive (Control Switch Link) | 0 Not Exclusive, 1 Exclusive |

The editor shows any number, ON or OFF value above 127 as `--`, that is "none"
(`FcCsMidiDlg::vfunc_5`); the exact number it writes for it was not read. With PC it disables
the number field, so the program number is presumably the ON or OFF value. (Inferred) The
dialog's reset sends sub 0x0F to the enable
parameter and to all 20 fields of that switch. (Code)

## 7. Sequences

All (Code) unless noted. Every line is one request, answered before the next is sent. If one
fails, the editor stops there, which leaves the switch half written.

**Read a half** (`sub_14027af00`): category, function, label mode with 0x1B; the custom text
with one 0x1A; six parameters with 0x1B; for Tap, the ring colour; then for each FC the layout
link and, if supported, the view link.

**Write a half** (`sub_14027ab60`): the same fields in the same order with 0x09. That is 3
fields, 11 characters, 6 parameters, 1 colour (Tap only) and 4 or 8 links.

**Change one setting in the editor**: a single 0x09. (Checked)

**Clear a switch** (`sub_14027a6e0`):

1. 0x0F on the Tap category, function, label mode, 11 characters, 6 parameters;
2. 0x0F on the ring colour;
3. 0x0F on the same Hold fields;
4. 0x09 with -1 on the override in block 200;
5. 0x09 with 0 on the Tap and Hold links of FC 1 – 4.

**Swap two switches** (`sub_140279020`): read both, then write each to the other's place, with
the override. A drag onto a switch swaps; with Shift it copies.

**Copy or paste a layout** (`sub_140278810`, `sub_140278470`): the 32 characters of the name,
the 12 switches (Tap then Hold), then the 12 overrides.

**Rename a layout** (`sub_1402eebb0`): 32 writes, about 1.2 ms apart in the capture. (Checked)

**Keep a page up to date** (`sub_1402dd5e0`): poll sub 0x84 of blocks 1, 199 and 200, every
0.5 s in `colors`. (Checked) When the counter of 199 or 200 moves, write 5602 again and re-read
the visible parameters. (Code) Without a change, 5602 is written again about every 3.1 s. (Seen
in `fcedit`) A write to block 199 also moves the counter of block 1. (Seen)

### Example: make layout 2 switch 5 a scene toggle between 2 and 5

i = 1 x 12 + 4 = 16. These frames were built from the rules above, not captured; the builder
gives the captured frame for each of the 2,775 captured requests without a leftover `c`.

```
param 16  = 3   Tap category Scene     F0 00 01 74 10 01 09 00 47 01 10 00 00 00 00 02 04 00 00 00 00 4D F7
param 124 = 1   Tap function Toggle    F0 00 01 74 10 01 09 00 47 01 7C 00 00 00 00 7C 03 00 00 00 00 58 F7
param 420 = 2   p0, scene 2            F0 00 01 74 10 01 09 00 47 01 24 03 00 00 00 00 04 00 00 00 00 78 F7
param 421 = 5   p1, scene 5            F0 00 01 74 10 01 09 00 47 01 25 03 00 00 00 05 04 00 00 00 00 7C F7
param 232 = 1   label mode Both #      F0 00 01 74 10 01 09 00 47 01 68 01 00 00 00 7C 03 00 00 00 00 4D F7
```

Override the same switch with PP# 3 in the current preset, and remove the override:

```
block 200 param 976 = 2                F0 00 01 74 10 01 09 00 48 01 50 07 00 00 00 00 04 00 00 00 00 07 F7
block 200 param 976 = -1               F0 00 01 74 10 01 09 00 48 01 50 07 00 00 00 7C 0B 00 00 00 00 74 F7
```

## 8. Advice for a writer

- Write the function and its parameters whenever the category changes. What the unit does with
  the old values is unknown: in `fcedit` the editor wrote the category alone.
- Check values against section 5 before sending. The unit's answer to a value out of range
  was never captured.
- Keep 5602 for reading texts. Do not write 2237 – 2240, 5648 – 5651 or 2232 as a side effect:
  they change the behaviour of the controllers under the player's feet.
- Block 199 is not part of the preset, so reloading the preset does not undo a write. Read a switch before changing it if
  it must be restorable.
- Do not run the definition walk on blocks 199 and 200. The editor asks for definitions only
  at the ids listed in `protocol-analysis.md` 5.4.

## 9. Open points

1. No capture shows a Hold function or parameter being written, a block 200 write, a link, the
   0x0F reset, or EZ Mode. Capture these before relying on them.
2. Ids 2235, 5598 – 5601, 5615 – 5647 (block 199) and 1068 (block 200).
3. The exact value written for "none" in the Control Switch MIDI fields (above 127).
4. The unit's reply to an invalid value.
5. The function table has no reference in the decompiled code. It was matched to the
   Axe-Fx III by its ranges (104 effects, 512 presets, 9 layouts) and by the captures.
   Functions not listed as checked in section 5 rest on that match.
6. The editor's `.fclayout` files hold the same fields; their format was not studied.
