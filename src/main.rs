//! Swift Launcher - window app. Same engine as `swift-launcher-cli`.
#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

use eframe::egui::{self, Color32, RichText};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use swift_core::*;

const ACCENT: Color32 = Color32::from_rgb(72, 187, 120);
const WARN: Color32 = Color32::from_rgb(237, 169, 61);
const BAD: Color32 = Color32::from_rgb(235, 87, 87);
const MUTED: Color32 = Color32::from_rgb(150, 156, 168);

enum Msg {
    Versions(Res<Vec<String>>),
    Log(String),
    Progress(f32),
    Finished { what: Task, result: Res<()> },
}

#[derive(Clone, Copy, PartialEq)]
enum Task {
    Install,
    Remove,
}

enum Versions {
    Loading,
    Ready(Vec<String>),
    Failed(String),
}

struct ModChoice {
    slug: &'static str,
    label: &'static str,
    about: &'static str,
    on: bool,
}

struct App {
    mc_dir: PathBuf,
    versions: Versions,
    selected: String,
    ram: u32,
    recommended_ram: u32,
    mods: Vec<ModChoice>,
    busy: Option<Task>,
    progress: f32,
    log: Vec<String>,
    last_error: Option<String>,
    status: Option<Status>,
    confirm_remove: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    ctx: egui::Context,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_style(&cc.egui_ctx);
        let (tx, rx) = channel();
        let mc_dir = minecraft_dir();
        let recommended_ram = recommended_ram_gb(total_ram_gb());
        let mut app = App {
            status: installed_status(&mc_dir),
            mc_dir,
            versions: Versions::Loading,
            selected: String::new(),
            ram: recommended_ram,
            recommended_ram,
            mods: MODS.iter().map(|m| ModChoice { slug: m.0, label: m.1, about: m.2, on: true }).collect(),
            busy: None,
            progress: 0.0,
            log: Vec::new(),
            last_error: None,
            confirm_remove: false,
            tx,
            rx,
            ctx: cc.egui_ctx.clone(),
        };
        app.load_versions();
        app
    }

    fn launcher_found(&self) -> bool {
        self.mc_dir.join("launcher_profiles.json").is_file()
            || self.mc_dir.join("launcher_profiles_microsoft_store.json").is_file()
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

    fn start_install(&mut self) {
        let version = self.selected.clone();
        if version.is_empty() || self.busy.is_some() {
            return;
        }
        let mut opt = Options::new(self.mc_dir.clone());
        opt.version = Some(version);
        opt.ram = Some(self.ram);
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
                Msg::Log(l) => self.log.push(l),
                Msg::Progress(p) => self.progress = p,
                Msg::Finished { what, result } => {
                    self.busy = None;
                    self.status = installed_status(&self.mc_dir);
                    match result {
                        Ok(()) => {
                            if what == Task::Install {
                                self.progress = 1.0;
                            } else {
                                self.progress = 0.0;
                            }
                        }
                        Err(e) => {
                            self.progress = 0.0;
                            self.log.push(format!("Error: {}", e));
                            self.last_error = Some(e);
                        }
                    }
                }
            }
        }
    }
}

fn setup_style(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = Color32::from_rgb(22, 24, 29);
    v.window_fill = Color32::from_rgb(22, 24, 29);
    v.extreme_bg_color = Color32::from_rgb(14, 15, 19);
    v.faint_bg_color = Color32::from_rgb(30, 33, 40);
    v.selection.bg_fill = ACCENT.linear_multiply(0.55);
    v.hyperlink_color = ACCENT;
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, Color32::from_rgb(44, 48, 58));
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(10.0, 9.0);
        s.spacing.button_padding = egui::vec2(14.0, 7.0);
        s.spacing.interact_size.y = 28.0;
    });
}

fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(Color32::from_rgb(30, 33, 40))
        .stroke(egui::Stroke::new(1.0, Color32::from_rgb(44, 48, 58)))
        .corner_radius(10)
        .inner_margin(14)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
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

fn open_folder(path: &PathBuf) {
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

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.drain();
        let busy = self.busy.is_some();

        egui::CentralPanel::default().show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Swift").size(26.0).strong().color(ACCENT));
                ui.label(RichText::new("Launcher").size(26.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(format!("v{}", APP_VERSION)).color(MUTED).small());
                });
            });
            ui.label(RichText::new("Max-FPS profile for the official Minecraft Launcher").color(MUTED));
            ui.add_space(2.0);

            // --- warnings / status
            if !self.launcher_found() {
                card(ui, |ui| {
                    ui.label(RichText::new("Minecraft Launcher not set up yet").color(WARN).strong());
                    ui.label("Open the official Minecraft Launcher once and sign in, close it, then press Install.");
                    ui.label(RichText::new(self.mc_dir.display().to_string()).color(MUTED).small());
                });
            }
            card(ui, |ui| {
                ui.horizontal(|ui| match &self.status {
                    Some(s) => {
                        dot(ui, ACCENT, true);
                        ui.label(format!("Installed: Minecraft {}  -  {} mods", s.game_version, s.mod_files.len()));
                    }
                    None => {
                        dot(ui, MUTED, false);
                        ui.label("Not installed yet");
                    }
                });
            });

            // --- settings
            let mut retry = false;
            card(ui, |ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Minecraft version");
                        match &self.versions {
                            Versions::Loading => {
                                ui.spinner();
                                ui.label(RichText::new("loading...").color(MUTED));
                            }
                            Versions::Ready(list) => {
                                let list = list.clone();
                                egui::ComboBox::from_id_salt("version")
                                    .selected_text(&self.selected)
                                    .width(120.0)
                                    .show_ui(ui, |ui| {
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
                    ui.horizontal(|ui| {
                        ui.label("Memory (GB)");
                        ui.add(egui::Slider::new(&mut self.ram, 2..=8));
                        ui.label(RichText::new(format!("recommended {}", self.recommended_ram)).color(MUTED).small());
                    });
                    ui.separator();
                    ui.label(RichText::new("Performance mods").strong());
                    egui::Grid::new("mods").num_columns(2).spacing([28.0, 6.0]).show(ui, |ui| {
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

            // --- action
            let ready = matches!(self.versions, Versions::Ready(_)) && !self.selected.is_empty();
            let label = if self.status.is_some() { "Update Swift" } else { "Install Swift" };
            let button = egui::Button::new(RichText::new(label).size(16.0).strong().color(Color32::BLACK))
                .fill(ACCENT)
                .min_size(egui::vec2(ui.available_width(), 40.0))
                .corner_radius(8);
            if ui.add_enabled(ready && !busy, button).clicked() {
                self.start_install();
            }
            if busy || self.progress > 0.0 {
                ui.add(egui::ProgressBar::new(self.progress).fill(ACCENT).show_percentage());
            }
            if self.busy.is_none() && self.last_error.is_none() && self.progress >= 1.0 {
                ui.label(
                    RichText::new("Done. Open the Minecraft Launcher, pick \"Swift\" next to Play, and press Play.")
                        .color(ACCENT),
                );
            }

            // --- log (takes the remaining height, leaving room for the footer)
            let height = (ui.available_height() - 88.0).max(70.0);
            egui::Frame::new()
                .fill(Color32::from_rgb(14, 15, 19))
                .corner_radius(8)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical().max_height(height).min_scrolled_height(height).stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
                        if self.log.is_empty() {
                            ui.label(RichText::new("Activity will show here.").color(MUTED).monospace());
                        }
                        for line in &self.log {
                            let color = if line.starts_with("Error") {
                                BAD
                            } else if line.trim_start().starts_with('+') {
                                ACCENT
                            } else {
                                Color32::from_rgb(200, 204, 212)
                            };
                            ui.label(RichText::new(line).monospace().small().color(color));
                        }
                    });
                });

            // --- footer
            ui.horizontal(|ui| {
                if ui.add_enabled(!busy, egui::Button::new("Open game folder")).clicked() {
                    open_folder(&game_dir(&self.mc_dir));
                }
                let installed = self.status.is_some();
                let text = if self.confirm_remove { "Click again to confirm" } else { "Remove Swift" };
                let rm = egui::Button::new(RichText::new(text).color(if self.confirm_remove { BAD } else { Color32::WHITE }));
                let resp = ui.add_enabled(!busy && (installed || self.confirm_remove), rm);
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
        });
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Swift Launcher")
            .with_inner_size([540.0, 720.0])
            .with_min_inner_size([480.0, 620.0]),
        ..Default::default()
    };
    eframe::run_native("Swift Launcher", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}
