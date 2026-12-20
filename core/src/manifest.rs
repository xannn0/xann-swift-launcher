//! Mojang version manifest + version JSON parsing and library rule resolution.
use crate::{Error, Result};
use serde::Deserialize;
use std::collections::HashMap;

pub const MANIFEST_URL: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";

#[derive(Debug, Deserialize, Clone)]
pub struct VersionManifest {
    pub latest: Latest,
    pub versions: Vec<VersionEntry>,
}
#[derive(Debug, Deserialize, Clone)]
pub struct Latest {
    pub release: String,
    pub snapshot: String,
}
#[derive(Debug, Deserialize, Clone)]
pub struct VersionEntry {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub url: String,
    pub sha1: String,
}

impl VersionManifest {
    pub fn find(&self, id: &str) -> Result<&VersionEntry> {
        self.versions
            .iter()
            .find(|v| v.id == id)
            .ok_or_else(|| Error::VersionNotFound(id.to_string()))
    }
}

#[derive(Debug, Deserialize, Clone)]
pub struct VersionJson {
    pub id: String,
    #[serde(rename = "mainClass")]
    pub main_class: String,
    #[serde(rename = "assetIndex")]
    pub asset_index: AssetIndexRef,
    pub downloads: Downloads,
    #[serde(default)]
    pub libraries: Vec<Library>,
    #[serde(default)]
    pub arguments: Option<Arguments>,
    #[serde(rename = "minecraftArguments", default)]
    pub legacy_arguments: Option<String>,
    #[serde(rename = "javaVersion", default)]
    pub java_version: Option<JavaVersion>,
}
#[derive(Debug, Deserialize, Clone)]
pub struct JavaVersion {
    #[serde(rename = "majorVersion")]
    pub major: u32,
}
#[derive(Debug, Deserialize, Clone)]
pub struct AssetIndexRef {
    pub id: String,
    pub url: String,
    pub sha1: String,
}
#[derive(Debug, Deserialize, Clone)]
pub struct Downloads {
    pub client: Artifact,
}
#[derive(Debug, Deserialize, Clone)]
pub struct Artifact {
    #[serde(default)]
    pub path: String,
    pub url: String,
    pub sha1: String,
    #[serde(default)]
    pub size: u64,
}
#[derive(Debug, Deserialize, Clone, Default)]
pub struct Arguments {
    #[serde(default)]
    pub game: Vec<Arg>,
    #[serde(default)]
    pub jvm: Vec<Arg>,
}
#[derive(Debug, Deserialize, Clone)]
#[serde(untagged)]
pub enum Arg {
    Plain(String),
    Ruled { rules: Vec<Rule>, value: ArgValue },
}
#[derive(Debug, Deserialize, Clone)]
#[serde(untagged)]
pub enum ArgValue {
    One(String),
    Many(Vec<String>),
}
#[derive(Debug, Deserialize, Clone)]
pub struct Library {
    pub name: String,
    #[serde(default)]
    pub downloads: Option<LibDownloads>,
    #[serde(default)]
    pub rules: Vec<Rule>,
}
#[derive(Debug, Deserialize, Clone)]
pub struct LibDownloads {
    pub artifact: Option<Artifact>,
}
#[derive(Debug, Deserialize, Clone)]
pub struct Rule {
    pub action: String,
    #[serde(default)]
    pub os: Option<OsRule>,
    #[serde(default)]
    pub features: Option<HashMap<String, bool>>,
}
#[derive(Debug, Deserialize, Clone)]
pub struct OsRule {
    pub name: Option<String>,
    pub arch: Option<String>,
}

/// Target the rules are evaluated against. Android reports as "linux" arm64
/// for LWJGL natives, matching how PojavLauncher-style runtimes behave.
#[derive(Debug, Clone)]
pub struct Target {
    pub os: &'static str,
    pub arch: &'static str,
}
impl Target {
    pub const ANDROID_ARM64: Target = Target { os: "linux", arch: "arm64" };
}

pub fn rules_allow(rules: &[Rule], t: &Target) -> bool {
    if rules.is_empty() {
        return true;
    }
    let mut allowed = false;
    for r in rules {
        // Feature-gated rules (demo, custom resolution, quick play) never apply.
        if r.features.is_some() {
            continue;
        }
        let matches = match &r.os {
            None => true,
            Some(o) => {
                o.name.as_deref().map_or(true, |n| n == t.os)
                    && o.arch.as_deref().map_or(true, |a| a == t.arch)
            }
        };
        if matches {
            allowed = r.action == "allow";
        }
    }
    allowed
}

impl VersionJson {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        Ok(serde_json::from_slice(bytes)?)
    }
    /// Libraries applicable to the target that carry a downloadable artifact.
    pub fn active_artifacts(&self, t: &Target) -> Vec<&Artifact> {
        self.libraries
            .iter()
            .filter(|l| rules_allow(&l.rules, t))
            .filter_map(|l| l.downloads.as_ref()?.artifact.as_ref())
            .collect()
    }
    pub fn java_major(&self) -> u32 {
        self.java_version.as_ref().map_or(8, |j| j.major)
    }
}

/// Parse "1.21.5" / "1.21" / "26.3" into a comparable tuple.
pub fn parse_mc_version(id: &str) -> Option<(u32, u32, u32)> {
    let mut it = id.split(|c| c == '.' || c == '-').map(|p| p.parse::<u32>());
    let a = it.next()?.ok()?;
    let b = it.next().and_then(|r| r.ok()).unwrap_or(0);
    let c = it.next().and_then(|r| r.ok()).unwrap_or(0);
    Some((a, b, c))
}
