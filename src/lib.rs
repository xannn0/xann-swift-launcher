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

pub mod auth;
pub mod benchmark;
pub mod game_watch;
pub mod mods;
pub mod modpacks;
pub mod performance;
pub mod progress;
pub mod resource_packs;
pub mod settings;
pub mod glass;
pub mod uimode;
pub mod update;
pub mod winsys;

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256, Sha512};
use std::collections::HashSet;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::io::{Cursor, Read};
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
    ("moreculling", "More Culling", "Skips drawing more block faces you cannot see"),
    ("sodium-extra", "Sodium Extra", "Extra switches for animations, particles and fog"),
];

/// The two mods controlled by the "More Culling and Sodium Extra" setting.
pub const CULLING_EXTRAS: [&str; 2] = ["moreculling", "sodium-extra"];

pub fn default_mods() -> Vec<String> {
    mods_for(true)
}

/// The default selection, with or without More Culling and Sodium Extra.
pub fn mods_for(culling_extras: bool) -> Vec<String> {
    MODS.iter().map(|m| m.0).filter(|slug| culling_extras || !CULLING_EXTRAS.contains(slug))
        .map(String::from).collect()
}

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

/// Total physical RAM in GB; keeps the legacy API used by the CLI.
pub fn total_ram_gb() -> f64 {
    performance::detect_memory().map(|m| m.total_gb()).unwrap_or(8.0)
}

/// Baseline recommendation when only total RAM is known.
pub fn recommended_ram_gb(total: f64) -> u32 {
    performance::baseline_ram_gb(total)
}

/// Puts Swift's heap and GC flags first and removes any existing heap-size or collector flags,
/// so exactly one set is effective. Other Minecraft/loader arguments are preserved.
pub(crate) fn add_java_args(args: &mut Vec<String>, tuning: &Tuning, java_major: u32) {
    const COLLECTORS: [&str; 6] = ["-XX:+UseG1GC", "-XX:+UseZGC", "-XX:+ZGenerational",
        "-XX:+UseParallelGC", "-XX:+UseSerialGC", "-XX:+UseShenandoahGC"];
    args.retain(|arg| !arg.starts_with("-Xms") && !arg.starts_with("-Xmx") && !COLLECTORS.contains(&arg.as_str()));
    args.splice(0..0, performance::build_jvm_args(tuning.jvm, tuning.ram, java_major));
}

/// The user's launch-time choices.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tuning {
    pub ram: u32,
    pub jvm: performance::JvmProfile,
    /// Video settings to give a Swift profile that has no options.txt yet.
    pub first_launch_video: Option<performance::GraphicsClass>,
    /// Start the game with high CPU priority (Windows).
    pub high_priority: bool,
    /// Ask Windows to use the high-performance GPU for the game's Java (Windows).
    pub gpu_preference: bool,
}

impl Tuning {
    pub fn from_settings(settings: &settings::Settings, ram: u32) -> Self {
        Tuning { ram, jvm: settings.jvm_profile, first_launch_video: None,
            high_priority: settings.high_priority, gpu_preference: settings.gpu_preference }
    }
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
        self.get_with_progress(url, &|_, _| {})
    }

    /// Streams a bounded download and reports actual received bytes. A total of zero means
    /// the server did not provide a trustworthy Content-Length header.
    pub fn get_with_progress(&self, url: &str, progress: &dyn Fn(u64, u64)) -> Res<Option<Vec<u8>>> {
        let mut last = String::new();
        for _ in 0..3 {
            match self.agent.get(url).call() {
                Ok(resp) => {
                    let total = resp.header("Content-Length").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
                    if total > MAX_MOD_BYTES {
                        return Err(format!("{} is unexpectedly large; refusing it.", url));
                    }
                    let mut reader = resp.into_reader();
                    let mut buf = Vec::with_capacity(total.min(MAX_MOD_BYTES) as usize);
                    let mut chunk = [0u8; 16 * 1024];
                    loop {
                        let n = reader.read(&mut chunk)
                            .map_err(|e| format!("Download from {} was interrupted: {}", url, e))?;
                        if n == 0 { break; }
                        buf.extend_from_slice(&chunk[..n]);
                        let done = buf.len() as u64;
                        if done > MAX_MOD_BYTES {
                            return Err(format!("{} is unexpectedly large; refusing it.", url));
                        }
                        progress(done, total);
                    }
                    if total > 0 && buf.len() as u64 != total {
                        return Err(format!("Download from {} was incomplete (received {} of {} bytes).", url, buf.len(), total));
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

// ------------------------------------------------------------------ Managed Eclipse Temurin runtimes

fn find_java_named(root: &Path, wanted: &str) -> Option<PathBuf> {
    if !root.is_dir() { return None; }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = fs::read_dir(dir).ok()?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().and_then(|n| n.to_str()) == Some(wanted) {
                return Some(path);
            }
        }
    }
    None
}

fn find_java_executable(root: &Path) -> Option<PathBuf> {
    find_java_named(root, if cfg!(windows) { "java.exe" } else { "java" })
}

// javaw.exe is the Windows GUI-subsystem Java launcher. Using it prevents a console
// window from appearing when a player presses Play. Fall back to java.exe if unavailable.
fn find_javaw_executable(root: &Path) -> Option<PathBuf> {
    if cfg!(windows) {
        find_java_named(root, "javaw.exe").or_else(|| find_java_executable(root))
    } else {
        find_java_executable(root)
    }
}

fn required_java_major(mc_dir: &Path, game: &str) -> u32 {
    let metadata = mc_dir.join("versions").join(game).join(format!("{}.json", game));
    if let Ok(bytes) = fs::read(metadata) {
        if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
            if let Some(major) = value["javaVersion"]["majorVersion"].as_u64() {
                return major as u32;
            }
        }
    }

    // Compatibility fallback for version metadata that omits javaVersion.
    let parts: Vec<u32> = game.split('.').filter_map(|p| p.parse().ok()).collect();
    if parts.first() == Some(&1) {
        let minor = *parts.get(1).unwrap_or(&0);
        let patch = *parts.get(2).unwrap_or(&0);
        return match minor {
            0..=16 => 8,
            17 => 16,
            18..=19 => 17,
            20 if patch < 5 => 17,
            20..=21 => 21,
            _ => 21,
        };
    }
    if parts.first().copied().unwrap_or(0) >= 26 { 25 } else { 21 }
}

fn ensure_temurin_runtime(net: &Net, mc_dir: &Path, major: u32, log: &dyn Fn(&str)) -> Res<PathBuf> {
    if !cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        return Err("Automatic Temurin runtime installation currently supports Windows x64 only.".into());
    }
    let runtime_root = mc_dir.join("runtime").join(format!("temurin-{}", major));
    if let Some(java) = find_java_executable(&runtime_root) {
        log(&format!("Reusing Eclipse Temurin Java {}.", major));
        return Ok(java);
    }

    log(&format!("Downloading Eclipse Temurin Java {} (Windows x64)...", major));
    let api = format!(
        "https://api.adoptium.net/v3/assets/latest/{}/hotspot?architecture=x64&image_type=jre&os=windows&vendor=eclipse",
        major
    );
    let assets = net.json(&api)?;
    let package = assets.get(0).and_then(|a| a.get("binary")).and_then(|b| b.get("package"))
        .ok_or("Adoptium did not return a Windows x64 JRE package.")?;
    let url = package["link"].as_str().ok_or("Adoptium package is missing its download URL.")?;
    let expected = package["checksum"].as_str().ok_or("Adoptium package is missing its SHA-256 checksum.")?;
    let size = package["size"].as_u64().unwrap_or(0);
    if size == 0 || size > MAX_MOD_BYTES {
        return Err(format!("Temurin Java {} archive has an unexpected size ({} bytes).", major, size));
    }
    let bytes = net.get(url)?.ok_or("Temurin Java download was not found.")?;
    if bytes.len() as u64 != size {
        return Err(format!("Temurin Java download is incomplete ({} of {} bytes).", bytes.len(), size));
    }
    let actual = format!("{:x}", Sha256::digest(&bytes));
    if !actual.eq_ignore_ascii_case(expected) {
        return Err("Temurin Java download failed SHA-256 verification; the archive was discarded.".into());
    }

    fs::create_dir_all(&runtime_root).map_err(|e| format!("Could not create Java runtime folder: {}", e))?;
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| format!("Temurin Java archive is invalid: {}", e))?;
    if archive.len() > 10000 {
        return Err("Temurin Java archive contains an unexpected number of files.".into());
    }
    let mut expanded = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| format!("Could not read Java archive: {}", e))?;
        expanded = expanded.saturating_add(entry.size());
        if expanded > 512 * 1024 * 1024 {
            return Err("Temurin Java archive expands beyond the safety limit.".into());
        }
        let relative = entry.enclosed_name().ok_or("Temurin Java archive contains an unsafe path.")?.to_path_buf();
        let output = runtime_root.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(&output).map_err(|e| format!("Could not create Java folder: {}", e))?;
        } else {
            if let Some(parent) = output.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("Could not create Java folder: {}", e))?;
            }
            let mut file = fs::File::create(&output).map_err(|e| format!("Could not write Java file: {}", e))?;
            std::io::copy(&mut entry, &mut file).map_err(|e| format!("Could not extract Java file: {}", e))?;
        }
    }
    let java = find_java_executable(&runtime_root)
        .ok_or("Temurin archive was extracted, but bin/java.exe could not be found.")?;
    log(&format!("Eclipse Temurin Java {} installed and verified.", major));
    Ok(java)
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

fn pick_mod_version(net: &Net, cfg: &Config, project: &str, game: &str, loader: &str) -> Res<Option<Value>> {
    let url = format!(
        "{}/v2/project/{}/version?loaders={}&game_versions={}",
        cfg.modrinth_api,
        pct(project),
        pct(&format!("[\"{}\"]", loader)),
        pct(&format!("[\"{}\"]", game))
    );
    let list = match net.get(&url)? {
        None => return Ok(None),
        Some(b) => serde_json::from_slice::<Value>(&b).map_err(|_| format!("Unreadable reply for mod {}", project))?,
    };
    let arr = list.as_array().cloned().unwrap_or_default();
    Ok(mods::choose_best(&arr, game, loader))
}

/// Returns the chosen versions (including required dependencies), keyed in order.
fn resolve_mods(net: &Net, cfg: &Config, game: &str, loader: &str, slugs: &[String], log: &dyn Fn(&str)) -> Res<Vec<Value>> {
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
        let version = match pick_mod_version(net, cfg, &project, game, loader)? {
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
fn download_verified(net: &Net, file: &Value, dir: &Path, log: &dyn Fn(&str)) -> Res<(String, bool)> {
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
    let data = net.get_with_progress(url, &|done, total| {
        if total > 0 { log(&format!("Downloading {}: {}%", name, (done.saturating_mul(100) / total).min(100))); }
        else { log(&format!("Downloading {}: {} received", name, done)); }
    })?.ok_or_else(|| format!("{} was not found on the server.", name))?;
    if sha512_hex(&data) != expected {
        return Err(format!("Checksum mismatch for {} - download was corrupted or tampered with.", name));
    }
    let tmp = dir.join(format!("{}.part", name));
    fs::write(&tmp, &data).map_err(|e| format!("Could not write {}: {}", tmp.display(), e))?;
    fs::rename(&tmp, &dest).map_err(|e| format!("Could not save {}: {}", dest.display(), e))?;
    Ok((name, true))
}

// ------------------------------------------------------------------ install steps

fn install_fabric(net: &Net, _cfg: &Config, mc_dir: &Path, game: &str, log: &dyn Fn(&str)) -> Res<(String, u32)> {
    use mc_launcher_core::prelude::{InstallRequest, JavaInstallPolicy, Launcher, LoaderSpec, LoaderVersion};

    log(&format!("Installing Minecraft {} and its complete runtime files...", game));
    let launcher = Launcher::new(mc_dir);
    let request = InstallRequest {
        minecraft_version: game.to_string(),
        loader: Some(LoaderSpec::Fabric { version: LoaderVersion::LatestStable }),
        java: JavaInstallPolicy::Auto,
    };
    let installed = launcher.install(request).map_err(|e| format!("Minecraft/Fabric installation failed: {}", e))?;
    log(&format!("Installed vanilla Minecraft and Fabric profile {}", installed.version_id));

    let java_major = required_java_major(mc_dir, game);
    log(&format!("Setting up Eclipse Temurin Java {}...", java_major));
    ensure_temurin_runtime(net, mc_dir, java_major, log)?;
    log(&format!("Java {} is ready.", java_major));
    Ok((installed.version_id, java_major))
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
    let chosen = resolve_mods(net, cfg, game, "fabric", slugs, log)?;
    progress(0.15);
    let mut installed = Vec::new();
    for (i, v) in chosen.iter().enumerate() {
        let (name, fresh) = download_verified(net, primary_file(v)?, &mods_dir, log)?;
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

/// Writes video settings for this hardware class, but only into a profile that has none yet.
/// Returns true if a file was written.
pub fn write_first_launch_options(game_dir: &Path, class: performance::GraphicsClass) -> Res<bool> {
    use std::io::Write as _;
    let path = game_dir.join("options.txt");
    let mut text = String::new();
    for (k, v) in performance::first_launch_options(class) {
        let _ = writeln!(text, "{}:{}", k, v);
    }
    fs::create_dir_all(game_dir).map_err(|e| format!("Could not create {}: {}", game_dir.display(), e))?;
    match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(mut file) => file.write_all(text.as_bytes())
            .map(|_| true)
            .map_err(|e| format!("Could not write {}: {}", path.display(), e)),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(format!("Could not write {}: {}", path.display(), e)),
    }
}

/// Merges `settings` into `options.txt`: listed keys are replaced or added, every other line is kept
/// as-is. The original is copied once to `options.txt.swift-backup`. Returns how many keys were set.
/// Minecraft rewrites this file on exit, so call it only while the game is closed.
pub fn apply_video_options(game_dir: &Path, settings: &[(&str, &str)]) -> Res<usize> {
    let path = game_dir.join("options.txt");
    let existing = fs::read_to_string(&path).unwrap_or_default();
    if path.exists() {
        let backup = game_dir.join(format!("options.txt{}", BACKUP_SUFFIX));
        if !backup.exists() {
            fs::copy(&path, &backup).map_err(|e| format!("Could not back up options.txt: {}", e))?;
        }
    }
    let mut done: HashSet<&str> = HashSet::new();
    let mut text = String::with_capacity(existing.len() + 128);
    for line in existing.lines() {
        let key = line.split(':').next().unwrap_or("");
        match settings.iter().find(|(k, _)| *k == key) {
            Some((k, v)) => { if done.insert(k) { let _ = writeln!(text, "{}:{}", k, v); } }
            None => { let _ = writeln!(text, "{}", line); }
        }
    }
    for (k, v) in settings {
        if done.insert(k) { let _ = writeln!(text, "{}:{}", k, v); }
    }
    fs::create_dir_all(game_dir).map_err(|e| e.to_string())?;
    let tmp = game_dir.join("options.txt.swift-tmp");
    fs::write(&tmp, text).map_err(|e| format!("Could not write video settings: {}", e))?;
    fs::rename(&tmp, &path).map_err(|e| format!("Could not save video settings: {}", e))?;
    Ok(settings.len())
}

fn add_launcher_profile(_mc_dir: &Path, version_id: &str, game_dir: &Path, ram: u32, java_major: u32, log: &dyn Fn(&str)) -> Res<()> {
    // Swift keeps its own profile metadata and never edits or depends on the official launcher's files.
    write_json_atomic(&game_dir.join("swift_profile.json"), &json!({
        "version_id": version_id,
        "ram_gb": ram,
        "java_major_version": java_major,
    }))?;
    log(&format!("Saved Swift launch profile ({} GB RAM); no official launcher profile is required.", ram));
    Ok(())
}

/// What to install.
pub struct Options {
    pub version: Option<String>,
    pub ram: Option<u32>,
    pub mc_dir: PathBuf,
    /// Modrinth slugs. Sodium is always added.
    pub mods: Vec<String>,
    /// Give a profile without options.txt video settings suited to this computer.
    pub video_options: bool,
}

impl Options {
    pub fn new(mc_dir: PathBuf) -> Self {
        Options { version: None, ram: None, mc_dir, mods: default_mods(), video_options: true }
    }
}

pub fn install(net: &Net, cfg: &Config, opt: &Options, log: &dyn Fn(&str), progress: &dyn Fn(f32)) -> Res<()> {
    let mc_dir = opt.mc_dir.as_path();
    fs::create_dir_all(mc_dir).map_err(|e| format!("Could not create Minecraft folder {}: {}", mc_dir.display(), e))?;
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
    let ram = opt.ram.unwrap_or_else(performance::default_ram_gb).clamp(2, 8);
    let mut slugs: Vec<String> = opt.mods.iter().filter(|m| m.as_str() != CORE_MOD).cloned().collect();
    slugs.insert(0, CORE_MOD.to_string());
    let previous = game_dir(mc_dir);
    let folder = folder_for_version(mc_dir, &game);
    let game_dir = mc_dir.join(&folder);
    fs::create_dir_all(&game_dir).map_err(|e| e.to_string())?;
    seed_profile(&previous, &game_dir);

    log(&format!("Installing Swift for Minecraft {}", game));
    progress(0.05);
    // Mods first: if Sodium has no build, nothing else is changed.
    install_mods(net, cfg, &game_dir, &game, &slugs, log, progress)?;
    mods::sync_extras(net, cfg, &game_dir, &game, log);
    let (version_id, java_major) = install_fabric(net, cfg, mc_dir, &game, log)?;
    progress(0.92);
    if opt.video_options && !game_dir.join("options.txt").exists() {
        let class = performance::graphics_class(&performance::detect_hardware());
        write_first_launch_options(&game_dir, class)?;
        log(&format!("Wrote {} video settings", class.label()));
    } else {
        log("Left video settings as they are");
    }
    add_launcher_profile(mc_dir, &version_id, &game_dir, ram, java_major, log)?;
    select_swift_profile(mc_dir, &folder)?;
    progress(1.0);
    log("");
    log("Done! Minecraft, Fabric, mods, and the required Java runtime are installed. You can launch from Swift Launcher.");
    Ok(())
}

/// What is currently installed, read from Swift's own manifest.
pub struct Status {
    pub game_version: String,
    pub version_id: String,
    pub java_major_version: u32,
    pub mod_files: Vec<String>,
}

pub fn installed_status(mc_dir: &Path) -> Option<Status> {
    status_in(&game_dir(mc_dir))
}

/// The status of one Swift profile folder.
pub fn status_in(root: &Path) -> Option<Status> {
    let v: Value = serde_json::from_slice(&fs::read(root.join(MANIFEST_NAME)).ok()?).ok()?;
    let profile: Value = serde_json::from_slice(&fs::read(root.join("swift_profile.json")).ok()?).ok()?;
    Some(Status {
        game_version: v["game_version"].as_str()?.to_string(),
        version_id: profile["version_id"].as_str()?.to_string(),
        java_major_version: profile["java_major_version"].as_u64()? as u32,
        mod_files: v["files"].as_array()?.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
    })
}

/// Launch the installed Fabric profile using a local offline player identity.
pub fn launch_offline(mc_dir: &Path, username: &str, tuning: &Tuning) -> Res<std::process::Child> {
    spawn_game(&offline_command(mc_dir, username, tuning)?)
}

/// Everything needed to start the selected Swift profile offline, without starting it.
pub(crate) fn offline_command(mc_dir: &Path, username: &str, tuning: &Tuning) -> Res<GameCommand> {
    use mc_launcher_core::prelude::{Account, LaunchOptions, Launcher};

    let valid = (3..=16).contains(&username.len())
        && username.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !valid {
        return Err("Offline username must be 3-16 characters and use only letters, numbers, or underscores.".into());
    }
    let status = installed_status(mc_dir).ok_or("Install a Minecraft version before launching.")?;
    let launcher = Launcher::new(mc_dir);
    let version = launcher.load_version(&status.version_id)
        .map_err(|e| format!("Could not load the installed Minecraft profile: {}", e))?;
    let runtime_root = mc_dir.join("runtime").join(format!("temurin-{}", status.java_major_version));
    let java = find_javaw_executable(&runtime_root)
        .ok_or("The required Eclipse Temurin Java runtime is missing. Reinstall this Minecraft version from Swift Launcher.")?;
    let mut command = launcher.build_launch_command_from_version(
        &version,
        LaunchOptions {
            account: Account::offline(username),
            java_executable: Some(java),
            game_directory: Some(game_dir(mc_dir)),
            ..Default::default()
        },
    ).map_err(|e| format!("Could not prepare Minecraft launch: {}", e))?;
    add_java_args(&mut command.args, tuning, status.java_major_version);
    Ok(GameCommand {
        executable: command.executable,
        args: command.args,
        working_dir: command.working_dir,
        log_dir: game_dir(mc_dir).join("logs"),
        notes: apply_first_launch_video(&game_dir(mc_dir), tuning),
        high_priority: tuning.high_priority,
        gpu_preference: tuning.gpu_preference,
    })
}

/// Launch the Swift profile with a verified Microsoft Minecraft Java account.
pub fn launch_microsoft(mc_dir: &Path, username: &str, uuid: &str, access_token: &str, tuning: &Tuning) -> Res<std::process::Child> {
    use mc_launcher_core::prelude::{Account, LaunchOptions, Launcher};

    if username.trim().is_empty() || uuid.trim().is_empty() || access_token.trim().is_empty() {
        return Err("A verified Microsoft Minecraft account is required before launching.".into());
    }
    let status = installed_status(mc_dir).ok_or("Install a Minecraft version before launching.")?;
    let launcher = Launcher::new(mc_dir);
    let version = launcher.load_version(&status.version_id)
        .map_err(|e| format!("Could not load the installed Minecraft profile: {}", e))?;
    let runtime_root = mc_dir.join("runtime").join(format!("temurin-{}", status.java_major_version));
    let java = find_javaw_executable(&runtime_root)
        .ok_or("The required Eclipse Temurin Java runtime is missing. Reinstall this Minecraft version from Swift Launcher.")?;
    let mut command = launcher.build_launch_command_from_version(
        &version,
        LaunchOptions {
            account: Account::Microsoft { username: username.to_string(), uuid: uuid.to_string(), access_token: access_token.to_string() },
            java_executable: Some(java),
            game_directory: Some(game_dir(mc_dir)),
            ..Default::default()
        },
    ).map_err(|e| format!("Could not prepare Minecraft launch: {}", e))?;
    add_java_args(&mut command.args, tuning, status.java_major_version);
    spawn_game(&GameCommand {
        executable: command.executable,
        args: command.args,
        working_dir: command.working_dir,
        log_dir: game_dir(mc_dir).join("logs"),
        notes: apply_first_launch_video(&game_dir(mc_dir), tuning),
        high_priority: tuning.high_priority,
        gpu_preference: tuning.gpu_preference,
    })
}

/// First-launch video settings are optional: a failure becomes a log note, never a failed launch.
fn apply_first_launch_video(game_dir: &Path, tuning: &Tuning) -> Vec<String> {
    let Some(class) = tuning.first_launch_video else { return Vec::new() };
    match write_first_launch_options(game_dir, class) {
        Ok(true) => vec![format!("Wrote {} video settings for this new profile.", class.label())],
        Ok(false) => Vec::new(),
        Err(e) => vec![e],
    }
}

/// A fully prepared game command, whichever profile or account it came from.
pub(crate) struct GameCommand {
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub working_dir: PathBuf,
    /// Where the launcher writes the game's console output.
    pub log_dir: PathBuf,
    /// Problems with optional tweaks, recorded at the top of the launch log.
    pub notes: Vec<String>,
    pub high_priority: bool,
    pub gpu_preference: bool,
}

pub const LAUNCH_LOG: &str = "swift-launcher-launch.log";

/// The one place a Minecraft process is started. Java stays hidden on Windows, and its output
/// goes to the launch log so failures can be diagnosed without a console window.
pub(crate) fn spawn_game(game: &GameCommand) -> Res<std::process::Child> {
    fs::create_dir_all(&game.log_dir)
        .map_err(|e| format!("Could not create Minecraft log folder: {}", e))?;
    let launch_log = game.log_dir.join(LAUNCH_LOG);
    let mut log_file = fs::File::create(&launch_log)
        .map_err(|e| format!("Could not create launch log {}: {}", launch_log.display(), e))?;
    for note in &game.notes {
        use std::io::Write as _;
        let _ = writeln!(log_file, "[Swift Launcher] {}", note);
    }
    let stdout_file = log_file.try_clone()
        .map_err(|e| format!("Could not prepare launch log: {}", e))?;
    let stderr_file = log_file.try_clone()
        .map_err(|e| format!("Could not prepare launch log: {}", e))?;
    let mut child = std::process::Command::new(&game.executable);
    child.args(&game.args)
        .current_dir(&game.working_dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(stdout_file))
        .stderr(std::process::Stdio::from(stderr_file));
    let flags = winsys::game_creation_flags(game.high_priority);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        child.creation_flags(flags);
    }
    #[cfg(not(windows))]
    let _ = flags;
    if game.gpu_preference {
        // Optional: a failure is recorded and the game starts anyway.
        if let Err(e) = winsys::prefer_high_performance(&game.executable, winsys::gpu_preference, winsys::set_gpu_preference) {
            use std::io::Write as _;
            let _ = writeln!(log_file, "[Swift Launcher] {}", e);
        }
    }
    child.spawn()
        .map_err(|e| format!("Could not start Java/Minecraft: {}. See {} for details.", e, launch_log.display()))
}

/// Removes the "High performance" GPU entries Swift made for its own Java runtimes.
/// Choices you made with a different value are left alone.
pub fn forget_gpu_preferences(mc_dir: &Path) -> Res<usize> {
    let mut javas = Vec::new();
    let mut stack = vec![mc_dir.join("runtime")];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if matches!(path.file_name().and_then(|n| n.to_str()), Some("javaw.exe" | "java.exe")) {
                javas.push(path);
            }
        }
    }
    winsys::forget_with(&javas, winsys::gpu_preference, winsys::clear_gpu_preference)
}

/// The folder of the Swift profile that is currently selected.
pub fn game_dir(mc_dir: &Path) -> PathBuf {
    let name = fs::read_to_string(mc_dir.join(ACTIVE_PROFILE_FILE)).unwrap_or_default();
    let name = name.trim();
    if is_profile_folder(name) && mc_dir.join(name).is_dir() {
        mc_dir.join(name)
    } else {
        mc_dir.join(GAME_DIR_NAME)
    }
}

const ACTIVE_PROFILE_FILE: &str = "swift_active_profile.txt";

fn is_profile_folder(name: &str) -> bool {
    name == GAME_DIR_NAME
        || name.strip_prefix(GAME_DIR_NAME).and_then(|r| r.strip_prefix('-')).map(valid_game_version).unwrap_or(false)
}

/// Every installed Swift profile as (folder name, status), sorted by folder name.
pub fn swift_profiles(mc_dir: &Path) -> Vec<(String, Status)> {
    let mut found: Vec<(String, Status)> = fs::read_dir(mc_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            if !is_profile_folder(&name) {
                return None;
            }
            status_in(&e.path()).map(|s| (name, s))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

pub fn select_swift_profile(mc_dir: &Path, name: &str) -> Res<()> {
    if !is_profile_folder(name) {
        return Err(format!("\"{}\" is not a Swift profile.", name));
    }
    fs::write(mc_dir.join(ACTIVE_PROFILE_FILE), name).map_err(|e| format!("Could not switch profile: {}", e))
}

/// Where an install of `game` goes: its existing profile, else the original folder if free,
/// else a new folder. This keeps every installed version and its worlds separate.
fn folder_for_version(mc_dir: &Path, game: &str) -> String {
    if let Some((name, _)) = swift_profiles(mc_dir).into_iter().find(|(_, s)| s.game_version == game) {
        return name;
    }
    let own = format!("{}-{}", GAME_DIR_NAME, game);
    if mc_dir.join(&own).is_dir() || status_in(&mc_dir.join(GAME_DIR_NAME)).is_some() {
        own
    } else {
        GAME_DIR_NAME.to_string()
    }
}

/// Carries the player's settings, server list and added mods into a brand new profile.
fn seed_profile(from: &Path, to: &Path) {
    for file in ["options.txt", "servers.dat", mods::EXTRA_MANIFEST] {
        if from != to && from.join(file).is_file() && !to.join(file).exists() {
            let _ = fs::copy(from.join(file), to.join(file));
        }
    }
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
    // Switch to another installed profile, if there is one.
    if let Some((name, _)) = swift_profiles(mc_dir).first() {
        select_swift_profile(mc_dir, name)?;
    }
    if let Err(e) = forget_gpu_preferences(mc_dir) {
        log(&e);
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
    fn culling_extras_can_be_left_out() {
        let all = mods_for(true);
        let lean = mods_for(false);
        assert!(CULLING_EXTRAS.iter().all(|s| all.iter().any(|m| m == s) && !lean.iter().any(|m| m == s)));
        assert_eq!(all.len(), lean.len() + 2);
        assert_eq!(lean[0], CORE_MOD);
    }

    #[test]
    fn ram_choice() {
        assert_eq!(recommended_ram_gb(32.0), 6);
        assert_eq!(recommended_ram_gb(8.0), 3);
        assert_eq!(recommended_ram_gb(4.0), 2);
    }
}

#[cfg(test)]
mod memory_tests {
    use super::*;

    #[test]
    fn memory_flags_go_before_existing_arguments() {
        let mut args = vec![String::from("-XX:+UseZGC"), String::from("-Xmx1G"), String::from("-cp"), String::from("game.jar")];
        add_java_args(&mut args, &Tuning { ram: 6, ..Default::default() }, 21);
        assert!(!args.iter().any(|a| a == "-XX:+UseZGC" || a == "-Xmx1G"));
        assert_eq!(args[0], "-Xms512M");
        assert_eq!(args[1], "-Xmx6G");
        assert_eq!(&args[args.len() - 2..], ["-cp", "game.jar"]);
    }
}

#[cfg(all(test, unix))]
mod spawn_tests {
    use super::*;

    #[test]
    fn spawn_game_runs_in_the_working_dir_and_logs_both_streams() {
        let dir = env::temp_dir().join(format!("swift-spawn-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut child = spawn_game(&GameCommand {
            executable: "/bin/sh".into(),
            args: vec!["-c".into(), "pwd; echo oops >&2".into()],
            working_dir: dir.clone(),
            log_dir: dir.join("logs"),
            notes: vec!["a note".into()],
            high_priority: false,
            gpu_preference: false,
        }).unwrap();
        assert!(child.wait().unwrap().success());
        let log = fs::read_to_string(dir.join("logs").join(LAUNCH_LOG)).unwrap();
        assert!(log.contains("oops"));
        assert!(log.starts_with("[Swift Launcher] a note"));
        assert!(log.contains(dir.file_name().unwrap().to_str().unwrap()));
        fs::remove_dir_all(dir).ok();
    }
}

#[cfg(test)]
mod profile_tests {
    use super::*;

    fn fake_install(dir: &Path, game: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(MANIFEST_NAME), json!({"game_version": game, "files": []}).to_string()).unwrap();
        fs::write(dir.join("swift_profile.json"), json!({"version_id": "v", "java_major_version": 21}).to_string()).unwrap();
    }

    #[test]
    fn versions_get_their_own_folders_and_can_be_switched() {
        let mc = std::env::temp_dir().join(format!("swift-profiles-{}", std::process::id()));
        let _ = fs::remove_dir_all(&mc);
        // The first version uses the original folder, so existing players keep their worlds.
        assert_eq!(folder_for_version(&mc, "1.21.1"), "swift");
        fake_install(&mc.join("swift"), "1.21.1");
        assert_eq!(folder_for_version(&mc, "1.20.1"), "swift-1.20.1");
        fake_install(&mc.join("swift-1.20.1"), "1.20.1");
        assert_eq!(folder_for_version(&mc, "1.21.1"), "swift");
        assert_eq!(swift_profiles(&mc).len(), 2);

        select_swift_profile(&mc, "swift-1.20.1").unwrap();
        assert_eq!(installed_status(&mc).unwrap().game_version, "1.20.1");
        select_swift_profile(&mc, "swift").unwrap();
        assert_eq!(installed_status(&mc).unwrap().game_version, "1.21.1");
        assert!(select_swift_profile(&mc, "../elsewhere").is_err());
        fs::remove_dir_all(mc).ok();
    }

    #[test]
    fn first_launch_video_settings_never_overwrite() {
        use performance::GraphicsClass;
        let dir = env::temp_dir().join(format!("swift-first-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(write_first_launch_options(&dir, GraphicsClass::Light), Ok(true));
        let text = fs::read_to_string(dir.join("options.txt")).unwrap();
        assert!(text.contains("renderDistance:5\n") && text.contains("maxFps:260\n"));
        assert_eq!(write_first_launch_options(&dir, GraphicsClass::Heavy), Ok(false));
        assert_eq!(fs::read_to_string(dir.join("options.txt")).unwrap(), text);
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn video_options_merge_keeps_other_lines_and_backs_up_once() {
        let dir = env::temp_dir().join(format!("swift-opts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("options.txt"), "fov:0.5\nrenderDistance:32\nmaxFps:144\n").unwrap();
        apply_video_options(&dir, &[("renderDistance", "5"), ("particles", "2")]).unwrap();
        let text = fs::read_to_string(dir.join("options.txt")).unwrap();
        assert_eq!(text, "fov:0.5\nrenderDistance:5\nmaxFps:144\nparticles:2\n");
        apply_video_options(&dir, &[("renderDistance", "6")]).unwrap();
        let backup = fs::read_to_string(dir.join("options.txt.swift-backup")).unwrap();
        assert!(backup.contains("renderDistance:32"));
        fs::remove_dir_all(dir).ok();
    }
}
