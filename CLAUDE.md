# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

AxeControl is a Rust/egui desktop editor for the Fractal Audio Axe-Fx III, a hand port of
upstream TypeScript projects (Axis UI, ForgeFX engine, forgefx-midi codec) into one binary
crate. It talks SysEx to the unit over USB MIDI.

## Commands

```sh
cargo run                                   # connects to the first Fractal MIDI port
cargo run --features devtools               # adds the eguidev automation surface
AXECONTROL_FAKE=tests/fixtures/axe3/gift-of-tone.syx cargo run   # fake unit, no hardware
cargo run --example probe [out.syx]         # read-only hardware check
cargo test                                  # all tests
cargo test walk_aborts_on_timeout           # one test by name
cargo test device::worker                   # one module
cargo clippy --all-targets --features devtools -- -D warnings
edev --config .edev-smoke.toml smoke        # smoketest/*.luau against the fake unit; needs X11 or Xwayland
```

`.edev.toml` starts the app against real hardware for the eguidev MCP; `.edev-smoke.toml`
starts it against the fake unit.

Upstream sources are not committed. `tools/fetch-upstream.sh` clones the pinned tags into
`upstream/` (gitignored). The README has the commands that regenerate the embedded catalog
and the 33.02 overlay from them.

## Safety rules for device traffic

The worst failure is a wrong write that silently corrupts a preset on the user's unit.

- Send a write only for an explicit user action. No speculative or repair writes.
- A param is writable only if `Catalog::is_writable` says so: its effect family is
  `Confidence::Verified`, or the user marked that param in the calibration file. The driver
  refuses others with `DriverError::NotWritable`.
- The definition walk (`device/walk.rs`) is read-only, aborts on the first unanswered or
  implausible reply, and never queries the blocks in `NEVER_WALKED`. A walk has frozen a
  unit upstream; keep these guards when touching it.
- Parsers in `codec/` take untrusted device bytes: they return `None` or `DecodeError`,
  never panic.

## Architecture

Two threads joined by std `mpsc` channels, no async runtime:

- **UI thread** (`ui/`): `AxeApp` drains `Event`s into `AppState` (`ui/state.rs`,
  `AppState::apply`) each frame and draws from it. User actions send `Command`s. Edits are
  applied locally first (`set_param_local` and friends).
- **Worker thread** (`device/worker.rs`): owns the `Axe3Driver`, handles `Command`s, emits
  `Event`s and calls the repaint callback after each one.

Layers below the worker:

- `device/driver.rs` — one request in flight over a `Link`. `link::request` drops frames
  already waiting, sends, then collects replies until a `done` predicate, a quiet gap or a
  timeout.
- `device/link.rs` — the `Link` trait (one whole SysEx frame per call). `MidirLink` is the
  real port; `FakeLink` (`device/fake.rs`) is either a scripted request/reply list for tests
  or a `.syx`-backed unit for `AXECONTROL_FAKE`.
- `codec/` — pure functions. `sysex` (envelope, checksum, septet packing) and `axe3`
  (message builders and parsers) for single frames; then the preset pipeline:
  `preset` (0x77/0x78/0x79 dump framing, Huffman, CRC) → `body` (scene names, 6×14 grid,
  block chain) → `block_params` (per-block values, raw to display). Only the amp block is
  decoded for all four channels; other blocks are decoded for channel A, and the UI shows
  them read-only when a scene uses another channel.

Facts about the unit that shape the worker:

- It sends no state broadcast after a host write. The worker re-reads the preset after
  bypass, channel and type writes, and once a run of param writes settles (`Timing::settle`).
  `Event::ParamAck` means "sent", not "confirmed".
- The worker polls tempo, scene and current preset every second; three poll timeouts in a
  row mean the unit is gone.
- Commands are not read while a preset dump is in progress.

### Catalog

`catalog.rs` holds the tables that give meaning to effect ids and param ids.

Vocabulary used across `codec/`, `device/` and `ui/`:

- **effect id** (`eid`): one block instance on the unit (58 = Amp 1, 59 = Amp 2, 66 = Reverb 1).
- **family**: the block type an effect id belongs to, with upstream's names: `DISTORT` is the
  amp, `FUZZ` is the drive. `Catalog::family_for_effect` maps an effect id to its family and
  instance number.
- **param id** (`pid`): index of a parameter inside a family. Ids from 0xFF00 up are name
  tables, not parameters.
- **raw and display values**: a parameter value on the wire and in a preset body is a `u16`
  from 0 to 65534. `codec/block_params.rs` converts it to and from the display value with the
  parameter's `RangeRow` (`raw_to_display`, `display_to_raw`).
- **display range**: the unit reports a definition's min and max unscaled (0.5 to 1.5); the
  catalog stores them times the parameter's scale (50 to 150 %).
- 41 families are `Verified` (writable), 6 are `Roster` (read-only until calibrated).

There are several catalog layers; use the right one:

- `axe3_base()` — the tables exported from upstream (firmware 32.6), embedded from
  `assets/axe3/*.json`. Upstream golden decodes in tests depend on this one.
- `axe3()` — base plus `assets/axe3/live/overlay-33.02.json`, read from the owner's unit.
  The overlay covers param ids up to 127 only; above that the data is still 32.6.
- `fallback_for(firmware)` — `axe3()` on 33.02, otherwise the base.
- `current()` — what the UI and driver read. The worker swaps it once a per-firmware walk
  cache is loaded or a walk finishes (`catalog_from_walk`).

A walk produces `WalkRecord`s (`device/walk.rs`) and `catalog_from_walk` turns them into a
catalog. The record's field names are upstream's and misleading: `WalkRecord::def` holds the
display scale, and `Def::scale` holds the default value.

`catalog_store.rs` reads and writes the walk cache and the `.failed` marker under
`$XDG_DATA_HOME/axecontrol/catalog/`. `calibration.rs` does the same for user-verified
params under `$XDG_CONFIG_HOME/axecontrol/`. Fake mode uses `Store::Off`: no cache, no walk.

## Conventions

- Module doc comments name the upstream file and version each module was ported from.
  Constants taken from upstream cite their source. Keep this when porting more.
- A comment starting `ponytail:` marks a deliberate shortcut and says when to upgrade it.
- Interactive widgets use the eguidev `dev_*` helpers with stable string ids
  (`"presets.row.0"`, `"walk.cancel"`). The Luau smoke scripts address widgets by these ids,
  so renaming one breaks `smoketest/`.
- Tests live in a `#[cfg(test)]` module at the end of each file, except
  `device/worker_tests.rs` and `device/walk_tests.rs`, which are attached with `#[path]`.
  Worker tests shrink `Timing` and use `Store::Dir` with a temp directory.
- Fixtures in `tests/fixtures/axe3/` are captures from real hardware or upstream goldens.
  The `probe` example writes to `target/` by default so it cannot overwrite them.

## Reference material

- `README.md` — hardware test status, firmware notes, cache and failure-marker behaviour.
- `docs/superpowers/specs/` and `plans/` — the original design and milestone plans. The
  code has moved on in places (for example `catalog` is one file, not a directory).
- `assets/protocol-analysis.md` — the protocol reference: field layout of each message kind
  seen on the wire, the format of the official editor's definitions cache
  (`assets/effectDefinitions_10_33p2.cache`), and a check of the walk and catalog against
  it, with the known gaps. Read it before changing `device/walk.rs` or `catalog.rs`.
- `assets/init.mon.yaml` — frame-by-frame log of the first 515 s of
  `assets/init.mon.pcap`, an Axe-Edit III session. Regenerate with
  `python3 tools/usb-capture/decode.py <capture.pcap> <out.yaml> [usb device] [notes.yaml]`
  (needs PyYAML). Some sub-action names in it are wrong; `protocol-analysis.md` section 7.3
  lists the corrections.
