//! Swift Launcher - window app. Same engine as `swift-launcher-cli`.
#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

use eframe::egui::{self, Color32, RichText};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use swift_core::auth::{self, MicrosoftAccount};
use swift_core::benchmark;
use swift_core::game_watch::{self, AfterLaunch, RunningGame};
use swift_core::mods::{self, Extra, ModHit};
use swift_core::settings::{self, Settings};
use swift_core::update::{self, Release, Source, Staged};
use swift_core::*;

mod design;
mod glass_gl;

const ACCENT: Color32 = Color32::from_rgb(112, 78, 236);
const WARN: Color32 = Color32::from_rgb(245, 190, 96);
const BAD: Color32 = Color32::from_rgb(242, 96, 124);
const MUTED: Color32 = Color32::from_rgb(197, 191, 222);
const TEXT: Color32 = Color32::from_rgb(247, 244, 255);
const BG: Color32 = Color32::from_rgb(23, 21, 34);
const SURFACE: Color32 = Color32::from_rgb(34, 31, 50);
const BORDER: Color32 = Color32::from_rgb(69, 54, 105);
const INK: Color32 = Color32::from_rgb(20, 13, 39);

enum Msg {
    Versions(Res<Vec<String>>),
    Log(String),
    Progress(f32),
    Finished { what: Task, result: Res<()> },
    Launched(Res<Child>),
    GameExited { id: u64, result: Res<()> },
    BenchmarkStatus(String),
    BenchmarkDone(Res<benchmark::Report>),
    Checked(Res<Option<Release>>),
    DownloadProgress(u64, u64),
    Staged(Res<Staged>),
    ModHits { reset: bool, game: String, result: Res<(Vec<ModHit>, u32)> },
    ModDone { result: Res<Option<Extra>> },
    ModActivity(String),
    ModIcon { slug: String, bytes: Option<Vec<u8>> },
    ResourceHits { reset: bool, game: String, result: Res<(Vec<resource_packs::ResourcePack>, u32)> },
    ResourceDone { result: Res<Option<resource_packs::InstalledPack>> },
    ResourceActivity(String),
    ModpackHits { reset: bool, game: String, result: Res<(Vec<modpacks::ModpackHit>, u32)> },
    ModpackDone { result: Res<modpacks::InstalledModpack> },
    ModpackActivity(String),
    ModpackRemoved { slug: String, result: Res<()> },
    MicrosoftLogin(Res<MicrosoftAccount>),
    /// Result of silently signing in with the login saved by an earlier session; None = nothing saved.
    MicrosoftRestored(Option<Res<MicrosoftAccount>>),
}

#[derive(Clone, Copy, PartialEq)]
enum Task {
    Install,
    Remove,
    Launch,
    Benchmark,
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Home,
    Profiles,
    Mods,
    Performance,
    Settings,
    About,
}

#[derive(Clone, Copy, PartialEq)]
enum DownloadTab { Mods, ResourcePacks, Shaders, DataPacks, Modpacks }

enum Versions {
    Loading,
    Ready(Vec<String>),
    Failed(String),
}

/// Where the launcher itself is in the update process.
enum Upd {
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading { done: u64, total: u64 },
    Ready(Staged),
}

struct Notice {
    good: bool,
    text: String,
}

#[derive(PartialEq)]
enum UpdAction {
    None,
    Check,
    Download,
    Restart,
}

struct ModChoice {
    slug: &'static str,
    label: &'static str,
    about: &'static str,
    on: bool,
}

struct App {
    page: Page,
    mc_dir: PathBuf,
    versions: Versions,
    selected: String,
    offline_username: String,
    microsoft_account: Option<MicrosoftAccount>,
    auth_busy: bool,
    /// True while the saved Microsoft login is being restored in the background.
    auth_restoring: bool,
    auth_error: Option<String>,
    profiles_open: bool,
    art: Option<egui::TextureHandle>,
    ram: u32,
    recommended_ram: u32,
    memory: Option<performance::MemoryInfo>,
    hardware: performance::Hardware,
    mods: Vec<ModChoice>,
    busy: Option<Task>,
    game: Option<RunningGame>,
    /// Numbers each launch so a late exit message from an earlier game is ignored.
    game_id: u64,
    minimized_for_game: bool,
    /// Set while a benchmark runs: the cancel flag and its thread.
    bench: Option<(Arc<AtomicBool>, thread::JoinHandle<()>)>,
    bench_world: Option<String>,
    bench_note: Option<(bool, String)>,
    presentmon_input: String,
    progress: f32,
    /// Eased version of `progress` that the install bar actually draws.
    bar: swift_core::progress::Smooth,
    /// Whether the hero texture was built for Lite.
    art_lite: bool,
    frame_stats: Option<swift_core::uimode::FrameStats>,
    log: Vec<String>,
    last_error: Option<String>,
    fps_profile_note: Option<(bool, String)>,
    status: Option<Status>,
    confirm_remove: bool,
    confirm_stop: bool,
    confirm_pack_remove: Option<String>,
    // mod browser
    mod_query: String,
    show_installed_only: bool,
    mod_hits: Vec<ModHit>,
    mod_total: u32,
    mod_game: String,
    mod_loading: bool,
    mod_error: Option<String>,
    mod_busy: Option<String>,
    mod_activity: Option<String>,
    mod_icons: HashMap<String, egui::TextureHandle>,
    mod_icon_loading: HashSet<String>,
    extras: Vec<Extra>,
    /// Every .jar in the selected profile's mods folder.
    mod_jars: Vec<String>,
    /// When the working set was last trimmed (egui time), and which one-off trims have happened.
    last_trim: f64,
    trimmed_startup: bool,
    trimmed_for_game: bool,
    low_priority: bool,
    last_memory_check: f64,
    last_free: f64,
    download_tab: DownloadTab,
    resource_query: String,
    resource_hits: Vec<resource_packs::ResourcePack>,
    resource_total: u32,
    resource_game: String,
    resource_loading: bool,
    resource_error: Option<String>,
    resource_busy: Option<String>,
    resource_activity: Option<String>,
    resource_installed: Vec<resource_packs::InstalledPack>,
    modpack_query: String,
    modpack_hits: Vec<modpacks::ModpackHit>,
    modpack_total: u32,
    modpack_game: String,
    modpack_loading: bool,
    modpack_error: Option<String>,
    modpack_busy: Option<String>,
    modpack_activity: Option<String>,
    modpack_installed: Vec<modpacks::InstalledModpack>,
    // updates
    settings: Settings,
    upd: Upd,
    latest: Option<Release>,
    upd_error: Option<String>,
    can_update: Result<(), String>,
    notice: Option<Notice>,
    sized: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    ctx: egui::Context,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_style(&cc.egui_ctx);
        design::install_fonts(&cc.egui_ctx);
        let settings = settings::load();
        cc.egui_ctx.set_zoom_factor(settings.ui_scale);
        let (tx, rx) = channel();
        let mc_dir = minecraft_dir();
        let hardware = performance::detect_hardware();
        let memory = hardware.memory;
        let recommended_ram = if settings.tier_tuning { hardware.recommended_ram_gb() }
            else { memory.map(performance::recommended_ram_gb).unwrap_or_else(|| recommended_ram_gb(total_ram_gb())) };

        // What happened to the last update attempt?
        let args: Vec<String> = std::env::args().collect();
        let flags = update::startup_notice(&args);
        let notice = if let Some(why) = update::take_last_error() {
            Some(Notice { good: false, text: why })
        } else if flags.rolled_back {
            Some(Notice { good: false, text: "The update could not be installed, so your previous version was kept.".into() })
        } else {
            flags.updated_from.map(|from| Notice {
                good: true,
                text: format!("Updated to version {} (from {}). Your profiles and worlds were not touched.", APP_VERSION, from),
            })
        };
        thread::spawn(update::cleanup_stale);

        let mut app = App {
            page: Page::Home,
            status: installed_status(&mc_dir),
            mc_dir,
            versions: Versions::Loading,
            selected: String::new(),
            offline_username: settings.player_name.clone(),
            microsoft_account: None,
            auth_busy: false,
            auth_restoring: false,
            auth_error: None,
            profiles_open: false,
            art: None,
            ram: settings.ram_gb.unwrap_or(recommended_ram),
            recommended_ram,
            memory,
            hardware,
            mods: MODS.iter().map(|m| ModChoice { slug: m.0, label: m.1, about: m.2, on: settings.culling_extras || !CULLING_EXTRAS.contains(&m.0) }).collect(),
            busy: None,
            game: None,
            game_id: 0,
            minimized_for_game: false,
            bench: None,
            bench_world: None,
            bench_note: None,
            presentmon_input: settings.presentmon_path.clone().unwrap_or_default(),
            progress: 0.0,
            bar: Default::default(),
            art_lite: false,
            frame_stats: std::env::var_os("SWIFT_UI_STATS").map(|_| Default::default()),
            log: Vec::new(),
            last_error: None,
            fps_profile_note: None,
            confirm_remove: false,
            confirm_stop: false,
            confirm_pack_remove: None,
            mod_query: String::new(),
            show_installed_only: false,
            mod_hits: Vec::new(),
            mod_total: 0,
            mod_game: String::new(),
            mod_loading: false,
            mod_error: None,
            mod_busy: None,
            mod_activity: None,
            mod_icons: HashMap::new(),
            mod_icon_loading: HashSet::new(),
            extras: Vec::new(),
            mod_jars: Vec::new(),
            last_trim: -1000.0,
            trimmed_startup: false,
            trimmed_for_game: false,
            low_priority: false,
            last_memory_check: -1000.0,
            last_free: -1000.0,
            download_tab: DownloadTab::Mods,
            resource_query: String::new(),
            resource_hits: Vec::new(),
            resource_total: 0,
            resource_game: String::new(),
            resource_loading: false,
            resource_error: None,
            resource_busy: None,
            resource_activity: None,
            resource_installed: Vec::new(),
            modpack_query: String::new(),
            modpack_hits: Vec::new(),
            modpack_total: 0,
            modpack_game: String::new(),
            modpack_loading: false,
            modpack_error: None,
            modpack_busy: None,
            modpack_activity: None,
            modpack_installed: Vec::new(),
            can_update: update::self_exe().and_then(|p| update::check_writable(&p)),
            upd: Upd::Idle,
            latest: None,
            upd_error: None,
            notice,
            sized: false,
            settings,
            tx,
            rx,
            ctx: cc.egui_ctx.clone(),
        };
        app.refresh_mods();
        app.modpack_installed = modpacks::list_installed(&app.mc_dir);
        app.resource_installed = resource_packs::list_installed(&app.profile_dir());
        app.load_versions();
        app.restore_microsoft_login();
        if app.settings.check_on_startup {
            app.start_check();
        }
        app
    }

    // ---------------------------------------------------------------- game setup

    fn launcher_found(&self) -> bool {
        // Swift installs and launches Minecraft independently of the official launcher.
        true
    }

    fn load_versions(&mut self) {
        self.versions = Versions::Loading;
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        thread::spawn(move || {
            let r = supported_versions(&Net::new(), &Config::from_env());
            let _ = tx.send(Msg::Versions(r));
            ctx.request_repaint();
        });
    }

    /// The Minecraft version mods are matched against: what Swift has installed, else the chosen one.
    fn target_game(&self) -> String {
        if let Some(p) = self.active_pack() { return p.minecraft_version; }
        self.status.as_ref().map(|s| s.game_version.clone()).unwrap_or_else(|| self.selected.clone())
    }

    /// Re-reads the installed mods of the selected profile (its own manifest and mods folder).
    /// Keeps the launcher's memory small: once after start-up, a few seconds after Minecraft starts
    /// (the game needs the RAM more), and every 30 s while the window is in the background.
    fn trim_memory(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let hidden = ctx.input(|i| !i.focused || i.viewport().minimized.unwrap_or(false));
        let playing = self.game.is_some() || self.bench.is_some();
        if !playing { self.trimmed_for_game = false; }
        // Give the game and other programs the CPU first while Minecraft runs or the window is in the background.
        // Automatic RAM clean-up: when the computer is nearly out of memory, free everything the launcher can.
        if self.settings.auto_free_ram && now - self.last_memory_check >= 5.0 {
            self.last_memory_check = now;
            if let Some((used, free_mb)) = swift_core::winsys::memory_load() {
                if swift_core::winsys::memory_is_tight(used, free_mb) && now - self.last_free >= 60.0 {
                    self.last_free = now;
                    self.free_launcher_memory();
                }
            }
        }
        if (playing || hidden) != self.low_priority {
            self.low_priority = playing || hidden;
            swift_core::winsys::set_background_priority(self.low_priority);
        }
        let due = (!self.trimmed_startup && now > 6.0)
            || (playing && !self.trimmed_for_game && now - self.last_trim > 4.0)
            || (hidden && now - self.last_trim > 30.0);
        if due {
            swift_core::winsys::trim_working_set();
            self.last_trim = now;
            self.trimmed_startup = true;
            if playing { self.trimmed_for_game = true; }
        } else if !self.trimmed_startup || (playing && !self.trimmed_for_game) {
            ctx.request_repaint_after(std::time::Duration::from_secs(2));
        } else if hidden {
            ctx.request_repaint_after(std::time::Duration::from_secs(30));
        }
    }

    /// Drops everything the launcher can reload later and hands the freed pages back to Windows.
    /// This only frees the launcher's own memory; it never touches Minecraft or other programs.
    fn free_launcher_memory(&mut self) {
        self.mod_icons.clear();
        self.mod_hits.clear();
        self.mod_game.clear();
        if self.log.len() > 40 {
            let cut = self.log.len() - 40;
            self.log.drain(..cut);
        }
        self.ctx.forget_all_images();
        swift_core::winsys::trim_working_set();
        self.last_trim = self.ctx.input(|i| i.time);
        self.ctx.request_repaint();
    }

    /// Appends to the install log, keeping only the most recent lines.
    fn push_log(&mut self, line: String) {
        self.log.push(line);
        if self.log.len() > 400 {
            self.log.drain(..100);
        }
    }

    fn refresh_mods(&mut self) {
        let dir = self.profile_dir();
        self.extras = mods::list_extras(&dir);
        self.mod_jars = mods::list_jars(&dir);
    }

    /// The mod loader of the selected profile: a modpack brings its own, Swift is always Fabric.
    fn profile_loader(&self) -> String {
        self.active_pack().map(|p| p.loader).unwrap_or_else(|| "fabric".to_string())
    }

    fn ensure_mod_icons(&mut self) {
        let mut wanted: Vec<(String, String)> = self.mod_hits.iter().map(|h| (h.slug.clone(), h.icon_url.clone())).collect();
        wanted.extend(self.extras.iter().map(|e| (e.slug.clone(), String::new())));
        self.load_icons(wanted);
    }

    /// Fetches missing project icons in the background. An empty address is looked up by slug.
    fn load_icons(&mut self, wanted: Vec<(String, String)>) {
        for (slug, url) in wanted {
            // A slug stays in `mod_icon_loading` after a failure, so it is not requested every frame.
            if self.mod_icons.contains_key(&slug) || !self.mod_icon_loading.insert(slug.clone()) {
                continue;
            }
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            thread::spawn(move || {
                let net = Net::new();
                let url = if url.is_empty() {
                    mods::project_icon_url(&net, &Config::from_env(), &slug).unwrap_or_default()
                } else {
                    url
                };
                let bytes = mods::fetch_icon(&net, &url).ok().flatten();
                let _ = tx.send(Msg::ModIcon { slug, bytes });
                ctx.request_repaint();
            });
        }
    }

    fn start_mod_search(&mut self, reset: bool) {
        let game = self.target_game();
        if game.is_empty() || self.mod_loading {
            return;
        }
        self.mod_loading = true;
        self.mod_error = None;
        let offset = if reset { 0 } else { self.mod_hits.len() as u32 };
        let query = self.mod_query.clone();
        let loader = self.profile_loader();
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let result = mods::search(&Net::new(), &Config::from_env(), &query, &game, &loader, offset);
            let _ = tx.send(Msg::ModHits { reset, game, result });
            ctx.request_repaint();
        });
    }

    /// Runs the first search when the Mods page is opened, and again if the version changed.
    fn ensure_mods(&mut self) {
        let game = self.target_game();
        if !game.is_empty() && game != self.mod_game && !self.mod_loading {
            self.start_mod_search(true);
        }
    }

    fn start_mod_install(&mut self, hit_slug: String, title: String) {
        let game = self.target_game();
        if self.mod_busy.is_some() || game.is_empty() {
            return;
        }
        self.mod_busy = Some(hit_slug.clone());
        self.mod_activity = Some(format!("Preparing {} for Minecraft {}...", title, game));
        self.mod_error = None;
        let dir = self.profile_dir();
        let loader = self.profile_loader();
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let (log_tx, log_ctx) = (tx.clone(), ctx.clone());
            let log = move |message: &str| {
                let _ = log_tx.send(Msg::ModActivity(message.to_string()));
                log_ctx.request_repaint();
            };
            let result = mods::install_extra(&Net::new(), &Config::from_env(), &dir, &game, &loader, &hit_slug, &title, &log).map(Some);
            let _ = tx.send(Msg::ModDone { result });
            ctx.request_repaint();
        });
    }

    fn start_mod_remove(&mut self, slug: String) {
        if self.mod_busy.is_some() {
            return;
        }
        self.mod_busy = Some(slug.clone());
        let dir = self.profile_dir();
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let result = mods::remove_extra(&dir, &slug, &|_| {}).map(|_| None);
            let _ = tx.send(Msg::ModDone { result });
            ctx.request_repaint();
        });
    }

    /// Refreshes live memory data. Automatic mode follows the current available RAM.
    fn refresh_performance(&mut self) {
        self.hardware = performance::detect_hardware();
        self.memory = self.hardware.memory;
        self.recommended_ram = if self.settings.tier_tuning { self.hardware.recommended_ram_gb() }
            else { self.memory.map(performance::recommended_ram_gb).unwrap_or_else(|| recommended_ram_gb(total_ram_gb())) };
        if self.settings.ram_gb.is_none() {
            self.ram = self.recommended_ram;
        }
    }

    fn start_install(&mut self) {
        self.refresh_performance();
        let version = self.selected.clone();
        if version.is_empty() || self.busy.is_some() {
            return;
        }
        let mut opt = Options::new(self.mc_dir.clone());
        opt.version = Some(version);
        opt.ram = Some(self.ram);
        self.remember_choices();
        opt.video_options = self.settings.first_launch_video;
        opt.mods = self.mods.iter().filter(|m| m.on).map(|m| m.slug.to_string()).collect();
        self.settings.active_pack = None;
        let _ = settings::save(&self.settings);
        self.begin(Task::Install);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let (t1, c1) = (tx.clone(), ctx.clone());
            let log = move |m: &str| {
                let _ = t1.send(Msg::Log(m.to_string()));
                c1.request_repaint();
            };
            let (t2, c2) = (tx.clone(), ctx.clone());
            let progress = move |p: f32| {
                let _ = t2.send(Msg::Progress(p));
                c2.request_repaint();
            };
            let result = install(&Net::new(), &Config::from_env(), &opt, &log, &progress);
            let _ = tx.send(Msg::Finished { what: Task::Install, result });
            ctx.request_repaint();
        });
    }

    fn pack_key(pack: &modpacks::InstalledModpack) -> String {
        format!("{}-{}", pack.slug, pack.minecraft_version)
    }

    /// The modpack profile that is selected, if the selection is a modpack that still exists.
    fn active_pack(&self) -> Option<modpacks::InstalledModpack> {
        let key = self.settings.active_pack.as_deref()?;
        self.modpack_installed.iter().find(|p| Self::pack_key(p) == key).cloned()
    }

    /// The folder of the selected profile: worlds, resource packs and logs live here.
    fn profile_dir(&self) -> PathBuf {
        match self.active_pack() {
            Some(p) => self.mc_dir.join("instances").join(format!("{}-{}", p.slug, p.minecraft_version.replace('.', "-"))),
            None => game_dir(&self.mc_dir),
        }
    }

    /// The Java version the selected profile runs on (21 before anything is installed).
    fn profile_java(&self) -> u32 {
        self.active_pack().map(|p| p.java_major)
            .or_else(|| self.status.as_ref().map(|s| s.java_major_version))
            .unwrap_or(21)
    }

    fn profile_game(&self) -> String {
        self.active_pack().map(|p| p.minecraft_version).unwrap_or_else(|| self.target_game())
    }

    /// Switching is blocked while something is running or writing into a profile.
    fn can_switch(&self) -> bool {
        self.busy.is_none() && self.game.is_none() && self.mod_busy.is_none()
            && self.resource_busy.is_none() && self.modpack_busy.is_none()
    }

    fn select_pack(&mut self, key: Option<String>) {
        self.settings.active_pack = key;
        if let Err(e) = settings::save(&self.settings) {
            self.push_log(format!("Could not save your settings: {}", e));
        }
        self.reload_profile();
    }

    fn select_swift(&mut self, folder: &str) {
        if let Err(e) = select_swift_profile(&self.mc_dir, folder) {
            self.last_error = Some(e);
            return;
        }
        self.select_pack(None);
    }

    fn reload_profile(&mut self) {
        self.status = installed_status(&self.mc_dir);
        if let Some(s) = &self.status {
            self.selected = s.game_version.clone();
        }
        self.refresh_mods();
        self.resource_installed = resource_packs::list_installed(&self.profile_dir());
        self.resource_hits.clear();
        self.resource_game.clear();
        self.mod_hits.clear();
        self.mod_game.clear();
        self.progress = 0.0;
        self.bar.reset();
        self.last_error = None;
        self.confirm_remove = false;
    }

    /// Signs back in with the login remembered from the last session, without opening the browser.
    fn restore_microsoft_login(&mut self) {
        self.auth_restoring = true;
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let _ = tx.send(Msg::MicrosoftRestored(auth::restore_session()));
            ctx.request_repaint();
        });
    }

    /// Signs out and deletes the remembered login so the next launch asks again.
    fn sign_out_microsoft(&mut self) {
        auth::forget_session();
        self.microsoft_account = None;
        self.auth_error = None;
    }

    fn start_microsoft_login(&mut self) {
        if self.auth_busy || self.auth_restoring || self.microsoft_account.is_some() { return; }
        self.auth_busy = true;
        self.auth_error = None;
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let result = auth::sign_in();
            let _ = tx.send(Msg::MicrosoftLogin(result));
            ctx.request_repaint();
        });
    }

    fn start_launch(&mut self) {
        self.refresh_performance();
        if let Some(pack) = self.active_pack() {
            self.start_modpack_launch(pack);
            return;
        }
        if self.busy.is_some() || self.status.is_none() {
            return;
        }
        let username = self.offline_username.clone();
        let account = self.microsoft_account.clone();
        let ram = self.ram;
        self.remember_choices();
        let mut tuning = Tuning::from_settings(&self.settings, ram);
        if self.settings.first_launch_video {
            tuning.first_launch_video = Some(performance::graphics_class(&self.hardware));
        }
        if let Some(status) = &self.status {
            let machine = benchmark::Machine::detect(&self.hardware, status.java_major_version, &status.game_version);
            tuning.jvm = benchmark::profile_for_launch(self.settings.use_benchmarked, tuning.jvm, &benchmark::results_path(), &machine);
        }
        let dir = self.mc_dir.clone();
        self.begin(Task::Launch);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let result = match account {
                Some(account) => launch_microsoft(&dir, &account.username, &account.uuid, &account.access_token, &tuning),
                None => launch_offline(&dir, &username, &tuning),
            };
            let _ = tx.send(Msg::Launched(result));
            ctx.request_repaint();
        });
    }

    /// Keeps the player name and memory choice for the next time the launcher opens.
    fn remember_choices(&mut self) {
        self.settings.player_name = self.offline_username.clone();
        // An untouched slider keeps following the recommendation.
        self.settings.ram_gb = (self.ram != self.recommended_ram).then_some(self.ram);
        if let Err(e) = settings::save(&self.settings) {
            self.push_log(format!("Could not save your settings: {}", e));
        }
    }

    fn stop_game(&mut self) {
        self.confirm_stop = false;
        if let Some(game) = self.game.take() {
            match game.stop() {
                Ok(()) => self.push_log("Minecraft stopped.".into()),
                Err(e) => { self.last_error = Some(e); self.game = Some(game); }
            }
        }
    }

    /// Watches a freshly started game and applies the "after Minecraft starts" choice.
    fn game_started(&mut self, child: Child) {
        self.game_id += 1;
        let id = self.game_id;
        self.mod_icons.clear(); // pictures reload when needed; Minecraft can use the memory now
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        self.game = Some(RunningGame::watch(child, move |result| {
            let _ = tx.send(Msg::GameExited { id, result });
            ctx.request_repaint();
        }));
        match game_watch::action_after_launch(self.settings.after_launch, true) {
            AfterLaunch::KeepOpen => {}
            AfterLaunch::Minimize => {
                self.minimized_for_game = true;
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
            AfterLaunch::Close => self.ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }

    fn game_ended(&mut self) {
        self.game = None;
        self.confirm_stop = false;
        if std::mem::take(&mut self.minimized_for_game) {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

    fn start_benchmark(&mut self) {
        if self.busy.is_some() || self.game.is_some() || self.active_pack().is_some() {
            return;
        }
        self.remember_choices();
        let request = benchmark::Request {
            mc_dir: self.mc_dir.clone(),
            world: self.bench_world.clone(),
            presentmon: self.settings.presentmon_path.as_ref().map(PathBuf::from),
            capture_seconds: benchmark::DEFAULT_CAPTURE_SECONDS,
            username: self.offline_username.clone(),
            tuning: Tuning::from_settings(&self.settings, self.ram),
        };
        self.begin(Task::Benchmark);
        self.bench_note = Some((true, "Starting...".into()));
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let worker = thread::spawn(move || {
            let (t, c) = (tx.clone(), ctx.clone());
            let status = move |m: &str| {
                let _ = t.send(Msg::BenchmarkStatus(m.to_string()));
                c.request_repaint();
            };
            let result = benchmark::run(&request, &flag, &status);
            let _ = tx.send(Msg::BenchmarkDone(result));
            ctx.request_repaint();
        });
        self.bench = Some((cancel, worker));
    }

    fn cancel_benchmark(&mut self) {
        if let Some((cancel, _)) = &self.bench {
            cancel.store(true, Ordering::SeqCst);
            self.bench_note = Some((true, "Cancelling...".into()));
        }
    }

    fn start_remove(&mut self) {
        if self.busy.is_some() {
            return;
        }
        self.begin(Task::Remove);
        let (tx, ctx, dir) = (self.tx.clone(), self.ctx.clone(), self.mc_dir.clone());
        thread::spawn(move || {
            let (t1, c1) = (tx.clone(), ctx.clone());
            let log = move |m: &str| {
                let _ = t1.send(Msg::Log(m.to_string()));
                c1.request_repaint();
            };
            let result = uninstall(&dir, &log);
            let _ = tx.send(Msg::Finished { what: Task::Remove, result });
            ctx.request_repaint();
        });
    }

    fn begin(&mut self, task: Task) {
        self.busy = Some(task);
        self.progress = 0.0;
        self.bar.reset();
        self.log.clear();
        self.last_error = None;
        self.confirm_remove = false;
    }

    // ---------------------------------------------------------------- updates

    fn start_check(&mut self) {
        if matches!(self.upd, Upd::Checking | Upd::Downloading { .. }) {
            return;
        }
        self.upd = Upd::Checking;
        self.latest = None;
        self.upd_error = None;
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let r = update::fetch_latest(&update::http_agent(), &Source::official());
            let _ = tx.send(Msg::Checked(r));
            ctx.request_repaint();
        });
    }

    fn start_download(&mut self) {
        let Some(rel) = self.latest.clone() else { return };
        if !matches!(self.upd, Upd::Available) || self.can_update.is_err() {
            return;
        }
        self.upd = Upd::Downloading { done: 0, total: 0 };
        self.upd_error = None;
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let (t, c) = (tx.clone(), ctx.clone());
            let r = update::stage_update(&update::http_agent(), &Source::official(), &rel, &update::updates_dir(), &move |d, total| {
                let _ = t.send(Msg::DownloadProgress(d, total));
                c.request_repaint();
            });
            let _ = tx.send(Msg::Staged(r));
            ctx.request_repaint();
        });
    }

    fn restart_to_update(&mut self) {
        if self.busy.is_some() {
            return;
        }
        if let Upd::Ready(staged) = &self.upd {
            match update::launch_helper(staged) {
                Ok(()) => self.ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                Err(e) => self.upd_error = Some(e),
            }
        }
    }

    fn update_available(&self) -> bool {
        matches!(self.upd, Upd::Available | Upd::Downloading { .. } | Upd::Ready(_))
    }

    fn drain(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::MicrosoftRestored(result) => {
                    self.auth_restoring = false;
                    // A manual sign-in that finished first wins; never overwrite it.
                    if self.microsoft_account.is_none() {
                        match result {
                            Some(Ok(account)) => { self.auth_error = None; self.microsoft_account = Some(account); }
                            Some(Err(error)) => self.auth_error = Some(error),
                            None => {}
                        }
                    }
                }
                Msg::MicrosoftLogin(result) => {
                    self.auth_busy = false;
                    match result {
                        Ok(account) => { self.auth_error = None; self.microsoft_account = Some(account); }
                        Err(error) => self.auth_error = Some(error),
                    }
                }
                Msg::Versions(Ok(v)) if !v.is_empty() => {
                    if self.selected.is_empty() || !v.contains(&self.selected) {
                        // Prefer the version that is already installed, otherwise the newest.
                        self.selected = self
                            .status
                            .as_ref()
                            .map(|s| s.game_version.clone())
                            .filter(|g| v.contains(g))
                            .unwrap_or_else(|| v[0].clone());
                    }
                    self.versions = Versions::Ready(v);
                }
                Msg::Versions(Ok(_)) => self.versions = Versions::Failed("No supported Minecraft versions found.".into()),
                Msg::Versions(Err(e)) => self.versions = Versions::Failed(e),
                Msg::ModHits { reset, game, result } => {
                    self.mod_loading = false;
                    match result {
                        Ok((hits, total)) => {
                            if reset {
                                self.mod_hits.clear();
                            }
                            self.mod_hits.extend(hits);
                            self.mod_total = total;
                            self.mod_game = game;
                        }
                        Err(e) => {
                            self.mod_game = game; // do not retry in a loop; the Search button retries
                            self.mod_error = Some(e);
                        }
                    }
                }
                Msg::ModDone { result, .. } => {
                    self.mod_busy = None;
                    self.mod_activity = None;
                    if let Err(e) = result {
                        self.mod_error = Some(e);
                    }
                    self.refresh_mods();
                }
                Msg::ModActivity(message) => self.mod_activity = Some(message),
                Msg::ResourceHits { reset, game, result } => {
                    self.resource_loading = false;
                    match result {
                        Ok((hits, total)) => { if reset { self.resource_hits.clear(); } self.resource_hits.extend(hits); self.resource_total = total; self.resource_game = game; }
                        Err(e) => { self.resource_game = game; self.resource_error = Some(e); }
                    }
                }
                Msg::ResourceActivity(message) => self.resource_activity = Some(message),
                Msg::ResourceDone { result } => {
                    self.resource_busy = None;
                    self.resource_activity = None;
                    if let Err(e) = result { self.resource_error = Some(e); }
                    self.resource_installed = resource_packs::list_installed(&self.profile_dir());
                }
                Msg::ModpackHits { reset, game, result } => {
                    self.modpack_loading = false;
                    match result {
                        Ok((hits, total)) => { if reset { self.modpack_hits.clear(); } self.modpack_hits.extend(hits); self.modpack_total = total; self.modpack_game = game; }
                        Err(e) => { self.modpack_game = game; self.modpack_error = Some(e); }
                    }
                }
                Msg::ModpackActivity(message) => self.modpack_activity = Some(message),
                Msg::ModpackRemoved { slug: _, result } => {
                    self.modpack_busy = None;
                    self.modpack_activity = None;
                    if let Err(e) = result { self.modpack_error = Some(e); }
                    self.modpack_installed = modpacks::list_installed(&self.mc_dir);
                    self.resource_installed = resource_packs::list_installed(&self.profile_dir());
                }
                Msg::ModpackDone { result } => {
                    self.modpack_busy = None;
                    self.modpack_activity = None;
                    self.modpack_installed = modpacks::list_installed(&self.mc_dir);
                    match result {
                        // A newly installed pack becomes the selected profile.
                        Ok(pack) => {
                            self.modpack_error = None;
                            if self.can_switch() {
                                self.select_pack(Some(Self::pack_key(&pack)));
                            }
                        }
                        Err(e) => self.modpack_error = Some(e),
                    }
                }
                Msg::ModIcon { slug, bytes } => {
                    if let Some(bytes) = bytes {
                        if let Ok(decoded) = image::load_from_memory(&bytes) {
                            let side = if design::look(&self.ctx) == swift_core::uimode::Look::Lite { 64 } else { 96 };
                            let rgba = decoded.thumbnail(side, side).to_rgba8();
                            let size = [rgba.width() as usize, rgba.height() as usize];
                            let color = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                            let texture = self.ctx.load_texture(
                                format!("mod-icon-{}", slug),
                                color,
                                egui::TextureOptions::LINEAR,
                            );
                            if self.mod_icons.len() >= 96 {
                                self.mod_icons.clear(); // icons are small and reload on demand
                            }
                            self.mod_icons.insert(slug, texture);
                        }
                    }
                }
                Msg::GameExited { id, result } => {
                    if id == self.game_id && self.game.is_some() {
                        if let Err(e) = result { self.last_error = Some(e); }
                        self.game_ended();
                    }
                }
                Msg::BenchmarkStatus(line) => self.bench_note = Some((true, line)),
                Msg::BenchmarkDone(result) => {
                    self.bench = None;
                    self.busy = None;
                    self.bench_note = Some(match result {
                        Ok(report) => (true, report.table()),
                        Err(e) => (false, e),
                    });
                }
                Msg::Log(l) => self.push_log(l),
                Msg::Progress(p) => {
                    self.bar.set_target(p);
                    self.progress = self.bar.target();
                }
                Msg::Launched(result) => {
                    self.busy = None;
                    match result {
                        Ok(child) => { self.last_error = None; self.game_started(child); }
                        Err(e) => { self.last_error = Some(e.clone()); self.push_log(format!("Error: {}", e)); }
                    }
                }
                Msg::Finished { what, result } => {
                    self.busy = None;
                    self.status = installed_status(&self.mc_dir);
                    self.resource_installed = resource_packs::list_installed(&self.profile_dir());
                    self.refresh_mods();
                    self.mod_game.clear(); // re-run the mod search for the new version
                    match result {
                        Ok(()) => {
                            if what == Task::Install {
                                self.bar.set_target(1.0);
                            } else {
                                self.bar.reset();
                            }
                            self.progress = self.bar.target();
                        }
                        Err(e) => {
                            self.progress = 0.0;
                            self.bar.reset();
                            self.push_log(format!("Error: {}", e));
                            self.last_error = Some(e);
                        }
                    }
                }
                Msg::Checked(Ok(Some(rel))) => {
                    let newer = rel.is_newer_than(&update::current_version());
                    self.latest = Some(rel);
                    self.upd = if newer { Upd::Available } else { Upd::UpToDate };
                }
                Msg::Checked(Ok(None)) => {
                    self.latest = None;
                    self.upd = Upd::UpToDate;
                }
                Msg::Checked(Err(e)) => {
                    self.upd = Upd::Idle;
                    self.upd_error = Some(e);
                }
                Msg::DownloadProgress(done, total) => {
                    if matches!(self.upd, Upd::Downloading { .. }) {
                        self.upd = Upd::Downloading { done, total };
                    }
                }
                Msg::Staged(Ok(s)) => self.upd = Upd::Ready(s),
                Msg::Staged(Err(e)) => {
                    self.upd = Upd::Available;
                    self.upd_error = Some(e);
                }
            }
        }
    }

    /// Fit the window to the screen the first time we learn its size (small laptops).
    fn fit_window(&mut self, ctx: &egui::Context) {
        if self.sized {
            return;
        }
        if let Some(m) = ctx.input(|i| i.viewport().monitor_size) {
            self.sized = true;
            let w = (m.x * 0.9).clamp(900.0, 1672.0).min(m.y * 0.86 * design::DESIGN.x / design::DESIGN.y);
            let h = w * design::DESIGN.y / design::DESIGN.x;
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(w, h)));
        }
    }
}

// -------------------------------------------------------------------- widgets

fn setup_style(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = Color32::from_rgb(23, 21, 34);
    v.window_fill = Color32::from_rgb(20, 15, 35);
    v.extreme_bg_color = Color32::from_rgb(8, 6, 18);
    v.faint_bg_color = Color32::from_rgb(34, 26, 58);
    v.selection.bg_fill = ACCENT.linear_multiply(0.38);
    v.hyperlink_color = ACCENT;
    v.widgets.noninteractive.bg_fill = Color32::from_rgb(22, 17, 39);
    v.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, Color32::from_rgb(214, 210, 232));
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, Color32::from_rgb(60, 47, 91));
    v.widgets.inactive.bg_fill = Color32::from_rgb(34, 26, 57);
    v.widgets.inactive.fg_stroke = egui::Stroke::new(1.0, TEXT);
    v.widgets.hovered.bg_fill = Color32::from_rgb(54, 39, 91);
    v.widgets.hovered.fg_stroke = egui::Stroke::new(1.0, Color32::WHITE);
    v.widgets.active.bg_fill = ACCENT;
    v.widgets.active.fg_stroke = egui::Stroke::new(1.0, TEXT);
    v.widgets.inactive.corner_radius = 12.into();
    v.widgets.hovered.corner_radius = 12.into();
    v.widgets.active.corner_radius = 12.into();
    // Buttons and title bars use the *weak* fill: egui's default is a flat grey that clashed with the purple theme.
    v.widgets.noninteractive.weak_bg_fill = Color32::from_rgb(26, 20, 46);
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(42, 33, 74);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(62, 47, 106);
    v.widgets.active.weak_bg_fill = ACCENT;
    v.widgets.open.weak_bg_fill = Color32::from_rgb(42, 33, 74);
    v.widgets.open.bg_fill = Color32::from_rgb(42, 33, 74);
    v.window_corner_radius = 16.into();
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        // egui's defaults (13 pt body, 9 pt small) are too small to read comfortably.
        use egui::{FontId, TextStyle};
        for (style, font) in [
            (TextStyle::Small, FontId::proportional(15.0)),
            (TextStyle::Body, FontId::proportional(16.5)),
            (TextStyle::Button, FontId::new(16.5, egui::FontFamily::Name("semibold".into()))),
            (TextStyle::Heading, FontId::new(24.0, egui::FontFamily::Name("bold".into()))),
            (TextStyle::Monospace, FontId::monospace(13.5)),
        ] {
            s.text_styles.insert(style, font);
        }
        s.spacing.item_spacing = egui::vec2(14.0, 12.0);
        s.spacing.button_padding = egui::vec2(17.0, 10.0);
        s.spacing.interact_size.y = 34.0;
        s.spacing.scroll.bar_width = 7.0;
    });
}

/// A compact progress bar: a thin rounded track (never wider than 380 points) and the percentage
/// next to it, instead of egui's full-width 18-point bar with text inside.
fn slim_bar(ui: &mut egui::Ui, fraction: f32) {
    let fraction = if fraction.is_finite() { fraction.clamp(0.0, 1.0) } else { 0.0 };
    let width = ui.available_width().min(380.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 20.0), egui::Sense::hover());
    let track = egui::Rect::from_min_max(
        egui::pos2(rect.left(), rect.center().y - 3.0),
        egui::pos2(rect.right() - 46.0, rect.center().y + 3.0),
    );
    let p = ui.painter();
    p.rect_filled(track, 3.0, Color32::from_rgb(46, 40, 72));
    if fraction > 0.0 {
        let fill = egui::Rect::from_min_size(track.min, egui::vec2((track.width() * fraction).max(6.0), track.height()));
        p.rect_filled(fill, 3.0, ACCENT);
    }
    p.text(
        egui::pos2(rect.right(), rect.center().y),
        egui::Align2::RIGHT_CENTER,
        format!("{}%", (fraction * 100.0).round() as u32),
        egui::FontId::new(13.5, egui::FontFamily::Name("semibold".into())),
        MUTED,
    );
}

/// Real Inter weights. `RichText::strong()` only brightens colour with a custom font, so headings
/// and labels that used it looked plain.
trait Weighted {
    fn semi(self) -> Self;
    fn heavy(self) -> Self;
}
impl Weighted for RichText {
    fn semi(self) -> Self { self.family(egui::FontFamily::Name("semibold".into())) }
    fn heavy(self) -> Self { self.family(egui::FontFamily::Name("bold".into())) }
}

fn card<R>(ui: &mut egui::Ui, title: Option<&str>, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(egui::Stroke::new(1.0, BORDER))
        .corner_radius(14)
        .inner_margin(16)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some(t) = title {
                ui.label(RichText::new(t.to_uppercase()).size(13.5).semi().color(Color32::from_rgb(176, 153, 250)));
                ui.add_space(2.0);
            }
            add(ui)
        })
        .inner
}

fn dot(ui: &mut egui::Ui, color: Color32, filled: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
    if filled {
        ui.painter().circle_filled(rect.center(), 5.0, color);
    } else {
        ui.painter().circle_stroke(rect.center(), 4.5, egui::Stroke::new(1.5, color));
    }
}

fn tab(ui: &mut egui::Ui, text: &str, selected: bool, badge: bool) -> bool {
    let fill = if selected { Color32::from_rgb(48, 36, 91) } else { Color32::TRANSPARENT };
    let color = if selected { TEXT } else { MUTED };
    let resp = ui.add(egui::Button::new(RichText::new(text).color(color)).fill(fill).stroke(egui::Stroke::NONE).corner_radius(8));
    if badge {
        ui.painter().circle_filled(resp.rect.right_top() + egui::vec2(-5.0, 6.0), 4.0, ACCENT);
    }
    resp.clicked()
}

fn primary_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).size(16.5).semi().color(TEXT)).fill(ACCENT).corner_radius(8)
}

fn open_path(path: &PathBuf) {
    let _ = std::fs::create_dir_all(path);
    let opener = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(opener).arg(path).spawn();
}

/// A project's icon, or its first letter while loading or when it has none.
fn project_icon(ui: &mut egui::Ui, icon: Option<&egui::TextureHandle>, title: &str, size: f32) {
    if let Some(texture) = icon {
        ui.add(egui::Image::new((texture.id(), egui::vec2(size, size))).corner_radius(8.0));
    } else {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
        ui.painter().rect_filled(rect, 8.0, BORDER);
        let letter = title.chars().next().unwrap_or('?').to_string();
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, letter, egui::FontId::proportional(size * 0.42), TEXT);
    }
}

/// Extracts a percentage reported by a streaming download callback.
fn activity_fraction(message: &str) -> Option<f32> {
    let (_, value) = message.rsplit_once(": ")?;
    let pct = value.strip_suffix('%')?.parse::<f32>().ok()?;
    Some((pct / 100.0).clamp(0.0, 1.0))
}

/// Reads the "... 11 / 40" at the end of a modpack download message.
fn file_fraction(message: &str) -> Option<f32> {
    let (head, total) = message.rsplit_once(" / ")?;
    let done: f32 = head.rsplit(' ').next()?.parse().ok()?;
    let total: f32 = total.trim().parse().ok()?;
    (total > 0.0).then(|| (done / total).clamp(0.0, 1.0))
}

fn human_count(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{:.1}K", n as f64 / 1e3),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

fn mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_048_576.0)
}

// -------------------------------------------------------------------- pages

impl App {
    fn notice_banner(&mut self, ui: &mut egui::Ui) {
        let mut dismiss = false;
        if let Some(n) = &self.notice {
            let color = if n.good { ACCENT } else { WARN };
            egui::Frame::new()
                .fill(color.linear_multiply(0.12))
                .stroke(egui::Stroke::new(1.0, color.linear_multiply(0.6)))
                .corner_radius(10)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(&n.text).color(color));
                    if ui.small_button("Dismiss").clicked() {
                        dismiss = true;
                    }
                });
        }
        if dismiss {
            self.notice = None;
        }
    }

    fn update_banner(&mut self, ui: &mut egui::Ui) {
        if !self.update_available() {
            return;
        }
        let Some(rel) = self.latest.as_ref() else { return };
        let version = rel.version.clone();
        let can_download = self.can_update.is_ok()
            && rel.asset.is_some()
            && rel.checksums.is_some();
        let mut download = false;
        let mut restart = false;

        egui::Frame::new()
            .fill(ACCENT.linear_multiply(0.12))
            .stroke(egui::Stroke::new(1.0, ACCENT.linear_multiply(0.6)))
            .corner_radius(10)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    dot(ui, ACCENT, true);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(format!("New Swift Launcher update — v{}", version))
                            .semi()
                            .color(ACCENT));
                        ui.label(RichText::new("A new version is ready to download.")
                            .size(13.5)
                            .color(MUTED));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        match &self.upd {
                            Upd::Available => {
                                let response = ui.add_enabled(
                                    can_download,
                                    primary_button("Download now"),
                                );
                                download = response.clicked();
                                if !can_download {
                                    response.on_disabled_hover_text("This release does not have a verified Windows download, or the launcher cannot update itself.");
                                }
                            }
                            Upd::Downloading { done, total } => {
                                ui.spinner();
                                ui.label(format!(
                                    "Downloading {} / {}",
                                    if *total > 0 { mb(*done) } else { mb(*done) },
                                    if *total > 0 { mb(*total) } else { "…".to_string() }
                                ));
                            }
                            Upd::Ready(_) => {
                                restart = ui.add_enabled(
                                    self.busy.is_none(),
                                    primary_button("Restart to update"),
                                ).clicked();
                            }
                            _ => {}
                        }
                    });
                });
                if let Upd::Downloading { done, total } = &self.upd {
                    let fraction = if *total > 0 { *done as f32 / *total as f32 } else { 0.0 };
                    slim_bar(ui, fraction);
                }
                if let Some(error) = &self.upd_error {
                    ui.label(RichText::new(error).small().color(BAD));
                }
            });

        if download {
            self.start_download();
        }
        if restart {
            self.restart_to_update();
        }
    }

    fn account_card(&mut self, ui: &mut egui::Ui) {
        let mut start_login = false;
        let mut sign_out = false;
        card(ui, Some("Microsoft Account"), |ui| {
            if let Some(account) = &self.microsoft_account {
                ui.horizontal(|ui| {
                    dot(ui, ACCENT, true);
                    ui.label(RichText::new(&account.username).semi().color(TEXT));
                    ui.label(RichText::new("Minecraft Java verified").small().color(ACCENT));
                });
                if ui.small_button("Sign out").clicked() { sign_out = true; }
            } else {
                ui.label(RichText::new("Sign in to play online with your Microsoft Minecraft account.").color(MUTED).small());
                if ui.add_enabled(!self.auth_busy && !self.auth_restoring, primary_button("Sign in with Microsoft")).clicked() { start_login = true; }
                if self.auth_restoring {
                    ui.horizontal(|ui| { ui.spinner(); ui.label(RichText::new("Signing you back in...").color(MUTED).small()); });
                }
                if self.auth_busy {
                    ui.horizontal(|ui| { ui.spinner(); ui.label(RichText::new("Waiting for Microsoft sign-in in your browser...").color(MUTED).small()); });
                }
            }
            if let Some(error) = &self.auth_error { ui.label(RichText::new(error).color(BAD).small()); }
            ui.label(RichText::new("You stay signed in between launches. Your login is kept in your system's secure credential store, and Sign out removes it.").color(MUTED).small());
        });
        if sign_out { self.sign_out_microsoft(); }
        if start_login { self.start_microsoft_login(); }
    }

    fn home_body(&mut self, ui: &mut egui::Ui) {
        self.account_card(ui);
        let busy = self.busy.is_some();
        let mut retry = false;
        card(ui, Some("Setup"), |ui| {
            ui.horizontal_wrapped(|ui| match &self.status {
                Some(s) => {
                    dot(ui, ACCENT, true);
                    ui.label(RichText::new(format!("Installed: Minecraft {}  -  {} mods", s.game_version, s.mod_files.len())).color(ACCENT));
                }
                None => {
                    dot(ui, MUTED, false);
                    ui.label(RichText::new("Not installed yet").color(MUTED));
                }
            });
            ui.add_enabled_ui(!busy, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Minecraft version");
                    match &self.versions {
                        Versions::Loading => {
                            ui.spinner();
                            ui.label(RichText::new("loading...").color(MUTED));
                        }
                        Versions::Ready(list) => {
                            let list = list.clone();
                            egui::ComboBox::from_id_salt("version").selected_text(&self.selected).width(110.0).show_ui(ui, |ui| {
                                for v in &list {
                                    ui.selectable_value(&mut self.selected, v.clone(), v);
                                }
                            });
                        }
                        Versions::Failed(e) => {
                            ui.label(RichText::new("could not load").color(BAD));
                            if ui.button("Retry").clicked() {
                                retry = true;
                            }
                            ui.label(RichText::new(e).color(MUTED).small());
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("Offline player");
                    ui.add(egui::TextEdit::singleline(&mut self.offline_username).desired_width(150.0).hint_text("3-16 characters"));
                });
                ui.label(RichText::new("Offline mode is for local play. Online servers may require a Microsoft account.").color(MUTED).small());
                ui.horizontal_wrapped(|ui| {
                    ui.label("Memory");
                    ui.spacing_mut().slider_width = (ui.available_width() - 130.0).clamp(70.0, 220.0);
                    if ui.add(egui::Slider::new(&mut self.ram, 2..=8).suffix(" GB")).changed() {
                        self.settings.ram_gb = Some(self.ram);
                    }
                    ui.label(RichText::new(format!("recommended {}", self.recommended_ram)).color(MUTED).small());
                });
                ui.separator();
                ui.label(RichText::new("Performance mods").color(TEXT));
                egui::Grid::new("mods").num_columns(2).spacing([24.0, 6.0]).show(ui, |ui| {
                    for (i, m) in self.mods.iter_mut().enumerate() {
                        let locked = m.slug == "sodium";
                        let r = ui.add_enabled(!locked, egui::Checkbox::new(&mut m.on, m.label));
                        if locked {
                            m.on = true;
                            r.on_disabled_hover_text(m.about);
                        } else {
                            r.on_hover_text(m.about);
                        }
                        if i % 2 == 1 {
                            ui.end_row();
                        }
                    }
                });
                ui.label(RichText::new("Hover a mod to see what it does. Sodium is always installed.").color(MUTED).small());
            });
        });
        if retry {
            self.load_versions();
        }

        if !self.log.is_empty() {
            card(ui, Some("Activity"), |ui| {
                egui::ScrollArea::vertical().max_height(130.0).stick_to_bottom(true).auto_shrink([false, true]).show(ui, |ui| {
                    for line in &self.log {
                        let color = if line.starts_with("Error") {
                            BAD
                        } else if line.trim_start().starts_with('+') {
                            ACCENT
                        } else {
                            Color32::from_rgb(200, 204, 212)
                        };
                        ui.label(RichText::new(line).monospace().size(13.0).color(color));
                    }
                });
            });
        }

        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(!busy, egui::Button::new("Open game folder")).clicked() {
                open_path(&self.profile_dir());
            }
            let text = if self.confirm_remove { "Click again to confirm" } else { "Remove Swift" };
            let color = if self.confirm_remove { BAD } else { TEXT };
            let resp = ui.add_enabled(!busy && self.active_pack().is_none() && self.game.is_none() && (self.status.is_some() || self.confirm_remove), egui::Button::new(RichText::new(text).color(color)));
            if resp.clicked() {
                if self.confirm_remove {
                    self.start_remove();
                } else {
                    self.confirm_remove = true;
                }
            }
            resp.on_hover_text("Removes the Swift profile and its mods. Your worlds and settings are kept.");
            if self.confirm_remove && ui.button("Cancel").clicked() {
                self.confirm_remove = false;
            }
        });
    }

    fn mods_page(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.label(RichText::new("DOWNLOAD CENTER").size(14.0).semi().color(Color32::from_rgb(188, 168, 255)));
        ui.label(RichText::new("Your Minecraft library").size(30.0).heavy().color(TEXT));
        ui.label(RichText::new("Discover mods, resource packs, and complete modpacks for your selected game version.").color(MUTED).small());
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            if tab(ui, "Mods", self.download_tab == DownloadTab::Mods, !self.extras.is_empty()) { self.download_tab = DownloadTab::Mods; self.show_installed_only = false; }
            if tab(ui, "Resource Packs", self.download_tab == DownloadTab::ResourcePacks, !self.resource_installed.is_empty()) { self.download_tab = DownloadTab::ResourcePacks; }
            if tab(ui, "Shaders", self.download_tab == DownloadTab::Shaders, false) { self.download_tab = DownloadTab::Shaders; }
            if tab(ui, "Data Packs", self.download_tab == DownloadTab::DataPacks, false) { self.download_tab = DownloadTab::DataPacks; }
            if tab(ui, "Modpacks", self.download_tab == DownloadTab::Modpacks, !self.modpack_installed.is_empty()) { self.download_tab = DownloadTab::Modpacks; }
        });
        ui.add_space(8.0);
        ui.separator();
        if self.download_tab == DownloadTab::ResourcePacks { self.resource_packs_page(ui); return; }
        if self.download_tab == DownloadTab::Modpacks { self.modpacks_page(ui); return; }
        if self.download_tab == DownloadTab::Shaders { self.category_coming_soon(ui, "Shaders", "Shader-pack browsing and installation will be added in a later update."); return; }
        if self.download_tab == DownloadTab::DataPacks { self.category_coming_soon(ui, "Data Packs", "Data packs are installed per world. World selection and safe per-world management are not available yet."); return; }
        self.ensure_mod_icons();
        let game = self.target_game();
        if game.is_empty() {
            ui.label(RichText::new("Waiting for the Minecraft version list...").color(MUTED));
            return;
        }
        if self.active_pack().is_some() {
            ui.label(RichText::new(format!("Mods added here go to your Swift {} profile, not to the selected modpack.", game)).color(WARN).small());
        }
        ui.label(RichText::new(format!("Browse compatible Fabric mods for Minecraft {}.", game)).color(MUTED).small());
        ui.add_space(8.0);
        let mut search = false;
        ui.horizontal_wrapped(|ui| {
            let w = (ui.available_width() - 280.0).max(120.0);
            let r = ui.add(egui::TextEdit::singleline(&mut self.mod_query).hint_text("Search Modrinth mods...").desired_width(w));
            if (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) { search = true; }
            ui.add_enabled(false, egui::Button::new(RichText::new("Fabric").color(TEXT)).fill(SURFACE).stroke(egui::Stroke::new(1.0, BORDER)));
            ui.add_enabled(false, egui::Button::new(RichText::new("Modrinth").color(TEXT)).fill(SURFACE).stroke(egui::Stroke::new(1.0, BORDER)));
            if tab(ui, "Installed", self.show_installed_only, !self.extras.is_empty()) { self.show_installed_only = !self.show_installed_only; }
            if ui.add_enabled(!self.mod_loading, primary_button("Search")).clicked() { search = true; }
        });
        if search {
            self.mod_hits.clear();
            self.mod_game.clear();
            self.start_mod_search(true);
        }
        if let Some(e) = &self.mod_error {
            ui.label(RichText::new(e).color(BAD).small());
        }

        let mut install: Option<(String, String)> = None;
        let mut remove: Option<String> = None;
        let busy = self.mod_busy.clone();
        if busy.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(self.mod_activity.as_deref().unwrap_or("Downloading mod and required dependencies...")).color(ACCENT).small());
            });
            if let Some(fraction) = activity_fraction(self.mod_activity.as_deref().unwrap_or("")) {
                slim_bar(ui, fraction);
            }
        }
        if !self.extras.is_empty() {
            egui::CollapsingHeader::new(format!("Your mods ({})", self.extras.len()))
                .default_open(false)
                .show(ui, |ui| {
    card(ui, Some("Your mods"), |ui| {
        for e in &self.extras {
            ui.horizontal(|ui| {
                project_icon(ui, self.mod_icons.get(&e.slug), &e.title, 28.0);
                ui.label(RichText::new(&e.title).color(TEXT));
                ui.label(RichText::new(&e.version).color(MUTED).small());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if busy.as_deref() == Some(e.slug.as_str()) {
                        ui.spinner();
                    } else if ui.add_enabled(busy.is_none(), egui::Button::new("Remove")).clicked() {
                        remove = Some(e.slug.clone());
                    }
                });
            });
        }
    });
                });
        }
        let builtin: Vec<&str> = MODS.iter().map(|m| m.0).collect();
        for h in self.mod_hits.iter().filter(|_| !self.show_installed_only) {
            let icon = self.mod_icons.get(&h.slug);
            card(ui, None, |ui| {
                ui.horizontal(|ui| {
                    project_icon(ui, icon, &h.title, 52.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 110.0).max(100.0));
                        ui.label(RichText::new(&h.title).size(19.0).semi().color(TEXT));
                        ui.label(RichText::new(format!("by {}  -  {} downloads", h.author, human_count(h.downloads))).color(MUTED).size(15.0));
                        let d: String = h.description.chars().take(150).collect();
                        ui.label(RichText::new(d).color(Color32::from_rgb(224, 227, 238)).size(16.5));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let mine = self.extras.iter().find(|e| e.slug == h.slug);
                        if busy.as_deref() == Some(h.slug.as_str()) {
                            ui.spinner();
                        } else if builtin.contains(&h.slug.as_str()) {
                            ui.label(RichText::new("In Swift").color(Color32::from_rgb(188, 168, 255)).size(15.0));
                        } else if mine.is_some() {
                            ui.label(RichText::new("Installed").color(Color32::from_rgb(188, 168, 255)).size(15.0));
                        } else if ui.add_enabled(busy.is_none(), egui::Button::new(RichText::new("Install").semi().color(TEXT)).fill(ACCENT)).clicked() {
                            install = Some((h.slug.clone(), h.title.clone()));
                        }
                    });
                });
            });
        }
        if self.mod_loading {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Loading...").color(MUTED));
            });
        } else if self.mod_hits.is_empty() && self.mod_error.is_none() && !self.mod_game.is_empty() {
            ui.label(RichText::new("No mods found for this version.").color(MUTED));
        } else if (self.mod_hits.len() as u32) < self.mod_total && ui.button("Show more").clicked() {
            self.start_mod_search(false);
        }
        if let Some((slug, title)) = install {
            self.start_mod_install(slug, title);
        }
        if let Some(slug) = remove {
            self.start_mod_remove(slug);
        }
    }

    fn category_coming_soon(&self, ui: &mut egui::Ui, title: &str, message: &str) {
        ui.add_space(8.0);
        ui.label(RichText::new(title).size(24.0).heavy().color(TEXT));
        card(ui, Some("Coming soon"), |ui| {
            ui.label(RichText::new(message).color(MUTED));
        });
    }

    fn start_modpack_search(&mut self, reset: bool) {
        let game = self.target_game();
        if game.is_empty() || self.modpack_loading { return; }
        self.modpack_loading = true;
        self.modpack_error = None;
        let query = self.modpack_query.clone();
        let offset = if reset { 0 } else { self.modpack_hits.len() as u32 };
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let result = modpacks::search(&Net::new(), &Config::from_env(), &query, &game, offset);
            let _ = tx.send(Msg::ModpackHits { reset, game, result });
            ctx.request_repaint();
        });
    }

    fn start_modpack_install(&mut self, slug: String, title: String) {
        if self.modpack_busy.is_some() { return; }
        self.modpack_busy = Some(slug.clone());
        self.modpack_activity = Some("Preparing modpack installation...".into());
        self.modpack_error = None;
        let mc_dir = self.mc_dir.clone();
        let requested_game = self.target_game();
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let (progress_tx, progress_ctx) = (tx.clone(), ctx.clone());
            let log = move |message: &str| {
                let _ = progress_tx.send(Msg::ModpackActivity(message.to_string()));
                progress_ctx.request_repaint();
            };
            let result = modpacks::install(&Net::new(), &Config::from_env(), &mc_dir, &slug, &title, &requested_game, &log);
            let _ = tx.send(Msg::ModpackDone { result });
            ctx.request_repaint();
        });
    }

    fn start_modpack_remove(&mut self, pack: modpacks::InstalledModpack) {
        if self.modpack_busy.is_some() || self.game.is_some() { return; }
        self.modpack_busy = Some(pack.slug.clone());
        self.modpack_activity = Some(format!("Removing {}...", pack.title));
        self.modpack_error = None;
        let mc_dir = self.mc_dir.clone();
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let result = modpacks::remove_installed(&mc_dir, &pack);
            let _ = tx.send(Msg::ModpackRemoved { slug: pack.slug, result });
            ctx.request_repaint();
        });
    }

    fn start_modpack_launch(&mut self, pack: modpacks::InstalledModpack) {
        if self.busy.is_some() || self.game.is_some() { return; }
        if self.can_switch() {
            self.select_pack(Some(Self::pack_key(&pack)));
        }
        let username = self.offline_username.clone();
        let account = self.microsoft_account.clone();
        let ram = self.ram;
        self.remember_choices();
        let tuning = Tuning::from_settings(&self.settings, ram);
        let mc_dir = self.mc_dir.clone();
        self.begin(Task::Launch);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let result = modpacks::launch(&mc_dir, &pack, &username, account.as_ref(), &tuning);
            let _ = tx.send(Msg::Launched(result));
            ctx.request_repaint();
        });
    }

    fn modpacks_page(&mut self, ui: &mut egui::Ui) {
        let mut wanted: Vec<(String, String)> = self.modpack_hits.iter().map(|h| (h.slug.clone(), h.icon_url.clone())).collect();
        wanted.extend(self.modpack_installed.iter().map(|p| (p.slug.clone(), String::new())));
        self.load_icons(wanted);
        let game = self.target_game();
        ui.label(RichText::new("Modpacks").size(24.0).heavy().color(TEXT));
        ui.label(RichText::new("Browse Modrinth modpacks. Each installation gets its own isolated instance.").color(MUTED).small());
        if game.is_empty() {
            ui.label(RichText::new("Waiting for the Minecraft version list...").color(MUTED));
            return;
        }
        ui.label(RichText::new(format!("Searching packs compatible with Minecraft {}", game)).color(MUTED).small());
        let mut search = false;
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 90.0).max(120.0);
            let response = ui.add(egui::TextEdit::singleline(&mut self.modpack_query).hint_text("Search Modrinth modpacks...").desired_width(width));
            if (response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) || ui.add_enabled(!self.modpack_loading, egui::Button::new("Search")).clicked() { search = true; }
        });
        if search { self.modpack_hits.clear(); self.modpack_game.clear(); self.start_modpack_search(true); }
        if self.modpack_game != game && !self.modpack_loading { self.start_modpack_search(true); }
        if let Some(error) = &self.modpack_error { ui.label(RichText::new(error).color(BAD).small()); }
        if !self.modpack_installed.is_empty() {
            let mut launch = None;
            let mut remove = None;
            card(ui, Some("Installed modpacks"), |ui| {
                for pack in &self.modpack_installed {
                    ui.horizontal(|ui| {
                        project_icon(ui, self.mod_icons.get(&pack.slug), &pack.title, 36.0);
                        ui.vertical(|ui| {
                            ui.label(RichText::new(&pack.title).color(TEXT));
                            ui.label(RichText::new(format!("{} · {} · {}", pack.minecraft_version, pack.loader, pack.loader_version)).color(MUTED).small());
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add_enabled(self.busy.is_none() && self.game.is_none(), egui::Button::new("Play").fill(ACCENT).corner_radius(8)).clicked() {
                                launch = Some(pack.clone());
                            }
                            let key = format!("{}-{}", pack.slug, pack.minecraft_version);
                            let asking = self.confirm_pack_remove.as_ref() == Some(&key);
                            let label = if asking { "Delete pack and its worlds" } else { "Remove" };
                            let idle = self.busy.is_none() && self.modpack_busy.is_none() && self.game.is_none();
                            if ui.add_enabled(idle, egui::Button::new(RichText::new(label).color(if asking { BAD } else { TEXT }))).clicked() {
                                if asking {
                                    self.confirm_pack_remove = None;
                                    remove = Some(pack.clone());
                                } else {
                                    self.confirm_pack_remove = Some(key);
                                }
                            }
                            if asking && ui.button("Cancel").clicked() {
                                self.confirm_pack_remove = None;
                            }
                        });
                    });
                }
            });
            if let Some(pack) = launch { self.start_modpack_launch(pack); }
            if let Some(pack) = remove { self.start_modpack_remove(pack); }
        }
        if let Some(activity) = &self.modpack_activity {
            ui.horizontal(|ui| { ui.spinner(); ui.label(RichText::new(activity).color(MUTED).small()); });
            if let Some(done) = activity_fraction(activity).or_else(|| file_fraction(activity)) {
                slim_bar(ui, done);
            }
        }
        let mut install = None;
        for pack in &self.modpack_hits {
            card(ui, None, |ui| {
                ui.horizontal(|ui| {
                    project_icon(ui, self.mod_icons.get(&pack.slug), &pack.title, 52.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 110.0).max(100.0));
                        ui.label(RichText::new(&pack.title).size(16.5).color(TEXT));
                        ui.label(RichText::new(format!("by {} · {} downloads", pack.author, human_count(pack.downloads))).color(MUTED).small());
                        ui.label(RichText::new(pack.description.chars().take(140).collect::<String>()).color(MUTED).small());
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.modpack_busy.as_deref() == Some(pack.slug.as_str()) { ui.spinner(); }
                        else if self.modpack_installed.iter().any(|p| p.slug == pack.slug) { ui.label(RichText::new("Installed").color(Color32::from_rgb(188, 168, 255)).size(15.0)); }
                        else if ui.add_enabled(self.modpack_busy.is_none(), egui::Button::new("Install").fill(ACCENT).corner_radius(8)).clicked() { install = Some((pack.slug.clone(), pack.title.clone())); }
                    });
                });
            });
        }
        if self.modpack_loading { ui.horizontal(|ui| { ui.spinner(); ui.label("Loading modpacks..."); }); }
        else if self.modpack_hits.is_empty() && self.modpack_error.is_none() { ui.label(RichText::new("No modpacks found yet.").color(MUTED)); }
        else if (self.modpack_hits.len() as u32) < self.modpack_total && ui.button("Show more").clicked() { self.start_modpack_search(false); }
        if let Some((slug, title)) = install { self.start_modpack_install(slug, title); }
    }

    fn start_resource_search(&mut self, reset: bool) {
        let game = self.profile_game();
        if game.is_empty() || self.resource_loading { return; }
        self.resource_loading = true;
        self.resource_error = None;
        let query = self.resource_query.clone();
        let offset = if reset { 0 } else { self.resource_hits.len() as u32 };
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let result = resource_packs::search(&Net::new(), &Config::from_env(), &query, &game, offset);
            let _ = tx.send(Msg::ResourceHits { reset, game, result });
            ctx.request_repaint();
        });
    }

    fn start_resource_install(&mut self, slug: String, title: String) {
        let game = self.profile_game();
        if self.resource_busy.is_some() || game.is_empty() { return; }
        self.resource_busy = Some(slug.clone());
        self.resource_error = None;
        let dir = self.profile_dir();
        self.resource_activity = Some(format!("Preparing {}...", title));
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let (progress_tx, progress_ctx) = (tx.clone(), ctx.clone());
            let log = move |message: &str| { let _ = progress_tx.send(Msg::ResourceActivity(message.to_string())); progress_ctx.request_repaint(); };
            let result = resource_packs::install(&Net::new(), &Config::from_env(), &dir, &game, &slug, &title, &log).map(Some);
            let _ = tx.send(Msg::ResourceDone { result });
            ctx.request_repaint();
        });
    }

    fn start_resource_remove(&mut self, slug: String) {
        if self.resource_busy.is_some() { return; }
        self.resource_busy = Some(slug.clone());
        let dir = self.profile_dir();
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let result = resource_packs::remove(&dir, &slug).map(|_| None);
            let _ = tx.send(Msg::ResourceDone { result });
            ctx.request_repaint();
        });
    }

    fn resource_packs_page(&mut self, ui: &mut egui::Ui) {
        let mut wanted: Vec<(String, String)> = self.resource_hits.iter().map(|h| (h.slug.clone(), h.icon_url.clone())).collect();
        wanted.extend(self.resource_installed.iter().map(|p| (p.slug.clone(), String::new())));
        self.load_icons(wanted);
        let game = self.profile_game();
        ui.label(RichText::new("Resource Packs").size(24.0).heavy().color(TEXT));
        ui.label(RichText::new("Find and install compatible resource packs from Modrinth.").color(MUTED).small());
        if game.is_empty() {
            ui.label(RichText::new("Waiting for the Minecraft version list...").color(MUTED));
            return;
        }
        ui.label(RichText::new(format!("Minecraft {}", game)).color(MUTED).small());
        let mut search = false;
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 90.0).max(120.0);
            let response = ui.add(egui::TextEdit::singleline(&mut self.resource_query).hint_text("Search resource packs...").desired_width(width));
            if (response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) || ui.add_enabled(!self.resource_loading, egui::Button::new("Search")).clicked() {
                search = true;
            }
        });
        if search { self.resource_hits.clear(); self.resource_game.clear(); self.start_resource_search(true); }
        if self.resource_game != game && !self.resource_loading { self.start_resource_search(true); }
        if let Some(error) = &self.resource_error { ui.label(RichText::new(error).color(BAD).small()); }
        if self.resource_busy.is_some() {
            ui.label(RichText::new(self.resource_activity.as_deref().unwrap_or("Downloading resource pack...")).color(ACCENT).small());
            if let Some(fraction) = activity_fraction(self.resource_activity.as_deref().unwrap_or("")) { slim_bar(ui, fraction); }
        }
        if !self.resource_installed.is_empty() {
            let mut remove = None;
            card(ui, Some("Installed resource packs"), |ui| {
                for pack in &self.resource_installed {
                    ui.horizontal(|ui| {
                        project_icon(ui, self.mod_icons.get(&pack.slug), &pack.title, 28.0);
                        ui.label(RichText::new(&pack.title).color(TEXT));
                        ui.label(RichText::new(&pack.version).color(MUTED).small());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add_enabled(self.resource_busy.is_none(), egui::Button::new("Remove")).clicked() { remove = Some(pack.slug.clone()); }
                        });
                    });
                }
            });
            if let Some(slug) = remove { self.start_resource_remove(slug); }
        }
        let mut install = None;
        for pack in &self.resource_hits {
            card(ui, None, |ui| {
                ui.horizontal(|ui| {
                    project_icon(ui, self.mod_icons.get(&pack.slug), &pack.title, 52.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 110.0).max(100.0));
                        ui.label(RichText::new(&pack.title).size(16.5).color(TEXT));
                        ui.label(RichText::new(format!("by {} · {} downloads", pack.author, human_count(pack.downloads))).color(MUTED).small());
                        ui.label(RichText::new(pack.description.chars().take(140).collect::<String>()).color(MUTED).small());
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.resource_busy.as_deref() == Some(pack.slug.as_str()) { ui.spinner(); }
                        else if self.resource_installed.iter().any(|p| p.slug == pack.slug) { ui.label(RichText::new("Installed").color(Color32::from_rgb(188, 168, 255)).size(15.0)); }
                        else if ui.add_enabled(self.resource_busy.is_none(), egui::Button::new("Install").fill(ACCENT).corner_radius(8)).clicked() {
                            install = Some((pack.slug.clone(), pack.title.clone()));
                        }
                    });
                });
            });
        }
        if self.resource_loading { ui.horizontal(|ui| { ui.spinner(); ui.label("Loading resource packs..."); }); }
        else if self.resource_hits.is_empty() && self.resource_error.is_none() { ui.label(RichText::new("No resource packs found yet.").color(MUTED)); }
        else if (self.resource_hits.len() as u32) < self.resource_total && ui.button("Show more").clicked() { self.start_resource_search(false); }
        if let Some((slug, title)) = install { self.start_resource_install(slug, title); }
    }

    fn performance_page(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Performance Engine").size(26.0).heavy().color(TEXT));
        ui.label(RichText::new("Hardware-aware memory and Java tuning for your Minecraft session.").color(MUTED));
        ui.add_space(8.0);

        let memory = self.memory;
        let hardware = self.hardware.clone();
        let mut refresh = false;
        card(ui, Some("Hardware detection"), |ui| {
            egui::Grid::new("performance-hardware").num_columns(2).spacing([28.0, 8.0]).show(ui, |ui| {
                ui.label(RichText::new("Processor").color(MUTED));
                ui.label(RichText::new(&hardware.cpu_name).semi().color(TEXT));
                ui.end_row();

                ui.label(RichText::new("Logical CPU threads").color(MUTED));
                ui.label(RichText::new(hardware.logical_threads.to_string()).semi().color(TEXT));
                ui.end_row();

                ui.label(RichText::new("Graphics processor").color(MUTED));
                ui.label(RichText::new(hardware.gpu_summary()).semi().color(TEXT));
                ui.end_row();

                ui.label(RichText::new("Hardware tier").color(MUTED));
                ui.label(RichText::new(hardware.tier.label()).semi().color(ACCENT));
                ui.end_row();

                ui.label(RichText::new("Installed system RAM").color(MUTED));
                ui.label(RichText::new(memory.map(|m| format!("{:.1} GB", m.total_gb()))
                    .unwrap_or_else(|| "Unavailable".into())).semi().color(TEXT));
                ui.end_row();

                ui.label(RichText::new("Currently available RAM").color(MUTED));
                ui.label(RichText::new(memory.map(|m| format!("{:.1} GB", m.available_gb()))
                    .unwrap_or_else(|| "Unavailable".into())).semi().color(TEXT));
                ui.end_row();

                ui.label(RichText::new("Recommended Minecraft RAM").color(MUTED));
                ui.label(RichText::new(format!("{} GB", self.recommended_ram)).semi().color(ACCENT));
                ui.end_row();
            });
            ui.add_space(6.0);
            if ui.button("Refresh hardware detection").clicked() {
                refresh = true;
            }
            if memory.map_or(false, |m| m.available_gb() < 2.5) {
                ui.label(RichText::new("Available memory is low. Close other apps before launching Minecraft.").color(WARN));
            }
        });
        if refresh {
            self.refresh_performance();
        }

        let mut auto = self.settings.ram_gb.is_none();
        let mut ram_value = self.ram;
        let mut auto_changed = false;
        let mut ram_changed = false;
        let mut reset = false;
        let mut tier_tuning = self.settings.tier_tuning;
        let mut tier_changed = false;
        let java_major = self.profile_java();
        let mut jvm_profile = self.settings.jvm_profile;
        let mut jvm_changed = false;
        let mut jvm_preview = performance::build_jvm_args(jvm_profile, self.ram, java_major).join("\n");
        let recommended = self.recommended_ram;
        card(ui, Some("Memory and JVM"), |ui| {
            if ui.checkbox(&mut tier_tuning, "Use CPU/GPU hardware tier for recommendations").changed() {
                tier_changed = true;
            }
            if ui.checkbox(&mut auto, "Automatically recommend RAM using available memory").changed() {
                auto_changed = true;
            }
            ui.horizontal_wrapped(|ui| {
                ui.label("Minecraft memory allocation");
                if ui.add_enabled(!auto, egui::Slider::new(&mut ram_value, 2..=8).suffix(" GB").fixed_decimals(0)).changed() {
                    ram_changed = true;
                }
            });
            ui.label(RichText::new(format!("Current allocation: {} GB  ·  Recommended: {} GB",
                if auto { recommended } else { ram_value }, recommended)).color(MUTED));
            if ui.button("Use recommended allocation").clicked() {
                reset = true;
            }
            ui.separator();
            ui.label(RichText::new("Garbage collector").semi().color(TEXT));
            ui.horizontal_wrapped(|ui| {
                for p in performance::JvmProfile::ALL {
                    let usable = p != performance::JvmProfile::GenerationalZgc || performance::zgc_available(java_major);
                    if ui.add_enabled(usable, egui::RadioButton::new(jvm_profile == p, p.label())).clicked() {
                        jvm_profile = p;
                        jvm_changed = true;
                    }
                }
            });
            if !performance::zgc_available(java_major) {
                ui.label(RichText::new(format!("Generational ZGC needs Java 21; this profile uses Java {}.", java_major)).color(MUTED).small());
            }
            ui.label(RichText::new("Generated JVM arguments").semi().color(TEXT));
            ui.add(egui::TextEdit::multiline(&mut jvm_preview)
                .desired_rows(4)
                .code_editor()
                .interactive(false));
        });

        if jvm_changed {
            self.settings.jvm_profile = jvm_profile;
            let _ = settings::save(&self.settings);
        }
        self.ram = ram_value.clamp(2, 8);
        if tier_changed {
            self.settings.tier_tuning = tier_tuning;
            self.settings.ram_gb = None;
            self.refresh_performance();
            let _ = settings::save(&self.settings);
        } else if reset || (auto_changed && auto) {
            self.settings.ram_gb = None;
            self.refresh_performance();
            let _ = settings::save(&self.settings);
        } else if auto_changed || ram_changed {
            self.settings.ram_gb = Some(self.ram);
            let _ = settings::save(&self.settings);
        }
        let class = performance::graphics_class(&self.hardware);
        let game_running = self.game.is_some();
        let mut apply_fps = false;
        let mut video_changed = false;
        let fps_note = self.fps_profile_note.clone();
        card(ui, Some("FPS graphics profile"), |ui| {
            ui.label(format!("Detected class: {}. Lowers render distance, particles, shadows and smooth lighting to cut GPU work.", class.label()));
            ui.label(RichText::new("Your other settings (FOV, keybinds, max FPS, v-sync) are kept, and options.txt is backed up first.").color(MUTED));
            if ui.add_enabled(!game_running, egui::Button::new("Apply FPS graphics profile")).clicked() {
                apply_fps = true;
            }
            if game_running {
                ui.label(RichText::new("Close Minecraft first; it rewrites these settings when it exits.").color(WARN));
            }
            video_changed = ui.checkbox(&mut self.settings.first_launch_video,
                "Set these automatically for a new profile (never overwrites options.txt)").changed();
            if let Some((good, text)) = &fps_note {
                ui.label(RichText::new(text).color(if *good { ACCENT } else { WARN }));
            }
        });
        if video_changed {
            let _ = settings::save(&self.settings);
        }
        if apply_fps {
            let result = apply_video_options(&game_dir(&self.mc_dir), &performance::fps_graphics_options(class));
            self.fps_profile_note = Some(match result {
                Ok(n) => (true, format!("Applied {} video settings.", n)),
                Err(e) => (false, e),
            });
        }
        let mut extras_changed = false;
        card(ui, Some("Extra performance mods"), |ui| {
            extras_changed = ui.checkbox(&mut self.settings.culling_extras, "Include More Culling and Sodium Extra").changed();
            ui.label(RichText::new("Takes effect the next time you click Install. Versions without a build are skipped.").color(MUTED).small());
        });
        if extras_changed {
            let on = self.settings.culling_extras;
            for m in self.mods.iter_mut().filter(|m| CULLING_EXTRAS.contains(&m.slug)) {
                m.on = on;
            }
            let _ = settings::save(&self.settings);
        }
        let mut play_changed = false;
        card(ui, Some("Interface performance"), |ui| {
            ui.horizontal_wrapped(|ui| {
                for mode in swift_core::uimode::UiMode::ALL {
                    play_changed |= ui.radio_value(&mut self.settings.ui_mode, mode, mode.label()).changed();
                }
            });
            let used = swift_core::uimode::resolve(self.settings.ui_mode, self.hardware.tier, performance::graphics_class(&self.hardware));
            ui.label(RichText::new(format!(
                "Auto uses Lite on entry-level computers. Lite keeps only short hover feedback, drops the button glow and uses a smaller background image. Using {} now.",
                if used == swift_core::uimode::Look::Lite { "Lite" } else { "Smooth" })).color(MUTED).small());
        });
        card(ui, Some("Memory"), |ui| {
            play_changed |= ui.checkbox(&mut self.settings.auto_free_ram, "Free the launcher's memory automatically when RAM is almost full").changed();
            ui.label(RichText::new("When the computer is 90% full or has under 800 MB free, Swift drops its cached pictures and lists and gives that memory back to Windows. It only frees Swift's own memory and never touches Minecraft or other programs.").color(MUTED).small());
        });
        card(ui, Some("While Minecraft runs"), |ui| {
            play_changed |= ui.checkbox(&mut self.settings.pause_while_playing,
                "Pause animations and background polling while Minecraft runs").changed();
            ui.horizontal_wrapped(|ui| {
                ui.label("After Minecraft starts");
                for choice in AfterLaunch::ALL {
                    play_changed |= ui.radio_value(&mut self.settings.after_launch, choice, choice.label()).changed();
                }
            });
            if self.settings.after_launch == AfterLaunch::Close {
                ui.label(RichText::new("After closing, Swift can no longer track or stop the game. The game keeps running.").color(WARN));
            }
        });
        if play_changed {
            let _ = settings::save(&self.settings);
        }
        let (mut priority_changed, mut gpu_changed) = (false, false);
        card(ui, Some("Windows tweaks"), |ui| {
            priority_changed = ui.checkbox(&mut self.settings.high_priority, "Run Minecraft with high CPU priority").changed();
            gpu_changed = ui.checkbox(&mut self.settings.gpu_preference, "Ask Windows to use the high-performance GPU").changed();
            ui.label(RichText::new("Applies from the next launch. High priority can make other apps feel slower. Turning the GPU option off removes the entries Swift added.").color(MUTED).small());
        });
        if gpu_changed && !self.settings.gpu_preference {
            if let Err(e) = forget_gpu_preferences(&self.mc_dir) {
                self.last_error = Some(e.clone());
                self.push_log(e);
            }
        }
        if priority_changed || gpu_changed {
            let _ = settings::save(&self.settings);
        }
        self.benchmark_card(ui);
        card(ui, Some("What this changes"), |ui| {
            ui.label("Swift selects a sensible Java heap size and applies the garbage-collector options chosen above.");
            ui.label(RichText::new("JVM tuning can help memory behavior and reduce avoidable pauses, but it cannot guarantee 300+ FPS. Frame rate depends heavily on the CPU, GPU, resolution, render distance, world, and installed mods.").color(MUTED));
        });
    }

    fn benchmark_card(&mut self, ui: &mut egui::Ui) {
        let running = self.bench.is_some();
        let modpack = self.active_pack().is_some();
        let worlds = benchmark::worlds(&game_dir(&self.mc_dir));
        let ready = self.busy.is_none() && self.game.is_none() && !modpack && self.status.is_some();
        let (mut save, mut start, mut cancel) = (false, false, false);
        card(ui, Some("Benchmark"), |ui| {
            ui.label("Runs each garbage collector in one of your worlds and records average FPS and 1% low (the average FPS of the slowest 1% of frames).");
            ui.label(RichText::new(benchmark::NOTES).color(MUTED).small());
            ui.horizontal_wrapped(|ui| {
                ui.label("PresentMon path");
                let edit = ui.add_enabled(!running, egui::TextEdit::singleline(&mut self.presentmon_input)
                    .desired_width(360.0).hint_text("empty = look in the launcher data folder"));
                if edit.lost_focus() {
                    let path = self.presentmon_input.trim().trim_matches('"').to_string();
                    let path = (!path.is_empty()).then_some(path);
                    if path != self.settings.presentmon_path {
                        self.settings.presentmon_path = path;
                        save = true;
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("World");
                let shown = self.bench_world.clone().filter(|w| worlds.contains(w))
                    .or_else(|| worlds.first().cloned());
                egui::ComboBox::from_id_salt("bench-world").width(240.0)
                    .selected_text(shown.unwrap_or_else(|| "no worlds yet".into()))
                    .show_ui(ui, |ui| {
                        for w in &worlds {
                            ui.selectable_value(&mut self.bench_world, Some(w.clone()), w);
                        }
                    });
            });
            save |= ui.checkbox(&mut self.settings.use_benchmarked, "Use my benchmarked flags").changed();
            ui.label(RichText::new("Applies to the Swift profile when a saved result matches this computer, Java and Minecraft version.").color(MUTED).small());
            ui.horizontal(|ui| {
                start = ui.add_enabled(ready, egui::Button::new("Run benchmark")).clicked();
                if running {
                    cancel = ui.button("Cancel").clicked();
                }
            });
            if modpack {
                ui.label(RichText::new("Select a Swift profile to run a benchmark.").color(WARN));
            }
            if let Some((good, text)) = &self.bench_note {
                ui.label(RichText::new(text).monospace().color(if *good { ACCENT } else { WARN }));
            }
        });
        if save {
            let _ = settings::save(&self.settings);
        }
        if start {
            // Drop a selection that belonged to another profile.
            self.bench_world = self.bench_world.take().filter(|w| worlds.contains(w));
            self.start_benchmark();
        }
        if cancel {
            self.cancel_benchmark();
        }
    }

    fn settings_page(&mut self, ui: &mut egui::Ui) {
        self.notice_banner(ui);
        self.updates_card(ui);

        let mut changed = false;
        card(ui, Some("General"), |ui| {
            if ui.checkbox(&mut self.settings.check_on_startup, "Check for updates when Swift Launcher starts").changed() {
                changed = true;
            }
            ui.horizontal_wrapped(|ui| {
                ui.label("Interface size");
                ui.spacing_mut().slider_width = (ui.available_width() - 150.0).clamp(70.0, 200.0);
                let mut pct = (self.settings.ui_scale * 100.0).round() as u32;
                if ui.add(egui::Slider::new(&mut pct, 80..=140).suffix("%")).changed() {
                    self.settings.ui_scale = pct as f32 / 100.0;
                    self.ctx.set_zoom_factor(self.settings.ui_scale);
                    changed = true;
                }
                if ui.small_button("Reset").clicked() {
                    self.settings.ui_scale = 1.0;
                    self.ctx.set_zoom_factor(1.0);
                    changed = true;
                }
            });
            ui.label(RichText::new("Tip: make it smaller on a small laptop screen. Ctrl and + / - also work.").color(MUTED).small());
        });
        if changed {
            let _ = settings::save(&self.settings);
        }

        card(ui, Some("About"), |ui| {
            ui.label(format!("{} {}", APP_NAME, APP_VERSION));
            ui.label(RichText::new(format!("Minecraft folder: {}", self.mc_dir.display())).color(MUTED).small());
            ui.label(RichText::new(format!("Launcher data: {}", settings::data_dir().display())).color(MUTED).small());
            ui.horizontal_wrapped(|ui| {
                if ui.button("Open launcher data folder").clicked() {
                    open_path(&settings::data_dir());
                }
                ui.hyperlink_to("GitHub", format!("https://github.com/{}", update::UPDATE_REPO));
            });
        });
    }

    fn updates_card(&mut self, ui: &mut egui::Ui) {
        let current = update::current_version();
        let mut action = UpdAction::None;
        let busy = self.busy.is_some();

        card(ui, Some("Updates"), |ui| {
            egui::Grid::new("versions").num_columns(2).spacing([20.0, 4.0]).show(ui, |ui| {
                ui.label(RichText::new("Current version").color(MUTED));
                ui.label(format!("v{}", current));
                ui.end_row();
                ui.label(RichText::new("Latest published release").color(MUTED));
                match (&self.latest, &self.upd) {
                    (Some(r), _) => ui.label(format!("v{}", r.version)),
                    (None, Upd::Checking) => ui.label(RichText::new("checking...").color(MUTED)),
                    (None, Upd::UpToDate) => ui.label(RichText::new("no releases yet").color(MUTED)),
                    _ => ui.label(RichText::new("not checked yet").color(MUTED)),
                };
                ui.end_row();
            });

            ui.horizontal_wrapped(|ui| {
                match &self.upd {
                    Upd::Checking => {
                        ui.spinner();
                        ui.label("Checking for updates...");
                    }
                    Upd::UpToDate => {
                        dot(ui, ACCENT, true);
                        ui.label("You're on the latest published release.");
                    }
                    Upd::Available => {
                        dot(ui, ACCENT, true);
                        ui.label(RichText::new("A new version is available.").color(ACCENT));
                    }
                    Upd::Downloading { done, total } => {
                        ui.spinner();
                        ui.label(format!("Downloading and verifying... {}", if *total > 0 { format!("{} / {}", mb(*done), mb(*total)) } else { mb(*done) }));
                    }
                    Upd::Ready(_) => {
                        dot(ui, ACCENT, true);
                        ui.label(RichText::new("Downloaded and verified. Click Relaunch Launcher to apply the update.").color(ACCENT));
                    }
                    Upd::Idle => {
                        dot(ui, MUTED, false);
                        ui.label(RichText::new("Not checked yet.").color(MUTED));
                    }
                }
            });
            if let Upd::Downloading { done, total } = &self.upd {
                let f = if *total > 0 { *done as f32 / *total as f32 } else { 0.0 };
                slim_bar(ui, f);
            }
            if let Some(e) = &self.upd_error {
                ui.label(RichText::new(e).color(BAD).small());
            }
            if let Err(e) = &self.can_update {
                ui.label(RichText::new(e).color(WARN).small());
            }

            // A newer release that has nothing we can install on this computer.
            if let (Some(r), Upd::Available) = (&self.latest, &self.upd) {
                if r.asset.is_none() || r.checksums.is_none() {
                    ui.label(RichText::new("This release has no verified download for your system.").color(WARN).small());
                    ui.hyperlink_to("Open release page", &r.page_url);
                }
            }

            ui.horizontal_wrapped(|ui| {
                let idle = !matches!(self.upd, Upd::Checking | Upd::Downloading { .. });
                if ui.add_enabled(idle, egui::Button::new("Check for Updates")).clicked() {
                    action = UpdAction::Check;
                }
                let can_download = matches!(self.upd, Upd::Available)
                    && self.can_update.is_ok()
                    && self.latest.as_ref().map_or(false, |r| r.asset.is_some() && r.checksums.is_some());
                if matches!(self.upd, Upd::Available | Upd::Downloading { .. }) && ui.add_enabled(can_download, primary_button("Download Update")).clicked() {
                    action = UpdAction::Download;
                }
                if matches!(self.upd, Upd::Ready(_)) {
                    let resp = ui.add_enabled(!busy, primary_button("Relaunch Launcher"));
                    if resp.clicked() {
                        action = UpdAction::Restart;
                    }
                    if busy {
                        resp.on_disabled_hover_text("Wait for the current install to finish first.");
                    }
                }
            });

            if let Some(r) = &self.latest {
                if r.is_newer_than(&current) && !r.notes.is_empty() {
                    egui::CollapsingHeader::new(format!("What's new in v{}", r.version)).default_open(true).show(ui, |ui| {
                        egui::ScrollArea::vertical().max_height(150.0).auto_shrink([false, true]).show(ui, |ui| {
                            ui.label(RichText::new(update::plain_notes(&r.notes)).color(Color32::from_rgb(200, 204, 212)).size(14.0));
                        });
                    });
                }
            }
        });

        match action {
            UpdAction::Check => self.start_check(),
            UpdAction::Download => self.start_download(),
            UpdAction::Restart => self.restart_to_update(),
            UpdAction::None => {}
        }
    }
    fn profiles_window(&mut self, ctx: &egui::Context) {
        if !self.profiles_open {
            design::glass_closed(ctx, "account");
            return;
        }
        let mut open = self.profiles_open;
        let mut save_offline = false;
        let mut start_login = false;
        let mut sign_out = false;
        let window = egui::Window::new("Account")
            .open(&mut open)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .collapsible(false)
            .resizable(false)
            .default_width(360.0);
        design::glass_window(ctx, "account", window, |ui| {
                ui.label(RichText::new("Choose how you sign in.").color(MUTED));
                ui.add_space(8.0);
                if let Some(account) = &self.microsoft_account {
                    ui.label(RichText::new(format!("Signed in as {}", account.username)).semi().color(TEXT));
                    if ui.button("Sign out of Microsoft").clicked() { sign_out = true; }
                } else {
                    ui.label(RichText::new("Sign in with Microsoft to play online with your Minecraft Java account.").color(MUTED).small());
                    if ui.add_enabled(!self.auth_busy && !self.auth_restoring, egui::Button::new("Continue with Microsoft").fill(ACCENT)).clicked() {
                        start_login = true;
                    }
                    if self.auth_restoring {
                        ui.horizontal(|ui| { ui.spinner(); ui.label(RichText::new("Signing you back in...").color(MUTED).small()); });
                    }
                    if self.auth_busy {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new("Waiting for Microsoft sign-in in your browser...").color(MUTED).small());
                        });
                    }
                }
                if let Some(error) = &self.auth_error {
                    ui.label(RichText::new(error).color(BAD).small());
                }
                ui.add_space(8.0);
                ui.add_enabled(false, egui::Button::new("Sign in with Ely.by"));
                ui.label(RichText::new("Ely.by sign-in is not available yet.").color(MUTED).small());
                ui.separator();
                ui.label(RichText::new("Offline profile").semi().color(TEXT));
                ui.label(RichText::new("Use a local player name for offline play.").color(MUTED).small());
                ui.text_edit_singleline(&mut self.offline_username);
                if ui.button("Save offline profile").clicked() { save_offline = true; }
            });
        self.profiles_open = open;
        if save_offline {
            self.remember_choices();
            self.notice = Some(Notice { good: true, text: format!("Offline profile saved as {}.", self.offline_username) });
            self.profiles_open = false;
        }
        if sign_out { self.sign_out_microsoft(); }
        if start_login { self.start_microsoft_login(); }
    }

}

impl eframe::App for App {
    /// Also runs while the window is minimized, which `ui` does not.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain();
        design::set_look(ctx, swift_core::uimode::resolve(
            self.settings.ui_mode, self.hardware.tier, performance::graphics_class(&self.hardware)));
        if let Some(stats) = &mut self.frame_stats {
            if let Some(summary) = stats.record(ctx.input(|i| i.time)) {
                eprintln!("{}", summary);
            }
        }
        self.trim_memory(ctx);
        design::set_game_running(ctx, self.game.is_some() || self.bench.is_some());
        let hidden = ctx.input(|i| !i.focused || i.viewport().minimized.unwrap_or(false));
        design::set_paused(ctx, hidden || !game_watch::should_animate(self.settings.pause_while_playing, self.game.is_some() || self.bench.is_some()));
    }

    /// Closing the launcher must not leave a benchmark's game or PresentMon running.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some((cancel, worker)) = self.bench.take() {
            cancel.store(true, Ordering::SeqCst);
            let _ = worker.join();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.fit_window(&ctx);
        if self.page == Page::Mods { self.ensure_mods(); }
        let size = ui.max_rect().size();
        let k = (size.x / design::DESIGN.x).min(size.y / design::DESIGN.y).max(0.55);
        egui::Panel::left("sidebar")
            .exact_size(design::SIDEBAR * k)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.design_sidebar(ui, k));
        let home = self.page == Page::Home;
        let margin = if home { egui::Margin::ZERO } else { egui::Margin::symmetric(28, 18) };
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(margin))
            .show(ui, |ui| {
                // Each page fades in when it is opened.
                ui.multiply_opacity(design::appear(ui.ctx(), "page", self.page as u8));
                if home {
                    self.design_home(ui, k);
                    return;
                }
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.set_max_width(ui.available_width().min(1100.0));
                    self.notice_banner(ui);
                    self.update_banner(ui);
                    match self.page {
                        Page::Home => {}
                        Page::Profiles => self.profiles_page(ui),
                        Page::Mods => self.mods_page(ui),
                        Page::Performance => self.performance_page(ui),
                        Page::Settings => self.settings_page(ui),
                        Page::About => self.about_page(ui),
                    }
                });
                self.design_stop_dialog(ui.ctx());
            });
        self.profiles_window(&ctx);
    }

}

fn main() -> eframe::Result {
    // Started as the update helper? Do the swap and exit; no window.
    let args: Vec<String> = std::env::args().collect();
    if let Some(parsed) = update::parse_apply_args(&args) {
        if let Ok(a) = parsed {
            let _ = update::apply_update(&a, &update::ApplyConfig::default(), &update::updates_dir());
        }
        return Ok(());
    }

    use base64::Engine as _;
    let icon_bytes = base64::engine::general_purpose::STANDARD
        .decode(include_str!("../assets/swift-icon.png.b64").trim())
        .expect("embedded Swift Launcher icon is valid base64");
    let icon_image = image::load_from_memory(&icon_bytes)
        .expect("embedded Swift Launcher icon is a valid image")
        .to_rgba8();
    let (icon_width, icon_height) = icon_image.dimensions();
    let window_icon = egui::IconData {
        rgba: icon_image.into_raw(),
        width: icon_width,
        height: icon_height,
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Swift Launcher")
            .with_icon(std::sync::Arc::new(window_icon))
            .with_inner_size([1280.0, 720.0])
            .with_min_inner_size([900.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native("Swift Launcher", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}
