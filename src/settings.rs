//! Small persisted launcher settings and the launcher's own data folder.
//! (Minecraft worlds and profiles are NOT stored here; those stay in the .minecraft folder.)

use crate::Res;
use serde_json::{json, Value};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub check_on_startup: bool,
    /// Interface zoom, 0.8 - 1.4 (handy on small or high-DPI laptop screens).
    pub ui_scale: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { check_on_startup: true, ui_scale: 1.0 }
    }
}

/// Folder for Swift Launcher's own files (settings, downloaded updates).
pub fn data_dir() -> PathBuf {
    let home = || env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default();
    if cfg!(target_os = "windows") {
        env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(home).join("SwiftLauncher")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/SwiftLauncher")
    } else {
        env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home().join(".config"))
            .join("swift-launcher")
    }
}

pub fn settings_path() -> PathBuf {
    data_dir().join("settings.json")
}

pub fn load() -> Settings {
    load_from(&settings_path())
}

pub fn save(s: &Settings) -> Res<()> {
    save_to(&settings_path(), s)
}

/// A missing or damaged file silently gives the defaults; settings must never block startup.
pub fn load_from(path: &Path) -> Settings {
    let mut s = Settings::default();
    if let Some(v) = fs::read(path).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
        if let Some(b) = v["check_on_startup"].as_bool() {
            s.check_on_startup = b;
        }
        if let Some(f) = v["ui_scale"].as_f64() {
            s.ui_scale = (f as f32).clamp(0.8, 1.4);
        }
    }
    s
}

pub fn save_to(path: &Path, s: &Settings) -> Res<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {}", dir.display(), e))?;
    }
    let tmp = PathBuf::from(format!("{}.tmp", path.display()));
    let text = serde_json::to_string_pretty(&json!({ "check_on_startup": s.check_on_startup, "ui_scale": s.ui_scale })).map_err(|e| e.to_string())?;
    fs::write(&tmp, text).map_err(|e| format!("Could not save settings: {}", e))?;
    fs::rename(&tmp, path).map_err(|e| format!("Could not save settings: {}", e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let p = env::temp_dir().join(format!("swift-settings-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&p);
        p
    }

    #[test]
    fn defaults_when_missing_or_damaged() {
        let d = temp("missing");
        assert_eq!(load_from(&d.join("settings.json")), Settings::default());
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("settings.json"), "{ not json").unwrap();
        assert_eq!(load_from(&d.join("settings.json")), Settings::default());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn round_trip() {
        let d = temp("rt");
        let p = d.join("sub").join("settings.json");
        save_to(&p, &Settings { check_on_startup: false, ui_scale: 0.9 }).unwrap();
        let l = load_from(&p);
        assert!(!l.check_on_startup && (l.ui_scale - 0.9).abs() < 1e-6);
        save_to(&p, &Settings::default()).unwrap();
        assert_eq!(load_from(&p), Settings::default());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn scale_is_clamped() {
        let d = temp("scale");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("s.json"), r#"{"ui_scale": 99}"#).unwrap();
        assert_eq!(load_from(&d.join("s.json")).ui_scale, 1.4);
        fs::write(d.join("s.json"), r#"{"ui_scale": 0.1}"#).unwrap();
        assert_eq!(load_from(&d.join("s.json")).ui_scale, 0.8);
        let _ = fs::remove_dir_all(&d);
    }
}
