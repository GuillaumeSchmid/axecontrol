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

Upstream's verified device is the FM3. Upstream Axe-Fx III support is beta. This
port has **not yet been tested on hardware**; the first hardware session is
pending. Until then everything is verified only against a recorded preset
(`tests/fixtures/axe3/gift-of-tone.syx`) and a fake unit.

Firmware: the parameter catalog baseline is 32.6; the owner's unit runs 33.01.
Params whose IDs may have shifted are read-only until you confirm them in the
SysEx capture panel; confirmations are stored in
`$XDG_CONFIG_HOME/axecontrol/axe3-calibration.json` (default
`~/.config/axecontrol/axe3-calibration.json`). An unparsable file is moved to
`axe3-calibration.json.bad`, replacing any earlier one (only the most recent
unreadable file is kept).

## Build and run

```sh
cargo run                         # connects to the first Fractal MIDI port
cargo run --features devtools     # adds the eguidev automation surface
AXECONTROL_FAKE=tests/fixtures/axe3/gift-of-tone.syx cargo run   # no hardware
cargo test
cargo clippy --all-targets --features devtools -- -D warnings
```

Smoke suite (fake unit, needs an X11 session or Xwayland):

```sh
edev --config .edev-smoke.toml smoke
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
