//! Hardware-aware memory recommendations and conservative JVM arguments.
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::fs;
use std::process::Command;

const GIB: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryInfo {
    pub total_bytes: u64,
    pub available_bytes: u64,
}
impl MemoryInfo {
    pub fn total_gb(self) -> f64 { self.total_bytes as f64 / GIB as f64 }
    pub fn available_gb(self) -> f64 { self.available_bytes as f64 / GIB as f64 }
}

/// Broad hardware classes used to keep automatic recommendations conservative.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HardwareTier { Low, Mid, High }
impl HardwareTier {
    pub fn label(self) -> &'static str {
        match self { Self::Low => "Entry-level", Self::Mid => "Balanced", Self::High => "High-performance" }
    }
}

#[derive(Clone, Debug)]
pub struct Hardware {
    pub memory: Option<MemoryInfo>,
    pub cpu_name: String,
    pub logical_threads: usize,
    pub gpus: Vec<String>,
    pub tier: HardwareTier,
}
impl Hardware {
    pub fn recommended_ram_gb(&self) -> u32 {
        let base = self.memory.map(recommended_ram_gb)
            .unwrap_or_else(|| baseline_ram_gb(8.0));
        match self.tier {
            HardwareTier::Low => base.min(2).max(2),
            HardwareTier::Mid => base,
            HardwareTier::High => base.min(6),
        }
    }
    /// The GPU the game is expected to use: the first dedicated one, else the first listed.
    pub fn primary_gpu(&self) -> String {
        self.gpus.iter().find(|g| is_discrete_gpu(g)).or_else(|| self.gpus.first())
            .cloned().unwrap_or_else(|| "unknown".into())
    }
    pub fn gpu_summary(&self) -> String {
        if self.gpus.is_empty() { "Not detected".into() } else { self.gpus.join(", ") }
    }
}

pub fn detect_hardware() -> Hardware {
    let memory = detect_memory();
    let logical_threads = logical_cpu_threads();
    let cpu_name = detect_cpu_name();
    let gpus = detect_gpus();
    let total_gb = memory.map(|m| m.total_gb()).unwrap_or(0.0);
    let discrete_gpu = gpus.iter().any(|name| is_discrete_gpu(name));
    let tier = if total_gb < 8.0 || logical_threads <= 2 {
        HardwareTier::Low
    } else if total_gb >= 16.0 && logical_threads >= 8 && discrete_gpu {
        HardwareTier::High
    } else {
        HardwareTier::Mid
    };
    Hardware { memory, cpu_name, logical_threads, gpus, tier }
}

fn is_discrete_gpu(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["geforce", "nvidia", "radeon rx", "radeon pro", "intel arc", "quadro", "firepro"]
        .iter().any(|part| n.contains(part))
}

fn detect_cpu_name() -> String {
    if let Ok(value) = std::env::var("PROCESSOR_IDENTIFIER") {
        if !value.trim().is_empty() { return value.trim().to_string(); }
    }
    #[cfg(target_os = "linux")]
    if let Ok(contents) = fs::read_to_string("/proc/cpuinfo") {
        if let Some(value) = contents.lines().find_map(|line| {
            line.split_once(':').and_then(|(key, value)|
                if key.trim() == "model name" { Some(value.trim().to_string()) } else { None })
        }) { return value; }
    }
    #[cfg(target_os = "macos")]
    if let Ok(output) = Command::new("sysctl").args(["-n", "machdep.cpu.brand_string"]).output() {
        let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !value.is_empty() { return value; }
    }
    "Processor name unavailable".into()
}

fn detect_gpus() -> Vec<String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let output = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command",
                "Get-CimInstance Win32_VideoController | ForEach-Object { $_.Name }"])
            .creation_flags(CREATE_NO_WINDOW).output();
        if let Ok(output) = output {
            let names: Vec<String> = String::from_utf8_lossy(&output.stdout).lines()
                .map(str::trim).filter(|s| !s.is_empty())
                .map(str::to_string).collect();
            if !names.is_empty() { return names; }
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(output) = Command::new("lspci").args(["-mm"]).output() {
            let names: Vec<String> = String::from_utf8_lossy(&output.stdout).lines()
                .filter(|line| {
                    let n = line.to_ascii_lowercase();
                    n.contains("vga") || n.contains("3d controller") || n.contains("display controller")
                }).map(|line| line.split('"').nth(5).unwrap_or(line).trim().to_string())
                .filter(|s| !s.is_empty()).collect();
            if !names.is_empty() { return names; }
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(output) = Command::new("system_profiler").arg("SPDisplaysDataType").output() {
            let names: Vec<String> = String::from_utf8_lossy(&output.stdout).lines()
                .filter_map(|line| line.trim().strip_prefix("Chipset Model:"))
                .map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
            if !names.is_empty() { return names; }
        }
    }
    Vec::new()
}

/// Detect physical memory and memory currently available to applications.
pub fn detect_memory() -> Option<MemoryInfo> {
    #[cfg(target_os = "windows")]
    {
        #[repr(C)]
        struct MemoryStatusEx {
            length: u32, memory_load: u32, total_phys: u64, avail_phys: u64,
            total_page: u64, avail_page: u64, total_virtual: u64, avail_virtual: u64, avail_ext: u64,
        }
        #[link(name = "kernel32")]
        extern "system" { fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32; }
        let mut status = MemoryStatusEx {
            length: std::mem::size_of::<MemoryStatusEx>() as u32, memory_load: 0,
            total_phys: 0, avail_phys: 0, total_page: 0, avail_page: 0,
            total_virtual: 0, avail_virtual: 0, avail_ext: 0,
        };
        // SAFETY: status is initialized and length matches MEMORYSTATUSEX.
        if unsafe { GlobalMemoryStatusEx(&mut status) } != 0 && status.total_phys > 0 {
            return Some(MemoryInfo { total_bytes: status.total_phys,
                available_bytes: status.avail_phys.min(status.total_phys) });
        }
        return None;
    }
    #[cfg(target_os = "linux")]
    {
        let contents = fs::read_to_string("/proc/meminfo").ok()?;
        let value_kib = |key: &str| -> Option<u64> {
            contents.lines().find_map(|line| {
                let rest = line.strip_prefix(key)?;
                rest.split_whitespace().next()?.parse::<u64>().ok()
            })
        };
        let total_kib = value_kib("MemTotal:")?;
        let available_kib = value_kib("MemAvailable:")
            .or_else(|| Some(value_kib("MemFree:")? + value_kib("Buffers:")? + value_kib("Cached:")?))?;
        if total_kib == 0 { return None; }
        return Some(MemoryInfo { total_bytes: total_kib.saturating_mul(1024),
            available_bytes: available_kib.min(total_kib).saturating_mul(1024) });
    }
    #[cfg(target_os = "macos")]
    {
        let total = Command::new("sysctl").args(["-n", "hw.memsize"]).output().ok()?;
        let total_bytes = String::from_utf8_lossy(&total.stdout).trim().parse::<u64>().ok()?;
        let vm = Command::new("vm_stat").output().ok()?;
        let text = String::from_utf8_lossy(&vm.stdout);
        let page_size = text.lines().next()?.split("page size of").nth(1)?
            .split_whitespace().next()?.parse::<u64>().ok()?;
        let pages = |label: &str| -> u64 {
            text.lines().find_map(|line| line.trim().strip_prefix(label)
                .and_then(|v| v.trim().trim_end_matches('.').parse::<u64>().ok())).unwrap_or(0)
        };
        let available = (pages("Pages free:") + pages("Pages inactive:") + pages("Pages speculative:"))
            .saturating_mul(page_size).min(total_bytes);
        if total_bytes == 0 || available == 0 { return None; }
        return Some(MemoryInfo { total_bytes, available_bytes: available });
    }
    #[allow(unreachable_code)]
    None
}

/// Installed-memory baseline, accounting for the OS reporting slightly less than the label.
pub fn baseline_ram_gb(total_gb: f64) -> u32 {
    if total_gb >= 31.0 { 6 } else if total_gb >= 15.0 { 4 }
    else if total_gb >= 7.0 { 3 } else { 2 }
}

/// Keep a reserve for the operating system and other apps. The two-GB minimum is
/// intentional for Minecraft compatibility; the UI separately warns when RAM is scarce.
pub fn recommended_ram_gb(memory: MemoryInfo) -> u32 {
    let total_gb = memory.total_gb();
    let available_gb = memory.available_gb();
    let baseline = baseline_ram_gb(total_gb);
    let reserve_gb = if total_gb < 7.0 { 1.0 } else { 2.0 };
    let available_budget = (available_gb - reserve_gb).floor().max(2.0) as u32;
    baseline.min(available_budget).clamp(2, 8)
}

/// Recommended amount used by the CLI and by callers without saved settings.
pub fn default_ram_gb() -> u32 {
    detect_hardware().recommended_ram_gb()
}

/// Conservative JVM settings: Java grows the heap as needed instead of reserving it all at startup.
pub fn jvm_arguments(ram_gb: u32) -> Vec<String> {
    vec![
        "-Xms512M".into(),
        format!("-Xmx{}G", ram_gb.clamp(2, 8)),
        "-XX:+UseG1GC".into(),
        "-XX:MaxGCPauseMillis=100".into(),
        "-XX:+ParallelRefProcEnabled".into(),
    ]
}

/// Which set of JVM memory/GC flags a launch uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JvmProfile {
    /// G1 with a few broadly compatible options (the long-standing Swift default).
    #[default]
    Conservative,
    /// G1 with the young-generation sizing Mojang's own launcher uses, for shorter pauses.
    TunedG1,
    /// Generational ZGC: very short pauses, needs Java 21+ and spare CPU threads.
    GenerationalZgc,
}
impl JvmProfile {
    pub const ALL: [JvmProfile; 3] = [Self::Conservative, Self::TunedG1, Self::GenerationalZgc];

    /// Stable name used in saved files.
    pub fn key(self) -> &'static str {
        match self { Self::Conservative => "conservative", Self::TunedG1 => "tuned_g1", Self::GenerationalZgc => "generational_zgc" }
    }
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == key)
    }
    pub fn label(self) -> &'static str {
        match self { Self::Conservative => "Conservative G1", Self::TunedG1 => "Tuned G1", Self::GenerationalZgc => "Generational ZGC" }
    }
    /// What will really run on this Java version: ZGC falls back to tuned G1 on old Java.
    pub fn effective(self, java_major: u32) -> Self {
        if self == Self::GenerationalZgc && !zgc_available(java_major) { Self::TunedG1 } else { self }
    }
}

/// Generational ZGC first shipped in Java 21.
pub fn zgc_available(java_major: u32) -> bool {
    java_major >= 21
}

/// The complete heap and garbage-collector arguments for one launch.
pub fn build_jvm_args(profile: JvmProfile, ram_gb: u32, java_major: u32) -> Vec<String> {
    let heap = ["-Xms512M".to_string(), format!("-Xmx{}G", ram_gb.clamp(2, 8))];
    let flags: &[&str] = match profile.effective(java_major) {
        JvmProfile::Conservative => return jvm_arguments(ram_gb),
        JvmProfile::TunedG1 => &[
            "-XX:+UnlockExperimentalVMOptions", // must precede the experimental G1 options
            "-XX:+UseG1GC", "-XX:G1NewSizePercent=20", "-XX:G1ReservePercent=20",
            "-XX:MaxGCPauseMillis=50", "-XX:G1HeapRegionSize=32M", "-XX:+ParallelRefProcEnabled",
        ],
        // Java 21 and 22 need the generational switch; 23 made it the default and 24 removed the option.
        JvmProfile::GenerationalZgc if java_major < 23 => &["-XX:+UseZGC", "-XX:+ZGenerational"],
        JvmProfile::GenerationalZgc => &["-XX:+UseZGC"],
    };
    heap.into_iter().chain(flags.iter().map(|f| f.to_string())).collect()
}

/// Graphics workload class used to pick video settings. Unlike `HardwareTier` it also looks at how
/// old the GPU is, without changing the RAM recommendation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphicsClass { Light, Standard, Heavy }
impl GraphicsClass {
    pub fn label(self) -> &'static str {
        match self { Self::Light => "Low-end (lightest)", Self::Standard => "Balanced", Self::Heavy => "High-performance" }
    }
}

/// Very old GPUs (roughly 2009-2013 entry cards) that cannot render modern Minecraft at long distances.
fn is_legacy_gpu(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["geforce 210", "geforce 310", "geforce 405", "geforce gt 2", "geforce gt 3", "geforce gt 4",
     "geforce gt 5", "geforce gt 6", "geforce gt 7", "geforce 8", "geforce 9", "intel(r) hd graphics 2", "intel(r) hd graphics 3"]
        .iter().any(|part| n.contains(part))
}

pub fn graphics_class(hw: &Hardware) -> GraphicsClass {
    if !hw.gpus.is_empty() && hw.gpus.iter().all(|g| is_legacy_gpu(g)) { return GraphicsClass::Light; }
    match hw.tier { HardwareTier::Low => GraphicsClass::Light, HardwareTier::Mid => GraphicsClass::Standard, HardwareTier::High => GraphicsClass::Heavy }
}

/// Video settings that reduce GPU/CPU work per frame. Render distance is the biggest lever.
/// maxFps, vsync and the resource pack list are deliberately left to the player.
pub fn fps_graphics_options(class: GraphicsClass) -> Vec<(&'static str, &'static str)> {
    let (render, simulation) = match class {
        GraphicsClass::Light => ("5", "5"),
        GraphicsClass::Standard => ("8", "6"),
        GraphicsClass::Heavy => ("12", "8"),
    };
    vec![
        ("renderDistance", render), ("simulationDistance", simulation), ("graphicsMode", "0"),
        ("particles", "2"), ("entityShadows", "false"), ("renderClouds", "\"false\""),
        ("biomeBlendRadius", "0"), ("ao", "false"),
    ]
}

/// What a brand new profile's options.txt gets: the graphics profile plus an uncapped frame rate.
pub fn first_launch_options(class: GraphicsClass) -> Vec<(&'static str, &'static str)> {
    let mut options = fps_graphics_options(class);
    options.extend([("maxFps", "260"), ("enableVsync", "false")]);
    options
}

/// Physical CPU cores, falling back to the thread count where they cannot be read.
pub fn physical_cores() -> usize {
    #[cfg(windows)]
    if let Some(cores) = crate::winsys::physical_cores() {
        return cores;
    }
    #[cfg(target_os = "linux")]
    if let Ok(text) = fs::read_to_string("/proc/cpuinfo") {
        let cores = cores_in_cpuinfo(&text);
        if cores > 0 { return cores; }
    }
    logical_cpu_threads()
}

/// Counts distinct (socket, core) pairs.
#[cfg(any(target_os = "linux", test))]
fn cores_in_cpuinfo(text: &str) -> usize {
    let mut socket = "";
    let mut seen = std::collections::HashSet::new();
    for line in text.lines() {
        if let Some((key, value)) = line.split_once(':') {
            match key.trim() {
                "physical id" => socket = value.trim(),
                "core id" => { seen.insert((socket, value.trim())); }
                _ => {}
            }
        }
    }
    seen.len()
}

pub fn logical_cpu_threads() -> usize {
    std::thread::available_parallelism().map(|count| count.get()).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memory_recommendation_respects_available_memory() {
        let roomy = MemoryInfo { total_bytes: 8 * GIB, available_bytes: 7 * GIB };
        let busy = MemoryInfo { total_bytes: 8 * GIB, available_bytes: 3 * GIB };
        let large = MemoryInfo { total_bytes: 32 * GIB, available_bytes: 24 * GIB };
        assert_eq!(recommended_ram_gb(roomy), 3);
        assert_eq!(recommended_ram_gb(busy), 2);
        assert_eq!(recommended_ram_gb(large), 6);
    }
    #[test]
    fn installed_ram_cutoffs_allow_for_hardware_reserved_memory() {
        assert_eq!(baseline_ram_gb(7.8), 3);
        assert_eq!(baseline_ram_gb(15.8), 4);
        assert_eq!(baseline_ram_gb(31.8), 6);
        assert_eq!(baseline_ram_gb(5.8), 2);
    }
    #[test]
    fn jvm_arguments_use_a_small_initial_heap() {
        let args = jvm_arguments(4);
        assert!(args.contains(&"-Xms512M".to_string()));
        assert!(args.contains(&"-Xmx4G".to_string()));
        assert!(args.contains(&"-XX:+UseG1GC".to_string()));
    }
    #[test]
    fn flag_sets_follow_the_java_version() {
        let has = |a: &[String], f: &str| a.iter().any(|x| x == f);
        for p in JvmProfile::ALL {
            for java in [8, 16, 17, 21, 22, 23, 25] {
                let a = build_jvm_args(p, 4, java);
                assert!(has(&a, "-Xms512M") && has(&a, "-Xmx4G"));
                let collectors = a.iter().filter(|x| *x == "-XX:+UseG1GC" || *x == "-XX:+UseZGC").count();
                assert_eq!(collectors, 1, "{:?} on {}", p, java);
                assert_eq!(has(&a, "-XX:+ZGenerational"),
                    p == JvmProfile::GenerationalZgc && (21..23).contains(&java));
            }
        }
        assert!(!zgc_available(17) && zgc_available(21));
        assert_eq!(build_jvm_args(JvmProfile::GenerationalZgc, 4, 17), build_jvm_args(JvmProfile::TunedG1, 4, 17));
        assert_eq!(build_jvm_args(JvmProfile::Conservative, 4, 8), jvm_arguments(4));
        assert!(has(&build_jvm_args(JvmProfile::TunedG1, 99, 21), "-Xmx8G"));
    }
    #[test]
    fn profile_keys_round_trip() {
        for p in JvmProfile::ALL { assert_eq!(JvmProfile::from_key(p.key()), Some(p)); }
        assert_eq!(JvmProfile::from_key("nonsense"), None);
    }
    #[test]
    fn hyperthreads_are_counted_once() {
        let one = |socket, core| format!("processor : 0\nphysical id : {}\ncore id : {}\n", socket, core);
        let text = [one(0, 0), one(0, 0), one(0, 1), one(1, 0)].concat();
        assert_eq!(cores_in_cpuinfo(&text), 3);
    }
    #[test]
    fn gpu_classification_handles_common_vendors() {
        assert!(is_discrete_gpu("NVIDIA GeForce GTX 1660"));
        assert!(is_discrete_gpu("AMD Radeon RX 6600"));
        assert!(is_discrete_gpu("Intel Arc A750"));
        assert!(!is_discrete_gpu("Intel UHD Graphics 620"));
    }
    #[test]
    fn hardware_tiers_are_stable() {
        let low = Hardware { memory: Some(MemoryInfo { total_bytes: 8*GIB, available_bytes: 6*GIB }),
            cpu_name: "test".into(), logical_threads: 2, gpus: vec![], tier: HardwareTier::Low };
        assert_eq!(low.recommended_ram_gb(), 2);
        let high = Hardware { memory: Some(MemoryInfo { total_bytes: 32*GIB, available_bytes: 24*GIB }),
            cpu_name: "test".into(), logical_threads: 16, gpus: vec!["NVIDIA GeForce RTX".into()], tier: HardwareTier::High };
        assert_eq!(high.recommended_ram_gb(), 6);
    }
    #[test]
    fn legacy_gpus_get_the_lightest_graphics_class() {
        assert!(is_legacy_gpu("NVIDIA GeForce 210"));
        assert!(!is_legacy_gpu("NVIDIA GeForce GTX 1660"));
        let hw = Hardware { memory: Some(MemoryInfo { total_bytes: 8*GIB, available_bytes: 6*GIB }),
            cpu_name: "test".into(), logical_threads: 4, gpus: vec!["NVIDIA GeForce 210".into()], tier: HardwareTier::Mid };
        assert_eq!(graphics_class(&hw), GraphicsClass::Light);
        assert_eq!(hw.recommended_ram_gb(), 3); // RAM recommendation is unchanged by GPU age
        let opts = fps_graphics_options(GraphicsClass::Light);
        assert!(opts.contains(&("renderDistance", "5")));
        assert!(!opts.iter().any(|(k, _)| *k == "maxFps" || *k == "enableVsync"));
    }
}
