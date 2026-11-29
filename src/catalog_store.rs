//! Per-firmware walk cache: `$XDG_DATA_HOME/axecontrol/catalog/axe3-<major>.<minor:02>.json`.

use crate::codec::axe3::MODEL;
use crate::device::walk::WalkRecord;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Serialize, Deserialize)]
struct CacheFile {
    model: u8,
    firmware: (u8, u8),
    walked_at: u64,
    records: Vec<WalkRecord>,
}

/// `None` when neither XDG_DATA_HOME nor HOME is set: no cache (never relative to the cwd).
pub fn path_for(firmware: (u8, u8)) -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".local/share"))
        })?;
    Some(base.join("axecontrol/catalog").join(file_name(firmware)))
}

/// `axe3-<major>.<minor:02>.json`
pub fn file_name(firmware: (u8, u8)) -> String {
    format!("axe3-{}.{:02}.json", firmware.0, firmware.1)
}

fn no_home() {
    eprintln!("catalog cache: neither XDG_DATA_HOME nor HOME is set; no cache");
}

pub fn load(firmware: (u8, u8)) -> Option<Vec<WalkRecord>> {
    let Some(p) = path_for(firmware) else {
        no_home();
        return None;
    };
    load_from(&p, firmware)
}

/// Skipped (with a warning) when there is no data directory.
pub fn save(firmware: (u8, u8), records: &[WalkRecord]) -> io::Result<()> {
    match path_for(firmware) {
        Some(p) => save_to(&p, firmware, records),
        None => {
            no_home();
            Ok(())
        }
    }
}

pub fn load_from(path: &Path, firmware: (u8, u8)) -> Option<Vec<WalkRecord>> {
    let bytes = std::fs::read(path).ok()?; // missing file: no cache, no noise
    match serde_json::from_slice::<CacheFile>(&bytes) {
        Ok(f) if f.firmware == firmware && f.model == MODEL => Some(f.records),
        Ok(_) => {
            eprintln!(
                "catalog cache {}: wrong firmware or model, ignoring",
                path.display()
            );
            None
        }
        Err(e) => {
            eprintln!(
                "catalog cache {}: unreadable ({e}), ignoring",
                path.display()
            );
            None
        }
    }
}

pub fn save_to(path: &Path, firmware: (u8, u8), records: &[WalkRecord]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = CacheFile {
        model: MODEL,
        firmware,
        walked_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        records: records.to_vec(),
    };
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(&file).map_err(io::Error::other)?)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("axecontrol-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn rec() -> WalkRecord {
        WalkRecord {
            block: 66,
            id: 3,
            tc: 16,
            min: 0.0,
            max: 1.0,
            def: 0.0,
            step: 0.5,
            labels: Some(vec!["A".into(), "B".into()]),
            unit: Some("dB".into()),
        }
    }

    #[test]
    fn store_round_trip() {
        let p = dir("rt").join("sub/axe3-33.02.json");
        save_to(&p, (33, 2), &[rec()]).unwrap();
        assert_eq!(load_from(&p, (33, 2)), Some(vec![rec()]));
        assert!(!p.with_extension("json.tmp").exists());
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(v["model"], 16);
        assert_eq!(v["firmware"], serde_json::json!([33, 2]));
        assert!(
            path_for((33, 2))
                .unwrap()
                .ends_with("axecontrol/catalog/axe3-33.02.json")
        );
    }

    #[test]
    fn corrupt_cache_is_ignored() {
        let d = dir("bad");
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("c.json");
        assert_eq!(load_from(&p, (33, 2)), None); // missing
        std::fs::write(&p, b"{\"model\":16,\"firmware\":[33,2],\"rec").unwrap(); // truncated
        assert_eq!(load_from(&p, (33, 2)), None);
    }

    #[test]
    fn firmware_mismatch_is_ignored() {
        let p = dir("fw").join("c.json");
        save_to(&p, (33, 2), &[rec()]).unwrap();
        assert_eq!(load_from(&p, (34, 0)), None);
    }
}
