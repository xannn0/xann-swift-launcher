//! Swift Launcher - window app. Same engine as `swift-launcher-cli`.
#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

use eframe::egui::{self, Color32, RichText};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Child;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use swift_core::mods::{self, Extra, ModHit};
use swift_core::settings::{self, Settings};
use swift_core::update::{self, Release, Source, Staged};
use swift_core::*;

const ACCENT: Color32 = Color32::from_rgb(125, 82, 255);
const WARN: Color32 = Color32::from_rgb(245, 190, 96);
const BAD: Color32 = Color32::from_rgb(242, 96, 124);
const MUTED: Color32 = Color32::from_rgb(169, 160, 198);
const TEXT: Color32 = Color32::from_rgb(247, 244, 255);
const BG: Color32 = Color32::from_rgb(13, 10, 26);
const SURFACE: Color32 = Color32::from_rgb(28, 22, 48);
const BORDER: Color32 = Color32::from_rgb(69, 54, 105);
const INK: Color32 = Color32::from_rgb(20, 13, 39);

enum Msg {
    Versions(Res<Vec<String>>),
    Log(String),
    Progress(f32),
    Finished { what: Task, result: Res<()> },
    Launched(Res<Child>),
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
}

#[derive(Clone, Copy, PartialEq)]
enum Task {
    Install,
    Remove,
    Launch,
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Home,
    Mods,
    Settings,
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
    profiles_open: bool,
    ram: u32,
    recommended_ram: u32,
    mods: Vec<ModChoice>,
    busy: Option<Task>,
    game_process: Option<Child>,
    progress: f32,
    log: Vec<String>,
    last_error: Option<String>,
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
        let settings = settings::load();
        cc.egui_ctx.set_zoom_factor(settings.ui_scale);
        let (tx, rx) = channel();
        let mc_dir = minecraft_dir();
        let recommended_ram = recommended_ram_gb(total_ram_gb());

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
            profiles_open: false,
            ram: settings.ram_gb.unwrap_or(recommended_ram),
            recommended_ram,
            mods: MODS.iter().map(|m| ModChoice { slug: m.0, label: m.1, about: m.2, on: true }).collect(),
            busy: None,
            game_process: None,
            progress: 0.0,
            log: Vec::new(),
            last_error: None,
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
        app.extras = mods::list_extras(&game_dir(&app.mc_dir));
        app.resource_installed = resource_packs::list_installed(&game_dir(&app.mc_dir));
        app.modpack_installed = modpacks::list_installed(&app.mc_dir);
        app.load_versions();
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
        self.status.as_ref().map(|s| s.game_version.clone()).unwrap_or_else(|| self.selected.clone())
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
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let result = mods::search(&Net::new(), &Config::from_env(), &query, &game, offset);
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
        let dir = game_dir(&self.mc_dir);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let (log_tx, log_ctx) = (tx.clone(), ctx.clone());
            let log = move |message: &str| {
                let _ = log_tx.send(Msg::ModActivity(message.to_string()));
                log_ctx.request_repaint();
            };
            let result = mods::install_extra(&Net::new(), &Config::from_env(), &dir, &game, &hit_slug, &title, &log).map(Some);
            let _ = tx.send(Msg::ModDone { result });
            ctx.request_repaint();
        });
    }

    fn start_mod_remove(&mut self, slug: String) {
        if self.mod_busy.is_some() {
            return;
        }
        self.mod_busy = Some(slug.clone());
        let dir = game_dir(&self.mc_dir);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let result = mods::remove_extra(&dir, &slug, &|_| {}).map(|_| None);
            let _ = tx.send(Msg::ModDone { result });
            ctx.request_repaint();
        });
    }

    fn start_install(&mut self) {
        let version = self.selected.clone();
        if version.is_empty() || self.busy.is_some() {
            return;
        }
        let mut opt = Options::new(self.mc_dir.clone());
        opt.version = Some(version);
        opt.ram = Some(self.ram);
        self.remember_choices();
        opt.mods = self.mods.iter().filter(|m| m.on).map(|m| m.slug.to_string()).collect();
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

    fn start_launch(&mut self) {
        if self.busy.is_some() || self.status.is_none() {
            return;
        }
        let username = self.offline_username.clone();
        let ram = self.ram;
        self.remember_choices();
        let dir = self.mc_dir.clone();
        self.begin(Task::Launch);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let result = launch_offline(&dir, &username, ram);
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
            self.log.push(format!("Could not save your settings: {}", e));
        }
    }

    fn stop_game(&mut self) {
        self.confirm_stop = false;
        if let Some(mut child) = self.game_process.take() {
            match child.kill() {
                Ok(()) => { let _ = child.wait(); self.log.push("Minecraft stopped.".into()); }
                Err(e) => { self.last_error = Some(format!("Could not stop Minecraft: {}", e)); self.game_process = Some(child); }
            }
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
                    self.extras = mods::list_extras(&game_dir(&self.mc_dir));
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
                    self.resource_installed = resource_packs::list_installed(&game_dir(&self.mc_dir));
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
                }
                Msg::ModpackDone { result } => {
                    self.modpack_busy = None;
                    self.modpack_activity = None;
                    match result { Ok(_) => self.modpack_error = None, Err(e) => self.modpack_error = Some(e) }
                    self.modpack_installed = modpacks::list_installed(&self.mc_dir);
                }
                Msg::ModIcon { slug, bytes } => {
                    if let Some(bytes) = bytes {
                        if let Ok(decoded) = image::load_from_memory(&bytes) {
                            let rgba = decoded.thumbnail(96, 96).to_rgba8();
                            let size = [rgba.width() as usize, rgba.height() as usize];
                            let color = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                            let texture = self.ctx.load_texture(
                                format!("mod-icon-{}", slug),
                                color,
                                egui::TextureOptions::LINEAR,
                            );
                            self.mod_icons.insert(slug, texture);
                        }
                    }
                }
                Msg::Log(l) => self.log.push(l),
                Msg::Progress(p) => self.progress = p,
                Msg::Launched(result) => {
                    self.busy = None;
                    match result {
                        Ok(child) => { self.game_process = Some(child); self.last_error = None; }
                        Err(e) => { self.last_error = Some(e.clone()); self.log.push(format!("Error: {}", e)); }
                    }
                }
                Msg::Finished { what, result } => {
                    self.busy = None;
                    self.status = installed_status(&self.mc_dir);
                    self.extras = mods::list_extras(&game_dir(&self.mc_dir));
                    self.mod_game.clear(); // re-run the mod search for the new version
                    match result {
                        Ok(()) => self.progress = if what == Task::Install { 1.0 } else { 0.0 },
                        Err(e) => {
                            self.progress = 0.0;
                            self.log.push(format!("Error: {}", e));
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
        let mut exited = false;
        if let Some(child) = self.game_process.as_mut() {
            match child.try_wait() {
                Ok(Some(_)) => exited = true,
                Ok(None) => {}
                Err(e) => {
                    self.last_error = Some(format!("Could not monitor Minecraft: {}", e));
                    exited = true;
                }
            }
        }
        if exited {
            self.game_process = None;
            self.confirm_stop = false;
            self.ctx.request_repaint();
        } else if self.game_process.is_some() {
            // Keep checking the child even when the launcher is otherwise idle.
            self.ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
    }

    /// Fit the window to the screen the first time we learn its size (small laptops).
    fn fit_window(&mut self, ctx: &egui::Context) {
        if self.sized {
            return;
        }
        if let Some(m) = ctx.input(|i| i.viewport().monitor_size) {
            self.sized = true;
            let w = (m.x * 0.92).clamp(360.0, 980.0);
            let h = (m.y * 0.86).clamp(400.0, 620.0);
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(w, h)));
        }
    }
}

// -------------------------------------------------------------------- widgets

fn setup_style(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = Color32::from_rgb(13, 10, 26);
    v.window_fill = Color32::from_rgb(20, 15, 35);
    v.extreme_bg_color = Color32::from_rgb(8, 6, 18);
    v.faint_bg_color = Color32::from_rgb(34, 26, 58);
    v.selection.bg_fill = ACCENT.linear_multiply(0.38);
    v.hyperlink_color = ACCENT;
    v.widgets.noninteractive.bg_fill = Color32::from_rgb(22, 17, 39);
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
    v.window_corner_radius = 16.into();
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(14.0, 12.0);
        s.spacing.button_padding = egui::vec2(17.0, 10.0);
        s.spacing.interact_size.y = 34.0;
        s.spacing.scroll.bar_width = 7.0;
    });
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
                ui.label(RichText::new(t.to_uppercase()).size(11.0).color(MUTED));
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
    egui::Button::new(RichText::new(text.to_string()).size(15.0).strong().color(TEXT)).fill(ACCENT).corner_radius(8)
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
    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("ϟ").size(28.0).strong().color(ACCENT));
            ui.vertical(|ui| {
                ui.label(RichText::new("Swift Launcher").size(20.0).strong().color(TEXT));
                ui.label(RichText::new("MINECRAFT PERFORMANCE CLIENT").size(9.0).color(MUTED));
            });
            ui.add_space(24.0);
            if tab(ui, "Home", self.page == Page::Home, false) { self.page = Page::Home; }
            if tab(ui, "Explore", self.page == Page::Mods, false) { self.page = Page::Mods; }
            if tab(ui, "Settings", self.page == Page::Settings, self.update_available()) { self.page = Page::Settings; }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let account = if self.offline_username.trim().is_empty() { "Account" } else { self.offline_username.trim() };
                if ui.button(RichText::new(format!("◉  {}  ▾", account)).color(TEXT)).clicked() {
                    self.profiles_open = true;
                }
            });
        });
    }

    /// Left navigation used on wide windows.
    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(18.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("ϟ").size(34.0).strong().color(ACCENT));
            ui.vertical(|ui| {
                ui.label(RichText::new("Swift").size(21.0).strong().color(TEXT));
                ui.label(RichText::new("Launcher").size(14.0).color(MUTED));
            });
        });
        ui.add_space(30.0);
        let badge = self.update_available();
        for (page, name, glyph) in [(Page::Home, "Home", "⌂"), (Page::Mods, "Explore", "◈"), (Page::Settings, "Settings", "⚙")] {
            let selected = self.page == page;
            let fill = if selected { Color32::from_rgb(48, 36, 91) } else { Color32::TRANSPARENT };
            let color = if selected { TEXT } else { MUTED };
            let response = ui.add_sized([ui.available_width(), 48.0],
                egui::Button::new(RichText::new(format!("{}   {}", glyph, name)).size(15.0).color(color))
                    .fill(fill).stroke(egui::Stroke::NONE).corner_radius(12));
            if response.clicked() { self.page = page; }
            if page == Page::Settings && badge { ui.label(RichText::new("Update available").size(10.0).color(ACCENT)); }
            ui.add_space(5.0);
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.label(RichText::new(format!("v{}", APP_VERSION)).size(11.0).color(MUTED));
        });
    }

    fn hero(&mut self, ui: &mut egui::Ui) {
        let rect = ui.max_rect();
        let mut mesh = egui::Mesh::default();
        let (top, bottom) = (Color32::from_rgb(35, 25, 72), Color32::from_rgb(13, 11, 25));
        let i = mesh.vertices.len() as u32;
        for (pos, col) in [(rect.left_top(), top), (rect.right_top(), Color32::from_rgb(27, 20, 56)), (rect.right_bottom(), bottom), (rect.left_bottom(), bottom)] {
            mesh.vertices.push(egui::epaint::Vertex { pos, uv: egui::epaint::WHITE_UV, color: col });
        }
        mesh.indices.extend([i, i + 1, i + 2, i, i + 2, i + 3]);
        ui.painter().add(mesh);
        // Layered pixel terrain and a softly animated violet atmosphere.
        let time = ui.input(|i| i.time) as f32;
        if self.game_process.is_none() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
        }
        let painter = ui.painter();
        let block = (rect.width() / 30.0).clamp(16.0, 34.0);
        for layer in 0..3 {
            let base_y = rect.top() + rect.height() * (0.72 + layer as f32 * 0.075);
            for n in 0..32 {
                let x = rect.left() + n as f32 * (rect.width() / 31.0);
                let wave = ((n as f32 * 1.45 + layer as f32 * 2.0).sin() * 0.5 + 0.5) * rect.height() * 0.09;
                let height = block * (1.0 + ((n * 7 + layer * 3) % 5) as f32 * 0.65) + wave;
                let shade = layer as u8 * 5;
                let color = Color32::from_rgb(19 + shade, 13 + shade, 39 + shade * 2);
                let terrain = egui::Rect::from_min_size(
                    egui::pos2(x, base_y - height),
                    egui::vec2(block + 2.0, height + rect.height() * 0.4),
                );
                painter.rect_filled(terrain, 1, color);
                if layer == 0 && n % 3 == 0 {
                    let crown = egui::Rect::from_min_size(
                        egui::pos2(x - block * 0.2, base_y - height - block * 0.55),
                        egui::vec2(block * 1.4, block * 0.72),
                    );
                    painter.rect_filled(crown, 2, Color32::from_rgb(47, 30, 91));
                }
            }
        }
        for n in 0..28 {
            let seed = n as f32;
            let x = rect.left() + ((seed * 0.618).fract()) * rect.width();
            let y = rect.top() + ((seed * 0.371 + time * 0.012).fract()) * rect.height() * 0.62;
            let pulse = 0.18 + ((time * 0.8 + seed).sin() * 0.5 + 0.5) * 0.42;
            let size = 1.5 + (seed % 3.0);
            painter.circle_filled(egui::pos2(x, y), size, ACCENT.linear_multiply(pulse));
        }
        for (fx, fy, sz, alpha) in [
            (0.76, 0.20, 150.0, 0.08),
            (0.88, 0.38, 86.0, 0.06),
            (0.56, 0.29, 58.0, 0.05),
        ] {
            let drift = (time * 0.35 + fx * 8.0).sin() * 5.0;
            let center = egui::pos2(
                rect.left() + rect.width() * fx + drift,
                rect.top() + rect.height() * fy,
            );
            let r = egui::Rect::from_center_size(center, egui::vec2(sz, sz));
            painter.rect_filled(r, 8, ACCENT.linear_multiply(alpha));
        }

        egui::Frame::new().inner_margin(egui::Margin::same(22)).show(ui, |ui| {
            ui.set_min_size(egui::vec2(ui.available_width(), 340.0));
            ui.add_space(18.0);
            ui.label(RichText::new("SWIFT  /  PERFORMANCE LAUNCHER").size(11.0).strong().color(ACCENT));
            ui.label(RichText::new("Your game.\nYour pace.").size(34.0).strong().color(TEXT));
            ui.label(RichText::new("A cleaner way to install, manage, and launch Minecraft.").size(14.0).color(MUTED));
            ui.add_space(18.0);
            self.home_top(ui);
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                ui.scope(|ui| {
                    ui.set_max_width(380.0);
                    self.action_bar(ui);
                });
                ui.add_space(6.0);
                let sub = match &self.status {
                    Some(s) => format!("Installed  -  {} mods  -  Fabric + Sodium", s.mod_files.len()),
                    None => "Not installed yet  -  Fabric + Sodium".to_string(),
                };
                ui.label(RichText::new(sub).size(14.0).color(MUTED));
                let title = if self.selected.is_empty() { "Swift".to_string() } else { format!("{}-Swift", self.selected) };
                ui.label(RichText::new(title).size(40.0).strong().color(TEXT));
            });
        });
    }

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
                            .strong()
                            .color(ACCENT));
                        ui.label(RichText::new("A new version is ready to download.")
                            .size(12.0)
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
                    ui.add(egui::ProgressBar::new(fraction).fill(ACCENT).show_percentage());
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

    fn home(&mut self, ui: &mut egui::Ui) {
        self.hero(ui);
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("YOUR PROFILES").size(12.0).strong().color(MUTED));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button(RichText::new("Manage profiles →").color(ACCENT)).clicked() { self.profiles_open = true; }
            });
        });
        ui.add_space(8.0);
        let installed_packs = self.modpack_installed.clone();
        egui::Grid::new("swift_profile_cards").num_columns(2).spacing([12.0, 10.0]).show(ui, |ui| {
            let mut columns = 0usize;
            card(ui, None, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("ϟ").size(27.0).strong().color(ACCENT));
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Swift Fabric Profile").strong().color(TEXT));
                        let detail = self.status.as_ref().map(|s| format!("Minecraft {} · Fabric", s.game_version)).unwrap_or_else(|| "Not installed".into());
                        ui.label(RichText::new(detail).small().color(MUTED));
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.small_button("Explore").clicked() { self.page = Page::Mods; self.download_tab = DownloadTab::Mods; }
                    if ui.small_button("Settings").clicked() { self.page = Page::Settings; }
                });
            });
            columns += 1;
            for pack in &installed_packs {
                card(ui, None, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("▦").size(26.0).color(ACCENT));
                        ui.vertical(|ui| {
                            ui.label(RichText::new(&pack.title).strong().color(TEXT));
                            ui.label(RichText::new(format!("Minecraft {} · {}", pack.minecraft_version, pack.loader)).small().color(MUTED));
                        });
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.small_button("Explore").clicked() { self.page = Page::Mods; self.download_tab = DownloadTab::Modpacks; }
                        if ui.small_button("Settings").clicked() { self.page = Page::Settings; }
                    });
                });
                columns += 1;
                if columns % 2 == 0 { ui.end_row(); }
            }
            if installed_packs.is_empty() {
                card(ui, None, |ui| {
                    ui.label(RichText::new("No additional profiles yet").strong().color(TEXT));
                    ui.label(RichText::new("Explore Modrinth modpacks to add another profile.").small().color(MUTED));
                    if ui.small_button("Explore Modpacks").clicked() { self.page = Page::Mods; self.download_tab = DownloadTab::Modpacks; }
                });
                columns += 1;
            }
            if columns % 2 != 0 { ui.end_row(); }
        });
        if self.status.is_none() { ui.add_space(10.0); self.home_body(ui); }
    }

    fn home_top(&mut self, ui: &mut egui::Ui) {
        self.notice_banner(ui);
        self.update_banner(ui);


        if !self.launcher_found() {
            card(ui, None, |ui| {
                ui.label(RichText::new("Minecraft Launcher not set up yet").color(WARN));
                ui.label("Open the official Minecraft Launcher once and sign in, close it, then press Install.");
                ui.label(RichText::new(self.mc_dir.display().to_string()).color(MUTED).small());
            });
        }
    }

    fn home_body(&mut self, ui: &mut egui::Ui) {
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
                    ui.add(egui::Slider::new(&mut self.ram, 2..=8).suffix(" GB"));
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
                        ui.label(RichText::new(line).monospace().size(11.5).color(color));
                    }
                });
            });
        }

        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(!busy, egui::Button::new("Open game folder")).clicked() {
                open_path(&game_dir(&self.mc_dir));
            }
            let text = if self.confirm_remove { "Click again to confirm" } else { "Remove Swift" };
            let color = if self.confirm_remove { BAD } else { TEXT };
            let resp = ui.add_enabled(!busy && (self.status.is_some() || self.confirm_remove), egui::Button::new(RichText::new(text).color(color)));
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

    /// Pinned at the bottom of the Home page so Install is always reachable on short screens.
    fn action_bar(&mut self, ui: &mut egui::Ui) {
        let busy = self.busy.is_some();
        if busy || self.progress > 0.0 { ui.add(egui::ProgressBar::new(self.progress).fill(ACCENT).show_percentage()); }
        if self.status.is_none() {
            let ready = matches!(self.versions, Versions::Ready(_)) && !self.selected.is_empty();
            let install = primary_button(if busy { "Installing..." } else { "Install Swift" }).min_size(egui::vec2(ui.available_width(), 48.0));
            if ui.add_enabled(ready && !busy, install).clicked() { self.start_install(); }
        } else {
            let running = self.game_process.is_some();
            let label = if self.busy == Some(Task::Launch) { "Starting Minecraft..." } else if running { "STOP" } else { "▶  PLAY" };
            let launch = egui::Button::new(RichText::new(label).size(21.0).strong().color(Color32::WHITE))
                .fill(if running { BAD } else { ACCENT }).corner_radius(14).min_size(egui::vec2(ui.available_width(), 54.0));
            if ui.add_enabled(!busy, launch).clicked() {
                if running { self.confirm_stop = true; } else { self.start_launch(); }
            }
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("or explore other profiles and modpacks").size(11.5).color(MUTED));
                if ui.small_button(RichText::new("Explore →").color(ACCENT)).clicked() { self.page = Page::Mods; }
            });
        }
        if self.confirm_stop {
            card(ui, Some("Stop Minecraft?"), |ui| {
                ui.label(RichText::new("Force-stopping can interrupt saving and may lose unsaved world progress. Close Minecraft normally if possible.").color(WARN).small());
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() { self.confirm_stop = false; }
                    if ui.add(egui::Button::new("Stop anyway").fill(BAD)).clicked() { self.stop_game(); }
                });
            });
        }
        if self.busy == Some(Task::Launch) { ui.horizontal(|ui| { ui.spinner(); ui.label(RichText::new("Starting Minecraft...").color(MUTED).small()); }); }
        else if self.game_process.is_some() { ui.label(RichText::new("Minecraft is running.").color(ACCENT).small()); }
        if let Some(e) = &self.last_error { ui.label(RichText::new(e).color(BAD).small()); }
    }

    fn mods_page(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.label(RichText::new("DOWNLOAD CENTER").size(11.0).strong().color(ACCENT));
        ui.label(RichText::new("Your Minecraft library").size(30.0).strong().color(TEXT));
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
        ui.label(RichText::new(format!("Browse compatible Fabric mods for Minecraft {}.", game)).color(MUTED).small());
        ui.add_space(8.0);
        let mut search = false;
        ui.horizontal_wrapped(|ui| {
            let w = (ui.available_width() - 280.0).max(120.0);
            let r = ui.add(egui::TextEdit::singleline(&mut self.mod_query).hint_text("Search Modrinth mods...").desired_width(w));
            if (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) { search = true; }
            ui.add_enabled(false, egui::Button::new(RichText::new("Fabric  ▾").color(TEXT)).fill(SURFACE).stroke(egui::Stroke::new(1.0, BORDER)));
            ui.add_enabled(false, egui::Button::new(RichText::new("Modrinth  ▾").color(TEXT)).fill(SURFACE).stroke(egui::Stroke::new(1.0, BORDER)));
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
                ui.add(egui::ProgressBar::new(fraction).fill(ACCENT).show_percentage());
            }
        }
        if !self.extras.is_empty() {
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
        }
        let builtin: Vec<&str> = MODS.iter().map(|m| m.0).collect();
        for h in self.mod_hits.iter().filter(|_| !self.show_installed_only) {
            let icon = self.mod_icons.get(&h.slug);
            card(ui, None, |ui| {
                ui.horizontal(|ui| {
                    project_icon(ui, icon, &h.title, 52.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 110.0).max(100.0));
                        ui.label(RichText::new(&h.title).size(15.0).color(TEXT));
                        ui.label(RichText::new(format!("by {}  -  {} downloads", h.author, human_count(h.downloads))).color(MUTED).small());
                        let d: String = h.description.chars().take(150).collect();
                        ui.label(RichText::new(d).color(Color32::from_rgb(190, 194, 204)).small());
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let mine = self.extras.iter().find(|e| e.slug == h.slug);
                        if busy.as_deref() == Some(h.slug.as_str()) {
                            ui.spinner();
                        } else if builtin.contains(&h.slug.as_str()) {
                            ui.label(RichText::new("In Swift").color(ACCENT).small());
                        } else if mine.is_some() {
                            ui.label(RichText::new("Installed").color(ACCENT).small());
                        } else if ui.add_enabled(busy.is_none(), egui::Button::new(RichText::new("Install").strong().color(TEXT)).fill(ACCENT)).clicked() {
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
        ui.label(RichText::new(title).size(24.0).strong().color(TEXT));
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
        if self.modpack_busy.is_some() || self.game_process.is_some() { return; }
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
        if self.busy.is_some() || self.game_process.is_some() { return; }
        let username = self.offline_username.clone();
        let ram = self.ram;
        self.remember_choices();
        let mc_dir = self.mc_dir.clone();
        self.begin(Task::Launch);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let result = modpacks::launch_offline(&mc_dir, &pack, &username, ram);
            let _ = tx.send(Msg::Launched(result));
            ctx.request_repaint();
        });
    }

    fn modpacks_page(&mut self, ui: &mut egui::Ui) {
        let mut wanted: Vec<(String, String)> = self.modpack_hits.iter().map(|h| (h.slug.clone(), h.icon_url.clone())).collect();
        wanted.extend(self.modpack_installed.iter().map(|p| (p.slug.clone(), String::new())));
        self.load_icons(wanted);
        let game = self.target_game();
        ui.label(RichText::new("Modpacks").size(22.0).color(TEXT));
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
                            if ui.add_enabled(self.busy.is_none() && self.game_process.is_none(), egui::Button::new("Play").fill(ACCENT).corner_radius(8)).clicked() {
                                launch = Some(pack.clone());
                            }
                            let key = format!("{}-{}", pack.slug, pack.minecraft_version);
                            let asking = self.confirm_pack_remove.as_ref() == Some(&key);
                            let label = if asking { "Delete pack and its worlds" } else { "Remove" };
                            let idle = self.busy.is_none() && self.modpack_busy.is_none() && self.game_process.is_none();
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
                ui.add(egui::ProgressBar::new(done).fill(ACCENT).show_percentage());
            }
        }
        let mut install = None;
        for pack in &self.modpack_hits {
            card(ui, None, |ui| {
                ui.horizontal(|ui| {
                    project_icon(ui, self.mod_icons.get(&pack.slug), &pack.title, 52.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 110.0).max(100.0));
                        ui.label(RichText::new(&pack.title).size(15.0).color(TEXT));
                        ui.label(RichText::new(format!("by {} · {} downloads", pack.author, human_count(pack.downloads))).color(MUTED).small());
                        ui.label(RichText::new(pack.description.chars().take(140).collect::<String>()).color(MUTED).small());
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.modpack_busy.as_deref() == Some(pack.slug.as_str()) { ui.spinner(); }
                        else if self.modpack_installed.iter().any(|p| p.slug == pack.slug) { ui.label(RichText::new("Installed").color(ACCENT).small()); }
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
        let game = self.target_game();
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
        let game = self.target_game();
        if self.resource_busy.is_some() || game.is_empty() { return; }
        self.resource_busy = Some(slug.clone());
        self.resource_error = None;
        let dir = game_dir(&self.mc_dir);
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
        let dir = game_dir(&self.mc_dir);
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
        let game = self.target_game();
        ui.label(RichText::new("Resource Packs").size(22.0).color(TEXT));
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
            if let Some(fraction) = activity_fraction(self.resource_activity.as_deref().unwrap_or("")) { ui.add(egui::ProgressBar::new(fraction).fill(ACCENT).show_percentage()); }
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
                        ui.label(RichText::new(&pack.title).size(15.0).color(TEXT));
                        ui.label(RichText::new(format!("by {} · {} downloads", pack.author, human_count(pack.downloads))).color(MUTED).small());
                        ui.label(RichText::new(pack.description.chars().take(140).collect::<String>()).color(MUTED).small());
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.resource_busy.as_deref() == Some(pack.slug.as_str()) { ui.spinner(); }
                        else if self.resource_installed.iter().any(|p| p.slug == pack.slug) { ui.label(RichText::new("Installed").color(ACCENT).small()); }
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
                ui.add(egui::ProgressBar::new(f).fill(ACCENT).show_percentage());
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
                            ui.label(RichText::new(update::plain_notes(&r.notes)).color(Color32::from_rgb(200, 204, 212)).size(12.5));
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
        if !self.profiles_open { return; }
        let mut open = self.profiles_open;
        let mut save_offline = false;
        egui::Window::new("Profiles")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(360.0)
            .show(ctx, |ui| {
                ui.label(RichText::new("Choose a Minecraft profile.").color(MUTED));
                ui.label(RichText::new("Only offline profiles are available right now. Online sign-in will be enabled after the OAuth apps are registered.").color(MUTED).small());
                ui.add_space(8.0);
                ui.add_enabled(false, egui::Button::new("Continue with Microsoft").fill(ACCENT));
                ui.label(RichText::new("Microsoft sign-in needs Swift Launcher’s registered application ID before it can be enabled.").color(WARN).small());
                ui.add_space(8.0);
                ui.add_enabled(false, egui::Button::new("Sign in with Ely.by"));
                ui.label(RichText::new("Ely.by sign-in also needs its own OAuth application registration.").color(MUTED).small());
                ui.separator();
                ui.label(RichText::new("Offline profile").strong().color(TEXT));
                ui.label(RichText::new("Use a local player name without Microsoft or Ely.by authentication.").color(MUTED).small());
                ui.text_edit_singleline(&mut self.offline_username);
                if ui.button("Save offline profile").clicked() { save_offline = true; }
            });
        self.profiles_open = open;
        if save_offline {
            self.remember_choices();
            self.notice = Some(Notice { good: true, text: format!("Offline profile saved as {}.", self.offline_username) });
            self.profiles_open = false;
        }
    }

}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.drain();
        let ctx = ui.ctx().clone();
        self.fit_window(&ctx);
        if self.page == Page::Mods { self.ensure_mods(); }
        let bar_frame = egui::Frame::new()
            .fill(BG)
            .inner_margin(egui::Margin::symmetric(22, 10))
            .stroke(egui::Stroke::new(1.0, BORDER));
        egui::Panel::top("header").frame(bar_frame).show(ui, |ui| self.header(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::symmetric(22, 12)))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.set_max_width(ui.available_width().min(1250.0));
                    match self.page {
                        Page::Home => self.home(ui),
                        Page::Mods => self.mods_page(ui),
                        Page::Settings => self.settings_page(ui),
                    }
                });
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

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Swift Launcher")
            .with_inner_size([960.0, 600.0])
            .with_min_inner_size([340.0, 360.0]),
        ..Default::default()
    };
    eframe::run_native("Swift Launcher", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}
