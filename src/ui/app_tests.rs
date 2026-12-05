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
const SIZE: egui::Vec2 = egui::vec2(1280.0, 800.0);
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

/// Space bypasses the block selected on the grid: the capture shows the bypass write. (The
/// fake unit's re-read reverts the bypass itself.)
#[test]
fn space_bypasses_the_grid_selection() {
    let mut h = loaded();
    get(&h, "capture.toggle").click();
    wait(&mut h, "the capture panel", |h| {
        find(h, "capture.record").is_some()
    });
    get(&h, "capture.record").click();
    get(&h, AMP).click();
    wait(&mut h, "the amp selected", |h| {
        value(h, "status.selected").as_deref() == Some("selected eid 58")
    });
    h.key_press(Key::Space);
    let write = crate::codec::axe3::build_set_bypass(58, true);
    wait(&mut h, "the bypass write", |h| {
        h.state()
            .state
            .frames
            .iter()
            .any(|(d, _, f)| *d == crate::device::link::Dir::Tx && *f == write)
    });
}

/// Every block has an input and an output plug; a plug click does not select the cell.
#[test]
fn blocks_have_plugs() {
    let mut h = loaded();
    assert!(find(&h, "grid.plug.in.1.5").is_some());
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
