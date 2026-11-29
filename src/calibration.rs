use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

/// User-confirmed writable params: `(family, param_id)`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Calibration {
    pub verified: BTreeSet<(String, u16)>,
}

/// `$XDG_CONFIG_HOME/axecontrol/axe3-calibration.json`, else `~/.config/...`.
fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("axecontrol/axe3-calibration.json"))
}

impl Calibration {
    pub fn load() -> Self {
        default_path().map_or_else(Self::default, |p| Self::load_from(&p))
    }

    pub fn save(&self) -> io::Result<()> {
        let p = default_path().ok_or_else(|| io::Error::other("no config directory"))?;
        self.save_to(&p)
    }

    /// Missing file is normal (empty); an unreadable or invalid one is logged and ignored.
    pub fn load_from(path: &Path) -> Self {
        match std::fs::read(path) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                // Keep the bad file aside so the next save cannot silently destroy it.
                let bad = path.with_extension("json.bad");
                match std::fs::rename(path, &bad) {
                    Ok(()) => eprintln!(
                        "calibration: invalid {} ({e}); moved to {}",
                        path.display(),
                        bad.display()
                    ),
                    Err(re) => eprintln!(
                        "calibration: invalid {} ({e}); could not move it aside: {re}",
                        path.display()
                    ),
                }
                Self::default()
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(e) => {
                eprintln!("calibration: cannot read {}: {e}", path.display());
                Self::default()
            }
        }
    }

    /// Temp file then rename, so a crash never leaves a half-written file.
    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(
            &tmp,
            serde_json::to_vec_pretty(self).map_err(io::Error::other)?,
        )?;
        std::fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("axecontrol-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn calibration_round_trip() {
        let d = tmp("round-trip");
        let p = d.join("sub/cal.json"); // save creates the directory
        let mut c = Calibration::default();
        c.verified.insert(("VOCODER".into(), 3));
        c.verified.insert(("DRIVE".into(), 9));
        c.save_to(&p).unwrap();
        assert_eq!(Calibration::load_from(&p), c);
        assert!(!p.with_extension("json.tmp").exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn calibration_missing_file_is_empty() {
        let p = tmp("missing").join("nope.json");
        assert_eq!(Calibration::load_from(&p), Calibration::default());
    }

    #[test]
    fn calibration_invalid_file_is_empty() {
        let d = tmp("invalid");
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("bad.json");
        std::fs::write(&p, b"{not json").unwrap();
        assert_eq!(Calibration::load_from(&p), Calibration::default());
        assert!(!p.exists());
        assert_eq!(
            std::fs::read(p.with_extension("json.bad")).unwrap(),
            b"{not json"
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn override_makes_roster_param_writable() {
        let c = catalog::axe3();
        let mut cal = Calibration::default();
        assert!(!c.is_writable(134, 3, &cal));
        cal.verified.insert(("VOCODER".into(), 3));
        assert!(c.is_writable(134, 3, &cal));
    }
}
