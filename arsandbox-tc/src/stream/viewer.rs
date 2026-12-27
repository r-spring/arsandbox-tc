// AR Sandbox TC: live-view TCP streaming client window (`arsandbox-tc --view <host[:port]>`).
// Copyright (C) 2026 the AR Sandbox TC authors. Concept mirrors SARndboxClient of the AR Sandbox (Oliver Kreylos,
// GPL 2 or later).
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

use super::{DecodedFrame, Packet};
use crate::gl::{self, glow};
use crate::picture::Picture;
use crate::{dump, log, platform};
use glow::HasContext;
use glutin::config::{ConfigTemplateBuilder, GlConfig};
use glutin::context::{ContextApi, ContextAttributesBuilder, GlProfile, NotCurrentGlContext, PossiblyCurrentContext, PossiblyCurrentGlContext, Version};
use glutin::display::{GetGlDisplay, GlDisplay};
use glutin::surface::{GlSurface, Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use glutin_winit::{DisplayBuilder, GlWindow};
use raw_window_handle::HasWindowHandle;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

/// Options for `--view <host[:port]>`.
#[derive(Clone, Debug, Default)]
pub struct ViewerOptions {
    pub window: Option<(u32, u32)>,
    /// Exit cleanly after displaying this many streamed frames (for tests/snapshots).
    pub frames: Option<u64>,
    /// Save received frame `<n>` to `<file.png>`.
    pub screenshots: Vec<(u64, PathBuf)>,
}

const VERTEX_SHADER: &str = r#"#version 330 core
out vec2 uv;
void main() {
    vec2 pos = vec2((gl_VertexID == 1) ? 3.0 : -1.0, (gl_VertexID == 2) ? 3.0 : -1.0);
    uv = vec2((pos.x + 1.0) * 0.5, (1.0 - pos.y) * 0.5);
    gl_Position = vec4(pos, 0.0, 1.0);
}
"#;

const FRAGMENT_SHADER: &str = r#"#version 330 core
in vec2 uv;
out vec4 color;
uniform sampler2D frameTex;
uniform vec2 scale;
void main() {
    vec2 p = (uv - 0.5) * scale + 0.5;
    if (p.x < 0.0 || p.x > 1.0 || p.y < 0.0 || p.y > 1.0) {
        color = vec4(0.05, 0.07, 0.10, 1.0);
        return;
    }
    color = vec4(texture(frameTex, p).rgb, 1.0);
}
"#;

struct SharedState {
    latest: Option<DecodedFrame>,
    status: String,
    connected: bool,
    fps: f64,
    received: u64,
    fatal: Option<String>,
}

struct ViewerWin {
    egui: Option<egui_glow::EguiGlow>,
    gl: Arc<glow::Context>,
    program: gl::Program,
    vao: glow::VertexArray,
    tex: glow::Texture,
    tex_size: (usize, usize),
    last_seq: Option<u64>,
    surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
    window: Window,
}

impl ViewerWin {
    fn destroy(&mut self) {
        if let Some(mut egui) = self.egui.take() {
            egui.destroy();
        }
        unsafe {
            self.gl.delete_texture(self.tex);
            self.gl.delete_vertex_array(self.vao);
        }
        self.program.delete(&self.gl);
    }
}

struct ViewerApp {
    addr: String,
    opts: ViewerOptions,
    shared: Arc<Mutex<SharedState>>,
    stop: Arc<AtomicBool>,
    net_thread: Option<JoinHandle<()>>,
    win: Option<ViewerWin>,
    last_frame: Option<DecodedFrame>,
    last_title: String,
    started: Instant,
    saved_shots: Vec<u64>,
    error: Option<String>,
}

impl ViewerApp {
    fn open_window(&mut self, el: &ActiveEventLoop) -> Result<ViewerWin, String> {
        let (w, h) = self.opts.window.unwrap_or((960, 600));
        let title = format!("AR Sandbox TC Live — connecting to {}", self.addr);
        let attrs = Window::default_attributes()
            .with_title(&title)
            .with_inner_size(winit::dpi::LogicalSize::new(w as f64, h as f64));
        let template = ConfigTemplateBuilder::new().with_depth_size(0).with_alpha_size(0);
        // Plain (non-sRGB) surface so already-rendered sRGB pixels from the server display verbatim.
        let (window, config) = DisplayBuilder::new()
            .with_window_attributes(Some(attrs))
            .build(el, template, |configs| configs.reduce(|a, b| if !b.srgb_capable() && a.srgb_capable() { b } else { a }).expect("a GL config"))
            .map_err(|e| format!("Cannot open viewer window: {e}"))?;
        let window = window.ok_or("Viewer window could not be created.")?;
        let raw = window.window_handle().map_err(|e| e.to_string())?.as_raw();
        let ctx_attrs = ContextAttributesBuilder::new()
            .with_profile(GlProfile::Core)
            .with_context_api(ContextApi::OpenGl(Some(Version::new(3, 3))))
            .build(Some(raw));
        let display = config.display();
        let not_current = unsafe { display.create_context(&config, &ctx_attrs) }.map_err(|e| format!("OpenGL 3.3 required for viewer: {e}"))?;
        let surf_attrs = window.build_surface_attributes(SurfaceAttributesBuilder::new().with_srgb(Some(false))).map_err(|e| e.to_string())?;
        let surface = unsafe { display.create_window_surface(&config, &surf_attrs) }.map_err(|e| format!("Cannot create viewer GL surface: {e}"))?;
        let context = not_current.make_current(&surface).map_err(|e| format!("Cannot activate viewer GL context: {e}"))?;
        let _ = surface.set_swap_interval(&context, SwapInterval::Wait(NonZeroU32::MIN));
        let gl = Arc::new(unsafe { glow::Context::from_loader_function_cstr(|s| display.get_proc_address(s)) });
        let program = gl::Program::new(&gl, "stream-viewer", &[VERTEX_SHADER], &[FRAGMENT_SHADER])?;
        let vao = unsafe { gl.create_vertex_array()? };
        let tex = unsafe {
            let t = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(t));
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            gl.bind_texture(glow::TEXTURE_2D, None);
            t
        };
        self.last_title = title;
        Ok(ViewerWin { egui: None, gl, program, vao, tex, tex_size: (0, 0), last_seq: None, surface, context, window })
    }

    fn save_current(&self) {
        let Some(frame) = &self.last_frame else { return };
        let dir = platform::settings_file().parent().map(|p| p.join("screenshots")).unwrap_or_else(|| PathBuf::from("."));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("live-{}-frame-{}.png", dump::now(), frame.seq));
        match (Picture { width: frame.width, height: frame.height, rgb: frame.rgb.clone() }).write_png(&path) {
            Ok(()) => log::info(&format!("Saved live snapshot {}", path.display())),
            Err(e) => log::warn(&format!("Cannot save live snapshot: {e}")),
        }
    }

    fn redraw(&mut self, el: &ActiveEventLoop) {
        let (frame_opt, status, connected, fps, received, fatal) = {
            let mut st = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            (st.latest.take(), st.status.clone(), st.connected, st.fps, st.received, st.fatal.clone())
        };
        if let Some(err) = fatal {
            self.error = Some(err);
            el.exit();
            return;
        }
        if let Some(frame) = frame_opt {
            for (want, path) in &self.opts.screenshots {
                if *want == received && !self.saved_shots.contains(want) {
                    self.saved_shots.push(*want);
                    if let Err(e) = (Picture { width: frame.width, height: frame.height, rgb: frame.rgb.clone() }).write_png(path) {
                        self.error = Some(e);
                        el.exit();
                        return;
                    }
                }
            }
            self.last_frame = Some(frame);
        }
        let Some(win) = self.win.as_mut() else { return };
        let title = if let (true, Some(f)) = (connected, &self.last_frame) {
            format!("AR Sandbox TC Live — {} ({}x{}, {:.1} fps, frame #{})", self.addr, f.width, f.height, fps, f.seq)
        } else {
            format!("AR Sandbox TC Live — {status}")
        };
        if title != self.last_title {
            win.window.set_title(&title);
            self.last_title = title;
        }
        let size = win.window.inner_size();
        let (vw, vh) = (size.width.max(1) as usize, size.height.max(1) as usize);
        unsafe {
            win.gl.viewport(0, 0, vw as i32, vh as i32);
            win.gl.disable(glow::DEPTH_TEST);
            win.gl.clear_color(0.05, 0.07, 0.10, 1.0);
            win.gl.clear(glow::COLOR_BUFFER_BIT);
        }
        if let Some(frame) = &self.last_frame {
            unsafe {
                win.gl.active_texture(glow::TEXTURE0);
                win.gl.bind_texture(glow::TEXTURE_2D, Some(win.tex));
                if win.last_seq != Some(frame.seq) {
                    win.gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
                    if win.tex_size != (frame.width, frame.height) {
                        win.gl.tex_image_2d(
                            glow::TEXTURE_2D,
                            0,
                            glow::RGB8 as i32,
                            frame.width as i32,
                            frame.height as i32,
                            0,
                            glow::RGB,
                            glow::UNSIGNED_BYTE,
                            glow::PixelUnpackData::Slice(Some(&frame.rgb)),
                        );
                        win.tex_size = (frame.width, frame.height);
                    } else {
                        win.gl.tex_sub_image_2d(
                            glow::TEXTURE_2D,
                            0,
                            0,
                            0,
                            frame.width as i32,
                            frame.height as i32,
                            glow::RGB,
                            glow::UNSIGNED_BYTE,
                            glow::PixelUnpackData::Slice(Some(&frame.rgb)),
                        );
                    }
                    win.last_seq = Some(frame.seq);
                }
                let win_aspect = vw as f32 / vh as f32;
                let frame_aspect = frame.width as f32 / frame.height.max(1) as f32;
                let scale = if win_aspect > frame_aspect {
                    [win_aspect / frame_aspect, 1.0]
                } else {
                    [1.0, frame_aspect / win_aspect]
                };
                win.program.bind(&win.gl);
                win.program.int(&win.gl, "frameTex", 0);
                win.program.vec2(&win.gl, "scale", scale);
                win.gl.bind_vertex_array(Some(win.vao));
                win.gl.draw_arrays(glow::TRIANGLES, 0, 3);
                win.gl.bind_vertex_array(None);
            }
        }
        // Show status banner only while waiting for the first frame or disconnected.
        if !connected || self.last_frame.is_none() {
            let egui = win.egui.get_or_insert_with(|| egui_glow::EguiGlow::new(el, win.gl.clone(), None, Some(win.window.scale_factor() as f32), false));
            egui.run(&win.window, |ui| {
                egui::Frame::new()
                    .fill(egui::Color32::from_black_alpha(200))
                    .inner_margin(16.0)
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new(&status).size(20.0).color(egui::Color32::WHITE));
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new("S saves a screenshot · Esc quits").size(14.0).color(egui::Color32::from_gray(200)));
                    });
            });
            egui.paint(&win.window);
            unsafe {
                win.gl.disable(glow::BLEND);
                win.gl.disable(glow::SCISSOR_TEST);
            }
        }
        if let Err(e) = win.surface.swap_buffers(&win.context) {
            log::warn(&format!("Viewer swap failed: {e}"));
        }
        if let Some(target) = self.opts.frames {
            if received >= target {
                el.exit();
            } else if self.started.elapsed() > Duration::from_secs(15) {
                self.error = Some(format!("Timed out waiting for {target} streamed frames from {} (got {received}).", self.addr));
                el.exit();
            }
        }
    }
}

impl ApplicationHandler<()> for ViewerApp {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.win.is_none() {
            match self.open_window(el) {
                Ok(win) => self.win = Some(win),
                Err(e) => {
                    self.error = Some(e);
                    el.exit();
                }
            }
        }
    }

    fn user_event(&mut self, _el: &ActiveEventLoop, _event: ()) {
        if let Some(win) = &self.win {
            win.window.request_redraw();
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed && !event.repeat => match event.logical_key.as_ref() {
                Key::Named(NamedKey::Escape) => el.exit(),
                Key::Character(c) if c.eq_ignore_ascii_case("s") => self.save_current(),
                _ => {}
            },
            WindowEvent::Resized(size) => {
                if let (Some(win), Some(w), Some(h)) = (self.win.as_ref(), NonZeroU32::new(size.width), NonZeroU32::new(size.height)) {
                    win.surface.resize(&win.context, w, h);
                    win.window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => self.redraw(el),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _el: &ActiveEventLoop) {
        if self.opts.frames.is_some() && self.started.elapsed() > Duration::from_secs(15) {
            if let Some(win) = &self.win {
                win.window.request_redraw();
            }
        }
    }

    fn exiting(&mut self, _el: &ActiveEventLoop) {
        self.stop.store(true, Ordering::Release);
        if let Some(mut win) = self.win.take() {
            let _ = win.context.make_current(&win.surface);
            win.destroy();
        }
        if let Some(t) = self.net_thread.take() {
            let _ = t.join();
        }
    }
}

fn network_loop(
    addr_spec: String,
    test_frames: Option<u64>,
    shared: Arc<Mutex<SharedState>>,
    stop: Arc<AtomicBool>,
    proxy: EventLoopProxy<()>,
) {
    let mut received = 0u64;
    let mut fps_window_start = Instant::now();
    let mut fps_window_frames = 0u32;
    let mut fps = 0.0f64;

    while !stop.load(Ordering::Acquire) {
        {
            let mut st = shared.lock().unwrap_or_else(|e| e.into_inner());
            st.connected = false;
            st.status = format!("Connecting to {addr_spec}...");
        }
        let _ = proxy.send_event(());

        match super::connect(&addr_spec, Duration::from_secs(5)) {
            Ok((resolved, mut stream)) => {
                {
                    let mut st = shared.lock().unwrap_or_else(|e| e.into_inner());
                    st.connected = true;
                    st.status = format!("Connected to {resolved} — waiting for first frame...");
                }
                let _ = proxy.send_event(());
                loop {
                    if stop.load(Ordering::Acquire) {
                        return;
                    }
                    match super::next_packet(&mut stream) {
                        Ok(Packet::Heartbeat) => {}
                        Ok(Packet::Frame(f)) => match super::decode_png_rgb(&f.png) {
                            Ok((width, height, rgb)) => {
                                received += 1;
                                fps_window_frames += 1;
                                let elapsed = fps_window_start.elapsed().as_secs_f64();
                                if elapsed >= 0.5 {
                                    fps = fps_window_frames as f64 / elapsed;
                                    fps_window_start = Instant::now();
                                    fps_window_frames = 0;
                                }
                                let mut st = shared.lock().unwrap_or_else(|e| e.into_inner());
                                st.connected = true;
                                st.received = received;
                                st.fps = fps;
                                st.latest = Some(DecodedFrame { seq: f.seq, app_time_ms: f.app_time_ms, width, height, rgb });
                                drop(st);
                                let _ = proxy.send_event(());
                                if test_frames.is_some_and(|n| received >= n) {
                                    return;
                                }
                            }
                            Err(e) => {
                                log::warn(&format!("Viewer decode error from {resolved}: {e}"));
                            }
                        },
                        Err(e) => {
                            if stop.load(Ordering::Acquire) {
                                return;
                            }
                            let msg = format!("Disconnected from {resolved} ({e}); reconnecting...");
                            log::info(&msg);
                            let mut st = shared.lock().unwrap_or_else(|e| e.into_inner());
                            st.connected = false;
                            st.status = msg;
                            drop(st);
                            let _ = proxy.send_event(());
                            break;
                        }
                    }
                }
            }
            Err(e) => {
                if test_frames.is_some() {
                    let mut st = shared.lock().unwrap_or_else(|e| e.into_inner());
                    st.fatal = Some(e);
                    drop(st);
                    let _ = proxy.send_event(());
                    return;
                }
                let msg = format!("{e} — retrying...");
                let mut st = shared.lock().unwrap_or_else(|e| e.into_inner());
                st.connected = false;
                st.status = msg;
                drop(st);
                let _ = proxy.send_event(());
            }
        }
        for _ in 0..20 {
            if stop.load(Ordering::Acquire) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Opens the live-view client window connected to `addr_spec` (`host` or `host:port`).
pub fn run(addr_spec: &str, opts: ViewerOptions) -> Result<(), String> {
    let addr = super::parse_connect_addr(addr_spec)?;
    let el = EventLoop::<()>::with_user_event().build().map_err(|e| format!("Cannot open viewer window: {e}"))?;
    let proxy = el.create_proxy();
    let shared = Arc::new(Mutex::new(SharedState {
        latest: None,
        status: format!("Connecting to {addr}..."),
        connected: false,
        fps: 0.0,
        received: 0,
        fatal: None,
    }));
    let stop = Arc::new(AtomicBool::new(false));
    let net_thread = {
        let addr = addr.clone();
        let test_frames = opts.frames;
        let shared = shared.clone();
        let stop = stop.clone();
        std::thread::spawn(move || network_loop(addr, test_frames, shared, stop, proxy))
    };
    let mut app = ViewerApp {
        addr,
        opts,
        shared,
        stop,
        net_thread: Some(net_thread),
        win: None,
        last_frame: None,
        last_title: String::new(),
        started: Instant::now(),
        saved_shots: Vec::new(),
        error: None,
    };
    el.run_app(&mut app).map_err(|e| e.to_string())?;
    match app.error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}
