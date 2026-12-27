//! UI tests: the whole app against the fake unit (`FakeLink` on the gift-of-tone dump),
//! driven through AccessKit with egui_kittest. Widgets are found by their test ids
//! (`test_id.rs`). The worker runs on its own thread, so each check steps frames until
//! the expected state shows up or a timeout passes.

use super::*;
use egui::accesskit::Toggled;
use egui::{Key, Modifiers};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::{Harness, Node};

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/axe3/gift-of-tone.syx"
);
/// Wide enough for the top bar to stay on one row with the catalog badge: worker tests swap
/// the global catalog, the badge comes and goes, and a rewrap moves the grid under a click.
const SIZE: egui::Vec2 = egui::vec2(1600.0, 800.0);
/// The amp of the fixture's chain.
const AMP: &str = "grid.cell.1.5";

type App = Harness<'static, AxeApp>;

fn app() -> App {
    let link: MakeLink = Box::new(|| {
        FakeLink::from_preset_file(FIXTURE)
            .map(|l| Box::new(l) as Box<dyn Link>)
            .map_err(|e| LinkError::Midi(e.to_string()))
    });
    Harness::builder().with_size(SIZE).build_eframe(move |cc| {
        theme::apply(&cc.egui_ctx);
        AxeApp::with_link(
            &cc.egui_ctx,
            link,
            worker::Store::Off,
            Calibration::default(),
        )
    })
}

fn find<'a>(h: &'a App, id: &'a str) -> Option<Node<'a>> {
    h.query_by(move |n| n.author_id() == Some(id))
}

#[track_caller]
fn get<'a>(h: &'a App, id: &'a str) -> Node<'a> {
    find(h, id).unwrap_or_else(|| panic!("no widget {id}"))
}

/// Test ids starting with `prefix`, in tree order.
fn ids(h: &App, prefix: &str) -> Vec<String> {
    h.query_all_by(|n| n.author_id().is_some_and(|a| a.starts_with(prefix)))
        .filter_map(|n| n.accesskit_node().author_id().map(str::to_owned))
        .collect()
}

fn value(h: &App, id: &str) -> Option<String> {
    find(h, id).and_then(|n| n.value())
}

fn selected(h: &App, id: &str) -> bool {
    find(h, id).is_some_and(|n| n.accesskit_node().toggled() == Some(Toggled::True))
}

/// Steps frames (each runs the queued input) until `pred` holds.
#[track_caller]
fn wait(h: &mut App, what: &str, pred: impl Fn(&App) -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        h.step();
        if pred(h) {
            return;
        }
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Boots and waits for the fixture's grid.
fn loaded() -> App {
    let mut h = app();
    wait(&mut h, "the grid", |h| find(h, AMP).is_some());
    h
}

#[test]
fn boots_and_connects() {
    let mut h = app();
    wait(&mut h, "Connected", |h| {
        value(h, "status.connection").as_deref() == Some("Connected")
    });
}

/// Only occupied cells have ids; the chain spans the grid's 14 columns.
#[test]
fn grid_shows_the_presets_blocks() {
    let h = loaded();
    let cells = ids(&h, "grid.cell.");
    assert!(
        cells.len() >= 10,
        "expected the fixture's blocks: {cells:?}"
    );
    assert!(find(&h, "grid.cell.1.11").is_some(), "rightmost chain cell");
    assert!(
        find(&h, "grid.cell.1.14").is_none(),
        "cell beyond the 14 columns"
    );
}

/// The edit bar follows the selected cell: a block gets move, remove and cable controls,
/// an empty cell the add menu.
#[test]
fn grid_edit_bar_follows_the_selected_cell() {
    let mut h = loaded();
    get(&h, AMP).click();
    wait(&mut h, "the block's edit bar", |h| {
        find(h, "grid.edit.remove").is_some()
    });
    assert!(find(&h, "grid.edit.up").is_some());
    assert!(find(&h, "grid.edit.in.1").is_some());
    assert!(find(&h, "grid.edit.add").is_none(), "add menu on a block");
    get(&h, "grid.empty.4.5").click();
    wait(&mut h, "the add menu", |h| {
        find(h, "grid.edit.add").is_some()
    });
    assert!(
        find(&h, "grid.edit.remove").is_none(),
        "remove on an empty cell"
    );
}

/// Opens the capture panel and records.
fn record(h: &mut App) {
    get(h, "capture.toggle").click();
    wait(h, "the capture panel", |h| {
        find(h, "capture.record").is_some()
    });
    get(h, "capture.record").click();
}

/// The capture holds this sent frame.
fn sent(h: &App, frame: &[u8]) -> bool {
    h.state()
        .state
        .frames
        .iter()
        .any(|(d, _, f)| *d == crate::device::link::Dir::Tx && f == frame)
}

/// Space bypasses the block selected on the grid: the capture shows the bypass write. (The
/// fake unit's re-read reverts the bypass itself.)
#[test]
fn space_bypasses_the_grid_selection() {
    let mut h = loaded();
    record(&mut h);
    get(&h, AMP).click();
    wait(&mut h, "the amp selected", |h| {
        value(h, "status.selected").as_deref() == Some("selected eid 58")
    });
    h.key_press(Key::Space);
    let write = crate::codec::axe3::build_set_bypass(58, true);
    wait(&mut h, "the bypass write", |h| sent(h, &write));
}

/// A selected output block shows a left and right meter with the unit's levels.
#[test]
fn output_meters_show_the_units_levels() {
    let mut h = loaded();
    assert!(
        find(&h, "meters.1.left").is_none(),
        "no meters before an output is selected"
    );
    let out = h.state().state.body.as_ref().and_then(|b| {
        b.grid
            .iter()
            .find(|c| c.effect_id == 42)
            .map(|c| format!("grid.cell.{}.{}", c.row, c.col))
    });
    get(&h, &out.expect("Output 1 on the grid")).click_accesskit();
    wait(&mut h, "the output meters", |h| {
        value(h, "meters.1.left").as_deref() == Some("-10.0 dB")
    });
    assert_eq!(value(&h, "meters.1.right").as_deref(), Some("-12.0 dB"));
}

/// A selected NAM block offers TONE3000: the partnership splash first, Continue live only
/// with a publishable key. (Tests have no stored settings and never reach the network.)
#[test]
fn a_nam_block_offers_tone3000_sign_in() {
    let mut h = loaded();
    h.state_mut().state.selected = Some(206);
    wait(&mut h, "the TONE3000 splash", |h| {
        find(h, "t3k.key").is_some()
    });
    let disabled = |h: &App| get(h, "t3k.continue").accesskit_node().is_disabled();
    assert!(disabled(&h), "no key yet");
    get(&h, "t3k.key").focus();
    get(&h, "t3k.key").type_text("t3k_pub_abc");
    wait(&mut h, "Continue live", |h| !disabled(h));
    // The block's model, read from the unit (the fake's NAM Player 1 holds one).
    wait(&mut h, "the model name", |h| {
        value(h, "nam.model").as_deref() == Some("Plexi Crunch")
    });
}

/// Delete removes the block selected on the grid.
#[test]
fn delete_removes_the_grid_selection() {
    let mut h = loaded();
    record(&mut h);
    get(&h, AMP).click();
    wait(&mut h, "the amp selected", |h| {
        value(h, "status.selected").as_deref() == Some("selected eid 58")
    });
    let (row, col) = h.state().state.selected_cell.expect("a selected cell");
    h.key_press(Key::Delete);
    let remove = crate::codec::axe3::build_grid_remove(col * 6 + row);
    wait(&mut h, "the remove", |h| sent(h, &remove));
}

/// Loads the preset, bypasses the amp and opens the save dialog.
fn save_dialog() -> App {
    let mut h = loaded();
    wait(&mut h, "the names", |h| {
        h.state().state.preset_names.is_some()
    });
    record(&mut h);
    let disabled = |h: &App| get(h, "topbar.save").accesskit_node().is_disabled();
    assert!(disabled(&h), "nothing to save yet");
    get(&h, AMP).click_accesskit();
    wait(&mut h, "the amp selected", |h| {
        value(h, "status.selected").as_deref() == Some("selected eid 58")
    });
    h.key_press(Key::Space); // bypass: an edit
    wait(&mut h, "Save live", |h| !disabled(h));
    get(&h, "topbar.save").click_accesskit();
    wait(&mut h, "the dialog", |h| find(h, "save.ok").is_some());
    h
}

/// Saving in place replaces the stored preset: only after a confirmation.
#[test]
fn saving_over_a_preset_asks_first() {
    let mut h = save_dialog();
    let store = crate::codec::axe3::build_store_preset(0);
    get(&h, "save.ok").click_accesskit();
    wait(&mut h, "the question", |h| {
        find(h, "save.overwrite").is_some()
    });
    get(&h, "save.back").click_accesskit();
    wait(&mut h, "the slots again", |h| find(h, "save.ok").is_some());
    assert!(!sent(&h, &store), "stored without a confirmation");
    get(&h, "save.ok").click_accesskit();
    wait(&mut h, "the question", |h| {
        find(h, "save.overwrite").is_some()
    });
    get(&h, "save.overwrite").click_accesskit();
    wait(&mut h, "the store", |h| sent(h, &store));
    wait(&mut h, "Save off again", |h| {
        get(h, "topbar.save").accesskit_node().is_disabled()
    });
    assert!(find(&h, "save.ok").is_none(), "the dialog is closed");
}

/// An empty slot, found by its number, is saved to without a question.
#[test]
fn saving_to_an_empty_slot_does_not_ask() {
    let mut h = save_dialog();
    get(&h, "save.search").focus();
    get(&h, "save.search").type_text("300");
    wait(&mut h, "slot 300", |h| find(h, "save.row.300").is_some());
    get(&h, "save.row.300").click_accesskit();
    wait(&mut h, "slot 300 chosen", |h| selected(h, "save.row.300"));
    get(&h, "save.ok").click_accesskit();
    let store = crate::codec::axe3::build_store_preset(300);
    wait(&mut h, "the store", |h| sent(h, &store));
}

/// Escape closes the dialog; so does the unit moving to another preset.
#[test]
fn the_save_dialog_closes_without_saving() {
    let mut h = save_dialog();
    h.key_press(Key::Escape);
    wait(&mut h, "closed", |h| find(h, "save.ok").is_none());
    get(&h, "topbar.save").click_accesskit();
    wait(&mut h, "the dialog", |h| find(h, "save.ok").is_some());
    h.state_mut().state.preset = Some((9, "Other".into()));
    h.step();
    h.step();
    assert!(h.state().state.save.is_none(), "still open");
}

/// Dragging the amp onto the empty cell above it sends a one-row move up.
#[test]
fn dragging_a_block_moves_it() {
    let mut h = loaded();
    record(&mut h);
    let (from, to) = (
        get(&h, AMP).rect().center(),
        get(&h, "grid.empty.0.5").rect().center(),
    );
    drag(&mut h, from, to);
    let up = crate::codec::axe3::build_grid_move(crate::codec::axe3::GRID_MOVE_UP);
    wait(&mut h, "the move up", |h| sent(h, &up));
}

/// Dragging the amp onto the cab next to it swaps the two.
#[test]
fn dragging_a_block_onto_another_swaps_them() {
    let mut h = loaded();
    record(&mut h);
    let (from, to) = (
        get(&h, AMP).rect().center(),
        get(&h, "grid.cell.1.6").rect().center(),
    );
    drag(&mut h, from, to);
    let swap = crate::codec::axe3::build_grid_swap(58, 31, 37);
    wait(&mut h, "the swap", |h| sent(h, &swap));
}

/// Column 6 (the amp) dropped on the handle of column 7 (the cab): the two swap.
#[test]
fn dragging_a_column_onto_a_handle_moves_it() {
    let mut h = loaded();
    record(&mut h);
    let (from, to) = (
        get(&h, "grid.col.5").rect().center(),
        get(&h, "grid.col.6").rect().center(),
    );
    drag(&mut h, from, to);
    let swap = crate::codec::axe3::build_grid_swap(58, 31, 37);
    wait(&mut h, "the swap", |h| sent(h, &swap));
}

/// A row handle is a drop target for rows: row 1 dropped on the handle of the empty row 0
/// moves its blocks up.
#[test]
fn dragging_a_row_onto_a_handle_moves_it() {
    let mut h = loaded();
    record(&mut h);
    let (from, to) = (
        get(&h, "grid.row.1").rect().center(),
        get(&h, "grid.row.0").rect().center(),
    );
    drag(&mut h, from, to);
    let up = crate::codec::axe3::build_grid_move(crate::codec::axe3::GRID_MOVE_UP);
    wait(&mut h, "a move up", |h| sent(h, &up));
}

/// A right click on a block opens the palette, with the preset's blocks dimmed; Delay 2
/// dragged onto an empty cell is placed there.
#[test]
fn palette_opens_on_right_click_and_places_a_block() {
    let mut h = loaded();
    record(&mut h);
    get(&h, AMP).click_secondary();
    wait(&mut h, "the palette", |h| {
        find(h, "palette.close").is_some()
    });
    assert!(
        find(&h, "block.bypass").is_none(),
        "the palette replaces the block panel"
    );
    let (from, to) = (
        get(&h, "palette.71").rect().center(),
        get(&h, "grid.empty.0.5").rect().center(),
    );
    drag(&mut h, from, to);
    let insert = crate::codec::axe3::build_grid_insert(71, 13);
    wait(&mut h, "Delay 2 placed", |h| sent(h, &insert));
    h.key_press(Key::Escape);
    wait(&mut h, "the palette closed", |h| {
        find(h, "palette.close").is_none()
    });
}

// The FC tests click through AccessKit: a pointer click lands on the widget's last
// position, and the top bar rewraps when another test swaps the global catalog (the
// catalog badge comes and goes).

/// The FC button opens foot controller mode: the layouts are read from the unit, a switch
/// shows its Tap and Hold functions, and the FC-6 shows only the first six switches.
#[test]
fn fc_mode_reads_and_shows_the_layouts() {
    let mut h = loaded();
    record(&mut h);
    get(&h, "topbar.fc").click_accesskit();
    wait(&mut h, "the layouts", |h| find(h, "fc.layout.8").is_some());
    assert!(find(&h, AMP).is_none(), "FC mode replaces the grid");
    get(&h, "fc.layout.1").click_accesskit();
    // the FC is told to show layout 2
    let show = crate::codec::axe3::build_set_param(199, 5602, 1);
    wait(&mut h, "the layout shown", |h| sent(h, &show));
    get(&h, "fc.switch.1").click_accesskit();
    wait(&mut h, "switch 1", |h| {
        value(h, "fc.detail.hold.function").as_deref() == Some("Tuner")
    });
    assert_eq!(
        value(&h, "fc.detail.tap.category").as_deref(),
        Some("Scene")
    );
    assert!(find(&h, "fc.switch.12").is_some());
    get(&h, "fc.model.6").click_accesskit();
    wait(&mut h, "the FC-6", |h| find(h, "fc.switch.7").is_none());
    assert!(find(&h, "fc.switch.6").is_some());
    get(&h, "topbar.fc").click_accesskit();
    wait(&mut h, "the grid again", |h| find(h, AMP).is_some());
}

/// FC edits go to the unit as typed writes: a ring colour, the next Tap function, a layout
/// name (one character per write). The fake unit echoes them without keeping them.
#[test]
fn fc_edits_are_sent() {
    use crate::codec::axe3::build_set_param;
    let mut h = loaded();
    record(&mut h);
    get(&h, "topbar.fc").click_accesskit();
    wait(&mut h, "the layouts", |h| find(h, "fc.switch.1").is_some());
    get(&h, "fc.switch.1").click_accesskit();
    wait(&mut h, "switch 1", |h| find(h, "fc.edit.color.1").is_some());
    get(&h, "fc.edit.color.1").click_accesskit();
    wait(&mut h, "red", |h| sent(h, &build_set_param(199, 4618, 1)));
    wait(&mut h, "the read back", |h| find(h, "fc.status").is_none());
    get(&h, "fc.edit.tap.next").click_accesskit();
    wait(&mut h, "the next function", |h| {
        sent(h, &build_set_param(199, 108, 1))
    });
    wait(&mut h, "the read back", |h| find(h, "fc.status").is_none());
    get(&h, "fc.name").focus();
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    get(&h, "fc.name").type_text("Gig");
    h.run_steps(2);
    get(&h, "fc.rename").click_accesskit();
    wait(&mut h, "the name", |h| {
        sent(h, &build_set_param(199, 1944, u16::from(b'G')))
            && sent(h, &build_set_param(199, 1975, 0))
    });
}

/// Drags from `from` to `to` in small steps and drops.
fn drag(h: &mut App, from: egui::Pos2, to: egui::Pos2) {
    h.hover_at(from);
    h.drag_at(from);
    h.step();
    for i in 1..=10 {
        h.hover_at(from.lerp(to, i as f32 / 10.0));
        h.step();
    }
    h.drop_at(to);
}

/// Every block has an input and an output plug, every row and column a handle; a plug click does not
/// select the cell.
#[test]
fn blocks_have_plugs() {
    let mut h = loaded();
    assert!(find(&h, "grid.plug.in.1.5").is_some());
    assert_eq!(ids(&h, "grid.row.").len(), 6, "a handle per row");
    assert_eq!(ids(&h, "grid.col.").len(), 14, "a handle per column");
    get(&h, "grid.plug.out.1.5").click();
    h.run_steps(3);
    assert_eq!(
        value(&h, "status.selected").as_deref(),
        Some("nothing selected")
    );
}

/// The amp's panel: one tab per editor page, a page's worth of params, another tab shows
/// other params.
#[test]
fn selecting_a_block_opens_its_pages() {
    let mut h = loaded();
    get(&h, AMP).click();
    wait(&mut h, "the amp's params", |h| {
        !ids(h, "block.param.").is_empty()
    });
    assert!(find(&h, "block.bypass").is_some());
    let tabs = ids(&h, "block.tab.");
    assert!(
        tabs.len() >= 5,
        "expected the amp's pages as tabs: {tabs:?}"
    );
    let shown = ids(&h, "block.param.");
    assert!(
        shown.len() < 40,
        "a page's worth of params, got {}",
        shown.len()
    );
    get(&h, "block.tab.2").click();
    let first = shown[0].clone();
    wait(&mut h, "another page", |h| find(h, &first).is_none());
    assert!(
        !ids(&h, "block.param.").is_empty(),
        "the second page is empty"
    );
}

/// A scene button selects the scene; the name field follows it.
#[test]
fn scene_buttons_and_name_field() {
    let mut h = loaded();
    get(&h, "scene.0").click();
    wait(&mut h, "scene 1's name", |h| {
        value(h, "scene.name").as_deref() == Some("Cron-chay!")
    });
    get(&h, "scene.3").click();
    wait(&mut h, "scene 4 selected", |h| {
        selected(h, "scene.3")
            && !selected(h, "scene.0")
            && value(h, "scene.name").unwrap_or_default().is_empty()
    });
}

/// Escape in the preset-name field discards the edit. This guards the user-visible restore;
/// the decision itself is unit-tested in topbar.rs.
#[test]
fn escape_discards_a_preset_name_edit() {
    const ORIG: &str = "Devs Gift Of Tone";
    let mut h = loaded();
    let name = |h: &App| value(h, "topbar.preset_name");
    wait(&mut h, "the preset name", |h| {
        name(h).as_deref() == Some(ORIG)
    });
    get(&h, "topbar.preset_name").focus();
    wait(&mut h, "focus", |h| {
        get(h, "topbar.preset_name").is_focused()
    });
    get(&h, "topbar.preset_name").type_text("XYZ");
    wait(&mut h, "the typed text", |h| {
        name(h).as_deref() == Some(&format!("{ORIG}XYZ"))
    });
    h.key_press(Key::Escape);
    wait(&mut h, "the restored name", |h| {
        name(h).as_deref() == Some(ORIG)
    });
}

/// The preset browser lists the fake unit's directory, filters it, a row click switches,
/// and the last row is fully visible once scrolled to the end (show_rows' row height
/// matches the real rows).
#[test]
fn preset_browser_lists_filters_and_switches() {
    let mut h = loaded();
    get(&h, "topbar.presets").click();
    wait(&mut h, "the preset rows", |h| {
        find(h, "presets.row.1").is_some()
    });
    assert!(find(&h, "presets.refresh").is_some());
    get(&h, "presets.search").focus();
    h.step();
    get(&h, "presets.search").type_text("still");
    wait(&mut h, "the filtered rows", |h| {
        find(h, "presets.row.2").is_some() && find(h, "presets.row.0").is_none()
    });
    get(&h, "presets.row.2").click();
    // The switch clears the decoded blocks until the re-read; the fake unit stays on 0.
    wait(&mut h, "the re-read grid", |h| find(h, AMP).is_some());

    get(&h, "presets.search").focus();
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.key_press(Key::Backspace);
    wait(&mut h, "all rows", |h| find(h, "presets.row.0").is_some());
    for _ in 0..400 {
        if find(&h, "presets.row.511").is_some() {
            break;
        }
        let rows = ids(&h, "presets.row.");
        get(&h, rows.last().expect("rows")).scroll_down();
        h.step();
    }
    h.run_ok(); // let the scroll settle
    let last = get(&h, "presets.row.511").rect();
    // The panel spans the window; its frame keeps a 2 pt bottom margin.
    assert!(
        last.max.y <= SIZE.y - 2.0 + 0.5,
        "last row clipped: {last:?}"
    );
}

/// Axe-Edit's shortcuts: the arrows move the grid selection, Ctrl+3 selects scene 3.
/// Space (bypass) is unit-tested in state.rs: the fake unit answers the re-read after a
/// bypass write with its fixture, so the toggle cannot be seen here.
#[test]
fn keyboard_shortcuts() {
    let mut h = loaded();
    let sel = |h: &App| value(h, "status.selected");
    get(&h, AMP).click();
    wait(&mut h, "the amp selected", |h| {
        sel(h).as_deref() == Some("selected eid 58")
    });
    h.key_press(Key::ArrowRight); // the cab is next in the chain
    wait(&mut h, "the cab selected", |h| {
        sel(h).as_deref() == Some("selected eid 62")
    });
    h.key_press(Key::ArrowLeft);
    wait(&mut h, "the amp again", |h| {
        sel(h).as_deref() == Some("selected eid 58")
    });
    h.key_press_modifiers(Modifiers::COMMAND, Key::Num3);
    wait(&mut h, "scene 3", |h| selected(h, "scene.2"));
}
