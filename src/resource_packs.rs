//! Modrinth resource-pack search and safe installation.
use super::*;
use std::path::Path;

const MANIFEST: &str = "swift_resource_packs.json";

#[derive(Clone, Debug, PartialEq)]
pub struct ResourcePack {
    pub slug: String,
    pub title: String,
    pub author: String,
    pub description: String,
    pub downloads: u64,
    pub icon_url: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InstalledPack {
    pub slug: String,
    pub title: String,
    pub version: String,
    pub file: String,
}

fn safe_pack_filename(name: &str) -> Res<String> {
    let lower = name.to_ascii_lowercase();
    if !name.is_empty()
        && lower.ends_with(".zip")
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && !name.contains('\0')
    {
        Ok(name.to_string())
    } else {
        Err(format!("Unexpected resource-pack file name: {:?}", name))
    }
}

fn primary_file(version: &Value) -> Res<&Value> {
    let files = version["files"].as_array().filter(|files| !files.is_empty())
        .ok_or_else(|| "This resource pack version has no downloadable file.".to_string())?;
    Ok(files.iter().find(|f| f["primary"].as_bool() == Some(true)).unwrap_or(&files[0]))
}

fn installed_path(game_dir: &Path) -> std::path::PathBuf {
    game_dir.join(MANIFEST)
}

pub fn list_installed(game_dir: &Path) -> Vec<InstalledPack> {
    let value: Value = match fs::read(installed_path(game_dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
        Some(value) => value,
        None => return Vec::new(),
    };
    value["packs"].as_array().into_iter().flatten().filter_map(|p| Some(InstalledPack {
        slug: p["slug"].as_str()?.to_string(),
        title: p["title"].as_str().unwrap_or("").to_string(),
        version: p["version"].as_str().unwrap_or("").to_string(),
        file: p["file"].as_str()?.to_string(),
    })).collect()
}

fn save_installed(game_dir: &Path, packs: &[InstalledPack]) -> Res<()> {
    fs::create_dir_all(game_dir).map_err(|e| e.to_string())?;
    let rows: Vec<Value> = packs.iter().map(|p| json!({
        "slug": p.slug, "title": p.title, "version": p.version, "file": p.file
    })).collect();
    write_json_atomic(&installed_path(game_dir), &json!({ "packs": rows }))
}

/// Searches Modrinth for resource packs compatible with the selected Minecraft version.
pub fn search(net: &Net, cfg: &Config, query: &str, game: &str, offset: u32) -> Res<(Vec<ResourcePack>, u32)> {
    if !valid_game_version(game) {
        return Err(format!("\"{}\" is not a valid Minecraft version.", game));
    }
    let query: String = query.chars().filter(|c| !c.is_control()).take(80).collect();
    let facets = format!("[[\"project_type:resourcepack\"],[\"versions:{}\"]]", game);
    let url = format!("{}/v2/search?query={}&facets={}&index={}&limit=20&offset={}",
        cfg.modrinth_api, pct(query.trim()), pct(&facets),
        if query.trim().is_empty() { "downloads" } else { "relevance" }, offset);
    let body = net.json(&url)?;
    let packs = body["hits"].as_array().into_iter().flatten().filter_map(|h| Some(ResourcePack {
        slug: h["slug"].as_str()?.to_string(),
        title: h["title"].as_str().unwrap_or("?").to_string(),
        author: h["author"].as_str().unwrap_or("").to_string(),
        description: h["description"].as_str().unwrap_or("").to_string(),
        downloads: h["downloads"].as_u64().unwrap_or(0),
        icon_url: h["icon_url"].as_str().unwrap_or("").to_string(),
    })).collect();
    Ok((packs, body["total_hits"].as_u64().unwrap_or(0) as u32))
}

/// Downloads the newest stable compatible release and verifies its published SHA-512.
pub fn install(net: &Net, cfg: &Config, game_dir: &Path, game: &str, slug: &str, title: &str, log: &dyn Fn(&str)) -> Res<InstalledPack> {
    if !valid_game_version(game) { return Err(format!("\"{}\" is not a valid Minecraft version.", game)); }
    if slug.is_empty() || !slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("Invalid Modrinth project identifier.".into());
    }
    let url = format!("{}/v2/project/{}/version?game_versions={}", cfg.modrinth_api, slug, pct(&json!([game]).to_string()));
    let versions = net.json(&url)?;
    let rows = versions.as_array().ok_or_else(|| "Modrinth returned an invalid version list.".to_string())?;
    let chosen = rows.iter().find(|v| v["version_type"].as_str() == Some("release"))
        .or_else(|| rows.iter().find(|v| v["version_type"].as_str() == Some("beta")))
        .ok_or_else(|| format!("{} has no stable compatible version for Minecraft {}.", title, game))?;
    let file = primary_file(chosen)?;
    let filename = safe_pack_filename(file["filename"].as_str().unwrap_or(""))?;
    let expected = file["hashes"]["sha512"].as_str().ok_or_else(|| format!("No SHA-512 checksum for {}; refusing installation.", filename))?.to_ascii_lowercase();
    let url = file["url"].as_str().ok_or_else(|| format!("No download URL for {}.", filename))?;
    let data = net.get_with_progress(url, &|done, total| {
        if total > 0 { log(&format!("Downloading {}: {}%", filename, (done.saturating_mul(100) / total).min(100))); }
        else { log(&format!("Downloading {}: {} received", filename, done)); }
    })?.ok_or_else(|| format!("{} was not found on Modrinth.", filename))?;
    if sha512_hex(&data) != expected {
        return Err(format!("Checksum mismatch for {}. The download was not installed.", filename));
    }
    let packs_dir = game_dir.join("resourcepacks");
    fs::create_dir_all(&packs_dir).map_err(|e| e.to_string())?;
    let dest = packs_dir.join(&filename);
    let tmp = packs_dir.join(format!("{}.part", filename));
    fs::write(&tmp, &data).map_err(|e| format!("Could not write {}: {}", tmp.display(), e))?;
    fs::rename(&tmp, &dest).map_err(|e| format!("Could not save {}: {}", dest.display(), e))?;
    let installed = InstalledPack {
        slug: slug.to_string(), title: title.to_string(),
        version: chosen["version_number"].as_str().unwrap_or("").to_string(),
        file: filename,
    };
    let mut all = list_installed(game_dir);
    all.retain(|p| p.slug != slug);
    all.push(installed.clone());
    save_installed(game_dir, &all)?;
    Ok(installed)
}

pub fn remove(game_dir: &Path, slug: &str) -> Res<()> {
    let mut all = list_installed(game_dir);
    if let Some(pack) = all.iter().find(|p| p.slug == slug).cloned() {
        let filename = safe_pack_filename(&pack.file)?;
        let path = game_dir.join("resourcepacks").join(filename);
        if path.is_file() { fs::remove_file(path).map_err(|e| e.to_string())?; }
        all.retain(|p| p.slug != slug);
        save_installed(game_dir, &all)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_or_non_zip_pack_names() {
        assert!(safe_pack_filename("Faithful.zip").is_ok());
        assert!(safe_pack_filename("../bad.zip").is_err());
        assert!(safe_pack_filename("folder/bad.zip").is_err());
        assert!(safe_pack_filename("bad.jar").is_err());
    }

    #[test]
    fn installed_manifest_round_trips() {
        let dir = std::env::temp_dir().join(format!("swift-resource-packs-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let pack = InstalledPack { slug: "test-pack".into(), title: "Test Pack".into(), version: "1.0".into(), file: "test.zip".into() };
        save_installed(&dir, &[pack.clone()]).unwrap();
        assert_eq!(list_installed(&dir), vec![pack]);
        fs::remove_dir_all(dir).ok();
    }

    /// Runs a real install against a local stand-in that, like Modrinth, only answers under /v2.
    #[test]
    fn install_uses_the_v2_api_and_saves_the_pack() {
        use std::io::{Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", server.local_addr().unwrap());
        let data = b"stand-in pack".to_vec();
        let list = json!([{"version_type": "release", "version_number": "1.0", "files": [{
            "primary": true, "filename": "pack.zip", "url": format!("{}/pack.zip", base),
            "hashes": {"sha512": sha512_hex(&data)}}]}]).to_string().into_bytes();
        let body = data.clone();
        std::thread::spawn(move || {
            for stream in server.incoming() {
                let mut stream = stream.unwrap();
                let mut request = [0u8; 4096];
                let n = stream.read(&mut request).unwrap();
                let request = String::from_utf8_lossy(&request[..n]).into_owned();
                let (status, reply) = if request.starts_with("GET /v2/project/demo/version?") {
                    ("200 OK", list.clone())
                } else if request.starts_with("GET /pack.zip") {
                    ("200 OK", body.clone())
                } else {
                    ("404 Not Found", Vec::new())
                };
                let head = format!("HTTP/1.1 {}\\r\\nContent-Length: {}\\r\\nConnection: close\\r\\n\\r\\n", status, reply.len());
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(&reply).unwrap();
            }
        });
        let dir = std::env::temp_dir().join(format!("swift-pack-install-{}", std::process::id()));
        let cfg = Config { modrinth_api: base, ..Config::from_env() };
        install(&Net::new(), &cfg, &dir, "1.21.1", "demo", "Demo", &|_| {}).unwrap();
        assert_eq!(fs::read(dir.join("resourcepacks/pack.zip")).unwrap(), data);
        assert_eq!(list_installed(&dir).len(), 1);
        fs::remove_dir_all(dir).ok();
    }
}
