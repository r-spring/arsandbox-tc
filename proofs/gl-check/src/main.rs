// AR Sandbox TC: gl-check proof. Checks the OpenGL features the sandbox needs on this PC's driver.
// Copyright (C) 2026 the AR Sandbox TC authors.
//
// This program is free software; you can redistribute it and/or modify it under the terms of the GNU General
// Public License as published by the Free Software Foundation; either version 2 of the License, or (at your
// option) any later version. It is distributed WITHOUT ANY WARRANTY; see the file COPYING for details.

//! `gl-check [--report FILE]`: one `CHECK <name> PASS|FAIL|INFO <detail>` line per check, then the `GL` line.
//! The exit code is the number of FAIL lines.

mod checks;

use glow::HasContext;
use glutin::config::{ConfigTemplateBuilder, GlConfig};
use glutin::context::{ContextApi, ContextAttributesBuilder, GlProfile, NotCurrentGlContext, Version};
use glutin::display::{GetGlDisplay, GlDisplay};
use glutin_winit::{DisplayBuilder, GlWindow};
use raw_window_handle::HasWindowHandle;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

const VERSIONS: [(u8, u8); 4] = [(4, 6), (4, 5), (4, 3), (3, 3)];

#[derive(Default)]
struct Report {
    text: String,
    fails: i32,
}

impl Report {
    fn line(&mut self, line: String) {
        println!("{line}");
        self.text += &line;
        self.text.push('\n');
    }

    fn check(&mut self, name: &str, status: &str, detail: &str) {
        self.fails += (status == "FAIL") as i32;
        // Shader logs span lines; the report is one line per check.
        self.line(format!("CHECK {name} {status} {}", detail.trim().replace('\n', " | ")));
    }

    /// A GL error left behind by a check turns its PASS into a FAIL.
    fn outcome(&mut self, gl: &glow::Context, name: &str, outcome: Result<String, String>) {
        let error = unsafe { gl.get_error() };
        match outcome {
            Ok(d) if error == glow::NO_ERROR => self.check(name, "PASS", &d),
            Ok(d) => self.check(name, "FAIL", &format!("{d}, but GL error 0x{error:x}")),
            Err(d) => self.check(name, "FAIL", &d),
        }
    }

    fn no_context(&mut self, why: &str) {
        self.check("context", "FAIL", why);
        for name in ["mrt_rgba32f_rect", "float_roundtrip", "rect_sampler_330", "rect_sampler_450",
            "r32f_readback_1px", "grid_strip", "timer_query"]
        {
            self.check(name, "FAIL", "no context");
        }
        self.check("srgb_default_fb", "INFO", "no context");
    }
}

/// Opens the hidden window and the context, then runs every check. `Err` only before the first line is written.
fn run(event_loop: &ActiveEventLoop, report: &mut Report) -> Result<(), String> {
    let attributes = Window::default_attributes().with_title("gl-check").with_visible(false);
    let (window, config) = DisplayBuilder::new()
        .with_window_attributes(Some(attributes))
        .build(event_loop, ConfigTemplateBuilder::new(), |configs| {
            // Prefer sRGB, as Vrui's default window does, so "no" means the driver offers none.
            // shortcut: panics if the driver lists no config at all; make it a FAIL line if a driver ever does.
            configs.reduce(|a, b| if b.srgb_capable() && !a.srgb_capable() { b } else { a }).expect("no GL config")
        })
        .map_err(|e| format!("no window or framebuffer config: {e}"))?;
    let window = window.ok_or("no window")?;
    let handle = window.window_handle().map_err(|e| e.to_string())?.as_raw();
    let display = config.display();

    let mut refused = Vec::new();
    let mut context = None;
    for (major, minor) in VERSIONS {
        let attributes = ContextAttributesBuilder::new()
            .with_profile(GlProfile::Core)
            .with_context_api(ContextApi::OpenGl(Some(Version::new(major, minor))))
            .build(Some(handle));
        match unsafe { display.create_context(&config, &attributes) } {
            Ok(c) => {
                context = Some(c);
                break;
            }
            Err(e) => refused.push(format!("{major}.{minor} ({e})")),
        }
    }
    let context = context.ok_or_else(|| format!("no core context: {}", refused.join(", ")))?;
    let surface_attributes = window.build_surface_attributes(Default::default()).map_err(|e| e.to_string())?;
    let surface = unsafe { display.create_window_surface(&config, &surface_attributes) }.map_err(|e| e.to_string())?;
    let _current = context.make_current(&surface).map_err(|e| e.to_string())?;
    let gl = unsafe { glow::Context::from_loader_function_cstr(|name| display.get_proc_address(name)) };
    // glow does not wrap glPrimitiveRestartIndex (core since 3.1); a null address becomes None.
    let restart: checks::RestartIndexFn =
        unsafe { std::mem::transmute(display.get_proc_address(c"glPrimitiveRestartIndex")) };

    let (major, minor) = (gl.version().major, gl.version().minor);
    let core = unsafe { gl.get_parameter_i32(glow::CONTEXT_PROFILE_MASK) } & glow::CONTEXT_CORE_PROFILE_BIT as i32;
    let mut detail = format!("{major}.{minor}");
    if !refused.is_empty() {
        detail += &format!("; refused {}", refused.join(", "));
    }
    report.outcome(&gl, "context", if core != 0 { Ok(detail) } else { Err(format!("{detail}, not core profile")) });

    unsafe {
        report.outcome(&gl, "mrt_rgba32f_rect", checks::mrt_rgba32f_rect(&gl));
        report.outcome(&gl, "float_roundtrip", checks::float_roundtrip(&gl));
        report.outcome(&gl, "rect_sampler_330", checks::rect_sampler(&gl, 330));
        if (major, minor) >= (4, 5) {
            report.outcome(&gl, "rect_sampler_450", checks::rect_sampler(&gl, 450));
        } else {
            report.check("rect_sampler_450", "INFO", &format!("context {major}.{minor} is below 4.5, not run"));
        }
        report.outcome(&gl, "r32f_readback_1px", checks::r32f_readback_1px(&gl));
        report.outcome(&gl, "grid_strip", checks::grid_strip(&gl, restart));
        report.outcome(&gl, "timer_query", checks::timer_query(&gl, restart));
    }
    report.check("srgb_default_fb", "INFO", if config.srgb_capable() { "sRGB-capable" } else { "not sRGB-capable" });

    let s = |p| unsafe { gl.get_parameter_string(p) };
    let (vendor, renderer, version) = (s(glow::VENDOR), s(glow::RENDERER), s(glow::VERSION));
    let glsl = s(glow::SHADING_LANGUAGE_VERSION);
    report.line(format!("GL vendor={vendor} renderer={renderer} version={version} glsl={glsl}"));
    Ok(())
}

#[derive(Default)]
struct App(Report);

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if let Err(e) = run(event_loop, &mut self.0) {
            self.0.no_context(&e);
        }
        event_loop.exit();
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let report_path = match args.as_slice() {
        [] => None,
        [flag, path] if flag == "--report" => Some(path.clone()),
        _ => {
            eprintln!("Usage: gl-check [--report FILE]");
            std::process::exit(255); // 255: cannot be mistaken for a count of FAIL lines
        }
    };

    let mut builder = EventLoop::builder();
    // X11 even in a Wayland session: winit cannot hide a Wayland window, and xvfb-run only replaces DISPLAY.
    #[cfg(target_os = "linux")]
    winit::platform::x11::EventLoopBuilderExtX11::with_x11(&mut builder);
    let mut app = App::default();
    let ran = builder.build().map_err(|e| e.to_string()).and_then(|l| l.run_app(&mut app).map_err(|e| e.to_string()));
    if app.0.text.is_empty() {
        app.0.no_context(&format!("no event loop: {}", ran.err().unwrap_or_default()));
    }

    if let Some(path) = report_path {
        if let Err(e) = std::fs::write(&path, &app.0.text) {
            eprintln!("Cannot write the report to {path}: {e}");
            std::process::exit(255);
        }
    }
    std::process::exit(app.0.fails);
}
