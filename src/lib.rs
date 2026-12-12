//! Swift Launcher core: installs a lean FPS profile into the official Minecraft Launcher.
//!
//! 1. Picks the newest Minecraft version that Sodium supports (or the one you choose).
//! 2. Installs the Fabric loader for it (official Fabric metadata).
//! 3. Downloads a lean set of performance mods from Modrinth into a separate "swift"
//!    game folder, verifying each file's SHA-512 before it is kept.
//! 4. Writes FPS-friendly video settings (first install only).
//! 5. Adds a "Swift" profile with tuned Java arguments to the official launcher.
//!
//! You then pick "Swift" in the normal Minecraft Launcher and press Play, signing in with
//! your own Microsoft account. Nothing runs in the background while you play.

pub mod settings;
pub mod update;

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha512};
use std::collections::HashSet;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const APP_NAME: &str = "Swift Launcher";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const PROFILE_KEY: &str = "swift-launcher";
pub const PROFILE_NAME: &str = "Swift";
pub const GAME_DIR_NAME: &str = "swift";
pub const MANIFEST_NAME: &str = "swift_mods.json";
const BACKUP_SUFFIX: &str = ".swift-backup";
const MAX_MOD_BYTES: u64 = 64 * 1024 * 1024;

const CORE_MOD: &str = "sodium";
/// Lean client-side performance mods: (Modrinth slug, label, what it does).
/// Sodium is always installed; the others can be switched off and are skipped
/// automatically when they have no build for the chosen Minecraft version.
pub const MODS: &[(&str, &str, &str)] = &[
    ("sodium", "Sodium", "New rendering engine - the biggest FPS gain"),
    ("lithium", "Lithium", "Faster game logic (ticks, physics, AI)"),
    ("ferrite-core", "FerriteCore", "Lower memory use"),
    ("entityculling", "Entity Culling", "Skips drawing entities you cannot see"),
    ("immediatelyfast", "ImmediatelyFast", "Faster HUD, text and entity rendering"),
    ("modernfix", "ModernFix", "Faster startup, less memory"),
    ("dynamic-fps", "Dynamic FPS", "Cuts CPU/GPU use when the window is unfocused"),
];

pub fn default_mods() -> Vec<String> {
    MODS.iter().map(|m| m.0.to_string()).collect()
}

/// Written only if the swift folder has no options.txt yet.
const FPS_OPTIONS: &[(&str, &str)] = &[
    ("renderDistance", "8"),
    ("simulationDistance", "6"),
    ("graphicsMode", "0"),
    ("maxFps", "260"),
    ("enableVsync", "false"),
    ("particles", "2"),
    ("entityShadows", "false"),
    ("renderClouds", "\"false\""),
    ("biomeBlendRadius", "0"),
    ("ao", "false"),
];

pub type Res<T> = Result<T, String>;

// ------------------------------------------------------------------ settings / helpers

pub struct Config {
    pub fabric_meta: String,
    pub modrinth_api: String,
}

impl Config {
    pub fn from_env() -> Self {
        let get = |k: &str, d: &str| env::var(k).unwrap_or_else(|_| d.into()).trim_end_matches('/').to_string();
        Config {
            fabric_meta: get("SWIFT_FABRIC_META", "https://meta.fabricmc.net"),
            modrinth_api: get("SWIFT_MODRINTH_API", "https://api.modrinth.com"),
        }
    }
}

fn pct(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => {
                let _ = write!(out, "%{:02X}", b);
            }
        }
    }
    out
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{:02x}", b);
    }
    s
}

fn sha512_hex(data: &[u8]) -> String {
    hex(&Sha512::digest(data))
}

fn sha512_file(path: &Path) -> Option<String> {
    let mut f = fs::File::open(path).ok()?;
    let mut h = Sha512::new();
    let mut buf = [0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Some(hex(&h.finalize()))
}

/// UTC timestamp like 2026-12-12T03:20:00.000Z (the format the official launcher uses).
fn iso_now() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // civil-from-days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.000Z", y, m, d, rem / 3600, rem % 3600 / 60, rem % 60)
}

pub fn minecraft_dir() -> PathBuf {
    if cfg!(target_os = "windows") {
        let base = env::var_os("APPDATA").map(PathBuf::from).or_else(home_dir).unwrap_or_default();
        base.join(".minecraft")
    } else if cfg!(target_os = "macos") {
        home_dir().unwrap_or_default().join("Library/Application Support/minecraft")
    } else {
        home_dir().unwrap_or_default().join(".minecraft")
    }
}

fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")).map(PathBuf::from)
}

/// Total RAM in GB; falls back to 8 if it cannot be read.
pub fn total_ram_gb() -> f64 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(s) = fs::read_to_string("/proc/meminfo") {
            for line in s.lines() {
                if let Some(rest) = line.strip_prefix("MemTotal:") {
                    if let Some(kb) = rest.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()) {
                        return kb / 1024.0 / 1024.0;
                    }
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(o) = std::process::Command::new("sysctl").args(["-n", "hw.memsize"]).output() {
            if let Ok(b) = String::from_utf8_lossy(&o.stdout).trim().parse::<f64>() {
                return b / 1024.0 / 1024.0 / 1024.0;
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        #[repr(C)]
        struct MemoryStatusEx {
            length: u32,
            load: u32,
            total_phys: u64,
            avail_phys: u64,
            total_page: u64,
            avail_page: u64,
            total_virtual: u64,
            avail_virtual: u64,
            avail_ext: u64,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GlobalMemoryStatusEx(buf: *mut MemoryStatusEx) -> i32;
        }
        let mut st = MemoryStatusEx {
            length: std::mem::size_of::<MemoryStatusEx>() as u32,
            load: 0,
            total_phys: 0,
            avail_phys: 0,
            total_page: 0,
            avail_page: 0,
            total_virtual: 0,
            avail_virtual: 0,
            avail_ext: 0,
        };
        // SAFETY: st is a correctly sized, initialised MEMORYSTATUSEX with `length` set.
        if unsafe { GlobalMemoryStatusEx(&mut st) } != 0 {
            return st.total_phys as f64 / 1024.0 / 1024.0 / 1024.0;
        }
    }
    8.0
}

/// More RAM does not mean more FPS: oversized heaps cause longer GC pauses.
pub fn recommended_ram_gb(total: f64) -> u32 {
    if total >= 16.0 {
        4
    } else if total >= 8.0 {
        3
    } else {
        2
    }
}

fn java_args(ram: u32) -> String {
    format!(
        "-Xmx{r}G -Xms{r}G -XX:+UnlockExperimentalVMOptions -XX:+UseG1GC -XX:G1NewSizePercent=20 \
         -XX:G1ReservePercent=20 -XX:MaxGCPauseMillis=50 -XX:G1HeapRegionSize=32M \
         -XX:+ParallelRefProcEnabled -XX:+DisableExplicitGC",
        r = ram
    )
}

fn write_json_atomic(path: &Path, data: &Value) -> Res<()> {
    let tmp = PathBuf::from(format!("{}.tmp", path.display()));
    let text = serde_json::to_string_pretty(data).map_err(|e| e.to_string())?;
    fs::write(&tmp, text).map_err(|e| format!("Could not write {}: {}", tmp.display(), e))?;
    fs::rename(&tmp, path).map_err(|e| format!("Could not replace {}: {}", path.display(), e))
}

// ------------------------------------------------------------------ networking

pub struct Net {
    agent: ureq::Agent,
}

impl Net {
    pub fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            .user_agent(&format!("SwiftLauncher/{} (personal FPS profile installer)", APP_VERSION))
            .timeout_connect(Duration::from_secs(15))
            .timeout(Duration::from_secs(120))
            .try_proxy_from_env(true)
            .build();
        Net { agent }
    }

    /// GET with up to 3 attempts. Returns Ok(None) on HTTP 404.
    fn get(&self, url: &str) -> Res<Option<Vec<u8>>> {
        let mut last = String::new();
        for _ in 0..3 {
            match self.agent.get(url).call() {
                Ok(resp) => {
                    let mut buf = Vec::new();
                    resp.into_reader()
                        .take(MAX_MOD_BYTES + 1)
                        .read_to_end(&mut buf)
                        .map_err(|e| format!("Download from {} was interrupted: {}", url, e))?;
                    if buf.len() as u64 > MAX_MOD_BYTES {
                        return Err(format!("{} is unexpectedly large; refusing it.", url));
                    }
                    return Ok(Some(buf));
                }
                Err(ureq::Error::Status(404, _)) => return Ok(None),
                Err(e) => last = e.to_string(),
            }
        }
        Err(format!("Could not reach {} ({}). Check your internet connection.", url, last))
    }

    fn json(&self, url: &str) -> Res<Value> {
        let body = self.get(url)?.ok_or_else(|| format!("{} was not found.", url))?;
        serde_json::from_slice(&body).map_err(|_| format!("Got an unreadable reply from {}", url))
    }
}

// ------------------------------------------------------------------ Fabric / Modrinth

fn stable_game_versions(net: &Net, cfg: &Config) -> Res<Vec<String>> {
    let v = net.json(&format!("{}/v2/versions/game", cfg.fabric_meta))?;
    Ok(v.as_array()
        .map(|a| {
            a.iter()
                .filter(|x| x["stable"].as_bool() == Some(true))
                .filter_map(|x| x["version"].as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default())
}

fn latest_loader(net: &Net, cfg: &Config) -> Res<String> {
    let v = net.json(&format!("{}/v2/versions/loader", cfg.fabric_meta))?;
    v.as_array()
        .and_then(|a| a.iter().find(|x| x["stable"].as_bool() == Some(true)))
        .and_then(|x| x["version"].as_str().map(String::from))
        .ok_or_else(|| "Fabric has no stable loader release right now.".to_string())
}

/// Stable Minecraft versions (newest first) that have a Fabric build of Sodium.
pub fn supported_versions(net: &Net, cfg: &Config) -> Res<Vec<String>> {
    let url = format!("{}/v2/project/{}/version?loaders={}", cfg.modrinth_api, CORE_MOD, pct("[\"fabric\"]"));
    let sodium = net.json(&url)?;
    let mut have: HashSet<String> = HashSet::new();
    for v in sodium.as_array().into_iter().flatten() {
        for g in v["game_versions"].as_array().into_iter().flatten() {
            if let Some(s) = g.as_str() {
                have.insert(s.to_string());
            }
        }
    }
    Ok(stable_game_versions(net, cfg)?.into_iter().filter(|g| have.contains(g)).collect())
}

pub fn valid_game_version(v: &str) -> bool {
    !v.is_empty() && v.len() <= 32 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
}

fn pick_mod_version(net: &Net, cfg: &Config, project: &str, game: &str) -> Res<Option<Value>> {
    let url = format!(
        "{}/v2/project/{}/version?loaders={}&game_versions={}",
        cfg.modrinth_api,
        pct(project),
        pct("[\"fabric\"]"),
        pct(&format!("[\"{}\"]", game))
    );
    let list = match net.get(&url)? {
        None => return Ok(None),
        Some(b) => serde_json::from_slice::<Value>(&b).map_err(|_| format!("Unreadable reply for mod {}", project))?,
    };
    let arr = list.as_array().cloned().unwrap_or_default();
    for wanted in ["release", "beta"] {
        // Modrinth lists newest first.
        if let Some(v) = arr.iter().find(|v| v["version_type"].as_str() == Some(wanted)) {
            return Ok(Some(v.clone()));
        }
    }
    Ok(None)
}

/// Returns the chosen versions (including required dependencies), keyed in order.
fn resolve_mods(net: &Net, cfg: &Config, game: &str, slugs: &[String], log: &dyn Fn(&str)) -> Res<Vec<Value>> {
    let mut chosen: Vec<Value> = Vec::new();
    let mut seen_projects: HashSet<String> = HashSet::new();
    let mut tried: HashSet<String> = HashSet::new();
    let mut queue: Vec<String> = slugs.to_vec();
    let mut core_pid = String::new();

    while !queue.is_empty() {
        let project = queue.remove(0);
        if !tried.insert(project.clone()) {
            continue;
        }
        let version = match pick_mod_version(net, cfg, &project, game)? {
            Some(v) => v,
            None => {
                if project == CORE_MOD {
                    return Err(format!("Sodium has no build for Minecraft {}.", game));
                }
                log(&format!("  - skipped {} (no build for {})", project, game));
                continue;
            }
        };
        let pid = version["project_id"].as_str().unwrap_or("").to_string();
        if pid.is_empty() || !seen_projects.insert(pid.clone()) {
            continue;
        }
        if project == CORE_MOD {
            core_pid = pid.clone();
        }
        for dep in version["dependencies"].as_array().into_iter().flatten() {
            if dep["dependency_type"].as_str() == Some("required") {
                if let Some(id) = dep["project_id"].as_str() {
                    queue.push(id.to_string());
                }
            }
        }
        chosen.push(version);
    }

    // Drop any mod that another chosen mod declares incompatible. Sodium is never dropped.
    let mut remove: HashSet<String> = HashSet::new();
    for v in &chosen {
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
    Ok(chosen)
}

fn primary_file(version: &Value) -> Res<&Value> {
    let files = version["files"].as_array().filter(|f| !f.is_empty()).ok_or_else(|| {
        format!("Mod {} has no downloadable file.", version["name"].as_str().unwrap_or("?"))
    })?;
    Ok(files.iter().find(|f| f["primary"].as_bool() == Some(true)).unwrap_or(&files[0]))
}

fn safe_jar_name(name: &str) -> Res<String> {
    let ok = !name.is_empty()
        && name.ends_with(".jar")
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && !name.contains('\0');
    if ok {
        Ok(name.to_string())
    } else {
        Err(format!("Unexpected mod file name: {:?}", name))
    }
}

/// Downloads a file, verifies its SHA-512, and stores it. Returns (name, freshly_downloaded).
fn download_verified(net: &Net, file: &Value, dir: &Path) -> Res<(String, bool)> {
    let name = safe_jar_name(file["filename"].as_str().unwrap_or(""))?;
    let expected = file["hashes"]["sha512"]
        .as_str()
        .map(|s| s.to_ascii_lowercase())
        .ok_or_else(|| format!("No checksum published for {}; refusing to install it.", name))?;
    let dest = dir.join(&name);
    if dest.is_file() && sha512_file(&dest).as_deref() == Some(expected.as_str()) {
        return Ok((name, false));
    }
    let url = file["url"].as_str().ok_or_else(|| format!("No download URL for {}", name))?;
    let data = net.get(url)?.ok_or_else(|| format!("{} was not found on the server.", name))?;
    if sha512_hex(&data) != expected {
        return Err(format!("Checksum mismatch for {} - download was corrupted or tampered with.", name));
    }
    let tmp = dir.join(format!("{}.part", name));
    fs::write(&tmp, &data).map_err(|e| format!("Could not write {}: {}", tmp.display(), e))?;
    fs::rename(&tmp, &dest).map_err(|e| format!("Could not save {}: {}", dest.display(), e))?;
    Ok((name, true))
}

// ------------------------------------------------------------------ install steps

fn install_fabric(net: &Net, cfg: &Config, mc_dir: &Path, game: &str, log: &dyn Fn(&str)) -> Res<String> {
    let loader = latest_loader(net, cfg)?;
    let profile = net.json(&format!(
        "{}/v2/versions/loader/{}/{}/profile/json",
        cfg.fabric_meta,
        pct(game),
        pct(&loader)
    ))?;
    let id = profile["id"].as_str().unwrap_or("").to_string();
    if id.is_empty() || id.contains('/') || id.contains('\\') || id.starts_with('.') {
        return Err("Fabric returned an invalid profile.".into());
    }
    let vdir = mc_dir.join("versions").join(&id);
    fs::create_dir_all(&vdir).map_err(|e| e.to_string())?;
    write_json_atomic(&vdir.join(format!("{}.json", id)), &profile)?;
    let jar = vdir.join(format!("{}.jar", id)); // empty placeholder, as the official Fabric installer does
    if !jar.exists() {
        fs::File::create(&jar).map_err(|e| e.to_string())?;
    }
    log(&format!("Fabric loader {} installed ({})", loader, id));
    Ok(id)
}

fn install_mods(net: &Net, cfg: &Config, game_dir: &Path, game: &str, slugs: &[String], log: &dyn Fn(&str), progress: &dyn Fn(f32)) -> Res<Vec<String>> {
    let mods_dir = game_dir.join("mods");
    fs::create_dir_all(&mods_dir).map_err(|e| e.to_string())?;
    let manifest = game_dir.join(MANIFEST_NAME);
    let old: Vec<String> = fs::read(&manifest)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v["files"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()))
        .unwrap_or_default();

    log(&format!("Finding mods for Minecraft {}...", game));
    let chosen = resolve_mods(net, cfg, game, slugs, log)?;
    progress(0.15);
    let mut installed = Vec::new();
    for (i, v) in chosen.iter().enumerate() {
        let (name, fresh) = download_verified(net, primary_file(v)?, &mods_dir)?;
        log(&format!("  {} {}", if fresh { "+ downloaded" } else { "= up to date" }, name));
        installed.push(name);
        progress(0.15 + 0.7 * (i + 1) as f32 / chosen.len().max(1) as f32);
    }
    // Remove only files Swift installed earlier and no longer needs; your own mods stay.
    for name in old {
        if !installed.contains(&name) {
            if let Ok(safe) = safe_jar_name(&name) {
                let p = mods_dir.join(&safe);
                if p.is_file() && fs::remove_file(&p).is_ok() {
                    log(&format!("  - removed old {}", safe));
                }
            }
        }
    }
    write_json_atomic(&manifest, &json!({ "game_version": game, "files": installed }))?;
    Ok(installed)
}

fn write_fps_options(game_dir: &Path, log: &dyn Fn(&str)) -> Res<()> {
    let path = game_dir.join("options.txt");
    if path.exists() {
        log("Kept your existing video settings");
        return Ok(());
    }
    let mut text = String::new();
    for (k, v) in FPS_OPTIONS {
        let _ = writeln!(text, "{}:{}", k, v);
    }
    fs::write(&path, text).map_err(|e| format!("Could not write {}: {}", path.display(), e))?;
    log("Wrote FPS-friendly video settings");
    Ok(())
}

fn add_launcher_profile(mc_dir: &Path, version_id: &str, game_dir: &Path, ram: u32, log: &dyn Fn(&str)) -> Res<()> {
    let existing: Vec<PathBuf> = ["launcher_profiles.json", "launcher_profiles_microsoft_store.json"]
        .iter()
        .map(|n| mc_dir.join(n))
        .filter(|p| p.is_file())
        .collect();
    if existing.is_empty() {
        return Err(format!(
            "Open the official Minecraft Launcher once (and sign in), close it, then run Swift Launcher again.\n(Looked in {})",
            mc_dir.display()
        ));
    }
    let now = iso_now();
    for path in existing {
        let bytes = fs::read(&path).map_err(|e| format!("Could not read {}: {}", path.display(), e))?;
        let mut data: Value = serde_json::from_slice(&bytes)
            .map_err(|_| format!("Could not read {}. Close the Minecraft Launcher and try again.", path.display()))?;
        let root = data.as_object_mut().ok_or_else(|| format!("{} has an unexpected format.", path.display()))?;

        // Keep a copy of the launcher's own file from before Swift first touched it.
        let backup = PathBuf::from(format!("{}{}", path.display(), BACKUP_SUFFIX));
        if !backup.exists() {
            fs::write(&backup, &bytes).map_err(|e| format!("Could not write backup {}: {}", backup.display(), e))?;
        }

        let profiles = root.entry("profiles").or_insert_with(|| Value::Object(Map::new()));
        let profiles = profiles.as_object_mut().ok_or_else(|| format!("{} has an unexpected format.", path.display()))?;
        let created = profiles
            .get(PROFILE_KEY)
            .and_then(|p| p["created"].as_str())
            .map(String::from)
            .unwrap_or_else(|| now.clone());
        profiles.insert(
            PROFILE_KEY.into(),
            json!({
                "name": PROFILE_NAME,
                "type": "custom",
                "created": created,
                "lastUsed": now, // newest lastUsed makes it the selected profile
                "icon": "Furnace",
                "lastVersionId": version_id,
                "gameDir": game_dir.to_string_lossy(),
                "javaArgs": java_args(ram),
            }),
        );
        write_json_atomic(&path, &data)?;
    }
    log(&format!("Added the \"{}\" profile to the Minecraft Launcher ({} GB RAM)", PROFILE_NAME, ram));
    Ok(())
}

/// What to install.
pub struct Options {
    pub version: Option<String>,
    pub ram: Option<u32>,
    pub mc_dir: PathBuf,
    /// Modrinth slugs. Sodium is always added.
    pub mods: Vec<String>,
}

impl Options {
    pub fn new(mc_dir: PathBuf) -> Self {
        Options { version: None, ram: None, mc_dir, mods: default_mods() }
    }
}

pub fn install(net: &Net, cfg: &Config, opt: &Options, log: &dyn Fn(&str), progress: &dyn Fn(f32)) -> Res<()> {
    let mc_dir = opt.mc_dir.as_path();
    if !mc_dir.is_dir() {
        return Err(format!(
            "Minecraft folder not found at {}.\nInstall the official Minecraft Launcher, open it once, then run Swift Launcher again.",
            mc_dir.display()
        ));
    }
    let game = match &opt.version {
        Some(v) => {
            if !valid_game_version(v) {
                return Err(format!("\"{}\" is not a valid Minecraft version.", v));
            }
            v.clone()
        }
        None => {
            log("Checking which Minecraft versions are supported...");
            supported_versions(net, cfg)?.into_iter().next().ok_or("Could not find a supported Minecraft version.")?
        }
    };
    let ram = opt.ram.unwrap_or_else(|| recommended_ram_gb(total_ram_gb())).clamp(2, 8);
    let mut slugs: Vec<String> = opt.mods.iter().filter(|m| m.as_str() != CORE_MOD).cloned().collect();
    slugs.insert(0, CORE_MOD.to_string());
    let game_dir = mc_dir.join(GAME_DIR_NAME);
    fs::create_dir_all(&game_dir).map_err(|e| e.to_string())?;

    log(&format!("Installing Swift for Minecraft {}", game));
    progress(0.05);
    // Mods first: if Sodium has no build, nothing else is changed.
    install_mods(net, cfg, &game_dir, &game, &slugs, log, progress)?;
    let version_id = install_fabric(net, cfg, mc_dir, &game, log)?;
    progress(0.92);
    write_fps_options(&game_dir, log)?;
    add_launcher_profile(mc_dir, &version_id, &game_dir, ram, log)?;
    progress(1.0);
    log("");
    log(&format!("Done! Open the Minecraft Launcher, pick \"{}\" next to the Play button, and press Play.", PROFILE_NAME));
    Ok(())
}

/// What is currently installed, read from Swift's own manifest.
pub struct Status {
    pub game_version: String,
    pub mod_files: Vec<String>,
}

pub fn installed_status(mc_dir: &Path) -> Option<Status> {
    let v: Value = serde_json::from_slice(&fs::read(mc_dir.join(GAME_DIR_NAME).join(MANIFEST_NAME)).ok()?).ok()?;
    Some(Status {
        game_version: v["game_version"].as_str()?.to_string(),
        mod_files: v["files"].as_array()?.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
    })
}

pub fn game_dir(mc_dir: &Path) -> PathBuf {
    mc_dir.join(GAME_DIR_NAME)
}

/// Removes the Swift profile and the mods Swift installed. Worlds, screenshots, settings and
/// any mods you added yourself stay in the swift folder.
pub fn uninstall(mc_dir: &Path, log: &dyn Fn(&str)) -> Res<()> {
    for name in ["launcher_profiles.json", "launcher_profiles_microsoft_store.json"] {
        let path = mc_dir.join(name);
        if !path.is_file() {
            continue;
        }
        let bytes = fs::read(&path).map_err(|e| format!("Could not read {}: {}", path.display(), e))?;
        let mut data: Value = serde_json::from_slice(&bytes)
            .map_err(|_| format!("Could not read {}. Close the Minecraft Launcher and try again.", path.display()))?;
        let removed = data["profiles"].as_object_mut().map(|p| p.shift_remove(PROFILE_KEY).is_some()).unwrap_or(false);
        if removed {
            write_json_atomic(&path, &data)?;
            log("Removed the Swift profile from the Minecraft Launcher");
        }
    }
    if let Some(st) = installed_status(mc_dir) {
        let mods_dir = game_dir(mc_dir).join("mods");
        for f in st.mod_files {
            if let Ok(safe) = safe_jar_name(&f) {
                if fs::remove_file(mods_dir.join(&safe)).is_ok() {
                    log(&format!("  - removed {}", safe));
                }
            }
        }
        let _ = fs::remove_file(game_dir(mc_dir).join(MANIFEST_NAME));
    }
    log("Done. Your worlds and settings in the swift folder were kept.");
    Ok(())
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pct_encodes_json_lists() {
        assert_eq!(pct("[\"fabric\"]"), "%5B%22fabric%22%5D");
        assert_eq!(pct("ferrite-core"), "ferrite-core");
    }

    #[test]
    fn sha512_known_vector() {
        assert_eq!(
            sha512_hex(b"abc"),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
    }

    #[test]
    fn timestamp_format() {
        let t = iso_now();
        assert_eq!(t.len(), 24);
        assert!(t.ends_with(".000Z") && t.as_bytes()[10] == b'T');
    }

    #[test]
    fn jar_names_are_validated() {
        assert!(safe_jar_name("sodium-fabric-0.6.jar").is_ok());
        assert!(safe_jar_name("../evil.jar").is_err());
        assert!(safe_jar_name("a/b.jar").is_err());
        assert!(safe_jar_name("a\\b.jar").is_err());
        assert!(safe_jar_name("x.exe").is_err());
    }

    #[test]
    fn game_versions_are_validated() {
        assert!(valid_game_version("1.21.4"));
        assert!(valid_game_version("26.1.2"));
        assert!(!valid_game_version("../x"));
        assert!(!valid_game_version(""));
    }

    #[test]
    fn ram_choice() {
        assert_eq!(recommended_ram_gb(32.0), 4);
        assert_eq!(recommended_ram_gb(8.0), 3);
        assert_eq!(recommended_ram_gb(4.0), 2);
    }
}
