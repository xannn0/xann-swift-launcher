//! Modrinth modpack discovery and safe .mrpack installation into isolated instances.
use super::*;
use mc_launcher_core::prelude::{InstallRequest, JavaInstallPolicy, Launcher, LoaderSpec, LoaderVersion};
use std::path::{Component, Path, PathBuf};

const MAX_PACK_EXPANDED: u64 = 512 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct ModpackHit {
    pub slug: String,
    pub title: String,
    pub author: String,
    pub description: String,
    pub downloads: u64,
    pub icon_url: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InstalledModpack {
    pub slug: String,
    pub title: String,
    pub minecraft_version: String,
    pub loader: String,
    pub loader_version: String,
    pub version_id: String,
    pub java_major: u32,
}

fn loader_spec(loader: &str, version: &str) -> Res<LoaderSpec> {
    let version = LoaderVersion::Exact(version.to_string());
    match loader {
        "fabric" => Ok(LoaderSpec::Fabric { version }),
        "quilt" => Ok(LoaderSpec::Quilt { version }),
        "forge" => Ok(LoaderSpec::Forge { version }),
        "neoforge" => Ok(LoaderSpec::NeoForge { version }),
        _ => Err(format!("Unsupported modpack loader: {}", loader)),
    }
}

fn safe_relative_path(raw: &str) -> Res<PathBuf> {
    if raw.is_empty() || raw.contains('\\') || raw.contains('\0') {
        return Err(format!("Unsafe modpack path: {:?}", raw));
    }
    let path = Path::new(raw);
    if path.is_absolute() || path.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(format!("Unsafe modpack path: {:?}", raw));
    }
    Ok(path.to_path_buf())
}

fn sha1_hex(data: &[u8]) -> String {
    use sha2::Digest;
    // SHA-1 is required by the Modrinth .mrpack format for some file entries.
    format!("{:x}", sha1::Sha1::digest(data))
}

fn pack_manifest(bytes: &[u8]) -> Res<Value> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| format!("Modpack archive is invalid: {}", e))?;
    let mut file = archive.by_name("modrinth.index.json")
        .map_err(|_| "This is not a valid Modrinth .mrpack (missing modrinth.index.json).".to_string())?;
    let mut data = Vec::new();
    file.take(4 * 1024 * 1024).read_to_end(&mut data)
        .map_err(|e| format!("Could not read modpack manifest: {}", e))?;
    serde_json::from_slice(&data).map_err(|e| format!("Modpack manifest is invalid: {}", e))
}

fn manifest_loader(manifest: &Value) -> Res<(String, String, String)> {
    if manifest["game"].as_str() != Some("minecraft") {
        return Err("This Modrinth pack does not target Minecraft.".into());
    }
    let game = manifest["dependencies"]["minecraft"].as_str()
        .ok_or("Modpack manifest is missing its Minecraft version.")?.to_string();
    if !valid_game_version(&game) { return Err("Modpack contains an invalid Minecraft version.".into()); }
    for (key, loader) in [("fabric-loader", "fabric"), ("quilt-loader", "quilt"), ("forge", "forge"), ("neoforge", "neoforge")] {
        if let Some(version) = manifest["dependencies"][key].as_str() {
            if !version.is_empty() { return Ok((game, loader.to_string(), version.to_string())); }
        }
    }
    Err("This modpack does not specify a supported Fabric, Quilt, Forge, or NeoForge loader.".into())
}

fn extract_overrides(bytes: &[u8], instance: &Path, log: &dyn Fn(&str)) -> Res<()> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| format!("Modpack archive is invalid: {}", e))?;
    let mut expanded = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
        let raw = entry.name().to_string();
        let Some(relative) = raw.strip_prefix("overrides/").or_else(|| raw.strip_prefix("client-overrides/")) else {
            continue;
        };
        if relative.is_empty() { continue; }
        let relative = safe_relative_path(relative)?;
        expanded = expanded.saturating_add(entry.size());
        if expanded > MAX_PACK_EXPANDED {
            return Err("Modpack overrides expand beyond the 512 MB safety limit.".into());
        }
        let output = instance.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(&output).map_err(|e| format!("Could not create modpack folder: {}", e))?;
        } else {
            if let Some(parent) = output.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("Could not create modpack folder: {}", e))?;
            }
            let mut out = fs::File::create(&output).map_err(|e| format!("Could not write modpack file: {}", e))?;
            std::io::copy(&mut entry, &mut out).map_err(|e| format!("Could not extract modpack file: {}", e))?;
        }
    }
    log("Applied client-side modpack overrides.");
    Ok(())
}

/// Search Modrinth modpacks for a Minecraft version. Loader compatibility is checked against the pack manifest during install.
pub fn search(net: &Net, cfg: &Config, query: &str, game: &str, offset: u32) -> Res<(Vec<ModpackHit>, u32)> {
    if !valid_game_version(game) { return Err(format!("\"{}\" is not a valid Minecraft version.", game)); }
    let query: String = query.chars().filter(|c| !c.is_control()).take(80).collect();
    let facets = format!("[[\"project_type:modpack\"],[\"versions:{}\"]]", game);
    let url = format!("{}/v2/search?query={}&facets={}&index={}&limit=20&offset={}",
        cfg.modrinth_api, pct(query.trim()), pct(&facets),
        if query.trim().is_empty() { "downloads" } else { "relevance" }, offset);
    let body = net.json(&url)?;
    let hits = body["hits"].as_array().into_iter().flatten().filter_map(|h| Some(ModpackHit {
        slug: h["slug"].as_str()?.to_string(),
        title: h["title"].as_str().unwrap_or("?").to_string(),
        author: h["author"].as_str().unwrap_or("").to_string(),
        description: h["description"].as_str().unwrap_or("").to_string(),
        downloads: h["downloads"].as_u64().unwrap_or(0),
        icon_url: h["icon_url"].as_str().unwrap_or("").to_string(),
    })).collect();
    Ok((hits, body["total_hits"].as_u64().unwrap_or(0) as u32))
}

/// Downloads a Modrinth pack, verifies every file hash, applies safe client overrides, and installs its loader.
pub fn install(net: &Net, cfg: &Config, mc_dir: &Path, slug: &str, title: &str, requested_game: &str, log: &dyn Fn(&str)) -> Res<InstalledModpack> {
    if slug.is_empty() || !slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("Invalid Modrinth modpack identifier.".into());
    }
    let versions_url = format!("{}/v2/project/{}/version", cfg.modrinth_api, slug);
    let versions = net.json(&versions_url)?;
    if !valid_game_version(requested_game) {
        return Err("Select a valid Minecraft version before installing a modpack.".into());
    }
    let compatible = |v: &&Value| {
        let game_matches = v["game_versions"].as_array()
            .map(|games| games.iter().any(|g| g.as_str() == Some(requested_game)))
            .unwrap_or(false);
        let loader_matches = v["loaders"].as_array()
            .map(|loaders| loaders.iter().filter_map(Value::as_str)
                .any(|loader| matches!(loader, "fabric" | "quilt" | "forge" | "neoforge")))
            .unwrap_or(false);
        game_matches && loader_matches
    };
    let rows = versions.as_array().ok_or("Modrinth returned an invalid version list.")?;
    let version = rows.iter()
        .filter(compatible)
        .find(|v| v["version_type"].as_str() == Some("release"))
        .or_else(|| rows.iter().filter(compatible).find(|v| v["version_type"].as_str() == Some("beta")))
        .ok_or_else(|| format!("This modpack has no published Fabric, Quilt, Forge, or NeoForge release for Minecraft {}.", requested_game))?;
    let file = version["files"].as_array().and_then(|files| files.iter()
        .find(|f| f["primary"].as_bool() == Some(true))
        .or_else(|| files.first())).ok_or("Modrinth modpack version has no .mrpack file.")?;
    let filename = file["filename"].as_str().unwrap_or("");
    if !filename.to_ascii_lowercase().ends_with(".mrpack") { return Err("Modrinth did not provide a .mrpack archive.".into()); }
    let url = file["url"].as_str().ok_or("Modpack download URL is missing.")?;
    log(&format!("Downloading {} from Modrinth...", title));
    let bytes = net.get_with_progress(url, &|done, total| {
        if total > 0 { log(&format!("Downloading modpack archive: {}%", (done.saturating_mul(100) / total).min(100))); }
        else { log(&format!("Downloading modpack archive: {} received", done)); }
    })?.ok_or("Modpack archive was not found.")?;
    if let Some(expected) = file["hashes"]["sha512"].as_str() {
        if !sha512_hex(&bytes).eq_ignore_ascii_case(expected) { return Err("Modpack archive SHA-512 verification failed.".into()); }
    } else if let Some(expected) = file["hashes"]["sha1"].as_str() {
        if !sha1_hex(&bytes).eq_ignore_ascii_case(expected) { return Err("Modpack archive SHA-1 verification failed.".into()); }
    } else { return Err("Modpack archive has no supported checksum; refusing installation.".into()); }

    let manifest = pack_manifest(&bytes)?;
    let (game, loader, loader_version) = manifest_loader(&manifest)?;
    let instance_id = format!("{}-{}", slug, &game.replace('.', "-"));
    let instance = mc_dir.join("instances").join(&instance_id);
    fs::create_dir_all(&instance).map_err(|e| format!("Could not create modpack instance: {}", e))?;

    let files = manifest["files"].as_array().ok_or("Modpack manifest has no files list.")?;
    for (index, item) in files.iter().enumerate() {
        if item["env"]["client"].as_str() == Some("unsupported") { continue; }
        let relative = safe_relative_path(item["path"].as_str().unwrap_or(""))?;
        let hashes = &item["hashes"];
        let expected512 = hashes["sha512"].as_str();
        let expected1 = hashes["sha1"].as_str();
        if expected512.is_none() && expected1.is_none() { return Err(format!("Modpack file {} has no checksum.", relative.display())); }
        let dest = instance.join(&relative);
        if let Some(parent) = dest.parent() { fs::create_dir_all(parent).map_err(|e| e.to_string())?; }
        if dest.is_file() {
            let existing = fs::read(&dest).map_err(|e| e.to_string())?;
            if expected512.map(|h| sha512_hex(&existing).eq_ignore_ascii_case(h)).unwrap_or(false)
                || expected1.map(|h| sha1_hex(&existing).eq_ignore_ascii_case(h)).unwrap_or(false) { continue; }
        }
        let urls = item["downloads"].as_array().ok_or("Modpack file is missing download URLs.")?;
        let download_url = urls.first().and_then(Value::as_str).ok_or("Modpack file has no download URL.")?;
        let data = net.get_with_progress(download_url, &|done, total| {
            if total > 0 { log(&format!("Downloading {}: {}%", relative.display(), (done.saturating_mul(100) / total).min(100))); }
            else { log(&format!("Downloading {}: {} received", relative.display(), done)); }
        })?.ok_or("A modpack file download was not found.")?;
        let verified = expected512.map(|h| sha512_hex(&data).eq_ignore_ascii_case(h)).unwrap_or(false)
            || expected1.map(|h| sha1_hex(&data).eq_ignore_ascii_case(h)).unwrap_or(false);
        if !verified { return Err(format!("Checksum verification failed for {}.", relative.display())); }
        let tmp = PathBuf::from(format!("{}.part", dest.display()));
        fs::write(&tmp, &data).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
        if index % 10 == 0 { log(&format!("Downloaded modpack files: {} / {}", index + 1, files.len())); }
    }

    extract_overrides(&bytes, &instance, log)?;
    log(&format!("Installing Minecraft {} with {} {}...", game, loader, loader_version));
    let launcher = Launcher::new(mc_dir);
    let result = launcher.install(InstallRequest {
        minecraft_version: game.clone(),
        loader: Some(loader_spec(&loader, &loader_version)?),
        java: JavaInstallPolicy::Auto,
    }).map_err(|e| format!("Could not install modpack loader: {}", e))?;
    let java_major = required_java_major(mc_dir, &game);
    let runtime = ensure_temurin_runtime(net, mc_dir, java_major, log)?;
    let _ = runtime;
    let installed = InstalledModpack {
        slug: slug.to_string(), title: title.to_string(), minecraft_version: game,
        loader, loader_version, version_id: result.version_id, java_major,
    };
    write_json_atomic(&instance.join("swift_modpack.json"), &json!({
        "slug": installed.slug, "title": installed.title,
        "minecraft_version": installed.minecraft_version, "loader": installed.loader,
        "loader_version": installed.loader_version, "version_id": installed.version_id,
        "java_major": installed.java_major
    }))?;
    Ok(installed)
}

/// Launches an installed modpack with an isolated game directory, using the signed-in Microsoft
/// account if there is one and a local offline identity otherwise.
pub fn launch(mc_dir: &Path, pack: &InstalledModpack, username: &str, microsoft: Option<&crate::auth::MicrosoftAccount>, ram: u32) -> Res<std::process::Child> {
    use mc_launcher_core::prelude::{Account, LaunchOptions, Launcher};
    let valid = (3..=16).contains(&username.len())
        && username.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if microsoft.is_none() && !valid { return Err("Offline username must be 3-16 characters and use only letters, numbers, or underscores.".into()); }
    let instance = mc_dir.join("instances").join(format!("{}-{}", pack.slug, pack.minecraft_version.replace('.', "-")));
    let launcher = Launcher::new(mc_dir);
    let version = launcher.load_version(&pack.version_id)
        .map_err(|e| format!("Could not load modpack profile: {}", e))?;
    let runtime_root = mc_dir.join("runtime").join(format!("temurin-{}", pack.java_major));
    let java = find_javaw_executable(&runtime_root)
        .ok_or("The required Java runtime for this modpack is missing. Reinstall the modpack.")?;
    let mut command = launcher.build_launch_command_from_version(
        &version,
        LaunchOptions {
            account: match microsoft {
                Some(a) => Account::Microsoft { username: a.username.clone(), uuid: a.uuid.clone(), access_token: a.access_token.clone() },
                None => Account::offline(username),
            },
            java_executable: Some(java),
            game_directory: Some(instance.clone()),
            ..Default::default()
        },
    ).map_err(|e| format!("Could not prepare modpack launch: {}", e))?;
    add_java_args(&mut command.args, ram.clamp(2, 8));
    let logs = instance.join("logs");
    fs::create_dir_all(&logs).map_err(|e| format!("Could not create modpack log folder: {}", e))?;
    let log_file = fs::File::create(logs.join("swift-launcher-launch.log"))
        .map_err(|e| format!("Could not create modpack launch log: {}", e))?;
    let stderr = log_file.try_clone().map_err(|e| e.to_string())?;
    let mut child = std::process::Command::new(&command.executable);
    child.args(&command.args).current_dir(&command.working_dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(log_file))
        .stderr(std::process::Stdio::from(stderr));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        child.creation_flags(0x0800_0000);
    }
    crate::prefer_dedicated_gpu(child.get_program());
    child.spawn().map_err(|e| format!("Could not start modpack: {}", e))
}

/// Removes only a verified Swift-managed instance; unrelated folders are never deleted.
pub fn remove_installed(mc_dir: &Path, pack: &InstalledModpack) -> Res<()> {
    if pack.slug.is_empty() || !pack.slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        || !valid_game_version(&pack.minecraft_version) {
        return Err("Invalid modpack identity; refusing to remove files.".into());
    }
    let instances = mc_dir.join("instances");
    let instance = instances.join(format!("{}-{}", pack.slug, pack.minecraft_version.replace('.', "-")));
    let metadata_path = instance.join("swift_modpack.json");
    let metadata: Value = fs::read(&metadata_path)
        .map_err(|e| format!("Could not verify installed modpack: {}", e))
        .and_then(|b| serde_json::from_slice(&b).map_err(|e| format!("Modpack metadata is invalid: {}", e)))?;
    if metadata["slug"].as_str() != Some(pack.slug.as_str())
        || metadata["minecraft_version"].as_str() != Some(pack.minecraft_version.as_str()) {
        return Err("The selected folder does not match this modpack; refusing to remove it.".into());
    }
    let root = fs::canonicalize(&instances).map_err(|e| format!("Could not verify instances folder: {}", e))?;
    let target = fs::canonicalize(&instance).map_err(|e| format!("Could not verify modpack folder: {}", e))?;
    if target.parent() != Some(root.as_path()) {
        return Err("Modpack folder is outside the instances directory; refusing to remove it.".into());
    }
    fs::remove_dir_all(&target).map_err(|e| format!("Could not remove modpack: {}", e))
}

pub fn list_installed(mc_dir: &Path) -> Vec<InstalledModpack> {
    let root = mc_dir.join("instances");
    let mut found = Vec::new();
    let entries = match fs::read_dir(root) { Ok(v) => v, Err(_) => return found };
    for entry in entries.flatten() {
        let path = entry.path().join("swift_modpack.json");
        let value: Value = match fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
            Some(v) => v, None => continue,
        };
        if let (Some(slug), Some(title), Some(game), Some(loader), Some(loader_version), Some(version_id), Some(java_major)) = (
            value["slug"].as_str(), value["title"].as_str(), value["minecraft_version"].as_str(),
            value["loader"].as_str(), value["loader_version"].as_str(), value["version_id"].as_str(),
            value["java_major"].as_u64()
        ) {
            found.push(InstalledModpack {
                slug: slug.into(), title: title.into(), minecraft_version: game.into(), loader: loader.into(),
                loader_version: loader_version.into(), version_id: version_id.into(), java_major: java_major as u32
            });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_modpack_paths() {
        assert!(safe_relative_path("mods/example.jar").is_ok());
        assert!(safe_relative_path("../outside.jar").is_err());
        assert!(safe_relative_path("/absolute.jar").is_err());
        assert!(safe_relative_path("mods\\\\bad.jar").is_err());
    }

    #[test]
    fn accepts_supported_loader_manifest() {
        let manifest = json!({"game":"minecraft","dependencies":{"minecraft":"1.21.1","neoforge":"21.1.1"}});
        assert_eq!(manifest_loader(&manifest).unwrap(), ("1.21.1".into(), "neoforge".into(), "21.1.1".into()));
        assert!(loader_spec("unknown", "1").is_err());
    }
}
