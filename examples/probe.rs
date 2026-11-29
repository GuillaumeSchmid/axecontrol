//! Read-only hardware check: identify, firmware, patch name and one edit-buffer dump.
//! Sends no writes. Saves the dump to tests/fixtures/axe3/live-editbuffer.syx.
//! Run with the unit connected and AxeEdit closed: `cargo run --example probe`.

#[path = "../src/calibration.rs"]
mod calibration;
#[path = "../src/catalog.rs"]
mod catalog;
#[path = "../src/codec/mod.rs"]
mod codec;
#[path = "../src/device/mod.rs"]
mod device;

use device::driver::Axe3Driver;
use device::link::{Link, LinkError, MidirLink};
use std::time::Duration;

const OUT: &str = "tests/fixtures/axe3/live-editbuffer.syx";

/// Logs every frame (hex when short, length otherwise).
struct Trace(MidirLink);

fn show(dir: &str, f: &[u8]) {
    if f.len() <= 48 {
        let hex: Vec<String> = f.iter().map(|b| format!("{b:02x}")).collect();
        println!("{dir} {}", hex.join(" "));
    } else {
        println!(
            "{dir} {} bytes, fn {:#04x}",
            f.len(),
            f.get(5).copied().unwrap_or(0)
        );
    }
}

impl Link for Trace {
    fn send(&mut self, frame: &[u8]) -> Result<(), LinkError> {
        show("TX", frame);
        self.0.send(frame)
    }
    fn recv(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, LinkError> {
        let f = self.0.recv(timeout)?;
        if let Some(f) = &f {
            show("RX", f);
        }
        Ok(f)
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (link, port) = MidirLink::open_auto()?;
    println!("port: {port}");
    let cat = catalog::axe3();
    let mut d = Axe3Driver::new(Box::new(Trace(link)), cat, Default::default());

    let (model, (major, minor)) = d.identify()?;
    println!("model {model:#04x}, firmware {major}.{minor:02}");
    let (n, name) = d.preset_ref()?;
    println!("preset {n}: {name:?}");

    let (frames, raw) = d.dump()?;
    std::fs::write(OUT, frames.concat())?;
    println!("saved {} frames to {OUT}", frames.len());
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
