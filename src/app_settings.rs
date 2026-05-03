use std::fs;
use std::io;
use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AppSettings {
    #[serde(default = "default_coverflow")]
    pub coverflow_enabled: bool,
}

fn default_coverflow() -> bool {
    true
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            coverflow_enabled: default_coverflow(),
        }
    }
}

impl AppSettings {
    pub fn load(exe_dir: &Path) -> Self {
        let path = exe_dir.join("app_settings.json");
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(_) => return Self::default(),
        };
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    pub fn save(&self, exe_dir: &Path) -> io::Result<()> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        atomic_write(&exe_dir.join("app_settings.json"), json.as_bytes())
    }
}

fn atomic_write(target: &Path, data: &[u8]) -> io::Result<()> {
    let tmp = target.with_extension(
        target
            .extension()
            .map(|e| format!("{}.tmp", e.to_string_lossy()))
            .unwrap_or_else(|| "tmp".to_string()),
    );
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    fn tmp_dir(name: &str) -> std::path::PathBuf {
        let mut d = env::temp_dir();
        d.push(format!("qv-app-settings-test-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn load_missing_file_returns_default() {
        let dir = tmp_dir("missing");
        let s = AppSettings::load(&dir);
        assert_eq!(s, AppSettings::default());
        assert!(s.coverflow_enabled);
    }

    #[test]
    fn save_then_load_roundtrip() {
        let dir = tmp_dir("roundtrip");
        let s = AppSettings { coverflow_enabled: false };
        s.save(&dir).unwrap();
        let loaded = AppSettings::load(&dir);
        assert_eq!(loaded, s);
    }

    #[test]
    fn malformed_json_falls_back_to_default() {
        let dir = tmp_dir("malformed");
        fs::write(dir.join("app_settings.json"), b"{not json").unwrap();
        let s = AppSettings::load(&dir);
        assert_eq!(s, AppSettings::default());
    }

    #[test]
    fn missing_field_uses_default() {
        let dir = tmp_dir("partial");
        fs::write(dir.join("app_settings.json"), b"{}").unwrap();
        let s = AppSettings::load(&dir);
        assert!(s.coverflow_enabled);
    }
}
