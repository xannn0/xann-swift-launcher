//! Small persisted launcher settings and the launcher's own data folder.
//! (Minecraft worlds and profiles are NOT stored here; those stay in the .minecraft folder.)

use crate::game_watch::AfterLaunch;
use crate::performance::JvmProfile;
use crate::uimode::UiMode;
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
    /// Offline player name from the last session.
    pub player_name: String,
    /// Memory chosen by the user in GB; None means "use the recommended amount".
    pub ram_gb: Option<u32>,
    /// Use CPU/GPU class as well as RAM when choosing the automatic heap size.
    pub tier_tuning: bool,
    /// The selected modpack; None means the selected Swift profile.
    pub active_pack: Option<String>,
    /// Which JVM flag set launches use.
    pub jvm_profile: JvmProfile,
    /// Include More Culling and Sodium Extra when installing.
    pub culling_extras: bool,
    /// Write video settings for this computer into a profile that has none yet.
    pub first_launch_video: bool,
    /// Run the game with high CPU priority (Windows).
    pub high_priority: bool,
    /// Prefer the high-performance GPU for the game (Windows).
    pub gpu_preference: bool,
    /// Stop interface animations while the game runs.
    pub pause_while_playing: bool,
    /// What the window does after the game starts.
    pub after_launch: AfterLaunch,
    /// Launch with the benchmark winner when one is saved for this exact machine.
    pub use_benchmarked: bool,
    /// Where the player keeps PresentMon; None looks in the launcher data folder.
    pub presentmon_path: Option<String>,
    /// How much motion and decoration the window uses.
    pub ui_mode: UiMode,
    /// Frees the launcher's own memory when the computer is almost out of RAM.
    pub auto_free_ram: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { check_on_startup: true, ui_scale: 1.0, player_name: "Player".into(), ram_gb: None, tier_tuning: true, active_pack: None, jvm_profile: JvmProfile::default(), culling_extras: true, first_launch_video: true, high_priority: false, gpu_preference: true, pause_while_playing: true, after_launch: AfterLaunch::default(), use_benchmarked: false, presentmon_path: None, ui_mode: UiMode::default(), auto_free_ram: true }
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
        if let Some(n) = v["player_name"].as_str() {
            s.player_name = n.chars().take(16).collect();
        }
        s.active_pack = v["active_pack"].as_str().map(String::from);
        s.ram_gb = v["ram_gb"].as_u64().map(|r| r.clamp(2, 8) as u32);
        if let Some(enabled) = v["tier_tuning"].as_bool() { s.tier_tuning = enabled; }
        if let Some(p) = v["jvm_profile"].as_str().and_then(JvmProfile::from_key) { s.jvm_profile = p; }
        if let Some(b) = v["culling_extras"].as_bool() { s.culling_extras = b; }
        if let Some(b) = v["first_launch_video"].as_bool() { s.first_launch_video = b; }
        if let Some(b) = v["high_priority"].as_bool() { s.high_priority = b; }
        if let Some(b) = v["gpu_preference"].as_bool() { s.gpu_preference = b; }
        if let Some(b) = v["pause_while_playing"].as_bool() { s.pause_while_playing = b; }
        if let Some(b) = v["auto_free_ram"].as_bool() { s.auto_free_ram = b; }
        if let Some(a) = v["after_launch"].as_str().and_then(AfterLaunch::from_key) { s.after_launch = a; }
        if let Some(b) = v["use_benchmarked"].as_bool() { s.use_benchmarked = b; }
        if let Some(m) = v["ui_mode"].as_str().and_then(UiMode::from_key) { s.ui_mode = m; }
        s.presentmon_path = v["presentmon_path"].as_str().filter(|p| !p.is_empty()).map(String::from);
    }
    s
}

pub fn save_to(path: &Path, s: &Settings) -> Res<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {}", dir.display(), e))?;
    }
    let tmp = PathBuf::from(format!("{}.tmp", path.display()));
    let text = serde_json::to_string_pretty(&json!({ "check_on_startup": s.check_on_startup, "ui_scale": s.ui_scale, "player_name": s.player_name, "ram_gb": s.ram_gb, "tier_tuning": s.tier_tuning, "active_pack": s.active_pack, "jvm_profile": s.jvm_profile.key(), "culling_extras": s.culling_extras, "first_launch_video": s.first_launch_video, "high_priority": s.high_priority, "gpu_preference": s.gpu_preference, "pause_while_playing": s.pause_while_playing, "after_launch": s.after_launch.key(), "use_benchmarked": s.use_benchmarked, "presentmon_path": s.presentmon_path, "ui_mode": s.ui_mode.key(), "auto_free_ram": s.auto_free_ram })).map_err(|e| e.to_string())?;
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
        save_to(&p, &Settings { check_on_startup: false, ui_scale: 0.9, player_name: "Alex".into(), ram_gb: Some(6), active_pack: Some("demo-1.21.1".into()), tier_tuning: true, jvm_profile: JvmProfile::TunedG1, culling_extras: false, first_launch_video: false, high_priority: true, gpu_preference: false, pause_while_playing: false, after_launch: AfterLaunch::Minimize, use_benchmarked: true, presentmon_path: Some("C:/tools/PresentMon.exe".into()), ui_mode: UiMode::Lite, auto_free_ram: false }).unwrap();
        let l = load_from(&p);
        assert!(!l.check_on_startup && (l.ui_scale - 0.9).abs() < 1e-6);
        assert_eq!((l.player_name.as_str(), l.ram_gb), ("Alex", Some(6)));
        assert_eq!(l.active_pack.as_deref(), Some("demo-1.21.1"));
        assert_eq!(l.jvm_profile, JvmProfile::TunedG1);
        assert!(!l.culling_extras && !l.first_launch_video);
        assert!(l.high_priority && !l.gpu_preference);
        assert!(!l.pause_while_playing && l.after_launch == AfterLaunch::Minimize && !l.auto_free_ram);
        assert!(l.use_benchmarked);
        assert_eq!(l.ui_mode, UiMode::Lite);
        assert_eq!(l.presentmon_path.as_deref(), Some("C:/tools/PresentMon.exe"));
        save_to(&p, &Settings::default()).unwrap();
        assert_eq!(load_from(&p), Settings::default());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn old_settings_files_get_defaults_for_new_fields() {
        let d = temp("old");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("s.json"), r#"{"check_on_startup": false, "player_name": "Alex"}"#).unwrap();
        let expected = Settings { check_on_startup: false, player_name: "Alex".into(), ..Settings::default() };
        assert_eq!(load_from(&d.join("s.json")), expected);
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
