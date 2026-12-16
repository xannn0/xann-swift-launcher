//! Mod browser: search Modrinth for Fabric mods that work with a Minecraft version, pick the best
//! compatible build automatically, and keep track of the mods the user added (separately from
//! Swift's own FPS mods, which "Install Swift" manages).
use super::*;

pub const EXTRA_MANIFEST: &str = "swift_extra_mods.json";

pub struct ModHit {
    pub slug: String,
    pub title: String,
    pub author: String,
    pub description: String,
    pub downloads: u64,
    pub icon_url: String,
}

/// Fetches a Modrinth project icon for the UI. Missing icons are not errors.
pub fn fetch_icon(net: &Net, url: &str) -> Res<Option<Vec<u8>>> {
    if !url.starts_with("https://cdn.modrinth.com/") {
        return Ok(None);
    }
    net.get(url)
}

/// Looks up the icon address of an installed project (installed lists only store the slug).
pub fn project_icon_url(net: &Net, cfg: &Config, slug: &str) -> Res<String> {
    if slug.is_empty() || !slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("Invalid Modrinth project identifier.".into());
    }
    let project = net.json(&format!("{}/v2/project/{}", cfg.modrinth_api, slug))?;
    Ok(project["icon_url"].as_str().unwrap_or("").to_string())
}

/// A mod the user added from the browser, with every file it needed (dependencies included).
#[derive(Clone, Debug, PartialEq)]
pub struct Extra {
    pub slug: String,
    pub title: String,
    pub version: String,
    pub files: Vec<String>,
}

fn list_has(v: &Value, wanted: &str) -> bool {
    match v.as_array() {
        Some(a) => a.iter().any(|x| x.as_str() == Some(wanted)),
        None => true, // field missing: trust the server-side filter
    }
}

/// Picks the best build for `game` on Fabric: a stable release beats a beta, and within the same
/// kind the most recently published wins. Alpha builds are never chosen.
pub(crate) fn choose_best(versions: &[Value], game: &str, loader: &str) -> Option<Value> {
    let mut ok: Vec<&Value> = versions.iter().filter(|v| list_has(&v["game_versions"], game) && list_has(&v["loaders"], loader)).collect();
    ok.sort_by(|a, b| b["date_published"].as_str().unwrap_or("").cmp(a["date_published"].as_str().unwrap_or("")));
    for kind in ["release", "beta"] {
        if let Some(v) = ok.iter().find(|v| v["version_type"].as_str() == Some(kind)) {
            return Some((*v).clone());
        }
    }
    None
}

/// One page of results (20) for `query` (empty = most downloaded) and the total number of matches.
pub fn search(net: &Net, cfg: &Config, query: &str, game: &str, loader: &str, offset: u32) -> Res<(Vec<ModHit>, u32)> {
    if !valid_game_version(game) {
        return Err(format!("\"{}\" is not a valid Minecraft version.", game));
    }
    let query: String = query.chars().filter(|c| !c.is_control()).take(80).collect();
    let loader = safe_loader(loader);
    let facets = format!(
        "[[\"project_type:mod\"],[\"categories:{}\"],[\"versions:{}\"],[\"client_side:required\",\"client_side:optional\"]]",
        loader, game
    );
    let url = format!(
        "{}/v2/search?query={}&facets={}&index={}&limit=20&offset={}",
        cfg.modrinth_api,
        pct(query.trim()),
        pct(&facets),
        if query.trim().is_empty() { "downloads" } else { "relevance" },
        offset
    );
    let body = net.json(&url)?;
    let hits = body["hits"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|h| {
            Some(ModHit {
                slug: h["slug"].as_str()?.to_string(),
                title: h["title"].as_str().unwrap_or("?").to_string(),
                author: h["author"].as_str().unwrap_or("").to_string(),
                description: h["description"].as_str().unwrap_or("").to_string(),
                downloads: h["downloads"].as_u64().unwrap_or(0),
                icon_url: h["icon_url"].as_str().unwrap_or("").to_string(),
            })
        })
        .collect();
    Ok((hits, body["total_hits"].as_u64().unwrap_or(0) as u32))
}

/// Only plain loader names (fabric, quilt, forge, neoforge) may reach a Modrinth query.
pub fn safe_loader(loader: &str) -> &str {
    match loader { "fabric" | "quilt" | "forge" | "neoforge" => loader, _ => "fabric" }
}

/// The .jar files in a profile's mods folder, sorted by name.
pub fn list_jars(profile_dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(profile_dir.join("mods")).into_iter().flatten().flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.to_ascii_lowercase().ends_with(".jar")).collect();
    v.sort_by_key(|n| n.to_ascii_lowercase());
    v
}

pub fn list_extras(game_dir: &Path) -> Vec<Extra> {
    let v: Value = match fs::read(game_dir.join(EXTRA_MANIFEST)).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
        Some(v) => v,
        None => return Vec::new(),
    };
    v["mods"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            Some(Extra {
                slug: m["slug"].as_str()?.to_string(),
                title: m["title"].as_str().unwrap_or("").to_string(),
                version: m["version"].as_str().unwrap_or("").to_string(),
                files: m["files"].as_array()?.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
            })
        })
        .collect()
}

fn save_extras(game_dir: &Path, list: &[Extra]) -> Res<()> {
    fs::create_dir_all(game_dir).map_err(|e| e.to_string())?;
    let mods: Vec<Value> = list
        .iter()
        .map(|e| json!({ "slug": e.slug, "title": e.title, "version": e.version, "files": e.files }))
        .collect();
    write_json_atomic(&game_dir.join(EXTRA_MANIFEST), &json!({ "mods": mods }))
}

/// Files that must stay: Swift's own mods plus every other extra.
fn kept_files(game_dir: &Path, except_slug: &str) -> HashSet<String> {
    let mut keep: HashSet<String> = list_extras(game_dir).into_iter().filter(|e| e.slug != except_slug).flat_map(|e| e.files).collect();
    if let Some(s) = status_in(game_dir) {
        keep.extend(s.mod_files);
    }
    keep
}

fn delete_unused(game_dir: &Path, files: &[String], keep: &HashSet<String>, log: &dyn Fn(&str)) {
    for f in files {
        if keep.contains(f) {
            continue;
        }
        if let Ok(safe) = safe_jar_name(f) {
            let p = game_dir.join("mods").join(&safe);
            if p.is_file() && fs::remove_file(&p).is_ok() {
                log(&format!("  - removed {}", safe));
            }
        }
    }
}

/// Installs (or updates) one mod for `game`: best compatible build plus its required dependencies.
pub fn install_extra(net: &Net, cfg: &Config, game_dir: &Path, game: &str, loader: &str, slug: &str, title: &str, log: &dyn Fn(&str)) -> Res<Extra> {
    if !valid_game_version(game) {
        return Err(format!("\"{}\" is not a valid Minecraft version.", game));
    }
    let loader = safe_loader(loader);
    let chosen = resolve_mods(net, cfg, game, loader, &[slug.to_string()], log)?;
    let main = chosen.first().ok_or_else(|| format!("{} has no stable build for Minecraft {} on {}.", title, game, loader))?;
    let mods_dir = game_dir.join("mods");
    fs::create_dir_all(&mods_dir).map_err(|e| e.to_string())?;
    let mut files = Vec::new();
    for (index, v) in chosen.iter().enumerate() {
        let file = primary_file(v)?;
        log(&format!("Downloading mod/dependency {} of {}: {}...", index + 1, chosen.len(), file["filename"].as_str().unwrap_or("file")));
        let (name, fresh) = download_verified(net, file, &mods_dir, log)?;
        log(&format!("  {} {}", if fresh { "+ downloaded" } else { "= already there" }, name));
        files.push(name);
    }
    let extra = Extra {
        slug: slug.to_string(),
        title: title.to_string(),
        version: main["version_number"].as_str().unwrap_or("").to_string(),
        files,
    };
    let mut list = list_extras(game_dir);
    let old = list.iter().find(|e| e.slug == slug).cloned();
    list.retain(|e| e.slug != slug);
    list.push(extra.clone());
    save_extras(game_dir, &list)?;
    if let Some(old) = old {
        let mut keep = kept_files(game_dir, slug);
        keep.extend(extra.files.iter().cloned());
        delete_unused(game_dir, &old.files, &keep, log);
    }
    Ok(extra)
}

/// Removes a mod added from the browser, and dependency files nothing else uses.
pub fn remove_extra(game_dir: &Path, slug: &str, log: &dyn Fn(&str)) -> Res<()> {
    let mut list = list_extras(game_dir);
    if let Some(e) = list.iter().find(|e| e.slug == slug).cloned() {
        list.retain(|x| x.slug != slug);
        save_extras(game_dir, &list)?;
        delete_unused(game_dir, &e.files, &kept_files(game_dir, slug), log);
    }
    Ok(())
}

/// After Swift moves to another Minecraft version, re-pick the best build of every added mod.
/// Mods with no build for the new version are removed and listed in the log.
pub fn sync_extras(net: &Net, cfg: &Config, game_dir: &Path, game: &str, log: &dyn Fn(&str)) {
    for e in list_extras(game_dir) {
        log(&format!("Updating your mod {} for Minecraft {}...", e.title, game));
        match install_extra(net, cfg, game_dir, game, "fabric", &e.slug, &e.title, log) {
            Ok(_) => {}
            Err(err) => {
                log(&format!("  ! {} - {} Removing it.", e.title, err));
                let _ = remove_extra(game_dir, &e.slug, log);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ver(kind: &str, date: &str, games: &[&str], loaders: &[&str]) -> Value {
        json!({ "version_type": kind, "date_published": date, "game_versions": games, "loaders": loaders, "version_number": date })
    }

    #[test]
    fn release_beats_newer_beta_and_alpha_is_never_used() {
        let list = vec![
            ver("alpha", "2026-05-01", &["1.21.1"], &["fabric"]),
            ver("beta", "2026-04-01", &["1.21.1"], &["fabric"]),
            ver("release", "2026-01-01", &["1.21.1"], &["fabric"]),
            ver("release", "2025-12-01", &["1.21.1"], &["fabric"]),
        ];
        assert_eq!(choose_best(&list, "1.21.1", "fabric").unwrap()["date_published"], "2026-01-01");
        assert!(choose_best(&list[..1], "1.21.1", "fabric").is_none());
        assert_eq!(choose_best(&list[..2], "1.21.1", "fabric").unwrap()["version_type"], "beta");
    }

    #[test]
    fn newest_of_a_kind_wins_regardless_of_list_order() {
        let list = vec![ver("release", "2025-01-01", &["1.20.1"], &["fabric"]), ver("release", "2026-02-01", &["1.20.1"], &["fabric"])];
        assert_eq!(choose_best(&list, "1.20.1", "fabric").unwrap()["date_published"], "2026-02-01");
    }

    #[test]
    fn wrong_game_version_or_loader_is_rejected() {
        let list = vec![
            ver("release", "2026-01-01", &["1.20.4"], &["fabric"]),
            ver("release", "2026-02-01", &["1.21.1"], &["forge"]),
            ver("release", "2026-03-01", &["1.21.1", "1.21"], &["fabric", "quilt"]),
        ];
        assert_eq!(choose_best(&list, "1.21.1", "fabric").unwrap()["date_published"], "2026-03-01");
        assert!(choose_best(&list, "1.19", "fabric").is_none());
    }

    #[test]
    fn extras_are_listed_saved_and_removed_without_touching_shared_files() {
        let root = std::env::temp_dir().join(format!("swift-extras-{}", std::process::id()));
        let game = root.join(GAME_DIR_NAME);
        let mods = game.join("mods");
        fs::create_dir_all(&mods).unwrap();
        for f in ["a.jar", "b.jar", "shared.jar"] {
            fs::write(mods.join(f), b"x").unwrap();
        }
        let a = Extra { slug: "a".into(), title: "A".into(), version: "1".into(), files: vec!["a.jar".into(), "shared.jar".into()] };
        let b = Extra { slug: "b".into(), title: "B".into(), version: "2".into(), files: vec!["b.jar".into(), "shared.jar".into()] };
        save_extras(&game, &[a.clone(), b.clone()]).unwrap();
        assert_eq!(list_extras(&game), vec![a, b.clone()]);
        remove_extra(&game, "a", &|_| {}).unwrap();
        assert!(!mods.join("a.jar").exists());
        assert!(mods.join("shared.jar").exists(), "still needed by B");
        remove_extra(&game, "b", &|_| {}).unwrap();
        assert!(!mods.join("b.jar").exists() && !mods.join("shared.jar").exists());
        assert!(list_extras(&game).is_empty());
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn path_tricks_in_a_manifest_cannot_delete_other_files() {
        let root = std::env::temp_dir().join(format!("swift-extras-evil-{}", std::process::id()));
        let game = root.join(GAME_DIR_NAME);
        fs::create_dir_all(game.join("mods")).unwrap();
        fs::write(root.join("precious.jar"), b"x").unwrap();
        let evil = Extra { slug: "e".into(), title: "E".into(), version: "1".into(), files: vec!["../../precious.jar".into()] };
        save_extras(&game, &[evil]).unwrap();
        remove_extra(&game, "e", &|_| {}).unwrap();
        assert!(root.join("precious.jar").exists());
        fs::remove_dir_all(&root).ok();
    }
}
