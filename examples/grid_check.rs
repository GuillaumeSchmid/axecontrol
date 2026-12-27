#![allow(dead_code)] // re-includes whole modules; only a slice is used

//! Hardware check of the grid edits (protocol-analysis.md 4.20) on the loaded preset.
//! Each edit is followed by an edit-buffer dump, and the grid must equal the expected one.
//! The edits change the edit buffer only and the steps undo each other, so the grid ends as
//! it started. Re-selecting the loaded preset does not discard edit-buffer changes (fw
//! 33.02), so after a failure reload the preset on the unit before saving anything.
//! Needs an empty column-2 row-4 cell and a block in row 2 of columns 1 and 2, as in
//! preset 1 "Bzerk Clean". Run with AxeEdit closed: `cargo run --example grid_check`.
//!
//! Then it probes the one block drag the app does not send yet, and prints what the unit
//! did: a swap (sub 0x7A, protocol-analysis.md 4.20) of a block into an empty cell to its
//! right, then back. The grid must again equal the start.

#[path = "../src/calibration.rs"]
mod calibration;
#[path = "../src/catalog.rs"]
mod catalog;
#[path = "../src/catalog_store.rs"]
mod catalog_store;
#[path = "../src/codec/mod.rs"]
mod codec;
#[path = "../src/device/mod.rs"]
mod device;

use codec::axe3;
use device::driver::{Axe3Driver, GridEdit};
use device::link::{Dir, MidirLink};
use std::collections::BTreeMap;
use std::time::Duration;

/// (row, col) -> (effect id, input mask).
type Grid = BTreeMap<(u8, u8), (u16, u16)>;
/// What a step does to the grid.
type Expect = Box<dyn Fn(&mut Grid)>;

fn cell(row: u8, col: u8) -> u8 {
    col * 6 + row
}

fn grid(d: &mut Axe3Driver) -> Result<Grid, Box<dyn std::error::Error>> {
    std::thread::sleep(Duration::from_millis(300));
    let (body, _) = d.grid()?;
    Ok(body
        .grid
        .iter()
        .map(|c| ((c.row, c.col), (c.effect_id, c.route_flag)))
        .collect())
}

fn show(dir: Dir, f: &[u8]) {
    // grid sub-actions only
    if f.len() <= 48 && f.get(5) == Some(&1) && (0x30..=0x38).contains(&f[6]) {
        let hex: Vec<String> = f.iter().map(|b| format!("{b:02x}")).collect();
        println!("  {dir:?} {}", hex.join(" "));
    }
}

fn diff(want: &Grid, got: &Grid) {
    for k in want
        .keys()
        .chain(got.keys())
        .collect::<std::collections::BTreeSet<_>>()
    {
        if want.get(k) != got.get(k) {
            println!(
                "  r{} c{}: want {:?}, got {:?}",
                k.0,
                k.1,
                want.get(k),
                got.get(k)
            );
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (link, port) = MidirLink::open_auto()?;
    println!("port: {port}");
    let cat = catalog::axe3();
    let mut d = Axe3Driver::new(Box::new(link), cat, Default::default());
    let (_, fw) = d.identify()?;
    let (preset, name) = d.preset_ref()?;
    println!("firmware {fw:?}, preset {preset} {name:?}");
    let start = grid(&mut d)?;
    let at = |g: &Grid, r, c| g.get(&(r, c)).copied();
    if at(&start, 2, 1).is_none() || at(&start, 2, 2).is_none() || at(&start, 4, 2).is_some() {
        return Err("preset layout does not fit this check".into());
    }
    d.set_tap(Some(Box::new(show)));

    let (comp, shunt) = (at(&start, 2, 1).unwrap(), at(&start, 2, 2).unwrap());
    // The unit offers the lowest shunt id the preset does not use.
    let free_shunt = (1024..)
        .find(|id| start.values().all(|v| v.0 != *id))
        .unwrap();
    let mut want = start.clone();
    let mut steps: Vec<(&str, GridEdit, Expect)> = Vec::new();
    steps.push((
        "move r2 c1 down",
        GridEdit::Move {
            cell: cell(2, 1),
            down: true,
        },
        Box::new(move |g| {
            g.remove(&(2, 1));
            g.insert((3, 1), comp);
            g.insert((2, 2), (shunt.0, shunt.1 & !0x4 | 0x8)); // its cable follows
        }),
    ));
    steps.push((
        "move r3 c1 up",
        GridEdit::Move {
            cell: cell(3, 1),
            down: false,
        },
        Box::new(move |g| {
            g.remove(&(3, 1));
            g.insert((2, 1), comp);
            g.insert((2, 2), shunt);
        }),
    ));
    steps.push((
        "disconnect r2 c1 -> r2 c2",
        GridEdit::Link {
            from: cell(2, 1),
            to: cell(2, 2),
            connect: false,
        },
        Box::new(move |g| {
            g.insert((2, 2), (shunt.0, shunt.1 & !0x4));
        }),
    ));
    steps.push((
        "connect r2 c1 -> r2 c2",
        GridEdit::Link {
            from: cell(2, 1),
            to: cell(2, 2),
            connect: true,
        },
        Box::new(move |g| {
            g.insert((2, 2), shunt);
        }),
    ));
    steps.push((
        "insert Delay at r4 c2",
        GridEdit::Insert {
            cell: cell(4, 2),
            type_id: 13,
            eid: None,
        },
        Box::new(|g| {
            g.insert((4, 2), (71, 0)); // Delay 2, the first free one; no cables
        }),
    ));
    steps.push((
        "connect r2 c1 -> r4 c2",
        GridEdit::Link {
            from: cell(2, 1),
            to: cell(4, 2),
            connect: true,
        },
        Box::new(|g| {
            g.insert((4, 2), (71, 0x4));
        }),
    ));
    steps.push((
        "remove r4 c2",
        GridEdit::Remove { cell: cell(4, 2) },
        Box::new(|g| {
            g.remove(&(4, 2));
        }),
    ));
    steps.push((
        "insert shunt at r4 c2",
        GridEdit::Insert {
            cell: cell(4, 2),
            type_id: 6,
            eid: None,
        },
        Box::new(move |g| {
            g.insert((4, 2), (free_shunt, 0));
        }),
    ));
    steps.push((
        "remove r4 c2",
        GridEdit::Remove { cell: cell(4, 2) },
        Box::new(|g| {
            g.remove(&(4, 2));
        }),
    ));

    let mut failed = false;
    for (what, e, expect) in &steps {
        println!("{what}");
        if let Err(err) = d.grid_edit(*e) {
            println!("  FAIL: {err}");
            failed = true;
            break;
        }
        expect(&mut want);
        let got = grid(&mut d)?;
        if got == want {
            println!("  ok");
        } else {
            println!("  FAIL: grid differs");
            diff(&want, &got);
            failed = true;
            break;
        }
    }

    if !failed {
        failed = !probe_swap_into_empty(&mut d, &start)?;
    }

    d.set_tap(None);
    let end = grid(&mut d)?;
    if end == start {
        println!("ok: grid as at the start");
    } else {
        println!("FAIL: grid differs from the start; reload preset {preset} on the unit");
        diff(&start, &end);
        failed = true;
    }
    if failed {
        return Err("grid check failed".into());
    }
    println!("all steps passed");
    Ok(())
}

/// A block, not a shunt, at `(row, col)`.
fn is_block(g: &Grid, row: u8, col: u8) -> bool {
    g.get(&(row, col))
        .is_some_and(|v| v.0 < axe3::FIRST_SHUNT_ID)
}

/// Prints how `got` differs from `before`.
fn report(what: &str, before: &Grid, got: &Grid) {
    println!("{what}:");
    if got == before {
        println!("  no change");
    } else {
        diff(before, got);
    }
}

/// Swap `eid` from cell `from` to `to`; prints the unit's reply.
fn swap(d: &mut Axe3Driver, eid: u16, from: u8, to: u8) -> Result<(), Box<dyn std::error::Error>> {
    let c = d.grid_ask(
        &axe3::build_grid_swap(eid, from, to),
        axe3::SUB_GRID_SWAP,
        "swap",
    )?;
    println!("  swap {eid} {from} -> {to}: reply c={c}");
    Ok(())
}

/// A block swapped into the empty cell on its right, then back. Returns false if the grid
/// did not come back.
fn probe_swap_into_empty(
    d: &mut Axe3Driver,
    start: &Grid,
) -> Result<bool, Box<dyn std::error::Error>> {
    let Some(&(row, col)) = start
        .keys()
        .find(|&&(r, c)| c + 1 < 14 && is_block(start, r, c) && !start.contains_key(&(r, c + 1)))
    else {
        println!("probe: no block with an empty cell to its right; skipped");
        return Ok(true);
    };
    let eid = start[&(row, col)].0;
    println!(
        "probe: swap r{row} c{col} into the empty r{row} c{}",
        col + 1
    );
    swap(d, eid, cell(row, col), cell(row, col + 1))?;
    let moved = grid(d)?;
    report("  after the swap", start, &moved);
    if moved == *start {
        return Ok(true);
    }
    if moved.get(&(row, col + 1)).map(|v| v.0) != Some(eid) {
        println!("  the block is not one cell right; not undoing");
        return Ok(false);
    }
    println!("probe: swap it back");
    swap(d, eid, cell(row, col + 1), cell(row, col))?;
    let end = grid(d)?;
    report("  after the swap back, against the start", start, &end);
    Ok(end == *start)
}
