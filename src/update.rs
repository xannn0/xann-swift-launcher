//! Self-update for Swift Launcher.
//!
//! Flow: check GitHub Releases -> download the exe and SHA256SUMS.txt -> verify SHA-256 ->
//! (on "Restart Now") a helper copy of the CURRENT exe waits for the launcher to close, re-checks
//! the hash, keeps the old exe as a backup, swaps in the new one, starts it and watches it for a
//! few seconds. If the new version crashes, the backup is restored. Nothing downloaded is ever
//! executed before it has been verified and installed by the helper.
//!
//! Trust model: the checksum comes from the same release as the exe, so it protects against
//! corrupted or tampered downloads, not against someone who controls the GitHub account.

use crate::settings::data_dir;
use crate::{Res, APP_VERSION};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::env;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub const UPDATE_REPO: &str = "xannn0/xann-swift-launcher";
const API_BASE: &str = "https://api.github.com";
const DOWNLOAD_BASE: &str = "https://github.com";
pub const CHECKSUMS_NAME: &str = "SHA256SUMS.txt";
const MAX_DOWNLOAD: u64 = 128 * 1024 * 1024;
const MAX_NOTES_CHARS: usize = 6000;

// ------------------------------------------------------------------ versions

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Vec<String>,
}

fn num(s: &str) -> Option<u64> {
    if s.is_empty() || s.len() > 9 || !s.bytes().all(|b| b.is_ascii_digit()) || (s.len() > 1 && s.starts_with('0')) {
        return None;
    }
    s.parse().ok()
}

impl Version {
    /// Strict semver: "1.2.3", "v1.2.3", "1.2.3-beta.1". Build metadata (+x) is ignored.
    pub fn parse(s: &str) -> Option<Version> {
        let s = s.trim();
        let s = s.strip_prefix('v').or_else(|| s.strip_prefix('V')).unwrap_or(s);
        let s = s.split('+').next()?;
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (s, None),
        };
        let mut it = core.split('.');
        let (major, minor, patch) = (num(it.next()?)?, num(it.next()?)?, num(it.next()?)?);
        if it.next().is_some() {
            return None;
        }
        let pre = match pre {
            None => Vec::new(),
            Some(p) => {
                let ids: Vec<String> = p.split('.').map(String::from).collect();
                if ids.iter().any(|i| i.is_empty() || !i.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')) {
                    return None;
                }
                ids
            }
        };
        Some(Version { major, minor, patch, pre })
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            write!(f, "-{}", self.pre.join("."))?;
        }
        Ok(())
    }
}

fn cmp_pre(a: &[String], b: &[String]) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater, // a release outranks its prereleases
        (false, true) => return Ordering::Less,
        _ => {}
    }
    for (x, y) in a.iter().zip(b) {
        let o = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(n), Ok(m)) => n.cmp(&m),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            (Err(_), Err(_)) => x.cmp(y),
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    a.len().cmp(&b.len())
}

impl Ord for Version {
    fn cmp(&self, o: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(o.major, o.minor, o.patch))
            .then_with(|| cmp_pre(&self.pre, &o.pre))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

pub fn current_version() -> Version {
    Version::parse(APP_VERSION).expect("Cargo.toml version must be valid semver")
}

// ------------------------------------------------------------------ source / release

/// Where updates come from. `official()` is the only constructor used by the app.
#[derive(Clone, Debug)]
pub struct Source {
    pub api_base: String,
    pub download_base: String,
    pub repo: String,
    pub asset_name: Option<String>,
    /// Production: https only, and every redirect must stay on GitHub hosts.
    pub strict: bool,
    /// Production Windows builds only accept downloads that start with the "MZ" program header.
    pub require_pe: bool,
}

/// The asset this build can install. Only Windows x64 builds are published today.
pub fn platform_asset() -> Option<&'static str> {
    if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some("swift-launcher-windows-x64.exe")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("swift-launcher-linux-x64")
    } else if cfg!(target_os = "macos") {
        Some("swift-launcher-macos")
    } else {
        None
    }
}

impl Source {
    pub fn official() -> Source {
        let mut s = Source {
            api_base: API_BASE.into(),
            download_base: DOWNLOAD_BASE.into(),
            repo: UPDATE_REPO.into(),
            asset_name: platform_asset().map(String::from),
            strict: true,
            require_pe: cfg!(windows),
        };
        // Test hook, compiled out of release builds so a shipped launcher can only ever talk to GitHub.
        if cfg!(debug_assertions) {
            if let Ok(v) = env::var("SWIFT_UPDATE_API") {
                s.api_base = v.trim_end_matches('/').to_string();
                s.strict = false;
                s.require_pe = false;
            }
            if let Ok(v) = env::var("SWIFT_UPDATE_DOWNLOAD") {
                s.download_base = v.trim_end_matches('/').to_string();
                s.strict = false;
                s.require_pe = false;
            }
        }
        s
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct Release {
    pub version: Version,
    pub tag: String,
    pub title: String,
    pub notes: String,
    pub page_url: String,
    pub asset: Option<Asset>,
    pub checksums: Option<Asset>,
}

impl Release {
    pub fn is_newer_than(&self, current: &Version) -> bool {
        self.version > *current
    }
}

fn valid_tag(tag: &str) -> bool {
    !tag.is_empty() && tag.len() <= 40 && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max).collect();
        t.push_str("\n...");
        t
    }
}

/// Parses GitHub's release JSON. Download URLs are BUILT from the repository, tag and asset name
/// (never copied from the JSON), so a release can only point at its own files in our repository.
/// Returns None for drafts and prereleases.
pub fn parse_release(v: &Value, src: &Source) -> Res<Option<Release>> {
    if v["draft"].as_bool() == Some(true) || v["prerelease"].as_bool() == Some(true) {
        return Ok(None);
    }
    let tag = v["tag_name"].as_str().ok_or("The latest release has no version tag.")?;
    if !valid_tag(tag) {
        return Err("The latest release has an unusable version tag.".into());
    }
    let version = Version::parse(tag).ok_or_else(|| format!("The latest release tag \"{}\" is not a version number.", tag))?;
    if !version.pre.is_empty() {
        return Ok(None);
    }
    let find = |name: &str| -> Option<Asset> {
        v["assets"].as_array()?.iter().find(|a| a["name"].as_str() == Some(name)).filter(|a| {
            a["state"].as_str().map_or(true, |s| s == "uploaded")
        }).map(|a| Asset {
            name: name.to_string(),
            url: format!("{}/{}/releases/download/{}/{}", src.download_base, src.repo, tag, name),
            size: a["size"].as_u64().unwrap_or(0),
        })
    };
    Ok(Some(Release {
        version,
        tag: tag.to_string(),
        title: v["name"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or(tag).to_string(),
        notes: truncate_chars(v["body"].as_str().unwrap_or("").trim(), MAX_NOTES_CHARS),
        page_url: format!("{}/{}/releases/tag/{}", src.download_base, src.repo, tag),
        asset: src.asset_name.as_deref().and_then(find),
        checksums: find(CHECKSUMS_NAME),
    }))
}

/// Release notes are Markdown; show them as readable plain text.
pub fn plain_notes(md: &str) -> String {
    let mut out = Vec::new();
    for line in md.lines() {
        let t = line.trim_end();
        let s = t.trim_start();
        let s = if let Some(h) = s.strip_prefix('#') { h.trim_start_matches('#').trim_start() } else { s };
        let s = if let Some(b) = s.strip_prefix("- ").or_else(|| s.strip_prefix("* ")) { format!("- {}", b) } else { s.to_string() };
        out.push(s.replace("**", "").replace('`', ""));
    }
    out.join("\n")
}

// ------------------------------------------------------------------ network

pub fn http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .user_agent(&format!("SwiftLauncher/{} (updater)", APP_VERSION))
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(30))
        .timeout_write(Duration::from_secs(30))
        .try_proxy_from_env(true)
        .build()
}

/// True for https URLs on GitHub's own hosts.
pub fn host_allowed(url: &str) -> bool {
    let rest = match url.strip_prefix("https://") {
        Some(r) => r,
        None => return false,
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() || host.contains('@') || host.contains(':') {
        return false;
    }
    let host = host.to_ascii_lowercase();
    host == "github.com" || host.ends_with(".github.com") || host.ends_with(".githubusercontent.com")
}

fn check_url(src: &Source, url: &str) -> Res<()> {
    if src.strict && !host_allowed(url) {
        return Err("Refusing to download from a non-GitHub address.".into());
    }
    Ok(())
}

fn check_final(src: &Source, resp: &ureq::Response) -> Res<()> {
    if src.strict && !host_allowed(resp.get_url()) {
        return Err("The download was redirected away from GitHub; refusing it.".into());
    }
    Ok(())
}

fn status_error(code: u16) -> String {
    if code == 403 || code == 429 {
        "GitHub is limiting requests right now. Try again in a little while.".into()
    } else {
        format!("GitHub answered with an error (HTTP {}). Try again later.", code)
    }
}

fn transport_error(t: &ureq::Transport) -> String {
    format!("Could not reach GitHub. Check your internet connection. ({})", t)
}

/// GET with a size cap. Ok(None) means HTTP 404.
fn fetch(agent: &ureq::Agent, src: &Source, url: &str, max: u64, headers: &[(&str, &str)]) -> Res<Option<Vec<u8>>> {
    check_url(src, url)?;
    let mut req = agent.get(url);
    for (k, v) in headers {
        req = req.set(k, v);
    }
    match req.call() {
        Ok(resp) => {
            check_final(src, &resp)?;
            let mut buf = Vec::new();
            resp.into_reader()
                .take(max + 1)
                .read_to_end(&mut buf)
                .map_err(|e| format!("The connection to GitHub was interrupted ({}).", e))?;
            if buf.len() as u64 > max {
                return Err("GitHub sent an unexpectedly large reply; refusing it.".into());
            }
            Ok(Some(buf))
        }
        Err(ureq::Error::Status(404, _)) => Ok(None),
        Err(ureq::Error::Status(code, _)) => Err(status_error(code)),
        Err(ureq::Error::Transport(t)) => Err(transport_error(&t)),
    }
}

/// Latest published release, or None if the repository has no (non-prerelease) release yet.
pub fn fetch_latest(agent: &ureq::Agent, src: &Source) -> Res<Option<Release>> {
    let url = format!("{}/repos/{}/releases/latest", src.api_base, src.repo);
    let body = fetch(
        agent,
        src,
        &url,
        2 * 1024 * 1024,
        &[("Accept", "application/vnd.github+json"), ("X-GitHub-Api-Version", "2022-11-28")],
    )?;
    match body {
        None => Ok(None),
        Some(b) => {
            let v: Value = serde_json::from_slice(&b).map_err(|_| "GitHub sent a reply that could not be read.".to_string())?;
            parse_release(&v, src)
        }
    }
}

// ------------------------------------------------------------------ checksums + download

fn valid_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Reads `sha256sum`-style text ("<hash>  <name>" or "<hash> *<name>") and returns the hash for `file`.
pub fn parse_checksums(text: &str, file: &str) -> Res<String> {
    let mut found: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((hash, rest)) = line.split_once(char::is_whitespace) {
            if rest.trim_start().trim_start_matches('*') == file {
                if !valid_sha256(hash) {
                    return Err(format!("The checksum listed for {} is not a valid SHA-256.", file));
                }
                found.push(hash.to_ascii_lowercase());
            }
        }
    }
    found.dedup();
    match found.len() {
        0 => Err(format!("{} has no checksum for {}; refusing to install.", CHECKSUMS_NAME, file)),
        1 => Ok(found.remove(0)),
        _ => Err(format!("{} lists conflicting checksums for {}; refusing to install.", CHECKSUMS_NAME, file)),
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{:02x}", x)).collect()
}

pub fn sha256_file(path: &Path) -> Res<String> {
    let mut f = File::open(path).map_err(|e| format!("Could not read {}: {}", path.display(), e))?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("Could not read {}: {}", path.display(), e))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

fn part_path(dest: &Path) -> PathBuf {
    with_suffix(dest, ".part")
}

fn with_suffix(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Windows executables start with "MZ"; anything else is certainly not an update for us.
fn looks_like_executable(path: &Path) -> bool {
    let mut b = [0u8; 2];
    File::open(path).and_then(|mut f| f.read_exact(&mut b)).is_ok() && &b == b"MZ"
}

/// Streams `url` to `dest`, hashing as it goes. `dest` only exists if every check passed.
pub fn download_verified(
    agent: &ureq::Agent,
    src: &Source,
    url: &str,
    expected_sha256: &str,
    expected_size: Option<u64>,
    dest: &Path,
    progress: &dyn Fn(u64, u64),
) -> Res<()> {
    if !valid_sha256(expected_sha256) {
        return Err("Invalid expected checksum.".into());
    }
    check_url(src, url)?;
    let resp = match agent.get(url).call() {
        Ok(r) => r,
        Err(ureq::Error::Status(code, _)) => return Err(status_error(code)),
        Err(ureq::Error::Transport(t)) => return Err(transport_error(&t)),
    };
    check_final(src, &resp)?;
    let claimed: Option<u64> = resp.header("Content-Length").and_then(|v| v.trim().parse().ok());
    let limit = expected_size.filter(|s| *s > 0).unwrap_or(MAX_DOWNLOAD).min(MAX_DOWNLOAD);
    if claimed.map_or(false, |c| c > limit) {
        return Err("The update is larger than expected; refusing it.".into());
    }
    let total = claimed.or(expected_size).unwrap_or(0);

    let part = part_path(dest);
    let result = (|| -> Res<()> {
        let mut out = File::create(&part).map_err(|e| format!("Could not write {}: {}", part.display(), e))?;
        let mut reader = resp.into_reader().take(limit + 1);
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 1 << 16];
        let mut done: u64 = 0;
        loop {
            let n = reader.read(&mut buf).map_err(|e| format!("The download was interrupted ({}).", e))?;
            if n == 0 {
                break;
            }
            done += n as u64;
            if done > limit {
                return Err("The update is larger than expected; refusing it.".into());
            }
            hasher.update(&buf[..n]);
            out.write_all(&buf[..n]).map_err(|e| format!("Could not write the update: {}", e))?;
            progress(done, total.max(done));
        }
        out.flush().map_err(|e| e.to_string())?;
        drop(out);
        if done == 0 {
            return Err("The download was empty.".into());
        }
        if claimed.map_or(false, |c| c != done) || expected_size.filter(|s| *s > 0).map_or(false, |s| s != done) {
            return Err("The download was incomplete. Try again.".into());
        }
        if hex(&hasher.finalize()) != expected_sha256.to_ascii_lowercase() {
            return Err("The downloaded update failed its SHA-256 check and was discarded.".into());
        }
        if src.require_pe && !looks_like_executable(&part) {
            return Err("The downloaded file is not a Windows program; it was discarded.".into());
        }
        Ok(())
    })();
    match result {
        Ok(()) => {
            let _ = fs::remove_file(dest);
            fs::rename(&part, dest).map_err(|e| format!("Could not save the update: {}", e))
        }
        Err(e) => {
            let _ = fs::remove_file(&part);
            Err(e)
        }
    }
}

/// A fully verified update waiting on disk.
#[derive(Clone, Debug)]
pub struct Staged {
    pub path: PathBuf,
    pub sha256: String,
    pub version: Version,
}

pub fn updates_dir() -> PathBuf {
    data_dir().join("updates")
}

fn exe_suffix() -> &'static str {
    if cfg!(windows) {
        ".exe"
    } else {
        ""
    }
}

/// Downloads and verifies the update for `rel` into `dir`.
pub fn stage_update(agent: &ureq::Agent, src: &Source, rel: &Release, dir: &Path, progress: &dyn Fn(u64, u64)) -> Res<Staged> {
    let asset = rel.asset.as_ref().ok_or("This release has no download for your system.")?;
    let sums = rel.checksums.as_ref().ok_or_else(|| format!("This release has no {}; refusing to install it.", CHECKSUMS_NAME))?;
    fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {}", dir.display(), e))?;
    let text = fetch(agent, src, &sums.url, 64 * 1024, &[])?.ok_or_else(|| format!("{} could not be found on GitHub.", CHECKSUMS_NAME))?;
    let text = String::from_utf8(text).map_err(|_| format!("{} is not readable text.", CHECKSUMS_NAME))?;
    let sha = parse_checksums(&text, &asset.name)?;
    let dest = dir.join(format!("swift-launcher-{}{}", rel.version, exe_suffix()));
    download_verified(agent, src, &asset.url, &sha, Some(asset.size), &dest, progress)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dest, fs::Permissions::from_mode(0o755));
    }
    Ok(Staged { path: dest, sha256: sha, version: rel.version.clone() })
}

// ------------------------------------------------------------------ installing

pub fn self_exe() -> Res<PathBuf> {
    env::current_exe().map_err(|e| format!("Could not find the Swift Launcher program: {}", e))
}

/// Updates replace the exe in place, so its folder must be writable.
pub fn check_writable(exe: &Path) -> Res<()> {
    let dir = exe.parent().ok_or("Could not find the folder Swift Launcher is in.")?;
    let probe = dir.join(format!(".swift-write-test-{}", std::process::id()));
    match File::create(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(_) => Err(format!(
            "Swift Launcher is in a folder you cannot write to ({}). Move it to a folder like Documents or Desktop to enable updates.",
            dir.display()
        )),
    }
}

fn spawn_app(target: &Path, args: &[&str]) -> std::io::Result<Child> {
    let mut c = Command::new(target);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Some(p) = target.parent() {
        c.current_dir(p);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0000_0008 | 0x0000_0200); // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
    }
    c.spawn()
}

/// Copies the current (known-good) exe to a temporary helper and starts it. The caller must then
/// close the launcher; the helper takes over once the exe is free.
pub fn launch_helper(staged: &Staged) -> Res<()> {
    let target = self_exe()?;
    check_writable(&target)?;
    let dir = updates_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {}", dir.display(), e))?;
    let helper = dir.join(format!("helper-{}{}", std::process::id(), exe_suffix()));
    fs::copy(&target, &helper).map_err(|e| format!("Could not prepare the updater: {}", e))?;
    let mut c = Command::new(&helper);
    c.arg("--apply-update")
        .arg("--target").arg(&target)
        .arg("--staged").arg(&staged.path)
        .arg("--sha256").arg(&staged.sha256)
        .arg("--from").arg(current_version().to_string())
        .arg("--to").arg(staged.version.to_string())
        .current_dir(&dir)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0000_0008 | 0x0000_0200);
    }
    c.spawn().map(|_| ()).map_err(|e| format!("Could not start the updater: {}", e))
}

#[derive(Clone, Debug)]
pub struct ApplyArgs {
    pub target: PathBuf,
    pub staged: PathBuf,
    pub sha256: String,
    pub from: String,
    pub to: String,
}

/// None if this is a normal start; Some(..) if the process was started as the update helper.
pub fn parse_apply_args(args: &[String]) -> Option<Res<ApplyArgs>> {
    if !args.iter().any(|a| a == "--apply-update") {
        return None;
    }
    let get = |k: &str| -> Res<String> {
        args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned().ok_or_else(|| format!("missing {}", k))
    };
    Some((|| {
        Ok(ApplyArgs {
            target: PathBuf::from(get("--target")?),
            staged: PathBuf::from(get("--staged")?),
            sha256: get("--sha256")?,
            from: get("--from")?,
            to: get("--to")?,
        })
    })())
}

#[derive(Clone, Debug)]
pub struct ApplyConfig {
    pub wait_timeout: Duration,
    pub health_window: Duration,
    pub retries: u32,
    pub retry_delay: Duration,
}

impl Default for ApplyConfig {
    fn default() -> Self {
        ApplyConfig {
            wait_timeout: Duration::from_secs(60),
            health_window: Duration::from_secs(8),
            retries: 10,
            retry_delay: Duration::from_millis(300),
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// New version installed and still running after the health window.
    Updated,
    /// Nothing was changed, or the old version was restored. The message explains why.
    Failed(String),
}

fn log_line(dir: &Path, msg: &str) {
    let _ = fs::create_dir_all(dir);
    let p = dir.join("update.log");
    if fs::metadata(&p).map(|m| m.len() > 64 * 1024).unwrap_or(false) {
        let _ = fs::remove_file(&p);
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{}", msg);
    }
}

fn write_last_error(dir: &Path, reason: &str) {
    let _ = fs::create_dir_all(dir);
    let _ = fs::write(dir.join("last_error.txt"), reason);
}

/// Returns (and deletes) the reason the previous update attempt failed, if any.
pub fn take_last_error() -> Option<String> {
    take_last_error_in(&updates_dir())
}

fn take_last_error_in(dir: &Path) -> Option<String> {
    let p = dir.join("last_error.txt");
    let s = fs::read_to_string(&p).ok()?;
    let _ = fs::remove_file(&p);
    let s = s.trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn retry<T>(cfg: &ApplyConfig, mut f: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut last = None;
    for i in 0..cfg.retries.max(1) {
        match f() {
            Ok(v) => return Ok(v),
            Err(e) => last = Some(e),
        }
        if i + 1 < cfg.retries.max(1) {
            thread::sleep(cfg.retry_delay);
        }
    }
    Err(last.unwrap())
}

/// A running program cannot be opened for writing (Windows sharing violation, Unix ETXTBSY),
/// so this becomes true exactly when the launcher has closed.
fn wait_until_free(target: &Path, timeout: Duration) -> bool {
    let start = Instant::now();
    loop {
        if OpenOptions::new().write(true).open(target).is_ok() {
            return true;
        }
        if start.elapsed() >= timeout {
            return false;
        }
        thread::sleep(Duration::from_millis(200));
    }
}

struct Lock(PathBuf);

impl Lock {
    fn acquire(dir: &Path) -> Lock {
        let _ = fs::create_dir_all(dir);
        let p = dir.join("apply.lock");
        let _ = fs::write(&p, std::process::id().to_string());
        Lock(p)
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn restore_backup(target: &Path, backup: &Path, cfg: &ApplyConfig) -> bool {
    let _ = fs::remove_file(target);
    retry(cfg, || fs::rename(backup, target)).is_ok()
}

/// The helper's work. Safe to call with any inputs: on every failure the old program is left in
/// place (and restarted if the launcher had already closed).
pub fn apply_update(a: &ApplyArgs, cfg: &ApplyConfig, dir: &Path) -> Outcome {
    let _lock = Lock::acquire(dir);
    log_line(dir, &format!("apply {} -> {} target={}", a.from, a.to, a.target.display()));

    // Failure after the launcher closed: report it and bring the old version back up.
    let fail = |reason: String, relaunch: bool| -> Outcome {
        log_line(dir, &format!("FAILED: {}", reason));
        write_last_error(dir, &reason);
        if relaunch && a.target.exists() {
            let _ = spawn_app(&a.target, &["--update-rolled-back"]);
        }
        Outcome::Failed(reason)
    };

    if !valid_sha256(&a.sha256) {
        return fail("The update had an invalid checksum, so it was not installed.".into(), true);
    }
    let expected = a.sha256.to_ascii_lowercase();
    if sha256_file(&a.staged).map(|h| h != expected).unwrap_or(true) {
        return fail("The downloaded update changed or went missing before it could be installed.".into(), true);
    }
    if !a.target.exists() {
        return Outcome::Failed("The Swift Launcher program to update was not found.".into());
    }
    if !wait_until_free(&a.target, cfg.wait_timeout) {
        // Still running: leave it alone and do not start a second copy.
        return Outcome::Failed("Swift Launcher did not close in time, so the update was not installed.".into());
    }

    let incoming = with_suffix(&a.target, ".new");
    let backup = with_suffix(&a.target, ".old");
    let _ = fs::remove_file(&incoming);
    if let Err(e) = retry(cfg, || fs::copy(&a.staged, &incoming)) {
        let _ = fs::remove_file(&incoming);
        return fail(format!("Could not copy the update next to Swift Launcher: {}", e), true);
    }
    if sha256_file(&incoming).map(|h| h != expected).unwrap_or(true) {
        let _ = fs::remove_file(&incoming);
        return fail("The update was damaged while copying, so it was not installed.".into(), true);
    }
    let _ = fs::remove_file(&backup);
    if let Err(e) = retry(cfg, || fs::rename(&a.target, &backup)) {
        let _ = fs::remove_file(&incoming);
        return fail(format!("Could not set the old version aside: {}", e), true);
    }
    if let Err(e) = retry(cfg, || fs::rename(&incoming, &a.target)) {
        let _ = fs::remove_file(&incoming);
        restore_backup(&a.target, &backup, cfg);
        return fail(format!("Could not put the new version in place: {}", e), true);
    }
    log_line(dir, "swapped; starting new version");

    let mut child = match spawn_app(&a.target, &["--updated-from", &a.from]) {
        Ok(c) => c,
        Err(e) => {
            restore_backup(&a.target, &backup, cfg);
            return fail(format!("The new version could not be started ({}), so Swift Launcher went back to version {}.", e, a.from), true);
        }
    };

    // Health check: a program that dies right after starting is rolled back.
    let start = Instant::now();
    let mut crashed: Option<String> = None;
    loop {
        match child.try_wait() {
            Ok(Some(st)) if st.success() => break,
            Ok(Some(st)) => {
                crashed = Some(format!("exit code {}", st.code().map_or("unknown".to_string(), |c| c.to_string())));
                break;
            }
            Ok(None) if start.elapsed() >= cfg.health_window => break,
            Ok(None) => thread::sleep(Duration::from_millis(100)),
            Err(_) => break,
        }
    }
    if let Some(why) = crashed {
        let restored = restore_backup(&a.target, &backup, cfg);
        let reason = format!(
            "Version {} closed right after starting ({}), so Swift Launcher went back to version {}.",
            a.to, why, a.from
        );
        log_line(dir, &format!("ROLLED BACK (restored={}): {}", restored, reason));
        write_last_error(dir, &reason);
        if restored {
            let _ = spawn_app(&a.target, &["--update-rolled-back"]);
        }
        return Outcome::Failed(reason);
    }

    let _ = fs::remove_file(&backup);
    let _ = fs::remove_file(&a.staged);
    log_line(dir, "update complete");
    Outcome::Updated
}

/// Removes leftovers from earlier updates. Skipped while an update is in progress.
pub fn cleanup_stale() {
    cleanup_stale_in(&updates_dir(), env::current_exe().ok().as_deref());
}

fn cleanup_stale_in(dir: &Path, exe: Option<&Path>) {
    if let Ok(m) = fs::metadata(dir.join("apply.lock")) {
        if m.modified().ok().and_then(|t| t.elapsed().ok()).map_or(false, |e| e < Duration::from_secs(300)) {
            return;
        }
    }
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let n = e.file_name();
            if n == "last_error.txt" || n == "update.log" {
                continue;
            }
            let p = e.path();
            let _ = if p.is_dir() { fs::remove_dir_all(&p) } else { fs::remove_file(&p) };
        }
    }
    if let Some(exe) = exe {
        for s in [".old", ".new"] {
            let _ = fs::remove_file(with_suffix(exe, s));
        }
    }
}

/// Flags the helper passes when it restarts the launcher.
#[derive(Debug, Default, PartialEq)]
pub struct StartupNotice {
    pub updated_from: Option<String>,
    pub rolled_back: bool,
}

pub fn startup_notice(args: &[String]) -> StartupNotice {
    StartupNotice {
        updated_from: args.iter().position(|a| a == "--updated-from").and_then(|i| args.get(i + 1)).cloned(),
        rolled_back: args.iter().any(|a| a == "--update-rolled-back"),
    }
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::Mutex;

    // Tests that start programs run one at a time (avoids "text file busy" races on Unix).
    static SPAWN: Mutex<()> = Mutex::new(());

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    fn temp(name: &str) -> PathBuf {
        let p = env::temp_dir().join(format!("swift-update-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn agent() -> ureq::Agent {
        ureq::AgentBuilder::new().timeout(Duration::from_secs(10)).build()
    }

    struct Route {
        path: String,
        status: u16,
        body: Vec<u8>,
        claim_len: Option<usize>,
    }

    fn route(path: &str, status: u16, body: &[u8]) -> Route {
        Route { path: path.into(), status, body: body.to_vec(), claim_len: None }
    }

    fn serve(routes: Vec<Route>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut s = match stream {
                    Ok(s) => s,
                    Err(_) => continue,
                };
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                match routes.iter().find(|r| r.path == path) {
                    Some(r) => {
                        let len = r.claim_len.unwrap_or(r.body.len());
                        let _ = write!(s, "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", r.status, len);
                        let _ = s.write_all(&r.body);
                    }
                    None => {
                        let _ = write!(s, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                }
            }
        });
        format!("http://{}", addr)
    }

    fn src(base: &str) -> Source {
        Source {
            api_base: base.into(),
            download_base: base.into(),
            repo: "o/r".into(),
            asset_name: Some("app.bin".into()),
            strict: false,
            require_pe: false,
        }
    }

    fn release_json(tag: &str, size: usize) -> String {
        format!(
            r#"{{"tag_name":"{}","name":"Release {}","body":"Fixes\n- **faster** thing","draft":false,"prerelease":false,
               "assets":[{{"name":"app.bin","size":{},"state":"uploaded"}},{{"name":"SHA256SUMS.txt","size":100,"state":"uploaded"}}]}}"#,
            tag, tag, size
        )
    }

    // ---- versions

    #[test]
    fn version_parsing() {
        assert_eq!(v("1.2.3"), v("v1.2.3"));
        assert_eq!(v("1.2.3+build5"), v("1.2.3"));
        assert_eq!(v("v1.2.3-beta.1").to_string(), "1.2.3-beta.1");
        for bad in ["", "1", "1.2", "1.2.3.4", "a.b.c", "1.2.x", "01.2.3", "1.2.3-", "1.2.3-be ta", "v", "1..3", "-1.2.3"] {
            assert!(Version::parse(bad).is_none(), "{:?} should be rejected", bad);
        }
    }

    #[test]
    fn version_ordering() {
        assert!(v("1.10.0") > v("1.9.0")); // numeric, not text, comparison
        assert!(v("1.0.10") > v("1.0.9"));
        assert!(v("2.0.0") > v("1.99.99"));
        assert!(v("1.0.0") > v("1.0.0-rc.1"));
        assert!(v("1.0.0-rc.2") > v("1.0.0-rc.1"));
        assert!(v("1.0.0-rc.10") > v("1.0.0-rc.9"));
        assert!(v("1.0.0-beta") > v("1.0.0-alpha"));
        assert!(v("1.0.0-alpha.1") > v("1.0.0-alpha"));
        assert_eq!(v("1.2.3").cmp(&v("v1.2.3+x")), Ordering::Equal);
    }

    #[test]
    fn current_version_is_valid() {
        let _ = current_version();
    }

    // ---- release parsing

    #[test]
    fn release_urls_are_built_not_copied() {
        let s = src("https://github.com");
        let json: Value = serde_json::from_str(
            r#"{"tag_name":"v1.2.0","name":"","body":"x","assets":[
               {"name":"app.bin","size":5,"state":"uploaded","browser_download_url":"https://evil.example/app.bin"},
               {"name":"SHA256SUMS.txt","size":9,"browser_download_url":"https://evil.example/sums"}]}"#,
        )
        .unwrap();
        let r = parse_release(&json, &s).unwrap().unwrap();
        assert_eq!(r.asset.unwrap().url, "https://github.com/o/r/releases/download/v1.2.0/app.bin");
        assert_eq!(r.checksums.unwrap().url, "https://github.com/o/r/releases/download/v1.2.0/SHA256SUMS.txt");
        assert_eq!(r.page_url, "https://github.com/o/r/releases/tag/v1.2.0");
        assert_eq!(r.title, "v1.2.0");
    }

    #[test]
    fn release_rejects_bad_input() {
        let s = src("https://github.com");
        let p = |j: &str| parse_release(&serde_json::from_str(j).unwrap(), &s);
        assert!(p(r#"{"tag_name":"v1.0.0/../../x"}"#).is_err());
        assert!(p(r#"{"tag_name":"latest"}"#).is_err());
        assert!(p(r#"{"name":"no tag"}"#).is_err());
        assert!(p(r#"{"tag_name":"v1.0.0","draft":true}"#).unwrap().is_none());
        assert!(p(r#"{"tag_name":"v1.0.0","prerelease":true}"#).unwrap().is_none());
        assert!(p(r#"{"tag_name":"v1.0.0-beta.1"}"#).unwrap().is_none());
        // asset still being uploaded or missing -> no asset
        let r = p(r#"{"tag_name":"v1.0.0","assets":[{"name":"app.bin","state":"starter"}]}"#).unwrap().unwrap();
        assert!(r.asset.is_none() && r.checksums.is_none());
    }

    #[test]
    fn long_notes_are_cut() {
        let s = src("https://github.com");
        let body = "x".repeat(MAX_NOTES_CHARS + 500);
        let j = serde_json::json!({"tag_name":"v1.0.0","body":body});
        assert!(parse_release(&j, &s).unwrap().unwrap().notes.len() < MAX_NOTES_CHARS + 20);
    }

    #[test]
    fn notes_are_made_readable() {
        assert_eq!(plain_notes("## What's new\n* **Fast** `mode`\n- two"), "What's new\n- Fast mode\n- two");
    }

    #[test]
    fn github_hosts_only() {
        assert!(host_allowed("https://github.com/o/r/releases/download/v1/a"));
        assert!(host_allowed("https://objects.githubusercontent.com/x?y=1"));
        assert!(host_allowed("https://release-assets.githubusercontent.com/x"));
        assert!(host_allowed("https://api.github.com/repos/o/r"));
        for bad in [
            "http://github.com/x",
            "https://evil.com/github.com",
            "https://github.com.evil.com/x",
            "https://notgithub.com/x",
            "https://github.com@evil.com/x",
            "https://github.com:8443/x",
            "https://evilgithubusercontent.com/x",
            "ftp://github.com/x",
            "",
        ] {
            assert!(!host_allowed(bad), "{:?} must be refused", bad);
        }
    }

    #[test]
    fn program_header_check() {
        let d = temp("pe");
        let (good, bad) = (d.join("good.exe"), d.join("bad.exe"));
        fs::write(&good, b"MZ\x90\x00rest").unwrap();
        fs::write(&bad, b"#!/bin/sh\n").unwrap();
        assert!(looks_like_executable(&good));
        assert!(!looks_like_executable(&bad));
        assert!(!looks_like_executable(&d.join("missing")));
        // when required, a download that is not a program is discarded
        let data = payload();
        let base = serve(vec![route("/f", 200, &data)]);
        let mut s = src(&base);
        s.require_pe = true;
        let dest = d.join("out.bin");
        let e = download_verified(&agent(), &s, &format!("{}/f", base), &sha256_hex(&data), None, &dest, &|_, _| {}).unwrap_err();
        assert!(e.contains("not a Windows program"), "{}", e);
        assert!(!dest.exists() && !part_path(&dest).exists());
    }

    #[test]
    fn strict_mode_refuses_plain_http() {
        let mut s = src("http://127.0.0.1:1");
        s.strict = true;
        assert!(check_url(&s, "http://127.0.0.1:1/x").is_err());
        assert!(fetch_latest(&agent(), &s).is_err());
    }

    // ---- checksums

    #[test]
    fn checksum_parsing() {
        let h = "a".repeat(64);
        let g = "b".repeat(64);
        let text = format!("# comment\n{}  app.bin\n{} *other.exe\n\n", h, g);
        assert_eq!(parse_checksums(&text, "app.bin").unwrap(), h);
        assert_eq!(parse_checksums(&text, "other.exe").unwrap(), g);
        assert!(parse_checksums(&text, "missing").is_err());
        assert!(parse_checksums("abc  app.bin", "app.bin").is_err()); // not 64 hex
        assert!(parse_checksums(&format!("{}  app.bin\n{}  app.bin", h, g), "app.bin").is_err()); // conflict
        assert_eq!(parse_checksums(&format!("{}  app.bin\n{}  app.bin", h, h), "app.bin").unwrap(), h);
        assert_eq!(parse_checksums(&format!("{}  app.bin", h.to_uppercase()), "app.bin").unwrap(), h);
        assert!(parse_checksums(&format!("{}  app.bin.exe", h), "app.bin").is_err()); // exact name only
    }

    #[test]
    fn sha256_known_vector() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    // ---- update checking (over real HTTP to a local server)

    #[test]
    fn finds_newer_release() {
        let base = serve(vec![route("/repos/o/r/releases/latest", 200, release_json("v1.5.0", 10).as_bytes())]);
        let rel = fetch_latest(&agent(), &src(&base)).unwrap().unwrap();
        assert_eq!(rel.version, v("1.5.0"));
        assert!(rel.is_newer_than(&v("1.4.9")));
        assert!(!rel.is_newer_than(&v("1.5.0")));
        assert!(!rel.is_newer_than(&v("2.0.0"))); // never "update" to something older
        assert_eq!(rel.asset.as_ref().unwrap().url, format!("{}/o/r/releases/download/v1.5.0/app.bin", base));
        assert!(rel.checksums.is_some());
        assert!(rel.notes.contains("faster"));
    }

    #[test]
    fn no_release_yet_is_not_an_error() {
        let base = serve(vec![]);
        assert!(fetch_latest(&agent(), &src(&base)).unwrap().is_none());
    }

    #[test]
    fn rate_limit_and_server_errors_have_clear_messages() {
        let base = serve(vec![route("/repos/o/r/releases/latest", 403, b"{}")]);
        assert!(fetch_latest(&agent(), &src(&base)).unwrap_err().contains("limiting"));
        let base = serve(vec![route("/repos/o/r/releases/latest", 500, b"")]);
        assert!(fetch_latest(&agent(), &src(&base)).unwrap_err().contains("HTTP 500"));
    }

    #[test]
    fn garbage_reply_is_an_error() {
        let base = serve(vec![route("/repos/o/r/releases/latest", 200, b"<html>not json</html>")]);
        assert!(fetch_latest(&agent(), &src(&base)).unwrap_err().contains("could not be read"));
    }

    #[test]
    fn offline_is_a_clear_error() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l); // nothing listens here now
        let e = fetch_latest(&agent(), &src(&format!("http://127.0.0.1:{}", port))).unwrap_err();
        assert!(e.contains("internet connection"), "{}", e);
    }

    // ---- download + verification

    fn payload() -> Vec<u8> {
        (0..200_000u32).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn verified_download_succeeds_and_reports_progress() {
        let data = payload();
        let base = serve(vec![route("/f", 200, &data)]);
        let dir = temp("dl-ok");
        let dest = dir.join("out.bin");
        let seen = std::cell::Cell::new(0u64);
        download_verified(&agent(), &src(&base), &format!("{}/f", base), &sha256_hex(&data), Some(data.len() as u64), &dest, &|d, t| {
            assert!(d <= t);
            seen.set(d);
        })
        .unwrap();
        assert_eq!(fs::read(&dest).unwrap(), data);
        assert_eq!(seen.get(), data.len() as u64);
        assert!(!part_path(&dest).exists());
    }

    #[test]
    fn wrong_checksum_is_discarded() {
        let data = payload();
        let base = serve(vec![route("/f", 200, &data)]);
        let dir = temp("dl-bad");
        let dest = dir.join("out.bin");
        let e = download_verified(&agent(), &src(&base), &format!("{}/f", base), &"0".repeat(64), None, &dest, &|_, _| {}).unwrap_err();
        assert!(e.contains("SHA-256"), "{}", e);
        assert!(!dest.exists() && !part_path(&dest).exists());
    }

    #[test]
    fn failed_download_keeps_previous_file() {
        let data = payload();
        let base = serve(vec![route("/f", 200, &data)]);
        let dir = temp("dl-keep");
        let dest = dir.join("out.bin");
        fs::write(&dest, b"previous good").unwrap();
        assert!(download_verified(&agent(), &src(&base), &format!("{}/f", base), &"0".repeat(64), None, &dest, &|_, _| {}).is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"previous good");
    }

    #[test]
    fn truncated_download_is_rejected() {
        let data = payload();
        let mut r = route("/f", 200, &data[..1000]);
        r.claim_len = Some(data.len()); // server promises more than it sends
        let base = serve(vec![r]);
        let dir = temp("dl-trunc");
        let dest = dir.join("out.bin");
        let e = download_verified(&agent(), &src(&base), &format!("{}/f", base), &sha256_hex(&data), None, &dest, &|_, _| {}).unwrap_err();
        assert!(e.contains("interrupted") || e.contains("incomplete"), "{}", e);
        assert!(!dest.exists() && !part_path(&dest).exists());
    }

    #[test]
    fn size_mismatch_and_oversize_are_rejected() {
        let data = payload();
        let base = serve(vec![route("/f", 200, &data)]);
        let dir = temp("dl-size");
        let dest = dir.join("out.bin");
        let sum = sha256_hex(&data);
        let url = format!("{}/f", base);
        // API said it would be smaller than what the server sends
        assert!(download_verified(&agent(), &src(&base), &url, &sum, Some(1000), &dest, &|_, _| {}).is_err());
        // API said larger than what arrives
        assert!(download_verified(&agent(), &src(&base), &url, &sum, Some(data.len() as u64 + 5), &dest, &|_, _| {}).is_err());
        assert!(!dest.exists());
    }

    #[test]
    fn http_error_and_empty_body() {
        let base = serve(vec![route("/gone", 404, b""), route("/empty", 200, b"")]);
        let dir = temp("dl-err");
        let dest = dir.join("o");
        let sum = "0".repeat(64);
        assert!(download_verified(&agent(), &src(&base), &format!("{}/gone", base), &sum, None, &dest, &|_, _| {}).is_err());
        assert!(download_verified(&agent(), &src(&base), &format!("{}/empty", base), &sum, None, &dest, &|_, _| {}).is_err());
        assert!(!dest.exists());
    }

    #[test]
    fn stage_update_end_to_end() {
        let data = payload();
        let sums = format!("{}  app.bin\n", sha256_hex(&data));
        let base = serve(vec![
            route("/repos/o/r/releases/latest", 200, release_json("v2.0.0", data.len()).as_bytes()),
            route("/o/r/releases/download/v2.0.0/app.bin", 200, &data),
            route("/o/r/releases/download/v2.0.0/SHA256SUMS.txt", 200, sums.as_bytes()),
        ]);
        let s = src(&base);
        let rel = fetch_latest(&agent(), &s).unwrap().unwrap();
        let dir = temp("stage");
        let st = stage_update(&agent(), &s, &rel, &dir, &|_, _| {}).unwrap();
        assert_eq!(st.version, v("2.0.0"));
        assert_eq!(st.sha256, sha256_hex(&data));
        assert_eq!(fs::read(&st.path).unwrap(), data);
    }

    #[test]
    fn stage_update_refuses_without_or_with_wrong_checksum() {
        let data = payload();
        let base = serve(vec![
            route("/repos/o/r/releases/latest", 200, release_json("v2.0.0", data.len()).as_bytes()),
            route("/o/r/releases/download/v2.0.0/app.bin", 200, &data),
            route("/o/r/releases/download/v2.0.0/SHA256SUMS.txt", 200, format!("{}  app.bin\n", "1".repeat(64)).as_bytes()),
        ]);
        let s = src(&base);
        let rel = fetch_latest(&agent(), &s).unwrap().unwrap();
        let dir = temp("stage-bad");
        assert!(stage_update(&agent(), &s, &rel, &dir, &|_, _| {}).unwrap_err().contains("SHA-256"));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "nothing may be left behind");

        let mut no_sums = rel.clone();
        no_sums.checksums = None;
        assert!(stage_update(&agent(), &s, &no_sums, &dir, &|_, _| {}).unwrap_err().contains("SHA256SUMS"));
        let mut no_asset = rel;
        no_asset.asset = None;
        assert!(stage_update(&agent(), &s, &no_asset, &dir, &|_, _| {}).is_err());
    }

    // ---- installing: file swap, rollback and restart

    fn quick() -> ApplyConfig {
        ApplyConfig {
            wait_timeout: Duration::from_secs(2),
            health_window: Duration::from_millis(1500),
            retries: 2,
            retry_delay: Duration::from_millis(5),
        }
    }

    #[cfg(unix)]
    fn script(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        fs::write(path, format!("#!/bin/sh\n{}\n", body)).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A real compiled program (scripts are not locked while running; real executables are, as on Windows).
    #[cfg(unix)]
    fn use_real_program_as_target(target: &Path) {
        let sleep = ["/bin/sleep", "/usr/bin/sleep"].iter().find(|p| Path::new(p).exists()).expect("sleep binary");
        fs::remove_file(target).unwrap();
        fs::copy(sleep, target).unwrap();
    }

    #[cfg(unix)]
    fn wait_for(path: &Path) -> Option<String> {
        for _ in 0..50 {
            if let Ok(s) = fs::read_to_string(path) {
                if !s.is_empty() {
                    return Some(s);
                }
            }
            thread::sleep(Duration::from_millis(100));
        }
        None
    }

    #[cfg(unix)]
    fn setup(name: &str, old_body: &str, new_body: &str) -> (PathBuf, ApplyArgs, PathBuf) {
        let d = temp(name);
        let target = d.join("swift-launcher");
        let staged = d.join("staged");
        let updates = d.join("updates");
        script(&target, old_body);
        script(&staged, new_body);
        let args = ApplyArgs {
            target,
            sha256: sha256_file(&staged).unwrap(),
            staged,
            from: "1.0.0".into(),
            to: "2.0.0".into(),
        };
        (d, args, updates)
    }

    #[cfg(unix)]
    #[test]
    fn update_installs_and_restarts_new_version() {
        let _g = SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        let (d, a, updates) = setup(
            "ok",
            "echo OLD > \"$(dirname \"$0\")/ran-old\"",
            "echo \"NEW $@\" > \"$(dirname \"$0\")/ran-new\"; sleep 5",
        );
        let new_content = fs::read(&a.staged).unwrap();
        assert_eq!(apply_update(&a, &quick(), &updates), Outcome::Updated);
        assert_eq!(fs::read(&a.target).unwrap(), new_content, "target must now be the new version");
        assert!(!with_suffix(&a.target, ".old").exists() && !with_suffix(&a.target, ".new").exists());
        assert!(!a.staged.exists());
        let started = wait_for(&d.join("ran-new")).expect("new version must have been started");
        assert!(started.contains("--updated-from 1.0.0"), "{}", started);
        assert!(!updates.join("apply.lock").exists(), "lock released");
        assert!(take_last_error_in(&updates).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn crashing_update_is_rolled_back_and_old_restarts() {
        let _g = SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        let (d, a, updates) = setup("crash", "echo \"OLD $@\" > \"$(dirname \"$0\")/ran-old\"", "exit 3");
        let old_content = fs::read(&a.target).unwrap();
        match apply_update(&a, &quick(), &updates) {
            Outcome::Failed(m) => assert!(m.contains("went back to version 1.0.0") && m.contains("exit code 3"), "{}", m),
            o => panic!("expected rollback, got {:?}", o),
        }
        assert_eq!(fs::read(&a.target).unwrap(), old_content, "old version must be restored");
        assert!(!with_suffix(&a.target, ".old").exists());
        let restarted = wait_for(&d.join("ran-old")).expect("old version must be restarted");
        assert!(restarted.contains("--update-rolled-back"), "{}", restarted);
        assert!(take_last_error_in(&updates).unwrap().contains("exit code 3"));
        assert!(take_last_error_in(&updates).is_none(), "notice is shown once");
    }

    #[cfg(unix)]
    #[test]
    fn tampered_staged_file_is_never_installed() {
        let _g = SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        let (d, mut a, updates) = setup("tamper", "echo OLD > \"$(dirname \"$0\")/ran-old\"", "sleep 5");
        let old_content = fs::read(&a.target).unwrap();
        fs::write(&a.staged, b"#!/bin/sh\necho evil\n").unwrap(); // changed after verification
        match apply_update(&a, &quick(), &updates) {
            Outcome::Failed(m) => assert!(m.contains("changed or went missing"), "{}", m),
            o => panic!("{:?}", o),
        }
        assert_eq!(fs::read(&a.target).unwrap(), old_content);
        assert!(wait_for(&d.join("ran-old")).is_some(), "old version restarted after failure");
        a.sha256 = "nothex".into();
        assert!(matches!(apply_update(&a, &quick(), &updates), Outcome::Failed(_)));
        assert_eq!(fs::read(&a.target).unwrap(), old_content);
    }

    #[cfg(unix)]
    #[test]
    fn missing_staged_file_leaves_everything_alone() {
        let _g = SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        let (_d, a, updates) = setup("missing", "true", "true");
        let old_content = fs::read(&a.target).unwrap();
        fs::remove_file(&a.staged).unwrap();
        assert!(matches!(apply_update(&a, &quick(), &updates), Outcome::Failed(_)));
        assert_eq!(fs::read(&a.target).unwrap(), old_content);
    }

    #[cfg(unix)]
    #[test]
    fn running_launcher_is_not_replaced() {
        let _g = SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        let (d, a, updates) = setup("busy", "true", "true");
        use_real_program_as_target(&a.target);
        let old_content = fs::read(&a.target).unwrap();
        let mut running = Command::new(&a.target).arg("30").spawn().unwrap();
        thread::sleep(Duration::from_millis(300));
        let mut cfg = quick();
        cfg.wait_timeout = Duration::from_millis(600);
        match apply_update(&a, &cfg, &updates) {
            Outcome::Failed(m) => assert!(m.contains("did not close"), "{}", m),
            o => panic!("{:?}", o),
        }
        assert_eq!(fs::read(&a.target).unwrap(), old_content);
        assert!(!d.join("swift-launcher.old").exists());
        let _ = running.kill();
        let _ = running.wait();
    }

    #[cfg(unix)]
    #[test]
    fn waits_for_launcher_to_close_then_installs() {
        let _g = SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        let (d, a, updates) = setup("wait", "true", "echo NEW > \"$(dirname \"$0\")/ran-new\"; sleep 5");
        use_real_program_as_target(&a.target);
        let new_content = fs::read(&a.staged).unwrap();
        let mut running = Command::new(&a.target).arg("1").spawn().unwrap(); // exits by itself after 1s
        thread::sleep(Duration::from_millis(200));
        let mut cfg = quick();
        cfg.wait_timeout = Duration::from_secs(10);
        assert_eq!(apply_update(&a, &cfg, &updates), Outcome::Updated);
        let _ = running.wait();
        assert_eq!(fs::read(&a.target).unwrap(), new_content);
        assert!(wait_for(&d.join("ran-new")).is_some());
    }

    #[test]
    fn unwritable_location_is_detected() {
        assert!(check_writable(&temp("w").join("exe")).is_ok());
        let e = check_writable(Path::new("/nonexistent-dir-for-swift-test/exe")).unwrap_err();
        assert!(e.contains("cannot write"), "{}", e);
    }

    #[test]
    fn helper_arguments_round_trip() {
        let args: Vec<String> = ["x", "--apply-update", "--target", "/a b/swift", "--staged", "/s", "--sha256", "ff", "--from", "1.0.0", "--to", "1.1.0"]
            .iter().map(|s| s.to_string()).collect();
        let a = parse_apply_args(&args).unwrap().unwrap();
        assert_eq!((a.target.to_str().unwrap(), a.from.as_str(), a.to.as_str()), ("/a b/swift", "1.0.0", "1.1.0"));
        assert!(parse_apply_args(&["x".to_string()]).is_none());
        assert!(parse_apply_args(&["x".into(), "--apply-update".into()]).unwrap().is_err());
    }

    #[test]
    fn startup_flags() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(startup_notice(&a(&["x"])), StartupNotice::default());
        assert_eq!(startup_notice(&a(&["x", "--updated-from", "1.0.0"])).updated_from.as_deref(), Some("1.0.0"));
        assert!(startup_notice(&a(&["x", "--update-rolled-back"])).rolled_back);
    }

    #[test]
    fn cleanup_removes_leftovers_but_not_while_updating() {
        let d = temp("clean");
        let exe = d.join("swift-launcher");
        fs::write(&exe, "x").unwrap();
        fs::write(with_suffix(&exe, ".old"), "old").unwrap();
        let up = d.join("updates");
        fs::create_dir_all(&up).unwrap();
        for f in ["helper-1", "swift-launcher-2.0.0", "x.part"] {
            fs::write(up.join(f), "x").unwrap();
        }
        fs::write(up.join("last_error.txt"), "keep me").unwrap();
        fs::write(up.join("apply.lock"), "1").unwrap(); // fresh lock: update in progress
        cleanup_stale_in(&up, Some(&exe));
        assert!(up.join("helper-1").exists() && with_suffix(&exe, ".old").exists(), "must not touch files mid-update");
        fs::remove_file(up.join("apply.lock")).unwrap();
        cleanup_stale_in(&up, Some(&exe));
        assert!(!up.join("helper-1").exists() && !up.join("x.part").exists() && !with_suffix(&exe, ".old").exists());
        assert!(up.join("last_error.txt").exists() && exe.exists());
    }
}
