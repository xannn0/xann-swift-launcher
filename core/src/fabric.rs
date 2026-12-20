//! Fabric loader: fetch the profile JSON from meta.fabricmc.net and merge it into the
//! vanilla version JSON, so the rest of the launcher sees one ordinary version.
use crate::{Error, Result};
use serde_json::{json, Value};

pub const FABRIC_META: &str = "https://meta.fabricmc.net";

/// "group:artifact:version[:classifier]" -> "group/path/artifact/version/artifact-version[-classifier].jar"
pub fn maven_path(name: &str) -> Option<String> {
    let mut p = name.split(':');
    let (g, a, v) = (p.next()?, p.next()?, p.next()?);
    let class = p.next().map(|c| format!("-{c}")).unwrap_or_default();
    Some(format!("{}/{a}/{v}/{a}-{v}{class}.jar", g.replace('.', "/")))
}

fn ga_key(name: &str) -> String {
    let mut p = name.split(':');
    let (g, a) = (p.next().unwrap_or(""), p.next().unwrap_or(""));
    let class = name.split(':').nth(3).unwrap_or("");
    format!("{g}:{a}:{class}")
}

pub async fn latest_stable_loader(c: &reqwest::Client, meta: &str, game: &str) -> Result<String> {
    let list: Value = c.get(format!("{meta}/v2/versions/loader/{game}")).send().await?.error_for_status()?.json().await?;
    list.as_array()
        .into_iter()
        .flatten()
        .find(|e| e["loader"]["stable"].as_bool() == Some(true))
        .and_then(|e| e["loader"]["version"].as_str().map(String::from))
        .ok_or_else(|| Error::Other(format!("Fabric has no stable loader for Minecraft {game}.")))
}

pub async fn fetch_profile(c: &reqwest::Client, meta: &str, game: &str, loader: &str) -> Result<Value> {
    Ok(c.get(format!("{meta}/v2/versions/loader/{game}/{loader}/profile/json")).send().await?.error_for_status()?.json().await?)
}

/// Merges a Fabric profile into the vanilla JSON: Fabric's main class, its libraries (converted to
/// the standard downloads.artifact form, replacing vanilla copies of the same artifact), and
/// appended JVM/game arguments.
pub fn merge_profile(vanilla: &mut Value, fabric: &Value) -> Result<()> {
    let fab_libs: Vec<Value> = fabric["libraries"].as_array().cloned().unwrap_or_default();
    let mut converted = Vec::new();
    for l in &fab_libs {
        let name = l["name"].as_str().ok_or_else(|| Error::Other("Fabric library without a name".into()))?;
        let path = maven_path(name).ok_or_else(|| Error::Other(format!("Bad Maven name {name}")))?;
        let base = l["url"].as_str().unwrap_or("https://maven.fabricmc.net/").trim_end_matches('/');
        let sha1 = l["sha1"].as_str().ok_or_else(|| Error::Other(format!("Fabric library {name} has no sha1")))?;
        converted.push(json!({
            "name": name,
            "downloads": { "artifact": {
                "path": path, "url": format!("{base}/{path}"), "sha1": sha1,
                "size": l["size"].as_u64().unwrap_or(0),
            }},
        }));
    }
    let replaced: std::collections::HashSet<String> =
        converted.iter().filter_map(|l| l["name"].as_str().map(ga_key)).collect();
    let libs = vanilla["libraries"].as_array_mut().ok_or_else(|| Error::Other("vanilla JSON has no libraries".into()))?;
    libs.retain(|l| !l["name"].as_str().map_or(false, |n| replaced.contains(&ga_key(n))));
    libs.splice(0..0, converted); // Fabric first so its classes win on the classpath

    if let Some(m) = fabric["mainClass"].as_str() {
        vanilla["mainClass"] = json!(m);
    }
    if let Some(id) = fabric["id"].as_str() {
        vanilla["id"] = json!(id);
    }
    for kind in ["jvm", "game"] {
        if let Some(extra) = fabric["arguments"][kind].as_array() {
            let target = vanilla["arguments"][kind].as_array().cloned().unwrap_or_default();
            vanilla["arguments"][kind] = Value::Array(target.into_iter().chain(extra.iter().cloned()).collect());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn maven_coordinates() {
        assert_eq!(maven_path("net.fabricmc:fabric-loader:0.16.9").unwrap(),
                   "net/fabricmc/fabric-loader/0.16.9/fabric-loader-0.16.9.jar");
        assert_eq!(maven_path("org.lwjgl:lwjgl:3.3.3:natives-linux").unwrap(),
                   "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-linux.jar");
        assert!(maven_path("broken").is_none());
    }
    #[test]
    fn merge_replaces_duplicates_and_appends_args() {
        let mut v = json!({
            "id": "1.21.1", "mainClass": "net.minecraft.client.main.Main",
            "libraries": [
                {"name": "org.ow2.asm:asm:9.3", "downloads": {"artifact": {"path": "x", "url": "u", "sha1": "s"}}},
                {"name": "com.mojang:blocklist:1.0.10", "downloads": {"artifact": {"path": "y", "url": "u", "sha1": "s"}}},
            ],
            "arguments": {"game": ["--username", "${auth_player_name}"], "jvm": ["-cp", "${classpath}"]},
        });
        let f = json!({
            "id": "fabric-loader-0.16.9-1.21.1", "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [
                {"name": "org.ow2.asm:asm:9.7", "url": "https://maven.fabricmc.net/", "sha1": "abc", "size": 10},
                {"name": "net.fabricmc:fabric-loader:0.16.9", "url": "https://maven.fabricmc.net/", "sha1": "def", "size": 20},
            ],
            "arguments": {"game": [], "jvm": ["-DFabricMcEmu= net.minecraft.client.main.Main "]},
        });
        merge_profile(&mut v, &f).unwrap();
        assert_eq!(v["mainClass"], "net.fabricmc.loader.impl.launch.knot.KnotClient");
        assert_eq!(v["id"], "fabric-loader-0.16.9-1.21.1");
        let names: Vec<_> = v["libraries"].as_array().unwrap().iter().map(|l| l["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["org.ow2.asm:asm:9.7", "net.fabricmc:fabric-loader:0.16.9", "com.mojang:blocklist:1.0.10"]);
        assert_eq!(v["libraries"][1]["downloads"]["artifact"]["url"],
                   "https://maven.fabricmc.net/net/fabricmc/fabric-loader/0.16.9/fabric-loader-0.16.9.jar");
        assert_eq!(v["arguments"]["jvm"].as_array().unwrap().len(), 3);
    }
}
