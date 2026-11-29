# AxeControl Milestone 1 (Axe-Fx III) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** One native Rust binary (egui) that connects to an Axe-Fx III over USB MIDI, shows the live routing grid, edits block params / bypass / channel / type, switches scenes and presets, shows tuner and tempo, and logs raw SysEx for calibration.

**Architecture:** Single crate. `codec` is pure (bytes in, structs out) and ported from forgefx-midi. `catalog` embeds JSON exported once from forgefx-midi. `device` owns a midir connection on its own thread and talks to the UI through `Command`/`Event` channels. `ui` is eframe immediate mode over a plain `AppState`.

**Tech Stack:** Rust 2024, eframe/egui 0.35 (pinned to match eguidev 0.1), eguidev 0.1 + eguidev_runtime 0.1 (feature `devtools`), midir 0.11, serde + serde_json, thiserror. Node 20 + tsx only for the one-time export script.

**Spec:** `docs/superpowers/specs/2026-11-29-axe-fx-iii-rust-port-design.md`

## Global Constraints

- Axe-Fx III model byte `0x10`; SysEx envelope `F0 00 01 74 <model> <fn> <payload…> <cs> F7`; checksum = XOR of every byte from `F0` through the last payload byte, `& 0x7F`.
- Grid is 6 rows × 14 cols.
- Catalog baseline firmware `32.6`; owner's unit runs `33.01`. Show both when they differ.
- Upstream pinned refs: Axis `v0.11.0-beta`, ForgeFX `v0.9.0-beta`, forgefx-midi `v0.7.0`. Port from these, nothing newer.
- egui/eframe exactly `0.35.x`. No async runtime. No HTTP server.
- Never send a write frame the user did not cause. Writes only for params where `Catalog::is_writable` is true; enforced in the driver, not only the UI.
- Every interactive widget uses an eguidev `dev_*` helper with a stable dotted id (`grid.cell.<row>.<col>`, `block.param.<effect_id>.<param_id>`, `scene.<n>`, `transport.tempo`, …).
- Keep upstream licence notices: Axis MIT, ForgeFX MIT, forgefx-midi Apache-2.0 (+ its NOTICE). Ship `DISCLAIMER.md` (not affiliated with Fractal Audio).
- Upstream source paths below are relative to `upstream/` (gitignored clone made by Task 1).

## Review Focus

1. **Port held by AxeEdit, or the unit unplugged mid-session.** Expect an `Event::Disconnected(reason)`, a visible "disconnected" state, no panic, and a working Reconnect. Test: Task 8 `worker_reports_disconnect_when_link_dies`.
2. **Preset dump arriving incomplete** (dropped `0x78` chunks are common on USB MIDI). Expect up to 3 retries and then `DriverError::IncompleteDump`, never a half-decoded grid. Test: Task 7 `grid_retries_incomplete_dump_then_errors`.
3. **Knob drag flooding SysEx.** Expect at most one set-param in flight and only the latest value per (effect, param) sent. Test: Task 8 `worker_coalesces_param_sets`.
4. **Edits made on the unit's front panel while the app is open.** Expect a state broadcast to trigger a re-read, so the UI is never silently stale. Test: Task 8 `worker_rereads_on_state_broadcast`.
5. **Write requested for an unverified param** (for example from a stale UI). Expect a refusal with `DriverError::NotWritable` and no frame sent. Test: Task 7 `set_param_refuses_unwritable`.

---

### Task 1: Scaffold, upstream reference, empty window

**Files:**
- Modify: `Cargo.toml`, `.gitignore` (add `/upstream`), `src/main.rs`
- Create: `tools/fetch-upstream.sh`, `src/ui/mod.rs`, `src/ui/theme.rs`, `assets/fonts/` (Hanken Grotesk + JetBrains Mono, OFL licences alongside), `LICENSE` (MIT), `NOTICE` (credits Axis, ForgeFX, forgefx-midi with their licences), `DISCLAIMER.md`

**Interfaces:**
- Produces: `ui::AxeApp: eframe::App`, `ui::theme::apply(ctx: &egui::Context)`, palette consts `ACCENT=#35c9d6`, `AMBER=#f5a623`, `CORAL=#d6543f`, the `devtools` cargo feature.

- [ ] **Step 1:** Write `tools/fetch-upstream.sh`. It clones the three repos at the pinned tags into `upstream/{Axis,ForgeFX,forgefx-midi}` (`git clone --depth 1 --branch <tag>`), skips any that already exist, then runs `npm ci` in `upstream/forgefx-midi`.
- [ ] **Step 2:** Run `bash tools/fetch-upstream.sh`. Expected: three directories, and `git -C upstream/forgefx-midi describe --tags` prints `v0.7.0`.
- [ ] **Step 3:** Set the dependencies in `Cargo.toml`: `eframe = "0.35"`, `egui = "0.35"`, `eguidev = "0.1"`, `eguidev_runtime = { version = "0.1", optional = true }`, `midir = "0.11"`, `serde = { version = "1", features = ["derive"] }`, `serde_json = "1"`, `thiserror = "2"`, and `[features] devtools = ["dep:eguidev_runtime"]`.
- [ ] **Step 4:** In `main.rs`, set up eframe with title "AxeControl". Call `eguidev_runtime::enable_background_launch_guard()` and `attach` under `#[cfg(feature = "devtools")]`. `AxeApp::update` wraps the frame in `eguidev::frame_scope(&self.devmcp, ui, "root", …)` and shows a status label `dev_label("status.connection", "Disconnected")`. `theme::apply` sets the dark visuals, accent colours and embedded fonts.
- [ ] **Step 5:** Verify `cargo build` and `cargo build --features devtools` both succeed. Then run `edev dump`; the expected widget tree contains `status.connection`.
- [ ] **Step 6:** Commit: `chore: scaffold eframe app with eguidev and upstream fetch script`.

### Task 2: SysEx primitives

**Files:** Create `src/codec/mod.rs`, `src/codec/sysex.rs` (tests in the same file, `#[cfg(test)]`).
Port from: `forgefx-midi/src/shared/{checksum,septet16,packValue,identify,firmware}.ts` and `src/gen3/axe-fx-iii/setParam.ts` (`pack5Septet32`, `encode5SeptetFloat32`).

**Interfaces:**
- Produces:
  - `checksum(bytes: &[u8]) -> u8`
  - `build(model: u8, func: u8, payload: &[u8]) -> Vec<u8>`
  - `struct Frame<'a> { model: u8, func: u8, payload: &'a [u8] }`
  - `parse(bytes: &[u8]) -> Option<Frame<'_>>` (`None` on a bad header, a missing `F7`, or a bad checksum)
  - `encode14(u16) -> [u8;2]`, `decode14(u8,u8) -> u16`
  - `pack_value16(u16) -> [u8;3]`, `unpack_value16(u8,u8,u8) -> u16`
  - `pack_septets(&[u8]) -> Vec<u8>`, `unpack_septets(&[u8], raw_len: usize) -> Vec<u8>` (upstream `packValue`/`unpackValue`), plus the `_chunked` variants
  - `pack_f32(f32) -> [u8;5]`, `unpack_f32(&[u8;5]) -> f32`
  - `build_identify_broadcast() -> Vec<u8>`, `parse_identify(&[u8]) -> Option<u8>` (model id)
  - `build_firmware_query(model: u8) -> Vec<u8>`, `parse_firmware(&[u8]) -> Option<(u8,u8)>`

- [ ] **Step 1: Write the failing tests.** `build_and_parse_round_trip` (`build(0x10,0x0c,&[0x7f])` parses back to the same model, func and payload, and its last byte is `0xF7`). `parse_rejects_bad_checksum`. `encode14_bounds` (`encode14(0x3fff) == [0x7f,0x7f]`). `pack_value16_round_trip` for 0, 1, 0x7f, 0x80, 0xffff. `septet_round_trip` for lengths 1..=20. `f32_round_trip` for `120.0` and `-44.819`. Then port every concrete byte vector found in `forgefx-midi/test/shared/*.test.ts` that covers these functions, one `#[test]` per upstream case, with the same name in snake_case.
- [ ] **Step 2:** Run `cargo test codec::sysex`. Expected: FAIL (unresolved items).
- [ ] **Step 3:** Implement the functions with the signatures above.
- [ ] **Step 4:** Run `cargo test codec::sysex`. Expected: PASS.
- [ ] **Step 5:** Commit: `feat(codec): SysEx envelope and septet packing`.

### Task 3: Axe-Fx III message builders and parsers

**Files:** Create `src/codec/axe3.rs`.
Port from: `forgefx-midi/src/gen3/axe-fx-iii/{setParam,telemetry,readPolls,gridLayout}.ts`; tests from `forgefx-midi/test/gen3/axe-fx-iii/{setparam,readpolls,gridlayout}.test.ts`.

**Interfaces:**
- Consumes: `sysex::{build, parse, Frame, pack_value16, pack_f32, …}`.
- Produces (all builders return `Vec<u8>`, all parsers take `&[u8]`):
  - `MODEL: u8 = 0x10`, and the `FN_*` / `SUB_*` consts named exactly as upstream in `SCREAMING_SNAKE`
  - Bypass: `build_get_bypass(eid: u16)`, `build_set_bypass(eid: u16, on: bool)`, `parse_bypass -> Option<(u16, bool)>`
  - Channel: `build_get_channel(eid)`, `build_set_channel(eid, ch: u8)`, `parse_channel -> Option<(u16, u8)>`
  - Scene: `build_get_scene()`, `build_set_scene(idx: u8)`, `parse_scene -> Option<u8>`, `build_query_scene_name(idx: Option<u8>)`, `parse_scene_name -> Option<(u8, String)>`, `build_set_scene_name(idx, &str)`
  - Patch: `build_query_patch_name()` (current), `parse_patch_name -> Option<(u16, String)>`, `build_switch_preset(n: u16)`, `build_set_preset_name(&str)`
  - Tempo: `build_get_tempo()`, `build_set_tempo(bpm: u16)`, `build_tempo_tap()`, `parse_tempo -> Option<u16>`
  - Tuner: `build_tuner_page_open()`, `build_tuner_page_close()`, `build_tuner_poll()`, `is_tuner_response`, `parse_tuner_hz -> f32`
  - Params: `build_set_param(eid: u16, pid: u16, value: u16)`, `build_set_param_continuous(eid, pid, value: f32)`, `build_get_param(eid, pid)`, `parse_get_param -> Option<(u16, u16, u16)>`, `build_set_type(eid, value: u16)`
  - Edit buffer: `build_request_edit_buffer_dump()`, `is_state_broadcast(&[u8]) -> bool` (upstream `isGen3BroadcastFrame`)
  - `parse_multipurpose -> Option<(u8 /*fn*/, u8 /*code*/)>`

- [ ] **Step 1: Write the failing tests.** Port each byte-exact case from the three upstream test files listed above, keeping their names in snake_case. They must include at least `set_bypass_frame_bytes`, `set_scene_frame_bytes`, `set_tempo_frame_bytes`, `get_param_round_trip` and `tuner_hz_parse`. Where an upstream test asserts bytes, assert the same `Vec<u8>` literal.
- [ ] **Step 2:** Run `cargo test codec::axe3`. Expected: FAIL.
- [ ] **Step 3:** Implement the functions. When upstream's `createModernFractalCodec` picks a code path by model, take only the `0x10` branch.
- [ ] **Step 4:** Run `cargo test codec::axe3`. Expected: PASS.
- [ ] **Step 5:** Commit: `feat(codec): Axe-Fx III builders and parsers`.

### Task 4: Catalog export and loader

**Files:**
- Create: `src/calibration.rs` (struct only: `#[derive(Default, Serialize, Deserialize)] pub struct Calibration { pub verified: BTreeSet<(String, u16)> }`; load/save come in Task 11), `tools/export-catalog/export.ts`, `assets/axe3/catalog.json`, `assets/axe3/block_param_model.json`, `tests/fixtures/axe3/gift-of-tone.syx` (copy of `forgefx-midi/test/gen3/axe-fx-iii/fixtures/devs-gift-of-tone.syx`), `tests/fixtures/axe3/gift-of-tone.body.json`, `tests/fixtures/axe3/gift-of-tone.params.json`, `src/catalog.rs`
- Modify: `.gitignore` is unchanged (the assets are committed)

**Interfaces:**
- Produces:
  - `enum Confidence { Verified, Roster }`
  - `struct EffectFamily { family: String, first_id: u16, instances: u8, name: String, confidence: Confidence }`
  - `struct ParamDef { family: String, param_id: u16, key: String, label: String, unit: String, display_min: Option<f64>, display_max: Option<f64>, enum_labels: Option<Vec<String>> }`
  - `struct BlockParamModel { tables: BlockParamTables, layout: BodyLayout }`, mirroring upstream `Gen3BlockParamTables` / `Gen3BodyLayout` field for field with `#[serde(rename_all = "camelCase")]`
  - `struct Catalog { firmware_baseline: String, families: Vec<EffectFamily>, params: Vec<ParamDef>, block_param_model: BlockParamModel }`
  - `catalog::axe3() -> &'static Catalog` (`OnceLock`, `include_bytes!`)
  - `Catalog::family_for_effect(eid: u16) -> Option<(&EffectFamily, u8 /*instance*/)>`
  - `Catalog::params_for(family: &str) -> impl Iterator<Item=&ParamDef>`
  - `Catalog::is_writable(eid: u16, pid: u16, overrides: &Calibration) -> bool`. True when the family's confidence is `Verified`, or when `overrides` marks `(family, pid)` verified. False for unknown ids.

- [ ] **Step 1:** Write `export.ts` (run with `npx tsx` from `upstream/forgefx-midi`). It writes:
  - `catalog.json` from `AXE3_CATALOG_BASELINE`, `AXE3_EFFECT_ID_TABLE`, and `PARAMS` joined with `resolveEnumValues(name)`
  - `block_param_model.json` = `gen3BlockParamModel(0x10)`
  - the two golden files, by running upstream `parsePresetDump → decodeRawPatch → decodeGen3Body` and `readBlockParamsForModel` on the fixture. Bytes go out as hex strings, and the output is sorted for stable diffs.
- [ ] **Step 2:** Run `npx tsx ../../tools/export-catalog/export.ts` inside `upstream/forgefx-midi`. Expected: all five files written. `gift-of-tone.params.json` should equal upstream `devs-gift-of-tone.params.expected.json` up to key order.
- [ ] **Step 3: Write the failing tests** in `src/catalog.rs`. `catalog_loads` (baseline `"32.6"`, `families.len() > 40`, `params.len() == 2216`). `family_for_effect_resolves_instances` (eid 37 gives `INPUT` instance 1, eid 58 gives the Amp family instance 1, eid 59 gives instance 2). `unknown_effect_not_writable` (`is_writable(0xffff, 0, &Default::default()) == false`).
- [ ] **Step 4:** Run `cargo test catalog`. Expected: FAIL, then implement, then PASS.
- [ ] **Step 5:** Commit: `feat(catalog): export Axe-Fx III tables and embed them`.

### Task 5: Preset dump and raw-patch decode

**Files:** Create `src/codec/preset.rs`.
Port from: `forgefx-midi/src/devices/gen3/presetDump.ts` (`parsePresetDump`, `extractPresetName`) and `presetHuffman.ts` (`decode3to16`, `huffmanUncompress`, `crc16ccitt`, `computeRawPatchCrc`, `isEmptyRawPatch`, `decodeRawPatch`).

**Interfaces:**
- Produces:
  - `struct PresetDump { model: u8, header_payload: Vec<u8>, chunks: Vec<Vec<u8>>, footer_payload: Vec<u8> }`
  - `parse_preset_dump(bytes: &[u8], model: u8) -> Result<PresetDump, DecodeError>` (`bytes` = the concatenated frames)
  - `preset_name(&PresetDump) -> String`
  - `struct RawPatch { crc_valid: bool, empty: bool, body: Vec<u8> }`
  - `decode_raw_patch(chunks: &[Vec<u8>]) -> Result<RawPatch, DecodeError>`
  - `#[derive(thiserror::Error)] enum DecodeError { NoHeader, NoChunks, NoFooter, BadLength(usize), WrongModel(u8), Huffman(String) }`, which lives in `codec/mod.rs` and is shared with Task 6

- [ ] **Step 1: Write the failing tests.**
  - `gift_of_tone_parses`: the fixture yields `model == 0x10`, `chunks.len()` equal to the number of `0x78` frames in the file, and `preset_name` equal to the name in `gift-of-tone.body.json`.
  - `gift_of_tone_crc_valid`: `crc_valid == true`, and the body is byte-equal to the hex in `gift-of-tone.body.json`.
  - `truncated_dump_errors`: the first half of the fixture gives `Err(DecodeError::NoFooter)`.
  - `empty_slot_is_empty`: all-zero chunks give `empty == true`, an empty body, and no panic.
- [ ] **Step 2:** Run `cargo test codec::preset`. Expected: FAIL.
- [ ] **Step 3:** Implement the functions. Port the Huffman decoder line for line; upstream is the spec here.
- [ ] **Step 4:** Run `cargo test codec::preset`. Expected: PASS.
- [ ] **Step 5:** Commit: `feat(codec): gen3 preset dump + Huffman/CRC decode`.

### Task 6: Body decode (grid, blocks, scenes) and block params

**Files:** Create `src/codec/body.rs` and `src/codec/block_params.rs`.
Port from: `forgefx-midi/src/devices/gen3/presetBody.ts` (Axe-Fx III profile only: `MODEL_AXE_FX_III`, 6×14) and `blockParams.ts` (`readBlockParamsForModel`).

**Interfaces:**
- Consumes: `catalog::{Catalog, BlockParamModel}`, `preset::RawPatch`.
- Produces:
  - `struct GridCell { effect_id: u16, row: u8, col: u8, route_flag: u16, name: String, from_rows: Vec<u8>, is_shunt: bool }`
  - `struct Block { block: String, effect_id: u16, type_id: Option<u32>, type_name: Option<String>, scene_channels: Vec<char>, scene_bypass: Vec<bool> }`
  - `struct PresetBody { scene_names: Vec<String>, grid: Vec<GridCell>, blocks: Vec<Block> }`
  - `decode_body(body: &[u8], cat: &Catalog) -> Result<PresetBody, DecodeError>`
  - `struct DecodedParam { param_id: u16, name: String, label: String, kind: Option<String>, raw: u16, value: Option<f64>, unit: Option<String>, enum_label: Option<String> }`
  - `struct DecodedBlock { effect_id: u16, family: String, slug: String, instance: u8, channel: Option<u8>, type_name: Option<String>, params: Vec<DecodedParam> }`
  - `read_block_params(body: &[u8], placed: &BTreeSet<u16>, cat: &Catalog) -> Vec<DecodedBlock>`

- [ ] **Step 1: Write the failing tests.**
  - `gift_of_tone_grid_matches_golden`: the cells (effect_id, row, col, route_flag, name, from_rows, is_shunt) equal `gift-of-tone.body.json.grid`, compared in order.
  - `gift_of_tone_scene_names_match_golden`.
  - `gift_of_tone_params_match_golden`: for each block and param, `raw` matches exactly, `value` is within 1e-12 relative of the golden (upstream's `goldenCompare.ts` rule), and `enum_label` and `type_name` match exactly.
  - `gift_of_tone_models`: the amp type name is `"Herbie CH3"`, the drive is `"T808 OD"` and the delay is `"Stereo BBD"`, as upstream's cross-device test asserts.
- [ ] **Step 2:** Run `cargo test codec::body codec::block_params`. Expected: FAIL.
- [ ] **Step 3:** Implement `decode_body` and `read_block_params`.
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5:** Commit: `feat(codec): Axe-Fx III body and block-param decode`.

### Task 7: MIDI link and driver

**Files:** Create `src/device/mod.rs`, `src/device/link.rs`, `src/device/fake.rs` and `src/device/driver.rs`.
Port from: `ForgeFX/server/src/transport/{midi,requestQueue}.ts` and `ForgeFX/server/src/drivers/gen3.ts` (`presetRef`, `grid`/`#dumpFrames`, `blockParams`, `setParam`, `setType`, `setBypass`, `setChannel`, `getTempo`/`setTempo`/`tapTempo`, `getScene`/`setScene`/`setSceneName`, `selectPreset`, `setPresetName`). Port the timeouts as they are (USB values: 1200 ms query, 5000 ms dump, 180 ms quiet gap).

**Interfaces:**
- Produces:
  - `trait Link: Send { fn send(&mut self, frame: &[u8]) -> Result<(), LinkError>; fn recv(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, LinkError>; }`. There are two implementations: `MidirLink` and `FakeLink` in `src/device/fake.rs` (not `cfg(test)`: Task 9 uses it at runtime). `FakeLink::scripted(Vec<(Vec<u8>, Vec<Vec<u8>>)>)` maps request bytes to replies for tests; `FakeLink::from_preset_file(path)` answers identify/firmware/patch-name/scene/tempo and edit-buffer dumps from a .syx and acks writes; `FakeLink::sent() -> Vec<Vec<u8>>`.
  - `MidirLink::open_auto() -> Result<(MidirLink, String /*port name*/), LinkError>`. It matches `/fractal|axe[ -]?fx/i` on both input and output. midir's callback pushes into an `mpsc::Receiver<Vec<u8>>`.
  - `struct Request<'a> { frame: &'a [u8], timeout: Duration, quiet: Option<Duration>, done: &'a dyn Fn(&[Vec<u8>]) -> bool }`
  - `fn request(link: &mut dyn Link, r: Request, tap: &mut dyn FnMut(Dir, &[u8])) -> Result<Vec<Vec<u8>>, LinkError>`. `tap` sees every TX/RX frame (for capture), with `enum Dir { Tx, Rx }`.
  - `struct Axe3Driver { link: Box<dyn Link>, cat: &'static Catalog, calibration: Calibration }` with these methods, all returning `Result<_, DriverError>`: `identify() -> (u8, (u8,u8))` (model, firmware), `preset_ref() -> (u16, String)`, `grid() -> (PresetBody, Vec<DecodedBlock>)` (edit-buffer dump, decoded), `set_param(eid, pid, value: u16)`, `set_type(eid, value)`, `set_bypass(eid, bool)`, `set_channel(eid, u8)`, `get_scene() -> u8`, `set_scene(u8)`, `set_scene_name(u8, &str)`, `select_preset(u16)`, `set_preset_name(&str)`, `get_tempo() -> u16`, `set_tempo(u16)`, `tap_tempo()`, `tuner_on(bool)`, `tuner_hz() -> f32`
  - `enum DriverError { Link(LinkError), Timeout(&'static str), IncompleteDump, Decode(DecodeError), NotWritable { eid: u16, pid: u16 }, WrongDevice(u8) }`

- [ ] **Step 1: Write the failing tests** with `FakeLink`:
  - `identify_reads_model_and_firmware`: scripted replies give `(0x10, (33, 1))`.
  - `grid_decodes_fixture`: the edit-buffer dump request is answered with the fixture frames, and the grid equals Task 6's golden.
  - `grid_retries_incomplete_dump_then_errors`: three replies with no `0x78` frames give `Err(IncompleteDump)` and exactly 3 dump requests sent.
  - `grid_retry_succeeds_second_time`.
  - `set_param_refuses_unwritable`: a `Roster` family gives `Err(NotWritable)` and `FakeLink` records zero sent frames.
  - `set_bypass_sends_expected_frame`.
  - `request_times_out`: no reply gives `Err(Timeout)` within timeout + 50 ms.
- [ ] **Step 2:** Run `cargo test device::driver`. Expected: FAIL.
- [ ] **Step 3:** Implement the link, `request` and `Axe3Driver`.
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5: Hardware check.** With the Axe-Fx III connected and AxeEdit closed, run `cargo run --example probe`; the `examples/probe.rs` file calls `identify`, `preset_ref` and `grid` and prints them. Expected: model `0x10`, firmware `33.1` (or however the unit reports 33.01), the current preset name, and a grid whose block names match the unit's screen. Save the raw frames to `tests/fixtures/axe3/live-*.syx` as a new fixture.
- [ ] **Step 6:** Commit: `feat(device): midir link and Axe-Fx III driver`.

### Task 8: Device worker thread

**Files:** Create `src/device/worker.rs`.

**Interfaces:**
- Consumes: `Axe3Driver`, `Link`.
- Produces:
  - `enum Command { Connect, Disconnect, Refresh, SetParam{eid,pid,value:u16}, SetType{eid,value:u16}, SetBypass{eid,on:bool}, SetChannel{eid,ch:u8}, SetScene(u8), SetSceneName(u8,String), SelectPreset(u16), SetPresetName(String), SetTempo(u16), TapTempo, Tuner(bool), Capture(bool) }`
  - `enum Event { Connected{port:String, model:u8, firmware:(u8,u8)}, Disconnected(String), Preset{number:u16, name:String}, Grid{body:PresetBody, blocks:Vec<DecodedBlock>}, Scene(u8), Tempo(u16), TunerHz(f32), ParamAck{eid,pid,value:u16}, Error(String), Frame{dir:Dir, at:Instant, bytes:Vec<u8>} }`
  - `spawn(make_link: Box<dyn Fn() -> Result<Box<dyn Link>, LinkError> + Send>, repaint: Box<dyn Fn() + Send>) -> (Sender<Command>, Receiver<Event>)`
- Loop behaviour (a builder's call): drain all pending commands. Coalesce `SetParam` by `(eid,pid)`, keeping the last one, and send in order of arrival. When idle, poll the tuner at 20 Hz while it is on, and the tempo and scene every 1 s. Any received frame where `is_state_broadcast` is true triggers `Refresh`. Emit `Frame` events only while capture is on. Call `repaint()` after every emitted event.

- [ ] **Step 1: Write the failing tests:**
  - `worker_connects_and_emits_grid`: `Connect` gives `Connected`, then `Preset`, then `Grid`, using `FakeLink`.
  - `worker_coalesces_param_sets`: 50 `SetParam` commands for the same `(eid,pid)` queued before the worker wakes produce exactly 1 frame on the link, carrying the last value.
  - `worker_rereads_on_state_broadcast`: an unsolicited broadcast frame leads to a new `Grid` event.
  - `worker_reports_disconnect_when_link_dies`: `recv` returning `Err` gives `Disconnected`, and a later `Connect` reconnects.
- [ ] **Step 2:** Run `cargo test device::worker`. Expected: FAIL. Then implement, and expect PASS.
- [ ] **Step 3:** Commit: `feat(device): worker thread with command coalescing and broadcasts`.

### Task 9: App state, connection bar and routing grid view

**Files:** Create `src/ui/state.rs`, `src/ui/topbar.rs` and `src/ui/grid.rs`. Modify `src/ui/mod.rs`.
Visual reference: `upstream/Axis/src/lib/SignalGrid.svelte`, `TopBar.svelte` and `StatusBar.svelte`.

**Interfaces:**
- Produces:
  - `struct AppState { connection: ConnState, preset: Option<(u16,String)>, body: Option<PresetBody>, blocks: Vec<DecodedBlock>, scene: u8, tempo: u16, tuner_hz: Option<f32>, selected: Option<u16 /*eid*/>, frames: VecDeque<(Dir, Instant, Vec<u8>)> /*cap 5000*/ , last_error: Option<String> }`
  - `AppState::apply(&mut self, ev: Event)`
  - `ConnState { Disconnected(String), Connecting, Connected{port, model, firmware} }`
  - `grid::show(ui, &AppState) -> Option<u16>` (the clicked eid)
- Top bar: Connect/Reconnect button (`topbar.connect`), the port name, the firmware, and an amber badge `catalog 32.6` when the firmware differs. Preset number and name, editable (`topbar.preset_name`), with prev/next buttons (`topbar.preset_prev`/`next`).
- Grid: 6×14 cells (`grid.cell.<r>.<c>`). Each block shows its name, with a coral tint when the current scene bypasses it and a channel letter badge. Cables are drawn with `Painter::line_segment` from each `from_rows` source to the cell. Shunts are drawn as a thin line. Clicking a cell selects its effect.

- [ ] **Step 1: Write the failing tests:** `apply_grid_event_sets_body`, `apply_disconnect_clears_connection_but_keeps_last_grid`, and `frames_ring_buffer_caps_at_5000`. These are `AppState` unit tests.
- [ ] **Step 2:** Run `cargo test ui::state`. Expected: FAIL. Then implement, and expect PASS.
- [ ] **Step 3:** Implement `topbar` and `grid`, and wire `AxeApp` to drain `Receiver<Event>` each frame.
- [ ] **Step 4: Verify through the eguidev MCP.** Run the app with `devtools` and a `FakeLink` fixture mode: the env var `AXECONTROL_FAKE=tests/fixtures/axe3/gift-of-tone.syx` makes `make_link` return a `FakeLink` that answers dumps from that file. Take a screenshot. Expected: 14 columns, the golden block names in their golden cells, and visible cables. Then click `grid.cell.<r>.<c>` for the amp cell; `selected` should become the amp's eid.
- [ ] **Step 5:** Commit: `feat(ui): top bar and routing grid`.

### Task 10: Block panel, scenes, tempo and tuner

**Files:** Create `src/ui/block.rs`, `src/ui/widgets.rs` (a knob widget) and `src/ui/transport.rs`.
Visual reference: `upstream/Axis/src/lib/{BlockEditor,Knob,Toggle,TunerOverlay}.svelte`.

**Interfaces:**
- Consumes: `AppState`, `Sender<Command>`, `Catalog::is_writable`.
- Produces:
  - `widgets::knob(ui, id: &str, value: &mut f64, min: f64, max: f64, unit: &str, enabled: bool) -> egui::Response`. Vertical drag; shift for fine control; double-click resets to the stored value.
  - `block::show(ui, &AppState, &Catalog, &Calibration, &Sender<Command>)`
  - `transport::show(ui, &AppState, &Sender<Command>)`
- Block panel for the selected eid: a header with the family name and instance, a bypass toggle (`block.bypass`), channel buttons A–D (`block.channel.<A..D>`), and a type combobox (`block.type`). Below that, a param grid. Floats use `knob`. Enums use a `ComboBox` built from `enum_label` choices. Two-value enums use a toggle. A param that is not writable is drawn disabled, with a hover note "unverified on Axe-Fx III: calibrate in Capture". The value sent is converted from display units to the raw u16 using the range row's taper. Port `Gen3TaperRow` conversion from `blockParams.ts` into `codec::block_params::display_to_raw(row, display) -> u16` and `raw_to_display(row, raw) -> f64`, with the test `taper_round_trip_gift_of_tone_params` (for every golden float param, `raw_to_display(raw)` equals the golden value and `display_to_raw(golden value)` equals the golden raw, within ±1).
- Transport: 8 scene buttons (`scene.<0..7>`) labelled with the scene names, where double-clicking one renames it. Tempo `DragValue` (`transport.tempo`, 24–250) plus `transport.tap`. A tuner toggle (`transport.tuner`) that opens an overlay showing note, cents and Hz.

- [ ] **Step 1: Write the failing test** `taper_round_trip_gift_of_tone_params`.
- [ ] **Step 2:** Run it. Expected: FAIL. Then implement the taper, and expect PASS.
- [ ] **Step 3:** Implement `knob`, `block::show` and `transport::show`.
- [ ] **Step 4: Verify through the eguidev MCP** in fake mode. Select the amp; the knobs should show the golden values. A disabled param shows the hover note. Clicking `scene.2` sends `Command::SetScene(2)`; check that the capture log in fake mode records the frame.
- [ ] **Step 5: Hardware check** on the Axe-Fx III. Toggle bypass on a block, change the channel, switch scenes, set the tempo to 100 and tap, open the tuner and play a string. Each should match the unit's screen. Turn one writable knob in the app and confirm the unit follows. Turn it on the unit and confirm the app follows (through a broadcast re-read).
- [ ] **Step 6:** Commit: `feat(ui): block param panel, scenes, tempo, tuner`.

### Task 11: Capture panel and calibration overrides

**Files:** Modify `src/calibration.rs`; create `src/ui/capture.rs`.

**Interfaces:**
- Consumes: `Calibration` struct from Task 4.
- Produces:
  - `Calibration::load() -> Calibration` reads `$XDG_CONFIG_HOME/axecontrol/axe3-calibration.json` (falling back to `~/.config/...`). A missing or invalid file gives an empty set, plus a logged warning.
  - `Calibration::save(&self) -> io::Result<()>` writes to a temporary file and then renames it.
  - `capture::show(ui, &mut AppState, &mut Calibration, &Catalog, &Sender<Command>)`
- Panel contents (a toggleable side panel, `capture.toggle`): a Record toggle that sends `Command::Capture`. A table with time, TX/RX, fn byte, and hex. Fn checkboxes as a filter. A "Save .syx" button that writes the shown frames to a file chosen in a path text field. No new dependency; the default path is `~/axecontrol-capture-<unix>.syx`.
- "Watch" helper: for RX frames of set-param echoes (decoded with `parse_get_param` / the upstream `parseGen3SetValueEcho` port), show eid → family, pid → catalog key and label. Offer a "Mark verified" button (`capture.verify.<eid>.<pid>`) that adds `(family, pid)` to `Calibration` and saves it.

- [ ] **Step 1: Write the failing tests:** `calibration_round_trip` (save to a temp dir, then load, gives equal sets), `calibration_missing_file_is_empty`, and `override_makes_roster_param_writable` (`is_writable` for a roster-family param is false, and becomes true after adding the override).
- [ ] **Step 2:** Run `cargo test calibration`. Expected: FAIL. Then implement, and expect PASS.
- [ ] **Step 3:** Implement the capture panel.
- [ ] **Step 4: Hardware check.** With recording on, turn a knob of a `Roster`-family block on the unit. The echo row should appear with its family and param resolved. Click Mark verified; the knob in the block panel becomes enabled, and editing it from the app moves the unit.
- [ ] **Step 5:** Commit: `feat: SysEx capture panel and calibration overrides`.

### Task 12: Milestone smoke suite and README

**Files:** Create `smoketest/` (eguidev Luau scripts) and `README.md`. Modify `.edev.toml` (add `[smoke] suite_dir = "smoketest"`, and set `AXECONTROL_FAKE` in the app command env, using `env` as `command[0]` if needed).

- [ ] **Step 1:** Write the smoke scripts:
  - `boot.luau`: `status.connection` exists.
  - `grid.luau`: in fake mode, the 14 columns render and the amp cell is present.
  - `select_block.luau`: click the amp cell and check that `block.param.*` widgets appear.
  - `scenes.luau`: click `scene.3` and check that the frame is logged.
- [ ] **Step 2:** Run `edev smoke`. Expected: all pass, with no `id_clash` warnings.
- [ ] **Step 3:** Write the README: what it is, the disclaimer, the build commands (`cargo run`, `--features devtools`), `tools/fetch-upstream.sh` plus the catalog re-export steps, the "quit AxeEdit first" note, and the Linux udev/ALSA note (the user needs `audio` group access if the ports are not visible).
- [ ] **Step 4:** Run `cargo test && cargo clippy --all-targets --features devtools -- -D warnings`. Expected: clean.
- [ ] **Step 5:** Commit: `test: eguidev smoke suite; docs: README`.
