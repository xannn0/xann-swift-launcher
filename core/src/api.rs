//! High-level entry points shared by the JNI bridge and host tests.
use crate::download::{self, Job, Progress};
use crate::launch::{self, Account, LaunchCtx};
use crate::manifest::{Target, VersionJson, VersionManifest, MANIFEST_URL};
use crate::perf::{self, Device, GpuVendor, GraphicsClass, JvmProfile, Preset};
use crate::{fabric, mods, options, Error, Result};
use md5::{Digest, Md5};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

pub const GAME_DIR_NAME: &str = "swift";
pub const PROFILE_FILE: &str = "swift_profile.json";

pub fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            // Leave cores for the game: networking and hashing never need more than 3.
            .worker_threads(3)
            .thread_name("swift-io")
            .enable_all()
            .build()
            .expect("tokio runtime")
    })
}

pub fn progress() -> &'static Arc<Progress> {
    static P: OnceLock<Arc<Progress>> = OnceLock::new();
    P.get_or_init(|| Arc::new(Progress::default()))
}

struct Stage {
    fraction: AtomicU32, // f32 bits
    line: Mutex<String>,
}
fn stage() -> &'static Stage {
    static S: OnceLock<Stage> = OnceLock::new();
    S.get_or_init(|| Stage { fraction: AtomicU32::new(0), line: Mutex::new(String::new()) })
}
fn set_fraction(f: f32) {
    stage().fraction.store(f.to_bits(), Relaxed);
}
fn set_line(s: &str) {
    if let Ok(mut l) = stage().line.lock() {
        *l = s.to_string();
    }
}

pub fn preset_from_i32(p: i32) -> Preset {
    match p {
        0 => Preset::Performance,
        2 => Preset::Battery,
        _ => Preset::Balanced,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn device(gpu_name: &str, ram_mb: u32, avail_mb: u32, cores: u32, w: u32, h: u32, hz: u32) -> Device {
    Device {
        total_ram_mb: ram_mb,
        available_ram_mb: avail_mb,
        cpu_cores: cores,
        gpu: GpuVendor::from_renderer_string(gpu_name),
        gpu_name: gpu_name.to_string(),
        screen_w: w,
        screen_h: h,
        refresh_hz: hz,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn tune_json(
    mc: &str, d: &Device, preset: i32, profile_key: &str, java_major: u32, prefer_vulkan: bool,
) -> String {
    let profile = JvmProfile::from_key(profile_key).unwrap_or_default();
    let t = perf::tune(mc, d, preset_from_i32(preset), profile, java_major, prefer_vulkan);
    json!({
        "heap_mb": t.heap_mb,
        "jvm_flags": t.jvm_flags,
        "render_scale": t.render_scale,
        "renderer": t.renderer.as_str(),
        "sodium_threads": t.sodium_threads,
        "max_fps": t.max_fps,
        "vsync": t.vsync,
        "sustained_performance": t.sustained_performance,
        "tier": t.tier.label(),
        "graphics": t.graphics.label(),
        "jvm_profile": profile.effective(java_major).key(),
    })
    .to_string()
}

pub fn status_json() -> String {
    let p = progress();
    let line = stage().line.lock().map(|l| l.clone()).unwrap_or_default();
    json!({
        "fraction": f32::from_bits(stage().fraction.load(Relaxed)),
        "line": line,
        "bytes": p.done_bytes.load(Relaxed),
        "files": p.done_files.load(Relaxed),
        "skipped": p.skipped_files.load(Relaxed),
    })
    .to_string()
}

/// Same rule as the vanilla launcher for offline play: UUID v3 of "OfflinePlayer:<name>".
pub fn offline_uuid(name: &str) -> String {
    let mut h = Md5::new();
    h.update(format!("OfflinePlayer:{name}").as_bytes());
    let mut b: [u8; 16] = h.finalize().into();
    b[6] = (b[6] & 0x0f) | 0x30;
    b[8] = (b[8] & 0x3f) | 0x80;
    let x = hex::encode(b);
    format!("{}-{}-{}-{}-{}", &x[..8], &x[8..12], &x[12..16], &x[16..20], &x[20..])
}

pub fn valid_offline_name(n: &str) -> bool {
    (3..=16).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub fn valid_game_version(v: &str) -> bool {
    !v.is_empty() && v.len() <= 32 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
}

pub struct InstallOptions {
    pub game: String,
    pub culling_extras: bool,
    /// None leaves video settings alone; Some writes first-launch options if none exist.
    pub first_launch_video: Option<GraphicsClass>,
}

pub struct Installed {
    pub version_id: String,
    pub vanilla_id: String,
    pub java_major: u32,
    pub mods: Vec<String>,
}

/// Minecraft + Fabric + libraries + assets + the Swift mod set, into `root`.
pub async fn install_swift(root: &Path, opt: &InstallOptions) -> Result<Installed> {
    if !valid_game_version(&opt.game) {
        return Err(Error::Other(format!("\"{}\" is not a valid Minecraft version.", opt.game)));
    }
    let game = opt.game.as_str();
    let log = |s: &str| set_line(s);
    let c = download::client()?;
    tokio::fs::create_dir_all(root).await?;
    let game_dir = root.join(GAME_DIR_NAME);
    set_fraction(0.02);

    // Mods first: if Sodium has no build, nothing else is changed.
    let mut slugs = mods::mods_for(opt.culling_extras);
    slugs.retain(|s| s != mods::CORE_MOD);
    slugs.insert(0, mods::CORE_MOD.to_string());
    let mod_files = mods::install_mods(&c, mods::MODRINTH_API, &game_dir, game, &slugs, &log, &|f| set_fraction(0.02 + f * 0.2)).await?;

    log(&format!("Installing Minecraft {game} and Fabric..."));
    let manifest: VersionManifest = serde_json::from_slice(&download::fetch_json_bytes(&c, MANIFEST_URL).await?)?;
    let entry = manifest.find(game)?;
    let mut merged: Value = serde_json::from_slice(&download::fetch_json_bytes(&c, &entry.url).await?)?;
    let vanilla_id = game.to_string();
    let loader = fabric::latest_stable_loader(&c, fabric::FABRIC_META, game).await?;
    let profile = fabric::fetch_profile(&c, fabric::FABRIC_META, game, &loader).await?;
    fabric::merge_profile(&mut merged, &profile)?;
    let v: VersionJson = serde_json::from_value(merged.clone())?;
    let version_id = v.id.clone();

    let vdir = root.join("versions").join(&version_id);
    tokio::fs::create_dir_all(&vdir).await?;
    tokio::fs::write(vdir.join(format!("{version_id}.json")), serde_json::to_vec_pretty(&merged)?).await?;
    set_fraction(0.25);

    let mut jobs = vec![Job::from_artifact(&v.downloads.client, root, "")];
    jobs[0].dest = root.join("versions").join(&vanilla_id).join(format!("{vanilla_id}.jar"));
    let libs = root.join("libraries");
    for a in v.active_artifacts(&Target::ANDROID_ARM64) {
        jobs.push(Job::from_artifact(a, &libs, ""));
    }
    let idx_path = root.join("assets/indexes").join(format!("{}.json", v.asset_index.id));
    let prog = progress().clone();
    download::download_all(
        vec![Job { url: v.asset_index.url.clone(), sha1: v.asset_index.sha1.clone(), dest: idx_path.clone(), size: 0 }],
        1, prog.clone(),
    ).await?;
    let idx: Value = serde_json::from_slice(&tokio::fs::read(&idx_path).await?)?;
    for o in idx["objects"].as_object().into_iter().flatten().map(|(_, o)| o) {
        let Some(hash) = o["hash"].as_str().filter(|h| h.len() >= 2) else { continue };
        let pre = &hash[..2];
        jobs.push(Job {
            url: format!("https://resources.download.minecraft.net/{pre}/{hash}"),
            sha1: hash.to_string(),
            dest: root.join("assets/objects").join(pre).join(hash),
            size: o["size"].as_u64().unwrap_or(0),
        });
    }
    log(&format!("Downloading {} files...", jobs.len()));
    download::download_all(jobs, 24, prog).await?;
    set_fraction(0.92);

    if let Some(class) = opt.first_launch_video {
        if options::write_first_launch_options(&game_dir, &perf::first_launch_options(class))? {
            log(&format!("Wrote {} video settings", class.label()));
        } else {
            log("Left video settings as they are");
        }
    }
    let java_major = v.java_major();
    let profile_json = json!({ "version_id": version_id, "vanilla_id": vanilla_id, "java_major_version": java_major,
                               "loader": loader, "game_version": game });
    tokio::fs::write(game_dir.join(PROFILE_FILE), serde_json::to_vec_pretty(&profile_json)?).await?;
    set_fraction(1.0);
    log("Done! Minecraft, Fabric and the Swift mods are installed.");
    Ok(Installed { version_id, vanilla_id, java_major, mods: mod_files })
}

/// Reads the installed profile and builds the complete java command line.
pub fn launch_command(root: &Path, username: &str, tuning: &perf::Tuning, java_exe: &str, w: u32, h: u32) -> Result<Vec<String>> {
    if !valid_offline_name(username) {
        return Err(Error::Other("Offline username must be 3-16 characters: letters, numbers, underscores.".into()));
    }
    let game_dir = root.join(GAME_DIR_NAME);
    let prof: Value = serde_json::from_slice(&std::fs::read(game_dir.join(PROFILE_FILE))?)
        .map_err(|_| Error::Other("Install a Minecraft version before launching.".into()))?;
    let id = prof["version_id"].as_str().unwrap_or_default();
    let vanilla = prof["vanilla_id"].as_str().unwrap_or_default();
    let v = VersionJson::parse(&std::fs::read(root.join("versions").join(id).join(format!("{id}.json")))?)?;
    let natives = root.join("natives").join(id);
    let jar = root.join("versions").join(vanilla).join(format!("{vanilla}.jar"));
    let account = Account { username: username.into(), uuid: offline_uuid(username), access_token: "0".into(), user_type: "legacy".into() };
    let ctx = LaunchCtx {
        version: &v, game_dir: &game_dir, assets_dir: &root.join("assets"), libraries_dir: &root.join("libraries"),
        natives_dir: &natives, client_jar: &jar, account: &account, tuning, width: w, height: h,
    };
    Ok(launch::build_args(&ctx, java_exe))
}

pub fn root_from(s: &str) -> PathBuf {
    PathBuf::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dev() -> Device { device("Adreno (TM) 750", 12288, 8000, 8, 2400, 1080, 120) }
    #[test]
    fn tune_json_is_valid() {
        let j = tune_json("1.21.1", &dev(), 0, "mobile", 21, false);
        let v: Value = serde_json::from_str(&j).unwrap();
        assert_eq!(v["renderer"], "gl4es");
        assert_eq!(v["heap_mb"], 4096);
        assert_eq!(v["tier"], "High-performance");
        assert!(v["jvm_flags"].as_array().unwrap().iter().any(|f| f == "-XX:+UseParallelGC"));
        let z = tune_json("1.21.1", &dev(), 0, "generational_zgc", 17, false);
        assert!(serde_json::from_str::<Value>(&z).unwrap()["jvm_profile"] == "tuned_g1");
    }
    #[test]
    fn offline_uuid_matches_vanilla_algorithm() {
        // Well-known value: the vanilla client derives this UUID for offline "Notch".
        assert_eq!(offline_uuid("Notch"), "b50ad385-829d-3141-a216-7e7d7539ba7f");
        assert!(valid_offline_name("Steve_01") && !valid_offline_name("ab") && !valid_offline_name("bad name"));
    }
    #[test]
    fn version_ids_are_validated() {
        assert!(valid_game_version("1.21.1") && valid_game_version("26.3"));
        assert!(!valid_game_version("../etc") && !valid_game_version(""));
    }
}

#[cfg(test)]
mod launch_tests {
    use super::*;
    #[test]
    fn launch_command_from_a_synthetic_install() {
        let root = std::env::temp_dir().join(format!("swift-mobile-launch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let id = "fabric-loader-0.16.9-1.21.1";
        std::fs::create_dir_all(root.join("versions").join(id)).unwrap();
        std::fs::create_dir_all(root.join(GAME_DIR_NAME)).unwrap();
        std::fs::write(root.join(GAME_DIR_NAME).join(PROFILE_FILE),
            json!({"version_id": id, "vanilla_id": "1.21.1", "java_major_version": 21}).to_string()).unwrap();
        let vjson = json!({
            "id": id, "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "assetIndex": {"id": "17", "url": "u", "sha1": "s"},
            "downloads": {"client": {"url": "u", "sha1": "s", "size": 1}},
            "libraries": [
                {"name": "a:b:1", "downloads": {"artifact": {"path": "a/b/1/b-1.jar", "url": "u", "sha1": "s"}}},
                {"name": "w:win:1", "rules": [{"action": "allow", "os": {"name": "windows"}}],
                 "downloads": {"artifact": {"path": "w/win.jar", "url": "u", "sha1": "s"}}},
            ],
            "arguments": {
                "jvm": ["-Djava.library.path=${natives_directory}", "-cp", "${classpath}",
                        {"rules": [{"action": "allow", "os": {"name": "osx"}}], "value": "-XstartOnFirstThread"}],
                "game": ["--username", "${auth_player_name}", "--uuid", "${auth_uuid}", "--version", "${version_name}",
                         {"rules": [{"action": "allow", "features": {"is_demo_user": true}}], "value": "--demo"}],
            },
        });
        std::fs::write(root.join("versions").join(id).join(format!("{id}.json")), vjson.to_string()).unwrap();
        let t = perf::tune("1.21.1", &device("Adreno (TM) 740", 8192, 5000, 8, 2400, 1080, 120),
                           Preset::Performance, JvmProfile::Mobile, 21, false);
        let a = launch_command(&root, "Steve_01", &t, "/data/jre/bin/java", 2400, 1080).unwrap();
        assert_eq!(a[0], "/data/jre/bin/java");
        let main = a.iter().position(|x| x.ends_with("KnotClient")).unwrap();
        assert!(a[1..main].iter().any(|x| x == "-XX:+UseParallelGC"), "tuning flags precede main class");
        let cp = &a[a.iter().position(|x| x == "-cp").unwrap() + 1];
        assert!(cp.contains("a/b/1/b-1.jar") && cp.ends_with("1.21.1.jar") && !cp.contains("win.jar"));
        assert!(!a.iter().any(|x| x == "-XstartOnFirstThread" || x == "--demo"));
        assert!(a.windows(2).any(|w| w[0] == "--username" && w[1] == "Steve_01"));
        assert!(launch_command(&root, "x", &t, "java", 1, 1).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
