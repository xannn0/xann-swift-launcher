//! The OpenGL half of the glass windows: copies what is under the window, blurs it on a small
//! image and draws it back inside the window's rounded corners with a tint.
//!
//! Nothing in here may crash the launcher. Every GL step reports an error instead of panicking,
//! and the first error switches the whole session to the plain dimmed look (`Shared::failed`).

use eframe::egui::{self, Color32};
use eframe::egui_glow;
use eframe::glow::{self, HasContext};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use swift_core::glass::{gaussian_half_kernel, small_size, KERNEL_RADIUS};

/// Blur passes (horizontal + vertical each) on the small image.
const ROUNDS: usize = 2;

const VERTEX: &str = "
out vec2 uv;
void main() {
    vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
    uv = p;
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}";

const DOWN: &str = "
uniform sampler2D src;
uniform vec2 texel;
in vec2 uv;
out vec4 color;
void main() {
    color = 0.25 * (texture(src, uv + texel * vec2(-1.0, -1.0)) + texture(src, uv + texel * vec2(1.0, -1.0))
                  + texture(src, uv + texel * vec2(-1.0, 1.0)) + texture(src, uv + texel * vec2(1.0, 1.0)));
}";

const BLUR: &str = "
uniform sampler2D src;
uniform vec2 step_uv;
uniform float weight[5];
in vec2 uv;
out vec4 color;
void main() {
    vec4 sum = texture(src, uv) * weight[0];
    for (int i = 1; i < 5; i++) {
        sum += texture(src, uv + step_uv * float(i)) * weight[i];
        sum += texture(src, uv - step_uv * float(i)) * weight[i];
    }
    color = sum;
}";

const FINAL: &str = "
uniform sampler2D src;
uniform vec4 area;      // x, y of the window in pixels from the bottom-left, then width and height
uniform vec4 tint;      // premultiplied colour of the glass
uniform float radius;   // corner radius in pixels
uniform float fade;     // 0..1 while the window opens
in vec2 uv;
out vec4 color;
void main() {
    vec2 pos = gl_FragCoord.xy - area.xy;
    vec2 half_size = area.zw * 0.5;
    vec2 q = abs(pos - half_size) - (half_size - vec2(radius));
    float dist = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;
    float cover = clamp(0.5 - dist, 0.0, 1.0) * fade;
    vec3 blurred = texture(src, pos / area.zw).rgb;
    vec3 glass = blurred * (1.0 - tint.a) + tint.rgb;
    color = vec4(glass * cover, cover);
}";

struct Program {
    id: glow::Program,
    uniforms: Vec<Option<glow::UniformLocation>>,
}

struct Target {
    tex: glow::Texture,
    fbo: glow::Framebuffer,
    size: (i32, i32),
}

struct Gpu {
    vao: glow::VertexArray,
    down: Program,
    blur: Program,
    fin: Program,
    full: glow::Texture,
    full_size: (i32, i32),
    a: Target,
    b: Target,
    weights: Vec<f32>,
}

/// State shared between the interface and the paint callbacks.
#[derive(Default)]
pub struct Shared {
    failed: AtomicBool,
    gpu: Mutex<Option<Gpu>>,
}

impl Shared {
    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }
}

/// A paint callback that draws the glass inside `rect` (points). Add it to the window's layer
/// before its contents.
pub fn shape(shared: &Arc<Shared>, rect: egui::Rect, tint: Color32, radius_points: f32, fade: f32) -> egui::Shape {
    let shared = shared.clone();
    let callback = egui_glow::CallbackFn::new(move |info, painter| {
        if shared.failed() {
            return;
        }
        let ppp = info.pixels_per_point;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| draw(&shared, &info, painter, tint, radius_points * ppp, fade)));
        let outcome = match result {
            Ok(r) => r,
            Err(_) => Err("panic inside the glass renderer".to_string()),
        };
        if let Err(e) = outcome {
            if !shared.failed.swap(true, Ordering::Relaxed) {
                eprintln!("glass: {e}; using the plain dimmed look from now on");
            }
        }
    });
    egui::Shape::Callback(egui::PaintCallback { rect, callback: Arc::new(callback) })
}

fn draw(shared: &Shared, info: &egui::PaintCallbackInfo, painter: &egui_glow::Painter, tint: Color32, radius_px: f32, fade: f32) -> Result<(), String> {
    let gl: &glow::Context = painter.gl();
    let view = info.viewport_in_pixels();
    let (x, y, w, h) = (view.left_px, view.from_bottom_px, view.width_px, view.height_px);
    if w < 2 || h < 2 {
        return Ok(());
    }
    let mut guard = shared.gpu.lock().map_err(|_| "glass state poisoned".to_string())?;
    if guard.is_none() {
        *guard = Some(unsafe { Gpu::new(gl, (w, h))? });
    }
    let gpu = guard.as_mut().ok_or("no glass state")?;
    unsafe { gpu.render(gl, (x, y, w, h), tint, radius_px, fade) }
}

unsafe fn compile(gl: &glow::Context, header: &str, frag: &str, names: &[&str]) -> Result<Program, String> {
    unsafe {
        let program = gl.create_program()?;
        let mut shaders = Vec::new();
        for (kind, body) in [(glow::VERTEX_SHADER, VERTEX), (glow::FRAGMENT_SHADER, frag)] {
            let shader = gl.create_shader(kind)?;
            gl.shader_source(shader, &format!("{header}{body}"));
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                let log = gl.get_shader_info_log(shader);
                gl.delete_shader(shader);
                gl.delete_program(program);
                return Err(format!("shader failed to compile: {log}"));
            }
            gl.attach_shader(program, shader);
            shaders.push(shader);
        }
        gl.link_program(program);
        let linked = gl.get_program_link_status(program);
        for shader in shaders {
            gl.detach_shader(program, shader);
            gl.delete_shader(shader);
        }
        if !linked {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(format!("shader failed to link: {log}"));
        }
        let uniforms = names.iter().map(|n| gl.get_uniform_location(program, n)).collect();
        Ok(Program { id: program, uniforms })
    }
}

unsafe fn texture(gl: &glow::Context, size: (i32, i32)) -> Result<glow::Texture, String> {
    unsafe {
        let tex = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, size.0, size.1, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
        Ok(tex)
    }
}

unsafe fn target(gl: &glow::Context, size: (i32, i32)) -> Result<Target, String> {
    unsafe {
        let tex = texture(gl, size)?;
        let fbo = gl.create_framebuffer()?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), 0);
        if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
            return Err("blur target is incomplete".into());
        }
        Ok(Target { tex, fbo, size })
    }
}

impl Gpu {
    unsafe fn new(gl: &glow::Context, window: (i32, i32)) -> Result<Gpu, String> {
        unsafe {
            let version = gl.version();
            let header = if version.is_embedded { "#version 300 es\nprecision highp float;\n" } else { "#version 140\n" };
            let previous = gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING);
            let vao = gl.create_vertex_array()?;
            let down = compile(gl, header, DOWN, &["src", "texel"])?;
            let blur = compile(gl, header, BLUR, &["src", "step_uv", "weight"])?;
            let fin = compile(gl, header, FINAL, &["src", "area", "tint", "radius", "fade"])?;
            let small = small_size(window.0, window.1);
            let full = texture(gl, window)?;
            let a = target(gl, small)?;
            let b = target(gl, small)?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, u32::try_from(previous).ok().and_then(std::num::NonZeroU32::new).map(glow::NativeFramebuffer));
            Ok(Gpu { vao, down, blur, fin, full, full_size: window, a, b, weights: gaussian_half_kernel(KERNEL_RADIUS) })
        }
    }

    /// Makes the textures match the window size (the window can be resized or move between screens).
    unsafe fn fit(&mut self, gl: &glow::Context, window: (i32, i32)) -> Result<(), String> {
        unsafe {
            if self.full_size != window {
                gl.bind_texture(glow::TEXTURE_2D, Some(self.full));
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, window.0, window.1, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
                self.full_size = window;
            }
            let small = small_size(window.0, window.1);
            for t in [&mut self.a, &mut self.b] {
                if t.size != small {
                    gl.bind_texture(glow::TEXTURE_2D, Some(t.tex));
                    gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, small.0, small.1, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
                    t.size = small;
                }
            }
            Ok(())
        }
    }

    unsafe fn render(&mut self, gl: &glow::Context, area: (i32, i32, i32, i32), tint: Color32, radius_px: f32, fade: f32) -> Result<(), String> {
        unsafe {
            let (x, y, w, h) = area;
            while gl.get_error() != glow::NO_ERROR {}
            let previous = gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING);
            let screen = u32::try_from(previous).ok().and_then(std::num::NonZeroU32::new).map(glow::NativeFramebuffer);
            self.fit(gl, (w, h))?;

            // 1. Copy what is under the window.
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.full));
            gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, x, y, w, h);

            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
            gl.bind_vertex_array(Some(self.vao));
            let small = self.a.size;

            // 2. Shrink it.
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.a.fbo));
            gl.viewport(0, 0, small.0, small.1);
            gl.use_program(Some(self.down.id));
            gl.uniform_1_i32(self.down.uniforms[0].as_ref(), 0);
            gl.uniform_2_f32(self.down.uniforms[1].as_ref(), 1.0 / w as f32, 1.0 / h as f32);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            // 3. Blur it, horizontally then vertically, a couple of times.
            gl.use_program(Some(self.blur.id));
            gl.uniform_1_i32(self.blur.uniforms[0].as_ref(), 0);
            gl.uniform_1_f32_slice(self.blur.uniforms[2].as_ref(), &self.weights);
            for _ in 0..ROUNDS {
                for horizontal in [true, false] {
                    let (from, to) = if horizontal { (&self.a, &self.b) } else { (&self.b, &self.a) };
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(to.fbo));
                    gl.bind_texture(glow::TEXTURE_2D, Some(from.tex));
                    let (dx, dy) = if horizontal { (1.0 / small.0 as f32, 0.0) } else { (0.0, 1.0 / small.1 as f32) };
                    gl.uniform_2_f32(self.blur.uniforms[1].as_ref(), dx, dy);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }
            }

            // 4. Draw it inside the window, tinted, with rounded corners.
            gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
            gl.viewport(x, y, w, h);
            gl.enable(glow::SCISSOR_TEST);
            gl.enable(glow::BLEND);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.a.tex));
            gl.use_program(Some(self.fin.id));
            gl.uniform_1_i32(self.fin.uniforms[0].as_ref(), 0);
            gl.uniform_4_f32(self.fin.uniforms[1].as_ref(), x as f32, y as f32, w as f32, h as f32);
            let [r, g, b, a] = tint.to_array().map(|c| c as f32 / 255.0);
            gl.uniform_4_f32(self.fin.uniforms[2].as_ref(), r * a, g * a, b * a, a);
            gl.uniform_1_f32(self.fin.uniforms[3].as_ref(), radius_px);
            gl.uniform_1_f32(self.fin.uniforms[4].as_ref(), fade.clamp(0.0, 1.0));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            gl.bind_vertex_array(None);
            let error = gl.get_error();
            if error != glow::NO_ERROR {
                return Err(format!("OpenGL error 0x{error:x}"));
            }
            Ok(())
        }
    }
}
