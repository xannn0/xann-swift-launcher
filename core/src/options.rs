//! options.txt handling, ported from swift_core. Never clobbers a player's own file.
use crate::{Error, Result};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

const BACKUP_SUFFIX: &str = ".swift-backup";

/// Writes `settings` as a brand-new options.txt, only if none exists. True if written.
pub fn write_first_launch_options(game_dir: &Path, options: &[(&str, &str)]) -> Result<bool> {
    use std::io::Write as _;
    let path = game_dir.join("options.txt");
    let mut text = String::new();
    for (k, v) in options {
        let _ = writeln!(text, "{k}:{v}");
    }
    fs::create_dir_all(game_dir)?;
    match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(mut f) => {
            f.write_all(text.as_bytes())?;
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(Error::Io(e)),
    }
}

/// Merges `settings` into options.txt: listed keys replaced or added, every other line kept.
/// Copies the original once to options.txt.swift-backup. Call only while the game is closed.
pub fn apply_video_options(game_dir: &Path, settings: &[(&str, &str)]) -> Result<usize> {
    let path = game_dir.join("options.txt");
    let existing = fs::read_to_string(&path).unwrap_or_default();
    if path.exists() {
        let backup = game_dir.join(format!("options.txt{BACKUP_SUFFIX}"));
        if !backup.exists() {
            fs::copy(&path, &backup)?;
        }
    }
    let mut done: HashSet<&str> = HashSet::new();
    let mut text = String::with_capacity(existing.len() + 128);
    for line in existing.lines() {
        let key = line.split(':').next().unwrap_or("");
        match settings.iter().find(|(k, _)| *k == key) {
            Some((k, v)) => {
                if done.insert(k) {
                    let _ = writeln!(text, "{k}:{v}");
                }
            }
            None => {
                let _ = writeln!(text, "{line}");
            }
        }
    }
    for (k, v) in settings {
        if done.insert(k) {
            let _ = writeln!(text, "{k}:{v}");
        }
    }
    fs::create_dir_all(game_dir)?;
    let tmp = game_dir.join("options.txt.swift-tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, &path)?;
    Ok(settings.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("swift-mobile-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        p
    }
    #[test]
    fn first_launch_never_overwrites() {
        let d = tmp("first");
        assert!(write_first_launch_options(&d, &[("renderDistance", "4")]).unwrap());
        fs::write(d.join("options.txt"), "renderDistance:20\n").unwrap();
        assert!(!write_first_launch_options(&d, &[("renderDistance", "4")]).unwrap());
        assert_eq!(fs::read_to_string(d.join("options.txt")).unwrap(), "renderDistance:20\n");
        let _ = fs::remove_dir_all(&d);
    }
    #[test]
    fn apply_merges_keeps_other_lines_and_backs_up_once() {
        let d = tmp("apply");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("options.txt"), "lang:en_us\nrenderDistance:20\nfov:0.5\n").unwrap();
        apply_video_options(&d, &[("renderDistance", "6"), ("ao", "false")]).unwrap();
        let t = fs::read_to_string(d.join("options.txt")).unwrap();
        assert!(t.contains("lang:en_us") && t.contains("fov:0.5"));
        assert!(t.contains("renderDistance:6") && !t.contains("renderDistance:20"));
        assert!(t.contains("ao:false"));
        apply_video_options(&d, &[("renderDistance", "8")]).unwrap();
        let backup = fs::read_to_string(d.join("options.txt.swift-backup")).unwrap();
        assert!(backup.contains("renderDistance:20")); // original, not the first rewrite
        let _ = fs::remove_dir_all(&d);
    }
}
