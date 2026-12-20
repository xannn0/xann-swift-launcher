//! Modrinth performance mod set, ported from swift_core::mods + install_mods.
//! SHA-512 is verified before any jar is kept; unverifiable files are refused.
use crate::{Error, Result};
use futures_util::StreamExt;
use serde_json::{json, Value};
use sha2::{Digest, Sha512};
use std::collections::HashSet;
use std::path::Path;
use tokio::io::AsyncWriteExt;

pub const MODRINTH_API: &str = "https://api.modrinth.com";
pub const MANIFEST_NAME: &str = "swift_mods.json";
pub const CORE_MOD: &str = "sodium";
const MAX_MOD_BYTES: u64 = 64 * 1024 * 1024;

/// (Modrinth slug, label, what it does). Sodium is always installed.
/// Dynamic FPS is left out on mobile: there is no unfocused-window case to save power in, and
/// launcher-written configs for it have crashed newer builds.
pub const MODS: &[(&str, &str, &str)] = &[
    ("sodium", "Sodium", "New rendering engine - the biggest FPS gain"),
    ("lithium", "Lithium", "Faster game logic (ticks, physics, AI)"),
    ("ferrite-core", "FerriteCore", "Lower memory use"),
    ("entityculling", "Entity Culling", "Skips drawing entities you cannot see"),
    ("immediatelyfast", "ImmediatelyFast", "Faster HUD, text and entity rendering"),
    ("modernfix", "ModernFix", "Faster startup, less memory"),
    ("moreculling", "More Culling", "Skips drawing more block faces you cannot see"),
    ("sodium-extra", "Sodium Extra", "Extra switches for animations, particles and fog"),
];
pub const CULLING_EXTRAS: [&str; 2] = ["moreculling", "sodium-extra"];

pub fn mods_for(culling_extras: bool) -> Vec<String> {
    MODS.iter().map(|m| m.0).filter(|s| culling_extras || !CULLING_EXTRAS.contains(s)).map(String::from).collect()
}

fn list_has(v: &Value, wanted: &str) -> bool {
    match v.as_array() {
        Some(a) => a.iter().any(|x| x.as_str() == Some(wanted)),
        None => true, // field missing: trust the server-side filter
    }
}

/// Best build for `game` on `loader`: stable beats beta, newest wins, alpha never chosen.
pub fn choose_best(versions: &[Value], game: &str, loader: &str) -> Option<Value> {
    let mut ok: Vec<&Value> = versions
        .iter()
        .filter(|v| list_has(&v["game_versions"], game) && list_has(&v["loaders"], loader))
        .collect();
    ok.sort_by(|a, b| b["date_published"].as_str().unwrap_or("").cmp(a["date_published"].as_str().unwrap_or("")));
    for kind in ["release", "beta"] {
        if let Some(v) = ok.iter().find(|v| v["version_type"].as_str() == Some(kind)) {
            return Some((*v).clone());
        }
    }
    None
}

pub fn safe_jar_name(name: &str) -> Result<String> {
    let ok = !name.is_empty() && name.ends_with(".jar") && !name.contains(['/', '\\', '\0']) && !name.contains("..");
    if ok { Ok(name.to_string()) } else { Err(Error::Other(format!("Unexpected mod file name: {name:?}"))) }
}

/// Drops mods another chosen mod declares incompatible. Sodium is never dropped.
pub fn drop_incompatible(chosen: &mut Vec<Value>, core_pid: &str, log: &dyn Fn(&str)) {
    let mut remove: HashSet<String> = HashSet::new();
    for v in chosen.iter() {
        for dep in v["dependencies"].as_array().into_iter().flatten() {
            if dep["dependency_type"].as_str() == Some("incompatible") {
                if let Some(bad) = dep["project_id"].as_str() {
                    if bad != core_pid && bad != v["project_id"].as_str().unwrap_or("") {
                        remove.insert(bad.to_string());
                    }
                }
            }
        }
    }
    chosen.retain(|v| {
        let pid = v["project_id"].as_str().unwrap_or("");
        if remove.contains(pid) {
            log(&format!("  - removed {} (incompatible with another mod)", v["name"].as_str().unwrap_or(pid)));
            false
        } else {
            true
        }
    });
}

fn pct(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

async fn get_json(c: &reqwest::Client, url: &str) -> Result<Option<Value>> {
    let r = c.get(url).send().await?;
    if r.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    Ok(Some(r.error_for_status()?.json().await?))
}

async fn pick_version(c: &reqwest::Client, api: &str, project: &str, game: &str, loader: &str) -> Result<Option<Value>> {
    let url = format!(
        "{api}/v2/project/{}/version?loaders={}&game_versions={}",
        pct(project), pct(&format!("[\"{loader}\"]")), pct(&format!("[\"{game}\"]"))
    );
    Ok(get_json(c, &url).await?.and_then(|l| choose_best(l.as_array().map_or(&[], |a| a), game, loader)))
}

/// Chosen versions including required dependencies, in install order.
pub async fn resolve_mods(
    c: &reqwest::Client, api: &str, game: &str, loader: &str, slugs: &[String], log: &dyn Fn(&str),
) -> Result<Vec<Value>> {
    let mut chosen = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut tried: HashSet<String> = HashSet::new();
    let mut queue: std::collections::VecDeque<String> = slugs.iter().cloned().collect();
    let mut core_pid = String::new();
    while let Some(project) = queue.pop_front() {
        if !tried.insert(project.clone()) {
            continue;
        }
        let Some(version) = pick_version(c, api, &project, game, loader).await? else {
            if project == CORE_MOD {
                return Err(Error::Other(format!("Sodium has no build for Minecraft {game}.")));
            }
            log(&format!("  - skipped {project} (no build for {game})"));
            continue;
        };
        let pid = version["project_id"].as_str().unwrap_or("").to_string();
        if pid.is_empty() || !seen.insert(pid.clone()) {
            continue;
        }
        if project == CORE_MOD {
            core_pid = pid.clone();
        }
        for dep in version["dependencies"].as_array().into_iter().flatten() {
            if dep["dependency_type"].as_str() == Some("required") {
                if let Some(id) = dep["project_id"].as_str() {
                    queue.push_back(id.to_string());
                }
            }
        }
        chosen.push(version);
    }
    drop_incompatible(&mut chosen, &core_pid, log);
    Ok(chosen)
}

fn primary_file(v: &Value) -> Result<&Value> {
    let files = v["files"].as_array().filter(|f| !f.is_empty()).ok_or_else(|| {
        Error::Other(format!("Mod {} has no downloadable file.", v["name"].as_str().unwrap_or("?")))
    })?;
    Ok(files.iter().find(|f| f["primary"].as_bool() == Some(true)).unwrap_or(&files[0]))
}

async fn sha512_file(path: &Path) -> Option<String> {
    let p = path.to_owned();
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let mut f = std::fs::File::open(p).ok()?;
        let mut h = Sha512::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = f.read(&mut buf).ok()?;
            if n == 0 { break; }
            h.update(&buf[..n]);
        }
        Some(hex::encode(h.finalize()))
    })
    .await
    .ok()
    .flatten()
}

/// Streams to a .part file while hashing; keeps the jar only if SHA-512 matches. (name, fresh)
async fn download_verified(c: &reqwest::Client, file: &Value, dir: &Path, log: &dyn Fn(&str)) -> Result<(String, bool)> {
    let name = safe_jar_name(file["filename"].as_str().unwrap_or(""))?;
    let expected = file["hashes"]["sha512"].as_str().map(str::to_ascii_lowercase).ok_or_else(|| {
        Error::Other(format!("No checksum published for {name}; refusing to install it."))
    })?;
    let dest = dir.join(&name);
    if dest.is_file() && sha512_file(&dest).await.as_deref() == Some(expected.as_str()) {
        return Ok((name, false));
    }
    let url = file["url"].as_str().ok_or_else(|| Error::Other(format!("No download URL for {name}")))?;
    let tmp = dir.join(format!("{name}.part"));
    let resp = c.get(url).send().await?.error_for_status()?;
    let mut stream = resp.bytes_stream();
    let mut out = tokio::fs::File::create(&tmp).await?;
    let mut h = Sha512::new();
    let mut total = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        total += chunk.len() as u64;
        if total > MAX_MOD_BYTES {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(Error::Other(format!("{name} is larger than the {} MB limit.", MAX_MOD_BYTES >> 20)));
        }
        h.update(&chunk);
        out.write_all(&chunk).await?;
    }
    out.flush().await?;
    if hex::encode(h.finalize()) != expected {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(Error::Other(format!("Checksum mismatch for {name} - download was corrupted or tampered with.")));
    }
    tokio::fs::rename(&tmp, &dest).await?;
    log(&format!("  + downloaded {name}"));
    Ok((name, true))
}

/// Installs the resolved set into `<game_dir>/mods`, removes only files Swift installed
/// earlier and no longer needs, and records the result in swift_mods.json.
pub async fn install_mods(
    c: &reqwest::Client, api: &str, game_dir: &Path, game: &str, slugs: &[String],
    log: &dyn Fn(&str), progress: &dyn Fn(f32),
) -> Result<Vec<String>> {
    let mods_dir = game_dir.join("mods");
    tokio::fs::create_dir_all(&mods_dir).await?;
    let manifest = game_dir.join(MANIFEST_NAME);
    let old: Vec<String> = tokio::fs::read(&manifest).await.ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v["files"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()))
        .unwrap_or_default();

    log(&format!("Finding mods for Minecraft {game}..."));
    let chosen = resolve_mods(c, api, game, "fabric", slugs, log).await?;
    progress(0.15);
    let mut installed = Vec::new();
    for (i, v) in chosen.iter().enumerate() {
        let (name, fresh) = download_verified(c, primary_file(v)?, &mods_dir, log).await?;
        if !fresh { log(&format!("  = up to date {name}")); }
        installed.push(name);
        progress(0.15 + 0.7 * (i + 1) as f32 / chosen.len().max(1) as f32);
    }
    for name in old {
        if !installed.contains(&name) {
            if let Ok(safe) = safe_jar_name(&name) {
                let p = mods_dir.join(&safe);
                if p.is_file() && tokio::fs::remove_file(&p).await.is_ok() {
                    log(&format!("  - removed old {safe}"));
                }
            }
        }
    }
    let text = serde_json::to_string_pretty(&json!({ "game_version": game, "files": installed }))?;
    let tmp = game_dir.join(format!("{MANIFEST_NAME}.tmp"));
    tokio::fs::write(&tmp, text).await?;
    tokio::fs::rename(&tmp, &manifest).await?;
    Ok(installed)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn v(date: &str, kind: &str, games: &[&str]) -> Value {
        json!({"date_published": date, "version_type": kind, "game_versions": games, "loaders": ["fabric"]})
    }
    #[test]
    fn stable_beats_beta_beats_alpha_and_newest_wins() {
        let list = vec![v("2026-01-01", "release", &["1.21.1"]), v("2026-02-01", "beta", &["1.21.1"]),
                        v("2026-03-01", "alpha", &["1.21.1"]), v("2026-01-15", "release", &["1.21.1"])];
        assert_eq!(choose_best(&list, "1.21.1", "fabric").unwrap()["date_published"], "2026-01-15");
        assert_eq!(choose_best(&list[1..2], "1.21.1", "fabric").unwrap()["version_type"], "beta");
        assert!(choose_best(&list[2..3], "1.21.1", "fabric").is_none());
        assert!(choose_best(&list, "1.19", "fabric").is_none());
    }
    #[test]
    fn jar_names_are_validated() {
        assert!(safe_jar_name("sodium-1.0.jar").is_ok());
        for bad in ["", "a.txt", "../x.jar", "a/b.jar", "a\\b.jar", "x..jar"] {
            assert!(safe_jar_name(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn incompatible_mods_are_dropped_but_sodium_survives() {
        let mut chosen = vec![
            json!({"project_id": "A", "name": "A", "dependencies": [{"dependency_type": "incompatible", "project_id": "B"},
                                                                     {"dependency_type": "incompatible", "project_id": "SOD"}]}),
            json!({"project_id": "B", "name": "B", "dependencies": []}),
            json!({"project_id": "SOD", "name": "Sodium", "dependencies": []}),
        ];
        drop_incompatible(&mut chosen, "SOD", &|_| {});
        let ids: Vec<_> = chosen.iter().map(|v| v["project_id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["A", "SOD"]);
    }
    #[test]
    fn mod_set_toggle() {
        assert!(mods_for(true).contains(&"sodium-extra".to_string()));
        let lean = mods_for(false);
        assert!(!lean.contains(&"sodium-extra".to_string()) && lean.contains(&"sodium".to_string()));
        assert!(!mods_for(true).contains(&"dynamic-fps".to_string()));
    }
}
