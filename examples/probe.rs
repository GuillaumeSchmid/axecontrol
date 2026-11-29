#![allow(dead_code)] // re-includes whole modules; only a slice is used

//! Read-only hardware check: identify, firmware, patch name and one edit-buffer dump.
//! Sends no writes. Saves the dump to the path in argv[1], default `target/probe-capture.syx`
//! (never the committed fixture). Run with the unit connected and AxeEdit closed:
//! `cargo run --example probe [out.syx]`.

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

use device::driver::Axe3Driver;
use device::link::{Dir, MidirLink};

const OUT: &str = "target/probe-capture.syx";

/// Logs a frame: hex when short, length otherwise.
fn show(dir: Dir, f: &[u8]) {
    if f.len() <= 48 {
        let hex: Vec<String> = f.iter().map(|b| format!("{b:02x}")).collect();
        println!("{dir:?} {}", hex.join(" "));
    } else {
        let func = f.get(5).copied().unwrap_or(0);
        println!("{dir:?} {} bytes, fn {func:#04x}", f.len());
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (link, port) = MidirLink::open_auto()?;
    println!("port: {port}");
    let cat = catalog::axe3();
    let mut d = Axe3Driver::new(Box::new(link), cat, Default::default());
    d.set_tap(Some(Box::new(show)));

    let (model, (major, minor)) = d.identify()?;
    println!("model {model:#04x}, firmware {major}.{minor:02}");
    let (n, name) = d.preset_ref()?;
    println!("preset {n}: {name:?}");

    let out = std::env::args().nth(1).unwrap_or_else(|| OUT.into());
    let (frames, raw) = d.dump()?;
    std::fs::write(&out, frames.concat())?;
    println!("saved {} frames to {out}", frames.len());
    let body = codec::body::decode_body(&raw, cat)?;
    println!("scenes: {:?}", body.scene_names);
    for c in body.grid.iter().filter(|c| !c.is_shunt && c.effect_id > 0) {
        println!("  r{} c{:>2}  {:>3}  {}", c.row, c.col, c.effect_id, c.name);
    }
    for b in &body.blocks {
        println!("  {} ({}) type {:?}", b.block, b.effect_id, b.type_name);
    }
    Ok(())
}
