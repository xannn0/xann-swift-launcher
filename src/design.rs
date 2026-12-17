//! The Home screen and sidebar, laid out from the 1672x941 reference design.
//! Every position is written in the design's own units and scaled to the window.
use super::*;
use swift_core::{glass, progress, uimode};
use crate::glass_gl;
use std::sync::Arc;
use eframe::egui::{pos2, vec2, Align2, FontFamily, FontId, Rect, Sense, Stroke, StrokeKind};

pub const DESIGN: egui::Vec2 = egui::vec2(1672.0, 941.0);
pub const SIDEBAR: f32 = 229.0;

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}
const PANEL: Color32 = rgb(30, 28, 45);
const CARD: Color32 = rgb(39, 36, 57);
const CHIP: Color32 = rgb(44, 41, 62);
const EDGE: Color32 = rgb(58, 54, 80);
const SOFT: Color32 = rgb(208, 204, 230);
const PURPLE: Color32 = rgb(100, 66, 230);
const LILAC: Color32 = rgb(176, 153, 250);
const GREEN: Color32 = rgb(62, 214, 112);

pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    for (name, bytes) in [
        ("inter", &include_bytes!("../assets/Inter-Regular.otf")[..]),
        ("semibold", &include_bytes!("../assets/Inter-SemiBold.otf")[..]),
        ("bold", &include_bytes!("../assets/Inter-Bold.otf")[..]),
    ] {
        fonts.font_data.insert(name.into(), std::sync::Arc::new(egui::FontData::from_static(bytes)));
    }
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    fonts.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "inter".into());
    for name in ["semibold", "bold"] {
        let mut list = vec![name.to_string()];
        list.extend(fallback.clone());
        fonts.families.insert(FontFamily::Name(name.into()), list);
    }
    ctx.set_fonts(fonts);
}

#[derive(Clone, Copy)]
enum Weight {
    Regular,
    Semi,
    Bold,
}

#[derive(Clone, Copy)]
enum Icon {
    Home,
    Layers,
    Compass,
    Gear,
    Info,
    Search,
    Download,
    Down,
    Right,
    Kebab,
    Play,
    Stop,
    Check,
    Globe,
    Puzzle,
    Cube,
    Sun,
    File,
}

/// Text is drawn a little larger than the reference design, and never below `MIN_TEXT` points,
/// so it stays readable when the window scales the design down.
const TEXT_BOOST: f32 = 1.15;
const MIN_TEXT: f32 = 12.0;

fn text_points(size: f32, k: f32) -> f32 {
    // Headings are already large enough.
    let boost = if size < 30.0 { TEXT_BOOST } else { 1.0 };
    (size * k * boost).max(MIN_TEXT)
}

/// Maps design units onto the window.
#[derive(Clone)]
struct Canvas {
    origin: egui::Pos2,
    k: f32,
    p: egui::Painter,
}

impl Canvas {
    fn pt(&self, x: f32, y: f32) -> egui::Pos2 {
        self.origin + vec2(x, y) * self.k
    }
    fn rect(&self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(self.pt(x, y), vec2(w, h) * self.k)
    }
    fn font(&self, size: f32, weight: Weight) -> FontId {
        let family = match weight {
            Weight::Regular => FontFamily::Proportional,
            Weight::Semi => FontFamily::Name("semibold".into()),
            Weight::Bold => FontFamily::Name("bold".into()),
        };
        FontId::new(text_points(size, self.k), family)
    }
    fn fill(&self, r: Rect, radius: f32, color: Color32) {
        self.p.rect_filled(r, radius * self.k, color);
    }
    fn outline(&self, r: Rect, radius: f32, color: Color32) {
        self.p.rect_stroke(r, radius * self.k, Stroke::new(1.0, color), StrokeKind::Inside);
    }
    /// Text whose left edge and vertical middle are at (x, y). Returns its width in design units.
    fn text(&self, x: f32, y: f32, s: &str, size: f32, weight: Weight, color: Color32) -> f32 {
        let r = self.p.text(self.pt(x, y), Align2::LEFT_CENTER, s, self.font(size, weight), color);
        r.width() / self.k
    }
    fn width(&self, s: &str, size: f32, weight: Weight) -> f32 {
        self.p.layout_no_wrap(s.to_string(), self.font(size, weight), Color32::WHITE).size().x / self.k
    }
    /// Wrapped text starting at its top-left corner, cut off with an ellipsis after `rows`.
    fn para(&self, x: f32, y: f32, s: &str, size: f32, weight: Weight, color: Color32, width: f32, rows: usize) {
        let mut job = egui::text::LayoutJob::simple(s.to_string(), self.font(size, weight), color, width * self.k);
        job.wrap.max_rows = rows;
        job.wrap.overflow_character = Some('…');
        let galley = self.p.layout_job(job);
        self.p.galley(self.pt(x, y), galley, color);
    }
    fn icon(&self, icon: Icon, x: f32, y: f32, size: f32, color: Color32, back: Color32) {
        let c = self.pt(x, y);
        let s = size * self.k / 2.0;
        let at = |dx: f32, dy: f32| c + vec2(dx, dy) * s;
        let line = Stroke::new((size * 0.1 * self.k).max(1.2), color);
        let poly = |pts: Vec<egui::Pos2>| {
            self.p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        };
        let path = |pts: Vec<egui::Pos2>| {
            self.p.add(egui::Shape::line(pts, line));
        };
        match icon {
            Icon::Home => {
                poly(vec![at(0.0, -1.0), at(1.0, -0.15), at(0.78, -0.15), at(0.78, 0.9), at(-0.78, 0.9), at(-0.78, -0.15), at(-1.0, -0.15)]);
                self.p.rect_filled(Rect::from_min_max(at(-0.24, 0.25), at(0.24, 0.92)), 1.0, back);
            }
            Icon::Layers => {
                poly(vec![at(0.0, -1.0), at(1.0, -0.45), at(0.0, 0.1), at(-1.0, -0.45)]);
                for dy in [0.0, 0.45] {
                    path(vec![at(-0.95, dy), at(0.0, dy + 0.52), at(0.95, dy)]);
                }
            }
            Icon::Compass => {
                self.p.circle_filled(c, s, color);
                self.p.add(egui::Shape::convex_polygon(vec![at(0.5, -0.5), at(0.15, 0.15), at(-0.5, 0.5), at(-0.15, -0.15)], back, Stroke::NONE));
            }
            Icon::Gear => {
                for n in 0..8 {
                    let a = n as f32 * std::f32::consts::TAU / 8.0;
                    let (sn, cs) = a.sin_cos();
                    self.p.line_segment([at(cs * 0.5, sn * 0.5), at(cs, sn)], Stroke::new(s * 0.36, color));
                }
                self.p.circle_filled(c, s * 0.72, color);
                self.p.circle_filled(c, s * 0.3, back);
            }
            Icon::Info => {
                self.p.circle_filled(c, s, color);
                self.p.circle_filled(at(0.0, -0.45), s * 0.15, back);
                self.p.line_segment([at(0.0, -0.1), at(0.0, 0.55)], Stroke::new(s * 0.24, back));
            }
            Icon::Search => {
                self.p.circle_stroke(at(-0.15, -0.15), s * 0.68, line);
                path(vec![at(0.33, 0.33), at(0.95, 0.95)]);
            }
            Icon::Download => {
                path(vec![at(0.0, -0.9), at(0.0, 0.3)]);
                path(vec![at(-0.55, -0.2), at(0.0, 0.35), at(0.55, -0.2)]);
                path(vec![at(-0.8, 0.85), at(0.8, 0.85)]);
            }
            Icon::Down => path(vec![at(-0.7, -0.3), at(0.0, 0.4), at(0.7, -0.3)]),
            Icon::Right => {
                path(vec![at(-0.9, 0.0), at(0.9, 0.0)]);
                path(vec![at(0.25, -0.65), at(0.9, 0.0), at(0.25, 0.65)]);
            }
            Icon::Kebab => {
                for dy in [-0.75, 0.0, 0.75] {
                    self.p.circle_filled(at(0.0, dy), s * 0.18, color);
                }
            }
            Icon::Play => poly(vec![at(-0.7, -1.0), at(0.95, 0.0), at(-0.7, 1.0)]),
            Icon::Stop => {
                self.p.rect_filled(Rect::from_center_size(c, vec2(1.6, 1.6) * s), 2.0, color);
            }
            Icon::Check => path(vec![at(-0.85, 0.05), at(-0.25, 0.65), at(0.9, -0.6)]),
            Icon::Globe => {
                self.p.circle_stroke(c, s * 0.9, line);
                path(vec![at(-0.9, 0.0), at(0.9, 0.0)]);
                path(vec![at(0.0, -0.9), at(-0.4, -0.45), at(-0.45, 0.0), at(-0.4, 0.45), at(0.0, 0.9), at(0.4, 0.45), at(0.45, 0.0), at(0.4, -0.45), at(0.0, -0.9)]);
            }
            Icon::Puzzle => {
                self.p.rect_filled(Rect::from_min_max(at(-0.75, -0.5), at(0.55, 0.85)), 2.0, color);
                self.p.circle_filled(at(-0.1, -0.6), s * 0.3, color);
                self.p.circle_filled(at(0.65, 0.18), s * 0.3, color);
            }
            Icon::Cube => {
                poly(vec![at(0.0, -1.0), at(0.9, -0.5), at(0.9, 0.5), at(0.0, 1.0), at(-0.9, 0.5), at(-0.9, -0.5)]);
                let inner = Stroke::new(line.width * 0.7, back);
                self.p.add(egui::Shape::line(vec![at(-0.9, -0.5), at(0.0, 0.0), at(0.9, -0.5)], inner));
                self.p.line_segment([at(0.0, 0.0), at(0.0, 1.0)], inner);
            }
            Icon::Sun => {
                self.p.circle_filled(c, s * 0.45, color);
                for n in 0..8 {
                    let (sn, cs) = (n as f32 * std::f32::consts::TAU / 8.0).sin_cos();
                    self.p.line_segment([at(cs * 0.68, sn * 0.68), at(cs, sn)], line);
                }
            }
            Icon::File => {
                poly(vec![at(-0.7, -1.0), at(0.3, -1.0), at(0.75, -0.55), at(0.75, 1.0), at(-0.7, 1.0)]);
                for dy in [-0.1, 0.4] {
                    self.p.line_segment([at(-0.35, dy), at(0.4, dy)], Stroke::new(line.width * 0.8, back));
                }
            }
        }
    }
}

/// Seconds a hover, highlight or page change takes to settle.
const HOVER: f32 = 0.15;
const SLIDE: f32 = 0.22;

const PAUSED: &str = "animations-paused";
const LOOK: &str = "ui-look";

fn paused(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(egui::Id::unique(PAUSED))).unwrap_or(false)
}

pub(super) fn look(ctx: &egui::Context) -> uimode::Look {
    ctx.data(|d| d.get_temp(egui::Id::unique(LOOK))).unwrap_or_default()
}

/// egui's own animations (menus, scroll areas) follow the look: short in Lite, default in Smooth.
fn animation_time(look: uimode::Look) -> f32 {
    look.seconds(egui::Style::default().animation_time)
}

/// Animation length in seconds: zero while paused, so egui jumps to the target and stays idle.
fn secs(ctx: &egui::Context, normal: f32) -> f32 {
    if paused(ctx) { 0.0 } else { look(ctx).seconds(normal) }
}

/// Chooses Smooth or Lite. Only touches the style when the choice changes.
pub(super) fn set_look(ctx: &egui::Context, new: uimode::Look) {
    if look(ctx) == new {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique(LOOK), new));
    // Lite skips edge smoothing: noticeably less CPU work per frame on slow computers.
    ctx.tessellation_options_mut(|o| o.feathering = new != uimode::Look::Lite);
    if !paused(ctx) {
        ctx.global_style_mut(|s| s.animation_time = animation_time(new));
    }
}

/// Turns interface motion off or back on. Only touches the style when the state changes.
pub(super) fn set_paused(ctx: &egui::Context, pause: bool) {
    if paused(ctx) == pause {
        return;
    }
    let time = if pause { 0.0 } else { animation_time(look(ctx)) };
    ctx.global_style_mut(|s| {
        s.animation_time = time;
        s.visuals.text_cursor.blink = !pause;
    });
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique(PAUSED), pause));
}

const GAME_RUNNING: &str = "glass-game-running";

/// Tells the glass windows whether Minecraft is running (they drop the blur then).
pub(super) fn set_game_running(ctx: &egui::Context, running: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique(GAME_RUNNING), running));
}

fn glass_shared(ctx: &egui::Context) -> Arc<glass_gl::Shared> {
    ctx.data_mut(|d| d.get_temp_mut_or_insert_with(egui::Id::unique("glass-shared"), || Arc::new(glass_gl::Shared::default())).clone())
}

fn glass_off_by_env() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| glass::disabled_by_env(std::env::var("SWIFT_GLASS").ok().as_deref()))
}

/// Call every frame a glass window is NOT shown, so its fade-in starts from zero next time.
pub(super) fn glass_closed(ctx: &egui::Context, name: &str) {
    ctx.animate_bool_with_time(egui::Id::unique(("glass-fade", name)), false, 0.0);
}

/// Light tint over the blurred launcher (premultiplied): the blur does the work, this only calms it.
const BACKDROP_TINT: Color32 = Color32::from_rgba_premultiplied(8, 6, 16, 80);

/// Shows `window` as frosted glass over whatever is behind it: a blurred, tinted copy of the
/// screen when that is possible, otherwise a dimmed screen and a solid tinted panel.
pub(super) fn glass_window<R>(
    ctx: &egui::Context,
    name: &str,
    window: egui::Window<'_>,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<egui::InnerResponse<Option<R>>> {
    let shared = glass_shared(ctx);
    let mode = glass::choose(glass::Conditions {
        look: look(ctx),
        minimized: ctx.input(|i| i.viewport().minimized.unwrap_or(false)),
        game_running: ctx.data(|d| d.get_temp(egui::Id::unique(GAME_RUNNING))).unwrap_or(false),
        disabled_by_env: glass_off_by_env(),
        gl_failed: shared.failed(),
    });
    let fade = ctx.animate_bool_with_time(egui::Id::unique(("glass-fade", name)), true, secs(ctx, glass::FADE_SECONDS));
    let style = ctx.global_style();
    let radius = style.visuals.window_corner_radius.nw as f32;
    let screen = ctx.content_rect();

    let mut frame = egui::Frame::window(&style).stroke(Stroke::NONE).inner_margin(egui::Margin::same(22));
    // The backdrop is an area (not a bare painter layer) so egui orders it below the dialog.
    let backdrop = |ctx: &egui::Context, paint: &dyn Fn(&egui::Painter, egui::Rect)| {
        egui::Area::new(egui::Id::new("glass-backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .interactable(false)
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(screen.size(), egui::Sense::hover());
                paint(ui.painter(), rect);
            });
    };
    frame = match mode {
        glass::Glass::Blur => {
            // Everything behind the dialog is blurred and slightly darkened; the dialog is a clear panel on top.
            if screen.is_positive() {
                backdrop(ctx, &|painter, rect| {
                    painter.add(glass_gl::shape(&shared, rect, BACKDROP_TINT, 0.0, fade));
                });
            }
            frame.fill(Color32::from_rgba_unmultiplied(28, 22, 52, 238))
        }
        glass::Glass::Scrim => {
            let dim = Color32::from_rgba_unmultiplied(8, 6, 18, (120.0 * fade) as u8);
            backdrop(ctx, &|painter, rect| {
                painter.rect_filled(rect, 0.0, dim);
            });
            frame.fill(Color32::from_rgba_unmultiplied(30, 26, 54, 240))
        }
    };

    let shown = window.frame(frame).show(ctx, add_contents);
    if let Some(shown) = &shown {
        ctx.move_to_top(shown.response.layer_id);
        let painter = ctx.layer_painter(shown.response.layer_id);
        painter.rect_stroke(shown.response.rect, radius, Stroke::new(1.0, Color32::from_white_alpha((56.0 * fade) as u8)), StrokeKind::Inside);
    }
    shown
}

/// 0 → 1 (easing out) each time `key` changes, so new content can fade in.
pub(super) fn appear(ctx: &egui::Context, name: &str, key: impl std::hash::Hash + std::fmt::Debug) -> f32 {
    let now = ctx.input(|i| i.time);
    let key = egui::Id::unique(key);
    let start = ctx.data_mut(|d| {
        let seen = d.get_temp_mut_or(egui::Id::unique(("appear", name)), (key, now));
        if seen.0 != key {
            *seen = (key, now);
        }
        seen.1
    });
    if paused(ctx) {
        return 1.0;
    }
    let length = secs(ctx, SLIDE);
    let t = if length > 0.0 { ((now - start) as f32 / length).clamp(0.0, 1.0) } else { 1.0 };
    if t < 1.0 {
        ctx.request_repaint();
    }
    1.0 - (1.0 - t).powi(3)
}

/// A clickable area whose background fades brighter on hover and dips when pressed.
fn hit(ui: &egui::Ui, c: &Canvas, id: impl std::hash::Hash + std::fmt::Debug, r: Rect, radius: f32, fill: Color32) -> egui::Response {
    let response = ui.interact(r, ui.scope_id().with(id), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let t = ui.ctx().animate_bool_with_time(response.id, response.hovered() && ui.is_enabled(), secs(ui.ctx(), HOVER));
    let painted = if response.is_pointer_button_down_on() { r.shrink(2.0 * c.k) } else { r };
    if fill != Color32::TRANSPARENT {
        c.fill(painted, radius, fill.lerp_to_gamma(fill.gamma_multiply(1.18), t));
    } else if t > 0.0 {
        c.fill(painted, radius, Color32::from_white_alpha((10.0 * t) as u8));
    }
    response
}

/// A coloured edge that fades in while the pointer is over a card.
fn hover_edge(ui: &egui::Ui, c: &Canvas, id: impl std::hash::Hash + std::fmt::Debug, r: Rect, radius: f32) {
    let over = ui.rect_contains_pointer(r);
    let t = ui.ctx().animate_bool_with_time(ui.scope_id().with(("edge", egui::Id::unique(id))), over, secs(ui.ctx(), HOVER));
    if t > 0.0 {
        c.outline(r, radius, LILAC.gamma_multiply(0.7 * t));
    }
}

/// One card in Explore Content, from search results or the installed list.
struct Item {
    slug: String,
    title: String,
    description: String,
    downloads: Option<u64>,
    installed: bool,
}

impl App {
    pub(super) fn design_sidebar(&mut self, ui: &mut egui::Ui, k: f32) {
        let full = ui.max_rect();
        let c = Canvas { origin: full.min, k, p: ui.painter().clone() };
        let h = full.height() / k;
        c.fill(full, 0.0, rgb(27, 25, 40));
        c.p.line_segment([c.pt(SIDEBAR, 0.0), c.pt(SIDEBAR, h)], Stroke::new(1.0, EDGE));
        // Soft shapes in the lower corner.
        for (pts, color) in [
            ([(0.0, 0.79), (0.0, 1.0), (0.52, 1.0)], rgb(46, 39, 78)),
            ([(0.0, 0.9), (0.0, 1.0), (0.9, 1.0)], rgb(38, 33, 64)),
        ] {
            let pts = pts.iter().map(|(x, y)| c.pt(x * SIDEBAR, y * h)).collect();
            c.p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        // Lightning logo.
        let bolt = |a: (f32, f32), b: (f32, f32), d: (f32, f32)| {
            c.p.add(egui::Shape::convex_polygon(vec![c.pt(a.0, a.1), c.pt(b.0, b.1), c.pt(d.0, d.1)], rgb(108, 72, 240), Stroke::NONE));
        };
        bolt((74.0, 34.0), (38.0, 66.0), (62.0, 66.0));
        bolt((44.0, 88.0), (78.0, 56.0), (54.0, 56.0));
        c.text(96.0, 49.0, "Swift", 23.0, Weight::Bold, TEXT);
        c.text(96.0, 73.0, "Launcher", 22.0, Weight::Semi, TEXT);

        let update = self.update_available();
        let target = match self.page {
            Page::Home => 165.0,
            Page::Profiles => 240.0,
            Page::Mods => 310.0,
            Page::Performance => 390.0,
            Page::Settings => 470.0,
            Page::About => 535.0,
        };
        let at = ui.ctx().animate_value_with_time(egui::Id::unique("nav-highlight"), target, secs(ui.ctx(), SLIDE));
        let highlight = rgb(48, 41, 82);
        c.fill(c.rect(15.0, at - 34.0, 40.0, 68.0), 14.0, PURPLE);
        c.fill(c.rect(20.0, at - 34.0, 181.0, 68.0), 12.0, highlight);
        for (page, name, icon, y) in [
            (Page::Home, "Home", Icon::Home, 165.0),
            (Page::Profiles, "Profiles", Icon::Layers, 240.0),
            (Page::Mods, "Explore", Icon::Compass, 310.0),
            (Page::Performance, "Performance", Icon::Sun, 390.0),
            (Page::Settings, "Settings", Icon::Gear, 470.0),
            (Page::About, "About", Icon::Info, 535.0),
        ] {
            let selected = self.page == page;
            let r = c.rect(15.0, y - 34.0, 186.0, 68.0);
            let back = if selected { highlight } else { rgb(27, 25, 40) };
            if hit(ui, &c, ("nav", name), r, 12.0, Color32::TRANSPARENT).clicked() {
                self.page = page;
            }
            let color = if selected { TEXT } else { SOFT };
            c.icon(icon, 58.0, y, 30.0, color, back);
            c.text(84.0, y, name, 17.0, Weight::Semi, color);
            if page == Page::Settings && update {
                c.p.circle_filled(c.pt(186.0, y), 5.0 * k, GREEN);
            }
        }
        c.p.line_segment([c.pt(35.0, 431.0), c.pt(192.0, 431.0)], Stroke::new(1.0, EDGE));
        c.text(36.0, h - 42.0, &format!("v{}", APP_VERSION), 16.0, Weight::Regular, SOFT);
    }

    pub(super) fn design_home(&mut self, ui: &mut egui::Ui, k: f32) {
        let full = ui.max_rect();
        // The design's x = SIDEBAR is this panel's left edge.
        let rise = 14.0 * (1.0 - appear(ui.ctx(), "rise", self.page as u8));
        let c = Canvas { origin: full.min - vec2(SIDEBAR * k, -rise * k), k, p: ui.painter().clone() };
        let w = SIDEBAR + full.width() / k;
        let h = full.height() / k;
        self.load_home_content();

        c.fill(full, 0.0, rgb(23, 21, 34));
        // Night sky behind the artwork, fading into the page colour.
        let mut sky = egui::Mesh::default();
        let (top, bottom) = (rgb(34, 25, 68), rgb(23, 21, 34));
        for (x, y, color) in [(SIDEBAR, 0.0, top), (w, 0.0, top), (w, 420.0, bottom), (SIDEBAR, 420.0, bottom)] {
            sky.colored_vertex(c.pt(x, y), color);
        }
        sky.add_triangle(0, 1, 2);
        sky.add_triangle(0, 2, 3);
        c.p.add(sky);
        let lite = look(ui.ctx()) == uimode::Look::Lite;
        if self.art_lite != lite {
            self.art = None;
            self.art_lite = lite;
        }
        let art = self.art.get_or_insert_with(|| {
            let mut image = image::load_from_memory(include_bytes!("../assets/hero.png")).expect("bundled artwork").to_rgba8();
            let scale = look(ui.ctx()).hero_scale();
            if scale < 1.0 {
                // Smaller texture: less memory and less to sample each frame. Drawn at the same size.
                let (w, h) = ((image.width() as f32 * scale) as u32, (image.height() as f32 * scale) as u32);
                image = image::imageops::resize(&image, w.max(1), h.max(1), image::imageops::FilterType::Triangle);
            }
            let size = [image.width() as usize, image.height() as usize];
            ui.ctx().load_texture("hero", egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw()), egui::TextureOptions::LINEAR)
        });
        c.p.image(art.id(), c.rect(w - 1032.0, 0.0, 1032.0, 416.0), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);

        self.design_hero(ui, &c, w);
        self.design_profiles(ui, &c, w);
        self.design_explore(ui, &c, w, h);
        self.design_stop_dialog(ui.ctx());
    }

    /// Starts the searches the cards on Home need.
    fn load_home_content(&mut self) {
        match self.download_tab {
            DownloadTab::Mods => self.ensure_mods(),
            DownloadTab::ResourcePacks => {
                let game = self.profile_game();
                if !game.is_empty() && self.resource_game != game && !self.resource_loading {
                    self.start_resource_search(true);
                }
            }
            DownloadTab::Modpacks => {
                let game = self.target_game();
                if !game.is_empty() && self.modpack_game != game && !self.modpack_loading {
                    self.start_modpack_search(true);
                }
            }
            _ => {}
        }
    }

    fn profile_title(&self) -> String {
        if let Some(p) = self.active_pack() {
            return p.title;
        }
        let game = self.status.as_ref().map(|s| s.game_version.clone()).unwrap_or_else(|| self.selected.clone());
        format!("Fabric Loader {}", game).trim_end().to_string()
    }

    fn design_hero(&mut self, ui: &mut egui::Ui, c: &Canvas, w: f32) {
        c.text(265.0, 97.0, "CURRENT PROFILE", 20.0, Weight::Semi, LILAC);
        c.para(263.0, 115.0, &self.profile_title(), 43.0, Weight::Bold, Color32::WHITE, 760.0, 1);
        c.p.circle_filled(c.pt(272.0, 182.0), 7.0 * c.k, GREEN);
        c.text(287.0, 182.0, "Minecraft Java Edition", 19.0, Weight::Regular, TEXT);

        let playable = self.status.is_some() || self.active_pack().is_some();
        let running = self.game.is_some();
        let ready = matches!(self.versions, Versions::Ready(_)) && !self.selected.is_empty();
        let (label, icon) = match self.busy {
            Some(Task::Launch) => ("STARTING...".to_string(), None),
            Some(Task::Install) => (format!("INSTALLING {}%", (self.bar.shown() * 100.0).round() as u32), None),
            Some(Task::Remove) => ("REMOVING...".to_string(), None),
            Some(Task::Benchmark) => ("BENCHMARKING...".to_string(), None),
            None if running => ("STOP".to_string(), Some(Icon::Stop)),
            None if playable => ("PLAY".to_string(), Some(Icon::Play)),
            None => ("INSTALL".to_string(), Some(Icon::Download)),
        };
        let enabled = self.busy.is_none() && (running || playable || ready);
        let color = if running { rgb(214, 70, 100) } else if enabled { PURPLE } else { rgb(70, 56, 128) };
        let play = c.rect(265.0, 226.0, 426.0, 75.0);
        let glow = ui.ctx().animate_bool_with_time(egui::Id::unique("play-glow"), enabled && ui.rect_contains_pointer(play), secs(ui.ctx(), SLIDE));
        for ring in 1..=look(ui.ctx()).glow_rings() {
            let spread = ring as f32 * 4.0 * glow;
            c.fill(play.expand(spread * c.k), 16.0 + spread, color.gamma_multiply(0.14 * glow));
        }
        let clicked = hit(ui, c, "play", play, 16.0, color).clicked();
        let text_width = c.width(&label, 31.0, Weight::Bold);
        let gap = if icon.is_some() { 46.0 } else { 0.0 };
        let left = 265.0 + (426.0 - text_width - gap) / 2.0;
        if let Some(icon) = icon {
            c.icon(icon, left + 13.0, 263.5, 28.0, Color32::WHITE, color);
        }
        c.text(left + gap, 263.5, &label, 31.0, Weight::Bold, Color32::WHITE);
        if clicked && enabled {
            if running {
                self.confirm_stop = true;
            } else if playable {
                self.start_launch();
            } else {
                self.start_install();
            }
        }

        for (name, icon, x, page) in [("Profiles", Icon::Layers, 265.0, Page::Profiles), ("Explore", Icon::Compass, 485.0, Page::Mods)] {
            if hit(ui, c, ("hero", name), c.rect(x, 318.0, 205.0, 59.0), 14.0, CHIP).clicked() {
                self.page = page;
            }
            let left = x + (205.0 - c.width(name, 20.0, Weight::Semi) - 42.0) / 2.0;
            c.icon(icon, left + 14.0, 347.5, 28.0, TEXT, CHIP);
            c.text(left + 42.0, 347.5, name, 20.0, Weight::Semi, TEXT);
        }

        // Anything that needs attention sits under the buttons.
        let message = self.last_error.clone().map(|e| (e, BAD)).or_else(|| {
            self.notice.as_ref().map(|n| (n.text.clone(), if n.good { GREEN } else { WARN }))
        });
        if self.busy == Some(Task::Install) {
            self.install_bar(ui, c);
        } else if let Some((text, color)) = message {
            c.para(265.0, 384.0, &text, 15.0, Weight::Regular, color, 640.0, 1);
        }

        // Account chip.
        let chip = c.rect(w - 262.0, 45.0, 228.0, 73.0);
        if hit(ui, c, "account", chip, 18.0, rgb(24, 19, 46)).clicked() {
            self.profiles_open = true;
        }
        let name = if self.offline_username.trim().is_empty() { "Account".to_string() } else { self.offline_username.trim().to_string() };
        c.p.circle_filled(c.pt(w - 224.0, 82.0), 23.0 * c.k, PURPLE);
        let initial: String = name.chars().take(1).collect::<String>().to_uppercase();
        c.p.text(c.pt(w - 224.0, 82.0), Align2::CENTER_CENTER, initial, c.font(22.0, Weight::Bold), Color32::WHITE);
        c.para(w - 187.0, 70.0, &name, 19.0, Weight::Semi, TEXT, 116.0, 1);
        c.icon(Icon::Down, w - 59.0, 82.0, 18.0, TEXT, CHIP);

        if self.update_available() {
            let version = self.latest.as_ref().map(|r| r.version.to_string()).unwrap_or_default();
            let label = format!("Update {} available", version);
            let width = c.width(&label, 16.0, Weight::Semi) + 34.0;
            if hit(ui, c, "update", c.rect(w - 278.0 - width, 62.0, width, 40.0), 20.0, PURPLE).clicked() {
                self.page = Page::Settings;
            }
            c.text(w - 261.0 - width, 82.0, &label, 16.0, Weight::Semi, Color32::WHITE);
        }
    }

    fn design_profiles(&mut self, ui: &mut egui::Ui, c: &Canvas, w: f32) {
        c.text(262.0, 424.0, "Your Profiles", 22.0, Weight::Bold, TEXT);
        let all_width = c.width("Manage all profiles", 16.0, Weight::Regular) + 30.0;
        let all = c.rect(w - 36.0 - all_width, 410.0, all_width, 30.0);
        if hit(ui, c, "all-profiles", all, 6.0, Color32::TRANSPARENT).clicked() {
            self.page = Page::Profiles;
        }
        c.text(w - 36.0 - all_width, 425.0, "Manage all profiles", 16.0, Weight::Regular, SOFT);
        c.icon(Icon::Right, w - 45.0, 425.0, 18.0, SOFT, CARD);

        // (title, Swift folder or modpack key, is a modpack, selected)
        let active = self.active_pack();
        let folder = game_dir(&self.mc_dir).file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        let mut cards: Vec<(String, String, Option<String>, bool)> = Vec::new();
        for (name, s) in swift_profiles(&self.mc_dir) {
            let selected = active.is_none() && name == folder;
            cards.push((format!("Fabric Loader\n{}", s.game_version), name, None, selected));
        }
        for p in &self.modpack_installed {
            cards.push((p.title.clone(), Self::pack_key(p), Some(p.slug.clone()), active.as_ref() == Some(p)));
        }
        cards.sort_by_key(|card| !card.3);
        let cw = (w - 36.0 - 254.0 - 38.0) / 3.0;
        let can_switch = self.can_switch();
        let (mut pick, mut go) = (None, None);
        for i in 0..3 {
            let x = 254.0 + i as f32 * (cw + 19.0);
            let r = c.rect(x, 445.0, cw, 108.0);
            let Some((title, key, pack, selected)) = cards.get(i) else {
                if i == cards.len() {
                    if hit(ui, c, "new-profile", r, 14.0, PANEL).clicked() {
                        go = Some(Page::Profiles);
                    }
                    c.outline(r, 14.0, EDGE);
                    hover_edge(ui, c, "new-profile", r, 14.0);
                    c.text(x + 30.0, 499.0, "+", 36.0, Weight::Regular, LILAC);
                    c.text(x + 108.0, 487.0, "New profile", 18.0, Weight::Semi, TEXT);
                    c.text(x + 108.0, 512.0, "Add a version or a modpack", 15.0, Weight::Regular, SOFT);
                }
                continue;
            };
            let clicked = hit(ui, c, ("profile", key), r, 14.0, CARD).clicked();
            c.outline(r, 14.0, if *selected { rgb(112, 104, 150) } else { EDGE });
            hover_edge(ui, c, key, r, 14.0);
            let tile = c.rect(x + 18.0, 463.0, 72.0, 72.0);
            c.fill(tile, 12.0, CHIP);
            match pack.as_ref().and_then(|slug| self.mod_icons.get(slug)) {
                Some(t) => egui::Image::new((t.id(), tile.size())).corner_radius(12.0 * c.k).paint_at(ui, tile.shrink(6.0 * c.k)),
                None if pack.is_none() => c.icon(Icon::Layers, x + 54.0, 499.0, 42.0, LILAC, CHIP),
                None => c.icon(Icon::Cube, x + 54.0, 499.0, 42.0, LILAC, CHIP),
            }
            let two_lines = title.contains('\n');
            let ty = if *selected { 462.0 } else if two_lines { 468.0 } else { 484.0 };
            c.para(x + 107.0, ty, title, 18.0, Weight::Semi, TEXT, cw - 140.0, 2);
            if *selected {
                let badge = c.rect(x + 107.0, 515.0, 86.0, 26.0);
                c.fill(badge, 13.0, rgb(28, 74, 52));
                c.outline(badge, 13.0, rgb(52, 130, 84));
                c.p.text(badge.center(), Align2::CENTER_CENTER, "Selected", c.font(15.0, Weight::Semi), GREEN);
            }
            let settings = c.rect(x + cw - 90.0, 514.0, 78.0, 30.0);
            let explore = c.rect(x + cw - 172.0, 514.0, 68.0, 30.0);
            if hit(ui, c, ("card-explore", key), explore, 6.0, Color32::TRANSPARENT).clicked() {
                pick = Some((key.clone(), pack.is_some()));
                go = Some(Page::Mods);
            }
            if hit(ui, c, ("card-settings", key), settings, 6.0, Color32::TRANSPARENT).clicked() {
                pick = Some((key.clone(), pack.is_some()));
                go = Some(Page::Profiles);
            }
            c.p.text(explore.center(), Align2::CENTER_CENTER, "Explore", c.font(16.0, Weight::Regular), SOFT);
            c.text(x + cw - 100.0, 529.0, "|", 16.0, Weight::Regular, EDGE);
            c.p.text(settings.center(), Align2::CENTER_CENTER, "Settings", c.font(16.0, Weight::Regular), SOFT);
            if hit(ui, c, ("kebab", key), c.rect(x + cw - 36.0, 458.0, 28.0, 36.0), 8.0, Color32::TRANSPARENT).clicked() {
                go = Some(Page::Profiles);
            }
            c.icon(Icon::Kebab, x + cw - 22.0, 475.0, 20.0, SOFT, CARD);
            if clicked {
                pick = Some((key.clone(), pack.is_some()));
            }
        }
        if let (Some((key, is_pack)), true) = (pick, can_switch) {
            if is_pack {
                self.select_pack(Some(key));
            } else {
                self.select_swift(&key);
            }
        }
        if let Some(page) = go {
            self.page = page;
        }
    }

    fn explore_items(&self) -> (Vec<Item>, bool, Option<String>) {
        let has_mod = |slug: &str| self.extras.iter().any(|e| e.slug == slug) || (slug == "sodium" && self.status.is_some() && self.active_pack().is_none());
        let has_pack = |slug: &str| self.resource_installed.iter().any(|p| p.slug == slug);
        let has_modpack = |slug: &str| self.modpack_installed.iter().any(|p| p.slug == slug);
        let own = |slug: &str, title: &str, about: String| Item { slug: slug.into(), title: title.into(), description: about, downloads: None, installed: true };
        macro_rules! hits {
            ($list:expr, $has:ident) => {
                $list.iter().map(|h| Item { slug: h.slug.clone(), title: h.title.clone(), description: h.description.clone(), downloads: Some(h.downloads), installed: $has(&h.slug) }).collect()
            };
        }
        let only = self.show_installed_only;
        match self.download_tab {
            DownloadTab::Mods => {
                let items = if only {
                    // Mods added from Explore first, then every other jar in this profile's mods folder.
                    let mut v: Vec<Item> = self.extras.iter().map(|e| own(&e.slug, &e.title, format!("Version {}", e.version))).collect();
                    let known: std::collections::HashSet<&String> = self.extras.iter().flat_map(|e| e.files.iter()).collect();
                    v.extend(self.mod_jars.iter().filter(|j| !known.contains(j))
                        .map(|j| own(j, j.trim_end_matches(".jar").trim_end_matches(".JAR"), "In this profile's mods folder".to_string())));
                    v
                } else { hits!(self.mod_hits, has_mod) };
                (items, self.mod_loading, self.mod_error.clone())
            }
            DownloadTab::ResourcePacks => {
                let items = if only { self.resource_installed.iter().map(|p| own(&p.slug, &p.title, format!("Version {}", p.version))).collect() } else { hits!(self.resource_hits, has_pack) };
                (items, self.resource_loading, self.resource_error.clone())
            }
            DownloadTab::Modpacks => {
                let items = if only { self.modpack_installed.iter().map(|p| own(&p.slug, &p.title, format!("Minecraft {}", p.minecraft_version))).collect() } else { hits!(self.modpack_hits, has_modpack) };
                (items, self.modpack_loading, self.modpack_error.clone())
            }
            _ => (Vec::new(), false, None),
        }
    }

    fn design_explore(&mut self, ui: &mut egui::Ui, c: &Canvas, w: f32, h: f32) {
        let panel = c.rect(248.0, 581.0, w - 284.0, h - 620.0);
        c.fill(panel, 18.0, PANEL);
        c.outline(panel, 18.0, EDGE);
        c.icon(Icon::Compass, 286.0, 621.0, 30.0, LILAC, PANEL);
        c.text(312.0, 621.0, "Explore Content", 22.0, Weight::Bold, TEXT);

        // Search box.
        let search = c.rect(650.0, 598.0, w - 582.0 - 650.0, 46.0);
        c.fill(search, 12.0, rgb(34, 31, 50));
        c.outline(search, 12.0, EDGE);
        c.icon(Icon::Search, 676.0, 621.0, 22.0, SOFT, PANEL);
        let tab = self.download_tab;
        let hint = match tab {
            DownloadTab::ResourcePacks => "Search resource packs...",
            DownloadTab::Modpacks => "Search modpacks...",
            _ => "Search mods...",
        };
        let font = c.font(19.0, Weight::Regular);
        let query = match tab {
            DownloadTab::ResourcePacks => &mut self.resource_query,
            DownloadTab::Modpacks => &mut self.modpack_query,
            _ => &mut self.mod_query,
        };
        let edit = egui::TextEdit::singleline(query)
            .hint_text(egui::RichText::new(hint).color(SOFT))
            .font(font)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .align(egui::Align2::LEFT_CENTER);
        let response = ui.put(Rect::from_min_max(c.pt(699.0, 600.0), search.max - vec2(8.0, 2.0) * c.k), edit);
        if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            self.show_installed_only = false;
            match tab {
                DownloadTab::Mods => {
                    self.mod_hits.clear();
                    self.start_mod_search(true);
                }
                DownloadTab::ResourcePacks => {
                    self.resource_hits.clear();
                    self.start_resource_search(true);
                }
                DownloadTab::Modpacks => {
                    self.modpack_hits.clear();
                    self.start_modpack_search(true);
                }
                _ => {}
            }
        }

        // Loader and source are fixed for now, so they are labels rather than menus.
        let loader = self.active_pack().map(|p| {
            let mut name = p.loader;
            if let Some(first) = name.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            name
        });
        for (x, width, icon, label) in [(w - 563.0, 145.0, Icon::Layers, loader.unwrap_or_else(|| "Fabric".into())), (w - 401.0, 178.0, Icon::Globe, "Modrinth".into())] {
            let r = c.rect(x, 598.0, width, 46.0);
            c.fill(r, 12.0, CHIP);
            c.icon(icon, x + 28.0, 621.0, 22.0, TEXT, CHIP);
            c.text(x + 52.0, 621.0, &label, 17.0, Weight::Semi, TEXT);
        }
        let only = self.show_installed_only;
        let installed_color = if only { PURPLE } else { CHIP };
        if hit(ui, c, "installed-filter", c.rect(w - 205.0, 598.0, 151.0, 46.0), 12.0, installed_color).clicked() {
            self.show_installed_only = !only;
        }
        c.icon(Icon::Check, w - 171.0, 621.0, 22.0, TEXT, installed_color);
        c.text(w - 146.0, 621.0, "Installed", 18.0, Weight::Semi, TEXT);

        // Tabs, with a highlight that slides to the chosen one.
        let tabs = [
            (DownloadTab::Mods, "Mods", Icon::Puzzle, 268.0, 150.0),
            (DownloadTab::ResourcePacks, "Resource Packs", Icon::Cube, 436.0, 202.0),
            (DownloadTab::Shaders, "Shaders", Icon::Sun, 656.0, 149.0),
            (DownloadTab::DataPacks, "Data Packs", Icon::File, 823.0, 170.0),
            (DownloadTab::Modpacks, "Modpacks", Icon::Cube, 1011.0, 166.0),
        ];
        for (_, name, _, x, width) in tabs {
            let id = ui.scope_id().with(("tab", name));
            let hovered = ui.ctx().read_response(id).is_some_and(|r| r.hovered());
            let t = ui.ctx().animate_bool_with_time(id.with("back"), hovered, secs(ui.ctx(), HOVER));
            c.fill(c.rect(x, 661.0, width, 46.0), 12.0, CARD.lerp_to_gamma(CARD.gamma_multiply(1.18), t));
        }
        if let Some((_, _, _, x, width)) = tabs.into_iter().find(|t| t.0 == tab) {
            let x = ui.ctx().animate_value_with_time(egui::Id::unique("tab-x"), x, secs(ui.ctx(), SLIDE));
            let width = ui.ctx().animate_value_with_time(egui::Id::unique("tab-width"), width, secs(ui.ctx(), SLIDE));
            c.fill(c.rect(x, 661.0, width, 46.0), 12.0, PURPLE);
        }
        for (value, name, icon, x, width) in tabs {
            let fill = if tab == value { PURPLE } else { CARD };
            if hit(ui, c, ("tab", name), c.rect(x, 661.0, width, 46.0), 12.0, Color32::TRANSPARENT).clicked() {
                self.download_tab = value;
            }
            let left = x + (width - c.width(name, 17.0, Weight::Semi) - 34.0) / 2.0;
            c.icon(icon, left + 11.0, 684.0, 23.0, TEXT, fill);
            c.text(left + 34.0, 684.0, name, 17.0, Weight::Semi, TEXT);
        }
        let see_all = c.rect(w - 190.0, 669.0, 132.0, 30.0);
        if hit(ui, c, "see-all", see_all, 6.0, Color32::TRANSPARENT).clicked() {
            self.page = Page::Mods;
        }
        c.p.text(see_all.center(), Align2::CENTER_CENTER, "See all results", c.font(15.0, Weight::Regular), SOFT);

        let (items, loading, error) = self.explore_items();
        let wanted: Vec<(String, String)> = items.iter().take(4).map(|item| {
            let url = self.mod_hits.iter().map(|h| (&h.slug, &h.icon_url))
                .chain(self.resource_hits.iter().map(|h| (&h.slug, &h.icon_url)))
                .chain(self.modpack_hits.iter().map(|h| (&h.slug, &h.icon_url)))
                .find(|(slug, _)| **slug == item.slug)
                .map(|(_, url)| url.clone())
                .unwrap_or_default();
            (item.slug.clone(), url)
        }).chain(self.modpack_installed.iter().map(|p| (p.slug.clone(), String::new()))).collect();
        self.load_icons(wanted);

        let busy = self.mod_busy.is_some() || self.resource_busy.is_some() || self.modpack_busy.is_some();
        let activity = if self.mod_busy.is_some() {
            self.mod_activity.clone()
        } else if self.modpack_busy.is_some() {
            self.modpack_activity.clone()
        } else {
            self.resource_activity.clone()
        };
        if items.is_empty() {
            let message = match (tab, loading, &error) {
                (DownloadTab::Shaders, ..) => "Shaders are not supported yet.".to_string(),
                (DownloadTab::DataPacks, ..) => "Data packs are not supported yet.".to_string(),
                (_, true, _) => "Loading...".to_string(),
                (_, _, Some(e)) => e.clone(),
                _ if only => "Nothing installed here yet.".to_string(),
                _ => "No results.".to_string(),
            };
            c.para(282.0, 745.0, &message, 18.0, Weight::Regular, SOFT, w - 350.0, 3);
        }

        let cw = (w - 36.0 - 19.0 - 265.0 - 54.0) / 4.0;
        let pack_active = self.active_pack().is_some();
        let mut install = None;
        let shown: Vec<&str> = items.iter().take(4).map(|item| item.slug.as_str()).collect();
        let fade = appear(ui.ctx(), "results", (tab as u8, only, shown));
        let mut faded = c.clone();
        faded.p.multiply_opacity(fade);
        faded.origin.y += 12.0 * (1.0 - fade) * c.k;
        let c = &faded;
        for (i, item) in items.iter().take(4).enumerate() {
            let x = 265.0 + i as f32 * (cw + 18.0);
            let r = c.rect(x, 727.0, cw, 156.0);
            c.fill(r, 14.0, CARD);
            c.outline(r, 14.0, EDGE);
            hover_edge(ui, c, ("result", i), r, 14.0);
            // The full description, for the ones the card has to cut short.
            ui.interact(r, ui.scope_id().with(("about", i)), Sense::hover()).on_hover_text(&item.description);
            let tile = c.rect(x + 17.0, 747.0, 66.0, 66.0);
            match self.mod_icons.get(&item.slug) {
                Some(t) => egui::Image::new((t.id(), tile.size())).corner_radius(10.0 * c.k).tint(Color32::WHITE.gamma_multiply(fade)).paint_at(ui, tile),
                None => {
                    c.fill(tile, 10.0, CHIP);
                    let initial: String = item.title.chars().take(1).collect();
                    c.p.text(tile.center(), Align2::CENTER_CENTER, initial, c.font(28.0, Weight::Bold), LILAC);
                }
            }
            c.para(x + 97.0, 746.0, &item.title, 21.0, Weight::Bold, TEXT, cw - 108.0, 1);
            c.para(x + 97.0, 777.0, &item.description, 18.0, Weight::Regular, SOFT, cw - 108.0, 2);
            if let Some(count) = item.downloads {
                c.icon(Icon::Download, x + 24.0, 854.0, 17.0, SOFT, CARD);
                c.text(x + 36.0, 854.0, &human_count(count), 18.0, Weight::Regular, SOFT);
            }
            // Mods belong to Swift profiles, not to modpacks.
            let blocked = tab == DownloadTab::Mods && pack_active;
            let button = c.rect(x + cw - 88.0, 833.0, 74.0, 38.0);
            let enabled = !item.installed && !busy && !blocked && self.busy.is_none() && self.game.is_none();
            let fill = if item.installed { rgb(28, 74, 52) } else if enabled { PURPLE } else { rgb(62, 52, 108) };
            let mut response = hit(ui, c, ("install", &item.slug), button, 10.0, fill);
            if blocked {
                response = response.on_hover_text("Switch to a Fabric profile to add single mods.");
            }
            if response.clicked() && enabled {
                install = Some((item.slug.clone(), item.title.clone()));
            }
            let label = if item.installed { "Added" } else { "Install" };
            c.p.text(button.center(), Align2::CENTER_CENTER, label, c.font(18.0, Weight::Semi), Color32::WHITE);
        }
        if busy {
            let text = activity.unwrap_or_else(|| "Working...".into());
            c.para(282.0, 888.0, &text, 13.0, Weight::Regular, LILAC, w - 350.0, 1);
        } else if let (Some(e), false) = (&error, items.is_empty()) {
            c.para(282.0, 888.0, e, 13.0, Weight::Regular, BAD, w - 350.0, 1);
        }
        if let Some((slug, title)) = install {
            match tab {
                DownloadTab::Mods => self.start_mod_install(slug, title),
                DownloadTab::ResourcePacks => self.start_resource_install(slug, title),
                DownloadTab::Modpacks => self.start_modpack_install(slug, title),
                _ => {}
            }
        }
    }

    pub(super) fn design_stop_dialog(&mut self, ctx: &egui::Context) {
        if !self.confirm_stop {
            glass_closed(ctx, "stop");
            return;
        }
        let window = egui::Window::new("Stop Minecraft?").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0));
        glass_window(ctx, "stop", window, |ui| {
            ui.set_max_width(360.0);
            ui.label(RichText::new("Force-stopping can interrupt saving and may lose unsaved world progress. Close Minecraft normally if possible.").color(WARN));
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    self.confirm_stop = false;
                }
                if ui.add(egui::Button::new("Stop anyway").fill(BAD)).clicked() {
                    self.stop_game();
                }
            });
        });
    }

    pub(super) fn profiles_page(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Profiles").size(30.0).family(FontFamily::Name("bold".into())).color(TEXT));
        ui.label(RichText::new("Each Minecraft version and modpack keeps its own worlds and settings.").color(MUTED));
        let folder = game_dir(&self.mc_dir).file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        let active = self.active_pack();
        let can_switch = self.can_switch();
        let (mut swift, mut pack) = (None, None);
        card(ui, Some("Your profiles"), |ui| {
            let row = |ui: &mut egui::Ui, name: String, selected: bool| {
                let mut clicked = false;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(name).color(TEXT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if selected {
                            ui.label(RichText::new("Selected").color(GREEN));
                        } else {
                            clicked = ui.add_enabled(can_switch, egui::Button::new("Use")).clicked();
                        }
                    });
                });
                clicked
            };
            for (name, s) in swift_profiles(&self.mc_dir) {
                if row(ui, format!("Fabric Loader {}", s.game_version), active.is_none() && name == folder) {
                    swift = Some(name);
                }
            }
            for p in &self.modpack_installed {
                if row(ui, format!("{}  ({})", p.title, p.minecraft_version), active.as_ref() == Some(p)) {
                    pack = Some(Self::pack_key(p));
                }
            }
            if ui.link("Add or remove modpacks").clicked() {
                self.page = Page::Mods;
                self.download_tab = DownloadTab::Modpacks;
            }
        });
        if let Some(name) = swift {
            self.select_swift(&name);
        }
        if let Some(key) = pack {
            self.select_pack(Some(key));
        }
        let installed = swift_profiles(&self.mc_dir).iter().any(|(_, s)| s.game_version == self.selected);
        let ready = matches!(self.versions, Versions::Ready(_)) && !self.selected.is_empty();
        let label = if installed { format!("Update {}", self.selected) } else { format!("Install {}", self.selected) };
        self.home_body(ui);
        if ui.add_enabled(ready && self.busy.is_none() && self.game.is_none(), primary_button(&label)).clicked() {
            self.start_install();
        }
        if self.busy.is_some() {
            super::slim_bar(ui, self.bar.shown());
        }
    }

    /// The Home install bar: an eased fill, a moving highlight while the installer reports nothing,
    /// and the current step underneath.
    fn install_bar(&mut self, ui: &egui::Ui, c: &Canvas) {
        const X: f32 = 265.0;
        const Y: f32 = 380.0;
        const W: f32 = 426.0;
        let ctx = ui.ctx();
        let now = ctx.input(|i| i.time);
        let instant = paused(ctx);
        let moving = self.bar.step(now, instant);
        let width = W * self.bar.shown();
        c.fill(c.rect(X, Y, W, 6.0), 3.0, CHIP);
        if width > 0.5 {
            c.fill(c.rect(X, Y, width, 6.0), 3.0, LILAC);
        }
        let waiting = self.bar.stalled() && !instant;
        if waiting {
            // A soft highlight sweeps across the unfilled part of the bar and the fill alike.
            let glow = 90.0;
            let x = X + (W - glow) * progress::sweep(ui.input(|i| i.time));
            let r = Rect::from_min_max(c.pt(x, Y), c.pt(x + glow, Y + 6.0));
            c.fill(r, 3.0, Color32::from_white_alpha(46));
        }
        // 60 fps only while something is actually moving; otherwise just often enough to notice a stall.
        // 60 fps only while something is moving on a Smooth interface that is in front; Lite uses 30 fps,
        // a background window 2 fps, and an idle bar just often enough to notice a stall.
        let in_front = ctx.input(|i| i.focused && !i.viewport().minimized.unwrap_or(false));
        let gap = if !in_front { 500 } else if moving || waiting { if look(ctx) == uimode::Look::Lite { 33 } else { 16 } } else { 250 };
        ctx.request_repaint_after(std::time::Duration::from_millis(gap));
        let step = self.log.iter().rev().find(|l| !l.trim().is_empty()).map(|l| l.trim().trim_start_matches(['+', '=', ' ']).to_string());
        if let Some(step) = step {
            c.para(X, 392.0, &step, 12.0, Weight::Regular, MUTED, W, 1);
        }
    }

    pub(super) fn about_page(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("About").size(30.0).family(FontFamily::Name("bold".into())).color(TEXT));
        card(ui, None, |ui| {
            ui.label(RichText::new(format!("Swift Launcher {}", APP_VERSION)).color(TEXT));
            ui.label(RichText::new(format!("Minecraft folder: {}", self.mc_dir.display())).color(MUTED).small());
            ui.hyperlink_to("GitHub", "https://github.com/xannn0/xann-swift-launcher");
            ui.label(RichText::new("Interface font: Inter (SIL Open Font License). Not an official Minecraft product.").color(MUTED).small());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs frames without a window and reports whether the last one still wants more.
    fn animating(pause: bool) -> bool {
        let ctx = egui::Context::default();
        set_paused(&ctx, pause);
        let mut wants_more = false;
        for (frame, hovered) in [(0, false), (1, false), (2, true), (3, true)] {
            let input = egui::RawInput { time: Some(10.0 + frame as f64 / 600.0), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| {
                appear(ui.ctx(), "page", 1u8);
                let id = egui::Id::unique("hover");
                ui.ctx().animate_bool_with_time(id, hovered, secs(ui.ctx(), HOVER));
            });
            output.textures_delta.clear(); // no renderer in this test
            wants_more = ctx.has_requested_repaint();
        }
        wants_more
    }

    #[test]
    fn paused_interface_stops_asking_for_frames() {
        assert!(animating(false));
        assert!(!animating(true));
    }

    /// Frames over `seconds` of a screen that never changes: it may animate in at first, then must go quiet.
    fn quiet_after(look: uimode::Look, seconds: f64) -> bool {
        let ctx = egui::Context::default();
        set_look(&ctx, look);
        let mut wants_more = true;
        let frames = (seconds * 60.0) as usize;
        for frame in 0..frames {
            let input = egui::RawInput { time: Some(10.0 + frame as f64 / 60.0), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| {
                appear(ui.ctx(), "page", 1u8);
                ui.ctx().animate_bool_with_time(egui::Id::unique("hover"), false, secs(ui.ctx(), HOVER));
            });
            output.textures_delta.clear();
            wants_more = ctx.has_requested_repaint();
        }
        !wants_more
    }

    #[test]
    fn idle_is_idle_in_every_look() {
        for look in [uimode::Look::Smooth, uimode::Look::Lite] {
            assert!(quiet_after(look, 1.0), "{:?} keeps asking for frames", look);
        }
        // Lite finishes its page fade well before Smooth does.
        assert!(quiet_after(uimode::Look::Lite, 0.25));
        assert!(!quiet_after(uimode::Look::Smooth, 0.1));
    }

    #[test]
    fn lite_changes_the_animation_time_and_switching_back_restores_it() {
        let ctx = egui::Context::default();
        let normal = ctx.global_style().animation_time;
        set_look(&ctx, uimode::Look::Lite);
        assert!(ctx.global_style().animation_time <= uimode::LITE_MAX_SECONDS);
        set_look(&ctx, uimode::Look::Smooth);
        assert_eq!(ctx.global_style().animation_time, normal);
    }

    #[test]
    fn resuming_restores_the_animation_time() {
        let ctx = egui::Context::default();
        let normal = ctx.global_style().animation_time;
        set_paused(&ctx, true);
        assert_eq!(ctx.global_style().animation_time, 0.0);
        set_paused(&ctx, false);
        assert_eq!(ctx.global_style().animation_time, normal);
    }
}
