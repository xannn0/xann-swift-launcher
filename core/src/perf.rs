//! Swift performance engine, mobile edition. Ported from swift_core::performance:
//! hardware tiers, JVM flag profiles, graphics classes and first-launch video options,
//! plus phone-specific heap sizing, renderer routing and render scale.
use crate::manifest::parse_mc_version;

// ------------------------------------------------------------------ hardware

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuVendor {
    Adreno,
    Mali,
    PowerVr,
    Other,
}
impl GpuVendor {
    pub fn from_renderer_string(s: &str) -> Self {
        let l = s.to_ascii_lowercase();
        if l.contains("adreno") {
            Self::Adreno
        } else if l.contains("mali") {
            Self::Mali
        } else if l.contains("powervr") {
            Self::PowerVr
        } else {
            Self::Other
        }
    }
    /// Roughly pre-2019 mid/low parts that cannot run modern Minecraft at long distances.
    pub fn is_legacy(renderer: &str) -> bool {
        let l = renderer.to_ascii_lowercase();
        ["adreno (tm) 3", "adreno (tm) 4", "adreno (tm) 505", "adreno (tm) 506", "adreno (tm) 508",
         "adreno (tm) 509", "adreno (tm) 510", "adreno (tm) 512", "mali-4", "mali-t", "mali-g31",
         "mali-g51", "mali-g52", "powervr"]
            .iter()
            .any(|p| l.contains(p))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardwareTier {
    Low,
    Mid,
    High,
}
impl HardwareTier {
    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "Entry-level",
            Self::Mid => "Balanced",
            Self::High => "High-performance",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Device {
    pub total_ram_mb: u32,
    pub available_ram_mb: u32,
    pub cpu_cores: u32,
    pub gpu: GpuVendor,
    /// Raw GL_RENDERER string, used for legacy-GPU detection.
    pub gpu_name: String,
    pub screen_w: u32,
    pub screen_h: u32,
    pub refresh_hz: u32,
}

impl Device {
    /// Phone tiers: RAM and core count decide; flagship Adreno gets High at lower RAM.
    pub fn tier(&self) -> HardwareTier {
        if self.total_ram_mb < 5500 || self.cpu_cores <= 4 {
            HardwareTier::Low
        } else if self.total_ram_mb >= 10_000 && self.cpu_cores >= 8 && self.gpu != GpuVendor::PowerVr {
            HardwareTier::High
        } else {
            HardwareTier::Mid
        }
    }
    pub fn graphics_class(&self) -> GraphicsClass {
        if GpuVendor::is_legacy(&self.gpu_name) {
            return GraphicsClass::Light;
        }
        match self.tier() {
            HardwareTier::Low => GraphicsClass::Light,
            HardwareTier::Mid => GraphicsClass::Standard,
            HardwareTier::High => GraphicsClass::Heavy,
        }
    }
}

// ------------------------------------------------------------------ memory

/// Heap tiers by total RAM. A phone needs far more headroom than a PC: the OS,
/// the GL translation layer and native allocations all live outside the Java heap.
pub fn baseline_heap_mb(total_ram_mb: u32) -> u32 {
    match total_ram_mb {
        0..=3071 => 1024,
        3072..=4607 => 1536,
        4608..=6655 => 2048,
        6656..=9727 => 3072,
        9728..=13311 => 4096,
        _ => 5120,
    }
}

/// Like swift_core::recommended_ram_gb: never exceed what is actually free, keep a reserve.
pub fn recommended_heap_mb(d: &Device, preset: Preset) -> u32 {
    let base = baseline_heap_mb(d.total_ram_mb);
    let scaled = match preset {
        Preset::Performance => base,
        Preset::Balanced => base * 9 / 10 / 128 * 128,
        Preset::Battery => (base * 3 / 4 / 128 * 128).max(768),
    };
    // Android kills background-heavy apps aggressively; keep ~1.2 GB for system + GL layer.
    let budget = d.available_ram_mb.saturating_sub(1200);
    if d.available_ram_mb == 0 {
        scaled
    } else {
        scaled.min(budget.max(768))
    }
}

// ------------------------------------------------------------------ JVM profiles

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JvmProfile {
    /// ParallelGC: lowest barrier overhead and memory use on small heaps. Mobile default.
    #[default]
    Mobile,
    /// Swift's conservative G1 set.
    Conservative,
    /// G1 with Mojang's young-generation sizing, for shorter pauses.
    TunedG1,
    /// Generational ZGC (Java 21+, needs spare cores).
    GenerationalZgc,
}
impl JvmProfile {
    pub const ALL: [JvmProfile; 4] = [Self::Mobile, Self::Conservative, Self::TunedG1, Self::GenerationalZgc];
    pub fn key(self) -> &'static str {
        match self {
            Self::Mobile => "mobile",
            Self::Conservative => "conservative",
            Self::TunedG1 => "tuned_g1",
            Self::GenerationalZgc => "generational_zgc",
        }
    }
    pub fn from_key(k: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == k)
    }
    /// ZGC falls back to tuned G1 on Java older than 21.
    pub fn effective(self, java_major: u32) -> Self {
        if self == Self::GenerationalZgc && java_major < 21 {
            Self::TunedG1
        } else {
            self
        }
    }
}

pub fn build_jvm_args(profile: JvmProfile, heap_mb: u32, cores: u32, java_major: u32) -> Vec<String> {
    let heap_mb = heap_mb.max(768);
    let common = |xms: u32| vec![format!("-Xms{xms}M"), format!("-Xmx{heap_mb}M")];
    let tail = [
        "-XX:-UsePerfData", "-Xshare:auto", "-Dfile.encoding=UTF-8",
        "-Djava.net.preferIPv4Stack=true", "-Dsun.stdout.encoding=UTF-8",
    ];
    let mut a;
    match profile.effective(java_major) {
        JvmProfile::Mobile => {
            a = common(heap_mb / 2);
            a.extend([
                format!("-Xmn{}M", (heap_mb / 3).max(256)),
                "-XX:+UseParallelGC".into(),
                format!("-XX:ParallelGCThreads={}", cores.clamp(2, 4)),
                "-XX:+DisableExplicitGC".into(),
                "-XX:ReservedCodeCacheSize=128M".into(),
                "-XX:CICompilerCount=2".into(),
            ]);
        }
        JvmProfile::Conservative => {
            a = common(512);
            a.extend(["-XX:+UseG1GC", "-XX:MaxGCPauseMillis=100", "-XX:+ParallelRefProcEnabled"].map(String::from));
        }
        JvmProfile::TunedG1 => {
            a = common(512);
            a.extend([
                "-XX:+UnlockExperimentalVMOptions", // must precede the experimental G1 options
                "-XX:+UseG1GC", "-XX:G1NewSizePercent=20", "-XX:G1ReservePercent=20",
                "-XX:MaxGCPauseMillis=50", "-XX:G1HeapRegionSize=16M", "-XX:+ParallelRefProcEnabled",
            ].map(String::from));
        }
        JvmProfile::GenerationalZgc => {
            a = common(heap_mb / 2);
            a.push("-XX:+UseZGC".into());
            // Java 21-22 need the switch; 23 made generational the default; 24 removed the option.
            if java_major < 23 {
                a.push("-XX:+ZGenerational".into());
            }
        }
    }
    a.extend(tail.map(String::from));
    a
}

// ------------------------------------------------------------------ graphics options

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphicsClass {
    Light,
    Standard,
    Heavy,
}
impl GraphicsClass {
    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "Low-end (lightest)",
            Self::Standard => "Balanced",
            Self::Heavy => "High-performance",
        }
    }
}

/// Video settings that cut per-frame work. Render distance is the biggest lever;
/// phones get lower values than the PC launcher.
pub fn fps_graphics_options(class: GraphicsClass) -> Vec<(&'static str, &'static str)> {
    let (render, simulation) = match class {
        GraphicsClass::Light => ("4", "5"),
        GraphicsClass::Standard => ("6", "5"),
        GraphicsClass::Heavy => ("7", "6"),
    };
    vec![
        ("renderDistance", render), ("simulationDistance", simulation), ("graphicsMode", "0"),
        ("particles", "2"), ("entityShadows", "false"), ("renderClouds", "\"false\""),
        ("biomeBlendRadius", "0"), ("ao", "false"),
    ]
}

/// A brand-new profile's options.txt: the graphics profile plus an uncapped frame rate.
pub fn first_launch_options(class: GraphicsClass) -> Vec<(&'static str, &'static str)> {
    let mut o = fps_graphics_options(class);
    o.extend([("maxFps", "260"), ("enableVsync", "false")]);
    o
}

// ------------------------------------------------------------------ renderer / scale

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Renderer {
    /// OpenGL 4.x on GLES; required for 1.21.5+ core shaders and on Mali.
    MobileGlues,
    /// Fast on older versions; cannot map buffers / compile 1.21.5+ shaders.
    Gl4es,
    /// Vulkan-backed path for Adreno when the user opts in.
    Zink,
}
impl Renderer {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::MobileGlues => "mobileglues",
            Self::Gl4es => "gl4es",
            Self::Zink => "zink",
        }
    }
}

pub fn choose_renderer(mc: &str, gpu: GpuVendor, prefer_vulkan: bool) -> Renderer {
    let modern = parse_mc_version(mc).map_or(true, |v| v >= (1, 21, 5));
    if modern || gpu == GpuVendor::Mali {
        return if prefer_vulkan && gpu == GpuVendor::Adreno { Renderer::Zink } else { Renderer::MobileGlues };
    }
    Renderer::Gl4es
}

/// Render scale by GPU/RAM tier, capped so the shorter panel side never renders above 1080px.
pub fn render_scale(d: &Device, preset: Preset) -> f32 {
    let tier: f32 = match (d.gpu, d.total_ram_mb) {
        (GpuVendor::Adreno, r) if r >= 10240 => 1.0,
        (GpuVendor::Adreno, r) if r >= 6144 => 0.85,
        (_, r) if r >= 8192 => 0.8,
        (_, r) if r >= 6144 => 0.7,
        (_, r) if r >= 4096 => 0.6,
        _ => 0.5,
    };
    let mul = match preset {
        Preset::Performance => 0.9,
        Preset::Balanced => 1.0,
        Preset::Battery => 0.8,
    };
    let short = d.screen_w.min(d.screen_h).max(1) as f32;
    let cap = (1080.0 / short).min(1.0);
    (tier * mul).min(cap).clamp(0.4, 1.0)
}

// ------------------------------------------------------------------ one-call tuning

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    Performance,
    Balanced,
    Battery,
}

#[derive(Debug, Clone)]
pub struct Tuning {
    pub heap_mb: u32,
    pub jvm_flags: Vec<String>,
    pub render_scale: f32,
    pub renderer: Renderer,
    pub sodium_threads: u32,
    pub max_fps: u32,
    pub vsync: bool,
    pub sustained_performance: bool,
    pub tier: HardwareTier,
    pub graphics: GraphicsClass,
}

pub fn tune(mc: &str, d: &Device, preset: Preset, profile: JvmProfile, java_major: u32, prefer_vulkan: bool) -> Tuning {
    let heap = recommended_heap_mb(d, preset);
    Tuning {
        heap_mb: heap,
        jvm_flags: build_jvm_args(profile, heap, d.cpu_cores, java_major),
        render_scale: render_scale(d, preset),
        renderer: choose_renderer(mc, d.gpu, prefer_vulkan),
        // 3 meshing threads starve the render thread on phones.
        sodium_threads: d.cpu_cores.saturating_sub(2).clamp(1, 2),
        max_fps: if preset == Preset::Battery { d.refresh_hz.max(60) } else { 260 },
        vsync: preset == Preset::Battery,
        // Sustained mode trades peak clocks for steady ones; only for Battery.
        sustained_performance: preset == Preset::Battery,
        tier: d.tier(),
        graphics: d.graphics_class(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dev(ram: u32, gpu: GpuVendor, name: &str) -> Device {
        Device { total_ram_mb: ram, available_ram_mb: ram * 6 / 10, cpu_cores: 8, gpu,
                 gpu_name: name.into(), screen_w: 2400, screen_h: 1080, refresh_hz: 120 }
    }
    #[test]
    fn heap_follows_tier_and_free_memory() {
        let roomy = dev(8192, GpuVendor::Adreno, "Adreno (TM) 740");
        assert_eq!(recommended_heap_mb(&roomy, Preset::Performance), 3072);
        let mut busy = roomy.clone();
        busy.available_ram_mb = 2500;
        assert_eq!(recommended_heap_mb(&busy, Preset::Performance), 1300);
        busy.available_ram_mb = 900; // never below the playable floor
        assert_eq!(recommended_heap_mb(&busy, Preset::Performance), 768);
        assert!(recommended_heap_mb(&roomy, Preset::Battery) < 3072);
    }
    #[test]
    fn tiers_and_graphics_class() {
        assert_eq!(dev(12288, GpuVendor::Adreno, "Adreno (TM) 750").tier(), HardwareTier::High);
        assert_eq!(dev(8192, GpuVendor::Adreno, "Adreno (TM) 730").tier(), HardwareTier::Mid);
        assert_eq!(dev(4096, GpuVendor::Mali, "Mali-G52").tier(), HardwareTier::Low);
        assert_eq!(dev(8192, GpuVendor::Mali, "Mali-G52 MC2").graphics_class(), GraphicsClass::Light);
        assert_eq!(dev(12288, GpuVendor::Adreno, "Adreno (TM) 750").graphics_class(), GraphicsClass::Heavy);
    }
    #[test]
    fn flag_sets_follow_the_java_version() {
        let has = |a: &[String], f: &str| a.iter().any(|x| x == f);
        for p in JvmProfile::ALL {
            for java in [8, 17, 21, 22, 23, 25] {
                let a = build_jvm_args(p, 3072, 8, java);
                assert!(a.iter().any(|x| x.starts_with("-Xmx3072M")));
                let gcs = a.iter().filter(|x| ["-XX:+UseG1GC", "-XX:+UseZGC", "-XX:+UseParallelGC"].contains(&x.as_str())).count();
                assert_eq!(gcs, 1, "{p:?} java {java}");
                assert_eq!(has(&a, "-XX:+ZGenerational"), p == JvmProfile::GenerationalZgc && (21..23).contains(&java));
            }
        }
        assert_eq!(build_jvm_args(JvmProfile::GenerationalZgc, 3072, 8, 17), build_jvm_args(JvmProfile::TunedG1, 3072, 8, 17));
        let t = build_jvm_args(JvmProfile::TunedG1, 3072, 8, 21);
        let unlock = t.iter().position(|x| x == "-XX:+UnlockExperimentalVMOptions").unwrap();
        let g1 = t.iter().position(|x| x == "-XX:G1NewSizePercent=20").unwrap();
        assert!(unlock < g1);
    }
    #[test]
    fn profile_keys_round_trip() {
        for p in JvmProfile::ALL { assert_eq!(JvmProfile::from_key(p.key()), Some(p)); }
        assert_eq!(JvmProfile::from_key("nonsense"), None);
    }
    #[test]
    fn renderer_routing() {
        assert_eq!(choose_renderer("1.21.1", GpuVendor::Adreno, false), Renderer::Gl4es);
        assert_eq!(choose_renderer("1.21.5", GpuVendor::Adreno, false), Renderer::MobileGlues);
        assert_eq!(choose_renderer("26.3", GpuVendor::Adreno, false), Renderer::MobileGlues);
        assert_eq!(choose_renderer("1.21.1", GpuVendor::Mali, false), Renderer::MobileGlues);
        assert_eq!(choose_renderer("1.21.1", GpuVendor::Adreno, true), Renderer::Gl4es);
        assert_eq!(choose_renderer("1.21.8", GpuVendor::Adreno, true), Renderer::Zink);
    }
    #[test]
    fn scale_capped_by_panel() {
        let mut d = dev(16384, GpuVendor::Adreno, "Adreno (TM) 750");
        assert!(render_scale(&d, Preset::Balanced) <= 1.0);
        d.screen_w = 3200;
        d.screen_h = 1440;
        assert!(render_scale(&d, Preset::Balanced) <= 0.75 + 1e-3);
    }
    #[test]
    fn first_launch_leaves_fps_to_swift_but_not_to_fps_profile() {
        let f = fps_graphics_options(GraphicsClass::Light);
        assert!(f.contains(&("renderDistance", "4")));
        assert!(!f.iter().any(|(k, _)| *k == "maxFps" || *k == "enableVsync"));
        let o = first_launch_options(GraphicsClass::Standard);
        assert!(o.contains(&("maxFps", "260")) && o.contains(&("enableVsync", "false")));
    }
    #[test]
    fn sodium_cap() {
        let d = dev(8192, GpuVendor::Adreno, "Adreno (TM) 730");
        let t = tune("1.21.1", &d, Preset::Performance, JvmProfile::Mobile, 21, false);
        assert_eq!(t.sodium_threads, 2);
        assert!(!t.vsync && t.max_fps == 260);
    }
}
