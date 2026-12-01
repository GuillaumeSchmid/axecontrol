# AxeControl

A Rust/egui desktop editor for the Fractal Audio Axe-Fx III, ported from
[Axis](https://github.com/sKuhLight/Axis) (UI) and
[ForgeFX](https://github.com/sKuhLight/ForgeFX) (engine) by sKuhLight. Milestone 1
covers connecting, reading the current preset, the routing grid, block parameters,
scenes, tempo and tuner.

**Disclaimer.** AxeControl is not affiliated with Fractal Audio Systems, Inc. It
sends MIDI/SysEx to your device; back up your presets and use it at your own risk.
See [DISCLAIMER.md](DISCLAIMER.md). Licence: MIT ([LICENSE](LICENSE)); upstream
attributions and the bundled forgefx-midi NOTICE are in [NOTICE](NOTICE).

## Hardware status

Upstream's verified device is the FM3; upstream Axe-Fx III support is beta.

- **Tested on the owner's Axe-Fx III (fw 33.01).** Checks 0-5 passed: launch and
  grid, block bypass, amp channel, scene, tempo and tap, tuner. The knob check
  found a bug (a pointer jump on the press frame was read as a drag and wrote Gain
  to max); it is fixed, and the per-frame drag is now clamped.
- **The unit sends no state broadcast after a host write**, so nothing confirms an
  edit by itself. The app re-reads the preset after bypass, channel and type
  writes, and once a run of param writes (a knob drag) ends. It also polls the
  current preset every second and re-reads when it changes on the unit.
- **Writability is per effect family.** 41 of 47 families are writable, based on
  upstream's verified effect-id bindings. Individual param IDs inside a family are
  not hardware-verified. Other families are read-only until you mark a param
  verified in the SysEx capture panel; confirmations are stored in
  `$XDG_CONFIG_HOME/axecontrol/axe3-calibration.json` (default
  `~/.config/axecontrol/axe3-calibration.json`). An unparsable file is moved to
  `axe3-calibration.json.bad`, replacing any earlier one (only the most recent
  unreadable file is kept).
- **Grid editing tested on the owner's unit (fw 33.02, 2026-12-01).** Move a block up
  or down, cable and uncable, place a block or shunt, remove: `cargo run --example
  grid_check` did each on preset 1 and checked the grid after each; the edit buffer ended
  byte-identical to its start. Edits change the edit buffer only and are followed by a
  preset re-read. Re-selecting the loaded preset does not discard edit-buffer changes.
- **The capture watch list sees the app's own writes** (the unit answers each
  param SET). Calibrating from knobs turned on the unit itself is untested.
- **Firmware:** upstream's parameter catalog is from 32.6. The app applies an overlay
  read from the owner's unit on 33.02 (new Filter/Phaser/Pitch params and types, DynaCab
  58 cabs, renamed reverb types, retired placeholder params), so its baseline is 33.2.
  Params above id 127 are still the 32.6 data. The app was tested on 33.01.
- Non-amp blocks decode channel A only: when a scene uses another channel, that
  block's params are shown read-only.

## Preset browser

The **Presets** button in the top bar opens a side panel listing the unit's stored
presets ("000 Name"), with a case-insensitive search. Clicking a row switches to that
preset (only while connected and no definition walk runs); empty slots are dimmed.
The names are read once per connection, after the first grid read, and again with
**Refresh**: one read-only query (fn 0x01 sub 0x2A) per slot, from 0 until the unit
answers a non-zero status. On the owner's unit (fw 33.02) the directory returns 512
names, and indexes 512 and above answer status 0x05; prev/next wrap at the directory
size once it is known. The fake unit serves a few captured names, `<EMPTY>` up to 511.

## Block editor

The block panel is laid out like Axe-Edit's editor. At the left: the block's name, its
channels, bypass and effect type, then the list of its pages. Beside it, the selected page:
its controls grouped under the editor's section titles, each knob under its value and over
its label, and the page's mixer strip (Mix, Level, Balance, ...) at the right. The pages
follow the block's type, so a spring reverb and a hall reverb list different pages.
Parameters the editor puts on no page are on a last page, **Other**. A block the editor has no
layout for shows all its parameters on one page.

On the grid, a block carries the colour of its kind of effect (gain, cab, delay and reverb,
modulation, dynamics, EQ and filter) and turns grey when bypassed.

| To | Do |
|---|---|
| Select a block | Click it, or move the selection with the arrow keys |
| Bypass or engage a block | Double-click it, or press Space for the selected block |
| Select a scene | Ctrl+1 ... Ctrl+8 (Cmd on macOS) |
| Open the tuner | Ctrl+T |
| Open the preset list | P |
| Turn a knob | Drag up or down; hold Shift for fine steps |
| Set a knob to a number | Click the value above it, type, press Enter. A number outside the range is ignored |
| Undo a knob | Double-click it: back to the value last read from the unit |
| Step through effect types | `<` and `>` beside the type list |

The shortcuts are off while a text field has the keyboard.

The page tables are embedded (`assets/axe3/layouts.json`). They are converted from the layout
XML found inside the Axe-Edit III executable (editor 1.15.04), with its firmware conditions
resolved for one firmware, 33.02:

```sh
python3 tools/editor-layout/convert.py [firmware]   # reads assets/extracts/axe-edit/*.xml
```

On another firmware the same pages are used; a parameter the unit lacks is simply not shown.

## Build and run

```sh
cargo run                         # connects to the first Fractal MIDI port
AXECONTROL_FAKE=tests/fixtures/axe3/gift-of-tone.syx cargo run   # no hardware
cargo run --example probe [out.syx]  # read-only hardware check; default out: target/probe-capture.syx
cargo test                        # includes the UI tests (egui_kittest, fake unit, headless)
cargo clippy --all-targets -- -D warnings
```

## Connecting

- Quit AxeEdit (and any other MIDI client) first; only one program can hold the
  Axe-Fx III's MIDI ports.
- On Linux, if the ports are not visible, add yourself to the `audio` group
  (`sudo usermod -aG audio $USER`, then log in again) so ALSA/udev grant access.

## Upstream references and catalog

Upstream sources are pinned and not committed:

```sh
tools/fetch-upstream.sh   # clones Axis, ForgeFX, forgefx-midi into upstream/ and runs npm ci
```

To regenerate the embedded catalog and golden decodes:

```sh
cd upstream/forgefx-midi && npx tsx ../../tools/export-catalog/export.ts
```

### Effect definitions per firmware

The first time the app connects to a firmware it has no cache for, it reads the
effect definitions from the unit (read-only queries, a few minutes). A banner at the
top shows the progress and has a Cancel button; the block panel and every write
control in the top bar and transport are read-only meanwhile. The result is cached in

```
$XDG_DATA_HOME/axecontrol/catalog/axe3-<major>.<minor:02>.json
```

(`~/.local/share/axecontrol/catalog/axe3-33.02.json` by default), and later
connections on that firmware read the cache and never walk again. Until a walk
completes, the app uses the embedded catalog (32.6 tables, plus the 33.02 overlay on
33.02). A cancelled walk, or one ended by a disconnect, writes nothing and is retried
on the next connect.

If the unit stops answering mid-walk (or answers implausibly), the walk stops, the
status bar says so, and a failure marker `axe3-<major>.<minor:02>.failed` (the error and
a unix time) is written next to where the cache would be. Power-cycle the unit if it
stays unresponsive. While the marker exists, connecting on that firmware does not walk
again: the app uses the embedded catalog and the status bar shows "Reading effect
definitions failed earlier on this firmware: <error>" with a **Read definitions**
button, which removes the marker and walks. A successful walk removes the marker too
(deleting it by hand works as well). To force a new walk, delete the cache file. Fake
mode (`AXECONTROL_FAKE`) never walks.

The TypeScript walk the embedded overlay was built with stays as a developer
reference (same read-only queries; quit any other MIDI client first):

```sh
cd upstream/forgefx-midi
npx tsx ../../tools/live-walk/walk.ts /dev/snd/midiC1D0 /tmp/walk 0 160
npx tsx ../../tools/live-walk/walk.ts /dev/snd/midiC1D0 /tmp/walk-hi 162,166,178,182,186,191
cd ../..
python3 tools/live-walk/correlate.py 33.02 assets/axe3/live /tmp/walk/records.json /tmp/walk-hi/records.json
python3 tools/live-walk/overlay.py assets/axe3/live/defs-33.02.json assets/axe3/live/overlay-33.02.json 33.2
```
