//! Per-firmware walk cache: `$XDG_DATA_HOME/axecontrol/catalog/axe3-<major>.<minor:02>.json`,
//! and next to it `axe3-<major>.<minor:02>.failed` once a walk of that firmware failed.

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

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The failure marker that goes with the cache file `cache`.
fn marker(cache: &Path) -> PathBuf {
    cache.with_extension("failed")
}

/// The error a failed walk left for this cache, if any.
pub fn failed(cache: &Path) -> Option<String> {
    let text = std::fs::read_to_string(marker(cache)).ok()?;
    let v: Option<serde_json::Value> = serde_json::from_str(&text).ok();
    Some(match v.as_ref().and_then(|v| v["error"].as_str()) {
        Some(e) => e.to_string(),
        None => text.trim().to_string(), // hand-edited or truncated: still a marker
    })
}

pub fn mark_failed(cache: &Path, error: &str) -> io::Result<()> {
    if let Some(dir) = cache.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let v = serde_json::json!({ "error": error, "failed_at": unix_now() });
    std::fs::write(marker(cache), v.to_string())
}

pub fn clear_failed(cache: &Path) -> io::Result<()> {
    match std::fs::remove_file(marker(cache)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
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
        walked_at: unix_now(),
        records: records.to_vec(),
    };
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(&file).map_err(io::Error::other)?)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A fresh temp cache dir, removed when dropped.
    pub(crate) struct StoreDir(pub PathBuf);

    impl Drop for StoreDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) fn store_dir(name: &str) -> StoreDir {
        let d = std::env::temp_dir().join(format!("axecontrol-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        StoreDir(d)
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
        let d = store_dir("store-rt");
        let p = d.0.join("sub").join(file_name((33, 2)));
        save_to(&p, (33, 2), &[rec()]).unwrap();
        assert_eq!(load_from(&p, (33, 2)), Some(vec![rec()]));
        assert!(!p.with_extension("json.tmp").exists());
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(v["model"], 16);
        assert_eq!(v["firmware"], serde_json::json!([33, 2]));
        assert!(p.ends_with("sub/axe3-33.02.json"));
    }

    #[test]
    fn corrupt_cache_is_ignored() {
        let d = store_dir("store-bad");
        std::fs::create_dir_all(&d.0).unwrap();
        let p = d.0.join("c.json");
        assert_eq!(load_from(&p, (33, 2)), None); // missing
        std::fs::write(&p, b"{\"model\":16,\"firmware\":[33,2],\"rec").unwrap(); // truncated
        assert_eq!(load_from(&p, (33, 2)), None);
    }

    #[test]
    fn firmware_mismatch_is_ignored() {
        let d = store_dir("store-fw");
        let p = d.0.join("c.json");
        save_to(&p, (33, 2), &[rec()]).unwrap();
        assert_eq!(load_from(&p, (34, 0)), None);
    }

    #[test]
    fn failure_marker_round_trip() {
        let d = store_dir("store-marker");
        let p = d.0.join(file_name((33, 2)));
        assert_eq!(failed(&p), None);
        clear_failed(&p).unwrap(); // none yet: fine
        mark_failed(&p, "no reply at block 58 param 3").unwrap();
        assert!(d.0.join("axe3-33.02.failed").exists());
        assert_eq!(failed(&p).as_deref(), Some("no reply at block 58 param 3"));
        clear_failed(&p).unwrap();
        assert_eq!(failed(&p), None);
    }
}
