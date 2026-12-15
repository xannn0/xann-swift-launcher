//! Compares the JVM flag sets on this computer: start a world, let it settle, record frame times
//! with Intel PresentMon (a separate tool the player installs), and keep the best set.
//!
//! **1% low** here means the average FPS of the slowest 1% of frames: take the slowest
//! `ceil(frames / 100)` frame times (at least one) and divide their count by their total time.

use crate::performance::{self, Hardware, JvmProfile};
use crate::{GameCommand, Res, Tuning};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

pub const DEFAULT_WARMUP: Duration = Duration::from_secs(45);
pub const DEFAULT_CAPTURE_SECONDS: u64 = 30;
/// Fewer frames than this means the capture did not really see the game.
const MIN_FRAMES: usize = 100;
const CANCELLED: &str = "Benchmark cancelled.";

pub const PRESENTMON_HELP: &str = "PresentMon was not found. Download the PresentMon console application \
from https://github.com/GameTechDev/PresentMon/releases, then set its path on the Performance page \
(or put the .exe in the Swift Launcher data folder). Swift never downloads it for you.";
const PERMISSION_HELP: &str = "PresentMon is not allowed to record frame timings. Add your Windows \
account to the \"Performance Log Users\" group (then sign out and back in), or run Swift Launcher as \
administrator yourself. Swift never elevates itself.";
pub const NOTES: &str = "Keep the Minecraft window focused while it runs. Use a test world: the game \
is force-closed after each run. A standing-still scene mostly measures frame-time stability, not the \
full effect of garbage collection. Minecraft renders with OpenGL, so PresentMon reports its runtime \
as \"Other\" and can see less detail than for DirectX games. A frame cap or v-sync hides differences.";

// ------------------------------------------------------------------ frame statistics

/// Frame times in milliseconds from a PresentMon CSV (1.x or 2.x). Rows that are not a positive
/// number, or that belong to another process than `pid`, are skipped.
pub fn parse_frame_times(csv: &str, pid: Option<u32>) -> Res<Vec<f64>> {
    let mut lines = csv.trim_start_matches('\u{feff}').lines();
    let find = |cells: &[&str], name: &str| cells.iter().position(|c| c.trim().trim_matches('"').eq_ignore_ascii_case(name));
    // Skip anything printed before the header.
    let (time_column, pid_column) = lines.by_ref().find_map(|line| {
        let cells: Vec<&str> = line.split(',').collect();
        let time = find(&cells, "FrameTime").or_else(|| find(&cells, "msBetweenPresents"))?;
        Some((time, find(&cells, "ProcessID")))
    }).ok_or("The PresentMon output has no FrameTime or msBetweenPresents column.")?;
    Ok(lines.filter_map(|line| {
        let cells: Vec<&str> = line.split(',').collect();
        if let (Some(column), Some(pid)) = (pid_column, pid) {
            if cells.get(column)?.trim().parse::<u32>().ok()? != pid {
                return None;
            }
        }
        let ms = cells.get(time_column)?.trim().parse::<f64>().ok()?;
        (ms.is_finite() && ms > 0.0).then_some(ms)
    }).collect())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    pub frames: usize,
    pub average_fps: f64,
    pub low_fps: f64,
}

/// Average FPS is frames over total time (not the mean of per-frame FPS). See the module
/// documentation for the 1% low. Returns None for no frames.
pub fn stats(frame_ms: &[f64]) -> Option<Stats> {
    if frame_ms.is_empty() {
        return None;
    }
    let fps = |times: &[f64]| times.len() as f64 * 1000.0 / times.iter().sum::<f64>();
    let mut slowest_first = frame_ms.to_vec();
    slowest_first.sort_by(|a, b| b.total_cmp(a));
    let worst = frame_ms.len().div_ceil(100);
    Some(Stats { frames: frame_ms.len(), average_fps: fps(frame_ms), low_fps: fps(&slowest_first[..worst]) })
}

// ------------------------------------------------------------------ flag sets and ranking

/// The sets worth comparing on this Java version. All use the same heap.
pub fn flag_sets(java_major: u32) -> Vec<JvmProfile> {
    JvmProfile::ALL.into_iter()
        .filter(|p| *p != JvmProfile::GenerationalZgc || performance::zgc_available(java_major))
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RunResult {
    pub profile: JvmProfile,
    pub stats: Stats,
}

/// Highest 1% low, then highest average. A complete tie keeps the earlier (simpler) set.
pub fn best(results: &[RunResult]) -> Option<JvmProfile> {
    results.iter()
        .reduce(|best, next| {
            let better = next.stats.low_fps.total_cmp(&best.stats.low_fps)
                .then(next.stats.average_fps.total_cmp(&best.stats.average_fps));
            if better.is_gt() { next } else { best }
        })
        .map(|r| r.profile)
}

// ------------------------------------------------------------------ per-machine results

/// What a result depends on; saved flags are only reused while all of it matches.
#[derive(Clone, Debug, PartialEq)]
pub struct Machine {
    pub cores: usize,
    pub threads: usize,
    pub ram_gb: u32,
    pub gpu: String,
    pub java_major: u32,
    pub minecraft: String,
}

impl Machine {
    pub fn detect(hardware: &Hardware, java_major: u32, minecraft: &str) -> Self {
        Machine {
            cores: performance::physical_cores(),
            threads: hardware.logical_threads,
            ram_gb: hardware.memory.map(|m| m.total_gb().round() as u32).unwrap_or(0),
            gpu: hardware.primary_gpu(),
            java_major,
            minecraft: minecraft.to_string(),
        }
    }

    pub fn fingerprint(&self) -> String {
        format!("cpu={}c{}t|ram={}GB|gpu={}|java={}|mc={}",
            self.cores, self.threads, self.ram_gb, self.gpu, self.java_major, self.minecraft)
    }
}

pub fn results_path() -> PathBuf {
    crate::settings::data_dir().join("benchmarks.json")
}

/// A missing or damaged file reads as empty; results must never block a launch.
fn read_store(path: &Path) -> Option<Value> {
    fs::read(path).ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .filter(|v| v["machines"].is_object())
}

pub fn saved_best(path: &Path, fingerprint: &str) -> Option<JvmProfile> {
    read_store(path)?["machines"][fingerprint]["best"].as_str().and_then(JvmProfile::from_key)
}

/// Stores the results for this machine, replacing its earlier ones and keeping the others.
pub fn save_results(path: &Path, fingerprint: &str, heap_gb: u32, results: &[RunResult]) -> Res<JvmProfile> {
    let winner = best(results).ok_or("No flag set produced a result.")?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {}", dir.display(), e))?;
    }
    let mut store = read_store(path).unwrap_or_else(|| {
        // Keep a damaged file for inspection instead of silently overwriting it.
        if path.exists() {
            let _ = fs::rename(path, path.with_extension("json.damaged"));
        }
        json!({ "machines": {} })
    });
    store["machines"][fingerprint] = json!({
        "best": winner.key(),
        "heap_gb": heap_gb,
        "results": results.iter().map(|r| json!({
            "profile": r.profile.key(), "frames": r.stats.frames,
            "average_fps": r.stats.average_fps, "one_percent_low_fps": r.stats.low_fps,
        })).collect::<Vec<_>>(),
    });
    crate::write_json_atomic(path, &store)?;
    Ok(winner)
}

/// The flag set to launch with: the saved winner for exactly this machine if the player asked for
/// it, otherwise their normal choice.
pub fn profile_for_launch(use_saved: bool, chosen: JvmProfile, path: &Path, machine: &Machine) -> JvmProfile {
    if use_saved { saved_best(path, &machine.fingerprint()).unwrap_or(chosen) } else { chosen }
}

// ------------------------------------------------------------------ worlds and tools

/// Quick play (`--quickPlaySingleplayer`) exists from Minecraft 1.20.
pub fn supports_quick_play(version: &str) -> bool {
    let mut parts = version.split(['.', '-']).map(|p| p.parse::<u32>().ok());
    match (parts.next().flatten(), parts.next().flatten()) {
        (Some(1), Some(minor)) => minor >= 20,
        (Some(year), _) => year >= 26,
        _ => false,
    }
}

/// World folder names in `<game_dir>/saves`, most recently modified first.
pub fn worlds(game_dir: &Path) -> Vec<String> {
    let mut found: Vec<_> = fs::read_dir(game_dir.join("saves")).into_iter().flatten().flatten()
        .filter(|e| e.path().join("level.dat").is_file())
        .filter_map(|e| {
            let changed = e.metadata().and_then(|m| m.modified()).ok()?;
            Some((changed, e.file_name().into_string().ok()?))
        })
        .collect();
    found.sort_by(|a, b| b.cmp(a));
    found.into_iter().map(|(_, name)| name).collect()
}

/// The path the player set, else a PresentMon executable in the launcher's data folder.
pub fn find_presentmon(configured: Option<&Path>, data_dir: &Path) -> Option<PathBuf> {
    if let Some(path) = configured {
        return path.is_file().then(|| path.to_path_buf());
    }
    let mut found: Vec<PathBuf> = fs::read_dir(data_dir).ok()?.flatten().map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
            p.is_file() && name.starts_with("presentmon") && name.ends_with(".exe")
        })
        .collect();
    found.sort();
    found.pop()
}

fn is_permission_problem(output: &str) -> bool {
    let text = output.to_ascii_lowercase();
    ["access denied", "access is denied", "performance log users", "elevat", "administrator"]
        .iter().any(|part| text.contains(part))
}

// ------------------------------------------------------------------ running

#[derive(Debug, PartialEq)]
pub enum RunError {
    /// This flag set failed; the others can still be measured.
    Set(String),
    /// Nothing else would work either.
    Fatal(String),
}

pub struct Capture {
    pub csv: String,
    pub game_pid: Option<u32>,
}

/// Runs the game once with one flag set and returns what was recorded.
pub trait Runner {
    fn run(&mut self, profile: JvmProfile, cancel: &AtomicBool, status: &dyn Fn(&str)) -> Result<Capture, RunError>;
}

pub fn run_all(runner: &mut dyn Runner, sets: &[JvmProfile], cancel: &AtomicBool, status: &dyn Fn(&str)) -> Res<Vec<RunResult>> {
    let mut results = Vec::new();
    let mut failures = Vec::new();
    for (index, &profile) in sets.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            return Err(CANCELLED.into());
        }
        status(&format!("Testing {} ({} of {})", profile.label(), index + 1, sets.len()));
        let outcome = runner.run(profile, cancel, status).and_then(|capture| {
            let frames = parse_frame_times(&capture.csv, capture.game_pid).map_err(RunError::Fatal)?;
            stats(&frames).filter(|s| s.frames >= MIN_FRAMES)
                .ok_or_else(|| RunError::Set(format!("only {} frames were recorded", frames.len())))
        });
        if cancel.load(Ordering::SeqCst) {
            return Err(CANCELLED.into());
        }
        match outcome {
            Ok(stats) => results.push(RunResult { profile, stats }),
            Err(RunError::Fatal(e)) => return Err(e),
            Err(RunError::Set(e)) => {
                let message = format!("{}: {}", profile.label(), e);
                status(&message);
                failures.push(message);
            }
        }
    }
    if results.is_empty() {
        return Err(format!("No flag set produced a result. {}", failures.join("; ")));
    }
    Ok(results)
}

/// Kills and reaps the process when it goes out of scope, however the run ends.
struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct PresentMonRunner<'a> {
    presentmon: PathBuf,
    command: &'a dyn Fn(JvmProfile) -> Res<GameCommand>,
    work_dir: PathBuf,
    warmup: Duration,
    capture_seconds: u64,
}

const TICK: Duration = Duration::from_millis(200);

impl Runner for PresentMonRunner<'_> {
    fn run(&mut self, profile: JvmProfile, cancel: &AtomicBool, status: &dyn Fn(&str)) -> Result<Capture, RunError> {
        let cancelled = || cancel.load(Ordering::SeqCst);
        let command = (self.command)(profile).map_err(RunError::Fatal)?;
        fs::create_dir_all(&self.work_dir)
            .map_err(|e| RunError::Fatal(format!("Could not create {}: {}", self.work_dir.display(), e)))?;
        let csv = self.work_dir.join(format!("{}.csv", profile.key()));
        let tool_log = self.work_dir.join("presentmon.log");
        let _ = fs::remove_file(&csv);

        let mut game = Guard(crate::spawn_game(&command).map_err(RunError::Fatal)?);
        let game_over = |game: &mut Guard| !matches!(game.0.try_wait(), Ok(None));

        status(&format!("{}: warming up for {} seconds", profile.label(), self.warmup.as_secs()));
        let started = Instant::now();
        while started.elapsed() < self.warmup {
            if cancelled() {
                return Err(RunError::Fatal(CANCELLED.into()));
            }
            if game_over(&mut game) {
                return Err(RunError::Set("Minecraft closed during warm-up; see the launch log".into()));
            }
            thread::sleep(TICK.min(self.warmup));
        }

        status(&format!("{}: recording {} seconds", profile.label(), self.capture_seconds));
        let log = fs::File::create(&tool_log).map_err(|e| RunError::Fatal(format!("Could not create PresentMon log: {}", e)))?;
        let errors = log.try_clone().map_err(|e| RunError::Fatal(format!("Could not create PresentMon log: {}", e)))?;
        let process_name = command.executable.file_name().map(|n| n.to_os_string()).unwrap_or_else(|| "javaw.exe".into());
        let mut tool = Command::new(&self.presentmon);
        tool.arg("--process_name").arg(process_name)
            .arg("--output_file").arg(&csv)
            .args(["--timed", &self.capture_seconds.to_string(), "--terminate_after_timed",
                "--no_console_stats", "--stop_existing_session"])
            .stdin(Stdio::null()).stdout(Stdio::from(log)).stderr(Stdio::from(errors));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            tool.creation_flags(crate::winsys::CREATE_NO_WINDOW);
        }
        let mut tool = Guard(tool.spawn().map_err(|e| {
            // 740 = ERROR_ELEVATION_REQUIRED
            RunError::Fatal(if cfg!(windows) && e.raw_os_error() == Some(740) { PERMISSION_HELP.into() }
                else { format!("Could not start PresentMon: {}", e) })
        })?);

        let limit = Duration::from_secs(self.capture_seconds + 30);
        let started = Instant::now();
        let exit = loop {
            if cancelled() {
                return Err(RunError::Fatal(CANCELLED.into()));
            }
            match tool.0.try_wait() {
                Ok(Some(exit)) => break exit,
                Ok(None) if started.elapsed() < limit => thread::sleep(TICK),
                Ok(None) => return Err(RunError::Fatal("PresentMon did not finish in time.".into())),
                Err(e) => return Err(RunError::Fatal(format!("Could not monitor PresentMon: {}", e))),
            }
        };
        if game_over(&mut game) {
            return Err(RunError::Set("Minecraft closed while recording".into()));
        }
        let text = fs::read(&csv).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        if !exit.success() || text.trim().is_empty() {
            let output = fs::read(&tool_log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            return Err(RunError::Fatal(if is_permission_problem(&output) { PERMISSION_HELP.into() }
                else { format!("PresentMon recorded nothing ({}). See {}.", exit, tool_log.display()) }));
        }
        Ok(Capture { csv: text, game_pid: Some(game.0.id()) })
    }
}

/// What the player asked to benchmark.
pub struct Request {
    pub mc_dir: PathBuf,
    /// World folder name; None means the most recently played one.
    pub world: Option<String>,
    pub presentmon: Option<PathBuf>,
    pub capture_seconds: u64,
    pub username: String,
    pub tuning: Tuning,
}

#[derive(Debug)]
pub struct Report {
    pub world: String,
    pub results: Vec<RunResult>,
    pub best: JvmProfile,
}

impl Report {
    pub fn table(&self) -> String {
        let mut text = format!("World: {}\n{:<18} {:>9} {:>9} {:>8}\n", self.world, "Flag set", "Avg FPS", "1% low", "Frames");
        for r in &self.results {
            text.push_str(&format!("{:<18} {:>9.1} {:>9.1} {:>8}{}\n", r.profile.label(), r.stats.average_fps,
                r.stats.low_fps, r.stats.frames, if r.profile == self.best { "  <- best" } else { "" }));
        }
        text
    }
}

/// Benchmarks the selected Swift profile and saves the results. Blocks for several minutes.
pub fn run(request: &Request, cancel: &AtomicBool, status: &dyn Fn(&str)) -> Res<Report> {
    let data_dir = crate::settings::data_dir();
    // Checked first: without the tool nothing is launched or changed.
    let presentmon = find_presentmon(request.presentmon.as_deref(), &data_dir).ok_or(PRESENTMON_HELP)?;
    let installed = crate::installed_status(&request.mc_dir).ok_or("Install a Minecraft version before benchmarking.")?;
    if !supports_quick_play(&installed.game_version) {
        return Err(format!("Benchmarking needs Minecraft 1.20 or later to open a world automatically; \
this profile is {}.", installed.game_version));
    }
    let found = worlds(&crate::game_dir(&request.mc_dir));
    let world = match &request.world {
        Some(name) if found.contains(name) => name.clone(),
        Some(name) => return Err(format!("World \"{}\" was not found in the saves folder.", name)),
        None => found.first().cloned().ok_or("Create a singleplayer world first, then run the benchmark.")?,
    };
    status("Detecting hardware");
    let machine = Machine::detect(&performance::detect_hardware(), installed.java_major_version, &installed.game_version);

    let command = |profile: JvmProfile| -> Res<GameCommand> {
        let tuning = Tuning { jvm: profile, ..request.tuning };
        let mut command = crate::offline_command(&request.mc_dir, &request.username, &tuning)?;
        command.args.extend(["--quickPlaySingleplayer".to_string(), world.clone()]);
        Ok(command)
    };
    let mut runner = PresentMonRunner {
        presentmon, command: &command, work_dir: data_dir.join("benchmark"),
        warmup: DEFAULT_WARMUP, capture_seconds: request.capture_seconds,
    };
    let results = run_all(&mut runner, &flag_sets(installed.java_major_version), cancel, status)?;
    let best = save_results(&results_path(), &machine.fingerprint(), request.tuning.ram, &results)?;
    Ok(Report { world, results, best })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("swift-bench-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn close(a: f64, b: f64) -> bool { (a - b).abs() < 1e-9 }

    #[test]
    fn parses_both_column_names_with_bom_crlf_and_junk() {
        let v2 = "\u{feff}warning: something\r\nApplication,ProcessID,FrameTime\r\n\
                  javaw.exe,7,10.0\r\njavaw.exe,9,99.0\r\njavaw.exe,7,NA\r\njavaw.exe,7,0\r\n\r\nshort\r\njavaw.exe,7,20.0\r\n";
        assert_eq!(parse_frame_times(v2, Some(7)), Ok(vec![10.0, 20.0]));
        assert_eq!(parse_frame_times(v2, None), Ok(vec![10.0, 99.0, 20.0]));
        let v1 = "Application,MsBetweenPresents,Dropped\njavaw.exe,16.5,0\njavaw.exe,inf,0\n";
        assert_eq!(parse_frame_times(v1, Some(7)), Ok(vec![16.5]));
        assert!(parse_frame_times("", None).is_err());
        assert!(parse_frame_times("a,b\n1,2\n", None).is_err());
    }

    #[test]
    fn statistics_match_hand_calculations() {
        assert_eq!(stats(&[]), None);
        // One frame is both the average and the slowest 1%.
        let one = stats(&[20.0]).unwrap();
        assert!(close(one.average_fps, 50.0) && close(one.low_fps, 50.0));
        // Total 40 ms for 3 frames = 75 FPS (not the 83.3 mean of 100, 100, 50).
        let three = stats(&[10.0, 10.0, 20.0]).unwrap();
        assert!(close(three.average_fps, 75.0) && close(three.low_fps, 50.0));
        // 200 frames: the slowest 1% is two frames, 40 ms and 60 ms = 20 FPS.
        let mut frames = vec![10.0; 198];
        frames.extend([60.0, 40.0]);
        assert!(close(stats(&frames).unwrap().low_fps, 20.0));
        // 101 frames round up to two slow frames.
        let mut frames = vec![10.0; 99];
        frames.extend([30.0, 70.0]);
        assert!(close(stats(&frames).unwrap().low_fps, 20.0));
    }

    fn result(profile: JvmProfile, average: f64, low: f64) -> RunResult {
        RunResult { profile, stats: Stats { frames: 500, average_fps: average, low_fps: low } }
    }

    #[test]
    fn ranking_uses_the_low_then_the_average_then_order() {
        use JvmProfile::*;
        assert_eq!(best(&[]), None);
        assert_eq!(best(&[result(Conservative, 200.0, 50.0), result(TunedG1, 100.0, 60.0)]), Some(TunedG1));
        assert_eq!(best(&[result(Conservative, 100.0, 60.0), result(TunedG1, 120.0, 60.0)]), Some(TunedG1));
        assert_eq!(best(&[result(Conservative, 100.0, 60.0), result(TunedG1, 100.0, 60.0)]), Some(Conservative));
    }

    fn machine() -> Machine {
        Machine { cores: 4, threads: 8, ram_gb: 16, gpu: "GPU".into(), java_major: 21, minecraft: "1.21.4".into() }
    }

    #[test]
    fn saved_results_apply_only_to_the_same_machine() {
        let path = temp("store").join("sub").join("benchmarks.json");
        let results = [result(JvmProfile::Conservative, 100.0, 40.0), result(JvmProfile::TunedG1, 100.0, 50.0)];
        assert_eq!(save_results(&path, &machine().fingerprint(), 4, &results), Ok(JvmProfile::TunedG1));
        let other = Machine { minecraft: "1.21.5".into(), ..machine() };
        save_results(&path, &other.fingerprint(), 4, &results[..1]).unwrap();
        assert_eq!(saved_best(&path, &machine().fingerprint()), Some(JvmProfile::TunedG1));
        assert_eq!(saved_best(&path, &other.fingerprint()), Some(JvmProfile::Conservative));
        let chosen = JvmProfile::GenerationalZgc;
        assert_eq!(profile_for_launch(true, chosen, &path, &machine()), JvmProfile::TunedG1);
        assert_eq!(profile_for_launch(false, chosen, &path, &machine()), chosen);
        for changed in [Machine { ram_gb: 8, ..machine() }, Machine { gpu: "x".into(), ..machine() },
            Machine { java_major: 25, ..machine() }, Machine { cores: 8, ..machine() }] {
            assert_eq!(profile_for_launch(true, chosen, &path, &changed), chosen);
        }
    }

    #[test]
    fn a_damaged_results_file_is_set_aside() {
        let dir = temp("damaged");
        let path = dir.join("benchmarks.json");
        fs::write(&path, "{ nope").unwrap();
        assert_eq!(saved_best(&path, "x"), None);
        assert_eq!(profile_for_launch(true, JvmProfile::Conservative, &path, &machine()), JvmProfile::Conservative);
        save_results(&path, "x", 4, &[result(JvmProfile::TunedG1, 1.0, 1.0)]).unwrap();
        assert_eq!(saved_best(&path, "x"), Some(JvmProfile::TunedG1));
        assert_eq!(fs::read_to_string(dir.join("benchmarks.json.damaged")).unwrap(), "{ nope");
    }

    #[test]
    fn quick_play_needs_1_20() {
        for v in ["1.20", "1.20.1", "1.21.4", "26.1", "26.1.2"] { assert!(supports_quick_play(v), "{}", v); }
        for v in ["1.19.4", "1.8.9", "25w14a", "b1.7", ""] { assert!(!supports_quick_play(v), "{}", v); }
    }

    #[test]
    fn worlds_and_tool_are_found() {
        let dir = temp("worlds");
        for name in ["Old", "New"] {
            fs::create_dir_all(dir.join("saves").join(name)).unwrap();
            fs::write(dir.join("saves").join(name).join("level.dat"), "x").unwrap();
            thread::sleep(Duration::from_millis(50));
            // Touch the folder so its modification time is in creation order.
            fs::write(dir.join("saves").join(name).join("session.lock"), "x").unwrap();
        }
        fs::create_dir_all(dir.join("saves").join("not-a-world")).unwrap();
        assert_eq!(worlds(&dir), ["New", "Old"]);
        assert_eq!(find_presentmon(None, &dir), None);
        let exe = dir.join("PresentMon-2.3.1-x64.exe");
        fs::write(&exe, "x").unwrap();
        assert_eq!(find_presentmon(None, &dir), Some(exe.clone()));
        assert_eq!(find_presentmon(Some(&dir.join("missing.exe")), &dir), None);
        assert!(is_permission_problem("error: failed to start trace session: access denied."));
        assert!(!is_permission_problem("error: unrecognized option"));
    }

    fn csv(ms: f64, frames: usize) -> String {
        format!("FrameTime\n{}", format!("{}\n", ms).repeat(frames))
    }

    struct Fake(Vec<Result<String, RunError>>);
    impl Runner for Fake {
        fn run(&mut self, _: JvmProfile, _: &AtomicBool, _: &dyn Fn(&str)) -> Result<Capture, RunError> {
            self.0.remove(0).map(|csv| Capture { csv, game_pid: None })
        }
    }

    #[test]
    fn a_failed_set_is_skipped_but_a_fatal_error_stops() {
        let (never, quiet) = (AtomicBool::new(false), |_: &str| {});
        let sets = flag_sets(21);
        assert_eq!(sets.len(), 3);
        assert_eq!(flag_sets(17).len(), 2);
        let mut fake = Fake(vec![Ok(csv(10.0, 200)), Err(RunError::Set("crashed".into())), Ok(csv(5.0, 3))]);
        let results = run_all(&mut fake, &sets, &never, &quiet).unwrap();
        assert_eq!(results.len(), 1);
        let mut fake = Fake(vec![Err(RunError::Fatal("no rights".into()))]);
        assert_eq!(run_all(&mut fake, &sets, &never, &quiet), Err("no rights".to_string()));
        let cancelled = AtomicBool::new(true);
        assert_eq!(run_all(&mut Fake(vec![]), &sets, &cancelled, &quiet), Err(CANCELLED.to_string()));
    }

    /// Drives the real process handling with shell scripts standing in for Java and PresentMon.
    #[cfg(unix)]
    #[test]
    fn process_handling_with_stand_in_game_and_tool() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp("procs");
        let tool = dir.join("tool.sh");
        let script = |body: &str| {
            fs::write(&tool, format!("#!/bin/sh\n{}\n", body)).unwrap();
            fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        };
        let pid_file = dir.join("game.pid");
        let game = |_| -> Res<GameCommand> {
            Ok(GameCommand {
                executable: "/bin/sh".into(),
                args: vec!["-c".into(), format!("echo $$ > {}; exec sleep 60", pid_file.display())],
                working_dir: dir.clone(), log_dir: dir.join("logs"), notes: Vec::new(),
                high_priority: false, gpu_preference: false,
            })
        };
        let mut runner = PresentMonRunner {
            presentmon: tool.clone(), command: &game, work_dir: dir.join("work"),
            warmup: Duration::from_millis(300), capture_seconds: 1,
        };
        let never = AtomicBool::new(false);
        let game_alive = || {
            let pid = fs::read_to_string(&pid_file).unwrap();
            Command::new("kill").args(["-0", pid.trim()]).stderr(Stdio::null()).status().unwrap().success()
        };

        // $4 is the value after --output_file.
        script("printf 'FrameTime\\n10\\n20\\n' > \"$4\"");
        let capture = runner.run(JvmProfile::Conservative, &never, &|_| {}).unwrap();
        assert_eq!(parse_frame_times(&capture.csv, None), Ok(vec![10.0, 20.0]));
        assert!(!game_alive(), "the game must be closed after a run");

        script("echo 'error: access denied' >&2; exit 6");
        let failed = runner.run(JvmProfile::Conservative, &never, &|_| {});
        assert!(matches!(failed, Err(RunError::Fatal(m)) if m == PERMISSION_HELP));
        assert!(!game_alive());

        // Cancelling while the tool is recording ends both processes promptly.
        script("exec sleep 60");
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        let outcome = thread::scope(|scope| {
            scope.spawn(|| { thread::sleep(Duration::from_millis(900)); cancel.store(true, Ordering::SeqCst); });
            runner.run(JvmProfile::Conservative, &cancel, &|_| {})
        });
        assert!(matches!(outcome, Err(RunError::Fatal(m)) if m == CANCELLED));
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(!game_alive());
    }
}
