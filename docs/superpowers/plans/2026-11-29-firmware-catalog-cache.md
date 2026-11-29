# Firmware Catalog Cache Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The app reads the effect definitions from the connected Axe-Fx III itself, once per firmware version, including params above id 127. It stores the result as a cache file in the app's local data directory and builds its catalog from that cache. It reads the unit again only when the firmware changes.

**Architecture:**
- A Rust port of upstream forgefx-midi's read-only `liveWalk`, covering the query codec, reply decoding and walk rules, runs on the device worker thread over the existing `Link`.
- Walk records are saved per firmware under `$XDG_DATA_HOME/axecontrol/catalog/`.
- A pure function turns the 32.6 base catalog plus the walk records into the app's catalog, using the same rules as `tools/live-walk/overlay.py`.
- The catalog becomes swappable at runtime (`catalog::current()`).

**Tech Stack:** Rust 2024, the existing crate (midir link, worker, eframe 0.35). No new dependencies.

**Spec:** the owner's request (2026-11-29): "walk params above 127 too, store the catalog in a cache file related to firmware version. Update the catalog when the firmware is updated only. Store it in the regular app local directory." Context: `docs/superpowers/specs/2026-11-29-axe-fx-iii-rust-port-design.md`, `README.md` (Hardware status), and `tools/live-walk/` (the TypeScript tooling this replaces in-app).

## Global Constraints

- **Queries only.** Fn 0x01 subs 0x1c (definition), 0x1f (enum label), 0x00 (formatted value, for the unit) and fn 0x08 (firmware) are the only queries. The walk sends NO write.
- **Never query far past a table's end.** One query at block 0 param 1000 froze an FM3. Each block's highest id is:
  - a contiguous table longer than 128 slots: `min(size - 1 + 32, 255)`, with `size` as the known size, walked without the stop run;
  - a non-contiguous table: `min(lastLowContiguousId + 32, 255)`, where the low region ends at the first gap of more than 32 ids;
  - otherwise: 127.
  - Never query blocks 0, 190, 199 or 200. Ids at or above 0xFF00 are not param-addressable.
- **Blocks walked:**
  - 1..=160, the upstream hardware-verified range;
  - plus 162, 166, 178, 182, 186 and 191 (the Resonator, Looper, Plex, Send, Return and Multiplexer first instances);
  - not 170, 174 or 195 (action and roster blocks).
- **Pacing (ForgeFX production):** 3 ms between queries, 150 ms between blocks, 1000 ms query timeout.
- **Abort:** stop on the first query timeout, and send a fn 0x08 alive check after every block. A missed alive check aborts and tells the user the unit may need a power cycle.
- **Cache file:** `$XDG_DATA_HOME/axecontrol/catalog/axe3-<major>.<minor:02>.json`, falling back to `~/.local/share/...`, e.g. `axe3-33.02.json`. Write a temporary file, then rename it. A missing or unreadable file means "no cache".
- **When to walk:** the unit's firmware has no cache file. With a cache file, never walk.
- **Before a walk finishes:** the catalog is the base, plus the embedded 33.02 overlay when the firmware is 33.02. A cancelled or failed walk writes nothing and is retried on the next connect.
- **Decode goldens** keep using `catalog::axe3_base()`.
- **Upstream source paths** are relative to `upstream/` (pinned forgefx-midi v0.7.0): `forgefx-midi/src/cache/liveWalk.ts`, `forgefx-midi/src/cache/gen3WalkModel.ts`, `ForgeFX/server/src/services/deviceCache.ts` (`walkBlockLimits`, `extensionWalkLimits`, `lastLowContiguousId`).

## Review Focus

1. **A unit that stops answering mid-walk.** Abort, write nothing, keep the app usable on the fallback catalog, and show a clear message. Test: `walk_aborts_on_timeout_and_writes_nothing` (Task 3).
2. **The firmware changes between sessions.** A new firmware walks once. Reconnecting on the same firmware never walks. Test: `connect_walks_only_without_cache` (Task 3).
3. **A corrupt or truncated cache file.** Treat it as no cache and walk again. Never crash. Test: `corrupt_cache_is_ignored` (Task 2).
4. **Query ceilings.** No query above a block's ceiling, and none to the excluded blocks, ever, including with a malformed reply stream. Test: `plan_never_exceeds_ceilings` (Task 1).
5. **Writes during a walk.** The user's edits are not interleaved into a walk. Commands wait, and the panel is read-only with a banner. Test: `commands_wait_during_walk` (Task 3).

---

### Task 1: Rust live walk (codec, plan, driver)

**Files:**
- Create: `src/device/walk.rs`, with tests in a `walk_tests.rs` sibling if it grows large.
- Fixtures: `tests/fixtures/axe3/walk/{input-37,reverb-66,controllers-2-ext}.{frames.jsonl,records.json}`. These are a real walk of the owner's unit on 33.02 made by the TS tool, with every tx/rx frame of those blocks. `controllers-2-ext` was walked with bound 209 and known size 178.

**Port from:** `upstream/forgefx-midi/src/cache/liveWalk.ts`:
- the query builders (`buildQuery`, `buildDefQuery`, `buildEnumQuery`, `buildValueQuery`);
- `decodeReply`, `decodeSeptetStream`, and the definition record layout;
- the walk rules: block probe depth, stop run of 32, known-size suspension, pseudo definitions (endMarker, duplicateId, implausible / `isGarbageDefinition`), enum label walk gated by `GEN3_LABEL_TYPECODE_CLASSES` plus the label-table word, value/unit read, retries and drain, placeholders.

Read-only mode only. No FULL-mode sweep.

**Interfaces:**
- `#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)] pub struct WalkRecord { pub block: u16, pub id: u16, pub tc: u32, pub min: f32, pub max: f32, pub def: f32, pub step: f32, pub labels: Option<Vec<String>>, pub unit: Option<String> }`. `labels` is `Some` for enum records, matching the fixture's `kind == "enum"` / `values`.
- `pub struct WalkPlan { pub blocks: Vec<u16>, pub bound: BTreeMap<u16, u16>, pub known: BTreeMap<u16, u16> }`
- `pub fn axe3_plan(base: &Catalog) -> WalkPlan`. Applies the Global Constraints ceilings using the base catalog's per-family ids (ids < 0xFF00) mapped to blocks through `family_for_effect`. Expected: block 1 bound 165, block 2 bound 209 / known 178, block 58 bound 173 / known 142; blocks with no extended table bound 127.
- `pub struct WalkProgress { pub block: u16, pub index: usize, pub count: usize, pub records: usize }`
- `#[derive(thiserror::Error, Debug)] pub enum WalkError { Link(LinkError), Timeout { block: u16, param: u16 }, NotAlive { after_block: u16 }, Cancelled }`
- `pub fn walk(link: &mut dyn Link, plan: &WalkPlan, progress: &mut dyn FnMut(&WalkProgress), cancel: &AtomicBool) -> Result<Vec<WalkRecord>, WalkError>`. Takes a pacing struct (`WalkTiming { pace, block_pause, timeout }`, `Default` = 3 ms / 150 ms / 1000 ms). Tests pass zero pacing.

- [ ] **Step 1: Write the failing tests.**
  - `replay_input_37`, `replay_reverb_66`, `replay_controllers_2_extended`: a replay `Link` answers each tx in the fixture with its recorded rx. It panics on any tx that is not the next expected one, which proves query-for-query parity with upstream. The resulting `Vec<WalkRecord>` equals the fixture records (`f32` exact, labels and unit equal). Plan: block 37 bound 127; block 66 bound 127; block 2 bound 209 / known 178.
  - `plan_never_exceeds_ceilings`: for `axe3_plan(axe3_base())`, assert the values listed above, that blocks 0/170/174/190/195/199/200 are absent, and that the 162..191 list is present. With a link that answers every definition query with a valid-looking record forever, the walk of a block never queries above its bound.
  - `walk_aborts_on_timeout`: a link that goes silent mid-block gives `Err(Timeout{..})`.
  - `cancel_stops_between_queries`: cancelling stops the walk and returns `Err(Cancelled)`.
- [ ] **Step 2:** Run `cargo test device::walk`. Expected: FAIL.
- [ ] **Step 3:** Implement `src/device/walk.rs`. Register it in `src/device/mod.rs`.
- [ ] **Step 4:** Run `cargo test` and `cargo clippy --all-targets --features devtools -- -D warnings`. Expected: clean.
- [ ] **Step 5:** Commit `feat(device): read-only live definition walk (port of liveWalk)`.

### Task 2: Catalog from walk, per-firmware cache, swappable catalog

**Files:**
- Create: `src/catalog_store.rs`
- Modify: `src/catalog.rs`

**Interfaces:**
- `pub fn catalog_from_walk(base: &Catalog, firmware: (u8, u8), records: &[WalkRecord]) -> Catalog`. A port of `tools/live-walk/overlay.py` applied directly, with these differences:
  - all walked ids count, not only those up to 127;
  - families are mapped by `family_for_effect`, with blocks 3..=34 mapped to MOD; only each family's first walked instance is used;
  - `firmware_baseline = format!("{major}.{minor}")`.
  - It keeps the same rules: enums replaced by device labels (with enum ranges re-sized), new params added as `<FAM>_P<id>` with their unit, changed float ranges updated except for typecode 82, and typecode-0 placeholders dropped from ranges, params_by_family and params.
- `catalog.rs`:
  - `pub fn current() -> &'static Catalog`: a `RwLock<&'static Catalog>`, initially `base + embedded 33.02 overlay` (today's `axe3()`).
  - `pub fn set_current(c: &'static Catalog)`.
  - `pub fn fallback_for(firmware: (u8, u8)) -> &'static Catalog`: base plus the embedded overlay only when the firmware is (33, 2), else the base.
  - Keep `axe3_base()` (no longer test-only).
  - Replace every non-test `catalog::axe3()` use with `catalog::current()`.
  - Each built catalog is `Box::leak`ed. This happens once per firmware per run, which is acceptable; mark it with a `ponytail:` comment.
- `catalog_store.rs`:
  - `pub fn path_for(firmware: (u8, u8)) -> PathBuf`
  - `pub fn load(firmware) -> Option<Vec<WalkRecord>>`. A missing file, invalid JSON or a firmware mismatch inside the file gives `None` plus an `eprintln!` warning.
  - `pub fn save(firmware, records: &[WalkRecord]) -> io::Result<()>`. Writes a temporary file, then renames it.
  - The file is `{"model":16,"firmware":[33,2],"walked_at":<unix>,"records":[...]}`.
  - Use testable `load_from` / `save_to` variants that take a path.

- [ ] **Step 1: Write the failing tests.**
  - `catalog_from_walk_matches_overlay_for_33_02`: build from `assets/axe3/live/defs-33.02.json` converted to `WalkRecord`s. The test reads the JSON and maps it, so pid ≤ 127 only. Assert the reverb label, Phaser "FAS Vibe II", DynaCab 58, Filter pid 41 present, DISTORT 7 gone and baseline "33.2". This must agree with `fallback_for((33,2))` on every family's enum_overrides and ranges keys.
  - `extended_ids_become_params`: a synthetic record for block 2 id 170 that the base lacks becomes `CONTROLLERS_P170`.
  - `store_round_trip`, `corrupt_cache_is_ignored`, `firmware_mismatch_is_ignored`, each in a temp dir.
  - `current_swaps`: `set_current` changes what `current()` returns.
- [ ] **Step 2:** Run the tests. Expected: FAIL. Implement, then expect PASS. Run `cargo test` and clippy.
- [ ] **Step 3:** Commit `feat(catalog): per-firmware catalog cache built from a live walk`.

### Task 3: Walk on new firmware (worker + UI)

**Files:** Modify `src/device/worker.rs` (+ `worker_tests.rs`), `src/device/driver.rs`, `src/ui/{mod,state}.rs`, `README.md`.

**Interfaces:**
- `Axe3Driver::set_catalog(&mut self, cat: &'static Catalog)`, plus a way for the worker to run `walk::walk` over the driver's link (e.g. `Axe3Driver::link_mut()` or `walk_definitions(&mut self, ...)`), with the tap still seeing frames.
- Commands: `CancelWalk`.
- Events: `WalkProgress { index: usize, count: usize, records: usize }`, `CatalogReady { firmware: (u8, u8), walked: bool }`, `WalkFailed(String)`.
- Connect flow, after identify:
  - **cache exists:** build `catalog_from_walk`, `set_current`, then `driver.set_catalog`, and emit `CatalogReady{walked:false}`;
  - **no cache:** use `fallback_for(fw)`, emit `CatalogReady{walked:false}`, read the preset and grid as now, then run the walk.
  - During the walk, commands queue and run after it. Polls pause. `CancelWalk` is checked through the `AtomicBool` between queries.
  - **On success:** save, build, swap, emit `CatalogReady{walked:true}`, and re-read the grid so the panel uses the new catalog.
  - **On error or cancel:** emit `WalkFailed` with a message. For `NotAlive`/`Timeout` the message is "unit stopped answering; power-cycle it if it stays unresponsive". Keep the fallback and write nothing.
- UI: a banner at the top while walking reads "Reading effect definitions from the unit (firmware 33.02), block i/n …", with a `walk.cancel` button. The block panel is read-only while walking. `WalkFailed` goes to the status bar.
- README: replace the manual live-walk section with how the app does it now, keep the TS tool as a dev reference, and give the cache path.

- [ ] **Step 1: Write the failing tests** with FakeLink-based links:
  - `connect_walks_only_without_cache`: the store points at a temp dir. The first connect walks and writes the file. A second worker on the same firmware does not walk: no 0x1c queries are sent.
  - `walk_aborts_on_timeout_and_writes_nothing`
  - `commands_wait_during_walk`: a SetParam sent mid-walk reaches the link only after the walk ends.
  - `cancel_walk_keeps_fallback`
  - Make the store directory injectable for tests, e.g. through `Timing` or a worker config field.
- [ ] **Step 2:** Implement. Run `cargo test`, clippy, and the smoke suite (`env -u WAYLAND_DISPLAY WINIT_UNIX_BACKEND=x11 edev --config .edev-smoke.toml smoke`).
  - In fake mode, FakeLink answers no walk queries. The walk must then fail fast and quietly. Better: fake mode skips the walk entirely, keyed on the link kind or an `AXECONTROL_FAKE` flag passed into the worker config.
- [ ] **Step 3: Hardware check (controller, owner present).** Delete `~/.local/share/axecontrol/catalog/axe3-33.02.json` if present. Run the app, then check:
  - the banner progresses and the walk completes;
  - the file exists;
  - Controllers shows params above 127;
  - reconnecting does not walk again.
- [ ] **Step 4:** Commit `feat: read definitions from the unit once per firmware`.
